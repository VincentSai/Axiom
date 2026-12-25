use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

#[test]
fn doctor_reports_toolchain_health_plain_and_json() {
    let plain = axiom(&["doctor"]);
    let plain_stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(
        plain_stdout.contains("Axiom Toolchain Doctor"),
        "expected doctor header, got:\n{plain_stdout}"
    );
    assert!(
        plain_stdout.contains("verification profile"),
        "expected verification profile line, got:\n{plain_stdout}"
    );

    let json_out = axiom(&["doctor", "--json"]);
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("doctor --json should emit valid JSON");
    assert!(parsed["axiom_version"].is_string());
    assert!(parsed["verification_profile"].is_string());
    assert!(parsed["solver"].is_object());
    assert!(parsed["rustc"]["available"].is_boolean());
    assert!(parsed["cargo"]["available"].is_boolean());
    assert_eq!(parsed["healthy"], parsed["solver"]["available"]);
    assert_eq!(
        json_out.status.success(),
        parsed["healthy"].as_bool().unwrap_or(false),
        "doctor exit status should match healthy flag"
    );
    assert_eq!(
        plain.status.success(),
        json_out.status.success(),
        "plain and --json doctor exit codes should match"
    );
}

#[test]
fn fmt_check_write_idempotent_and_fail_closed_on_parse_error() {
    let temp = TestDirectory::new();
    let unformatted = temp.write(
        "unformatted.ax",
        "fn   add( a:Int,b:Int )->Int requires{a>=0} ensures{result==a+b}{a+b}",
    );

    let check_before = axiom(&["fmt", "--check", path_text(&unformatted)]);
    assert!(
        !check_before.status.success(),
        "fmt --check should fail on unformatted file"
    );
    let check_before_stderr = String::from_utf8_lossy(&check_before.stderr);
    assert!(
        check_before_stderr.contains("would reformat"),
        "expected unformatted file listing, got:\n{check_before_stderr}"
    );
    assert_eq!(
        fs::read_to_string(&unformatted).unwrap(),
        "fn   add( a:Int,b:Int )->Int requires{a>=0} ensures{result==a+b}{a+b}",
        "fmt --check must not modify files"
    );

    let formatted_run = axiom(&["fmt", path_text(&unformatted)]);
    assert_success(&formatted_run);
    let first = fs::read_to_string(&unformatted).unwrap();

    let check_after = axiom(&["fmt", "--check", path_text(&unformatted)]);
    assert_success(&check_after);

    let second_run = axiom(&["fmt", path_text(&unformatted)]);
    assert_success(&second_run);
    let second = fs::read_to_string(&unformatted).unwrap();
    assert_eq!(first, second, "axiom fmt must be idempotent");

    let broken_source = "fn broken(x: Int -> Int { x }";
    let broken = temp.write("broken.ax", broken_source);
    let fmt_broken = axiom(&["fmt", path_text(&broken)]);
    assert!(
        !fmt_broken.status.success(),
        "fmt must fail closed on parse error"
    );
    let broken_stderr = String::from_utf8_lossy(&fmt_broken.stderr);
    assert!(
        broken_stderr.contains("^"),
        "expected caret snippet on fmt parse error, got:\n{broken_stderr}"
    );
    assert_eq!(
        fs::read_to_string(&broken).unwrap(),
        broken_source,
        "fmt must not overwrite file on parse error"
    );
}

#[test]
fn fmt_recurses_directories() {
    let temp = TestDirectory::new();
    let nested_dir = temp.path().join("nested").join("deep");
    fs::create_dir_all(&nested_dir).expect("nested directory should be created");
    let nested_file = nested_dir.join("math.ax");
    fs::write(&nested_file, "fn id(x:Int)->Int{x}").expect("nested file should be written");

    let fmt_dir = axiom(&["fmt", path_text(temp.path())]);
    assert_success(&fmt_dir);

    let check_dir = axiom(&["fmt", "--check", path_text(temp.path())]);
    assert_success(&check_dir);
}

#[test]
fn verify_supports_multiple_files_and_directories_with_summary() {
    let temp = TestDirectory::new();
    let sub = temp.path().join("sub");
    fs::create_dir_all(&sub).expect("sub directory should be created");

    let f1 = temp.write(
        "a.ax",
        r#"
        fn add_exact(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result == a + b }
        {
            a + b
        }
        "#,
    );
    let f2 = sub.join("b.ax");
    fs::write(
        &f2,
        r#"
        fn double(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + x }
        {
            x + x
        }
        "#,
    )
    .expect("sub file should be written");

    let multi = axiom(&["verify", path_text(&f1), path_text(&f2)]);
    assert_success(&multi);
    let multi_stdout = String::from_utf8_lossy(&multi.stdout);
    assert!(
        multi_stdout.contains("Summary: 2 file(s)"),
        "expected Summary footer for 2 files, got:\n{multi_stdout}"
    );
    assert!(
        multi_stdout.contains("[PROVED] add_exact"),
        "expected [PROVED] add_exact, got:\n{multi_stdout}"
    );
    assert!(
        multi_stdout.contains("[PROVED] double"),
        "expected [PROVED] double, got:\n{multi_stdout}"
    );

    let dir_out = axiom(&["verify", path_text(temp.path())]);
    assert_success(&dir_out);
    let dir_stdout = String::from_utf8_lossy(&dir_out.stdout);
    assert!(
        dir_stdout.contains("Summary: 2 file(s)"),
        "expected Summary footer for directory, got:\n{dir_stdout}"
    );

    let dir_json = axiom(&["verify", "--json", path_text(temp.path())]);
    assert_success(&dir_json);
    assert!(dir_json.stderr.is_empty(), "JSON mode polluted stderr");
    let entries: serde_json::Value =
        serde_json::from_slice(&dir_json.stdout).expect("multi-file JSON should be valid");
    let arr = entries.as_array().expect("multi-file JSON should be array");
    assert_eq!(arr.len(), 2);
    assert!(arr[0]["file"].is_string());
    assert!(arr[0]["reports"].is_array());
}

#[test]
fn verify_fail_on_weak_rejects_weak_and_accepts_strong() {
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

    let weak_out = axiom(&[
        "verify",
        "--check-contract-strength",
        "--fail-on-weak",
        path_text(&weak),
    ]);
    assert!(
        !weak_out.status.success(),
        "--fail-on-weak must exit non-zero on weak contract"
    );
    let weak_stdout = String::from_utf8_lossy(&weak_out.stdout);
    assert!(
        weak_stdout.contains("WEAK CONTRACT WARNING"),
        "expected WEAK CONTRACT WARNING, got:\n{weak_stdout}"
    );
    assert!(
        weak_stdout.contains("1 weak"),
        "expected weak count in Summary footer, got:\n{weak_stdout}"
    );

    let strong_out = axiom(&[
        "verify",
        "--check-contract-strength",
        "--fail-on-weak",
        path_text(&strong),
    ]);
    assert_success(&strong_out);
    let strong_stdout = String::from_utf8_lossy(&strong_out.stdout);
    assert!(
        strong_stdout.contains("[CONTRACT_STRONG]"),
        "expected [CONTRACT_STRONG], got:\n{strong_stdout}"
    );
}

#[test]
fn verify_emits_rich_parse_error_caret_snippet() {
    let temp = TestDirectory::new();
    let malformed = temp.write(
        "bad.ax",
        "fn ok(x: Int) -> Int {\n    x\n}\n\nfn bad(y: Int -> Int {\n    y\n}\n",
    );

    let output = axiom(&["verify", path_text(&malformed)]);
    assert!(
        !output.status.success(),
        "verify should fail on malformed source"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("[PARSE_ERROR]"),
        "expected [PARSE_ERROR], got:\n{stdout}"
    );
    assert!(
        stdout.contains("-->")
            && stdout.contains("5 | fn bad(y: Int -> Int {")
            && stdout.contains("^"),
        "expected rich caret snippet with line number and source line, got:\n{stdout}"
    );
}

#[test]
fn scaffold_starter_passes_strict_verify_fail_on_weak_and_emit_rust() {
    let temp = TestDirectory::new();
    let scaffold_out = axiom(&[
        "scaffold",
        "demo_app",
        "--target",
        "native",
        "--out-dir",
        path_text(temp.path()),
    ]);
    assert_success(&scaffold_out);

    let main_ax = temp.path().join("demo_app").join("src").join("main.ax");
    let source = fs::read_to_string(&main_ax).expect("scaffold main.ax should be readable");
    assert!(
        source.contains("invariant {"),
        "scaffold starter should include a Record invariant:\n{source}"
    );

    let verify_out = axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        path_text(&main_ax),
    ]);
    assert_success(&verify_out);

    let emit_out = axiom(&["emit-rust", path_text(&main_ax)]);
    assert_success(&emit_out);
    let rust = String::from_utf8_lossy(&emit_out.stdout);
    assert!(
        rust.contains("pub fn increment"),
        "expected transpiled increment fn, got:\n{rust}"
    );
}

fn axiom(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(arguments)
        .output()
        .expect("axiom CLI should start")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn path_text(path: &Path) -> &str {
    path.to_str().expect("test path should be valid UTF-8")
}

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let sequence = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "axiom-cli-dx-test-{}-{sequence}",
            std::process::id()
        ));
        if path.exists() {
            fs::remove_dir_all(&path).expect("stale test directory should be removable");
        }
        fs::create_dir(&path).expect("test directory should be created");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, contents).expect("test source should be written");
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
