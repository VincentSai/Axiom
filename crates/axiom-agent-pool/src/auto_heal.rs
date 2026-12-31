//! SMT counter-example guided auto-healing workflow for Axiom holes.
//!
//! Provides automated single-step and iterative self-healing loops for hole tasks,
//! orchestrating external Agent/LLM engines (Mock, Codex, OpenAI, Anthropic, Gemini, Ollama, OpenAI-compat) with strict formal SMT verification.

use std::collections::{HashMap, HashSet};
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
    /// Original rejected step when an equivalent AST was generated again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<usize>,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Success,
    #[default]
    CallBudgetExhausted,
    Stalled,
    VacuousContract,
    InfrastructureError,
}

/// Selects the presentation of an existing rejection, never the proof policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackMode {
    #[default]
    Full,
    Compact,
}

impl std::str::FromStr for FeedbackMode {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "full" => Ok(Self::Full),
            "compact" => Ok(Self::Compact),
            _ => Err("expected full or compact"),
        }
    }
}

/// Unknown usage stays unknown. A missing provider counter never means zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl TokenUsage {
    fn add(&mut self, call: Self) {
        fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
            a?.checked_add(b?)
        }
        self.prompt_tokens = sum(self.prompt_tokens, call.prompt_tokens);
        self.completion_tokens = sum(self.completion_tokens, call.completion_tokens);
        self.total_tokens = sum(self.total_tokens, call.total_tokens);
    }
}

/// Aggregated outcome of an auto-heal workflow execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredOutcome")]
pub struct AutoHealOutcome {
    pub feedback_mode: FeedbackMode,
    /// UTF-8 bytes of the system and user text for each attempted prompt.
    /// Custom strategies that receive only a diagnostic do not send prompts.
    pub prompt_bytes: Vec<usize>,
    pub hole_id: String,
    pub success: bool,
    /// The exact verified source for application. Only report output is redacted.
    #[serde(serialize_with = "serialize_solution")]
    pub final_solution: Option<String>,
    pub total_steps: usize,
    pub stop_reason: StopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infrastructure_error: Option<String>,
    #[serde(flatten)]
    pub usage: TokenUsage,
    pub model_calls: usize,
    pub strict_submissions: usize,
    pub duplicate_candidates: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healing_kind: Option<HealingKind>,
    pub history: Vec<HealStepRecord>,
    pub repeated_errors: usize,
    pub strategy_switches: usize,
}

// Legacy reports recorded success and total_steps before stop reasons and
// model call counts existed. Derive only absent fields from that evidence.
#[derive(Deserialize)]
struct StoredOutcome {
    #[serde(default)]
    feedback_mode: FeedbackMode,
    #[serde(default)]
    prompt_bytes: Vec<usize>,
    hole_id: String,
    success: bool,
    final_solution: Option<String>,
    total_steps: usize,
    stop_reason: Option<StopReason>,
    infrastructure_error: Option<String>,
    #[serde(flatten)]
    usage: TokenUsage,
    model_calls: Option<usize>,
    #[serde(default)]
    strict_submissions: usize,
    #[serde(default)]
    duplicate_candidates: usize,
    healing_kind: Option<HealingKind>,
    history: Vec<HealStepRecord>,
    #[serde(default)]
    repeated_errors: usize,
    #[serde(default)]
    strategy_switches: usize,
}

impl From<StoredOutcome> for AutoHealOutcome {
    fn from(report: StoredOutcome) -> Self {
        Self {
            feedback_mode: report.feedback_mode,
            prompt_bytes: report.prompt_bytes,
            hole_id: report.hole_id,
            success: report.success,
            final_solution: report.final_solution,
            total_steps: report.total_steps,
            stop_reason: report.stop_reason.unwrap_or(if report.success {
                StopReason::Success
            } else {
                StopReason::CallBudgetExhausted
            }),
            infrastructure_error: report.infrastructure_error,
            usage: report.usage,
            model_calls: report.model_calls.unwrap_or(report.total_steps),
            strict_submissions: report.strict_submissions,
            duplicate_candidates: report.duplicate_candidates,
            healing_kind: report.healing_kind,
            history: report.history,
            repeated_errors: report.repeated_errors,
            strategy_switches: report.strategy_switches,
        }
    }
}

fn serialize_solution<S: serde::Serializer>(
    solution: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    solution
        .as_deref()
        .map(RepairOptions::redact_tokens)
        .serialize(serializer)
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

/// Track sites across intervening errors without carrying a hint to a different site.
#[derive(Default)]
struct RepairTracker {
    sites: HashMap<String, usize>,
    pub repeated: usize,
    pub switches: usize,
    exhausted: bool,
}

impl RepairTracker {
    pub fn rejection(
        &mut self,
        step: usize,
        err: &PoolError,
        candidate: String,
        can_switch: bool,
    ) -> (String, HealStepRecord) {
        let (feedback, reason) = self.feedback(err, &candidate, can_switch);
        (
            feedback,
            HealStepRecord {
                step,
                duplicate_of: None,
                candidate_solution: if matches!(err, PoolError::Parse(_)) {
                    "[invalid expression]".into()
                } else {
                    candidate
                },
                status: SubmitStatus::Rejected,
                counter_example: None,
                reason: Some(reason),
                proved: false,
                failure_kind: Some(classify_pool_error_kind(err)),
                failed_obligations: Vec::new(),
            },
        )
    }

    fn feedback(&mut self, err: &PoolError, candidate: &str, can_switch: bool) -> (String, String) {
        let (mut feedback, reason) = format_rejection_feedback(err, candidate);
        let PoolError::Parse(error) = err else {
            return (feedback, reason);
        };
        let diag = crate::SyntaxDiagnostic::new(error, candidate);
        let attempts = self.sites.entry(diag.site_id).or_default();
        *attempts += 1;
        self.exhausted = *attempts > 2 || (*attempts == 2 && !can_switch);
        if *attempts > 1 {
            self.repeated += 1;
            if *attempts == 2 && can_switch {
                let example = match diag.structure.as_str() {
                    "match_arm" => "match flag { true => 1, false => 0 }",
                    "record_field" => "Point { x: 1, y: 2 }",
                    "call_argument" => "combine(first, second)",
                    _ => "Check the innermost expression and close each delimiter.",
                };
                feedback.push_str(&format!("\nMinimal example: {example}\nRepair only the innermost {} at {}:{} and preserve the other branches. Keep the contract unchanged.", diag.structure, diag.line, diag.column));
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
            "Effect violation".to_string(),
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
    run_repair(pool, hole_id, max_steps, enhance, |step, feedback, _| {
        Ok(strategy(step, feedback.summary().as_deref()))
    })
}

/// Keep at most four models in a prompt. Prefer distinct failure categories
/// (e.g. an overflow and a failed postcondition) when replacing old entries.
#[derive(Default)]
struct WitnessMemory {
    seen: HashSet<axiom_db::NodeHash>,
    reports: Vec<ObligationReport>,
}

impl WitnessMemory {
    const LIMIT: usize = 4;

    fn remember(&mut self, reports: Vec<ObligationReport>) {
        for report in reports {
            let ObligationOutcome::Failed { counter_example } = &report.outcome else {
                continue;
            };
            let key = axiom_db::compute_hash(
                "witness",
                &(&report.id, &report.kind, counter_example.assignments()),
            );
            // The lifetime set counts omissions. Only the bounded window
            // determines whether this model is present in the next prompt.
            if !self.seen.insert(key) {
                self.reports.retain(|old| {
                    old.id != report.id || old.kind != report.kind || old.outcome != report.outcome
                });
            }
            self.reports.push(report);
            if self.reports.len() > Self::LIMIT {
                let remove = self
                    .reports
                    .iter()
                    .enumerate()
                    .position(|(i, older)| {
                        self.reports[i + 1..].iter().any(|newer| {
                            std::mem::discriminant(&newer.kind)
                                == std::mem::discriminant(&older.kind)
                        })
                    })
                    .unwrap_or(0);
                self.reports.remove(remove);
            }
        }
    }
}

pub(crate) struct RepairFeedback {
    task: HoleTask,
    message: Option<String>,
    candidate: Option<String>,
    obligations: Vec<ObligationReport>,
}

impl RepairFeedback {
    fn summary(&self) -> Option<String> {
        let mut message = self.message.clone()?;
        append_obligations(&mut message, &self.obligations);
        Some(message)
    }

    fn prompt(&self, mode: FeedbackMode) -> String {
        let task = &self.task;
        if mode == FeedbackMode::Compact && self.message.is_some() {
            let mut diagnostic = self.summary().unwrap_or_default();
            if let Some(candidate) = &self.candidate {
                // Keep evidence intact. Omit the entire optional expression at
                // the byte limit instead of cutting inside a literal or token.
                if candidate.len() > 2048 {
                    diagnostic.push_str(&format!(
                        "\nPrevious expression omitted ({} bytes).",
                        candidate.len()
                    ));
                } else {
                    diagnostic.push_str(&format!("\nPrevious expression: {candidate}"));
                }
            }
            diagnostic.push_str("\nKeep models separate. Fix only the expression. Keep contracts and permissions unchanged.");
            return build_prompt(task, None, None, &[], Some(&diagnostic), mode);
        }
        match self.candidate.as_deref() {
            Some(candidate) => build_hole_prompt_with_obligations(
                task,
                Some(candidate),
                self.message.as_deref(),
                &self.obligations,
            ),
            None => build_prompt(
                task,
                None,
                None,
                &[],
                self.summary().as_deref(),
                FeedbackMode::Full,
            ),
        }
    }
}

pub(crate) struct RepairOptions {
    pub max_steps: usize,
    pub enhance: bool,
    pub mode: FeedbackMode,
    pub secrets: Vec<String>,
}

impl RepairOptions {
    // Redact the presentation only. Verification always sees the original AST.
    fn redact(&self, mut text: String) -> String {
        for secret in &self.secrets {
            text = text.replace(secret, "[REDACTED]");
        }
        Self::redact_tokens(&text)
    }

    fn redact_tokens(text: &str) -> String {
        let delimiter = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.');
        let mut result = String::with_capacity(text.len());
        let mut credential_follows = false;
        for part in text.split_inclusive(delimiter) {
            let token = part.trim_end_matches(delimiter);
            if token.is_empty() {
                result.push_str(part);
                continue;
            }
            let value = token.trim_end_matches('.');
            if (value.starts_with("sk-") && value.len() >= 19)
                || (value.starts_with("AIza") && value.len() >= 24)
                || (credential_follows && value.len() >= 12)
            {
                result.push_str("[REDACTED]");
                result.push_str(&part[value.len()..]);
            } else {
                result.push_str(part);
            }
            credential_follows = matches!(
                value.to_ascii_lowercase().as_str(),
                "bearer" | "x-api-key" | "x-goog-api-key" | "api_key" | "api-key" | "apikey"
            ) || (value.eq_ignore_ascii_case("key") && part.ends_with('='));
        }
        result
    }
}

pub(crate) fn run_prompt_repair(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    options: RepairOptions,
    system: &str,
    mut generate: impl FnMut(bool, &str, &mut TokenUsage) -> Result<String, PoolError>,
) -> Result<AutoHealOutcome, PoolError> {
    let mut sizes = Vec::new();
    let mut outcome = run_repair(
        pool,
        hole_id,
        options.max_steps,
        options.enhance,
        |_, feedback, usage| {
            let prompt = options.redact(feedback.prompt(options.mode));
            sizes.push(system.len() + prompt.len());
            let candidate = generate(feedback.message.is_some(), &prompt, usage)?;
            if options
                .secrets
                .iter()
                .any(|secret| candidate.contains(secret))
            {
                return Err(PoolError::CasFailure(
                    "Provider response contained a configured credential and was discarded.".into(),
                ));
            }
            Ok(candidate)
        },
    )?;
    for step in &mut outcome.history {
        step.candidate_solution = options.redact(std::mem::take(&mut step.candidate_solution));
        step.reason = step.reason.take().map(|reason| options.redact(reason));
    }
    outcome.infrastructure_error = outcome.infrastructure_error.map(|err| options.redact(err));
    outcome.feedback_mode = options.mode;
    outcome.prompt_bytes = sizes;
    Ok(outcome)
}

// Strict submission still seals and verifies its own solver. Pin the source
// as well, so a replacement during generation cannot inherit prior rejections.
fn solver_fingerprint() -> Result<(PathBuf, String), String> {
    if std::env::var_os("AXIOM_Z3_PATH").is_some_and(|p| !Path::new(&p).is_file()) {
        return Err("Configured solver executable is unavailable".into());
    }
    let path = axiom_smt::find_z3_executable().ok_or("Verification solver unavailable")?;
    let digest =
        axiom_smt::compute_file_sha256(&path).ok_or("Cannot fingerprint the solver executable")?;
    Ok((path, digest))
}

struct RepairContext {
    tracker: RepairTracker,
    feedback: RepairFeedback,
    witnesses: WitnessMemory,
    rejected: HashMap<axiom_db::NodeHash, usize>,
}

impl RepairContext {
    fn new(pool: &AgentTaskPool, hole_id: &str) -> Result<Self, PoolError> {
        let task = pool
            .task_for_hole(hole_id)
            .cloned()
            .ok_or_else(|| PoolError::UnknownHole(hole_id.into()))?;
        Ok(Self {
            tracker: RepairTracker::default(),
            feedback: RepairFeedback {
                task,
                message: None,
                candidate: None,
                obligations: Vec::new(),
            },
            witnesses: WitnessMemory::default(),
            rejected: HashMap::new(),
        })
    }

    fn refresh(&mut self, pool: &mut AgentTaskPool) -> Result<(), PoolError> {
        if pool.refresh_for_heal()? {
            // Only run-wide counters survive a change of proof context.
            let mut fresh = Self::new(pool, &self.feedback.task.hole_id)?;
            fresh.tracker.repeated = self.tracker.repeated;
            fresh.tracker.switches = self.tracker.switches;
            *self = fresh;
        }
        Ok(())
    }
}

/// One solve owns its entire rejection history. A fresh solve always starts empty,
/// even if the same hole was previously attempted on this pool.
pub(crate) fn run_repair(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    max_steps: usize,
    enhance: bool,
    mut generate: impl FnMut(usize, &RepairFeedback, &mut TokenUsage) -> Result<String, PoolError>,
) -> Result<AutoHealOutcome, PoolError> {
    match pool.hole_status(hole_id) {
        None => return Err(PoolError::UnknownHole(hole_id.into())),
        Some(HoleStatus::Verified) => return Err(PoolError::AlreadyResolved(hole_id.into())),
        _ => {}
    }
    let mut context = RepairContext::new(pool, hole_id)?;
    let mut history: Vec<HealStepRecord> = Vec::new();
    let mut strict_submissions = 0;
    let mut duplicate_candidates = 0;
    let mut final_solution = None;
    let mut usage = TokenUsage {
        prompt_tokens: Some(0),
        completion_tokens: Some(0),
        total_tokens: Some(0),
    };
    let mut stop_reason = StopReason::CallBudgetExhausted;
    let mut infrastructure_error = None;
    let mut model_calls = 0;
    let solver = solver_fingerprint();

    for step in 0..max_steps {
        if let Err(err) = context.refresh(pool) {
            infrastructure_error = Some(err.to_string());
            break;
        }
        if let Err(reason) = &solver {
            infrastructure_error = Some(reason.clone());
            break;
        }
        let mut call = TokenUsage::default();
        model_calls += 1;
        let response = generate(step, &context.feedback, &mut call);
        usage.add(call);
        let candidate = match response {
            Ok(text) if !text.trim().is_empty() => text,
            Ok(_) => {
                infrastructure_error = Some("Provider returned an empty expression".into());
                break;
            }
            Err(err) => {
                infrastructure_error = Some(err.to_string());
                break;
            }
        };
        if let Err(err) = context.refresh(pool) {
            infrastructure_error = Some(err.to_string());
            break;
        }
        if solver_fingerprint() != solver {
            infrastructure_error =
                Some("Verification solver executable changed during repair".into());
            break;
        }
        let RepairContext {
            tracker,
            feedback,
            witnesses,
            rejected,
        } = &mut context;
        let parsed = axiom_parser::parse_strict_expr(&candidate);
        let key = parsed.as_ref().ok().map(axiom_db::compute_expr_hash);
        if let Some(&original) = key.as_ref().and_then(|key| rejected.get(key)) {
            duplicate_candidates += 1;
            let mut record = history[original].clone();
            record.step = step;
            record.duplicate_of = Some(original);
            record.candidate_solution = candidate;
            history.push(record);
            if step + 1 < max_steps {
                stop_reason = StopReason::Stalled;
            }
            break;
        }

        let submission = match parsed {
            Ok(solution) => {
                strict_submissions += 1;
                pool.submit_parsed_candidate(
                    hole_id,
                    &candidate,
                    Ok(solution),
                    "axiom-agent",
                    crate::PoolVerificationPolicy::StrictProved,
                )
            }
            Err(err) => Err(PoolError::Parse(err)),
        };
        match submission {
            Ok(outcome) => {
                let dto = outcome.to_dto(hole_id);
                let verified =
                    dto.proved && pool.hole_status(hole_id) == Some(HoleStatus::Verified);
                if !verified && dto.status != SubmitStatus::Rejected {
                    infrastructure_error = Some(
                        dto.reason
                            .unwrap_or_else(|| "Missing strict proof or receipt".into()),
                    );
                    break;
                }
                if let Some(reason) =
                    dto.failed_obligations
                        .iter()
                        .find_map(|ob| match &ob.outcome {
                            ObligationOutcome::Unknown(reason)
                            | ObligationOutcome::Skipped(reason) => Some(reason),
                            _ => None,
                        })
                {
                    infrastructure_error =
                        Some(format!("Incomplete obligation verification: {reason}"));
                    break;
                }
                history.push(HealStepRecord {
                    step,
                    duplicate_of: None,
                    candidate_solution: candidate.clone(),
                    status: dto.status,
                    counter_example: dto.counter_example.clone(),
                    reason: dto.reason.clone(),
                    proved: verified,
                    failure_kind: (!verified)
                        .then(|| classify_smt_failure_kind(&outcome.smt_result)),
                    failed_obligations: dto.failed_obligations.clone(),
                });
                if verified {
                    final_solution = Some(candidate);
                    stop_reason = StopReason::Success;
                    break;
                }
                if matches!(outcome.smt_result, SmtResult::VacuousContract { .. }) {
                    stop_reason = StopReason::VacuousContract;
                    break;
                }
                rejected.insert(key.expect("submitted AST"), step);
                witnesses.remember(dto.failed_obligations);
                feedback.obligations.clone_from(&witnesses.reports);
                let omitted = witnesses.seen.len() - witnesses.reports.len();
                feedback.message = if witnesses.reports.is_empty() {
                    dto.counter_example
                        .filter(|value| !value.is_empty())
                        .or(dto.reason)
                } else if omitted > 0 {
                    Some(format!("Separate models below ({omitted} omitted)."))
                } else {
                    Some("See the separate models below.".into())
                };
                feedback.candidate = Some(candidate);
            }
            Err(
                err @ (PoolError::Parse(_)
                | PoolError::EffectViolation(_)
                | PoolError::TypeError(_)
                | PoolError::CandidateContainsHole(_)),
            ) => {
                if let Some(key) = key {
                    rejected.insert(key, step);
                }
                feedback.candidate = None;
                let (message, record) =
                    tracker.rejection(step, &err, candidate, enhance && step + 1 < max_steps);
                let omitted = witnesses.seen.len() - witnesses.reports.len();
                let prior = if witnesses.reports.is_empty() {
                    String::new()
                } else {
                    format!("\nPreviously failed obligations from earlier candidates ({omitted} omitted). Keep their inputs separate.")
                };
                feedback.message = Some(format!("{message}\nEdit the expression only. Keep the contract and permissions unchanged. Target return type: {}. Allowed effects: {:?}. Pure helpers: {:?}.{prior}",
                    feedback.task.return_type, feedback.task.allowed_effects, feedback.task.available_helpers.iter().map(|helper| &helper.name).collect::<Vec<_>>()
                ));
                history.push(record);
                if tracker.exhausted && step + 1 < max_steps {
                    stop_reason = StopReason::Stalled;
                    break;
                }
            }
            Err(err) => {
                infrastructure_error = Some(err.to_string());
                break;
            }
        }
    }

    let success = final_solution.is_some();
    Ok(AutoHealOutcome {
        feedback_mode: FeedbackMode::Full,
        prompt_bytes: Vec::new(),
        hole_id: hole_id.to_string(),
        success,
        final_solution,
        total_steps: model_calls,
        usage,
        stop_reason: if infrastructure_error.is_some() {
            StopReason::InfrastructureError
        } else {
            stop_reason
        },
        infrastructure_error,
        model_calls,
        strict_submissions,
        duplicate_candidates,
        healing_kind: classify_healing_kind(&history, success),
        repeated_errors: context.tracker.repeated,
        strategy_switches: context.tracker.switches,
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
    build_prompt(
        task,
        last_candidate,
        counter_example,
        failed_obligations,
        None,
        FeedbackMode::Full,
    )
}

fn build_prompt(
    task: &HoleTask,
    last_candidate: Option<&str>,
    counter_example: Option<&str>,
    failed_obligations: &[ObligationReport],
    diagnostic: Option<&str>,
    mode: FeedbackMode,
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

    if mode == FeedbackMode::Full {
        prompt.push_str("\nAxiom Syntax Rules:\n");
        prompt.push_str("  - Pure `if cond { a } else { b }` expressions ALWAYS require braces `{ ... }` and an `else` branch (NEVER write `if ... then ...` or `cond ? a : b`).\n");
        prompt.push_str("  - Use `0.0d` suffix for Decimal literals; NEVER mix Decimal with Float, and NEVER mix Decimal with Int in `+`, `-`, `%` (only `*` and `/` allow Decimal/Int scaling).\n");
        prompt.push_str("  - Use `Enum.Variant` dot syntax for constructors and `match` patterns (e.g., `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`, `Fee.Flat(1.0d)`, `match x { Pat => expr, _ => fallback }`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match`), and NO record destructuring (`match v { Type { a, b } => ... }` is invalid — use dot access `v.a`, `v.b`).\n");
        prompt.push_str("  - Records: construct `Type { field: val }` and immutable update `{ ...rec, field: val }` or `Type { ...rec, field: val }`.\n");
        prompt
            .push_str("  - Blocks: `{ let a = e; tail }` (no loops, no mutation, no `return`).\n");
        prompt.push_str("  - Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`.\n");
        prompt.push_str("  - Overflow-safe scaled division: `mul_div_floor(a, b, c)` computes exact `floor(a * b / c)` for `Int` or `Decimal` `a` (with `Int` `b`, `c`, requiring `c > 0`), returning the same type as `a`.\n");
    }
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

    if let Some(message) = diagnostic {
        prompt.push_str(&format!("\nCandidate diagnostic:\n{message}\n"));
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
        append_obligations(&mut prompt, failed_obligations);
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

fn append_obligations(prompt: &mut String, failed_obligations: &[ObligationReport]) {
    if !failed_obligations.is_empty() {
        prompt.push_str("\nFailed Proof Obligations:\n");
        for ob in failed_obligations {
            prompt.push_str(&format!(
                "  - [{}] {:?}: {}\n",
                ob.id, ob.kind, ob.description
            ));
            match &ob.outcome {
                ObligationOutcome::Failed { counter_example }
                    if counter_example.assignments().is_empty() =>
                {
                    prompt.push_str("      Counter-Example: unavailable\n");
                }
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
        return Err(format!(
            "codex execution failed (status: {:?})",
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
    options: RepairOptions,
) -> Result<AutoHealOutcome, PoolError> {
    let param_name = task
        .parameters
        .first()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "x".to_string());

    run_prompt_repair(pool, hole_id, options, "", move |repair, _, _| {
        if !repair {
            Ok(param_name.clone())
        } else {
            // 反例自愈：构建具有分支防护的正确解
            Ok(format!(
                "match {} < 0 {{ true => -{}, false => {} }}",
                param_name, param_name, param_name
            ))
        }
    })
}

pub(crate) fn solve_and_heal_codex(
    pool: &mut AgentTaskPool,
    hole_id: &str,
    options: RepairOptions,
) -> Result<AutoHealOutcome, PoolError> {
    let codex_bin = find_codex_binary().ok_or_else(|| {
        PoolError::CasFailure("codex-cli executable not found in PATH or npm default".into())
    })?;

    run_prompt_repair(pool, hole_id, options, "", |_, prompt, _| {
        call_codex_cli(prompt, &codex_bin).map_err(PoolError::CasFailure)
    })
}
