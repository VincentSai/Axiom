mod common;

use axiom_smt::{ObligationKind, ObligationOutcome, SmtResult};
use common::{
    assert_debug_and_release_parity, assert_panicked_with, ce_i64, parse_source, require_z3,
    run_panic_probes, transpile_module, verify_all_proved, verify_function,
};

#[test]
fn differential_nested_option_result_and_containers() {
    require_z3("differential_nested_option_result_and_containers");

    let source = r#"
        type ErrEnum = NotFound | InvalidCode(code: Int)

        fn wrap_opt_opt(x: Int, outer_some: Bool, inner_some: Bool) -> Option<Option<Int>>
            ensures {
                (!outer_some) => (result is None),
                (outer_some && !inner_some) => (result == Option.Some(Option.None)),
                (outer_some && inner_some) => (result == Option.Some(Option.Some(x))),
            }
        {
            if !outer_some {
                Option.None
            } else {
                if !inner_some {
                    Option.Some(Option.None)
                } else {
                    Option.Some(Option.Some(x))
                }
            }
        }

        fn flatten_opt_opt(opt: Option<Option<Int>>, default_val: Int) -> Int
            ensures {
                match opt {
                    None => result == default_val,
                    Some(inner) => match inner {
                        None => result == default_val,
                        Some(v) => result == v,
                    },
                },
            }
        {
            match opt {
                None => default_val,
                Some(inner) => match inner {
                    None => default_val,
                    Some(v) => v,
                },
            }
        }

        fn make_res_opt(val: Int, is_ok: Bool, has_val: Bool, err_code: Int) -> Result<Option<Int>, ErrEnum>
            ensures {
                (!is_ok && err_code == 0) => (result == Result.Err(ErrEnum.NotFound)),
                (!is_ok && err_code != 0) => (result == Result.Err(ErrEnum.InvalidCode(err_code))),
                (is_ok && !has_val) => (result == Result.Ok(Option.None)),
                (is_ok && has_val) => (result == Result.Ok(Option.Some(val))),
            }
        {
            if is_ok {
                if has_val {
                    Result.Ok(Option.Some(val))
                } else {
                    Result.Ok(Option.None)
                }
            } else {
                if err_code == 0 {
                    Result.Err(ErrEnum.NotFound)
                } else {
                    Result.Err(ErrEnum.InvalidCode(err_code))
                }
            }
        }

        fn eval_res_opt(r: Result<Option<Int>, ErrEnum>) -> Int
            ensures {
                match r {
                    Ok(opt) => match opt {
                        Some(v) => result == v,
                        None => result == 0,
                    },
                    Err(e) => match e {
                        NotFound => result == -1,
                        InvalidCode(c) => result == c,
                    },
                },
            }
        {
            match r {
                Ok(opt) => match opt {
                    Some(v) => v,
                    None => 0,
                },
                Err(e) => match e {
                    NotFound => -1,
                    InvalidCode(c) => c,
                },
            }
        }

        fn wrap_opt_list(xs: List<Int>, keep: Bool) -> Option<List<Int>>
            ensures {
                keep => (result is Some && result == Option.Some(xs)),
                (!keep) => (result is None),
            }
        {
            if keep {
                Option.Some(xs)
            } else {
                Option.None
            }
        }

        fn head_or_zero_opt_list(opt: Option<List<Int>>) -> Int
            ensures {
                match opt {
                    None => result == 0,
                    Some(xs) => (len(xs) > 0 => result == xs[0]) && (len(xs) == 0 => result == 0),
                },
            }
        {
            match opt {
                None => 0,
                Some(xs) => if len(xs) > 0 { xs[0] } else { 0 },
            }
        }

        fn wrap_res_list(xs: List<Int>, ok: Bool, code: Int) -> Result<List<Int>, Int>
            ensures {
                ok => (result is Ok && result == Result.Ok(xs)),
                (!ok) => (result is Err && result == Result.Err(code)),
            }
        {
            if ok {
                Result.Ok(xs)
            } else {
                Result.Err(code)
            }
        }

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

        fn sample_list_of_opts() -> List<Option<Int>>
            ensures {
                len(result) == 3,
                result[0] is None,
                result[1] == Option.Some(10),
                result[2] == Option.Some(-5),
            }
        {
            [Option.None, Option.Some(10), Option.Some(-5)]
        }

        fn get_opt_or(xs: List<Option<Int>>, i: Int, fallback: Int) -> Int
            requires {
                i >= 0,
                i < len(xs),
            }
            ensures {
                match xs[i] {
                    Some(v) => result == v,
                    None => result == fallback,
                },
            }
        {
            match xs[i] {
                Some(v) => v,
                None => fallback,
            }
        }

        fn append_opt_and_check_exists(xs: List<Option<Int>>, target: Int) -> Bool
            requires {
                len(xs) < 1000000,
            }
            ensures {
                result == true,
            }
        {
            let ys = push(xs, Option.Some(target));
            exists i in 0..len(ys) { ys[i] == Option.Some(target) }
        }

        fn list_of_opts_eq(a: List<Option<Int>>, b: List<Option<Int>>) -> Bool
            ensures {
                result == (a == b),
            }
        {
            a == b
        }

        fn list_of_opts_all_some_at(xs: List<Option<Int>>) -> Bool
            ensures {
                result == (forall i in 0..len(xs) { xs[i] is Some }),
            }
        {
            forall i in 0..len(xs) { xs[i] is Some }
        }
    "#;

    let module = parse_source(source);
    let proved = verify_all_proved(&module);
    assert!(
        proved.len() >= 13,
        "expected all nested Option/Result/List functions to be proved, got {}",
        proved.len()
    );

    let rust = transpile_module(&module);
    let main_body = r#"
    let oo0 = wrap_opt_opt(7, false, false);
    let oo1 = wrap_opt_opt(7, false, true);
    let oo2 = wrap_opt_opt(7, true, false);
    let oo3 = wrap_opt_opt(7, true, true);
    println!(
        "opt_opt={:?}:{:?}:{:?}:{:?}:{},{},{},{}",
        oo0,
        oo1,
        oo2,
        oo3,
        flatten_opt_opt(oo0, 99),
        flatten_opt_opt(oo1, 99),
        flatten_opt_opt(oo2, 99),
        flatten_opt_opt(oo3, 99),
    );

    let ro0 = make_res_opt(42, true, true, 0);
    let ro1 = make_res_opt(42, true, false, 0);
    let ro2 = make_res_opt(42, false, true, 0);
    let ro3 = make_res_opt(42, false, false, -7);
    println!(
        "res_opt={},{},{},{}",
        eval_res_opt(ro0),
        eval_res_opt(ro1),
        eval_res_opt(ro2),
        eval_res_opt(ro3),
    );

    let ol0 = wrap_opt_list(vec![11, 22], false);
    let ol1 = wrap_opt_list(vec![], true);
    let ol2 = wrap_opt_list(vec![11, 22], true);
    println!(
        "opt_list={},{},{}",
        head_or_zero_opt_list(ol0),
        head_or_zero_opt_list(ol1),
        head_or_zero_opt_list(ol2),
    );

    let rl0 = wrap_res_list(vec![1, 2], true, -9);
    let rl1 = wrap_res_list(vec![], true, -9);
    let rl2 = wrap_res_list(vec![1, 2], false, -9);
    println!(
        "res_list={:?}:{:?}:{:?}",
        push_res_list(rl0, 3),
        push_res_list(rl1, 5),
        push_res_list(rl2, 3),
    );

    let lo = sample_list_of_opts();
    println!(
        "list_opt={},{},{}:{}:{}:{}:{}",
        get_opt_or(lo.clone(), 0, 123),
        get_opt_or(lo.clone(), 1, 123),
        get_opt_or(lo.clone(), 2, 123),
        append_opt_and_check_exists(lo.clone(), 88),
        list_of_opts_eq(lo.clone(), vec![None, Some(10), Some(-5)]),
        list_of_opts_eq(lo.clone(), vec![None, Some(10), Some(5)]),
        list_of_opts_all_some_at(vec![Some(1), Some(2)]),
    );
    println!(
        "all_some_mixed={},all_some_empty={}",
        list_of_opts_all_some_at(lo),
        list_of_opts_all_some_at(vec![]),
    );
"#;

    let actual = assert_debug_and_release_parity("nested_opt_res_containers", &rust, main_body);
    let expected = vec![
        "opt_opt=None:None:Some(None):Some(Some(7)):99,99,99,7",
        "res_opt=42,0,-1,-7",
        "opt_list=0,0,11",
        "res_list=Ok([1, 2, 3]):Ok([5]):Err(-9)",
        "list_opt=123,10,-5:true:true:false:true",
        "all_some_mixed=false,all_some_empty=true",
    ];
    assert_eq!(actual, expected);
}

#[test]
fn differential_option_result_record_invariants_and_counterexamples() {
    require_z3("differential_option_result_record_invariants_and_counterexamples");

    // 1. Valid record payloads inside Option, Result, Option<List<Record>>, Result<List<Record>, Int>, List<Option<Record>>.
    let valid_src = r#"
        type BankErr = Insufficient | Closed

        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn make_opt_account(id: Int, bal: Decimal, present: Bool) -> Option<Account>
            requires {
                bal >= 0.0d,
            }
            ensures {
                present => (result is Some && match result {
                    Some(a) => a.id == id && a.balance == bal && a.balance >= 0.0d,
                    None => false,
                }),
                (!present) => (result is None),
            }
        {
            if present {
                Option.Some(Account { id: id, balance: bal })
            } else {
                Option.None
            }
        }

        fn read_opt_account_balance(opt: Option<Account>) -> Decimal
            ensures {
                result >= 0.0d,
                match opt {
                    Some(a) => result == a.balance,
                    None => result == 0.0d,
                },
            }
        {
            match opt {
                Some(a) => a.balance,
                None => 0.0d,
            }
        }

        fn withdraw_res(acc: Account, amt: Decimal) -> Result<Account, BankErr>
            requires {
                amt >= 0.0d,
            }
            ensures {
                (acc.balance >= amt) => (result is Ok && match result {
                    Ok(updated) => updated.id == acc.id && updated.balance == acc.balance - amt,
                    Err(_) => false,
                }),
                (acc.balance < amt) => (result == Result.Err(BankErr.Insufficient)),
            }
        {
            if acc.balance >= amt {
                Result.Ok(Account { id: acc.id, balance: acc.balance - amt })
            } else {
                Result.Err(BankErr.Insufficient)
            }
        }

        fn read_res_account_balance(r: Result<Account, BankErr>) -> Decimal
            ensures {
                result >= 0.0d,
            }
        {
            match r {
                Ok(a) => a.balance,
                Err(_) => 0.0d,
            }
        }

        fn read_res_both_accounts(r: Result<Account, Account>) -> Decimal
            ensures {
                result >= 0.0d,
            }
        {
            match r {
                Ok(a) => a.balance,
                Err(b) => b.balance,
            }
        }

        fn wrap_opt_list_accounts(xs: List<Account>) -> Option<List<Account>>
            ensures {
                result == Option.Some(xs),
                match result {
                    Some(ys) => forall i in 0..len(ys) { ys[i].balance >= 0.0d },
                    None => false,
                },
            }
        {
            Option.Some(xs)
        }

        fn wrap_res_list_accounts(xs: List<Account>, ok: Bool) -> Result<List<Account>, Int>
            ensures {
                ok => (result == Result.Ok(xs)),
                (!ok) => (result == Result.Err(-1)),
            }
        {
            if ok {
                Result.Ok(xs)
            } else {
                Result.Err(-1)
            }
        }

        fn list_opt_account_balance(xs: List<Option<Account>>, i: Int) -> Decimal
            requires {
                i >= 0,
                i < len(xs),
            }
            ensures {
                result >= 0.0d,
            }
        {
            match xs[i] {
                Some(a) => a.balance,
                None => 0.0d,
            }
        }
    "#;

    let valid_mod = parse_source(valid_src);
    let proved = verify_all_proved(&valid_mod);
    assert!(
        proved.len() >= 8,
        "expected all valid record payload functions to be proved, got {}",
        proved.len()
    );
    let valid_rust = transpile_module(&valid_mod);
    let valid_out = assert_debug_and_release_parity(
        "opt_res_record_valid",
        &valid_rust,
        r#"
    let a1 = make_opt_account(1, 500_000, true);
    let a0 = make_opt_account(1, 500_000, false);
    println!("{},{}", read_opt_account_balance(a1.clone()), read_opt_account_balance(a0));

    let acc = Account { id: 7, balance: 1_000_000 };
    let w_ok = withdraw_res(acc.clone(), 400_000);
    let w_err = withdraw_res(acc.clone(), 2_000_000);
    println!("{},{}", read_res_account_balance(w_ok), read_res_account_balance(w_err));
    println!(
        "{},{}",
        read_res_both_accounts(Ok(Account { id: 1, balance: 200_000 })),
        read_res_both_accounts(Err(Account { id: 2, balance: 300_000 })),
    );

    let ol = wrap_opt_list_accounts(vec![acc.clone()]);
    let rl = wrap_res_list_accounts(vec![acc.clone()], true);
    let rle = wrap_res_list_accounts(vec![acc.clone()], false);
    println!("{}:{}:{}", ol.is_some(), rl.is_ok(), rle.is_err());

    let lo = vec![None, Some(acc)];
    println!("{},{}", list_opt_account_balance(lo.clone(), 0), list_opt_account_balance(lo, 1));
"#,
    );
    assert_eq!(
        valid_out,
        vec![
            "500000,0",
            "600000,0",
            "200000,300000",
            "true:true:true",
            "0,1000000",
        ]
    );

    // 2. Violated invariants inside Option/Result payloads: Z3 must produce CounterExample
    //    with TypeInvariant("Account"), and replaying in Rust debug mode must panic.
    let bad_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn bad_opt_account_return() -> Option<Account> {
            Option.Some(Account { id: 1, balance: -1.0d })
        }

        fn bad_res_account_return() -> Result<Account, Int> {
            Result.Ok(Account { id: 2, balance: -3.0d })
        }

        fn bad_res_err_account_return() -> Result<Int, Account> {
            Result.Err(Account { id: 3, balance: -4.0d })
        }

        fn bad_res_withdraw(acc: Account, delta: Int) -> Result<Account, Int>
            requires {
                acc.id >= 0,
                delta > 0,
                delta <= 100,
            }
            ensures {
                result is Ok,
            }
        {
            Result.Ok(Account { id: delta, balance: -1.0d })
        }

        fn bad_opt_list_account_return() -> Option<List<Account>> {
            Option.Some([Account { id: 1, balance: -2.0d }])
        }

        fn bad_res_list_account_return() -> Result<List<Account>, Int> {
            Result.Ok([Account { id: 1, balance: -5.0d }])
        }

        fn bad_list_opt_account_return() -> List<Option<Account>> {
            [Option.None, Option.Some(Account { id: 1, balance: -6.0d })]
        }

        fn read_opt_account(opt: Option<Account>) -> Decimal
            ensures { result >= 0.0d }
        {
            match opt {
                Some(a) => a.balance,
                None => 0.0d,
            }
        }

        fn read_res_account(r: Result<Account, Int>) -> Decimal
            ensures { result >= 0.0d }
        {
            match r {
                Ok(a) => a.balance,
                Err(_) => 0.0d,
            }
        }

        fn read_opt_list_account(opt: Option<List<Account>>) -> Int
            ensures { result >= 0 }
        {
            match opt {
                Some(xs) => len(xs),
                None => 0,
            }
        }
    "#;

    let bad_mod = parse_source(bad_src);
    for fn_name in [
        "bad_opt_account_return",
        "bad_res_account_return",
        "bad_res_err_account_return",
        "bad_res_withdraw",
        "bad_opt_list_account_return",
        "bad_res_list_account_return",
        "bad_list_opt_account_return",
    ] {
        let verif = verify_function(&bad_mod, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
        assert!(
            verif.obligations.iter().any(|ob| {
                ob.kind == ObligationKind::TypeInvariant("Account".into())
                    && matches!(ob.outcome, ObligationOutcome::Failed { .. })
            }),
            "expected failed TypeInvariant(Account) for `{fn_name}`, got: {:#?}",
            verif.obligations
        );
    }

    let withdraw_ce = match verify_function(&bad_mod, "bad_res_withdraw").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_delta = ce_i64(&withdraw_ce, "delta", 1);

    let bad_rust = transpile_module(&bad_mod);
    let cases = format!(
        r#"
    println!("{{}}", check_panics("bad_opt_account_return", || {{
        let _ = bad_opt_account_return();
    }}));
    println!("{{}}", check_panics("bad_res_account_return", || {{
        let _ = bad_res_account_return();
    }}));
    println!("{{}}", check_panics("bad_res_err_account_return", || {{
        let _ = bad_res_err_account_return();
    }}));
    println!("{{}}", check_panics("bad_res_withdraw", || {{
        let _ = bad_res_withdraw(Account {{ id: 1, balance: 1_000_000 }}, {bad_delta}_i64);
    }}));
    println!("{{}}", check_panics("bad_opt_list_account_return", || {{
        let _ = bad_opt_list_account_return();
    }}));
    println!("{{}}", check_panics("bad_res_list_account_return", || {{
        let _ = bad_res_list_account_return();
    }}));
    println!("{{}}", check_panics("bad_list_opt_account_return", || {{
        let _ = bad_list_opt_account_return();
    }}));
    println!("{{}}", check_panics("read_opt_account_bad_param", || {{
        let _ = read_opt_account(Some(Account {{ id: 1, balance: -1_000_000 }}));
    }}));
    println!("{{}}", check_panics("read_opt_account_none_ok", || {{
        assert_eq!(read_opt_account(None), 0);
    }}));
    println!("{{}}", check_panics("read_res_account_bad_param", || {{
        let _ = read_res_account(Ok(Account {{ id: 1, balance: -1_000_000 }}));
    }}));
    println!("{{}}", check_panics("read_res_account_err_ok", || {{
        assert_eq!(read_res_account(Err(99)), 0);
    }}));
    println!("{{}}", check_panics("read_opt_list_account_bad_param", || {{
        let _ = read_opt_list_account(Some(vec![Account {{ id: 1, balance: -1_000_000 }}]));
    }}));
"#
    );

    let results = run_panic_probes("opt_res_record_counterexamples", &bad_rust, &cases);
    for ret_fn in [
        "bad_opt_account_return",
        "bad_res_account_return",
        "bad_res_err_account_return",
        "bad_res_withdraw",
        "bad_opt_list_account_return",
        "bad_res_list_account_return",
        "bad_list_opt_account_return",
    ] {
        assert_panicked_with(
            &results,
            ret_fn,
            "return type invariant failed for `Account`",
        );
    }
    assert_panicked_with(
        &results,
        "read_opt_account_bad_param",
        "type invariant failed for `Account` on parameter `opt`",
    );
    assert_panicked_with(
        &results,
        "read_res_account_bad_param",
        "type invariant failed for `Account` on parameter `r`",
    );
    assert_panicked_with(
        &results,
        "read_opt_list_account_bad_param",
        "type invariant failed for `Account` on parameter `opt`",
    );
    assert_eq!(
        results.get("read_opt_account_none_ok").map(String::as_str),
        Some("NO_PANIC")
    );
    assert_eq!(
        results.get("read_res_account_err_ok").map(String::as_str),
        Some("NO_PANIC")
    );
}

#[test]
fn differential_is_testers_shadowed_ok_err_and_bidirectional_let() {
    require_z3("differential_is_testers_shadowed_ok_err_and_bidirectional_let");

    let source = r#"
        type CustomOutcome = Ok(val: Int) | Err(code: Int)

        fn opt_testers(x: Option<Int>) -> Bool
            ensures {
                result == (x is Option.Some),
                result == (x is Some),
                (!result) == (x is Option.None),
                (!result) == (x is None),
            }
        {
            x is Option.Some
        }

        fn res_testers(r: Result<Int, Int>) -> Bool
            ensures {
                result == (r is Result.Ok),
                result == (r is Ok),
                (!result) == (r is Result.Err),
                (!result) == (r is Err),
            }
        {
            r is Result.Ok
        }

        fn make_custom_outcome(v: Int, good: Bool) -> CustomOutcome
            ensures {
                good => (result is CustomOutcome.Ok && result == CustomOutcome.Ok(v)),
                (!good) => (result is CustomOutcome.Err && result == CustomOutcome.Err(v)),
            }
        {
            if good {
                CustomOutcome.Ok(v)
            } else {
                CustomOutcome.Err(v)
            }
        }

        fn custom_to_result(c: CustomOutcome) -> Result<Int, Int>
            ensures {
                (c is CustomOutcome.Ok) => (result is Result.Ok),
                (c is CustomOutcome.Err) => (result is Result.Err),
                match c {
                    Ok(v) => result == Result.Ok(v),
                    Err(e) => result == Result.Err(e),
                },
            }
        {
            match c {
                Ok(v) => Result.Ok(v),
                Err(e) => Result.Err(e),
            }
        }

        fn result_to_custom(r: Result<Int, Int>) -> CustomOutcome
            ensures {
                (r is Result.Ok) => (result is CustomOutcome.Ok),
                (r is Result.Err) => (result is CustomOutcome.Err),
                match r {
                    Ok(v) => result == CustomOutcome.Ok(v),
                    Err(e) => result == CustomOutcome.Err(e),
                },
            }
        {
            match r {
                Ok(v) => CustomOutcome.Ok(v),
                Err(e) => CustomOutcome.Err(e),
            }
        }

        fn bidir_let_empty_list() -> List<Int>
            ensures {
                result == [],
                len(result) == 0,
            }
        {
            let xs = [];
            xs
        }

        fn bidir_let_none_int() -> Option<Int>
            ensures {
                result is None,
            }
        {
            let x = Option.None;
            x
        }

        fn bidir_let_none_list() -> Option<List<Int>>
            ensures {
                result is None,
            }
        {
            let x = Option.None;
            x
        }

        fn bidir_let_ok_int() -> Result<Int, Int>
            ensures {
                result == Result.Ok(1),
                result is Result.Ok,
            }
        {
            let r = Result.Ok(1);
            r
        }

        fn bidir_let_err_list() -> Result<List<Int>, Int>
            ensures {
                result == Result.Err(-5),
                result is Result.Err,
            }
        {
            let r = Result.Err(-5);
            r
        }

        fn bidir_let_empty_into_opt() -> Option<List<Int>>
            ensures {
                result == Option.Some([]),
            }
        {
            let xs = [];
            Option.Some(xs)
        }

        fn bidir_let_empty_into_res() -> Result<List<Int>, Int>
            ensures {
                result == Result.Ok([]),
            }
        {
            let xs = [];
            Result.Ok(xs)
        }

        fn bidir_let_none_into_res() -> Result<Option<Int>, Int>
            ensures {
                result == Result.Ok(Option.None),
            }
        {
            let opt = Option.None;
            Result.Ok(opt)
        }
    "#;

    let module = parse_source(source);
    let proved = verify_all_proved(&module);
    assert!(
        proved.len() >= 13,
        "expected all tester/shadow/bidirectional-let functions to be proved, got {}",
        proved.len()
    );

    let rust = transpile_module(&module);
    let actual = assert_debug_and_release_parity(
        "testers_shadow_bidir_let",
        &rust,
        r#"
    println!("opt={},{}", opt_testers(Some(3)), opt_testers(None));
    println!("res={},{}", res_testers(Ok(3)), res_testers(Err(-1)));

    let c_ok = make_custom_outcome(10, true);
    let c_err = make_custom_outcome(20, false);
    println!("c={:?}:{:?}", c_ok, c_err);
    let r_ok = custom_to_result(c_ok);
    let r_err = custom_to_result(c_err);
    println!("cr={:?}:{:?}", r_ok, r_err);
    println!("rc={:?}:{:?}", result_to_custom(r_ok), result_to_custom(r_err));

    println!(
        "bidir={:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}:{:?}",
        bidir_let_empty_list(),
        bidir_let_none_int(),
        bidir_let_none_list(),
        bidir_let_ok_int(),
        bidir_let_err_list(),
        bidir_let_empty_into_opt(),
        bidir_let_empty_into_res(),
        bidir_let_none_into_res(),
    );
"#,
    );
    let expected = vec![
        "opt=true,false",
        "res=true,false",
        "c=Ok(10):Err(20)",
        "cr=Ok(10):Err(20)",
        "rc=Ok(10):Err(20)",
        "bidir=[]:None:None:Ok(1):Err(-5):Some([]):Ok([]):Ok(None)",
    ];
    assert_eq!(actual, expected);
}

#[test]
fn differential_noncopy_contracts_and_pre_snapshots() {
    require_z3("differential_noncopy_contracts_and_pre_snapshots");

    let source = r#"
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

        fn unwrap_opt_list_or(opt: Option<List<Int>>, fallback: List<Int>) -> List<Int>
            requires {
                len(fallback) >= 0,
            }
            ensures {
                match opt {
                    Some(xs) => result == xs,
                    None => result == fallback,
                },
            }
        {
            match opt {
                Some(xs) => xs,
                None => fallback,
            }
        }

        fn res_list_identity(r: Result<List<Int>, Int>) -> Result<List<Int>, Int>
            requires {
                r == r,
            }
            ensures {
                result == r,
                (r is Ok) => (result is Ok),
                (r is Err) => (result is Err),
            }
        {
            r
        }

        fn bad_noncopy_ensures(opt: Option<List<Int>>) -> Option<List<Int>>
            ensures {
                result != opt,
            }
        {
            match opt {
                Some(xs) => Option.Some(xs),
                None => Option.None,
            }
        }
    "#;

    let module = parse_source(source);
    for ok_fn in [
        "append_packet_item",
        "unwrap_opt_list_or",
        "res_list_identity",
    ] {
        let verif = verify_function(&module, ok_fn);
        assert!(
            verif.result.is_proved(),
            "expected Z3 to prove `{ok_fn}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
    }

    let bad = verify_function(&module, "bad_noncopy_ensures");
    assert!(
        matches!(bad.result, SmtResult::CounterExample(_)),
        "expected CounterExample for bad_noncopy_ensures, got: {:?}",
        bad.result
    );

    let rust = transpile_module(&module);
    let actual = assert_debug_and_release_parity(
        "noncopy_opt_res_pre_snapshots",
        &rust,
        r#"
    let p = Packet { tag: 3, items: vec![10, 20] };
    let p2 = append_packet_item(p, 30);
    println!("pkt={}:{:?}", p2.tag, p2.items);
    println!(
        "opt_or={:?}:{:?}",
        unwrap_opt_list_or(Some(vec![1, 2]), vec![9]),
        unwrap_opt_list_or(None, vec![9]),
    );
    println!(
        "res_id={:?}:{:?}",
        res_list_identity(Ok(vec![4, 5])),
        res_list_identity(Err(-2)),
    );
"#,
    );
    assert_eq!(
        actual,
        vec![
            "pkt=3:[10, 20, 30]",
            "opt_or=[1, 2]:[9]",
            "res_id=Ok([4, 5]):Err(-2)",
        ]
    );

    // Ensure the debug pre-snapshot catches the violated non-Copy ensures clause.
    let panic_res = run_panic_probes(
        "noncopy_bad_ensures",
        &rust,
        r#"
    println!("{}", check_panics("bad_noncopy_ensures_some", || {
        let _ = bad_noncopy_ensures(Some(vec![1, 2]));
    }));
    println!("{}", check_panics("bad_noncopy_ensures_none", || {
        let _ = bad_noncopy_ensures(None);
    }));
"#,
    );
    assert_panicked_with(
        &panic_res,
        "bad_noncopy_ensures_some",
        "ensures clause failed",
    );
    assert_panicked_with(
        &panic_res,
        "bad_noncopy_ensures_none",
        "ensures clause failed",
    );
}

#[test]
fn differential_unsupported_payloads_fail_closed_skipped() {
    require_z3("differential_unsupported_payloads_fail_closed_skipped");

    let cases = [
        (
            "id_opt_float",
            r#"
                fn id_opt_float(x: Option<Float>) -> Option<Float>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_res_int_string",
            r#"
                fn id_res_int_string(x: Result<Int, String>) -> Result<Int, String>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_opt_list_float",
            r#"
                fn id_opt_list_float(x: Option<List<Float>>) -> Option<List<Float>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_opt_list_string",
            r#"
                fn id_opt_list_string(x: Option<List<String>>) -> Option<List<String>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_res_float_int",
            r#"
                fn id_res_float_int(x: Result<Float, Int>) -> Result<Float, Int>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_res_list_float_int",
            r#"
                fn id_res_list_float_int(x: Result<List<Float>, Int>) -> Result<List<Float>, Int>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_res_list_string_int",
            r#"
                fn id_res_list_string_int(x: Result<List<String>, Int>) -> Result<List<String>, Int>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_list_opt_float",
            r#"
                fn id_list_opt_float(x: List<Option<Float>>) -> List<Option<Float>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_list_opt_string",
            r#"
                fn id_list_opt_string(x: List<Option<String>>) -> List<Option<String>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "id_opt_opt_float",
            r#"
                fn id_opt_opt_float(x: Option<Option<Float>>) -> Option<Option<Float>>
                    ensures { result == x }
                { x }
            "#,
        ),
        (
            "ambiguous_wildcard_none",
            r#"
                fn ambiguous_wildcard_none() -> Int
                    ensures { result == 0 }
                {
                    let x = Option.None;
                    0
                }
            "#,
        ),
        (
            "ambiguous_wildcard_empty_list",
            r#"
                fn ambiguous_wildcard_empty_list() -> Int
                    ensures { result == 0 }
                {
                    let xs = [];
                    0
                }
            "#,
        ),
    ];

    for (name, src) in cases {
        let module = parse_source(src);
        let verif = verify_function(&module, name);
        assert!(
            matches!(verif.result, SmtResult::Skipped(_)),
            "expected SmtResult::Skipped (fail-closed) for `{name}`, got: {:?}",
            verif.result
        );
    }
}
