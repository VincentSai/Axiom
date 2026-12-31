use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn run_axiom(args: &[&str]) -> Output {
    Command::new(axiom_bin())
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("axiom binary should execute")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("temp path should be valid UTF-8")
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
            std::env::temp_dir().join(format!("axiom-cli-v11-{label}-{}-{id}", std::process::id()));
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

fn lsp_send(writer: &mut impl Write, payload: &Value) {
    let body = serde_json::to_vec(payload).expect("serialize LSP payload");
    write!(writer, "Content-Length: {}\r\n\r\n", body.len()).expect("write LSP header");
    writer.write_all(&body).expect("write LSP body");
    writer.flush().expect("flush LSP message");
}

fn lsp_recv(reader: &mut impl BufRead) -> Value {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read LSP header line");
        assert!(n > 0, "unexpected EOF waiting for LSP message");
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = Some(v.trim().parse().expect("valid Content-Length"));
            }
        }
    }
    let len = content_length.expect("Content-Length header");
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).expect("read LSP body");
    serde_json::from_slice(&body).expect("parse LSP JSON")
}

#[derive(Debug, Clone)]
struct RecordedHttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn read_http_request(stream: &mut TcpStream) -> RecordedHttpRequest {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf).expect("read HTTP request bytes");
        assert!(n > 0, "client closed connection before sending headers");
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
    };

    let head = std::str::from_utf8(&raw[..header_end]).expect("valid UTF-8 HTTP headers");
    let mut lines = head.split("\r\n");
    let request_line = lines.next().expect("HTTP request line");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().expect("HTTP method").to_owned();
    let path = parts.next().expect("HTTP path").to_owned();

    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().expect("valid Content-Length");
            }
            headers.insert(key, val);
        }
    }

    let body_start = header_end + 4;
    while raw.len() < body_start + content_length {
        let n = stream.read(&mut buf).expect("read HTTP request body");
        assert!(n > 0, "client closed connection mid-body");
        raw.extend_from_slice(&buf[..n]);
    }
    let body = String::from_utf8(raw[body_start..body_start + content_length].to_vec())
        .expect("valid UTF-8 HTTP body");

    RecordedHttpRequest {
        method,
        path,
        headers,
        body,
    }
}

fn spawn_mock_http_server(
    responses: Vec<(u16, String)>,
) -> (
    String,
    Arc<Mutex<Vec<RecordedHttpRequest>>>,
    thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback TcpListener");
    let addr = listener.local_addr().expect("listener local_addr");
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);

    let handle = thread::spawn(move || {
        for (status, response_body) in responses {
            let (mut stream, _) = listener.accept().expect("accept HTTP client");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
            let req = read_http_request(&mut stream);
            recorded_clone.lock().expect("lock recorded").push(req);

            let status_text = match status {
                200 => "OK",
                401 => "Unauthorized",
                500 => "Internal Server Error",
                _ => "Error",
            };
            let http = format!(
                "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            stream
                .write_all(http.as_bytes())
                .expect("write HTTP response");
            stream.flush().expect("flush HTTP response");
        }
    });

    (format!("http://{addr}"), recorded, handle)
}

#[test]
fn fmt_preserves_comments_on_real_files_is_idempotent_and_verifies_strict_strong() {
    let temp = TestDir::new("fmt_preserve");
    let root = repo_root();

    let gate_src = fs::read_to_string(root.join("crates/axiom-diagnostics/ax/gate_policy.ax"))
        .expect("read gate_policy.ax");
    let escrow_src =
        fs::read_to_string(root.join("examples/escrow_ledger.ax")).expect("read escrow_ledger.ax");

    let gate_copy = temp.write("gate_policy.ax", &gate_src);
    let escrow_copy = temp.write("escrow_ledger.ax", &escrow_src);
    let mixed_comments = temp.write(
        "mixed_comments.ax",
        r#"/* Header block comment:
   documents floor_non_neg invariants. */
// Leading line comment
fn   clamp_non_neg( x:Int )->Int
    requires{x>=-1000,x<=1000}
    ensures{result>=0,(x>=0)=>(result==x),(x<0)=>(result==1)}
{
    /* inline block comment */
    if x<0 { 1 } else { x } // trailing inline comment
}
"#,
    );

    // Format all three files with default comment-preserving `axiom fmt`.
    let fmt_out = run_axiom(&[
        "fmt",
        path_str(&gate_copy),
        path_str(&escrow_copy),
        path_str(&mixed_comments),
    ]);
    assert_ok(&fmt_out, "axiom fmt default");

    let gate_fmt = fs::read_to_string(&gate_copy).expect("read formatted gate_policy.ax");
    let escrow_fmt = fs::read_to_string(&escrow_copy).expect("read formatted escrow_ledger.ax");
    let mixed_fmt = fs::read_to_string(&mixed_comments).expect("read formatted mixed_comments.ax");

    // Every `//` comment line in gate_policy.ax and escrow_ledger.ax must be preserved verbatim.
    for line in gate_src
        .lines()
        .filter(|l| l.trim_start().starts_with("//"))
    {
        let trimmed = line.trim();
        assert!(
            gate_fmt.contains(trimmed),
            "gate_policy.ax comment lost after fmt: `{trimmed}`\n{gate_fmt}"
        );
    }
    for line in escrow_src
        .lines()
        .filter(|l| l.trim_start().starts_with("//"))
    {
        let trimmed = line.trim();
        assert!(
            escrow_fmt.contains(trimmed),
            "escrow_ledger.ax comment lost after fmt: `{trimmed}`\n{escrow_fmt}"
        );
    }

    // Both `//` and `/* ... */` comments survive on mixed_comments.ax.
    assert!(
        mixed_fmt.contains("/* Header block comment:"),
        "header block comment missing:\n{mixed_fmt}"
    );
    assert!(
        mixed_fmt.contains("// Leading line comment"),
        "leading line comment missing:\n{mixed_fmt}"
    );
    assert!(
        mixed_fmt.contains("/* inline block comment */"),
        "inline block comment missing:\n{mixed_fmt}"
    );
    assert!(
        mixed_fmt.contains("// trailing inline comment"),
        "trailing inline comment missing:\n{mixed_fmt}"
    );

    // Second pass `--check` passes and re-running `axiom fmt` is byte-identical (idempotent).
    let check_out = run_axiom(&[
        "fmt",
        "--check",
        path_str(&gate_copy),
        path_str(&escrow_copy),
        path_str(&mixed_comments),
    ]);
    assert_ok(&check_out, "axiom fmt --check second pass");

    let fmt_second = run_axiom(&[
        "fmt",
        path_str(&gate_copy),
        path_str(&escrow_copy),
        path_str(&mixed_comments),
    ]);
    assert_ok(&fmt_second, "axiom fmt idempotence pass");
    assert_eq!(gate_fmt, fs::read_to_string(&gate_copy).unwrap());
    assert_eq!(escrow_fmt, fs::read_to_string(&escrow_copy).unwrap());
    assert_eq!(mixed_fmt, fs::read_to_string(&mixed_comments).unwrap());

    // Formatted files still pass strict verification + contract strength falsification.
    let verify_out = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        path_str(&gate_copy),
        path_str(&escrow_copy),
        path_str(&mixed_comments),
    ]);
    assert_ok(
        &verify_out,
        "verify --strict --check-contract-strength --fail-on-weak on formatted copies",
    );
}

#[test]
fn fmt_canonical_ast_strips_comments_and_is_idempotent() {
    let temp = TestDir::new("fmt_canonical");
    let file = temp.write(
        "commented.ax",
        r#"// Leading comment to strip
/* Block comment to strip */
fn classify(x: Int) -> Int
    requires { x >= -100, x <= 100 }
    ensures { result >= -1, result <= 1 }
{
    if x < 0 {
        -1 // negative branch
    } else if x == 0 {
        0
    } else {
        1
    }
}
"#,
    );

    let check_before = run_axiom(&["fmt", "--canonical-ast", "--check", path_str(&file)]);
    assert_fail(&check_before, "fmt --canonical-ast --check before format");
    assert!(
        String::from_utf8_lossy(&check_before.stderr).contains("would reformat"),
        "expected would reformat message"
    );

    let fmt_out = run_axiom(&["fmt", "--canonical-ast", path_str(&file)]);
    assert_ok(&fmt_out, "axiom fmt --canonical-ast");

    let formatted = fs::read_to_string(&file).expect("read canonical formatted file");
    assert!(
        !formatted.contains("//") && !formatted.contains("/*"),
        "--canonical-ast should strip all comments:\n{formatted}"
    );
    assert!(
        formatted.contains("if ") && formatted.contains("else if ") && formatted.contains("else {"),
        "--canonical-ast should preserve idiomatic if/else if/else:\n{formatted}"
    );

    let check_after = run_axiom(&["fmt", "--canonical-ast", "--check", path_str(&file)]);
    assert_ok(&check_after, "fmt --canonical-ast --check after format");

    let verify_out = run_axiom(&["verify", "--strict", path_str(&file)]);
    assert_ok(&verify_out, "verify --strict on canonical-ast output");
}

#[test]
fn lsp_formatting_preserves_comments_over_stdio_and_reports_package_version() {
    let mut child = Command::new(axiom_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn axiom lsp");

    let mut stdin = child.stdin.take().expect("lsp stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("lsp stdout"));

    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "capabilities": {} }
        }),
    );
    let init_resp = lsp_recv(&mut stdout);
    assert_eq!(init_resp["id"], 1);
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "axiom-lsp");
    assert_eq!(
        init_resp["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );

    lsp_send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    );

    let uri = "file:///tmp/v11_comments.ax";
    let commented_doc = "/* Top block comment */\n// Leading line comment\nfn   abs_val( x:Int )->Int\n    requires{x>=-1000,x<=1000}\n    ensures{result>=0}\n{\n    if x<0 { -x } else { x } // trailing inline comment\n}\n";

    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": uri,
                    "languageId": "axiom",
                    "version": 1,
                    "text": commented_doc,
                }
            }
        }),
    );
    let open_diag = lsp_recv(&mut stdout);
    assert_eq!(open_diag["method"], "textDocument/publishDiagnostics");
    assert_eq!(
        open_diag["params"]["diagnostics"].as_array().unwrap().len(),
        0
    );

    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/formatting",
            "params": {
                "textDocument": { "uri": uri },
                "options": { "tabSize": 4, "insertSpaces": true }
            }
        }),
    );
    let fmt_resp = lsp_recv(&mut stdout);
    assert_eq!(fmt_resp["id"], 2);
    let edits = fmt_resp["result"].as_array().expect("TextEdit array");
    assert_eq!(edits.len(), 1);
    let new_text = edits[0]["newText"].as_str().expect("formatted newText");
    assert!(
        new_text.contains("/* Top block comment */"),
        "LSP formatting dropped block comment:\n{new_text}"
    );
    assert!(
        new_text.contains("// Leading line comment"),
        "LSP formatting dropped leading comment:\n{new_text}"
    );
    assert!(
        new_text.contains("// trailing inline comment"),
        "LSP formatting dropped trailing inline comment:\n{new_text}"
    );
    assert!(
        new_text.contains("if x < 0"),
        "LSP formatting did not format idiomatic if:\n{new_text}"
    );
    assert!(new_text.ends_with('\n'));

    // Syntax error during formatting must return null without crashing the server.
    let broken_uri = "file:///tmp/v11_broken.ax";
    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": broken_uri,
                    "languageId": "axiom",
                    "version": 1,
                    "text": "fn broken(x: Int -> Int { x }",
                }
            }
        }),
    );
    let broken_diag = lsp_recv(&mut stdout);
    assert_eq!(broken_diag["method"], "textDocument/publishDiagnostics");

    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/formatting",
            "params": {
                "textDocument": { "uri": broken_uri },
                "options": { "tabSize": 4, "insertSpaces": true }
            }
        }),
    );
    let broken_fmt_resp = lsp_recv(&mut stdout);
    assert_eq!(broken_fmt_resp["id"], 3);
    assert!(
        broken_fmt_resp["result"].is_null(),
        "formatting invalid source should return null, got: {broken_fmt_resp}"
    );

    lsp_send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "shutdown" }),
    );
    let shutdown_resp = lsp_recv(&mut stdout);
    assert_eq!(shutdown_resp["id"], 4);
    assert!(shutdown_resp["result"].is_null());

    lsp_send(&mut stdin, &json!({ "jsonrpc": "2.0", "method": "exit" }));
    drop(stdin);

    let status = child.wait().expect("wait for lsp exit");
    assert!(status.success(), "axiom lsp should exit 0 after shutdown");
}

const CLAMP_HOLE_SOURCE: &str = r#"fn clamp_non_neg(x: Int) -> Int
    requires { x >= -1000, x <= 1000 }
    ensures { result >= 0, (x >= 0) => (result == x), (x < 0) => (result == 0) }
{
    ?clamp_body
}
"#;

#[test]
fn pool_solve_cli_e2e_self_heals_across_openai_compat_anthropic_and_gemini() {
    let temp = TestDir::new("pool_llm");
    let hole_file = temp.write("clamp_hole.ax", CLAMP_HOLE_SOURCE);

    // 1. openai-compat (2-step Z3 counterexample self-healing)
    {
        let responses = vec![
            (
                200,
                json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": "x" }
                    }]
                })
                .to_string(),
            ),
            (
                200,
                json!({
                    "choices": [{
                        "message": { "role": "assistant", "content": "if x < 0 { 0 } else { x }" }
                    }]
                })
                .to_string(),
            ),
        ];
        let (base_url, recorded, handle) = spawn_mock_http_server(responses);
        let out = Command::new(axiom_bin())
            .args([
                "pool",
                "solve",
                path_str(&hole_file),
                "--hole",
                "clamp_body",
                "--engine",
                "openai-compat",
                "--base-url",
                &base_url,
                "--model",
                "local-coder-7b",
                "--api-key-env",
                "AXIOM_TEST_OPENAI_COMPAT_KEY",
                "--temperature",
                "0.0",
                "--timeout-secs",
                "15",
                "--max-steps",
                "3",
                "--strict",
                "--json",
            ])
            .env("AXIOM_TEST_OPENAI_COMPAT_KEY", "test-openai-compat-secret")
            .current_dir(repo_root())
            .output()
            .expect("run axiom pool solve openai-compat");
        handle.join().expect("mock server thread join");
        assert_ok(&out, "pool solve openai-compat");

        let outcome: Value = serde_json::from_slice(&out.stdout).expect("valid outcome JSON");
        assert_eq!(outcome["success"], true);
        assert_eq!(outcome["total_steps"], 2);
        assert_eq!(outcome["final_solution"], "if x < 0 { 0 } else { x }");
        let history = outcome["history"].as_array().expect("history array");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["proved"], false);
        assert!(history[0]["counter_example"].is_string());
        assert_eq!(history[1]["proved"], true);

        let reqs = recorded.lock().expect("lock recorded");
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/v1/chat/completions");
        assert_eq!(
            reqs[0].headers.get("authorization").map(String::as_str),
            Some("Bearer test-openai-compat-secret")
        );
        let req0_json: Value = serde_json::from_str(&reqs[0].body).expect("req0 JSON");
        assert_eq!(req0_json["model"], "local-coder-7b");
        assert!(
            reqs[1].body.contains("x") && reqs[1].body.to_ascii_lowercase().contains("counter"),
            "step 2 prompt should include Z3 counterexample feedback: {}",
            reqs[1].body
        );
    }

    // 2. anthropic (2-step Z3 counterexample self-healing)
    {
        let responses = vec![
            (
                200,
                json!({
                    "content": [{ "type": "text", "text": "x" }]
                })
                .to_string(),
            ),
            (
                200,
                json!({
                    "content": [{ "type": "text", "text": "```axiom\nif x < 0 { 0 } else { x }\n```" }]
                })
                .to_string(),
            ),
        ];
        let (base_url, recorded, handle) = spawn_mock_http_server(responses);
        let out = Command::new(axiom_bin())
            .args([
                "pool",
                "solve",
                path_str(&hole_file),
                "--hole",
                "clamp_body",
                "--engine",
                "anthropic",
                "--base-url",
                &base_url,
                "--model",
                "claude-test-model",
                "--api-key-env",
                "AXIOM_TEST_ANTHROPIC_KEY",
                "--timeout-secs",
                "15",
                "--max-steps",
                "3",
                "--strict",
                "--json",
            ])
            .env("AXIOM_TEST_ANTHROPIC_KEY", "test-anthropic-secret")
            .current_dir(repo_root())
            .output()
            .expect("run axiom pool solve anthropic");
        handle.join().expect("mock server thread join");
        assert_ok(&out, "pool solve anthropic");

        let outcome: Value = serde_json::from_slice(&out.stdout).expect("valid outcome JSON");
        assert_eq!(outcome["success"], true);
        assert_eq!(outcome["total_steps"], 2);
        assert_eq!(outcome["final_solution"], "if x < 0 { 0 } else { x }");

        let reqs = recorded.lock().expect("lock recorded");
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].path, "/v1/messages");
        assert_eq!(
            reqs[0].headers.get("x-api-key").map(String::as_str),
            Some("test-anthropic-secret")
        );
        assert_eq!(
            reqs[0].headers.get("anthropic-version").map(String::as_str),
            Some("2023-06-01")
        );
        let req0_json: Value = serde_json::from_str(&reqs[0].body).expect("req0 JSON");
        assert_eq!(req0_json["model"], "claude-test-model");
    }

    // 3. gemini (2-step Z3 counterexample self-healing)
    {
        let responses = vec![
            (
                200,
                json!({
                    "candidates": [{
                        "content": {
                            "parts": [{ "text": "x" }]
                        }
                    }]
                })
                .to_string(),
            ),
            (
                200,
                json!({
                    "candidates": [{
                        "content": {
                            "parts": [{ "text": "if x < 0 { 0 } else { x }" }]
                        }
                    }]
                })
                .to_string(),
            ),
        ];
        let (base_url, recorded, handle) = spawn_mock_http_server(responses);
        let out = Command::new(axiom_bin())
            .args([
                "pool",
                "solve",
                path_str(&hole_file),
                "--hole",
                "clamp_body",
                "--engine",
                "gemini",
                "--base-url",
                &base_url,
                "--model",
                "gemini-2.5-flash-test",
                "--api-key-env",
                "AXIOM_TEST_GEMINI_KEY",
                "--timeout-secs",
                "15",
                "--max-steps",
                "3",
                "--strict",
                "--json",
            ])
            .env("AXIOM_TEST_GEMINI_KEY", "test-gemini-secret")
            .current_dir(repo_root())
            .output()
            .expect("run axiom pool solve gemini");
        handle.join().expect("mock server thread join");
        assert_ok(&out, "pool solve gemini");

        let outcome: Value = serde_json::from_slice(&out.stdout).expect("valid outcome JSON");
        assert_eq!(outcome["success"], true);
        assert_eq!(outcome["total_steps"], 2);
        assert_eq!(outcome["final_solution"], "if x < 0 { 0 } else { x }");

        let reqs = recorded.lock().expect("lock recorded");
        assert_eq!(reqs.len(), 2);
        assert_eq!(
            reqs[0].path,
            "/v1beta/models/gemini-2.5-flash-test:generateContent"
        );
        assert_eq!(
            reqs[0].headers.get("x-goog-api-key").map(String::as_str),
            Some("test-gemini-secret")
        );
    }
}

#[test]
fn pool_solve_missing_api_key_fails_closed_and_redacts_secrets_on_http_error() {
    let temp = TestDir::new("pool_fail_closed");
    let hole_file = temp.write("clamp_hole.ax", CLAMP_HOLE_SOURCE);

    // 1. Missing API key env var fails closed with non-zero exit code.
    let missing_out = Command::new(axiom_bin())
        .args([
            "pool",
            "solve",
            path_str(&hole_file),
            "--hole",
            "clamp_body",
            "--engine",
            "anthropic",
            "--api-key-env",
            "AXIOM_V11_DEFINITELY_UNSET_API_KEY",
            "--timeout-secs",
            "15",
            "--strict",
            "--json",
        ])
        .env_remove("AXIOM_V11_DEFINITELY_UNSET_API_KEY")
        .current_dir(repo_root())
        .output()
        .expect("run axiom pool solve with missing key");
    assert_fail(&missing_out, "pool solve missing API key");
    let combined_missing = format!(
        "{}\n{}",
        String::from_utf8_lossy(&missing_out.stdout),
        String::from_utf8_lossy(&missing_out.stderr)
    );
    assert!(
        combined_missing.contains("AXIOM_V11_DEFINITELY_UNSET_API_KEY"),
        "expected env var name in error output, got:\n{combined_missing}"
    );

    // 2. HTTP 401 echoing secret token must fail closed AND redact the secret from stdout/stderr.
    let secret = "sk-super-secret-v11-never-leak-987654321";
    let (base_url, _recorded, handle) = spawn_mock_http_server(vec![(
        401,
        format!("{{\"error\": \"invalid key {secret}\"}}"),
    )]);

    let err_out = Command::new(axiom_bin())
        .args([
            "pool",
            "solve",
            path_str(&hole_file),
            "--hole",
            "clamp_body",
            "--engine",
            "openai-compat",
            "--base-url",
            &base_url,
            "--model",
            "local-coder",
            "--api-key-env",
            "AXIOM_TEST_SECRET_REDACT_KEY",
            "--timeout-secs",
            "15",
            "--strict",
            "--json",
        ])
        .env("AXIOM_TEST_SECRET_REDACT_KEY", secret)
        .current_dir(repo_root())
        .output()
        .expect("run axiom pool solve with HTTP 401");
    handle.join().expect("mock server thread join");
    assert_fail(&err_out, "pool solve HTTP 401");

    let combined_err = format!(
        "{}\n{}",
        String::from_utf8_lossy(&err_out.stdout),
        String::from_utf8_lossy(&err_out.stderr)
    );
    assert!(
        !combined_err.contains(secret),
        "secret leaked in CLI output:\n{combined_err}"
    );
    assert!(
        combined_err.contains("[REDACTED]"),
        "expected [REDACTED] marker in error output:\n{combined_err}"
    );
}
