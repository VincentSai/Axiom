use std::fs;
use std::process::Command;

use axiom_parser::parse_module;
use axiom_transpiler::{transpile_to_rust, TranspileError};

fn compile_and_run(name: &str, axiom_src: &str, main_body: &str) -> String {
    let module = parse_module(axiom_src).expect("Axiom source must parse");
    let rust = transpile_to_rust(&module).expect("Axiom source must transpile");

    let temp_dir = std::env::temp_dir().join(format!(
        "axiom_soundness_transpile_{}_{}",
        std::process::id(),
        name
    ));
    fs::create_dir_all(&temp_dir).expect("failed to create temp dir");

    let rust_path = temp_dir.join(format!("{name}.rs"));
    let exe_path = temp_dir.join(format!("{name}{}", if cfg!(windows) { ".exe" } else { "" }));

    fs::write(
        &rust_path,
        format!("{rust}\nfn main() {{\n{main_body}\n}}\n"),
    )
    .expect("failed to write generated rust");

    let compiled = Command::new("rustc")
        .args(["--edition=2021", "-A", "warnings"])
        .arg(&rust_path)
        .arg("-o")
        .arg(&exe_path)
        .output()
        .expect("failed to invoke rustc");

    assert!(
        compiled.status.success(),
        "rustc failed for `{name}`:\nstdout:\n{}\nstderr:\n{}\n\ngenerated:\n{rust}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );

    let ran = Command::new(&exe_path)
        .output()
        .expect("failed to run compiled binary");

    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        ran.status.success(),
        "binary `{name}` failed with status {:?}:\nstderr:\n{}",
        ran.status.code(),
        String::from_utf8_lossy(&ran.stderr)
    );

    String::from_utf8_lossy(&ran.stdout).trim().to_string()
}

#[test]
fn enum_variant_payload_decimal_is_scaled_accurately() {
    let src = r#"
        type Fee = | Flat(amount: Decimal) | None

        fn double_fee(f: Fee) -> Decimal {
            match f {
                Fee.Flat(a) => a * 2.0d,
                Fee.None => 0.0d
            }
        }
    "#;

    let out = compile_and_run(
        "enum_decimal_payload",
        src,
        r#"
        assert_eq!(double_fee(Fee::Flat(10_500_000)), 21_000_000);
        assert_eq!(double_fee(Fee::None), 0);
        println!("{}", double_fee(Fee::Flat(10_500_000)));
        "#,
    );
    assert_eq!(out, "21000000");
}

#[test]
fn option_and_result_payload_patterns_bind_inner_types() {
    let src = r#"
        type Fee = | Flat(amount: Decimal) | None

        fn double_opt_fee(opt: Option<Fee>) -> Decimal {
            match opt {
                Some(Fee.Flat(a)) => a * 2.0d,
                Some(Fee.None) => 0.0d,
                None => 0.0d
            }
        }

        fn double_ok_decimal(res: Result<Decimal, Int>) -> Decimal {
            match res {
                Ok(v) => v * 2.0d,
                Err(_) => 0.0d
            }
        }

        fn double_err_int(res: Result<Decimal, Int>) -> Int {
            match res {
                Ok(_) => 0,
                Err(e) => e * 2
            }
        }
    "#;

    let out = compile_and_run(
        "generic_payload_patterns",
        src,
        r#"
        assert_eq!(double_opt_fee(Some(Fee::Flat(10_500_000))), 21_000_000);
        assert_eq!(double_opt_fee(Some(Fee::None)), 0);
        assert_eq!(double_opt_fee(None), 0);
        assert_eq!(double_ok_decimal(Ok(3_500_000)), 7_000_000);
        assert_eq!(double_ok_decimal(Err(42)), 0);
        assert_eq!(double_err_int(Err(21)), 42);
        assert_eq!(double_err_int(Ok(1_000_000)), 0);
        println!("ok");
        "#,
    );
    assert_eq!(out, "ok");
}

#[test]
fn record_update_distinguishes_same_param_and_field_names() {
    let src = r#"
        type StateA = {
            x: Int,
            tag_a: Int
        }

        type StateB = {
            x: Int,
            tag_b: Int
        }

        fn step_a(s: StateA) -> StateA {
            { ...s, x: s.x + 1 }
        }

        fn step_b(s: StateB) -> StateB {
            { ...s, x: s.x + 2 }
        }
    "#;

    let module = parse_module(src).expect("must parse");
    let rust = transpile_to_rust(&module).expect("must transpile");
    assert!(
        rust.contains("StateA { x: s.x + 1, ..s }"),
        "step_a must update StateA, got:\n{rust}"
    );
    assert!(
        rust.contains("StateB { x: s.x + 2, ..s }"),
        "step_b must update StateB, got:\n{rust}"
    );

    let out = compile_and_run(
        "record_update_same_names",
        src,
        r#"
        let a = step_a(StateA { x: 10, tag_a: 100 });
        let b = step_b(StateB { x: 10, tag_b: 200 });
        assert_eq!(a, StateA { x: 11, tag_a: 100 });
        assert_eq!(b, StateB { x: 12, tag_b: 200 });
        println!("{},{}", a.x, b.x);
        "#,
    );
    assert_eq!(out, "11,12");
}

#[test]
fn nested_record_update_resolves_type_via_type_env() {
    let src = r#"
        type StateA = {
            x: Int,
            label_a: Int
        }

        type StateB = {
            x: Int,
            label_b: Int
        }

        fn get_state_a(s: StateA) -> StateA {
            s
        }

        fn get_state_b(s: StateB) -> StateB {
            s
        }

        fn reset_a(s: StateA) -> StateA {
            { ...get_state_a(s), x: 10 }
        }

        fn reset_b(s: StateB) -> StateB {
            { ...get_state_b(s), x: 20 }
        }
    "#;

    let out = compile_and_run(
        "nested_record_update",
        src,
        r#"
        let a = reset_a(StateA { x: 1, label_a: 7 });
        let b = reset_b(StateB { x: 2, label_b: 9 });
        assert_eq!(a, StateA { x: 10, label_a: 7 });
        assert_eq!(b, StateB { x: 20, label_b: 9 });
        println!("{},{}", a.x, b.x);
        "#,
    );
    assert_eq!(out, "10,20");
}

#[test]
fn mixed_decimal_int_add_sub_mod_are_rejected() {
    let cases = [
        (
            "dec_add_int",
            "fn f(a: Decimal, n: Int) -> Decimal { a + n }",
        ),
        (
            "int_add_dec",
            "fn f(n: Int, a: Decimal) -> Decimal { n + a }",
        ),
        (
            "dec_sub_int",
            "fn f(a: Decimal, n: Int) -> Decimal { a - n }",
        ),
        (
            "int_sub_dec",
            "fn f(n: Int, a: Decimal) -> Decimal { n - a }",
        ),
        (
            "dec_mod_int",
            "fn f(a: Decimal, n: Int) -> Decimal { a % n }",
        ),
        (
            "int_mod_dec",
            "fn f(n: Int, a: Decimal) -> Decimal { n % a }",
        ),
        ("dec_add_int_lit", "fn f(a: Decimal) -> Decimal { a + 1 }"),
    ];

    for (name, src) in cases {
        let module = parse_module(src).unwrap_or_else(|e| panic!("{name} failed to parse: {e}"));
        let err = transpile_to_rust(&module)
            .expect_err(&format!("{name} must be rejected by transpiler"));
        assert!(
            matches!(err, TranspileError::UnsupportedExpression(_)),
            "{name} expected UnsupportedExpression, got: {err:?}"
        );
    }

    // Contextual float literal refinement and Decimal/Int multiply & divide remain supported.
    let allowed = r#"
        fn add_lit(a: Decimal) -> Decimal { a + 1.0 }
        fn mul_l(a: Decimal, n: Int) -> Decimal { a * n }
        fn mul_r(n: Int, a: Decimal) -> Decimal { n * a }
        fn div_l(a: Decimal, n: Int) -> Decimal { a / n }
        fn div_r(n: Int, a: Decimal) -> Decimal { n / a }
    "#;
    let out = compile_and_run(
        "allowed_decimal_ops",
        allowed,
        r#"
        assert_eq!(add_lit(2_000_000), 3_000_000);
        assert_eq!(mul_l(1_500_000, 2), 3_000_000);
        assert_eq!(mul_r(2, 1_500_000), 3_000_000);
        assert_eq!(div_l(3_000_000, 2), 1_500_000);
        assert_eq!(div_r(3, 2_000_000), 1_500_000);
        println!("ok");
        "#,
    );
    assert_eq!(out, "ok");
}

#[test]
fn binary_is_transpiles_to_matches_for_variants_and_eq_for_values() {
    let source = r#"
        type Shape =
            | Point
            | Circle(radius: Int)

        type ShapeBox = {
            shape: Shape,
        }

        fn is_circle_qual(s: Shape) -> Bool {
            s is Shape.Circle
        }

        fn is_circle_bare(s: Shape) -> Bool {
            s is Circle
        }

        fn is_point_qual(s: Shape) -> Bool {
            s is Shape.Point
        }

        fn is_point_bare(s: Shape) -> Bool {
            s is Point
        }

        fn same_shape(b: ShapeBox, shape: Shape) -> Bool {
            b.shape is shape
        }

        fn is_ok_val(r: Result<Int, Int>) -> Bool {
            r is Ok
        }

        fn is_err_val(r: Result<Int, Int>) -> Bool {
            r is Err
        }

        fn is_some_val(o: Option<Int>) -> Bool {
            o is Some
        }

        fn is_none_val(o: Option<Int>) -> Bool {
            o is None
        }
    "#;

    let module = parse_module(source).expect("parse should succeed");
    let rust = transpile_to_rust(&module).expect("transpile should succeed");
    assert!(
        rust.contains("matches!(s, Shape::Circle(..))"),
        "expected payload variant matches!, got:\n{rust}"
    );
    assert!(
        rust.contains("matches!(s, Shape::Point)"),
        "expected unit variant matches!, got:\n{rust}"
    );
    assert!(
        rust.contains("b.shape == shape"),
        "expected value equality ==, got:\n{rust}"
    );
    assert!(rust.contains("matches!(r, Ok(..))"), "got:\n{rust}");
    assert!(rust.contains("matches!(r, Err(..))"), "got:\n{rust}");
    assert!(rust.contains("matches!(o, Some(..))"), "got:\n{rust}");
    assert!(rust.contains("matches!(o, None)"), "got:\n{rust}");

    let out = compile_and_run(
        "binary_is_parity",
        source,
        r#"
        let c = Shape::Circle(5);
        let p = Shape::Point;
        assert!(is_circle_qual(c));
        assert!(is_circle_bare(c));
        assert!(!is_circle_qual(p));
        assert!(is_point_qual(p));
        assert!(is_point_bare(p));
        assert!(!is_point_bare(c));
        assert!(same_shape(ShapeBox { shape: c }, Shape::Circle(5)));
        assert!(!same_shape(ShapeBox { shape: c }, Shape::Circle(6)));
        assert!(is_ok_val(Ok(1)));
        assert!(!is_ok_val(Err(2)));
        assert!(is_err_val(Err(2)));
        assert!(is_some_val(Some(7)));
        assert!(is_none_val(None));
        println!("ok");
        "#,
    );
    assert_eq!(out, "ok");
}
