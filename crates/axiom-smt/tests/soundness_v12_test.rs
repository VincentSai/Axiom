use std::time::Instant;

use axiom_ast::{
    BinaryOperator, Expr, FieldDef, FunctionDecl, FunctionParam, Literal, MatchArm, Module,
    Pattern, Type, TypeDef, VariantDef,
};
use axiom_parser::parse_module;
use axiom_smt::{
    check_contract_strength, check_contract_strength_with_limit, find_z3_executable,
    generate_requires_well_formedness_smtlib2, generate_smtlib2_with_module,
    verify_function_with_obligations, verify_module_with_obligations, FalsificationStatus,
    ObligationKind, ObligationOutcome, SmtResult,
};

#[test]
fn callee_record_param_invariant_violation_caught_at_call_site() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn read_balance(a: Account) -> Decimal
            ensures { result >= 0.0d }
        {
            a.balance
        }

        fn call_with_bad_account(id: Int) -> Decimal
            ensures { result >= -100.0d }
        {
            read_balance(Account { id: id, balance: -5.0d })
        }

        fn call_with_bad_update(a: Account) -> Decimal
            requires { a.balance < 100.0d }
            ensures { result >= -200.0d }
        {
            read_balance({ ...a, balance: -1.0d })
        }

        fn call_with_valid_account(a: Account) -> Decimal
            requires { a.balance < 100.0d }
            ensures { result >= 0.0d }
        {
            read_balance({ ...a, balance: a.balance + 1.0d })
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_none() {
        return;
    }

    let bad_init = module
        .functions
        .iter()
        .find(|f| f.name == "call_with_bad_account")
        .unwrap();
    let (res, obs) = verify_function_with_obligations(bad_init, &module);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected call-site invariant violation for bad RecordInit, got {res:?}"
    );
    assert!(
        obs.iter().any(|o| {
            o.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(o.outcome, ObligationOutcome::Failed { .. })
        }),
        "expected failed TypeInvariant(Account), got {obs:?}"
    );

    let bad_upd = module
        .functions
        .iter()
        .find(|f| f.name == "call_with_bad_update")
        .unwrap();
    let (res_upd, obs_upd) = verify_function_with_obligations(bad_upd, &module);
    assert!(
        matches!(res_upd, SmtResult::CounterExample(_)),
        "expected call-site invariant violation for bad RecordUpdate, got {res_upd:?}"
    );
    assert!(
        obs_upd.iter().any(|o| {
            o.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(o.outcome, ObligationOutcome::Failed { .. })
        }),
        "expected failed TypeInvariant(Account) on update, got {obs_upd:?}"
    );

    let valid = module
        .functions
        .iter()
        .find(|f| f.name == "call_with_valid_account")
        .unwrap();
    let (res_ok, obs_ok) = verify_function_with_obligations(valid, &module);
    assert!(
        res_ok.is_proved(),
        "expected Proved for valid call site, got {res_ok:?} (obs: {obs_ok:?})"
    );
}

#[test]
fn local_record_init_and_update_invariant_violations_caught() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn bad_local_init(id: Int) -> Int
            ensures { result == 0 }
        {
            let tmp = Account { id: id, balance: -10.0d };
            0
        }

        fn bad_local_update(a: Account) -> Int
            ensures { result == 0 }
        {
            let tmp = { ...a, balance: -1.0d };
            0
        }

        fn good_local_records(a: Account) -> Int
            requires { a.balance < 100.0d }
            ensures { result == 0 }
        {
            let tmp = Account { id: a.id, balance: a.balance + 1.0d };
            let tmp2 = { ...tmp, balance: tmp.balance + 2.0d };
            0
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_none() {
        return;
    }

    for name in ["bad_local_init", "bad_local_update"] {
        let f = module.functions.iter().find(|f| f.name == name).unwrap();
        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            matches!(res, SmtResult::CounterExample(_)),
            "expected CounterExample for `{name}`, got {res:?}"
        );
        assert!(
            obs.iter().any(|o| {
                o.kind == ObligationKind::TypeInvariant("Account".into())
                    && matches!(o.outcome, ObligationOutcome::Failed { .. })
            }),
            "expected failed TypeInvariant(Account) for `{name}`, got {obs:?}"
        );
    }

    let good = module
        .functions
        .iter()
        .find(|f| f.name == "good_local_records")
        .unwrap();
    let (res, obs) = verify_function_with_obligations(good, &module);
    assert!(
        res.is_proved(),
        "expected Proved for good_local_records, got {res:?} (obs: {obs:?})"
    );
}

#[test]
fn nested_record_invariants_enforced_as_param_assumptions_and_return_obligations() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        type Wallet = {
            primary: Account,
            reserve: Decimal,
        } invariant {
            reserve >= 0.0d,
        }

        fn read_primary_balance(w: Wallet) -> Decimal
            ensures { result >= 0.0d }
        {
            w.primary.balance
        }

        fn break_inner_invariant(w: Wallet) -> Wallet
            ensures { result.reserve == w.reserve }
        {
            { ...w, primary: { ...w.primary, balance: -1.0d } }
        }

        fn valid_wallet_update(w: Wallet, add: Decimal) -> Wallet
            requires { add >= 0.0d, add < 100.0d, w.primary.balance < 100.0d }
            ensures { result.primary.balance == w.primary.balance + add, result.reserve == w.reserve }
        {
            { ...w, primary: { ...w.primary, balance: w.primary.balance + add } }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_none() {
        return;
    }

    let read_fn = module
        .functions
        .iter()
        .find(|f| f.name == "read_primary_balance")
        .unwrap();
    let (read_res, read_obs) = verify_function_with_obligations(read_fn, &module);
    assert!(
        read_res.is_proved(),
        "expected nested param invariant assumption to prove read_primary_balance, got {read_res:?} ({read_obs:?})"
    );

    let break_fn = module
        .functions
        .iter()
        .find(|f| f.name == "break_inner_invariant")
        .unwrap();
    let (break_res, break_obs) = verify_function_with_obligations(break_fn, &module);
    assert!(
        matches!(break_res, SmtResult::CounterExample(_)),
        "expected CounterExample for broken nested invariant, got {break_res:?}"
    );
    assert!(
        break_obs.iter().any(|o| {
            o.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(o.outcome, ObligationOutcome::Failed { .. })
        }),
        "expected exact inner TypeInvariant(Account) failure, got {break_obs:?}"
    );

    let valid_fn = module
        .functions
        .iter()
        .find(|f| f.name == "valid_wallet_update")
        .unwrap();
    let (valid_res, valid_obs) = verify_function_with_obligations(valid_fn, &module);
    assert!(
        valid_res.is_proved(),
        "expected Proved for valid_wallet_update, got {valid_res:?} ({valid_obs:?})"
    );
    assert!(
        valid_obs
            .iter()
            .any(|o| o.kind == ObligationKind::TypeInvariant("Wallet".into()))
            && valid_obs
                .iter()
                .any(|o| o.kind == ObligationKind::TypeInvariant("Account".into())),
        "expected both outer Wallet and inner Account invariant obligations, got {valid_obs:?}"
    );
}

#[test]
fn record_structural_equality_and_inequality_proved_by_z3() {
    let source = r#"
        type Pair = {
            x: Int,
            y: Int,
        }

        fn swap_twice(p: Pair) -> Pair
            ensures { result == p }
        {
            let once = Pair { x: p.y, y: p.x };
            Pair { x: once.y, y: once.x }
        }

        fn bump_differs(p: Pair) -> Pair
            requires { p.x < 1000 }
            ensures { result != p }
        {
            { ...p, x: p.x + 1 }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    if find_z3_executable().is_none() {
        return;
    }

    for name in ["swap_twice", "bump_differs"] {
        let f = module.functions.iter().find(|f| f.name == name).unwrap();
        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            res.is_proved(),
            "expected `{name}` to be Proved with structural record equality, got {res:?} ({obs:?})"
        );
    }
}

#[test]
fn implies_short_circuit_passes_requires_well_formedness() {
    let source = r#"
        fn safe_ratio(a: Int, b: Int) -> Int
            requires { a > -1000, a < 1000, b != 0 => a / b > 0 }
            ensures { b != 0 => result > 0 }
        {
            if b != 0 { a / b } else { 0 }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];
    let wf = generate_requires_well_formedness_smtlib2(func, Some(&module))
        .expect("WF query generation should succeed");
    if let Some((wf_query, _)) = wf {
        assert!(
            wf_query.contains("(=> ") && wf_query.contains("(distinct b 0)) (not (= b 0))"),
            "expected Implies path condition guard in WF query:\n{wf_query}"
        );
    }

    if find_z3_executable().is_none() {
        return;
    }

    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        res.is_proved(),
        "expected safe_ratio to pass WF and prove under Z3, got {res:?} ({obs:?})"
    );
}

#[test]
fn enum_with_record_payload_and_invariant_verified_by_z3() {
    let account_def = TypeDef::Record {
        name: "Account".into(),
        fields: vec![
            FieldDef {
                name: "id".into(),
                ty: Type::Int,
            },
            FieldDef {
                name: "balance".into(),
                ty: Type::Decimal,
            },
        ],
        invariants: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("balance".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Decimal(0))),
        }],
    };

    let opt_def = TypeDef::Enum {
        name: "AccountOpt".into(),
        variants: vec![
            VariantDef {
                name: "None".into(),
                fields: vec![],
            },
            VariantDef {
                name: "Some".into(),
                fields: vec![FieldDef {
                    name: "acc".into(),
                    ty: Type::Custom("Account".into()),
                }],
            },
        ],
    };

    let unwrap_balance = FunctionDecl {
        name: "unwrap_balance".into(),
        params: vec![FunctionParam {
            name: "opt".into(),
            ty: Type::Custom("AccountOpt".into()),
        }],
        return_type: Type::Decimal,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Decimal(0))),
        }],
        body: Expr::Match {
            target: Box::new(Expr::Ident("opt".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("AccountOpt".into()),
                        variant_name: "None".into(),
                        fields: vec![],
                    },
                    body: Expr::Literal(Literal::Decimal(0)),
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("AccountOpt".into()),
                        variant_name: "Some".into(),
                        fields: vec![Pattern::Ident("a".into())],
                    },
                    body: Expr::FieldAccess {
                        target: Box::new(Expr::Ident("a".into())),
                        field: "balance".into(),
                    },
                },
            ],
        },
        is_ghost: false,
    };

    let make_valid_opt = FunctionDecl {
        name: "make_valid_opt".into(),
        params: vec![FunctionParam {
            name: "id".into(),
            ty: Type::Int,
        }],
        return_type: Type::Custom("AccountOpt".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("AccountOpt".into())),
                field: "Some".into(),
            }),
            args: vec![Expr::RecordInit {
                ty_name: Some("Account".into()),
                fields: vec![
                    ("id".into(), Expr::Ident("id".into())),
                    ("balance".into(), Expr::Literal(Literal::Decimal(5_000_000))),
                ],
            }],
        },
        is_ghost: false,
    };

    let make_bad_opt = FunctionDecl {
        name: "make_bad_opt".into(),
        params: vec![FunctionParam {
            name: "id".into(),
            ty: Type::Int,
        }],
        return_type: Type::Custom("AccountOpt".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("AccountOpt".into())),
                field: "Some".into(),
            }),
            args: vec![Expr::RecordInit {
                ty_name: Some("Account".into()),
                fields: vec![
                    ("id".into(), Expr::Ident("id".into())),
                    (
                        "balance".into(),
                        Expr::Literal(Literal::Decimal(-5_000_000)),
                    ),
                ],
            }],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![account_def, opt_def],
        functions: vec![
            unwrap_balance.clone(),
            make_valid_opt.clone(),
            make_bad_opt.clone(),
        ],
        effects: vec![],
    };

    let smt = generate_smtlib2_with_module(&unwrap_balance, Some(&module))
        .expect("SMT generation should support Enum with Record payload");
    let rec_pos = smt
        .find("(declare-datatype Account ((Account__mk (Account__f_id Int) (Account__f_balance Int))))")
        .expect("Account datatype declaration missing");
    let enum_pos = smt
        .find("(declare-datatype AccountOpt ((AccountOpt__None) (AccountOpt__Some (AccountOpt__Some__f0 Account))))")
        .expect("AccountOpt datatype declaration missing");
    assert!(
        rec_pos < enum_pos,
        "Record datatype must be declared before Enum datatype:\n{smt}"
    );
    assert!(
        smt.contains("(Account__f_balance (AccountOpt__Some__f0 opt))"),
        "expected Account invariant bound on enum payload:\n{smt}"
    );

    if find_z3_executable().is_none() {
        return;
    }

    let (res_unwrap, obs_unwrap) = verify_function_with_obligations(&unwrap_balance, &module);
    assert!(
        res_unwrap.is_proved(),
        "expected unwrap_balance to be Proved from payload Record invariant, got {res_unwrap:?} ({obs_unwrap:?})"
    );

    let (res_ok, obs_ok) = verify_function_with_obligations(&make_valid_opt, &module);
    assert!(
        res_ok.is_proved(),
        "expected make_valid_opt to be Proved, got {res_ok:?} ({obs_ok:?})"
    );

    let (res_bad, obs_bad) = verify_function_with_obligations(&make_bad_opt, &module);
    assert!(
        matches!(res_bad, SmtResult::CounterExample(_)),
        "expected make_bad_opt to fail with CounterExample, got {res_bad:?}"
    );
    assert!(
        obs_bad.iter().any(|o| {
            o.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(o.outcome, ObligationOutcome::Failed { .. })
        }),
        "expected failed TypeInvariant(Account) for bad enum payload, got {obs_bad:?}"
    );
}

#[test]
fn falsification_catches_boundary_weak_condition_and_reports_truncation() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn maybe_withdraw(acc: Account, amount: Decimal) -> Decimal
            requires { amount > 0.0d, acc.balance < 1000.0d, amount < 1000.0d }
            ensures { result >= 0.0d, result <= acc.balance }
        {
            if acc.balance >= amount {
                acc.balance - amount
            } else {
                acc.balance
            }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];

    let rep = check_contract_strength(func, &module);
    assert_eq!(
        rep.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract on boundary-weak >= condition, got {rep:?}"
    );
    assert!(
        rep.surviving_mutants
            .iter()
            .any(|m| m.mutation.contains("condition: comparison flip >= -> >")),
        "expected `condition: comparison flip >= -> >` mutant to survive, got {:?}",
        rep.surviving_mutants
    );

    let trunc = check_contract_strength_with_limit(func, &module, 3);
    assert!(
        trunc.mutants_total_generated > trunc.mutants_tested,
        "expected truncation under max_mutants=3: {trunc:?}"
    );
    assert!(
        trunc.summary.contains(&format!(
            "(truncated from {} generated)",
            trunc.mutants_total_generated
        )),
        "expected truncation note in summary, got: {}",
        trunc.summary
    );
}

#[test]
fn strict_decimal_int_alignment_rejects_mixed_operations() {
    let mixed_add = FunctionDecl {
        name: "mixed_add".into(),
        params: vec![
            FunctionParam {
                name: "d".into(),
                ty: Type::Decimal,
            },
            FunctionParam {
                name: "i".into(),
                ty: Type::Int,
            },
        ],
        return_type: Type::Decimal,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::BinaryOp {
            left: Box::new(Expr::Ident("d".into())),
            op: BinaryOperator::Add,
            right: Box::new(Expr::Ident("i".into())),
        },
        is_ghost: false,
    };
    let module = Module {
        types: vec![],
        functions: vec![mixed_add.clone()],
        effects: vec![],
    };
    let err = generate_smtlib2_with_module(&mixed_add, Some(&module))
        .expect_err("mixed Decimal + Int must be rejected");
    assert!(
        err.contains("cannot mix Decimal and Int"),
        "unexpected error message: {err}"
    );
}

#[test]
fn verify_module_with_obligations_matches_single_function_results() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn add_pos(a: Int, b: Int) -> Int
            requires { a > 0, b > 0, a < 1000, b < 1000 }
            ensures { result == a + b }
        {
            a + b
        }

        fn weak_add(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result >= 0 }
        {
            a + b
        }

        fn buggy_sub(a: Int, b: Int) -> Int
            requires { a >= 0, b >= 0, a < 1000, b < 1000 }
            ensures { result >= 0 }
        {
            a - b
        }

        fn deposit(acc: Account, amt: Decimal) -> Account
            requires { amt >= 0.0d, amt < 1000.0d, acc.balance < 1000.0d }
            ensures { result.id == acc.id, result.balance == acc.balance + amt }
        {
            { ...acc, balance: acc.balance + amt }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let refs: Vec<&FunctionDecl> = module.functions.iter().collect();

    let single_start = Instant::now();
    let single_results: Vec<_> = refs
        .iter()
        .map(|f| {
            let (r, o) = verify_function_with_obligations(f, &module);
            let s = check_contract_strength_with_limit(f, &module, 6);
            (f.name.clone(), r, o, s)
        })
        .collect();
    let single_elapsed = single_start.elapsed();

    let batch_start = Instant::now();
    let batch_results = verify_module_with_obligations(&module, &refs, true, 6);
    let batch_elapsed = batch_start.elapsed();

    eprintln!("timing: single={single_elapsed:?}, batch(parallel+persistent)={batch_elapsed:?}");

    assert_eq!(batch_results.len(), single_results.len());
    for ((b_name, b_res, b_obs, b_fals), (s_name, s_res, s_obs, s_fals)) in
        batch_results.iter().zip(single_results.iter())
    {
        assert_eq!(b_name, s_name, "batch order must match input order");
        assert_eq!(
            std::mem::discriminant(b_res),
            std::mem::discriminant(s_res),
            "result mismatch for `{b_name}`: batch={b_res:?} vs single={s_res:?}"
        );
        assert_eq!(
            b_obs.len(),
            s_obs.len(),
            "obligation count mismatch for `{b_name}`"
        );
        let b_f = b_fals.as_ref().expect("falsification requested");
        assert_eq!(
            b_f.status, s_fals.status,
            "falsification status mismatch for `{b_name}`: batch={b_f:?} vs single={s_fals:?}"
        );
    }
}

#[test]
fn falsification_filters_equivalent_mutants_via_z3() {
    if find_z3_executable().is_none() {
        return;
    }

    let source = r#"
        fn safe_abs(x: Int) -> Int
            requires { x >= -1000, x <= 1000 }
            ensures { result >= 0, result == x || result == -x }
        {
            if x < 0 { -x } else { x }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];
    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        res.is_proved(),
        "expected safe_abs to be Proved, got {res:?} ({obs:?})"
    );

    let rep = check_contract_strength(func, &module);
    assert_eq!(
        rep.status,
        FalsificationStatus::Strong,
        "expected Strong after filtering mathematically equivalent mutants (e.g. x <= 0 / x < 1), got {rep:?}"
    );
    assert!(
        rep.mutants_equivalent >= 1,
        "expected at least one equivalent mutant to be filtered, got {rep:?}"
    );
    assert!(
        rep.summary.contains("equivalent skipped"),
        "expected summary to note skipped equivalent mutants, got: {}",
        rep.summary
    );
}

#[test]
fn falsification_does_not_filter_non_equivalent_boundary_weak_mutant() {
    if find_z3_executable().is_none() {
        return;
    }

    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn withdraw_boundary_weak(acc: Account, amount: Decimal) -> Decimal
            requires { amount > 0.0d, acc.balance < 1000.0d, amount < 1000.0d }
            ensures { result >= 0.0d, result <= acc.balance }
        {
            if acc.balance >= amount {
                acc.balance - amount
            } else {
                acc.balance
            }
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let func = &module.functions[0];

    let rep = check_contract_strength(func, &module);
    assert_eq!(
        rep.status,
        FalsificationStatus::WeakContract,
        "non-equivalent >= -> > boundary mutant must still yield WeakContract, got {rep:?}"
    );
    assert!(
        rep.surviving_mutants
            .iter()
            .any(|m| m.mutation.contains("condition: comparison flip >= -> >")),
        "expected `condition: comparison flip >= -> >` to remain surviving, got {:?}",
        rep.surviving_mutants
    );
}
