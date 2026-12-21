use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let unique = format!(
            "axiom_contract_strength_test_{}_{}",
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

#[test]
fn verify_check_contract_strength_warns_on_weak_contract() {
    let temp = TestDirectory::new();
    let weak = temp.write(
        "weak.ax",
        r#"
        fn add(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result >= 0 }
        {
            a + b
        }
        "#,
    );

    let output = axiom(&["verify", "--check-contract-strength", path_text(&weak)]);
    assert!(
        output.status.success(),
        "verify --check-contract-strength should succeed with warning, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("WEAK CONTRACT WARNING"),
        "expected WEAK CONTRACT WARNING in output, got: {stdout}"
    );
    assert!(
        stdout.contains("survived mutation testing"),
        "expected survival summary in output, got: {stdout}"
    );
}

#[test]
fn verify_json_check_contract_strength_emits_structured_report() {
    let temp = TestDirectory::new();
    let weak = temp.write(
        "weak_json.ax",
        r#"
        fn add(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result >= 0 }
        {
            a + b
        }
        "#,
    );

    let output = axiom(&[
        "verify",
        "--json",
        "--check-contract-strength",
        path_text(&weak),
    ]);
    assert!(
        output.status.success(),
        "verify --json --check-contract-strength should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("output should be valid JSON array");
    let report = &parsed[0];
    assert!(report["obligations"].is_array());
    assert!(!report["obligations"].as_array().unwrap().is_empty());
    assert_eq!(report["falsification"]["status"], "WeakContract");
    assert!(!report["falsification"]["surviving_mutants"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn verify_check_contract_strength_reports_strong_contract() {
    let temp = TestDirectory::new();
    let strong = temp.write(
        "strong.ax",
        r#"
        fn add_exact(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result == a + b }
        {
            a + b
        }
        "#,
    );

    let output = axiom(&["verify", "--check-contract-strength", path_text(&strong)]);
    assert!(
        output.status.success(),
        "verify --check-contract-strength on strong contract should succeed, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[CONTRACT_STRONG]"),
        "expected [CONTRACT_STRONG] in output, got: {stdout}"
    );
}
