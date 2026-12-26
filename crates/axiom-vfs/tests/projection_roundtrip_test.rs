use axiom_ast::{BinaryOperator, Expr, Pattern};
use axiom_db::{compute_module_hash, AstDatabase};
use axiom_parser::parse_module;
use axiom_vfs::{
    export_database_module, export_module_to_source, sync_source_to_database, VfsError,
};

#[test]
fn examples_round_trip_through_virtual_source() {
    for source in [
        include_str!("../../../examples/transfer.ax"),
        include_str!("../../../examples/game_loop.ax"),
    ] {
        let original = parse_module(source).expect("example should parse");
        let projected = export_module_to_source(&original);
        let reparsed = parse_module(&projected).expect("projected source should parse");

        assert_eq!(reparsed, original);
        assert_eq!(
            compute_module_hash(&reparsed),
            compute_module_hash(&original)
        );
    }
}

#[test]
fn structured_language_features_round_trip_without_hash_drift() {
    let source = r#"
        type Shape = | Circle(radius: Float) | Point
        type Drawing = { shape: Shape, visible: Bool }

        effect Render {
            fn draw(drawing: Drawing): ()
        }

        fn update(drawing: Drawing, shape: Shape) -> Drawing
            with [Render]
            requires { drawing.visible || shape is Point }
            ensures { result.visible && drawing.visible => result.shape is shape }
        {
            let next = { ...drawing, shape: shape };
            match shape {
                Shape.Circle(radius) => { ...next, visible: radius > 0.0 },
                Shape.Point => next,
            }
        }
    "#;
    let original = parse_module(source).expect("feature sample should parse");
    let projected = export_module_to_source(&original);
    let reparsed = parse_module(&projected).expect("projected feature sample should parse");

    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );

    let Expr::Block {
        tail: Some(tail), ..
    } = &reparsed.functions[0].body
    else {
        panic!("expected a block with a match tail");
    };
    let Expr::Match { arms, .. } = tail.as_ref() else {
        panic!("expected pattern matching to survive projection");
    };
    assert!(matches!(
        arms[0].pattern,
        Pattern::Variant {
            enum_name: Some(_),
            ..
        }
    ));
    assert!(matches!(
        reparsed.functions[0].requires[0],
        Expr::BinaryOp {
            op: BinaryOperator::Or,
            ..
        }
    ));
}

#[test]
fn database_sync_export_and_resync_preserve_the_module_hash() {
    let source = include_str!("../../../examples/game_loop.ax");
    let mut database = AstDatabase::in_memory();

    let first = sync_source_to_database(&mut database, source).expect("source should synchronize");
    assert_eq!(first.type_count, 3);
    assert_eq!(first.function_count, 2);
    assert_eq!(first.effect_count, 2);
    assert_eq!(first.type_hashes.len(), first.type_count);
    assert_eq!(first.function_hashes.len(), first.function_count);
    assert_eq!(first.effect_hashes.len(), first.effect_count);

    let projected =
        export_database_module(&database, &first.module_hash).expect("stored module should export");
    let second = sync_source_to_database(&mut database, &projected)
        .expect("projected source should synchronize");

    assert_eq!(second.module_hash, first.module_hash);
    assert_eq!(second, first);
}

#[test]
fn exporting_an_unknown_hash_reports_the_missing_module() {
    let database = AstDatabase::in_memory();
    let source = parse_module("fn sample() -> Int { 1 }").unwrap();
    let unknown = compute_module_hash(&source);

    let error = export_database_module(&database, &unknown).unwrap_err();
    assert!(matches!(error, VfsError::ModuleNotFound(hash) if hash == unknown));
}

#[test]
fn record_invariants_and_ghost_functions_round_trip_without_hash_drift() {
    let source = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            id > 0,
            balance >= 0.0,
        }

        ghost fn total_balance(a: Account, b: Account) -> Decimal {
            a.balance + b.balance
        }

        fn deposit(a: Account, amount: Decimal) -> Account
            requires { amount >= 0.0 }
            ensures { result.balance == total_balance(a, { ...a, balance: amount }) }
        {
            { ...a, balance: a.balance + amount }
        }
    "#;

    let original = parse_module(source).expect("module with invariant and ghost fn should parse");
    let projected = export_module_to_source(&original);
    assert!(projected.contains("invariant {"));
    assert!(projected.contains("ghost fn total_balance("));

    let reparsed = parse_module(&projected).expect("projected source should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}

#[test]
fn simple_if_else_projects_as_if_syntax_and_round_trips() {
    let source = r#"
        fn abs_val(x: Int) -> Int {
            if x < 0 { -x } else { x }
        }
    "#;

    let original = parse_module(source).expect("if/else source should parse");
    let projected = export_module_to_source(&original);
    assert!(
        projected.contains("if x < 0 { -x } else { x }"),
        "expected idiomatic if/else projection, got:\n{projected}"
    );
    assert!(!projected.contains("match "));

    let reparsed = parse_module(&projected).expect("projected if/else should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}

#[test]
fn if_else_if_else_chain_projects_cleanly_and_round_trips() {
    let source = r#"
        fn classify(x: Int) -> Int {
            if x < 0 {
                -1
            } else if x == 0 {
                0
            } else if x < 10 {
                1
            } else {
                2
            }
        }
    "#;

    let original = parse_module(source).expect("if/else if/else source should parse");
    let projected = export_module_to_source(&original);
    assert!(
        projected.contains("if x < 0 { -1 } else if x == 0 { 0 } else if x < 10 { 1 } else { 2 }"),
        "expected idiomatic else-if chain projection, got:\n{projected}"
    );
    assert!(!projected.contains("match "));

    let reparsed = parse_module(&projected).expect("projected else-if chain should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}

#[test]
fn nested_if_else_with_blocks_and_record_updates_round_trips() {
    let source = r#"
        type Account = { balance: Int, frozen: Bool }

        fn adjust(acc: Account, delta: Int) -> Account {
            if acc.frozen {
                if delta > 0 {
                    let next = delta;
                    { ...acc, balance: acc.balance + next }
                } else {
                    { ...acc, balance: acc.balance }
                }
            } else {
                let next_balance = acc.balance + delta;
                { ...acc, balance: next_balance }
            }
        }

        fn choose(a: Bool, b: Bool) -> Int {
            if if a { b } else { false } { 1 } else { 0 }
        }
    "#;

    let original = parse_module(source).expect("nested if/else source should parse");
    let projected = export_module_to_source(&original);
    assert!(
        projected.contains("if acc.frozen { if delta > 0 {"),
        "expected nested if projection, got:\n{projected}"
    );
    assert!(
        projected.contains("if if a { b } else { false } { 1 } else { 0 }"),
        "expected nested condition if projection, got:\n{projected}"
    );
    assert!(!projected.contains("match "));

    let reparsed = parse_module(&projected).expect("projected nested if/else should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}

#[test]
fn reversed_bool_match_arms_project_as_if_else_with_canonical_order() {
    let reversed_source = r#"
        fn sign(flag: Bool) -> Int {
            match flag {
                false => 0,
                true => 1,
            }
        }
    "#;
    let canonical_source = r#"
        fn sign(flag: Bool) -> Int {
            if flag { 1 } else { 0 }
        }
    "#;

    let reversed = parse_module(reversed_source).expect("reversed bool match should parse");
    let canonical = parse_module(canonical_source).expect("canonical if/else should parse");

    let projected = export_module_to_source(&reversed);
    assert!(
        projected.contains("if flag { 1 } else { 0 }"),
        "expected reversed bool match to project as if/else, got:\n{projected}"
    );
    assert!(!projected.contains("match "));

    let reparsed = parse_module(&projected).expect("projected reversed bool match should reparse");
    assert_eq!(reparsed, canonical);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&canonical)
    );
    assert_eq!(export_module_to_source(&reparsed), projected);
}

#[test]
fn wildcard_bool_match_stays_match_syntax() {
    let source = r#"
        fn pick(flag: Bool) -> Int {
            match flag {
                true => 1,
                _ => 0,
            }
        }
    "#;

    let original = parse_module(source).expect("wildcard bool match should parse");
    let projected = export_module_to_source(&original);
    assert!(
        projected.contains("match flag { true => 1, _ => 0 }"),
        "expected wildcard bool match to stay match syntax, got:\n{projected}"
    );

    let reparsed = parse_module(&projected).expect("projected wildcard match should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}

#[test]
fn list_index_and_quantifiers_round_trip() {
    let source = r#"
        fn all_nonneg(xs: List<Int>, target: Int) -> Bool
            requires {
                len(xs) >= 0,
            }
            ensures {
                forall i in 0..len(xs) { xs[i] >= 0 },
                exists j in 0..xs.len() { xs[j] == target },
            }
        {
            let sample = [1, 2];
            let first = sample[0];
            forall i in 0..len(sample) { sample[i] >= first }
        }
    "#;

    let original = parse_module(source).expect("list/quantifier source should parse");
    let projected = export_module_to_source(&original);
    assert!(projected.contains("[1, 2]"), "got:\n{projected}");
    assert!(projected.contains("sample[0]"), "got:\n{projected}");
    assert!(projected.contains("0..len(xs)"), "got:\n{projected}");
    assert!(
        projected.contains("forall i in 0..len(xs) { xs[i] >= 0 }"),
        "got:\n{projected}"
    );
    assert!(
        projected.contains("exists j in 0..xs.len() { xs[j] == target }"),
        "got:\n{projected}"
    );

    let reparsed = parse_module(&projected).expect("projected list/quantifier should reparse");
    assert_eq!(reparsed, original);
    assert_eq!(
        compute_module_hash(&reparsed),
        compute_module_hash(&original)
    );
}
