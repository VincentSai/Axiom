//! Zero-dependency JSON-RPC 2.0 Language Server for Axiom over stdio.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, UnaryOperator,
};
use axiom_diagnostics::typecheck::check_module_types;
use axiom_diagnostics::{diagnose_source, DiagnosticReport, DiagnosticStatus};
use axiom_hole_extractor::extract_holes;
use axiom_parser::parse_module;
use axiom_vfs::export_module_to_source;
use serde_json::{json, Value};

use crate::sarif::{find_function_declaration_line, format_diagnostic_message, rule_id_for_status};

/// Runs the Axiom LSP server over process stdin/stdout.
///
/// Returns `Ok(true)` if a `shutdown` request preceded `exit`, or `Ok(false)` otherwise.
pub fn run_lsp_stdio() -> io::Result<bool> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_lsp_io_inner(stdin.lock(), stdout.lock())
}

/// Runs the Axiom LSP server against arbitrary buffered input and output streams.
///
/// Useful for deterministic in-process testing.
#[allow(dead_code)]
pub fn run_lsp_io<R: BufRead, W: Write>(reader: R, writer: W) -> io::Result<()> {
    let _ = run_lsp_io_inner(reader, writer)?;
    Ok(())
}

fn run_lsp_io_inner<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> io::Result<bool> {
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
                        "documentFormattingProvider": true
                    },
                    "serverInfo": {
                        "name": "axiom-lsp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                });
                if let Some(id) = id {
                    write_response(&mut writer, id, result)?;
                }
            }
            Some("initialized") => {}
            Some("shutdown") => {
                state.shutdown_received = true;
                if let Some(id) = id {
                    write_response(&mut writer, id, Value::Null)?;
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
                        state.documents.insert(uri.to_owned(), text.to_owned());
                        let diagnostics = fast_static_diagnostics(text);
                        publish_diagnostics(&mut writer, uri, diagnostics)?;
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
                        state.documents.insert(uri.to_owned(), text.to_owned());
                        let diagnostics = fast_static_diagnostics(text);
                        publish_diagnostics(&mut writer, uri, diagnostics)?;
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
                            let diagnostics = full_z3_diagnostics(&text);
                            publish_diagnostics(&mut writer, uri, diagnostics)?;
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
                    state.documents.remove(uri);
                    publish_diagnostics(&mut writer, uri, Vec::new())?;
                }
            }
            Some("textDocument/hover") => {
                if let Some(id) = id {
                    let result = handle_hover(&state, params).unwrap_or(Value::Null);
                    write_response(&mut writer, id, result)?;
                }
            }
            Some("textDocument/formatting") => {
                if let Some(id) = id {
                    let result = handle_formatting(&state, params).unwrap_or(Value::Null);
                    write_response(&mut writer, id, result)?;
                }
            }
            Some(unknown_method) => {
                // Unknown notifications (no id) are ignored per JSON-RPC 2.0.
                if let Some(id) = id {
                    write_error(
                        &mut writer,
                        id,
                        -32601,
                        &format!("Method not found: {unknown_method}"),
                    )?;
                }
            }
            None => {}
        }
    }

    Ok(state.shutdown_received)
}

#[derive(Default)]
struct LspState {
    documents: HashMap<String, String>,
    shutdown_received: bool,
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

/// Fast static diagnostics for `didOpen` / `didChange` (parse, unresolved holes, typecheck — no Z3).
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
    let module = parse_module(text).ok()?;
    let mut formatted = export_module_to_source(&module);
    if !formatted.is_empty() && !formatted.ends_with('\n') {
        formatted.push('\n');
    }
    let (end_line, end_char) = document_end_position(text);
    Some(json!([{
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": end_line, "character": end_char },
        },
        "newText": formatted,
    }]))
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
