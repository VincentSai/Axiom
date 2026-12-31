use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(prefix: &str) -> PathBuf {
    let nonce = NEXT_TEMP_DIR.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "axiom-cli-pool-test-{prefix}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("temp dir should be created");
    path
}

fn axiom_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_axiom"))
}

#[test]
fn assembled_source_preserves_the_verified_candidate_in_a_larger_expression() {
    let dir = temp_dir("nested-expression");
    fs::write(
        dir.join("task.ax"),
        "// preserve this comment\nfn double_next(x: Int) -> Int\n\
         requires { x >= 0, x <= 10 } ensures { result == 2 * (x + 1) } { 2 * ?term }",
    )
    .unwrap();
    fs::write(dir.join("answers.json"), r#"{"term":"x + 1"}"#).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(axiom_bin())
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run(&[
        "pool",
        "assemble",
        "task.ax",
        "--strict",
        "--solutions",
        "answers.json",
        "-o",
        "assembled.ax",
    ]);
    let assembled = fs::read_to_string(dir.join("assembled.ax")).unwrap();
    assert!(assembled.contains("// preserve this comment"));
    run(&["verify", "assembled.ax", "--strict"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inspect_candidate_identifies_syntax_trees_and_invalidates_changed_context() {
    let dir = temp_dir("inspect");
    let src = dir.join("task.ax");
    let dep = dir.join("helper.ax");
    let db = dir.join("pool.json");
    let expr = dir.join("candidate.expr");
    fs::write(
        &src,
        "import \"helper.ax\"; fn f(x: Int) -> Int ensures { result == x } { ?body }",
    )
    .unwrap();
    fs::write(&dep, "fn n() -> Int { 1 }").unwrap();
    let inspect = |body: &str| {
        fs::write(&expr, body).unwrap();
        let output = Command::new(axiom_bin())
            .args(["pool", "inspect-candidate"])
            .arg(&src)
            .args(["--hole", "body", "--expr"])
            .arg(&expr)
            .arg("--db")
            .arg(&db)
            .args(["--strict", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let first = inspect("x + 1");
    assert!(first["ast_digest"].is_string() && first["context_digest"].is_string());
    let second = inspect(" (x + (1)) // ignored");
    assert_eq!(first, second);
    assert_ne!(inspect("x - 1")["ast_digest"], first["ast_digest"]);
    fs::write(&dep, "fn n() -> Int { 2 }").unwrap();
    assert_ne!(inspect("x + 1")["context_digest"], first["context_digest"]);
    assert_eq!(
        inspect("if x > 0 { mul_div_floor (x, 2, 3) } else { 0 }")["uses_mul_div_floor"],
        true
    );
    assert_eq!(
        inspect("not_mul_div_floor(x) // mul_div_floor(x, 2, 3)")["uses_mul_div_floor"],
        false
    );
    let invalid = inspect("if x > 0 {");
    assert!(invalid["ast_digest"].is_null());
    assert_eq!(invalid["parse_rejection"]["error_kind"], "parse_error");
    assert_eq!(invalid["parse_rejection"]["proved"], false);
    assert!(!db.exists());
    // A freshly opened DB has the same root as the skeleton. A solved dependency
    // changes that root even when none of the source files on disk have changed.
    fs::write(
        &src,
        "fn f(x: Int) -> Int ensures { result == x } { ?body }
         fn g(x: Int) -> Int ensures { result == x } { ?other }",
    )
    .unwrap();
    let before = inspect("x");
    let status = Command::new(axiom_bin())
        .args(["pool", "status"])
        .arg(&src)
        .arg("--db")
        .arg(&db)
        .args(["--strict", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success());
    assert_eq!(before, inspect("x"));
    let solved = Command::new(axiom_bin())
        .args(["pool", "submit"])
        .arg(&src)
        .args(["--hole", "other", "--expr"])
        .arg(&expr)
        .arg("--db")
        .arg(&db)
        .args(["--strict", "--json"])
        .output()
        .unwrap();
    assert!(solved.status.success(), "{solved:?}");
    let snapshot = fs::read(&db).unwrap();
    assert_ne!(before["context_digest"], inspect("x")["context_digest"]);
    assert_eq!(snapshot, fs::read(&db).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pool_cli_status_submit_and_assemble_flow() {
    let dir = temp_dir("cli-pool");
    let skeleton_path = dir.join("math_skeleton.ax");
    let skeleton_content = r#"
type Point = {
    x: Int,
    y: Int,
}

fn increment(x: Int) -> Int
    requires {
        x >= 0,
        x < 1000000,
    }
    ensures {
        result > x,
    }
{
    ?inc_hole
}
"#;
    fs::write(&skeleton_path, skeleton_content).expect("skeleton write should succeed");

    // 1. Test xiom pool status
    let status_output = Command::new(axiom_bin())
        .args(["pool", "status", skeleton_path.to_str().unwrap()])
        .output()
        .expect("pool status should execute");
    assert!(status_output.status.success(), "status should exit 0");
    let stdout = String::from_utf8_lossy(&status_output.stdout);
    assert!(stdout.contains("Axiom Task Pool"));
    assert!(stdout.contains("?inc_hole"));
    assert!(stdout.contains("increment"));

    // 2. Test xiom pool submit with an invalid candidate violating contracts
    let submit_bad = Command::new(axiom_bin())
        .args([
            "pool",
            "submit",
            skeleton_path.to_str().unwrap(),
            "--hole",
            "inc_hole",
            "--expr",
            "x - 1",
        ])
        .output()
        .expect("pool submit bad should execute");
    assert!(
        !submit_bad.status.success(),
        "submit bad should exit with non-zero"
    );
    let stderr_or_stdout = format!(
        "{}\n{}",
        String::from_utf8_lossy(&submit_bad.stdout),
        String::from_utf8_lossy(&submit_bad.stderr)
    );
    assert!(stderr_or_stdout.contains("counter-example"));

    // 3. Test xiom pool submit with a valid candidate satisfying contracts
    let submit_good = Command::new(axiom_bin())
        .args([
            "pool",
            "submit",
            skeleton_path.to_str().unwrap(),
            "--hole",
            "inc_hole",
            "--expr",
            "x + 1",
        ])
        .output()
        .expect("pool submit good should execute");
    assert!(
        submit_good.status.success(),
        "submit good should exit with 0"
    );
    let good_stdout = String::from_utf8_lossy(&submit_good.stdout);
    assert!(good_stdout.contains("[ACCEPTED]"));

    // 4. Test xiom pool assemble with a solutions file
    let sol_file = dir.join("solutions.json");
    fs::write(&sol_file, r#"{"inc_hole": "x + 2"}"#).expect("solutions write should succeed");
    let out_file = dir.join("assembled.ax");

    let assemble_output = Command::new(axiom_bin())
        .args([
            "pool",
            "assemble",
            skeleton_path.to_str().unwrap(),
            "--solutions",
            sol_file.to_str().unwrap(),
            "--output",
            out_file.to_str().unwrap(),
        ])
        .output()
        .expect("pool assemble should execute");
    assert!(
        assemble_output.status.success(),
        "assemble should exit with 0"
    );
    assert!(out_file.exists(), "assembled file should be created");
    let assembled_content =
        fs::read_to_string(&out_file).expect("assembled file should be readable");
    assert!(assembled_content.contains("x + 2"));
    assert!(!assembled_content.contains("?inc_hole"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pool_cli_auto_heal_solve_flow() {
    let dir = temp_dir("cli-solve");
    let skeleton_path = dir.join("abs_skeleton.ax");
    let skeleton_content = r#"
fn safe_abs(x: Int) -> Int
    requires {
        x > -1000000,
        x < 1000000,
    }
    ensures {
        result >= 0,
    }
{
    ?abs_hole
}
"#;
    fs::write(&skeleton_path, skeleton_content).expect("skeleton write should succeed");

    // 运行 axiom pool solve --file skeleton.ax --hole abs_hole --engine mock --max-steps 3 --json
    let solve_output = Command::new(axiom_bin())
        .args([
            "pool",
            "solve",
            skeleton_path.to_str().unwrap(),
            "--hole",
            "abs_hole",
            "--engine",
            "mock",
            "--max-steps",
            "3",
            "--json",
        ])
        .output()
        .expect("pool solve should execute");

    assert!(
        solve_output.status.success(),
        "solve command should succeed with exit code 0. stderr: {}",
        String::from_utf8_lossy(&solve_output.stderr)
    );

    let stdout = String::from_utf8_lossy(&solve_output.stdout);
    let outcome: axiom_agent_pool::auto_heal::AutoHealOutcome =
        serde_json::from_str(&stdout).expect("output should deserialize into AutoHealOutcome");

    assert!(outcome.success, "auto-heal outcome should be success");
    assert_eq!(outcome.hole_id, "abs_hole");
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(outcome.history.len(), 2);
    assert!(!outcome.history[0].proved);
    assert!(outcome.history[0].counter_example.is_some());
    assert!(!outcome.history[0].failed_obligations.is_empty());
    assert!(outcome.history[1].proved);
    assert!(outcome.history[1].counter_example.is_none());
    assert!(outcome.history[1].failed_obligations.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pool_cli_submit_and_solve_surface_failed_obligations() {
    let dir = temp_dir("cli-failed-obligations");

    // 1. axiom pool submit violating Record invariant (human + --json)
    let account_path = dir.join("account_skeleton.ax");
    let account_source = r#"
type Account = {
    id: Int,
    balance: Int,
} invariant {
    balance >= 0,
}

fn withdraw(acc: Account, amount: Int) -> Account
    requires { amount >= 0 }
{
    ?withdraw_impl
}
"#;
    fs::write(&account_path, account_source).expect("account skeleton write should succeed");

    let submit_human = Command::new(axiom_bin())
        .args([
            "pool",
            "submit",
            account_path.to_str().unwrap(),
            "--hole",
            "withdraw_impl",
            "--expr",
            "Account { id: acc.id, balance: acc.balance - amount }",
        ])
        .output()
        .expect("pool submit human should execute");
    assert!(
        !submit_human.status.success(),
        "submit violating invariant must exit non-zero"
    );
    let human_stdout = String::from_utf8_lossy(&submit_human.stdout);
    assert!(
        human_stdout.contains("Failed obligations:"),
        "expected Failed obligations section in human output, got:\n{human_stdout}"
    );
    assert!(
        human_stdout.contains("TypeInvariant(\"Account\")"),
        "expected TypeInvariant(\"Account\") in human output, got:\n{human_stdout}"
    );
    assert!(
        human_stdout.contains("Counter-example:"),
        "expected Counter-example line in human output, got:\n{human_stdout}"
    );

    let submit_json = Command::new(axiom_bin())
        .args([
            "pool",
            "submit",
            account_path.to_str().unwrap(),
            "--hole",
            "withdraw_impl",
            "--expr",
            "Account { id: acc.id, balance: acc.balance - amount }",
            "--json",
        ])
        .output()
        .expect("pool submit json should execute");
    assert!(
        !submit_json.status.success(),
        "submit --json violating invariant must exit non-zero"
    );
    let json_stdout = String::from_utf8_lossy(&submit_json.stdout);
    let dto: axiom_agent_pool::SubmitOutcomeDto =
        serde_json::from_str(&json_stdout).expect("submit --json must deserialize cleanly");
    assert_eq!(dto.status, axiom_agent_pool::SubmitStatus::Rejected);
    assert!(!dto.proved);
    assert!(
        dto.failed_obligations
            .iter()
            .any(|ob| ob.kind == axiom_smt::ObligationKind::TypeInvariant("Account".into())),
        "expected TypeInvariant(\"Account\") in JSON failed_obligations, got: {:?}",
        dto.failed_obligations
    );
    let raw_json: serde_json::Value = serde_json::from_str(&json_stdout).expect("parse raw json");
    assert!(
        raw_json.get("failed_obligations").is_some(),
        "JSON output must include failed_obligations when non-empty"
    );

    // 2. axiom pool solve human output surfaces failed obligations on rejected healing step
    let abs_path = dir.join("abs_skeleton.ax");
    let abs_source = r#"
fn safe_abs(x: Int) -> Int
    requires {
        x > -1000000,
        x < 1000000,
    }
    ensures {
        result >= 0,
    }
{
    ?abs_hole
}
"#;
    fs::write(&abs_path, abs_source).expect("abs skeleton write should succeed");

    let solve_human = Command::new(axiom_bin())
        .args([
            "pool",
            "solve",
            abs_path.to_str().unwrap(),
            "--hole",
            "abs_hole",
            "--engine",
            "mock",
            "--max-steps",
            "3",
        ])
        .output()
        .expect("pool solve human should execute");
    assert!(
        solve_human.status.success(),
        "solve human should succeed with mock engine. stderr: {}",
        String::from_utf8_lossy(&solve_human.stderr)
    );
    let solve_stdout = String::from_utf8_lossy(&solve_human.stdout);
    assert!(
        solve_stdout.contains("Failed obligations:"),
        "expected Failed obligations section in solve human output, got:\n{solve_stdout}"
    );
    assert!(
        solve_stdout.contains("EnsuresClause(0)"),
        "expected EnsuresClause(0) in solve human output, got:\n{solve_stdout}"
    );
    assert!(
        solve_stdout.contains("Counter-example:"),
        "expected Counter-example line in solve human output, got:\n{solve_stdout}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pool_cli_submit_json_emits_structured_diagnostics_and_repair_hints() {
    let dir = temp_dir("cli-submit-json-hints");
    let source_path = dir.join("pricing_skeleton.ax");
    let source = r#"
effect AuditLog {
    fn record(code: Int): ()
}

type Tier =
    | Standard
    | Gold

ghost fn tier_bonus(t: Tier) -> Int {
    match t {
        Tier.Standard => 0,
        Tier.Gold => 10,
    }
}

fn price(t: Tier, base: Int) -> Int
    requires { base >= 0, base <= 1000 }
    ensures { result >= base + tier_bonus(t) }
{
    ?price_h
}
"#;
    fs::write(&source_path, source).expect("source write should succeed");

    let cases = [
        (
            "if base > 0 then base else 0",
            "parse_error",
            "if cond { a } else { b }",
        ),
        (
            "match t { Tier::Gold => base + 10, _ => base }",
            "parse_error",
            "dot syntax",
        ),
        ("base + tier_bonus(t)", "type_error", "ghost fn"),
        ("AuditLog.record(base)", "effect_violation", "with [...]"),
    ];

    for (candidate, expected_kind, expected_hint_substr) in cases {
        let output = Command::new(axiom_bin())
            .args([
                "pool",
                "submit",
                source_path.to_str().unwrap(),
                "--hole",
                "price_h",
                "--expr",
                candidate,
                "--json",
            ])
            .output()
            .expect("pool submit --json should execute");

        assert!(
            !output.status.success(),
            "candidate `{candidate}` must exit non-zero"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let dto: axiom_agent_pool::SubmitOutcomeDto = serde_json::from_str(&stdout)
            .unwrap_or_else(|err| {
                panic!("candidate `{candidate}` must emit valid SubmitOutcomeDto JSON on stdout (got err: {err}):\nstdout:\n{stdout}\nstderr:\n{stderr}")
            });
        assert_eq!(dto.status, axiom_agent_pool::SubmitStatus::Rejected);
        assert!(!dto.proved);
        assert_eq!(
            dto.error_kind.as_deref(),
            Some(expected_kind),
            "unexpected error_kind for `{candidate}`: {:?}",
            dto.error_kind
        );
        let hint = dto
            .repair_hint
            .as_deref()
            .unwrap_or_else(|| panic!("missing repair_hint for `{candidate}`"));
        assert!(
            hint.contains(expected_hint_substr),
            "expected repair_hint for `{candidate}` to contain `{expected_hint_substr}`, got: {hint}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extract_holes_cli_emits_doc_comment_and_prunes_distractors() {
    let dir = temp_dir("cli-extract-holes-v3");
    let source_path = dir.join("with_docs.ax");
    let source = r#"
type Distractor = {
    tag: Int,
}

fn d1(x: Int) -> Int { x + 1 }
fn d2(x: Int) -> Int { x + 2 }
fn d3(x: Int) -> Int { x + 3 }
fn d4(x: Int) -> Int { x + 4 }
fn d5(d: Distractor) -> Int { d.tag }

/// Returns the input increased by one while staying positive.
fn inc_pos(x: Int) -> Int
    requires { x >= 0, x < 1000 }
    ensures { result == x + 1 }
{
    ?inc_pos_h
}
"#;
    fs::write(&source_path, source).expect("source write should succeed");

    let output = Command::new(axiom_bin())
        .args(["extract-holes", source_path.to_str().unwrap()])
        .output()
        .expect("extract-holes should execute");
    assert!(
        output.status.success(),
        "extract-holes failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let tasks: Vec<axiom_hole_extractor::HoleTask> =
        serde_json::from_str(&stdout).expect("extract-holes output must parse as Vec<HoleTask>");
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        tasks[0].doc_comment.as_deref(),
        Some("Returns the input increased by one while staying positive.")
    );
    assert!(
        tasks[0].available_helpers.is_empty(),
        "expected unrelated distractor helpers to be pruned, got: {:?}",
        tasks[0].available_helpers
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn strict_submit_locates_the_inner_separator_in_the_original_candidate() {
    let dir = temp_dir("syntax");
    let path = dir.join("task.ax");
    fs::write(
        &path,
        "fn f(x: Int) -> Int ensures { result == x } { ?body }",
    )
    .unwrap();
    let file = dir.join("candidate.ax");
    for (input, structure, col) in [
        ("match x { 1 => 0\r\n  _ => 1 }", "match_arm", 3),
        ("let\tv = f(1\r\n  2); v", "call_argument", 3),
        ("f(\"multi\r\nopaque\" 2)", "call_argument", 9),
        ("match x { _ => R { a: 1\r\n  b: 2 } }", "record_field", 3),
        (
            "match x { _ => outer(inner(\r\n  \"中\" 2)) }",
            "call_argument",
            7,
        ),
    ] {
        fs::write(
            &file,
            format!("\r\n/* sk-secret-not-for-feedback */ {input}"),
        )
        .unwrap();
        let invoke = |json: bool| {
            let mut cmd = Command::new(axiom_bin());
            cmd.args([
                "pool",
                "submit",
                path.to_str().unwrap(),
                "--strict",
                "--hole",
                "body",
                "--expr",
                file.to_str().unwrap(),
            ]);
            if json {
                cmd.arg("--json");
            }
            let out = cmd.output().unwrap();
            assert!(!out.status.success());
            let body = String::from_utf8(if json { out.stdout } else { out.stderr }).unwrap();
            assert!(!body.contains("sk-secret") && !body.contains("opaque"));
            body
        };
        let dto: serde_json::Value = serde_json::from_str(&invoke(true)).unwrap();
        let error = &dto["syntax"];
        assert_eq!(error["structure"], structure, "{dto}");
        assert_eq!(error["kind"], "missing_comma");
        assert_eq!(error["line"], 3);
        assert_eq!(error["column"], col);
        assert!((1..=96).contains(&error["context"].as_str().unwrap().chars().count()));
        if structure != "match_arm" {
            assert!(!dto["repair_hint"].as_str().unwrap().contains("match"));
        }
        let text = invoke(false);
        assert!(
            text.contains(structure) && text.contains(&format!("3:{col}")),
            "{text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
