mod common;

use common::{
    assert_debug_and_release_parity, assert_panicked_with, parse_source, require_z3,
    run_panic_probes, transpile_module, verify_all_proved,
};

#[test]
fn differential_mul_div_floor_int_decimal_and_tiered_fees() {
    require_z3("differential_mul_div_test");
    let src = r#"
        fn scale_int(a: Int, b: Int, c: Int) -> Int
            requires { c > 0, c >= b, b >= 0, a >= -9223372036854775807 }
            ensures {
                (a >= 0) => (result >= 0),
                (a < 0) => (result <= 0),
            }
        {
            mul_div_floor(a, b, c)
        }

        fn floor_half(a: Int) -> Int
            requires { a >= -9223372036854775807 }
            ensures {
                result * 2 <= a,
                a - result * 2 < 2,
            }
        {
            mul_div_floor(a, 1, 2)
        }

        fn scale_dec(amount: Decimal, bps: Int) -> Decimal
            requires { bps >= 0, bps <= 10000 }
            ensures {
                (amount >= 0.0d) => (result >= 0.0d),
                (amount < 0.0d) => (result <= 0.0d),
            }
        {
            mul_div_floor(amount, bps, 10000)
        }

        fn t04_tiered_fee(amount_cents: Int) -> Int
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

    let module = parse_source(src);
    let proved = verify_all_proved(&module);
    assert_eq!(proved.len(), 4);

    let rust = transpile_module(&module);
    let lines = assert_debug_and_release_parity(
        "mul_div_floor_parity",
        &rust,
        r#"
    assert_eq!(scale_int(0, 251, 10000), 0);
    assert_eq!(scale_int(1, 251, 10000), 0);
    assert_eq!(scale_int(i64::MAX, 10000, 10000), i64::MAX);
    assert_eq!(scale_int(i64::MIN + 1, 10000, 10000), i64::MIN + 1);
    assert_eq!(scale_int(-7, 1, 2), -4);
    assert_eq!(floor_half(0), 0);
    assert_eq!(floor_half(1), 0);
    assert_eq!(floor_half(-1), -1);
    assert_eq!(floor_half(-7), -4);
    assert_eq!(floor_half(i64::MAX), i64::MAX / 2);
    assert_eq!(floor_half(i64::MIN + 1), -4611686018427387904);
    assert_eq!(scale_dec(100_000_000, 251), 2_510_000);
    assert_eq!(scale_dec(0, 251), 0);
    assert_eq!(scale_dec(1, 251), 0);
    assert_eq!(scale_dec(-7, 5000), -4);
    assert_eq!(scale_dec(i64::MAX, 251), ((i64::MAX as i128 * 251) / 10000) as i64);
    assert_eq!(scale_dec(i64::MIN + 1, 251), (((i64::MIN + 1) as i128 * 251).div_euclid(10000)) as i64);
    assert_eq!(t04_tiered_fee(0), 0);
    assert_eq!(t04_tiered_fee(1), 0);
    assert_eq!(t04_tiered_fee(10000), 251);
    assert_eq!(t04_tiered_fee(i64::MAX), ((i64::MAX as i128 * 251) / 10000) as i64);
    println!("ok_int={}", scale_int(-7, 1, 2));
    println!("ok_max={}", t04_tiered_fee(i64::MAX));
    println!("ok_dec={}", scale_dec(100_000_000, 251));
    println!("ok_min={}", floor_half(i64::MIN + 1));
"#,
    );
    assert_eq!(
        lines,
        vec![
            "ok_int=-4",
            &format!("ok_max={}", (i64::MAX as i128 * 251) / 10000),
            "ok_dec=2510000",
            "ok_min=-4611686018427387904",
        ]
    );
}

#[test]
fn differential_mul_div_floor_nested_and_debug_panics() {
    let src = r#"
        fn unchecked_mdf(a: Int, b: Int, c: Int) -> Int {
            mul_div_floor(a, b, c)
        }

        fn nested_mdf(a: Int, b: Int, c: Int) -> Int {
            mul_div_floor(mul_div_floor(a, b, c), 1, 2) + 1
        }
    "#;
    let module = parse_source(src);
    let rust = transpile_module(&module);

    let outcomes = run_panic_probes(
        "mul_div_floor_panics",
        &rust,
        r#"
    println!("{}", check_panics("nested_ok", || {
        assert_eq!(nested_mdf(-7, 1, 2), -1);
    }));
    println!("{}", check_panics("div_zero", || {
        let _ = unchecked_mdf(10, 1, 0);
    }));
    println!("{}", check_panics("div_neg", || {
        let _ = unchecked_mdf(10, 1, -3);
    }));
    println!("{}", check_panics("overflow", || {
        let _ = unchecked_mdf(i64::MAX, 2, 1);
    }));
"#,
    );
    assert_eq!(
        outcomes.get("nested_ok").map(String::as_str),
        Some("NO_PANIC")
    );
    assert_panicked_with(
        &outcomes,
        "div_zero",
        "mul_div_floor divisor must be positive",
    );
    assert_panicked_with(
        &outcomes,
        "div_neg",
        "mul_div_floor divisor must be positive",
    );
    assert_panicked_with(&outcomes, "overflow", "mul_div_floor result overflowed i64");
}
