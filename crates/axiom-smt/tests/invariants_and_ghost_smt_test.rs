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

#[test]
fn record_update_proves_when_guarded_and_fails_when_unguarded() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn safe_withdraw(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt <= acc.balance }
            ensures { result.id == acc.id, result.balance == acc.balance - amt }
        {
            { ...acc, balance: acc.balance - amt }
        }

        fn unsafe_withdraw(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id }
        {
            { ...acc, balance: acc.balance - amt }
        }
    "#;

    let module = parse_module(source).expect("source should parse");

    let (safe_res, safe_obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(
        safe_obs
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())),
        "expected TypeInvariant(Account) obligation, got: {safe_obs:?}"
    );
    if find_z3_executable().is_some() {
        assert!(
            matches!(safe_res, SmtResult::Proved { .. }),
            "guarded RecordUpdate should be Proved under Z3, got: {safe_res:?}"
        );
        assert!(
            safe_obs
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "all obligations for safe_withdraw should be Proved: {safe_obs:?}"
        );
    }

    let (unsafe_res, unsafe_obs) = verify_function_with_obligations(&module.functions[1], &module);
    if find_z3_executable().is_some() {
        assert!(
            matches!(unsafe_res, SmtResult::CounterExample(_)),
            "unguarded RecordUpdate should fail with CounterExample, got: {unsafe_res:?}"
        );
        let inv_ob = unsafe_obs
            .iter()
            .find(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into()))
            .expect("expected TypeInvariant(Account) obligation");
        assert!(
            matches!(inv_ob.outcome, ObligationOutcome::Failed { .. }),
            "expected TypeInvariant(Account) to fail on unsafe_withdraw, got: {inv_ob:?}"
        );
    }
}

#[test]
fn match_returning_record_branches_proves_type_invariant_and_ensures() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn try_withdraw(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d }
            ensures {
                result.id == acc.id,
                result.balance <= acc.balance,
                (amt <= acc.balance) => result.balance == acc.balance - amt,
                (amt > acc.balance) => result.balance == acc.balance,
            }
        {
            match amt <= acc.balance {
                true => { ...acc, balance: acc.balance - amt },
                false => acc,
            }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let structured = generate_structured_smtlib2_with_module(&module.functions[0], Some(&module))
        .expect("match returning record should generate SMT-LIB2");
    assert!(
        structured.preamble.contains("(ite "),
        "expected ite encoding for match returning record:\n{}",
        structured.preamble
    );

    let (result, obligations) = verify_function_with_obligations(&module.functions[0], &module);
    if find_z3_executable().is_some() {
        assert!(
            matches!(result, SmtResult::Proved { .. }),
            "expected Proved under Z3 for match returning record, got: {result:?}"
        );
        assert!(
            obligations
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "expected all obligations Proved, got: {obligations:?}"
        );
    }
}

#[test]
fn match_with_buggy_record_branch_fails_type_invariant_with_counterexample() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn buggy_try_withdraw(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d }
            ensures { result.id == acc.id }
        {
            match amt <= acc.balance {
                true => { ...acc, balance: acc.balance - amt },
                false => { ...acc, balance: -1.0d },
            }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let (result, obligations) = verify_function_with_obligations(&module.functions[0], &module);

    if find_z3_executable().is_some() {
        match result {
            SmtResult::CounterExample(ref ce) => {
                assert!(
                    ce.contains_key("amt") && ce.contains_key("acc_balance"),
                    "expected concrete counterexample variables, got: {ce:?}"
                );
                assert!(
                    ce["amt"] > ce["acc_balance"],
                    "counterexample must hit the buggy false branch: {ce:?}"
                );
            }
            other => panic!("expected CounterExample for buggy match branch, got: {other:?}"),
        }
        let inv_ob = obligations
            .iter()
            .find(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into()))
            .expect("expected TypeInvariant(Account) obligation");
        assert!(
            matches!(inv_ob.outcome, ObligationOutcome::Failed { .. }),
            "expected TypeInvariant(Account) to fail, got: {inv_ob:?}"
        );
    }
}

#[test]
fn local_record_let_binding_and_shadowing_prove_under_z3() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn deposit_let(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amt }
        {
            let updated = { ...acc, balance: acc.balance + amt };
            updated
        }

        fn deposit_and_read_balance(acc: Account, amt: Decimal) -> Decimal
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result == acc.balance + amt }
        {
            let updated = { ...acc, balance: acc.balance + amt };
            updated.balance
        }

        fn deposit_chained_update(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amt + 1.0d }
        {
            let updated = { ...acc, balance: acc.balance + amt };
            { ...updated, balance: updated.balance + 1.0d }
        }

        fn deposit_scalar_shadowing(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amt }
        {
            let delta = amt;
            let updated = { ...acc, balance: acc.balance + delta };
            let delta = -1000.0d;
            updated
        }

        fn deposit_record_shadowing(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amt + 5.0d }
        {
            let acc = { ...acc, balance: acc.balance + amt };
            let acc = { ...acc, balance: acc.balance + 5.0d };
            acc
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_some() {
        for func in &module.functions {
            let (res, obs) = verify_function_with_obligations(func, &module);
            assert!(
                matches!(res, SmtResult::Proved { .. }),
                "expected `{}` to be Proved under Z3, got: {res:?} (obs: {obs:?})",
                func.name
            );
            assert!(
                obs.iter().all(|ob| ob.outcome == ObligationOutcome::Proved),
                "expected all obligations for `{}` to be Proved: {obs:?}",
                func.name
            );
        }
    }
}

#[test]
fn nested_match_and_local_record_in_arms_and_ident_pattern_prove_under_z3() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn adjust_nested(acc: Account, amt: Decimal, bonus: Bool) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance >= acc.balance }
        {
            let base_acc = { ...acc, balance: acc.balance + amt };
            match amt > 0.0d {
                true => match bonus {
                    true => { ...base_acc, balance: base_acc.balance + 10.0d },
                    false => base_acc,
                },
                _ => acc,
            }
        }

        fn identity_via_match_ident(acc: Account) -> Account
            ensures { result.id == acc.id, result.balance == acc.balance }
        {
            match acc {
                a => { ...a, balance: a.balance },
            }
        }

        type Inner = {
            x: Int,
            y: Int,
        } invariant {
            x >= 0,
        }

        type Outer = {
            inner: Inner,
            tag: Int,
        }

        fn bump_outer(o: Outer) -> Outer
            requires { o.inner.x < 1000 }
            ensures { result.inner.x == o.inner.x + 1, result.inner.y == o.inner.y, result.tag == o.tag }
        {
            { ...o, inner: { ...o.inner, x: o.inner.x + 1 } }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_some() {
        for name in ["adjust_nested", "identity_via_match_ident", "bump_outer"] {
            let func = module
                .functions
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("missing function `{name}`"));
            let (res, obs) = verify_function_with_obligations(func, &module);
            assert!(
                matches!(res, SmtResult::Proved { .. }),
                "expected `{name}` to be Proved under Z3, got: {res:?} (obs: {obs:?})"
            );
            assert!(
                obs.iter().all(|ob| ob.outcome == ObligationOutcome::Proved),
                "expected all obligations for `{name}` to be Proved: {obs:?}"
            );
        }
    }
}

#[test]
fn record_let_shadowing_swap_avoids_symbol_collision_and_field_capture() {
    let source = r#"
        type Pair = {
            a: Int,
            b: Int,
        }

        fn swap_check_b(p: Pair) -> Int
            ensures { result == p.a }
        {
            let r = Pair { a: p.a, b: p.b };
            let r = Pair { a: r.b, b: r.a };
            r.b
        }

        fn swap_check_a_and_b_record(p: Pair) -> Pair
            ensures { result.a == p.b, result.b == p.a }
        {
            let r = Pair { a: p.a, b: p.b };
            let r = Pair { a: r.b, b: r.a };
            r
        }

        fn swap_nested_record(p: Pair) -> Pair
            ensures { result.a == p.b, result.b == p.a }
        {
            let r = Pair { a: p.a, b: p.b };
            {
                let r = Pair { a: r.b, b: r.a };
                r
            }
        }

        fn swap_check_b_wrong(p: Pair) -> Int
            ensures { result == p.b }
        {
            let r = Pair { a: p.a, b: p.b };
            let r = Pair { a: r.b, b: r.a };
            r.b
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_some() {
        for name in [
            "swap_check_b",
            "swap_check_a_and_b_record",
            "swap_nested_record",
        ] {
            let func = module
                .functions
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("missing function `{name}`"));
            let (res, obs) = verify_function_with_obligations(func, &module);
            assert!(
                matches!(res, SmtResult::Proved { .. }),
                "expected `{name}` to be Proved under Z3, got: {res:?} (obs: {obs:?})"
            );
            assert!(
                obs.iter().all(|ob| ob.outcome == ObligationOutcome::Proved),
                "expected all obligations for `{name}` to be Proved: {obs:?}"
            );
        }

        let wrong_fn = module
            .functions
            .iter()
            .find(|f| f.name == "swap_check_b_wrong")
            .unwrap();
        let (wrong_res, _) = verify_function_with_obligations(wrong_fn, &module);
        assert!(
            matches!(wrong_res, SmtResult::CounterExample(_)),
            "expected swap_check_b_wrong to fail with CounterExample, got: {wrong_res:?}"
        );
    }
}

#[test]
fn bare_self_in_record_invariant_calls_ghost_predicate() {
    let source = r#"
        ghost fn is_valid(a: Account) -> Bool {
            a.balance >= 0.0d
        }

        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            is_valid(self),
        }

        fn make_valid(id: Int) -> Account
            ensures { result.id == id }
        {
            Account { id: id, balance: 10.0d }
        }

        fn make_invalid(id: Int) -> Account
            ensures { result.id == id }
        {
            Account { id: id, balance: -5.0d }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let valid_fn = module
        .functions
        .iter()
        .find(|f| f.name == "make_valid")
        .unwrap();
    let invalid_fn = module
        .functions
        .iter()
        .find(|f| f.name == "make_invalid")
        .unwrap();

    if find_z3_executable().is_some() {
        let (valid_res, valid_obs) = verify_function_with_obligations(valid_fn, &module);
        assert!(
            matches!(valid_res, SmtResult::Proved { .. }),
            "expected make_valid to be Proved, got: {valid_res:?} (obs: {valid_obs:?})"
        );
        assert!(
            valid_obs
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "expected all obligations for make_valid to be Proved: {valid_obs:?}"
        );

        let (invalid_res, invalid_obs) = verify_function_with_obligations(invalid_fn, &module);
        assert!(
            matches!(invalid_res, SmtResult::CounterExample(_)),
            "expected make_invalid to produce CounterExample, got: {invalid_res:?}"
        );
        let inv_ob = invalid_obs
            .iter()
            .find(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into()))
            .expect("expected TypeInvariant(Account) obligation");
        assert!(
            matches!(inv_ob.outcome, ObligationOutcome::Failed { .. }),
            "expected TypeInvariant(Account) to fail on make_invalid, got: {inv_ob:?}"
        );
    }
}

#[test]
fn local_record_init_and_update_check_invariant_div_by_zero() {
    let source = r#"
        type Rec = {
            d: Int,
        } invariant {
            100 / d > 0,
        }

        fn bad_local_init() -> Int
            ensures { result == 1 }
        {
            let r = Rec { d: 0 };
            1
        }

        fn bad_local_update() -> Int
            ensures { result == 1 }
        {
            let base = Rec { d: 1 };
            let r = { ...base, d: 0 };
            1
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    for name in ["bad_local_init", "bad_local_update"] {
        let func = module
            .functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("missing function `{name}`"));
        let (res, obs) = verify_function_with_obligations(func, &module);
        let has_div_ob = obs.iter().any(|ob| ob.kind == ObligationKind::DivByZero);
        assert!(
            has_div_ob,
            "expected DivByZero obligation for `{name}`, got: {obs:?}"
        );
        if find_z3_executable().is_some() {
            assert!(
                matches!(res, SmtResult::CounterExample(_)),
                "expected `{name}` to fail with CounterExample, got: {res:?}"
            );
            assert!(
                obs.iter().any(|ob| ob.kind == ObligationKind::DivByZero
                    && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
                "expected a failing DivByZero obligation for `{name}`, got: {obs:?}"
            );
        }
    }
}

#[test]
fn param_record_invariant_with_ghost_predicate_verifies() {
    let source = r#"
        ghost fn is_valid(a: Account) -> Bool {
            a.balance >= 0.0d
        }

        type Account = {
            balance: Decimal,
        } invariant {
            is_valid(self),
        }

        fn read_balance(acc: Account) -> Decimal
            ensures { result >= 0.0d }
        {
            acc.balance
        }

        fn faulty_balance(acc: Account) -> Decimal
            ensures { result >= 0.0d }
        {
            acc.balance - 1.0d
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let valid_fn = module
        .functions
        .iter()
        .find(|f| f.name == "read_balance")
        .unwrap();
    let faulty_fn = module
        .functions
        .iter()
        .find(|f| f.name == "faulty_balance")
        .unwrap();

    if find_z3_executable().is_some() {
        let (valid_res, valid_obs) = verify_function_with_obligations(valid_fn, &module);
        assert!(
            matches!(valid_res, SmtResult::Proved { .. }),
            "expected read_balance to be Proved, got: {valid_res:?} (obs: {valid_obs:?})"
        );
        assert!(
            valid_obs
                .iter()
                .all(|ob| ob.outcome == ObligationOutcome::Proved),
            "expected all obligations for read_balance to be Proved: {valid_obs:?}"
        );

        let (faulty_res, _) = verify_function_with_obligations(faulty_fn, &module);
        assert!(
            matches!(faulty_res, SmtResult::CounterExample(_)),
            "expected faulty_balance to return CounterExample, got: {faulty_res:?}"
        );
    }
}

#[test]
fn negative_int_match_pattern_verifies_under_z3() {
    let source = r#"
        fn classify(x: Int) -> Int
            ensures {
                (x == -1) => result == 1,
                (x != -1) => result == 0,
            }
        {
            match x {
                -1 => 1,
                _ => 0,
            }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    if find_z3_executable().is_some() {
        assert!(
            matches!(res, SmtResult::Proved { .. }),
            "expected classify to be Proved under Z3, got: {res:?} (obs: {obs:?})"
        );
    }
}
