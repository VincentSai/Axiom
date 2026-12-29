use axiom_parser::parse_module;
use axiom_smt::{
    find_z3_executable, verify_function_with_obligations, ObligationKind, ObligationOutcome,
    SmtResult,
};

fn verify_named(source: &str, name: &str) -> (SmtResult, Vec<axiom_smt::ObligationReport>) {
    let module = parse_module(source).expect("module should parse");
    let func = module
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("function `{name}` not found"));
    verify_function_with_obligations(func, &module)
}

#[test]
fn proves_t04_tiered_prorate_exact_residual_over_full_nonneg_i64() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        fn t04_tiered_prorate(amount_cents: Int) -> Int
            requires { amount_cents >= 0 }
            ensures {
                result == (amount_cents / 10000) * 251 + ((amount_cents % 10000) * 251) / 10000,
                result >= 0,
                result <= amount_cents,
            }
        {
            mul_div_floor(amount_cents, 251, 10000)
        }
    "#;
    let (res, obs) = verify_named(src, "t04_tiered_prorate");
    assert!(
        res.is_proved(),
        "expected Proved for t04_tiered_prorate, got {res:?}\n{obs:#?}"
    );
}

#[test]
fn proves_negative_dividend_floor_and_decimal_scaling() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        fn neg_floor() -> Int
            ensures { result == -4 }
        {
            mul_div_floor(-7, 1, 2)
        }

        fn neg_mul_floor() -> Int
            ensures { result == -2 }
        {
            mul_div_floor(-3, 1, 2)
        }

        fn dec_scaling() -> Decimal
            ensures { result == 2.51d }
        {
            mul_div_floor(100.0d, 251, 10000)
        }

        fn dec_neg_floor() -> Decimal
            ensures { result == -0.000004d }
        {
            mul_div_floor(-0.000007d, 1, 2)
        }
    "#;
    for name in ["neg_floor", "neg_mul_floor", "dec_scaling", "dec_neg_floor"] {
        let (res, obs) = verify_named(src, name);
        assert!(
            res.is_proved(),
            "expected Proved for `{name}`, got {res:?}\n{obs:#?}"
        );
    }
}

#[test]
fn proves_mul_div_floor_in_contracts_and_ghost_fn() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        ghost fn expected_fee(amount: Int, bps: Int) -> Int {
            mul_div_floor(amount, bps, 10000)
        }

        fn compute_fee(amount: Int, bps: Int) -> Int
            requires { amount >= 0, bps >= 0, bps <= 10000 }
            ensures { result == expected_fee(amount, bps), result == mul_div_floor(amount, bps, 10000) }
        {
            mul_div_floor(amount, bps, 10000)
        }
    "#;
    let (res, obs) = verify_named(src, "compute_fee");
    assert!(
        res.is_proved(),
        "expected Proved for compute_fee with ghost fn & contract mul_div_floor, got {res:?}\n{obs:#?}"
    );
}

#[test]
fn rejects_zero_and_negative_divisor_as_div_by_zero() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        fn div_zero(a: Int) -> Int
            ensures { result == result }
        {
            mul_div_floor(a, 1, 0)
        }

        fn div_neg(a: Int) -> Int
            ensures { result == result }
        {
            mul_div_floor(a, 1, -2)
        }
    "#;
    for name in ["div_zero", "div_neg"] {
        let (res, obs) = verify_named(src, name);
        assert!(
            matches!(res, SmtResult::CounterExample(_)),
            "expected CounterExample for `{name}`, got {res:?}\n{obs:#?}"
        );
        let failed_kinds: Vec<&ObligationKind> = obs
            .iter()
            .filter(|o| matches!(o.outcome, ObligationOutcome::Failed { .. }))
            .map(|o| &o.kind)
            .collect();
        assert!(
            failed_kinds
                .iter()
                .any(|k| matches!(k, ObligationKind::DivByZero)),
            "expected DivByZero failure for `{name}`, got {failed_kinds:?}"
        );
    }
}

#[test]
fn rejects_overflowing_result_as_overflow() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        fn overflow_max() -> Int
            ensures { result >= 0 }
        {
            mul_div_floor(9223372036854775807, 2, 1)
        }
    "#;
    let (res, obs) = verify_named(src, "overflow_max");
    assert!(
        matches!(res, SmtResult::CounterExample(_)),
        "expected CounterExample for overflow_max, got {res:?}\n{obs:#?}"
    );
    let failed_kinds: Vec<&ObligationKind> = obs
        .iter()
        .filter(|o| matches!(o.outcome, ObligationOutcome::Failed { .. }))
        .map(|o| &o.kind)
        .collect();
    assert!(
        failed_kinds
            .iter()
            .any(|k| matches!(k, ObligationKind::Overflow)),
        "expected Overflow failure for overflow_max, got {failed_kinds:?}"
    );
}

#[test]
fn user_function_shadows_mul_div_floor_in_smt() {
    assert!(find_z3_executable().is_some(), "Z3 is required");
    let src = r#"
        fn mul_div_floor(a: Int, b: Int, c: Int) -> Int
            ensures { result == 7 }
        {
            7
        }

        fn caller() -> Int
            ensures { result == 7 }
        {
            mul_div_floor(1, 2, 0)
        }
    "#;
    let (res, obs) = verify_named(src, "caller");
    assert!(
        res.is_proved(),
        "shadowed user function must take precedence over built-in, got {res:?}\n{obs:#?}"
    );
}
