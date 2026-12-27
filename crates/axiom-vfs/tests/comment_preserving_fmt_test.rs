//! Comprehensive tests for the lossless, comment-preserving Axiom formatter.

use std::fs;
use std::path::PathBuf;

use axiom_ast::{Expr, FunctionDecl, Module};
use axiom_parser::{parse_file_with_imports, parse_module};
use axiom_vfs::format_source;

/// Independently extracts all `// ...` and `/* ... */` comments in source order,
/// ignoring comment-like sequences inside string literals.
fn extract_comments(source: &str) -> Vec<String> {
    let normalized = source.replace("\r\n", "\n");
    let bytes = normalized.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut comments = Vec::new();

    while pos < len {
        // String literal
        if bytes[pos] == b'"' {
            pos += 1;
            while pos < len {
                let c = normalized[pos..].chars().next().expect("pos < len");
                pos += c.len_utf8();
                if c == '\\' {
                    if pos < len {
                        let esc = normalized[pos..].chars().next().expect("pos < len");
                        pos += esc.len_utf8();
                    }
                } else if c == '"' {
                    break;
                }
            }
            continue;
        }
        // Line comment
        if bytes[pos] == b'/' && pos + 1 < len && bytes[pos + 1] == b'/' {
            let start = pos;
            pos += 2;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
            }
            comments.push(
                normalized[start..pos]
                    .trim_end_matches([' ', '\t'])
                    .to_owned(),
            );
            continue;
        }
        // Block comment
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
            comments.push(normalized[start..pos].to_owned());
            continue;
        }
        let c = normalized[pos..].chars().next().expect("pos < len");
        pos += c.len_utf8();
    }

    comments
}

/// Normalizes whitespace inside `Expr::Raw` bodies solely for comparing legacy
/// `if`-without-`else` functions whose AST stores raw source text.
fn normalize_raw_expr_tokens(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn assert_modules_equivalent(original: &Module, formatted: &Module, label: &str) {
    assert_eq!(original.types, formatted.types, "{label}: types mismatch");
    assert_eq!(
        original.effects, formatted.effects,
        "{label}: effects mismatch"
    );
    assert_eq!(
        original.functions.len(),
        formatted.functions.len(),
        "{label}: function count mismatch"
    );
    for (orig_fn, fmt_fn) in original.functions.iter().zip(formatted.functions.iter()) {
        assert_functions_equivalent(orig_fn, fmt_fn, label);
    }
}

fn assert_functions_equivalent(orig: &FunctionDecl, fmt: &FunctionDecl, label: &str) {
    assert_eq!(orig.name, fmt.name, "{label}: fn name mismatch");
    assert_eq!(orig.params, fmt.params, "{label}: fn params mismatch");
    assert_eq!(
        orig.return_type, fmt.return_type,
        "{label}: fn return_type mismatch"
    );
    assert_eq!(orig.effects, fmt.effects, "{label}: fn effects mismatch");
    assert_eq!(orig.requires, fmt.requires, "{label}: fn requires mismatch");
    assert_eq!(orig.ensures, fmt.ensures, "{label}: fn ensures mismatch");
    assert_eq!(orig.is_ghost, fmt.is_ghost, "{label}: fn is_ghost mismatch");
    match (&orig.body, &fmt.body) {
        (Expr::Raw(a), Expr::Raw(b)) => {
            assert_eq!(
                normalize_raw_expr_tokens(a),
                normalize_raw_expr_tokens(b),
                "{label}: raw body tokens mismatch in fn `{}`",
                orig.name
            );
        }
        (a, b) => assert_eq!(a, b, "{label}: body AST mismatch in fn `{}`", orig.name),
    }
}

fn assert_roundtrip(source: &str, label: &str, strict_ast_eq: bool) -> String {
    let original_ast = parse_module(source).expect("original source must parse");
    let formatted = format_source(source).expect("format_source must succeed");

    // 1. No trailing whitespace on any line, LF only, single trailing newline (when non-empty).
    assert!(!formatted.contains('\r'), "{label}: must use LF only");
    if !formatted.is_empty() {
        assert!(
            formatted.ends_with('\n'),
            "{label}: must end with single trailing newline"
        );
        assert!(
            !formatted.ends_with("\n\n"),
            "{label}: must not end with multiple trailing newlines"
        );
        for (line_no, line) in formatted.lines().enumerate() {
            assert!(
                !line.ends_with([' ', '\t']),
                "{label}: trailing whitespace on line {}: {line:?}",
                line_no + 1
            );
        }
    }

    // 2. AST equivalence (strict equality for all non-raw modules).
    let formatted_ast = parse_module(&formatted)
        .unwrap_or_else(|e| panic!("{label}: formatted output failed to parse: {e}\n{formatted}"));
    if strict_ast_eq {
        assert_eq!(original_ast, formatted_ast, "{label}: AST changed");
    } else {
        assert_modules_equivalent(&original_ast, &formatted_ast, label);
    }

    // 3. 100% lossless comment preservation in exact order.
    let orig_comments = extract_comments(source);
    let fmt_comments = extract_comments(&formatted);
    assert_eq!(
        orig_comments, fmt_comments,
        "{label}: comments mismatch\nformatted:\n{formatted}"
    );

    // 4. Idempotence.
    let second =
        format_source(&formatted).unwrap_or_else(|e| panic!("{label}: second format failed: {e}"));
    assert_eq!(formatted, second, "{label}: formatter is not idempotent");

    formatted
}

#[test]
fn empty_and_whitespace_only_return_empty() {
    assert_eq!(format_source("").unwrap(), "");
    assert_eq!(format_source("   \n\t\r\n  ").unwrap(), "");
}

#[test]
fn invalid_syntax_returns_parse_error() {
    assert!(format_source("fn broken( -> Int { 1 }").is_err());
    assert!(format_source("type Foo = { x: Int").is_err());
    assert!(format_source("let x = 1;").is_err());
}

#[test]
fn preserves_all_comment_positions_verbatim() {
    let source = r#"// File header comment
// Second header line

// ==========================================
// Section 1: Types
// ==========================================

/// Doc comment for Account
type Account = {
    // account identifier
    id: Int, // inline field comment
    /* balance comment */ balance: Decimal,
} invariant {
    // invariant must be non-negative
    balance >= 0.0d, // trailing invariant comment
}

/*
 * Multi-line block comment
 * describing Status enum
 */
type Status =
    // active variant
    | Active // inline variant comment
    | Frozen
    | Closed

// Section 2: Effects
effect Ledger {
    // record a transfer
    fn record(amount: Decimal): () // inline op comment
}

// Section 3: Functions
fn adjust(a: Account, delta: Decimal) -> Account
    with [Ledger] // inline with comment
    requires {
        // delta bound
        delta >= -100.0d, // inline requires comment
    }
    ensures {
        // postcondition
        result.id == a.id, // inline ensures comment
    }
{
    // inside function body
    let next = a.balance + delta; // compute next
    if next < 0.0d {
        // negative branch
        a
    } else if next == 0.0d {
        // zero branch
        { ...a, balance: 0.0d }
    } else {
        // positive branch
        { ...a, balance: next } // inline spread comment
    }
}

// EOF trailing comment
"#;

    let formatted = assert_roundtrip(source, "all_comment_positions", true);
    assert!(formatted.contains("if next < 0.0d {\n        // negative branch"));
    assert!(formatted.contains("} else if next == 0.0d {"));
    assert!(formatted.contains("    | Active // inline variant comment"));
    assert!(formatted.ends_with("// EOF trailing comment\n"));
}

#[test]
fn preserves_strings_with_comment_like_content() {
    let source = r#"
// real comment
fn banner() -> String {
    let a = "http://example.com // not a comment";
    let b = "/* also not a comment */ \"escaped\"";
    a
}
"#;
    let formatted = assert_roundtrip(source, "strings_with_comment_markers", true);
    assert!(formatted.contains("\"http://example.com // not a comment\""));
    assert!(formatted.contains("\"/* also not a comment */ \\\"escaped\\\"\""));
}

#[test]
fn unary_vs_binary_minus_decimal_hole_spread_and_generics() {
    let source = r#"
type Pair={a:Int,b:Decimal,}
fn math(x:Int,y:Int,p:Pair)->Int
requires{x>-100,y<100,}
ensures{result==-x||result==x-y,}
{
    let neg=-x;
    let diff=x-y;
    let z=sub(-1,x-2);
    let q={...p,b:1000.5d};
    let m=10.5m;
    let zero=0.0d;
    let h=?answer_hole;
    neg+diff+z
}
fn sub(a:Int,b:Int)->Int{a-b}
fn wrap(v:Option<Int>)->Result<Option<Int>,String>{Ok(v)}
"#;
    let formatted = assert_roundtrip(source, "spacing_rules", true);
    assert!(formatted.contains("let neg = -x;"), "{formatted}");
    assert!(formatted.contains("let diff = x - y;"), "{formatted}");
    assert!(formatted.contains("let z = sub(-1, x - 2);"), "{formatted}");
    assert!(
        formatted.contains("let q = { ...p, b: 1000.5d };"),
        "{formatted}"
    );
    assert!(formatted.contains("let m = 10.5m;"), "{formatted}");
    assert!(formatted.contains("let zero = 0.0d;"), "{formatted}");
    assert!(formatted.contains("let h = ?answer_hole;"), "{formatted}");
    assert!(
        formatted.contains("Result<Option<Int>, String>"),
        "{formatted}"
    );
    assert!(
        formatted.contains("result == -x || result == x - y,"),
        "{formatted}"
    );
    assert!(formatted.contains("x > -100, y < 100,"), "{formatted}");
}

#[test]
fn collapses_multiple_blank_lines_and_handles_utf8_bom() {
    let source = "\u{feff}// header\n\n\n\nfn one() -> Int {\n    1\n}\n\n\n\nfn two() -> Int {\n    2\n}\n\n\n";
    let formatted = assert_roundtrip(source, "bom_and_blank_lines", true);
    assert!(!formatted.starts_with('\u{feff}'));
    assert!(
        !formatted.contains("\n\n\n"),
        "must collapse >=2 blank lines:\n{formatted}"
    );
    assert_eq!(
        formatted,
        "// header\n\nfn one() -> Int {\n    1\n}\n\nfn two() -> Int {\n    2\n}\n"
    );
}

#[test]
fn preserves_declaration_order_and_inline_block_comments() {
    let source = r#"
fn first() -> Int { 1 }
type After = { v: /* type comment */ Int }
effect Log { fn emit(msg: String): () }
fn second(a: Int /* param */) -> Int { a /* lhs */ + /* rhs */ 1 }
"#;
    let formatted = assert_roundtrip(source, "order_and_inline_block_comments", true);
    let idx_first = formatted.find("fn first").unwrap();
    let idx_after = formatted.find("type After").unwrap();
    let idx_log = formatted.find("effect Log").unwrap();
    let idx_second = formatted.find("fn second").unwrap();
    assert!(idx_first < idx_after && idx_after < idx_log && idx_log < idx_second);
    assert!(
        formatted.contains("v: /* type comment */ Int"),
        "{formatted}"
    );
    assert!(formatted.contains("a: Int /* param */"), "{formatted}");
    assert!(
        formatted.contains("a /* lhs */ + /* rhs */ 1"),
        "{formatted}"
    );
}

#[test]
fn dogfood_all_repo_ax_files() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();

    let files = [
        ("crates/axiom-diagnostics/ax/gate_policy.ax", true),
        ("examples/escrow_ledger.ax", true),
        ("examples/rbac_policy.ax", true),
        ("examples/rate_limiter.ax", true),
        ("examples/hole_quickstart.ax", true),
        ("examples/game_loop.ax", true),
        ("examples/transfer.ax", true),
        ("examples/game_survivor/ax/survivor_core.ax", true),
    ];

    for (rel_path, strict_ast_eq) in files {
        let full_path = repo_root.join(rel_path);
        let source = fs::read_to_string(&full_path)
            .unwrap_or_else(|e| panic!("failed to read {rel_path}: {e}"));
        let formatted = assert_roundtrip(&source, rel_path, strict_ast_eq);
        // Ensure `if / else if / else` files never desugar to `match`.
        if source.contains("else if") {
            assert!(
                formatted.contains("else if"),
                "{rel_path}: must preserve `else if` syntax"
            );
        }
    }
}

#[test]
fn preserves_imports_comments_and_roundtrips() {
    let source = r#"// Header comment
import "common/types.ax"; // inline import comment
import /* path comment */ "sub/my\"file.ax"

// Between imports and types
type Wrapper = {
    value: Int,
}

import "helpers.ax";

fn get(w: Wrapper) -> Int {
    w.value
}

// EOF comment
"#;

    let original = parse_file_with_imports(source).expect("original must parse");
    let formatted = format_source(source).expect("format_source must succeed");
    let reparsed = parse_file_with_imports(&formatted).expect("formatted must parse");

    assert_eq!(original, reparsed, "ParsedFile mismatch:\n{formatted}");
    assert_eq!(
        extract_comments(source),
        extract_comments(&formatted),
        "comments mismatch:\n{formatted}"
    );
    assert!(
        formatted.contains("import \"common/types.ax\"; // inline import comment"),
        "{formatted}"
    );
    assert!(
        formatted.contains("import /* path comment */ \"sub/my\\\"file.ax\""),
        "{formatted}"
    );
    assert!(formatted.contains("import \"helpers.ax\";"), "{formatted}");
    assert_eq!(
        formatted,
        format_source(&formatted).expect("second format must succeed"),
        "formatter must be idempotent"
    );

    // Invalid empty import must fail formatting.
    assert!(format_source("import \"\";\n").is_err());

    // Enum followed directly by import keeps import at indent 0.
    let enum_then_import =
        "type Color =\n    | Red\n    | Blue\n// before import\nimport \"util.ax\";\n";
    let fmt_enum = format_source(enum_then_import).expect("enum + import must format");
    assert_eq!(
        parse_file_with_imports(enum_then_import).unwrap(),
        parse_file_with_imports(&fmt_enum).unwrap()
    );
    assert!(
        fmt_enum.contains("\n// before import\nimport \"util.ax\";\n"),
        "{fmt_enum}"
    );
}

#[test]
fn preserves_aliased_imports_and_qualified_syntax() {
    let source = r#"// Namespaced imports
import "a.ax" as A; // alias A
import "b.ax" /* mid */ as /* kw */ B
import "c.ax" as C;

fn demo(p: Option<A.Point>) -> A.Point
    with [A.Logger]
{
    let q = A.Point { x: 1, y: 2 };
    match p {
        A.Status.Err(c) => A.Point { x: c, y: 0 },
        _ => q,
    }
}
"#;

    let original = parse_file_with_imports(source).expect("original must parse");
    let formatted = format_source(source).expect("format_source must succeed");
    let reparsed = parse_file_with_imports(&formatted).expect("formatted must parse");

    assert_eq!(original, reparsed, "ParsedFile mismatch:\n{formatted}");
    assert_eq!(
        extract_comments(source),
        extract_comments(&formatted),
        "comments mismatch:\n{formatted}"
    );
    assert!(
        formatted.contains("import \"a.ax\" as A; // alias A"),
        "{formatted}"
    );
    assert!(
        formatted.contains("import \"b.ax\" /* mid */ as /* kw */ B"),
        "{formatted}"
    );
    assert!(formatted.contains("with [A.Logger]"), "{formatted}");
    assert!(formatted.contains("A.Point { x: 1, y: 2 }"), "{formatted}");
    assert!(formatted.contains("A.Status.Err(c)"), "{formatted}");
    assert!(formatted.contains("Option<A.Point>"), "{formatted}");
    assert_eq!(
        formatted,
        format_source(&formatted).expect("second format must succeed"),
        "formatter must be idempotent"
    );
}

#[test]
fn formats_lists_indexing_ranges_and_quantifiers_preserving_comments() {
    let source = r#"
fn check(xs: List<Int>, target: Int) -> Bool
    with [Logger] // keep space before [Logger]
    requires {
        // non-empty list
        forall i in 0 .. len(xs) { xs [i] >= 0 },
    }
    ensures {
        exists j in 0..xs.len() { xs[j] == target },
    }
{
    let ys = [ 1, 2 ]; // keep space after =
    let z = get(ys) [0]; // tight after )
    forall i in 0..len(ys) { ys[i] >= z }
}
"#;

    let original = parse_file_with_imports(source).expect("original must parse");
    let formatted = format_source(source).expect("format_source must succeed");
    let reparsed = parse_file_with_imports(&formatted).expect("formatted must parse");

    assert_eq!(original, reparsed, "ParsedFile mismatch:\n{formatted}");
    assert_eq!(
        extract_comments(source),
        extract_comments(&formatted),
        "comments mismatch:\n{formatted}"
    );
    assert!(formatted.contains("with [Logger]"), "{formatted}");
    assert!(formatted.contains("let ys = [1, 2];"), "{formatted}");
    assert!(formatted.contains("get(ys)[0];"), "{formatted}");
    assert!(formatted.contains("0..len(xs)"), "{formatted}");
    assert!(formatted.contains("xs[i] >= 0"), "{formatted}");
    assert!(formatted.contains("exists j in 0..xs.len()"), "{formatted}");
    assert_eq!(
        formatted,
        format_source(&formatted).expect("second format must succeed"),
        "formatter must be idempotent"
    );
}

#[test]
fn keeps_contract_and_invariant_braces_inline_and_repairs_split_output() {
    let clean = r#"type Account = {
    id: Int,
    balance: Decimal,
} invariant {
    id > 0,
    balance >= 0.0d,
}

fn deposit(a: Account, amount: Decimal) -> Account
    requires {
        amount > 0.0d,
    }
    ensures {
        result.id == a.id,
        result.balance == a.balance + amount,
    }
{
    { ...a, balance: a.balance + amount }
}
"#;

    let formatted = assert_roundtrip(clean, "inline_contract_braces", true);
    assert_eq!(
        formatted, clean,
        "already formatted source must be unchanged"
    );
    assert!(!formatted.contains("requires\n{"), "{formatted}");
    assert!(!formatted.contains("ensures\n{"), "{formatted}");
    assert!(formatted.contains("} invariant {"), "{formatted}");
    assert!(
        formatted.contains("    requires {\n        amount > 0.0d,\n    }"),
        "{formatted}"
    );
    assert!(
        formatted.contains("    ensures {\n        result.id == a.id,\n        result.balance == a.balance + amount,\n    }\n{\n"),
        "{formatted}"
    );

    // Previously mangled `requires\n{` / `ensures\n{` must be repaired cleanly.
    let mangled = r#"type Account = {
    id: Int,
    balance: Decimal,
} invariant {
    id > 0,
    balance >= 0.0d,
}

fn deposit(a: Account, amount: Decimal) -> Account
    requires
{
    amount > 0.0d,
}
    ensures
{
    result.id == a.id,
    result.balance == a.balance + amount,
}
{
    { ...a, balance: a.balance + amount }
}
"#;
    let repaired = assert_roundtrip(mangled, "repair_split_contract_braces", true);
    assert_eq!(
        repaired, clean,
        "mangled contract braces must repair to canonical form:\n{repaired}"
    );

    // Single-line and comment-separated contract clauses remain valid and properly indented.
    let commented = r#"fn clamp(x: Int) -> Int
    requires // must stay bounded
    {
        x >= -10,
    }
    ensures { x >= 0 }
{
    if x < 0 { 0 } else { x }
}
"#;
    let fmt_commented = assert_roundtrip(commented, "commented_contract_braces", true);
    assert!(
        fmt_commented
            .contains("    requires // must stay bounded\n    {\n        x >= -10,\n    }"),
        "{fmt_commented}"
    );
    assert!(
        fmt_commented.contains("    ensures { x >= 0 }\n{\n"),
        "{fmt_commented}"
    );
}

#[test]
fn crlf_formats_identically_to_lf() {
    let lf = r#"type Item = {
    qty: Int,
} invariant {
    qty >= 0,
}

fn bump(item: Item) -> Item
    requires {
        item.qty < 100,
    }
    ensures {
        result.qty == item.qty + 1,
    }
{
    { ...item, qty: item.qty + 1 }
}
"#;
    let crlf = lf.replace('\n', "\r\n");
    let fmt_lf = format_source(lf).expect("LF format must succeed");
    let fmt_crlf = format_source(&crlf).expect("CRLF format must succeed");
    assert_eq!(fmt_lf, fmt_crlf, "CRLF input must format identically to LF");
    assert!(
        !fmt_crlf.contains('\r'),
        "formatted output must use LF only"
    );
    assert_eq!(fmt_lf, lf, "input should already be canonically formatted");
}
