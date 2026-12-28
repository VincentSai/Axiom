mod common;

use axiom_smt::{ObligationKind, ObligationOutcome, SmtResult};
use common::{
    assert_debug_and_release_parity, assert_panicked_with, ce_i64, parse_source, require_z3,
    run_panic_probes, transpile_module, verify_all_proved, verify_function,
};

#[test]
fn differential_empty_and_reversed_ranges() {
    require_z3("differential_empty_and_reversed_ranges");

    let source = r#"
        fn empty_zero_forall() -> Bool
            ensures { result == true }
        {
            forall i in 0..0 { false }
        }

        fn empty_zero_exists() -> Bool
            ensures { result == false }
        {
            exists i in 0..0 { true }
        }

        fn empty_pos_forall() -> Bool
            ensures { result == true }
        {
            forall i in 5..5 { i != i }
        }

        fn empty_pos_exists() -> Bool
            ensures { result == false }
        {
            exists i in 5..5 { i == i }
        }

        fn reversed_pos_forall() -> Bool
            ensures { result == true }
        {
            forall i in 5..2 { false }
        }

        fn reversed_pos_exists() -> Bool
            ensures { result == false }
        {
            exists i in 5..2 { true }
        }

        fn sym_forall_empty_or_reversed(s: Int, e: Int) -> Bool
            requires { s >= e }
            ensures { result == true }
        {
            forall i in s..e { i != i }
        }

        fn sym_exists_empty_or_reversed(s: Int, e: Int) -> Bool
            requires { s >= e }
            ensures { result == false }
        {
            exists i in s..e { i == i }
        }

        fn vacuous_index_empty_forall(xs: List<Int>) -> Bool
            ensures { result == true }
        {
            forall i in 0..0 { xs[i] > 0 }
        }

        fn vacuous_index_reversed_forall(xs: List<Int>) -> Bool
            ensures { result == true }
        {
            forall i in 5..2 { xs[i] > 0 }
        }

        fn vacuous_index_sym_exists(xs: List<Int>, s: Int, e: Int) -> Bool
            requires { s >= e }
            ensures { result == false }
        {
            exists i in s..e { xs[i] > 0 }
        }

        fn vacuous_div_zero_reversed(d: Int) -> Bool
            ensures { result == true }
        {
            forall i in 5..2 { (10 / d) == 0 }
        }

        fn empty_list_forall_safe(xs: List<Int>) -> Bool
            requires { len(xs) == 0 }
            ensures { result == true }
        {
            forall i in 0..len(xs) { xs[i] > 999 }
        }

        fn empty_list_exists_false(xs: List<Int>) -> Bool
            requires { len(xs) == 0 }
            ensures { result == false }
        {
            exists i in 0..len(xs) { xs[i] == xs[i] }
        }
    "#;

    let module = parse_source(source);
    let proved = verify_all_proved(&module);
    assert_eq!(proved.len(), 14);

    let rust = transpile_module(&module);
    let main_body = r#"
    println!("lit_zero={},{}", empty_zero_forall(), empty_zero_exists());
    println!("lit_pos={},{}", empty_pos_forall(), empty_pos_exists());
    println!("rev_pos={},{}", reversed_pos_forall(), reversed_pos_exists());
    println!(
        "sym_f={},{},{},{}",
        sym_forall_empty_or_reversed(0, 0),
        sym_forall_empty_or_reversed(10, 10),
        sym_forall_empty_or_reversed(10, 3),
        sym_forall_empty_or_reversed(-2, -9),
    );
    println!(
        "sym_e={},{},{},{}",
        sym_exists_empty_or_reversed(0, 0),
        sym_exists_empty_or_reversed(10, 10),
        sym_exists_empty_or_reversed(10, 3),
        sym_exists_empty_or_reversed(-2, -9),
    );
    println!(
        "vac_idx={},{},{},{}",
        vacuous_index_empty_forall(vec![]),
        vacuous_index_reversed_forall(vec![]),
        vacuous_index_sym_exists(vec![], 4, 4),
        vacuous_index_sym_exists(vec![], 9, -1),
    );
    println!("vac_div={}", vacuous_div_zero_reversed(0));
    println!(
        "empty_list={},{}",
        empty_list_forall_safe(vec![]),
        empty_list_exists_false(vec![]),
    );
"#;

    let actual = assert_debug_and_release_parity("quant_empty_reversed", &rust, main_body);
    let expected = vec![
        "lit_zero=true,false",
        "lit_pos=true,false",
        "rev_pos=true,false",
        "sym_f=true,true,true,true",
        "sym_e=false,false,false,false",
        "vac_idx=true,true,false,false",
        "vac_div=true",
        "empty_list=true,false",
    ];
    assert_eq!(actual, expected);
}

#[test]
fn differential_negative_extreme_i64_and_nested_quantifiers() {
    require_z3("differential_negative_extreme_i64_and_nested_quantifiers");

    let valid_source = r#"
        fn neg_forall_bounds() -> Bool
            ensures { result == true }
        {
            forall i in -5..0 { i >= -5 && i < 0 }
        }

        fn neg_exists_hit() -> Bool
            ensures { result == true }
        {
            exists i in -5..-2 { i == -3 }
        }

        fn neg_exists_exclusive_upper() -> Bool
            ensures { result == false }
        {
            exists i in -5..-2 { i == -2 }
        }

        fn neg_reversed_forall() -> Bool
            ensures { result == true }
        {
            forall i in -2..-5 { false }
        }

        fn neg_reversed_exists() -> Bool
            ensures { result == false }
        {
            exists i in -2..-5 { true }
        }

        fn neg_cross_zero() -> Bool
            ensures { result == true }
        {
            forall i in -3..3 { i >= -3 && i <= 2 }
        }

        fn neg_shifted_list_index(xs: List<Int>) -> Bool
            ensures { result == true }
        {
            forall i in -len(xs)..0 { xs[i + len(xs)] == xs[i + len(xs)] }
        }

        fn i64_max_empty_forall() -> Bool
            ensures { result == true }
        {
            forall i in 9223372036854775807..9223372036854775807 { false }
        }

        fn i64_max_empty_exists() -> Bool
            ensures { result == false }
        {
            exists i in 9223372036854775807..9223372036854775807 { true }
        }

        fn i64_min_empty_forall() -> Bool
            ensures { result == true }
        {
            forall i in (-9223372036854775807 - 1)..(-9223372036854775807 - 1) { false }
        }

        fn i64_min_empty_exists() -> Bool
            ensures { result == false }
        {
            exists i in (-9223372036854775807 - 1)..(-9223372036854775807 - 1) { true }
        }

        fn i64_reversed_extremes_forall() -> Bool
            ensures { result == true }
        {
            forall i in 9223372036854775807..(-9223372036854775807 - 1) { false }
        }

        fn i64_reversed_extremes_exists() -> Bool
            ensures { result == false }
        {
            exists i in 9223372036854775807..(-9223372036854775807 - 1) { true }
        }

        fn i64_near_min_forall() -> Bool
            ensures { result == true }
        {
            forall i in (-9223372036854775807 - 1)..-9223372036854775806 { i < -9223372036854775806 }
        }

        fn i64_near_min_exists() -> Bool
            ensures { result == true }
        {
            exists i in (-9223372036854775807 - 1)..-9223372036854775806 {
                i == (-9223372036854775807 - 1)
            }
        }

        fn i64_near_max_forall() -> Bool
            ensures { result == true }
        {
            forall i in 9223372036854775805..9223372036854775807 {
                i >= 9223372036854775805 && i < 9223372036854775807
            }
        }

        fn i64_near_max_exists() -> Bool
            ensures { result == true }
        {
            exists i in 9223372036854775805..9223372036854775807 { i == 9223372036854775806 }
        }

        fn i64_range_prevents_i32_overflow() -> Bool
            ensures { result == true }
        {
            forall i in 0..4 { i * 1000000000 >= 0 }
        }

        fn i64_full_span_exists_first() -> Bool
            ensures { result == true }
        {
            exists i in (-9223372036854775807 - 1)..9223372036854775807 {
                i == (-9223372036854775807 - 1)
            }
        }

        fn i64_full_span_forall_fails_first() -> Bool
            ensures { result == false }
        {
            forall i in (-9223372036854775807 - 1)..9223372036854775807 { i == 0 }
        }

        fn endpoint_add_guarded(x: Int) -> Bool
            requires { x < 9223372036854775807 }
            ensures { result == true }
        {
            forall i in x..(x + 1) { i == x }
        }

        fn endpoint_sub_guarded(x: Int) -> Bool
            requires { x > (-9223372036854775807 - 1) }
            ensures { result == true }
        {
            exists i in (x - 1)..x { i == x - 1 }
        }

        fn nested_forall_forall() -> Bool
            ensures { result == true }
        {
            forall i in 0..3 { forall j in 0..3 { i + j <= 4 } }
        }

        fn nested_forall_exists() -> Bool
            ensures { result == true }
        {
            forall i in 0..3 { exists j in 0..3 { i == j } }
        }

        fn nested_exists_forall_true() -> Bool
            ensures { result == true }
        {
            exists i in 0..3 { forall j in 0..3 { i <= j } }
        }

        fn nested_exists_forall_false() -> Bool
            ensures { result == false }
        {
            exists i in 0..3 { forall j in 0..3 { i > j } }
        }

        fn nested_outer_empty() -> Bool
            ensures { result == true }
        {
            forall i in 0..0 { exists j in 0..5 { j == 100 } }
        }

        fn nested_inner_empty_false() -> Bool
            ensures { result == false }
        {
            forall i in 0..3 { exists j in 5..5 { true } }
        }

        fn nested_dependent_bound() -> Bool
            ensures { result == true }
        {
            forall i in 0..4 { forall j in 0..i { j < i } }
        }

        fn nested_shadowed_var() -> Bool
            ensures { result == true }
        {
            forall i in 0..3 { forall i in 0..2 { i >= 0 && i < 2 } }
        }

        fn nested_ragged_matrix_safe(matrix: List<List<Int>>) -> Bool
            ensures { result == true }
        {
            forall r in 0..len(matrix) {
                forall c in 0..len(matrix[r]) { matrix[r][c] == matrix[r][c] }
            }
        }
    "#;

    let valid_mod = parse_source(valid_source);
    let proved = verify_all_proved(&valid_mod);
    assert_eq!(proved.len(), 31);

    let rust = transpile_module(&valid_mod);
    let main_body = r#"
    println!(
        "neg={},{},{},{},{},{},{},{}",
        neg_forall_bounds(),
        neg_exists_hit(),
        neg_exists_exclusive_upper(),
        neg_reversed_forall(),
        neg_reversed_exists(),
        neg_cross_zero(),
        neg_shifted_list_index(vec![]),
        neg_shifted_list_index(vec![10, 20, 30]),
    );
    println!(
        "ext_empty={},{},{},{},{},{}",
        i64_max_empty_forall(),
        i64_max_empty_exists(),
        i64_min_empty_forall(),
        i64_min_empty_exists(),
        i64_reversed_extremes_forall(),
        i64_reversed_extremes_exists(),
    );
    println!(
        "ext_span={},{},{},{},{},{},{}",
        i64_near_min_forall(),
        i64_near_min_exists(),
        i64_near_max_forall(),
        i64_near_max_exists(),
        i64_range_prevents_i32_overflow(),
        i64_full_span_exists_first(),
        i64_full_span_forall_fails_first(),
    );
    println!(
        "ep_guard={},{},{},{}",
        endpoint_add_guarded(i64::MIN),
        endpoint_add_guarded(i64::MAX - 1),
        endpoint_sub_guarded(i64::MIN + 1),
        endpoint_sub_guarded(i64::MAX),
    );
    println!(
        "nested={},{},{},{},{},{},{},{},{},{}",
        nested_forall_forall(),
        nested_forall_exists(),
        nested_exists_forall_true(),
        nested_exists_forall_false(),
        nested_outer_empty(),
        nested_inner_empty_false(),
        nested_dependent_bound(),
        nested_shadowed_var(),
        nested_ragged_matrix_safe(vec![]),
        nested_ragged_matrix_safe(vec![vec![], vec![1, 2], vec![3]]),
    );
"#;

    let actual = assert_debug_and_release_parity("quant_neg_extreme_nested", &rust, main_body);
    let expected = vec![
        "neg=true,true,false,true,false,true,true,true",
        "ext_empty=true,false,true,false,true,false",
        "ext_span=true,true,true,true,true,true,false",
        "ep_guard=true,true,true,true",
        "nested=true,true,true,false,true,false,true,true,true,true",
    ];
    assert_eq!(actual, expected);

    // Overflow-prone range endpoints must be rejected by Z3 and panic in debug Rust.
    let overflow_source = r#"
        fn endpoint_add_overflow(x: Int) -> Bool
            ensures { result == result }
        {
            forall i in x..(x + 1) { i == x }
        }

        fn endpoint_sub_overflow(x: Int) -> Bool
            ensures { result == result }
        {
            forall i in (x - 1)..x { i == x - 1 }
        }
    "#;
    let overflow_mod = parse_source(overflow_source);
    for fn_name in ["endpoint_add_overflow", "endpoint_sub_overflow"] {
        let verif = verify_function(&overflow_mod, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
        assert!(
            verif
                .obligations
                .iter()
                .any(|ob| ob.kind == ObligationKind::Overflow
                    && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
            "expected failed Overflow obligation for `{fn_name}`, got: {:#?}",
            verif.obligations
        );
    }

    let overflow_rust = transpile_module(&overflow_mod);
    let cases_body = r#"
    println!("{}", check_panics("add_overflow", || {
        let _ = endpoint_add_overflow(i64::MAX);
    }));
    println!("{}", check_panics("sub_overflow", || {
        let _ = endpoint_sub_overflow(i64::MIN);
    }));
    println!("{}", check_panics("add_ok", || {
        assert!(endpoint_add_overflow(i64::MAX - 1));
    }));
    println!("{}", check_panics("sub_ok", || {
        assert!(endpoint_sub_overflow(i64::MIN + 1));
    }));
"#;
    let panic_results = run_panic_probes("quant_endpoint_overflow", &overflow_rust, cases_body);
    assert_panicked_with(&panic_results, "add_overflow", "overflow");
    assert_panicked_with(&panic_results, "sub_overflow", "overflow");
    assert_eq!(
        panic_results.get("add_ok").map(String::as_str),
        Some("NO_PANIC")
    );
    assert_eq!(
        panic_results.get("sub_ok").map(String::as_str),
        Some("NO_PANIC")
    );
}

#[test]
fn differential_oob_indexing_inside_quantifiers() {
    require_z3("differential_oob_indexing_inside_quantifiers");

    let source = r#"
        fn off_by_one_forall(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            forall i in 0..len(xs) { xs[i + 1] >= 0 }
        }

        fn off_by_one_exists(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            exists i in 0..len(xs) { xs[i + 1] == 0 }
        }

        fn inclusive_upper_forall(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            forall i in 0..(len(xs) + 1) { xs[i] >= 0 }
        }

        fn inclusive_upper_exists(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            exists i in 0..(len(xs) + 1) { xs[i] == 0 }
        }

        fn negative_start_forall(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            forall i in -1..len(xs) { xs[i] >= 0 }
        }

        fn negative_start_exists(xs: List<Int>) -> Bool
            ensures { result == result }
        {
            exists i in -1..len(xs) { xs[i] == 0 }
        }

        fn unguarded_nested_forall(matrix: List<List<Int>>) -> Bool
            ensures { result == result }
        {
            forall r in 0..len(matrix) {
                forall c in 0..len(matrix) { matrix[r][c] >= 0 }
            }
        }

        fn unguarded_forall_in_requires(xs: List<Int>, n: Int) -> Int
            requires {
                n >= 0,
                forall i in 0..n { xs[i] >= 0 },
            }
            ensures { result == n }
        {
            n
        }

        fn unguarded_exists_in_ensures(xs: List<Int>, n: Int) -> List<Int>
            requires { n >= 0 }
            ensures { exists i in 0..n { result[i] == 0 } }
        {
            xs
        }

        fn short_circuit_and_guarded_forall(xs: List<Int>, n: Int) -> Bool
            requires { n >= 0 }
            ensures { result == result }
        {
            forall i in 0..n { (i < len(xs)) && (xs[i] >= 0) }
        }

        fn implies_guarded_forall(xs: List<Int>, n: Int) -> Bool
            requires { n >= 0 }
            ensures { result == result }
        {
            forall i in 0..n { (i < len(xs)) => (xs[i] >= 0) }
        }
    "#;

    let module = parse_source(source);

    // Every unguarded indexing function in a body or `ensures` must fail Z3 with IndexOutOfBounds.
    // For `unguarded_forall_in_requires`, Z3 rejects the precondition via RequiresWellFormedness
    // and records the underlying IndexOutOfBounds obligation as skipped due to ill-formed precondition.
    for fn_name in [
        "off_by_one_forall",
        "off_by_one_exists",
        "inclusive_upper_forall",
        "inclusive_upper_exists",
        "negative_start_forall",
        "negative_start_exists",
        "unguarded_nested_forall",
        "unguarded_forall_in_requires",
        "unguarded_exists_in_ensures",
    ] {
        let verif = verify_function(&module, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
        if fn_name == "unguarded_forall_in_requires" {
            assert!(
                verif
                    .obligations
                    .iter()
                    .any(|ob| ob.kind == ObligationKind::RequiresWellFormedness
                        && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
                "expected failed RequiresWellFormedness obligation for `{fn_name}`, got: {:#?}",
                verif.obligations
            );
            assert!(
                verif
                    .obligations
                    .iter()
                    .any(|ob| ob.kind == ObligationKind::IndexOutOfBounds),
                "expected IndexOutOfBounds obligation to be recorded for `{fn_name}`, got: {:#?}",
                verif.obligations
            );
        } else {
            assert!(
                verif
                    .obligations
                    .iter()
                    .any(|ob| ob.kind == ObligationKind::IndexOutOfBounds
                        && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
                "expected failed IndexOutOfBounds obligation for `{fn_name}`, got: {:#?}",
                verif.obligations
            );
        }
    }

    // Short-circuit guarded quantifiers must prove cleanly.
    for fn_name in ["short_circuit_and_guarded_forall", "implies_guarded_forall"] {
        let verif = verify_function(&module, fn_name);
        assert!(
            verif.result.is_proved(),
            "expected Z3 Proved for guarded quantifier `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
    }

    let rust = transpile_module(&module);
    let cases_body = r#"
    println!("{}", check_panics("off_by_one_forall", || {
        let _ = off_by_one_forall(vec![42]);
    }));
    println!("{}", check_panics("off_by_one_forall_empty_ok", || {
        assert!(off_by_one_forall(vec![]));
    }));
    println!("{}", check_panics("off_by_one_exists", || {
        let _ = off_by_one_exists(vec![42]);
    }));
    println!("{}", check_panics("off_by_one_exists_empty_ok", || {
        assert!(!off_by_one_exists(vec![]));
    }));
    println!("{}", check_panics("inclusive_upper_forall", || {
        let _ = inclusive_upper_forall(vec![]);
    }));
    println!("{}", check_panics("inclusive_upper_exists", || {
        let _ = inclusive_upper_exists(vec![1]);
    }));
    println!("{}", check_panics("negative_start_forall", || {
        let _ = negative_start_forall(vec![1]);
    }));
    println!("{}", check_panics("negative_start_exists", || {
        let _ = negative_start_exists(vec![1]);
    }));
    println!("{}", check_panics("unguarded_nested_forall", || {
        let _ = unguarded_nested_forall(vec![vec![]]);
    }));
    println!("{}", check_panics("unguarded_forall_in_requires", || {
        let _ = unguarded_forall_in_requires(vec![1], 2);
    }));
    println!("{}", check_panics("unguarded_exists_in_ensures", || {
        let _ = unguarded_exists_in_ensures(vec![1], 2);
    }));
    println!("{}", check_panics("guarded_and_ok", || {
        assert!(!short_circuit_and_guarded_forall(vec![1, 2], 5));
        assert!(short_circuit_and_guarded_forall(vec![1, 2], 2));
    }));
    println!("{}", check_panics("guarded_implies_ok", || {
        assert!(implies_guarded_forall(vec![1, 2], 5));
        assert!(!implies_guarded_forall(vec![1, -2], 5));
    }));
"#;

    let results = run_panic_probes("quant_oob_probes", &rust, cases_body);
    for probe in [
        "off_by_one_forall",
        "off_by_one_exists",
        "inclusive_upper_forall",
        "inclusive_upper_exists",
        "negative_start_forall",
        "negative_start_exists",
        "unguarded_nested_forall",
        "unguarded_forall_in_requires",
        "unguarded_exists_in_ensures",
    ] {
        assert_panicked_with(&results, probe, "index out of bounds");
    }
    for ok_probe in [
        "off_by_one_forall_empty_ok",
        "off_by_one_exists_empty_ok",
        "guarded_and_ok",
        "guarded_implies_ok",
    ] {
        assert_eq!(
            results.get(ok_probe).map(String::as_str),
            Some("NO_PANIC"),
            "expected `{ok_probe}` not to panic"
        );
    }
}

#[test]
fn differential_quantifiers_in_requires_ensures_and_bodies() {
    require_z3("differential_quantifiers_in_requires_ensures_and_bodies");

    let valid_source = r#"
        fn req_forall_head_nonneg(xs: List<Int>) -> Int
            requires {
                len(xs) > 0,
                forall i in 0..len(xs) { xs[i] >= 0 },
            }
            ensures { result >= 0 }
        {
            xs[0]
        }

        fn req_exists_has_positive(xs: List<Int>) -> Bool
            requires {
                exists i in 0..len(xs) { xs[i] > 0 },
            }
            ensures {
                result == true,
                len(xs) > 0,
            }
        {
            len(xs) > 0
        }

        fn ens_make_nonneg_pair(a: Int, b: Int) -> List<Int>
            requires { a >= 0, b >= 0 }
            ensures {
                len(result) == 2,
                forall i in 0..len(result) { result[i] >= 0 },
                exists i in 0..len(result) { result[i] == b },
            }
        {
            [a, b]
        }

        fn ens_push_preserves_pos(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
                forall i in 0..len(xs) { xs[i] > 0 },
                v > 0,
            }
            ensures {
                len(result) == len(xs) + 1,
                forall i in 0..len(result) { result[i] > 0 },
                exists i in 0..len(result) { result[i] == v },
            }
        {
            push(xs, v)
        }

        fn body_all_positive(xs: List<Int>) -> Bool
            ensures { result == forall i in 0..len(xs) { xs[i] > 0 } }
        {
            forall i in 0..len(xs) { xs[i] > 0 }
        }

        fn body_any_eq(xs: List<Int>, target: Int) -> Bool
            ensures { result == exists i in 0..len(xs) { xs[i] == target } }
        {
            exists i in 0..len(xs) { xs[i] == target }
        }

        fn body_de_morgan_equiv(xs: List<Int>) -> Bool
            ensures { result == true }
        {
            !(forall i in 0..len(xs) { xs[i] > 0 }) == (exists i in 0..len(xs) { xs[i] <= 0 })
        }
    "#;

    let valid_mod = parse_source(valid_source);
    let proved = verify_all_proved(&valid_mod);
    assert_eq!(proved.len(), 7);

    let valid_rust = transpile_module(&valid_mod);
    let main_body = r#"
    println!("req_head={}", req_forall_head_nonneg(vec![0, 5, 9]));
    println!("req_exists={}", req_exists_has_positive(vec![-1, 0, 3]));
    println!("ens_pair={:?}", ens_make_nonneg_pair(0, 7));
    println!("ens_push={:?}", ens_push_preserves_pos(vec![1, 2], 4));
    println!(
        "all_pos={},{},{},{}",
        body_all_positive(vec![]),
        body_all_positive(vec![1, 2]),
        body_all_positive(vec![1, 0]),
        body_all_positive(vec![-1]),
    );
    println!(
        "any_eq={},{},{},{}",
        body_any_eq(vec![], 5),
        body_any_eq(vec![1, 5, 9], 5),
        body_any_eq(vec![1, 5, 9], 6),
        body_any_eq(vec![-3], -3),
    );
    println!(
        "dm={},{},{}",
        body_de_morgan_equiv(vec![]),
        body_de_morgan_equiv(vec![1, 2, 3]),
        body_de_morgan_equiv(vec![1, 0, 3]),
    );
"#;
    let actual = assert_debug_and_release_parity("quant_positions_valid", &valid_rust, main_body);
    let expected = vec![
        "req_head=0",
        "req_exists=true",
        "ens_pair=[0, 7]",
        "ens_push=[1, 2, 4]",
        "all_pos=true,true,false,false",
        "any_eq=false,true,false,true",
        "dm=true,true,true",
    ];
    assert_eq!(actual, expected);

    // Buggy variants across requires, ensures, and body positions.
    let buggy_source = r#"
        fn bad_after_forall_req(xs: List<Int>) -> Int
            requires {
                len(xs) > 0,
                forall i in 0..len(xs) { xs[i] >= 0 },
            }
            ensures { result > 0 }
        {
            xs[0]
        }

        fn bad_after_exists_req(xs: List<Int>) -> Int
            requires {
                len(xs) > 0,
                exists i in 0..len(xs) { xs[i] > 0 },
            }
            ensures { result > 0 }
        {
            xs[0]
        }

        fn bad_ensures_forall(xs: List<Int>, v: Int) -> List<Int>
            requires {
                len(xs) < 1000000,
                forall i in 0..len(xs) { xs[i] > 0 },
            }
            ensures { forall i in 0..len(result) { result[i] > 0 } }
        {
            push(xs, v)
        }

        fn bad_ensures_exists(a: Int, b: Int) -> List<Int>
            ensures { exists i in 0..len(result) { result[i] == 99 } }
        {
            [a, b]
        }

        fn bad_body_all_positive(xs: List<Int>) -> Bool
            ensures { result == forall i in 0..len(xs) { xs[i] > 0 } }
        {
            forall i in 0..len(xs) { xs[i] >= 0 }
        }

        fn bad_body_any_eq(xs: List<Int>, target: Int) -> Bool
            ensures { result == exists i in 0..len(xs) { xs[i] == target } }
        {
            exists i in 0..len(xs) { xs[i] >= target }
        }
    "#;

    let buggy_mod = parse_source(buggy_source);
    for fn_name in [
        "bad_after_forall_req",
        "bad_after_exists_req",
        "bad_ensures_forall",
        "bad_ensures_exists",
        "bad_body_all_positive",
        "bad_body_any_eq",
    ] {
        let verif = verify_function(&buggy_mod, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
    }

    let push_ce = match verify_function(&buggy_mod, "bad_ensures_forall").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_v = ce_i64(&push_ce, "v", 0);

    let pair_ce = match verify_function(&buggy_mod, "bad_ensures_exists").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_a = ce_i64(&pair_ce, "a", 0);
    let bad_b = ce_i64(&pair_ce, "b", 1);

    let any_ce = match verify_function(&buggy_mod, "bad_body_any_eq").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_target = ce_i64(&any_ce, "target", 0);
    let bigger_val = bad_target.saturating_add(1);
    let bad_xs_for_any = if bad_target == i64::MAX {
        "vec![]"
    } else {
        "bigger"
    };

    let buggy_rust = transpile_module(&buggy_mod);
    let cases_body = format!(
        r#"
    println!("{{}}", check_panics("bad_after_forall_req", || {{
        let _ = bad_after_forall_req(vec![0]);
    }}));
    println!("{{}}", check_panics("bad_after_exists_req", || {{
        let _ = bad_after_exists_req(vec![0, 1]);
    }}));
    println!("{{}}", check_panics("bad_ensures_forall", || {{
        let _ = bad_ensures_forall(vec![1], {bad_v}_i64);
    }}));
    println!("{{}}", check_panics("bad_ensures_exists", || {{
        let _ = bad_ensures_exists({bad_a}_i64, {bad_b}_i64);
    }}));
    println!("{{}}", check_panics("bad_body_all_positive", || {{
        let _ = bad_body_all_positive(vec![0]);
    }}));
    let bigger = vec![{bigger_val}_i64];
    println!("{{}}", check_panics("bad_body_any_eq", || {{
        let _ = bad_body_any_eq({bad_xs_for_any}, {bad_target}_i64);
    }}));
"#
    );

    let panic_results = run_panic_probes("quant_positions_buggy", &buggy_rust, &cases_body);
    for probe in [
        "bad_after_forall_req",
        "bad_after_exists_req",
        "bad_ensures_forall",
        "bad_ensures_exists",
        "bad_body_all_positive",
        "bad_body_any_eq",
    ] {
        assert_panicked_with(&panic_results, probe, "ensures clause failed");
    }

    // Also confirm valid `requires` checks fail at runtime when violated.
    let req_cases = r#"
    println!("{}", check_panics("req_forall_violated", || {
        let _ = req_forall_head_nonneg(vec![1, -1]);
    }));
    println!("{}", check_panics("req_exists_violated_nonempty", || {
        let _ = req_exists_has_positive(vec![0, -2]);
    }));
    println!("{}", check_panics("req_exists_violated_empty", || {
        let _ = req_exists_has_positive(vec![]);
    }));
"#;
    let req_results = run_panic_probes("quant_req_runtime_checks", &valid_rust, req_cases);
    for probe in [
        "req_forall_violated",
        "req_exists_violated_nonempty",
        "req_exists_violated_empty",
    ] {
        assert_panicked_with(&req_results, probe, "requires clause failed");
    }
}
