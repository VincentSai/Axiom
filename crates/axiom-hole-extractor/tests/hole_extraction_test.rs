use axiom_hole_extractor::{
    extract_function_doc_comments, extract_holes, extract_holes_from_source,
    extract_holes_with_sources, Contracts, EffectSignatureContext, GhostHelperContext,
    HelperFunctionContext, HoleParameter, HoleTask, TypeDefinitionContext, TypeInvariantContext,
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
        type_definitions: vec![],
        effect_signatures: vec![],
        available_helpers: vec![],
        local_bindings: vec![],
        doc_comment: None,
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

#[test]
fn extracts_transitive_record_and_enum_type_definitions() {
    let tasks = extract_holes_from_source(
        r#"
            type Currency = | Usd | Eur

            type Money = {
                amount: Decimal,
                currency: Currency,
            }

            type Fee = | Flat(amount: Decimal) | Free

            type Order = {
                total: Money,
                fee: Fee,
            } invariant {
                total.amount >= 0.0d,
            }

            type Unrelated = {
                note: String,
            }

            fn settle(order: Order) -> Order {
                ?settle_impl
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        task.type_definitions,
        vec![
            TypeDefinitionContext {
                name: "Order".into(),
                kind: "record".into(),
                definition: "type Order = { total: Money, fee: Fee }".into(),
            },
            TypeDefinitionContext {
                name: "Money".into(),
                kind: "record".into(),
                definition: "type Money = { amount: Decimal, currency: Currency }".into(),
            },
            TypeDefinitionContext {
                name: "Fee".into(),
                kind: "enum".into(),
                definition: "type Fee = | Flat(amount: Decimal) | Free".into(),
            },
            TypeDefinitionContext {
                name: "Currency".into(),
                kind: "enum".into(),
                definition: "type Currency = | Usd | Eur".into(),
            },
        ]
    );
    assert!(
        !task
            .type_definitions
            .iter()
            .any(|td| td.name == "Unrelated"),
        "unrelated types must not be included"
    );
}

#[test]
fn extracts_effect_signatures_and_pure_helpers_only() {
    let tasks = extract_holes_from_source(
        r#"
            effect Ledger {
                fn record_entry(account_id: Int, amount: Decimal): Bool
                fn latest_seq(): Int
            }

            effect UnusedEffect {
                fn ping(): ()
            }

            ghost fn spec_only(x: Int) -> Bool {
                x >= 0
            }

            fn clamp_non_neg(x: Int) -> Int
                requires { x > -1000 }
                ensures { result >= 0 }
            {
                match x < 0 { true => 0, false => x }
            }

            fn effectful_helper(x: Int) -> Int with [Ledger] {
                x
            }

            fn apply(id: Int, amount: Decimal) -> Int with [Ledger, Ledger] {
                ?apply_impl
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        task.effect_signatures,
        vec![EffectSignatureContext {
            effect_name: "Ledger".into(),
            operations: vec![
                "fn record_entry(account_id: Int, amount: Decimal): Bool".into(),
                "fn latest_seq(): Int".into(),
            ],
        }]
    );
    assert_eq!(
        task.available_helpers,
        vec![HelperFunctionContext {
            name: "clamp_non_neg".into(),
            signature: "fn clamp_non_neg(x: Int) -> Int".into(),
            requires: vec!["x > -1000".into()],
            ensures: vec!["result >= 0".into()],
        }]
    );
    let json: serde_json::Value = serde_json::from_str(&task.to_json()).expect("valid json");
    assert!(json.get("effect_signatures").is_some());
    assert!(json.get("available_helpers").is_some());
}

#[test]
fn extracts_local_let_and_match_arm_bindings_with_scoping() {
    let tasks = extract_holes_from_source(
        r#"
            type Fee = | Flat(amount: Decimal) | Free

            fn compute_fee(base: Decimal, fee: Fee) -> Decimal {
                let doubled = base + base;
                match fee {
                    Fee.Flat(amt) => {
                        let total = doubled + amt;
                        ?flat_branch
                    },
                    Fee.Free => ?free_branch,
                }
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].hole_id, "flat_branch");
    assert_eq!(
        tasks[0].local_bindings,
        vec![
            HoleParameter {
                name: "doubled".into(),
                r#type: "Decimal".into(),
            },
            HoleParameter {
                name: "amt".into(),
                r#type: "Decimal".into(),
            },
            HoleParameter {
                name: "total".into(),
                r#type: "Decimal".into(),
            },
        ]
    );

    assert_eq!(tasks[1].hole_id, "free_branch");
    assert_eq!(
        tasks[1].local_bindings,
        vec![HoleParameter {
            name: "doubled".into(),
            r#type: "Decimal".into(),
        }]
    );
}

#[test]
fn extracts_type_definition_referenced_only_via_local_binding_or_contract() {
    let tasks = extract_holes_from_source(
        r#"
            type Tag = { label: String }
            type Status = | Active | Closed

            fn check(x: Int) -> Bool
                ensures { result == true || Status.Active == Status.Closed }
            {
                let tag = Tag { label: "ok" };
                ?check_impl
            }
        "#,
    )
    .expect("source should parse");

    assert_eq!(tasks.len(), 1);
    let names: Vec<&str> = tasks[0]
        .type_definitions
        .iter()
        .map(|td| td.name.as_str())
        .collect();
    assert!(names.contains(&"Status"), "got {names:?}");
    assert!(names.contains(&"Tag"), "got {names:?}");
}

#[test]
fn extracts_direct_fn_doc_comment_and_truncates_cleanly() {
    let source = r#"
        // ========================================
        // File header that should NOT be used here
        // ========================================

        // Computes clamped positive fee.
        // ----------------------------
        // Guarantees non-negative output.
        fn compute_fee(amount: Int) -> Int {
            ?fee_impl
        }

        /*
         * Block comment for second helper.
         * ================================
         * Second line of block comment.
         */
        fn second_fn(x: Int) -> Int {
            ?second_impl
        }
    "#;

    let tasks = extract_holes_from_source(source).expect("source should parse");
    assert_eq!(tasks.len(), 2);
    assert_eq!(
        tasks[0].doc_comment.as_deref(),
        Some("Computes clamped positive fee.\nGuarantees non-negative output.")
    );
    assert_eq!(
        tasks[1].doc_comment.as_deref(),
        Some("Block comment for second helper.\nSecond line of block comment.")
    );

    let json: serde_json::Value = serde_json::from_str(&tasks[0].to_json()).expect("valid json");
    assert_eq!(
        json.get("doc_comment").and_then(|v| v.as_str()),
        Some("Computes clamped positive fee.\nGuarantees non-negative output.")
    );

    // pub fn + effect op ignored + truncation at 1,200 chars
    let long_line = "a".repeat(1500);
    let raw = format!(
        "effect Store {{\n    // effect op doc\n    fn save(x: Int): ()\n}}\n\n// {long_line}\npub fn save(x: Int) -> Int {{ ?h }}\n"
    );
    let docs = extract_function_doc_comments(&raw);
    let saved = docs.get("save").expect("pub fn save doc should exist");
    assert!(saved.ends_with("..."), "expected trailing ellipsis");
    assert!(
        saved.chars().count() <= 1200,
        "expected <= 1200 chars, got {}",
        saved.chars().count()
    );
    assert!(!saved.contains("effect op doc"));
}

#[test]
fn falls_back_to_file_top_doc_comment_when_fn_has_no_direct_comment() {
    let source = r#"
        // ====================================
        // Module: Escrow Settlement Rules
        // All transfers must balance to zero.
        // ------------------------------------

        type Ledger = { total: Int }

        // Direct doc for helper_a
        fn helper_a(x: Int) -> Int {
            ?hole_a
        }

        fn helper_b(l: Ledger) -> Int {
            ?hole_b
        }
    "#;

    let tasks = extract_holes_from_source(source).expect("source should parse");
    assert_eq!(tasks.len(), 2);
    assert_eq!(
        tasks[0].doc_comment.as_deref(),
        Some("Direct doc for helper_a")
    );
    assert_eq!(
        tasks[1].doc_comment.as_deref(),
        Some("Module: Escrow Settlement Rules\nAll transfers must balance to zero.")
    );
}

#[test]
fn extracts_multi_file_prefixed_doc_comments_with_sources() {
    let imported_src = r#"
        // Imported module fallback header

        // Imported core tax formula
        fn tax(x: Int) -> Int {
            ?core_tax_hole
        }

        fn shared_name(x: Int) -> Int {
            ?imported_shared_hole
        }
    "#;
    let entry_src = r#"
        // Entry file specific doc for shared_name
        fn shared_name(x: Int) -> Int {
            ?entry_shared_hole
        }
    "#;

    let module = axiom_parser::parse_module(
        r#"
            fn core_v2__tax(x: Int) -> Int { ?core_tax_hole }
            fn core_v2__shared_name(x: Int) -> Int { ?imported_shared_hole }
            fn shared_name(x: Int) -> Int { ?entry_shared_hole }
        "#,
    )
    .expect("canonical module should parse");

    let tasks = extract_holes_with_sources(
        &module,
        &[(imported_src, Some("core_v2")), (entry_src, None)],
    );
    assert_eq!(tasks.len(), 3);
    assert_eq!(
        tasks[0].doc_comment.as_deref(),
        Some("Imported core tax formula")
    );
    assert_eq!(
        tasks[1].doc_comment.as_deref(),
        Some("Imported module fallback header")
    );
    assert_eq!(
        tasks[2].doc_comment.as_deref(),
        Some("Entry file specific doc for shared_name")
    );

    // extract_holes without sources leaves doc_comment as None
    let plain = extract_holes(&module);
    assert!(plain.iter().all(|t| t.doc_comment.is_none()));
}

#[test]
fn prunes_unreferenced_distractor_helpers_in_large_contracted_module() {
    let mut source = String::from(
        r#"
        type Unrelated = { flag: Bool }
        "#,
    );
    for i in 0..12 {
        source.push_str(&format!("fn distractor_{i}(x: Int) -> Int {{ x + {i} }}\n"));
    }
    source.push_str(
        r#"
        fn distractor_unrelated(u: Unrelated) -> Int { 0 }

        fn target(n: Int) -> Int
            requires { n >= 0 }
            ensures { result >= n }
        {
            ?target_impl
        }
        "#,
    );

    let tasks = extract_holes_from_source(&source).expect("source should parse");
    assert_eq!(tasks.len(), 1);
    assert!(
        tasks[0].available_helpers.is_empty(),
        "expected all distractors to be pruned, got {:?}",
        tasks[0].available_helpers
    );
    let json: serde_json::Value = serde_json::from_str(&tasks[0].to_json()).expect("valid json");
    assert!(json.get("available_helpers").is_none());

    // Even when <= 4 pure candidates, prefixed (`__`) and type-incompatible unreferenced helpers are excluded
    let small_source = r#"
        type Order = { total: Int }
        type Coupon = { code: String }

        fn core__internal(x: Int) -> Int { x }
        fn uses_coupon(c: Option<Coupon>) -> Int { 1 }
        fn compatible_order(o: List<Order>) -> Int { 2 }

        fn process(o: Order) -> Int {
            ?process_impl
        }
    "#;
    let small_tasks = extract_holes_from_source(small_source).expect("small source should parse");
    let small_names: Vec<&str> = small_tasks[0]
        .available_helpers
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    assert_eq!(small_names, vec!["compatible_order"]);
}

#[test]
fn retains_transitive_contract_dag_helpers_and_their_signature_types() {
    let mut source = String::from(
        r#"
        type HelperCfg = { bias: Int }
        type LeafTag = { code: Int }
        type UnusedType = { note: String }

        fn leaf_adjust(x: Int, tag: LeafTag) -> Int {
            x + tag.code
        }

        fn mid_step(x: Int, cfg: HelperCfg) -> Int {
            leaf_adjust(x + cfg.bias, LeafTag { code: 1 })
        }

        ghost fn spec_bridge(x: Int) -> Int {
            mid_step(x, HelperCfg { bias: 2 })
        }
        "#,
    );
    for i in 0..8 {
        source.push_str(&format!("fn distractor_{i}(x: Int) -> Int {{ x * {i} }}\n"));
    }
    source.push_str(
        r#"
        fn solve(n: Int) -> Int
            requires { n >= 0 }
            ensures { result == spec_bridge(n) }
        {
            ?solve_impl
        }
        "#,
    );

    let tasks = extract_holes_from_source(&source).expect("source should parse");
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];

    let helper_names: Vec<&str> = task
        .available_helpers
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    assert_eq!(helper_names, vec!["leaf_adjust", "mid_step"]);

    let type_names: Vec<&str> = task
        .type_definitions
        .iter()
        .map(|td| td.name.as_str())
        .collect();
    assert!(type_names.contains(&"HelperCfg"), "got {type_names:?}");
    assert!(type_names.contains(&"LeafTag"), "got {type_names:?}");
    assert!(!type_names.contains(&"UnusedType"), "got {type_names:?}");
}
