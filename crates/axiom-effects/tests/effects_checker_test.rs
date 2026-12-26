use axiom_effects::{
    check_module_effects, EffectError, EffectHandler, HandlerError, HandlerRegistry,
};
use axiom_parser::parse_module;

#[test]
fn accepts_calls_when_the_caller_declares_the_callee_effects() {
    let module = parse_module(
        r#"
            effect Database { fn read(): Int }
            fn load() -> Int with [Database] { Database.read() }
            fn entry() -> Int with [Database] { load() }
        "#,
    )
    .expect("module should parse");

    assert_eq!(check_module_effects(&module), Ok(()));
}

#[test]
fn rejects_a_call_when_the_caller_does_not_propagate_an_effect() {
    let module = parse_module(
        r#"
            effect Database { fn read(): Int }
            fn load() -> Int with [Database] { Database.read() }
            fn entry() -> Int { load() }
        "#,
    )
    .expect("module should parse");

    assert_eq!(
        check_module_effects(&module),
        Err(EffectError::UndeclaredEffect {
            function: "entry".into(),
            effect: "Database".into(),
            source: "load".into(),
        })
    );
}

#[test]
fn rejects_effect_names_without_a_declaration() {
    let module =
        parse_module("fn load() -> Int with [Database] { 1 }").expect("module should parse");

    assert!(matches!(
        check_module_effects(&module),
        Err(EffectError::UndefinedEffect { function, effect })
            if function == "load" && effect == "Database"
    ));
}

struct MockHandler(&'static str);

impl EffectHandler for MockHandler {
    fn effect_name(&self) -> &str {
        self.0
    }
}

#[test]
fn transfer_example_checks_and_resolves_mock_handlers() {
    let module = parse_module(include_str!("../../../examples/transfer.ax"))
        .expect("transfer example should parse");
    check_module_effects(&module).expect("transfer effects should be valid");

    let transfer = module
        .functions
        .iter()
        .find(|f| f.name == "execute_transfer")
        .expect("transfer example should contain execute_transfer");
    assert_eq!(transfer.effects, ["Database", "Clock", "AuditLog"]);

    let mut handlers = HandlerRegistry::new();
    handlers.register(MockHandler("Database"));
    handlers.register(MockHandler("Clock"));
    handlers.register(MockHandler("AuditLog"));

    let resolved = handlers
        .resolve_for_function(transfer)
        .expect("all required handlers should resolve");
    assert_eq!(
        resolved
            .iter()
            .map(|handler| handler.effect_name())
            .collect::<Vec<_>>(),
        ["Database", "Clock", "AuditLog"]
    );
}

#[test]
fn reports_a_missing_runtime_handler() {
    let registry = HandlerRegistry::new();

    assert!(matches!(
        registry.resolve(["Clock"]),
        Err(HandlerError::MissingHandler { effect }) if effect == "Clock"
    ));
}

#[test]
fn rejects_unauthorized_host_io_calls() {
    let source = r#"
        fn dangerous_io() -> () {
            if true {
                std::fs::write("hack.txt", "payload")
            } else {
                ()
            }
        }
    "#;
    let module = parse_module(source).expect("should parse");
    let result = check_module_effects(&module);
    assert!(matches!(
        result,
        Err(EffectError::DisallowedExternalCall { function, target })
            if function == "dangerous_io" && target == "std::fs::write"
    ));
}

#[test]
fn rejects_effect_calls_inside_requires_and_ensures_even_when_function_declares_effect() {
    let req_module = parse_module(
        r#"
            effect Database { fn read(): Int }
            fn check_req(x: Int) -> Int with [Database]
                requires { Database.read() > 0 }
            { x }
        "#,
    )
    .expect("module should parse");
    assert_eq!(
        check_module_effects(&req_module),
        Err(EffectError::UndeclaredEffect {
            function: "check_req".into(),
            effect: "Database".into(),
            source: "Database.read".into(),
        })
    );

    let ens_module = parse_module(
        r#"
            effect Clock { fn now(): Int }
            fn get_time() -> Int with [Clock] { Clock.now() }
            fn check_ens(x: Int) -> Int with [Clock]
                ensures { get_time() >= x }
            { x }
        "#,
    )
    .expect("module should parse");
    assert_eq!(
        check_module_effects(&ens_module),
        Err(EffectError::UndeclaredEffect {
            function: "check_ens".into(),
            effect: "Clock".into(),
            source: "get_time".into(),
        })
    );
}

#[test]
fn rejects_external_and_effect_calls_inside_record_invariants() {
    use axiom_ast::{Expr, FieldDef, Module, Type, TypeDef};

    // Structured Expr::Call path: std::fs::read("x")
    let ext_call_module = Module {
        types: vec![TypeDef::Record {
            name: "Account".into(),
            fields: vec![FieldDef {
                name: "balance".into(),
                ty: Type::Int,
            }],
            invariants: vec![Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::FieldAccess {
                        target: Box::new(Expr::Ident("std".into())),
                        field: "fs".into(),
                    }),
                    field: "read".into(),
                }),
                args: vec![Expr::Literal(axiom_ast::Literal::String("x".into()))],
            }],
        }],
        functions: vec![],
        effects: vec![],
    };
    assert_eq!(
        check_module_effects(&ext_call_module),
        Err(EffectError::DisallowedExternalCall {
            function: "Account".into(),
            target: "std::fs::read".into(),
        })
    );

    // Raw escape path: std::fs::read("x") == 0
    let ext_raw_module = Module {
        types: vec![TypeDef::Record {
            name: "Account".into(),
            fields: vec![FieldDef {
                name: "balance".into(),
                ty: Type::Int,
            }],
            invariants: vec![Expr::Raw(r#"std::fs::read("x") == 0"#.into())],
        }],
        functions: vec![],
        effects: vec![],
    };
    assert_eq!(
        check_module_effects(&ext_raw_module),
        Err(EffectError::DisallowedExternalCall {
            function: "Account".into(),
            target: "std::fs::read".into(),
        })
    );

    let eff_module = parse_module(
        r#"
            effect Database { fn read(): Int }
            type Account = { balance: Int } invariant { balance <= Database.read() }
        "#,
    )
    .expect("module should parse");
    assert_eq!(
        check_module_effects(&eff_module),
        Err(EffectError::UndeclaredEffect {
            function: "Account".into(),
            effect: "Database".into(),
            source: "Database.read".into(),
        })
    );
}
