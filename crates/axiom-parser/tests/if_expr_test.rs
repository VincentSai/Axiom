use axiom_ast::{BinaryOperator, Expr, Literal, MatchArm, Pattern, UnaryOperator};
use axiom_parser::{parse_expr, parse_module, parse_strict_expr};

fn bool_match(target: Expr, then_branch: Expr, else_branch: Expr) -> Expr {
    Expr::Match {
        target: Box::new(target),
        arms: vec![
            MatchArm {
                pattern: Pattern::Literal(Literal::Bool(true)),
                body: then_branch,
            },
            MatchArm {
                pattern: Pattern::Literal(Literal::Bool(false)),
                body: else_branch,
            },
        ],
    }
}

#[test]
fn parses_basic_if_else_in_return_position_and_desugars_to_match() {
    let module = parse_module(
        r#"
        fn abs(x: Int) -> Int {
            if x >= 0 { x } else { -x }
        }
        "#,
    )
    .expect("pure if/else should parse");

    let expected = bool_match(
        Expr::BinaryOp {
            left: Box::new(Expr::Ident("x".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::Ident("x".into()),
        Expr::UnaryOp {
            op: UnaryOperator::Negate,
            operand: Box::new(Expr::Ident("x".into())),
        },
    );
    assert_eq!(module.functions[0].body, expected);
}

#[test]
fn parses_if_else_in_let_binding_and_binary_operand() {
    let module = parse_module(
        r#"
        fn bonus(flag: Bool, base: Int) -> Int {
            let extra = if flag { 10 } else { 0 };
            base + if flag { extra } else { 1 }
        }
        "#,
    )
    .expect("if/else in let binding and binary operand should parse");

    assert_eq!(
        module.functions[0].body,
        Expr::Block {
            statements: vec![Expr::Let {
                name: "extra".into(),
                value: Box::new(bool_match(
                    Expr::Ident("flag".into()),
                    Expr::Literal(Literal::Int(10)),
                    Expr::Literal(Literal::Int(0)),
                )),
            }],
            tail: Some(Box::new(Expr::BinaryOp {
                left: Box::new(Expr::Ident("base".into())),
                op: BinaryOperator::Add,
                right: Box::new(bool_match(
                    Expr::Ident("flag".into()),
                    Expr::Ident("extra".into()),
                    Expr::Literal(Literal::Int(1)),
                )),
            })),
        }
    );
}

#[test]
fn parses_chained_else_if_as_right_nested_match() {
    let expr = parse_expr(
        r#"
        if x < 0 { -1 } else if x == 0 { 0 } else { 1 }
        "#,
    )
    .expect("if / else if / else chain should parse");

    let expected = bool_match(
        Expr::BinaryOp {
            left: Box::new(Expr::Ident("x".into())),
            op: BinaryOperator::LessThan,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::UnaryOp {
            op: UnaryOperator::Negate,
            operand: Box::new(Expr::Literal(Literal::Int(1))),
        },
        bool_match(
            Expr::BinaryOp {
                left: Box::new(Expr::Ident("x".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Literal(Literal::Int(0))),
            },
            Expr::Literal(Literal::Int(0)),
            Expr::Literal(Literal::Int(1)),
        ),
    );
    assert_eq!(expr, expected);
}

#[test]
fn parses_nested_if_else_in_condition_then_and_else() {
    let expr = parse_expr(
        r#"
        if if a { b } else { c } {
            if d { 1 } else { 2 }
        } else {
            if e { 3 } else { 4 }
        }
        "#,
    )
    .expect("nested if/else expressions should parse");

    let expected = bool_match(
        bool_match(
            Expr::Ident("a".into()),
            Expr::Ident("b".into()),
            Expr::Ident("c".into()),
        ),
        bool_match(
            Expr::Ident("d".into()),
            Expr::Literal(Literal::Int(1)),
            Expr::Literal(Literal::Int(2)),
        ),
        bool_match(
            Expr::Ident("e".into()),
            Expr::Literal(Literal::Int(3)),
            Expr::Literal(Literal::Int(4)),
        ),
    );
    assert_eq!(expr, expected);
}

#[test]
fn parses_if_condition_without_record_init_ambiguity() {
    let bare_var = parse_expr("if flag { 1 } else { 2 }")
        .expect("bare variable condition must not parse as RecordInit");
    assert_eq!(
        bare_var,
        bool_match(
            Expr::Ident("flag".into()),
            Expr::Literal(Literal::Int(1)),
            Expr::Literal(Literal::Int(2)),
        )
    );

    let field_and_op = parse_expr("if acc.balance < limit { 0 } else { acc.balance }")
        .expect("field access and comparison condition should parse");
    assert_eq!(
        field_and_op,
        bool_match(
            Expr::BinaryOp {
                left: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("acc".into())),
                    field: "balance".into(),
                }),
                op: BinaryOperator::LessThan,
                right: Box::new(Expr::Ident("limit".into())),
            },
            Expr::Literal(Literal::Int(0)),
            Expr::FieldAccess {
                target: Box::new(Expr::Ident("acc".into())),
                field: "balance".into(),
            },
        )
    );

    let record_in_nested_cond =
        parse_expr("if if ok { Point { x: 1 }.x > 0 } else { false } { 1 } else { 2 }")
            .expect("record init inside nested if condition branch should still parse");
    assert!(matches!(record_in_nested_cond, Expr::Match { .. }));
}

#[test]
fn parses_if_else_in_match_arms_contracts_and_with_record_update() {
    let module = parse_module(
        r#"
        fn clamp(opt: Option<Int>, x: Int, limit: Int) -> Int
            requires { if limit > 0 { true } else { false } }
            ensures { result == if x > limit { limit } else { x } }
        {
            match opt {
                Some(v) => if v > 0 { v } else { 0 },
                None => 0,
            }
        }
        "#,
    )
    .expect("if/else in contracts and match arms should parse");

    let f = &module.functions[0];
    assert!(matches!(f.requires[0], Expr::Match { .. }));
    assert!(matches!(
        &f.ensures[0],
        Expr::BinaryOp { right, .. } if matches!(right.as_ref(), Expr::Match { .. })
    ));
    let Expr::Match { arms, .. } = &f.body else {
        panic!("expected match body");
    };
    assert!(matches!(arms[0].body, Expr::Match { .. }));

    let rec_update = parse_expr("if flag { ...acc, balance: 0 } else { acc }")
        .expect("record update in if branch should parse");
    assert!(matches!(
        rec_update,
        Expr::Match { arms, .. } if matches!(arms[0].body, Expr::RecordUpdate { .. })
    ));
}

#[test]
fn parses_if_else_inside_let_in_parse_expr_and_with_blocks() {
    let expr = parse_expr("let r = if cond { let t = 2; t + 1 } else { 0 }; r")
        .expect("let with block-bodied if/else should parse via parse_expr");
    assert_eq!(
        expr,
        Expr::Block {
            statements: vec![Expr::Let {
                name: "r".into(),
                value: Box::new(bool_match(
                    Expr::Ident("cond".into()),
                    Expr::Block {
                        statements: vec![Expr::Let {
                            name: "t".into(),
                            value: Box::new(Expr::Literal(Literal::Int(2))),
                        }],
                        tail: Some(Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::Ident("t".into())),
                            op: BinaryOperator::Add,
                            right: Box::new(Expr::Literal(Literal::Int(1))),
                        })),
                    },
                    Expr::Literal(Literal::Int(0)),
                )),
            }],
            tail: Some(Box::new(Expr::Ident("r".into()))),
        }
    );
}

#[test]
fn legacy_if_without_else_and_invalid_else_fall_back_to_raw() {
    let no_else = parse_expr("if from_acc.balance < amount { return 0; }")
        .expect("legacy if without else should fall back to Expr::Raw");
    assert_eq!(
        no_else,
        Expr::Raw("if from_acc.balance < amount { return 0; }".into())
    );

    let dangling_else_if = parse_expr("if a { 1 } else if b { 2 }")
        .expect("else-if chain missing final else should fall back to Expr::Raw");
    assert_eq!(
        dangling_else_if,
        Expr::Raw("if a { 1 } else if b { 2 }".into())
    );

    let non_block_else = parse_expr("if a { 1 } else 2")
        .expect("else without brace or if should fall back to Expr::Raw");
    assert_eq!(non_block_else, Expr::Raw("if a { 1 } else 2".into()));

    let stmt_fn = parse_module(
        r#"
        fn guard(x: Int) -> Int {
            if x < 0 {
                return 0;
            }
            x
        }
        "#,
    )
    .expect("function with legacy if statement should keep falling back to Expr::Raw");
    assert!(matches!(stmt_fn.functions[0].body, Expr::Raw(_)));

    let transfer_source = include_str!("../../../examples/transfer.ax");
    let transfer_module =
        parse_module(transfer_source).expect("examples/transfer.ax must continue to parse");
    assert_eq!(transfer_module.functions.len(), 3);
    assert!(
        transfer_module
            .functions
            .iter()
            .all(|f| !matches!(f.body, Expr::Raw(_))),
        "rewritten examples/transfer.ax must contain zero Expr::Raw bodies"
    );
}

#[test]
fn identifiers_starting_with_if_or_else_are_not_keywords() {
    let expr = parse_expr("if_ready + elsewhere").expect("prefixed identifiers should parse");
    assert_eq!(
        expr,
        Expr::BinaryOp {
            left: Box::new(Expr::Ident("if_ready".into())),
            op: BinaryOperator::Add,
            right: Box::new(Expr::Ident("elsewhere".into())),
        }
    );
}

#[test]
fn if_with_then_keyword_returns_actionable_parse_error() {
    let err = parse_expr("if x < 0 then -x else x")
        .expect_err("brace-less if..then..else must fail with ParseError, not Expr::Raw");
    assert!(
        err.message.contains("not `then`"),
        "expected error mentioning `not \\`then\\``, got: {}",
        err.message
    );
}

#[test]
fn parse_strict_expr_rejects_malformed_if_and_match_without_raw_fallback() {
    let then_err = parse_strict_expr("if x < 0 then -x else x")
        .expect_err("parse_strict_expr must reject if..then..else");
    assert!(
        then_err.message.contains("expected `{`") || then_err.message.contains("not `then`"),
        "unexpected error for if..then..else: {}",
        then_err.message
    );

    assert!(
        parse_strict_expr("if a { 1 }").is_err(),
        "parse_strict_expr must reject if without else"
    );
    assert!(
        parse_strict_expr("if a { 1 } else 2").is_err(),
        "parse_strict_expr must reject else without braces"
    );
    assert!(
        parse_strict_expr("match x { 1 => }").is_err(),
        "parse_strict_expr must reject malformed match arm"
    );

    // Valid expressions continue to parse cleanly.
    assert!(parse_strict_expr("if x < 0 { -x } else { x }").is_ok());
    assert!(parse_strict_expr("match x { 0 => 1, _ => x }").is_ok());
    assert!(parse_strict_expr("{ let a = 1; a + 2 }").is_ok());
}

#[test]
fn parses_type_prefixed_record_update_and_rejects_record_pattern_and_tuple() {
    let unqualified = parse_strict_expr("Order { ...order, shipping: 0.0d }")
        .expect("type-prefixed record update should parse");
    assert_eq!(
        unqualified,
        Expr::RecordUpdate {
            ty_name: Some("Order".into()),
            base: Box::new(Expr::Ident("order".into())),
            updates: vec![("shipping".into(), Expr::Literal(Literal::Decimal(0)))],
        }
    );

    let qualified = parse_strict_expr("Billing.Order { ...order, shipping: 0.0d }")
        .expect("alias-qualified type-prefixed record update should parse");
    assert_eq!(
        qualified,
        Expr::RecordUpdate {
            ty_name: Some("Billing.Order".into()),
            base: Box::new(Expr::Ident("order".into())),
            updates: vec![("shipping".into(), Expr::Literal(Literal::Decimal(0)))],
        }
    );

    let rec_pat_err = parse_strict_expr("match v { Vault { id, liquid, staked } => id }")
        .expect_err("record pattern destructuring must fail with actionable error");
    assert!(
        rec_pat_err.message.contains("record pattern destructuring"),
        "unexpected error: {}",
        rec_pat_err.message
    );

    let tuple_err = parse_strict_expr("match (a, b) { _ => 0 }")
        .expect_err("tuple expression must fail with actionable error");
    assert!(
        tuple_err
            .message
            .contains("tuple expressions are not supported"),
        "unexpected error: {}",
        tuple_err.message
    );
}
