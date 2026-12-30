mod editor;
pub use editor::EditorDiagnostics;
pub mod generated_gate_policy;
pub mod typecheck;

use std::collections::HashMap;

use axiom_ast::{BinaryOperator, Expr, Literal, Module, UnaryOperator};
use axiom_effects::{check_module_effects, EffectError};
use axiom_hole_extractor::extract_holes;
use axiom_parser::parse_module;
use axiom_smt::{verify_module_with_obligations, SmtResult, DEFAULT_MAX_MUTANTS};
pub use axiom_smt::{
    FalsificationReport, FalsificationStatus, ObligationKind, ObligationOutcome, ObligationReport,
    SurvivingMutant,
};
use serde::{Deserialize, Serialize};
use typecheck::{check_function_types_with_ctx, validate_module_declarations_and_invariants};

/// Stable machine-readable outcomes produced by the diagnostics pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticStatus {
    Proved,
    Tested,
    Sampled,
    ContractViolation,
    VacuousContract,
    Skipped,
    Unknown,
    TypeError,
    EffectViolation,
    ParseError,
    UnresolvedHole,
}

fn to_gate_status(status: DiagnosticStatus) -> generated_gate_policy::GateStatus {
    match status {
        DiagnosticStatus::Proved => generated_gate_policy::GateStatus::Proved,
        DiagnosticStatus::Tested => generated_gate_policy::GateStatus::Tested,
        DiagnosticStatus::Sampled => generated_gate_policy::GateStatus::Sampled,
        DiagnosticStatus::ContractViolation => generated_gate_policy::GateStatus::ContractViolation,
        DiagnosticStatus::VacuousContract => generated_gate_policy::GateStatus::VacuousContract,
        DiagnosticStatus::Skipped => generated_gate_policy::GateStatus::Skipped,
        DiagnosticStatus::Unknown => generated_gate_policy::GateStatus::Unknown,
        DiagnosticStatus::TypeError => generated_gate_policy::GateStatus::TypeError,
        DiagnosticStatus::EffectViolation => generated_gate_policy::GateStatus::EffectViolation,
        DiagnosticStatus::ParseError => generated_gate_policy::GateStatus::ParseError,
        DiagnosticStatus::UnresolvedHole => generated_gate_policy::GateStatus::UnresolvedHole,
    }
}

/// Evaluate whether a diagnostic passes the fail-closed `axiom verify` gate.
///
/// Backed by the Z3-proved self-hosted policy kernel in `ax/gate_policy.ax`.
pub fn evaluate_verify_gate(strict: bool, status: DiagnosticStatus, has_contracts: bool) -> bool {
    generated_gate_policy::verify_status_passes(strict, to_gate_status(status), has_contracts)
}

/// Evaluate whether code emission (`emit-rust` / `run`) is allowed by the fail-closed gate.
///
/// Backed by the Z3-proved self-hosted policy kernel in `ax/gate_policy.ax`.
pub fn evaluate_emit_gate(unsafe_unverified: bool, has_contracts: bool, is_proved: bool) -> bool {
    generated_gate_policy::emit_gate_allows(unsafe_unverified, has_contracts, is_proved)
}

/// Evaluate whether an offline proof certificate passes the fail-closed audit gate.
///
/// Backed by the Z3-proved self-hosted policy kernel in `ax/gate_policy.ax`.
pub fn evaluate_cert_audit_gate(
    integrity_ok: bool,
    profile_matches: bool,
    solver_hash_ok: bool,
    files_match: bool,
    all_proved: bool,
    require_strong: bool,
    all_strong: bool,
) -> bool {
    generated_gate_policy::cert_audit_allows(
        integrity_ok,
        profile_matches,
        solver_hash_ok,
        files_match,
        all_proved,
        require_strong,
        all_strong,
    )
}

/// A single actionable compiler diagnostic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub status: DiagnosticStatus,
    pub function_name: Option<String>,
    pub hole_id: Option<String>,
    pub violated_clause: Option<String>,
    #[serde(flatten, with = "axiom_smt::counterexample::optional")]
    pub counter_example: Option<axiom_smt::CounterExample>,
    pub diagnosis: String,
    pub suggested_action: String,
    #[serde(default)]
    pub has_contracts: bool,
    #[serde(default)]
    pub obligations_checked: usize,
    #[serde(default)]
    pub solver_version: Option<String>,
    #[serde(default)]
    pub solver_path: Option<String>,
    #[serde(default)]
    pub solver_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub obligations: Vec<ObligationReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub falsification: Option<FalsificationReport>,
}

impl Default for DiagnosticReport {
    fn default() -> Self {
        Self {
            status: DiagnosticStatus::Unknown,
            function_name: None,
            hole_id: None,
            violated_clause: None,
            counter_example: None,
            diagnosis: String::new(),
            suggested_action: String::new(),
            has_contracts: false,
            obligations_checked: 0,
            solver_version: None,
            solver_path: None,
            solver_sha256: None,
            obligations: Vec::new(),
            falsification: None,
        }
    }
}

impl DiagnosticReport {
    /// Serialize this report as compact JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("DiagnosticReport serialization cannot fail")
    }

    /// Serialize this report as human-readable JSON.
    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("DiagnosticReport serialization cannot fail")
    }
}

/// Parse and diagnose an Axiom source module.
pub fn diagnose_source(source: &str) -> Vec<DiagnosticReport> {
    diagnose_source_with_options(source, false)
}

/// Parse and diagnose an Axiom source module with optional contract strength checking.
pub fn diagnose_source_with_options(
    source: &str,
    check_contract_strength_flag: bool,
) -> Vec<DiagnosticReport> {
    diagnose_source_with_config(source, check_contract_strength_flag, None)
}

/// Parse and diagnose an Axiom source module with configurable contract strength checking
/// and mutant budget.
pub fn diagnose_source_with_config(
    source: &str,
    check_contract_strength_flag: bool,
    max_mutants: Option<usize>,
) -> Vec<DiagnosticReport> {
    match parse_module(source) {
        Ok(module) => {
            diagnose_module_with_config(&module, check_contract_strength_flag, max_mutants)
        }
        Err(error) => vec![DiagnosticReport {
            status: DiagnosticStatus::ParseError,
            diagnosis: error.to_string(),
            suggested_action: format!(
                "Correct the Axiom syntax near line {}, column {} and run diagnostics again.",
                error.line, error.column
            ),
            ..Default::default()
        }],
    }
}

/// Run effect, hole, type, and contract diagnostics over an already parsed module.
///
/// The checks follow the compiler pipeline: an effect error prevents contract
/// verification, holes must be filled, and types must match before SMT verification.
pub fn diagnose_module(module: &Module) -> Vec<DiagnosticReport> {
    diagnose_module_with_options(module, false)
}

/// Run effect, hole, type, and contract diagnostics over an already parsed module,
/// optionally running mutation-based contract falsification on verified contracted functions.
pub fn diagnose_module_with_options(
    module: &Module,
    check_contract_strength_flag: bool,
) -> Vec<DiagnosticReport> {
    diagnose_module_with_config(module, check_contract_strength_flag, None)
}

/// Run effect, hole, type, and contract diagnostics over an already parsed module
/// with configurable mutation-based contract falsification and mutant budget.
///
/// Verified hole-free functions are dispatched in parallel through
/// `axiom_smt::verify_module_with_obligations` while preserving declaration order
/// alongside `UnresolvedHole` and `TypeError` reports.
pub fn diagnose_module_with_config(
    module: &Module,
    check_contract_strength_flag: bool,
    max_mutants: Option<usize>,
) -> Vec<DiagnosticReport> {
    diagnose_module_impl(
        module,
        check_contract_strength_flag,
        max_mutants,
        None,
        &mut 0,
    )
}

fn diagnose_module_impl(
    module: &Module,
    check_contract_strength_flag: bool,
    max_mutants: Option<usize>,
    editor: Option<(
        axiom_smt::obligations::VerificationBatch,
        HashMap<String, DiagnosticReport>,
    )>,
    verified: &mut usize,
) -> Vec<DiagnosticReport> {
    if let Err(error) = check_module_effects(module) {
        return vec![effect_report(error)];
    }

    let ctx = match validate_module_declarations_and_invariants(module) {
        Ok(ctx) => ctx,
        Err(type_err) => {
            return vec![DiagnosticReport {
                status: DiagnosticStatus::TypeError,
                function_name: Some(type_err.function_name),
                hole_id: None,
                violated_clause: None,
                counter_example: None,
                diagnosis: type_err.message,
                suggested_action:
                    "Ensure module declarations and record invariants are valid and well-typed."
                        .into(),
                has_contracts: false,
                ..Default::default()
            }];
        }
    };

    let mut holes_by_fn: HashMap<String, Vec<_>> = HashMap::new();
    for hole in extract_holes(module) {
        holes_by_fn
            .entry(hole.target_function.clone())
            .or_default()
            .push(hole);
    }

    enum ReportSlot<'a> {
        Ready(Box<DiagnosticReport>),
        Pending {
            function: &'a axiom_ast::FunctionDecl,
            has_contracts: bool,
            batch_idx: usize,
        },
    }

    let mut slots: Vec<ReportSlot<'_>> = Vec::new();
    let mut funcs_to_verify: Vec<&axiom_ast::FunctionDecl> = Vec::new();

    for function in &module.functions {
        if let Some(fn_holes) = holes_by_fn.remove(&function.name) {
            for hole in fn_holes {
                slots.push(ReportSlot::Ready(Box::new(DiagnosticReport {
                    status: DiagnosticStatus::UnresolvedHole,
                    function_name: Some(hole.target_function),
                    hole_id: Some(hole.hole_id.clone()),
                    violated_clause: None,
                    counter_example: None,
                    diagnosis: format!("Implementation hole `?{}` is unresolved.", hole.hole_id),
                    suggested_action: format!(
                        "Fill `?{}` with an implementation satisfying the function contracts.",
                        hole.hole_id
                    ),
                    has_contracts: false,
                    ..Default::default()
                })));
            }
            continue;
        }

        if let Err(type_err) = check_function_types_with_ctx(function, &ctx) {
            slots.push(ReportSlot::Ready(Box::new(DiagnosticReport {
                status: DiagnosticStatus::TypeError,
                function_name: Some(type_err.function_name),
                hole_id: None,
                violated_clause: None,
                counter_example: None,
                diagnosis: type_err.message,
                suggested_action:
                    "Ensure the function return expression matches its declared type signature."
                        .into(),
                has_contracts: false,
                ..Default::default()
            })));
            continue;
        }

        if let Some(report) = editor
            .as_ref()
            .and_then(|(_, cache)| cache.get(&function.name))
        {
            slots.push(ReportSlot::Ready(Box::new(report.clone())));
            continue;
        }
        let has_contracts = module.has_effective_contracts(function);
        let batch_idx = funcs_to_verify.len();
        funcs_to_verify.push(function);
        slots.push(ReportSlot::Pending {
            function,
            has_contracts,
            batch_idx,
        });
    }

    *verified = funcs_to_verify.len();
    let mut batch_results = if let Some((batch, _)) = editor {
        batch.verify(module, &funcs_to_verify, false, 0)
    } else if funcs_to_verify.is_empty() {
        Vec::new()
    } else {
        verify_module_with_obligations(
            module,
            &funcs_to_verify,
            check_contract_strength_flag,
            max_mutants.unwrap_or(DEFAULT_MAX_MUTANTS),
        )
    };

    let mut reports = Vec::with_capacity(slots.len());
    for slot in slots {
        match slot {
            ReportSlot::Ready(report) => reports.push(*report),
            ReportSlot::Pending {
                function,
                has_contracts,
                batch_idx,
            } => {
                let (_, smt_result, obligations, raw_falsification) = std::mem::replace(
                    &mut batch_results[batch_idx],
                    (
                        String::new(),
                        SmtResult::Unknown(String::new()),
                        Vec::new(),
                        None,
                    ),
                );
                let falsification = if check_contract_strength_flag
                    && has_contracts
                    && matches!(
                        smt_result,
                        SmtResult::Proved { .. } | SmtResult::Sampled { .. }
                    ) {
                    raw_falsification
                } else {
                    None
                };
                let report = match smt_result {
                    SmtResult::Proved {
                        solver,
                        solver_path,
                        solver_sha256,
                        version,
                        obligations_checked,
                    } => DiagnosticReport {
                        status: DiagnosticStatus::Proved,
                        function_name: Some(function.name.clone()),
                        hole_id: None,
                        violated_clause: None,
                        counter_example: None,
                        diagnosis: format!(
                            "Function `{}` formally proved by {} (version {}). Obligations checked: {}.",
                            function.name, solver, version, obligations_checked
                        ),
                        suggested_action: "No action required.".into(),
                        has_contracts,
                        obligations_checked,
                        solver_version: Some(version),
                        solver_path,
                        solver_sha256,
                        obligations,
                        falsification,
                    },
                    SmtResult::VacuousContract { reason } => DiagnosticReport {
                        status: DiagnosticStatus::VacuousContract,
                        function_name: Some(function.name.clone()),
                        hole_id: None,
                        violated_clause: None,
                        counter_example: None,
                        diagnosis: reason,
                        suggested_action: "Correct or relax the preconditions so that they are mathematically satisfiable.".into(),
                        has_contracts,
                        obligations_checked: 0,
                        solver_version: None,
                        solver_path: None,
                        solver_sha256: None,
                        obligations,
                        falsification,
                    },
                    SmtResult::Sampled { points_checked } => DiagnosticReport {
                        status: DiagnosticStatus::Sampled,
                        function_name: Some(function.name.clone()),
                        hole_id: None,
                        violated_clause: None,
                        counter_example: None,
                        diagnosis: format!(
                            "Function `{}` passed discrete grid test across {} points (heuristic test, not a mathematical proof).",
                            function.name, points_checked
                        ),
                        suggested_action: "Install Microsoft Z3 for full first-order SMT theorem proving.".into(),
                        has_contracts,
                        obligations_checked: points_checked,
                        solver_version: None,
                        solver_path: None,
                        solver_sha256: None,
                        obligations,
                        falsification,
                    },
                    SmtResult::CounterExample(counter_example) => {
                        let violated_clause = obligations
                            .iter()
                            .find(|ob| matches!(ob.outcome, ObligationOutcome::Failed { .. }))
                            .and_then(|ob| match &ob.kind {
                                ObligationKind::EnsuresClause(idx) => function
                                    .ensures
                                    .get(*idx)
                                    .map(|clause| format!("ensures: {}", format_expr(clause))),
                                _ => Some(ob.description.clone()),
                            })
                            .or_else(|| {
                                function
                                    .ensures
                                    .first()
                                    .map(|clause| format!("ensures: {}", format_expr(clause)))
                            });
                        DiagnosticReport {
                            status: DiagnosticStatus::ContractViolation,
                            function_name: Some(function.name.clone()),
                            hole_id: None,
                            violated_clause,
                            counter_example: Some(counter_example),
                            diagnosis: format!(
                                "Function `{}` violates a postcondition for the reported input.",
                                function.name
                            ),
                            suggested_action:
                                "Fix the implementation while keeping the contract unchanged, then verify again."
                                    .into(),
                            has_contracts,
                            obligations,
                            falsification,
                            ..Default::default()
                        }
                    }
                    SmtResult::Skipped(reason) => DiagnosticReport {
                        status: DiagnosticStatus::Skipped,
                        function_name: Some(function.name.clone()),
                        hole_id: None,
                        violated_clause: None,
                        counter_example: None,
                        diagnosis: format!(
                            "Function `{}` SMT verification was skipped: {reason}.",
                            function.name
                        ),
                        suggested_action:
                            "Add supported contracts if formal postcondition verification is required.".into(),
                        has_contracts,
                        obligations,
                        falsification,
                        ..Default::default()
                    },
                    SmtResult::Unknown(reason) => DiagnosticReport {
                        status: DiagnosticStatus::Unknown,
                        function_name: Some(function.name.clone()),
                        hole_id: None,
                        violated_clause: None,
                        counter_example: None,
                        diagnosis: format!(
                            "Function `{}` SMT solver returned unknown: {reason}.",
                            function.name
                        ),
                        suggested_action: "Check solver timeouts or simplify non-linear constraints.".into(),
                        has_contracts,
                        obligations,
                        falsification,
                        ..Default::default()
                    },
                };
                reports.push(report);
            }
        }
    }

    if reports.is_empty() {
        vec![DiagnosticReport {
            status: DiagnosticStatus::Skipped,
            function_name: None,
            hole_id: None,
            violated_clause: None,
            counter_example: None,
            diagnosis: "The module contains no functions to verify.".into(),
            suggested_action: "No action required.".into(),
            has_contracts: false,
            ..Default::default()
        }]
    } else {
        reports
    }
}

fn effect_report(error: EffectError) -> DiagnosticReport {
    let (function_name, violated_clause, suggested_action) = match &error {
        EffectError::UndefinedEffect { function, effect } => (
            function.clone(),
            format!("with [{effect}]"),
            format!("Declare effect `{effect}` in the module or remove it from the function."),
        ),
        EffectError::UndeclaredEffect {
            function, effect, ..
        } => (
            function.clone(),
            format!("with [{effect}]"),
            format!("Add `{effect}` to function `{function}`'s `with` list."),
        ),
        EffectError::DisallowedExternalCall { function, target } => (
            function.clone(),
            format!("external call `{target}`"),
            format!("Remove unauthorized external host call `{target}` or wrap it behind a declared effect handler."),
        ),
    };

    DiagnosticReport {
        status: DiagnosticStatus::EffectViolation,
        function_name: Some(function_name),
        hole_id: None,
        violated_clause: Some(violated_clause),
        counter_example: None,
        diagnosis: error.to_string(),
        suggested_action,
        has_contracts: false,
        ..Default::default()
    }
}

fn format_expr(expression: &Expr) -> String {
    match expression {
        Expr::Literal(literal) => match literal {
            Literal::Int(value) => value.to_string(),
            Literal::Float(value) if value.fract() == 0.0 => format!("{value:.1}"),
            Literal::Float(value) => value.to_string(),
            Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
            Literal::Bool(value) => value.to_string(),
            Literal::String(value) => {
                serde_json::to_string(value).expect("string literal serialization cannot fail")
            }
            Literal::Unit => "()".into(),
        },
        Expr::Ident(name) => name.clone(),
        Expr::Hole(hole_id) => format!("?{hole_id}"),
        Expr::BinaryOp { left, op, right } => {
            let operator = match op {
                BinaryOperator::Add => "+",
                BinaryOperator::Subtract => "-",
                BinaryOperator::Multiply => "*",
                BinaryOperator::Divide => "/",
                BinaryOperator::Modulo => "%",
                BinaryOperator::GreaterThan => ">",
                BinaryOperator::GreaterThanOrEqual => ">=",
                BinaryOperator::LessThan => "<",
                BinaryOperator::LessThanOrEqual => "<=",
                BinaryOperator::Equal => "==",
                BinaryOperator::NotEqual => "!=",
                BinaryOperator::Is => "is",
                BinaryOperator::And => "&&",
                BinaryOperator::Or => "||",
                BinaryOperator::Implies => "=>",
            };
            format!("{} {operator} {}", format_expr(left), format_expr(right))
        }
        Expr::UnaryOp { op, operand } => {
            let operator = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            format!("{operator}{}", format_expr(operand))
        }
        Expr::Let { name, value } => format!("let {name} = {}", format_expr(value)),
        Expr::Block { statements, tail } => {
            let mut expressions = statements.iter().map(format_expr).collect::<Vec<_>>();
            if let Some(tail) = tail {
                expressions.push(format_expr(tail));
            }
            format!("{{ {} }}", expressions.join("; "))
        }
        Expr::Call { callee, args } => format!(
            "{}({})",
            format_expr(callee),
            args.iter().map(format_expr).collect::<Vec<_>>().join(", ")
        ),
        Expr::FieldAccess { target, field } => format!("{}.{field}", format_expr(target)),
        Expr::RecordInit { ty_name, fields } => format!(
            "{} {{ {} }}",
            ty_name.as_deref().unwrap_or(""),
            fields
                .iter()
                .map(|(name, value)| format!("{name}: {}", format_expr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let prefix = ty_name
                .as_deref()
                .map(|n| format!("{n} "))
                .unwrap_or_default();
            format!(
                "{prefix}{{ ...{}, {} }}",
                format_expr(base),
                updates
                    .iter()
                    .map(|(name, value)| format!("{name}: {}", format_expr(value)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        Expr::Match { .. } => "match expression".into(),
        Expr::ListLit(elems) => format!(
            "[{}]",
            elems.iter().map(format_expr).collect::<Vec<_>>().join(", ")
        ),
        Expr::Index { target, index } => {
            format!("{}[{}]", format_expr(target), format_expr(index))
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => format!(
            "forall {var} in {}..{} {{ {} }}",
            format_expr(start),
            format_expr(end),
            format_expr(body)
        ),
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => format!(
            "exists {var} in {}..{} {{ {} }}",
            format_expr(start),
            format_expr(end),
            format_expr(body)
        ),
        Expr::Raw(source) => source.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_diagnostics_proved_includes_solver_identity() {
        let source = r#"
            fn add(x: Int, y: Int) -> Int
                requires { x > 0, y > 0, x < 1000, y < 1000 }
                ensures { result > 0 }
            {
                x + y
            }
        "#;
        let reports = diagnose_source(source);
        assert_eq!(reports.len(), 1);
        let r = &reports[0];
        if r.status == DiagnosticStatus::Proved {
            assert!(r.solver_version.is_some());
            assert!(r.solver_path.is_some());
            let path_str = r.solver_path.as_ref().unwrap();
            assert!(!path_str.is_empty());
            assert!(r.solver_sha256.is_some());
            let sha = r.solver_sha256.as_ref().unwrap();
            assert_eq!(sha.len(), 64);
        }
    }

    #[test]
    fn test_diagnostics_obligations_and_falsification_json() {
        let weak_source = r#"
            fn add(a: Int, b: Int) -> Int
                requires { a >= 0, b >= 0, a < 1000, b < 1000 }
                ensures { result >= 0 }
            {
                a + b
            }
        "#;

        let default_reports = diagnose_source(weak_source);
        assert_eq!(default_reports.len(), 1);
        assert!(!default_reports[0].obligations.is_empty());
        assert!(default_reports[0].falsification.is_none());
        let default_json: serde_json::Value =
            serde_json::from_str(&default_reports[0].to_json()).unwrap();
        assert!(default_json.get("falsification").is_none());
        assert!(default_json.get("obligations").is_some());

        let checked_reports = diagnose_source_with_options(weak_source, true);
        assert_eq!(checked_reports.len(), 1);
        let falsification = checked_reports[0]
            .falsification
            .as_ref()
            .expect("falsification should be populated");
        assert_eq!(falsification.status, FalsificationStatus::WeakContract);
        assert!(!falsification.surviving_mutants.is_empty());
        let checked_json: serde_json::Value =
            serde_json::from_str(&checked_reports[0].to_json()).unwrap();
        assert_eq!(checked_json["falsification"]["status"], "WeakContract");
    }

    #[test]
    fn test_diagnostics_violated_clause_targets_failing_obligation() {
        let source = r#"
            fn multi(a: Int, b: Int) -> Int
                requires { a > 0, b > 0, a < 1000, b < 1000 }
                ensures { result > 0, result == a + b + 1 }
            {
                a + b
            }
        "#;
        let reports = diagnose_source(source);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].status, DiagnosticStatus::ContractViolation);
        assert_eq!(
            reports[0].violated_clause.as_deref(),
            Some("ensures: result == a + b + 1")
        );
    }

    #[test]
    fn test_diagnostics_ghost_helper_and_return_invariant_contracts() {
        let source = r#"
            type Account = {
                id: Int,
                balance: Decimal,
            } invariant {
                balance >= 0.0d,
            }

            ghost fn total_balance(a: Account, b: Account) -> Decimal {
                a.balance + b.balance
            }

            fn make_account(id: Int) -> Account {
                Account { id: id, balance: 10.0d }
            }
        "#;
        let reports = diagnose_source(source);
        assert_eq!(reports.len(), 2);

        let ghost_report = reports
            .iter()
            .find(|r| r.function_name.as_deref() == Some("total_balance"))
            .expect("total_balance report should exist");
        assert_eq!(ghost_report.status, DiagnosticStatus::Skipped);
        assert!(!ghost_report.has_contracts);
        assert!(ghost_report
            .diagnosis
            .contains("ghost helper function has no standalone contract"));

        let make_report = reports
            .iter()
            .find(|r| r.function_name.as_deref() == Some("make_account"))
            .expect("make_account report should exist");
        assert!(make_report.has_contracts);
        assert!(make_report
            .obligations
            .iter()
            .any(|ob| ob.kind == ObligationKind::TypeInvariant("Account".into())));
    }
}
