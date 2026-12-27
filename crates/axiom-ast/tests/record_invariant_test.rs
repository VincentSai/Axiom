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
            ty_name: None,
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
            ty_name: None,
            base: Box::new(Expr::Ident("a".into())),
            updates: vec![("balance".into(), acc_balance)],
        }
    );
}

#[test]
fn rewrites_bare_self_but_not_shadowed_self() {
    let module = account_module(vec![
        // is_valid(self) -> is_valid(acc)
        Expr::Call {
            callee: Box::new(Expr::Ident("is_valid".into())),
            args: vec![Expr::Ident("self".into())],
        },
        // { let self = self; self } -> { let self = acc; self }
        Expr::Block {
            statements: vec![Expr::Let {
                name: "self".into(),
                value: Box::new(Expr::Ident("self".into())),
            }],
            tail: Some(Box::new(Expr::Ident("self".into()))),
        },
        // match self { self => self, _ => self } -> match acc { self => self, _ => acc }
        Expr::Match {
            target: Box::new(Expr::Ident("self".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Ident("self".into()),
                    body: Expr::Ident("self".into()),
                },
                MatchArm {
                    pattern: Pattern::Wildcard,
                    body: Expr::Ident("self".into()),
                },
            ],
        },
    ]);

    let expanded = module.expand_record_invariants_for_var("acc", &Type::Custom("Account".into()));

    assert_eq!(
        expanded[0],
        Expr::Call {
            callee: Box::new(Expr::Ident("is_valid".into())),
            args: vec![Expr::Ident("acc".into())],
        }
    );
    assert_eq!(
        expanded[1],
        Expr::Block {
            statements: vec![Expr::Let {
                name: "self".into(),
                value: Box::new(Expr::Ident("acc".into())),
            }],
            tail: Some(Box::new(Expr::Ident("self".into()))),
        }
    );
    assert_eq!(
        expanded[2],
        Expr::Match {
            target: Box::new(Expr::Ident("acc".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Ident("self".into()),
                    body: Expr::Ident("self".into()),
                },
                MatchArm {
                    pattern: Pattern::Wildcard,
                    body: Expr::Ident("acc".into()),
                },
            ],
        }
    );
}

#[test]
fn recursively_expands_nested_record_invariants_and_self_refs() {
    let module = Module {
        types: vec![
            TypeDef::Record {
                name: "Account".into(),
                fields: vec![FieldDef {
                    name: "balance".into(),
                    ty: Type::Decimal,
                }],
                invariants: vec![Expr::BinaryOp {
                    left: Box::new(Expr::Ident("balance".into())),
                    op: BinaryOperator::GreaterThanOrEqual,
                    right: Box::new(Expr::Literal(Literal::Decimal(0))),
                }],
            },
            TypeDef::Record {
                name: "Wallet".into(),
                fields: vec![
                    FieldDef {
                        name: "primary".into(),
                        ty: Type::Custom("Account".into()),
                    },
                    FieldDef {
                        name: "reserve".into(),
                        ty: Type::Custom("Account".into()),
                    },
                ],
                invariants: vec![Expr::BinaryOp {
                    left: Box::new(Expr::FieldAccess {
                        target: Box::new(Expr::FieldAccess {
                            target: Box::new(Expr::Ident("self".into())),
                            field: "primary".into(),
                        }),
                        field: "balance".into(),
                    }),
                    op: BinaryOperator::GreaterThanOrEqual,
                    right: Box::new(Expr::FieldAccess {
                        target: Box::new(Expr::FieldAccess {
                            target: Box::new(Expr::Ident("self".into())),
                            field: "reserve".into(),
                        }),
                        field: "balance".into(),
                    }),
                }],
            },
        ],
        functions: vec![],
        effects: vec![],
    };

    let expanded = module.expand_record_invariants_for_expr(
        &Expr::Ident("w".into()),
        &Type::Custom("Wallet".into()),
    );

    assert_eq!(expanded.len(), 3);
    assert_eq!(expanded[0].0, "Wallet");
    assert_eq!(expanded[1].0, "Account");
    assert_eq!(expanded[2].0, "Account");

    let w_primary_balance = Expr::FieldAccess {
        target: Box::new(Expr::FieldAccess {
            target: Box::new(Expr::Ident("w".into())),
            field: "primary".into(),
        }),
        field: "balance".into(),
    };
    let w_reserve_balance = Expr::FieldAccess {
        target: Box::new(Expr::FieldAccess {
            target: Box::new(Expr::Ident("w".into())),
            field: "reserve".into(),
        }),
        field: "balance".into(),
    };

    assert_eq!(
        expanded[0].1,
        Expr::BinaryOp {
            left: Box::new(w_primary_balance.clone()),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(w_reserve_balance.clone()),
        }
    );
    assert_eq!(
        expanded[1].1,
        Expr::BinaryOp {
            left: Box::new(w_primary_balance),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Decimal(0))),
        }
    );
    assert_eq!(
        expanded[2].1,
        Expr::BinaryOp {
            left: Box::new(w_reserve_balance),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Decimal(0))),
        }
    );

    // expand_record_invariants_for_var delegates and yields identical expressions
    let via_var = module.expand_record_invariants_for_var("w", &Type::Custom("Wallet".into()));
    assert_eq!(
        via_var,
        expanded.into_iter().map(|(_, e)| e).collect::<Vec<_>>()
    );
}

#[test]
fn cyclic_record_invariants_terminate_safely() {
    let module = Module {
        types: vec![
            TypeDef::Record {
                name: "NodeA".into(),
                fields: vec![
                    FieldDef {
                        name: "val".into(),
                        ty: Type::Int,
                    },
                    FieldDef {
                        name: "next".into(),
                        ty: Type::Custom("NodeB".into()),
                    },
                ],
                invariants: vec![Expr::BinaryOp {
                    left: Box::new(Expr::Ident("val".into())),
                    op: BinaryOperator::GreaterThanOrEqual,
                    right: Box::new(Expr::Literal(Literal::Int(0))),
                }],
            },
            TypeDef::Record {
                name: "NodeB".into(),
                fields: vec![
                    FieldDef {
                        name: "tag".into(),
                        ty: Type::Int,
                    },
                    FieldDef {
                        name: "back".into(),
                        ty: Type::Custom("NodeA".into()),
                    },
                ],
                invariants: vec![Expr::BinaryOp {
                    left: Box::new(Expr::Ident("tag".into())),
                    op: BinaryOperator::GreaterThan,
                    right: Box::new(Expr::Literal(Literal::Int(0))),
                }],
            },
        ],
        functions: vec![],
        effects: vec![],
    };

    let expanded = module
        .expand_record_invariants_for_expr(&Expr::Ident("a".into()), &Type::Custom("NodeA".into()));
    assert_eq!(expanded.len(), 2);
    assert_eq!(expanded[0].0, "NodeA");
    assert_eq!(expanded[1].0, "NodeB");
    assert_eq!(
        expanded[1].1,
        Expr::BinaryOp {
            left: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("a".into())),
                    field: "next".into(),
                }),
                field: "tag".into(),
            }),
            op: BinaryOperator::GreaterThan,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }
    );
}
