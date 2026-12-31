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

impl SyntaxDiagnostic {
    pub fn new(error: &ParseError, source: &str) -> Self {
        let site = error.separator_site();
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
        let normalized: String = source[..end]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let position = normalized.chars().count();
        let site_id = axiom_db::compute_hash("syntax", &(site, &normalized)).to_string();
        let lower = current.to_ascii_lowercase();
        let sensitive = [
            "//", "/*", "*/", "sk-", "bearer", "api_key", "api-key", "token", "secret", "password",
            "AIza",
        ]
        .iter()
        .any(|s| lower.contains(&s.to_ascii_lowercase()));
        let context = if sensitive || source[..before].rfind("/*") > source[..before].rfind("*/") {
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
