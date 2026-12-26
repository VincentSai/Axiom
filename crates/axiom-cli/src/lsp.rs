//! Zero-dependency JSON-RPC 2.0 Language Server for Axiom over stdio.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, UnaryOperator,
};
use axiom_diagnostics::typecheck::check_module_types;
use axiom_diagnostics::{diagnose_source, DiagnosticReport, DiagnosticStatus};
use axiom_effects::{check_module_effects, EffectError};
use axiom_hole_extractor::extract_holes;
use axiom_parser::parse_module;
use axiom_vfs::format_source;
use serde_json::{json, Value};

use crate::sarif::{find_function_declaration_line, format_diagnostic_message, rule_id_for_status};

/// Runs the Axiom LSP server over process stdin/stdout.
///
/// Returns `Ok(true)` if a `shutdown` request preceded `exit`, or `Ok(false)` otherwise.
pub fn run_lsp_stdio() -> io::Result<bool> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_lsp_io_inner(stdin.lock(), stdout)
}

/// Runs the Axiom LSP server against arbitrary buffered input and output streams.
///
/// Useful for deterministic in-process testing.
#[allow(dead_code)]
pub fn run_lsp_io<R: BufRead, W: Write + Send + 'static>(reader: R, writer: W) -> io::Result<()> {
    let _ = run_lsp_io_inner(reader, writer)?;
    Ok(())
}

fn run_lsp_io_inner<R: BufRead, W: Write + Send + 'static>(
    mut reader: R,
    writer: W,
) -> io::Result<bool> {
    let writer = Arc::new(Mutex::new(writer));
    let mut state = LspState::default();

    while let Some(message) = read_message(&mut reader)? {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        let params = message.get("params");

        match method {
            Some("initialize") => {
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": {
                            "openClose": true,
                            "change": 1,
                            "save": { "includeText": true }
                        },
                        "hoverProvider": true,
                        "documentFormattingProvider": true,
                        "definitionProvider": true,
                        "completionProvider": {
                            "triggerCharacters": ["."]
                        },
                        "documentSymbolProvider": true
                    },
                    "serverInfo": {
                        "name": "axiom-lsp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                if let Some(id) = id {
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some("initialized") => {}
            Some("shutdown") => {
                state.shutdown_received = true;
                if let Some(id) = id {
                    write_response_locked(&writer, id, Value::Null)?;
                }
            }
            Some("exit") => {
                break;
            }
            Some("textDocument/didOpen") => {
                if let Some(doc) = params.and_then(|p| p.get("textDocument")) {
                    if let (Some(uri), Some(text)) = (
                        doc.get("uri").and_then(Value::as_str),
                        doc.get("text").and_then(Value::as_str),
                    ) {
                        state.bump_generation(uri);
                        state.documents.insert(uri.to_owned(), text.to_owned());
                        let diagnostics = fast_static_diagnostics(text);
                        publish_diagnostics_locked(&writer, uri, diagnostics)?;
                    }
                }
            }
            Some("textDocument/didChange") => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|d| d.get("uri"))
                        .and_then(Value::as_str);
                    let new_text = p
                        .get("contentChanges")
                        .and_then(Value::as_array)
                        .and_then(|changes| changes.last())
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str);
                    if let (Some(uri), Some(text)) = (uri, new_text) {
                        state.bump_generation(uri);
                        state.documents.insert(uri.to_owned(), text.to_owned());
                        let diagnostics = fast_static_diagnostics(text);
                        publish_diagnostics_locked(&writer, uri, diagnostics)?;
                    }
                }
            }
            Some("textDocument/didSave") => {
                if let Some(p) = params {
                    let uri = p
                        .get("textDocument")
                        .and_then(|d| d.get("uri"))
                        .and_then(Value::as_str);
                    if let Some(uri) = uri {
                        let text_owned = if let Some(t) = p.get("text").and_then(Value::as_str) {
                            state.documents.insert(uri.to_owned(), t.to_owned());
                            Some(t.to_owned())
                        } else {
                            state.documents.get(uri).cloned()
                        };
                        if let Some(text) = text_owned {
                            let (gen_arc, expected_gen) = state.bump_generation(uri);
                            let writer_bg = Arc::clone(&writer);
                            let uri_bg = uri.to_owned();
                            state.reap_finished_verifications();
                            let handle = thread::spawn(move || {
                                if gen_arc.load(Ordering::SeqCst) != expected_gen {
                                    return;
                                }
                                let diagnostics = full_z3_diagnostics(&text);
                                if gen_arc.load(Ordering::SeqCst) != expected_gen {
                                    return;
                                }
                                let _ =
                                    publish_diagnostics_locked(&writer_bg, &uri_bg, diagnostics);
                            });
                            state.pending_verifications.push(handle);
                        }
                    }
                }
            }
            Some("textDocument/didClose") => {
                if let Some(uri) = params
                    .and_then(|p| p.get("textDocument"))
                    .and_then(|d| d.get("uri"))
                    .and_then(Value::as_str)
                {
                    state.bump_generation(uri);
                    state.documents.remove(uri);
                    publish_diagnostics_locked(&writer, uri, Vec::new())?;
                }
            }
            Some("textDocument/hover") => {
                if let Some(id) = id {
                    let result = handle_hover(&state, params).unwrap_or(Value::Null);
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some("textDocument/formatting") => {
                if let Some(id) = id {
                    let result = handle_formatting(&state, params).unwrap_or(Value::Null);
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some("textDocument/definition") => {
                if let Some(id) = id {
                    let result = handle_definition(&state, params).unwrap_or(Value::Null);
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some("textDocument/completion") => {
                if let Some(id) = id {
                    let result = handle_completion(&state, params);
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some("textDocument/documentSymbol") => {
                if let Some(id) = id {
                    let result = handle_document_symbol(&state, params);
                    write_response_locked(&writer, id, result)?;
                }
            }
            Some(unknown_method) => {
                // Unknown notifications (no id) are ignored per JSON-RPC 2.0.
                if let Some(id) = id {
                    write_error_locked(
                        &writer,
                        id,
                        -32601,
                        &format!("Method not found: {unknown_method}"),
                    )?;
                }
            }
            None => {}
        }
    }

    state.join_all_verifications();
    Ok(state.shutdown_received)
}

#[derive(Default)]
struct LspState {
    documents: HashMap<String, String>,
    doc_generations: HashMap<String, Arc<AtomicU64>>,
    pending_verifications: Vec<JoinHandle<()>>,
    shutdown_received: bool,
}

impl LspState {
    fn bump_generation(&mut self, uri: &str) -> (Arc<AtomicU64>, u64) {
        let counter = self
            .doc_generations
            .entry(uri.to_owned())
            .or_insert_with(|| Arc::new(AtomicU64::new(0)));
        let next = counter.fetch_add(1, Ordering::SeqCst) + 1;
        (Arc::clone(counter), next)
    }

    fn reap_finished_verifications(&mut self) {
        let mut remaining = Vec::new();
        for handle in self.pending_verifications.drain(..) {
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                remaining.push(handle);
            }
        }
        self.pending_verifications = remaining;
    }

    fn join_all_verifications(&mut self) {
        for handle in self.pending_verifications.drain(..) {
            let _ = handle.join();
        }
    }
}

fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut saw_header = false;

    loop {
        let mut line = String::new();
        let bytes_read = reader.read_line(&mut line)?;
        if bytes_read == 0 {
            if !saw_header {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading LSP headers",
            ));
        }

        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        saw_header = true;

        if let Some((name, value)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                let len = value.trim().parse::<usize>().map_err(|err| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid Content-Length header: {err}"),
                    )
                })?;
                content_length = Some(len);
            }
        }
    }

    let length = content_length.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Content-Length header in LSP message",
        )
    })?;

    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;

    let value: Value = serde_json::from_slice(&body).map_err(|err| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid JSON-RPC payload: {err}"),
        )
    })?;
    Ok(Some(value))
}

fn write_message<W: Write>(writer: &mut W, payload: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

fn write_response_locked<W: Write>(
    writer: &Arc<Mutex<W>>,
    id: Value,
    result: Value,
) -> io::Result<()> {
    let mut guard = writer.lock().unwrap_or_else(|e| e.into_inner());
    write_response(&mut *guard, id, result)
}

fn write_error_locked<W: Write>(
    writer: &Arc<Mutex<W>>,
    id: Value,
    code: i64,
    message: &str,
) -> io::Result<()> {
    let mut guard = writer.lock().unwrap_or_else(|e| e.into_inner());
    write_error(&mut *guard, id, code, message)
}

fn publish_diagnostics_locked<W: Write>(
    writer: &Arc<Mutex<W>>,
    uri: &str,
    diagnostics: Vec<Value>,
) -> io::Result<()> {
    let mut guard = writer.lock().unwrap_or_else(|e| e.into_inner());
    publish_diagnostics(&mut *guard, uri, diagnostics)
}

fn write_response<W: Write>(writer: &mut W, id: Value, result: Value) -> io::Result<()> {
    write_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
}

fn write_error<W: Write>(writer: &mut W, id: Value, code: i64, message: &str) -> io::Result<()> {
    write_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            },
        }),
    )
}

fn publish_diagnostics<W: Write>(
    writer: &mut W,
    uri: &str,
    diagnostics: Vec<Value>,
) -> io::Result<()> {
    write_message(
        writer,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": {
                "uri": uri,
                "diagnostics": diagnostics,
            },
        }),
    )
}

fn make_lsp_diagnostic(
    line_0based: usize,
    start_col_0based: usize,
    end_col_0based: usize,
    severity: u8,
    code: &str,
    message: &str,
) -> Value {
    let end_col = end_col_0based.max(start_col_0based + 1);
    json!({
        "range": {
            "start": { "line": line_0based, "character": start_col_0based },
            "end": { "line": line_0based, "character": end_col },
        },
        "severity": severity,
        "code": code,
        "source": "axiom",
        "message": message,
    })
}

fn line_utf16_len(source: &str, line_0based: usize) -> usize {
    source
        .lines()
        .nth(line_0based)
        .map_or(1, |line| line.encode_utf16().count().max(1))
}

/// Fast static diagnostics for `didOpen` / `didChange` (parse, effects, unresolved holes, typecheck — no Z3).
fn fast_static_diagnostics(source: &str) -> Vec<Value> {
    let module = match parse_module(source) {
        Ok(module) => module,
        Err(err) => {
            let line = err.line.saturating_sub(1);
            let col = err.column.saturating_sub(1);
            let end_col = line_utf16_len(source, line).max(col + 1);
            return vec![make_lsp_diagnostic(
                line,
                col,
                end_col,
                1,
                "AX001",
                &err.to_string(),
            )];
        }
    };

    if let Err(eff_err) = check_module_effects(&module) {
        let fn_name = match &eff_err {
            EffectError::UndefinedEffect { function, .. }
            | EffectError::UndeclaredEffect { function, .. }
            | EffectError::DisallowedExternalCall { function, .. } => function.as_str(),
        };
        let (line_1based, col_1based) =
            find_function_declaration_line(source, fn_name).unwrap_or((1, 1));
        let line = line_1based.saturating_sub(1);
        let col = col_1based.saturating_sub(1);
        let end_col = line_utf16_len(source, line);
        return vec![make_lsp_diagnostic(
            line,
            col,
            end_col,
            1,
            "AX003",
            &eff_err.to_string(),
        )];
    }

    let holes = extract_holes(&module);
    if !holes.is_empty() {
        return holes
            .into_iter()
            .map(|hole| {
                let (line_1based, col_1based) =
                    find_function_declaration_line(source, &hole.target_function).unwrap_or((1, 1));
                let line = line_1based.saturating_sub(1);
                let col = col_1based.saturating_sub(1);
                let end_col = line_utf16_len(source, line);
                make_lsp_diagnostic(
                    line,
                    col,
                    end_col,
                    1,
                    "AX004",
                    &format!("Implementation hole `?{}` is unresolved.", hole.hole_id),
                )
            })
            .collect();
    }

    if let Err(type_err) = check_module_types(&module) {
        let (line_1based, col_1based) =
            find_function_declaration_line(source, &type_err.function_name).unwrap_or((1, 1));
        let line = line_1based.saturating_sub(1);
        let col = col_1based.saturating_sub(1);
        let end_col = line_utf16_len(source, line);
        return vec![make_lsp_diagnostic(
            line,
            col,
            end_col,
            1,
            "AX002",
            &type_err.message,
        )];
    }

    Vec::new()
}

/// Full verification diagnostics (including Z3 SMT proofs) for `didSave`.
fn full_z3_diagnostics(source: &str) -> Vec<Value> {
    let reports = diagnose_source(source);
    let mut diagnostics = Vec::new();
    for report in &reports {
        if let Some(diag) = report_to_lsp_diagnostic(source, report) {
            diagnostics.push(diag);
        }
    }
    diagnostics
}

fn report_to_lsp_diagnostic(source: &str, report: &DiagnosticReport) -> Option<Value> {
    let (severity, code) = if report.status == DiagnosticStatus::Sampled {
        (2, "AX008")
    } else {
        let rule_id = rule_id_for_status(report.status, report.has_contracts, false)?;
        (1, rule_id)
    };

    let (line_1based, col_1based) = if report.status == DiagnosticStatus::ParseError {
        parse_module(source)
            .err()
            .map_or((1, 1), |err| (err.line.max(1), err.column.max(1)))
    } else if let Some(name) = report.function_name.as_deref() {
        find_function_declaration_line(source, name).unwrap_or((1, 1))
    } else {
        (1, 1)
    };

    let line = line_1based.saturating_sub(1);
    let col = col_1based.saturating_sub(1);
    let end_col = line_utf16_len(source, line).max(col + 1);
    let message = format_diagnostic_message(report, false);
    Some(make_lsp_diagnostic(
        line, col, end_col, severity, code, &message,
    ))
}

fn handle_hover(state: &LspState, params: Option<&Value>) -> Option<Value> {
    let p = params?;
    let uri = p.get("textDocument")?.get("uri")?.as_str()?;
    let line = p.get("position")?.get("line")?.as_u64()? as usize;
    let character = p.get("position")?.get("character")?.as_u64()? as usize;
    let text = state.documents.get(uri)?;
    let word = extract_word_at(text, line, character)?;
    let module = parse_module(text).ok()?;
    let markdown = build_hover_markdown(&module, &word)?;
    Some(json!({
        "contents": {
            "kind": "markdown",
            "value": markdown,
        }
    }))
}

fn handle_formatting(state: &LspState, params: Option<&Value>) -> Option<Value> {
    let uri = params?.get("textDocument")?.get("uri")?.as_str()?;
    let text = state.documents.get(uri)?;
    let formatted = format_source(text).ok()?;
    let (end_line, end_char) = document_end_position(text);
    Some(json!([{
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": end_line, "character": end_char },
        },
        "newText": formatted,
    }]))
}

fn make_lsp_range(line_0: usize, start_col_0: usize, end_col_0: usize) -> Value {
    json!({
        "start": { "line": line_0, "character": start_col_0 },
        "end": { "line": line_0, "character": end_col_0.max(start_col_0) },
    })
}

fn find_decl_line_col(source: &str, prefixes: &[&str], name: &str) -> Option<(usize, usize)> {
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        for prefix in prefixes {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                if let Some(after) = rest.strip_prefix(name) {
                    let boundary = after.is_empty()
                        || after
                            .chars()
                            .next()
                            .is_some_and(|c| !c.is_ascii_alphanumeric() && c != '_');
                    if boundary {
                        return Some((idx, leading + prefix.len()));
                    }
                }
            }
        }
    }
    None
}

fn find_type_declaration_pos(source: &str, name: &str) -> Option<(usize, usize)> {
    find_decl_line_col(source, &["type "], name)
}

fn find_effect_declaration_pos(source: &str, name: &str) -> Option<(usize, usize)> {
    find_decl_line_col(source, &["effect "], name)
}

fn find_function_declaration_pos(source: &str, name: &str) -> Option<(usize, usize)> {
    find_function_declaration_line(source, name)
        .map(|(line, col)| (line.saturating_sub(1), col.saturating_sub(1)))
}

fn find_member_pos_after(source: &str, start_line: usize, name: &str) -> Option<(usize, usize)> {
    for (idx, line) in source.lines().enumerate().skip(start_line) {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();
        if idx > start_line
            && (trimmed.starts_with("type ")
                || trimmed.starts_with("fn ")
                || trimmed.starts_with("ghost fn ")
                || trimmed.starts_with("effect "))
        {
            break;
        }
        for prefix in ["", "| ", "fn "] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                if let Some(after) = rest.strip_prefix(name) {
                    let boundary = after.is_empty()
                        || after
                            .chars()
                            .next()
                            .is_some_and(|c| c == ':' || c == '(' || c.is_whitespace() || c == ',');
                    if boundary {
                        return Some((idx, leading + prefix.len()));
                    }
                }
            }
        }
    }
    None
}

fn find_enclosing_function<'a>(
    source: &str,
    module: &'a Module,
    line_0: usize,
) -> Option<(&'a FunctionDecl, usize)> {
    let mut best: Option<(&FunctionDecl, usize)> = None;
    for func in &module.functions {
        if let Some((decl_line, _)) = find_function_declaration_pos(source, &func.name) {
            if decl_line <= line_0 && best.is_none_or(|(_, b_line)| decl_line >= b_line) {
                best = Some((func, decl_line));
            }
        }
    }
    best
}

fn handle_definition(state: &LspState, params: Option<&Value>) -> Option<Value> {
    let p = params?;
    let uri = p.get("textDocument")?.get("uri")?.as_str()?;
    let line = p.get("position")?.get("line")?.as_u64()? as usize;
    let character = p.get("position")?.get("character")?.as_u64()? as usize;
    let text = state.documents.get(uri)?;
    let word = extract_word_at(text, line, character)?;
    let module = parse_module(text).ok()?;

    let pos = if let Some((l, c)) = find_function_declaration_pos(text, &word)
        .filter(|_| module.functions.iter().any(|f| f.name == word))
    {
        Some((l, c))
    } else if let Some((l, c)) = find_type_declaration_pos(text, &word).filter(|_| {
        module.types.iter().any(|t| match t {
            TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name == &word,
        })
    }) {
        Some((l, c))
    } else if let Some((l, c)) = find_effect_declaration_pos(text, &word)
        .filter(|_| module.effects.iter().any(|e| e.name == word))
    {
        Some((l, c))
    } else {
        // Check parameters inside enclosing function.
        let mut found = None;
        if let Some((func, decl_line)) = find_enclosing_function(text, &module, line) {
            if func.params.iter().any(|param| param.name == word) {
                if let Some(decl_text) = text.lines().nth(decl_line) {
                    if let Some(offset) = decl_text.find(&word) {
                        found = Some((decl_line, offset));
                    }
                }
            }
        }
        // Check record fields & enum variants.
        if found.is_none() {
            for ty in &module.types {
                let (ty_name, is_member) = match ty {
                    TypeDef::Record { name, fields, .. } => {
                        (name.as_str(), fields.iter().any(|f| f.name == word))
                    }
                    TypeDef::Enum { name, variants } => {
                        (name.as_str(), variants.iter().any(|v| v.name == word))
                    }
                };
                if is_member {
                    if let Some((ty_line, _)) = find_type_declaration_pos(text, ty_name) {
                        found = find_member_pos_after(text, ty_line, &word);
                        if found.is_some() {
                            break;
                        }
                    }
                }
            }
        }
        found
    };

    let (target_line, target_col) = pos?;
    Some(json!({
        "uri": uri,
        "range": make_lsp_range(target_line, target_col, target_col + word.len()),
    }))
}

fn line_prefix_utf16(text: &str, line_0: usize, utf16_col: usize) -> Option<String> {
    let line = text.lines().nth(line_0)?;
    let mut cur_utf16 = 0usize;
    let mut end_byte = line.len();
    for (idx, ch) in line.char_indices() {
        if cur_utf16 >= utf16_col {
            end_byte = idx;
            break;
        }
        cur_utf16 += ch.len_utf16();
    }
    Some(line[..end_byte].to_owned())
}

fn parse_module_for_completion(text: &str, line_0: usize, utf16_col: usize) -> Option<Module> {
    if let Ok(module) = parse_module(text) {
        return Some(module);
    }
    // Strip the incomplete trailing `.` at the cursor so mid-edit `ident.` parses cleanly.
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = lines.get_mut(line_0)?;
    let mut cur_utf16 = 0usize;
    let mut end_byte = line.len();
    for (idx, ch) in line.char_indices() {
        if cur_utf16 >= utf16_col {
            end_byte = idx;
            break;
        }
        cur_utf16 += ch.len_utf16();
    }
    let before = line[..end_byte].trim_end();
    if let Some(without_dot) = before.strip_suffix('.') {
        let mut rebuilt = String::with_capacity(without_dot.len() + (line.len() - end_byte));
        rebuilt.push_str(without_dot);
        rebuilt.push_str(&line[end_byte..]);
        *line = rebuilt;
        let candidate = lines.join("\n");
        if let Ok(module) = parse_module(&candidate) {
            return Some(module);
        }
    }
    None
}

fn trailing_ident(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    let end = bytes.len();
    let mut start = end;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    if start == end {
        None
    } else {
        Some(&s[start..end])
    }
}

fn handle_completion(state: &LspState, params: Option<&Value>) -> Value {
    let Some(p) = params else {
        return json!([]);
    };
    let Some(uri) = p
        .get("textDocument")
        .and_then(|d| d.get("uri"))
        .and_then(Value::as_str)
    else {
        return json!([]);
    };
    let Some(line) = p
        .get("position")
        .and_then(|pos| pos.get("line"))
        .and_then(Value::as_u64)
    else {
        return json!([]);
    };
    let Some(character) = p
        .get("position")
        .and_then(|pos| pos.get("character"))
        .and_then(Value::as_u64)
    else {
        return json!([]);
    };
    let Some(text) = state.documents.get(uri) else {
        return json!([]);
    };
    let line = line as usize;
    let character = character as usize;
    let prefix = line_prefix_utf16(text, line, character).unwrap_or_default();
    let module = parse_module_for_completion(text, line, character);

    let mut items = Vec::new();

    if let Some(before_dot) = prefix.trim_end().strip_suffix('.') {
        let ident = trailing_ident(before_dot.trim_end());
        if let (Some(ident), Some(module)) = (ident, module.as_ref()) {
            // Check if ident is an enum name (Enum.Variant) or effect name.
            if let Some(TypeDef::Enum { variants, .. }) = module.types.iter().find(|t| match t {
                TypeDef::Enum { name, .. } => name == ident,
                _ => false,
            }) {
                for v in variants {
                    items.push(json!({
                        "label": v.name,
                        "kind": 20, // EnumMember
                        "detail": if v.fields.is_empty() {
                            ident.to_owned()
                        } else {
                            let f: Vec<String> = v
                                .fields
                                .iter()
                                .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                                .collect();
                            format!("{ident}.{}({})", v.name, f.join(", "))
                        }
                    }));
                }
                return json!(items);
            }

            if let Some(eff) = module.effects.iter().find(|e| e.name == ident) {
                for op in &eff.operations {
                    items.push(json!({
                        "label": op.name,
                        "kind": 2, // Method
                        "detail": format!("-> {}", format_type(&op.return_type)),
                    }));
                }
                return json!(items);
            }

            // Otherwise resolve ident as param or `result` in enclosing function.
            let target_ty = find_enclosing_function(text, module, line).and_then(|(func, _)| {
                if ident == "result" {
                    Some(&func.return_type)
                } else {
                    func.params.iter().find(|p| p.name == ident).map(|p| &p.ty)
                }
            });

            if let Some(Type::Custom(ty_name)) = target_ty {
                if let Some(TypeDef::Record { fields, .. }) =
                    module.types.iter().find(|t| match t {
                        TypeDef::Record { name, .. } => name == ty_name,
                        _ => false,
                    })
                {
                    for f in fields {
                        items.push(json!({
                            "label": f.name,
                            "kind": 5, // Field
                            "detail": format_type(&f.ty),
                        }));
                    }
                    return json!(items);
                }
            }
        }
        return json!(items);
    }

    if let Some(module) = module.as_ref() {
        for func in &module.functions {
            let params_str: Vec<String> = func
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                .collect();
            items.push(json!({
                "label": func.name,
                "kind": 3, // Function
                "detail": format!("({}) -> {}", params_str.join(", "), format_type(&func.return_type)),
            }));
        }
        for ty in &module.types {
            match ty {
                TypeDef::Record { name, .. } => items.push(json!({
                    "label": name,
                    "kind": 22, // Struct
                    "detail": "record",
                })),
                TypeDef::Enum { name, .. } => items.push(json!({
                    "label": name,
                    "kind": 13, // Enum
                    "detail": "enum",
                })),
            }
        }
        for eff in &module.effects {
            items.push(json!({
                "label": eff.name,
                "kind": 8, // Interface
                "detail": "effect",
            }));
        }
        if let Some((func, _)) = find_enclosing_function(text, module, line) {
            for param in &func.params {
                items.push(json!({
                    "label": param.name,
                    "kind": 6, // Variable
                    "detail": format_type(&param.ty),
                }));
            }
        }
    }

    for kw in [
        "fn",
        "ghost",
        "type",
        "effect",
        "requires",
        "ensures",
        "invariant",
        "with",
        "match",
        "if",
        "else",
        "let",
        "import",
        "true",
        "false",
        "result",
        "is",
    ] {
        items.push(json!({
            "label": kw,
            "kind": 14, // Keyword
        }));
    }

    json!(items)
}

fn handle_document_symbol(state: &LspState, params: Option<&Value>) -> Value {
    let Some(uri) = params
        .and_then(|p| p.get("textDocument"))
        .and_then(|d| d.get("uri"))
        .and_then(Value::as_str)
    else {
        return json!([]);
    };
    let Some(text) = state.documents.get(uri) else {
        return json!([]);
    };
    let Ok(module) = parse_module(text) else {
        return json!([]);
    };

    let mut symbols = Vec::new();

    for ty in &module.types {
        match ty {
            TypeDef::Record { name, fields, .. } => {
                let (line, col) = find_type_declaration_pos(text, name).unwrap_or((0, 0));
                let children: Vec<Value> = fields
                    .iter()
                    .map(|f| {
                        let (fl, fc) =
                            find_member_pos_after(text, line, &f.name).unwrap_or((line, col));
                        json!({
                            "name": f.name,
                            "detail": format_type(&f.ty),
                            "kind": 8, // Field
                            "range": make_lsp_range(fl, fc, fc + f.name.len()),
                            "selectionRange": make_lsp_range(fl, fc, fc + f.name.len()),
                        })
                    })
                    .collect();
                symbols.push(json!({
                    "name": name,
                    "kind": 23, // Struct
                    "range": make_lsp_range(line, col, col + name.len()),
                    "selectionRange": make_lsp_range(line, col, col + name.len()),
                    "children": children,
                }));
            }
            TypeDef::Enum { name, variants } => {
                let (line, col) = find_type_declaration_pos(text, name).unwrap_or((0, 0));
                let children: Vec<Value> = variants
                    .iter()
                    .map(|v| {
                        let (vl, vc) =
                            find_member_pos_after(text, line, &v.name).unwrap_or((line, col));
                        json!({
                            "name": v.name,
                            "kind": 22, // EnumMember
                            "range": make_lsp_range(vl, vc, vc + v.name.len()),
                            "selectionRange": make_lsp_range(vl, vc, vc + v.name.len()),
                        })
                    })
                    .collect();
                symbols.push(json!({
                    "name": name,
                    "kind": 10, // Enum
                    "range": make_lsp_range(line, col, col + name.len()),
                    "selectionRange": make_lsp_range(line, col, col + name.len()),
                    "children": children,
                }));
            }
        }
    }

    for eff in &module.effects {
        let (line, col) = find_effect_declaration_pos(text, &eff.name).unwrap_or((0, 0));
        let children: Vec<Value> = eff
            .operations
            .iter()
            .map(|op| {
                let (ol, oc) = find_member_pos_after(text, line, &op.name).unwrap_or((line, col));
                json!({
                    "name": op.name,
                    "detail": format!("-> {}", format_type(&op.return_type)),
                    "kind": 6, // Method
                    "range": make_lsp_range(ol, oc, oc + op.name.len()),
                    "selectionRange": make_lsp_range(ol, oc, oc + op.name.len()),
                })
            })
            .collect();
        symbols.push(json!({
            "name": eff.name,
            "kind": 11, // Interface
            "range": make_lsp_range(line, col, col + eff.name.len()),
            "selectionRange": make_lsp_range(line, col, col + eff.name.len()),
            "children": children,
        }));
    }

    for func in &module.functions {
        let (line, col) = find_function_declaration_pos(text, &func.name).unwrap_or((0, 0));
        let kw = if func.is_ghost { "ghost fn" } else { "fn" };
        symbols.push(json!({
            "name": func.name,
            "detail": format!("{kw} -> {}", format_type(&func.return_type)),
            "kind": 12, // Function
            "range": make_lsp_range(line, col, col + func.name.len()),
            "selectionRange": make_lsp_range(line, col, col + func.name.len()),
        }));
    }

    json!(symbols)
}

fn document_end_position(text: &str) -> (usize, usize) {
    let mut line = 0usize;
    let mut last_line_start = 0usize;
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            line += 1;
            last_line_start = idx + 1;
        }
    }
    let character = text[last_line_start..].encode_utf16().count();
    (line, character)
}

fn extract_word_at(text: &str, line_0based: usize, utf16_col: usize) -> Option<String> {
    let line = text.lines().nth(line_0based)?;
    let mut cur_utf16 = 0usize;
    let mut byte_idx = line.len();
    for (idx, ch) in line.char_indices() {
        let width = ch.len_utf16();
        if cur_utf16 + width > utf16_col {
            byte_idx = idx;
            break;
        }
        cur_utf16 += width;
    }

    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = line.as_bytes();
    if bytes.is_empty() {
        return None;
    }

    let mut pos = byte_idx.min(bytes.len());
    if pos == bytes.len() || !is_ident(bytes[pos]) {
        if pos > 0 && is_ident(bytes[pos - 1]) {
            pos -= 1;
        } else {
            return None;
        }
    }

    let mut start = pos;
    while start > 0 && is_ident(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = pos + 1;
    while end < bytes.len() && is_ident(bytes[end]) {
        end += 1;
    }
    Some(line[start..end].to_owned())
}

fn build_hover_markdown(module: &Module, word: &str) -> Option<String> {
    if let Some(func) = module.functions.iter().find(|f| f.name == word) {
        return Some(format_function_hover(func));
    }
    if let Some(ty) = module.types.iter().find(|t| match t {
        TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name == word,
    }) {
        return Some(format_type_hover(ty));
    }
    if let Some(eff) = module.effects.iter().find(|e| e.name == word) {
        let mut out = format!("```axiom\neffect {} {{\n", eff.name);
        for op in &eff.operations {
            let params: Vec<String> = op
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                .collect();
            out.push_str(&format!(
                "    fn {}({}): {}\n",
                op.name,
                params.join(", "),
                format_type(&op.return_type)
            ));
        }
        out.push_str("}\n```");
        return Some(out);
    }
    None
}

fn format_function_hover(func: &FunctionDecl) -> String {
    let kw = if func.is_ghost { "ghost fn" } else { "fn" };
    let params: Vec<String> = func
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
        .collect();
    let mut out = format!(
        "```axiom\n{kw} {}({}) -> {}",
        func.name,
        params.join(", "),
        format_type(&func.return_type)
    );
    if !func.effects.is_empty() {
        out.push_str(&format!("\n    with [{}]", func.effects.join(", ")));
    }
    if !func.requires.is_empty() {
        out.push_str("\n    requires {");
        for clause in &func.requires {
            out.push_str(&format!("\n        {},", format_expr(clause)));
        }
        out.push_str("\n    }");
    }
    if !func.ensures.is_empty() {
        out.push_str("\n    ensures {");
        for clause in &func.ensures {
            out.push_str(&format!("\n        {},", format_expr(clause)));
        }
        out.push_str("\n    }");
    }
    out.push_str("\n```");
    out
}

fn format_type_hover(ty: &TypeDef) -> String {
    let mut out = String::from("```axiom\n");
    match ty {
        TypeDef::Record {
            name,
            fields,
            invariants,
        } => {
            out.push_str(&format!("type {name} = {{\n"));
            for field in fields {
                out.push_str(&format!(
                    "    {}: {},\n",
                    field.name,
                    format_type(&field.ty)
                ));
            }
            out.push('}');
            if !invariants.is_empty() {
                out.push_str(" invariant {");
                for clause in invariants {
                    out.push_str(&format!("\n    {},", format_expr(clause)));
                }
                out.push_str("\n}");
            }
        }
        TypeDef::Enum { name, variants } => {
            out.push_str(&format!("type {name} ="));
            for variant in variants {
                if variant.fields.is_empty() {
                    out.push_str(&format!("\n    | {}", variant.name));
                } else {
                    let fields: Vec<String> = variant
                        .fields
                        .iter()
                        .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                        .collect();
                    out.push_str(&format!("\n    | {}({})", variant.name, fields.join(", ")));
                }
            }
        }
    }
    out.push_str("\n```");
    out
}

fn format_type(ty: &Type) -> String {
    match ty {
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "Bool".into(),
        Type::String => "String".into(),
        Type::Unit => "()".into(),
        Type::Custom(name) => name.clone(),
    }
}

fn format_expr(expr: &Expr) -> String {
    match expr {
        Expr::Literal(lit) => match lit {
            Literal::Int(v) => v.to_string(),
            Literal::Float(v) if v.fract() == 0.0 => format!("{v:.1}"),
            Literal::Float(v) => v.to_string(),
            Literal::Decimal(micros) => {
                let whole = micros / 1_000_000;
                let frac = (micros % 1_000_000).abs();
                format!("{whole}.{frac:06}d")
            }
            Literal::Bool(v) => v.to_string(),
            Literal::String(v) => serde_json::to_string(v).unwrap_or_else(|_| format!("\"{v}\"")),
            Literal::Unit => "()".into(),
        },
        Expr::Ident(name) => name.clone(),
        Expr::Hole(id) => format!("?{id}"),
        Expr::BinaryOp { left, op, right } => {
            let op_str = match op {
                BinaryOperator::Add => "+",
                BinaryOperator::Subtract => "-",
                BinaryOperator::Multiply => "*",
                BinaryOperator::Divide => "/",
                BinaryOperator::Modulo => "%",
                BinaryOperator::GreaterThan => ">",
                BinaryOperator::GreaterThanOrEqual => ">=",
                BinaryOperator::LessThan => "<",
                BinaryOperator::LessThanOrEqual => "<=",
                BinaryOperator::Equal => "==",
                BinaryOperator::NotEqual => "!=",
                BinaryOperator::Is => "is",
                BinaryOperator::And => "&&",
                BinaryOperator::Or => "||",
                BinaryOperator::Implies => "=>",
            };
            format!("{} {op_str} {}", format_expr(left), format_expr(right))
        }
        Expr::UnaryOp { op, operand } => {
            let op_str = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            format!("{op_str}{}", format_expr(operand))
        }
        Expr::Let { name, value } => format!("let {name} = {}", format_expr(value)),
        Expr::Block { statements, tail } => {
            let mut parts: Vec<String> = statements.iter().map(format_expr).collect();
            if let Some(tail) = tail {
                parts.push(format_expr(tail));
            }
            format!("{{ {} }}", parts.join("; "))
        }
        Expr::Call { callee, args } => format!(
            "{}({})",
            format_expr(callee),
            args.iter().map(format_expr).collect::<Vec<_>>().join(", ")
        ),
        Expr::FieldAccess { target, field } => format!("{}.{field}", format_expr(target)),
        Expr::RecordInit { ty_name, fields } => format!(
            "{} {{ {} }}",
            ty_name.as_deref().unwrap_or(""),
            fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", format_expr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::RecordUpdate { base, updates } => format!(
            "{{ ...{}, {} }}",
            format_expr(base),
            updates
                .iter()
                .map(|(k, v)| format!("{k}: {}", format_expr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::Match { target, arms } => {
            let arms_str: Vec<String> = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{} => {}",
                        format_pattern(&arm.pattern),
                        format_expr(&arm.body)
                    )
                })
                .collect();
            format!(
                "match {} {{ {} }}",
                format_expr(target),
                arms_str.join(", ")
            )
        }
        Expr::Raw(raw) => raw.clone(),
    }
}

fn format_pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Wildcard => "_".into(),
        Pattern::Literal(lit) => format_expr(&Expr::Literal(lit.clone())),
        Pattern::Ident(name) => name.clone(),
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let head = match enum_name {
                Some(e) => format!("{e}.{variant_name}"),
                None => variant_name.clone(),
            };
            if fields.is_empty() {
                head
            } else {
                let inner: Vec<String> = fields.iter().map(format_pattern).collect();
                format!("{head}({})", inner.join(", "))
            }
        }
    }
}
