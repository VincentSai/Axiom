use std::fs;
use std::path::PathBuf;

use axiom_diagnostics::{
    evaluate_cert_audit_gate, evaluate_emit_gate, evaluate_verify_gate, DiagnosticStatus,
};
use axiom_parser::parse_module;
use axiom_smt::{
    check_contract_strength, find_z3_executable, verify_function_with_obligations,
    FalsificationStatus, SmtResult,
};
use axiom_transpiler::transpile_to_rust;

const RECEIPT_BANNER: &str =
    "// [Axiom Verification Receipt] All formal contracts proved by SMT solver.";

fn gate_policy_ax_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("axiom-diagnostics")
        .join("ax")
        .join("gate_policy.ax")
}

fn generated_gate_policy_rs_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("axiom-diagnostics")
        .join("src")
        .join("generated_gate_policy.rs")
}

/// Normalize line endings, ignore whitespace outside string literals, and strip
/// rustfmt-inserted trailing commas before `)` outside string literals so
/// `cargo fmt` wrapping/indentation differences do not cause false drift alerts,
/// while preserving every token and string-literal character verbatim.
fn normalize_rust_tokens(source: &str) -> String {
    let mut normalized = String::with_capacity(source.len());
    let mut in_string = false;
    let mut escaped = false;

    for ch in source.chars() {
        if in_string {
            normalized.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
            normalized.push(ch);
        } else if !ch.is_whitespace() {
            if ch == ')' && normalized.ends_with(',') {
                normalized.pop();
            }
            normalized.push(ch);
        }
    }
    normalized
}

#[test]
fn gate_policy_ax_is_proved_and_contract_strong_under_z3() {
    let source = fs::read_to_string(gate_policy_ax_path())
        .expect("gate_policy.ax should exist and be readable");
    let module = parse_module(&source).expect("gate_policy.ax should parse cleanly");

    let contracted_fns: Vec<_> = module
        .functions
        .iter()
        .filter(|f| {
            if f.is_ghost {
                return false;
            }
            let has_return_invariant = !module
                .expand_record_invariants_for_var("result", &f.return_type)
                .is_empty();
            f.has_contracts() || has_return_invariant
        })
        .collect();
    assert_eq!(
        contracted_fns.len(),
        3,
        "expected verify_status_passes, emit_gate_allows, and cert_audit_allows to be contracted"
    );

    if find_z3_executable().is_none() {
        return;
    }

    for func in contracted_fns {
        let (smt_result, _obligations) = verify_function_with_obligations(func, &module);
        assert!(
            matches!(smt_result, SmtResult::Proved { .. }),
            "expected `{}` to be formally proved by Z3, got: {smt_result:?}",
            func.name
        );

        let report = check_contract_strength(func, &module);
        assert_eq!(
            report.status,
            FalsificationStatus::Strong,
            "expected `{}` to achieve FalsificationStatus::Strong, got: {report:?}",
            func.name
        );
        assert!(
            report.mutants_tested > 0 && report.surviving_mutants.is_empty(),
            "expected `{}` to kill all tested mutants, got: {report:?}",
            func.name
        );
    }
}

#[test]
fn generated_gate_policy_matches_transpiled_source() {
    let ax_source = fs::read_to_string(gate_policy_ax_path())
        .expect("gate_policy.ax should exist and be readable");
    let module = parse_module(&ax_source).expect("gate_policy.ax should parse cleanly");
    let expected_rust =
        transpile_to_rust(&module).expect("gate_policy.ax should transpile cleanly to Rust");

    let actual_raw = fs::read_to_string(generated_gate_policy_rs_path())
        .expect("generated_gate_policy.rs should exist and be readable");
    let actual_unix = actual_raw.replace("\r\n", "\n");
    let actual_without_banner = actual_unix
        .strip_prefix(RECEIPT_BANNER)
        .unwrap_or(&actual_unix);

    assert_eq!(
        normalize_rust_tokens(actual_without_banner),
        normalize_rust_tokens(&expected_rust),
        "generated_gate_policy.rs has drifted from transpile_to_rust(gate_policy.ax); regenerate it via `axiom emit-rust`"
    );
}

#[test]
fn evaluate_verify_gate_exhaustive_44_combinations() {
    let all_statuses = [
        DiagnosticStatus::Proved,
        DiagnosticStatus::Tested,
        DiagnosticStatus::Sampled,
        DiagnosticStatus::ContractViolation,
        DiagnosticStatus::VacuousContract,
        DiagnosticStatus::Skipped,
        DiagnosticStatus::Unknown,
        DiagnosticStatus::TypeError,
        DiagnosticStatus::EffectViolation,
        DiagnosticStatus::ParseError,
        DiagnosticStatus::UnresolvedHole,
    ];
    assert_eq!(all_statuses.len(), 11);

    let mut checked = 0usize;
    for status in all_statuses {
        for strict in [false, true] {
            for has_contracts in [false, true] {
                let expected = match status {
                    DiagnosticStatus::Proved | DiagnosticStatus::Tested => true,
                    DiagnosticStatus::Sampled => !strict,
                    DiagnosticStatus::Skipped => !has_contracts,
                    DiagnosticStatus::VacuousContract
                    | DiagnosticStatus::ContractViolation
                    | DiagnosticStatus::Unknown
                    | DiagnosticStatus::TypeError
                    | DiagnosticStatus::EffectViolation
                    | DiagnosticStatus::ParseError
                    | DiagnosticStatus::UnresolvedHole => false,
                };
                assert_eq!(
                    evaluate_verify_gate(strict, status, has_contracts),
                    expected,
                    "mismatch for status={status:?}, strict={strict}, has_contracts={has_contracts}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 44);
}

#[test]
fn evaluate_emit_gate_exhaustive_8_combinations() {
    let mut checked = 0usize;
    for unsafe_unverified in [false, true] {
        for has_contracts in [false, true] {
            for is_proved in [false, true] {
                let expected = unsafe_unverified || !has_contracts || is_proved;
                assert_eq!(
                    evaluate_emit_gate(unsafe_unverified, has_contracts, is_proved),
                    expected,
                    "mismatch for unsafe_unverified={unsafe_unverified}, has_contracts={has_contracts}, is_proved={is_proved}"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 8);
}

#[test]
fn evaluate_cert_audit_gate_exhaustive_128_combinations() {
    let mut checked = 0usize;
    for integrity_ok in [false, true] {
        for profile_matches in [false, true] {
            for solver_hash_ok in [false, true] {
                for files_match in [false, true] {
                    for all_proved in [false, true] {
                        for require_strong in [false, true] {
                            for all_strong in [false, true] {
                                let expected = integrity_ok
                                    && profile_matches
                                    && solver_hash_ok
                                    && files_match
                                    && all_proved
                                    && (!require_strong || all_strong);
                                assert_eq!(
                                    evaluate_cert_audit_gate(
                                        integrity_ok,
                                        profile_matches,
                                        solver_hash_ok,
                                        files_match,
                                        all_proved,
                                        require_strong,
                                        all_strong,
                                    ),
                                    expected,
                                    "mismatch for integrity_ok={integrity_ok}, profile_matches={profile_matches}, solver_hash_ok={solver_hash_ok}, files_match={files_match}, all_proved={all_proved}, require_strong={require_strong}, all_strong={all_strong}"
                                );
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, 128);
}
