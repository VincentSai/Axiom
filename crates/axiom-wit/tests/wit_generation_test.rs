use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use axiom_parser::parse_module;
use axiom_wit::{generate_wit_from_source, generate_wit_guest_rust_glue};

fn assert_valid_wit_if_wasm_tools_available(wit: &str) {
    let Ok(check) = Command::new("wasm-tools").arg("--version").output() else {
        return;
    };
    if !check.status.success() {
        return;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "axiom-wit-check-{}-{nonce}.wit",
        std::process::id()
    ));
    fs::write(&path, wit).expect("temp wit file should be written");
    let output = Command::new("wasm-tools")
        .arg("component")
        .arg("wit")
        .arg(&path)
        .output()
        .expect("wasm-tools should run");
    let _ = fs::remove_file(&path);
    assert!(
        output.status.success(),
        "wasm-tools rejected generated WIT:\n{}\nWIT:\n{wit}",
        String::from_utf8_lossy(&output.stderr)
    );
}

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
    assert!(wit.contains("type decimal = s64;"));
    assert!(wit.contains(
        "export execute-transfer: func(from-id: s64, to-id: s64, amount: decimal) -> result<transfer-receipt, transfer-error>;"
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

    assert!(
        wit.contains("type decimal = s64;"),
        "WIT using Decimal must emit `type decimal = s64;`, got:\n{wit}"
    );
    assert!(
        wit.contains("use types.{decimal, portfolio};"),
        "WIT world must import `decimal` from types, got:\n{wit}"
    );
    assert!(wit.contains("record portfolio {"));
    assert!(
        wit.contains("balances: list<decimal>,"),
        "List<Decimal> in WIT must be list<decimal>, but got:\n{}",
        wit
    );
    assert!(
        wit.contains("threshold: option<decimal>,"),
        "Option<Decimal> in WIT must be option<decimal>, but got:\n{}",
        wit
    );
    assert!(
        wit.contains("export evaluate-portfolio: func(p: portfolio) -> result<decimal, string>;"),
        "Result<Decimal, String> in WIT must use decimal, but got:\n{}",
        wit
    );
    assert_valid_wit_if_wasm_tools_available(&wit);
}

#[test]
fn test_decimal_without_custom_types_creates_types_interface() {
    let source = r#"
        fn add_money(a: Decimal, b: Decimal) -> Decimal { a + b }
        fn count_items(n: Int) -> Int { n }
    "#;

    let wit = generate_wit_from_source(source, "axiom:money").unwrap();
    assert!(wit.contains("interface types {\n    type decimal = s64;\n}"));
    assert!(wit.contains("export types;"));
    assert!(wit.contains("use types.{decimal};"));
    assert!(wit.contains("export add-money: func(a: decimal, b: decimal) -> decimal;"));
    assert!(wit.contains("export count-items: func(n: s64) -> s64;"));
    assert_valid_wit_if_wasm_tools_available(&wit);
}

#[test]
fn test_generates_wit_guest_rust_glue() {
    let source = r#"
        effect Clock {
            fn now(): Int
        }

        type Invoice = {
            id: Int,
            total: Decimal,
        }

        type Status =
            | Paid(amount: Decimal)
            | Pending

        ghost fn is_valid_invoice(inv: Invoice) -> Bool {
            inv.total >= 0.0d
        }

        fn settle_invoice(inv: Invoice) -> Status {
            Status.Paid(inv.total)
        }

        fn stamp_now() -> Int with [Clock] {
            Clock.now()
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let glue =
        generate_wit_guest_rust_glue(&module, "acme:billing").expect("guest glue should generate");

    assert!(glue.contains("wit_bindgen::generate!({"));
    assert!(glue.contains("world: \"billing\","));
    assert!(
        !glue.contains("use exports::acme::billing::types::"),
        "must not emit colliding root-level type imports:\n{glue}"
    );
    assert!(glue.contains("struct AxiomGuest;"));
    assert!(glue.contains("impl Guest for AxiomGuest {"));
    assert!(glue.contains(
        "fn settle_invoice(inv: acme::billing::types::Invoice) -> acme::billing::types::Status {"
    ));
    assert!(glue.contains("status_from_core(axiom_core::settle_invoice(invoice_to_core(inv)))"));
    assert!(glue.contains("fn stamp_now() -> i64 {"));
    assert!(
        glue.contains("todo!(\"wire effectful host handler for `stamp_now` (effects: Clock)\")")
    );
    assert!(!glue.contains("is_valid_invoice"));
    assert!(glue.contains("export!(AxiomGuest);"));
}

#[test]
fn guest_rust_glue_compiles_with_rustc_and_transpiler() {
    let source = r#"
        effect Logger {
            fn record(msg: String): ()
        }

        type HTTPServer = {
            port: Int,
            rate_limit: Decimal,
        }

        type ServerConfig = {
            primary: HTTPServer,
            enabled: Bool,
        }

        type HealthState = | OK | HTTPTimeout | Down

        type ProbeOutcome =
            | Healthy(server: HTTPServer, state: HealthState)
            | Failed(code: Int, retry_after: Decimal)
            | Skipped

        ghost fn is_valid_port(s: HTTPServer) -> Bool {
            s.port > 0
        }

        fn check_server(cfg: ServerConfig, state: HealthState) -> ProbeOutcome {
            if cfg.enabled {
                ProbeOutcome.Healthy(cfg.primary, state)
            } else {
                ProbeOutcome.Skipped
            }
        }

        fn log_status(server: HTTPServer, code: Int) -> Bool with [Logger] {
            Logger.record("status");
            code == 200
        }

        fn notify(state: HealthState) -> () with [Logger] {
            Logger.record("notify")
        }
    "#;

    let module = parse_module(source).expect("source should parse");
    let glue = generate_wit_guest_rust_glue(&module, "acme:http-service")
        .expect("guest glue should generate");

    assert!(!glue.contains("use exports::acme::http_service::types::"));
    assert!(glue.contains(
        "fn http_server_to_core(value: acme::http_service::types::HttpServer) -> axiom_core::HTTPServer"
    ));
    assert!(glue.contains(
        "fn http_server_from_core(value: axiom_core::HTTPServer) -> acme::http_service::types::HttpServer"
    ));
    assert!(
        glue.contains("acme::http_service::types::HealthState::Ok => axiom_core::HealthState::OK,")
    );
    assert!(glue.contains(
        "acme::http_service::types::HealthState::HttpTimeout => axiom_core::HealthState::HTTPTimeout,"
    ));
    assert!(glue.contains(
        "fn log_status(server: acme::http_service::types::HttpServer, code: i64) -> bool {"
    ));
    assert!(
        glue.contains("todo!(\"wire effectful host handler for `log_status` (effects: Logger)\")")
    );
    assert!(glue.contains("fn notify(state: acme::http_service::types::HealthState) {"));
    assert!(glue.contains("todo!(\"wire effectful host handler for `notify` (effects: Logger)\")"));
    assert!(!glue.contains("is_valid_port"));

    let mut pure_module = module.clone();
    pure_module
        .functions
        .retain(|f| f.is_ghost || f.effects.is_empty());
    pure_module.effects.clear();
    let core_rust = axiom_transpiler::transpile_to_rust(&pure_module)
        .expect("axiom_transpiler should emit axiom_core");

    let crate_src = format!(
        r#"
#![allow(dead_code, unused_variables, non_snake_case, unused_mut)]

mod axiom_core {{
{core_rust}
}}

mod wit_bindgen {{
    macro_rules! generate {{
        ({{ world: $world:expr, path: $path:expr, }}) => {{
            pub mod acme {{
                pub mod http_service {{
                    pub mod types {{
                        pub type Decimal = i64;

                        #[derive(Debug, Clone, Copy, PartialEq)]
                        pub struct HttpServer {{
                            pub port: i64,
                            pub rate_limit: Decimal,
                        }}

                        #[derive(Debug, Clone, Copy, PartialEq)]
                        pub struct ServerConfig {{
                            pub primary: HttpServer,
                            pub enabled: bool,
                        }}

                        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
                        pub enum HealthState {{
                            Ok,
                            HttpTimeout,
                            Down,
                        }}

                        #[derive(Debug, Clone, Copy, PartialEq)]
                        pub enum ProbeOutcome {{
                            Healthy((HttpServer, HealthState)),
                            Failed((i64, Decimal)),
                            Skipped,
                        }}
                    }}
                }}
            }}

            // Mirror wit-bindgen v0.41 root-level aliases for types directly used in world exports.
            pub use acme::http_service::types::{{HealthState, HttpServer, ProbeOutcome, ServerConfig}};

            pub trait Guest {{
                fn check_server(
                    cfg: acme::http_service::types::ServerConfig,
                    state: acme::http_service::types::HealthState,
                ) -> acme::http_service::types::ProbeOutcome;
                fn log_status(
                    server: acme::http_service::types::HttpServer,
                    code: i64,
                ) -> bool;
                fn notify(state: acme::http_service::types::HealthState);
            }}

            macro_rules! export {{
                ($t:ty) => {{
                    const _: () = {{
                        fn _assert_guest<T: Guest>() {{}}
                        fn _check() {{
                            _assert_guest::<$t>();
                        }}
                    }};
                }};
            }}
        }};
    }}
    pub(crate) use generate;
}}

{glue}
"#
    );

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock valid")
        .as_nanos();
    let temp_dir =
        std::env::temp_dir().join(format!("axiom-wit-guest-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&temp_dir).expect("temp dir should be created");
    let src_path = temp_dir.join("guest.rs");
    let out_path = temp_dir.join("libguest.rlib");
    fs::write(&src_path, &crate_src).expect("guest source should be written");

    let compile = Command::new("rustc")
        .arg("--edition=2021")
        .arg("--crate-type=lib")
        .arg(&src_path)
        .arg("-o")
        .arg(&out_path)
        .output()
        .expect("rustc should run");
    let _ = fs::remove_dir_all(&temp_dir);

    assert!(
        compile.status.success(),
        "generated WIT guest Rust glue failed to compile:\n{}\nSource:\n{crate_src}",
        String::from_utf8_lossy(&compile.stderr)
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
