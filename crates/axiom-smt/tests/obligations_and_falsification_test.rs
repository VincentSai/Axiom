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
        div_obs
            .iter()
            .any(|o| o.kind == ObligationKind::DivByZero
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
