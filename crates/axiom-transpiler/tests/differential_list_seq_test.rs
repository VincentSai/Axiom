mod common;

use axiom_smt::{ObligationKind, ObligationOutcome, SmtResult};
use common::{
    assert_debug_and_release_parity, assert_panicked_with, ce_i64, parse_multifile, parse_source,
    require_z3, run_panic_probes, transpile_module, verify_all_proved, verify_function,
};

#[test]
fn differential_list_seq_operations_match_z3_and_rust() {
    require_z3("differential_list_seq_operations_match_z3_and_rust");

    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn empty_ints() -> List<Int>
            ensures {
                result == [],
                len(result) == 0,
            }
        {
            []
        }

        fn let_empty_ints() -> List<Int>
            ensures {
                result == [],
                result.len() == 0,
            }
        {
            let xs = [];
            xs
        }

        fn sample_ints() -> List<Int>
            ensures {
                len(result) == 3,
                result[0] == -5,
                result[1] == 0,
                result[2] == 5,
                result != [],
            }
        {
            [-5, 0, 5]
        }

        fn sample_decimals() -> List<Decimal>
            ensures {
                result.len() == 2,
                result[0] == 1.5d,
                result[1] == 2.25d,
            }
        {
            [1.5d, 2.25d]
        }

        fn get_int(xs: List<Int>, i: Int) -> Int
            requires {
                i >= 0,
                i < len(xs),
            }
            ensures {
                result == xs[i],
            }
        {
            xs[i]
        }

        fn len_both_forms_eq(xs: List<Int>) -> Bool
            ensures {
                result == true,
            }
        {
            len(xs) == xs.len()
        }

        fn push_int(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
            }
            ensures {
                len(result) == len(xs) + 1,
                result[len(xs)] == v,
                result == concat(xs, [v]),
                forall i in 0..len(xs) { result[i] == xs[i] },
            }
        {
            push(xs, v)
        }

        fn concat_ints(xs: List<Int>, ys: List<Int>) -> List<Int>
            requires {
                len(xs) < 1000000,
                len(ys) < 1000000,
            }
            ensures {
                len(result) == len(xs) + len(ys),
                forall i in 0..len(xs) { result[i] == xs[i] },
                forall j in 0..len(ys) { result[len(xs) + j] == ys[j] },
            }
        {
            concat(xs, ys)
        }

        fn concat_empty_right_identity(xs: List<Int>) -> Bool
            requires {
                len(xs) < 1000000,
            }
            ensures {
                result == true,
            }
        {
            concat(xs, []) == xs
        }

        fn lists_equal(xs: List<Int>, ys: List<Int>) -> Bool
            ensures {
                result == (xs == ys),
                (len(xs) != len(ys)) => (result == false),
            }
        {
            xs == ys
        }

        fn lists_not_equal(xs: List<Int>, ys: List<Int>) -> Bool
            ensures {
                result == (xs != ys),
                result == !(xs == ys),
            }
        {
            xs != ys
        }

        fn push_and_check_exists(xs: List<Int>, target: Int) -> Bool
            requires {
                len(xs) < 1000000,
            }
            ensures {
                result == true,
            }
        {
            let ys = push(xs, target);
            exists i in 0..len(ys) { ys[i] == target }
        }

        fn nested_cell(matrix: List<List<Int>>, r: Int, c: Int) -> Int
            requires {
                r >= 0,
                r < len(matrix),
                c >= 0,
                c < len(matrix[r]),
            }
            ensures {
                result == matrix[r][c],
            }
        {
            matrix[r][c]
        }

        fn nested_concat_len(a: List<List<Int>>, b: List<List<Int>>) -> Int
            requires {
                len(a) < 1000000,
                len(b) < 1000000,
            }
            ensures {
                result == len(a) + len(b),
            }
        {
            len(concat(a, b))
        }

        fn nested_eq(a: List<List<Int>>, b: List<List<Int>>) -> Bool
            ensures {
                result == (a == b),
            }
        {
            a == b
        }

        fn nested_push_row(matrix: List<List<Int>>, row: List<Int>) -> List<List<Int>>
            requires {
                len(matrix) < 1000000,
            }
            ensures {
                len(result) == len(matrix) + 1,
                result[len(matrix)] == row,
            }
        {
            push(matrix, row)
        }

        fn get_account_balance(accounts: List<Account>, i: Int) -> Decimal
            requires {
                i >= 0,
                i < len(accounts),
            }
            ensures {
                result == accounts[i].balance,
                result >= 0.0d,
            }
        {
            accounts[i].balance
        }

        fn accounts_all_nonneg(accounts: List<Account>) -> Bool
            ensures {
                result == true,
            }
        {
            forall i in 0..len(accounts) { accounts[i].balance >= 0.0d }
        }

        fn append_account(accounts: List<Account>, acc: Account) -> List<Account>
            requires {
                len(accounts) < 1000000,
            }
            ensures {
                len(result) == len(accounts) + 1,
                result[len(accounts)] == acc,
                result[len(accounts)].balance >= 0.0d,
            }
        {
            push(accounts, acc)
        }

        fn join_accounts(a: List<Account>, b: List<Account>) -> List<Account>
            requires {
                len(a) < 1000000,
                len(b) < 1000000,
            }
            ensures {
                len(result) == len(a) + len(b),
                result == concat(a, b),
            }
        {
            concat(a, b)
        }

        fn accounts_eq(a: List<Account>, b: List<Account>) -> Bool
            ensures {
                result == (a == b),
            }
        {
            a == b
        }

        fn valid_accounts_literal() -> List<Account>
            ensures {
                len(result) == 2,
                result[0].id == 1,
                result[1].balance == 2.5d,
            }
        {
            [
                Account { id: 1, balance: 0.0d },
                Account { id: 2, balance: 2.5d },
            ]
        }

        fn consume_accounts(accounts: List<Account>) -> Int
            ensures {
                result == len(accounts),
            }
        {
            len(accounts)
        }

        fn nested_accounts_len(groups: List<List<Account>>) -> Int
            ensures {
                result == len(groups),
            }
        {
            groups.len()
        }
    "#;

    let module = parse_source(source);
    let proved = verify_all_proved(&module);
    assert!(
        proved.len() >= 20,
        "expected all valid List<T> functions to be verified by Z3, got {}",
        proved.len()
    );

    let rust = transpile_module(&module);

    let main_body = r#"
    let e1 = empty_ints();
    let e2 = let_empty_ints();
    println!("empty={:?}:{:?}:{}", e1, e2, e1 == e2);

    let s = sample_ints();
    println!("sample={:?}:{}", s, s.len());
    println!("dec={:?}", sample_decimals());

    println!("get={},{},{}", get_int(s.clone(), 0), get_int(s.clone(), 1), get_int(s.clone(), 2));
    println!("len_eq={},{}", len_both_forms_eq(vec![]), len_both_forms_eq(s.clone()));

    let p0 = push_int(vec![], 42);
    let p1 = push_int(s.clone(), 9);
    println!("push={:?}:{:?}:orig={:?}", p0, p1, s);

    let c0 = concat_ints(vec![], vec![]);
    let c1 = concat_ints(vec![], vec![1, 2]);
    let c2 = concat_ints(vec![1, 2], vec![]);
    let c3 = concat_ints(vec![1, 2], vec![3, 4, 5]);
    println!("concat={:?}:{:?}:{:?}:{:?}", c0, c1, c2, c3);
    println!("rid={},{}", concat_empty_right_identity(vec![]), concat_empty_right_identity(s.clone()));

    println!(
        "eq={},{},{},{},{}",
        lists_equal(vec![], vec![]),
        lists_equal(vec![], vec![1]),
        lists_equal(vec![1, 2], vec![1, 2]),
        lists_equal(vec![1, 2], vec![1, 3]),
        lists_equal(vec![1, 2], vec![1, 2, 3]),
    );
    println!(
        "neq={},{},{},{}",
        lists_not_equal(vec![], vec![]),
        lists_not_equal(vec![], vec![1]),
        lists_not_equal(vec![1, 2], vec![1, 2]),
        lists_not_equal(vec![1, 2], vec![1, 3]),
    );
    println!(
        "exists={},{}",
        push_and_check_exists(vec![], 7),
        push_and_check_exists(vec![1, 2, 3], 7),
    );

    let m1 = vec![vec![1, 2], vec![], vec![3, 4, 5]];
    let m2 = vec![vec![1, 2], vec![], vec![3, 4, 5]];
    let m3 = vec![vec![1, 2], vec![9], vec![3, 4, 5]];
    println!("mcell={},{}", nested_cell(m1.clone(), 0, 1), nested_cell(m1.clone(), 2, 2));
    println!("mconcat={}", nested_concat_len(m1.clone(), vec![vec![6]]));
    println!("meq={},{}", nested_eq(m1.clone(), m2), nested_eq(m1.clone(), m3));
    println!("mpush={:?}", nested_push_row(vec![vec![1]], vec![2, 3]));

    let accs = valid_accounts_literal();
    let a3 = Account { id: 3, balance: 500_000 };
    let appended = append_account(accs.clone(), a3.clone());
    let joined = join_accounts(accs.clone(), vec![a3]);
    println!(
        "accs={}:{}:{}:{}:{}:{}",
        get_account_balance(accs.clone(), 0),
        get_account_balance(accs.clone(), 1),
        accounts_all_nonneg(vec![]),
        accounts_all_nonneg(accs.clone()),
        accounts_eq(appended.clone(), joined),
        consume_accounts(appended),
    );
    println!("nested_accs={}:{}", nested_accounts_len(vec![]), nested_accounts_len(vec![accs]));
"#;

    let actual = assert_debug_and_release_parity("list_seq_ops", &rust, main_body);
    let expected = vec![
        "empty=[]:[]:true",
        "sample=[-5, 0, 5]:3",
        "dec=[1500000, 2250000]",
        "get=-5,0,5",
        "len_eq=true,true",
        "push=[42]:[-5, 0, 5, 9]:orig=[-5, 0, 5]",
        "concat=[]:[1, 2]:[1, 2]:[1, 2, 3, 4, 5]",
        "rid=true,true",
        "eq=true,false,true,false,false",
        "neq=false,true,false,true",
        "exists=true,true",
        "mcell=2,5",
        "mconcat=4",
        "meq=true,false",
        "mpush=[[1], [2, 3]]",
        "accs=0:2500000:true:true:true:3",
        "nested_accs=0:1",
    ];
    assert_eq!(actual, expected);
}

#[test]
fn differential_z3_list_counterexamples_reproduce_rust_failures() {
    require_z3("differential_z3_list_counterexamples_reproduce_rust_failures");

    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
        }

        fn unchecked_head(xs: List<Int>) -> Int
            ensures { result == result }
        {
            xs[0]
        }

        fn unchecked_index(xs: List<Int>, i: Int) -> Int
            ensures { result == result }
        {
            xs[i]
        }

        fn off_by_one_forall(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            forall i in 0..len(xs) { xs[i + 1] >= 0 }
        }

        // Note: Symbolic unbounded `matrix: List<List<Int>>` with unguarded `matrix[0][0]` or
        // `matrix[0]` hits a Z3 `(Seq (Seq Int))` model-completion timeout when `seq.nth` is
        // asserted unconditionally alongside doubly-quantified payload bounds. Axiom fails closed
        // with `SmtResult::Unknown` (never a false `Proved`). We still verify the transpiled Rust
        // runtime panics on empty outer and empty inner lists below.
        fn unchecked_nested_cell(matrix: List<List<Int>>) -> Int
            requires { len(matrix) > 0 }
            ensures { result == result }
        {
            matrix[0][0]
        }

        fn bad_push_ensures(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
                v > 0,
            }
            ensures {
                result[len(xs)] == v,
            }
        {
            push(xs, 0)
        }

        fn bad_accounts_return() -> List<Account> {
            [Account { id: 1, balance: -1.0d }]
        }

        fn bad_nested_accounts_return() -> List<List<Account>> {
            [[Account { id: 1, balance: 0.0d }, Account { id: 2, balance: -5.0d }]]
        }

        fn consume_accounts(accounts: List<Account>) -> Int
            ensures { result == len(accounts) }
        {
            len(accounts)
        }
    "#;

    let module = parse_source(source);

    // 1. Confirm Z3 rejects each intentionally buggy function with the expected obligation kind.
    for (fn_name, expected_kind) in [
        ("unchecked_head", ObligationKind::IndexOutOfBounds),
        ("unchecked_index", ObligationKind::IndexOutOfBounds),
        ("off_by_one_forall", ObligationKind::IndexOutOfBounds),
        ("bad_push_ensures", ObligationKind::EnsuresClause(0)),
        (
            "bad_accounts_return",
            ObligationKind::TypeInvariant("Account".into()),
        ),
        (
            "bad_nested_accounts_return",
            ObligationKind::TypeInvariant("Account".into()),
        ),
    ] {
        let verif = verify_function(&module, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
        assert!(
            verif.obligations.iter().any(|ob| ob.kind == expected_kind
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
            "expected failed obligation `{expected_kind:?}` for `{fn_name}`, got: {:#?}",
            verif.obligations
        );
    }

    // Extract scalar counterexample bindings where Z3 emits them.
    // Note: Z3 `CounterExample` currently maps scalar Int/Real symbols only (`Seq` values are not
    // parsed into `HashMap<String, f64>`), so list inputs use the minimal violating witness.
    let idx_ce = match verify_function(&module, "unchecked_index").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_idx = ce_i64(&idx_ce, "i", -1);
    let idx_list_lit = if bad_idx < 0 { "vec![10]" } else { "vec![]" };

    let push_ce = match verify_function(&module, "bad_push_ensures").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_v = ce_i64(&push_ce, "v", 1);

    let rust = transpile_module(&module);
    let cases_body = format!(
        r#"
    println!("{{}}", check_panics("unchecked_head", || {{
        let _ = unchecked_head(vec![]);
    }}));
    println!("{{}}", check_panics("unchecked_index", || {{
        let _ = unchecked_index({idx_list_lit}, {bad_idx}_i64);
    }}));
    println!("{{}}", check_panics("off_by_one_forall", || {{
        let _ = off_by_one_forall(vec![42]);
    }}));
    println!("{{}}", check_panics("unchecked_nested_cell_empty_outer", || {{
        let _ = unchecked_nested_cell(vec![]);
    }}));
    println!("{{}}", check_panics("unchecked_nested_cell_empty_inner", || {{
        let _ = unchecked_nested_cell(vec![vec![]]);
    }}));
    println!("{{}}", check_panics("bad_push_ensures", || {{
        let _ = bad_push_ensures(vec![1, 2], {bad_v}_i64);
    }}));
    println!("{{}}", check_panics("bad_accounts_return", || {{
        let _ = bad_accounts_return();
    }}));
    println!("{{}}", check_panics("bad_nested_accounts_return", || {{
        let _ = bad_nested_accounts_return();
    }}));
    println!("{{}}", check_panics("consume_accounts_bad_param", || {{
        let _ = consume_accounts(vec![Account {{ id: 1, balance: -1_000_000 }}]);
    }}));
    println!("{{}}", check_panics("off_by_one_forall_empty_ok", || {{
        assert!(off_by_one_forall(vec![]));
    }}));
"#
    );

    let results = run_panic_probes("list_seq_counterexamples", &rust, &cases_body);
    assert_panicked_with(&results, "unchecked_head", "index out of bounds");
    assert_panicked_with(&results, "unchecked_index", "index out of bounds");
    assert_panicked_with(&results, "off_by_one_forall", "index out of bounds");
    assert_panicked_with(
        &results,
        "unchecked_nested_cell_empty_outer",
        "requires clause failed",
    );
    assert_panicked_with(
        &results,
        "unchecked_nested_cell_empty_inner",
        "index out of bounds",
    );
    assert_panicked_with(&results, "bad_push_ensures", "ensures clause failed");
    assert_panicked_with(
        &results,
        "bad_accounts_return",
        "return type invariant failed for `Account`",
    );
    assert_panicked_with(
        &results,
        "bad_nested_accounts_return",
        "return type invariant failed for `Account`",
    );
    assert_panicked_with(
        &results,
        "consume_accounts_bad_param",
        "type invariant failed for `Account` on parameter `accounts`",
    );
    assert_eq!(
        results
            .get("off_by_one_forall_empty_ok")
            .map(String::as_str),
        Some("NO_PANIC"),
        "vacuous forall over empty range must return true without panicking"
    );
}

#[test]
fn differential_list_vacuity_fail_closed_and_multifile_import() {
    require_z3("differential_list_vacuity_fail_closed_and_multifile_import");

    // 1. Vacuous precondition `len(xs) < 0` must fail closed as VacuousContract.
    let vacuous_mod = parse_source(
        r#"
        fn impossible_len(xs: List<Int>) -> Int
            requires { len(xs) < 0 }
            ensures { result == 42 }
        {
            0
        }
    "#,
    );
    let vac = verify_function(&vacuous_mod, "impossible_len");
    assert!(
        matches!(vac.result, SmtResult::VacuousContract { .. }),
        "expected VacuousContract for len(xs) < 0, got: {:?}",
        vac.result
    );

    // 2. Unsupported element types (`List<Float>`, `List<String>`) must fail closed as Skipped.
    for (name, src) in [
        (
            "id_floats",
            r#"
                fn id_floats(xs: List<Float>) -> List<Float>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
        (
            "id_strings",
            r#"
                fn id_strings(xs: List<String>) -> List<String>
                    ensures { len(result) == len(xs) }
                { xs }
            "#,
        ),
    ] {
        let m = parse_source(src);
        let verif = verify_function(&m, name);
        assert!(
            matches!(verif.result, SmtResult::Skipped(_)),
            "expected Skipped (fail-closed) for `{name}`, got: {:?}",
            verif.result
        );
    }

    // 3. Multi-file import support via `common::parse_multifile` (verifies harness reuse).
    let (multi_mod, loaded) = parse_multifile(
        &[
            (
                "types.ax",
                r#"
                type Item = {
                    id: Int,
                    qty: Int,
                } invariant {
                    qty >= 0,
                }
                "#,
            ),
            (
                "main.ax",
                r#"
                import "types.ax";

                fn first_qty(items: List<Item>) -> Int
                    requires { len(items) > 0 }
                    ensures { result >= 0, result == items[0].qty }
                {
                    items[0].qty
                }
                "#,
            ),
        ],
        "main.ax",
    );
    assert_eq!(loaded.len(), 2);
    verify_all_proved(&multi_mod);
    let rust = transpile_module(&multi_mod);
    let lines = assert_debug_and_release_parity(
        "multifile_list_item",
        &rust,
        r#"
    let out = first_qty(vec![Item { id: 1, qty: 7 }]);
    println!("{out}");
"#,
    );
    assert_eq!(lines, vec!["7"]);
}
