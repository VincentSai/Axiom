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
fn legacy_success_reports_restore_the_stop_reason_and_call_count() {
    use axiom_agent_pool::auto_heal::StopReason;
    let outcome: AutoHealOutcome = serde_json::from_value(serde_json::json!({
        "hole_id": "h", "success": true, "final_solution": "x", "total_steps": 1,
        "history": [{"step": 0, "candidate_solution": "x", "status": "ACCEPTED", "proved": true}]
    }))
    .unwrap();
    assert_eq!(outcome.stop_reason, StopReason::Success);
    assert_eq!(outcome.model_calls, 1);
    assert_eq!(outcome.usage.total_tokens, None);
}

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
fn a_vacuous_specification_cannot_be_repaired_by_another_candidate() {
    let mut pool = AgentTaskPool::from_source(
        "fn f(x: Int) -> Int requires { x > 1, x < 0 } ensures { result == x } { ?h }",
    )
    .unwrap();
    let out = solve_and_heal_with_strategy(&mut pool, "h", 2, |_, _| "x".into()).unwrap();
    assert_eq!((out.model_calls, out.strict_submissions), (1, 1));
    assert_eq!(
        out.history[0].failure_kind,
        Some(HealFailureKind::VacuousContract)
    );
    assert!(!out.success && pool.commits().is_empty());
    assert_eq!(
        serde_json::to_value(out).unwrap()["stop_reason"],
        "vacuous_contract"
    );
}

#[test]
fn failed_heals_never_publish_drafts_even_in_a_permissive_pool() {
    use axiom_agent_pool::{HoleStatus, PoolVerificationPolicy};
    let mut pool = AgentTaskPool::from_source("fn f(x: Int) -> Int { ?h }")
        .unwrap()
        .with_policy(PoolVerificationPolicy::Permissive);
    let out = solve_and_heal_with_strategy(&mut pool, "h", 1, |_, _| "x".into()).unwrap();
    assert!(!out.success && out.final_solution.is_none());
    assert_eq!(pool.policy(), PoolVerificationPolicy::Permissive);
    assert_eq!(pool.hole_status("h"), Some(HoleStatus::Unresolved));
}

#[test]
fn incomplete_verification_is_never_remembered_as_a_candidate_failure() {
    let mut pool =
        AgentTaskPool::from_source("fn f(x: Float) -> Float ensures { result == x } { ?h }")
            .unwrap();
    let out = solve_and_heal_with_strategy(&mut pool, "h", 5, |_, _| "x".into()).unwrap();
    assert_eq!((out.model_calls, out.strict_submissions), (1, 1));
    assert!(out.history.is_empty() && out.final_solution.is_none() && pool.commits().is_empty());
    assert!(out
        .infrastructure_error
        .as_deref()
        .unwrap()
        .contains("skipped"));
    assert_eq!(
        serde_json::to_value(out).unwrap()["stop_reason"],
        "infrastructure_error"
    );
}

#[test]
fn margin_repair_tracks_the_current_rule_without_granting_effects() {
    let mut pool = AgentTaskPool::from_source(include_str!(
        "../../../examples/benchmark_hole_eval/tasks/t07_effect_sandbox.ax"
    ))
    .unwrap();
    let attempts = [
        ("true", "return type", HealFailureKind::TypeError),
        (
            "total_capital(p)",
            "specification-only",
            HealFailureKind::TypeError,
        ),
        (
            "RiskFeed.fetch_score(p.id)",
            "pure function",
            HealFailureKind::EffectViolation,
        ),
        (
            "execute_margin_flow(p, margin)",
            "effectful helper",
            HealFailureKind::EffectViolation,
        ),
        (
            "std.fs.read(p.id)",
            "external host",
            HealFailureKind::EffectViolation,
        ),
    ];
    let fix = "if margin > 0.0d && risk_score < 80 && (p.locked_margin + margin) * 2 <= p.available + p.locked_margin { Some(Portfolio { ...p, available: p.available - margin, locked_margin: p.locked_margin + margin }) } else { None }";
    let out =
        solve_and_heal_with_strategy(&mut pool, "t07_reserve_margin_impl", 6, |i, feedback| {
            if let Some(message) = feedback {
                assert!(message.contains(attempts[i - 1].1), "{message}");
                assert!(
                    message.contains("Option<Portfolio>") && message.contains("expression only"),
                    "{message}"
                );
                assert!(!message.contains("inline the ghost") && !message.contains(fix));
                assert!(
                    !message.contains("RiskFeed") && !message.contains("AuditLog"),
                    "{message}"
                );
            }
            attempts.get(i).map_or(fix, |attempt| attempt.0).into()
        })
        .unwrap();
    assert!(
        out.success && pool.assemble_verified_module().is_ok(),
        "{out:?}"
    );
    assert_eq!((out.model_calls, out.strict_submissions), (6, 6));
    for (record, (_, _, kind)) in out.history.iter().zip(attempts) {
        assert_eq!(record.failure_kind, Some(kind));
    }
}

#[test]
fn a_used_syntax_strategy_cannot_restart_at_the_same_site() {
    for (limit, expected) in [(3, "call_budget_exhausted"), (8, "stalled")] {
        let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
        let out = solve_and_heal_with_strategy(&mut pool, "abs_impl", limit, |_, _| {
            "match x { 0 => 0 _ => x }".into()
        })
        .unwrap();
        assert_eq!((out.model_calls, out.strict_submissions), (3, 0));
        assert_eq!((out.repeated_errors, out.strategy_switches), (2, 1));
        assert!(!out.success && out.final_solution.is_none());
        assert_eq!(serde_json::to_value(&out).unwrap()["stop_reason"], expected);
    }
}

#[test]
fn a_recurring_inner_match_site_gets_one_local_repair_before_reverification() {
    let mut pool = AgentTaskPool::from_source(
        "fn transition(active: Bool, event: Bool) -> Bool
         ensures { result == (active && event) } { ?transition }",
    )
    .unwrap();
    let first = "match active { true => match event { true => true _ => false }, _ => false }";
    let other = "match active { false => match event { true => true _ => false }, _ => false }";
    let out = solve_and_heal_with_strategy(&mut pool, "transition", 6, |i, feedback| {
        if let Some(message) = feedback {
            assert_eq!(message.contains("Minimal example"), i == 3, "{message}");
            if i == 3 {
                assert!(
                    message.contains("innermost") && message.contains("match event"),
                    "{message}"
                );
                assert!(message.contains("other branches"), "{message}");
            }
            if i == 4 {
                assert!(message.contains("transition::ensures_0"), "{message}");
            }
        }
        [first, other, first, "false", "active && event"][i].into()
    })
    .unwrap();
    assert_eq!((out.repeated_errors, out.strategy_switches), (1, 1));
    assert_eq!((out.model_calls, out.strict_submissions), (5, 2));
    assert_eq!(
        out.history[3].failure_kind,
        Some(HealFailureKind::SmtCounterexample)
    );
    assert!(out.success && pool.assemble_verified_module().is_ok());
}

#[test]
fn bounded_witness_memory_deduplicates_models_and_marks_omissions() {
    let mut pool = AgentTaskPool::from_source(
        "fn f(x: Int) -> Int requires { x == 9007199254740993 }
         ensures { result <= 0, result <= 1, result <= 2, result <= 3, result <= 4 } { ?h }",
    )
    .unwrap();
    let out = solve_and_heal_with_strategy(&mut pool, "h", 3, |i, feedback| {
        if let Some(message) = feedback {
            assert_eq!(
                message.matches("x = 9007199254740993 (Int)").count(),
                4,
                "{message}"
            );
            assert!(message.contains("1 omitted"), "{message}");
        }
        if i == 2 {
            assert!(
                feedback.unwrap().contains("f::ensures_0"),
                "current failure must return to memory"
            );
        }
        ["5", "1", "0"][i].into()
    })
    .unwrap();
    assert!(out.success && out.history[2].proved);
    assert_eq!(out.strict_submissions, 3);
}

#[test]
fn repeated_ast_reuses_the_rejection_but_consumes_the_call() {
    let mut pool = AgentTaskPool::from_source(ABS_HOLE_SKELETON).unwrap();
    let outcome = solve_and_heal_with_strategy(&mut pool, "abs_impl", 3, |step, _| {
        ["true", "false", " (( /* trivia */ true )) // duplicate"][step].into()
    })
    .unwrap();
    let report = serde_json::to_value(&outcome).unwrap();
    assert_eq!(report["model_calls"], 3);
    assert_eq!(report["strict_submissions"], 2);
    assert_eq!(report["duplicate_candidates"], 1);
    assert_eq!(report["history"][2]["duplicate_of"], 0);
    assert_eq!(outcome.history[2].reason, outcome.history[0].reason);
    assert!(!outcome.success && pool.commits().is_empty());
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
fn provider_failure_does_not_echo_process_output() {
    use axiom_agent_pool::auto_heal::call_codex_cli_with_timeout;
    // libtest rejects the Codex flags and writes a diagnostic to stderr.
    let exe = std::env::current_exe().unwrap();
    let message = call_codex_cli_with_timeout("", &exe, 5000).unwrap_err();
    assert!(message.starts_with("codex execution failed (status: "));
    assert!(message.ends_with(')'), "{message}");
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
        assert_eq!(calls, if enabled { limit } else { 2 });
        assert_eq!(out.success, enabled && limit == 4);
        let report = serde_json::to_value(out).unwrap();
        if !enabled {
            assert_eq!(report["stop_reason"], "stalled");
        }
        assert_eq!(report["repeated_errors"], 1);
        assert_eq!(report["strategy_switches"], switched);
    }
}
