//! Zero-dependency JSON-RPC 2.0 Language Server for Axiom over stdio.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, UnaryOperator,
};
use axiom_diagnostics::typecheck::check_module_types_skip_holes;
use axiom_diagnostics::{DiagnosticReport, DiagnosticStatus, EditorDiagnostics};
use axiom_effects::{check_module_effects, EffectError};
use axiom_hole_extractor::extract_holes;
use axiom_parser::{
    load_module_with_imports_from_source, parse_file_with_imports, parse_module, LoadError,
    ParsedFile,
};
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
                        state.editors.remove(uri);
                        state.bump_generation(uri);
                        state.documents.insert(uri.to_owned(), text.to_owned());
                        let diagnostics = state.static_update(uri, text);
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
                        let diagnostics = state.static_update(uri, text);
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
                            state.reap_finished_verifications();
                            let mut saves = vec![(uri.to_owned(), text)];
                            if let Some(path) = uri_to_file_path(uri) {
                                let path = canonical_like_path(&path);
                                for (root, files) in &state.imports {
                                    if root != uri && files.contains(&path) {
                                        if let Some(text) = state.documents.get(root) {
                                            saves.push((root.clone(), text.clone()));
                                        }
                                    }
                                }
                            }
                            for (root, source) in saves {
                                state.save(&root, &source, Arc::clone(&writer));
                            }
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
                    state.doc_generations.remove(uri);
                    state.imports.remove(uri);
                    state.editors.remove(uri);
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
    imports: HashMap<String, Vec<PathBuf>>,
    editors: HashMap<String, Arc<Mutex<EditorDiagnostics>>>,
    pending_verifications: Vec<JoinHandle<()>>,
    shutdown_received: bool,
}

impl LspState {
    fn load(&mut self, uri: &str, source: &str) -> Result<Module, Value> {
        match load_lsp_module(uri, source) {
            Ok((module, paths)) => {
                if self.imports.get(uri) != Some(&paths) {
                    self.editors.remove(uri);
                }
                self.imports.insert(uri.into(), paths);
                Ok(module)
            }
            Err(err) => {
                self.editors.remove(uri);
                Err(load_error_to_lsp_diagnostic(uri, source, &err))
            }
        }
    }

    fn static_update(&mut self, uri: &str, source: &str) -> Vec<Value> {
        match self.load(uri, source) {
            Ok(module) => fast_static_diagnostics(&module, source),
            Err(err) => vec![err],
        }
    }

    fn save<W: Write + Send + 'static>(&mut self, uri: &str, source: &str, writer: Arc<Mutex<W>>) {
        let (generation, expected) = self.bump_generation(uri);
        let loaded = self.load(uri, source);
        let editor = Arc::clone(self.editors.entry(uri.into()).or_default());
        let source = source.to_owned();
        let uri = uri.to_owned();
        self.pending_verifications.push(thread::spawn(move || {
            let mut cache = editor.lock().unwrap_or_else(|e| e.into_inner());
            if generation.load(Ordering::SeqCst) != expected {
                return;
            }
            let diagnostics = match loaded {
                Ok(module) => save_diagnostics(&mut cache, &module, &source).0,
                Err(err) => vec![err],
            };
            drop(cache);
            // Check while holding the same lock as static and close publications.
            let mut output = writer.lock().unwrap_or_else(|e| e.into_inner());
            if generation.load(Ordering::SeqCst) == expected {
                let _ = publish_diagnostics(&mut *output, &uri, diagnostics);
            }
        }));
    }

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

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn percent_encode_uri_path(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        let is_safe = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'/'
                    | b':'
                    | b'@'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
            );
        if is_safe {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn uri_to_file_path(uri: &str) -> Option<PathBuf> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    let raw_path = if rest.starts_with('/') {
        rest
    } else {
        let after_host = rest.strip_prefix("localhost")?;
        if after_host.starts_with('/') {
            after_host
        } else {
            return None;
        }
    };

    let decoded = percent_decode(raw_path)?;
    let bytes = decoded.as_bytes();
    let is_windows_drive = bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/');
    if is_windows_drive {
        let drive_path = &decoded[1..];
        if cfg!(windows) {
            Some(PathBuf::from(drive_path.replace('/', "\\")))
        } else {
            Some(PathBuf::from(drive_path))
        }
    } else {
        Some(PathBuf::from(decoded))
    }
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let (is_unc, stripped) = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        (false, rest)
    } else if let Some(rest) = raw.strip_prefix("//?/UNC/") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        (false, rest)
    } else {
        (false, raw.as_ref())
    };
    let normalized = stripped.replace('\\', "/");
    let encoded = percent_encode_uri_path(&normalized);
    if is_unc || encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn canonical_like_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (
        path.parent().filter(|p| !p.as_os_str().is_empty()),
        path.file_name(),
    ) {
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            return canon_parent.join(name);
        }
    }
    path.to_path_buf()
}

fn load_lsp_module(uri: &str, text: &str) -> Result<(Module, Vec<PathBuf>), LoadError> {
    if let Some(path) = uri_to_file_path(uri) {
        if path.parent().is_some_and(Path::is_dir) {
            return load_module_with_imports_from_source(&path, text);
        }
    }
    let module = parse_module(text).map_err(|error| LoadError::Parse {
        path: uri_to_file_path(uri).unwrap_or_else(|| PathBuf::from(uri)),
        error,
    })?;
    Ok((module, Vec::new()))
}

fn load_error_to_lsp_diagnostic(uri: &str, source: &str, err: &LoadError) -> Value {
    let (line, col) = match err {
        LoadError::Parse { path, error } => {
            let is_current = uri_to_file_path(uri)
                .map(|entry| canonical_like_path(&entry) == canonical_like_path(path))
                .unwrap_or(true);
            if is_current {
                (error.line.saturating_sub(1), error.column.saturating_sub(1))
            } else {
                (0, 0)
            }
        }
        LoadError::PathTraversal { .. }
        | LoadError::CircularImport { .. }
        | LoadError::Io { .. } => (0, 0),
    };
    let end_col = line_utf16_len(source, line).max(col + 1);
    make_lsp_diagnostic(line, col, end_col, 1, "AX001", &err.to_string())
}

/// Fast static diagnostics for `didOpen` / `didChange` (parse, effects, unresolved holes, typecheck — no Z3).
fn fast_static_diagnostics(module: &Module, source: &str) -> Vec<Value> {
    if let Err(eff_err) = check_module_effects(module) {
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

    let mut diagnostics = Vec::new();
    for hole in extract_holes(module) {
        let (line_1based, col_1based) =
            find_function_declaration_line(source, &hole.target_function).unwrap_or((1, 1));
        let line = line_1based.saturating_sub(1);
        let col = col_1based.saturating_sub(1);
        let end_col = line_utf16_len(source, line);
        diagnostics.push(make_lsp_diagnostic(
            line,
            col,
            end_col,
            1,
            "AX004",
            &format!("Implementation hole `?{}` is unresolved.", hole.hole_id),
        ));
    }

    if let Err(type_err) = check_module_types_skip_holes(module) {
        let (line, col) = find_function_declaration_pos(source, &type_err.function_name)
            .or_else(|| find_type_declaration_pos(source, &type_err.function_name))
            .or_else(|| find_effect_declaration_pos(source, &type_err.function_name))
            .unwrap_or((0, 0));
        let end_col = line_utf16_len(source, line);
        diagnostics.push(make_lsp_diagnostic(
            line,
            col,
            end_col,
            1,
            "AX002",
            &type_err.message,
        ));
    }

    diagnostics
}

fn save_diagnostics(
    cache: &mut EditorDiagnostics,
    module: &Module,
    source: &str,
) -> (Vec<Value>, usize) {
    let (reports, verified) = cache.update(module, axiom_db::CURRENT_VERIFICATION_PROFILE);
    (
        reports
            .iter()
            .filter_map(|r| report_to_lsp_diagnostic(source, r))
            .collect(),
        verified,
    )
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
    let (module, _) = load_lsp_module(uri, text).ok()?;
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

fn find_symbol_pos_in_source(
    source: &str,
    module: &Module,
    word: &str,
    enclosing_line: Option<usize>,
) -> Option<(usize, usize)> {
    if let Some((l, c)) = find_function_declaration_pos(source, word)
        .filter(|_| module.functions.iter().any(|f| f.name == word))
    {
        return Some((l, c));
    }
    if let Some((l, c)) = find_type_declaration_pos(source, word).filter(|_| {
        module.types.iter().any(|t| match t {
            TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name == word,
        })
    }) {
        return Some((l, c));
    }
    if let Some((l, c)) = find_effect_declaration_pos(source, word)
        .filter(|_| module.effects.iter().any(|e| e.name == word))
    {
        return Some((l, c));
    }
    // Check parameters inside enclosing function (only meaningful for the current buffer).
    if let Some(line) = enclosing_line {
        if let Some((func, decl_line)) = find_enclosing_function(source, module, line) {
            if func.params.iter().any(|param| param.name == word) {
                if let Some(decl_text) = source.lines().nth(decl_line) {
                    if let Some(offset) = decl_text.find(word) {
                        return Some((decl_line, offset));
                    }
                }
            }
        }
    }
    // Check record fields & enum variants.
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
            if let Some((ty_line, _)) = find_type_declaration_pos(source, ty_name) {
                if let Some(pos) = find_member_pos_after(source, ty_line, word) {
                    return Some(pos);
                }
            }
        }
    }
    None
}

fn is_disallowed_import_path(import_path: &str) -> bool {
    if import_path.starts_with('/') || import_path.starts_with('\\') {
        return true;
    }
    let bytes = import_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    let p = Path::new(import_path);
    if p.is_absolute() {
        return true;
    }
    p.components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
}

fn resolve_import_path(uri: &str, import_path: &str) -> Option<PathBuf> {
    if is_disallowed_import_path(import_path) {
        return None;
    }
    let entry_path = uri_to_file_path(uri)?;
    let canonical_entry = canonical_like_path(&entry_path);
    let root_dir = canonical_entry.parent()?;
    let candidate = root_dir.join(import_path);
    let canonical_import = fs::canonicalize(&candidate).ok()?;
    if !canonical_import.starts_with(root_dir) {
        return None;
    }
    Some(canonical_import)
}

fn resolve_alias_targets(uri: &str, local_parsed: &ParsedFile) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for imp in &local_parsed.imports {
        if let Some(ref alias) = imp.alias {
            if let Some(path) = resolve_import_path(uri, &imp.path) {
                map.insert(alias.clone(), path);
            }
        }
    }
    map
}

fn extract_qualified_context_at(
    text: &str,
    line_0based: usize,
    utf16_col: usize,
) -> Option<(Vec<String>, String)> {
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
    let word = line[start..end].to_owned();

    let mut prefixes_rev = Vec::new();
    let mut scan = start;
    while scan > 0 && bytes[scan - 1] == b'.' {
        let seg_end = scan - 1;
        let mut seg_start = seg_end;
        while seg_start > 0 && is_ident(bytes[seg_start - 1]) {
            seg_start -= 1;
        }
        if seg_start == seg_end {
            break;
        }
        prefixes_rev.push(line[seg_start..seg_end].to_owned());
        scan = seg_start;
    }
    prefixes_rev.reverse();
    Some((prefixes_rev, word))
}

fn find_qualified_member_in_source(
    source: &str,
    module: &Module,
    owner_name: &str,
    member_name: &str,
) -> Option<(usize, usize)> {
    if let Some(ty) = module.types.iter().find(|t| match t {
        TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name == owner_name,
    }) {
        let has_member = match ty {
            TypeDef::Record { fields, .. } => fields.iter().any(|f| f.name == member_name),
            TypeDef::Enum { variants, .. } => variants.iter().any(|v| v.name == member_name),
        };
        if has_member {
            if let Some((owner_line, _)) = find_type_declaration_pos(source, owner_name) {
                return find_member_pos_after(source, owner_line, member_name);
            }
        }
    }
    if let Some(eff) = module.effects.iter().find(|e| e.name == owner_name) {
        if eff.operations.iter().any(|op| op.name == member_name) {
            if let Some((owner_line, _)) = find_effect_declaration_pos(source, owner_name) {
                return find_member_pos_after(source, owner_line, member_name);
            }
        }
    }
    None
}

fn handle_definition(state: &LspState, params: Option<&Value>) -> Option<Value> {
    let p = params?;
    let uri = p.get("textDocument")?.get("uri")?.as_str()?;
    let line = p.get("position")?.get("line")?.as_u64()? as usize;
    let character = p.get("position")?.get("character")?.as_u64()? as usize;
    let text = state.documents.get(uri)?;
    let (prefixes, word) = extract_qualified_context_at(text, line, character)?;
    let local_parsed = parse_file_with_imports(text).ok()?;
    let alias_targets = resolve_alias_targets(uri, &local_parsed);

    if prefixes.is_empty() {
        if let Some(target_path) = alias_targets.get(&word) {
            return Some(json!({
                "uri": path_to_file_uri(target_path),
                "range": make_lsp_range(0, 0, 0),
            }));
        }
    } else if let Some(target_path) = alias_targets.get(&prefixes[0]) {
        let dep_source = fs::read_to_string(target_path).ok()?;
        let dep_parsed = parse_file_with_imports(&dep_source).ok()?;
        let pos = if prefixes.len() == 2 {
            find_qualified_member_in_source(&dep_source, &dep_parsed.module, &prefixes[1], &word)
        } else if prefixes.len() == 1 {
            find_symbol_pos_in_source(&dep_source, &dep_parsed.module, &word, None)
        } else {
            None
        };
        let (target_line, target_col) = pos?;
        return Some(json!({
            "uri": path_to_file_uri(target_path),
            "range": make_lsp_range(target_line, target_col, target_col + word.len()),
        }));
    }

    let (_merged_module, loaded_paths) = load_lsp_module(uri, text).ok()?;

    if let Some((target_line, target_col)) =
        find_symbol_pos_in_source(text, &local_parsed.module, &word, Some(line))
    {
        return Some(json!({
            "uri": uri,
            "range": make_lsp_range(target_line, target_col, target_col + word.len()),
        }));
    }

    let current_canonical = uri_to_file_path(uri).map(|path| canonical_like_path(&path));
    for dep_path in &loaded_paths {
        if current_canonical
            .as_ref()
            .is_some_and(|cur| cur == dep_path)
        {
            continue;
        }
        let Ok(dep_source) = fs::read_to_string(dep_path) else {
            continue;
        };
        let Ok(dep_parsed) = parse_file_with_imports(&dep_source) else {
            continue;
        };
        if let Some((target_line, target_col)) =
            find_symbol_pos_in_source(&dep_source, &dep_parsed.module, &word, None)
        {
            return Some(json!({
                "uri": path_to_file_uri(dep_path),
                "range": make_lsp_range(target_line, target_col, target_col + word.len()),
            }));
        }
    }

    None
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

fn load_module_for_completion(
    uri: &str,
    text: &str,
    line_0: usize,
    utf16_col: usize,
) -> Option<Module> {
    if let Ok((module, _)) = load_lsp_module(uri, text) {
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
        if let Ok((module, _)) = load_lsp_module(uri, &candidate) {
            return Some(module);
        }
    }
    None
}

fn parse_local_for_completion(text: &str, line_0: usize, utf16_col: usize) -> Option<ParsedFile> {
    if let Ok(parsed) = parse_file_with_imports(text) {
        return Some(parsed);
    }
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
        if let Ok(parsed) = parse_file_with_imports(&candidate) {
            return Some(parsed);
        }
    }
    None
}

fn scan_imports_fallback(text: &str) -> Vec<axiom_parser::ImportDecl> {
    let mut imports = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("import ") {
            if let Ok(parsed) = parse_file_with_imports(trimmed) {
                imports.extend(parsed.imports);
            }
        }
    }
    imports
}

fn trailing_ident_chain(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut pos = bytes.len();
    let mut parts_rev = Vec::new();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    loop {
        let end = pos;
        while pos > 0 && is_ident(bytes[pos - 1]) {
            pos -= 1;
        }
        if pos == end {
            break;
        }
        parts_rev.push(s[pos..end].to_owned());
        if pos > 0 && bytes[pos - 1] == b'.' {
            pos -= 1;
            continue;
        }
        break;
    }
    parts_rev.reverse();
    parts_rev
}

fn collect_unqualified_symbols(uri: &str, local_parsed: &ParsedFile) -> Module {
    let mut merged = local_parsed.module.clone();
    let Some(entry_path) = uri_to_file_path(uri) else {
        return merged;
    };
    let canonical_entry = canonical_like_path(&entry_path);
    let Some(root_dir) = canonical_entry.parent() else {
        return merged;
    };
    let mut visited = HashSet::new();
    visited.insert(canonical_entry.clone());
    let mut queue: Vec<(PathBuf, Vec<axiom_parser::ImportDecl>)> =
        vec![(canonical_entry.clone(), local_parsed.imports.clone())];
    while let Some((cur_path, imports)) = queue.pop() {
        let base_dir = cur_path.parent().unwrap_or(root_dir);
        for imp in imports {
            if imp.alias.is_some() || is_disallowed_import_path(&imp.path) {
                continue;
            }
            let Ok(canon_dep) = fs::canonicalize(base_dir.join(&imp.path)) else {
                continue;
            };
            if !canon_dep.starts_with(root_dir) || !visited.insert(canon_dep.clone()) {
                continue;
            }
            let Ok(dep_src) = fs::read_to_string(&canon_dep) else {
                continue;
            };
            let Ok(dep_parsed) = parse_file_with_imports(&dep_src) else {
                continue;
            };
            merged.types.extend(dep_parsed.module.types);
            merged.effects.extend(dep_parsed.module.effects);
            merged.functions.extend(dep_parsed.module.functions);
            queue.push((canon_dep, dep_parsed.imports));
        }
    }
    merged
}

fn push_module_member_completions(items: &mut Vec<Value>, dep_module: &Module, member: &str) {
    if let Some(TypeDef::Enum { variants, .. }) = dep_module.types.iter().find(|t| match t {
        TypeDef::Enum { name, .. } => name == member,
        _ => false,
    }) {
        for v in variants {
            items.push(json!({
                "label": v.name,
                "kind": 20, // EnumMember
                "detail": if v.fields.is_empty() {
                    member.to_owned()
                } else {
                    let f: Vec<String> = v
                        .fields
                        .iter()
                        .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                        .collect();
                    format!("{member}.{}({})", v.name, f.join(", "))
                }
            }));
        }
        return;
    }

    if let Some(eff) = dep_module.effects.iter().find(|e| e.name == member) {
        for op in &eff.operations {
            items.push(json!({
                "label": op.name,
                "kind": 2, // Method
                "detail": format!("-> {}", format_type(&op.return_type)),
            }));
        }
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
    let local_parsed = parse_local_for_completion(text, line, character);
    let imports_for_alias = local_parsed
        .as_ref()
        .map(|p| p.imports.clone())
        .unwrap_or_else(|| scan_imports_fallback(text));
    let mut alias_targets = HashMap::new();
    for imp in &imports_for_alias {
        if let Some(ref alias) = imp.alias {
            if let Some(path) = resolve_import_path(uri, &imp.path) {
                alias_targets.insert(alias.clone(), path);
            }
        }
    }

    let mut items = Vec::new();

    if let Some(before_dot) = prefix.trim_end().strip_suffix('.') {
        let chain = trailing_ident_chain(before_dot.trim_end());
        if chain.len() == 2 {
            if let Some(dep_path) = alias_targets.get(&chain[0]) {
                if let Ok(dep_src) = fs::read_to_string(dep_path) {
                    if let Ok(dep_parsed) = parse_file_with_imports(&dep_src) {
                        push_module_member_completions(&mut items, &dep_parsed.module, &chain[1]);
                    }
                }
                return json!(items);
            }
        } else if chain.len() == 1 {
            if let Some(dep_path) = alias_targets.get(&chain[0]) {
                if let Ok(dep_src) = fs::read_to_string(dep_path) {
                    if let Ok(dep_parsed) = parse_file_with_imports(&dep_src) {
                        for func in &dep_parsed.module.functions {
                            let params_str: Vec<String> = func
                                .params
                                .iter()
                                .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                                .collect();
                            items.push(json!({
                                "label": func.name,
                                "kind": 3, // Function
                                "detail": format!(
                                    "({}) -> {}",
                                    params_str.join(", "),
                                    format_type(&func.return_type)
                                ),
                            }));
                        }
                        for ty in &dep_parsed.module.types {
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
                        for eff in &dep_parsed.module.effects {
                            items.push(json!({
                                "label": eff.name,
                                "kind": 8, // Interface
                                "detail": "effect",
                            }));
                        }
                    }
                }
                return json!(items);
            }

            let module = load_module_for_completion(uri, text, line, character);
            if let Some(module) = module.as_ref() {
                let ident = chain[0].as_str();
                // Check if ident is an enum name (Enum.Variant) or effect name.
                if module.types.iter().any(|t| match t {
                    TypeDef::Enum { name, .. } => name == ident,
                    _ => false,
                }) || module.effects.iter().any(|e| e.name == ident)
                {
                    push_module_member_completions(&mut items, module, ident);
                    return json!(items);
                }

                // Otherwise resolve ident as param or `result` in enclosing function.
                let target_ty =
                    find_enclosing_function(text, module, line).and_then(|(func, _)| {
                        if ident == "result" {
                            Some(&func.return_type)
                        } else {
                            func.params.iter().find(|p| p.name == ident).map(|p| &p.ty)
                        }
                    });

                if let Some(ty) = target_ty {
                    if ty.as_list_inner().is_some() {
                        items.push(json!({
                            "label": "len",
                            "kind": 2, // Method
                            "detail": "() -> Int",
                        }));
                        return json!(items);
                    }
                    if let Type::Custom(ty_name) = ty {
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
            }
        }
        return json!(items);
    }

    // Unqualified completion: expose local + unqualified-import symbols + module aliases,
    // without leaking internal mangled names from aliased-only modules.
    if let Some(ref local) = local_parsed {
        let visible = collect_unqualified_symbols(uri, local);
        for func in &visible.functions {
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
        for ty in &visible.types {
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
        for eff in &visible.effects {
            items.push(json!({
                "label": eff.name,
                "kind": 8, // Interface
                "detail": "effect",
            }));
        }
        if let Some((func, _)) = find_enclosing_function(text, &local.module, line) {
            for param in &func.params {
                items.push(json!({
                    "label": param.name,
                    "kind": 6, // Variable
                    "detail": format_type(&param.ty),
                }));
            }
        }
    }

    let mut alias_names: Vec<&str> = alias_targets.keys().map(String::as_str).collect();
    alias_names.sort_unstable();
    for alias in alias_names {
        items.push(json!({
            "label": alias,
            "kind": 9, // Module
            "detail": "module alias",
        }));
    }

    for (name, detail) in [
        ("len", "(List<T>) -> Int"),
        ("push", "(List<T>, T) -> List<T>"),
        ("concat", "(List<T>, List<T>) -> List<T>"),
        (
            "mul_div_floor",
            "(Int | Decimal, Int, Int) -> Int | Decimal",
        ),
    ] {
        items.push(json!({
            "label": name,
            "kind": 3, // Function
            "detail": detail,
        }));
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
        "as",
        "true",
        "false",
        "result",
        "is",
        "forall",
        "exists",
        "in",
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
    let Ok(parsed) = parse_file_with_imports(text) else {
        return json!([]);
    };
    let module = parsed.module;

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
            Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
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
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let prefix = ty_name
                .as_deref()
                .map(|n| format!("{n} "))
                .unwrap_or_default();
            format!(
                "{prefix}{{ ...{}, {} }}",
                format_expr(base),
                updates
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", format_expr(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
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
        Expr::ListLit(elems) => format!(
            "[{}]",
            elems.iter().map(format_expr).collect::<Vec<_>>().join(", ")
        ),
        Expr::Index { target, index } => {
            format!("{}[{}]", format_expr(target), format_expr(index))
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => format!(
            "forall {var} in {}..{} {{ {} }}",
            format_expr(start),
            format_expr(end),
            format_expr(body)
        ),
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => format!(
            "exists {var} in {}..{} {{ {} }}",
            format_expr(start),
            format_expr(end),
            format_expr(body)
        ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_imports_update_callers_and_keep_other_errors() {
        let dir = std::env::temp_dir().join(format!("ax-save-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let import = dir.join("lib.ax");
        let root = dir.join("entry.ax");
        let uri = path_to_file_uri(&root);
        let source = r#"import "lib.ax" as Lib;
        fn mid() -> Int ensures { result == 1 } { Lib.value() }
        fn end() -> Int ensures { result == 1 } { mid() }
        fn other(x: Int,money: Decimal) -> Int requires { x == 9007199254740993, money == -1.234567d } ensures { result == 0 } { x }"#;
        fs::write(&root, source).unwrap();
        let mut editor = EditorDiagnostics::default();
        for (value, n, errors) in [(0, 4, 4), (1, 3, 1)] {
            fs::write(
                &import,
                format!("fn value() -> Int ensures {{ result == 1 }} {{ {value} }}"),
            )
            .unwrap();
            let (module, _) = load_lsp_module(&uri, source).unwrap();
            let (diags, count) = save_diagnostics(&mut editor, &module, source);
            assert_eq!(count, n, "{diags:?}");
            assert_eq!(diags.len(), errors, "{diags:?}");
            let msg = diags.last().unwrap()["message"].as_str().unwrap();
            assert!(
                msg.contains("9007199254740993 (Int)") && msg.contains("-1234567 (DecimalMicros)"),
                "{msg}"
            );
        }
        let alias = source.replace("Lib", "Other");
        let (module, _) = load_lsp_module(&uri, &alias).unwrap();
        let (diags, _) = save_diagnostics(&mut editor, &module, &alias);
        assert_eq!(diags.len(), 1);
        let mut state = LspState::default();
        state
            .editors
            .insert(uri.clone(), Arc::new(Mutex::new(editor)));
        assert!(state.load(&uri, "fn broken(").is_err());
        assert!(!state.editors.contains_key(&uri));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn superseded_saves_do_not_publish_after_edit_or_close() {
        let uri = "file:///nonexistent_dir_xyz/saving.ax";
        let source = "fn broken() -> Int ensures { result == 0 } { 1 }";
        let mut state = LspState::default();
        let writer = Arc::new(Mutex::new(Vec::new()));
        state.static_update(uri, source);
        let cache = Arc::clone(state.editors.entry(uri.into()).or_default());
        let hold = cache.lock().unwrap();
        state.save(uri, source, writer.clone());
        state.save(uri, source, writer.clone());
        state.bump_generation(uri);
        state.editors.remove(uri);
        publish_diagnostics_locked(&writer, uri, vec![]).unwrap();
        let at_close = writer.lock().unwrap().len();
        drop(hold);
        state.join_all_verifications();
        assert_eq!(writer.lock().unwrap().len(), at_close);
    }

    #[test]
    fn uri_and_path_roundtrip_windows_and_unix() {
        let win_encoded = "file:///D%3A/Workspace/My%20Axiom/ledger.ax";
        let win_path = uri_to_file_path(win_encoded).expect("decode windows %3A URI");
        let win_uri = path_to_file_uri(&win_path);
        assert_eq!(win_uri, "file:///D:/Workspace/My%20Axiom/ledger.ax");
        assert_eq!(
            uri_to_file_path(&win_uri).as_deref(),
            Some(win_path.as_path())
        );

        let win_lower = uri_to_file_path("file:///d:/Workspace/Axiom/types.ax")
            .expect("decode lowercase drive URI");
        assert_eq!(
            path_to_file_uri(&win_lower),
            "file:///d:/Workspace/Axiom/types.ax"
        );

        let extended = Path::new(r"\\?\D:\Workspace\My Axiom\types.ax");
        assert_eq!(
            path_to_file_uri(extended),
            "file:///D:/Workspace/My%20Axiom/types.ax"
        );

        let unix_path = Path::new("/tmp/my axiom/ledger.ax");
        let unix_uri = path_to_file_uri(unix_path);
        assert_eq!(unix_uri, "file:///tmp/my%20axiom/ledger.ax");
        assert_eq!(uri_to_file_path(&unix_uri).as_deref(), Some(unix_path));
        assert_eq!(
            uri_to_file_path("file:///a/b.ax").as_deref(),
            Some(Path::new("/a/b.ax"))
        );
        assert!(uri_to_file_path("https://example.com/a.ax").is_none());
    }

    #[test]
    fn multi_file_ledger_diagnostics_hover_and_definition() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let ledger_path = manifest_dir
            .join("..")
            .join("..")
            .join("examples")
            .join("multi_file_ledger")
            .join("ledger.ax");
        let canonical_ledger =
            fs::canonicalize(&ledger_path).expect("canonicalize multi_file_ledger/ledger.ax");
        let ledger_uri = path_to_file_uri(&canonical_ledger);
        let ledger_text =
            fs::read_to_string(&canonical_ledger).expect("read multi_file_ledger/ledger.ax");

        let diags = LspState::default().static_update(&ledger_uri, &ledger_text);
        assert!(
            diags.is_empty(),
            "expected zero static diagnostics for multi-file ledger, got: {diags:?}"
        );

        let mut state = LspState::default();
        state
            .documents
            .insert(ledger_uri.clone(), ledger_text.clone());

        let same_account_line = ledger_text
            .lines()
            .position(|l| l.starts_with("fn same_account("))
            .expect("find same_account line");
        let account_col = ledger_text
            .lines()
            .nth(same_account_line)
            .unwrap()
            .find("Account")
            .expect("find Account column");

        let hover = handle_hover(
            &state,
            Some(&json!({
                "textDocument": { "uri": ledger_uri },
                "position": { "line": same_account_line, "character": account_col },
            })),
        )
        .expect("expected hover result for imported Account");
        let hover_text = hover["contents"]["value"].as_str().unwrap_or_default();
        assert!(
            hover_text.contains("type Account =") && hover_text.contains("balance: Decimal"),
            "unexpected hover text for Account: {hover_text}"
        );

        let def = handle_definition(
            &state,
            Some(&json!({
                "textDocument": { "uri": ledger_uri },
                "position": { "line": same_account_line, "character": account_col },
            })),
        )
        .expect("expected definition result for imported Account");
        let def_uri = def["uri"].as_str().unwrap_or_default();
        assert!(
            def_uri.ends_with("/types.ax"),
            "expected definition URI to end with /types.ax, got: {def_uri}"
        );
        assert_eq!(def["range"]["start"]["line"], 2);

        let symbols = handle_document_symbol(
            &state,
            Some(&json!({
                "textDocument": { "uri": ledger_uri },
            })),
        );
        let sym_names: Vec<&str> = symbols
            .as_array()
            .expect("symbols array")
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect();
        assert!(
            sym_names.contains(&"same_account") && !sym_names.contains(&"Account"),
            "documentSymbol should include local declarations only, got: {sym_names:?}"
        );
    }

    #[test]
    fn fast_static_diagnostics_reports_both_hole_and_sibling_type_error() {
        let source = [
            "fn a(x: Int) -> Int {",
            "    ?todo_impl",
            "}",
            "fn b() -> Decimal {",
            "    1.0d + 1",
            "}",
        ]
        .join("\n");
        let diags =
            LspState::default().static_update("file:///nonexistent_dir_xyz/mixed.ax", &source);
        let codes: Vec<&str> = diags.iter().filter_map(|d| d["code"].as_str()).collect();
        assert!(
            codes.contains(&"AX004") && codes.contains(&"AX002"),
            "expected both AX004 and AX002 diagnostics, got: {diags:?}"
        );
    }

    #[test]
    fn aliased_namespace_definition_and_completion() {
        let dir = std::env::temp_dir().join(format!("axiom_lsp_ns_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let v1_path = dir.join("v1.ax");
        let v2_path = dir.join("v2.ax");
        let main_path = dir.join("main.ax");

        fs::write(
            &v1_path,
            [
                "type Point = { x: Int, y: Int }",
                "type Status =",
                "    | Ok",
                "    | Err(code: Int)",
                "effect Logger {",
                "    fn emit(v: Int): Int",
                "}",
                "fn compute(p: Point) -> Int { p.x }",
            ]
            .join("\n"),
        )
        .unwrap();
        fs::write(
            &v2_path,
            [
                "type Point = { x: Int, y: Int, z: Int }",
                "fn compute(p: Point) -> Int { p.z }",
            ]
            .join("\n"),
        )
        .unwrap();
        let main_text = [
            "import \"v1.ax\" as V1;",
            "import \"v2.ax\" as V2;",
            "fn run(p: V1.Point, q: V2.Point) -> Int with [V1.Logger] {",
            "    V1.compute(p) + V2.compute(q)",
            "}",
        ]
        .join("\n");
        fs::write(&main_path, &main_text).unwrap();

        let main_uri = path_to_file_uri(&fs::canonicalize(&main_path).unwrap());
        let mut state = LspState::default();
        state.documents.insert(main_uri.clone(), main_text.clone());

        // 1. Definition on alias `V1` jumps to v1.ax (0, 0).
        let alias_def = handle_definition(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 0, "character": 18 },
            })),
        )
        .expect("definition on V1 alias");
        assert!(alias_def["uri"].as_str().unwrap().ends_with("/v1.ax"));
        assert_eq!(alias_def["range"]["start"]["line"], 0);
        assert_eq!(alias_def["range"]["start"]["character"], 0);

        // 2. Definition on `V2.compute` jumps strictly to v2.ax (not v1.ax).
        let v2_col = main_text
            .lines()
            .nth(3)
            .unwrap()
            .find("V2.compute")
            .unwrap()
            + 4;
        let fn_def = handle_definition(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 3, "character": v2_col },
            })),
        )
        .expect("definition on V2.compute");
        assert!(
            fn_def["uri"].as_str().unwrap().ends_with("/v2.ax"),
            "expected v2.ax, got: {fn_def}"
        );
        assert_eq!(fn_def["range"]["start"]["line"], 1);

        // 3. Completion on `V1.` lists bare symbols from v1.ax.
        let dot_src =
            "import \"v1.ax\" as V1;\nimport \"v2.ax\" as V2;\nfn f() -> Int {\n    V1.\n}\n";
        state.documents.insert(main_uri.clone(), dot_src.to_owned());
        let v1_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 3, "character": 7 },
            })),
        );
        let v1_labels: Vec<&str> = v1_items
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["label"].as_str())
            .collect();
        assert!(v1_labels.contains(&"Point"), "{v1_labels:?}");
        assert!(v1_labels.contains(&"Status"), "{v1_labels:?}");
        assert!(v1_labels.contains(&"Logger"), "{v1_labels:?}");
        assert!(v1_labels.contains(&"compute"), "{v1_labels:?}");

        // 4. Completion on `V1.Status.` lists enum variants.
        let enum_src = "import \"v1.ax\" as V1;\nfn f() -> Int {\n    V1.Status.\n}\n";
        state
            .documents
            .insert(main_uri.clone(), enum_src.to_owned());
        let enum_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 2, "character": 14 },
            })),
        );
        let enum_labels: Vec<&str> = enum_items
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["label"].as_str())
            .collect();
        assert!(
            enum_labels.contains(&"Ok") && enum_labels.contains(&"Err"),
            "{enum_labels:?}"
        );

        // 5. Completion on `V1.Logger.` lists effect operations.
        let eff_src =
            "import \"v1.ax\" as V1;\nfn f() -> Int with [V1.Logger] {\n    V1.Logger.\n}\n";
        state.documents.insert(main_uri.clone(), eff_src.to_owned());
        let eff_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 2, "character": 14 },
            })),
        );
        let eff_labels: Vec<&str> = eff_items
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["label"].as_str())
            .collect();
        assert!(eff_labels.contains(&"emit"), "{eff_labels:?}");

        // 6. Completion on `p.` for `p: V1.Point` lists fields `x`, `y` (not `z`).
        let field_src = "import \"v1.ax\" as V1;\nimport \"v2.ax\" as V2;\nfn f(p: V1.Point) -> Int {\n    p.\n}\n";
        state
            .documents
            .insert(main_uri.clone(), field_src.to_owned());
        let field_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 3, "character": 6 },
            })),
        );
        let field_labels: Vec<&str> = field_items
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|i| i["label"].as_str())
            .collect();
        assert!(
            field_labels.contains(&"x")
                && field_labels.contains(&"y")
                && !field_labels.contains(&"z"),
            "{field_labels:?}"
        );

        // 7. Unqualified completion includes module aliases (kind 9) and `as`, no mangled names.
        state.documents.insert(main_uri.clone(), main_text);
        let unq_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": main_uri },
                "position": { "line": 3, "character": 4 },
            })),
        );
        let arr = unq_items.as_array().unwrap();
        assert!(arr.iter().any(|i| i["label"] == "V1" && i["kind"] == 9));
        assert!(arr.iter().any(|i| i["label"] == "V2" && i["kind"] == 9));
        assert!(arr.iter().any(|i| i["label"] == "as"));
        assert!(!arr
            .iter()
            .any(|i| i["label"].as_str().is_some_and(|s| s.contains("__"))));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_dot_completion_and_quantifier_keywords() {
        let uri = "file:///nonexistent_dir_xyz/list_lsp.ax".to_owned();
        let src = "fn f(xs: List<Int>) -> Int {\n    xs.\n}\n";
        let mut state = LspState::default();
        state.documents.insert(uri.clone(), src.to_owned());

        let dot_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": uri },
                "position": { "line": 1, "character": 7 },
            })),
        );
        let dot_arr = dot_items.as_array().expect("dot completion array");
        assert!(
            dot_arr
                .iter()
                .any(|i| i["label"] == "len" && i["kind"] == 2 && i["detail"] == "() -> Int"),
            "expected xs.len method completion, got: {dot_arr:?}"
        );

        let clean_src = "fn f(xs: List<Int>) -> Int {\n    len(xs)\n}\n";
        state.documents.insert(uri.clone(), clean_src.to_owned());
        let unq_items = handle_completion(
            &state,
            Some(&json!({
                "textDocument": { "uri": uri },
                "position": { "line": 1, "character": 4 },
            })),
        );
        let arr = unq_items.as_array().expect("unqualified completion array");
        for kw in ["forall", "exists", "in"] {
            assert!(
                arr.iter().any(|i| i["label"] == kw && i["kind"] == 14),
                "expected keyword `{kw}` in completion, got: {arr:?}"
            );
        }
        for builtin in ["len", "push", "concat"] {
            assert!(
                arr.iter()
                    .any(|i| i["label"] == builtin && i["kind"] == 3 && i["detail"].is_string()),
                "expected builtin `{builtin}` in completion, got: {arr:?}"
            );
        }
    }
}
