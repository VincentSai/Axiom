//! Per-obligation verification reporting with fast-path batching.

use axiom_ast::{capability::ModuleCapabilityMap, FunctionDecl, Module};
use serde::{Deserialize, Serialize};

use crate::falsification::{check_contract_strength_with_solver, FalsificationReport};
use crate::internal_solver;
use crate::smtlib2::{
    collect_return_invariants, generate_bounded_seq_precondition_witness_queries,
    generate_bounded_seq_refutation_queries, generate_precondition_check_smtlib2,
    generate_structured_requires_well_formedness_smtlib2, generate_structured_smtlib2_with_module,
    has_input_constraints, is_uncontracted_ghost_helper, return_type_invariant_record_name,
    weaken_query_to_qf_premises, GeneratedObligation, StructuredSmtQuery,
};
use crate::z3_solver::{
    find_z3_executable, run_z3_query, SealedSolverBinary, Z3PersistentWorker, Z3Result,
};
use crate::{CounterExample, SmtResult};

/// Category of an individual formal proof obligation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObligationKind {
    RequiresWellFormedness,
    PreconditionSatisfiability,
    DivByZero,
    Overflow,
    IndexOutOfBounds,
    DecimalScale,
    EnsuresClause(usize),
    TypeInvariant(String),
}

/// Outcome of verifying a single proof obligation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ObligationOutcome {
    Proved,
    Failed {
        #[serde(flatten)]
        counter_example: CounterExample,
    },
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
    check_with_capabilities(func, module, &ModuleCapabilityMap::from_module(module))
}

fn check_with_capabilities(
    func: &FunctionDecl,
    module: &Module,
    cap_map: &ModuleCapabilityMap,
) -> Option<String> {
    // A caller can supply a function from a different revision with the
    // same name. Never apply this snapshot's capability summary to it.
    let mut declarations = module.functions.iter().filter(|f| f.name == func.name);
    if !declarations
        .next()
        .is_some_and(|f| std::ptr::eq(f, func) || f == func)
        || declarations.next().is_some()
    {
        return Some(format!(
            "function {} does not uniquely match the module snapshot",
            func.name
        ));
    }
    let Some(summary) = cap_map.get(&func.name) else {
        return Some(format!("missing capability analysis for {}", func.name));
    };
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

        return verify_function_with_obligations_runner(
            func,
            module,
            &sealed_solver,
            &mut |q| run_z3_query(&sealed_solver.sealed_path, q),
            true,
        );
    }

    verify_internal(func, module)
}

fn verify_internal(func: &FunctionDecl, module: &Module) -> (SmtResult, Vec<ObligationReport>) {
    // Internal symbolic fallback (when Z3 is not installed)
    let ctx = internal_solver::SolverContext::from_module(module);
    let result = internal_solver::verify_with_internal_solver_context(func, Some(&ctx));
    let reports = build_internal_solver_obligations(func, module, &ctx, &result);
    (result, reports)
}

pub(crate) fn verify_function_with_obligations_using_solver(
    func: &FunctionDecl,
    module: &Module,
    sealed_solver: &SealedSolverBinary,
    worker: &mut Z3PersistentWorker,
    capabilities: &ModuleCapabilityMap,
    verify_integrity: bool,
    typed: Option<&axiom_ast::TypedModule>,
) -> (SmtResult, Vec<ObligationReport>) {
    if is_uncontracted_ghost_helper(func, module) {
        return (
            SmtResult::Skipped("ghost helper function has no standalone contract".into()),
            Vec::new(),
        );
    }
    if let Some(skip_reason) = check_with_capabilities(func, module, capabilities) {
        return (SmtResult::Skipped(skip_reason), Vec::new());
    }

    verify_resolved(
        func,
        module,
        sealed_solver,
        &mut |q| worker.run_query(q),
        verify_integrity,
        typed,
    )
}

type BatchVerificationEntry = (
    String,
    SmtResult,
    Vec<ObligationReport>,
    Option<FalsificationReport>,
);

/// Batch verifies multiple functions in parallel while sharing a single sealed Z3 binary
/// and reusing persistent interactive Z3 worker processes across functions (and mutants).
///
/// Seals Z3 once before verification, runs up to `available_parallelism().min(4)` worker threads,
/// and verifies post-execution solver integrity once after all workers complete. If integrity
/// verification fails, every `Proved` result in the batch is downgraded to `SmtResult::Unknown`.
/// Returns results in the exact input order of `functions`.
pub fn verify_module_with_obligations(
    module: &Module,
    functions: &[&FunctionDecl],
    check_strength: bool,
    max_mutants: usize,
) -> Vec<BatchVerificationEntry> {
    if functions.is_empty() {
        return Vec::new();
    }

    VerificationBatch::prepare().verify(module, functions, check_strength, max_mutants)
}

/// A single-use batch. Editors can check provenance before choosing work,
/// without a second hash of the original binary or a second solver lookup.
pub struct VerificationBatch(Result<Option<SealedSolverBinary>, String>);

impl VerificationBatch {
    pub fn prepare() -> Self {
        Self(
            find_z3_executable()
                .as_deref()
                .map(SealedSolverBinary::seal_from_path)
                .transpose(),
        )
    }

    pub fn identity(&self) -> Option<crate::SolverIdentity> {
        let sealed = self.0.as_ref().ok()?.as_ref()?;
        Some(crate::SolverIdentity {
            backend: "Microsoft Z3 (SMT-LIB2)".into(),
            path: Some(sealed.source_path.to_string_lossy().into_owned()),
            version: sealed.version.clone(),
            sha256: Some(sealed.sha256.clone()),
            available: true,
        })
    }

    pub fn verify(
        self,
        module: &Module,
        functions: &[&FunctionDecl],
        check_strength: bool,
        max_mutants: usize,
    ) -> Vec<BatchVerificationEntry> {
        self.verify_typed(
            &axiom_ast::TypedModule::resolve(module),
            functions,
            check_strength,
            max_mutants,
        )
    }

    pub fn verify_typed(
        self,
        typed: &axiom_ast::TypedModule,
        functions: &[&FunctionDecl],
        check_strength: bool,
        max_mutants: usize,
    ) -> Vec<BatchVerificationEntry> {
        let module = typed.module();
        if functions.is_empty() {
            return Vec::new();
        }
        let sealed_solver = match self.0 {
            Ok(solver) => solver,
            Err(e) => {
                let msg = format!("failed to seal solver binary: {e}");
                return functions
                    .iter()
                    .map(|f| {
                        let fals = if check_strength {
                            Some(FalsificationReport {
                                status: crate::falsification::FalsificationStatus::Skipped,
                                mutants_tested: 0,
                                mutants_killed: 0,
                                mutants_equivalent: 0,
                                mutants_total_generated: 0,
                                surviving_mutants: Vec::new(),
                                summary: msg.clone(),
                            })
                        } else {
                            None
                        };
                        (
                            f.name.clone(),
                            SmtResult::Unknown(msg.clone()),
                            Vec::new(),
                            fals,
                        )
                    })
                    .collect();
            }
        };

        // This borrow cannot outlive the immutable module snapshot or flow into a mutant.
        let capabilities = &ModuleCapabilityMap::from_module(module);
        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(4)
            .min(functions.len());

        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let results_mutex: std::sync::Mutex<Vec<Option<BatchVerificationEntry>>> =
            std::sync::Mutex::new(vec![None; functions.len()]);

        std::thread::scope(|s| {
            for _ in 0..worker_count {
                let next_idx = &next_idx;
                let results_mutex = &results_mutex;
                let sealed_ref = sealed_solver.as_ref();
                s.spawn(move || {
                    let mut persistent_worker = sealed_ref.and_then(|sealed| {
                        Z3PersistentWorker::spawn(&sealed.sealed_path, 10000).ok()
                    });

                    loop {
                        let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if idx >= functions.len() {
                            break;
                        }
                        let func = functions[idx];

                        let (res, obs, fals) = match (sealed_ref, persistent_worker.as_mut()) {
                            (Some(sealed), Some(worker)) => {
                                let (r, o) = verify_function_with_obligations_using_solver(
                                    func,
                                    module,
                                    sealed,
                                    worker,
                                    capabilities,
                                    false,
                                    Some(typed),
                                );
                                let f = if check_strength {
                                    Some(check_contract_strength_with_solver(
                                        func,
                                        module,
                                        max_mutants,
                                        capabilities,
                                        sealed,
                                        worker,
                                    ))
                                } else {
                                    None
                                };
                                (r, o, f)
                            }
                            (Some(_), None) => (
                                SmtResult::Unknown("failed to start sealed Z3 worker".into()),
                                Vec::new(),
                                None,
                            ),
                            (None, _) => {
                                let (r, o) = if is_uncontracted_ghost_helper(func, module) {
                                    (
                                        SmtResult::Skipped(
                                            "ghost helper function has no standalone contract"
                                                .into(),
                                        ),
                                        Vec::new(),
                                    )
                                } else if let Some(reason) =
                                    check_with_capabilities(func, module, capabilities)
                                {
                                    (SmtResult::Skipped(reason), Vec::new())
                                } else {
                                    verify_internal(func, module)
                                };
                                let f = check_strength.then(|| {
                                    crate::falsification::check_contract_strength_impl(
                                        func,
                                        module,
                                        max_mutants,
                                        capabilities,
                                        None,
                                    )
                                });
                                (r, o, f)
                            }
                        };

                        if let Ok(mut guard) = results_mutex.lock() {
                            guard[idx] = Some((func.name.clone(), res, obs, fals));
                        }
                    }
                });
            }
        });

        let mut out: Vec<BatchVerificationEntry> = results_mutex
            .into_inner()
            .unwrap_or_else(|e| e.into_inner())
            .into_iter()
            .enumerate()
            .map(|(idx, slot)| {
                slot.unwrap_or_else(|| {
                    (
                        functions[idx].name.clone(),
                        SmtResult::Unknown("batch worker did not produce a result".into()),
                        Vec::new(),
                        None,
                    )
                })
            })
            .collect();

        if let Some(ref sealed) = sealed_solver {
            if !sealed.verify_post_integrity() {
                let reason =
                "TOCTOU integrity check failed: sealed solver binary modified during verification";
                for (_, res, obs, _) in &mut out {
                    if matches!(res, SmtResult::Proved { .. }) {
                        *res = SmtResult::Unknown(reason.into());
                    }
                    for ob in obs {
                        if ob.outcome == ObligationOutcome::Proved {
                            ob.outcome = ObligationOutcome::Unknown(reason.into());
                        }
                    }
                }
            }
        }

        out
    }
}

fn check_precondition_vacuity_with_runner(
    func: &FunctionDecl,
    module: &Module,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
) -> Result<(), SmtResult> {
    let vacuity_query = match generate_precondition_check_smtlib2(func, Some(module)) {
        Ok(q) if !q.is_empty() => q,
        Ok(_) => return Ok(()),
        Err(err) => {
            return Err(SmtResult::Unknown(format!(
                "Failed to generate precondition check query for `{}`: {}. Aborting to prevent vacuous proof.",
                func.name, err
            )));
        }
    };

    match run_query(&vacuity_query) {
        Ok(Z3Result::Sat(_)) => Ok(()),
        Ok(Z3Result::Unsat) => Err(SmtResult::VacuousContract {
            reason: format!(
                "Preconditions of function `{}` are logically unsatisfiable (unsat). This creates a vacuous proof where arbitrary implementations would trivially pass.",
                func.name
            ),
        }),
        Ok(Z3Result::Unknown(reason)) => {
            // Witness-only ground bounded-Seq fallback: ONLY Sat(_) may prove non-vacuity.
            if let Ok(witness_queries) =
                generate_bounded_seq_precondition_witness_queries(func, Some(module), 2)
            {
                for witness_query in witness_queries {
                    if let Ok(Z3Result::Sat(_)) = run_query(&witness_query) {
                        return Ok(());
                    }
                }
            }
            Err(SmtResult::Unknown(format!(
                "Precondition satisfiability for `{}` is unknown ({}). Aborting to prevent vacuous proof.",
                func.name, reason
            )))
        }
        Err(err) => {
            if err.contains("timed out") {
                if let Ok(witness_queries) =
                    generate_bounded_seq_precondition_witness_queries(func, Some(module), 2)
                {
                    for witness_query in witness_queries {
                        if let Ok(Z3Result::Sat(_)) = run_query(&witness_query) {
                            return Ok(());
                        }
                    }
                }
            }
            Err(SmtResult::Unknown(format!(
                "Vacuity check solver error for `{}`: {}. Aborting to prevent vacuous proof.",
                func.name, err
            )))
        }
    }
}

/// Verifies precondition well-formedness using the fast combined query,
/// falling back to isolated per-obligation checks and a soundness-preserving
/// quantifier-free-premise strengthening when Z3 returns `Unknown`.
pub fn check_requires_well_formedness_with_runner(
    func: &FunctionDecl,
    module: Option<&Module>,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
) -> Result<Option<Z3Result>, String> {
    let Some(wf_structured) = generate_structured_requires_well_formedness_smtlib2(func, module)?
    else {
        return Ok(None);
    };

    match run_query(&wf_structured.combined_query)? {
        Z3Result::Unsat => Ok(Some(Z3Result::Unsat)),
        Z3Result::Sat(ce) => Ok(Some(Z3Result::Sat(ce))),
        Z3Result::Unknown(_) => {
            for wf_ob in &wf_structured.obligations {
                let single_query = format!(
                    "{}\n; Single WF Obligation: {}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
                    wf_structured.preamble, wf_ob.id, wf_ob.smt_expr
                );
                match run_query(&single_query)? {
                    Z3Result::Unsat => {}
                    Z3Result::Sat(ce) => return Ok(Some(Z3Result::Sat(ce))),
                    Z3Result::Unknown(r) => {
                        if let Some(qf_query) =
                            weaken_query_to_qf_premises(&wf_structured.preamble, &wf_ob.smt_expr)
                        {
                            if matches!(run_query(&qf_query), Ok(Z3Result::Unsat)) {
                                continue;
                            }
                        }
                        return Ok(Some(Z3Result::Unknown(r)));
                    }
                }
            }
            Ok(Some(Z3Result::Unsat))
        }
    }
}

/// Restricted queries may only provide counterexamples. Keep their models
/// separate for the per-obligation pass. A proof always requires the full query.
pub(crate) fn query_with_match_witnesses(
    structured: &StructuredSmtQuery,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
) -> (
    Result<Z3Result, String>,
    std::collections::HashMap<String, CounterExample>,
) {
    let mut witnesses = std::collections::HashMap::new();
    let mut first = None;
    if !structured.seq_witness_paths.is_empty() {
        for ob in &structured.obligations {
            if !matches!(ob.kind, ObligationKind::EnsuresClause(_)) {
                continue;
            }
            for path in &structured.seq_witness_paths {
                let q = format!(
                    "{}\n(assert {path})\n(assert (not {}))\n(check-sat)\n(get-model)\n",
                    structured.preamble, ob.smt_expr
                );
                match run_query(&q) {
                    Ok(Z3Result::Sat(ce)) => {
                        first.get_or_insert_with(|| ce.clone());
                        witnesses.insert(ob.id.clone(), ce);
                        break;
                    }
                    Ok(Z3Result::Unsat | Z3Result::Unknown(_)) => {}
                    Err(err) => return (Err(err), witnesses),
                }
            }
        }
    }
    let result = match first {
        Some(ce) => Ok(Z3Result::Sat(ce)),
        None => run_query(&structured.combined_query),
    };
    (result, witnesses)
}

fn verify_function_with_obligations_runner(
    func: &FunctionDecl,
    module: &Module,
    sealed_solver: &SealedSolverBinary,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
    verify_integrity: bool,
) -> (SmtResult, Vec<ObligationReport>) {
    verify_resolved(
        func,
        module,
        sealed_solver,
        run_query,
        verify_integrity,
        None,
    )
}

fn verify_resolved(
    func: &FunctionDecl,
    module: &Module,
    sealed_solver: &SealedSolverBinary,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
    verify_integrity: bool,
    typed: Option<&axiom_ast::TypedModule>,
) -> (SmtResult, Vec<ObligationReport>) {
    let run_query = &mut |query: &str| -> Result<Z3Result, String> {
        match run_query(query)? {
            Z3Result::Sat(ce) => Ok(Z3Result::Sat(ce.with_types(func, Some(module)))),
            result => Ok(result),
        }
    };
    let query = match typed {
        Some(t) => crate::smtlib2::generate_typed_smtlib2(func, t),
        None => generate_structured_smtlib2_with_module(func, Some(module)),
    };
    let structured = match query {
        Ok(structured) => structured,
        Err(err) => {
            return (
                SmtResult::Skipped(format!("SMT encoding unsupported: {err}")),
                Vec::new(),
            );
        }
    };

    let mut reports = Vec::new();

    // 1. Precondition Well-Formedness Check
    match check_requires_well_formedness_with_runner(func, Some(module), run_query) {
        Ok(Some(res)) => {
            let wf_id = format!("{}::requires_wf", func.name);
            match res {
                Z3Result::Unsat => {
                    reports.push(ObligationReport {
                        id: wf_id,
                        kind: ObligationKind::RequiresWellFormedness,
                        description: "preconditions are well-formed".into(),
                        outcome: ObligationOutcome::Proved,
                    });
                }
                Z3Result::Sat(ce) => {
                    reports.push(ObligationReport {
                        id: wf_id,
                        kind: ObligationKind::RequiresWellFormedness,
                        description:
                            "preconditions are ill-formed (unsafe operation or invalid call argument)"
                                .into(),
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
                Z3Result::Unknown(reason) => {
                    reports.push(ObligationReport {
                        id: wf_id,
                        kind: ObligationKind::RequiresWellFormedness,
                        description: "preconditions well-formedness check".into(),
                        outcome: ObligationOutcome::Unknown(reason.clone()),
                    });
                    return (SmtResult::Unknown(reason), reports);
                }
            }
        }
        Ok(None) => {}
        Err(e) => {
            let msg = format!("well-formedness check solver error: {e}");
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
    if has_input_constraints(func, module) {
        let vac_id = format!("{}::requires_sat", func.name);
        match check_precondition_vacuity_with_runner(func, module, run_query) {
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
    let (result, mut witnesses) = query_with_match_witnesses(&structured, run_query);
    match result {
        Ok(Z3Result::Unsat) => {
            if verify_integrity && !sealed_solver.verify_post_integrity() {
                return (
                    SmtResult::Unknown(
                        "TOCTOU integrity check failed: sealed solver binary modified during verification"
                            .into(),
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
            (
                SmtResult::Proved {
                    solver: "Microsoft Z3 (SMT-LIB2)".into(),
                    solver_path: Some(sealed_solver.source_path.to_string_lossy().to_string()),
                    solver_sha256: Some(sealed_solver.sha256.clone()),
                    version: sealed_solver.version.clone(),
                    obligations_checked: num_obligations,
                },
                reports,
            )
        }
        Ok(Z3Result::Sat(ce)) => {
            // Slow path: isolate which obligation(s) failed vs passed
            for ob in &structured.obligations {
                let single_query = format!(
                    "{}\n; Single Obligation: {}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
                    structured.preamble, ob.id, ob.smt_expr
                );
                let isolated = match witnesses.remove(&ob.id) {
                    Some(model) => Ok(Z3Result::Sat(model)),
                    None => run_query(&single_query),
                };
                let outcome = match isolated {
                    Ok(Z3Result::Unsat) => ObligationOutcome::Proved,
                    Ok(Z3Result::Sat(ob_ce)) => ObligationOutcome::Failed {
                        counter_example: ob_ce,
                    },
                    Ok(Z3Result::Unknown(reason)) => {
                        if let Some(ob_ce) =
                            try_refute_bounded_seq(func, module, &structured, ob, run_query)
                        {
                            ObligationOutcome::Failed {
                                counter_example: ob_ce,
                            }
                        } else {
                            ObligationOutcome::Unknown(reason)
                        }
                    }
                    Err(err) => ObligationOutcome::Unknown(format!("solver error: {err}")),
                };
                reports.push(ObligationReport {
                    id: ob.id.clone(),
                    kind: ob.kind.clone(),
                    description: ob.description.clone(),
                    outcome,
                });
            }
            if verify_integrity && !sealed_solver.verify_post_integrity() {
                return (
                    SmtResult::Unknown(
                        "TOCTOU integrity check failed: sealed solver binary modified during verification"
                            .into(),
                    ),
                    reports,
                );
            }
            // The diagnostic names the first concrete failing obligation.
            // Its isolated model may differ from the aggregate SAT model.
            let representative = reports
                .iter()
                .find_map(|r| match &r.outcome {
                    ObligationOutcome::Failed { counter_example } => Some(counter_example.clone()),
                    _ => None,
                })
                .unwrap_or(ce);
            (SmtResult::CounterExample(representative), reports)
        }
        Ok(Z3Result::Unknown(reason)) => {
            // Slow path: try each obligation individually in case only one timed out / is non-linear
            for ob in &structured.obligations {
                let single_query = format!(
                    "{}\n; Single Obligation: {}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
                    structured.preamble, ob.id, ob.smt_expr
                );
                let outcome = match run_query(&single_query) {
                    Ok(Z3Result::Unsat) => ObligationOutcome::Proved,
                    Ok(Z3Result::Sat(ob_ce)) => ObligationOutcome::Failed {
                        counter_example: ob_ce,
                    },
                    Ok(Z3Result::Unknown(r)) => {
                        if let Some(qf_query) =
                            weaken_query_to_qf_premises(&structured.preamble, &ob.smt_expr)
                        {
                            if matches!(run_query(&qf_query), Ok(Z3Result::Unsat)) {
                                reports.push(ObligationReport {
                                    id: ob.id.clone(),
                                    kind: ob.kind.clone(),
                                    description: ob.description.clone(),
                                    outcome: ObligationOutcome::Proved,
                                });
                                continue;
                            }
                        }
                        if let Some(ob_ce) =
                            try_refute_bounded_seq(func, module, &structured, ob, run_query)
                        {
                            ObligationOutcome::Failed {
                                counter_example: ob_ce,
                            }
                        } else {
                            ObligationOutcome::Unknown(r)
                        }
                    }
                    Err(err) => {
                        if let Some(ob_ce) =
                            try_refute_bounded_seq(func, module, &structured, ob, run_query)
                        {
                            ObligationOutcome::Failed {
                                counter_example: ob_ce,
                            }
                        } else {
                            ObligationOutcome::Unknown(format!("solver error: {err}"))
                        }
                    }
                };
                reports.push(ObligationReport {
                    id: ob.id.clone(),
                    kind: ob.kind.clone(),
                    description: ob.description.clone(),
                    outcome,
                });
            }
            if verify_integrity && !sealed_solver.verify_post_integrity() {
                return (
                    SmtResult::Unknown(
                        "TOCTOU integrity check failed: sealed solver binary modified during verification"
                            .into(),
                    ),
                    reports,
                );
            }
            if let Some(ObligationOutcome::Failed { counter_example }) = reports
                .iter()
                .map(|r| &r.outcome)
                .find(|o| matches!(o, ObligationOutcome::Failed { .. }))
            {
                return (SmtResult::CounterExample(counter_example.clone()), reports);
            }
            if !structured.obligations.is_empty()
                && reports
                    .iter()
                    .all(|r| r.outcome == ObligationOutcome::Proved)
            {
                return (
                    SmtResult::Proved {
                        solver: "Microsoft Z3 (SMT-LIB2)".into(),
                        solver_path: Some(sealed_solver.source_path.to_string_lossy().to_string()),
                        solver_sha256: Some(sealed_solver.sha256.clone()),
                        version: sealed_solver.version.clone(),
                        obligations_checked: num_obligations,
                    },
                    reports,
                );
            }
            (SmtResult::Unknown(reason), reports)
        }
        Err(err) => {
            let msg = format!("Z3 solver error: {err}");
            for ob in structured.obligations {
                reports.push(ObligationReport {
                    id: ob.id,
                    kind: ob.kind,
                    description: ob.description,
                    outcome: ObligationOutcome::Unknown(msg.clone()),
                });
            }
            (SmtResult::Unknown(msg), reports)
        }
    }
}

fn try_refute_bounded_seq(
    func: &FunctionDecl,
    module: &Module,
    structured: &StructuredSmtQuery,
    ob: &GeneratedObligation,
    run_query: &mut dyn FnMut(&str) -> Result<Z3Result, String>,
) -> Option<CounterExample> {
    if structured.seq_param_names.is_empty() {
        return None;
    }
    for bound in [0usize, 1, 2] {
        let mut bound_asserts = String::new();
        for p in &structured.seq_param_names {
            bound_asserts.push_str(&format!("(assert (<= (seq.len {p}) {bound}))\n"));
        }
        let bounded_query = format!(
            "{}\n; Refutation-only bounded-Seq witness fallback (len <= {bound}) for {}\n{bound_asserts}(assert (not {}))\n\n(check-sat)\n(get-model)\n",
            structured.preamble, ob.id, ob.smt_expr
        );
        if let Ok(Z3Result::Sat(ob_ce)) = run_query(&bounded_query) {
            return Some(ob_ce);
        }
    }
    if let Ok(queries) = generate_bounded_seq_refutation_queries(
        func,
        Some(module),
        structured,
        &ob.id,
        &ob.smt_expr,
        2,
    ) {
        for q in queries {
            if let Ok(Z3Result::Sat(ob_ce)) = run_query(&q) {
                return Some(ob_ce);
            }
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_ast::{BinaryOperator, Expr, FunctionParam, Literal, Type, TypeDef, VariantDef};
    use std::path::PathBuf;

    fn dummy_sealed_solver() -> SealedSolverBinary {
        SealedSolverBinary {
            source_path: PathBuf::from("fake-z3"),
            sealed_path: PathBuf::from("fake-z3"),
            sha256: "0".repeat(64),
            version: "test".into(),
        }
    }

    fn simple_contracted_fn() -> FunctionDecl {
        FunctionDecl {
            name: "id_pos".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![Expr::BinaryOp {
                left: Box::new(Expr::Ident("result".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("x".into())),
            }],
            body: Expr::Ident("x".into()),
            is_ghost: false,
        }
    }

    #[test]
    fn z3_execution_error_fails_closed_as_unknown_never_sampled() {
        let func = simple_contracted_fn();
        let module = Module {
            types: vec![],
            functions: vec![func.clone()],
            effects: vec![],
        };
        let sealed = dummy_sealed_solver();
        let (res, obs) = verify_function_with_obligations_runner(
            &func,
            &module,
            &sealed,
            &mut |_q| Err("simulated crash: stderr=segfault timeout=10s".into()),
            false,
        );
        match res {
            SmtResult::Unknown(ref msg) => {
                assert!(
                    msg.contains("Z3 solver error:"),
                    "expected `Z3 solver error:` prefix, got: {msg}"
                );
                assert!(
                    msg.contains("stderr=segfault"),
                    "expected stderr diagnostics preserved, got: {msg}"
                );
            }
            other => panic!("expected SmtResult::Unknown on Z3 error, got: {other:?}"),
        }
        assert!(
            !obs.is_empty(),
            "expected obligation reports to be populated on Z3 error"
        );
        for ob in obs {
            match ob.outcome {
                ObligationOutcome::Unknown(ref msg) => {
                    assert!(
                        msg.contains("Z3 solver error:"),
                        "expected obligation Unknown to preserve error, got: {msg}"
                    );
                }
                other => panic!("expected ObligationOutcome::Unknown, got: {other:?}"),
            }
        }
    }

    #[test]
    fn unsupported_smt_encoding_fails_closed_as_skipped_never_sampled() {
        let rec_enum = TypeDef::Enum {
            name: "Nat".into(),
            variants: vec![
                VariantDef {
                    name: "Zero".into(),
                    fields: vec![],
                },
                VariantDef {
                    name: "Succ".into(),
                    fields: vec![axiom_ast::FieldDef {
                        name: "prev".into(),
                        ty: Type::Custom("Nat".into()),
                    }],
                },
            ],
        };
        let func = FunctionDecl {
            name: "id_nat".into(),
            params: vec![FunctionParam {
                name: "n".into(),
                ty: Type::Custom("Nat".into()),
            }],
            return_type: Type::Custom("Nat".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![Expr::BinaryOp {
                left: Box::new(Expr::Ident("result".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("n".into())),
            }],
            body: Expr::Ident("n".into()),
            is_ghost: false,
        };
        let module = Module {
            types: vec![rec_enum],
            functions: vec![func.clone()],
            effects: vec![],
        };
        let sealed = dummy_sealed_solver();
        let (res, obs) = verify_function_with_obligations_runner(
            &func,
            &module,
            &sealed,
            &mut |_q| panic!("solver must not be called when SMT encoding fails"),
            false,
        );
        match res {
            SmtResult::Skipped(ref msg) => {
                assert!(
                    msg.contains("SMT encoding unsupported:"),
                    "expected `SMT encoding unsupported:` prefix, got: {msg}"
                );
            }
            other => panic!("expected SmtResult::Skipped on encoding error, got: {other:?}"),
        }
        assert!(obs.is_empty());

        if find_z3_executable().is_some() {
            let direct = crate::verify_function_in_module(&func, &module);
            assert!(
                matches!(direct, SmtResult::Skipped(ref m) if m.contains("SMT encoding unsupported:")),
                "verify_function_in_module must return Skipped with Z3 installed, got: {direct:?}"
            );
            let batch = crate::verify_module(&module);
            let batch_res = batch
                .get("id_nat")
                .expect("missing id_nat in verify_module");
            assert!(
                matches!(batch_res, SmtResult::Skipped(ref m) if m.contains("SMT encoding unsupported:")),
                "verify_module must return Skipped with Z3 installed, got: {batch_res:?}"
            );
        }
    }

    #[test]
    fn verify_module_delegates_to_batch_verifier() {
        let f1 = simple_contracted_fn();
        let mut f2 = simple_contracted_fn();
        f2.name = "id_pos_2".into();
        f2.ensures = vec![Expr::BinaryOp {
            left: Box::new(Expr::Ident("result".into())),
            op: BinaryOperator::Equal,
            right: Box::new(Expr::Literal(Literal::Int(42))),
        }];
        let module = Module {
            types: vec![],
            functions: vec![f1, f2],
            effects: vec![],
        };
        let results = crate::verify_module(&module);
        assert_eq!(results.len(), 2);
        if find_z3_executable().is_some() {
            assert!(results["id_pos"].is_proved());
            assert!(matches!(results["id_pos_2"], SmtResult::CounterExample(_)));
        }
    }

    #[test]
    fn isolated_all_proved_promotes_combined_unknown_to_proved() {
        let func = simple_contracted_fn();
        let module = Module {
            types: vec![],
            functions: vec![func.clone()],
            effects: vec![],
        };
        let sealed = dummy_sealed_solver();
        let structured = generate_structured_smtlib2_with_module(&func, Some(&module))
            .expect("structured query");
        assert!(!structured.obligations.is_empty());

        let (res, obs) = verify_function_with_obligations_runner(
            &func,
            &module,
            &sealed,
            &mut |q| {
                if q.contains("; Precondition") {
                    Ok(Z3Result::Sat(CounterExample::new()))
                } else if q.contains("; Single Obligation:") {
                    Ok(Z3Result::Unsat)
                } else if q.contains("; Goal:") {
                    Ok(Z3Result::Unknown("unknown".into()))
                } else {
                    Ok(Z3Result::Unsat)
                }
            },
            false,
        );
        assert!(
            matches!(
                res,
                SmtResult::Proved {
                    obligations_checked,
                    ..
                } if obligations_checked == structured.obligations.len()
            ),
            "expected Proved when every isolated obligation returns Unsat, got: {res:?}, obs={obs:?}"
        );

        let mut single_calls = 0usize;
        let (neg_res, neg_obs) = verify_function_with_obligations_runner(
            &func,
            &module,
            &sealed,
            &mut |q| {
                if q.contains("; Precondition") {
                    Ok(Z3Result::Sat(CounterExample::new()))
                } else if q.contains("; Single Obligation:") {
                    single_calls += 1;
                    if single_calls == 1 {
                        Ok(Z3Result::Unknown("timeout".into()))
                    } else {
                        Ok(Z3Result::Unsat)
                    }
                } else if q.contains("; Goal:") {
                    Ok(Z3Result::Unknown("unknown".into()))
                } else {
                    Ok(Z3Result::Unsat)
                }
            },
            false,
        );
        assert!(
            matches!(neg_res, SmtResult::Unknown(_)),
            "expected Unknown when at least one isolated obligation stays Unknown, got: {neg_res:?}, obs={neg_obs:?}"
        );
    }
}
