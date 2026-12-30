//! Ephemeral editor diagnostics only. No receipts or publish gates use this cache.
use super::{diagnose_module_impl, DiagnosticReport, DiagnosticStatus};
use axiom_ast::{analysis::CallGraph, visit_expr, Expr, Module, TypeDef};
use axiom_smt::{obligations::VerificationBatch, SolverIdentity};
use std::collections::HashMap;

#[derive(Default)]
pub struct EditorDiagnostics {
    previous: Option<Snapshot>,
}

struct Snapshot {
    module: Module,
    profile: String,
    solver: SolverIdentity,
    reports: HashMap<String, DiagnosticReport>,
}

impl EditorDiagnostics {
    /// Returns reports in source order and the number of functions actually
    /// dispatched to the verifier. All static checks run on every update.
    pub fn update(&mut self, module: &Module, profile: &str) -> (Vec<DiagnosticReport>, usize) {
        let batch = VerificationBatch::prepare();
        let identity = batch.identity();
        let reuse = self
            .previous
            .take()
            .filter(|old| old.profile == profile && Some(&old.solver) == identity.as_ref())
            .and_then(|old| old.unaffected(module))
            .unwrap_or_default();
        let mut count = 0;
        let reports = diagnose_module_impl(module, false, None, Some((batch, reuse)), &mut count);
        if let Some(solver) = identity {
            if reports.iter().all(|r| {
                matches!(
                    r.status,
                    DiagnosticStatus::Proved
                        | DiagnosticStatus::ContractViolation
                        | DiagnosticStatus::VacuousContract
                        | DiagnosticStatus::Skipped
                )
            }) && dependencies_known(module)
            {
                self.previous = Some(Snapshot {
                    module: module.clone(),
                    profile: profile.into(),
                    solver,
                    reports: reports
                        .iter()
                        .filter_map(|r| Some((r.function_name.clone()?, r.clone())))
                        .collect(),
                });
            }
        }
        (reports, count)
    }
}

impl Snapshot {
    fn unaffected(mut self, module: &Module) -> Option<HashMap<String, DiagnosticReport>> {
        let old = &self.module;
        if old.effects != module.effects
            || old.types != module.types
            || old.functions.len() != module.functions.len()
            || !dependencies_known(module)
        {
            return None;
        }
        let mut changed = Vec::new();
        for (a, b) in old.functions.iter().zip(&module.functions) {
            if a.name != b.name {
                return None;
            }
            if a != b {
                changed.push(b.name.as_str());
            }
        }
        let mut affected = CallGraph::from_module(old).transitive_dependents(&changed);
        affected.extend(CallGraph::from_module(module).transitive_dependents(&changed));
        // Invariants flow through nested records and generic payloads. The
        // syntactic call graph alone cannot exhaustively enumerate those uses.
        if module
            .types
            .iter()
            .any(|t| matches!(t,TypeDef::Record{name,..} if affected.contains(name)))
        {
            return None;
        }
        self.reports.retain(|name, _| !affected.contains(name));
        Some(self.reports)
    }
}

fn dependencies_known(module: &Module) -> bool {
    let mut known = true;
    for func in &module.functions {
        for expr in func
            .requires
            .iter()
            .chain(&func.ensures)
            .chain([&func.body])
        {
            visit_expr(expr, &mut |e| match e {
                Expr::Raw(_) => known = false,
                Expr::Call { callee, .. } if !matches!(**callee, Expr::Ident(_)) => known = false,
                _ => {}
            });
        }
    }
    known
}

#[test]
fn editor_rechecks_if_solver_provenance_changes() {
    let mut editor = EditorDiagnostics::default();
    let module =
        axiom_parser::parse_module("fn id(x: Int) -> Int ensures { result == x } { x }").unwrap();
    let (_, first) = editor.update(&module, "profile");
    assert_eq!(first, 1);
    let (_, unchanged) = editor.update(&module, "profile");
    assert_eq!(unchanged, 0);
    editor.previous.as_mut().unwrap().solver.sha256 = None;
    let (_, refreshed) = editor.update(&module, "profile");
    assert_eq!(refreshed, 1);
}
