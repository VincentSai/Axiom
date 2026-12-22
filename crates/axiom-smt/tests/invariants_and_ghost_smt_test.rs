use axiom_parser::parse_module;
use axiom_smt::{
    find_z3_executable, generate_structured_smtlib2_with_module, verify_function_with_obligations,
    ObligationKind, ObligationOutcome, SmtResult,
};

#[test]
fn record_invariant_bare_and_self_generate_smtlib2_obligations() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0,
        }

        type SafeAccount = {
            id: Int,
            balance: Decimal,
        } invariant {
            self.balance >= 0.0,
        }

        fn clone_account(a: Account) -> Account {
            Account { id: a.id, balance: a.balance }
        }

        fn clone_safe_account(s: SafeAccount) -> SafeAccount {
            SafeAccount { id: s.id, balance: s.balance }
        }
    "#;

    let module = parse_module(source).expect("source should parse");

    let q_bare = generate_structured_smtlib2_with_module(&module.functions[0], Some(&module))
        .expect("bare invariant function should generate SMT-LIB2");
    assert!(
        q_bare.preamble.contains("(assert (>= a_balance 0))"),
        "expected injected parameter invariant in preamble, got:\n{}",
        q_bare.preamble
    );
    assert!(
        q_bare.obligations.iter().any(|ob| {
            ob.kind == ObligationKind::TypeInvariant("Account".into())
                && ob.smt_expr == "(>= result_balance 0)"
        }),
        "expected TypeInvariant(Account) obligation, got: {:?}",
        q_bare.obligations
    );

    let q_self = generate_structured_smtlib2_with_module(&module.functions[1], Some(&module))
        .expect("self invariant function should generate SMT-LIB2");
    assert!(
        q_self.preamble.contains("(assert (>= s_balance 0))"),
        "expected injected self-parameter invariant in preamble, got:\n{}",
        q_self.preamble
    );
    assert!(
        q_self.obligations.iter().any(|ob| {
            ob.kind == ObligationKind::TypeInvariant("SafeAccount".into())
                && ob.smt_expr == "(>= result_balance 0)"
        }),
        "expected TypeInvariant(SafeAccount) obligation, got: {:?}",
        q_self.obligations
    );
}

#[test]
fn invalid_record_return_fails_type_invariant_obligation() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn create_overdrawn(id: Int) -> Account
            ensures { result.id == id }
        {
            Account { id: id, balance: -10.0d }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let (result, obligations) = verify_function_with_obligations(&module.functions[0], &module);

    assert!(
        matches!(result, SmtResult::CounterExample(_)),
        "expected CounterExample for negative balance, got: {result:?}"
    );

    let inv_ob = obligations
        .iter()
        .find(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into()))
        .expect("expected TypeInvariant(Account) obligation");
    assert!(
        matches!(inv_ob.outcome, ObligationOutcome::Failed { .. }),
        "expected TypeInvariant(Account) to fail, got: {inv_ob:?}"
    );

    let ens_ob = obligations
        .iter()
        .find(|ob| ob.kind == ObligationKind::EnsuresClause(0))
        .expect("expected ensures_0 obligation");
    assert!(
        !matches!(ens_ob.outcome, ObligationOutcome::Failed { .. }),
        "unrelated ensures_0 should not fail: {ens_ob:?}"
    );
}

#[test]
fn valid_record_return_proves_type_invariant_from_param_assumption() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn deposit(a: Account, amount: Decimal) -> Account
            requires { amount >= 0.0d, amount < 1000.0d, a.balance < 1000.0d }
        {
            Account { id: a.id, balance: a.balance + amount }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let (result, obligations) = verify_function_with_obligations(&module.functions[0], &module);

    assert!(
        obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())),
        "expected TypeInvariant(Account) obligation, got: {obligations:?}"
    );

    if find_z3_executable().is_some() {
        assert!(
            matches!(result, SmtResult::Proved { .. }),
            "expected Proved under Z3 using injected param invariant, got: {result:?}"
        );
        assert!(
            obligations
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "all obligations should be Proved under Z3: {obligations:?}"
        );
    } else {
        assert!(
            matches!(result, SmtResult::Sampled { .. }),
            "expected Sampled without Z3, got: {result:?}"
        );
        assert!(
            obligations
                .iter()
                .all(|ob| matches!(ob.outcome, ObligationOutcome::Skipped(_))),
            "internal solver must not claim Proved: {obligations:?}"
        );
    }
}

#[test]
fn ghost_fn_in_ensures_inlines_and_verifies() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        ghost fn total_balance(a: Account, b: Account) -> Decimal {
            a.balance + b.balance
        }

        ghost fn doubled_balance(a: Account) -> Decimal {
            total_balance(a, a)
        }

        fn combined_deposit(a: Account, b: Account, amt: Decimal) -> Decimal
            requires { amt >= 0.0d, amt < 1000.0d, a.balance < 1000.0d, b.balance < 1000.0d }
            ensures { result == total_balance(a, b) + amt, doubled_balance(a) >= 0.0d }
        {
            a.balance + b.balance + amt
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let combined = &module.functions[2];

    let structured = generate_structured_smtlib2_with_module(combined, Some(&module))
        .expect("ghost calls in ensures should generate valid SMT-LIB2");
    assert!(
        !structured.combined_query.contains("total_balance("),
        "ghost fn total_balance should be inlined:\n{}",
        structured.combined_query
    );
    assert!(
        !structured.combined_query.contains("doubled_balance("),
        "ghost fn doubled_balance should be inlined:\n{}",
        structured.combined_query
    );
    assert!(
        !structured.combined_query.contains("__axiom_in_"),
        "record parameters should be substituted directly without undeclared let bindings:\n{}",
        structured.combined_query
    );
    assert!(
        structured
            .combined_query
            .contains("(+ a_balance b_balance)"),
        "expected inlined total_balance body in query:\n{}",
        structured.combined_query
    );
    assert!(
        structured
            .combined_query
            .contains("(+ a_balance a_balance)"),
        "expected inlined nested doubled_balance body in query:\n{}",
        structured.combined_query
    );

    let (result, obligations) = verify_function_with_obligations(combined, &module);
    if find_z3_executable().is_some() {
        assert!(
            matches!(result, SmtResult::Proved { .. }),
            "expected Proved under Z3, got: {result:?}"
        );
        assert!(
            obligations
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "expected all obligations Proved, got: {obligations:?}"
        );
    } else {
        assert!(
            matches!(result, SmtResult::Sampled { .. }),
            "expected Sampled without Z3, got: {result:?}"
        );
    }
}

#[test]
fn uncontracted_ghost_fn_is_skipped_and_contracted_ghost_fn_verifies() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        ghost fn total_balance(a: Account, b: Account) -> Decimal {
            a.balance + b.balance
        }

        ghost fn nonneg_total(a: Account, b: Account) -> Decimal
            requires { a.balance < 1000.0d, b.balance < 1000.0d }
            ensures { result >= 0.0d }
        {
            a.balance + b.balance
        }
    "#;

    let module = parse_module(source).expect("source should parse");

    let (helper_res, helper_obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert_eq!(
        helper_res,
        SmtResult::Skipped("ghost helper function has no standalone contract".into())
    );
    assert!(helper_obs.is_empty());

    let (contracted_res, contracted_obs) =
        verify_function_with_obligations(&module.functions[1], &module);
    assert!(!contracted_obs.is_empty());
    if find_z3_executable().is_some() {
        assert!(
            matches!(contracted_res, SmtResult::Proved { .. }),
            "expected contracted ghost fn to be Proved under Z3, got: {contracted_res:?}"
        );
    } else {
        assert!(
            matches!(contracted_res, SmtResult::Sampled { .. }),
            "expected contracted ghost fn to be Sampled without Z3, got: {contracted_res:?}"
        );
    }
}
