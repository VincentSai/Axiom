//! Lossless, comment-preserving formatter for Axiom (`.ax`) source code.

use axiom_parser::{parse_file_with_imports, ParseError};

/// Formats valid Axiom source code while preserving every comment verbatim,
/// declaration order, intentional single blank lines, and idiomatic syntax
/// (including `if / else if / else` and legacy `if`-without-`else` blocks).
///
/// Returns `Err(ParseError)` immediately if `source` fails to parse.
/// Empty or whitespace-only input returns `Ok(String::new())`.
pub fn format_source(source: &str) -> Result<String, ParseError> {
    let _original_parsed = parse_file_with_imports(source)?;
    let normalized = normalize_line_endings(source);
    let (tokens, eof_trivia) = lex(&normalized);

    if tokens.is_empty() && eof_trivia.is_empty() {
        return Ok(String::new());
    }

    let mut formatter = Formatter::new(tokens, eof_trivia);
    let mut output = formatter.format();
    strip_trailing_line_whitespace(&mut output);

    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }

    Ok(output)
}

fn normalize_line_endings(source: &str) -> String {
    let stripped = source.strip_prefix('\u{feff}').unwrap_or(source);
    stripped.replace("\r\n", "\n")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TriviaKind {
    LineComment,
    BlockComment,
}

#[derive(Debug, Clone)]
struct Trivia {
    kind: TriviaKind,
    text: String,
    /// Number of `\n` characters strictly between the previous token/comment and this comment.
    newlines_before: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Ident,
    Number,
    StringLit,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Semi,
    Colon,
    DoubleColon,
    Dot,
    DotDot,
    Ellipsis,
    Question,
    Pipe,
    Arrow,
    FatArrow,
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Other,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    text: String,
    leading_trivia: Vec<Trivia>,
    /// Number of `\n` characters strictly between the previous token/comment and this token.
    newlines_before: usize,
}

fn lex(source: &str) -> (Vec<Token>, Vec<Trivia>) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut tokens = Vec::new();
    let mut pending_trivia = Vec::new();
    let mut newlines = 0usize;

    while pos < len {
        let ch = source[pos..].chars().next().expect("pos < len");

        // Whitespace and BOM.
        if ch == '\n' {
            newlines += 1;
            pos += 1;
            continue;
        }
        if ch == '\u{feff}' || ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }

        // Line comment: `// ...`
        if bytes[pos] == b'/' && pos + 1 < len && bytes[pos + 1] == b'/' {
            let start = pos;
            pos += 2;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
            }
            pending_trivia.push(Trivia {
                kind: TriviaKind::LineComment,
                text: source[start..pos].to_owned(),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Block comment: `/* ... */`
        if bytes[pos] == b'/' && pos + 1 < len && bytes[pos + 1] == b'*' {
            let start = pos;
            pos += 2;
            while pos + 1 < len && !(bytes[pos] == b'*' && bytes[pos + 1] == b'/') {
                pos += 1;
            }
            if pos + 1 < len {
                pos += 2;
            } else {
                pos = len;
            }
            pending_trivia.push(Trivia {
                kind: TriviaKind::BlockComment,
                text: source[start..pos].to_owned(),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Double-quoted string literal (handles escapes, never treats `//` or `/* */` as comments).
        if ch == '"' {
            let start = pos;
            pos += 1;
            while pos < len {
                let c = source[pos..].chars().next().expect("pos < len");
                pos += c.len_utf8();
                if c == '\\' {
                    if pos < len {
                        let escaped = source[pos..].chars().next().expect("pos < len");
                        pos += escaped.len_utf8();
                    }
                } else if c == '"' {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::StringLit,
                text: source[start..pos].to_owned(),
                leading_trivia: std::mem::take(&mut pending_trivia),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Single-quoted literal (defensive support if encountered).
        if ch == '\'' {
            let start = pos;
            pos += 1;
            while pos < len {
                let c = source[pos..].chars().next().expect("pos < len");
                pos += c.len_utf8();
                if c == '\\' {
                    if pos < len {
                        let escaped = source[pos..].chars().next().expect("pos < len");
                        pos += escaped.len_utf8();
                    }
                } else if c == '\'' {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::Other,
                text: source[start..pos].to_owned(),
                leading_trivia: std::mem::take(&mut pending_trivia),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Numeric literal: digits with optional `_`, optional `.digits`, optional `d`/`D`/`m`/`M`.
        if ch.is_ascii_digit() {
            let start = pos;
            pos += 1;
            while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                pos += 1;
            }
            if pos < len && bytes[pos] == b'.' {
                let after_dot = pos + 1;
                let is_field_or_range = after_dot < len
                    && (bytes[after_dot] == b'.'
                        || bytes[after_dot] == b'_'
                        || bytes[after_dot].is_ascii_alphabetic());
                if !is_field_or_range {
                    pos += 1;
                    while pos < len && (bytes[pos].is_ascii_digit() || bytes[pos] == b'_') {
                        pos += 1;
                    }
                }
            }
            if pos < len && matches!(bytes[pos], b'd' | b'D' | b'm' | b'M') {
                pos += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Number,
                text: source[start..pos].to_owned(),
                leading_trivia: std::mem::take(&mut pending_trivia),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Identifier or keyword.
        if ch == '_' || ch.is_ascii_alphabetic() {
            let start = pos;
            pos += 1;
            while pos < len && (bytes[pos] == b'_' || bytes[pos].is_ascii_alphanumeric()) {
                pos += 1;
            }
            tokens.push(Token {
                kind: TokenKind::Ident,
                text: source[start..pos].to_owned(),
                leading_trivia: std::mem::take(&mut pending_trivia),
                newlines_before: newlines,
            });
            newlines = 0;
            continue;
        }

        // Multi-character operators (longest match first).
        let rest = &source[pos..];
        let (kind, tok_len) = if rest.starts_with("...") {
            (TokenKind::Ellipsis, 3)
        } else if rest.starts_with("..") {
            (TokenKind::DotDot, 2)
        } else if rest.starts_with("::") {
            (TokenKind::DoubleColon, 2)
        } else if rest.starts_with("->") {
            (TokenKind::Arrow, 2)
        } else if rest.starts_with("=>") {
            (TokenKind::FatArrow, 2)
        } else if rest.starts_with("==") {
            (TokenKind::EqEq, 2)
        } else if rest.starts_with("!=") {
            (TokenKind::BangEq, 2)
        } else if rest.starts_with("<=") {
            (TokenKind::LtEq, 2)
        } else if rest.starts_with(">=") {
            (TokenKind::GtEq, 2)
        } else if rest.starts_with("&&") {
            (TokenKind::AndAnd, 2)
        } else if rest.starts_with("||") {
            (TokenKind::OrOr, 2)
        } else {
            let single = match ch {
                '(' => TokenKind::LParen,
                ')' => TokenKind::RParen,
                '{' => TokenKind::LBrace,
                '}' => TokenKind::RBrace,
                '[' => TokenKind::LBracket,
                ']' => TokenKind::RBracket,
                ',' => TokenKind::Comma,
                ';' => TokenKind::Semi,
                ':' => TokenKind::Colon,
                '.' => TokenKind::Dot,
                '?' => TokenKind::Question,
                '|' => TokenKind::Pipe,
                '=' => TokenKind::Eq,
                '<' => TokenKind::Lt,
                '>' => TokenKind::Gt,
                '+' => TokenKind::Plus,
                '-' => TokenKind::Minus,
                '*' => TokenKind::Star,
                '/' => TokenKind::Slash,
                '%' => TokenKind::Percent,
                '!' => TokenKind::Bang,
                _ => TokenKind::Other,
            };
            (single, ch.len_utf8())
        };

        tokens.push(Token {
            kind,
            text: source[pos..pos + tok_len].to_owned(),
            leading_trivia: std::mem::take(&mut pending_trivia),
            newlines_before: newlines,
        });
        pos += tok_len;
        newlines = 0;
    }

    (tokens, pending_trivia)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelimKind {
    Brace,
    Paren,
    Bracket,
}

#[derive(Debug, Clone, Copy)]
struct DelimFrame {
    kind: DelimKind,
    is_multiline: bool,
    outer_indent: usize,
    inner_indent: usize,
    brace_role: BraceRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceRole {
    Normal,
    RecordFields,
    EffectBody,
    ContractBlock,
    FnBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopState {
    Idle,
    Import,
    ImportAfterPath,
    ImportAfterAs,
    TypeName,
    TypeAfterEq,
    EnumSingleLine,
    EnumMultiLine,
    EffectName,
    FnName,
    FnParams,
    FnAfterParams,
    FnReturnType,
    FnClauses,
    EffectOpHeader,
    EffectOpReturnType,
}

struct Formatter {
    tokens: Vec<Token>,
    eof_trivia: Vec<Trivia>,
    matching_close: Vec<Option<usize>>,
    enum_multiline_at_eq: Vec<Option<bool>>,
    out: String,
    at_line_start: bool,
    current_line_indent: usize,
    delim_stack: Vec<DelimFrame>,
    top_state: TopState,
    in_type_context: bool,
    generic_depth: usize,
    fn_had_clauses: bool,
    prev_kind: Option<TokenKind>,
    prev_text: Option<String>,
    prev_was_unary_minus: bool,
    prev_was_inline_block_comment: bool,
    just_emitted_line_comment: bool,
    /// Tracks whether we are currently inside an enum variant payload `(...)`.
    in_enum_variant_params: bool,
    /// Tracks whether we just started a record-field/param/op-return type annotation.
    after_type_colon_in_brace: Option<BraceRole>,
    /// Tracks the previous non-trivia token for deciding whether `|` starts a new variant line
    /// or `>` closes a generic.
    pending_space_before_next: bool,
}

impl Formatter {
    fn new(tokens: Vec<Token>, eof_trivia: Vec<Trivia>) -> Self {
        let matching_close = compute_matching_closes(&tokens);
        let enum_multiline_at_eq = compute_enum_multiline(&tokens, &matching_close);
        Self {
            tokens,
            eof_trivia,
            matching_close,
            enum_multiline_at_eq,
            out: String::new(),
            at_line_start: true,
            current_line_indent: 0,
            delim_stack: Vec::new(),
            top_state: TopState::Idle,
            in_type_context: false,
            generic_depth: 0,
            fn_had_clauses: false,
            prev_kind: None,
            prev_text: None,
            prev_was_unary_minus: false,
            prev_was_inline_block_comment: false,
            just_emitted_line_comment: false,
            in_enum_variant_params: false,
            after_type_colon_in_brace: None,
            pending_space_before_next: false,
        }
    }

    fn format(&mut self) -> String {
        let len = self.tokens.len();
        for idx in 0..len {
            self.emit_token(idx);
        }
        self.emit_eof_trivia();
        std::mem::take(&mut self.out)
    }

    fn is_top_level(&self) -> bool {
        self.delim_stack.is_empty()
    }

    fn current_brace_role(&self) -> Option<BraceRole> {
        self.delim_stack
            .iter()
            .rev()
            .find(|f| f.kind == DelimKind::Brace)
            .map(|f| f.brace_role)
    }

    fn current_inner_indent(&self) -> usize {
        self.delim_stack.last().map_or(0, |f| f.inner_indent)
    }

    fn in_enum_state(&self) -> bool {
        matches!(
            self.top_state,
            TopState::EnumSingleLine | TopState::EnumMultiLine
        )
    }

    fn is_top_decl_keyword(tok: &Token) -> bool {
        tok.kind == TokenKind::Ident
            && matches!(
                tok.text.as_str(),
                "import" | "type" | "effect" | "fn" | "ghost"
            )
    }

    fn is_fn_clause_keyword(tok: &Token) -> bool {
        tok.kind == TokenKind::Ident && matches!(tok.text.as_str(), "with" | "requires" | "ensures")
    }

    fn is_closing_delim(tok: &Token) -> bool {
        matches!(
            tok.kind,
            TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket
        )
    }

    fn compute_standalone_comment_indent(&self, token_idx: usize, _trivia: &Trivia) -> usize {
        let tok = &self.tokens[token_idx];

        // If inside delimiters, comments generally belong at the current inner indent.
        if !self.is_top_level() {
            return self.current_inner_indent();
        }

        // At top level:
        match self.top_state {
            TopState::EnumMultiLine | TopState::TypeAfterEq => {
                if tok.kind == TokenKind::Pipe {
                    return 1;
                }
                if self.top_state == TopState::TypeAfterEq
                    && tok.kind != TokenKind::LBrace
                    && !Self::is_top_decl_keyword(tok)
                {
                    return 1;
                }
                0
            }
            TopState::FnReturnType | TopState::FnClauses if Self::is_fn_clause_keyword(tok) => 1,
            _ => 0,
        }
    }

    fn emit_newline(&mut self, blank_line: bool) {
        while self.out.ends_with(' ') || self.out.ends_with('\t') {
            self.out.pop();
        }
        if self.out.is_empty() {
            self.at_line_start = true;
            return;
        }
        self.out.push('\n');
        if blank_line {
            self.out.push('\n');
        }
        self.at_line_start = true;
        self.prev_was_inline_block_comment = false;
        self.just_emitted_line_comment = false;
        self.pending_space_before_next = false;
    }

    fn emit_indent(&mut self, level: usize) {
        for _ in 0..level {
            self.out.push_str("    ");
        }
        self.current_line_indent = level;
        self.at_line_start = false;
    }

    fn emit_leading_trivia(&mut self, idx: usize) {
        let trivia_len = self.tokens[idx].leading_trivia.len();
        for t_idx in 0..trivia_len {
            let trivia = self.tokens[idx].leading_trivia[t_idx].clone();
            let is_inline = trivia.newlines_before == 0 && !self.at_line_start;

            if is_inline {
                // Inline trailing line comment or mid-line block comment.
                let needs_space = !self.out.ends_with(' ')
                    && !self.out.ends_with('\t')
                    && !self.out.ends_with('(')
                    && !self.out.ends_with('[')
                    && !self.out.ends_with('.')
                    && !self.out.ends_with('?')
                    && !self.prev_was_unary_minus
                    && !matches!(self.prev_kind, Some(TokenKind::Bang));
                if needs_space {
                    self.out.push(' ');
                }
                self.out.push_str(&trivia.text);
                match trivia.kind {
                    TriviaKind::LineComment => {
                        self.just_emitted_line_comment = true;
                        self.prev_was_inline_block_comment = false;
                        self.at_line_start = false;
                    }
                    TriviaKind::BlockComment => {
                        self.prev_was_inline_block_comment = true;
                        self.just_emitted_line_comment = false;
                        self.at_line_start = false;
                    }
                }
            } else {
                // Standalone comment on its own line.
                let had_blank = !self.out.is_empty() && trivia.newlines_before >= 2;
                if !self.out.is_empty() {
                    self.emit_newline(had_blank);
                }
                let indent = self.compute_standalone_comment_indent(idx, &trivia);
                self.emit_indent(indent);
                self.out.push_str(&trivia.text);
                match trivia.kind {
                    TriviaKind::LineComment => {
                        self.just_emitted_line_comment = true;
                        self.prev_was_inline_block_comment = false;
                    }
                    TriviaKind::BlockComment => {
                        self.just_emitted_line_comment = false;
                        self.prev_was_inline_block_comment = false;
                    }
                }
                self.at_line_start = false;
            }
        }
    }

    fn emit_eof_trivia(&mut self) {
        let len = self.eof_trivia.len();
        for idx in 0..len {
            let trivia = self.eof_trivia[idx].clone();
            let is_inline = trivia.newlines_before == 0 && !self.at_line_start;
            if is_inline {
                if !self.out.ends_with(' ') && !self.out.ends_with('\t') {
                    self.out.push(' ');
                }
                self.out.push_str(&trivia.text);
            } else {
                let had_blank = !self.out.is_empty() && trivia.newlines_before >= 2;
                if !self.out.is_empty() {
                    self.emit_newline(had_blank);
                }
                self.emit_indent(0);
                self.out.push_str(&trivia.text);
            }
            self.at_line_start = false;
        }
    }

    fn is_unary_minus_position(&self) -> bool {
        match self.prev_kind {
            None => true,
            Some(
                TokenKind::LParen
                | TokenKind::LBrace
                | TokenKind::LBracket
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Colon
                | TokenKind::Eq
                | TokenKind::FatArrow
                | TokenKind::Arrow
                | TokenKind::Plus
                | TokenKind::Minus
                | TokenKind::Star
                | TokenKind::Slash
                | TokenKind::Percent
                | TokenKind::Lt
                | TokenKind::LtEq
                | TokenKind::Gt
                | TokenKind::GtEq
                | TokenKind::EqEq
                | TokenKind::BangEq
                | TokenKind::AndAnd
                | TokenKind::OrOr
                | TokenKind::Bang,
            ) => true,
            Some(TokenKind::Ident) => matches!(
                self.prev_text.as_deref(),
                Some("return" | "let" | "if" | "else" | "match" | "is")
            ),
            Some(
                TokenKind::Number
                | TokenKind::StringLit
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Dot
                | TokenKind::DoubleColon
                | TokenKind::DotDot
                | TokenKind::Ellipsis
                | TokenKind::Question
                | TokenKind::Pipe
                | TokenKind::Other,
            ) => false,
        }
    }

    fn needs_space_between(&self, curr: &Token, curr_is_unary_minus: bool) -> bool {
        let Some(prev_kind) = self.prev_kind else {
            return false;
        };
        let prev_text = self.prev_text.as_deref().unwrap_or("");

        // Empty delimiter pairs.
        if prev_kind == TokenKind::LParen && curr.kind == TokenKind::RParen {
            return false;
        }
        if prev_kind == TokenKind::LBracket && curr.kind == TokenKind::RBracket {
            return false;
        }
        if prev_kind == TokenKind::LBrace && curr.kind == TokenKind::RBrace {
            return false;
        }

        // Never space after these prefixes.
        if matches!(
            prev_kind,
            TokenKind::Dot
                | TokenKind::DoubleColon
                | TokenKind::Ellipsis
                | TokenKind::DotDot
                | TokenKind::Question
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::Bang
        ) {
            return false;
        }
        if prev_kind == TokenKind::Minus && self.prev_was_unary_minus {
            return false;
        }

        // Never space before these suffixes.
        if matches!(
            curr.kind,
            TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::Dot
                | TokenKind::DotDot
                | TokenKind::DoubleColon
                | TokenKind::Colon
        ) {
            return false;
        }

        // Indexing `[` is tight after expressions/identifiers, spaced after keywords/operators.
        if curr.kind == TokenKind::LBracket
            && (matches!(prev_kind, TokenKind::RParen | TokenKind::RBracket)
                || (prev_kind == TokenKind::Ident
                    && !matches!(
                        prev_text,
                        "with"
                            | "return"
                            | "let"
                            | "if"
                            | "else"
                            | "match"
                            | "is"
                            | "in"
                            | "forall"
                            | "exists"
                    )))
        {
            return false;
        }

        // Generic type brackets `<` / `>`: tight inside type contexts.
        if self.in_type_context {
            if curr.kind == TokenKind::Lt {
                return false;
            }
            if prev_kind == TokenKind::Lt {
                return false;
            }
            if curr.kind == TokenKind::Gt && self.generic_depth > 0 {
                return false;
            }
        }

        // Function / variant / method call `(` is tight except after keywords/operators.
        if curr.kind == TokenKind::LParen {
            if prev_kind == TokenKind::Ident {
                return matches!(
                    prev_text,
                    "if" | "else"
                        | "match"
                        | "return"
                        | "let"
                        | "is"
                        | "in"
                        | "with"
                        | "requires"
                        | "ensures"
                        | "invariant"
                );
            }
            if matches!(
                prev_kind,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::Question
            ) {
                return false;
            }
        }

        // Unary `-`: space before unless following opener (already handled above).
        if curr.kind == TokenKind::Minus && curr_is_unary_minus {
            return true;
        }

        // Single-line brace interior spacing.
        if prev_kind == TokenKind::LBrace {
            return true;
        }
        if curr.kind == TokenKind::RBrace {
            return true;
        }

        let _ = self.pending_space_before_next;
        true
    }

    fn emit_token(&mut self, idx: usize) {
        let tok = self.tokens[idx].clone();

        // Update top-level enum exit BEFORE emitting leading trivia so section comments
        // before the next `type`/`effect`/`fn`/`ghost` are indented at 0.
        if self.is_top_level() && self.in_enum_state() && Self::is_top_decl_keyword(&tok) {
            self.top_state = TopState::Idle;
        }
        // Exit `import "path"` without `as` or `;` before the next top-level declaration.
        if self.is_top_level()
            && self.top_state == TopState::ImportAfterPath
            && tok.kind != TokenKind::Semi
            && !(tok.kind == TokenKind::Ident && tok.text == "as")
        {
            self.top_state = TopState::Idle;
        }

        // Transition out of FnReturnType to FnClauses if next token is a clause keyword.
        if self.is_top_level()
            && self.top_state == TopState::FnReturnType
            && self.generic_depth == 0
            && (Self::is_fn_clause_keyword(&tok) || tok.kind == TokenKind::LBrace)
        {
            self.in_type_context = false;
            if Self::is_fn_clause_keyword(&tok) {
                self.top_state = TopState::FnClauses;
            }
        }

        // 1. Emit leading trivia (comments attached before this token).
        let had_leading_trivia = !tok.leading_trivia.is_empty();
        self.emit_leading_trivia(idx);

        // 2. Decide whether this token starts on a new line and with what indent.
        let mut force_newline = false;
        let mut force_blank = false;
        let mut target_indent = self.current_inner_indent();

        // Closing delimiters in multi-line blocks start on their own line at `outer_indent`.
        let is_multiline_close = if Self::is_closing_delim(&tok) {
            self.delim_stack.last().is_some_and(|f| f.is_multiline)
        } else {
            false
        };

        // Determine if an explicit newline is required by syntax rules.
        let force_enum_variant_newline = self.is_top_level()
            && self.top_state == TopState::EnumMultiLine
            && tok.kind == TokenKind::Pipe;

        let force_fn_clause_newline = self.is_top_level()
            && self.top_state == TopState::FnClauses
            && Self::is_fn_clause_keyword(&tok);

        let is_contract_open_brace = self.is_top_level()
            && matches!(self.top_state, TopState::FnClauses | TopState::FnReturnType)
            && tok.kind == TokenKind::LBrace
            && matches!(self.prev_text.as_deref(), Some("requires" | "ensures"));

        let force_fn_body_newline = self.is_top_level()
            && matches!(self.top_state, TopState::FnClauses | TopState::FnReturnType)
            && tok.kind == TokenKind::LBrace
            && self.fn_had_clauses
            && !is_contract_open_brace;

        let force_top_decl_newline = self.is_top_level()
            && self.top_state == TopState::Idle
            && Self::is_top_decl_keyword(&tok);

        let is_ghost_fn_pair = self.is_top_level()
            && self.top_state == TopState::FnName
            && tok.kind == TokenKind::Ident
            && tok.text == "fn"
            && self.prev_text.as_deref() == Some("ghost");

        if is_ghost_fn_pair {
            // `ghost fn` always stays on the same line.
        } else if self.just_emitted_line_comment {
            force_newline = true;
            force_blank = !self.out.is_empty() && tok.newlines_before >= 2;
        } else if force_fn_clause_newline {
            force_newline = true;
            force_blank = !self.out.is_empty() && tok.newlines_before >= 2;
            target_indent = 1;
        } else if force_fn_body_newline {
            force_newline = true;
            force_blank = false;
            target_indent = 0;
        } else if force_enum_variant_newline {
            force_newline = true;
            force_blank = !self.out.is_empty() && tok.newlines_before >= 2;
            target_indent = 1;
        } else if is_multiline_close {
            force_newline = true;
            force_blank = !self.out.is_empty() && tok.newlines_before >= 2;
            target_indent = self.delim_stack.last().map_or(0, |f| f.outer_indent);
        } else if is_contract_open_brace && !had_leading_trivia {
            // Keep `requires {` and `ensures {` inline, repairing previously split output.
            force_newline = false;
            target_indent = 1;
        } else if tok.newlines_before > 0 && !self.out.is_empty() {
            force_newline = true;
            force_blank = tok.newlines_before >= 2;
        } else if force_top_decl_newline && !self.out.is_empty() {
            force_newline = true;
            force_blank = true;
            target_indent = 0;
        }

        // Adjust target_indent for special top-level cases.
        if is_multiline_close {
            target_indent = self.delim_stack.last().map_or(0, |f| f.outer_indent);
        } else if self.is_top_level() {
            if (self.top_state == TopState::EnumMultiLine && tok.kind == TokenKind::Pipe)
                || (self.top_state == TopState::FnClauses && Self::is_fn_clause_keyword(&tok))
                || is_contract_open_brace
            {
                target_indent = 1;
            } else if Self::is_top_decl_keyword(&tok)
                || (tok.kind == TokenKind::LBrace
                    && matches!(self.top_state, TopState::FnClauses | TopState::FnReturnType))
            {
                target_indent = 0;
            }
        }

        // Handle blank line right after standalone leading trivia (e.g., blank line after comment).
        if !force_newline && self.at_line_start && !self.out.is_empty() {
            force_newline = false;
        }

        // Single-line opening brace/paren/bracket stays on same line unless source had newline.
        if !self.out.is_empty() && force_newline && !self.at_line_start {
            self.emit_newline(force_blank);
        }

        // Also handle a token directly following a standalone comment: `emit_leading_trivia`
        // left us with `at_line_start == false` and `just_emitted_line_comment == true` (for `//`)
        // or we had a standalone `/* */` followed by `tok.newlines_before > 0`.
        if self.at_line_start {
            self.emit_indent(target_indent);
        } else if had_leading_trivia && self.prev_was_inline_block_comment {
            // Inline block comment before token on the same line.
            if !matches!(
                tok.kind,
                TokenKind::Comma
                    | TokenKind::Semi
                    | TokenKind::RParen
                    | TokenKind::RBracket
                    | TokenKind::Dot
                    | TokenKind::DoubleColon
                    | TokenKind::Colon
            ) {
                self.out.push(' ');
            }
        } else {
            let is_unary_minus = tok.kind == TokenKind::Minus && self.is_unary_minus_position();
            if self.needs_space_between(&tok, is_unary_minus) {
                self.out.push(' ');
            }
        }

        // Track unary minus before updating prev_*.
        let curr_is_unary_minus = tok.kind == TokenKind::Minus && self.is_unary_minus_position();

        // Check closing `>` in generic type BEFORE pushing state transitions.
        let closing_generic_gt =
            self.in_type_context && self.generic_depth > 0 && tok.kind == TokenKind::Gt;

        // 3. Emit the token text verbatim.
        self.out.push_str(&tok.text);
        self.at_line_start = false;
        self.just_emitted_line_comment = false;
        self.prev_was_inline_block_comment = false;

        // 4. Update delimiter stack & state machine.
        match tok.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => {
                let dkind = match tok.kind {
                    TokenKind::LParen => DelimKind::Paren,
                    TokenKind::LBrace => DelimKind::Brace,
                    TokenKind::LBracket => DelimKind::Bracket,
                    _ => unreachable!(),
                };
                let is_multiline = self.matching_close[idx].is_some_and(|close_idx| {
                    delimiter_is_multiline(&self.tokens, &self.matching_close, idx, close_idx)
                });
                let outer_indent = self.current_line_indent;
                let inner_indent = outer_indent + 1;

                let mut brace_role = BraceRole::Normal;
                if dkind == DelimKind::Brace {
                    if self.is_top_level() {
                        match self.top_state {
                            TopState::TypeAfterEq => {
                                brace_role = BraceRole::RecordFields;
                                self.top_state = TopState::Idle;
                            }
                            TopState::EffectName => {
                                brace_role = BraceRole::EffectBody;
                                self.top_state = TopState::Idle;
                            }
                            TopState::FnClauses | TopState::FnReturnType => {
                                if self.prev_text.as_deref() == Some("requires")
                                    || self.prev_text.as_deref() == Some("ensures")
                                {
                                    brace_role = BraceRole::ContractBlock;
                                } else {
                                    brace_role = BraceRole::FnBody;
                                    self.top_state = TopState::Idle;
                                    self.fn_had_clauses = false;
                                }
                            }
                            TopState::Idle if self.prev_text.as_deref() == Some("invariant") => {
                                brace_role = BraceRole::ContractBlock;
                            }
                            _ => {}
                        }
                    } else if self.prev_text.as_deref() == Some("invariant") {
                        brace_role = BraceRole::ContractBlock;
                    }
                } else if dkind == DelimKind::Paren && self.is_top_level() {
                    if self.top_state == TopState::FnName {
                        self.top_state = TopState::FnParams;
                    } else if self.in_enum_state() {
                        self.in_enum_variant_params = true;
                    }
                } else if dkind == DelimKind::Paren
                    && self.current_brace_role() == Some(BraceRole::EffectBody)
                    && self.top_state == TopState::EffectOpHeader
                {
                    // Stay in EffectOpHeader for params.
                }

                self.delim_stack.push(DelimFrame {
                    kind: dkind,
                    is_multiline,
                    outer_indent,
                    inner_indent,
                    brace_role,
                });
            }
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                if let Some(frame) = self.delim_stack.pop() {
                    if frame.kind == DelimKind::Paren && self.is_top_level() {
                        if self.top_state == TopState::FnParams {
                            self.top_state = TopState::FnAfterParams;
                            self.in_type_context = false;
                            self.generic_depth = 0;
                        } else if self.in_enum_variant_params {
                            self.in_enum_variant_params = false;
                            self.in_type_context = false;
                            self.generic_depth = 0;
                        }
                    } else if frame.kind == DelimKind::Paren
                        && self.current_brace_role() == Some(BraceRole::EffectBody)
                        && self.top_state == TopState::EffectOpHeader
                    {
                        self.in_type_context = false;
                        self.generic_depth = 0;
                    } else if frame.kind == DelimKind::Brace {
                        if frame.brace_role == BraceRole::RecordFields {
                            self.in_type_context = false;
                            self.generic_depth = 0;
                            self.after_type_colon_in_brace = None;
                        } else if frame.brace_role == BraceRole::EffectBody {
                            self.in_type_context = false;
                            self.generic_depth = 0;
                            self.after_type_colon_in_brace = None;
                            self.top_state = TopState::Idle;
                        } else if frame.brace_role == BraceRole::ContractBlock
                            && self.is_top_level()
                            && self.top_state == TopState::FnClauses
                        {
                            // Remain in FnClauses for additional `requires`/`ensures`/`{`.
                        }
                    }
                }
            }
            TokenKind::Colon => {
                let in_record_fields = self.current_brace_role() == Some(BraceRole::RecordFields)
                    && self
                        .delim_stack
                        .last()
                        .is_some_and(|f| f.brace_role == BraceRole::RecordFields);
                let in_fn_params = self.top_state == TopState::FnParams
                    && self.delim_stack.len() == 1
                    && self.delim_stack[0].kind == DelimKind::Paren;
                let in_enum_params = self.in_enum_variant_params
                    && self.delim_stack.len() == 1
                    && self.delim_stack[0].kind == DelimKind::Paren;
                let in_effect_op = self.current_brace_role() == Some(BraceRole::EffectBody)
                    && self.top_state == TopState::EffectOpHeader;

                if in_record_fields || in_fn_params || in_enum_params || in_effect_op {
                    self.in_type_context = true;
                    self.generic_depth = 0;
                    if in_effect_op
                        && self
                            .delim_stack
                            .last()
                            .is_some_and(|f| f.kind == DelimKind::Brace)
                    {
                        self.top_state = TopState::EffectOpReturnType;
                    }
                    if in_record_fields {
                        self.after_type_colon_in_brace = Some(BraceRole::RecordFields);
                    }
                }
            }
            TokenKind::Arrow => {
                if self.is_top_level() && self.top_state == TopState::FnAfterParams {
                    self.top_state = TopState::FnReturnType;
                    self.in_type_context = true;
                    self.generic_depth = 0;
                } else if self.current_brace_role() == Some(BraceRole::EffectBody)
                    && self.top_state == TopState::EffectOpHeader
                {
                    self.top_state = TopState::EffectOpReturnType;
                    self.in_type_context = true;
                    self.generic_depth = 0;
                }
            }
            TokenKind::Lt => {
                if self.in_type_context {
                    self.generic_depth += 1;
                }
            }
            TokenKind::Gt => {
                if closing_generic_gt {
                    self.generic_depth -= 1;
                }
            }
            TokenKind::Comma | TokenKind::Semi => {
                if self.in_type_context && self.generic_depth == 0 {
                    self.in_type_context = false;
                    self.after_type_colon_in_brace = None;
                    if self.top_state == TopState::EffectOpReturnType {
                        self.top_state = TopState::EffectOpHeader;
                    }
                }
                if tok.kind == TokenKind::Semi
                    && self.is_top_level()
                    && self.top_state == TopState::ImportAfterPath
                {
                    self.top_state = TopState::Idle;
                }
            }
            TokenKind::Eq => {
                if self.is_top_level() && self.top_state == TopState::TypeName {
                    self.top_state = TopState::TypeAfterEq;
                    if let Some(is_ml) = self.enum_multiline_at_eq[idx] {
                        self.top_state = if is_ml {
                            TopState::EnumMultiLine
                        } else {
                            TopState::EnumSingleLine
                        };
                    }
                }
            }
            TokenKind::StringLit => {
                if self.is_top_level() && self.top_state == TopState::Import {
                    self.top_state = TopState::ImportAfterPath;
                }
            }
            TokenKind::Ident => {
                if self.is_top_level() {
                    if self.top_state == TopState::ImportAfterPath && tok.text == "as" {
                        self.top_state = TopState::ImportAfterAs;
                    } else if self.top_state == TopState::ImportAfterAs {
                        self.top_state = TopState::Idle;
                    } else {
                        match tok.text.as_str() {
                            "import" => self.top_state = TopState::Import,
                            "type" => self.top_state = TopState::TypeName,
                            "effect" => self.top_state = TopState::EffectName,
                            "ghost" | "fn" => {
                                if self.top_state != TopState::FnName {
                                    self.top_state = TopState::FnName;
                                    self.fn_had_clauses = false;
                                }
                            }
                            "with" | "requires" | "ensures"
                                if matches!(
                                    self.top_state,
                                    TopState::FnClauses | TopState::FnReturnType
                                ) =>
                            {
                                self.top_state = TopState::FnClauses;
                                self.fn_had_clauses = true;
                                self.in_type_context = false;
                            }
                            _ => {}
                        }
                    }
                } else if self.current_brace_role() == Some(BraceRole::EffectBody)
                    && self
                        .delim_stack
                        .last()
                        .is_some_and(|f| f.kind == DelimKind::Brace)
                    && tok.text == "fn"
                {
                    self.top_state = TopState::EffectOpHeader;
                    self.in_type_context = false;
                    self.generic_depth = 0;
                } else if self.top_state == TopState::EffectOpReturnType && self.generic_depth == 0
                {
                    // After the effect op's return type (no trailing `;`), reset when next `fn` or `}`.
                    // Note: `fn` is already handled above.
                }
            }
            _ => {}
        }

        // End of enum single/multi-line if we see something not belonging to an enum is handled
        // at the top of `emit_token`.

        self.prev_kind = Some(tok.kind);
        self.prev_text = Some(tok.text);
        self.prev_was_unary_minus = curr_is_unary_minus;
    }
}

fn compute_matching_closes(tokens: &[Token]) -> Vec<Option<usize>> {
    let mut result = vec![None; tokens.len()];
    let mut stack: Vec<(usize, TokenKind)> = Vec::new();
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => {
                stack.push((idx, tok.kind));
            }
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                let expected = match tok.kind {
                    TokenKind::RParen => TokenKind::LParen,
                    TokenKind::RBrace => TokenKind::LBrace,
                    TokenKind::RBracket => TokenKind::LBracket,
                    _ => unreachable!(),
                };
                if let Some((open_idx, open_kind)) = stack.last().copied() {
                    if open_kind == expected {
                        stack.pop();
                        result[open_idx] = Some(idx);
                    }
                }
            }
            _ => {}
        }
    }
    result
}

/// For every top-level `type Name =` that defines an enum (i.e. next token is not `{`),
/// returns `Some(is_multiline)` at the `=` token index.
fn compute_enum_multiline(tokens: &[Token], matching_close: &[Option<usize>]) -> Vec<Option<bool>> {
    let mut result = vec![None; tokens.len()];
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        match tok.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => {
                depth += 1;
                i += 1;
                continue;
            }
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                depth = depth.saturating_sub(1);
                i += 1;
                continue;
            }
            _ => {}
        }
        if depth == 0
            && tok.kind == TokenKind::Ident
            && tok.text == "type"
            && i + 2 < tokens.len()
            && tokens[i + 2].kind == TokenKind::Eq
        {
            let eq_idx = i + 2;
            let first_idx = eq_idx + 1;
            if first_idx < tokens.len() && tokens[first_idx].kind != TokenKind::LBrace {
                // Scan until the next top-level declaration keyword.
                let mut end = first_idx;
                let mut d = 0usize;
                let mut multiline = false;
                while end < tokens.len() {
                    let t = &tokens[end];
                    if d == 0
                        && t.kind == TokenKind::Ident
                        && matches!(
                            t.text.as_str(),
                            "import" | "type" | "effect" | "fn" | "ghost"
                        )
                    {
                        break;
                    }
                    if end > first_idx || t.newlines_before > 0 {
                        if t.newlines_before > 0 {
                            multiline = true;
                        }
                        for tr in &t.leading_trivia {
                            if tr.newlines_before > 0 || matches!(tr.kind, TriviaKind::LineComment)
                            {
                                multiline = true;
                            }
                        }
                    }
                    if t.kind == TokenKind::LParen {
                        if let Some(close) = matching_close[end] {
                            end = close + 1;
                            continue;
                        }
                        d += 1;
                    } else if t.kind == TokenKind::RParen {
                        d = d.saturating_sub(1);
                    }
                    end += 1;
                }
                result[eq_idx] = Some(multiline);
            }
        }
        i += 1;
    }
    result
}

fn delimiter_is_multiline(
    tokens: &[Token],
    matching_close: &[Option<usize>],
    open_idx: usize,
    close_idx: usize,
) -> bool {
    let mut i = open_idx + 1;
    while i <= close_idx {
        let tok = &tokens[i];
        if tok.newlines_before > 0 {
            return true;
        }
        for trivia in &tok.leading_trivia {
            if trivia.newlines_before > 0 || matches!(trivia.kind, TriviaKind::LineComment) {
                return true;
            }
        }
        if i < close_idx {
            if let Some(nested_close) = matching_close[i] {
                i = nested_close + 1;
                continue;
            }
        }
        i += 1;
    }
    false
}

fn strip_trailing_line_whitespace(s: &mut String) {
    let lines: Vec<&str> = s.split('\n').collect();
    let mut out = String::with_capacity(s.len());
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_end_matches([' ', '\t']));
    }
    *s = out;
}
