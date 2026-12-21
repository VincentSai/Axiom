use axiom_wit::generate_wit_from_source;

#[test]
fn generates_records_enums_and_variants() {
    let source = r#"
        type UserProfile = {
            user_id: Int,
            display_name: String,
            active: Bool,
        }

        type TrafficLight = | Red | Yellow | Green

        type LookupResult =
            | Found(profile: UserProfile)
            | Missing
            | Invalid(code: Int, message: String)

        fn lookup_user(user_id: Int) -> LookupResult { ?implementation }
    "#;

    let wit = generate_wit_from_source(source, "example:profiles").unwrap();

    assert!(wit.starts_with("package example:profiles;\n"));
    assert!(wit.contains("record user-profile {"));
    assert!(wit.contains("user-id: s64,"));
    assert!(wit.contains("display-name: string,"));
    assert!(wit.contains("active: bool,"));
    assert!(wit.contains("enum traffic-light {"));
    assert!(wit.contains("variant lookup-result {"));
    assert!(wit.contains("found(user-profile),"));
    assert!(wit.contains("invalid(tuple<s64, string>),"));
    assert!(wit.contains("export lookup-user: func(user-id: s64) -> lookup-result;"));
}

#[test]
fn generates_transfer_effect_interfaces_and_export() {
    let source = include_str!("../../../examples/transfer.ax");

    let wit = generate_wit_from_source(source, "axiom:transfer").unwrap();

    assert!(wit.contains("record account {"));
    assert!(wit.contains("record transfer-receipt {"));
    assert!(wit.contains("variant transfer-error {"));
    assert!(wit.contains("interface database {"));
    assert!(wit.contains("find-account: func(id: s64) -> option<account>;"));
    assert!(wit.contains("update-account: func(account: account) -> result<(), string>;"));
    assert!(wit.contains("interface clock {"));
    assert!(wit.contains("now-timestamp: func() -> s64;"));
    assert!(wit.contains("interface audit-log {"));
    assert!(wit.contains("info: func(msg: string) -> ();"));
    assert!(wit.contains("import database;"));
    assert!(wit.contains("import clock;"));
    assert!(wit.contains("import audit-log;"));
    assert!(wit.contains(
        "export execute-transfer: func(from-id: s64, to-id: s64, amount: s64) -> result<transfer-receipt, transfer-error>;"
    ));
}

#[test]
fn generates_game_loop_types_effects_and_exports() {
    let source = include_str!("../../../examples/game_loop.ax");

    let wit = generate_wit_from_source(source, "game-loop").unwrap();

    assert!(wit.starts_with("package axiom:game-loop;\n"));
    assert!(wit.contains("record vector2 {"));
    assert!(wit.contains("record entity {"));
    assert!(wit.contains("record world-state {"));
    assert!(wit.contains("enemies: list<entity>,"));
    assert!(wit.contains("interface render {"));
    assert!(wit.contains("draw-sprite: func(id: s64, pos: vector2) -> ();"));
    assert!(wit.contains("interface input {"));
    assert!(wit.contains("get-movement-axis: func() -> vector2;"));
    assert!(wit.contains("export update-physics: func(entity: entity, dt: f64) -> entity;"));
    assert!(wit.contains("export tick-frame: func(world: world-state, dt: f64) -> world-state;"));
}

#[test]
fn test_generates_nested_decimal_types() {
    let source = r#"
        type Portfolio = {
            balances: List<Decimal>,
            threshold: Option<Decimal>,
        }

        fn evaluate_portfolio(p: Portfolio) -> Result<Decimal, String> { ?hole }
    "#;

    let wit = generate_wit_from_source(source, "axiom:portfolio").unwrap();

    assert!(wit.contains("record portfolio {"));
    assert!(
        wit.contains("balances: list<s64>,"),
        "List<Decimal> in WIT must be list<s64>, but got:\n{}",
        wit
    );
    assert!(
        wit.contains("threshold: option<s64>,"),
        "Option<Decimal> in WIT must be option<s64>, but got:\n{}",
        wit
    );
    assert!(
        wit.contains("export evaluate-portfolio: func(p: portfolio) -> result<s64, string>;"),
        "Result<Decimal, String> in WIT must have s64, but got:\n{}",
        wit
    );
}

#[test]
fn wit_erases_ghost_functions_and_handles_ghost_only_modules() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0,
        }

        ghost fn total_balance(a: Account, b: Account) -> Decimal {
            a.balance + b.balance
        }

        fn get_id(a: Account) -> Int {
            a.id
        }
    "#;

    let wit = generate_wit_from_source(source, "axiom:accounts").expect("WIT should generate");
    assert!(wit.contains("record account {"));
    assert!(wit.contains("export get-id: func(a: account) -> s64;"));
    assert!(
        !wit.contains("total-balance") && !wit.contains("total_balance"),
        "ghost fn must be erased from WIT:\n{wit}"
    );

    let ghost_only = r#"
        type Account = { id: Int } invariant { id > 0 }
        ghost fn valid_id(a: Account) -> Bool { a.id > 0 }
    "#;
    let wit_ghost_only =
        generate_wit_from_source(ghost_only, "axiom:ghost-only").expect("WIT should generate");
    assert!(!wit_ghost_only.contains("valid-id"));
    assert!(!wit_ghost_only.contains("use types."));
}
