use axiom_ast::{
    BinaryOperator, Expr, FieldDef, FunctionDecl, FunctionParam, Literal, Module, Type, TypeDef,
};
use axiom_smt::cascade::{verify_dependent_closure, CascadeFailure};
use axiom_smt::{ObligationKind, ObligationOutcome};

fn dummy_int_func(name: &str, body: Expr) -> FunctionDecl {
    FunctionDecl {
        name: name.to_string(),
        params: vec![FunctionParam {
            name: "x".to_string(),
            ty: Type::Int,
        }],
        return_type: Type::Int,
        effects: Vec::new(),
        requires: Vec::new(),
        ensures: Vec::new(),
        body,
        is_ghost: false,
    }
}

#[test]
fn test_cascade_verification_proves_downstream_when_valid() {
    // inc(x: Int) -> Int requires x >= 0 && x < 1000 ensures result == x + 1 { x + 1 }
    let mut inc_func = dummy_int_func(
        "inc",
        Expr::BinaryOp {
            op: BinaryOperator::Add,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1))),
        },
    );
    inc_func.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThanOrEqual,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1000))),
        },
    ];
    inc_func.ensures = vec![Expr::BinaryOp {
        op: BinaryOperator::Equal,
        left: Box::new(Expr::Ident("result".to_string())),
        right: Box::new(Expr::BinaryOp {
            op: BinaryOperator::Add,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1))),
        }),
    }];

    // caller(x: Int) -> Int requires x > 0 && x < 500 ensures result > 0 { inc(x) }
    let mut caller_func = dummy_int_func(
        "caller",
        Expr::Call {
            callee: Box::new(Expr::Ident("inc".to_string())),
            args: vec![Expr::Ident("x".to_string())],
        },
    );
    caller_func.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(500))),
        },
    ];
    caller_func.ensures = vec![Expr::BinaryOp {
        op: BinaryOperator::GreaterThan,
        left: Box::new(Expr::Ident("result".to_string())),
        right: Box::new(Expr::Literal(Literal::Int(0))),
    }];

    let module = Module {
        types: Vec::new(),
        effects: Vec::new(),
        functions: vec![inc_func, caller_func],
    };

    // 触发对 "inc" 的修改检验，级联闭包应当包含 "inc" 和 "caller"，且两者均证明通过
    let report = verify_dependent_closure(&module, &["inc"]);
    assert!(report.is_all_proved());
    assert!(report.verified_functions.contains(&"inc".to_string()));
    assert!(report.verified_functions.contains(&"caller".to_string()));
    assert!(report.failures.is_empty());
}

#[test]
fn test_cascade_verification_catches_upstream_breaking_downstream() {
    // helper(x: Int) -> Int requires x > 100 ensures result > 100 { x }
    let mut helper = dummy_int_func("helper", Expr::Ident("x".to_string()));
    helper.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(100))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1000))),
        },
    ];
    helper.ensures = vec![Expr::BinaryOp {
        op: BinaryOperator::GreaterThan,
        left: Box::new(Expr::Ident("result".to_string())),
        right: Box::new(Expr::Literal(Literal::Int(100))),
    }];

    // caller(x: Int) -> Int requires x == 10 ensures result > 0 { helper(x) }
    // 违背 helper 的 requires x > 100，或如果 helper 返回的是未证明实现
    // 如果 caller 体内如果包含一个无法证明的后置条件，如 ensures result < 0 { helper(x) }
    let mut caller = dummy_int_func(
        "caller",
        Expr::Call {
            callee: Box::new(Expr::Ident("helper".to_string())),
            args: vec![Expr::Ident("x".to_string())],
        },
    );
    caller.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(100))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1000))),
        },
    ];
    // 故意写入与 helper(x) > 100 矛盾的断言：ensures result < 0
    caller.ensures = vec![Expr::BinaryOp {
        op: BinaryOperator::LessThan,
        left: Box::new(Expr::Ident("result".to_string())),
        right: Box::new(Expr::Literal(Literal::Int(0))),
    }];

    let module = Module {
        types: Vec::new(),
        effects: Vec::new(),
        functions: vec![helper, caller],
    };

    // 触发对 "helper" 的修改检验，级联闭包检查 "caller" 时必须检测出反例！
    let report = verify_dependent_closure(&module, &["helper"]);
    assert!(!report.is_all_proved());
    assert!(!report.failures.is_empty());
    let caller_failure = report
        .failures
        .iter()
        .find(|f| f.function_name == "caller")
        .expect("caller failure expected");
    assert!(
        !caller_failure.failed_obligations.is_empty(),
        "expected failed_obligations to be populated, got {caller_failure:?}"
    );
    assert!(caller_failure.failed_obligations.iter().any(|o| {
        o.kind == ObligationKind::EnsuresClause(0)
            && matches!(
                o.outcome,
                ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
            )
    }));
}

#[test]
fn test_cascade_verification_ghost_change_breaks_downstream_and_populates_obligations() {
    // ghost fn bonus(x: Int) -> Int { x - 10 } (no standalone contract)
    let mut bonus = dummy_int_func(
        "bonus",
        Expr::BinaryOp {
            op: BinaryOperator::Subtract,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(10))),
        },
    );
    bonus.is_ghost = true;

    // caller(x: Int) -> Int requires x > 0 && x < 100 ensures result == bonus(x) && result > 0 { x }
    let mut caller = dummy_int_func("caller", Expr::Ident("x".to_string()));
    caller.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(100))),
        },
    ];
    caller.ensures = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThan,
            left: Box::new(Expr::Ident("result".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::Equal,
            left: Box::new(Expr::Ident("result".to_string())),
            right: Box::new(Expr::Call {
                callee: Box::new(Expr::Ident("bonus".to_string())),
                args: vec![Expr::Ident("x".to_string())],
            }),
        },
    ];

    let module = Module {
        types: Vec::new(),
        effects: Vec::new(),
        functions: vec![bonus, caller],
    };

    let report = verify_dependent_closure(&module, &["bonus"]);
    // Uncontracted ghost helper `bonus` must be skipped (not verified or failed).
    assert!(!report.verified_functions.contains(&"bonus".to_string()));
    assert!(!report.results.contains_key("bonus"));
    assert!(!report.failures.iter().any(|f| f.function_name == "bonus"));

    // Downstream contracted `caller` must fail with `failed_obligations` populated for ensures_1.
    assert!(report.verified_functions.contains(&"caller".to_string()));
    let caller_failure = report
        .failures
        .iter()
        .find(|f| f.function_name == "caller")
        .expect("caller should fail cascade verification when ghost helper changes");
    assert!(
        !caller_failure.failed_obligations.is_empty(),
        "expected failed_obligations on caller failure: {caller_failure:?}"
    );
    assert!(
        caller_failure.failed_obligations.iter().any(|o| {
            o.kind == ObligationKind::EnsuresClause(1)
                && matches!(
                    o.outcome,
                    ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
                )
        }),
        "expected ensures_1 to fail: {:?}",
        caller_failure.failed_obligations
    );
}

#[test]
fn test_cascade_verification_includes_return_record_invariant_only_function() {
    let balance_type = TypeDef::Record {
        name: "Balance".to_string(),
        fields: vec![FieldDef {
            name: "amount".to_string(),
            ty: Type::Int,
        }],
        invariants: vec![Expr::BinaryOp {
            op: BinaryOperator::GreaterThanOrEqual,
            left: Box::new(Expr::Ident("amount".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        }],
    };

    // Upstream helper returns negative value, breaking Balance's invariant!
    let mut compute = dummy_int_func(
        "compute",
        Expr::BinaryOp {
            op: BinaryOperator::Subtract,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(5))),
        },
    );
    compute.requires = vec![
        Expr::BinaryOp {
            op: BinaryOperator::GreaterThanOrEqual,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(0))),
        },
        Expr::BinaryOp {
            op: BinaryOperator::LessThan,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(100))),
        },
    ];
    compute.ensures = vec![Expr::BinaryOp {
        op: BinaryOperator::Equal,
        left: Box::new(Expr::Ident("result".to_string())),
        right: Box::new(Expr::BinaryOp {
            op: BinaryOperator::Subtract,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(5))),
        }),
    }];

    // Downstream has NO `ensures` clauses, ONLY a return-type Record invariant.
    let make_balance = FunctionDecl {
        name: "make_balance".to_string(),
        params: vec![FunctionParam {
            name: "x".to_string(),
            ty: Type::Int,
        }],
        return_type: Type::Custom("Balance".to_string()),
        effects: Vec::new(),
        requires: vec![
            Expr::BinaryOp {
                op: BinaryOperator::GreaterThanOrEqual,
                left: Box::new(Expr::Ident("x".to_string())),
                right: Box::new(Expr::Literal(Literal::Int(0))),
            },
            Expr::BinaryOp {
                op: BinaryOperator::LessThan,
                left: Box::new(Expr::Ident("x".to_string())),
                right: Box::new(Expr::Literal(Literal::Int(100))),
            },
        ],
        ensures: Vec::new(),
        body: Expr::RecordInit {
            ty_name: Some("Balance".to_string()),
            fields: vec![(
                "amount".to_string(),
                Expr::Call {
                    callee: Box::new(Expr::Ident("compute".to_string())),
                    args: vec![Expr::Ident("x".to_string())],
                },
            )],
        },
        is_ghost: false,
    };

    let module = Module {
        types: vec![balance_type],
        effects: Vec::new(),
        functions: vec![compute, make_balance],
    };

    let report = verify_dependent_closure(&module, &["compute"]);
    assert!(
        report
            .verified_functions
            .contains(&"make_balance".to_string()),
        "return-type invariant-only function must be cascade-verified: {:?}",
        report.verified_functions
    );
    let failure = report
        .failures
        .iter()
        .find(|f| f.function_name == "make_balance")
        .expect("make_balance should fail its return-type Record invariant");
    assert!(
        failure.failed_obligations.iter().any(|o| {
            o.kind == ObligationKind::TypeInvariant("Balance".to_string())
                && matches!(
                    o.outcome,
                    ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
                )
        }),
        "expected failed TypeInvariant(Balance) obligation, got: {:?}",
        failure.failed_obligations
    );
}

#[test]
fn test_cascade_verification_skips_uncontracted_ghost_helper() {
    // Uncontracted ghost helper `g_helper(x: Int) -> Int { x + 1 }`
    let mut g_helper = dummy_int_func(
        "g_helper",
        Expr::BinaryOp {
            op: BinaryOperator::Add,
            left: Box::new(Expr::Ident("x".to_string())),
            right: Box::new(Expr::Literal(Literal::Int(1))),
        },
    );
    g_helper.is_ghost = true;

    // Ghost helper with requires only (still uncontracted standalone helper)
    let mut g_req_only = dummy_int_func("g_req_only", Expr::Ident("x".to_string()));
    g_req_only.is_ghost = true;
    g_req_only.requires = vec![Expr::BinaryOp {
        op: BinaryOperator::GreaterThanOrEqual,
        left: Box::new(Expr::Ident("x".to_string())),
        right: Box::new(Expr::Literal(Literal::Int(0))),
    }];

    let module = Module {
        types: Vec::new(),
        effects: Vec::new(),
        functions: vec![g_helper, g_req_only],
    };

    let report = verify_dependent_closure(&module, &["g_helper", "g_req_only"]);
    assert!(
        report.verified_functions.is_empty(),
        "uncontracted ghost helpers should be skipped: {:?}",
        report.verified_functions
    );
    assert!(report.failures.is_empty());
    assert!(report.results.is_empty());
    assert!(report.is_all_proved());

    // Also verify serde omits empty failed_obligations.
    let empty_failure = CascadeFailure {
        function_name: "f".to_string(),
        trigger_symbol: "g".to_string(),
        reason: "r".to_string(),
        failed_obligations: Vec::new(),
    };
    let json = serde_json::to_string(&empty_failure).expect("serialize");
    assert!(!json.contains("failed_obligations"));
    let back: CascadeFailure = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, empty_failure);
}
