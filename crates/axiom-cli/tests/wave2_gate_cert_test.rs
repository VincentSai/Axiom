use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

fn run_axiom(args: &[&str]) -> Output {
    Command::new(axiom_bin())
        .args(args)
        .output()
        .expect("axiom binary should execute")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("path should be valid UTF-8")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn assert_ok(out: &Output, label: &str) {
    assert!(
        out.status.success(),
        "{label} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn assert_fail(out: &Output, label: &str) {
    assert!(
        !out.status.success(),
        "{label} unexpectedly succeeded\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(label: &str) -> Self {
        let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("axiom-wave2-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, content).expect("write temp file");
        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn multi_file_ledger_cert_tracks_and_detects_tampered_import() {
    let temp = TestDir::new("multifile_cert");
    let src_dir = repo_root().join("examples").join("multi_file_ledger");
    let dst_ledger = temp.path.join("ledger.ax");
    let dst_types = temp.path.join("types.ax");
    fs::copy(src_dir.join("ledger.ax"), &dst_ledger).expect("copy ledger.ax");
    fs::copy(src_dir.join("types.ax"), &dst_types).expect("copy types.ax");

    let cert_path = temp.path.join("ledger.cert.json");
    let verify_out = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        "--emit-cert",
        path_str(&cert_path),
        path_str(&dst_ledger),
    ]);
    assert_ok(&verify_out, "verify multi_file_ledger --emit-cert");

    let cert_json: Value =
        serde_json::from_str(&fs::read_to_string(&cert_path).expect("read cert"))
            .expect("parse cert JSON");
    let imported = cert_json["files"][0]["imported_files"]
        .as_array()
        .expect("imported_files should be recorded");
    assert_eq!(imported.len(), 1, "expected 1 imported file in cert");
    assert!(
        imported[0]["path"]
            .as_str()
            .expect("import path string")
            .ends_with("types.ax"),
        "expected types.ax in imported_files, got: {imported:?}"
    );

    let audit_ok = run_axiom(&["audit-cert", path_str(&cert_path), "--require-strong"]);
    assert_ok(&audit_ok, "audit-cert --require-strong before tamper");

    // Tamper with imported dependency `types.ax`.
    let mut types_src = fs::read_to_string(&dst_types).expect("read types.ax");
    types_src.push_str("\n// tampered\n");
    fs::write(&dst_types, types_src).expect("tamper types.ax");

    let audit_tampered = run_axiom(&[
        "audit-cert",
        path_str(&cert_path),
        "--require-strong",
        "--json",
    ]);
    assert_fail(&audit_tampered, "audit-cert after tampering types.ax");
    let report: Value =
        serde_json::from_slice(&audit_tampered.stdout).expect("parse audit-cert JSON");
    assert_eq!(report["passed"], false);
    assert_eq!(report["facts"]["files_match"], false);
}

#[test]
fn truncated_max_mutants_cert_fails_require_strong_while_uncapped_passes() {
    let temp = TestDir::new("cert_truncation");
    let escrow = repo_root().join("examples").join("escrow_ledger.ax");

    let truncated_cert = temp.path.join("escrow.truncated.cert.json");
    let verify_trunc = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--max-mutants",
        "1",
        "--emit-cert",
        path_str(&truncated_cert),
        path_str(&escrow),
    ]);
    assert_ok(&verify_trunc, "verify escrow_ledger --max-mutants 1");

    let audit_trunc = run_axiom(&[
        "audit-cert",
        path_str(&truncated_cert),
        "--require-strong",
        "--json",
    ]);
    assert_fail(
        &audit_trunc,
        "audit-cert --require-strong on truncated cert",
    );
    let trunc_report: Value =
        serde_json::from_slice(&audit_trunc.stdout).expect("parse truncated audit JSON");
    assert_eq!(trunc_report["facts"]["all_strong"], false);

    let full_cert = temp.path.join("escrow.full.cert.json");
    let verify_full = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--emit-cert",
        path_str(&full_cert),
        path_str(&escrow),
    ]);
    assert_ok(&verify_full, "verify escrow_ledger uncapped");

    let audit_full = run_axiom(&["audit-cert", path_str(&full_cert), "--require-strong"]);
    assert_ok(&audit_full, "audit-cert --require-strong on uncapped cert");
}

#[test]
fn import_path_traversal_and_absolute_paths_fail_verify_and_check() {
    let temp = TestDir::new("import_traversal");
    let outside = temp.write("outside.ax", "type Secret = { code: Int }\n");
    let rel_entry = temp.write(
        "project/main.ax",
        "import \"../outside.ax\";\nfn id(x: Int) -> Int { x }\n",
    );
    let abs_path_literal = path_str(&outside).replace('\\', "/");
    let abs_entry = temp.write(
        "project/abs_main.ax",
        &format!("import \"{abs_path_literal}\";\nfn id(x: Int) -> Int {{ x }}\n"),
    );

    for (label, entry) in [("parent-traversal", &rel_entry), ("absolute", &abs_entry)] {
        let check_out = run_axiom(&["check", path_str(entry)]);
        assert_fail(&check_out, &format!("check {label} import"));

        let verify_out = run_axiom(&["verify", path_str(entry)]);
        assert_fail(&verify_out, &format!("verify {label} import"));
        let stdout = String::from_utf8_lossy(&verify_out.stdout);
        assert!(
            stdout.contains("escapes root directory"),
            "expected path-traversal diagnosis for {label}, got:\n{stdout}"
        );
    }
}

#[test]
fn export_ffi_wit_and_bridge_fail_closed_on_contract_violation_and_allow_override() {
    let temp = TestDir::new("emission_gates");
    let buggy = temp.write(
        "buggy.ax",
        r#"
        type EntitySnapshot = { id: Int, hp: Decimal }
        type PlayerInput = { move_x: Float, move_y: Float, is_firing: Bool }

        fn buggy_sub(a: Int, b: Int) -> Int
            requires { a > 0 }
            ensures { result > 0 }
        {
            a - b
        }
        "#,
    );
    let bridge_dir = temp.path.join("unity_out");

    // 1. export-ffi --lang rust-adapter
    let ffi_fail = run_axiom(&["export-ffi", path_str(&buggy), "--lang", "rust-adapter"]);
    assert_fail(&ffi_fail, "export-ffi rust-adapter on violating contract");
    assert!(
        String::from_utf8_lossy(&ffi_fail.stderr).contains("formal verification gate failed"),
        "expected gate error from export-ffi, got: {}",
        String::from_utf8_lossy(&ffi_fail.stderr)
    );
    let ffi_ok = run_axiom(&[
        "export-ffi",
        path_str(&buggy),
        "--lang",
        "rust-adapter",
        "--unsafe-unverified",
    ]);
    assert_ok(&ffi_ok, "export-ffi rust-adapter --unsafe-unverified");

    // 2. export-wit
    let wit_fail = run_axiom(&["export-wit", path_str(&buggy)]);
    assert_fail(&wit_fail, "export-wit on violating contract");
    assert!(
        String::from_utf8_lossy(&wit_fail.stderr).contains("formal verification gate failed"),
        "expected gate error from export-wit, got: {}",
        String::from_utf8_lossy(&wit_fail.stderr)
    );
    let wit_ok = run_axiom(&["export-wit", path_str(&buggy), "--unsafe-unverified"]);
    assert_ok(&wit_ok, "export-wit --unsafe-unverified");

    // 3. bridge --target unity
    let bridge_fail = run_axiom(&[
        "bridge",
        path_str(&buggy),
        "--target",
        "unity",
        "--out",
        path_str(&bridge_dir),
    ]);
    assert_fail(&bridge_fail, "bridge unity on violating contract");
    assert!(
        String::from_utf8_lossy(&bridge_fail.stderr).contains("formal verification gate failed"),
        "expected gate error from bridge, got: {}",
        String::from_utf8_lossy(&bridge_fail.stderr)
    );
    let bridge_ok = run_axiom(&[
        "bridge",
        path_str(&buggy),
        "--target",
        "unity",
        "--out",
        path_str(&bridge_dir),
        "--unsafe-unverified",
    ]);
    assert_ok(&bridge_ok, "bridge unity --unsafe-unverified");
}

#[test]
fn export_wit_guest_rust_emits_bindgen_glue_for_escrow_ledger() {
    let escrow = repo_root().join("examples").join("escrow_ledger.ax");
    let out = run_axiom(&["export-wit", path_str(&escrow), "--guest-rust"]);
    assert_ok(&out, "export-wit --guest-rust escrow_ledger.ax");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("wit_bindgen::generate!"),
        "expected wit_bindgen::generate! in guest glue:\n{stdout}"
    );
    assert!(
        stdout.contains("impl Guest for AxiomGuest"),
        "expected impl Guest for AxiomGuest in guest glue:\n{stdout}"
    );
    assert!(
        stdout.contains("export!(AxiomGuest);"),
        "expected export!(AxiomGuest); in guest glue:\n{stdout}"
    );
}

#[test]
fn check_detects_effect_violation_and_type_error_with_holes() {
    let temp = TestDir::new("check_static_with_holes");

    let effect_bad = temp.write(
        "effect_bad.ax",
        r#"
        effect Log {
            fn write(msg: String) -> Unit;
        }

        fn pending(x: Int) -> Int {
            ?todo_impl
        }

        fn bad_caller() -> Unit {
            Log.write("hi")
        }
        "#,
    );
    let effect_out = run_axiom(&["check", path_str(&effect_bad)]);
    assert_fail(&effect_out, "check with EffectViolation and hole");
    let effect_stderr = String::from_utf8_lossy(&effect_out.stderr);
    assert!(
        effect_stderr.contains("error in `") && effect_stderr.contains("hint:"),
        "expected error and hint on stderr for EffectViolation, got:\n{effect_stderr}"
    );

    let type_bad = temp.write(
        "type_bad.ax",
        r#"
        fn pending(x: Int) -> Int {
            ?todo_impl
        }

        fn wrong_return() -> Int {
            true
        }
        "#,
    );
    let type_out = run_axiom(&["check", path_str(&type_bad)]);
    assert_fail(&type_out, "check with TypeError and hole");
    let type_stderr = String::from_utf8_lossy(&type_out.stderr);
    assert!(
        type_stderr.contains("error in `")
            && type_stderr.contains("wrong_return")
            && type_stderr.contains("hint:"),
        "expected error and hint on stderr for TypeError, got:\n{type_stderr}"
    );
}

#[test]
fn check_succeeds_on_multi_file_ledger() {
    let ledger = repo_root()
        .join("examples")
        .join("multi_file_ledger")
        .join("ledger.ax");
    let out = run_axiom(&["check", path_str(&ledger)]);
    assert_ok(&out, "axiom check multi_file_ledger/ledger.ax");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.starts_with("OK ")
            && stdout.contains("type(s),")
            && stdout.contains("effect(s),")
            && stdout.contains("function(s),")
            && stdout.contains("0 unresolved hole(s)"),
        "unexpected axiom check output:\n{stdout}"
    );
}

#[test]
fn unsafe_unverified_emission_still_typechecks_sibling_hole_free_functions() {
    let temp = TestDir::new("unsafe_hole_typecheck");
    let src = temp.write(
        "hole_and_type_error.ax",
        r#"
        fn pending(x: Int) -> Int {
            ?todo_impl
        }

        fn wrong_return() -> Int {
            true
        }
        "#,
    );
    let out = run_axiom(&["emit-rust", path_str(&src), "--unsafe-unverified"]);
    assert_fail(
        &out,
        "emit-rust --unsafe-unverified with hole and sibling TypeError",
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("wrong_return"),
        "expected sibling TypeError for wrong_return, got:\n{stderr}"
    );
}

#[test]
fn fmt_canonical_ast_preserves_imports_and_passes_check() {
    let temp = TestDir::new("fmt_canonical_imports");
    let src_dir = repo_root().join("examples").join("multi_file_ledger");
    let dst_ledger = temp.path.join("ledger.ax");
    let dst_types = temp.path.join("types.ax");
    fs::copy(src_dir.join("ledger.ax"), &dst_ledger).expect("copy ledger.ax");
    fs::copy(src_dir.join("types.ax"), &dst_types).expect("copy types.ax");

    let fmt_out = run_axiom(&["fmt", "--canonical-ast", path_str(&dst_ledger)]);
    assert_ok(&fmt_out, "fmt --canonical-ast multi_file_ledger/ledger.ax");

    let formatted = fs::read_to_string(&dst_ledger).expect("read formatted ledger.ax");
    assert!(
        formatted.starts_with("import \"types.ax\";\n\n"),
        "expected canonical output to preserve leading import and blank separator, got:\n{formatted}"
    );

    let check_out = run_axiom(&["check", path_str(&dst_ledger)]);
    assert_ok(&check_out, "axiom check after fmt --canonical-ast");
}

#[test]
fn export_smt2_includes_invariant_only_pure_function() {
    let temp = TestDir::new("export_smt2_invariant_only");
    let src = temp.write(
        "account_inv.ax",
        r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn make_account(id: Int, balance: Decimal) -> Account
            requires { balance >= 0.0d }
        {
            Account { id: id, balance: balance }
        }
        "#,
    );

    let out = run_axiom(&["export-smt2", path_str(&src)]);
    assert_ok(&out, "export-smt2 invariant-only pure function");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("; === Function: make_account ==="),
        "expected make_account query in SMT-LIB2 export, got:\n{stdout}"
    );
    assert!(
        stdout.contains("(check-sat)"),
        "expected (check-sat) in SMT-LIB2 export, got:\n{stdout}"
    );
}

#[test]
fn db_put_and_export_resolves_multi_file_imports() {
    let temp = TestDir::new("db_put_multifile");
    let ledger = repo_root()
        .join("examples")
        .join("multi_file_ledger")
        .join("ledger.ax");
    let db_path = temp.path.join("astdb.json");

    let put_out = run_axiom(&["db", "put", path_str(&ledger), "--db", path_str(&db_path)]);
    assert_ok(&put_out, "axiom db put multi_file_ledger/ledger.ax");
    let hash = String::from_utf8_lossy(&put_out.stdout).trim().to_owned();
    assert!(
        !hash.is_empty(),
        "expected non-empty module hash from db put"
    );

    let export_out = run_axiom(&["db", "export", &hash, "--db", path_str(&db_path)]);
    assert_ok(&export_out, "axiom db export multi_file_ledger hash");
    let exported = String::from_utf8_lossy(&export_out.stdout);
    assert!(
        exported.contains("type Account"),
        "expected imported `type Account` in exported module, got:\n{exported}"
    );
    assert!(
        exported.contains("fn sweep_to_reserve"),
        "expected entry `fn sweep_to_reserve` in exported module, got:\n{exported}"
    );
}

#[test]
fn pool_solve_apply_patches_hole_in_imported_file() {
    let temp = TestDir::new("pool_solve_apply_import");
    let helper_comment = "// preserved helper comment";
    let helper_path = temp.write(
        "helper.ax",
        &format!(
            r#"{helper_comment}
fn safe_abs(x: Int) -> Int
    requires {{
        x > -1000000000,
        x < 1000000000,
    }}
    ensures {{
        result >= 0,
        result == x || result == -x,
    }}
{{
    ?abs_hole
}}
"#
        ),
    );
    let main_src = r#"import "helper.ax";

fn double_abs(x: Int) -> Int
    requires {
        x > -100000000,
        x < 100000000,
    }
    ensures {
        result >= 0,
    }
{
    safe_abs(x) * 2
}
"#;
    let main_path = temp.write("main.ax", main_src);

    let solve_out = run_axiom(&[
        "pool",
        "solve",
        path_str(&main_path),
        "--hole",
        "abs_hole",
        "--engine",
        "mock",
        "--apply",
    ]);
    assert_ok(&solve_out, "pool solve main.ax --hole abs_hole --apply");
    let solve_stdout = String::from_utf8_lossy(&solve_out.stdout);
    assert!(
        solve_stdout.contains("helper.ax"),
        "expected output to report patching helper.ax, got:\n{solve_stdout}"
    );

    let patched_helper = fs::read_to_string(&helper_path).expect("read patched helper.ax");
    assert!(
        patched_helper.contains(helper_comment),
        "expected helper comment to be preserved, got:\n{patched_helper}"
    );
    assert!(
        !patched_helper.contains("?abs_hole"),
        "expected `?abs_hole` to be replaced in helper.ax, got:\n{patched_helper}"
    );

    let unchanged_main = fs::read_to_string(&main_path).expect("read main.ax");
    assert_eq!(unchanged_main, main_src, "main.ax should remain unmodified");

    let verify_out = run_axiom(&["verify", path_str(&main_path), "--strict"]);
    assert_ok(
        &verify_out,
        "verify main.ax --strict after patching helper.ax",
    );
}
