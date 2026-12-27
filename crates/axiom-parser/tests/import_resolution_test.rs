use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use axiom_parser::{
    load_module_with_imports, load_module_with_imports_from_source, parse_file_with_imports,
    parse_module, ImportDecl, LoadError,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "axiom_import_test_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("failed to create temp dir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("failed to create parent dir");
        }
        fs::write(&full, content).expect("failed to write test file");
        full
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn basic_two_file_import() {
    let dir = TempDir::new("basic");
    let types_path = dir.write(
        "types.ax",
        r#"
type Account = {
    id: Int,
    balance: Decimal,
}
effect Ledger {
    fn log(amount: Decimal): ()
}
"#,
    );
    let main_path = dir.write(
        "main.ax",
        r#"
import "types.ax";

fn get_balance(a: Account) -> Decimal {
    a.balance
}
"#,
    );

    let (module, loaded) = load_module_with_imports(&main_path).expect("import should succeed");
    assert_eq!(module.types.len(), 1);
    assert_eq!(module.effects.len(), 1);
    assert_eq!(module.functions.len(), 1);
    assert_eq!(module.functions[0].name, "get_balance");

    let expected_loaded = vec![
        fs::canonicalize(&types_path).unwrap(),
        fs::canonicalize(&main_path).unwrap(),
    ];
    assert_eq!(loaded, expected_loaded);
}

#[test]
fn diamond_import_deduplicates_and_preserves_topo_order() {
    let dir = TempDir::new("diamond");
    let common = dir.write("common.ax", "type Money = { cents: Int }\n");
    let left = dir.write(
        "sub/left.ax",
        r#"
import "../common.ax";
fn left_val(m: Money) -> Int { m.cents }
"#,
    );
    let right = dir.write(
        "sub/right.ax",
        r#"
import "../common.ax"
fn right_val(m: Money) -> Int { m.cents + 1 }
"#,
    );
    let entry = dir.write(
        "entry.ax",
        r#"
import "sub/left.ax";
import "sub/right.ax";
fn total(m: Money) -> Int { left_val(m) + right_val(m) }
"#,
    );

    let (module, loaded) = load_module_with_imports(&entry).expect("diamond should succeed");
    assert_eq!(module.types.len(), 1, "common type must not be duplicated");
    let fn_names: Vec<&str> = module.functions.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(fn_names, vec!["left_val", "right_val", "total"]);

    let expected_loaded = vec![
        fs::canonicalize(&common).unwrap(),
        fs::canonicalize(&left).unwrap(),
        fs::canonicalize(&right).unwrap(),
        fs::canonicalize(&entry).unwrap(),
    ];
    assert_eq!(loaded, expected_loaded);
}

#[test]
fn circular_import_is_rejected_with_chain() {
    let dir = TempDir::new("cycle");
    let a = dir.write("a.ax", "import \"b.ax\";\nfn fa() -> Int { 1 }\n");
    let b = dir.write("b.ax", "import \"c.ax\";\nfn fb() -> Int { 2 }\n");
    let c = dir.write("c.ax", "import \"a.ax\";\nfn fc() -> Int { 3 }\n");

    let err = load_module_with_imports(&a).expect_err("circular import must fail");
    match err {
        LoadError::CircularImport { chain } => {
            let ca = fs::canonicalize(&a).unwrap();
            let cb = fs::canonicalize(&b).unwrap();
            let cc = fs::canonicalize(&c).unwrap();
            assert_eq!(chain, vec![ca.clone(), cb, cc, ca]);
        }
        other => panic!("expected CircularImport, got {other:?}"),
    }
}

#[test]
fn missing_import_is_rejected() {
    let dir = TempDir::new("missing");
    let entry = dir.write(
        "entry.ax",
        "import \"does_not_exist.ax\";\nfn ok() -> Int { 1 }\n",
    );

    let err = load_module_with_imports(&entry).expect_err("missing import must fail");
    match err {
        LoadError::Io { path, message } => {
            assert!(
                path.ends_with("does_not_exist.ax"),
                "unexpected path: {}",
                path.display()
            );
            assert!(!message.is_empty());
        }
        other => panic!("expected LoadError::Io, got {other:?}"),
    }
}

#[test]
fn empty_import_path_is_rejected() {
    let err = parse_file_with_imports("import \"\";\nfn ok() -> Int { 1 }\n")
        .expect_err("empty import path must fail");
    assert!(
        err.message.contains("empty"),
        "unexpected error message: {}",
        err.message
    );

    let err_ws = parse_file_with_imports("import \"   \";\n")
        .expect_err("whitespace-only import path must fail");
    assert!(err_ws.message.contains("empty"));
}

#[test]
fn syntax_error_in_imported_file_reports_path() {
    let dir = TempDir::new("bad_syntax");
    let bad = dir.write("broken.ax", "fn bad( -> Int { 1 }\n");
    let entry = dir.write("entry.ax", "import \"broken.ax\";\nfn ok() -> Int { 1 }\n");

    let err = load_module_with_imports(&entry).expect_err("syntax error must fail");
    match &err {
        LoadError::Parse { path, error } => {
            assert_eq!(path, &fs::canonicalize(&bad).unwrap());
            assert_eq!(error.line, 1);
        }
        other => panic!("expected LoadError::Parse, got {other:?}"),
    }
    assert!(err.to_string().contains("broken.ax"));
}

#[test]
fn parse_file_with_imports_and_parse_module_accept_interleaved_imports() {
    let source = r#"
import "a.ax";
type Foo = { x: Int }
import "b.ax"
fn f(v: Foo) -> Int { v.x }
import "c.ax";
"#;
    let parsed = parse_file_with_imports(source).expect("should parse");
    assert_eq!(
        parsed.imports,
        vec![
            ImportDecl {
                path: "a.ax".into(),
                alias: None,
            },
            ImportDecl {
                path: "b.ax".into(),
                alias: None,
            },
            ImportDecl {
                path: "c.ax".into(),
                alias: None,
            },
        ]
    );
    assert_eq!(parsed.module.types.len(), 1);
    assert_eq!(parsed.module.functions.len(), 1);

    let module_only = parse_module(source).expect("parse_module should accept imports");
    assert_eq!(module_only, parsed.module);
}

#[test]
fn path_traversal_parent_escape_is_rejected() {
    let outer = TempDir::new("traversal_outer");
    let _secret = outer.write("outside.ax", "type Secret = { x: Int }\n");
    let entry = outer.write(
        "proj/entry.ax",
        "import \"../outside.ax\";\nfn ok() -> Int { 1 }\n",
    );

    let err = load_module_with_imports(&entry).expect_err("parent traversal must be rejected");
    match &err {
        LoadError::PathTraversal { path, root } => {
            assert!(
                path.ends_with("outside.ax"),
                "unexpected path: {}",
                path.display()
            );
            assert_eq!(root, &fs::canonicalize(entry.parent().unwrap()).unwrap());
        }
        other => panic!("expected LoadError::PathTraversal, got {other:?}"),
    }
    assert!(std::error::Error::source(&err).is_none());
    assert!(err.to_string().contains("escapes root directory"));
}

#[test]
fn absolute_unix_and_windows_import_paths_are_rejected() {
    let dir = TempDir::new("abs_imports");
    let entry_unix = dir.write("unix.ax", "import \"/etc/passwd\";\nfn ok() -> Int { 1 }\n");
    let err_unix = load_module_with_imports(&entry_unix).expect_err("unix abs path must fail");
    match err_unix {
        LoadError::PathTraversal { path, .. } => {
            assert_eq!(path, PathBuf::from("/etc/passwd"));
        }
        other => panic!("expected LoadError::PathTraversal, got {other:?}"),
    }

    let entry_win = dir.write(
        "win.ax",
        "import \"C:\\\\Windows\\\\win.ini\";\nfn ok() -> Int { 1 }\n",
    );
    let err_win = load_module_with_imports(&entry_win).expect_err("windows drive path must fail");
    match err_win {
        LoadError::PathTraversal { path, .. } => {
            assert_eq!(path, PathBuf::from(r"C:\Windows\win.ini"));
        }
        other => panic!("expected LoadError::PathTraversal, got {other:?}"),
    }
}

#[test]
fn valid_sibling_and_subdir_imports_succeed() {
    let dir = TempDir::new("valid_rel");
    let _helper = dir.write("nested/helper.ax", "fn helper(x: Int) -> Int { x + 1 }\n");
    let _sibling = dir.write("sibling.ax", "type Pair = { a: Int, b: Int }\n");
    let entry = dir.write(
        "main.ax",
        "import \"sibling.ax\";\nimport \"nested/helper.ax\";\nfn run(p: Pair) -> Int { helper(p.a) }\n",
    );

    let (module, loaded) = load_module_with_imports(&entry).expect("valid imports should succeed");
    assert_eq!(module.types.len(), 1);
    assert_eq!(module.functions.len(), 2);
    assert_eq!(loaded.len(), 3);
}

#[test]
fn load_from_source_resolves_imports_and_enforces_root_boundary() {
    let outer = TempDir::new("from_source");
    let _outside = outer.write("outside.ax", "type Outside = { z: Int }\n");
    let sibling = outer.write("proj/defs.ax", "type Item = { v: Int }\n");
    let virtual_entry = outer.path.join("proj").join("unsaved.ax");

    let (module, loaded) = load_module_with_imports_from_source(
        &virtual_entry,
        "import \"defs.ax\";\nfn get_v(i: Item) -> Int { i.v }\n",
    )
    .expect("in-memory loader should resolve sibling import");
    assert_eq!(module.types.len(), 1);
    assert_eq!(module.functions.len(), 1);
    assert_eq!(loaded[0], fs::canonicalize(&sibling).unwrap());
    assert_eq!(
        loaded[1],
        fs::canonicalize(virtual_entry.parent().unwrap())
            .unwrap()
            .join("unsaved.ax")
    );

    let err_escape = load_module_with_imports_from_source(
        &virtual_entry,
        "import \"../outside.ax\";\nfn bad() -> Int { 0 }\n",
    )
    .expect_err("in-memory loader must reject parent traversal");
    assert!(matches!(err_escape, LoadError::PathTraversal { .. }));

    let err_abs = load_module_with_imports_from_source(
        &virtual_entry,
        "import \"/etc/passwd\";\nfn bad() -> Int { 0 }\n",
    )
    .expect_err("in-memory loader must reject absolute import");
    assert!(matches!(err_abs, LoadError::PathTraversal { .. }));

    let existing_entry = outer.write(
        "proj/existing.ax",
        "import \"back.ax\";\nfn e() -> Int { 1 }\n",
    );
    let _back = outer.write(
        "proj/back.ax",
        "import \"existing.ax\";\nfn b() -> Int { 2 }\n",
    );
    let err_cycle = load_module_with_imports_from_source(
        &existing_entry,
        "import \"back.ax\";\nfn e() -> Int { 1 }\n",
    )
    .expect_err("in-memory loader must detect circular imports");
    assert!(matches!(err_cycle, LoadError::CircularImport { .. }));
}

#[test]
fn parse_import_alias_validation() {
    let parsed = parse_file_with_imports(
        r#"
import "v1.ax" as V1;
import "v2.ax" as _v2
"#,
    )
    .expect("valid aliases should parse");
    assert_eq!(
        parsed.imports[0],
        ImportDecl {
            path: "v1.ax".into(),
            alias: Some("V1".into()),
        }
    );
    assert_eq!(parsed.imports[0].format_source(), "import \"v1.ax\" as V1;");
    assert_eq!(parsed.imports[1].alias.as_deref(), Some("_v2"));

    // Duplicate alias rejected
    let dup = parse_file_with_imports("import \"a.ax\" as A;\nimport \"b.ax\" as A;\n")
        .expect_err("duplicate alias must fail");
    assert!(dup.message.contains("duplicate import alias `A`"), "{dup}");

    // `_` alias rejected
    assert!(parse_file_with_imports("import \"a.ax\" as _;\n").is_err());

    // Digit-leading alias rejected
    assert!(parse_file_with_imports("import \"a.ax\" as 1a;\n").is_err());

    // Keyword aliases rejected
    for kw in [
        "import",
        "as",
        "type",
        "effect",
        "fn",
        "ghost",
        "with",
        "requires",
        "ensures",
        "invariant",
        "let",
        "return",
        "if",
        "else",
        "match",
        "true",
        "false",
        "is",
        "self",
        "result",
    ] {
        let src = format!("import \"a.ax\" as {kw};\n");
        assert!(
            parse_file_with_imports(&src).is_err(),
            "reserved keyword `{kw}` must be rejected as alias"
        );
    }
}

#[test]
fn aliased_imports_resolve_collisions_and_diamond_order_independently() {
    let dir = TempDir::new("ns_collisions");
    dir.write(
        "common.ax",
        r#"
type Shared = { v: Int }
fn id_shared(s: Shared) -> Int { s.v }
"#,
    );
    dir.write(
        "v1.ax",
        r#"
import "common.ax" as C;
type Point = { x: Int, y: Int }
type Status = | Ok | Err(code: Int)
effect Logger { fn emit(v: Int): Int }
ghost fn metric(p: Point) -> Int { p.x + p.y }
fn compute(p: Point, s: C.Shared) -> Int { p.x + C.id_shared(s) }
fn tag(st: Status) -> Int { match st { Ok => 0, Err(c) => c } }
fn log_it(x: Int) -> Int with [Logger] { Logger.emit(x) }
"#,
    );
    dir.write(
        "v2.ax",
        r#"
import "common.ax" as Base;
type Point = { x: Int, y: Int, z: Int }
type Status = | Ready | Err(code: Int)
effect Logger { fn emit(v: Int): Int }
ghost fn metric(p: Point) -> Int { p.x + p.y + p.z }
fn compute(p: Point, s: Base.Shared) -> Int { p.z + Base.id_shared(s) }
fn tag(st: Status) -> Int { match st { Status.Ready => 0, Status.Err(c) => c } }
fn log_it(x: Int) -> Int with [Logger] { Logger.emit(x) }
"#,
    );
    let main_a = dir.write(
        "main_a.ax",
        r#"
import "common.ax" as Shared;
import "v1.ax" as V1;
import "v2.ax" as V2;
fn run(p1: V1.Point, p2: V2.Point, s: Shared.Shared) -> Int with [V1.Logger, V2.Logger] {
    let a = V1.Point { x: 1, y: 2 };
    let b = V2.Point { x: 1, y: 2, z: 3 };
    V1.compute(a, s) + V2.compute(b, s) + V1.Logger.emit(1) + V2.Logger.emit(2)
}
fn opt_sig(p: Option<V1.Point>, r: Result<V2.Point, V1.Status>) -> List<V1.Point> {
    ?todo
}
fn match_test(s1: V1.Status, s2: V2.Status) -> Int {
    let x = match s1 { V1.Status.Ok => 1, V1.Err(c) => c };
    let y = match s2 { V2.Status.Ready => 2, V2.Status.Err(c) => c };
    x + y
}
"#,
    );
    let main_b = dir.write(
        "main_b.ax",
        r#"
import "v2.ax" as V2;
import "v1.ax" as V1;
import "common.ax" as Shared;
fn run(p1: V1.Point, p2: V2.Point, s: Shared.Shared) -> Int with [V1.Logger, V2.Logger] {
    let a = V1.Point { x: 1, y: 2 };
    let b = V2.Point { x: 1, y: 2, z: 3 };
    V1.compute(a, s) + V2.compute(b, s) + V1.Logger.emit(1) + V2.Logger.emit(2)
}
"#,
    );

    let (mod_a, loaded_a) = load_module_with_imports(&main_a).expect("main_a should load");
    let (mod_b, _) = load_module_with_imports(&main_b).expect("main_b should load");

    // common.ax deduplicated once
    assert_eq!(loaded_a.len(), 4);
    assert_eq!(
        mod_a
            .types
            .iter()
            .filter(
                |t| matches!(t, axiom_ast::TypeDef::Record { name, .. } if name.ends_with("Point"))
            )
            .count(),
        2
    );
    assert_eq!(
        mod_a
            .effects
            .iter()
            .filter(|e| e.name.ends_with("Logger"))
            .count(),
        2
    );
    assert_eq!(
        mod_a
            .functions
            .iter()
            .filter(|f| f.name.ends_with("compute"))
            .count(),
        2
    );
    assert_eq!(
        mod_a
            .functions
            .iter()
            .filter(|f| f.name.ends_with("metric"))
            .count(),
        2
    );

    // Order-independent canonical prefixes for V1 and V2
    let fns_a: std::collections::HashSet<&str> = mod_a
        .functions
        .iter()
        .filter(|f| f.name.ends_with("compute"))
        .map(|f| f.name.as_str())
        .collect();
    let fns_b: std::collections::HashSet<&str> = mod_b
        .functions
        .iter()
        .filter(|f| f.name.ends_with("compute"))
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(fns_a, fns_b);
    assert!(fns_a.contains("v1__compute") && fns_a.contains("v2__compute"));

    // Verify generic type arguments were rewritten recursively
    let opt_sig = mod_a
        .functions
        .iter()
        .find(|f| f.name == "opt_sig")
        .unwrap();
    assert_eq!(
        opt_sig.params[0].ty,
        axiom_ast::Type::Custom("Option<v1__Point>".into())
    );
    assert_eq!(
        opt_sig.params[1].ty,
        axiom_ast::Type::Custom("Result<v2__Point, v1__Status>".into())
    );
    assert_eq!(
        opt_sig.return_type,
        axiom_ast::Type::Custom("List<v1__Point>".into())
    );
}

#[test]
fn unqualified_and_aliased_coexistence_and_no_transitive_reexport() {
    let dir = TempDir::new("ns_coexist");
    dir.write(
        "inner.ax",
        "type Secret = { n: Int }\nfn secret() -> Int { 7 }\n",
    );
    dir.write(
        "mid.ax",
        r#"
import "inner.ax" as I;
fn use_inner(s: I.Secret) -> Int { I.secret() + s.n }
"#,
    );
    let entry = dir.write(
        "entry.ax",
        r#"
import "mid.ax" as M;
import "inner.ax";
fn ok(s: Secret) -> Int { secret() + M.use_inner(s) }
fn bad(x: M.Secret) -> Int { 0 }
"#,
    );

    let (module, _) = load_module_with_imports(&entry).expect("should load");
    // `inner.ax` is unqualified because `entry.ax` imports it without an alias.
    assert!(module
        .types
        .iter()
        .any(|t| matches!(t, axiom_ast::TypeDef::Record { name, .. } if name == "Secret")));
    assert!(module.functions.iter().any(|f| f.name == "secret"));
    // `mid.ax` is aliased-only, so its function is prefixed.
    assert!(module.functions.iter().any(|f| f.name == "mid__use_inner"));
    // `M.Secret` MUST stay intact because `mid.ax` imported `inner.ax` aliased (not re-exported).
    let bad = module.functions.iter().find(|f| f.name == "bad").unwrap();
    assert_eq!(bad.params[0].ty, axiom_ast::Type::Custom("M.Secret".into()));
}

#[test]
fn lexical_shadowing_and_unresolved_qualified_symbols_preserved() {
    let dir = TempDir::new("ns_shadow");
    dir.write(
        "mod_a.ax",
        "type Rec = { val: Int }\nfn foo() -> Int { 42 }\n",
    );
    let entry = dir.write(
        "entry.ax",
        r#"
import "mod_a.ax" as A;
fn shadowed_param(A: A.Rec) -> Int { A.val }
fn shadowed_let() -> Int {
    let A = A.Rec { val: 1 };
    A.val
}
fn missing_type(x: A.MissingType) -> Int { 0 }
fn missing_eff() -> Int with [A.MissingEff] { 0 }
"#,
    );

    let (module, _) = load_module_with_imports(&entry).expect("should load");
    let sp = module
        .functions
        .iter()
        .find(|f| f.name == "shadowed_param")
        .unwrap();
    assert_eq!(
        sp.params[0].ty,
        axiom_ast::Type::Custom("mod_a__Rec".into())
    );
    assert_eq!(
        sp.body,
        axiom_ast::Expr::FieldAccess {
            target: Box::new(axiom_ast::Expr::Ident("A".into())),
            field: "val".into(),
        }
    );

    let mt = module
        .functions
        .iter()
        .find(|f| f.name == "missing_type")
        .unwrap();
    assert_eq!(
        mt.params[0].ty,
        axiom_ast::Type::Custom("A.MissingType".into())
    );

    let me = module
        .functions
        .iter()
        .find(|f| f.name == "missing_eff")
        .unwrap();
    assert_eq!(me.effects, vec!["A.MissingEff"]);

    // Also verify load_module_with_imports_from_source handles aliased imports.
    let virtual_entry = dir.path.join("virtual.ax");
    let (vmod, _) = load_module_with_imports_from_source(
        &virtual_entry,
        "import \"mod_a.ax\" as A;\nfn get() -> Int { A.foo() }\n",
    )
    .expect("from_source should resolve aliased imports");
    assert!(vmod.functions.iter().any(|f| f.name == "mod_a__foo"));
}

#[test]
fn alias_qualified_record_update_rewrites_ty_name() {
    let dir = TempDir::new("ns_rec_upd");
    dir.write(
        "billing.ax",
        r#"
type Order = { total: Decimal, shipping: Decimal }
fn waive_in_module(o: Order) -> Order { Order { ...o, shipping: 0.0d } }
"#,
    );
    let entry = dir.write(
        "entry.ax",
        r#"
import "billing.ax" as Billing;
fn waive(order: Billing.Order) -> Billing.Order {
    Billing.Order { ...order, shipping: 0.0d }
}
"#,
    );

    let (module, _) = load_module_with_imports(&entry).expect("should load");
    let waive = module.functions.iter().find(|f| f.name == "waive").unwrap();
    assert!(
        matches!(
            &waive.body,
            axiom_ast::Expr::RecordUpdate { ty_name: Some(name), .. } if name == "billing__Order"
        ),
        "expected canonicalized ty_name `billing__Order`, got {:?}",
        waive.body
    );

    let waive_mod = module
        .functions
        .iter()
        .find(|f| f.name == "billing__waive_in_module")
        .unwrap();
    assert!(
        matches!(
            &waive_mod.body,
            axiom_ast::Expr::RecordUpdate { ty_name: Some(name), .. } if name == "billing__Order"
        ),
        "expected canonicalized ty_name `billing__Order` inside imported module, got {:?}",
        waive_mod.body
    );
}
