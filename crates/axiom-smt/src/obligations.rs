//! Per-obligation verification reporting with fast-path batching.

use axiom_ast::{FunctionDecl, Module};
use serde::{Deserialize, Serialize};

use crate::internal_solver;
use crate::smtlib2::{
    collect_param_invariants, collect_return_invariants, generate_requires_well_formedness_smtlib2,
    generate_structured_smtlib2_with_module, is_uncontracted_ghost_helper,
    return_type_invariant_record_name,
};
use crate::z3_solver::{find_z3_executable, run_z3_query, SealedSolverBinary, Z3Result};
use crate::{check_precondition_vacuity_fail_closed, CounterExample, SmtResult};

/// Category of an individual formal proof obligation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObligationKind {
    RequiresWellFormedness,
    PreconditionSatisfiability,
    DivByZero,
    Overflow,
    DecimalScale,
    EnsuresClause(usize),
    TypeInvariant(String),
}

/// Outcome of verifying a single proof obligation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ObligationOutcome {
    Proved,
    Failed { counter_example: CounterExample },
    Unknown(String),
    Skipped(String),
}

/// Structured report for a single formal proof obligation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObligationReport {
    pub id: String,
    pub kind: ObligationKind,
    pub description: String,
    pub outcome: ObligationOutcome,
}

/// Checks module-level soundness preconditions before SMT verification.
/// Returns `Some(reason)` if verification must be skipped (fail-closed).
pub(crate) fn check_verification_preconditions(
    func: &FunctionDecl,
    module: &Module,
) -> Option<String> {
    let cap_map = axiom_ast::capability::ModuleCapabilityMap::from_module(module);
    if let Some(summary) = cap_map.get(&func.name) {
        let has_effective_contracts =
            summary.has_contracts || return_type_invariant_record_name(func, module).is_some();
        if has_effective_contracts {
            if summary.transitive_float_tainted {
                return Some(
                    "floating-point arithmetic is not verified soundly under real theory (IEEE-754 divergence prevented)".into(),
                );
            }
            if summary.transitive_has_unknown_external_callees {
                return Some(
                    "contracts cannot be verified soundly with unknown external function calls (fail-closed)".into(),
                );
            }
            if let Err(err) = func.check_call_types(module) {
                return Some(format!(
                    "call argument type mismatch cannot be soundly verified under current theory: {err}"
                ));
            }
            if let Err(err) = func.check_return_type_soundness(module) {
                return Some(format!(
                    "return type mismatch cannot be soundly verified under current theory: {err}"
                ));
            }
            for callee_name in &summary.transitive_callees {
                if let Some(callee_fn) = module.functions.iter().find(|f| &f.name == callee_name) {
                    if let Err(err) = callee_fn.check_return_type_soundness(module) {
                        return Some(format!(
                            "callee `{callee_name}` return type mismatch cannot be soundly verified: {err}"
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Verifies a function in full module context and returns both the aggregate `SmtResult`
/// and per-obligation reports.
///
/// Fast-path: when Z3 proves the combined whole-function query (`Unsat`), every collected
/// obligation is marked `Proved` without issuing any extra Z3 queries. Individual
/// per-obligation Z3 queries run only when the combined query fails (`Sat`) or returns `Unknown`.
pub fn verify_function_with_obligations(
    func: &FunctionDecl,
    module: &Module,
) -> (SmtResult, Vec<ObligationReport>) {
    if is_uncontracted_ghost_helper(func, module) {
        return (
            SmtResult::Skipped("ghost helper function has no standalone contract".into()),
            Vec::new(),
        );
    }
    if let Some(skip_reason) = check_verification_preconditions(func, module) {
        return (SmtResult::Skipped(skip_reason), Vec::new());
    }

    if let Some(z3_path) = find_z3_executable() {
        let sealed_solver = match SealedSolverBinary::seal_from_path(&z3_path) {
            Ok(sealed) => sealed,
            Err(e) => {
                return (
                    SmtResult::Unknown(format!("failed to seal solver binary: {e}")),
                    Vec::new(),
                );
            }
        };

        if let Ok(structured) = generate_structured_smtlib2_with_module(func, Some(module)) {
            let mut reports = Vec::new();

            // 1. Precondition Well-Formedness Check
            match generate_requires_well_formedness_smtlib2(func, Some(module)) {
                Ok(Some((wf_query, _))) => {
                    let wf_id = format!("{}::requires_wf", func.name);
                    match run_z3_query(&sealed_solver.sealed_path, &wf_query) {
                        Ok(Z3Result::Unsat) => {
                            reports.push(ObligationReport {
                                id: wf_id,
                                kind: ObligationKind::RequiresWellFormedness,
                                description: "preconditions are well-formed".into(),
                                outcome: ObligationOutcome::Proved,
                            });
                        }
                        Ok(Z3Result::Sat(ce)) => {
                            reports.push(ObligationReport {
                                id: wf_id,
                                kind: ObligationKind::RequiresWellFormedness,
                                description: "preconditions are ill-formed (unsafe operation or invalid call argument)".into(),
                                outcome: ObligationOutcome::Failed {
                                    counter_example: ce.clone(),
                                },
                            });
                            for ob in &structured.obligations {
                                reports.push(ObligationReport {
                                    id: ob.id.clone(),
                                    kind: ob.kind.clone(),
                                    description: ob.description.clone(),
                                    outcome: ObligationOutcome::Skipped(
                                        "skipped due to ill-formed precondition".into(),
                                    ),
                                });
                            }
                            return (SmtResult::CounterExample(ce), reports);
                        }
                        Ok(Z3Result::Unknown(reason)) => {
                            reports.push(ObligationReport {
                                id: wf_id,
                                kind: ObligationKind::RequiresWellFormedness,
                                description: "preconditions well-formedness check".into(),
                                outcome: ObligationOutcome::Unknown(reason.clone()),
                            });
                            return (SmtResult::Unknown(reason), reports);
                        }
                        Err(e) => {
                            let msg = format!("well-formedness check solver error: {e}");
                            reports.push(ObligationReport {
                                id: wf_id,
                                kind: ObligationKind::RequiresWellFormedness,
                                description: "preconditions well-formedness check".into(),
                                outcome: ObligationOutcome::Unknown(msg.clone()),
                            });
                            return (SmtResult::Unknown(msg), reports);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    let msg = format!("well-formedness query generation error: {e}");
                    reports.push(ObligationReport {
                        id: format!("{}::requires_wf", func.name),
                        kind: ObligationKind::RequiresWellFormedness,
                        description: "preconditions well-formedness check".into(),
                        outcome: ObligationOutcome::Unknown(msg.clone()),
                    });
                    return (SmtResult::Unknown(msg), reports);
                }
            }

            // 2. Precondition Satisfiability (Vacuity Prevention)
            let has_effective_requires =
                !func.requires.is_empty() || !collect_param_invariants(func, module).is_empty();
            if has_effective_requires {
                let vac_id = format!("{}::requires_sat", func.name);
                match check_precondition_vacuity_fail_closed(
                    &sealed_solver.sealed_path,
                    func,
                    Some(module),
                ) {
                    Ok(()) => {
                        reports.push(ObligationReport {
                            id: vac_id,
                            kind: ObligationKind::PreconditionSatisfiability,
                            description: "preconditions are satisfiable (non-vacuous)".into(),
                            outcome: ObligationOutcome::Proved,
                        });
                    }
                    Err(SmtResult::VacuousContract { reason }) => {
                        reports.push(ObligationReport {
                            id: vac_id,
                            kind: ObligationKind::PreconditionSatisfiability,
                            description: format!("preconditions are unsatisfiable: {reason}"),
                            outcome: ObligationOutcome::Failed {
                                counter_example: CounterExample::new(),
                            },
                        });
                        for ob in &structured.obligations {
                            reports.push(ObligationReport {
                                id: ob.id.clone(),
                                kind: ob.kind.clone(),
                                description: ob.description.clone(),
                                outcome: ObligationOutcome::Skipped(
                                    "skipped due to vacuous (unsatisfiable) preconditions".into(),
                                ),
                            });
                        }
                        return (SmtResult::VacuousContract { reason }, reports);
                    }
                    Err(SmtResult::Unknown(reason)) => {
                        reports.push(ObligationReport {
                            id: vac_id,
                            kind: ObligationKind::PreconditionSatisfiability,
                            description: "preconditions satisfiability check".into(),
                            outcome: ObligationOutcome::Unknown(reason.clone()),
                        });
                        return (SmtResult::Unknown(reason), reports);
                    }
                    Err(other) => {
                        return (other, reports);
                    }
                }
            }

            // 3. Combined whole-function query (fast path: 1 Z3 call proves all obligations)
            let num_obligations = structured.obligations.len();
            match run_z3_query(&sealed_solver.sealed_path, &structured.combined_query) {
                Ok(Z3Result::Unsat) => {
                    if !sealed_solver.verify_post_integrity() {
                        return (
                            SmtResult::Unknown(
                                "TOCTOU integrity check failed: sealed solver binary modified during verification".into(),
                            ),
                            reports,
                        );
                    }
                    for ob in structured.obligations {
                        reports.push(ObligationReport {
                            id: ob.id,
                            kind: ob.kind,
                            description: ob.description,
                            outcome: ObligationOutcome::Proved,
                        });
                    }
                    return (
                        SmtResult::Proved {
                            solver: "Microsoft Z3 (SMT-LIB2)".into(),
                            solver_path: Some(
                                sealed_solver.source_path.to_string_lossy().to_string(),
                            ),
                            solver_sha256: Some(sealed_solver.sha256),
                            version: sealed_solver.version,
                            obligations_checked: num_obligations,
                        },
                        reports,
                    );
                }
                Ok(Z3Result::Sat(ce)) => {
                    // Slow path: isolate which obligation(s) failed vs passed
                    for ob in &structured.obligations {
                        let single_query = format!(
                            "{}\n; Single Obligation: {}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
                            structured.preamble, ob.id, ob.smt_expr
                        );
                        let outcome = match run_z3_query(&sealed_solver.sealed_path, &single_query)
                        {
                            Ok(Z3Result::Unsat) => ObligationOutcome::Proved,
                            Ok(Z3Result::Sat(ob_ce)) => ObligationOutcome::Failed {
                                counter_example: ob_ce,
                            },
                            Ok(Z3Result::Unknown(reason)) => ObligationOutcome::Unknown(reason),
                            Err(err) => {
                                ObligationOutcome::Unknown(format!("solver error: {err}"))
                            }
                        };
                        reports.push(ObligationReport {
                            id: ob.id.clone(),
                            kind: ob.kind.clone(),
                            description: ob.description.clone(),
                            outcome,
                        });
                    }
                    if !sealed_solver.verify_post_integrity() {
                        return (
                            SmtResult::Unknown(
                                "TOCTOU integrity check failed: sealed solver binary modified during verification".into(),
                            ),
                            reports,
                        );
                    }
                    return (SmtResult::CounterExample(ce), reports);
                }
                Ok(Z3Result::Unknown(reason)) => {
                    // Slow path: try each obligation individually in case only one timed out / is non-linear
                    for ob in &structured.obligations {
                        let single_query = format!(
                            "{}\n; Single Obligation: {}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
                            structured.preamble, ob.id, ob.smt_expr
                        );
                        let outcome = match run_z3_query(&sealed_solver.sealed_path, &single_query)
                        {
                            Ok(Z3Result::Unsat) => ObligationOutcome::Proved,
                            Ok(Z3Result::Sat(ob_ce)) => ObligationOutcome::Failed {
                                counter_example: ob_ce,
                            },
                            Ok(Z3Result::Unknown(r)) => ObligationOutcome::Unknown(r),
                            Err(err) => {
                                ObligationOutcome::Unknown(format!("solver error: {err}"))
                            }
                        };
                        reports.push(ObligationReport {
                            id: ob.id.clone(),
                            kind: ob.kind.clone(),
                            description: ob.description.clone(),
                            outcome,
                        });
                    }
                    if !sealed_solver.verify_post_integrity() {
                        return (
                            SmtResult::Unknown(
                                "TOCTOU integrity check failed: sealed solver binary modified during verification".into(),
                            ),
                            reports,
                        );
                    }
                    return (SmtResult::Unknown(reason), reports);
                }
                Err(_) => {
                    // Fall through to internal solver on invocation error
                }
            }
        }
    }

    // Internal symbolic fallback (when Z3 is not installed or invocation errored)
    let ctx = internal_solver::SolverContext::from_module(module);
    let result = internal_solver::verify_with_internal_solver_context(func, Some(&ctx));
    let reports = build_internal_solver_obligations(func, module, &ctx, &result);
    (result, reports)
}

fn build_internal_solver_obligations(
    func: &FunctionDecl,
    module: &Module,
    ctx: &internal_solver::SolverContext,
    result: &SmtResult,
) -> Vec<ObligationReport> {
    let return_invariants = collect_return_invariants(func, module);
    if func.ensures.is_empty() && return_invariants.is_empty() {
        return Vec::new();
    }

    let mut entries: Vec<(String, ObligationKind, String, &axiom_ast::Expr)> =
        Vec::with_capacity(func.ensures.len() + return_invariants.len());
    for (idx, ens) in func.ensures.iter().enumerate() {
        entries.push((
            format!("{}::ensures_{idx}", func.name),
            ObligationKind::EnsuresClause(idx),
            format!("ensures clause #{idx}"),
            ens,
        ));
    }
    for (idx, (rec_name, inv)) in return_invariants.iter().enumerate() {
        entries.push((
            format!("{}::inv_{rec_name}_{idx}", func.name),
            ObligationKind::TypeInvariant(rec_name.clone()),
            format!("return record `{rec_name}` invariant #{idx} holds"),
            inv,
        ));
    }

    match result {
        SmtResult::Sampled { .. } => entries
            .into_iter()
            .map(|(id, kind, description, _)| ObligationReport {
                id,
                kind,
                description,
                outcome: ObligationOutcome::Skipped(
                    "heuristic grid sampling only; install Z3 for formal proof".into(),
                ),
            })
            .collect(),
        SmtResult::CounterExample(_) => entries
            .into_iter()
            .map(|(id, kind, description, clause)| {
                let outcome = match internal_solver::verify_single_postcondition_with_context(
                    func,
                    clause,
                    Some(ctx),
                ) {
                    SmtResult::CounterExample(ob_ce) => ObligationOutcome::Failed {
                        counter_example: ob_ce,
                    },
                    SmtResult::Sampled { .. } => ObligationOutcome::Skipped(
                        "no counterexample found in sampled grid; install Z3 for formal proof"
                            .into(),
                    ),
                    SmtResult::Skipped(reason) => ObligationOutcome::Skipped(reason),
                    SmtResult::Unknown(reason) => ObligationOutcome::Unknown(reason),
                    _ => ObligationOutcome::Unknown("unexpected internal solver result".into()),
                };
                ObligationReport {
                    id,
                    kind,
                    description,
                    outcome,
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}
