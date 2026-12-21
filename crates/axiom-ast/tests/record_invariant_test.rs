use axiom_ast::{
    BinaryOperator, Expr, FieldDef, Literal, MatchArm, Module, Pattern, Type, TypeDef,
};

fn account_module(invariants: Vec<Expr>) -> Module {
    Module {
        types: vec![TypeDef::Record {
            name: "Account".into(),
            fields: vec![
                FieldDef {
                    name: "id".into(),
                    ty: Type::Int,
                },
                FieldDef {
                    name: "balance".into(),
                    ty: Type::Decimal,
                },
            ],
            invariants,
        }],
        functions: vec![],
        effects: vec![],
    }
}

#[test]
fn expands_bare_field_and_self_field_references() {
    let module = account_module(vec![
        Expr::BinaryOp {
            left: Box::new(Expr::Ident("balance".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Decimal(0))),
        },
        Expr::BinaryOp {
            left: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("self".into())),
                field: "id".into(),
            }),
            op: BinaryOperator::GreaterThan,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
    ]);

    let expanded = module.expand_record_invariants_for_var("acc", &Type::Custom("Account".into()));

    assert_eq!(
        expanded,
        vec![
            Expr::BinaryOp {
                left: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("acc".into())),
                    field: "balance".into(),
                }),
                op: BinaryOperator::GreaterThanOrEqual,
                right: Box::new(Expr::Literal(Literal::Decimal(0))),
            },
            Expr::BinaryOp {
                left: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("acc".into())),
                    field: "id".into(),
                }),
                op: BinaryOperator::GreaterThan,
                right: Box::new(Expr::Literal(Literal::Int(0))),
            },
        ]
    );
}

#[test]
fn returns_empty_for_non_matching_or_primitive_types() {
    let module = account_module(vec![Expr::BinaryOp {
        left: Box::new(Expr::Ident("balance".into())),
        op: BinaryOperator::GreaterThanOrEqual,
        right: Box::new(Expr::Literal(Literal::Decimal(0))),
    }]);

    assert!(module
        .expand_record_invariants_for_var("x", &Type::Int)
        .is_empty());
    assert!(module
        .expand_record_invariants_for_var("o", &Type::Custom("Other".into()))
        .is_empty());
}

#[test]
fn does_not_rewrite_call_targets_shadowed_lets_non_fields_or_record_keys() {
    let module = account_module(vec![
        // balance(balance, other) -> callee `balance` untouched, arg `balance` rewritten, `other` untouched
        Expr::Call {
            callee: Box::new(Expr::Ident("balance".into())),
            args: vec![Expr::Ident("balance".into()), Expr::Ident("other".into())],
        },
        // { let balance = balance; balance } -> value rewritten, tail shadowed & untouched
        Expr::Block {
            statements: vec![Expr::Let {
                name: "balance".into(),
                value: Box::new(Expr::Ident("balance".into())),
            }],
            tail: Some(Box::new(Expr::Ident("balance".into()))),
        },
        // Account { balance: balance, id: self.id } -> keys untouched, values rewritten
        Expr::RecordInit {
            ty_name: Some("Account".into()),
            fields: vec![
                ("balance".into(), Expr::Ident("balance".into())),
                (
                    "id".into(),
                    Expr::FieldAccess {
                        target: Box::new(Expr::Ident("self".into())),
                        field: "id".into(),
                    },
                ),
            ],
        },
        // match id { balance => balance, _ => id } -> pattern-bound `balance` untouched, `id` rewritten
        Expr::Match {
            target: Box::new(Expr::Ident("id".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Ident("balance".into()),
                    body: Expr::Ident("balance".into()),
                },
                MatchArm {
                    pattern: Pattern::Wildcard,
                    body: Expr::Ident("id".into()),
                },
            ],
        },
        // RecordUpdate: base rewritten, update key untouched, update value rewritten
        Expr::RecordUpdate {
            base: Box::new(Expr::Ident("self".into())),
            updates: vec![("balance".into(), Expr::Ident("balance".into()))],
        },
    ]);

    let expanded = module.expand_record_invariants_for_var("a", &Type::Custom("Account".into()));

    let acc_balance = Expr::FieldAccess {
        target: Box::new(Expr::Ident("a".into())),
        field: "balance".into(),
    };
    let acc_id = Expr::FieldAccess {
        target: Box::new(Expr::Ident("a".into())),
        field: "id".into(),
    };

    assert_eq!(
        expanded[0],
        Expr::Call {
            callee: Box::new(Expr::Ident("balance".into())),
            args: vec![acc_balance.clone(), Expr::Ident("other".into())],
        }
    );
    assert_eq!(
        expanded[1],
        Expr::Block {
            statements: vec![Expr::Let {
                name: "balance".into(),
                value: Box::new(acc_balance.clone()),
            }],
            tail: Some(Box::new(Expr::Ident("balance".into()))),
        }
    );
    assert_eq!(
        expanded[2],
        Expr::RecordInit {
            ty_name: Some("Account".into()),
            fields: vec![
                ("balance".into(), acc_balance.clone()),
                ("id".into(), acc_id.clone()),
            ],
        }
    );
    assert_eq!(
        expanded[3],
        Expr::Match {
            target: Box::new(acc_id.clone()),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Ident("balance".into()),
                    body: Expr::Ident("balance".into()),
                },
                MatchArm {
                    pattern: Pattern::Wildcard,
                    body: acc_id,
                },
            ],
        }
    );
    assert_eq!(
        expanded[4],
        Expr::RecordUpdate {
            base: Box::new(Expr::Ident("self".into())),
            updates: vec![("balance".into(), acc_balance)],
        }
    );
}
