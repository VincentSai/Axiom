//! SMT-LIB2 & Z3 Formal Verification Engine for Axiom.
//!
//! Provides two verification pathways:
//!   1. First-order full domain SMT theorem proving via Microsoft Z3 (or any SMT-LIB2 solver).
//!   2. Built-in standalone symbolic interval and boundary grid verification.

pub mod cascade;
pub mod falsification;
pub mod internal_solver;
pub mod obligations;
pub mod process_supervisor;
pub mod smtlib2;
pub mod z3_solver;

use std::collections::HashMap;

use axiom_ast::{FunctionDecl, Module};
pub use falsification::{
    check_contract_strength, check_contract_strength_with_limit, FalsificationReport,
    FalsificationStatus, SurvivingMutant, DEFAULT_MAX_MUTANTS,
};
pub use obligations::{
    verify_function_with_obligations, verify_module_with_obligations, ObligationKind,
    ObligationOutcome, ObligationReport,
};
pub use process_supervisor::{
    execute_process_until_deadline, execute_supervised_command, ProcessExecutionOutput,
    ProcessSupervisor, TimeoutPolicy,
};
pub use smtlib2::{
    generate_bounded_seq_precondition_witness_queries,
    generate_bounded_seq_precondition_witness_smtlib2, generate_bounded_seq_refutation_queries,
    generate_precondition_check_smtlib2, generate_requires_well_formedness_smtlib2,
    generate_smtlib2, generate_smtlib2_and_obligations, generate_smtlib2_with_module,
    generate_smtlib2_with_module_and_obligations,
    generate_structured_requires_well_formedness_smtlib2, generate_structured_smtlib2_with_module,
    weaken_query_to_qf_premises, GeneratedObligation, StructuredSmtQuery,
};
pub use z3_solver::{
    compute_file_sha256, find_z3_executable, get_z3_version, resolve_solver_identity, run_z3_query,
    SealedSolverBinary, SolverIdentity, Z3PersistentWorker, Z3Result,
};

pub mod counterexample;
pub use counterexample::{CounterExample, ModelValue};

/// The solver backend that performed the verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverBackend {
    /// Microsoft Z3 SMT Solver (Full First-Order Mathematical Theorem Proved)
    Z3,
    /// Built-in Standalone Symbolic Engine
    InternalSymbolic,
}

/// The result of checking one function's contracts with strict evidence grading.
#[derive(Debug, Clone, PartialEq)]
pub enum SmtResult {
    /// Formula is proved globally by an external SMT solver (e.g. Microsoft Z3 Unsat).
    Proved {
        solver: String,
        solver_path: Option<String>,
        solver_sha256: Option<String>,
        version: String,
        obligations_checked: usize,
    },
    /// Verified only on a bounded discrete grid without counterexamples (heuristic test, NOT a theorem proof).
    Sampled { points_checked: usize },
    /// A concrete input satisfying preconditions violates a postcondition.
    CounterExample(CounterExample),
    /// Preconditions are logically unsatisfiable (unsat), creating a vacuous pseudo-proof.
    VacuousContract { reason: String },
    /// Verification could not be performed for the given function.
    Skipped(String),
    /// Solver returned unknown or timed out.
    Unknown(String),
}

impl SmtResult {
    /// Returns true if this function is strictly mathematically proved.
    pub fn is_proved(&self) -> bool {
        matches!(self, Self::Proved { .. })
    }

    /// Returns true if the contract was rejected due to vacuous (unsatisfiable) preconditions.
    pub fn is_vacuous(&self) -> bool {
        matches!(self, Self::VacuousContract { .. })
    }
}

/// Checks precondition satisfiability (vacuity prevention) using fail-closed policy.
///
/// If preconditions are unsatisfiable (unsat), returns `Err(SmtResult::VacuousContract)`.
/// If solver returns unknown or encounters an error, returns `Err(SmtResult::Unknown)`.
/// Only returns `Ok(())` if preconditions are proven satisfiable (`Sat`).
pub fn check_precondition_vacuity_fail_closed(
    z3_path: &std::path::Path,
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<(), SmtResult> {
    let vacuity_query = match generate_precondition_check_smtlib2(func, module) {
        Ok(q) if !q.is_empty() => q,
        Ok(_) => return Ok(()),
        Err(err) => {
            return Err(SmtResult::Unknown(format!(
                "Failed to generate precondition check query for `{}`: {}. Aborting to prevent vacuous proof.",
                func.name, err
            )));
        }
    };

    match run_z3_query(z3_path, &vacuity_query) {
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
                generate_bounded_seq_precondition_witness_queries(func, module, 2)
            {
                for witness_query in witness_queries {
                    if let Ok(Z3Result::Sat(_)) = run_z3_query(z3_path, &witness_query) {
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
                    generate_bounded_seq_precondition_witness_queries(func, module, 2)
                {
                    for witness_query in witness_queries {
                        if let Ok(Z3Result::Sat(_)) = run_z3_query(z3_path, &witness_query) {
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

/// Translates an Axiom function to standard SMT-LIB2 format.
pub fn to_smtlib2(func: &FunctionDecl) -> Result<String, String> {
    generate_smtlib2(func)
}

/// Verifies a single function in isolation without module context.
pub fn verify_function(func: &FunctionDecl) -> SmtResult {
    let dummy_module = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    verify_function_in_module(func, &dummy_module)
}

/// 判定一个函数是否包含在实数理论下不健全的浮点数契约 (Unsound Float Contract)。
///
/// 委托给统一的 `ModuleCapabilityMap` 进行权威判定。
pub fn function_has_unsound_float_contract(func: &FunctionDecl, module: Option<&Module>) -> bool {
    let has_return_invariant =
        module.is_some_and(|m| smtlib2::return_type_invariant_record_name(func, m).is_some());
    if !func.has_contracts() && !has_return_invariant {
        return false;
    }

    let dummy_module;
    let mod_ref = match module {
        Some(m) => m,
        None => {
            dummy_module = Module {
                types: vec![],
                functions: vec![func.clone()],
                effects: vec![],
            };
            &dummy_module
        }
    };

    let cap_map = axiom_ast::capability::ModuleCapabilityMap::from_module(mod_ref);
    cap_map.is_transitive_float_tainted(&func.name)
}

/// Verifies a function using full module context for record flattening and pure function calls.
pub fn verify_function_in_module(func: &FunctionDecl, module: &Module) -> SmtResult {
    if smtlib2::is_uncontracted_ghost_helper(func, module) {
        return SmtResult::Skipped("ghost helper function has no standalone contract".into());
    }
    if let Some(skip_reason) = obligations::check_verification_preconditions(func, module) {
        return SmtResult::Skipped(skip_reason);
    }

    if let Some(z3_path) = find_z3_executable() {
        // [Round 20 P1 Spec 3]: 构造只读内容寻址密封沙箱副本，彻底消除 TOCTOU
        let sealed_solver = match SealedSolverBinary::seal_from_path(&z3_path) {
            Ok(sealed) => sealed,
            Err(e) => return SmtResult::Unknown(format!("failed to seal solver binary: {e}")),
        };

        let structured = match generate_structured_smtlib2_with_module(func, Some(module)) {
            Ok(res) => res,
            Err(err) => {
                return SmtResult::Skipped(format!("SMT encoding unsupported: {err}"));
            }
        };

        // P0: Precondition Well-Formedness Check (Well-defined specification before assumption)
        match obligations::check_requires_well_formedness_with_runner(
            func,
            Some(module),
            &mut |q| run_z3_query(&sealed_solver.sealed_path, q),
        ) {
            Ok(Some(Z3Result::Sat(ce))) => {
                return SmtResult::CounterExample(ce.with_types(func, Some(module)))
            }
            Ok(Some(Z3Result::Unknown(reason))) => return SmtResult::Unknown(reason),
            Ok(Some(Z3Result::Unsat)) | Ok(None) => {}
            Err(e) => {
                return SmtResult::Unknown(format!("well-formedness check solver error: {e}"))
            }
        }

        // P0: Precondition Satisfiability Check (Vacuity Prevention)
        // 绑定密封沙箱副本执行
        if let Err(vacuity_err) =
            check_precondition_vacuity_fail_closed(&sealed_solver.sealed_path, func, Some(module))
        {
            return vacuity_err;
        }

        let num_obligations = structured.obligations.len();
        return match obligations::query_with_match_witnesses(&structured, &mut |q| {
            run_z3_query(&sealed_solver.sealed_path, q)
        })
        .0
        {
            Ok(Z3Result::Unsat) => {
                // 复核密封沙箱副本完整性
                if !sealed_solver.verify_post_integrity() {
                    SmtResult::Unknown(
                        "TOCTOU integrity check failed: sealed solver binary modified during verification"
                            .into(),
                    )
                } else {
                    SmtResult::Proved {
                        solver: "Microsoft Z3 (SMT-LIB2)".into(),
                        solver_path: Some(sealed_solver.source_path.to_string_lossy().to_string()),
                        solver_sha256: Some(sealed_solver.sha256),
                        version: sealed_solver.version,
                        obligations_checked: num_obligations,
                    }
                }
            }
            Ok(Z3Result::Sat(ce)) => SmtResult::CounterExample(ce.with_types(func, Some(module))),
            Ok(Z3Result::Unknown(reason)) => SmtResult::Unknown(reason),
            Err(err) => SmtResult::Unknown(format!("Z3 solver error: {err}")),
        };
    }

    let ctx = internal_solver::SolverContext::from_module(module);
    internal_solver::verify_with_internal_solver_context(func, Some(&ctx))
}

/// Verifies a function explicitly using the Z3 solver via SMT-LIB2 pipe.
pub fn verify_function_with_z3(func: &FunctionDecl) -> Result<SmtResult, String> {
    if function_has_unsound_float_contract(func, None) {
        return Ok(SmtResult::Skipped(
            "floating-point arithmetic is not verified soundly under real theory (IEEE-754 divergence prevented)".into(),
        ));
    }

    let z3_path = find_z3_executable().ok_or_else(|| {
        "Z3 executable not found in PATH or standard install directories".to_string()
    })?;

    // [Round 20 P1 Spec 3]: 构造只读内容寻址密封沙箱副本，彻底消除 TOCTOU
    let sealed_solver = SealedSolverBinary::seal_from_path(&z3_path)
        .map_err(|e| format!("failed to seal solver binary: {e}"))?;

    // P0: Precondition Well-Formedness Check (Well-defined specification before assumption)
    match obligations::check_requires_well_formedness_with_runner(func, None, &mut |q| {
        run_z3_query(&sealed_solver.sealed_path, q)
    }) {
        Ok(Some(Z3Result::Sat(ce))) => {
            return Ok(SmtResult::CounterExample(ce.with_types(func, None)))
        }
        Ok(Some(Z3Result::Unknown(reason))) => return Ok(SmtResult::Unknown(reason)),
        Ok(Some(Z3Result::Unsat)) | Ok(None) => {}
        Err(e) => {
            return Ok(SmtResult::Unknown(format!(
                "well-formedness check solver error: {e}"
            )))
        }
    }

    // P0: Precondition Satisfiability Check (Vacuity Prevention)
    if let Err(vacuity_err) =
        check_precondition_vacuity_fail_closed(&sealed_solver.sealed_path, func, None)
    {
        return Ok(vacuity_err);
    }

    let structured = generate_structured_smtlib2_with_module(func, None)?;
    let num_obligations = structured.obligations.len();

    match obligations::query_with_match_witnesses(&structured, &mut |q| {
        run_z3_query(&sealed_solver.sealed_path, q)
    })
    .0?
    {
        Z3Result::Unsat => {
            if !sealed_solver.verify_post_integrity() {
                return Ok(SmtResult::Unknown(
                    "TOCTOU integrity check failed: sealed solver binary modified during verification"
                        .into(),
                ));
            }
            Ok(SmtResult::Proved {
                solver: "Microsoft Z3 (SMT-LIB2)".into(),
                solver_path: Some(sealed_solver.source_path.to_string_lossy().to_string()),
                solver_sha256: Some(sealed_solver.sha256),
                version: sealed_solver.version,
                obligations_checked: num_obligations,
            })
        }
        Z3Result::Sat(ce) => Ok(SmtResult::CounterExample(ce.with_types(func, None))),
        Z3Result::Unknown(r) => Ok(SmtResult::Unknown(r)),
    }
}

/// Verify all functions in a module, keyed by function name, with full module context.
pub fn verify_module(module: &Module) -> HashMap<String, SmtResult> {
    let funcs: Vec<&FunctionDecl> = module.functions.iter().collect();
    verify_module_with_obligations(module, &funcs, false, 0)
        .into_iter()
        .map(|(name, result, _, _)| (name, result))
        .collect()
}
