use axiom_agent_pool::auto_heal::{
    solve_and_heal_with_strategy, AutoHealOutcome, HealFailureKind, HealingKind,
};
use axiom_agent_pool::AgentTaskPool;

const ABS_HOLE_SKELETON: &str = r#"
    fn safe_abs(x: Int) -> Int
        requires { x > -1000000, x < 1000000 }
        ensures { result >= 0 }
    {
        ?abs_impl
    }
"#;

#[test]
fn test_auto_heal_recovers_from_counterexample_in_single_step() {
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("skeleton should parse");

    // 模拟一个双步 Worker 策略：
    // 第 0 步故意返回有漏洞的实现 `x` (当 x < 0 时触发 SMT 反例)
    // 第 1 步在接收到反例提示后，返回正确的分支实现 `match x < 0 { true => -x, false => x }`
    let strategy = |_step: usize, counter_example: Option<&str>| -> String {
        if let Some(ce) = counter_example {
            assert!(ce.contains("x"));
            // 第二步：根据反例调整为具有分支防护的正确解
            "match x < 0 { true => -x, false => x }".to_string()
        } else {
            // 第一步：初次尝试（幼稚实现）
            "x".to_string()
        }
    };

    let outcome: AutoHealOutcome = solve_and_heal_with_strategy(&mut pool, "abs_impl", 3, strategy)
        .expect("auto-heal workflow should execute cleanly");

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert_eq!(outcome.history.len(), 2);
    assert!(outcome.history[0].counter_example.is_some());
    assert_eq!(
        outcome.history[0].failure_kind,
        Some(HealFailureKind::SmtCounterexample)
    );
    assert!(!outcome.history[0].failed_obligations.is_empty());
    assert!(outcome.history[1].counter_example.is_none());
    assert_eq!(outcome.history[1].failure_kind, None);
    assert_eq!(outcome.healing_kind, Some(HealingKind::SmtCounterexample));
    assert_eq!(
        outcome.final_solution.as_deref(),
        Some("match x < 0 { true => -x, false => x }")
    );

    // 验证 pool 状态已被签入并可以组装
    assert!(pool.is_complete());
    let verified_mod = pool
        .assemble_verified_module()
        .expect("verified module assembly");
    assert_eq!(verified_mod.functions.len(), 1);
}

#[test]
fn test_auto_heal_aborts_when_max_steps_exceeded() {
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("skeleton should parse");

    // 模拟持续产生反例的策略
    let stubborn_strategy = |_step: usize, _ce: Option<&str>| -> String { "x".to_string() };

    let outcome = solve_and_heal_with_strategy(&mut pool, "abs_impl", 2, stubborn_strategy)
        .expect("execution terminates with outcome");

    assert!(!outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert!(outcome.final_solution.is_none());
    assert!(!pool.is_complete());
}

#[test]
fn test_codex_cli_watchdog_timeout_kills_process_and_fails_closed() {
    use axiom_agent_pool::auto_heal::call_codex_cli_with_timeout;
    use std::path::Path;

    let fake_bin_path = env!("CARGO_BIN_EXE_fake_codex_hang");
    let hang_bin = Path::new(fake_bin_path);

    let start = std::time::Instant::now();
    let res = call_codex_cli_with_timeout("some prompt", hang_bin, 150);
    let elapsed = start.elapsed();

    assert!(
        res.is_err(),
        "Watchdog MUST kill hung process and return error!"
    );
    let err_msg = res.unwrap_err();
    assert!(
        err_msg.contains("timed out"),
        "Error message MUST strictly indicate timeout failure, but got: {err_msg}"
    );
    assert!(
        elapsed >= std::time::Duration::from_millis(100),
        "Watchdog MUST wait at least until the timeout deadline! Elapsed: {:?}",
        elapsed
    );
    assert!(
        elapsed < std::time::Duration::from_millis(3000),
        "Watchdog MUST terminate process promptly without hanging! Elapsed: {:?}",
        elapsed
    );
}

#[test]
fn auto_heal_distinguishes_syntax_repair_from_smt_counterexample_repair() {
    // 1. Syntax-only repair (parse error on step 0 -> proved on step 1)
    let mut syntax_pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let syntax_outcome =
        solve_and_heal_with_strategy(&mut syntax_pool, "abs_impl", 3, |step, fb| {
            if step == 0 {
                "if x < 0 then -x else x".to_string()
            } else {
                let msg = fb.expect("step 1 should receive syntax repair feedback");
                assert!(msg.contains("Syntax parse error"), "got feedback: {msg}");
                "if x < 0 { -x } else { x }".to_string()
            }
        })
        .expect("syntax heal should complete");
    assert!(syntax_outcome.success);
    assert_eq!(syntax_outcome.total_steps, 2);
    assert!(syntax_outcome.history[0].counter_example.is_none());
    assert_eq!(
        syntax_outcome.history[0].failure_kind,
        Some(HealFailureKind::ParseError)
    );
    assert_eq!(syntax_outcome.healing_kind, Some(HealingKind::SyntaxOrType));

    // 2. Genuine SMT counterexample repair (valid syntax/types buggy body -> proved)
    let mut smt_pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let smt_outcome = solve_and_heal_with_strategy(&mut smt_pool, "abs_impl", 3, |step, fb| {
        if step == 0 {
            "x".to_string()
        } else {
            assert!(fb.is_some(), "step 1 should receive SMT counterexample");
            "if x < 0 { -x } else { x }".to_string()
        }
    })
    .expect("smt heal should complete");
    assert!(smt_outcome.success);
    assert_eq!(smt_outcome.total_steps, 2);
    assert!(smt_outcome.history[0].counter_example.is_some());
    assert_eq!(
        smt_outcome.history[0].failure_kind,
        Some(HealFailureKind::SmtCounterexample)
    );
    assert!(!smt_outcome.history[0].failed_obligations.is_empty());
    assert_eq!(
        smt_outcome.healing_kind,
        Some(HealingKind::SmtCounterexample)
    );

    // 3. Mixed repair (step 0 parse error -> step 1 SMT counterexample -> step 2 proved)
    let mut mixed_pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).expect("parse skeleton");
    let mixed_outcome =
        solve_and_heal_with_strategy(&mut mixed_pool, "abs_impl", 3, |step, _| match step {
            0 => "if x < 0 then -x else x".to_string(),
            1 => "x".to_string(),
            _ => "if x < 0 { -x } else { x }".to_string(),
        })
        .expect("mixed heal should complete");
    assert!(mixed_outcome.success);
    assert_eq!(mixed_outcome.total_steps, 3);
    assert!(mixed_outcome.history[0].counter_example.is_none());
    assert_eq!(
        mixed_outcome.history[0].failure_kind,
        Some(HealFailureKind::ParseError)
    );
    assert!(mixed_outcome.history[1].counter_example.is_some());
    assert_eq!(
        mixed_outcome.history[1].failure_kind,
        Some(HealFailureKind::SmtCounterexample)
    );
    assert_eq!(mixed_outcome.healing_kind, Some(HealingKind::Mixed));

    // Verify JSON omits empty failure_kind on accepted steps and emits snake_case enum values
    let json = serde_json::to_value(&mixed_outcome).expect("serialize mixed outcome");
    assert_eq!(json["healing_kind"], "mixed");
    assert_eq!(json["history"][0]["failure_kind"], "parse_error");
    assert_eq!(json["history"][1]["failure_kind"], "smt_counterexample");
    assert!(json["history"][2].get("failure_kind").is_none());
}

#[test]
fn repeated_separator_failures_switch_only_the_next_allowed_prompt() {
    use axiom_agent_pool::auto_heal::solve_and_heal_with_strategy_options;
    for (limit, enabled, switched) in [(2, true, 0), (4, true, 1), (4, false, 0)] {
        let mut pool =
            AgentTaskPool::from_source("fn f(x: Int) -> Int ensures { result == x } { ?t06 }")
                .unwrap();
        let mut calls = 0;
        let out = solve_and_heal_with_strategy_options(
            &mut pool,
            "t06",
            limit,
            enabled,
            |i, feedback| {
                calls += 1;
                if i > 0 {
                    let msg = feedback.unwrap();
                    assert!(!msg.contains("sk-private"));
                    assert_eq!(msg.contains("Minimal example"), i == 2 && enabled, "{msg}");
                }
                match i {
                    0 => "match x { 0 => 1 _ => 2 } // sk-private".into(),
                    1 => "match x {\r\n 0=>1 /* trivia */  _=>2 }".into(),
                    2 => "match x { _ => f(1 2) }".into(),
                    _ => "x".into(),
                }
            },
        )
        .unwrap();
        assert_eq!(calls, limit);
        assert_eq!(out.success, limit == 4);
        let report = serde_json::to_value(out).unwrap();
        assert_eq!(report["repeated_errors"], 1);
        assert_eq!(report["strategy_switches"], switched);
    }
}
