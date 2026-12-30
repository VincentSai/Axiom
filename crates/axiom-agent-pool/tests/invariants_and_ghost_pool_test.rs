use axiom_agent_pool::auto_heal::{
    build_hole_prompt, build_hole_prompt_with_obligations, solve_and_heal_with_strategy,
};
use axiom_agent_pool::{AgentTaskPool, CasEvent, SubmitStatus, VerifiedWorkspace};
use axiom_smt::{ObligationKind, ObligationOutcome};

const ACCOUNT_SKELETON: &str = r#"
    type Account = {
        id: Int,
        balance: Int,
    } invariant {
        balance >= 0,
    }

    ghost fn non_negative_balance(a: Account) -> Bool {
        a.balance >= 0
    }

    fn withdraw(acc: Account, amount: Int) -> Account
        requires { amount >= 0 }
        ensures { non_negative_balance(result) }
    {
        ?withdraw_impl
    }
"#;

#[test]
fn record_invariant_violation_reports_failed_obligation_and_valid_solution_commits() {
    let mut ws = VerifiedWorkspace::from_source(ACCOUNT_SKELETON).expect("skeleton should parse");

    let bad = ws
        .submit_solution(
            "withdraw_impl",
            "Account { id: acc.id, balance: acc.balance - amount }",
        )
        .expect("bad submission should produce outcome");
    assert_eq!(bad.status, SubmitStatus::Rejected);
    assert!(!bad.proved);
    assert!(
        bad.failed_obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())),
        "expected TypeInvariant(\"Account\") in failed_obligations, got: {:?}",
        bad.failed_obligations
    );
    assert!(
        bad.failed_obligations.iter().all(|ob| matches!(
            ob.outcome,
            ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
        )),
        "failed_obligations should only contain Failed or Unknown outcomes"
    );

    let bad_json: serde_json::Value = serde_json::to_value(&bad).expect("serialize dto");
    assert!(bad_json.get("failed_obligations").is_some());

    let good = ws
        .submit_solution(
            "withdraw_impl",
            "Account { id: acc.id, balance: match acc.balance >= amount { true => acc.balance - amount, false => 0 } }",
        )
        .expect("valid submission should succeed");
    assert_eq!(good.status, SubmitStatus::Accepted);
    assert!(good.proved);
    assert!(good.failed_obligations.is_empty());

    let good_json: serde_json::Value = serde_json::to_value(&good).expect("serialize dto");
    assert!(
        good_json.get("failed_obligations").is_none(),
        "empty failed_obligations must be omitted from JSON"
    );

    assert!(ws.is_fully_verified());
    let assembled = ws
        .assemble_verified_module()
        .expect("assembly should succeed");
    assert!(assembled.functions.iter().any(|f| f.name == "withdraw"));
}

#[test]
fn return_type_record_invariant_without_explicit_contracts_is_verified() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Int,
        } invariant {
            balance >= 0,
        }

        fn make_account(id: Int, raw_balance: Int) -> Account {
            ?make_account_impl
        }
    "#;

    let mut ws = VerifiedWorkspace::from_source(source).expect("source should parse");
    let bad = ws
        .submit_solution(
            "make_account_impl",
            "Account { id: id, balance: raw_balance }",
        )
        .expect("submission should return outcome");
    assert_eq!(bad.status, SubmitStatus::Rejected);
    assert!(!bad.proved);
    assert!(
        bad.failed_obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())),
        "expected TypeInvariant(\"Account\") in failed_obligations, got: {:?}",
        bad.failed_obligations
    );

    let good = ws
        .submit_solution(
            "make_account_impl",
            "Account { id: id, balance: match raw_balance >= 0 { true => raw_balance, false => 0 } }",
        )
        .expect("valid submission should return outcome");
    assert_eq!(good.status, SubmitStatus::Accepted);
    assert!(good.proved);
    assert!(ws.is_fully_verified());
    ws.assemble_verified_module()
        .expect("verified module with return invariant should assemble");
}

#[test]
fn prompt_builders_render_invariants_ghost_helpers_and_failed_obligations() {
    let mut pool = AgentTaskPool::from_source(ACCOUNT_SKELETON).expect("skeleton should parse");
    let task = pool
        .task_for_hole("withdraw_impl")
        .expect("hole task should exist")
        .clone();

    let bad_outcome = pool
        .submit_solution_with_outcome(
            "withdraw_impl",
            "Account { id: acc.id, balance: acc.balance - amount }",
            "test-agent",
        )
        .expect("submission should return outcome");
    let dto = bad_outcome.to_dto("withdraw_impl");
    assert!(!dto.failed_obligations.is_empty());

    let basic_prompt = build_hole_prompt(&task, None, None);
    assert!(basic_prompt.contains("Type Invariants:"));
    assert!(basic_prompt.contains("Account"));
    assert!(basic_prompt.contains("balance >= 0"));
    assert!(basic_prompt.contains("Ghost Helpers"));
    assert!(basic_prompt.contains("ghost fn non_negative_balance(a: Account) -> Bool"));

    let enriched_prompt = build_hole_prompt_with_obligations(
        &task,
        Some("Account { id: acc.id, balance: acc.balance - amount }"),
        dto.counter_example.as_deref(),
        &dto.failed_obligations,
    );
    assert!(enriched_prompt.contains("Type Invariants:"));
    assert!(enriched_prompt.contains("Ghost Helpers"));
    assert!(enriched_prompt.contains("Failed Proof Obligations:"));
    assert!(enriched_prompt.contains("TypeInvariant(\"Account\")"));
    assert!(enriched_prompt.contains("Counter-Example:"));
}

#[test]
fn auto_heal_records_failed_obligations_per_step() {
    let mut pool = AgentTaskPool::from_source(ACCOUNT_SKELETON).expect("skeleton should parse");
    let outcome = solve_and_heal_with_strategy(&mut pool, "withdraw_impl", 2, |step, _| {
        if step == 0 {
            "Account { id: acc.id, balance: acc.balance - amount }".to_string()
        } else {
            "Account { id: acc.id, balance: match acc.balance >= amount { true => acc.balance - amount, false => 0 } }".to_string()
        }
    })
    .expect("auto-heal should complete");

    assert!(outcome.success);
    assert_eq!(outcome.total_steps, 2);
    assert!(
        outcome.history[0]
            .failed_obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())),
        "step 0 must record failed TypeInvariant obligation, got: {:?}",
        outcome.history[0].failed_obligations
    );
    assert!(outcome.history[1].failed_obligations.is_empty());

    let step1_json: serde_json::Value =
        serde_json::to_value(&outcome.history[1]).expect("serialize step 1");
    assert!(
        step1_json.get("failed_obligations").is_none(),
        "empty failed_obligations on HealStepRecord must be omitted from JSON"
    );
}

#[test]
fn assemble_verified_module_allows_uncontracted_ghost_helper() {
    let source = r#"
        ghost fn helper_sum(a: Int, b: Int) -> Int {
            a + b
        }

        ghost fn helper_with_requires_only(a: Int) -> Int
            requires { a >= 0 }
        {
            a + 1
        }

        fn add_non_neg(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a <= 1000000, b <= 1000000 }
            ensures { result == helper_sum(a, b) }
        {
            ?add_impl
        }
    "#;

    let mut ws = VerifiedWorkspace::from_source(source).expect("source should parse");
    let res = ws
        .submit_solution("add_impl", "a + b")
        .expect("submission should succeed");
    assert_eq!(res.status, SubmitStatus::Accepted);
    assert!(res.proved);

    assert!(
        ws.is_fully_verified(),
        "uncontracted ghost helpers must not mark module unverified"
    );
    let assembled = ws
        .assemble_verified_module()
        .expect("uncontracted ghost helpers must not block assemble_verified_module");
    assert_eq!(assembled.functions.len(), 3);
}

#[test]
fn cascade_failure_propagates_failed_obligations_on_submit_outcome_dto() {
    let source = r#"
        fn helper(x: Int) -> Int
            requires { x > 100, x < 1000 }
            ensures { result >= 0 }
        {
            ?helper_hole
        }

        fn caller(x: Int) -> Int
            requires { x > 100, x < 1000 }
            ensures { result > 10 }
        {
            helper(x)
        }
    "#;

    let mut ws = VerifiedWorkspace::from_source(source).expect("source should parse");

    let bad = ws
        .submit_source("helper_hole", "0")
        .expect("bad submission should return SubmitOutcomeDto");
    assert_eq!(bad.status, SubmitStatus::Rejected);
    assert!(!bad.proved);
    assert!(
        bad.cas_events.iter().any(|ev| matches!(
            ev,
            CasEvent::CascadeVerificationFailed { failed_functions, .. }
                if failed_functions.iter().any(|f| f == "caller")
        )),
        "expected CascadeVerificationFailed for caller, got: {:?}",
        bad.cas_events
    );
    assert!(
        !bad.failed_obligations.is_empty(),
        "cascade failure must propagate failed_obligations on SubmitOutcomeDto"
    );
    assert!(
        bad.failed_obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::EnsuresClause(0)),
        "expected EnsuresClause(0) in cascade failed_obligations, got: {:?}",
        bad.failed_obligations
    );
    assert!(
        bad.failed_obligations.iter().all(|ob| matches!(
            ob.outcome,
            ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
        )),
        "cascade failed_obligations should only contain Failed or Unknown outcomes"
    );

    let bad_json: serde_json::Value = serde_json::to_value(&bad).expect("serialize bad dto");
    assert!(
        bad_json.get("failed_obligations").is_some(),
        "non-empty failed_obligations must be serialized in JSON"
    );

    let good = ws
        .submit_source("helper_hole", "x")
        .expect("valid submission should succeed");
    assert_eq!(good.status, SubmitStatus::Accepted);
    assert!(good.proved);
    assert!(good.failed_obligations.is_empty());

    let good_json: serde_json::Value = serde_json::to_value(&good).expect("serialize good dto");
    assert!(
        good_json.get("failed_obligations").is_none(),
        "empty failed_obligations must be omitted from JSON"
    );
}

#[test]
fn exact_model_feedback_keeps_obligations_separate_for_direct_and_cascade_failures() {
    for cascade in [false, true] {
        let args = "x: Int, money: Decimal";
        let pre = "requires { x == 9007199254740993, money == -1.234567d }";
        let post = "ensures { result == 0, result != 1 }";
        let source = if cascade {
            format!("fn base() -> Int ensures {{ result >= 0 }} {{ ?body }} fn caller({args}) -> Int {pre} {post} {{ base() }}")
        } else {
            format!("fn bad({args}) -> Int {pre} {post} {{ ?body }}")
        };
        let mut pool = AgentTaskPool::from_source(&source).unwrap();
        let dto = pool
            .submit_solution_with_outcome("body", "1", "agent")
            .unwrap()
            .to_dto("body");
        let mut json = serde_json::to_value(&dto).unwrap();
        assert_eq!(
            json["counter_example_exact"]["x"]["value"], "9007199254740993",
            "{json}"
        );
        let prompt = build_hole_prompt_with_obligations(
            pool.task_for_hole("body").unwrap(),
            Some("1"),
            dto.counter_example.as_deref(),
            &dto.failed_obligations,
        );
        assert_eq!(dto.failed_obligations.len(), 2, "{prompt}");
        for ob in &dto.failed_obligations {
            let part = prompt
                .split_once(&ob.id)
                .unwrap()
                .1
                .split("  - [")
                .next()
                .unwrap();
            assert!(
                part.contains("x = 9007199254740993 (Int)")
                    && part.contains("money = -1234567 (DecimalMicros)"),
                "{prompt}"
            );
        }
        json.as_object_mut()
            .unwrap()
            .remove("counter_example_exact");
        for ob in json["failed_obligations"].as_array_mut().unwrap() {
            ob["outcome"]["Failed"]
                .as_object_mut()
                .unwrap()
                .remove("counter_example_exact");
        }
        let old: axiom_agent_pool::SubmitOutcomeDto = serde_json::from_value(json).unwrap();
        let old_prompt = build_hole_prompt_with_obligations(
            pool.task_for_hole("body").unwrap(),
            Some("1"),
            None,
            &old.failed_obligations,
        );
        assert!(old_prompt.contains("approximate"));
    }
}
