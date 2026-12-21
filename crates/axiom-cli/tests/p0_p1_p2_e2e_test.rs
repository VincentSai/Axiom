use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let unique = format!(
            "axiom_p0_p1_p2_e2e_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time should be valid")
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("temporary directory should be created");
        Self { path }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, content).expect("file should be written");
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

fn axiom(args: &[&str]) -> std::process::Output {
    Command::new(axiom_bin())
        .args(args)
        .output()
        .expect("CLI binary should run")
}

fn path_text(path: &Path) -> &str {
    path.to_str().expect("path should be valid UTF-8")
}

const E2E_PROGRAM: &str = r#"
type Account = {
    id: Int,
    balance: Decimal,
} invariant {
    balance >= 0.0d,
}

ghost fn total_balance(a: Account, b: Account) -> Decimal {
    a.balance + b.balance
}

fn exact_sum(a: Int, b: Int) -> Int
    requires { a >= 0, b >= 0, a < 1000, b < 1000 }
    ensures { result == a + b }
{
    a + b
}

fn weak_sum(a: Int, b: Int) -> Int
    requires { a >= 0, b >= 0, a < 1000, b < 1000 }
    ensures { result >= 0 }
{
    a + b
}

fn combined_balance(a: Account, b: Account) -> Decimal
    requires { a.balance < 1000.0d, b.balance < 1000.0d }
    ensures { result == total_balance(a, b) }
{
    a.balance + b.balance
}

fn make_account(id: Int, amount: Decimal) -> Account
    requires { amount >= 0.0d, amount < 1000.0d }
{
    Account { id: id, balance: amount }
}
"#;

#[test]
fn p0_p1_p2_verify_json_check_contract_strength() {
    let temp = TestDirectory::new();
    let file = temp.write("combined.ax", E2E_PROGRAM);

    let output = axiom(&[
        "verify",
        "--json",
        "--check-contract-strength",
        path_text(&file),
    ]);
    assert!(
        output.status.success(),
        "verify --json --check-contract-strength should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("output should be valid JSON array");
    let reports = parsed.as_array().expect("expected JSON array");

    let find_fn = |name: &str| {
        reports
            .iter()
            .find(|r| r["function_name"] == name)
            .unwrap_or_else(|| panic!("missing report for `{name}` in: {stdout}"))
    };

    let ghost_rep = find_fn("total_balance");
    assert_eq!(ghost_rep["status"], "Skipped");
    assert_eq!(ghost_rep["has_contracts"], false);

    let exact_rep = find_fn("exact_sum");
    assert_eq!(exact_rep["falsification"]["status"], "Strong");

    let weak_rep = find_fn("weak_sum");
    assert_eq!(weak_rep["falsification"]["status"], "WeakContract");
    assert!(!weak_rep["falsification"]["surviving_mutants"]
        .as_array()
        .expect("surviving_mutants array")
        .is_empty());

    let combined_rep = find_fn("combined_balance");
    let combined_obs = combined_rep["obligations"]
        .as_array()
        .expect("combined_balance obligations");
    assert!(combined_obs
        .iter()
        .any(|ob| ob["kind"].get("EnsuresClause").is_some()));

    let make_rep = find_fn("make_account");
    assert_eq!(make_rep["has_contracts"], true);
    let make_obs = make_rep["obligations"]
        .as_array()
        .expect("make_account obligations");
    assert!(make_obs
        .iter()
        .any(|ob| ob["kind"]["TypeInvariant"] == "Account"));
}

#[test]
fn p0_p1_p2_verify_strict_accepts_uncontracted_ghost_helper() {
    let temp = TestDirectory::new();
    let file = temp.write("combined_strict.ax", E2E_PROGRAM);

    let output = axiom(&["verify", "--strict", path_text(&file)]);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(
        !stdout.contains("[SKIPPED_FAIL] total_balance"),
        "uncontracted ghost helper must not fail --strict: {stdout}"
    );
    assert!(
        stdout.contains("[SKIPPED] total_balance"),
        "expected uncontracted ghost helper to report [SKIPPED]: {stdout}"
    );

    if axiom_smt::find_z3_executable().is_some() {
        assert!(
            output.status.success(),
            "verify --strict should pass with Z3, stdout: {stdout}, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    } else {
        assert!(
            !output.status.success(),
            "verify --strict must fail without Z3 when contracted functions are only sampled"
        );
        assert!(
            stdout.contains("[SAMPLED_FAIL]"),
            "expected [SAMPLED_FAIL] without Z3: {stdout}"
        );
    }
}

#[test]
fn p0_p1_p2_emit_rust_erases_ghost_function() {
    let emitted = axiom_transpiler::transpile_source_to_rust(E2E_PROGRAM)
        .expect("transpile_source_to_rust should succeed");
    assert!(
        emitted.contains("struct Account"),
        "expected Account struct in emitted Rust:\n{emitted}"
    );
    assert!(
        emitted.contains("fn exact_sum"),
        "expected exact_sum in emitted Rust:\n{emitted}"
    );
    assert!(
        emitted.contains("fn make_account"),
        "expected make_account in emitted Rust:\n{emitted}"
    );
    assert!(
        !emitted.contains("total_balance"),
        "ghost fn total_balance must be erased from emitted Rust:\n{emitted}"
    );

    if axiom_smt::find_z3_executable().is_some() {
        let temp = TestDirectory::new();
        let file = temp.write("combined_emit.ax", E2E_PROGRAM);
        let output = axiom(&["emit-rust", path_text(&file)]);
        assert!(
            output.status.success(),
            "emit-rust should succeed with Z3, stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("total_balance"),
            "ghost fn total_balance must be erased from CLI emit-rust output:\n{stdout}"
        );
    }
}
