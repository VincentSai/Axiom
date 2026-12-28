mod common;

use axiom_diagnostics::{diagnose_module, DiagnosticStatus};
use axiom_parser::parse_module;
use axiom_smt::{ObligationKind, ObligationOutcome, SmtResult};
use axiom_vfs::export_module_to_source;
use common::{
    assert_debug_and_release_parity, assert_panicked_with, ce_i64, parse_multifile, require_z3,
    run_panic_probes, transpile_module, verify_all_proved, verify_function,
};
use std::collections::HashSet;

#[test]
fn differential_aliased_diamond_collisions_match_z3_vfs_and_rust() {
    require_z3("differential_aliased_diamond_collisions_match_z3_vfs_and_rust");

    let base_src = r#"
        type Token = {
            id: Int,
            amount: Decimal,
        } invariant {
            amount >= 0.0d,
            amount <= 1000000.0d,
        }

        type Tag = | Active | Closed(code: Int)

        effect Audit {
            fn record(v: Int): Int
        }

        ghost fn bonus(t: Token) -> Decimal {
            t.amount + 1.0d
        }

        fn amount_of(t: Token) -> Decimal
            ensures { result >= 0.0d, result == t.amount }
        {
            t.amount
        }

        fn tag_code(t: Tag) -> Int
            ensures {
                (t is Tag.Active) => (result == 100),
            }
        {
            match t {
                Active => 100,
                Closed(c) => c,
            }
        }
    "#;

    let alpha_src = r#"
        import "../shared/base.ax" as Base;

        type Entry = {
            token: Base.Token,
            fee: Decimal,
        } invariant {
            fee >= 0.0d,
            fee <= 1000000.0d,
        }

        type State = | Ready | Failed(code: Int)

        effect Logger {
            fn emit(v: Int): Int
        }

        ghost fn score(e: Entry) -> Decimal {
            Base.bonus(e.token) + e.fee
        }

        fn settle(e: Entry) -> Decimal
            ensures {
                result >= 0.0d,
                result == e.token.amount + e.fee,
                result >= e.fee,
                score(e) == result + 1.0d,
            }
        {
            Base.amount_of(e.token) + e.fee
        }

        fn bump_fee(e: Entry, extra: Decimal) -> Entry
            requires { extra >= 0.0d, extra <= 1000000.0d, e.fee + extra <= 1000000.0d }
            ensures {
                result.token == e.token,
                result.fee == e.fee + extra,
                result.fee >= 0.0d,
            }
        {
            Entry { ...e, fee: e.fee + extra }
        }

        fn state_code(s: State) -> Int
            ensures {
                (s is State.Ready) => (result == 10),
            }
        {
            match s {
                Ready => 10,
                Failed(c) => c,
            }
        }

        fn log_and_audit(v: Int) -> Int
            with [Logger, Base.Audit]
        {
            Base.Audit.record(Logger.emit(v))
        }
    "#;

    let beta_src = r#"
        import "../shared/base.ax" as Shared;

        type Entry = {
            token: Shared.Token,
            discount: Decimal,
            note: Int,
        } invariant {
            discount >= 0.0d,
            discount <= token.amount,
        }

        type State = | Ready | Failed(code: Int)

        effect Logger {
            fn emit(v: Int): Int
        }

        ghost fn score(e: Entry) -> Decimal {
            Shared.bonus(e.token) - e.discount
        }

        fn settle(e: Entry) -> Decimal
            ensures {
                result >= 0.0d,
                result == e.token.amount - e.discount,
                result <= e.token.amount,
                score(e) == result + 1.0d,
            }
        {
            Shared.amount_of(e.token) - e.discount
        }

        fn clear_discount(e: Entry) -> Entry
            ensures {
                result.token == e.token,
                result.discount == 0.0d,
                result.note == e.note,
            }
        {
            Entry { ...e, discount: 0.0d }
        }

        fn state_code(s: State) -> Int
            ensures {
                (s is State.Ready) => (result == 20),
            }
        {
            match s {
                State.Ready => 20,
                State.Failed(c) => c,
            }
        }

        fn log_and_audit(v: Int) -> Int
            with [Logger, Shared.Audit]
        {
            Logger.emit(Shared.Audit.record(v))
        }
    "#;

    let main_src = r#"
        import "shared/base.ax" as B;
        import "sub/alpha.ax" as A;
        import "sub/beta.ax" as C;

        fn combined_settle(a: A.Entry, c: C.Entry) -> Decimal
            ensures {
                result >= 0.0d,
                result == (a.token.amount + a.fee) + (c.token.amount - c.discount),
            }
        {
            A.settle(a) + C.settle(c)
        }

        fn rebuild_alpha(t: B.Token, fee: Decimal) -> A.Entry
            requires { fee >= 0.0d, fee <= 999999.0d }
            ensures {
                result.token == t,
                result.fee == fee + 0.5d,
            }
        {
            let e = A.Entry { token: t, fee: fee };
            A.Entry { ...e, fee: e.fee + 0.5d }
        }

        fn rebuild_beta(t: B.Token, discount: Decimal, note: Int) -> C.Entry
            requires {
                discount >= 0.0d,
                discount <= t.amount,
            }
            ensures {
                result.token == t,
                result.discount == 0.0d,
                result.note == note,
            }
        {
            let e = C.Entry { token: t, discount: discount, note: note };
            C.Entry { ...e, discount: 0.0d }
        }

        fn decode_all(sa: A.State, sc: C.State, tag: B.Tag) -> Int
            requires {
                match sa { A.State.Ready => true, A.Failed(c) => (c >= -1000 && c <= 1000) },
                match sc { C.State.Ready => true, C.Failed(c) => (c >= -1000 && c <= 1000) },
                match tag { B.Tag.Active => true, B.Closed(c) => (c >= -1000 && c <= 1000) },
            }
            ensures {
                ((sa is A.State.Ready) && (sc is C.State.Ready) && (tag is B.Tag.Active)) => (result == 130),
            }
        {
            let pa = match sa {
                A.State.Ready => 10,
                A.Failed(code) => code,
            };
            let pc = match sc {
                C.State.Ready => 20,
                C.Failed(code) => code,
            };
            let pt = match tag {
                B.Tag.Active => 100,
                B.Closed(code) => code,
            };
            pa + pc + pt
        }

        fn run_effects(v: Int) -> Int
            with [A.Logger, C.Logger, B.Audit]
        {
            A.log_and_audit(v) + C.log_and_audit(v)
        }
    "#;

    let main_rev_src = r#"
        import "sub/beta.ax" as C;
        import "sub/alpha.ax" as A;
        import "shared/base.ax" as B;

        fn combined_settle(a: A.Entry, c: C.Entry) -> Decimal
            ensures {
                result >= 0.0d,
                result == (a.token.amount + a.fee) + (c.token.amount - c.discount),
            }
        {
            A.settle(a) + C.settle(c)
        }
    "#;

    let (module, loaded) = parse_multifile(
        &[
            ("shared/base.ax", base_src),
            ("sub/alpha.ax", alpha_src),
            ("sub/beta.ax", beta_src),
            ("main.ax", main_src),
        ],
        "main.ax",
    );
    let (module_rev, loaded_rev) = parse_multifile(
        &[
            ("shared/base.ax", base_src),
            ("sub/alpha.ax", alpha_src),
            ("sub/beta.ax", beta_src),
            ("main_rev.ax", main_rev_src),
        ],
        "main_rev.ax",
    );

    assert_eq!(loaded.len(), 4, "diamond base must be deduplicated once");
    assert_eq!(loaded_rev.len(), 4);

    // Order-independent canonical function names across import permutations.
    let settle_names: HashSet<&str> = module
        .functions
        .iter()
        .filter(|f| f.name.ends_with("__settle"))
        .map(|f| f.name.as_str())
        .collect();
    let settle_names_rev: HashSet<&str> = module_rev
        .functions
        .iter()
        .filter(|f| f.name.ends_with("__settle"))
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(settle_names.len(), 2);
    assert_eq!(settle_names, settle_names_rev);

    // Canonical AST projection via axiom-vfs must preserve collision-free names and round-trip.
    let canonical_src = export_module_to_source(&module);
    let reparsed = parse_module(&canonical_src).unwrap_or_else(|e| {
        panic!("canonical AST export must re-parse cleanly: {e}\n{canonical_src}")
    });
    assert_eq!(reparsed.types.len(), module.types.len());
    assert_eq!(reparsed.effects.len(), module.effects.len());
    assert_eq!(reparsed.functions.len(), module.functions.len());

    // Typecheck + verify pipeline must report no errors or weak/unknown failures on pure functions.
    let diags = diagnose_module(&module);
    for d in &diags {
        assert!(
            !matches!(
                d.status,
                DiagnosticStatus::ParseError
                    | DiagnosticStatus::TypeError
                    | DiagnosticStatus::EffectViolation
                    | DiagnosticStatus::UnresolvedHole
                    | DiagnosticStatus::ContractViolation
                    | DiagnosticStatus::VacuousContract
                    | DiagnosticStatus::Unknown
            ),
            "unexpected diagnostic failure: {d:?}"
        );
    }

    // Verify all pure contracted functions directly under Z3 (both original and VFS-reparsed).
    let proved = verify_all_proved(&module);
    assert!(
        proved.len() >= 10,
        "expected >= 10 Z3-proved functions across diamond namespaces, got {}",
        proved.len()
    );
    let proved_reparsed = verify_all_proved(&reparsed);
    assert_eq!(proved_reparsed.len(), proved.len());

    // Transpile to Rust and ensure ghost functions are erased and `__` lints are cleanly allowed.
    let rust = transpile_module(&module);
    assert!(!rust.contains("bonus("), "ghost fn `bonus` must be erased");
    assert!(!rust.contains("score("), "ghost fn `score` must be erased");

    let main_body = r#"
    struct AlphaLog;
    impl sub__alpha__Logger for AlphaLog {
        fn emit(&mut self, v: i64) -> i64 { v * 2 + 1 }
    }
    struct BetaLog;
    impl sub__beta__Logger for BetaLog {
        fn emit(&mut self, v: i64) -> i64 { v * 3 + 2 }
    }
    struct BaseAudit;
    impl shared__base__Audit for BaseAudit {
        fn record(&mut self, v: i64) -> i64 { v + 100 }
    }

    let t = shared__base__Token { id: 1, amount: 10_000_000 };
    let a = rebuild_alpha(t, 2_000_000);
    let b_raw = sub__beta__Entry { token: t, discount: 3_000_000, note: 7 };
    let b_cleared = rebuild_beta(t, 3_000_000, 7);
    let bumped = sub__alpha__bump_fee(a, 1_500_000);

    println!("settle_raw={}", combined_settle(a, b_raw));
    println!("settle_bumped_cleared={}", combined_settle(bumped, b_cleared));
    println!("clear_fn={}", sub__beta__clear_discount(b_raw).discount);
    println!(
        "codes={},{},{}",
        decode_all(sub__alpha__State::Ready, sub__beta__State::Ready, shared__base__Tag::Active),
        decode_all(sub__alpha__State::Failed(5), sub__beta__State::Failed(6), shared__base__Tag::Closed(7)),
        sub__alpha__state_code(sub__alpha__State::Ready) + sub__beta__state_code(sub__beta__State::Ready) + shared__base__tag_code(shared__base__Tag::Active),
    );
    let mut al = AlphaLog;
    let mut bl = BetaLog;
    let mut au = BaseAudit;
    // A: audit(emit(4)) = (4*2+1)+100 = 109
    // C: emit(audit(4)) = (4+100)*3+2 = 314
    // sum = 423
    println!("effects={}", run_effects(4, &mut al, &mut bl, &mut au));
"#;

    let actual = assert_debug_and_release_parity("ns_diamond_collisions", &rust, main_body);
    let expected = vec![
        "settle_raw=19500000",
        "settle_bumped_cleared=24000000",
        "clear_fn=0",
        "codes=130,18,130",
        "effects=423",
    ];
    assert_eq!(actual, expected);
}

#[test]
fn differential_cross_module_invariants_and_record_update_replay() {
    require_z3("differential_cross_module_invariants_and_record_update_replay");

    let ledger_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 0.0d,
            balance <= 1000000.0d,
        }

        fn apply_delta(a: Account, delta: Decimal) -> Account
            requires {
                delta >= -1000000.0d,
                delta <= 1000000.0d,
                a.balance + delta >= 0.0d,
                a.balance + delta <= 1000000.0d,
            }
            ensures { result.balance == a.balance + delta }
        {
            Account { ...a, balance: a.balance + delta }
        }
    "#;

    let fees_src = r#"
        type Account = {
            id: Int,
            balance: Decimal,
        } invariant {
            balance >= 1.0d,
            balance <= 1000000.0d,
        }

        fn enforce_min(a: Account) -> Decimal
            ensures { result >= 1.0d }
        {
            a.balance
        }
    "#;

    let valid_main = r#"
        import "ledger.ax" as L;
        import "fees.ax" as F;

        type Bundle = {
            primary: L.Account,
            reserve: F.Account,
            history: List<L.Account>,
        }

        fn valid_update_primary(a: L.Account, bonus: Decimal) -> L.Account
            requires { bonus >= 0.0d, bonus <= 1000000.0d, a.balance + bonus <= 1000000.0d }
            ensures { result.balance == a.balance + bonus, result.balance >= 0.0d }
        {
            L.Account { ...a, balance: a.balance + bonus }
        }

        fn valid_update_bundle(b: Bundle) -> Bundle
            requires {
                b.primary.balance <= 999999.0d,
                b.reserve.balance <= 999999.0d,
            }
            ensures {
                result.primary.balance >= 0.0d,
                result.reserve.balance >= 1.0d,
                len(result.history) == len(b.history),
            }
        {
            let next_primary = L.apply_delta(b.primary, 1.0d);
            let next_reserve = F.Account { ...b.reserve, balance: b.reserve.balance + 0.5d };
            Bundle { ...b, primary: next_primary, reserve: next_reserve }
        }

        fn valid_history_head(b: Bundle) -> Decimal
            requires { len(b.history) > 0 }
            ensures { result >= 0.0d }
        {
            b.history[0].balance
        }

        fn valid_push_history(xs: List<L.Account>, a: L.Account) -> List<L.Account>
            requires { len(xs) < 1000000 }
            ensures {
                len(result) == len(xs) + 1,
                forall i in 0..len(result) { result[i].balance >= 0.0d },
            }
        {
            push(xs, a)
        }

        fn call_fees(a: F.Account) -> Decimal
            ensures { result >= 1.0d }
        {
            F.enforce_min(a)
        }
    "#;

    let (valid_mod, _) = parse_multifile(
        &[
            ("ledger.ax", ledger_src),
            ("fees.ax", fees_src),
            ("main.ax", valid_main),
        ],
        "main.ax",
    );
    let valid_diags = diagnose_module(&valid_mod);
    assert!(
        valid_diags
            .iter()
            .all(|d| d.status != DiagnosticStatus::TypeError),
        "expected valid cross-module invariant module to typecheck: {valid_diags:?}"
    );
    verify_all_proved(&valid_mod);

    let valid_rust = transpile_module(&valid_mod);
    let actual = assert_debug_and_release_parity(
        "ns_cross_module_invariants_valid",
        &valid_rust,
        r#"
    let p = ledger__Account { id: 1, balance: 2_000_000 };
    let r = fees__Account { id: 2, balance: 1_000_000 };
    let b = Bundle { primary: p, reserve: r, history: vec![p] };
    let b2 = valid_update_bundle(b.clone());
    let up = valid_update_primary(p, 500_000);
    let h2 = valid_push_history(b2.history.clone(), up);
    println!(
        "{}:{}:{}:{}:{}",
        b2.primary.balance,
        b2.reserve.balance,
        valid_history_head(b2.clone()),
        h2.len(),
        call_fees(r),
    );
"#,
    );
    assert_eq!(actual, vec!["3000000:1500000:2000000:2:1000000"]);

    // Now test violated cross-module invariants through aliases, nested fields,
    // List<Record> elements, pure call arguments, and alias-qualified RecordUpdate.
    let bad_main = r#"
        import "ledger.ax" as L;
        import "fees.ax" as F;

        type Bundle = {
            primary: L.Account,
            reserve: F.Account,
            history: List<L.Account>,
        }

        fn bad_update_ledger(a: L.Account) -> L.Account {
            L.Account { ...a, balance: -1.0d }
        }

        fn bad_update_reserve(b: Bundle) -> Bundle {
            let bad_res = F.Account { ...b.reserve, balance: 0.5d };
            Bundle { ...b, reserve: bad_res }
        }

        fn bad_history_return(a: L.Account) -> List<L.Account> {
            [L.Account { ...a, balance: -2.0d }]
        }

        fn bad_pure_call_arg(a: F.Account, x: Int) -> Decimal
            requires { x > 0 }
            ensures { result == result }
        {
            F.enforce_min(F.Account { ...a, balance: 0.0d })
        }

        fn consume_ledger_list(xs: List<L.Account>) -> Int
            ensures { result == len(xs) }
        {
            len(xs)
        }
    "#;

    let (bad_mod, _) = parse_multifile(
        &[
            ("ledger.ax", ledger_src),
            ("fees.ax", fees_src),
            ("bad_main.ax", bad_main),
        ],
        "bad_main.ax",
    );

    for (fn_name, expected_rec) in [
        ("bad_update_ledger", "ledger__Account"),
        ("bad_update_reserve", "fees__Account"),
        ("bad_history_return", "ledger__Account"),
        ("bad_pure_call_arg", "fees__Account"),
    ] {
        let verif = verify_function(&bad_mod, fn_name);
        assert!(
            matches!(verif.result, SmtResult::CounterExample(_)),
            "expected Z3 CounterExample for `{fn_name}`, got: {:?}\nobligations: {:#?}",
            verif.result,
            verif.obligations
        );
        let expected_kind = ObligationKind::TypeInvariant(expected_rec.into());
        assert!(
            verif.obligations.iter().any(|ob| ob.kind == expected_kind
                && matches!(ob.outcome, ObligationOutcome::Failed { .. })),
            "expected failed `{expected_kind:?}` for `{fn_name}`, got: {:#?}",
            verif.obligations
        );
    }

    let bad_call_ce = match verify_function(&bad_mod, "bad_pure_call_arg").result {
        SmtResult::CounterExample(ce) => ce,
        other => unreachable!("{other:?}"),
    };
    let bad_x = ce_i64(&bad_call_ce, "x", 1);

    let bad_rust = transpile_module(&bad_mod);
    let cases_body = format!(
        r#"
    let ok_l = ledger__Account {{ id: 1, balance: 2_000_000 }};
    let ok_f = fees__Account {{ id: 2, balance: 1_500_000 }};
    let ok_b = Bundle {{ primary: ok_l, reserve: ok_f, history: vec![ok_l] }};

    println!("{{}}", check_panics("bad_update_ledger", || {{
        let _ = bad_update_ledger(ok_l);
    }}));
    println!("{{}}", check_panics("bad_update_reserve", || {{
        let _ = bad_update_reserve(ok_b);
    }}));
    println!("{{}}", check_panics("bad_history_return", || {{
        let _ = bad_history_return(ok_l);
    }}));
    println!("{{}}", check_panics("bad_pure_call_arg", || {{
        let _ = bad_pure_call_arg(ok_f, {bad_x}_i64);
    }}));
    println!("{{}}", check_panics("bad_ledger_param", || {{
        let _ = ledger__apply_delta(ledger__Account {{ id: 1, balance: -1 }}, 5_000_000);
    }}));
    println!("{{}}", check_panics("bad_ledger_list_param", || {{
        let _ = consume_ledger_list(vec![ok_l, ledger__Account {{ id: 3, balance: -10 }}]);
    }}));
"#
    );

    let results = run_panic_probes("ns_invariant_counterexamples", &bad_rust, &cases_body);
    assert_panicked_with(
        &results,
        "bad_update_ledger",
        "return type invariant failed for `ledger__Account`",
    );
    assert_panicked_with(
        &results,
        "bad_update_reserve",
        "return type invariant failed for `fees__Account`",
    );
    assert_panicked_with(
        &results,
        "bad_history_return",
        "return type invariant failed for `ledger__Account`",
    );
    assert_panicked_with(
        &results,
        "bad_pure_call_arg",
        "type invariant failed for `fees__Account` on parameter `a`",
    );
    assert_panicked_with(
        &results,
        "bad_ledger_param",
        "type invariant failed for `ledger__Account` on parameter `a`",
    );
    assert_panicked_with(
        &results,
        "bad_ledger_list_param",
        "type invariant failed for `ledger__Account` on parameter `xs`",
    );
}

#[test]
fn differential_record_update_invalid_prefixes_rejected_with_type_error() {
    let mod_a = r#"
        type Point = { x: Int, y: Int }
        type Status = | Ok | Err
    "#;
    let mod_b = r#"
        type Point = { x: Int, y: Int }
    "#;
    let mid = r#"
        import "inner.ax" as I;
        fn id_inner(r: I.InnerRec) -> I.InnerRec { r }
    "#;
    let inner = r#"
        type InnerRec = { x: Int }
    "#;

    let cases: [(&str, &str, &[&str]); 5] = [
        (
            "mismatched_cross_module",
            r#"
                import "a.ax" as A;
                import "b.ax" as B;
                fn bad(p: A.Point) -> B.Point {
                    B.Point { ...p, x: 1 }
                }
            "#,
            &["mismatch", "b__Point", "a__Point"],
        ),
        (
            "enum_prefix",
            r#"
                import "a.ax" as A;
                fn bad(p: A.Point) -> A.Point {
                    A.Status { ...p, x: 1 }
                }
            "#,
            &["a__Status", "enum", "not a record"],
        ),
        (
            "nonexistent_member_in_alias",
            r#"
                import "a.ax" as A;
                fn bad(p: A.Point) -> A.Point {
                    A.DoesNotExist { ...p, x: 1 }
                }
            "#,
            &["unknown record type", "A.DoesNotExist"],
        ),
        (
            "nonexistent_alias",
            r#"
                import "a.ax" as A;
                fn bad(p: A.Point) -> A.Point {
                    Ghost.Point { ...p, x: 1 }
                }
            "#,
            &["unknown record type", "Ghost.Point"],
        ),
        (
            "non_reexported_transitive_type",
            r#"
                import "a.ax" as A;
                import "mid.ax" as M;
                fn bad(p: A.Point) -> A.Point {
                    M.InnerRec { ...p, x: 1 }
                }
            "#,
            &["unknown record type", "M.InnerRec"],
        ),
    ];

    for (label, entry_src, expected_fragments) in cases {
        let (module, _) = parse_multifile(
            &[
                ("a.ax", mod_a),
                ("b.ax", mod_b),
                ("inner.ax", inner),
                ("mid.ax", mid),
                ("entry.ax", entry_src),
            ],
            "entry.ax",
        );
        let diags = diagnose_module(&module);
        let bad_diag = diags
            .iter()
            .find(|d| d.function_name.as_deref() == Some("bad"))
            .unwrap_or_else(|| panic!("case `{label}` missing diagnostic for `bad`: {diags:?}"));
        assert_eq!(
            bad_diag.status,
            DiagnosticStatus::TypeError,
            "case `{label}` must fail with TypeError before verification/codegen, got: {bad_diag:?}"
        );
        for frag in expected_fragments {
            assert!(
                bad_diag.diagnosis.contains(frag),
                "case `{label}` TypeError missing `{frag}`: {}",
                bad_diag.diagnosis
            );
        }
    }
}

#[test]
fn differential_effectful_cross_module_calls_outside_proof_boundary() {
    require_z3("differential_effectful_cross_module_calls_outside_proof_boundary");

    let io_a = r#"
        effect Store {
            fn read(key: Int): Int
        }

        type Val = { n: Int } invariant { n >= 0 }

        fn fetch_val(k: Int) -> Val
            with [Store]
        {
            Val { n: Store.read(k) }
        }
    "#;
    let io_b = r#"
        effect Store {
            fn read(key: Int): Int
        }

        fn fetch_raw(k: Int) -> Int
            with [Store]
        {
            Store.read(k)
        }
    "#;
    let main_valid_src = r#"
        import "io_a.ax" as A;
        import "io_b.ax" as B;

        fn effectful_contracted(k: Int) -> Int
            with [A.Store, B.Store]
            requires { k >= 0 }
            ensures { result >= 0 }
        {
            A.fetch_val(k).n + B.fetch_raw(k)
        }
    "#;
    let main_violation_src = r#"
        import "io_a.ax" as A;
        import "io_b.ax" as B;

        fn pure_calling_effectful(k: Int) -> Int
            ensures { result >= 0 }
        {
            B.fetch_raw(k)
        }
    "#;

    let (valid_mod, _) = parse_multifile(
        &[
            ("io_a.ax", io_a),
            ("io_b.ax", io_b),
            ("main.ax", main_valid_src),
        ],
        "main.ax",
    );

    // Effectful contracted function stays outside the pure proof boundary (Skipped, never Proved).
    let eff_verif = verify_function(&valid_mod, "effectful_contracted");
    assert!(
        matches!(eff_verif.result, SmtResult::Skipped(_)),
        "effectful cross-module function must fail closed as Skipped, got: {:?}",
        eff_verif.result
    );

    let valid_diags = diagnose_module(&valid_mod);
    let eff_diag = valid_diags
        .iter()
        .find(|d| d.function_name.as_deref() == Some("effectful_contracted"))
        .expect("missing diagnostic for effectful_contracted");
    assert_eq!(
        eff_diag.status,
        DiagnosticStatus::Skipped,
        "diagnose_module must mark effectful_contracted Skipped, got: {eff_diag:?}"
    );

    // Pure caller invoking an effectful cross-module function must fail closed with EffectViolation.
    let (viol_mod, _) = parse_multifile(
        &[
            ("io_a.ax", io_a),
            ("io_b.ax", io_b),
            ("main.ax", main_violation_src),
        ],
        "main.ax",
    );
    let viol_diags = diagnose_module(&viol_mod);
    let pure_diag = viol_diags
        .iter()
        .find(|d| d.function_name.as_deref() == Some("pure_calling_effectful"))
        .expect("missing diagnostic for pure_calling_effectful");
    assert_eq!(
        pure_diag.status,
        DiagnosticStatus::EffectViolation,
        "pure function calling cross-module effectful fn must fail with EffectViolation, got: {pure_diag:?}"
    );

    // Transpile the valid effectful module and run with distinct impls.
    let rust = transpile_module(&valid_mod);

    let actual = assert_debug_and_release_parity(
        "ns_effectful_trait_injection",
        &rust,
        r#"
    struct StoreA;
    impl io_a__Store for StoreA {
        fn read(&mut self, key: i64) -> i64 { key + 10 }
    }
    struct StoreB;
    impl io_b__Store for StoreB {
        fn read(&mut self, key: i64) -> i64 { key * 10 }
    }
    let mut sa = StoreA;
    let mut sb = StoreB;
    println!("{}", effectful_contracted(3, &mut sa, &mut sb));
"#,
    );
    assert_eq!(actual, vec!["43"]);

    // Verify debug_assert! still enforces the cross-module Record return invariant on effectful fetch_val.
    let results = run_panic_probes(
        "ns_effectful_return_inv_panic",
        &rust,
        r#"
    struct BadStoreA;
    impl io_a__Store for BadStoreA {
        fn read(&mut self, _key: i64) -> i64 { -5 }
    }
    let mut bad = BadStoreA;
    println!("{}", check_panics("fetch_val_bad_inv", || {
        let _ = io_a__fetch_val(1, &mut bad);
    }));
"#,
    );
    assert_panicked_with(
        &results,
        "fetch_val_bad_inv",
        "return type invariant failed for `io_a__Val`",
    );

    // Regression check: an effectful contracted function calling a genuinely unknown external
    // callee (not a declared effect op) must STILL fail closed during transpilation.
    let (bad_eff_mod, _) = parse_multifile(
        &[
            ("io_a.ax", io_a),
            (
                "main.ax",
                r#"
                import "io_a.ax" as A;
                fn bad_ext(k: Int) -> Int
                    with [A.Store]
                    ensures { result >= 0 }
                {
                    A.Store.read(k) + external_blackbox(k)
                }
                "#,
            ),
        ],
        "main.ax",
    );
    let err = axiom_transpiler::transpile_to_rust(&bad_eff_mod)
        .expect_err("effectful function calling unknown external callee must fail closed");
    assert!(
        err.to_string().contains("unknown external callees"),
        "unexpected error: {err}"
    );
}

#[test]
fn differential_same_basename_subdir_diamond_stays_collision_free() {
    require_z3("differential_same_basename_subdir_diamond_stays_collision_free");

    let common_node = r#"
        type Node = { id: Int } invariant { id >= 0, id <= 1000000 }
        fn node_id(n: Node) -> Int ensures { result >= 0 } { n.id }
    "#;
    let left_node = r#"
        import "../common/node.ax" as Base;
        type Node = { base: Base.Node, weight: Int } invariant { weight >= 1, weight <= 1000000 }
        fn score(n: Node) -> Int ensures { result >= 1 } { Base.node_id(n.base) + n.weight }
    "#;
    let right_node = r#"
        import "../common/node.ax" as Base;
        type Node = { base: Base.Node, weight: Int } invariant { weight >= 2, weight <= 1000000 }
        fn score(n: Node) -> Int ensures { result >= 2 } { Base.node_id(n.base) + n.weight }
    "#;
    let main_src = r#"
        import "common/node.ax" as C;
        import "left/node.ax" as L;
        import "right/node.ax" as R;

        fn total_score(l: L.Node, r: R.Node) -> Int
            requires { l.weight <= 999999, r.weight <= 999999 }
            ensures { result >= 3 }
        {
            let l2 = L.Node { ...l, weight: l.weight + 1 };
            let r2 = R.Node { ...r, weight: r.weight + 1 };
            L.score(l2) + R.score(r2)
        }
    "#;

    let (module, loaded) = parse_multifile(
        &[
            ("common/node.ax", common_node),
            ("left/node.ax", left_node),
            ("right/node.ax", right_node),
            ("main.ax", main_src),
        ],
        "main.ax",
    );
    assert_eq!(loaded.len(), 4);

    let node_type_names: HashSet<&str> = module
        .types
        .iter()
        .filter_map(|t| match t {
            axiom_ast::TypeDef::Record { name, .. } if name.ends_with("Node") => {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        node_type_names.len(),
        3,
        "three same-basename `node.ax` files must produce 3 distinct canonical Node types: {node_type_names:?}"
    );

    let canonical = export_module_to_source(&module);
    let reparsed = parse_module(&canonical)
        .unwrap_or_else(|e| panic!("canonical export failed to re-parse: {e}\n{canonical}"));
    verify_all_proved(&module);
    verify_all_proved(&reparsed);

    let rust = transpile_module(&module);
    let actual = assert_debug_and_release_parity(
        "ns_same_basename_diamond",
        &rust,
        r#"
    let c = common__node__Node { id: 5 };
    let l = left__node__Node { base: c, weight: 1 };
    let r = right__node__Node { base: c, weight: 2 };
    println!("{}", total_score(l, r));
"#,
    );
    // (5 + (1+1)) + (5 + (2+1)) = 7 + 8 = 15
    assert_eq!(actual, vec!["15"]);
}
