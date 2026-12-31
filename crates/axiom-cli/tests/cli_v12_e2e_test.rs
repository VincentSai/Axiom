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

#[test]
fn ordered_list_match_cannot_hide_a_bad_first_arm() {
    let dir = TestDir::new("ordered");
    let path = dir.write(
        "match.ax",
        r#"
        fn direct(b: Option<Bool>) -> List<Int> ensures { len(result) == 2 } {
            match b {
                Some(true) => push([1,2],3),
                Some(_) => push([1],2),
                None => [1,2],
            }
        }
        fn wrapped(b: Option<Bool>) -> Option<List<Int>>
            ensures { match result { Some(xs) => len(xs) == 2, None => true, } }
        {
            match b {
                Some(true) => Option.Some(push([1,2],3)),
                Some(_) => Option.Some(push([1],2)),
                None => Option.None,
            }
        }
        type Bag = { xs: List<Int> }
        fn record(b: Bool) -> Bag ensures { len(result.xs) == 2 } {
            match b {
                true => Bag { xs: push([1,2],3) },
                true => Bag { xs: push([1],2) },
                _ => Bag { xs: [1,2] },
            }
        }
    "#,
    );
    let out = run_axiom(&["verify", "--strict", "--json", path_str(&path)]);
    assert_fail(&out, "strict");
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports.len(), 3);
    for r in reports {
        assert_eq!(r["status"], "ContractViolation", "{r}");
    }
    assert_fail(&run_axiom(&["emit-rust", path_str(&path)]), "export");
}

#[test]
fn wrapped_vacuity_is_checked_even_without_explicit_requires() {
    let dir = TestDir::new("vacuity");
    let path = dir.write(
        "inputs.ax",
        r#"
        type Void = { n: Int } invariant { n >= 1, n <= 0 }
        type Single = | Item(v: Void)
        type Choice = | Value(v: Void) | Empty
        fn plain(x: Void) -> Int ensures { result == 99 } { 0 }
        fn wrapped(x: Single) -> Int ensures { result == 99 } { 0 }
        fn explicit(x: Single) -> Int requires { true } ensures { result == 99 } { 0 }
        fn both(x: Result<Void, Void>) -> Int ensures { result == 99 } { 0 }
        fn valid(x: Option<Void>) -> Int ensures { result == 0 } { 0 }
        fn choice(x: Choice) -> Int ensures { result == 1 } { 0 }
        fn one(x: Result<Int, Void>) -> Int ensures { result == 0 } { 0 }
    "#,
    );
    let out = run_axiom(&["verify", "--strict", "--json", path_str(&path)]);
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports.len(), 7, "{reports:?}");
    for r in reports {
        let expected = match r["function_name"].as_str().unwrap() {
            "valid" | "one" => "Proved",
            "choice" => "ContractViolation",
            _ => "VacuousContract",
        };
        assert_eq!(r["status"], expected, "{r}");
    }
    let module = axiom_parser::parse_module(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(matches!(
        axiom_smt::verify_function_in_module(&module.functions[1], &module),
        axiom_smt::SmtResult::VacuousContract { .. }
    ));
    let alone=dir.write("single.ax", "type Void = { n: Int } invariant { n >= 1, n <= 0 } type Single = | Item(v: Void) fn wrapped(x: Single) -> Int ensures { result == 99 } { 0 }");
    assert_fail(
        &run_axiom(&["emit-rust", path_str(&alone)]),
        "vacuous export",
    );
}

fn check_rust_profiles(dir: &TestDir, src: &str, probe: &str) {
    let path = dir.write("test.ax", src);
    let out = run_axiom(&["emit-rust", path_str(&path)]);
    assert_ok(&out, "verified export");
    let rust = dir.write(
        "main.rs",
        &format!(
            "{}\nfn main() {{ {probe} }}",
            String::from_utf8(out.stdout).unwrap()
        ),
    );
    for mode in ["yes", "no"] {
        let exe = dir
            .path
            .join(format!("probe_{mode}{}", std::env::consts::EXE_SUFFIX));
        let mut compiler = Command::new("rustc");
        if mode == "no" {
            compiler.arg("-O");
        }
        assert_ok(
            &compiler
                .arg("--edition=2021")
                .arg("-C")
                .arg(format!("debug-assertions={mode}"))
                .arg(&rust)
                .arg("-o")
                .arg(&exe)
                .output()
                .unwrap(),
            "compile",
        );
        assert_ok(&Command::new(exe).output().unwrap(), "execute");
    }
}

#[test]
fn names_do_not_change_builtin_arguments() {
    check_rust_profiles(
        &TestDir::new("scope"),
        r#"
    fn scale(__ax_a: Int) -> Int requires { __ax_a == 3 } ensures { result == 6 } {
        mul_div_floor(2, __ax_a, 1)
    }
    fn scale_control(n: Int) -> Int requires { n == 3 } ensures { result == 6 } {
        mul_div_floor(2, n, 1)
    }
    fn append(__axiom_list: List<Int>) -> List<Int> requires { len(__axiom_list) == 2 } ensures { len(result) == 3 } {
        concat([1], __axiom_list)
    }
    fn nested(xs: List<Int>) -> List<Int> requires { len(xs) == 2 } ensures { len(result) == 2 } {
        let __axiom_list = xs;
        push(push([], __axiom_list[0]), __axiom_list[1])
    }
    "#,
        r#"
        assert_eq!(scale(3),6);
        assert_eq!(scale_control(3),6);
        assert_eq!(append(vec![2,3]),vec![1,2,3]);
        assert_eq!(nested(vec![7,8]),vec![7,8]);
    "#,
    );
}

#[test]
fn skipped_caller_coverage_is_visible() {
    let dir = TestDir::new("coverage");
    let f = "fn inverse(x: Int) -> Int requires { x > 0 } ensures { result == 10 / x } { 10 / x }";
    let path = dir.write(
        "mixed.ax",
        &format!("{f}\nfn demo() -> Int {{ inverse(0) }}"),
    );
    let out = run_axiom(&["verify", "--strict", path_str(&path)]);
    assert_ok(&out, "uncontracted caller");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.split("Summary:").last().unwrap().contains("demo"),
        "{text}"
    );
    let out = run_axiom(&["verify", "--json", "--strict", path_str(&path)]);
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(reports.iter().any(|r| r["status"] == "Skipped"
        && r["function_name"] == "demo"
        && r["has_contracts"] == false));
    for (name, src, expected) in [
        (
            "mixed.ax",
            fs::read_to_string(&path).unwrap(),
            "Unverified functions: demo",
        ),
        ("all.ax", f.to_owned(), "All formal contracts proved"),
        (
            "none.ax",
            "fn other() -> Int { 1 }".to_owned(),
            "Unverified functions: other",
        ),
    ] {
        let fixture = dir.write(name, &src);
        let rust = run_axiom(&["emit-rust", path_str(&fixture)]);
        assert_ok(&rust, "export");
        assert!(String::from_utf8(rust.stdout)
            .unwrap()
            .lines()
            .any(|line| line.starts_with("//") && line.contains(expected)));
    }
}

#[test]
fn ordered_branches_compile_and_respect_outer_conditions() {
    check_rust_profiles(
        &TestDir::new("ordered-positive"),
        r#"
     fn select(b: Option<Bool>, outer: Bool) -> List<Int>
        ensures { len(result) == 2 }
     {
        if outer {
            match b {
                Some(true) => push([1], 2),
                Some(_) => push([3], 4),
                None => [5,6],
            }
        } else { [7,8] }
     }
    "#,
        r#"
        assert_eq!(select(Some(true),true),[1,2]);
        assert_eq!(select(Some(false),true),[3,4]);
        assert_eq!(select(None,true),[5,6]);
        assert_eq!(select(Some(true),false),[7,8]);
    "#,
    );
}

#[test]
fn exact_inputs_are_replayable_in_function_and_obligation_reports() {
    let dir = TestDir::new("models");
    let path=dir.write("model.ax",r#"
        fn bad(x: Int, lo: Int, hi: Int, money: Decimal) -> Int
            requires { x == 9007199254740993, lo == -9223372036854775807 - 1, hi == 9223372036854775807, money == -1.234567d }
            ensures { result == 0 }
        { x }
    "#);
    let out = run_axiom(&["verify", "--strict", "--json", path_str(&path)]);
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    let r = &reports[0];
    assert_eq!(r["status"], "ContractViolation", "{r}");
    let model = &r["counter_example_exact"];
    assert_eq!(model["x"], json!({"kind":"Int","value":"9007199254740993"}));
    assert_eq!(model["lo"]["value"], "-9223372036854775808");
    assert_eq!(model["hi"]["value"], "9223372036854775807");
    assert_eq!(
        model["money"],
        json!({"kind":"DecimalMicros","value":"-1234567"})
    );
    assert!(r["counter_example"].is_object());
    let failed = r["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["outcome"]["Failed"].is_object())
        .unwrap();
    assert_eq!(&failed["outcome"]["Failed"]["counter_example_exact"], model);
    let decoded: axiom_diagnostics::DiagnosticReport = serde_json::from_value(r.clone()).unwrap();
    assert_eq!(
        &serde_json::to_value(decoded).unwrap()["counter_example_exact"],
        model
    );
}

#[test]
fn exact_models_render_in_text_and_sarif() {
    let dir = TestDir::new("exact_report");
    let path=dir.write("err.ax","fn wrong(x: Int, money: Decimal) -> Int requires { x == 9007199254740993, money == -1.234567d } ensures { result == 0 } { x }");
    for format in ["text", "sarif"] {
        let out = run_axiom(&["verify", "--strict", "--format", format, path_str(&path)]);
        assert_fail(&out, format);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("wrong")
                && text.contains("9007199254740993 (Int)")
                && text.contains("-1234567 (DecimalMicros)"),
            "{text}"
        );
    }
}

#[test]
fn exact_model_names_only_inputs_and_matches_reported_clause() {
    let dir = TestDir::new("separate-models");
    let path=dir.write("multiple.ax","type Account = { balance: Decimal }
        fn different(x: Int) -> Int requires { x == 0 || x == 1 } ensures { result == 0, result == 1 } { x }
        fn account(n: Decimal) -> Account requires { n == 1.234567d } ensures { result.balance == 0.0d } { Account { balance: n } }");
    let out = run_axiom(&["verify", "--json", "--strict", path_str(&path)]);
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    for report in reports {
        let first = report["obligations"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|ob| ob["outcome"].get("Failed"))
            .unwrap();
        assert_eq!(
            report["counter_example_exact"], first["counter_example_exact"],
            "{report}"
        );
        assert_eq!(
            report["counter_example_exact"].as_object().unwrap().len(),
            1,
            "{report}"
        );
    }
}

#[test]
fn list_temporary_cannot_shadow_a_called_function() {
    check_rust_profiles(&TestDir::new("list-fn"),"fn __axiom_list() -> Int { 7 } fn create() -> List<Int> ensures { len(result) == 2 } { push([1],__axiom_list()) }","assert_eq!(create(),vec![1,7]);");
}

#[test]
fn decimal_scale_differential() {
    let source = r#"
fn by_int(d: Decimal) -> Decimal
requires { d >= -1.0d, d <= 1.0d }
ensures { result == d } { let scaled = 3 * d; scaled / 3 }
fn truncate(d: Decimal) -> Decimal
requires { d >= -1.0d, d <= 1.0d }
ensures { result == d / 2 } { let x = d * 2; x / 4 }
fn by_decimal(d: Decimal) -> Decimal
requires { d >= -1.0d, d <= 1.0d }
ensures { result == d } { let x = d * 2.0d; x / 2.0d }
fn inverse() -> Decimal ensures { result == 0.333333d } { 1 / 3.0d }
"#;
    let dir = TestDir::new("scale");
    let file = dir.write("scale.ax", source);
    assert_ok(
        &run_axiom(&["verify", path_str(&file), "--strict"]),
        "strict Decimal proof",
    );
    let module = axiom_parser::parse_module(source).unwrap();
    let mut versions = Vec::new();
    for enabled in [false, true] {
        let typed = axiom_ast::TypedModule::measured(&module, enabled);
        axiom_diagnostics::typecheck::check_typed_module(&typed).unwrap();
        let after_check = typed.inference_counts();
        let queries: Vec<_> = module
            .functions
            .iter()
            .map(|f| {
                axiom_smt::smtlib2::generate_typed_smtlib2(f, &typed)
                    .unwrap()
                    .combined_query
            })
            .collect();
        let after_smt = typed.inference_counts();
        let rust = axiom_transpiler::transpile_typed(&typed).unwrap();
        let after_rust = typed.inference_counts();
        eprintln!("typed={enabled} (inferred, reused) check={after_check:?} SMT={after_smt:?} Rust={after_rust:?}");
        if enabled {
            assert!(after_check.1 > 0 && after_smt.1 > after_check.1 && after_rust.1 > after_smt.1);
        }
        versions.push((queries, rust));
    }
    assert_eq!(versions[0], versions[1]);
    check_rust_profiles(
        &dir,
        source,
        r#"
    for x in [-999999, -3,-1,0,1,3,999999] {
        assert_eq!(by_int(x),x);
        assert_eq!(truncate(x),x/2);
        assert_eq!(by_decimal(x),x);
    }
    assert_eq!(inverse(),333333);
    "#,
    );
}

#[test]
fn verified_capped_credit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/stdlib");
    let dir = TestDir::new("credit");
    let module = fs::read_to_string(root.join("capped_credit.ax")).unwrap();
    let demo = fs::read_to_string(root.join("demo.ax")).unwrap();
    let lib = dir.write("capped_credit.ax", &module);
    let entry = dir.write("demo.ax", &demo);
    for file in [&lib, &entry] {
        let output = run_axiom(&[
            "verify",
            path_str(file),
            "--strict",
            "--fail-on-weak",
            "--max-mutants",
            "100",
            "--json",
        ]);
        assert_ok(&output, "credit proof and strength");
        let rows: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
        for row in rows {
            assert_eq!(row["status"], "Proved");
            let stats = &row["falsification"];
            assert_eq!(stats["status"], "Strong");
            assert_eq!(
                stats["mutants_total_generated"].as_u64().unwrap(),
                stats["mutants_killed"].as_u64().unwrap()
                    + stats["mutants_equivalent"].as_u64().unwrap_or(0)
            );
        }
    }
    check_rust_profiles(
        &dir,
        &demo,
        r#"
        for (b,a,c,want) in [(3,0,10,3),(3,7,10,10),(3,8,10,10),(10,1,10,10),
            (i64::MAX-1,i64::MAX,i64::MAX,i64::MAX),(0,0,0,0)] {
            assert_eq!(deposit(b,a,c),want);
        }
    "#,
    );
    for args in ["-1,0,1", "1,-1,2", "2,0,1"] {
        let bad = dir.write(
            "bad.ax",
            &format!(
                r#"import "capped_credit.ax" as Credit;
            fn bad() -> Int ensures {{ result >= 0 }} {{ Credit.capped_credit({args}) }}"#
            ),
        );
        let output = run_axiom(&["verify", path_str(&bad), "--strict", "--json"]);
        assert_fail(&output, "outside domain");
        let msg = String::from_utf8(output.stdout).unwrap();
        assert!(
            msg.contains("ContractViolation") && msg.contains("RequiresWellFormedness"),
            "{msg}"
        );
    }
    for guard in ["amount < cap - balance", "amount >= cap - balance - 1"] {
        let wrong = module.replace("amount > cap - balance {", &format!("{guard} {{"));
        let path = dir.write("wrong.ax", &wrong);
        let output = run_axiom(&["verify", path_str(&path), "--strict", "--json"]);
        assert_fail(&output, "incorrect implementation");
        assert!(String::from_utf8_lossy(&output.stdout).contains("ContractViolation"));
    }
}

#[test]
fn decimal_scale_rejections() {
    let dir = TestDir::new("scale-negative");
    for (expr, status) in [
        ("d / 0", "ContractViolation"),
        ("d * 2", "ContractViolation"),
        ("1 / 0.0d", "ContractViolation"),
        ("d + 1", "TypeError"),
        ("d - 1", "TypeError"),
        ("d % 1", "TypeError"),
        ("let f = 1.0; d * f", "TypeError"),
    ] {
        let path = dir.write(
            "negative.ax",
            &format!("fn bad(d: Decimal) -> Decimal ensures {{ result == result }} {{ {expr} }}"),
        );
        let module = axiom_parser::parse_module(&fs::read_to_string(&path).unwrap()).unwrap();
        let legacy = axiom_ast::TypedModule::measured(&module, false);
        let typed = axiom_ast::TypedModule::resolve(&module);
        let checked = axiom_diagnostics::typecheck::check_typed_module;
        assert_eq!(checked(&legacy), checked(&typed));
        if status == "ContractViolation" {
            let query = |ir: &axiom_ast::TypedModule| {
                axiom_smt::smtlib2::generate_typed_smtlib2(&module.functions[0], ir)
                    .unwrap()
                    .combined_query
            };
            assert_eq!(query(&legacy), query(&typed));
        }
        let out = run_axiom(&["verify", path_str(&path), "--strict", "--json"]);
        assert_fail(&out, "invalid scale");
        let msg = String::from_utf8(out.stdout).unwrap();
        assert!(msg.contains(status), "{msg}");
        assert_fail(
            &run_axiom(&["emit-rust", path_str(&path)]),
            "invalid export",
        );
    }
    let path = dir.write(
        "float.ax",
        "fn bad(x: Float) -> Float ensures { result == x } { x }",
    );
    let out = run_axiom(&["verify", path_str(&path), "--strict", "--json"]);
    assert_fail(&out, "Float");
    assert!(String::from_utf8_lossy(&out.stdout).contains("Skipped"));
}
