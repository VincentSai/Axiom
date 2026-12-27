use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, FunctionParam, Literal, MatchArm, Pattern, Type,
};
use axiom_parser::parse_module;
use axiom_smt::{
    check_contract_strength, find_z3_executable, generate_smtlib2_with_module,
    verify_function_in_module, verify_function_with_obligations, FalsificationStatus,
    ObligationKind, ObligationOutcome, SmtResult,
};

fn require_z3() {
    assert!(
        find_z3_executable().is_some(),
        "Z3 executable is required for option_result_smt_test"
    );
}

#[test]
fn option_int_safe_div_is_match_and_counterexamples() {
    require_z3();
    let src = r#"
        fn safe_div(a: Int, b: Int) -> Option<Int>
            ensures {
                (b == 0 || (a == (-9223372036854775807 - 1) && b == -1)) => (result is None),
                (b != 0 && !(a == (-9223372036854775807 - 1) && b == -1)) => (result is Some && match result {
                    Some(q) => q == a / b,
                    None => false,
                }),
            }
        {
            if b == 0 {
                Option.None
            } else if a == (-9223372036854775807 - 1) && b == -1 {
                None
            } else {
                Option.Some(a / b)
            }
        }

        fn is_empty_eq(opt: Option<Int>) -> Bool
            ensures {
                result == (opt == None),
                result == (None == opt),
                result == !(opt != None),
            }
        {
            match opt {
                None => true,
                Some(_) => false,
            }
        }
    "#;
    let module = parse_module(src).expect("parse option_int module");
    for f in &module.functions {
        let res = verify_function_in_module(f, &module);
        assert!(res.is_proved(), "expected `{}` Proved, got {res:?}", f.name);
    }

    // Buggy safe_div missing b != 0 guard must fail with counterexample.
    let buggy_src = r#"
        fn bad_div(a: Int, b: Int) -> Option<Int>
            ensures { result is Some }
        {
            Some(a / b)
        }
    "#;
    let buggy_mod = parse_module(buggy_src).expect("parse buggy_div");
    let (res, obs) = verify_function_with_obligations(&buggy_mod.functions[0], &buggy_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for missing b != 0 guard, got {res:?}"
    );
    assert!(
        obs.iter().any(|ob| ob.kind == ObligationKind::DivByZero
            && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
        "expected failed DivByZero obligation, got {obs:?}"
    );

    // Wrong postcondition on safe_div must fail.
    let wrong_ens_src = r#"
        fn wrong_div(a: Int, b: Int) -> Option<Int>
            ensures { result is Some }
        {
            if b == 0 { None } else { Some(a / b) }
        }
    "#;
    let wrong_mod = parse_module(wrong_ens_src).expect("parse wrong_div");
    let wrong_res = verify_function_in_module(&wrong_mod.functions[0], &wrong_mod);
    assert!(
        matches!(wrong_res, SmtResult::CounterExample(_)),
        "expected CounterExample for wrong postcondition, got {wrong_res:?}"
    );
}

#[test]
fn hand_built_ident_none_pattern_does_not_act_as_catch_all() {
    require_z3();
    let func = FunctionDecl {
        name: "ident_none_match".into(),
        is_ghost: false,
        params: vec![FunctionParam {
            name: "opt".into(),
            ty: Type::make_option(Type::Int),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::Equal,
            right: Box::new(Expr::Match {
                target: Box::new(Expr::Ident("opt".into())),
                arms: vec![
                    MatchArm {
                        // Deliberately use Pattern::Ident("None") instead of Pattern::Variant
                        pattern: Pattern::Ident("None".into()),
                        body: Expr::Literal(Literal::Int(7)),
                    },
                    MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: Some("Option".into()),
                            variant_name: "Some".into(),
                            fields: vec![Pattern::Ident("v".into())],
                        },
                        body: Expr::Ident("v".into()),
                    },
                ],
            }),
        }],
        body: Expr::Match {
            target: Box::new(Expr::Ident("opt".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Ident("None".into()),
                    body: Expr::Literal(Literal::Int(7)),
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: None,
                        variant_name: "Some".into(),
                        fields: vec![Pattern::Ident("v".into())],
                    },
                    body: Expr::Ident("v".into()),
                },
            ],
        },
    };
    let module = axiom_ast::Module {
        types: vec![],
        effects: vec![],
        functions: vec![func.clone()],
    };
    let res = verify_function_in_module(&func, &module);
    assert!(
        res.is_proved(),
        "expected Ident(\"None\") pattern match to be proved, got {res:?}"
    );
}

#[test]
fn result_decimal_with_enum_error_payload_proved() {
    require_z3();
    let src = r#"
        type TransferErr =
            | InsufficientFunds
            | InvalidAmount

        fn debit(balance: Decimal, amount: Decimal) -> Result<Decimal, TransferErr>
            requires {
                balance >= 0.0d,
                balance <= 1000000.0d,
                amount >= -1000000.0d,
                amount <= 1000000.0d,
            }
            ensures {
                (amount <= 0.0d) => (result == Result.Err(TransferErr.InvalidAmount)),
                (amount > 0.0d && amount > balance) => (result is Result.Err && result == Err(TransferErr.InsufficientFunds)),
                (amount > 0.0d && amount <= balance) => (result is Result.Ok && match result {
                    Ok(next) => next == balance - amount,
                    Err(_) => false,
                }),
            }
        {
            if amount <= 0.0d {
                Result.Err(TransferErr.InvalidAmount)
            } else if amount > balance {
                Err(TransferErr.InsufficientFunds)
            } else {
                Result.Ok(balance - amount)
            }
        }
    "#;
    let module = parse_module(src).expect("parse result_decimal");
    let res = verify_function_in_module(&module.functions[0], &module);
    assert!(res.is_proved(), "expected debit Proved, got {res:?}");
}

#[test]
fn option_and_result_record_invariants_enforced_with_and_without_ensures() {
    require_z3();
    let src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        type Wallet = {
            owner: Int,
            primary: Option<Account>,
        }

        fn valid_opt_account(id: Int, balance: Decimal) -> Option<Account> {
            if balance >= 0.0d {
                Some(Account { id: id, balance: balance })
            } else {
                None
            }
        }

        fn invalid_opt_account(id: Int, balance: Decimal) -> Option<Account> {
            Some(Account { id: id, balance: balance })
        }

        fn invalid_res_account(id: Int) -> Result<Account, Int> {
            Ok(Account { id: id, balance: -1.0d })
        }

        fn valid_wallet(owner: Int, balance: Decimal) -> Wallet
            ensures {
                result.owner == owner,
            }
        {
            if balance >= 0.0d {
                Wallet { owner: owner, primary: Some(Account { id: owner, balance: balance }) }
            } else {
                Wallet { owner: owner, primary: None }
            }
        }

        fn invalid_wallet(owner: Int) -> Wallet
            ensures {
                result.owner == owner,
            }
        {
            Wallet { owner: owner, primary: Some(Account { id: owner, balance: -5.0d }) }
        }
    "#;
    let module = parse_module(src).expect("parse account invariant module");
    let find = |name: &str| module.functions.iter().find(|f| f.name == name).unwrap();

    let valid_opt = verify_function_in_module(find("valid_opt_account"), &module);
    assert!(
        valid_opt.is_proved(),
        "expected valid_opt_account Proved, got {valid_opt:?}"
    );

    let (bad_opt_res, bad_opt_obs) =
        verify_function_with_obligations(find("invalid_opt_account"), &module);
    assert!(
        matches!(bad_opt_res, SmtResult::CounterExample(_)),
        "expected CounterExample for invalid_opt_account, got {bad_opt_res:?}"
    );
    assert!(
        bad_opt_obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(\"Account\") for invalid_opt_account, got {bad_opt_obs:?}"
    );

    let (bad_res_res, bad_res_obs) =
        verify_function_with_obligations(find("invalid_res_account"), &module);
    assert!(
        matches!(bad_res_res, SmtResult::CounterExample(_)),
        "expected CounterExample for invalid_res_account, got {bad_res_res:?}"
    );
    assert!(
        bad_res_obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(\"Account\") for invalid_res_account, got {bad_res_obs:?}"
    );

    let valid_wallet = verify_function_in_module(find("valid_wallet"), &module);
    assert!(
        valid_wallet.is_proved(),
        "expected valid_wallet Proved, got {valid_wallet:?}"
    );

    let (bad_wallet_res, bad_wallet_obs) =
        verify_function_with_obligations(find("invalid_wallet"), &module);
    assert!(
        matches!(bad_wallet_res, SmtResult::CounterExample(_)),
        "expected CounterExample for invalid_wallet, got {bad_wallet_res:?}"
    );
    assert!(
        bad_wallet_obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(\"Account\") for invalid_wallet, got {bad_wallet_obs:?}"
    );
}

#[test]
fn result_unit_payload_emits_unit_only_when_needed() {
    require_z3();
    let src_with_unit = r#"
        fn check_positive(x: Int) -> Result<(), Int>
            ensures {
                (x > 0) => (result == Ok(())),
                (x <= 0) => (result == Err(x)),
            }
        {
            if x > 0 {
                Ok(())
            } else {
                Err(x)
            }
        }
    "#;
    let mod_unit = parse_module(src_with_unit).expect("parse unit module");
    let query_unit =
        generate_smtlib2_with_module(&mod_unit.functions[0], Some(&mod_unit)).expect("smt2");
    assert!(
        query_unit.contains("(declare-datatype __ax_Unit ((__ax_Unit__mk)))"),
        "expected __ax_Unit declaration in query:\n{query_unit}"
    );
    let res = verify_function_in_module(&mod_unit.functions[0], &mod_unit);
    assert!(
        res.is_proved(),
        "expected check_positive Proved, got {res:?}"
    );

    // Module without Unit payloads must NOT emit __ax_Unit.
    let src_no_unit = r#"
        fn wrap_int(x: Int) -> Option<Int>
            ensures { result == Some(x) }
        {
            Some(x)
        }
    "#;
    let mod_no_unit = parse_module(src_no_unit).expect("parse no_unit module");
    let query_no_unit =
        generate_smtlib2_with_module(&mod_no_unit.functions[0], Some(&mod_no_unit)).expect("smt2");
    assert!(
        !query_no_unit.contains("__ax_Unit"),
        "unexpected __ax_Unit declaration in query:\n{query_no_unit}"
    );
}

#[test]
fn nested_option_result_proved() {
    require_z3();
    let src = r#"
        fn classify(x: Int) -> Option<Result<Int, Bool>>
            ensures {
                (x == 0) => (result == None),
                (x > 0) => (result == Some(Ok(x))),
                (x < 0) => (result == Some(Err(true))),
            }
        {
            if x == 0 {
                None
            } else if x > 0 {
                Some(Ok(x))
            } else {
                Some(Err(true))
            }
        }

        fn nested_opt(flag: Int, x: Int) -> Option<Option<Int>>
            ensures {
                (flag == 0) => (result == None),
                (flag == 1) => (result == Some(None)),
                (flag != 0 && flag != 1) => (result == Some(Some(x))),
            }
        {
            if flag == 0 {
                None
            } else if flag == 1 {
                Some(None)
            } else {
                Some(Some(x))
            }
        }
    "#;
    let module = parse_module(src).expect("parse nested module");
    for f in &module.functions {
        let res = verify_function_in_module(f, &module);
        assert!(res.is_proved(), "expected `{}` Proved, got {res:?}", f.name);
    }
}

#[test]
fn helper_calls_preserve_inlined_param_types_and_enforce_payload_invariants() {
    require_z3();
    let src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn unwrap_or(opt: Option<Int>, fallback: Int) -> Int
            ensures {
                (opt is None) => (result == fallback),
                (opt is Some) => (match opt {
                    Some(v) => result == v,
                    None => false,
                }),
            }
        {
            match opt {
                None => fallback,
                Some(v) => v,
            }
        }

        fn unwrap_res(r: Result<Int, Bool>) -> Int
            ensures {
                match r {
                    Ok(v) => result == v,
                    Err(e) => (e && result == -1) || (!e && result == 0),
                }
            }
        {
            match r {
                Ok(v) => v,
                Err(e) => if e { -1 } else { 0 },
            }
        }

        fn call_none() -> Int
            ensures { result == 42 }
        {
            unwrap_or(None, 42)
        }

        fn call_some(x: Int) -> Int
            ensures { result == x }
        {
            unwrap_or(Some(x), 42)
        }

        fn call_ok() -> Int
            ensures { result == 5 }
        {
            unwrap_res(Ok(5))
        }

        fn call_err() -> Int
            ensures { result == 0 }
        {
            unwrap_res(Err(false))
        }

        fn takes_opt_account(opt: Option<Account>) -> Decimal
            ensures { result >= 0.0d }
        {
            match opt {
                Some(a) => a.balance,
                None => 0.0d,
            }
        }

        fn bad_caller() -> Decimal
            ensures { result >= -100.0d }
        {
            takes_opt_account(Some(Account { id: 1, balance: -1.0d }))
        }
    "#;
    let module = parse_module(src).expect("parse helper module");
    let find = |name: &str| module.functions.iter().find(|f| f.name == name).unwrap();

    for ok_name in [
        "unwrap_or",
        "unwrap_res",
        "call_none",
        "call_some",
        "call_ok",
        "call_err",
        "takes_opt_account",
    ] {
        let res = verify_function_in_module(find(ok_name), &module);
        assert!(res.is_proved(), "expected `{ok_name}` Proved, got {res:?}");
    }

    let (bad_res, bad_obs) = verify_function_with_obligations(find("bad_caller"), &module);
    assert!(
        matches!(bad_res, SmtResult::CounterExample(_)),
        "expected CounterExample for bad_caller, got {bad_res:?}"
    );
    assert!(
        bad_obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(\"Account\") for bad_caller, got {bad_obs:?}"
    );
}

#[test]
fn fail_closed_unsupported_option_and_result_payloads() {
    require_z3();
    let src = r#"
        fn opt_float(x: Option<Float>) -> Bool
            ensures { result == (x is Some) }
        {
            x is Some
        }

        fn res_float(x: Result<Int, Float>) -> Bool
            ensures { result == (x is Ok) }
        {
            x is Ok
        }

        fn opt_string(x: Option<String>) -> Bool
            ensures { result == (x is Some) }
        {
            x is Some
        }

        fn res_string(x: Result<Int, String>) -> Bool
            ensures { result == (x is Ok) }
        {
            x is Ok
        }

        fn opt_list(x: Option<List<Int>>) -> Bool
            ensures { result == (x is Some) }
        {
            x is Some
        }

        fn unrelated_ok(x: Int) -> Int
            requires { x >= 0, x < 100 }
            ensures { result == x + 1 }
        {
            x + 1
        }
    "#;
    let module = parse_module(src).expect("parse fail_closed module");
    for name in ["opt_float", "res_float", "opt_string", "res_string"] {
        let f = module.functions.iter().find(|f| f.name == name).unwrap();
        let res = verify_function_in_module(f, &module);
        assert!(
            matches!(res, SmtResult::Skipped(_)),
            "expected Skipped (fail-closed) for `{name}`, got {res:?}"
        );
    }

    let opt_list_fn = module
        .functions
        .iter()
        .find(|f| f.name == "opt_list")
        .unwrap();
    let opt_list_res = verify_function_in_module(opt_list_fn, &module);
    assert!(
        opt_list_res.is_proved(),
        "expected opt_list (Option<List<Int>>) Proved, got {opt_list_res:?}"
    );

    let ok_fn = module
        .functions
        .iter()
        .find(|f| f.name == "unrelated_ok")
        .unwrap();
    let ok_res = verify_function_in_module(ok_fn, &module);
    assert!(
        ok_res.is_proved(),
        "expected unrelated_ok Proved, got {ok_res:?}"
    );
}

#[test]
fn user_enum_variants_are_not_shadowed_by_builtins() {
    require_z3();
    let src = r#"
        type MyOutcome =
            | None
            | Ok(value: Int)
            | Err(flag: Bool)

        fn score(o: MyOutcome) -> Int
            ensures {
                match o {
                    MyOutcome.None => result == 0,
                    MyOutcome.Ok(v) => result == v,
                    MyOutcome.Err(b) => (b && result == -1) || (!b && result == -2),
                }
            }
        {
            match o {
                MyOutcome.None => 0,
                MyOutcome.Ok(v) => v,
                MyOutcome.Err(b) => if b { -1 } else { -2 },
            }
        }
    "#;
    let module = parse_module(src).expect("parse user enum module");
    let res = verify_function_in_module(&module.functions[0], &module);
    assert!(res.is_proved(), "expected score Proved, got {res:?}");
}

#[test]
fn mutation_strength_constant_none_replacement() {
    require_z3();
    let src = r#"
        fn strong_opt(x: Int) -> Option<Int>
            requires { x >= 0 }
            ensures {
                (x == 0) => (result is None),
                (x > 0) => (result == Some(x)),
            }
        {
            if x == 0 { None } else { Some(x) }
        }

        fn weak_opt(x: Int) -> Option<Int>
            ensures {
                result is Some || result is None,
            }
        {
            if x == 0 { None } else { Some(x) }
        }
    "#;
    let module = parse_module(src).expect("parse mutation module");
    let find = |name: &str| module.functions.iter().find(|f| f.name == name).unwrap();

    let strong_rep = check_contract_strength(find("strong_opt"), &module);
    assert_eq!(
        strong_rep.status,
        FalsificationStatus::Strong,
        "expected strong_opt Strong, got {strong_rep:?}"
    );

    let weak_rep = check_contract_strength(find("weak_opt"), &module);
    assert_eq!(
        weak_rep.status,
        FalsificationStatus::WeakContract,
        "expected weak_opt WeakContract, got {weak_rep:?}"
    );
    assert!(
        weak_rep
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "constant None replacement"),
        "expected surviving 'constant None replacement' mutant, got {weak_rep:?}"
    );
}

#[test]
fn option_result_demo_example_all_proved_and_strong() {
    require_z3();
    let demo_src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/option_result_demo.ax"
    ))
    .expect("read examples/option_result_demo.ax");
    let module = parse_module(&demo_src).expect("parse examples/option_result_demo.ax");
    assert!(!module.functions.is_empty());

    for func in &module.functions {
        let res = verify_function_in_module(func, &module);
        assert!(
            res.is_proved(),
            "demo function `{}` should be Proved, got {res:?}",
            func.name
        );
        let strength = check_contract_strength(func, &module);
        assert_eq!(
            strength.status,
            FalsificationStatus::Strong,
            "demo function `{}` should be Strong, got {strength:?}",
            func.name
        );
    }
}
