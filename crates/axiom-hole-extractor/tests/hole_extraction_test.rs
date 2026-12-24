use axiom_hole_extractor::{
    extract_holes_from_source, Contracts, GhostHelperContext, HoleParameter, HoleTask,
    TypeInvariantContext,
};

#[test]
fn extracts_single_hole_as_structured_task_and_json() {
    let tasks = extract_holes_from_source(
        "fn calculate_tax(income: Decimal) -> Decimal { ?tax_calculator_logic }",
    )
    .expect("the source should parse");

    let expected = HoleTask {
        schema: "https://axiom-lang.org/schemas/hole-task.json".into(),
        hole_id: "tax_calculator_logic".into(),
        target_function: "calculate_tax".into(),
        parameters: vec![HoleParameter {
            name: "income".into(),
            r#type: "Decimal".into(),
        }],
        return_type: "Decimal".into(),
        allowed_effects: vec![],
        contracts: Contracts {
            requires: vec![],
            ensures: vec![],
        },
        type_invariants: vec![],
        ghost_helpers: vec![],
    };

    assert_eq!(tasks, vec![expected.clone()]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&expected.to_json())
            .expect("compact JSON should be valid"),
        serde_json::json!({
            "$schema": "https://axiom-lang.org/schemas/hole-task.json",
            "hole_id": "tax_calculator_logic",
            "target_function": "calculate_tax",
            "parameters": [{ "name": "income", "type": "Decimal" }],
            "return_type": "Decimal",
            "allowed_effects": [],
            "contracts": { "requires": [], "ensures": [] }
        })
    );
    assert!(expected.to_json_pretty().contains("\n  \"$schema\""));
}

#[test]
fn extracts_multiple_holes_nested_in_a_function_body() {
    let tasks = extract_holes_from_source(
        r#"
            fn process(input: String) -> String {
                let normalized = ?normalize_input;
                persist(normalized, ?persistence_logic)
            }
        "#,
    )
    .expect("the source should parse");

    assert_eq!(
        tasks
            .iter()
            .map(|task| (task.hole_id.as_str(), task.target_function.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("normalize_input", "process"),
            ("persistence_logic", "process"),
        ]
    );
}

#[test]
fn extracts_parameters_contracts_and_allowed_effects() {
    let tasks = extract_holes_from_source(
        r#"
            fn calculate_tax(income: Decimal, rate: Decimal) -> Decimal
                with [TaxTable, AuditLog]
                requires {
                    income >= 0.0,
                    rate >= 0.0 && rate <= 1.0,
                }
                ensures {
                    result >= 0.0,
                }
            {
                ?tax_calculator_logic
            }
        "#,
    )
    .expect("the annotated function should parse");

    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        task.parameters,
        vec![
            HoleParameter {
                name: "income".into(),
                r#type: "Decimal".into(),
            },
            HoleParameter {
                name: "rate".into(),
                r#type: "Decimal".into(),
            },
        ]
    );
    assert_eq!(task.return_type, "Decimal");
    assert_eq!(task.allowed_effects, vec!["TaxTable", "AuditLog"]);
    assert_eq!(
        task.contracts,
        Contracts {
            requires: vec!["income >= 0.0".into(), "rate >= 0.0 && rate <= 1.0".into(),],
            ensures: vec!["result >= 0.0".into()],
        }
    );
    let json: serde_json::Value = serde_json::from_str(&task.to_json()).expect("valid json");
    assert!(json.get("type_invariants").is_none());
    assert!(json.get("ghost_helpers").is_none());
}

#[test]
fn extracts_record_invariants_including_generic_containers_and_deduplicates() {
    let tasks = extract_holes_from_source(
        r#"
            type Account = {
                id: Int,
                balance: Decimal,
            } invariant {
                balance >= 0.0,
            }

            type Limit = {
                max_amount: Decimal,
            } invariant {
                self.max_amount > 0.0,
            }

            type Unconstrained = {
                tag: String,
            }

            fn transfer(from: Account, to: Account, note: Unconstrained) -> Result<Account, Limit> {
                ?transfer_impl
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        task.type_invariants,
        vec![
            TypeInvariantContext {
                type_name: "Account".into(),
                invariants: vec!["balance >= 0.0".into()],
            },
            TypeInvariantContext {
                type_name: "Limit".into(),
                invariants: vec!["self.max_amount > 0.0".into()],
            },
        ]
    );
    assert!(task.ghost_helpers.is_empty());

    let json: serde_json::Value = serde_json::from_str(&task.to_json()).expect("valid json");
    assert!(json.get("type_invariants").is_some());
    assert!(json.get("ghost_helpers").is_none());
}

#[test]
fn extracts_transitive_ghost_helpers_from_contracts_and_invariants() {
    let tasks = extract_holes_from_source(
        r#"
            ghost fn leaf_ok(x: Int) -> Bool {
                x >= 0
            }

            ghost fn inv_ok(v: Int) -> Bool {
                leaf_ok(v)
            }

            ghost fn unused_ghost(z: Int) -> Bool {
                z == 0
            }

            ghost fn req_base(a: Int) -> Int {
                a + 1
            }

            ghost fn ens_helper(a: Int, b: Int) -> Int {
                req_base(a) + b
            }

            type Wallet = {
                funds: Int,
            } invariant {
                inv_ok(funds),
            }

            fn adjust(w: Wallet, delta: Int) -> Wallet
                requires { req_base(delta) > 0 }
                ensures { result.funds == ens_helper(w.funds, delta) - 1 }
            {
                ?adjust_impl
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        task.type_invariants,
        vec![TypeInvariantContext {
            type_name: "Wallet".into(),
            invariants: vec!["inv_ok(funds)".into()],
        }]
    );
    assert_eq!(
        task.ghost_helpers,
        vec![
            GhostHelperContext {
                name: "req_base".into(),
                signature: "ghost fn req_base(a: Int) -> Int".into(),
                body: "a + 1".into(),
            },
            GhostHelperContext {
                name: "ens_helper".into(),
                signature: "ghost fn ens_helper(a: Int, b: Int) -> Int".into(),
                body: "req_base(a) + b".into(),
            },
            GhostHelperContext {
                name: "inv_ok".into(),
                signature: "ghost fn inv_ok(v: Int) -> Bool".into(),
                body: "leaf_ok(v)".into(),
            },
            GhostHelperContext {
                name: "leaf_ok".into(),
                signature: "ghost fn leaf_ok(x: Int) -> Bool".into(),
                body: "x >= 0".into(),
            },
        ]
    );

    let json: serde_json::Value = serde_json::from_str(&task.to_json()).expect("valid json");
    assert_eq!(
        json["ghost_helpers"].as_array().map(Vec::len),
        Some(4),
        "unused_ghost must not be included and req_base must be deduplicated"
    );
}
