//! Local candidate diagnostics. Never place the entire failed candidate in a prompt.
use axiom_parser::ParseError;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxDiagnostic {
    pub kind: String,
    pub structure: String,
    pub line: usize,
    pub column: usize,
    pub context: String,
    pub position: usize,
    pub site_id: String,
}

// Normalize trivia outside literals, retaining token content. Returning the
// lexical state also protects lines that begin inside a multiline string.
fn prefix(text: &str) -> (String, bool) {
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if quoted {
            out.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if ch == '"' {
                quoted = false;
            }
        } else if ch == '/' && chars.peek() == Some(&'/') {
            chars.by_ref().take_while(|c| *c != '\n').for_each(drop);
        } else if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            loop {
                match chars.next() {
                    Some('*') if chars.peek() == Some(&'/') => {
                        chars.next();
                        break;
                    }
                    Some(_) => {}
                    None => return (out, true),
                }
            }
        } else if !ch.is_whitespace() && ch != '\u{feff}' {
            quoted = ch == '"';
            out.push(ch);
        }
    }
    (out, quoted)
}

impl SyntaxDiagnostic {
    pub fn new(error: &ParseError, source: &str) -> Self {
        let site = error.separator_site().map(|site| site.name());
        let line = error.line;
        let column = error.column;
        let before = source
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(str::len)
            .sum::<usize>();
        let current = source[before..].split(['\r', '\n']).next().unwrap_or("");
        let at = column.saturating_sub(1);
        let end = before + current.chars().take(at).map(char::len_utf8).sum::<usize>();
        let (normalized, _) = prefix(&source[..end]);
        let next = source[end..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>();
        let token = if next.is_empty() {
            source[end..].chars().next().into_iter().collect()
        } else {
            next
        };
        let position = normalized.chars().count();
        let site_id =
            axiom_db::compute_hash("syntax", &(site, &normalized, &token, &error.message))
                .to_string();
        let lower = current.to_ascii_lowercase();
        let sensitive = [
            "//", "/*", "*/", "sk-", "bearer", "api_key", "api-key", "token", "secret", "password",
            "AIza",
        ]
        .iter()
        .any(|s| lower.contains(&s.to_ascii_lowercase()));
        let context = if sensitive || prefix(&source[..before]).1 {
            "[redacted]".to_string()
        } else {
            let mut quoted = false;
            let mut escaped = false;
            current
                .chars()
                .map(|c| {
                    let hidden = quoted;
                    if !escaped && c == '"' {
                        quoted = !quoted;
                    }
                    escaped = !escaped && c == '\\';
                    if hidden {
                        '*'
                    } else if c.is_control() {
                        ' '
                    } else {
                        c
                    }
                })
                .skip(at.saturating_sub(40))
                .take(96)
                .collect()
        };
        Self {
            kind: if site.is_some() {
                "missing_comma"
            } else {
                "invalid_expression"
            }
            .into(),
            structure: site.unwrap_or("expression").into(),
            line,
            column,
            context,
            position,
            site_id,
        }
    }
}

impl fmt::Display for SyntaxDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{}] at {}:{} near {}",
            self.kind, self.structure, self.line, self.column, self.context
        )
    }
}
