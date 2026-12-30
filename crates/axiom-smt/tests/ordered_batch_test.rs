use axiom_smt::{
    find_z3_executable, generate_structured_smtlib2_with_module, run_z3_query,
    verify_function_with_obligations, verify_module_with_obligations, SealedSolverBinary,
    SmtResult, Z3Result,
};

#[test]
fn batch_snapshot_does_not_leak_transitive_taint() {
    for (body, reason) in [
        ("true", None),
        ("1.0 == 1.0", Some("floating-point")),
        ("missing()", Some("unknown external")),
        ("true", None),
    ] {
        let module=axiom_parser::parse_module(&format!("fn helper() -> Bool {{ {body} }} fn checked() -> Bool ensures {{ result }} {{ helper() }} fn id() -> Bool ensures {{ result }} {{ true }}")).unwrap();
        let functions = &module.functions;
        let results =
            verify_module_with_obligations(&module, &[&functions[1], &functions[2]], false, 0);
        for ((name, res, obs, _), func) in results.iter().zip(&functions[1..]) {
            assert_eq!(name, &func.name);
            let (single, individual) = verify_function_with_obligations(func, &module);
            assert_eq!((res, obs), (&single, &individual));
        }
        if let Some(reason) = reason {
            assert!(
                matches!(&results[0].1,SmtResult::Skipped(s) if s.contains(reason)),
                "{results:?}"
            );
        } else {
            assert!(results[0].1.is_proved());
        }
        assert!(results[1].1.is_proved());
    }
}

#[test]
fn batch_ordered_match_lemmas_follow_from_the_body_alone() {
    let module=axiom_parser::parse_module("fn choose(b: Option<Bool>) -> List<Int> ensures { len(result) >= 2 } { match b { Some(true) => push([1,2],3), Some(_) => push([4],5), _ => push([6],7) } }").unwrap();
    let query =
        generate_structured_smtlib2_with_module(&module.functions[0], Some(&module)).unwrap();
    let (base, rest) = query
        .preamble
        .split_once("; Function Body Definition\n")
        .unwrap();
    let mut lines = rest.lines();
    let body = lines.next().unwrap();
    let sealed = SealedSolverBinary::seal_from_path(&find_z3_executable().unwrap()).unwrap();
    let mut checked = 0;
    for lemma in lines
        .filter(|s| s.contains("seq.len") && s.starts_with("(assert (=>") && !s.contains("forall"))
    {
        let inner = lemma
            .strip_prefix("(assert ")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        let isolated = format!("{base}\n{body}\n(assert (not {inner}))\n(check-sat)\n");
        assert_eq!(
            run_z3_query(&sealed.sealed_path, &isolated).unwrap(),
            Z3Result::Unsat,
            "{isolated}"
        );
        checked += 1;
    }
    assert!(sealed.verify_post_integrity());
    assert!(checked >= 3, "{}", query.preamble);
}
