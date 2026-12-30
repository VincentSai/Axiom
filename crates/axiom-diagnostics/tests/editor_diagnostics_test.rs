use axiom_diagnostics::{diagnose_module, DiagnosticStatus, EditorDiagnostics};
use axiom_parser::parse_module;
use std::time::Instant;

#[test]
fn editor_edits_match_full_reports_and_only_recheck_dependents() {
    let mut editor = EditorDiagnostics::default();
    let initial = "fn a() -> Int ensures { result == 1 } { 0 }
        fn b() -> Int ensures { result == 1 } { a() }
        fn c() -> Int ensures { result == 1 } { 2 }
        fn d() -> Int ensures { result == 1 } { c() }";
    let fixed = initial.replace("{ 0 }", "{ 1 }");
    let changed = fixed.replacen("result == 1", "result == 0", 1);
    for (source, profile, count, errors) in [
        (initial, "v1", 4, 4),
        (&fixed, "v1", 2, 2),
        (&changed, "v1", 2, 3),
        (&changed, "v1", 0, 3),
        (&changed, "v2", 4, 3),
    ] {
        let module = parse_module(source).unwrap();
        let start = Instant::now();
        let (reports, verified) = editor.update(&module, profile);
        let incremental = start.elapsed();
        let full = Instant::now();
        let reference = diagnose_module(&module);
        eprintln!(
            "verified={verified} incremental={incremental:?} full={:?}",
            full.elapsed()
        );
        assert_eq!(reports, reference);
        assert_eq!(verified, count);
        assert_eq!(
            reports
                .iter()
                .filter(|r| r.status == DiagnosticStatus::ContractViolation)
                .count(),
            errors
        );
    }
}

#[test]
fn editor_ghost_and_invariant_edits_invalidate_implicit_dependencies() {
    let mut editor = EditorDiagnostics::default();
    let src="ghost fn ok(x: Int) -> Bool { x >= 0 } type R = { x: Int } invariant { ok(x) } fn make() -> R { R { x: 0 } } fn other() -> Int ensures { result == 1 } { 1 }";
    for source in [
        src.to_owned(),
        src.replace(">= 0", "> 0"),
        src.replace("ok(x)", "x > 0"),
    ] {
        let module = parse_module(&source).unwrap();
        let (reports, verified) = editor.update(&module, "v1");
        assert_eq!(reports, diagnose_module(&module));
        assert_eq!(verified, 3);
    }
}
