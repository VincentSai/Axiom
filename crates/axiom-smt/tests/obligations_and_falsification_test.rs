use axiom_parser::parse_module;
use axiom_smt::{
    check_contract_strength, find_z3_executable, verify_function_with_obligations,
    FalsificationStatus, ObligationKind, ObligationOutcome, ObligationReport, SmtResult,
};

#[test]
fn passing_function_reports_all_obligations() {
    let source = r#"
        fn add_pos(a: Int, b: Int) -> Int
            requires { a > 0, b > 0, a < 1000, b < 1000 }
            ensures { result > 0, result == a + b }
        {
            a + b
        }
    "#;
    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];
    let (result, obligations) = verify_function_with_obligations(func, &module);

    assert!(!obligations.is_empty(), "obligations should not be empty");
    assert!(
        obligations
            .iter()
            .any(|o| o.kind == ObligationKind::EnsuresClause(0)),
        "expected ensures_0 obligation"
    );
    assert!(
        obligations
            .iter()
            .any(|o| o.kind == ObligationKind::EnsuresClause(1)),
        "expected ensures_1 obligation"
    );

    if find_z3_executable().is_some() {
        match result {
            SmtResult::Proved {
                obligations_checked,
                ..
            } => {
                assert!(obligations_checked >= 2);
            }
            other => panic!("expected Proved with Z3, got {other:?}"),
        }
        assert!(
            obligations
                .iter()
                .all(|o| o.outcome == ObligationOutcome::Proved),
            "all obligations should be Proved on fast-path: {obligations:?}"
        );
    } else {
        assert!(matches!(result, SmtResult::Sampled { .. }));
        assert!(
            obligations
                .iter()
                .all(|o| matches!(o.outcome, ObligationOutcome::Skipped(_))),
            "internal solver must not claim Proved: {obligations:?}"
        );
    }
}

#[test]
fn failing_multi_obligation_identifies_which_clause_failed() {
    let source = r#"
        fn buggy_add(a: Int, b: Int) -> Int
            requires { a > 0, b > 0, a < 1000, b < 1000 }
            ensures { result > 0, result == a + b + 1 }
        {
            a + b
        }
    "#;
    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];
    let (result, obligations) = verify_function_with_obligations(func, &module);

    assert!(
        matches!(result, SmtResult::CounterExample(_)),
        "expected CounterExample, got {result:?}"
    );

    let ens0 = obligations
        .iter()
        .find(|o| o.kind == ObligationKind::EnsuresClause(0))
        .expect("ensures_0 should be reported");
    let ens1 = obligations
        .iter()
        .find(|o| o.kind == ObligationKind::EnsuresClause(1))
        .expect("ensures_1 should be reported");

    assert!(
        matches!(ens1.outcome, ObligationOutcome::Failed { .. }),
        "ensures_1 should fail: {ens1:?}"
    );
    if find_z3_executable().is_some() {
        assert_eq!(
            ens0.outcome,
            ObligationOutcome::Proved,
            "ensures_0 should still be Proved under Z3: {ens0:?}"
        );
    } else {
        assert!(
            matches!(ens0.outcome, ObligationOutcome::Skipped(_)),
            "ensures_0 should be Skipped (not Failed) under internal solver: {ens0:?}"
        );
    }
}

#[test]
fn div_by_zero_and_vacuous_obligations_are_classified_with_z3() {
    if find_z3_executable().is_none() {
        return;
    }

    let div_src = r#"
        fn unsafe_div(a: Int, b: Int) -> Int
            requires { a >= 0, a < 100, b >= 0, b < 100 }
            ensures { result >= 0 }
        {
            a / b
        }
    "#;
    let div_mod = parse_module(div_src).expect("source should parse");
    let (div_res, div_obs) = verify_function_with_obligations(&div_mod.functions[0], &div_mod);
    assert!(matches!(div_res, SmtResult::CounterExample(_)));
    assert!(
        div_obs.iter().any(|o| o.kind == ObligationKind::DivByZero
            && matches!(o.outcome, ObligationOutcome::Failed { .. })),
        "expected failed DivByZero obligation, got: {div_obs:?}"
    );

    let vac_src = r#"
        fn vacuous(x: Int) -> Int
            requires { x > 10, x < 5 }
            ensures { result > 0 }
        {
            x
        }
    "#;
    let vac_mod = parse_module(vac_src).expect("source should parse");
    let (vac_res, vac_obs) = verify_function_with_obligations(&vac_mod.functions[0], &vac_mod);
    assert!(matches!(vac_res, SmtResult::VacuousContract { .. }));
    assert!(
        vac_obs.iter().any(|o| {
            o.kind == ObligationKind::PreconditionSatisfiability
                && matches!(o.outcome, ObligationOutcome::Failed { .. })
        }),
        "expected failed PreconditionSatisfiability obligation, got: {vac_obs:?}"
    );
}

#[test]
fn type_invariant_variant_serializes_cleanly() {
    let report = ObligationReport {
        id: "f::inv_Balance".into(),
        kind: ObligationKind::TypeInvariant("Balance".into()),
        description: "record Balance invariant holds".into(),
        outcome: ObligationOutcome::Proved,
    };
    let json = serde_json::to_string(&report).expect("serialize");
    let back: ObligationReport = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, report);
}

#[test]
fn falsification_detects_weak_contract() {
    let source = r#"
        fn add(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result >= 0 }
        {
            a + b
        }
    "#;
    let module = parse_module(source).expect("source should parse");
    let report = check_contract_strength(&module.functions[0], &module);

    assert_eq!(
        report.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract, got {report:?}"
    );
    assert!(report.mutants_tested > 0);
    assert!(!report.surviving_mutants.is_empty());
    let expected_level = if find_z3_executable().is_some() {
        "Proved"
    } else {
        "Sampled"
    };
    assert!(
        report
            .surviving_mutants
            .iter()
            .all(|m| m.proof_level == expected_level),
        "unexpected proof levels: {:?}",
        report.surviving_mutants
    );
}

#[test]
fn falsification_passes_strong_contract() {
    let source = r#"
        fn add_exact(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result == a + b }
        {
            a + b
        }
    "#;
    let module = parse_module(source).expect("source should parse");
    let report = check_contract_strength(&module.functions[0], &module);

    assert_eq!(
        report.status,
        FalsificationStatus::Strong,
        "expected Strong, got {report:?}"
    );
    assert!(report.mutants_tested > 0);
    assert_eq!(report.mutants_killed, report.mutants_tested);
    assert!(report.surviving_mutants.is_empty());
}

#[test]
fn falsification_handles_decimal_and_skip_cases() {
    let weak_dec = r#"
        fn add_fee(amount: Decimal) -> Decimal
            requires { amount >= 0.0d, amount < 1000.0d }
            ensures { result >= 0.0d }
        {
            amount + 5.0d
        }
    "#;
    let weak_dec_mod = parse_module(weak_dec).expect("source should parse");
    let weak_dec_rep = check_contract_strength(&weak_dec_mod.functions[0], &weak_dec_mod);
    assert_eq!(weak_dec_rep.status, FalsificationStatus::WeakContract);

    let no_contract = r#"
        fn plain(x: Int) -> Int {
            x + 1
        }
    "#;
    let no_contract_mod = parse_module(no_contract).expect("source should parse");
    assert_eq!(
        check_contract_strength(&no_contract_mod.functions[0], &no_contract_mod).status,
        FalsificationStatus::Skipped
    );

    let float_fn = r#"
        fn fadd(x: Float) -> Float
            ensures { result == x + 1.0 }
        {
            x + 1.0
        }
    "#;
    let float_mod = parse_module(float_fn).expect("source should parse");
    assert_eq!(
        check_contract_strength(&float_mod.functions[0], &float_mod).status,
        FalsificationStatus::Skipped
    );

    let hole_fn = r#"
        fn with_hole(x: Int) -> Int
            ensures { result >= 0 }
        {
            ?todo
        }
    "#;
    let hole_mod = parse_module(hole_fn).expect("source should parse");
    assert_eq!(
        check_contract_strength(&hole_mod.functions[0], &hole_mod).status,
        FalsificationStatus::Skipped
    );
}

#[test]
fn falsification_classifies_record_init_contracts() {
    let weak_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn open_account(id: Int, amount: Decimal) -> Account
            requires { id > 0, id < 1000, amount >= 0.0d, amount < 1000.0d }
            ensures { result.balance >= 0.0d }
        {
            Account { id: id, balance: amount }
        }
    "#;
    let weak_mod = parse_module(weak_src).expect("weak record init should parse");
    let weak_rep = check_contract_strength(&weak_mod.functions[0], &weak_mod);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract for weak RecordInit contract, got {weak_rep:?}"
    );
    assert!(weak_rep.mutants_tested > 0);
    assert!(!weak_rep.surviving_mutants.is_empty());

    let strong_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn open_account(id: Int, amount: Decimal) -> Account
            requires { id > 0, id < 1000, amount >= 0.0d, amount < 1000.0d }
            ensures { result.id == id, result.balance == amount }
        {
            Account { id: id, balance: amount }
        }
    "#;
    let strong_mod = parse_module(strong_src).expect("strong record init should parse");
    let strong_rep = check_contract_strength(&strong_mod.functions[0], &strong_mod);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected Strong for exact RecordInit contract, got {strong_rep:?}"
    );
    assert!(strong_rep.mutants_tested > 0);
    assert_eq!(strong_rep.mutants_killed, strong_rep.mutants_tested);
}

#[test]
fn falsification_classifies_record_update_contracts() {
    let weak_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn deposit(acc: Account, amount: Decimal) -> Account
            requires { acc.balance < 1000.0d, amount > 0.0d, amount < 100.0d }
            ensures { result.balance >= acc.balance }
        {
            { ...acc, balance: acc.balance + amount }
        }
    "#;
    let weak_mod = parse_module(weak_src).expect("weak record update should parse");
    let weak_rep = check_contract_strength(&weak_mod.functions[0], &weak_mod);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract for weak RecordUpdate contract, got {weak_rep:?}"
    );
    assert!(
        weak_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation.contains("drop record update")),
        "expected drop record update mutant to survive: {:?}",
        weak_rep.surviving_mutants
    );

    let strong_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn deposit(acc: Account, amount: Decimal) -> Account
            requires { acc.balance < 1000.0d, amount > 0.0d, amount < 100.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amount }
        {
            { ...acc, balance: acc.balance + amount }
        }
    "#;
    let strong_mod = parse_module(strong_src).expect("strong record update should parse");
    let strong_rep = check_contract_strength(&strong_mod.functions[0], &strong_mod);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected Strong for exact RecordUpdate contract, got {strong_rep:?}"
    );
    assert!(strong_rep.mutants_tested > 0);
    assert_eq!(strong_rep.mutants_killed, strong_rep.mutants_tested);
}

#[test]
fn falsification_classifies_helper_call_contracts() {
    let weak_src = r#"
        fn add_one(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result == x + 1 }
        {
            x + 1
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result >= 0 }
        {
            add_one(x)
        }
    "#;
    let weak_mod = parse_module(weak_src).expect("weak helper caller should parse");
    let weak_rep = check_contract_strength(&weak_mod.functions[1], &weak_mod);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract for weak helper-calling contract, got {weak_rep:?}"
    );
    assert!(
        weak_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation.contains("call arg 0")),
        "expected call arg mutation to survive: {:?}",
        weak_rep.surviving_mutants
    );

    let strong_src = r#"
        fn add_one(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result == x + 1 }
        {
            x + 1
        }

        fn caller(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result == x + 1 }
        {
            add_one(x)
        }
    "#;
    let strong_mod = parse_module(strong_src).expect("strong helper caller should parse");
    let strong_rep = check_contract_strength(&strong_mod.functions[1], &strong_mod);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected Strong for exact helper-calling contract, got {strong_rep:?}"
    );
    assert!(strong_rep.mutants_tested > 0);
    assert_eq!(strong_rep.mutants_killed, strong_rep.mutants_tested);
}

#[test]
fn falsification_classifies_if_else_branch_swap_contracts() {
    let weak_src = r#"
        fn pick_nonneg(flag: Bool, a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 100, b < 100 }
            ensures { result >= 0 }
        {
            if flag { a } else { b }
        }
    "#;
    let weak_mod = parse_module(weak_src).expect("weak if/else should parse");
    let weak_rep = check_contract_strength(&weak_mod.functions[0], &weak_mod);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract for weak if/else contract, got {weak_rep:?}"
    );
    assert!(
        weak_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "swap if/else branches"),
        "expected swap if/else branches mutant to survive: {:?}",
        weak_rep.surviving_mutants
    );

    let reversed_arms_src = r#"
        fn pick_nonneg_rev(flag: Bool, a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 100, b < 100 }
            ensures { result >= 0 }
        {
            match flag {
                false => b,
                true => a,
            }
        }
    "#;
    let rev_mod = parse_module(reversed_arms_src).expect("reversed bool match should parse");
    let rev_rep = check_contract_strength(&rev_mod.functions[0], &rev_mod);
    assert_eq!(rev_rep.status, FalsificationStatus::WeakContract);
    assert!(
        rev_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "swap if/else branches"),
        "expected swap if/else branches mutant to survive on reversed arm order: {:?}",
        rev_rep.surviving_mutants
    );

    let identical_arms_src = r#"
        fn pick_same(flag: Bool, a: Int) -> Int
            requires { a >= 0, a < 100 }
            ensures { result >= 0 }
        {
            if flag { a } else { a }
        }
    "#;
    let same_mod = parse_module(identical_arms_src).expect("identical if/else should parse");
    let same_rep = check_contract_strength(&same_mod.functions[0], &same_mod);
    assert!(
        !same_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "swap if/else branches"),
        "identical branch bodies should not emit swap if/else branches: {:?}",
        same_rep.surviving_mutants
    );

    let strong_src = r#"
        fn pick_exact(flag: Bool, a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 100, b < 100 }
            ensures { flag => result == a, !flag => result == b }
        {
            if flag { a } else { b }
        }
    "#;
    let strong_mod = parse_module(strong_src).expect("strong if/else should parse");
    let strong_rep = check_contract_strength(&strong_mod.functions[0], &strong_mod);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected Strong for exact if/else contract, got {strong_rep:?}"
    );
    assert!(strong_rep.mutants_tested > 0);
    assert_eq!(strong_rep.mutants_killed, strong_rep.mutants_tested);

    // Ensure swap if/else branches is prioritized ahead of low-signal literal tweaks
    // so MAX_MUTANTS cannot starve it.
    let priority_src = r#"
        fn literal_heavy(a: Int, flag: Bool, x: Int, y: Int) -> Int
            requires { a >= 0, a < 100, x >= 1, x <= 2, y >= 1, y <= 2 }
            ensures { result >= a + 61, result <= a + 62 }
        {
            (a + 10 + 20 + 30) + if flag { x } else { y }
        }
    "#;
    let prio_mod = parse_module(priority_src).expect("priority if/else should parse");
    let prio_rep = check_contract_strength(&prio_mod.functions[0], &prio_mod);
    assert_eq!(
        prio_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract when swap if/else branches is prioritized, got {prio_rep:?}"
    );
    assert!(
        prio_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "swap if/else branches"),
        "expected swap if/else branches mutant to not be starved: {:?}",
        prio_rep.surviving_mutants
    );
}

#[test]
fn falsification_classifies_logical_not_drop_contracts() {
    let weak_src = r#"
        fn flip(flag: Bool) -> Bool
            ensures { result == true || result == false }
        {
            !flag
        }
    "#;
    let weak_mod = parse_module(weak_src).expect("weak !flag should parse");
    let weak_rep = check_contract_strength(&weak_mod.functions[0], &weak_mod);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract for weak !flag contract, got {weak_rep:?}"
    );
    assert!(
        weak_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "drop logical negation (!)"),
        "expected drop logical negation (!) mutant to survive: {:?}",
        weak_rep.surviving_mutants
    );

    let nested_weak_src = r#"
        fn allow_if_not_blocked(ok: Bool, blocked: Bool) -> Bool
            ensures { result == true || result == false }
        {
            ok && !blocked
        }
    "#;
    let nested_mod = parse_module(nested_weak_src).expect("nested ! should parse");
    let nested_rep = check_contract_strength(&nested_mod.functions[0], &nested_mod);
    assert_eq!(nested_rep.status, FalsificationStatus::WeakContract);
    assert!(
        nested_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "drop logical negation (!)"),
        "expected nested drop logical negation (!) mutant to survive: {:?}",
        nested_rep.surviving_mutants
    );

    let strong_src = r#"
        fn flip_exact(flag: Bool) -> Bool
            ensures { result == !flag }
        {
            !flag
        }
    "#;
    let strong_mod = parse_module(strong_src).expect("strong !flag should parse");
    let strong_rep = check_contract_strength(&strong_mod.functions[0], &strong_mod);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected Strong for exact !flag contract, got {strong_rep:?}"
    );
    assert!(strong_rep.mutants_tested > 0);
    assert_eq!(strong_rep.mutants_killed, strong_rep.mutants_tested);
}
