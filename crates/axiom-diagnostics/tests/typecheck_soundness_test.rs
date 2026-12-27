use axiom_ast::{
    BinaryOperator, Expr, FieldDef, FunctionDecl, FunctionParam, Literal, Module, Type, TypeDef,
};
use axiom_diagnostics::typecheck::{
    check_module_types, validate_module_declarations_and_invariants,
};
use axiom_diagnostics::{diagnose_source, DiagnosticStatus};

fn assert_type_error(source: &str, expected_fragments: &[&str]) {
    let reports = diagnose_source(source);
    let err = reports
        .iter()
        .find(|r| r.status == DiagnosticStatus::TypeError)
        .unwrap_or_else(|| panic!("expected TypeError diagnostic, got: {reports:?}"));
    for fragment in expected_fragments {
        assert!(
            err.diagnosis.contains(fragment),
            "expected TypeError containing `{fragment}`, got: {}",
            err.diagnosis
        );
    }
}

#[test]
fn decimal_and_int_rejects_disallowed_operators() {
    let cases = [
        ("a + b", "Add"),
        ("b + a", "Add"),
        ("a - b", "Subtract"),
        ("a % b", "Modulo"),
        ("a < b", "LessThan"),
        ("a <= b", "LessThanOrEqual"),
        ("a > b", "GreaterThan"),
        ("a >= b", "GreaterThanOrEqual"),
        ("a == b", "Equal"),
        ("a != b", "NotEqual"),
    ];

    for (expr, op_name) in cases {
        let ret_ty = if expr.contains(['<', '>', '=']) || expr.contains("!=") {
            "Bool"
        } else {
            "Decimal"
        };
        let src = format!("fn f(a: Decimal, b: Int) -> {ret_ty} {{ {expr} }}");
        assert_type_error(&src, &[op_name, "Decimal", "Int"]);
    }
}

#[test]
fn decimal_and_int_allows_multiply_and_divide_and_float_literal_refinement() {
    let src = r#"
        fn mul_di(a: Decimal, b: Int) -> Decimal { a * b }
        fn mul_id(a: Int, b: Decimal) -> Decimal { a * b }
        fn div_di(a: Decimal, b: Int) -> Decimal { a / b }
        fn cmp_lit(a: Decimal) -> Bool { a >= 0.0 }
        fn add_lit(a: Decimal) -> Decimal { a + 1.5 }
    "#;
    let reports = diagnose_source(src);
    assert!(
        reports
            .iter()
            .all(|r| r.status != DiagnosticStatus::TypeError),
        "expected no TypeError, got: {reports:?}"
    );
}

#[test]
fn record_init_rejects_missing_duplicate_and_unknown_type() {
    let missing = r#"
        type Point = { x: Int, y: Int }
        fn make() -> Point { Point { x: 1 } }
    "#;
    assert_type_error(missing, &["missing required field", "y", "Point"]);

    let duplicate = r#"
        type Point = { x: Int, y: Int }
        fn make() -> Point { Point { x: 1, x: 2, y: 3 } }
    "#;
    assert_type_error(duplicate, &["duplicate field", "x", "Point"]);

    let unknown = r#"
        fn make() -> GhostRec { GhostRec { x: 1 } }
    "#;
    assert_type_error(unknown, &["unknown record type", "GhostRec"]);
}

#[test]
fn record_update_rejects_non_record_and_duplicate_fields() {
    let non_record = r#"
        type Point = { x: Int, y: Int }
        fn bad(n: Int) -> Point { { ...n, x: 1 } }
    "#;
    assert_type_error(non_record, &["non-record type", "Int"]);

    let dup_update = r#"
        type Point = { x: Int, y: Int }
        fn bad(p: Point) -> Point { { ...p, x: 1, x: 2 } }
    "#;
    assert_type_error(dup_update, &["duplicate field", "x"]);

    let unknown_rec = r#"
        fn bad(p: Unknown) -> Unknown { { ...p, x: 1 } }
    "#;
    assert_type_error(unknown_rec, &["unknown record type", "Unknown"]);
}

#[test]
fn record_update_validates_explicit_ty_name() {
    let matching = r#"
        type A = { x: Int }
        fn ok(a: A) -> A { A { ...a, x: 2 } }
    "#;
    let reports = diagnose_source(matching);
    assert!(
        reports
            .iter()
            .all(|r| r.status != DiagnosticStatus::TypeError),
        "matching RecordUpdate ty_name should succeed, got: {reports:?}"
    );

    let mismatch = r#"
        type A = { x: Int }
        type B = { x: Int }
        fn bad(a: A) -> B { B { ...a, x: 1 } }
    "#;
    assert_type_error(mismatch, &["mismatch", "B", "A"]);

    let unknown_ty = r#"
        type A = { x: Int }
        fn bad(a: A) -> A { Ghost { ...a, x: 1 } }
    "#;
    assert_type_error(unknown_ty, &["unknown record type", "Ghost"]);

    let enum_ty = r#"
        type A = { x: Int }
        type Kind = | One | Two
        fn bad(a: A) -> A { Kind { ...a, x: 1 } }
    "#;
    assert_type_error(enum_ty, &["Kind", "enum", "not a record"]);
}

#[test]
fn record_update_allows_hole_base_fallback() {
    let module = Module {
        types: vec![TypeDef::Record {
            name: "Point".into(),
            fields: vec![
                FieldDef {
                    name: "x".into(),
                    ty: Type::Int,
                },
                FieldDef {
                    name: "y".into(),
                    ty: Type::Int,
                },
            ],
            invariants: vec![],
        }],
        effects: vec![],
        functions: vec![FunctionDecl {
            name: "patch".into(),
            params: vec![],
            return_type: Type::Custom("Point".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::RecordUpdate {
                ty_name: None,
                base: Box::new(Expr::Hole("base".into())),
                updates: vec![("x".into(), Expr::Literal(Literal::Int(42)))],
            },
            is_ghost: false,
        }],
    };
    assert!(
        check_module_types(&module).is_ok(),
        "RecordUpdate with Expr::Hole base should remain allowed during typecheck"
    );

    let mut bad_hole_mod = module.clone();
    bad_hole_mod.functions[0].body = Expr::RecordUpdate {
        ty_name: Some("Missing".into()),
        base: Box::new(Expr::Hole("base".into())),
        updates: vec![("x".into(), Expr::Literal(Literal::Int(42)))],
    };
    assert!(
        check_module_types(&bad_hole_mod).is_err(),
        "RecordUpdate with Hole base and unknown ty_name must fail typecheck"
    );
}

#[test]
fn rejects_unknown_field_and_unknown_callee() {
    let unknown_field = r#"
        fn bad(x: Int) -> Int { x.nope }
    "#;
    assert_type_error(unknown_field, &["cannot access field", "nope", "Int"]);

    let unknown_custom_field = r#"
        fn bad(x: Opaque) -> Int { x.nope }
    "#;
    assert_type_error(
        unknown_custom_field,
        &["cannot access field", "nope", "Opaque"],
    );

    let unknown_fn = r#"
        fn bad() -> Int { does_not_exist(1) }
    "#;
    assert_type_error(unknown_fn, &["undefined function", "does_not_exist"]);

    let unknown_qualified = r#"
        fn bad() -> Int { Missing.op(1) }
    "#;
    assert_type_error(unknown_qualified, &["undefined callee", "Missing.op"]);
}

#[test]
fn enum_and_effect_calls_validate_arity_and_types() {
    let enum_bad_arity_qualified = r#"
        type Shape = | Circle(radius: Int) | Empty
        fn bad() -> Shape { Shape.Circle(1, 2) }
    "#;
    assert_type_error(
        enum_bad_arity_qualified,
        &["Shape.Circle", "expects 1 arguments, got 2"],
    );

    let enum_bad_type_qualified = r#"
        type Shape = | Circle(radius: Int) | Empty
        fn bad() -> Shape { Shape.Circle("wide") }
    "#;
    assert_type_error(
        enum_bad_type_qualified,
        &["argument #1", "Shape.Circle", "Int", "String"],
    );

    let enum_bad_arity_unqualified = r#"
        type Shape = | Circle(radius: Int) | Empty
        fn bad() -> Shape { Circle() }
    "#;
    assert_type_error(
        enum_bad_arity_unqualified,
        &["Circle", "expects 1 arguments, got 0"],
    );

    let enum_bad_type_unqualified = r#"
        type Shape = | Circle(radius: Int) | Empty
        fn bad() -> Shape { Circle(true) }
    "#;
    assert_type_error(
        enum_bad_type_unqualified,
        &["argument #1", "Circle", "Int", "Bool"],
    );

    let effect_bad_arity = r#"
        effect Log { fn write(msg: String): () }
        fn bad() -> () with [Log] { Log.write() }
    "#;
    assert_type_error(
        effect_bad_arity,
        &["Log.write", "expects 1 arguments, got 0"],
    );

    let effect_bad_type = r#"
        effect Log { fn write(msg: String): () }
        fn bad() -> () with [Log] { Log.write(123) }
    "#;
    assert_type_error(
        effect_bad_type,
        &["argument #1", "Log.write", "String", "Int"],
    );

    let valid = r#"
        type Shape = | Circle(radius: Int) | Empty
        effect Log { fn write(msg: String): () }
        fn ok_enum() -> Shape { Shape.Circle(5) }
        fn ok_unqual() -> Shape { Circle(5) }
        fn ok_eff() -> () with [Log] { Log.write("hi") }
    "#;
    let reports = diagnose_source(valid);
    assert!(
        reports
            .iter()
            .all(|r| r.status != DiagnosticStatus::TypeError),
        "expected no TypeError for valid enum/effect calls, got: {reports:?}"
    );
}

#[test]
fn inner_block_let_does_not_leak_or_overwrite_outer_scope() {
    let leak_module = Module {
        types: vec![],
        effects: vec![],
        functions: vec![FunctionDecl {
            name: "leak".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Block {
                statements: vec![Expr::Block {
                    statements: vec![Expr::Let {
                        name: "inner".into(),
                        value: Box::new(Expr::Literal(Literal::Int(10))),
                    }],
                    tail: None,
                }],
                tail: Some(Box::new(Expr::Ident("inner".into()))),
            },
            is_ghost: false,
        }],
    };
    let err = check_module_types(&leak_module)
        .expect_err("inner block let binding must not leak to outer block");
    assert!(
        err.message.contains("undefined variable `inner`"),
        "unexpected error: {}",
        err.message
    );

    let shadow_module = Module {
        types: vec![],
        effects: vec![],
        functions: vec![FunctionDecl {
            name: "shadow".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Block {
                statements: vec![
                    Expr::Let {
                        name: "x".into(),
                        value: Box::new(Expr::Literal(Literal::Int(1))),
                    },
                    Expr::Block {
                        statements: vec![Expr::Let {
                            name: "x".into(),
                            value: Box::new(Expr::Literal(Literal::String("inner".into()))),
                        }],
                        tail: None,
                    },
                ],
                tail: Some(Box::new(Expr::Ident("x".into()))),
            },
            is_ghost: false,
        }],
    };
    assert!(
        check_module_types(&shadow_module).is_ok(),
        "inner block shadowing `x` with String must not overwrite outer Int `x`"
    );
}

#[test]
fn expr_raw_rejected_on_invariant_and_nested_invariant_functions() {
    let inner_record = TypeDef::Record {
        name: "Positive".into(),
        fields: vec![FieldDef {
            name: "val".into(),
            ty: Type::Int,
        }],
        invariants: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("val".into())),
            op: BinaryOperator::GreaterThan,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
    };
    let outer_record = TypeDef::Record {
        name: "Wrapper".into(),
        fields: vec![FieldDef {
            name: "inner".into(),
            ty: Type::Custom("Positive".into()),
        }],
        invariants: vec![],
    };

    // Return type has nested invariant via Wrapper -> Positive
    let raw_ret_module = Module {
        types: vec![inner_record.clone(), outer_record.clone()],
        effects: vec![],
        functions: vec![FunctionDecl {
            name: "make_raw_wrapper".into(),
            params: vec![],
            return_type: Type::Custom("Wrapper".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Raw("unsafe_wrapper()".into()),
            is_ghost: false,
        }],
    };
    let ctx = validate_module_declarations_and_invariants(&raw_ret_module)
        .expect("declarations and invariants should validate");
    assert!(ctx.records_with_invariants.contains("Positive"));
    assert!(ctx.records_with_invariants.contains("Wrapper"));

    let err = check_module_types(&raw_ret_module).expect_err(
        "Expr::Raw must be rejected on function returning record with nested invariant",
    );
    assert_eq!(err.function_name, "make_raw_wrapper");
    assert!(
        err.message.contains("Expr::Raw is forbidden"),
        "unexpected error: {}",
        err.message
    );

    // Parameter type has nested invariant via Wrapper -> Positive
    let raw_param_module = Module {
        types: vec![inner_record, outer_record],
        effects: vec![],
        functions: vec![FunctionDecl {
            name: "read_raw_wrapper".into(),
            params: vec![FunctionParam {
                name: "w".into(),
                ty: Type::Custom("Wrapper".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Raw("w.inner.val".into()),
            is_ghost: false,
        }],
    };
    let err = check_module_types(&raw_param_module).expect_err(
        "Expr::Raw must be rejected on function taking parameter with nested invariant",
    );
    assert_eq!(err.function_name, "read_raw_wrapper");
    assert!(
        err.message.contains("Expr::Raw is forbidden"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn incremental_diagnostics_verifies_siblings_alongside_hole_and_type_error() {
    let source = r#"
        fn todo(x: Int) -> Int
            ensures { result > x }
        {
            ?fill_me
        }

        fn bad(x: Int) -> Int {
            "not an int"
        }

        fn good(x: Int) -> Int
            requires { x >= 0, x < 1000 }
            ensures { result >= x }
        {
            x + 1
        }
    "#;
    let reports = diagnose_source(source);
    assert_eq!(reports.len(), 3, "expected 3 reports, got: {reports:?}");

    let todo_report = reports
        .iter()
        .find(|r| r.function_name.as_deref() == Some("todo"))
        .expect("todo report missing");
    assert_eq!(todo_report.status, DiagnosticStatus::UnresolvedHole);
    assert_eq!(todo_report.hole_id.as_deref(), Some("fill_me"));

    let bad_report = reports
        .iter()
        .find(|r| r.function_name.as_deref() == Some("bad"))
        .expect("bad report missing");
    assert_eq!(bad_report.status, DiagnosticStatus::TypeError);

    let good_report = reports
        .iter()
        .find(|r| r.function_name.as_deref() == Some("good"))
        .expect("good report missing");
    assert!(
        matches!(
            good_report.status,
            DiagnosticStatus::Proved | DiagnosticStatus::Sampled
        ),
        "expected good sibling to verify, got: {good_report:?}"
    );
}

#[test]
fn bidirectional_let_type_propagation_and_ambiguous_rejection() {
    let valid = r#"
        fn let_empty_ret() -> List<Int> {
            let xs = [];
            xs
        }
        fn let_none_ret() -> Option<Int> {
            let x = Option.None;
            x
        }
        fn let_empty_push() -> List<Int> {
            let xs = [];
            push(xs, 1)
        }
        fn let_empty_some() -> Option<List<Int>> {
            let xs = [];
            Option.Some(xs)
        }
        fn let_ok_ret() -> Result<Int, Int> {
            let r = Result.Ok(1);
            r
        }
        fn let_empty_alias_push() -> List<Int> {
            let xs = [];
            let ys = xs;
            push(ys, 2)
        }
    "#;
    let reports = diagnose_source(valid);
    assert!(
        reports
            .iter()
            .all(|r| r.status != DiagnosticStatus::TypeError),
        "expected no TypeError for valid bidirectional let bindings, got: {reports:?}"
    );

    assert_type_error(
        "fn ambig_list() -> Int { let xs = []; 0 }",
        &["cannot infer concrete type", "xs", "List<_>"],
    );
    assert_type_error(
        "fn ambig_none() -> Int { let x = Option.None; 0 }",
        &["cannot infer concrete type", "x", "Option<_>"],
    );
    assert_type_error(
        "fn ambig_ok() -> Int { let r = Result.Ok(1); 0 }",
        &["cannot infer concrete type", "r", "Result<Int, _>"],
    );
    assert_type_error(
        "fn ambig_len() -> Int { let xs = []; len(xs) }",
        &["cannot infer concrete type", "xs", "List<_>"],
    );
    assert_type_error(
        "fn conflict() -> List<Int> { let xs = []; let ys = push(xs, true); xs }",
        &["cannot infer concrete type", "xs"],
    );
}
