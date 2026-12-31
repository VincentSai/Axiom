use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

#[test]
fn solve_compacts_only_repair_requests_and_preserves_strict_results() {
    let temp = TestDirectory::new();
    let path = temp.write(
        "abs.ax",
        "fn abs(x: Int) -> Int requires { x >= -100 } ensures { result >= 0 } { ?body }",
    );
    let solve = |mode: &[&str]| {
        let mut args = vec![
            "pool",
            "solve",
            path_text(&path),
            "--hole",
            "body",
            "--engine",
            "mock",
            "--strict",
            "--json",
            "--max-steps",
            "2",
        ];
        args.extend_from_slice(mode);
        let output = axiom(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let full = solve(&[]);
    assert_eq!(full["feedback_mode"], "full");
    let compact = solve(&["--feedback-mode", "compact"]);
    assert_eq!(compact["feedback_mode"], "compact");
    for report in [&full, &compact] {
        assert_eq!(report["prompt_bytes"].as_array().unwrap().len(), 2);
        assert_eq!(report["strict_submissions"], 2);
        assert_eq!(report["history"][0]["proved"], false);
        assert_eq!(report["history"][1]["proved"], true);
    }
    assert_eq!(compact["prompt_bytes"][0], full["prompt_bytes"][0]);
    assert!(
        compact["prompt_bytes"][1].as_u64().unwrap() < full["prompt_bytes"][1].as_u64().unwrap()
    );
    assert_eq!(full["final_solution"], compact["final_solution"]);
}

#[test]
fn missing_configured_solver_stops_before_requesting_a_candidate() {
    let temp = TestDirectory::new();
    let source = temp.write(
        "task.ax",
        "fn f(x: Int) -> Int ensures { result == x } { ?h }",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .env("AXIOM_Z3_PATH", temp.path.join("missing-solver"))
        .args([
            "pool",
            "solve",
            path_text(&source),
            "--hole",
            "h",
            "--engine",
            "mock",
            "--strict",
            "--json",
            "--max-steps",
            "1",
        ])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stop_reason"], "infrastructure_error", "{report}");
    assert_eq!(report["model_calls"], 0);
    assert_eq!(report["strict_submissions"], 0);
}

#[test]
fn solver_drift_during_a_model_call_stops_before_submission() {
    use std::io::{BufRead, BufReader, Read, Write};
    let temp = TestDirectory::new();
    let source = temp.write("task.ax", "fn f() -> Int ensures { result == 1 } { ?body }");
    // This fixture never executes. Both the preflight and response have a
    // readable solver path, but its contents change during generation.
    let solver = temp.write("solver", "first");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let path = solver.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let mut length = None;
        for line in reader.by_ref().lines() {
            let line = line.unwrap();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length: ") {
                length = Some(n.parse::<usize>().unwrap());
            }
        }
        reader.read_exact(&mut vec![0; length.unwrap()]).unwrap();
        fs::write(path, "other").unwrap();
        let body = r#"{"choices":[{"message":{"content":"true"}}]}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_axiom"))
        .env("AXIOM_Z3_PATH", &solver)
        .args([
            "pool",
            "solve",
            path_text(&source),
            "--hole",
            "body",
            "--engine",
            "ollama",
            "--base-url",
            &url,
            "--strict",
            "--json",
            "--max-steps",
            "1",
        ])
        .output()
        .unwrap();
    server.join().unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stop_reason"], "infrastructure_error", "{report}");
    assert!(
        report["infrastructure_error"]
            .as_str()
            .unwrap()
            .contains("solver"),
        "{report}"
    );
    assert_eq!(report["strict_submissions"], 0);
    assert_eq!(report["model_calls"], 1);
    assert_eq!(report["history"], serde_json::json!([]));
}

#[test]
fn persisted_solve_rejects_a_contract_changed_before_reopen() {
    let temp = TestDirectory::new();
    let original = "fn f(x: Int) -> Int ensures { result == x } { ?body }";
    let source = temp.write("persisted.ax", original);
    let db = temp.path.join("pool.json");
    let file = path_text(&source);
    let database = path_text(&db);
    assert!(axiom(&["pool", "status", file, "--db", database])
        .status
        .success());
    let changed = original.replace("result == x", "result == 0");
    fs::write(&source, &changed).unwrap();
    let output = axiom(&[
        "pool", "solve", file, "--db", database, "--hole", "body", "--engine", "mock", "--strict",
        "--apply", "--json",
    ]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stop_reason"], "infrastructure_error", "{report}");
    assert!(!output.status.success());
    assert_eq!(report["model_calls"], 0);
    assert_eq!(report["strict_submissions"], 0);
    assert_eq!(fs::read_to_string(&source).unwrap(), changed);
}

#[test]
fn persisted_solve_accepts_proved_holes_ahead_of_the_skeleton() {
    let temp = TestDirectory::new();
    let source = temp.write(
        "two.ax",
        "fn f(x: Int) -> Int ensures { result == x } { ?first }
         fn g(x: Int) -> Int ensures { result == x } { ?second }",
    );
    let db = temp.path.join("pool.json");
    for hole in ["first", "second"] {
        let output = axiom(&[
            "pool",
            "solve",
            path_text(&source),
            "--db",
            path_text(&db),
            "--hole",
            hole,
            "--engine",
            "mock",
            "--strict",
            "--json",
        ]);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["stop_reason"], "success", "{report}");
        assert!(output.status.success());
    }
}

#[test]
fn solve_reports_the_stop_and_never_applies_an_unproved_candidate() {
    let temp = TestDirectory::new();
    let program = "fn f(x: Float) -> Float ensures { result == x } { ?body }";
    let source = temp.write("skipped.ax", program);
    let args = [
        "pool",
        "solve",
        path_text(&source),
        "--engine",
        "mock",
        "--hole",
        "body",
        "--max-steps",
        "5",
        "--strict",
        "--apply",
        "--json",
    ];
    let output = axiom(&args);
    assert!(!output.status.success());
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("structured solve report");
    assert_eq!(report["stop_reason"], "infrastructure_error");
    assert_eq!(report["model_calls"], 1);
    assert_eq!(report["strict_submissions"], 1);
    assert_eq!(report["history"], serde_json::json!([]));
    assert!(!report["success"].as_bool().unwrap());
    let text = axiom(&args[..args.len() - 1]);
    let summary = String::from_utf8_lossy(&text.stdout);
    assert!(
        !text.status.success() && summary.contains("skipped") && summary.contains("Model calls"),
        "{summary}"
    );
    assert_eq!(fs::read_to_string(source).unwrap(), program);
}

#[test]
fn faulty_contract_emits_machine_readable_counter_example() {
    let temp = TestDirectory::new();
    let source = temp.write(
        "withdraw.ax",
        r#"
        fn withdraw(balance: Decimal, amount: Decimal) -> Decimal
            requires { balance >= 0.0, amount > 0.0 }
            ensures { result >= 0.0 }
        {
            balance - amount
        }
        "#,
    );

    let output = axiom(&["verify", path_text(&source), "--json"]);

    assert!(!output.status.success(), "faulty contract was accepted");
    assert!(output.stderr.is_empty(), "JSON mode polluted stderr");
    let reports: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout should be valid JSON");
    assert_eq!(reports[0]["status"], "ContractViolation");
    assert_eq!(reports[0]["function_name"], "withdraw");
    assert_eq!(reports[0]["violated_clause"], "ensures: result >= 0.0");
    assert!(reports[0]["counter_example"].is_object());
}

fn axiom(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axiom"))
        .args(arguments)
        .output()
        .expect("axiom CLI should start")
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
            "axiom-cli-self-healing-test-{}-{sequence}",
            std::process::id()
        ));
        if path.exists() {
            fs::remove_dir_all(&path).expect("stale test directory should be removable");
        }
        fs::create_dir(&path).expect("test directory should be created");
        Self { path }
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
