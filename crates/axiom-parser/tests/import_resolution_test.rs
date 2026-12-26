use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use axiom_parser::{
    load_module_with_imports, load_module_with_imports_from_source, parse_file_with_imports,
    parse_module, LoadError,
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
    assert_eq!(parsed.imports, vec!["a.ax", "b.ax", "c.ax"]);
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
