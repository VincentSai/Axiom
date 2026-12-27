use axiom_ast::{
    BinaryOperator, Expr, FieldDef, FunctionDecl, FunctionParam, Literal, MatchArm, Module,
    Pattern, Type, TypeDef, VariantDef,
};
use axiom_smt::internal_solver::{verify_with_internal_solver_context, SolverContext};
use axiom_smt::{
    check_contract_strength, find_z3_executable, generate_precondition_check_smtlib2,
    generate_requires_well_formedness_smtlib2, generate_smtlib2_with_module,
    verify_function_in_module, FalsificationStatus, SmtResult,
};

fn unit_variant(name: &str) -> VariantDef {
    VariantDef {
        name: name.to_string(),
        fields: vec![],
    }
}

fn enum_val(enum_name: &str, variant_name: &str) -> Expr {
    Expr::FieldAccess {
        target: Box::new(Expr::Ident(enum_name.to_string())),
        field: variant_name.to_string(),
    }
}

fn enum_call(enum_name: &str, variant_name: &str, args: Vec<Expr>) -> Expr {
    Expr::Call {
        callee: Box::new(enum_val(enum_name, variant_name)),
        args,
    }
}

fn unit_pat(enum_name: &str, variant_name: &str) -> Pattern {
    Pattern::Variant {
        enum_name: Some(enum_name.to_string()),
        variant_name: variant_name.to_string(),
        fields: vec![],
    }
}

fn eq(left: Expr, right: Expr) -> Expr {
    Expr::BinaryOp {
        left: Box::new(left),
        op: BinaryOperator::Equal,
        right: Box::new(right),
    }
}

fn neq(left: Expr, right: Expr) -> Expr {
    Expr::BinaryOp {
        left: Box::new(left),
        op: BinaryOperator::NotEqual,
        right: Box::new(right),
    }
}

fn implies(left: Expr, right: Expr) -> Expr {
    Expr::BinaryOp {
        left: Box::new(left),
        op: BinaryOperator::Implies,
        right: Box::new(right),
    }
}

fn gate_decision_enum() -> TypeDef {
    TypeDef::Enum {
        name: "GateDecision".into(),
        variants: vec![
            unit_variant("Pending"),
            unit_variant("Approved"),
            unit_variant("Rejected"),
        ],
    }
}

fn shape_enum() -> TypeDef {
    TypeDef::Enum {
        name: "Shape".into(),
        variants: vec![
            VariantDef {
                name: "Circle".into(),
                fields: vec![FieldDef {
                    name: "r".into(),
                    ty: Type::Int,
                }],
            },
            VariantDef {
                name: "Rect".into(),
                fields: vec![
                    FieldDef {
                        name: "w".into(),
                        ty: Type::Int,
                    },
                    FieldDef {
                        name: "h".into(),
                        ty: Type::Int,
                    },
                ],
            },
        ],
    }
}

#[test]
fn unit_enum_state_machine_proved_by_z3() {
    let func = FunctionDecl {
        name: "finalize_gate".into(),
        params: vec![
            FunctionParam {
                name: "d".into(),
                ty: Type::Custom("GateDecision".into()),
            },
            FunctionParam {
                name: "allow".into(),
                ty: Type::Bool,
            },
        ],
        return_type: Type::Custom("GateDecision".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![
            neq(
                Expr::Ident("result".into()),
                enum_val("GateDecision", "Pending"),
            ),
            implies(
                eq(
                    Expr::Ident("d".into()),
                    enum_val("GateDecision", "Approved"),
                ),
                eq(
                    Expr::Ident("result".into()),
                    enum_val("GateDecision", "Approved"),
                ),
            ),
            implies(
                eq(
                    Expr::Ident("d".into()),
                    enum_val("GateDecision", "Rejected"),
                ),
                eq(
                    Expr::Ident("result".into()),
                    enum_val("GateDecision", "Rejected"),
                ),
            ),
        ],
        body: Expr::Match {
            target: Box::new(Expr::Ident("d".into())),
            arms: vec![
                MatchArm {
                    pattern: unit_pat("GateDecision", "Pending"),
                    body: Expr::Match {
                        target: Box::new(Expr::Ident("allow".into())),
                        arms: vec![
                            MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(true)),
                                body: enum_val("GateDecision", "Approved"),
                            },
                            MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(false)),
                                body: enum_val("GateDecision", "Rejected"),
                            },
                        ],
                    },
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Approved"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Rejected"),
                    body: enum_val("GateDecision", "Rejected"),
                },
            ],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![gate_decision_enum()],
        functions: vec![func.clone()],
        effects: vec![],
    };

    let smt = generate_smtlib2_with_module(&func, Some(&module)).expect("SMT-LIB2 generation");
    let decl_pos = smt
        .find("(declare-datatype GateDecision ((GateDecision__Pending) (GateDecision__Approved) (GateDecision__Rejected)))")
        .expect("datatype declaration missing");
    let const_pos = smt.find("(declare-const ").expect("declare-const missing");
    assert!(decl_pos < const_pos, "datatype must precede declare-const");

    let result = verify_function_in_module(&func, &module);
    if find_z3_executable().is_some() {
        assert!(result.is_proved(), "expected Z3 proof, got {result:?}");
    } else {
        assert!(
            matches!(result, SmtResult::Sampled { .. }),
            "got {result:?}"
        );
    }
}

#[test]
fn unit_enum_buggy_state_machine_counterexample() {
    let func = FunctionDecl {
        name: "buggy_finalize".into(),
        params: vec![FunctionParam {
            name: "d".into(),
            ty: Type::Custom("GateDecision".into()),
        }],
        return_type: Type::Custom("GateDecision".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![implies(
            eq(
                Expr::Ident("d".into()),
                enum_val("GateDecision", "Rejected"),
            ),
            eq(
                Expr::Ident("result".into()),
                enum_val("GateDecision", "Rejected"),
            ),
        )],
        body: Expr::Match {
            target: Box::new(Expr::Ident("d".into())),
            arms: vec![
                MatchArm {
                    pattern: unit_pat("GateDecision", "Pending"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Approved"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Rejected"),
                    // Bug: flips Rejected -> Approved
                    body: enum_val("GateDecision", "Approved"),
                },
            ],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![gate_decision_enum()],
        functions: vec![func.clone()],
        effects: vec![],
    };

    let result = verify_function_in_module(&func, &module);
    assert!(
        matches!(result, SmtResult::CounterExample(_)),
        "expected counterexample, got {result:?}"
    );
}

#[test]
fn payload_enum_destructuring_and_constructor_proved_by_z3() {
    if find_z3_executable().is_none() {
        return;
    }

    let area_fn = FunctionDecl {
        name: "shape_metric".into(),
        params: vec![FunctionParam {
            name: "s".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![Expr::Match {
            target: Box::new(Expr::Ident("s".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Circle".into(),
                        fields: vec![Pattern::Ident("r".into())],
                    },
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::Ident("r".into())),
                            op: BinaryOperator::GreaterThanOrEqual,
                            right: Box::new(Expr::Literal(Literal::Int(0))),
                        }),
                        op: BinaryOperator::And,
                        right: Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::Ident("r".into())),
                            op: BinaryOperator::LessThanOrEqual,
                            right: Box::new(Expr::Literal(Literal::Int(1000))),
                        }),
                    },
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Rect".into(),
                        fields: vec![Pattern::Ident("w".into()), Pattern::Ident("h".into())],
                    },
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::BinaryOp {
                                left: Box::new(Expr::Ident("w".into())),
                                op: BinaryOperator::GreaterThanOrEqual,
                                right: Box::new(Expr::Literal(Literal::Int(0))),
                            }),
                            op: BinaryOperator::And,
                            right: Box::new(Expr::BinaryOp {
                                left: Box::new(Expr::Ident("w".into())),
                                op: BinaryOperator::LessThanOrEqual,
                                right: Box::new(Expr::Literal(Literal::Int(1000))),
                            }),
                        }),
                        op: BinaryOperator::And,
                        right: Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::BinaryOp {
                                left: Box::new(Expr::Ident("h".into())),
                                op: BinaryOperator::GreaterThanOrEqual,
                                right: Box::new(Expr::Literal(Literal::Int(0))),
                            }),
                            op: BinaryOperator::And,
                            right: Box::new(Expr::BinaryOp {
                                left: Box::new(Expr::Ident("h".into())),
                                op: BinaryOperator::LessThanOrEqual,
                                right: Box::new(Expr::Literal(Literal::Int(1000))),
                            }),
                        }),
                    },
                },
            ],
        }],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
        body: Expr::Match {
            target: Box::new(Expr::Ident("s".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Circle".into(),
                        fields: vec![Pattern::Ident("r".into())],
                    },
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::Ident("r".into())),
                        op: BinaryOperator::Multiply,
                        right: Box::new(Expr::Ident("r".into())),
                    },
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Rect".into(),
                        fields: vec![Pattern::Ident("w".into()), Pattern::Ident("h".into())],
                    },
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::Ident("w".into())),
                        op: BinaryOperator::Multiply,
                        right: Box::new(Expr::Ident("h".into())),
                    },
                },
            ],
        },
        is_ghost: false,
    };

    let make_circle_fn = FunctionDecl {
        name: "make_circle".into(),
        params: vec![FunctionParam {
            name: "r".into(),
            ty: Type::Int,
        }],
        return_type: Type::Custom("Shape".into()),
        effects: vec![],
        requires: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("r".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
        ensures: vec![eq(
            Expr::Ident("result".into()),
            enum_call("Shape", "Circle", vec![Expr::Ident("r".into())]),
        )],
        body: enum_call("Shape", "Circle", vec![Expr::Ident("r".into())]),
        is_ghost: false,
    };

    let module = Module {
        types: vec![shape_enum()],
        functions: vec![area_fn.clone(), make_circle_fn.clone()],
        effects: vec![],
    };

    let smt = generate_smtlib2_with_module(&area_fn, Some(&module)).expect("SMT-LIB2 generation");
    assert!(
        smt.contains("((_ is Shape__Circle) s)"),
        "missing Circle tester in SMT:\n{smt}"
    );
    assert!(
        smt.contains("(Shape__Circle__f0 s)"),
        "missing Circle accessor in SMT:\n{smt}"
    );
    assert!(
        smt.contains("(=> ((_ is Shape__Circle) s) (and (>= (Shape__Circle__f0 s) (- 9223372036854775808)) (<= (Shape__Circle__f0 s) 9223372036854775807)))"),
        "missing guarded i64 bounds for Circle payload:\n{smt}"
    );

    let vac = generate_precondition_check_smtlib2(&area_fn, Some(&module))
        .expect("vacuity query generation");
    assert!(
        vac.find("(declare-datatype Shape").unwrap() < vac.find("(declare-const ").unwrap(),
        "vacuity query must declare datatypes before declare-const"
    );

    let wf = generate_requires_well_formedness_smtlib2(&area_fn, Some(&module))
        .expect("WF query generation");
    assert!(wf.is_none(), "no unsafe ops in requires");

    let res_area = verify_function_in_module(&area_fn, &module);
    assert!(
        res_area.is_proved(),
        "expected Z3 proof for area_fn, got {res_area:?}"
    );

    let res_ctor = verify_function_in_module(&make_circle_fn, &module);
    assert!(
        res_ctor.is_proved(),
        "expected Z3 proof for make_circle_fn, got {res_ctor:?}"
    );
}

#[test]
fn payload_enum_overflow_and_div_by_zero_caught() {
    if find_z3_executable().is_none() {
        return;
    }

    let overflow_fn = FunctionDecl {
        name: "unsafe_rect_area".into(),
        params: vec![FunctionParam {
            name: "s".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Match {
            target: Box::new(Expr::Ident("s".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Circle".into(),
                        fields: vec![Pattern::Ident("r".into())],
                    },
                    body: Expr::Ident("r".into()),
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Rect".into(),
                        fields: vec![Pattern::Ident("w".into()), Pattern::Ident("h".into())],
                    },
                    // Can overflow i64 without upper bound
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::Ident("w".into())),
                        op: BinaryOperator::Multiply,
                        right: Box::new(Expr::Ident("h".into())),
                    },
                },
            ],
        },
        is_ghost: false,
    };

    let div_fn = FunctionDecl {
        name: "unsafe_circle_div".into(),
        params: vec![FunctionParam {
            name: "s".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Match {
            target: Box::new(Expr::Ident("s".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Circle".into(),
                        fields: vec![Pattern::Ident("r".into())],
                    },
                    // Division by zero when r == 0
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::Literal(Literal::Int(100))),
                        op: BinaryOperator::Divide,
                        right: Box::new(Expr::Ident("r".into())),
                    },
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Shape".into()),
                        variant_name: "Rect".into(),
                        fields: vec![Pattern::Ident("w".into()), Pattern::Wildcard],
                    },
                    body: Expr::Ident("w".into()),
                },
            ],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![shape_enum()],
        functions: vec![overflow_fn.clone(), div_fn.clone()],
        effects: vec![],
    };

    let res_overflow = verify_function_in_module(&overflow_fn, &module);
    assert!(
        matches!(res_overflow, SmtResult::CounterExample(_)),
        "expected overflow counterexample, got {res_overflow:?}"
    );

    let res_div = verify_function_in_module(&div_fn, &module);
    assert!(
        matches!(res_div, SmtResult::CounterExample(_)),
        "expected div-by-zero counterexample, got {res_div:?}"
    );
}

#[test]
fn record_with_enum_field_and_invariant_proved_by_z3() {
    if find_z3_executable().is_none() {
        return;
    }

    let order_record = TypeDef::Record {
        name: "Order".into(),
        fields: vec![
            FieldDef {
                name: "amount".into(),
                ty: Type::Int,
            },
            FieldDef {
                name: "status".into(),
                ty: Type::Custom("GateDecision".into()),
            },
            FieldDef {
                name: "shape".into(),
                ty: Type::Custom("Shape".into()),
            },
        ],
        invariants: vec![implies(
            eq(
                Expr::Ident("status".into()),
                enum_val("GateDecision", "Approved"),
            ),
            Expr::BinaryOp {
                left: Box::new(Expr::Ident("amount".into())),
                op: BinaryOperator::GreaterThan,
                right: Box::new(Expr::Literal(Literal::Int(0))),
            },
        )],
    };

    let approve_fn = FunctionDecl {
        name: "approve_order".into(),
        params: vec![FunctionParam {
            name: "o".into(),
            ty: Type::Custom("Order".into()),
        }],
        return_type: Type::Custom("Order".into()),
        effects: vec![],
        requires: vec![Expr::BinaryOp {
            left: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("o".into())),
                field: "amount".into(),
            }),
            op: BinaryOperator::GreaterThan,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
        ensures: vec![eq(
            Expr::FieldAccess {
                target: Box::new(Expr::Ident("result".into())),
                field: "status".into(),
            },
            enum_val("GateDecision", "Approved"),
        )],
        body: Expr::RecordUpdate {
            ty_name: None,
            base: Box::new(Expr::Ident("o".into())),
            updates: vec![("status".into(), enum_val("GateDecision", "Approved"))],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![gate_decision_enum(), shape_enum(), order_record],
        functions: vec![approve_fn.clone()],
        effects: vec![],
    };

    let smt =
        generate_smtlib2_with_module(&approve_fn, Some(&module)).expect("SMT-LIB2 generation");
    assert!(
        smt.contains("(declare-const o_status GateDecision)"),
        "expected flattened enum field decl:\n{smt}"
    );
    assert!(
        smt.contains("(=> ((_ is Shape__Circle) o_shape)"),
        "expected guarded payload bounds on flattened record enum field:\n{smt}"
    );

    let result = verify_function_in_module(&approve_fn, &module);
    assert!(result.is_proved(), "expected Z3 proof, got {result:?}");
}

#[test]
fn nested_enum_topological_order_proved_by_z3() {
    if find_z3_executable().is_none() {
        return;
    }

    // Declare Outer BEFORE Inner intentionally to verify topological ordering.
    let outer = TypeDef::Enum {
        name: "Outer".into(),
        variants: vec![
            unit_variant("Empty"),
            VariantDef {
                name: "Wrap".into(),
                fields: vec![FieldDef {
                    name: "inner".into(),
                    ty: Type::Custom("Inner".into()),
                }],
            },
        ],
    };
    let inner = TypeDef::Enum {
        name: "Inner".into(),
        variants: vec![
            unit_variant("None"),
            VariantDef {
                name: "Some".into(),
                fields: vec![FieldDef {
                    name: "val".into(),
                    ty: Type::Int,
                }],
            },
        ],
    };

    let unwrap_nonneg = FunctionDecl {
        name: "unwrap_nonneg".into(),
        params: vec![FunctionParam {
            name: "x".into(),
            ty: Type::Custom("Outer".into()),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
        body: Expr::Match {
            target: Box::new(Expr::Ident("x".into())),
            arms: vec![
                MatchArm {
                    pattern: unit_pat("Outer", "Empty"),
                    body: Expr::Literal(Literal::Int(0)),
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Outer".into()),
                        variant_name: "Wrap".into(),
                        fields: vec![Pattern::Variant {
                            enum_name: Some("Inner".into()),
                            variant_name: "Some".into(),
                            fields: vec![Pattern::Ident("v".into())],
                        }],
                    },
                    body: Expr::Match {
                        target: Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::Ident("v".into())),
                            op: BinaryOperator::GreaterThanOrEqual,
                            right: Box::new(Expr::Literal(Literal::Int(0))),
                        }),
                        arms: vec![
                            MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(true)),
                                body: Expr::Ident("v".into()),
                            },
                            MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(false)),
                                body: Expr::Literal(Literal::Int(0)),
                            },
                        ],
                    },
                },
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Outer".into()),
                        variant_name: "Wrap".into(),
                        fields: vec![Pattern::Wildcard],
                    },
                    body: Expr::Literal(Literal::Int(0)),
                },
            ],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![outer, inner],
        functions: vec![unwrap_nonneg.clone()],
        effects: vec![],
    };

    let smt = generate_smtlib2_with_module(&unwrap_nonneg, Some(&module)).expect("SMT-LIB2");
    let inner_pos = smt
        .find("(declare-datatype Inner ")
        .expect("Inner declared");
    let outer_pos = smt
        .find("(declare-datatype Outer ")
        .expect("Outer declared");
    assert!(
        inner_pos < outer_pos,
        "Inner must be declared before Outer:\n{smt}"
    );

    let result = verify_function_in_module(&unwrap_nonneg, &module);
    assert!(result.is_proved(), "expected Z3 proof, got {result:?}");
}

#[test]
fn recursive_and_unsupported_enums_fail_closed() {
    let recursive = TypeDef::Enum {
        name: "RecExpr".into(),
        variants: vec![
            VariantDef {
                name: "Num".into(),
                fields: vec![FieldDef {
                    name: "v".into(),
                    ty: Type::Int,
                }],
            },
            VariantDef {
                name: "Neg".into(),
                fields: vec![FieldDef {
                    name: "inner".into(),
                    ty: Type::Custom("RecExpr".into()),
                }],
            },
        ],
    };

    let mutual_a = TypeDef::Enum {
        name: "Even".into(),
        variants: vec![
            unit_variant("Zero"),
            VariantDef {
                name: "Succ".into(),
                fields: vec![FieldDef {
                    name: "prev".into(),
                    ty: Type::Custom("Odd".into()),
                }],
            },
        ],
    };
    let mutual_b = TypeDef::Enum {
        name: "Odd".into(),
        variants: vec![VariantDef {
            name: "Succ".into(),
            fields: vec![FieldDef {
                name: "prev".into(),
                ty: Type::Custom("Even".into()),
            }],
        }],
    };

    let bad_float = TypeDef::Enum {
        name: "FloatBox".into(),
        variants: vec![VariantDef {
            name: "Val".into(),
            fields: vec![FieldDef {
                name: "x".into(),
                ty: Type::Float,
            }],
        }],
    };

    let bad_str = TypeDef::Enum {
        name: "StrBox".into(),
        variants: vec![VariantDef {
            name: "Msg".into(),
            fields: vec![FieldDef {
                name: "s".into(),
                ty: Type::String,
            }],
        }],
    };

    for (ty_def, ty_name) in [
        (recursive, "RecExpr"),
        (bad_float, "FloatBox"),
        (bad_str, "StrBox"),
    ] {
        let func = FunctionDecl {
            name: format!("id_{ty_name}"),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Custom(ty_name.into()),
            }],
            return_type: Type::Custom(ty_name.into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![eq(Expr::Ident("result".into()), Expr::Ident("x".into()))],
            body: Expr::Ident("x".into()),
            is_ghost: false,
        };
        let module = Module {
            types: vec![ty_def],
            functions: vec![func.clone()],
            effects: vec![],
        };
        assert!(generate_smtlib2_with_module(&func, Some(&module)).is_err());
        let res = verify_function_in_module(&func, &module);
        assert!(
            matches!(res, SmtResult::Skipped(_)),
            "expected Skipped for {ty_name}, got {res:?}"
        );
    }

    let mutual_fn = FunctionDecl {
        name: "id_even".into(),
        params: vec![FunctionParam {
            name: "x".into(),
            ty: Type::Custom("Even".into()),
        }],
        return_type: Type::Custom("Even".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![eq(Expr::Ident("result".into()), Expr::Ident("x".into()))],
        body: Expr::Ident("x".into()),
        is_ghost: false,
    };
    let mutual_module = Module {
        types: vec![mutual_a, mutual_b],
        functions: vec![mutual_fn.clone()],
        effects: vec![],
    };
    assert!(generate_smtlib2_with_module(&mutual_fn, Some(&mutual_module)).is_err());
    assert!(matches!(
        verify_function_in_module(&mutual_fn, &mutual_module),
        SmtResult::Skipped(_)
    ));
}

#[test]
fn internal_solver_handles_unit_enums_and_skips_payload_enums() {
    let ok_fn = FunctionDecl {
        name: "flip_decision".into(),
        params: vec![FunctionParam {
            name: "d".into(),
            ty: Type::Custom("GateDecision".into()),
        }],
        return_type: Type::Custom("GateDecision".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![neq(
            Expr::Ident("result".into()),
            enum_val("GateDecision", "Pending"),
        )],
        body: Expr::Match {
            target: Box::new(Expr::Ident("d".into())),
            arms: vec![
                MatchArm {
                    pattern: unit_pat("GateDecision", "Pending"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Approved"),
                    body: enum_val("GateDecision", "Rejected"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Rejected"),
                    body: enum_val("GateDecision", "Approved"),
                },
            ],
        },
        is_ghost: false,
    };
    let unit_mod = Module {
        types: vec![gate_decision_enum()],
        functions: vec![ok_fn.clone()],
        effects: vec![],
    };
    let ctx = SolverContext::from_module(&unit_mod);
    let ok_res = verify_with_internal_solver_context(&ok_fn, Some(&ctx));
    assert!(
        matches!(ok_res, SmtResult::Sampled { points_checked: 3 }),
        "expected Sampled over 3 variants, got {ok_res:?}"
    );

    let mut bad_fn = ok_fn.clone();
    bad_fn.ensures = vec![eq(
        Expr::Ident("result".into()),
        enum_val("GateDecision", "Approved"),
    )];
    let bad_res = verify_with_internal_solver_context(&bad_fn, Some(&ctx));
    assert!(
        matches!(bad_res, SmtResult::CounterExample(_)),
        "expected CounterExample from internal solver, got {bad_res:?}"
    );

    let payload_fn = FunctionDecl {
        name: "id_shape".into(),
        params: vec![FunctionParam {
            name: "s".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Custom("Shape".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![eq(Expr::Ident("result".into()), Expr::Ident("s".into()))],
        body: Expr::Ident("s".into()),
        is_ghost: false,
    };
    let payload_mod = Module {
        types: vec![shape_enum()],
        functions: vec![payload_fn.clone()],
        effects: vec![],
    };
    let p_ctx = SolverContext::from_module(&payload_mod);
    assert!(matches!(
        verify_with_internal_solver_context(&payload_fn, Some(&p_ctx)),
        SmtResult::Skipped(_)
    ));
}

#[test]
fn falsification_classifies_weak_and_strong_enum_contracts() {
    let weak_fn = FunctionDecl {
        name: "weak_transition".into(),
        params: vec![FunctionParam {
            name: "d".into(),
            ty: Type::Custom("GateDecision".into()),
        }],
        return_type: Type::Custom("GateDecision".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![neq(
            Expr::Ident("result".into()),
            enum_val("GateDecision", "Pending"),
        )],
        body: Expr::Match {
            target: Box::new(Expr::Ident("d".into())),
            arms: vec![
                MatchArm {
                    pattern: unit_pat("GateDecision", "Pending"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Approved"),
                    body: enum_val("GateDecision", "Approved"),
                },
                MatchArm {
                    pattern: unit_pat("GateDecision", "Rejected"),
                    body: enum_val("GateDecision", "Rejected"),
                },
            ],
        },
        is_ghost: false,
    };

    let strong_fn = FunctionDecl {
        name: "strong_transition".into(),
        params: vec![FunctionParam {
            name: "d".into(),
            ty: Type::Custom("GateDecision".into()),
        }],
        return_type: Type::Custom("GateDecision".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![
            implies(
                eq(Expr::Ident("d".into()), enum_val("GateDecision", "Pending")),
                eq(
                    Expr::Ident("result".into()),
                    enum_val("GateDecision", "Approved"),
                ),
            ),
            implies(
                eq(
                    Expr::Ident("d".into()),
                    enum_val("GateDecision", "Approved"),
                ),
                eq(
                    Expr::Ident("result".into()),
                    enum_val("GateDecision", "Approved"),
                ),
            ),
            implies(
                eq(
                    Expr::Ident("d".into()),
                    enum_val("GateDecision", "Rejected"),
                ),
                eq(
                    Expr::Ident("result".into()),
                    enum_val("GateDecision", "Rejected"),
                ),
            ),
        ],
        body: weak_fn.body.clone(),
        is_ghost: false,
    };

    let module = Module {
        types: vec![gate_decision_enum()],
        functions: vec![weak_fn.clone(), strong_fn.clone()],
        effects: vec![],
    };

    let weak_report = check_contract_strength(&weak_fn, &module);
    assert_eq!(
        weak_report.status,
        FalsificationStatus::WeakContract,
        "expected WeakContract, got {weak_report:?}"
    );

    let strong_report = check_contract_strength(&strong_fn, &module);
    assert_eq!(
        strong_report.status,
        FalsificationStatus::Strong,
        "expected Strong, got {strong_report:?}"
    );
}

#[test]
fn pattern_binding_shadowing_does_not_capture_div_by_zero_safety() {
    if find_z3_executable().is_none() {
        return;
    }

    let boxed_enum = TypeDef::Enum {
        name: "Boxed".into(),
        variants: vec![
            unit_variant("Empty"),
            VariantDef {
                name: "Val".into(),
                fields: vec![FieldDef {
                    name: "x".into(),
                    ty: Type::Int,
                }],
            },
        ],
    };

    // Case (a): `match a { Boxed.Val(x) => { let d = x; let x = 1; 10 / d }, Boxed.Empty => 0 }`
    let let_shadow_fn = FunctionDecl {
        name: "div_after_let_shadow".into(),
        params: vec![FunctionParam {
            name: "a".into(),
            ty: Type::Custom("Boxed".into()),
        }],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Match {
            target: Box::new(Expr::Ident("a".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Boxed".into()),
                        variant_name: "Val".into(),
                        fields: vec![Pattern::Ident("x".into())],
                    },
                    body: Expr::Block {
                        statements: vec![
                            Expr::Let {
                                name: "d".into(),
                                value: Box::new(Expr::Ident("x".into())),
                            },
                            Expr::Let {
                                name: "x".into(),
                                value: Box::new(Expr::Literal(Literal::Int(1))),
                            },
                        ],
                        tail: Some(Box::new(Expr::BinaryOp {
                            left: Box::new(Expr::Literal(Literal::Int(10))),
                            op: BinaryOperator::Divide,
                            right: Box::new(Expr::Ident("d".into())),
                        })),
                    },
                },
                MatchArm {
                    pattern: unit_pat("Boxed", "Empty"),
                    body: Expr::Literal(Literal::Int(0)),
                },
            ],
        },
        is_ghost: false,
    };

    // Case (b): `match a { Boxed.Val(x) => { let d = x; match b { Boxed.Val(x) => 10 / d, Boxed.Empty => 0 } }, Boxed.Empty => 0 }`
    let nested_match_shadow_fn = FunctionDecl {
        name: "div_after_nested_match_shadow".into(),
        params: vec![
            FunctionParam {
                name: "a".into(),
                ty: Type::Custom("Boxed".into()),
            },
            FunctionParam {
                name: "b".into(),
                ty: Type::Custom("Boxed".into()),
            },
        ],
        return_type: Type::Int,
        effects: vec![],
        requires: vec![eq(
            Expr::Ident("b".into()),
            enum_call("Boxed", "Val", vec![Expr::Literal(Literal::Int(1))]),
        )],
        ensures: vec![Expr::Literal(Literal::Bool(true))],
        body: Expr::Match {
            target: Box::new(Expr::Ident("a".into())),
            arms: vec![
                MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Boxed".into()),
                        variant_name: "Val".into(),
                        fields: vec![Pattern::Ident("x".into())],
                    },
                    body: Expr::Block {
                        statements: vec![Expr::Let {
                            name: "d".into(),
                            value: Box::new(Expr::Ident("x".into())),
                        }],
                        tail: Some(Box::new(Expr::Match {
                            target: Box::new(Expr::Ident("b".into())),
                            arms: vec![
                                MatchArm {
                                    pattern: Pattern::Variant {
                                        enum_name: Some("Boxed".into()),
                                        variant_name: "Val".into(),
                                        fields: vec![Pattern::Ident("x".into())],
                                    },
                                    body: Expr::BinaryOp {
                                        left: Box::new(Expr::Literal(Literal::Int(10))),
                                        op: BinaryOperator::Divide,
                                        right: Box::new(Expr::Ident("d".into())),
                                    },
                                },
                                MatchArm {
                                    pattern: unit_pat("Boxed", "Empty"),
                                    body: Expr::Literal(Literal::Int(0)),
                                },
                            ],
                        })),
                    },
                },
                MatchArm {
                    pattern: unit_pat("Boxed", "Empty"),
                    body: Expr::Literal(Literal::Int(0)),
                },
            ],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![boxed_enum],
        functions: vec![let_shadow_fn.clone(), nested_match_shadow_fn.clone()],
        effects: vec![],
    };

    let (res_a, obs_a) = axiom_smt::verify_function_with_obligations(&let_shadow_fn, &module);
    assert!(
        matches!(res_a, SmtResult::CounterExample(_)),
        "let-shadowing must not capture outer pattern var; got {res_a:?}"
    );
    assert!(
        obs_a
            .iter()
            .any(|ob| ob.kind == axiom_smt::ObligationKind::DivByZero
                && matches!(ob.outcome, axiom_smt::ObligationOutcome::Failed { .. })),
        "expected failed DivByZero obligation for case (a), got {obs_a:?}"
    );

    let (res_b, obs_b) =
        axiom_smt::verify_function_with_obligations(&nested_match_shadow_fn, &module);
    assert!(
        matches!(res_b, SmtResult::CounterExample(_)),
        "nested match pattern shadowing must not capture outer pattern var; got {res_b:?}"
    );
    assert!(
        obs_b
            .iter()
            .any(|ob| ob.kind == axiom_smt::ObligationKind::DivByZero
                && matches!(ob.outcome, axiom_smt::ObligationOutcome::Failed { .. })),
        "expected failed DivByZero obligation for case (b), got {obs_b:?}"
    );
}

#[test]
fn binary_is_emits_smt_tester_for_unit_and_payload_variants_and_eq_for_values() {
    let shape_enum = TypeDef::Enum {
        name: "Shape".into(),
        variants: vec![
            VariantDef {
                name: "Point".into(),
                fields: vec![],
            },
            VariantDef {
                name: "Circle".into(),
                fields: vec![FieldDef {
                    name: "radius".into(),
                    ty: Type::Int,
                }],
            },
        ],
    };
    let box_record = TypeDef::Record {
        name: "ShapeBox".into(),
        fields: vec![FieldDef {
            name: "shape".into(),
            ty: Type::Custom("Shape".into()),
        }],
        invariants: vec![],
    };

    // 1. Qualified payload variant: `result is Shape.Circle`
    let make_circle = FunctionDecl {
        name: "make_circle".into(),
        params: vec![FunctionParam {
            name: "r".into(),
            ty: Type::Int,
        }],
        return_type: Type::Custom("Shape".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::Is,
            right: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("Shape".into())),
                field: "Circle".into(),
            }),
        }],
        body: Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("Shape".into())),
                field: "Circle".into(),
            }),
            args: vec![Expr::Ident("r".into())],
        },
        is_ghost: false,
    };

    // 2. Bare unit variant: `result is Point`
    let make_point = FunctionDecl {
        name: "make_point".into(),
        params: vec![],
        return_type: Type::Custom("Shape".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::Is,
            right: Box::new(Expr::Ident("Point".into())),
        }],
        body: Expr::FieldAccess {
            target: Box::new(Expr::Ident("Shape".into())),
            field: "Point".into(),
        },
        is_ghost: false,
    };

    // 3. Bare payload variant: `s is Circle`
    let is_circle_bare = FunctionDecl {
        name: "check_circle_bare".into(),
        params: vec![FunctionParam {
            name: "s".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Bool,
        effects: vec![],
        requires: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("s".into())),
            op: BinaryOperator::Is,
            right: Box::new(Expr::Ident("Circle".into())),
        }],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::Equal,
            right: Box::new(Expr::Literal(Literal::Bool(true))),
        }],
        body: Expr::BinaryOp {
            left: Box::new(Expr::Ident("s".into())),
            op: BinaryOperator::Is,
            right: Box::new(Expr::Ident("Circle".into())),
        },
        is_ghost: false,
    };

    // 4. Value equality: `result.shape is shape` (where `shape` is a parameter)
    let wrap_shape = FunctionDecl {
        name: "wrap_shape".into(),
        params: vec![FunctionParam {
            name: "shape".into(),
            ty: Type::Custom("Shape".into()),
        }],
        return_type: Type::Custom("ShapeBox".into()),
        effects: vec![],
        requires: vec![],
        ensures: vec![Expr::BinaryOp {
            left: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("result".into())),
                field: "shape".into(),
            }),
            op: BinaryOperator::Is,
            right: Box::new(Expr::Ident("shape".into())),
        }],
        body: Expr::RecordInit {
            ty_name: Some("ShapeBox".into()),
            fields: vec![("shape".into(), Expr::Ident("shape".into()))],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![shape_enum, box_record],
        functions: vec![
            make_circle.clone(),
            make_point.clone(),
            is_circle_bare.clone(),
            wrap_shape.clone(),
        ],
        effects: vec![],
    };

    let smt_circle =
        generate_smtlib2_with_module(&make_circle, Some(&module)).expect("smt for make_circle");
    assert!(
        smt_circle.contains("((_ is Shape__Circle) result)"),
        "expected ((_ is Shape__Circle) result), got:\n{smt_circle}"
    );

    let smt_point =
        generate_smtlib2_with_module(&make_point, Some(&module)).expect("smt for make_point");
    assert!(
        smt_point.contains("((_ is Shape__Point) result)"),
        "expected ((_ is Shape__Point) result), got:\n{smt_point}"
    );

    let smt_bare = generate_smtlib2_with_module(&is_circle_bare, Some(&module))
        .expect("smt for check_circle_bare");
    assert!(
        smt_bare.contains("((_ is Shape__Circle) s)"),
        "expected ((_ is Shape__Circle) s), got:\n{smt_bare}"
    );

    let smt_val =
        generate_smtlib2_with_module(&wrap_shape, Some(&module)).expect("smt for wrap_shape");
    assert!(
        smt_val.contains("(= result_shape shape)"),
        "expected value equality (= result_shape shape), got:\n{smt_val}"
    );

    if axiom_smt::find_z3_executable().is_some() {
        for f in [&make_circle, &make_point, &is_circle_bare, &wrap_shape] {
            let res = verify_function_in_module(f, &module);
            assert!(
                res.is_proved(),
                "expected `{}` to prove under Z3, got: {res:?}",
                f.name
            );
        }
    }
}
