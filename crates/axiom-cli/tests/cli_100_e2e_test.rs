use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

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

fn run_axiom_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(axiom_bin())
        .args(args)
        .current_dir(dir)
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

fn active_z3_sha256() -> String {
    let out = run_axiom(&["solver-info", "--json"]);
    assert_ok(&out, "solver-info --json");
    let info: Value = serde_json::from_slice(&out.stdout).expect("valid solver-info JSON");
    assert_eq!(
        info["available"].as_bool(),
        Some(true),
        "Z3 must be available for cli_100_e2e_test"
    );
    info["sha256"]
        .as_str()
        .expect("Z3 sha256 should be present")
        .to_owned()
}

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(label: &str) -> Self {
        let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("axiom-cli-100-{label}-{}-{id}", std::process::id()));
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

#[test]
fn emit_cert_audit_strong_and_tamper_detection() {
    let temp = TestDir::new("cert");
    let real_sha = active_z3_sha256();
    let cert_path = temp.path.join("proof-cert.json");

    let verify_out = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        "--pin-solver-sha256",
        &real_sha,
        "--emit-cert",
        path_str(&cert_path),
        "crates/axiom-diagnostics/ax/gate_policy.ax",
        "examples/escrow_ledger.ax",
    ]);
    assert_ok(&verify_out, "verify --emit-cert");
    assert!(cert_path.is_file(), "certificate file should be created");

    let cert_raw = fs::read_to_string(&cert_path).expect("read cert");
    let cert_json: Value = serde_json::from_str(&cert_raw).expect("valid cert JSON");
    assert_eq!(cert_json["schema_version"], "1.0.0");
    assert_eq!(cert_json["axiom_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(cert_json["strict"], true);
    assert_eq!(cert_json["contract_strength_checked"], true);
    assert_eq!(cert_json["files"].as_array().unwrap().len(), 2);
    assert_eq!(
        cert_json["solver"]["sha256"].as_str(),
        Some(real_sha.as_str())
    );

    // Offline audit passes with --require-strong and matching uppercase pin.
    let upper_pin = real_sha.to_ascii_uppercase();
    let audit_ok = run_axiom(&[
        "audit-cert",
        path_str(&cert_path),
        "--require-strong",
        "--pin-solver-sha256",
        &upper_pin,
        "--json",
    ]);
    assert_ok(&audit_ok, "audit-cert --require-strong");
    let audit_report: Value =
        serde_json::from_slice(&audit_ok.stdout).expect("valid audit report JSON");
    assert_eq!(audit_report["passed"], true);
    assert_eq!(audit_report["facts"]["integrity_ok"], true);
    assert_eq!(audit_report["facts"]["profile_matches"], true);
    assert_eq!(audit_report["facts"]["solver_hash_ok"], true);
    assert_eq!(audit_report["facts"]["files_match"], true);
    assert_eq!(audit_report["facts"]["all_proved"], true);
    assert_eq!(audit_report["facts"]["all_strong"], true);

    // Change only the advertised CLI version, retaining the original integrity digest.
    let mut tampered = cert_json.clone();
    tampered["axiom_version"] = Value::from("0.0.0-tampered");
    let tampered_cert_raw = serde_json::to_string_pretty(&tampered).unwrap();
    assert_ne!(tampered_cert_raw, cert_raw);
    let tampered_cert_path = temp.write("tampered-cert.json", &tampered_cert_raw);
    let audit_tampered = run_axiom(&[
        "audit-cert",
        path_str(&tampered_cert_path),
        "--require-strong",
        "--json",
    ]);
    assert_fail(&audit_tampered, "audit-cert tampered cert");
    let tampered_report: Value =
        serde_json::from_slice(&audit_tampered.stdout).expect("valid tampered report JSON");
    assert_eq!(tampered_report["passed"], false);
    assert_eq!(tampered_report["facts"]["integrity_ok"], false);

    // Tamper source file in temp dir and audit with --base-dir.
    let copy_source = temp.write(
        "inc.ax",
        "fn inc(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 1\n}\n",
    );
    let copy_cert_path = temp.path.join("inc-cert.json");
    let copy_verify = run_axiom_in(
        &temp.path,
        &[
            "verify",
            "--strict",
            "--check-contract-strength",
            "--emit-cert",
            "inc-cert.json",
            "inc.ax",
        ],
    );
    assert_ok(&copy_verify, "verify inc.ax");

    let copy_audit_ok = run_axiom(&[
        "audit-cert",
        path_str(&copy_cert_path),
        "--base-dir",
        path_str(&temp.path),
        "--require-strong",
    ]);
    assert_ok(&copy_audit_ok, "audit-cert inc.ax before tamper");

    fs::write(
        &copy_source,
        "fn inc(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 2\n}\n",
    )
    .expect("tamper inc.ax");
    let copy_audit_fail = run_axiom(&[
        "audit-cert",
        path_str(&copy_cert_path),
        "--base-dir",
        path_str(&temp.path),
        "--json",
    ]);
    assert_fail(&copy_audit_fail, "audit-cert inc.ax after tamper");
    let copy_report: Value = serde_json::from_slice(&copy_audit_fail.stdout).expect("valid JSON");
    assert_eq!(copy_report["facts"]["files_match"], false);
}

#[test]
fn require_strong_rejects_unchecked_cert_and_emit_cert_is_fail_closed() {
    let temp = TestDir::new("strength");
    let inc = temp.write(
        "inc.ax",
        "fn inc(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 1\n}\n",
    );
    let unchecked_cert = temp.path.join("unchecked.json");

    let verify_unchecked = run_axiom(&[
        "verify",
        "--strict",
        "--emit-cert",
        path_str(&unchecked_cert),
        path_str(&inc),
    ]);
    assert_ok(&verify_unchecked, "verify without strength check");
    assert!(unchecked_cert.is_file());

    // Without --require-strong it passes.
    let audit_lenient = run_axiom(&["audit-cert", path_str(&unchecked_cert)]);
    assert_ok(&audit_lenient, "audit-cert lenient");

    // With --require-strong it fails closed.
    let audit_strong = run_axiom(&[
        "audit-cert",
        path_str(&unchecked_cert),
        "--require-strong",
        "--json",
    ]);
    assert_fail(&audit_strong, "audit-cert --require-strong unchecked");
    let report: Value = serde_json::from_slice(&audit_strong.stdout).expect("valid JSON");
    assert_eq!(report["passed"], false);
    assert_eq!(report["facts"]["all_strong"], false);

    // Weak contract with --fail-on-weak must NOT emit a certificate.
    let weak = temp.write(
        "weak.ax",
        "fn add(a: Int, b: Int) -> Int\n    requires { a >= 0, b >= 0, a < 1000, b < 1000 }\n    ensures { result >= 0 }\n{\n    a + b\n}\n",
    );
    let forbidden_cert = temp.path.join("should-not-exist.json");
    let verify_weak = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--fail-on-weak",
        "--emit-cert",
        path_str(&forbidden_cert),
        path_str(&weak),
    ]);
    assert_fail(&verify_weak, "verify weak with --fail-on-weak");
    assert!(
        !forbidden_cert.exists(),
        "fail-closed: --emit-cert must not write cert on failed verify"
    );
}

#[test]
fn pin_solver_sha256_enforced_across_doctor_verify_and_audit() {
    let temp = TestDir::new("pin");
    let real_sha = active_z3_sha256();
    let wrong_sha = "0".repeat(64);
    let inc = temp.write(
        "inc.ax",
        "fn inc(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 1\n}\n",
    );
    let cert_path = temp.path.join("cert.json");

    // Valid pin passes doctor & verify.
    let doc_ok = run_axiom(&["doctor", "--pin-solver-sha256", &real_sha]);
    assert_ok(&doc_ok, "doctor valid pin");
    let doc_json_ok = run_axiom(&["doctor", "--json", "--pin-solver-sha256", &real_sha]);
    assert_ok(&doc_json_ok, "doctor --json valid pin");
    let doc_val: Value = serde_json::from_slice(&doc_json_ok.stdout).expect("valid JSON");
    assert_eq!(doc_val["healthy"], true);
    assert_eq!(doc_val["solver_pin"]["matched"], true);

    let verify_ok = run_axiom(&[
        "verify",
        "--pin-solver-sha256",
        &real_sha,
        "--emit-cert",
        path_str(&cert_path),
        path_str(&inc),
    ]);
    assert_ok(&verify_ok, "verify valid pin");

    // Wrong pin fails closed everywhere.
    let doc_bad = run_axiom(&["doctor", "--pin-solver-sha256", &wrong_sha]);
    assert_fail(&doc_bad, "doctor wrong pin");

    let doc_json_bad = run_axiom(&["doctor", "--json", "--pin-solver-sha256", &wrong_sha]);
    assert_fail(&doc_json_bad, "doctor --json wrong pin");
    let doc_bad_val: Value = serde_json::from_slice(&doc_json_bad.stdout).expect("valid JSON");
    assert_eq!(doc_bad_val["healthy"], false);
    assert_eq!(doc_bad_val["solver_pin"]["matched"], false);

    let bad_cert = temp.path.join("bad-pin-cert.json");
    let verify_bad = run_axiom(&[
        "verify",
        "--pin-solver-sha256",
        &wrong_sha,
        "--emit-cert",
        path_str(&bad_cert),
        path_str(&inc),
    ]);
    assert_fail(&verify_bad, "verify wrong pin");
    assert!(!bad_cert.exists(), "wrong pin must not emit certificate");

    let audit_bad = run_axiom(&[
        "audit-cert",
        path_str(&cert_path),
        "--pin-solver-sha256",
        &wrong_sha,
    ]);
    assert_fail(&audit_bad, "audit-cert wrong pin");
}

#[test]
fn sarif_output_for_passing_and_violating_files() {
    let temp = TestDir::new("sarif");
    let passing = temp.write(
        "pass.ax",
        "fn inc(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 1\n}\n",
    );
    let violating = temp.write(
        "violate.ax",
        "fn broken(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 2\n}\n",
    );

    let pass_out = run_axiom(&["verify", "--format", "sarif", path_str(&passing)]);
    assert_ok(&pass_out, "verify --format sarif passing");
    let pass_sarif: Value =
        serde_json::from_slice(&pass_out.stdout).expect("valid SARIF JSON on passing file");
    assert_eq!(
        pass_sarif["$schema"],
        "https://json.schemastore.org/sarif-2.1.0.json"
    );
    assert_eq!(pass_sarif["version"], "2.1.0");
    assert_eq!(pass_sarif["runs"][0]["tool"]["driver"]["name"], "Axiom");
    assert_eq!(
        pass_sarif["runs"][0]["tool"]["driver"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(
        pass_sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    assert_eq!(
        pass_sarif["runs"][0]["results"].as_array().unwrap().len(),
        0
    );

    let fail_out = run_axiom(&["verify", "--format", "sarif", path_str(&violating)]);
    assert_fail(&fail_out, "verify --format sarif violating");
    let fail_sarif: Value =
        serde_json::from_slice(&fail_out.stdout).expect("valid SARIF JSON on violating file");
    assert_eq!(fail_sarif["version"], "2.1.0");
    let results = fail_sarif["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(!results.is_empty(), "expected SARIF result for violation");
    assert_eq!(results[0]["ruleId"], "AX005");
    assert_eq!(results[0]["level"], "error");
    assert!(results[0]["message"]["text"]
        .as_str()
        .unwrap()
        .contains("broken"));
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        1
    );

    // Contradictory --json --format sarif is rejected cleanly.
    let conflict = run_axiom(&["verify", "--json", "--format", "sarif", path_str(&passing)]);
    assert_fail(&conflict, "contradictory --json --format sarif");

    // Backward compat: --json on single file returns an array of DiagnosticReport.
    let legacy_json = run_axiom(&["verify", "--json", path_str(&passing)]);
    assert_ok(&legacy_json, "legacy --json single file");
    let legacy_val: Value = serde_json::from_slice(&legacy_json.stdout).expect("valid JSON");
    assert!(
        legacy_val.is_array(),
        "single-file --json must remain an array"
    );
}

#[test]
fn lsp_stdio_end_to_end_session() {
    let mut child = Command::new(axiom_bin())
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn axiom lsp");

    let mut stdin = child.stdin.take().expect("lsp stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("lsp stdout"));

    // 1. initialize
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
    assert_eq!(init_resp["result"]["capabilities"]["hoverProvider"], true);
    assert_eq!(
        init_resp["result"]["capabilities"]["documentFormattingProvider"],
        true
    );
    assert_eq!(
        init_resp["result"]["capabilities"]["textDocumentSync"]["change"],
        1
    );
    assert_eq!(
        init_resp["result"]["capabilities"]["textDocumentSync"]["save"]["includeText"],
        true
    );

    lsp_send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
    );

    let uri = "file:///tmp/axiom_lsp_test.ax";
    let valid_doc = "type Account = {\n    balance: Int,\n} invariant {\n    balance >= 0,\n}\n\nfn credit(a: Account, amount: Int) -> Account\n    requires { amount > 0 }\n    ensures { result.balance == a.balance + amount }\n{\n    if amount > 0 { Account { balance: a.balance + amount } } else { a }\n}\n";

    // 2. didOpen -> fast static publishDiagnostics (empty)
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
                    "text": valid_doc,
                }
            }
        }),
    );
    let open_diag = lsp_recv(&mut stdout);
    assert_eq!(open_diag["method"], "textDocument/publishDiagnostics");
    assert_eq!(open_diag["params"]["uri"], uri);
    assert_eq!(
        open_diag["params"]["diagnostics"].as_array().unwrap().len(),
        0
    );

    // 3. hover on function name `credit` (line 6, char 4)
    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 6, "character": 4 }
            }
        }),
    );
    let hover_fn = lsp_recv(&mut stdout);
    assert_eq!(hover_fn["id"], 2);
    let hover_md = hover_fn["result"]["contents"]["value"]
        .as_str()
        .expect("markdown hover string");
    assert!(hover_md.contains("fn credit(a: Account, amount: Int) -> Account"));
    assert!(hover_md.contains("requires"));
    assert!(hover_md.contains("ensures"));

    // 4. hover on record `Account` (line 0, char 7)
    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 0, "character": 7 }
            }
        }),
    );
    let hover_rec = lsp_recv(&mut stdout);
    let rec_md = hover_rec["result"]["contents"]["value"]
        .as_str()
        .expect("record hover markdown");
    assert!(rec_md.contains("balance: Int"));
    assert!(rec_md.contains("invariant"));

    // 5. formatting returns a single full-document TextEdit
    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "textDocument/formatting",
            "params": {
                "textDocument": { "uri": uri },
                "options": { "tabSize": 4, "insertSpaces": true }
            }
        }),
    );
    let fmt_resp = lsp_recv(&mut stdout);
    assert_eq!(fmt_resp["id"], 4);
    let edits = fmt_resp["result"].as_array().expect("TextEdit array");
    assert_eq!(edits.len(), 1);
    let new_text = edits[0]["newText"].as_str().expect("formatted newText");
    assert!(new_text.contains("if amount > 0"));
    assert!(new_text.contains("else"));
    assert!(new_text.ends_with('\n'));

    // 6. didSave with a contract violation triggers full Z3 diagnostics
    let broken_doc = "fn bad(x: Int) -> Int\n    requires { x >= 0, x < 100 }\n    ensures { result == x + 1 }\n{\n    x + 2\n}\n";
    lsp_send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": {
                "textDocument": { "uri": uri },
                "text": broken_doc,
            }
        }),
    );
    let save_diag = lsp_recv(&mut stdout);
    assert_eq!(save_diag["method"], "textDocument/publishDiagnostics");
    let diags = save_diag["params"]["diagnostics"].as_array().unwrap();
    assert!(
        !diags.is_empty(),
        "expected Z3 violation diagnostic on didSave"
    );
    assert_eq!(diags[0]["code"], "AX005");
    assert_eq!(diags[0]["severity"], 1);

    // 7. shutdown + exit
    lsp_send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 5, "method": "shutdown" }),
    );
    let shutdown_resp = lsp_recv(&mut stdout);
    assert_eq!(shutdown_resp["id"], 5);
    assert!(shutdown_resp["result"].is_null());

    lsp_send(&mut stdin, &json!({ "jsonrpc": "2.0", "method": "exit" }));
    drop(stdin);

    let status = child.wait().expect("wait for lsp exit");
    assert!(status.success(), "axiom lsp should exit 0 after shutdown");
}

#[test]
fn fmt_preserves_if_else_if_else_and_scaffold_uses_package_version() {
    let temp = TestDir::new("fmt_scaffold");
    let file = temp.write(
        "branching.ax",
        "fn classify(x: Int) -> Int\n    requires { x >= -100, x <= 100 }\n    ensures { result >= -1, result <= 1 }\n{\n    if x < 0 {\n        -1\n    } else if x == 0 {\n        0\n    } else {\n        1\n    }\n}\n",
    );

    let fmt_out = run_axiom(&["fmt", path_str(&file)]);
    assert_ok(&fmt_out, "axiom fmt branching.ax");
    let formatted = fs::read_to_string(&file).expect("read formatted branching.ax");
    assert!(
        formatted.contains("if "),
        "should preserve `if`: {formatted}"
    );
    assert!(
        formatted.contains("else if "),
        "should preserve `else if`: {formatted}"
    );
    assert!(
        formatted.contains("else {"),
        "should preserve `else`: {formatted}"
    );
    assert!(
        !formatted.contains("match true"),
        "should not desugar if/else to match true: {formatted}"
    );

    let check_out = run_axiom(&["fmt", "--check", path_str(&file)]);
    assert_ok(&check_out, "axiom fmt --check second pass");

    let scaffold_out = run_axiom(&[
        "scaffold",
        "demo_app",
        "--target",
        "native",
        "--out-dir",
        path_str(&temp.path),
    ]);
    assert_ok(&scaffold_out, "axiom scaffold");
    let cfg_raw =
        fs::read_to_string(temp.path.join("demo_app").join("axiom.json")).expect("read axiom.json");
    let cfg: Value = serde_json::from_str(&cfg_raw).expect("valid axiom.json");
    assert_eq!(cfg["version"], env!("CARGO_PKG_VERSION"));
}
