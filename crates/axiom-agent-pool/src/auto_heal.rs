//! SMT counter-example guided auto-healing workflow for Axiom holes.
//!
//! Provides automated single-step and iterative self-healing loops for hole tasks,
//! orchestrating external Agent/LLM engines (Mock, Codex, OpenAI, Anthropic, Gemini, Ollama, OpenAI-compat) with strict formal SMT verification.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

pub use crate::llm::{solve_and_heal_with_config, LlmProvider, SolveConfig};
use crate::{diagnose_pool_error_hint, AgentTaskPool, HoleStatus, PoolError, SubmitStatus};
use axiom_hole_extractor::HoleTask;
use axiom_smt::{ObligationOutcome, ObligationReport, SmtResult};

/// Granular classification of why an individual auto-heal attempt did not verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealFailureKind {
    ParseError,
    TypeError,
    EffectViolation,
    UnresolvedHole,
    SmtCounterexample,
    VacuousContract,
    SolverUnknown,
    SolverSkipped,
    InsufficientEvidence,
    Other,
}

/// Summary classification of how a multi-step auto-heal loop recovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealingKind {
    SmtCounterexample,
    SyntaxOrType,
    Mixed,
    Other,
}

/// Record of a single attempt and verification outcome during an auto-heal loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealStepRecord {
    pub step: usize,
    pub candidate_solution: String,
    pub status: SubmitStatus,
    pub counter_example: Option<String>,
    pub reason: Option<String>,
    pub proved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<HealFailureKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_obligations: Vec<ObligationReport>,
}

/// Aggregated outcome of an auto-heal workflow execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoHealOutcome {
    pub hole_id: String,
    pub success: bool,
    pub final_solution: Option<String>,
    pub total_steps: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healing_kind: Option<HealingKind>,
    pub history: Vec<HealStepRecord>,
    #[serde(default)]
    pub repeated_errors: usize,
    #[serde(default)]
    pub strategy_switches: usize,
}

pub(crate) fn classify_pool_error_kind(err: &PoolError) -> HealFailureKind {
    match err {
        PoolError::Parse(_) => HealFailureKind::ParseError,
        PoolError::TypeError(_) => HealFailureKind::TypeError,
        PoolError::EffectViolation(_) => HealFailureKind::EffectViolation,
        PoolError::CandidateContainsHole(_) => HealFailureKind::UnresolvedHole,
        _ => HealFailureKind::Other,
    }
}

pub(crate) fn classify_smt_failure_kind(res: &SmtResult) -> HealFailureKind {
    match res {
        SmtResult::CounterExample(_) => HealFailureKind::SmtCounterexample,
        SmtResult::VacuousContract { .. } => HealFailureKind::VacuousContract,
        SmtResult::Unknown(_) => HealFailureKind::SolverUnknown,
        SmtResult::Skipped(_) => HealFailureKind::SolverSkipped,
        SmtResult::Sampled { .. } => HealFailureKind::InsufficientEvidence,
        SmtResult::Proved { .. } => HealFailureKind::Other,
    }
}

/// Classify how a multi-step auto-heal loop succeeded based on prior step failure kinds.
/// Returns `None` when the loop failed or succeeded on the first attempt (`pass@1`).
pub fn classify_healing_kind(history: &[HealStepRecord], success: bool) -> Option<HealingKind> {
    if !success || history.len() <= 1 {
        return None;
    }
    let prior = &history[..history.len() - 1];
    let has_smt = prior
        .iter()
        .any(|s| s.failure_kind == Some(HealFailureKind::SmtCounterexample));
    let has_syntax_or_type = prior.iter().any(|s| {
        matches!(
            s.failure_kind,
            Some(
                HealFailureKind::ParseError
                    | HealFailureKind::TypeError
                    | HealFailureKind::EffectViolation
                    | HealFailureKind::UnresolvedHole
            )
        )
    });
    match (has_smt, has_syntax_or_type) {
        (true, true) => Some(HealingKind::Mixed),
        (true, false) => Some(HealingKind::SmtCounterexample),
        (false, true) => Some(HealingKind::SyntaxOrType),
        (false, false) => Some(HealingKind::Other),
    }
}

/// One tracker per solve call. A different error or successful parse ends the streak.
#[derive(Default)]
pub(crate) struct RepairTracker {
    previous: Option<String>,
    pub repeated: usize,
    pub switches: usize,
}

impl RepairTracker {
    pub fn reset(&mut self) {
        self.previous = None;
    }

    pub fn feedback(
        &mut self,
        err: &PoolError,
        candidate: &str,
        can_switch: bool,
    ) -> (String, String) {
        let (mut feedback, reason) = format_rejection_feedback(err, candidate);
        let PoolError::Parse(error) = err else {
            self.reset();
            return (feedback, reason);
        };
        let diag = crate::SyntaxDiagnostic::new(error, candidate);
        let previous = self.previous.replace(diag.site_id.clone());
        if previous.as_ref() == Some(&diag.site_id) {
            self.repeated += 1;
            if can_switch {
                let example = match diag.structure.as_str() {
                    "match_arm" => "match flag { true => 1, false => 0 }",
                    "record_field" => "Point { x: 1, y: 2 }",
                    "call_argument" => "combine(first, second)",
                    _ => "Check the innermost expression and close each delimiter.",
                };
                feedback.push_str(&format!("\nMinimal example: {example}\nRepair the expression only. Keep the contract unchanged."));
                self.switches += 1;
            }
        }
        (feedback, reason)
    }
}

pub(crate) fn format_rejection_feedback(err: &PoolError, candidate: &str) -> (String, String) {
    let base = match err {
        PoolError::Parse(parse_err) => {
            let diagnostic = crate::SyntaxDiagnostic::new(parse_err, candidate);
            let message = format!("Syntax parse error: {diagnostic}");
            (message.clone(), message)
        }
        PoolError::EffectViolation(msg) => (
            format!("Effect violation: {msg}"),
            format!("Effect violation: {msg}"),
        ),
        PoolError::TypeError(msg) => (format!("Type error: {msg}"), format!("Type error: {msg}")),
        PoolError::CandidateContainsHole(hole_id) => (
            format!("Candidate contains unresolved hole `?{hole_id}`"),
            format!("Candidate contains unresolved hole `?{hole_id}`"),
        ),
        other => (other.to_string(), other.to_string()),
    };
    if let Some(hint) = diagnose_pool_error_hint(err, candidate).or_else(|| {
        matches!(err, PoolError::Parse(_))
            .then(|| "Check the expression and delimiters at the indicated position.".into())
    }) {
        (
            format!("{}\nRepair Hint: {hint}", base.0),
            format!("{} — Repair Hint: {hint}", base.1),
        )
    } else {
        base
    }
}

/// Execute an automated solve-and-heal loop using a custom strategy closure.
///
/// `strategy` receives `(step_index, last_counter_example)` and returns an Axiom candidate expression.
/// If formal SMT verification proves the implementation and commits it via CAS, the loop terminates early.
pub fn solve_and_heal_with_strategy<F>(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    max_steps: usize,
    strategy: F,
) -> Result<AutoHealOutcome, PoolError>
where
    F: FnMut(usize, Option<&str>) -> String,
{
    solve_and_heal_with_strategy_options(pool, hole_id, max_steps, true, strategy)
}

pub fn solve_and_heal_with_strategy_options<F>(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    max_steps: usize,
    enhance: bool,
    mut strategy: F,
) -> Result<AutoHealOutcome, PoolError>
where
    F: FnMut(usize, Option<&str>) -> String,
{
    if pool.hole_status(hole_id).is_none() {
        return Err(PoolError::UnknownHole(hole_id.to_string()));
    }

    let mut tracker = RepairTracker::default();
    let mut history = Vec::new();
    let mut last_feedback: Option<String> = None;
    let mut final_solution = None;
    let mut success = false;
    let mut total_steps = 0;

    for step in 0..max_steps {
        total_steps += 1;
        let candidate = strategy(step, last_feedback.as_deref());

        match pool.submit_solution_with_outcome(hole_id, &candidate, "axiom-agent") {
            Ok(outcome) => {
                tracker.reset();
                let dto = outcome.to_dto(hole_id);
                let is_verified =
                    dto.proved && pool.hole_status(hole_id) == Some(HoleStatus::Verified);
                let failure_kind = if is_verified {
                    None
                } else {
                    Some(classify_smt_failure_kind(&outcome.smt_result))
                };
                let record = HealStepRecord {
                    step,
                    candidate_solution: candidate.clone(),
                    status: dto.status,
                    counter_example: dto.counter_example.clone(),
                    reason: dto.reason.clone(),
                    proved: dto.proved,
                    failure_kind,
                    failed_obligations: dto.failed_obligations,
                };
                history.push(record);

                if is_verified {
                    final_solution = Some(candidate);
                    success = true;
                    break;
                }

                last_feedback = dto.counter_example.or(dto.reason);
            }
            Err(
                err @ (PoolError::Parse(_)
                | PoolError::EffectViolation(_)
                | PoolError::TypeError(_)
                | PoolError::CandidateContainsHole(_)),
            ) => {
                let (feedback, reason) =
                    tracker.feedback(&err, &candidate, enhance && step + 1 < max_steps);
                let record = HealStepRecord {
                    step,
                    candidate_solution: if matches!(err, PoolError::Parse(_)) {
                        "[invalid expression]".into()
                    } else {
                        candidate.clone()
                    },
                    status: SubmitStatus::Rejected,
                    counter_example: None,
                    reason: Some(reason),
                    proved: false,
                    failure_kind: Some(classify_pool_error_kind(&err)),
                    failed_obligations: Vec::new(),
                };
                last_feedback = Some(feedback);
                history.push(record);
            }
            Err(other_err) => {
                return Err(other_err);
            }
        }
    }

    let healing_kind = classify_healing_kind(&history, success);
    Ok(AutoHealOutcome {
        hole_id: hole_id.to_string(),
        success,
        final_solution,
        total_steps,
        healing_kind,
        repeated_errors: tracker.repeated,
        strategy_switches: tracker.switches,
        history,
    })
}

/// Locate codex binary executable on current system (supporting Windows and POSIX).
pub fn find_codex_binary() -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let direct = dir.join("codex");
            if direct.is_file() {
                return Some(direct);
            }
            #[cfg(windows)]
            {
                let cmd = dir.join("codex.cmd");
                if cmd.is_file() {
                    return Some(cmd);
                }
                let exe = dir.join("codex.exe");
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let default_cmd = PathBuf::from(r"C:\Users\Administrator\AppData\Roaming\npm\codex.cmd");
        if default_cmd.is_file() {
            return Some(default_cmd);
        }
    }

    None
}

/// Build standard prompt instructing an agent to solve a hole task, incorporating counter-examples when available.
pub fn build_hole_prompt(
    task: &HoleTask,
    last_candidate: Option<&str>,
    counter_example: Option<&str>,
) -> String {
    build_hole_prompt_with_obligations(task, last_candidate, counter_example, &[])
}

/// Build a prompt instructing an agent to solve a hole task, including type invariants,
/// ghost helpers, counter-examples, and structured failed obligation diagnostics.
pub fn build_hole_prompt_with_obligations(
    task: &HoleTask,
    last_candidate: Option<&str>,
    counter_example: Option<&str>,
    failed_obligations: &[ObligationReport],
) -> String {
    let mut prompt = String::new();
    prompt.push_str("You are an expert formal verification coding agent writing pure expressions in the Axiom language.\n\n");
    prompt.push_str(&format!(
        "Target Function: {}\nTarget Hole: ?{}\nReturn Type: {}\nAllowed Effects: {:?}\n",
        task.target_function, task.hole_id, task.return_type, task.allowed_effects
    ));
    if let Some(doc) = task
        .doc_comment
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        prompt.push_str(&format!(
            "\nSpecification / Doc Comment:\n  {}\n",
            doc.replace('\n', "\n  ")
        ));
    }
    prompt.push('\n');

    prompt.push_str("Parameters:\n");
    for param in &task.parameters {
        prompt.push_str(&format!("  - {}: {}\n", param.name, param.r#type));
    }

    if !task.type_invariants.is_empty() {
        prompt.push_str("\nType Invariants:\n");
        for inv_ctx in &task.type_invariants {
            prompt.push_str(&format!("  {}:\n", inv_ctx.type_name));
            for inv in &inv_ctx.invariants {
                prompt.push_str(&format!("    - {}\n", inv));
            }
        }
    }

    if !task.type_definitions.is_empty() {
        prompt.push_str("\nType Definitions:\n");
        for td in &task.type_definitions {
            prompt.push_str(&format!("  [{}] {}\n", td.kind, td.definition));
        }
    }

    if !task.effect_signatures.is_empty() {
        prompt.push_str("\nEffect Operations:\n");
        for eff in &task.effect_signatures {
            prompt.push_str(&format!("  effect {}:\n", eff.effect_name));
            for op in &eff.operations {
                prompt.push_str(&format!("    - {}\n", op));
            }
        }
    }

    if !task.available_helpers.is_empty() {
        prompt.push_str("\nAvailable Pure Helpers:\n");
        for helper in &task.available_helpers {
            prompt.push_str(&format!("  {}\n", helper.signature));
            if !helper.requires.is_empty() {
                prompt.push_str(&format!("    requires: {}\n", helper.requires.join(", ")));
            }
            if !helper.ensures.is_empty() {
                prompt.push_str(&format!("    ensures: {}\n", helper.ensures.join(", ")));
            }
        }
    }

    if !task.ghost_helpers.is_empty() {
        prompt.push_str("\nGhost Helpers (spec-only; do NOT call from runtime body):\n");
        for helper in &task.ghost_helpers {
            prompt.push_str(&format!("  {} {{ {} }}\n", helper.signature, helper.body));
        }
    }

    if !task.local_bindings.is_empty() {
        prompt.push_str("\nLocal Variables in Scope:\n");
        for binding in &task.local_bindings {
            prompt.push_str(&format!("  - {}: {}\n", binding.name, binding.r#type));
        }
    }

    prompt.push_str("\nAxiom Syntax Rules:\n");
    prompt.push_str("  - Pure `if cond { a } else { b }` expressions ALWAYS require braces `{ ... }` and an `else` branch (NEVER write `if ... then ...` or `cond ? a : b`).\n");
    prompt.push_str("  - Use `0.0d` suffix for Decimal literals; NEVER mix Decimal with Float, and NEVER mix Decimal with Int in `+`, `-`, `%` (only `*` and `/` allow Decimal/Int scaling).\n");
    prompt.push_str("  - Use `Enum.Variant` dot syntax for constructors and `match` patterns (e.g., `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`, `Fee.Flat(1.0d)`, `match x { Pat => expr, _ => fallback }`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match`), and NO record destructuring (`match v { Type { a, b } => ... }` is invalid — use dot access `v.a`, `v.b`).\n");
    prompt.push_str("  - Records: construct `Type { field: val }` and immutable update `{ ...rec, field: val }` or `Type { ...rec, field: val }`.\n");
    prompt.push_str("  - Blocks: `{ let a = e; tail }` (no loops, no mutation, no `return`).\n");
    prompt.push_str("  - Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`.\n");
    prompt.push_str("  - Overflow-safe scaled division: `mul_div_floor(a, b, c)` computes exact `floor(a * b / c)` for `Int` or `Decimal` `a` (with `Int` `b`, `c`, requiring `c > 0`), returning the same type as `a`.\n");

    prompt.push_str("\nFormal Contracts:\n");
    prompt.push_str("  Requires (Preconditions):\n");
    for req in &task.contracts.requires {
        prompt.push_str(&format!("    - {}\n", req));
    }
    if task.contracts.requires.is_empty() {
        prompt.push_str("    - None (free input domain)\n");
    }

    prompt.push_str("  Ensures (Postconditions):\n");
    for ens in &task.contracts.ensures {
        prompt.push_str(&format!("    - {}\n", ens));
    }

    if counter_example.is_some() || !failed_obligations.is_empty() {
        prompt.push_str("\n==================================================\n");
        prompt.push_str("CRITICAL SMT VERIFICATION FAILURE FEEDBACK:\n");
        if let Some(cand) = last_candidate {
            prompt.push_str(&format!("Previous Candidate Expression: {}\n", cand));
        }
        if let Some(ce) = counter_example {
            prompt.push_str(&format!("Counter-Example Violating Contract: {}\n", ce));
        }
        if !failed_obligations.is_empty() {
            prompt.push_str("Failed Proof Obligations:\n");
            for ob in failed_obligations {
                prompt.push_str(&format!(
                    "  - [{}] {:?}: {}\n",
                    ob.id, ob.kind, ob.description
                ));
                match &ob.outcome {
                    ObligationOutcome::Failed { counter_example } => {
                        prompt.push_str(&format!("      Counter-Example: {}\n", counter_example));
                    }
                    ObligationOutcome::Unknown(reason) => {
                        prompt.push_str(&format!("      Unknown Reason: {}\n", reason));
                    }
                    ObligationOutcome::Skipped(reason) => {
                        prompt.push_str(&format!("      Skipped Reason: {}\n", reason));
                    }
                    ObligationOutcome::Proved => {}
                }
            }
        }
        prompt.push_str(
            "Each obligation has its own model. Keep inputs separate. Unavailable or approximate values cannot be replayed exactly. Keep the contract unchanged.\n",
        );
        prompt.push_str(
            "Repair Guidance: Trace your previous candidate on the exact counter-example values and inspect each failed obligation above. Fix the logic or handle the failing case so that ALL requires assumptions imply ALL ensures clauses and type invariants.\n",
        );
        prompt.push_str("==================================================\n\n");
    }

    prompt.push_str(
        "Instruction: Output ONLY the raw Axiom pure expression to fill the hole. DO NOT wrap with `fn`, DO NOT include explanations, markdown code blocks, or extra text.\n",
    );
    prompt
}

/// Strip markdown fences, stray backticks, and surrounding prose from LLM output.
pub fn clean_expression_output(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Some(open_idx) = trimmed.find("```") {
        let after_open = &trimmed[open_idx + 3..];
        if let Some(close_idx) = after_open.find("```") {
            let block = &after_open[..close_idx];
            return strip_fence_language_tag(block).trim().to_string();
        }
        // Unclosed opening fence: take the remainder after stripping any language tag line.
        return strip_fence_language_tag(after_open).trim().to_string();
    }

    if let Some(inner) = trimmed.strip_prefix('`').and_then(|s| s.strip_suffix('`')) {
        if !inner.contains('`') {
            return inner.trim().to_string();
        }
    }

    trimmed.to_string()
}

fn strip_fence_language_tag(block: &str) -> &str {
    if let Some((first_line, rest)) = block.split_once('\n') {
        let tag = first_line.trim();
        let is_lang_tag = !tag.is_empty()
            && tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '+');
        if tag.is_empty() || is_lang_tag {
            return rest;
        }
        return block;
    }

    // Single-line fenced block like ```axiom x + 1```
    let trimmed = block.trim();
    if let Some((tag, rest)) = trimmed.split_once(char::is_whitespace) {
        if matches!(
            tag.to_ascii_lowercase().as_str(),
            "axiom" | "ax" | "rust" | "rs"
        ) {
            return rest;
        }
    }
    trimmed
}

/// Invoke local Codex-CLI non-interactively to generate a solution under ProcessSupervisor watchdog.
pub fn call_codex_cli(prompt: &str, codex_bin: &Path) -> Result<String, String> {
    let timeout_ms = std::env::var("AXIOM_CODEX_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(30_000);
    call_codex_cli_with_timeout(prompt, codex_bin, timeout_ms)
}

/// Invoke local Codex-CLI non-interactively with an explicit watchdog timeout in milliseconds.
pub fn call_codex_cli_with_timeout(
    prompt: &str,
    codex_bin: &Path,
    timeout_ms: u32,
) -> Result<String, String> {
    let mut cmd = Command::new(codex_bin);
    cmd.args([
        "exec",
        "--ephemeral",
        "--skip-git-repo-check",
        "--ignore-user-config",
        "-s",
        "read-only",
    ]);

    let policy = axiom_smt::TimeoutPolicy::from_millis(timeout_ms);
    let output = axiom_smt::execute_supervised_command(cmd, Some(prompt.as_bytes()), policy)
        .map_err(|e| format!("codex supervisor execution failed: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "codex execution failed (status: {:?}): {stderr}",
            output.status.code()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(clean_expression_output(&stdout))
}

/// Solve and self-heal using a named engine (`mock`, `codex`, `openai`, `anthropic`, `gemini`, `ollama`, or `openai-compat`).
pub fn solve_and_heal_with_engine(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    engine: &str,
    max_steps: usize,
) -> Result<AutoHealOutcome, PoolError> {
    let config = SolveConfig {
        engine: engine.to_string(),
        max_steps,
        ..SolveConfig::default()
    };
    solve_and_heal_with_config(pool, hole_id, &config)
}

pub(crate) fn solve_and_heal_mock(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    task: &HoleTask,
    max_steps: usize,
) -> Result<AutoHealOutcome, PoolError> {
    let param_name = task
        .parameters
        .first()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "x".to_string());

    solve_and_heal_with_strategy(pool, hole_id, max_steps, move |step, ce| {
        if step == 0 || ce.is_none() {
            param_name.clone()
        } else {
            // 反例自愈：构建具有分支防护的正确解
            format!(
                "match {} < 0 {{ true => -{}, false => {} }}",
                param_name, param_name, param_name
            )
        }
    })
}

pub(crate) fn solve_and_heal_codex(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    task: &HoleTask,
    max_steps: usize,
    enhance: bool,
) -> Result<AutoHealOutcome, PoolError> {
    let codex_bin = find_codex_binary().ok_or_else(|| {
        PoolError::CasFailure("codex-cli executable not found in PATH or npm default".into())
    })?;

    if pool.hole_status(hole_id).is_none() {
        return Err(PoolError::UnknownHole(hole_id.to_string()));
    }

    let mut tracker = RepairTracker::default();
    let mut history = Vec::new();
    let mut last_counter_example: Option<String> = None;
    let mut last_failed_obligations: Vec<ObligationReport> = Vec::new();
    let mut last_cand: Option<String> = None;
    let mut final_solution = None;
    let mut success = false;
    let mut total_steps = 0;

    for step in 0..max_steps {
        total_steps += 1;
        let prompt = build_hole_prompt_with_obligations(
            task,
            last_cand.as_deref(),
            last_counter_example.as_deref(),
            &last_failed_obligations,
        );
        let candidate = match call_codex_cli(&prompt, &codex_bin) {
            Ok(solution) => {
                last_cand = Some(solution.clone());
                solution
            }
            Err(err) => {
                eprintln!("[Codex Engine Error] {err}");
                "0".to_string()
            }
        };

        match pool.submit_solution_with_outcome(hole_id, &candidate, "axiom-agent") {
            Ok(outcome) => {
                tracker.reset();
                let dto = outcome.to_dto(hole_id);
                let is_verified =
                    dto.proved && pool.hole_status(hole_id) == Some(HoleStatus::Verified);
                let failure_kind = if is_verified {
                    None
                } else {
                    Some(classify_smt_failure_kind(&outcome.smt_result))
                };
                let record = HealStepRecord {
                    step,
                    candidate_solution: candidate.clone(),
                    status: dto.status,
                    counter_example: dto.counter_example.clone(),
                    reason: dto.reason.clone(),
                    proved: dto.proved,
                    failure_kind,
                    failed_obligations: dto.failed_obligations.clone(),
                };
                history.push(record);

                if is_verified {
                    final_solution = Some(candidate);
                    success = true;
                    break;
                }

                last_counter_example = dto.counter_example.or(dto.reason);
                last_failed_obligations = dto.failed_obligations;
            }
            Err(
                err @ (PoolError::Parse(_)
                | PoolError::EffectViolation(_)
                | PoolError::TypeError(_)
                | PoolError::CandidateContainsHole(_)),
            ) => {
                if matches!(err, PoolError::Parse(_)) {
                    last_cand = None;
                }
                let (feedback, reason) =
                    tracker.feedback(&err, &candidate, enhance && step + 1 < max_steps);
                let record = HealStepRecord {
                    step,
                    candidate_solution: if matches!(err, PoolError::Parse(_)) {
                        "[invalid expression]".into()
                    } else {
                        candidate.clone()
                    },
                    status: SubmitStatus::Rejected,
                    counter_example: None,
                    reason: Some(reason),
                    proved: false,
                    failure_kind: Some(classify_pool_error_kind(&err)),
                    failed_obligations: Vec::new(),
                };
                last_counter_example = Some(feedback);
                last_failed_obligations.clear();
                history.push(record);
            }
            Err(other_err) => {
                return Err(other_err);
            }
        }
    }

    let healing_kind = classify_healing_kind(&history, success);
    Ok(AutoHealOutcome {
        hole_id: hole_id.to_string(),
        success,
        final_solution,
        total_steps,
        healing_kind,
        repeated_errors: tracker.repeated,
        strategy_switches: tracker.switches,
        history,
    })
}
