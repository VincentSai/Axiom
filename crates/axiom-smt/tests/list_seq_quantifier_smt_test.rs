use axiom_parser::parse_module;
use axiom_smt::z3_solver::{run_z3_query, Z3Result};
use axiom_smt::{
    check_contract_strength, find_z3_executable, generate_bounded_seq_precondition_witness_queries,
    generate_bounded_seq_refutation_queries, generate_smtlib2_with_module,
    generate_structured_requires_well_formedness_smtlib2, generate_structured_smtlib2_with_module,
    verify_function_in_module, verify_function_with_obligations, weaken_query_to_qf_premises,
    FalsificationStatus, ObligationKind, ObligationOutcome, SmtResult,
};

fn require_z3() {
    assert!(
        find_z3_executable().is_some(),
        "Z3 executable is required for list_seq_quantifier_smt_test"
    );
}

#[test]
fn first_element_proved_with_requires_and_fails_oob_without() {
    require_z3();
    let src = r#"
        fn first_element(xs: List<Int>) -> Int
            requires { len(xs) > 0 }
            ensures { result == xs[0] }
        {
            xs[0]
        }
    "#;
    let module = parse_module(src).expect("parse first_element");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(res.is_proved(), "expected Proved, got {res:?}, obs={obs:?}");

    let bad_src = r#"
        fn first_element_unchecked(xs: List<Int>) -> Int
            ensures { result == result }
        {
            xs[0]
        }
    "#;
    let bad_mod = parse_module(bad_src).expect("parse first_element_unchecked");
    let (bad_res, bad_obs) = verify_function_with_obligations(&bad_mod.functions[0], &bad_mod);
    assert!(
        matches!(bad_res, SmtResult::CounterExample(_)),
        "expected CounterExample for unchecked index, got {bad_res:?}"
    );
    assert!(
        bad_obs
            .iter()
            .any(|ob| ob.kind == ObligationKind::IndexOutOfBounds
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
        "expected failed IndexOutOfBounds obligation, got {bad_obs:?}"
    );
}

#[test]
fn safe_get_option_bounds_proved() {
    require_z3();
    let src = r#"
        fn safe_get(xs: List<Int>, i: Int) -> Option<Int>
            ensures {
                (i < 0 || i >= xs.len()) => (result is None),
                (i >= 0 && i < xs.len()) => (result is Some && match result {
                    Some(v) => v == xs[i],
                    None => false,
                }),
            }
        {
            if i >= 0 && i < xs.len() {
                Some(xs[i])
            } else {
                None
            }
        }
    "#;
    let module = parse_module(src).expect("parse safe_get");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(res.is_proved(), "expected Proved, got {res:?}, obs={obs:?}");
}

#[test]
fn push_nonneg_quantifier_postconditions_proved() {
    require_z3();
    let src = r#"
        fn push_nonneg(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
                forall i in 0..len(xs) { xs[i] >= 0 },
                v >= 0,
            }
            ensures {
                len(result) == len(xs) + 1,
                result[len(xs)] == v,
                forall i in 0..len(xs) { result[i] == xs[i] },
                forall i in 0..len(result) { result[i] >= 0 },
            }
        {
            push(xs, v)
        }
    "#;
    let module = parse_module(src).expect("parse push_nonneg");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(res.is_proved(), "expected Proved, got {res:?}, obs={obs:?}");
}

#[test]
fn concat_length_and_element_preservation_proved() {
    require_z3();
    let src = r#"
        fn join_lists(a: List<Int>, b: List<Int>) -> List<Int>
            requires {
                len(a) < 1000000,
                len(b) < 1000000,
            }
            ensures {
                len(result) == len(a) + len(b),
                forall i in 0..len(a) { result[i] == a[i] },
                forall j in 0..len(b) { result[len(a) + j] == b[j] },
            }
        {
            concat(a, b)
        }
    "#;
    let module = parse_module(src).expect("parse join_lists");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(res.is_proved(), "expected Proved, got {res:?}, obs={obs:?}");
}

#[test]
fn off_by_one_inside_forall_fails_index_out_of_bounds() {
    require_z3();
    let src = r#"
        fn off_by_one(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            forall i in 0..len(xs) { xs[i + 1] >= 0 }
        }
    "#;
    let module = parse_module(src).expect("parse off_by_one");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for off-by-one in forall, got {res:?}"
    );
    assert!(
        obs.iter()
            .any(|ob| ob.kind == ObligationKind::IndexOutOfBounds
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
        "expected failed IndexOutOfBounds obligation, got {obs:?}"
    );
}

#[test]
fn exists_witness_after_push_proved() {
    require_z3();
    let src = r#"
        fn append_and_contains(xs: List<Int>, target: Int) -> Bool
            requires { len(xs) < 1000000 }
            ensures { result == true }
        {
            let ys = push(xs, target);
            exists i in 0..len(ys) { ys[i] == target }
        }
    "#;
    let module = parse_module(src).expect("parse append_and_contains");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(res.is_proved(), "expected Proved, got {res:?}, obs={obs:?}");
}

#[test]
fn list_of_record_with_invariants_enforced() {
    require_z3();
    let src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn all_nonneg(accounts: List<Account>) -> Bool
            ensures { result == true }
        {
            forall i in 0..len(accounts) { accounts[i].balance >= 0.0d }
        }

        fn get_balance(accounts: List<Account>, i: Int) -> Decimal
            requires { i >= 0 && i < len(accounts) }
            ensures {
                result == accounts[i].balance,
                result >= 0.0d,
            }
        {
            accounts[i].balance
        }

        fn consume_accounts(accounts: List<Account>) -> Int
            ensures { result == len(accounts) }
        {
            len(accounts)
        }
    "#;
    let module = parse_module(src).expect("parse list_of_record module");
    for f in &module.functions {
        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }

    // Returning a list containing a Record violating its invariant must fail with TypeInvariant("Account").
    let bad_ret_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn bad_accounts() -> List<Account> {
            [Account { id: 1, balance: -1.0d }]
        }
    "#;
    let bad_ret_mod = parse_module(bad_ret_src).expect("parse bad_accounts");
    let (res, obs) = verify_function_with_obligations(&bad_ret_mod.functions[0], &bad_ret_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for negative balance in List<Account>, got {res:?}"
    );
    assert!(
        obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(Account) obligation, got {obs:?}"
    );

    // Passing a list literal violating Account invariant to a callee must fail with TypeInvariant("Account").
    let bad_call_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn count_accounts(accounts: List<Account>) -> Int
            ensures { result == len(accounts) }
        {
            len(accounts)
        }

        fn caller() -> Int
            ensures { result == 1 }
        {
            count_accounts([Account { id: 1, balance: -1.0d }])
        }
    "#;
    let bad_call_mod = parse_module(bad_call_src).expect("parse bad_call_mod");
    let caller = bad_call_mod
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .unwrap();
    let (res, obs) = verify_function_with_obligations(caller, &bad_call_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for bad Account at call site, got {res:?}"
    );
    assert!(
        obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(Account) obligation at call site, got {obs:?}"
    );
}

#[test]
fn empty_list_option_list_and_nested_list_proved() {
    require_z3();
    let src = r#"
        fn empty_ints() -> List<Int>
            ensures {
                result == [],
                len(result) == 0,
            }
        {
            []
        }

        fn option_pair(x: Int) -> List<Option<Int>>
            ensures {
                result == [None, Some(x)],
                len(result) == 2,
                result[0] is None,
                result[1] == Some(x),
            }
        {
            [None, Some(x)]
        }

        fn first_cell(matrix: List<List<Int>>) -> Int
            requires {
                len(matrix) > 0,
                len(matrix[0]) > 0,
            }
            ensures { result == matrix[0][0] }
        {
            matrix[0][0]
        }
    "#;
    let module = parse_module(src).expect("parse nested/option list module");
    for f in &module.functions {
        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }
}

#[test]
fn unsupported_list_element_types_fail_closed_as_skipped() {
    require_z3();
    let cases = [
        (
            "list_float",
            r#"
                fn id_floats(xs: List<Float>) -> List<Float>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
        (
            "list_string",
            r#"
                fn id_strings(xs: List<String>) -> List<String>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
        (
            "list_wildcard",
            r#"
                fn id_wild(xs: List<_>) -> List<_>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
        (
            "list_unknown",
            r#"
                fn id_unknown(xs: List<NoSuchType>) -> List<NoSuchType>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
    ];

    for (name, src) in cases {
        let module = parse_module(src).unwrap_or_else(|e| panic!("parse {name}: {e:?}"));
        let func = &module.functions[0];
        let query_res = generate_smtlib2_with_module(func, Some(&module));
        if name != "list_float" {
            assert!(
                query_res.is_err(),
                "expected SMT encoding Err for {name}, got {query_res:?}"
            );
        }
        let res = verify_function_in_module(func, &module);
        assert!(
            matches!(res, SmtResult::Skipped(_)),
            "expected SmtResult::Skipped for {name}, got {res:?}"
        );
    }
}

#[test]
fn negative_list_length_precondition_is_vacuous() {
    require_z3();
    let src = r#"
        fn impossible(xs: List<Int>) -> Int
            requires { len(xs) < 0 }
            ensures { result == 42 }
        {
            0
        }
    "#;
    let module = parse_module(src).expect("parse impossible");
    let res = verify_function_in_module(&module.functions[0], &module);
    assert!(
        matches!(res, SmtResult::VacuousContract { .. }),
        "expected VacuousContract for len(xs) < 0, got {res:?}"
    );
}

#[test]
fn empty_list_mutant_catches_weak_contract() {
    require_z3();
    let src = r#"
        fn wrap_one(x: Int) -> List<Int>
            ensures { len(result) >= 0 }
        {
            [x]
        }
    "#;
    let module = parse_module(src).expect("parse wrap_one");
    let report = check_contract_strength(&module.functions[0], &module);
    assert_eq!(
        report.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract, got {report:?}"
    );
    assert!(
        report
            .surviving_mutants
            .iter()
            .any(|m| m.mutation == "constant empty list replacement"),
        "expected constant empty list replacement mutant to survive, got {report:?}"
    );
}

#[test]
fn list_quantifier_demo_example_all_proved_and_strong() {
    require_z3();
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/list_quantifier_demo.ax"
    ))
    .expect("read examples/list_quantifier_demo.ax");
    let module = parse_module(&src).expect("parse examples/list_quantifier_demo.ax");
    assert!(!module.functions.is_empty());
    for func in &module.functions {
        let (res, obs) = verify_function_with_obligations(func, &module);
        assert!(
            res.is_proved(),
            "expected `{}` in list_quantifier_demo.ax Proved, got {res:?}, obs={obs:?}",
            func.name
        );
        let fals = check_contract_strength(func, &module);
        assert_eq!(
            fals.status,
            FalsificationStatus::Strong,
            "expected `{}` in list_quantifier_demo.ax Strong, got {fals:?}",
            func.name
        );
        assert_eq!(
            fals.mutants_tested + fals.mutants_equivalent,
            fals.mutants_total_generated,
            "expected `{}` to have complete untruncated mutant coverage, got {fals:?}",
            func.name
        );
    }
}

#[test]
fn push_nonneg_buggy_mutant_found_by_bounded_seq_witness() {
    require_z3();
    let src = r#"
        fn push_nonneg_buggy(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
                forall i in 0..len(xs) { xs[i] >= 0 },
                v >= 0,
            }
            ensures {
                len(result) == len(xs) + 1,
                result[len(xs)] == v,
                forall i in 0..len(xs) { result[i] == xs[i] },
                forall i in 0..len(result) { result[i] >= 0 },
            }
        {
            push(xs, 0)
        }
    "#;
    let module = parse_module(src).expect("parse push_nonneg_buggy");
    let (res, _obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for push(xs, 0) via bounded-Seq witness fallback, got {res:?}"
    );
}

#[test]
fn option_and_result_of_list_int_proved() {
    require_z3();
    let src = r#"
        fn wrap_opt_list(xs: List<Int>) -> Option<List<Int>>
            ensures {
                result is Some,
                match result {
                    Some(inner) => len(inner) == len(xs) && inner == xs,
                    None => false,
                },
            }
        {
            Option.Some(xs)
        }

        fn head_from_opt_list(opt: Option<List<Int>>) -> Int
            ensures {
                (opt is None) => result == 0,
                match opt {
                    Some(xs) => (len(xs) > 0 => result == xs[0]) && (len(xs) == 0 => result == 0),
                    None => result == 0,
                },
            }
        {
            match opt {
                Some(xs) => if len(xs) > 0 { xs[0] } else { 0 },
                None => 0,
            }
        }

        fn opt_empty_list() -> Option<List<Int>>
            ensures {
                result == Option.Some([]),
                match result {
                    Some(xs) => len(xs) == 0,
                    None => false,
                },
            }
        {
            Option.Some([])
        }

        fn wrap_res_list(xs: List<Int>, ok: Bool) -> Result<List<Int>, Int>
            ensures {
                ok => (result is Ok && result == Result.Ok(xs)),
                (!ok) => (result is Err && result == Result.Err(-1)),
            }
        {
            if ok {
                Result.Ok(xs)
            } else {
                Result.Err(-1)
            }
        }

        fn res_list_len(r: Result<List<Int>, Int>) -> Int
            ensures {
                match r {
                    Ok(xs) => result == len(xs),
                    Err(e) => result == e,
                },
            }
        {
            match r {
                Ok(xs) => len(xs),
                Err(e) => e,
            }
        }
    "#;
    let module = parse_module(src).expect("parse option_and_result_of_list_int");
    for f in &module.functions {
        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }
}

#[test]
fn option_of_list_record_enforces_invariants() {
    require_z3();
    let valid_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn all_opt_accounts_nonneg(opt: Option<List<Account>>) -> Bool
            ensures { result == true }
        {
            match opt {
                Some(accounts) => forall i in 0..len(accounts) { accounts[i].balance >= 0.0d },
                None => true,
            }
        }

        fn wrap_valid_accounts(accounts: List<Account>) -> Option<List<Account>>
            ensures {
                result is Some,
                result == Option.Some(accounts),
            }
        {
            Option.Some(accounts)
        }

        fn make_valid_opt_account(id: Int) -> Option<List<Account>>
            ensures { result is Some }
        {
            Option.Some([Account { id: id, balance: 10.0d }])
        }
    "#;
    let valid_mod = parse_module(valid_src).expect("parse valid option list Account");
    for f in &valid_mod.functions {
        let (res, obs) = verify_function_with_obligations(f, &valid_mod);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }

    let bad_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn make_bad_opt_account() -> Option<List<Account>> {
            Option.Some([Account { id: 1, balance: -1.0d }])
        }
    "#;
    let bad_mod = parse_module(bad_src).expect("parse bad option list Account");
    let (res, obs) = verify_function_with_obligations(&bad_mod.functions[0], &bad_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for negative Account balance in Option<List<Account>>, got {res:?}"
    );
    assert!(
        obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(Account) obligation, got {obs:?}"
    );

    let bad_res_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn make_bad_res_account() -> Result<List<Account>, Int> {
            Result.Ok([Account { id: 1, balance: -2.0d }])
        }
    "#;
    let bad_res_mod = parse_module(bad_res_src).expect("parse bad result list Account");
    let (res, obs) = verify_function_with_obligations(&bad_res_mod.functions[0], &bad_res_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for negative Account balance in Result<List<Account>, Int>, got {res:?}"
    );
    assert!(
        obs.iter().any(
            |ob| ob.kind == ObligationKind::TypeInvariant("Account".into())
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })
        ),
        "expected failed TypeInvariant(Account) obligation, got {obs:?}"
    );
}

#[test]
fn unsupported_option_and_result_of_list_fail_closed_as_skipped() {
    require_z3();
    let cases = [
        (
            "opt_list_float",
            r#"
                fn id_opt_floats(x: Option<List<Float>>) -> Option<List<Float>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "opt_list_string",
            r#"
                fn id_opt_strings(x: Option<List<String>>) -> Option<List<String>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "res_list_float_int",
            r#"
                fn id_res_floats(x: Result<List<Float>, Int>) -> Result<List<Float>, Int>
                    ensures { result == x }
                { x }
            "#,
        ),
    ];

    for (name, src) in cases {
        let module = parse_module(src).unwrap_or_else(|e| panic!("parse {name}: {e:?}"));
        let func = &module.functions[0];
        if name == "opt_list_string" {
            assert!(
                generate_smtlib2_with_module(func, Some(&module)).is_err(),
                "expected SMT encoding Err for {name}"
            );
        }
        let res = verify_function_in_module(func, &module);
        assert!(
            matches!(res, SmtResult::Skipped(_)),
            "expected SmtResult::Skipped for {name}, got {res:?}"
        );
    }
}

#[test]
fn bidirectional_let_propagation_proved_and_ambiguous_skipped() {
    require_z3();
    let valid_src = r#"
        fn let_empty_return() -> List<Int>
            ensures { result == [], len(result) == 0 }
        {
            let xs = [];
            xs
        }

        fn let_none_return() -> Option<Int>
            ensures { result is None }
        {
            let x = Option.None;
            x
        }

        fn let_empty_then_push() -> List<Int>
            ensures { len(result) == 1, result[0] == 7 }
        {
            let xs = [];
            push(xs, 7)
        }

        fn let_empty_in_option_some() -> Option<List<Int>>
            ensures { result == Option.Some([]) }
        {
            let xs = [];
            Option.Some(xs)
        }

        fn let_ok_return() -> Result<Int, Int>
            ensures { result == Result.Ok(42) }
        {
            let r = Result.Ok(42);
            r
        }

        fn let_empty_chained_push() -> List<Int>
            ensures { len(result) == 1, result[0] == 3 }
        {
            let xs = [];
            let ys = xs;
            push(ys, 3)
        }
    "#;
    let valid_mod = parse_module(valid_src).expect("parse bidirectional let valid");
    for f in &valid_mod.functions {
        let (res, obs) = verify_function_with_obligations(f, &valid_mod);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }

    let ambiguous_cases = [
        (
            "ambiguous_empty_list",
            r#"
                fn ambig_list() -> Int
                    ensures { result == 0 }
                {
                    let xs = [];
                    0
                }
            "#,
        ),
        (
            "ambiguous_option_none",
            r#"
                fn ambig_none() -> Int
                    ensures { result == 0 }
                {
                    let x = Option.None;
                    0
                }
            "#,
        ),
        (
            "ambiguous_empty_len",
            r#"
                fn ambig_len() -> Int
                    ensures { result == 0 }
                {
                    let xs = [];
                    len(xs)
                }
            "#,
        ),
    ];
    for (name, src) in ambiguous_cases {
        let module = parse_module(src).unwrap_or_else(|e| panic!("parse {name}: {e:?}"));
        let res = verify_function_in_module(&module.functions[0], &module);
        assert!(
            matches!(res, SmtResult::Skipped(_)),
            "expected fail-closed Skipped for {name}, got {res:?}"
        );
    }
}

#[test]
fn bounded_seq_precondition_witness_proves_nested_list_and_mixed_lengths_sat() {
    let z3 = find_z3_executable().expect("Z3 executable is required");

    let nested_src = r#"
        fn first_cell(matrix: List<List<Int>>) -> Int
            requires {
                len(matrix) > 0,
                len(matrix[0]) > 0,
            }
            ensures { result == matrix[0][0] }
        {
            matrix[0][0]
        }
    "#;
    let nested_mod = parse_module(nested_src).expect("parse nested_src");
    let nested_queries = generate_bounded_seq_precondition_witness_queries(
        &nested_mod.functions[0],
        Some(&nested_mod),
        2,
    )
    .expect("generate witness queries for first_cell");
    assert!(
        !nested_queries.is_empty(),
        "first_cell should produce witness queries"
    );
    for q in &nested_queries {
        assert!(
            !q.contains("(forall "),
            "witness query for first_cell must be quantifier-free, got:\n{q}"
        );
    }
    let nested_sat_query = nested_queries
        .iter()
        .find(|q| matches!(run_z3_query(&z3, q), Ok(Z3Result::Sat(_))))
        .expect("expected at least one ground witness query for first_cell to return Sat");
    assert!(
        !nested_sat_query.contains("seq.nth"),
        "winning ground witness query for first_cell must fold seq.nth, got:\n{nested_sat_query}"
    );
    assert!(
        nested_queries[0] == *nested_sat_query,
        "richest non-empty witness query should succeed first, got:\n{}",
        nested_queries[0]
    );

    let mixed_src = r#"
        fn mixed_lens(a: List<Int>, b: List<Int>) -> Int
            requires {
                len(a) == 0,
                len(b) == 2,
            }
            ensures { result == len(b) }
        {
            len(b)
        }
    "#;
    let mixed_mod = parse_module(mixed_src).expect("parse mixed_src");
    let mixed_queries = generate_bounded_seq_precondition_witness_queries(
        &mixed_mod.functions[0],
        Some(&mixed_mod),
        2,
    )
    .expect("generate witness queries for mixed_lens");
    assert!(!mixed_queries.is_empty());
    for q in &mixed_queries {
        assert!(
            !q.contains("(forall "),
            "witness query for mixed_lens must be quantifier-free, got:\n{q}"
        );
    }
    let mixed_sat = mixed_queries
        .iter()
        .any(|q| matches!(run_z3_query(&z3, q), Ok(Z3Result::Sat(_))));
    assert!(
        mixed_sat,
        "expected at least one ground witness query for mixed_lens to return Sat"
    );
}

#[test]
fn bounded_seq_precondition_witness_respects_record_element_invariants() {
    let z3 = find_z3_executable().expect("Z3 executable is required");
    let src = r#"
        type Acc = {
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn bad_acc_req(xs: List<Acc>) -> Int
            requires {
                len(xs) > 0,
                xs[0].balance < 0.0d,
            }
            ensures { result == 0 }
        {
            0
        }
    "#;
    let module = parse_module(src).expect("parse bad_acc_req");
    let queries =
        generate_bounded_seq_precondition_witness_queries(&module.functions[0], Some(&module), 2)
            .expect("generate witness queries for bad_acc_req");
    assert!(!queries.is_empty());
    for q in &queries {
        assert!(
            !q.contains("(forall "),
            "witness query for bad_acc_req must be quantifier-free, got:\n{q}"
        );
        let q_res = run_z3_query(&z3, q).expect("run Z3 on bad_acc_req witness query");
        assert!(
            matches!(q_res, Z3Result::Unsat),
            "expected Unsat for witness query violating Acc element invariant, got {q_res:?}\n{q}"
        );
    }

    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(
        matches!(res, SmtResult::VacuousContract { .. }),
        "expected VacuousContract for bad_acc_req, got {res:?}, obs={obs:?}"
    );
}

#[test]
fn vacuous_nested_list_precondition_still_rejected() {
    require_z3();
    let src = r#"
        fn impossible_matrix(matrix: List<List<Int>>) -> Int
            requires {
                len(matrix) > 0,
                len(matrix) == 0,
            }
            ensures { result == 0 }
        {
            0
        }
    "#;
    let module = parse_module(src).expect("parse impossible_matrix");
    let (res, obs) = verify_function_with_obligations(&module.functions[0], &module);
    assert!(
        matches!(res, SmtResult::VacuousContract { .. }),
        "expected VacuousContract for impossible_matrix, got {res:?}, obs={obs:?}"
    );
}

#[test]
fn bounded_seq_precondition_witness_folds_symbolic_nested_indexing() {
    let z3 = find_z3_executable().expect("Z3 executable is required");
    let src = r#"
        fn nested_cell(matrix: List<List<Int>>, r: Int, c: Int) -> Int
            requires {
                r >= 0,
                r < len(matrix),
                c >= 0,
                c < len(matrix[r]),
            }
            ensures { result == matrix[r][c] }
        {
            matrix[r][c]
        }

        fn nested_cell_pos(matrix: List<List<Int>>, r: Int, c: Int) -> Int
            requires {
                r >= 0,
                r < len(matrix),
                c >= 0,
                c < len(matrix[r]),
                matrix[r][c] > 0,
            }
            ensures { result > 0 }
        {
            matrix[r][c]
        }
    "#;
    let module = parse_module(src).expect("parse symbolic nested indexing module");
    for f in &module.functions {
        let queries = generate_bounded_seq_precondition_witness_queries(f, Some(&module), 2)
            .unwrap_or_else(|e| panic!("generate witness queries for `{}`: {e}", f.name));
        assert!(
            !queries.is_empty(),
            "expected witness queries for `{}`",
            f.name
        );
        for q in &queries {
            assert!(
                !q.contains("(forall "),
                "witness query for `{}` must be quantifier-free, got:\n{q}",
                f.name
            );
        }
        let q0 = &queries[0];
        assert!(
            !q0.contains("seq.nth") && !q0.contains("seq.len"),
            "first witness query for `{}` must fold symbolic seq.nth/seq.len, got:\n{q0}",
            f.name
        );
        let q0_res = run_z3_query(&z3, q0).expect("run Z3 on first witness query");
        assert!(
            matches!(q0_res, Z3Result::Sat(_)),
            "expected Sat on first witness query for `{}`, got {q0_res:?}\n{q0}",
            f.name
        );

        let (res, obs) = verify_function_with_obligations(f, &module);
        assert!(
            res.is_proved(),
            "expected `{}` Proved, got {res:?}, obs={obs:?}",
            f.name
        );
    }

    let vac_src = r#"
        fn vacuous_nested_cell(matrix: List<List<Int>>, r: Int, c: Int) -> Int
            requires {
                r >= 0,
                r < len(matrix),
                c >= 0,
                c < len(matrix[r]),
                matrix[r][c] > 0,
                matrix[r][c] < 0,
            }
            ensures { result == 0 }
        {
            0
        }
    "#;
    let vac_mod = parse_module(vac_src).expect("parse vacuous symbolic nested module");
    let (vac_res, vac_obs) = verify_function_with_obligations(&vac_mod.functions[0], &vac_mod);
    assert!(
        matches!(vac_res, SmtResult::VacuousContract { .. }),
        "expected VacuousContract for vacuous_nested_cell, got {vac_res:?}, obs={vac_obs:?}"
    );
}

#[test]
fn record_return_list_field_emits_seq_indexing_lemma_and_proves() {
    require_z3();
    let src = r#"
        type Packet = {
            tag: Int,
            items: List<Int>,
        } invariant {
            tag >= 0,
            len(items) < 1000000,
        }

        fn append_packet_item(pkt: Packet, v: Int) -> Packet
            requires {
                pkt.tag >= 0,
                len(pkt.items) < 999999,
            }
            ensures {
                result.tag == pkt.tag,
                len(result.items) == len(pkt.items) + 1,
                result.items[len(pkt.items)] == v,
                result != pkt,
            }
        {
            Packet { tag: pkt.tag, items: push(pkt.items, v) }
        }
    "#;
    let module = parse_module(src).expect("parse append_packet_item module");
    let func = &module.functions[0];
    let structured = generate_structured_smtlib2_with_module(func, Some(&module))
        .expect("generate structured query for append_packet_item");
    assert!(
        structured
            .preamble
            .contains("(= (seq.len result_items) (+ (seq.len pkt_items) 1))"),
        "expected ground seq.len lemma for result_items in preamble, got:\n{}",
        structured.preamble
    );
    assert!(
        structured.preamble.contains("(seq.nth result_items "),
        "expected Seq indexing lemma for result_items in preamble, got:\n{}",
        structured.preamble
    );
    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        res.is_proved(),
        "expected append_packet_item Proved, got {res:?}, obs={obs:?}"
    );

    let push_res_src = r#"
        fn push_res_list(r: Result<List<Int>, Int>, v: Int) -> Result<List<Int>, Int>
            requires {
                match r {
                    Ok(xs) => len(xs) < 1000000,
                    Err(_) => true,
                },
            }
            ensures {
                match r {
                    Ok(xs) => result is Ok && match result {
                        Ok(ys) => len(ys) == len(xs) + 1 && ys[len(xs)] == v,
                        Err(_) => false,
                    },
                    Err(e) => result == Result.Err(e),
                },
            }
        {
            match r {
                Ok(xs) => Result.Ok(push(xs, v)),
                Err(e) => Result.Err(e),
            }
        }
    "#;
    let push_res_mod = parse_module(push_res_src).expect("parse push_res_list module");
    let push_res_fn = &push_res_mod.functions[0];
    let push_res_structured =
        generate_structured_smtlib2_with_module(push_res_fn, Some(&push_res_mod))
            .expect("generate structured query for push_res_list");
    assert!(
        push_res_structured
            .preamble
            .contains("(= (seq.len (__ax_Res____ax_List__Int__end__sep__Int__end__Ok__f0 result)) (+ (seq.len (__ax_Res____ax_List__Int__end__sep__Int__end__Ok__f0 r)) 1))"),
        "expected ground seq.len lemma for push_res_list in preamble, got:\n{}",
        push_res_structured.preamble
    );
    let (pr_res, pr_obs) = verify_function_with_obligations(push_res_fn, &push_res_mod);
    assert!(
        pr_res.is_proved(),
        "expected push_res_list Proved, got {pr_res:?}, obs={pr_obs:?}"
    );
}

#[test]
fn bounded_seq_refutation_unrolls_nested_quantifier_oob_quantifier_free() {
    let z3 = find_z3_executable().expect("Z3 executable is required");
    let src = r#"
        fn unguarded_nested_forall(matrix: List<List<Int>>) -> Bool
            ensures { result == result }
        {
            forall r in 0..len(matrix) {
                forall c in 0..len(matrix) { matrix[r][c] >= 0 }
            }
        }
    "#;
    let module = parse_module(src).expect("parse unguarded_nested_forall module");
    let func = &module.functions[0];
    let structured = generate_structured_smtlib2_with_module(func, Some(&module))
        .expect("generate structured query for unguarded_nested_forall");
    let ob = structured
        .obligations
        .iter()
        .find(|ob| {
            ob.kind == ObligationKind::IndexOutOfBounds && ob.smt_expr.contains("(seq.nth matrix")
        })
        .expect("expected nested IndexOutOfBounds obligation referencing (seq.nth matrix ...)");

    let queries = generate_bounded_seq_refutation_queries(
        func,
        Some(&module),
        &structured,
        &ob.id,
        &ob.smt_expr,
        2,
    )
    .expect("generate bounded-Seq refutation queries");
    assert!(!queries.is_empty(), "expected refutation queries");

    let mut found_sat = false;
    for q in &queries {
        assert!(
            !q.contains("(forall ") && !q.contains("(exists "),
            "refutation query must be quantifier-free, got:\n{q}"
        );
        if !found_sat && matches!(run_z3_query(&z3, q), Ok(Z3Result::Sat(_))) {
            found_sat = true;
        }
    }
    assert!(
        found_sat,
        "expected at least one quantifier-free refutation query to return Sat"
    );

    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for unguarded_nested_forall, got {res:?}, obs={obs:?}"
    );
    assert!(
        obs.iter()
            .any(|o| o.kind == ObligationKind::IndexOutOfBounds
                && matches!(o.outcome, ObligationOutcome::Failed { .. })),
        "expected failed IndexOutOfBounds obligation, got {obs:?}"
    );
}

#[test]
fn seq_indexing_lemma_emitted_for_if_and_bare_ok_push() {
    require_z3();
    let src = r#"
        type RegisterError =
            | CapacityFull
            | InvalidId
            | InvalidBalance

        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0d,
            balance <= 1000000000.0d,
        }

        ghost fn push_indexing_identity(xs: List<Account>, acc: Account) -> Bool {
            forall i in 0..len(push(xs, acc)) {
                if i < len(xs) {
                    push(xs, acc)[i] == xs[i]
                } else {
                    push(xs, acc)[i] == acc
                }
            }
        }

        fn register_account(accounts: List<Account>, new_id: Int, init_balance: Decimal, max_len: Int) -> Result<List<Account>, RegisterError>
            requires {
                len(accounts) < 1000000,
                max_len >= 0,
                max_len <= 1000000,
                (new_id > 0 && init_balance >= 0.0d && init_balance <= 1000000000.0d) => push_indexing_identity(accounts, Account { id: new_id, balance: init_balance }),
            }
            ensures {
                (len(accounts) >= max_len) => (result == Err(RegisterError.CapacityFull)),
                (len(accounts) < max_len && new_id <= 0) => (result == Err(RegisterError.InvalidId)),
                (len(accounts) < max_len && new_id > 0 && (init_balance < 0.0d || init_balance > 1000000000.0d)) => (result == Err(RegisterError.InvalidBalance)),
                (len(accounts) < max_len && new_id > 0 && init_balance >= 0.0d && init_balance <= 1000000000.0d) => (result is Ok && match result {
                    Ok(updated) => len(updated) == len(accounts) + 1 && updated[len(accounts)].id == new_id && updated[len(accounts)].balance == init_balance && (forall i in 0..len(accounts) { updated[i] == accounts[i] }),
                    Err(_) => false,
                }),
            }
        {
            if len(accounts) >= max_len {
                Err(RegisterError.CapacityFull)
            } else if new_id <= 0 {
                Err(RegisterError.InvalidId)
            } else if init_balance < 0.0d || init_balance > 1000000000.0d {
                Err(RegisterError.InvalidBalance)
            } else {
                Ok(push(accounts, Account { id: new_id, balance: init_balance }))
            }
        }
    "#;
    let module = parse_module(src).expect("parse register_account module");
    let func = module
        .functions
        .iter()
        .find(|f| f.name == "register_account")
        .unwrap();
    let structured = generate_structured_smtlib2_with_module(func, Some(&module))
        .expect("generate structured query for register_account");
    assert!(
        structured.preamble.contains(
            "(= (seq.len (__ax_Res____ax_List__Account__end__sep__RegisterError__end__Ok__f0 result)) (+ (seq.len accounts) 1))"
        ),
        "expected guarded seq.len lemma for bare Ok(push(...)) inside if/else, got preamble:\n{}",
        structured.preamble
    );
    assert!(
        structured.preamble.contains(
            "(seq.nth (__ax_Res____ax_List__Account__end__sep__RegisterError__end__Ok__f0 result)"
        ),
        "expected guarded seq.nth lemma for bare Ok(push(...)) inside if/else, got preamble:\n{}",
        structured.preamble
    );

    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        res.is_proved(),
        "expected register_account Proved, got {res:?}, obs={obs:?}"
    );
    let mod_res = verify_function_in_module(func, &module);
    assert!(
        mod_res.is_proved(),
        "expected verify_function_in_module(register_account) Proved, got {mod_res:?}"
    );
}

#[test]
fn seq_indexing_lemma_emitted_for_direct_list_if_branches() {
    require_z3();
    let src = r#"
        fn push_choice(xs: List<Int>, pick_one: Bool) -> List<Int>
            requires {
                len(xs) < 1000000,
            }
            ensures {
                len(result) == len(xs) + 1,
                pick_one => result[len(xs)] == 1,
                (!pick_one) => result[len(xs)] == 2,
                forall i in 0..len(xs) { result[i] == xs[i] },
            }
        {
            if pick_one { push(xs, 1) } else { push(xs, 2) }
        }
    "#;
    let module = parse_module(src).expect("parse push_choice module");
    let func = &module.functions[0];
    let structured = generate_structured_smtlib2_with_module(func, Some(&module))
        .expect("generate structured query for push_choice");
    assert!(
        structured
            .preamble
            .contains("(= (seq.len result) (+ (seq.len xs) 1))"),
        "expected guarded seq.len lemma for direct List<Int> if/else, got preamble:\n{}",
        structured.preamble
    );
    assert!(
        structured
            .preamble
            .contains("(= (seq.nth result (seq.len xs)) 1)"),
        "expected guarded seq.nth lemma for then branch, got preamble:\n{}",
        structured.preamble
    );
    assert!(
        structured
            .preamble
            .contains("(= (seq.nth result (seq.len xs)) 2)"),
        "expected guarded seq.nth lemma for else branch, got preamble:\n{}",
        structured.preamble
    );
    let (res, obs) = verify_function_with_obligations(func, &module);
    assert!(
        res.is_proved(),
        "expected push_choice Proved, got {res:?}, obs={obs:?}"
    );
}

#[test]
fn requires_wf_splits_and_proves_register_account_with_qf_fallback() {
    let z3 = find_z3_executable().expect("Z3 executable is required");
    let src = r#"
        type RegisterError =
            | CapacityFull
            | InvalidId
            | InvalidBalance

        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0d,
            balance <= 1000000000.0d,
        }

        ghost fn push_indexing_identity(xs: List<Account>, acc: Account) -> Bool {
            forall i in 0..len(push(xs, acc)) {
                if i < len(xs) {
                    push(xs, acc)[i] == xs[i]
                } else {
                    push(xs, acc)[i] == acc
                }
            }
        }

        fn register_account(accounts: List<Account>, new_id: Int, init_balance: Decimal, max_len: Int) -> Result<List<Account>, RegisterError>
            requires {
                len(accounts) < 1000000,
                max_len >= 0,
                max_len <= 1000000,
                (new_id > 0 && init_balance >= 0.0d && init_balance <= 1000000000.0d) => push_indexing_identity(accounts, Account { id: new_id, balance: init_balance }),
            }
            ensures {
                (len(accounts) >= max_len) => (result == Err(RegisterError.CapacityFull)),
                (len(accounts) < max_len && new_id <= 0) => (result == Err(RegisterError.InvalidId)),
                (len(accounts) < max_len && new_id > 0 && (init_balance < 0.0d || init_balance > 1000000000.0d)) => (result == Err(RegisterError.InvalidBalance)),
                (len(accounts) < max_len && new_id > 0 && init_balance >= 0.0d && init_balance <= 1000000000.0d) => (result is Ok && match result {
                    Ok(updated) => len(updated) == len(accounts) + 1 && updated[len(accounts)].id == new_id && updated[len(accounts)].balance == init_balance && (forall i in 0..len(accounts) { updated[i] == accounts[i] }),
                    Err(_) => false,
                }),
            }
        {
            if len(accounts) >= max_len {
                Err(RegisterError.CapacityFull)
            } else if new_id <= 0 {
                Err(RegisterError.InvalidId)
            } else if init_balance < 0.0d || init_balance > 1000000000.0d {
                Err(RegisterError.InvalidBalance)
            } else {
                Ok(push(accounts, Account { id: new_id, balance: init_balance }))
            }
        }
    "#;
    let module = parse_module(src).expect("parse register_account module");
    let func = module
        .functions
        .iter()
        .find(|f| f.name == "register_account")
        .unwrap();

    let wf_structured = generate_structured_requires_well_formedness_smtlib2(func, Some(&module))
        .expect("generate structured requires_wf")
        .expect("expected non-empty requires_wf obligations");
    assert!(
        wf_structured.obligations.len() > 1,
        "expected multiple isolated requires_wf obligations, got {}",
        wf_structured.obligations.len()
    );

    // Every individual obligation must prove directly (Unsat) or via QF-premise fallback (Unsat)
    // even when the combined query is treated as Unknown.
    let mut saw_combined_unknown_fallback = false;
    let wf_res = axiom_smt::obligations::check_requires_well_formedness_with_runner(
        func,
        Some(&module),
        &mut |query| {
            if query == wf_structured.combined_query {
                saw_combined_unknown_fallback = true;
                return Ok(Z3Result::Unknown("simulated unknown".into()));
            }
            run_z3_query(&z3, query)
        },
    )
    .expect("requires_wf fallback runner should succeed");
    assert!(saw_combined_unknown_fallback);
    assert!(
        matches!(wf_res, Some(Z3Result::Unsat)),
        "expected split + QF fallback to prove register_account::requires_wf, got {wf_res:?}"
    );
}

#[test]
fn weaken_query_to_qf_premises_never_turns_sat_into_counterexample_or_false_proof() {
    require_z3();
    let preamble = concat!(
        "(declare-const xs (Seq Int))\n",
        "(assert (and (>= (seq.len xs) 0) (<= (seq.len xs) 1000)))\n",
        "(assert (forall ((i Int)) (=> (and (<= 0 i) (< i (seq.len xs))) (>= (seq.nth xs i) 0))))\n",
    );
    let ob = "(=> (and (< 0 (seq.len xs)) (forall ((j Int)) (>= j 0))) (>= (seq.len xs) 1))";
    let qf = weaken_query_to_qf_premises(preamble, ob)
        .expect("expected QF-premise weakening to strip forall premises");
    assert!(!qf.contains("(forall "));
    assert!(qf.contains("(assert (and (>= (seq.len xs) 0) (<= (seq.len xs) 1000)))"));
    assert!(qf.contains("(=> (< 0 (seq.len xs)) (>= (seq.len xs) 1))"));

    let already_qf = "(>= (seq.len xs) 0)";
    assert!(
        weaken_query_to_qf_premises("(assert (>= (seq.len xs) 0))\n", already_qf).is_none(),
        "expected None when neither preamble nor obligation has quantified premises"
    );

    // Genuinely ill-formed precondition (`accounts[len(accounts)]` OOB) must fail closed
    // with CounterExample and never become Proved.
    let bad_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0d,
        }

        fn bad_requires_oob(accounts: List<Account>) -> Int
            requires {
                len(accounts) < 100,
                accounts[len(accounts)].id > 0,
            }
            ensures { result == len(accounts) }
        {
            len(accounts)
        }
    "#;
    let bad_mod = parse_module(bad_src).expect("parse bad_requires_oob");
    let (res, obs) = verify_function_with_obligations(&bad_mod.functions[0], &bad_mod);
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for ill-formed OOB precondition, got {res:?}, obs={obs:?}"
    );
    assert!(
        obs.iter()
            .any(|o| o.kind == ObligationKind::RequiresWellFormedness
                && matches!(o.outcome, ObligationOutcome::Failed { .. })),
        "expected failed RequiresWellFormedness obligation, got {obs:?}"
    );
}
