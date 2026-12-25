//! SARIF 2.1.0 report generation for `axiom verify --format sarif`.

use std::path::Path;

use axiom_diagnostics::{
    DiagnosticReport, DiagnosticStatus, FalsificationStatus, ObligationOutcome,
};
use axiom_parser::parse_module;
use serde_json::{json, Value};

/// Canonical SARIF rule definition metadata for Axiom diagnostics.
struct RuleDef {
    id: &'static str,
    name: &'static str,
    short_description: &'static str,
    default_level: &'static str,
}

const AXIOM_RULES: &[RuleDef] = &[
    RuleDef {
        id: "AX001",
        name: "ParseError",
        short_description: "Axiom source failed to parse.",
        default_level: "error",
    },
    RuleDef {
        id: "AX002",
        name: "TypeError",
        short_description: "Static type check failed.",
        default_level: "error",
    },
    RuleDef {
        id: "AX003",
        name: "EffectViolation",
        short_description: "Side-effect declaration or capability rule was violated.",
        default_level: "error",
    },
    RuleDef {
        id: "AX004",
        name: "UnresolvedHole",
        short_description: "Implementation hole remains unresolved.",
        default_level: "error",
    },
    RuleDef {
        id: "AX005",
        name: "ContractViolation",
        short_description: "Function implementation violates a declared contract or invariant.",
        default_level: "error",
    },
    RuleDef {
        id: "AX006",
        name: "VacuousContract",
        short_description: "Function preconditions are unsatisfiable (vacuous proof rejected).",
        default_level: "error",
    },
    RuleDef {
        id: "AX007",
        name: "Skipped",
        short_description: "Contracted function verification was skipped (fail-closed).",
        default_level: "error",
    },
    RuleDef {
        id: "AX008",
        name: "Unknown",
        short_description: "SMT solver could not prove or disprove the contract.",
        default_level: "error",
    },
    RuleDef {
        id: "AX009",
        name: "WeakContract",
        short_description: "Mutation testing detected an overly weak contract specification.",
        default_level: "warning",
    },
];

/// Maps a [`DiagnosticStatus`] to its SARIF rule identifier, when actionable.
pub fn rule_id_for_status(
    status: DiagnosticStatus,
    has_contracts: bool,
    strict: bool,
) -> Option<&'static str> {
    match status {
        DiagnosticStatus::ParseError => Some("AX001"),
        DiagnosticStatus::TypeError => Some("AX002"),
        DiagnosticStatus::EffectViolation => Some("AX003"),
        DiagnosticStatus::UnresolvedHole => Some("AX004"),
        DiagnosticStatus::ContractViolation => Some("AX005"),
        DiagnosticStatus::VacuousContract => Some("AX006"),
        DiagnosticStatus::Skipped if has_contracts => Some("AX007"),
        DiagnosticStatus::Unknown => Some("AX008"),
        DiagnosticStatus::Sampled if strict => Some("AX008"),
        DiagnosticStatus::Proved
        | DiagnosticStatus::Tested
        | DiagnosticStatus::Sampled
        | DiagnosticStatus::Skipped => None,
    }
}

/// Normalizes a file path to forward slashes for SARIF `artifactLocation.uri`.
pub fn format_artifact_uri(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Best-effort 1-based `(line, column)` lookup for a function declaration inside `source`.
pub fn find_function_declaration_line(source: &str, name: &str) -> Option<(usize, usize)> {
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        let leading_cols = line.len() - trimmed.len();
        let after_kw = if let Some(rest) = trimmed.strip_prefix("ghost fn ") {
            Some((rest, "ghost fn ".len()))
        } else {
            trimmed.strip_prefix("fn ").map(|rest| (rest, "fn ".len()))
        };
        if let Some((rest, kw_len)) = after_kw {
            if let Some(after_name) = rest.strip_prefix(name) {
                let is_boundary = after_name
                    .chars()
                    .next()
                    .is_some_and(|c| c == '(' || c.is_whitespace() || c == '<');
                if is_boundary {
                    return Some((idx + 1, leading_cols + kw_len + 1));
                }
            }
        }
    }
    None
}

/// Resolves a 1-based `(line, column)` location for a diagnostic report in `source`.
pub fn locate_report(source: &str, report: &DiagnosticReport) -> (usize, usize) {
    if report.status == DiagnosticStatus::ParseError {
        if let Err(err) = parse_module(source) {
            return (err.line.max(1), err.column.max(1));
        }
    }
    if let Some(name) = report.function_name.as_deref() {
        if let Some(pos) = find_function_declaration_line(source, name) {
            return pos;
        }
    }
    (1, 1)
}

/// Builds a rich human-readable diagnostic message including counter-example and obligation details.
pub fn format_diagnostic_message(report: &DiagnosticReport, strict: bool) -> String {
    let mut parts = Vec::new();
    if report.status == DiagnosticStatus::Sampled && strict {
        parts.push(format!(
            "{} (--strict requires formal SMT proof)",
            report.diagnosis
        ));
    } else {
        parts.push(report.diagnosis.clone());
    }

    if let Some(clause) = &report.violated_clause {
        parts.push(format!("Violated clause: {clause}"));
    }

    if let Some(ce) = &report.counter_example {
        let mut entries: Vec<(&String, &f64)> = ce.iter().collect();
        entries.sort_by_key(|(k, _)| *k);
        let formatted: Vec<String> = entries.iter().map(|(k, v)| format!("{k} = {v}")).collect();
        if !formatted.is_empty() {
            parts.push(format!("Counter-example: {}", formatted.join(", ")));
        }
    }

    for ob in &report.obligations {
        match &ob.outcome {
            ObligationOutcome::Failed { counter_example } => {
                let mut entries: Vec<(&String, &f64)> = counter_example.iter().collect();
                entries.sort_by_key(|(k, _)| *k);
                let ce_str = entries
                    .iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                if ce_str.is_empty() {
                    parts.push(format!(
                        "Failed obligation [{:?}]: {} ({})",
                        ob.kind, ob.description, ob.id
                    ));
                } else {
                    parts.push(format!(
                        "Failed obligation [{:?}]: {} ({}) [{}]",
                        ob.kind, ob.description, ob.id, ce_str
                    ));
                }
            }
            ObligationOutcome::Unknown(reason) => {
                parts.push(format!(
                    "Unknown obligation [{:?}]: {} ({}) - {reason}",
                    ob.kind, ob.description, ob.id
                ));
            }
            ObligationOutcome::Skipped(reason) if report.has_contracts => {
                parts.push(format!(
                    "Skipped obligation [{:?}]: {} ({}) - {reason}",
                    ob.kind, ob.description, ob.id
                ));
            }
            _ => {}
        }
    }

    if !report.suggested_action.is_empty() && report.suggested_action != "No action required." {
        parts.push(format!("Hint: {}", report.suggested_action));
    }

    parts.join(" | ")
}

/// Builds a SARIF 2.1.0 JSON document from verified `(file_path, source_text, reports)` entries.
pub fn build_sarif_report(
    entries: &[(String, String, Vec<DiagnosticReport>)],
    strict: bool,
    fail_on_weak: bool,
) -> Value {
    let rules: Vec<Value> = AXIOM_RULES
        .iter()
        .map(|rule| {
            json!({
                "id": rule.id,
                "name": rule.name,
                "shortDescription": { "text": rule.short_description },
                "defaultConfiguration": { "level": rule.default_level },
            })
        })
        .collect();

    let mut results = Vec::new();

    for (uri, source, reports) in entries {
        for report in reports {
            if let Some(rule_id) = rule_id_for_status(report.status, report.has_contracts, strict) {
                let (line, col) = locate_report(source, report);
                let message = format_diagnostic_message(report, strict);
                results.push(json!({
                    "ruleId": rule_id,
                    "level": "error",
                    "message": { "text": message },
                    "locations": [{
                        "physicalLocation": {
                            "artifactLocation": { "uri": uri },
                            "region": {
                                "startLine": line,
                                "startColumn": col,
                            }
                        }
                    }]
                }));
            }

            if let Some(falsification) = &report.falsification {
                if falsification.status == FalsificationStatus::WeakContract {
                    let (line, col) = locate_report(source, report);
                    let func_name = report.function_name.as_deref().unwrap_or("module");
                    let mutant_details: Vec<String> = falsification
                        .surviving_mutants
                        .iter()
                        .map(|m| {
                            format!("[{}] {} => `{}`", m.proof_level, m.mutation, m.mutated_expr)
                        })
                        .collect();
                    let message = if mutant_details.is_empty() {
                        format!(
                            "Weak contract on `{func_name}`: {}/{} mutant(s) survived ({} killed).",
                            falsification.surviving_mutants.len(),
                            falsification.mutants_tested,
                            falsification.mutants_killed
                        )
                    } else {
                        format!(
                            "Weak contract on `{func_name}`: {}/{} mutant(s) survived ({} killed). Surviving mutants: {}",
                            falsification.surviving_mutants.len(),
                            falsification.mutants_tested,
                            falsification.mutants_killed,
                            mutant_details.join("; ")
                        )
                    };
                    results.push(json!({
                        "ruleId": "AX009",
                        "level": if fail_on_weak { "error" } else { "warning" },
                        "message": { "text": message },
                        "locations": [{
                            "physicalLocation": {
                                "artifactLocation": { "uri": uri },
                                "region": {
                                    "startLine": line,
                                    "startColumn": col,
                                }
                            }
                        }]
                    }));
                }
            }
        }
    }

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "Axiom",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/VincentSai/Axiom",
                    "rules": rules,
                }
            },
            "results": results,
        }]
    })
}
