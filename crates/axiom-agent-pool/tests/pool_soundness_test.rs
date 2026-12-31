use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axiom_agent_pool::auto_heal::solve_and_heal_with_strategy;
use axiom_agent_pool::{ast_contains_any_hole, AgentTaskPool, HoleStatus, PoolError};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "axiom-pool-soundness-{label}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn submit_rejects_undeclared_effect_and_std_external_calls() {
    let source = r#"
        effect Logger {
            fn log(msg: String): ()
        }

        fn compute(x: Int) -> Int
            requires { x >= 0 }
            ensures { result >= 0 }
        {
            ?compute_impl
        }
    "#;

    let mut pool = AgentTaskPool::from_source(source).expect("skeleton should parse");

    let err_effect = pool
        .submit_solution("compute_impl", r#"Logger.log("hi")"#)
        .expect_err("undeclared effect call must be rejected");
    assert!(
        matches!(err_effect, PoolError::EffectViolation(ref msg) if msg.contains("Logger")),
        "expected EffectViolation mentioning Logger, got: {err_effect:?}"
    );
    assert_eq!(
        pool.hole_status("compute_impl"),
        Some(HoleStatus::Unresolved)
    );

    let err_std = pool
        .submit_solution("compute_impl", r#"std.fs.read_to_string("a.txt")"#)
        .expect_err("std external call must be rejected");
    assert!(
        matches!(err_std, PoolError::EffectViolation(ref msg) if msg.contains("std")),
        "expected EffectViolation mentioning std, got: {err_std:?}"
    );
    assert_eq!(
        pool.hole_status("compute_impl"),
        Some(HoleStatus::Unresolved)
    );
}

#[test]
fn submit_rejects_ghost_call_decimal_int_mix_and_wrong_return_type() {
    let source = r#"
        ghost fn ghost_add(a: Int, b: Int) -> Int {
            a + b
        }

        fn use_ghost(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result >= 0 }
        {
            ?ghost_hole
        }

        fn add_money(amount: Decimal, count: Int) -> Decimal
            requires { amount >= 0.0d, count >= 0 }
            ensures { result >= 0.0d }
        {
            ?decimal_hole
        }

        fn return_int(x: Int) -> Int
            requires { x >= 0 }
            ensures { result >= 0 }
        {
            ?type_hole
        }
    "#;

    let mut pool = AgentTaskPool::from_source(source).expect("skeleton should parse");

    let err_ghost = pool
        .submit_solution("ghost_hole", "ghost_add(x, 1)")
        .expect_err("calling ghost fn from non-ghost body must fail typecheck");
    assert!(
        matches!(err_ghost, PoolError::TypeError(ref msg) if msg.contains("ghost")),
        "expected TypeError mentioning ghost function, got: {err_ghost:?}"
    );

    let err_decimal = pool
        .submit_solution("decimal_hole", "amount + count")
        .expect_err("mixing Decimal + Int must fail typecheck");
    assert!(
        matches!(err_decimal, PoolError::TypeError(ref msg) if msg.contains("Decimal")),
        "expected TypeError mentioning Decimal, got: {err_decimal:?}"
    );

    let err_ret = pool
        .submit_solution("type_hole", "true")
        .expect_err("returning Bool for Int function must fail typecheck");
    assert!(
        matches!(err_ret, PoolError::TypeError(ref msg) if msg.contains("return type")),
        "expected TypeError mentioning return type, got: {err_ret:?}"
    );
}

#[test]
fn submit_draft_rejects_bad_candidates_without_polluting_provisional_drafts() {
    let source = r#"
        effect Net {
            fn fetch(url: String): String
        }

        fn calc(amount: Decimal, n: Int) -> Decimal {
            ?calc_hole
        }
    "#;

    let mut pool = AgentTaskPool::from_source(source).expect("skeleton should parse");

    let err_eff = pool
        .submit_draft_solution("calc_hole", r#"Net.fetch("https://example.com")"#)
        .expect_err("draft with undeclared effect must be rejected");
    assert!(
        matches!(err_eff, PoolError::EffectViolation(_)),
        "expected EffectViolation, got: {err_eff:?}"
    );
    assert_eq!(pool.hole_status("calc_hole"), Some(HoleStatus::Unresolved));
    assert!(pool.database().drafts().is_empty());
    assert!(ast_contains_any_hole(&pool.assemble_provisional_module()));

    let err_ty = pool
        .submit_draft_solution("calc_hole", "amount + n")
        .expect_err("draft mixing Decimal + Int must be rejected");
    assert!(
        matches!(err_ty, PoolError::TypeError(_)),
        "expected TypeError, got: {err_ty:?}"
    );
    assert_eq!(pool.hole_status("calc_hole"), Some(HoleStatus::Unresolved));
    assert!(pool.database().drafts().is_empty());
    assert!(ast_contains_any_hole(&pool.assemble_provisional_module()));

    // A well-typed, effect-clean draft still succeeds.
    pool.submit_draft_solution("calc_hole", "amount")
        .expect("valid draft should succeed");
    assert_eq!(pool.hole_status("calc_hole"), Some(HoleStatus::Provisional));
    assert!(!ast_contains_any_hole(&pool.assemble_provisional_module()));
}

#[test]
fn assemble_verified_module_rejects_zero_hole_effect_and_type_errors() {
    let bad_effect_source = r#"
        effect Logger {
            fn log(msg: String): ()
        }

        fn bad() -> () {
            Logger.log("oops")
        }
    "#;
    let pool_eff = AgentTaskPool::from_source(bad_effect_source).expect("parses");
    let err_eff = pool_eff
        .assemble_verified_module()
        .expect_err("zero-hole undeclared effect must fail assembly");
    assert!(
        matches!(err_eff, PoolError::EffectViolation(_)),
        "expected EffectViolation, got: {err_eff:?}"
    );

    let bad_type_source = r#"
        fn bad() -> Int {
            true
        }
    "#;
    let pool_ty = AgentTaskPool::from_source(bad_type_source).expect("parses");
    let err_ty = pool_ty
        .assemble_verified_module()
        .expect_err("zero-hole type error must fail assembly");
    assert!(
        matches!(err_ty, PoolError::TypeError(_)),
        "expected TypeError, got: {err_ty:?}"
    );
}

#[test]
fn auto_heal_recovers_from_effect_violation_and_type_error_feedback() {
    let source = r#"
        effect Audit {
            fn write(msg: String): ()
        }

        fn safe_double(x: Int) -> Int
            requires { x >= 0, x <= 1000 }
            ensures { result == x + x }
        {
            ?double_impl
        }
    "#;

    let mut pool = AgentTaskPool::from_source(source).expect("skeleton should parse");
    let outcome =
        solve_and_heal_with_strategy(&mut pool, "double_impl", 3, |step, feedback| match step {
            0 => {
                assert!(feedback.is_none());
                r#"Audit.write("bad")"#.to_string()
            }
            1 => {
                let fb = feedback.expect("step 1 should receive effect violation feedback");
                assert!(
                    fb.contains("Effect violation"),
                    "expected effect violation feedback, got: {fb}"
                );
                "true".to_string()
            }
            _ => {
                let fb = feedback.expect("step 2 should receive type error feedback");
                assert!(
                    fb.contains("Type error"),
                    "expected type error feedback, got: {fb}"
                );
                "x + x".to_string()
            }
        })
        .expect("auto-heal loop should not abort on EffectViolation or TypeError");

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 3);
    assert_eq!(outcome.final_solution.as_deref(), Some("x + x"));
    assert!(outcome.history[0]
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("Effect violation")));
    assert!(outcome.history[1]
        .reason
        .as_deref()
        .is_some_and(|r| r.contains("Type error")));
    assert!(outcome.history[2].proved);
}

#[test]
fn changing_an_import_during_repair_requires_fresh_verification_and_models() {
    let dir = unique_temp_dir("repair-import");
    let helper = dir.join("helper.ax");
    let entry = dir.join("main.ax");
    fs::write(&helper, "fn selected(x: Int) -> Bool { x == 1 }").unwrap();
    fs::write(
        &entry,
        r#"import "helper.ax";
        fn f(x: Int) -> Int requires { selected(x) } ensures { result == x } { ?h }"#,
    )
    .unwrap();
    let mut pool = AgentTaskPool::from_file(&entry).unwrap();
    let out = solve_and_heal_with_strategy(&mut pool, "h", 3, |step, feedback| match step {
        0 => "0".into(),
        1 => {
            assert!(feedback.unwrap().contains("x = 1 (Int)"));
            fs::write(&helper, "fn selected(x: Int) -> Bool { x == 2 }").unwrap();
            "(0)".into()
        }
        _ => {
            let message = feedback.unwrap();
            assert!(
                message.contains("x = 2 (Int)") && !message.contains("x = 1 (Int)"),
                "{message}"
            );
            "x".into()
        }
    })
    .unwrap();
    assert_eq!((out.strict_submissions, out.duplicate_candidates), (3, 0));
    assert!(out.success && pool.assemble_verified_module().is_ok());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn from_file_and_open_persisted_support_multi_file_imports() {
    let dir = unique_temp_dir("imports");
    let helpers_path = dir.join("helpers.ax");
    let main_path = dir.join("main.ax");
    let db_path = dir.join("astdb.json");

    fs::write(
        &helpers_path,
        r#"
        fn add_one(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            x + 1
        }
        "#,
    )
    .expect("write helpers.ax");

    fs::write(
        &main_path,
        r#"
        import "helpers.ax";

        fn bump_twice(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result == x + 2 }
        {
            ?bump_impl
        }
        "#,
    )
    .expect("write main.ax");

    let mut mem_pool = AgentTaskPool::from_file(&main_path).expect("from_file should load imports");
    assert_eq!(mem_pool.pending_hole_ids(), vec!["bump_impl".to_string()]);
    let res = mem_pool
        .submit_solution("bump_impl", "add_one(add_one(x))")
        .expect("imported helper should be usable");
    assert!(res.is_proved(), "expected proved result, got: {res:?}");
    let assembled = mem_pool
        .assemble_verified_module()
        .expect("multi-file module should assemble");
    assert!(assembled.functions.iter().any(|f| f.name == "add_one"));
    assert!(assembled.functions.iter().any(|f| f.name == "bump_twice"));

    let mut persisted_pool = AgentTaskPool::open_persisted(&main_path, &db_path)
        .expect("open_persisted should load imports");
    assert_eq!(
        persisted_pool.pending_hole_ids(),
        vec!["bump_impl".to_string()]
    );
    let res2 = persisted_pool
        .submit_solution("bump_impl", "add_one(add_one(x))")
        .expect("imported helper should verify in persisted pool");
    assert!(res2.is_proved(), "expected proved result, got: {res2:?}");
    assert!(persisted_pool.assemble_verified_module().is_ok());

    let missing_path = dir.join("missing.ax");
    let err_load = AgentTaskPool::from_file(&missing_path)
        .expect_err("missing file should fail with PoolError::Load");
    assert!(
        matches!(err_load, PoolError::Load(_)),
        "expected PoolError::Load, got: {err_load:?}"
    );

    let bad_parse_path = dir.join("bad.ax");
    fs::write(&bad_parse_path, "fn broken( { }").expect("write bad.ax");
    let err_parse = AgentTaskPool::from_file(&bad_parse_path)
        .expect_err("syntax error should preserve PoolError::Parse");
    assert!(
        matches!(err_parse, PoolError::Parse(_)),
        "expected PoolError::Parse, got: {err_parse:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

fn advance_db_root_to_module(db_path: &std::path::Path, module_source: &str) -> axiom_db::NodeHash {
    let module = axiom_parser::parse_module(module_source).expect("latest module should parse");
    axiom_effects::check_module_effects(&module).expect("latest module itself is effect-clean");
    axiom_diagnostics::typecheck::check_module_types_skip_holes(&module)
        .expect("latest module itself is well-typed");

    let mut db = axiom_db::AstDatabase::open(db_path).expect("open shared db");
    let rec = db.insert_module(&module).expect("insert latest module");
    drop(db);

    let raw = fs::read_to_string(db_path).expect("read db json");
    let mut json: serde_json::Value = serde_json::from_str(&raw).expect("parse db json");
    json["root_ref"] = serde_json::Value::String(rec.module_hash.as_str().to_owned());
    fs::write(
        db_path,
        serde_json::to_string_pretty(&json).expect("serialize db json"),
    )
    .expect("write updated db json");

    rec.module_hash
}

#[test]
fn stale_root_rebase_rejects_merged_effect_and_type_violations() {
    // 1. Effect violation arising from clean 3-way merge:
    //    - base: `helper` is pure, `caller` is pure with `?caller_hole`.
    //    - candidate (pool): fills `?caller_hole` with `helper(x)` (pure & proved on base).
    //    - latest (DB root): changes `helper` to declare `with [Logger]`.
    //    - Both candidate and latest are individually valid, but their merge violates effects.
    let dir_eff = unique_temp_dir("stale_root_effect");
    let skel_eff = dir_eff.join("skel.ax");
    let db_eff = dir_eff.join("astdb.json");
    let base_eff_source = r#"
        effect Logger {
            fn log(msg: String): ()
        }

        fn helper(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            x + 1
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            ?caller_hole
        }
    "#;
    fs::write(&skel_eff, base_eff_source).expect("write effect skeleton");
    let mut pool_eff = AgentTaskPool::open_persisted(&skel_eff, &db_eff).expect("open effect pool");

    let latest_eff_source = r#"
        effect Logger {
            fn log(msg: String): ()
        }

        fn helper(x: Int) -> Int with [Logger]
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            let _ = Logger.log("hi");
            x + 1
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            ?caller_hole
        }
    "#;
    let latest_eff_root = advance_db_root_to_module(&db_eff, latest_eff_source);

    let err_eff = pool_eff
        .submit_solution("caller_hole", "helper(x)")
        .expect_err("rebased merge introducing undeclared effect call must be rejected");
    assert!(
        matches!(err_eff, PoolError::EffectViolation(ref msg) if msg.contains("Logger")),
        "expected EffectViolation mentioning Logger, got: {err_eff:?}"
    );
    assert_eq!(
        pool_eff.hole_status("caller_hole"),
        Some(HoleStatus::Unresolved)
    );
    assert_eq!(pool_eff.current_root(), Some(latest_eff_root));
    let _ = fs::remove_dir_all(&dir_eff);

    // 2. Type error arising from clean 3-way merge:
    //    - base: `helper` returns `Int`, `caller` returns `Int` with `?caller_hole`.
    //    - candidate (pool): fills `?caller_hole` with `helper(x)` (well-typed & proved on base).
    //    - latest (DB root): changes `helper` to return `Bool`.
    //    - Both candidate and latest are individually valid, but their merge violates types.
    let dir_ty = unique_temp_dir("stale_root_type");
    let skel_ty = dir_ty.join("skel.ax");
    let db_ty = dir_ty.join("astdb.json");
    let base_ty_source = r#"
        fn helper(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            x + 1
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            ?caller_hole
        }
    "#;
    fs::write(&skel_ty, base_ty_source).expect("write type skeleton");
    let mut pool_ty = AgentTaskPool::open_persisted(&skel_ty, &db_ty).expect("open type pool");

    let latest_ty_source = r#"
        fn helper(x: Int) -> Bool
            requires { x >= 0, x < 1000 }
            ensures { result == true }
        {
            true
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result == x + 1 }
        {
            ?caller_hole
        }
    "#;
    let latest_ty_root = advance_db_root_to_module(&db_ty, latest_ty_source);

    let err_ty = pool_ty
        .submit_solution("caller_hole", "helper(x)")
        .expect_err("rebased merge introducing return type mismatch must be rejected");
    assert!(
        matches!(err_ty, PoolError::TypeError(ref msg) if msg.contains("caller")),
        "expected TypeError in caller, got: {err_ty:?}"
    );
    assert_eq!(
        pool_ty.hole_status("caller_hole"),
        Some(HoleStatus::Unresolved)
    );
    assert_eq!(pool_ty.current_root(), Some(latest_ty_root));
    let _ = fs::remove_dir_all(&dir_ty);
}

#[test]
fn batch_assembly_preserves_source_order_and_standalone_coverage() {
    for source in [
        "",
        "ghost fn helper(x: Int) -> Int { x }",
        "fn id(x: Int) -> Int ensures { result == x } { x }",
    ] {
        let pool = AgentTaskPool::from_source(source).unwrap();
        assert!(pool.module_verified());
        assert!(pool.assemble_verified_module().is_ok());
    }
    let pool=AgentTaskPool::from_source("ghost fn helper() -> Int { 0 } fn z() -> Int ensures { result == helper() } { 1 } fn a() -> Int ensures { result == 0 } { 1 }").unwrap();
    assert!(!pool.module_verified());
    let err = pool.assemble_verified_module().unwrap_err();
    assert!(
        matches!(err,PoolError::ModuleVerificationFailed{function_name,reason} if function_name=="z"&&reason.contains("z::ensures_0"))
    );
}
