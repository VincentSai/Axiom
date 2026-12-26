use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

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
            std::env::temp_dir().join(format!("axiom-cli-v12-{label}-{}-{id}", std::process::id()));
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

fn spawn_mock_openai_server(responses: Vec<String>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback TcpListener");
    let addr = listener.local_addr().expect("local_addr");
    let handle = thread::spawn(move || {
        for body in responses {
            let (mut stream, _) = listener.accept().expect("accept HTTP client");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut buf).expect("read request");
                if n == 0 {
                    return;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            };
            let head = std::str::from_utf8(&raw[..header_end]).expect("utf8 headers");
            let content_length = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            let mut received = raw.len() - (header_end + 4);
            while received < content_length {
                let n = stream.read(&mut buf).expect("read body");
                if n == 0 {
                    break;
                }
                received += n;
            }
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(http.as_bytes()).expect("write response");
            stream.flush().expect("flush response");
        }
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn emit_rust_and_run_reject_uncontracted_effect_and_std_calls_fail_closed() {
    let temp = TestDir::new("effects_gate");

    let std_call = temp.write(
        "std_call.ax",
        r#"
        fn sneaky() -> () {
            if true {
                std::fs::remove_file("important.txt")
            } else {
                ()
            }
        }
        "#,
    );
    for cmd in ["emit-rust", "run"] {
        let out = run_axiom(&[cmd, path_str(&std_call)]);
        assert_fail(&out, &format!("{cmd} on std:: call"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("effect check failed"),
            "expected effect check failure for {cmd}, got: {stderr}"
        );
    }

    let undeclared_eff = temp.write(
        "undeclared_eff.ax",
        r#"
        effect Logger {
            fn log(msg: String): ()
        }
        fn caller() -> () {
            Logger.log("hi")
        }
        "#,
    );
    let out = run_axiom(&["emit-rust", path_str(&undeclared_eff)]);
    assert_fail(&out, "emit-rust on undeclared effect");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("effect check failed"),
        "expected effect check failure, got: {stderr}"
    );

    let type_err = temp.write(
        "type_err.ax",
        r#"
        fn bad_type(x: Int) -> Bool {
            x + 1
        }
        "#,
    );
    let out = run_axiom(&["emit-rust", path_str(&type_err)]);
    assert_fail(&out, "emit-rust on uncontracted type error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("type check failed"),
        "expected type check failure, got: {stderr}"
    );
}

#[test]
fn pool_solve_apply_preserves_comments_and_verifies_strict() {
    let temp = TestDir::new("pool_apply");
    let source = r#"/* Header block comment preserved by --apply */
// Leading comment for clamp_non_neg
fn clamp_non_neg(x: Int) -> Int
    requires { x >= -1000, x <= 1000 }
    ensures { result >= 0, (x >= 0) => (result == x), (x < 0) => (result == 0) }
{
    ?clamp_body // trailing inline comment
}
"#;
    let file = temp.write("clamp.ax", source);
    let (base_url, handle) = spawn_mock_openai_server(vec![
        json!({
            "choices": [{ "message": { "role": "assistant", "content": "x" } }]
        })
        .to_string(),
        json!({
            "choices": [{ "message": { "role": "assistant", "content": "if x < 0 { 0 } else { x }" } }]
        })
        .to_string(),
    ]);

    let out = Command::new(axiom_bin())
        .args([
            "pool",
            "solve",
            path_str(&file),
            "--hole",
            "clamp_body",
            "--engine",
            "openai-compat",
            "--base-url",
            &base_url,
            "--model",
            "mock-model",
            "--api-key-env",
            "AXIOM_V12_TEST_KEY",
            "--max-steps",
            "3",
            "--strict",
            "--apply",
            "--json",
        ])
        .env("AXIOM_V12_TEST_KEY", "secret-key")
        .output()
        .expect("run pool solve --apply");
    handle.join().expect("join mock server");
    assert_ok(&out, "pool solve --apply");

    let outcome: Value = serde_json::from_slice(&out.stdout).expect("stdout must stay valid JSON");
    assert_eq!(outcome["success"], true);

    let patched = fs::read_to_string(&file).expect("read patched file");
    assert!(patched.contains("/* Header block comment preserved by --apply */"));
    assert!(patched.contains("// Leading comment for clamp_non_neg"));
    assert!(patched.contains("// trailing inline comment"));
    assert!(patched.contains("if x < 0 { 0 } else { x }"));
    assert!(!patched.contains("?clamp_body"));

    let verify_out = run_axiom(&["verify", "--strict", path_str(&file)]);
    assert_ok(&verify_out, "verify --strict after pool solve --apply");
}

#[test]
fn multi_file_import_verify_emit_rust_and_circular_import_rejection() {
    let temp = TestDir::new("multi_file");
    temp.write(
        "types.ax",
        r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0d,
            balance <= 1000000.0d,
        }
        "#,
    );
    let entry = temp.write(
        "ledger.ax",
        r#"
        import "types.ax";

        fn deposit(acc: Account, amt: Decimal) -> Account
            requires { amt > 0.0d, amt <= 1000000.0d, acc.balance + amt <= 1000000.0d }
            ensures { result.balance == acc.balance + amt, result.id == acc.id }
        {
            { ...acc, balance: acc.balance + amt }
        }
        "#,
    );

    let verify_out = run_axiom(&["verify", "--strict", path_str(&entry)]);
    assert_ok(&verify_out, "verify --strict multi-file import");

    let emitted = temp.path.join("ledger.rs");
    let emit_out = run_axiom(&["emit-rust", path_str(&entry), "-o", path_str(&emitted)]);
    assert_ok(&emit_out, "emit-rust multi-file import");
    let rust = fs::read_to_string(&emitted).expect("read emitted rust");
    assert!(rust.contains("pub struct Account"));
    assert!(rust.contains("pub fn deposit"));

    // Circular imports must fail closed.
    let a = temp.write("a.ax", "import \"b.ax\";\nfn fa() -> Int { 1 }\n");
    temp.write("b.ax", "import \"a.ax\";\nfn fb() -> Int { 2 }\n");
    let circ_out = run_axiom(&["verify", path_str(&a)]);
    assert_fail(&circ_out, "verify circular import");
    let stdout = String::from_utf8_lossy(&circ_out.stdout);
    assert!(
        stdout.to_ascii_lowercase().contains("circular"),
        "expected circular import diagnostic, got: {stdout}"
    );
}

#[test]
fn differential_oracle_enum_decimal_record_update_nested_inv_and_eq() {
    let temp = TestDir::new("diff_oracle");
    let ax = temp.write(
        "oracle.ax",
        r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0d,
            balance <= 1000000.0d,
        }

        type Wallet = {
            primary: Account,
            reserve: Account,
        }

        type Fee =
            | Flat(amount: Decimal)
            | Free

        fn apply_fee(w: Wallet, fee: Fee) -> Wallet
            requires {
                match fee {
                    Fee.Flat(amt) => amt >= 0.0d && amt <= w.primary.balance,
                    Fee.Free => true,
                },
            }
            ensures {
                result.reserve == w.reserve,
                match fee {
                    Fee.Flat(amt) => result.primary.balance == w.primary.balance - amt,
                    Fee.Free => result == w,
                },
            }
        {
            match fee {
                Fee.Flat(amt) => { ...w, primary: { ...w.primary, balance: w.primary.balance - amt } },
                Fee.Free => w,
            }
        }
        "#,
    );

    let verify_out = run_axiom(&["verify", "--strict", path_str(&ax)]);
    assert_ok(&verify_out, "differential oracle verify --strict");

    let rs = temp.path.join("oracle.rs");
    let emit_out = run_axiom(&["emit-rust", path_str(&ax), "-o", path_str(&rs)]);
    assert_ok(&emit_out, "differential oracle emit-rust");

    let mut rust = fs::read_to_string(&rs).expect("read oracle.rs");
    rust.push_str(
        r#"
fn main() {
    let w = Wallet {
        primary: Account { id: 1, balance: 100_000_000 },
        reserve: Account { id: 2, balance: 50_000_000 },
    };
    let after_flat = apply_fee(w.clone(), Fee::Flat(25_000_000));
    assert_eq!(after_flat.primary.balance, 75_000_000);
    assert_eq!(after_flat.reserve, w.reserve);
    let after_free = apply_fee(w.clone(), Fee::Free);
    assert_eq!(after_free, w);
}
"#,
    );
    fs::write(&rs, rust).expect("append harness");
    let exe = temp
        .path
        .join(format!("oracle{}", std::env::consts::EXE_SUFFIX));
    let compile = Command::new("rustc")
        .args(["--edition=2021"])
        .arg(&rs)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("rustc compile");
    assert_ok(&compile, "rustc compile oracle.rs");

    let run = Command::new(&exe).output().expect("run oracle binary");
    assert_ok(&run, "run oracle binary");
}

#[test]
fn max_mutants_truncation_notice_and_if_condition_boundary_mutation() {
    let temp = TestDir::new("mutants");
    let ax = temp.write(
        "boundary.ax",
        r#"
        fn tier_score(x: Int) -> Int
            requires { x >= 0, x <= 100 }
            ensures { result >= 0 }
        {
            if x >= 50 { 10 } else { 5 }
        }
        "#,
    );

    let out = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--max-mutants",
        "1",
        path_str(&ax),
    ]);
    assert_ok(&out, "verify --check-contract-strength --max-mutants 1");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("WEAK CONTRACT WARNING"),
        "expected weak contract warning, got:\n{stdout}"
    );
    assert!(
        stdout.contains("truncated from"),
        "expected truncation notice for --max-mutants 1, got:\n{stdout}"
    );

    let json_out = run_axiom(&[
        "verify",
        "--strict",
        "--check-contract-strength",
        "--max-mutants",
        "20",
        "--json",
        path_str(&ax),
    ]);
    assert_ok(&json_out, "verify --json --max-mutants 20");
    let reports: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    let f = &reports[0]["falsification"];
    assert_eq!(f["status"], "WeakContract");
    let surviving = f["surviving_mutants"].as_array().expect("surviving array");
    assert!(
        surviving.iter().any(|m| {
            m["mutation"]
                .as_str()
                .is_some_and(|s| s.contains(">=") || s.contains("condition"))
        }),
        "expected an if-condition boundary mutation to survive, got: {surviving:?}"
    );
}

#[test]
fn export_ffi_self_contained_ts_bigint_and_unity_bridge_dynamic_bindings() {
    let temp = TestDir::new("ffi_bridge");
    let ax = temp.write(
        "combat.ax",
        r#"
        type EntitySnapshot = { id: Int, hp: Decimal }
        type PlayerInput = { move_x: Float, move_y: Float, is_firing: Bool }
        type Damage =
            | Direct(amount: Decimal)
            | Miss

        ghost fn is_alive(s: EntitySnapshot) -> Bool {
            s.hp > 0.0d
        }

        fn apply_damage(s: EntitySnapshot, dmg: Damage) -> EntitySnapshot {
            match dmg {
                Damage.Direct(amount) => { ...s, hp: s.hp - amount },
                Damage.Miss => s,
            }
        }
        "#,
    );

    let rust_adapter = run_axiom(&["export-ffi", path_str(&ax), "--lang", "rust-adapter"]);
    assert_ok(&rust_adapter, "export-ffi --lang rust-adapter");
    let rust_text = String::from_utf8_lossy(&rust_adapter.stdout);
    assert!(rust_text.contains("mod axiom_core"));
    assert!(rust_text.contains("pub extern \"C\" fn axiom_apply_damage"));
    assert!(!rust_text.contains("is_alive"));

    let rust_sc = run_axiom(&[
        "export-ffi",
        path_str(&ax),
        "--lang",
        "rust",
        "--self-contained",
    ]);
    assert_ok(&rust_sc, "export-ffi --lang rust --self-contained");
    assert_eq!(rust_sc.stdout, rust_adapter.stdout);

    let c_default = run_axiom(&["export-ffi", path_str(&ax), "--lang", "c"]);
    assert_ok(&c_default, "export-ffi --lang c");
    let c_default_text = String::from_utf8_lossy(&c_default.stdout);
    assert!(c_default_text.contains(" apply_damage("));
    assert!(!c_default_text.contains(" axiom_apply_damage("));

    let c_prefixed = run_axiom(&[
        "export-ffi",
        path_str(&ax),
        "--lang",
        "c-prefixed",
        "--guard",
        "COMBAT_H",
    ]);
    assert_ok(&c_prefixed, "export-ffi --lang c-prefixed");
    let c_prefixed_text = String::from_utf8_lossy(&c_prefixed.stdout);
    assert!(c_prefixed_text.contains(" axiom_apply_damage("));

    let ts_bigint = run_axiom(&["export-ffi", path_str(&ax), "--lang", "ts", "--ts-bigint"]);
    assert_ok(&ts_bigint, "export-ffi --lang ts --ts-bigint");
    let ts_text = String::from_utf8_lossy(&ts_bigint.stdout);
    assert!(ts_text.contains("bigint"));
    assert!(ts_text.contains("1_000_000n"));

    let bridge_dir = temp.path.join("unity_out");
    let bridge_out = run_axiom(&[
        "bridge",
        path_str(&ax),
        "--target",
        "unity",
        "--out",
        path_str(&bridge_dir),
        "--library-name",
        "combat_core",
    ]);
    assert_ok(&bridge_out, "bridge --target unity");

    let native_cs = fs::read_to_string(bridge_dir.join("AxiomNative.cs")).expect("AxiomNative.cs");
    assert!(native_cs.contains("axiom_init"));
    assert!(native_cs.contains("axiom_tick"));
    assert!(native_cs.contains("axiom_apply_damage(EntitySnapshot s, DamageTagged dmg)"));
    assert!(!native_cs.contains("is_alive"));

    let db_cs =
        fs::read_to_string(bridge_dir.join("AxiomDoubleBuffer.cs")).expect("AxiomDoubleBuffer.cs");
    assert!(db_cs.contains("public struct DamageTagged"));
    assert!(db_cs.contains("[StructLayout(LayoutKind.Sequential)]"));

    let ffi_rs =
        fs::read_to_string(bridge_dir.join("axiom_unity_ffi.rs")).expect("axiom_unity_ffi.rs");
    assert!(ffi_rs.contains("pub extern \"C\" fn axiom_apply_damage"));
}
