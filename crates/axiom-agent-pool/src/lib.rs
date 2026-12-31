//! Coordination of independently produced implementations for holes in an Axiom module.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use axiom_ast::{Expr, Module};
use axiom_db::{
    compute_contract_hash, compute_envelope_hash, compute_expr_hash, compute_function_hash,
    AstDatabase, Candidate, CasError, CommitRecord, DraftCasExpectation, NodeHash, ProofLevel,
    TaskEnvelope,
};
pub use axiom_hole_extractor::HoleTask;
use axiom_hole_extractor::{extract_holes, extract_holes_with_sources};
use axiom_parser::{
    load_module_with_imports, parse_expr, parse_module, parse_strict_expr, LoadError, ParseError,
};
use axiom_smt::verify_function_with_obligations;
pub use axiom_smt::{ObligationOutcome, ObligationReport, SmtResult};
use serde::{Deserialize, Serialize};

use axiom_ast::merge::{merge_modules_3way, AstConflictReport};
use axiom_smt::cascade::verify_dependent_closure;

mod syntax;
pub use syntax::SyntaxDiagnostic;
pub mod auto_heal;
pub mod llm;

pub use auto_heal::{classify_healing_kind, HealFailureKind, HealingKind};
pub use llm::{solve_and_heal_with_config, LlmProvider, SolveConfig};

/// Detailed status tag of submitting a hole solution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SubmitStatus {
    Accepted,
    Provisional,
    Rejected,
    Unknown,
    Skipped,
}

impl fmt::Display for SubmitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Accepted => write!(f, "ACCEPTED"),
            Self::Provisional => write!(f, "PROVISIONAL"),
            Self::Rejected => write!(f, "REJECTED"),
            Self::Unknown => write!(f, "UNKNOWN"),
            Self::Skipped => write!(f, "SKIPPED"),
        }
    }
}

/// Detailed outcome of submitting a hole solution, including SMT verification and CAS events.
#[derive(Debug, Clone, PartialEq)]
pub struct SubmitOutcome {
    pub smt_result: SmtResult,
    pub cas_events: Vec<CasEvent>,
    pub upgraded_to_verified: bool,
    pub conflict_report: Option<AstConflictReport>,
    pub failed_obligations: Vec<ObligationReport>,
}

/// Serializable Data Transfer Object for SubmitOutcome, decoupling clients/CLI from internal domain types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubmitOutcomeDto {
    pub hole: String,
    pub status: SubmitStatus,
    pub proved: bool,
    pub upgraded_to_verified: bool,
    pub solver: Option<String>,
    pub solver_version: Option<String>,
    pub obligations_checked: Option<usize>,
    pub cas_events: Vec<CasEvent>,
    pub counter_example: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counter_example_exact: Option<axiom_smt::counterexample::Assignments>,
    pub reason: Option<String>,
    pub conflict_report: Option<AstConflictReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_obligations: Vec<ObligationReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syntax: Option<SyntaxDiagnostic>,
}

impl SubmitOutcomeDto {
    /// Convert candidate-level `PoolError`s into a structured rejected DTO with
    /// actionable `error_kind` and single-line `repair_hint`.
    /// Returns `None` for infrastructural errors (`UnknownHole`, `AlreadyResolved`, `CAS`, etc.).
    pub fn from_pool_error(hole_id: &str, err: &PoolError, candidate_source: &str) -> Option<Self> {
        let error_kind = match err {
            PoolError::Parse(_) => "parse_error",
            PoolError::TypeError(_) => "type_error",
            PoolError::EffectViolation(_) => "effect_violation",
            PoolError::CandidateContainsHole(_) => "candidate_contains_hole",
            PoolError::UnknownHole(_)
            | PoolError::AlreadyResolved(_)
            | PoolError::MissingHole(_)
            | PoolError::Incomplete(_)
            | PoolError::InsufficientEvidence { .. }
            | PoolError::Load(_)
            | PoolError::CasFailure(_)
            | PoolError::ModuleVerificationFailed { .. } => return None,
        };
        let syntax = if let PoolError::Parse(e) = err {
            Some(SyntaxDiagnostic::new(e, candidate_source))
        } else {
            None
        };
        let repair_hint = diagnose_pool_error_hint(err, candidate_source).or_else(|| {
            syntax
                .as_ref()
                .map(|_| "Check the expression and delimiters at the indicated position.".into())
        });
        Some(Self {
            hole: hole_id.to_string(),
            status: SubmitStatus::Rejected,
            proved: false,
            upgraded_to_verified: false,
            solver: None,
            solver_version: None,
            obligations_checked: None,
            cas_events: Vec::new(),
            counter_example: None,
            counter_example_exact: None,
            reason: Some(
                syntax
                    .as_ref()
                    .map_or_else(|| err.to_string(), |s| format!("Syntax parse error: {s}")),
            ),
            syntax,
            conflict_report: None,
            failed_obligations: Vec::new(),
            error_kind: Some(error_kind.to_string()),
            repair_hint,
        })
    }
}

impl SubmitOutcome {
    fn cascade_failure(
        report: axiom_smt::cascade::CascadeVerificationReport,
        mut cas_events: Vec<CasEvent>,
    ) -> Self {
        // Select the first failed function in source order, preferring a concrete
        // counterexample. Pending dependents are never representative failures.
        let first = report
            .failures
            .iter()
            .filter_map(|f| report.results.get(&f.function_name))
            .min_by_key(|result| !matches!(result, SmtResult::CounterExample(_)))
            .cloned()
            .unwrap_or_else(|| SmtResult::Unknown("cascade verification failed".into()));
        cas_events.push(CasEvent::CascadeVerificationFailed {
            failed_functions: report
                .failures
                .iter()
                .map(|f| f.function_name.clone())
                .collect(),
            reasons: report
                .failures
                .iter()
                .map(|f| format!("{} -> {}: {}", f.trigger_symbol, f.function_name, f.reason))
                .collect(),
        });
        Self {
            smt_result: first,
            cas_events,
            upgraded_to_verified: false,
            conflict_report: None,
            failed_obligations: report
                .failures
                .into_iter()
                .flat_map(|f| f.failed_obligations)
                .collect(),
        }
    }

    pub fn to_dto(&self, hole_id: &str) -> SubmitOutcomeDto {
        let (status, proved, solver, version, obligations_checked, counter_example, reason) =
            match &self.smt_result {
                SmtResult::Proved {
                    solver,
                    version,
                    obligations_checked,
                    ..
                } => (
                    SubmitStatus::Accepted,
                    true,
                    Some(solver.clone()),
                    Some(version.clone()),
                    Some(*obligations_checked),
                    None,
                    None,
                ),
                SmtResult::CounterExample(ce) => (
                    SubmitStatus::Rejected,
                    false,
                    None,
                    None,
                    None,
                    Some(ce.to_string()),
                    Some("SMT counterexample found violating contract".to_string()),
                ),
                SmtResult::Sampled { points_checked } => (
                    SubmitStatus::Provisional,
                    false,
                    None,
                    None,
                    Some(*points_checked),
                    None,
                    Some("candidate sampled without strict proof".to_string()),
                ),
                SmtResult::VacuousContract { reason } => (
                    SubmitStatus::Rejected,
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(format!("vacuous contract: {reason}")),
                ),
                SmtResult::Unknown(reason) => (
                    SubmitStatus::Unknown,
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(format!("solver unknown: {reason}")),
                ),
                SmtResult::Skipped(reason) => (
                    SubmitStatus::Skipped,
                    false,
                    None,
                    None,
                    None,
                    None,
                    Some(format!("verification skipped: {reason}")),
                ),
            };

        SubmitOutcomeDto {
            hole: hole_id.to_string(),
            status,
            proved,
            upgraded_to_verified: self.upgraded_to_verified,
            solver,
            solver_version: version,
            obligations_checked,
            cas_events: self.cas_events.clone(),
            counter_example,
            counter_example_exact: match &self.smt_result {
                SmtResult::CounterExample(ce) => Some(ce.assignments().clone()),
                _ => None,
            },
            reason,
            conflict_report: self.conflict_report.clone(),
            failed_obligations: self.failed_obligations.clone(),
            error_kind: None,
            repair_hint: None,
            syntax: None,
        }
    }
}

/// Structured CAS event emitted during candidate submission and concurrent resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CasEvent {
    StaleRootDetected {
        expected: Option<NodeHash>,
        current: Option<NodeHash>,
    },
    RebaseSucceeded {
        rebased_root: NodeHash,
        attempts: usize,
    },
    Ast3WayRebaseSucceeded {
        rebased_root: NodeHash,
        cascade_verified_count: usize,
    },
    AstMergeConflict {
        conflict_count: usize,
        summary: String,
    },
    CascadeVerificationFailed {
        failed_functions: Vec<String>,
        reasons: Vec<String>,
    },
}

/// Detailed outcome of reverifying an unproved hole task against the current Verification Profile.
#[derive(Debug, Clone, PartialEq)]
pub enum ReverifyOutcome {
    Committed {
        hole_id: String,
        receipt_hash: NodeHash,
    },
    Unproved {
        hole_id: String,
        smt_result: SmtResult,
    },
    Failed {
        hole_id: String,
        reason: String,
    },
    Skipped {
        hole_id: String,
        reason: String,
    },
}

impl ReverifyOutcome {
    pub fn hole_id(&self) -> &str {
        match self {
            Self::Committed { hole_id, .. }
            | Self::Unproved { hole_id, .. }
            | Self::Failed { hole_id, .. }
            | Self::Skipped { hole_id, .. } => hole_id,
        }
    }

    pub fn is_committed(&self) -> bool {
        matches!(self, Self::Committed { .. })
    }
}

/// Lifecycle status of a hole task in the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoleStatus {
    /// No solution accepted yet.
    Unresolved,
    /// Has draft/sampled solution in provisional module; open for upgrade.
    Provisional,
    /// Mathematically verified with SMT proof, permanently committed to CAS database.
    Verified,
}

/// Verification policy for accepting hole candidate solutions into the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PoolVerificationPolicy {
    /// Strict formal mode: contracted functions MUST be formally Proved by SMT solver.
    #[default]
    StrictProved,
    /// Permissive mode: allows discrete grid sampling (Sampled) when solver is unavailable.
    Permissive,
}

#[derive(Debug, Clone)]
struct FileWorkspace {
    entry: PathBuf,
    database: Option<PathBuf>,
    sources: NodeHash,
}

/// A pool of hole tasks backed by a module whose accepted solutions are SMT-verified and committed via CAS.
#[derive(Debug, Clone)]
pub struct AgentTaskPool {
    workspace: Option<FileWorkspace>,
    verified_module: Module,
    provisional_module: Module,
    provisional_drafts: HashMap<String, Expr>,
    tasks: Vec<HoleTask>,
    pending_holes: HashSet<String>,
    hole_evidence: HashMap<String, ProofLevel>,
    policy: PoolVerificationPolicy,
    db: AstDatabase,
    envelopes: HashMap<String, TaskEnvelope>,
    commits: Vec<CommitRecord>,
}

impl AgentTaskPool {
    /// Create a task pool from a parsed skeleton module with an in-memory database.
    pub fn new(skeleton_module: Module) -> Self {
        let tasks = extract_holes(&skeleton_module);
        Self::new_with_tasks(skeleton_module, tasks)
    }

    fn new_with_tasks(skeleton_module: Module, tasks: Vec<HoleTask>) -> Self {
        let db = AstDatabase::in_memory();
        Self::open_with_database_and_tasks(skeleton_module, db, tasks)
            .expect("in-memory database pool initialization cannot fail")
    }

    /// Open or initialize a task pool backed by a shared AST database instance.
    ///
    /// Single Source of Truth (SSOT):
    /// - If the database already contains a `root_ref`, the authoritative module is loaded
    ///   directly from CAS storage, completely replacing the passed skeleton text.
    /// - Hole evidence ledger is rehydrated from stored commits and receipts.
    /// - Pending holes are derived dynamically by extracting unresolved holes from the authoritative AST.
    pub fn open_with_database(skeleton_module: Module, db: AstDatabase) -> Result<Self, PoolError> {
        let tasks = extract_holes(&skeleton_module);
        Self::open_with_database_and_tasks(skeleton_module, db, tasks)
    }

    fn open_with_database_and_tasks(
        skeleton_module: Module,
        mut db: AstDatabase,
        raw_tasks: Vec<HoleTask>,
    ) -> Result<Self, PoolError> {
        let mut seen_holes = HashSet::new();
        let tasks = raw_tasks
            .into_iter()
            .filter(|task| seen_holes.insert(task.hole_id.clone()))
            .collect::<Vec<_>>();

        // 1. 确定权威基线模块与 Root
        let (base_root, authoritative_module) = if let Some(root) = db.current_root() {
            let loaded_mod = db
                .get_module(&root)
                .map_err(|e| PoolError::CasFailure(e.to_string()))?
                .unwrap_or_else(|| skeleton_module.clone());
            (root, loaded_mod)
        } else {
            let mod_rec = db
                .insert_module(&skeleton_module)
                .map_err(|e| PoolError::CasFailure(e.to_string()))?;
            db.initialize_root(mod_rec.module_hash.clone())
                .map_err(|e| PoolError::CasFailure(e.to_string()))?;
            (mod_rec.module_hash, skeleton_module.clone())
        };

        // 2. 从权威模块动态派生当前真正剩余的 pending_holes
        let remaining_tasks = extract_holes(&authoritative_module);
        let mut pending_holes: HashSet<String> =
            remaining_tasks.into_iter().map(|t| t.hole_id).collect();

        // 3. [Standards 1, P1] 由 AstDatabase::mainline_commits() 提供经过完整性校验的拓扑有序序列
        let ordered_commits_refs = db
            .mainline_commits()
            .map_err(|e| PoolError::CasFailure(e.to_string()))?;
        let ordered_commits: Vec<CommitRecord> =
            ordered_commits_refs.into_iter().cloned().collect();

        // 如果存在未处于主干链上的孤立提交（例如分支尝试），按时间戳稳定排序后补充在其后，确保历史完整性
        let main_line_commits: HashSet<NodeHash> = ordered_commits
            .iter()
            .map(|c| c.commit_hash.clone())
            .collect();
        let mut side_commits: Vec<CommitRecord> = db
            .commits()
            .values()
            .filter(|c| !main_line_commits.contains(&c.commit_hash))
            .cloned()
            .collect();
        side_commits.sort_by(|a, b| {
            a.timestamp()
                .cmp(&b.timestamp())
                .then_with(|| a.commit_hash.cmp(&b.commit_hash))
        });

        let mut commits = ordered_commits;
        let replay_sequence = commits.clone();
        commits.extend(side_commits);

        let mut hole_evidence = HashMap::new();
        let current_profile_hash = axiom_db::current_verification_profile_hash();
        for commit in &replay_sequence {
            let receipt = db
                .get_receipt(commit.receipt_hash())
                .map_err(|e| PoolError::CasFailure(e.to_string()))?
                .ok_or_else(|| {
                    PoolError::CasFailure(format!(
                        "receipt {} not found in database",
                        commit.receipt_hash()
                    ))
                })?;
            let env = db
                .get_envelope(commit.envelope_hash())
                .map_err(|e| PoolError::CasFailure(e.to_string()))?
                .ok_or_else(|| {
                    PoolError::CasFailure(format!(
                        "envelope {} not found in database",
                        commit.envelope_hash()
                    ))
                })?;

            // [Spec 2 & Round 20 P1 Spec 1] 校验证明收据在当前规则下是否属于有效证明：
            // 必须满足：Profile Hash 一致、具备合法 64 位 solver_sha256、且 solver_version 已知。
            // 任何不满足项（包括从旧版本迁移来的无哈希收据）均视为旧收据失效，降级为 Unverified 触发重新验证。
            if receipt.is_currently_valid_proved(&current_profile_hash) {
                hole_evidence.insert(env.target_hole_id.clone(), ProofLevel::Proved);
            } else {
                hole_evidence.insert(env.target_hole_id.clone(), ProofLevel::Unverified);
            }
        }

        // 3.5 [Spec 4] 校验与收据重验闭环：
        // 凡是在初始任务 tasks 中定义、但在证据账本中未达到当前 Profile Proved 状态的洞
        // （例如规则升级后旧收据失效降级为 Unverified），必须强制重新纳入 pending_holes！
        for task in &tasks {
            if hole_evidence.get(&task.hole_id) != Some(&ProofLevel::Proved) {
                pending_holes.insert(task.hole_id.clone());
            }
        }

        // 4. 从持久化数据库恢复草稿（Provisional Drafts）
        let mut provisional_drafts = HashMap::new();
        for (hole_id, draft_rec) in db.drafts() {
            if pending_holes.contains(hole_id) {
                if let Ok(expr) = parse_expr(&draft_rec.code) {
                    provisional_drafts.insert(hole_id.clone(), expr);
                    hole_evidence.insert(hole_id.clone(), ProofLevel::Sampled);
                }
            }
        }

        // 5. 构造任务信封与静态提取真实依赖闭包（使用规范级 compute_contract_hash）
        let mut envelopes = HashMap::new();
        for task in &tasks {
            let func_opt = authoritative_module
                .functions
                .iter()
                .find(|f| f.name == task.target_function);
            let contract_hash = func_opt.map(compute_contract_hash).unwrap_or_default();
            let dep_hashes = if let Some(f) = func_opt {
                extract_function_dependencies(f, &authoritative_module)
            } else {
                Vec::new()
            };

            let env = TaskEnvelope {
                base_root_hash: Some(base_root.clone()),
                target_hole_id: task.hole_id.clone(),
                target_function: task.target_function.clone(),
                contract_hash,
                dependency_hashes: dep_hashes,
            };
            envelopes.insert(task.hole_id.clone(), env);
        }

        let mut pool = Self {
            workspace: None,
            verified_module: authoritative_module.clone(),
            provisional_module: authoritative_module,
            provisional_drafts,
            tasks,
            pending_holes,
            hole_evidence,
            policy: PoolVerificationPolicy::StrictProved,
            db,
            envelopes,
            commits,
        };
        pool.rebuild_provisional_module();
        Ok(pool)
    }

    /// Open or initialize a task pool backed by a persistent file database and skeleton source file.
    pub fn open_persisted(skeleton_path: &Path, db_path: &Path) -> Result<Self, PoolError> {
        let (module, tasks, mut workspace) = load_module_and_tasks_from_path(skeleton_path)?;
        let db = AstDatabase::open(db_path).map_err(|e| PoolError::CasFailure(e.to_string()))?;
        workspace.database = Some(db_path.to_owned());
        let mut pool = Self::open_with_database_and_tasks(module, db, tasks)?;
        pool.workspace = Some(workspace);
        Ok(pool)
    }

    /// Load an Axiom skeleton module (including multi-file `import`s) and create its in-memory task pool.
    pub fn from_file(source_path: &Path) -> Result<Self, PoolError> {
        let (module, tasks, workspace) = load_module_and_tasks_from_path(source_path)?;
        let mut pool = Self::new_with_tasks(module, tasks);
        pool.workspace = Some(workspace);
        Ok(pool)
    }

    // A persisted root may legitimately be ahead of the file by proved hole
    // solutions. Reconstruct those edits only, never copy contracts from the DB.
    fn check_heal_source(db: &AstDatabase, mut module: Module) -> Result<(), PoolError> {
        let root = db
            .current_root()
            .ok_or_else(|| PoolError::Load("missing database root during self-healing".into()))?;
        if root == axiom_db::compute_module_hash(&module) {
            return Ok(());
        }
        for commit in db.mainline_commits()? {
            let task = db.get_envelope(commit.envelope_hash())?.ok_or_else(|| {
                PoolError::CasFailure("missing task for persisted solution".into())
            })?;
            let candidate = db
                .get_candidate(commit.candidate_hash())?
                .ok_or_else(|| PoolError::CasFailure("missing persisted solution".into()))?;
            let solution =
                parse_strict_expr(&candidate.expression_source).map_err(PoolError::Parse)?;
            for function in &mut module.functions {
                replace_hole(&mut function.body, &task.target_hole_id, &solution);
            }
        }
        if root != axiom_db::compute_module_hash(&module) {
            return Err(PoolError::Load(
                "workspace sources changed relative to the verified database".into(),
            ));
        }
        Ok(())
    }

    // A provider call can outlive an edit to an import or a concurrent commit.
    // Never mix old solutions into a different source tree without receipts.
    fn refresh_for_heal(&mut self) -> Result<bool, PoolError> {
        let Some(current) = &self.workspace else {
            return Ok(false);
        };
        let (module, tasks, mut workspace) = load_module_and_tasks_from_path(&current.entry)?;
        let changed = current.sources != workspace.sources;
        let mut fresh = if let Some(path) = &current.database {
            let db = AstDatabase::read_snapshot(path)
                .map_err(|e| PoolError::CasFailure(e.to_string()))?;
            if !changed
                && self.db.commit_tip() == db.commit_tip()
                && self.db.current_root() == db.current_root()
            {
                Self::check_heal_source(&db, module)?;
                return Ok(false);
            }
            workspace.database = Some(path.clone());
            let db = AstDatabase::open(path).map_err(|e| PoolError::CasFailure(e.to_string()))?;
            Self::check_heal_source(&db, module.clone())?;
            Self::open_with_database_and_tasks(module, db, tasks)?
        } else {
            if !changed {
                return Ok(false);
            }
            if !self.commits.is_empty() || !self.provisional_drafts.is_empty() {
                return Err(PoolError::Load(
                    "workspace sources changed after solutions were recorded".into(),
                ));
            }
            Self::new_with_tasks(module, tasks)
        };
        fresh.workspace = Some(workspace);
        *self = fresh.with_policy(self.policy);
        Ok(true)
    }

    /// Confirm that the file and imports still match the inputs last checked
    /// by the repair loop, including edits made during the final proof.
    pub fn ensure_current_sources(&self) -> Result<(), PoolError> {
        if let Some(current) = &self.workspace {
            let (_, _, loaded) = load_module_and_tasks_from_path(&current.entry)?;
            if current.sources != loaded.sources {
                return Err(PoolError::Load(
                    "sources changed before applying the verified solution".into(),
                ));
            }
        }
        Ok(())
    }

    /// Access the underlying immutable AST database.
    pub fn database(&self) -> &AstDatabase {
        &self.db
    }

    /// Access the verified module baseline.
    pub fn verified_module(&self) -> &Module {
        &self.verified_module
    }

    /// Access the provisional module (including draft / sampled solutions).
    pub fn provisional_module(&self) -> &Module {
        &self.provisional_module
    }

    /// Access the primary module (alias for verified_module).
    pub fn module(&self) -> &Module {
        &self.verified_module
    }

    /// Access the explicit hole evidence ledger.
    pub fn hole_evidence(&self) -> &HashMap<String, ProofLevel> {
        &self.hole_evidence
    }

    /// Get current root module hash reference.
    pub fn current_root(&self) -> Option<NodeHash> {
        self.db.current_root()
    }

    /// Access verified commit audit history.
    pub fn commits(&self) -> &[CommitRecord] {
        &self.commits
    }

    /// Access task envelope for a specific hole.
    pub fn envelope_for_hole(&self, hole_id: &str) -> Option<&TaskEnvelope> {
        self.envelopes.get(hole_id)
    }

    /// Set verification policy for this pool.
    pub fn with_policy(mut self, policy: PoolVerificationPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Set verification policy mutably.
    pub fn set_policy(&mut self, policy: PoolVerificationPolicy) {
        self.policy = policy;
    }

    /// Get current verification policy for this pool.
    pub fn policy(&self) -> PoolVerificationPolicy {
        self.policy
    }

    /// Parse an Axiom skeleton module and create its task pool.
    pub fn from_source(source: &str) -> Result<Self, PoolError> {
        let module = parse_module(source)?;
        let tasks = extract_holes_with_sources(&module, &[(source, None)]);
        Ok(Self::new_with_tasks(module, tasks))
    }

    /// Return all hole tasks originally defined in the skeleton module.
    pub fn all_tasks(&self) -> &[HoleTask] {
        &self.tasks
    }

    /// Return the HoleTask corresponding to a given hole_id if present.
    pub fn task_for_hole(&self, hole_id: &str) -> Option<&HoleTask> {
        self.tasks.iter().find(|t| t.hole_id == hole_id)
    }

    /// Return the tasks that still need verified implementations, in source order.
    pub fn dispatch_tasks(&self) -> Vec<HoleTask> {
        self.tasks
            .iter()
            .filter(|task| self.pending_holes.contains(&task.hole_id))
            .cloned()
            .collect()
    }

    /// Return the pending hole identifiers in source order.
    pub fn pending_hole_ids(&self) -> Vec<String> {
        self.dispatch_tasks()
            .into_iter()
            .map(|task| task.hole_id)
            .collect()
    }

    /// 针对单个未证明洞执行离线重新验证与原生 Re-attestation 提交。
    /// 委托给数据库内核下沉接口 reverify_and_reattest_hole，并由当前池同步更新内存账本。
    fn reverify_single_hole(&mut self, hole_id: &str) -> Result<ReverifyOutcome, PoolError> {
        let env = match self.envelopes.get(hole_id) {
            Some(e) => e,
            None => {
                return Ok(ReverifyOutcome::Skipped {
                    hole_id: hole_id.to_string(),
                    reason: "envelope not found".into(),
                });
            }
        };

        let func_opt = self
            .verified_module
            .functions
            .iter()
            .find(|f| f.name == env.target_function);

        let Some(func) = func_opt else {
            return Ok(ReverifyOutcome::Skipped {
                hole_id: hole_id.to_string(),
                reason: format!(
                    "target function `{}` not found in module",
                    env.target_function
                ),
            });
        };

        if axiom_ast::expr_contains_hole(&func.body) {
            return Ok(ReverifyOutcome::Skipped {
                hole_id: hole_id.to_string(),
                reason: "function still contains pending hole expression".into(),
            });
        }

        // [Standards 4] 下沉深接口：直接交由数据库内核完成主线落地见证核验、SMT 定理证明与原子双重 CAS 提交
        match self.db.reverify_and_reattest_hole(hole_id) {
            Ok(commit) => {
                let rcpt_hash = commit.receipt_hash().clone();
                self.apply_verified_commit(commit, self.verified_module.clone(), hole_id);
                Ok(ReverifyOutcome::Committed {
                    hole_id: hole_id.to_string(),
                    receipt_hash: rcpt_hash,
                })
            }
            Err(CasError::UnverifiedCandidate(reason)) => Ok(ReverifyOutcome::Unproved {
                hole_id: hole_id.to_string(),
                smt_result: SmtResult::Unknown(reason),
            }),
            Err(CasError::VerificationRejected(reason)) => Ok(ReverifyOutcome::Failed {
                hole_id: hole_id.to_string(),
                reason: format!("SMT rejected: {reason}"),
            }),
            Err(CasError::VacuousContract(reason)) => Ok(ReverifyOutcome::Failed {
                hole_id: hole_id.to_string(),
                reason: format!("vacuous contract: {reason}"),
            }),
            Err(CasError::InvalidCandidate(reason)) => Ok(ReverifyOutcome::Failed {
                hole_id: hole_id.to_string(),
                reason,
            }),
            Err(CasError::InvalidEnvelope(reason)) => Ok(ReverifyOutcome::Failed {
                hole_id: hole_id.to_string(),
                reason,
            }),
            Err(CasError::Db(db_err)) => Err(PoolError::CasFailure(db_err.to_string())),
            Err(other) => Ok(ReverifyOutcome::Failed {
                hole_id: hole_id.to_string(),
                reason: format!("re-attestation failed: {other}"),
            }),
        }
    }

    /// 重新验证所有未达到当前 Verification Profile 证明标准（即非 Proved 状态）的已填洞。
    /// 遍历所有处于未证明状态的洞任务，提取当前权威模块中该函数的实现，使用当前规则集执行全量证明：
    /// - 若证明通过，使用原生 Re-attestation 接口提交换发带有当前 Profile Hash 的新收据；
    /// - 显式返回正交强类型 ReverifyOutcome（Committed | Unproved | Failed | Skipped），杜绝静默丢失。
    pub fn reverify_unproved_holes(&mut self) -> Result<Vec<ReverifyOutcome>, PoolError> {
        let unproved_holes: Vec<String> = self
            .tasks
            .iter()
            .map(|t| t.hole_id.clone())
            .filter(|h| self.hole_evidence.get(h) != Some(&ProofLevel::Proved))
            .collect();

        let mut results = Vec::new();
        for hole_id in unproved_holes {
            let outcome = self.reverify_single_hole(&hole_id)?;
            results.push(outcome);
        }
        Ok(results)
    }

    /// Returns the lifecycle status of a specific hole task in the pool.
    pub fn hole_status(&self, hole_id: &str) -> Option<HoleStatus> {
        if !self.tasks.iter().any(|task| task.hole_id == hole_id) {
            return None;
        }
        match self.hole_evidence.get(hole_id) {
            Some(ProofLevel::Proved) => Some(HoleStatus::Verified),
            Some(ProofLevel::Sampled) => Some(HoleStatus::Provisional),
            _ => Some(HoleStatus::Unresolved),
        }
    }

    fn rebuild_provisional_module(&mut self) {
        let mut next_provisional = self.verified_module.clone();
        for (draft_id, draft_expr) in &self.provisional_drafts {
            for func in &mut next_provisional.functions {
                replace_hole(&mut func.body, draft_id, draft_expr);
            }
        }
        self.provisional_module = next_provisional;
    }

    fn persist_and_apply_draft(
        &mut self,
        hole_id: &str,
        solution: Expr,
        solution_source: &str,
        agent_id: &str,
    ) -> Result<(), PoolError> {
        // [Spec 3, P1] 生产路径全面接入类型化 Draft CAS，首次创建明确传入 Some(0) 防并发覆盖
        let existing_draft = self.db.get_draft(hole_id);
        let expected_base_root = self.db.current_root();
        let cas = match existing_draft {
            Some(d) => DraftCasExpectation::update(d.revision, expected_base_root.clone()),
            None => DraftCasExpectation::initial(expected_base_root.clone()),
        };

        let draft_rec = axiom_db::DraftRecord {
            hole_id: hole_id.to_string(),
            agent_id: agent_id.to_string(),
            code: solution_source.to_string(),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            base_root: expected_base_root,
            revision: 0,
        };
        self.db.insert_draft_cas(draft_rec, &cas).map_err(|e| {
            PoolError::CasFailure(format!(
                "failed to persist provisional draft via CAS: {}",
                e
            ))
        })?;

        self.provisional_drafts
            .insert(hole_id.to_string(), solution);
        // 注意：Provisional 状态的草稿解不移出 pending_holes，仍需升级为正式 Verified！
        self.hole_evidence
            .insert(hole_id.to_string(), ProofLevel::Sampled);
        self.rebuild_provisional_module();
        Ok(())
    }

    /// Submits a provisional draft solution without requiring SMT formal proof.
    /// Marks the hole as Provisional in the ledger, allowing early assembly previews
    /// while remaining open for upgrade to Verified.
    pub fn submit_draft_solution(
        &mut self,
        hole_id: &str,
        solution_source: &str,
    ) -> Result<(), PoolError> {
        let current_status = self
            .hole_status(hole_id)
            .ok_or_else(|| PoolError::UnknownHole(hole_id.to_owned()))?;

        if current_status == HoleStatus::Verified {
            return Err(PoolError::AlreadyResolved(hole_id.to_owned()));
        }

        let solution = parse_strict_expr(solution_source)?;
        if axiom_ast::expr_contains_hole(&solution) {
            return Err(PoolError::CandidateContainsHole(hole_id.to_owned()));
        }

        let mut candidate_module = self.verified_module.clone();
        let mut affected_functions = Vec::new();
        for (index, func) in candidate_module.functions.iter_mut().enumerate() {
            if replace_hole(&mut func.body, hole_id, &solution) {
                affected_functions.push(index);
            }
        }
        if affected_functions.is_empty() {
            return Err(PoolError::MissingHole(hole_id.to_owned()));
        }

        check_candidate_effects(&candidate_module)?;
        axiom_diagnostics::typecheck::check_module_types_skip_holes(&candidate_module).map_err(
            |e| PoolError::TypeError(format!("in `{}`: {}", e.function_name, e.message)),
        )?;

        self.persist_and_apply_draft(hole_id, solution, solution_source, "axiom-worker")
    }

    /// Parse, verify, and conditionally commit a candidate hole implementation via CAS.
    pub fn submit_solution(
        &mut self,
        hole_id: &str,
        solution_source: &str,
    ) -> Result<SmtResult, PoolError> {
        self.submit_solution_with_agent(hole_id, solution_source, "axiom-worker")
    }

    fn apply_verified_commit(
        &mut self,
        commit_record: CommitRecord,
        committed_module: Module,
        hole_id: &str,
    ) {
        self.commits.push(commit_record);
        self.verified_module = committed_module;
        self.pending_holes.remove(hole_id);
        self.provisional_drafts.remove(hole_id);
        self.hole_evidence
            .insert(hole_id.to_string(), ProofLevel::Proved);

        // [Spec 3, P1] DB 已在提交事务锁内原子删除草稿，严禁在锁外执行第二次删除以防误删并发新草稿！

        // 刷新 provisional_module：基于最新 verified_module，叠加剩余所有草稿
        self.rebuild_provisional_module();

        let latest_root = self.db.current_root();
        for env in self.envelopes.values_mut() {
            env.base_root_hash = latest_root.clone();
        }
    }

    /// Submit a candidate solution with full outcome reporting (precheck SMT result, CAS events, and status upgrade).
    pub fn submit_solution_with_outcome(
        &mut self,
        hole_id: &str,
        solution_source: &str,
        agent_id: &str,
    ) -> Result<SubmitOutcome, PoolError> {
        self.submit_parsed_candidate(
            hole_id,
            solution_source,
            parse_strict_expr(solution_source),
            agent_id,
            self.policy,
        )
    }

    // Both the public submit API and auto-heal use strict parsing and this
    // exact verification + CAS path. Healing must never persist a draft.
    fn submit_parsed_candidate(
        &mut self,
        hole_id: &str,
        solution_source: &str,
        parsed: Result<Expr, ParseError>,
        agent_id: &str,
        policy: PoolVerificationPolicy,
    ) -> Result<SubmitOutcome, PoolError> {
        let current_status = self
            .hole_status(hole_id)
            .ok_or_else(|| PoolError::UnknownHole(hole_id.to_owned()))?;

        // 仅拦截已被正式证明（Verified）的洞；处于 Provisional 的草稿解允许继续提交升级为正式证明！
        if current_status == HoleStatus::Verified {
            return Err(PoolError::AlreadyResolved(hole_id.to_owned()));
        }

        let was_provisional = current_status == HoleStatus::Provisional;

        let solution = parsed?;
        if axiom_ast::expr_contains_hole(&solution) {
            return Err(PoolError::CandidateContainsHole(hole_id.to_owned()));
        }

        // 关键修复：打洞候选始终基于权威 verified_module 构建，使未证明的洞（即使处于 Provisional）保持为 Expr::Hole，
        // 绝不会因为之前存入草稿而发生 replace_hole 找不到洞的 MissingHole 错误！
        let mut candidate_module = self.verified_module.clone();
        let mut affected_functions = Vec::new();

        for (index, function) in candidate_module.functions.iter_mut().enumerate() {
            if replace_hole(&mut function.body, hole_id, &solution) {
                affected_functions.push(index);
            }
        }

        if affected_functions.is_empty() {
            return Err(PoolError::MissingHole(hole_id.to_owned()));
        }

        check_candidate_effects(&candidate_module)?;
        axiom_diagnostics::typecheck::check_module_types_skip_holes(&candidate_module).map_err(
            |e| PoolError::TypeError(format!("in `{}`: {}", e.function_name, e.message)),
        )?;

        let cand_expr_hash = compute_expr_hash(&solution);
        let base_func = &candidate_module.functions[affected_functions[0]];
        let contract_hash = compute_contract_hash(base_func);
        let dep_hashes = extract_function_dependencies(base_func, &candidate_module);
        let current_root = self.db.current_root();
        let envelope = self
            .envelopes
            .get(hole_id)
            .cloned()
            .unwrap_or_else(|| TaskEnvelope {
                base_root_hash: current_root.clone(),
                target_hole_id: hole_id.to_owned(),
                target_function: candidate_module.functions[affected_functions[0]]
                    .name
                    .clone(),
                contract_hash,
                dependency_hashes: dep_hashes,
            });

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let candidate = Candidate {
            envelope_hash: compute_envelope_hash(&envelope),
            expression_source: solution_source.to_string(),
            expression_hash: cand_expr_hash.clone(),
            author_agent_id: agent_id.to_string(),
            timestamp: now,
        };

        // 1. 预先单点验证，支持向 Worker 报告反例与失败义务以进行自愈
        let (precheck_result, precheck_obligations) =
            verify_candidate_precheck_with_obligations(&candidate_module, &affected_functions);
        let precheck_failed_obligations = extract_failed_obligations(&precheck_obligations);
        match &precheck_result {
            SmtResult::CounterExample(_)
            | SmtResult::VacuousContract { .. }
            | SmtResult::Unknown(_) => {
                return Ok(SubmitOutcome {
                    smt_result: precheck_result,
                    cas_events: Vec::new(),
                    upgraded_to_verified: false,
                    conflict_report: None,
                    failed_obligations: precheck_failed_obligations,
                });
            }
            SmtResult::Skipped(_) => {
                let func = &candidate_module.functions[affected_functions[0]];
                if !has_effective_postconditions(func, &candidate_module)
                    && policy == PoolVerificationPolicy::Permissive
                {
                    self.persist_and_apply_draft(hole_id, solution, solution_source, agent_id)?;
                    return Ok(SubmitOutcome {
                        smt_result: precheck_result,
                        cas_events: Vec::new(),
                        upgraded_to_verified: false,
                        conflict_report: None,
                        failed_obligations: precheck_failed_obligations,
                    });
                }
                return Ok(SubmitOutcome {
                    smt_result: precheck_result,
                    cas_events: Vec::new(),
                    upgraded_to_verified: false,
                    conflict_report: None,
                    failed_obligations: precheck_failed_obligations,
                });
            }
            SmtResult::Sampled { points_checked: _ } => {
                if policy == PoolVerificationPolicy::Permissive {
                    self.persist_and_apply_draft(hole_id, solution, solution_source, agent_id)?;
                    return Ok(SubmitOutcome {
                        smt_result: precheck_result,
                        cas_events: Vec::new(),
                        upgraded_to_verified: false,
                        conflict_report: None,
                        failed_obligations: precheck_failed_obligations,
                    });
                } else {
                    return Ok(SubmitOutcome {
                        smt_result: precheck_result,
                        cas_events: Vec::new(),
                        upgraded_to_verified: false,
                        conflict_report: None,
                        failed_obligations: precheck_failed_obligations,
                    });
                }
            }
            SmtResult::Proved { .. } => {}
        }

        // 2. 核心两阶段提交：在提交前统一执行依赖闭包级联 SMT 验证 (Ticket 11)
        let mut cas_events = Vec::new();
        let cascade_report =
            verify_dependent_closure(&candidate_module, &[&envelope.target_function]);

        if cascade_report.has_failures() {
            return Ok(SubmitOutcome::cascade_failure(cascade_report, cas_events));
        }

        let expected_root = envelope.base_root_hash.clone();
        match self.db.try_commit_candidate(
            &expected_root,
            envelope.clone(),
            candidate.clone(),
            Some(&candidate_module),
        ) {
            Ok(commit_record) => {
                self.apply_verified_commit(commit_record, candidate_module, hole_id);
                Ok(SubmitOutcome {
                    smt_result: cascade_report
                        .results
                        .get(&envelope.target_function)
                        .cloned()
                        .unwrap_or(precheck_result),
                    cas_events,
                    upgraded_to_verified: was_provisional,
                    conflict_report: None,
                    failed_obligations: Vec::new(),
                })
            }
            Err(CasError::StaleRoot { current, expected }) => {
                cas_events.push(CasEvent::StaleRootDetected {
                    expected,
                    current: current.clone(),
                });

                // 从数据库 CAS 物理加载最新真实 AST 实施 Fast-Forward 重基！
                let latest_root = current.clone().ok_or_else(|| {
                    PoolError::CasFailure("stale root returned None current root".to_string())
                })?;
                let latest_module = self
                    .db
                    .get_module(&latest_root)
                    .map_err(|e| PoolError::CasFailure(e.to_string()))?
                    .ok_or_else(|| {
                        PoolError::CasFailure(format!(
                            "latest module for root `{latest_root}` not found in database"
                        ))
                    })?;

                // 获取 base_module：优先根据 envelope.base_root_hash 从数据库加载
                let base_module = if let Some(ref base_root) = envelope.base_root_hash {
                    self.db
                        .get_module(base_root)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| self.verified_module.clone())
                } else {
                    self.verified_module.clone()
                };

                // 核心：调用 AST 级结构化三路合并算法 (Ticket 04)
                let merge_result =
                    merge_modules_3way(&base_module, &candidate_module, &latest_module);

                let rebased_module = match merge_result {
                    Ok(merged) => merged,
                    Err(conflict_report) => {
                        let conflict_count = conflict_report.conflicts.len();
                        let summary = format!("{conflict_report}");
                        cas_events.push(CasEvent::AstMergeConflict {
                            conflict_count,
                            summary: summary.clone(),
                        });
                        return Ok(SubmitOutcome {
                            smt_result: SmtResult::Skipped(format!(
                                "AST 3-way merge conflict detected: {summary}"
                            )),
                            cas_events,
                            upgraded_to_verified: false,
                            conflict_report: Some(conflict_report),
                            failed_obligations: Vec::new(),
                        });
                    }
                };

                check_candidate_effects(&rebased_module)?;
                axiom_diagnostics::typecheck::check_module_types_skip_holes(&rebased_module)
                    .map_err(|e| {
                        PoolError::TypeError(format!("in `{}`: {}", e.function_name, e.message))
                    })?;

                let base_func = rebased_module
                    .functions
                    .iter()
                    .find(|f| f.name == envelope.target_function)
                    .cloned()
                    .ok_or_else(|| PoolError::MissingHole(hole_id.to_owned()))?;
                let rebased_func_hash = compute_contract_hash(&base_func);
                let rebased_deps = extract_function_dependencies(&base_func, &rebased_module);

                // 核心：执行跨符号级联 SMT 定理重验证 (Ticket 05)
                let cascade_report =
                    verify_dependent_closure(&rebased_module, &[&envelope.target_function]);

                if cascade_report.has_failures() {
                    return Ok(SubmitOutcome::cascade_failure(cascade_report, cas_events));
                }

                let rebased_envelope = TaskEnvelope {
                    base_root_hash: Some(latest_root.clone()),
                    target_hole_id: hole_id.to_owned(),
                    target_function: envelope.target_function.clone(),
                    contract_hash: rebased_func_hash,
                    dependency_hashes: rebased_deps,
                };
                let rebased_candidate = Candidate {
                    envelope_hash: compute_envelope_hash(&rebased_envelope),
                    expression_source: solution_source.to_string(),
                    expression_hash: cand_expr_hash,
                    author_agent_id: agent_id.to_string(),
                    timestamp: candidate.timestamp + 1,
                };

                let commit_record = self
                    .db
                    .try_commit_candidate(
                        &Some(latest_root.clone()),
                        rebased_envelope,
                        rebased_candidate,
                        Some(&rebased_module),
                    )
                    .map_err(|e| PoolError::CasFailure(e.to_string()))?;

                cas_events.push(CasEvent::RebaseSucceeded {
                    rebased_root: latest_root.clone(),
                    attempts: 1,
                });
                cas_events.push(CasEvent::Ast3WayRebaseSucceeded {
                    rebased_root: latest_root,
                    cascade_verified_count: cascade_report.verified_functions.len(),
                });

                self.apply_verified_commit(commit_record, rebased_module, hole_id);
                Ok(SubmitOutcome {
                    smt_result: cascade_report
                        .results
                        .get(&envelope.target_function)
                        .cloned()
                        .unwrap_or(precheck_result),
                    cas_events,
                    upgraded_to_verified: was_provisional,
                    conflict_report: None,
                    failed_obligations: Vec::new(),
                })
            }
            Err(other) => Err(PoolError::CasFailure(other.to_string())),
        }
    }

    /// Parse, verify, and conditionally commit a candidate hole implementation with an explicit agent ID.
    pub fn submit_solution_with_agent(
        &mut self,
        hole_id: &str,
        solution_source: &str,
        agent_id: &str,
    ) -> Result<SmtResult, PoolError> {
        let outcome = self.submit_solution_with_outcome(hole_id, solution_source, agent_id)?;
        Ok(outcome.smt_result)
    }

    /// Return whether every dispatched hole has been mathematically verified with formal SMT proof.
    pub fn is_complete(&self) -> bool {
        self.pending_holes.is_empty()
    }

    /// Return whether all holes in the pool and working module AST have been closed.
    pub fn holes_complete(&self) -> bool {
        self.pending_holes.is_empty() && !ast_contains_any_hole(&self.verified_module)
    }

    /// Check whether all contracted functions in the working module are formally proved under current rules.
    pub fn module_verified(&self) -> bool {
        self.verify_module_contracts().is_ok()
    }

    fn verify_module_contracts(&self) -> Result<(), PoolError> {
        let module = &self.verified_module;
        let functions: Vec<_> = module
            .functions
            .iter()
            .filter(|f| module.has_effective_contracts(f))
            .collect();
        let batch = axiom_smt::verify_module_with_obligations(module, &functions, false, 0);
        for (function_name, res, obligations, _) in batch {
            if res.is_proved() {
                continue;
            }
            let failed = extract_failed_obligations(&obligations);
            let mut reason = match res {
                SmtResult::CounterExample(ce) => format!("CounterExample: {ce}"),
                other => format!("{other:?}"),
            };
            if !failed.is_empty() {
                let details = failed
                    .iter()
                    .map(|ob| format!("{} ({:?})", ob.id, ob.kind))
                    .collect::<Vec<_>>()
                    .join(", ");
                reason.push_str(&format!("; failed obligations: {details}"));
            }
            return Err(PoolError::ModuleVerificationFailed {
                function_name,
                reason,
            });
        }
        Ok(())
    }

    /// Check whether the workspace/pool is fully verified:
    /// Both all holes must be complete AND all contracted functions in the entire module must be formally proved.
    pub fn is_fully_verified(&self) -> bool {
        self.holes_complete() && self.module_verified()
    }

    /// Assemble a clone of the verified, hole-free module.
    ///
    /// 严禁妥协强门禁：
    /// 1. 所有已分发的洞必须已被解决（非 Unresolved）；
    /// 2. 证据账本强门禁：所有已分发洞 100% 具备 ProofLevel::Proved 证据；
    ///    若有任何洞仅为 Sampled 或 Unverified，坚决拒绝，返回 PoolError::InsufficientEvidence！
    /// 3. 深入 AST 扫描，若有残留的 Expr::Hole，拒绝导出；
    /// 4. Ticket 17 / Review Spec 2 - 唯一发布强门禁：全模块契约覆盖校验，
    ///    严禁未验证函数、离散错误函数或无洞错误函数发布。
    pub fn assemble_verified_module(&self) -> Result<Module, PoolError> {
        let unresolved_holes: Vec<String> = self
            .tasks
            .iter()
            .filter(|t| self.hole_status(&t.hole_id) == Some(HoleStatus::Unresolved))
            .map(|t| t.hole_id.clone())
            .collect();
        if !unresolved_holes.is_empty() {
            return Err(PoolError::Incomplete(unresolved_holes));
        }

        for task in &self.tasks {
            let evidence = self.hole_evidence.get(&task.hole_id);
            if evidence != Some(&ProofLevel::Proved) {
                return Err(PoolError::InsufficientEvidence {
                    hole_id: task.hole_id.clone(),
                    level: evidence.copied().unwrap_or(ProofLevel::Unverified),
                });
            }
        }
        if ast_contains_any_hole(&self.verified_module) {
            return Err(PoolError::Incomplete(vec![
                "unresolved_ast_hole".to_string()
            ]));
        }

        axiom_effects::check_module_effects(&self.verified_module)
            .map_err(|e| PoolError::EffectViolation(e.to_string()))?;
        axiom_diagnostics::typecheck::check_module_types(&self.verified_module).map_err(|e| {
            PoolError::TypeError(format!("in `{}`: {}", e.function_name, e.message))
        })?;

        self.verify_module_contracts()?;
        Ok(self.verified_module.clone())
    }

    /// Assemble a provisional module draft (for inspection, review, or debugging).
    /// May contain unresolved holes or provisional implementations.
    pub fn assemble_provisional_module(&self) -> Module {
        self.provisional_module.clone()
    }
}

fn has_effective_postconditions(func: &axiom_ast::FunctionDecl, module: &Module) -> bool {
    !func.ensures.is_empty() || module.type_has_record_invariants(&func.return_type)
}

fn extract_failed_obligations(obligations: &[ObligationReport]) -> Vec<ObligationReport> {
    obligations
        .iter()
        .filter(|ob| {
            matches!(
                ob.outcome,
                ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
            )
        })
        .cloned()
        .collect()
}

/// 预检给定模块中被填洞替换影响的所有函数的 SMT 证明结果及义务明细
pub fn verify_candidate_precheck_with_obligations(
    module: &Module,
    affected_functions: &[usize],
) -> (SmtResult, Vec<ObligationReport>) {
    let mut final_result = SmtResult::Sampled { points_checked: 0 };
    let mut final_obligations = Vec::new();
    for &function_index in affected_functions {
        let func = &module.functions[function_index];
        let (result, obligations) = verify_function_with_obligations(func, module);
        match &result {
            SmtResult::CounterExample { .. }
            | SmtResult::VacuousContract { .. }
            | SmtResult::Unknown(_) => {
                return (result, obligations);
            }
            SmtResult::Skipped(_) => {
                if has_effective_postconditions(func, module) {
                    return (result, obligations);
                }
                final_result = result;
                final_obligations = obligations;
            }
            SmtResult::Sampled { .. } => {
                final_result = result;
                final_obligations = obligations;
            }
            SmtResult::Proved { .. } => {
                final_result = result;
                final_obligations = obligations;
            }
        }
    }
    (final_result, final_obligations)
}

/// 预检给定模块中被填洞替换影响的所有函数的 SMT 证明结果
pub fn verify_candidate_precheck(module: &Module, affected_functions: &[usize]) -> SmtResult {
    verify_candidate_precheck_with_obligations(module, affected_functions).0
}

fn normalized_relative_path(path: &Path, root_dir: &Path) -> String {
    let rel = path.strip_prefix(root_dir).unwrap_or(path);
    rel.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn sanitize_prefix_stem(rel_str: &str) -> String {
    let without_ext = rel_str.strip_suffix(".ax").unwrap_or(rel_str);
    let mut out = String::with_capacity(without_ext.len() + 2);
    for ch in without_ext.chars() {
        if ch == '/' {
            out.push_str("__");
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphabetic() {
        out.insert_str(0, "m_");
    }
    out
}

fn load_module_and_tasks_from_path(
    source_path: &Path,
) -> Result<(Module, Vec<HoleTask>, FileWorkspace), PoolError> {
    let (module, loaded_paths) = match load_module_with_imports(source_path) {
        Ok(loaded) => loaded,
        Err(LoadError::Parse { error, .. }) => return Err(PoolError::Parse(error)),
        Err(other) => return Err(PoolError::Load(other.to_string())),
    };
    let (tasks, workspace) = read_workspace_inputs(source_path, &module, &loaded_paths)?;
    Ok((module, tasks, workspace))
}

fn read_workspace_inputs(
    source_path: &Path,
    module: &Module,
    loaded_paths: &[PathBuf],
) -> Result<(Vec<HoleTask>, FileWorkspace), PoolError> {
    let canonical_entry = std::fs::canonicalize(source_path)
        .map_err(|err| PoolError::Load(format!("{}: {err}", source_path.display())))?;
    let root_dir = canonical_entry
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut owned_sources: Vec<(String, Option<String>)> = Vec::new();
    let mut entry_source: Option<String> = None;

    for path in loaded_paths {
        let src = std::fs::read_to_string(path)
            .map_err(|err| PoolError::Load(format!("{}: {err}", path.display())))?;
        if path == &canonical_entry {
            entry_source = Some(src);
        } else {
            let rel_str = normalized_relative_path(path, &root_dir);
            let stem = sanitize_prefix_stem(&rel_str);
            owned_sources.push((src, Some(stem)));
        }
    }
    // Entry file is placed last with `None` prefix so it overrides any unprefixed collision.
    let entry = entry_source
        .ok_or_else(|| PoolError::Load("workspace entry changed while loading".into()))?;
    owned_sources.push((entry, None));

    let source_refs: Vec<(&str, Option<&str>)> = owned_sources
        .iter()
        .map(|(src, prefix)| (src.as_str(), prefix.as_deref()))
        .collect();
    let tasks = extract_holes_with_sources(module, &source_refs);
    let workspace = FileWorkspace {
        entry: canonical_entry,
        database: None,
        // Parsing and doc-comment extraction read files separately. An edit
        // between those reads must not make a stale AST look current.
        sources: axiom_db::compute_hash("sources", &(module, &owned_sources)),
    };
    Ok((tasks, workspace))
}

fn has_standalone_return_keyword(source: &str) -> bool {
    let mut chars = source.char_indices().peekable();
    let mut in_string = false;
    let mut prev_is_ident = false;
    while let Some((idx, ch)) = chars.next() {
        if in_string {
            if ch == '\\' {
                chars.next();
            } else if ch == '"' {
                in_string = false;
            }
            prev_is_ident = false;
            continue;
        }
        if ch == '"' {
            in_string = true;
            prev_is_ident = false;
            continue;
        }
        if !prev_is_ident && source[idx..].starts_with("return") {
            let after = &source[idx + 6..];
            let next_is_ident = after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if !next_is_ident {
                return true;
            }
        }
        prev_is_ident = ch.is_ascii_alphanumeric() || ch == '_';
    }
    false
}

fn has_trailing_two_dot_spread(source: &str) -> bool {
    let bytes = source.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'.' && bytes[i + 1] == b'.' {
            let prev_is_dot = i > 0 && bytes[i - 1] == b'.';
            let next_is_dot = i + 2 < bytes.len() && bytes[i + 2] == b'.';
            if !prev_is_dot && !next_is_dot {
                // Distinguish range `0..n` inside forall/exists from struct spread `..base`.
                let after = source[i + 2..].trim_start();
                let before = source[..i].trim_end();
                let looks_like_struct_spread = after
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && (before.ends_with(',') || before.ends_with('{') || before.is_empty());
                if looks_like_struct_spread {
                    return true;
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

fn has_tuple_match(source: &str) -> bool {
    if let Some(idx) = source.find("match") {
        let after = &source[idx + 5..];
        let trimmed = after.trim_start();
        if after.len() > trimmed.len() && trimmed.starts_with('(') {
            if let Some(close) = trimmed.find(')') {
                if trimmed[1..close].contains(',') {
                    return true;
                }
            }
        }
    }
    false
}

fn has_match_guard(source: &str) -> bool {
    source.contains("match")
        && source.contains("=>")
        && source.lines().any(|line| {
            if let Some((lhs, _)) = line.split_once("=>") {
                lhs.contains(" if ")
            } else {
                false
            }
        })
}

fn has_semicolon_between_match_arms(source: &str) -> bool {
    source.contains("match") && source.contains("=>") && source.contains(';')
}

fn has_rust_fn_wrapper(source: &str) -> bool {
    let trimmed = source.trim_start();
    trimmed.starts_with("fn ") || trimmed.starts_with("pub fn ") || trimmed.starts_with("ghost fn ")
}

fn has_rust_if_then(source: &str) -> bool {
    source.contains("if ") && source.contains(" then ")
}

// Keep the public PoolError::EffectViolation(String) API compatible. Define
// each checker's stable diagnostic prefix and remediation together.
#[derive(Clone, Copy)]
enum EffectRule {
    External,
    Pure,
    Helper,
    Undeclared,
    Undefined,
}

impl EffectRule {
    fn diagnostic(self) -> (&'static str, &'static str) {
        match self {
            Self::External => ("external host call: ", "Remove the direct external host call. Use only the available Axiom inputs and pure operations."),
            Self::Pure => ("pure function: ", "A pure function cannot perform side effects. Remove the operation and keep the existing `with [...]` permissions unchanged."),
            Self::Helper => ("effectful helper: ", "Remove the effectful helper call. Its effects propagate to the caller. Use only available pure helpers."),
            Self::Undeclared => ("undeclared effect: ", "Remove the undeclared effect. Use only operations already authorized by this function's `with [...]` list."),
            Self::Undefined => ("undefined effect: ", "The declaration references an undefined effect. Report this conflict and preserve the declaration."),
        }
    }

    fn hint(detail: &str) -> Option<&'static str> {
        [
            Self::External,
            Self::Pure,
            Self::Helper,
            Self::Undeclared,
            Self::Undefined,
        ]
        .into_iter()
        .map(Self::diagnostic)
        .find_map(|(prefix, hint)| detail.starts_with(prefix).then_some(hint))
    }
}

fn check_candidate_effects(module: &Module) -> Result<(), PoolError> {
    use axiom_effects::EffectError;
    axiom_effects::check_module_effects(module).map_err(|error| {
        // Capture the checker's rule while the declaration is available. Never
        // infer authority from a spelling in the untrusted candidate.
        let rule = match &error {
            EffectError::DisallowedExternalCall { .. } => EffectRule::External,
            EffectError::UndefinedEffect { .. } => EffectRule::Undefined,
            EffectError::UndeclaredEffect { source, .. } if !source.contains('.') => {
                EffectRule::Helper
            }
            EffectError::UndeclaredEffect { function, .. }
                if module
                    .functions
                    .iter()
                    .any(|f| f.name == *function && f.effects.is_empty()) =>
            {
                EffectRule::Pure
            }
            EffectError::UndeclaredEffect { .. } => EffectRule::Undeclared,
        };
        PoolError::EffectViolation(format!("{}{error}", rule.diagnostic().0))
    })
}

/// Produce a single-line repair hint for candidate-level `PoolError`s.
pub fn diagnose_pool_error_hint(err: &PoolError, candidate_source: &str) -> Option<String> {
    let msg = err.to_string();
    let msg_lower = msg.to_ascii_lowercase();

    match err {
        PoolError::CandidateContainsHole(_) => {
            return Some(
                "Remove all `?hole` placeholders from your candidate expression and return a complete pure expression."
                    .to_string(),
            );
        }
        PoolError::EffectViolation(detail) => {
            let hint = match EffectRule::hint(detail) {
                Some(hint) => hint,
                // Accept unprefixed checker diagnostics from older clients.
                _ if detail.contains("makes disallowed external host call") => "Remove external host calls such as `std::` and use pure Axiom operations.",
                _ if detail.contains("requires effect") && detail.contains("but does not declare it") => "Remove the undeclared effect. Keep the existing `with [...]` list unchanged.",
                _ => "The precise effect rule is unknown. Keep permissions unchanged and check the expression.",
            };
            return Some(hint.into());
        }
        PoolError::Parse(e) => {
            use axiom_parser::SeparatorSite;
            if let Some(site) = e.separator_site() {
                return Some(
                    match site {
                        SeparatorSite::MatchArm => "Separate match arms with commas.",
                        SeparatorSite::RecordField => "Separate record fields with commas.",
                        SeparatorSite::CallArgument => "Separate call arguments with commas.",
                    }
                    .into(),
                );
            }
        }
        PoolError::TypeError(_) if msg_lower.contains("cannot call ghost function") => {
            return Some("A `ghost fn` is specification-only. Remove the runtime call. Use inline expressions over in-scope inputs or pure runtime helpers.".into());
        }
        PoolError::TypeError(_) if msg_lower.contains("declared return type") => {
            return Some("Match the declared return type in every branch, including the payload types of constructors.".into());
        }
        PoolError::TypeError(_) => {}
        _ => return None,
    }

    // `fn` wrapper or `return` statement.
    if has_rust_fn_wrapper(candidate_source) {
        return Some(
            "Output ONLY the raw pure Axiom expression (do NOT wrap it in `fn ... { ... }`)."
                .to_string(),
        );
    }
    if has_standalone_return_keyword(candidate_source) {
        return Some(
            "Axiom is expression-oriented; remove `return` and evaluate directly to the resulting value."
                .to_string(),
        );
    }

    // Rust `::` path syntax.
    if candidate_source.contains("::") {
        if candidate_source.contains("std::")
            || candidate_source.contains("core::")
            || candidate_source.contains("alloc::")
        {
            return Some(
                "Remove `std::`/`core::`/`alloc::` host calls; only pure Axiom expressions or declared `with [...]` effects are allowed."
                    .to_string(),
            );
        }
        return Some(
            "Use dot syntax instead of `::` for enum variants (e.g. `Enum.Variant`, `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`)."
                .to_string(),
        );
    }

    // Rust tuple match or match guard (t06).
    if has_tuple_match(candidate_source) {
        return Some(
            "Axiom `match` takes a single value (no tuple matching `match (a, b)`); use nested `match a { ... => match b { ... } }`."
                .to_string(),
        );
    }
    if has_match_guard(candidate_source) {
        return Some(
            "Axiom does not support `match` guards (`Pat if cond =>`); put `if cond { ... } else { ... }` inside the match arm body."
                .to_string(),
        );
    }

    // Record pattern destructuring inside `match`.
    if msg_lower.contains("record pattern destructuring") {
        return Some(
            "Axiom does not support record destructuring in `match`; access fields with dot syntax (`v.field`)."
                .to_string(),
        );
    }

    // Rust trailing two-dot spread `..base` (t01, t06, t07).
    if has_trailing_two_dot_spread(candidate_source) {
        return Some(
            "Use leading three-dot spread syntax for record updates: `Type { ...base, field: val }` or `{ ...base, field: val }` (not trailing `..base`)."
                .to_string(),
        );
    }

    // Record update `ty_name` / base type mismatch (t01).
    if msg_lower.contains("record update type mismatch")
        || msg_lower.contains("unknown record type")
        || msg_lower.contains("non-record type")
        || msg_lower.contains("is an enum, not a record")
    {
        return Some(
            "Match the record update type prefix to the base record type (`Type { ...base, field: val }`), or construct the target record explicitly with all required fields."
                .to_string(),
        );
    }

    // `if ... then ...` / missing braces / missing `else`.
    if has_rust_if_then(candidate_source)
        || msg_lower.contains("not `then`")
        || msg_lower.contains("expected `else`")
        || msg_lower.contains("expected `if` or `{` after `else`")
    {
        return Some(
            "Pure `if` expressions require braces and an `else` branch: `if cond { a } else { b }` (never `if ... then ...`)."
                .to_string(),
        );
    }

    // Semicolon `;` instead of comma `,` between `match` arms.
    if msg_lower.contains("expected `,`") && has_semicolon_between_match_arms(candidate_source) {
        return Some(
            "Separate `match` arms with commas `,` (not semicolons `;`): `match x { Pat => a, _ => b }`."
                .to_string(),
        );
    }

    // Decimal / Int / Float mismatch or missing `d` suffix (t01, t02, t06, t07).
    if msg_lower.contains("decimal")
        || msg_lower.contains("float")
        || (msg_lower.contains("multiply or divide"))
    {
        return Some(
            "Use the `d` suffix for Decimal literals (e.g. `0.0d`); never mix Decimal with Float, and only use `*`/`/` (or `mul_div_floor(a, b, c)`) between Decimal and Int."
                .to_string(),
        );
    }

    // Unqualified enum variant or unknown identifier / qualified type.
    if msg_lower.contains("unknown identifier")
        || msg_lower.contains("unknown variable")
        || msg_lower.contains("unresolved qualified type")
        || msg_lower.contains("bare `some`")
        || msg_lower.contains("bare `ok`")
        || msg_lower.contains("bare `err`")
        || msg_lower.contains("bare `none`")
        || msg_lower.contains("variant")
    {
        return Some(
            "Qualify enum variants and namespaced types with dot syntax (e.g. `EnumType.Variant`, `Alias.Enum.Variant`, `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`)."
                .to_string(),
        );
    }

    None
}

/// Errors that prevent a worker submission or final module assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolError {
    Parse(ParseError),
    Load(String),
    EffectViolation(String),
    TypeError(String),
    UnknownHole(String),
    AlreadyResolved(String),
    MissingHole(String),
    CandidateContainsHole(String),
    Incomplete(Vec<String>),
    InsufficientEvidence {
        hole_id: String,
        level: ProofLevel,
    },
    CasFailure(String),
    ModuleVerificationFailed {
        function_name: String,
        reason: String,
    },
}

impl fmt::Display for PoolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(formatter, "could not parse Axiom source: {error}"),
            Self::Load(msg) => write!(formatter, "failed to load Axiom source: {msg}"),
            Self::EffectViolation(msg) => write!(formatter, "effect violation: {msg}"),
            Self::TypeError(msg) => write!(formatter, "type error: {msg}"),
            Self::UnknownHole(hole_id) => write!(formatter, "unknown hole `{hole_id}`"),
            Self::AlreadyResolved(hole_id) => {
                write!(
                    formatter,
                    "hole `{hole_id}` already has a verified solution"
                )
            }
            Self::MissingHole(hole_id) => write!(
                formatter,
                "pending hole `{hole_id}` is missing from the working module"
            ),
            Self::CandidateContainsHole(hole_id) => write!(
                formatter,
                "candidate solution for `{hole_id}` contains an unresolved hole, candidates must be closed expressions"
            ),
            Self::Incomplete(hole_ids) => write!(
                formatter,
                "module still has pending holes: {}",
                hole_ids.join(", ")
            ),
            Self::InsufficientEvidence { hole_id, level } => write!(
                formatter,
                "hole `{hole_id}` does not meet formal verification bar: evidence level is `{level:?}`, required `Proved`"
            ),
            Self::CasFailure(msg) => write!(formatter, "CAS commit failed: {msg}"),
            Self::ModuleVerificationFailed { function_name, reason } => write!(
                formatter,
                "module verification failed for function `{function_name}`: {reason}"
            ),
        }
    }
}

impl std::error::Error for PoolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(error) => Some(error),
            Self::Load(_)
            | Self::EffectViolation(_)
            | Self::TypeError(_)
            | Self::UnknownHole(_)
            | Self::AlreadyResolved(_)
            | Self::MissingHole(_)
            | Self::CandidateContainsHole(_)
            | Self::Incomplete(_)
            | Self::InsufficientEvidence { .. }
            | Self::CasFailure(_)
            | Self::ModuleVerificationFailed { .. } => None,
        }
    }
}

impl From<ParseError> for PoolError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

impl From<axiom_db::DbError> for PoolError {
    fn from(error: axiom_db::DbError) -> Self {
        Self::CasFailure(error.to_string())
    }
}

impl From<axiom_db::CasError> for PoolError {
    fn from(error: axiom_db::CasError) -> Self {
        Self::CasFailure(error.to_string())
    }
}

/// Replace a unique hole, preserving comments and grouping the expression
/// when necessary to reproduce the same AST as structural substitution.
///
/// Fails closed if `hole_id` is invalid, matches zero or multiple `?hole_id` tokens,
/// or if the replacement expression or resulting module fails to parse.
pub fn patch_hole_in_source(
    source: &str,
    hole_id: &str,
    replacement_expr: &str,
) -> Result<String, PoolError> {
    if hole_id.is_empty()
        || !hole_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(PoolError::CasFailure(format!(
            "invalid hole identifier `{hole_id}`"
        )));
    }

    let mut matches: Vec<(usize, usize)> = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Line comment: // ... \n
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment: /* ... */
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = bytes.len();
            }
            continue;
        }
        // String literal: "..." with backslash escapes
        if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                        i += ch_len;
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
            continue;
        }
        // Hole token: ?<hole_id> ensuring trailing identifier boundary
        if bytes[i] == b'?' {
            let start = i;
            let after_q = i + 1;
            if let Some(rest) = source[after_q..].strip_prefix(hole_id) {
                let next_is_ident = rest
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                if !next_is_ident {
                    let end = after_q + hole_id.len();
                    matches.push((start, end));
                    i = end;
                    continue;
                }
            }
        }
        let ch_len = source[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    match matches.as_slice() {
        [] => Err(PoolError::UnknownHole(hole_id.to_string())),
        [(start, end)] => {
            let solution = parse_strict_expr(replacement_expr)?;
            let mut expected = parse_module(source)?;
            if !expected
                .functions
                .iter_mut()
                .any(|f| replace_hole(&mut f.body, hole_id, &solution))
            {
                return Err(PoolError::UnknownHole(hole_id.to_string()));
            }
            // Re-parsing alone cannot detect precedence changes such as
            // `2 * ?term` becoming `2 * x + 1` after proving `2 * (x + 1)`.
            let patch = |text: &str| {
                let patched = format!("{}{}{}", &source[..*start], text, &source[*end..]);
                parse_module(&patched)
                    .is_ok_and(|actual| actual == expected)
                    .then_some(patched)
            };
            patch(replacement_expr)
                .or_else(|| patch(&format!("({replacement_expr})")))
                .or_else(|| patch(&format!("({replacement_expr}\n)")))
                .ok_or_else(|| {
                    PoolError::CasFailure(format!(
                        "patching `?{hole_id}` would change the verified expression"
                    ))
                })
        }
        _ => Err(PoolError::CasFailure(format!(
            "hole `?{hole_id}` appears {} times in source; expected exactly 1 occurrence",
            matches.len()
        ))),
    }
}

fn replace_hole(expression: &mut Expr, hole_id: &str, solution: &Expr) -> bool {
    let mut replaced = false;
    axiom_ast::visit_expr_mut_control(expression, &mut |expr| {
        if let Expr::Hole(current_id) = expr {
            if current_id == hole_id {
                *expr = solution.clone();
                replaced = true;
                return axiom_ast::VisitControl::SkipChildren;
            }
        }
        axiom_ast::VisitControl::Continue
    });
    replaced
}

fn ast_contains_any_hole_in_expr(expression: &Expr) -> bool {
    let mut has_hole = false;
    axiom_ast::visit_expr(expression, &mut |expr| {
        if matches!(expr, Expr::Hole(_)) {
            has_hole = true;
        }
    });
    has_hole
}

pub fn ast_contains_any_hole(module: &Module) -> bool {
    module
        .functions
        .iter()
        .any(|f| ast_contains_any_hole_in_expr(&f.body))
}

fn collect_type_symbols(ty: &axiom_ast::Type, out: &mut Vec<String>) {
    if let axiom_ast::Type::Custom(name) = ty {
        out.push(name.clone());
        let mut current = String::new();
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                current.push(ch);
            } else if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
}

fn collect_expr_symbols(expr: &Expr, out: &mut Vec<String>) {
    axiom_ast::visit_expr(expr, &mut |e| match e {
        Expr::Ident(name) => out.push(name.clone()),
        Expr::RecordInit {
            ty_name: Some(name),
            ..
        } => out.push(name.clone()),
        _ => {}
    });
}

fn extract_function_dependencies(func: &axiom_ast::FunctionDecl, module: &Module) -> Vec<NodeHash> {
    let mut deps = Vec::new();
    let mut pending = Vec::new();
    let mut visited_symbols = HashSet::new();
    let mut visited_types = HashSet::new();
    let mut visited_funcs = HashSet::new();
    let mut visited_effects = HashSet::new();

    for param in &func.params {
        collect_type_symbols(&param.ty, &mut pending);
    }
    collect_type_symbols(&func.return_type, &mut pending);
    for req in &func.requires {
        collect_expr_symbols(req, &mut pending);
    }
    for ens in &func.ensures {
        collect_expr_symbols(ens, &mut pending);
    }
    collect_expr_symbols(&func.body, &mut pending);
    for effect_name in &func.effects {
        if visited_effects.insert(effect_name.clone()) {
            if let Some(eff) = module.effects.iter().find(|e| &e.name == effect_name) {
                deps.push(axiom_db::compute_effect_hash(eff));
            }
        }
    }

    while let Some(sym) = pending.pop() {
        if !visited_symbols.insert(sym.clone()) {
            continue;
        }

        if let Some(ty) = module.types.iter().find(|t| match t {
            axiom_ast::TypeDef::Record { name, .. } => name == &sym,
            axiom_ast::TypeDef::Enum { name, .. } => name == &sym,
        }) {
            if visited_types.insert(sym.clone()) {
                deps.push(axiom_db::compute_type_hash(ty));
                match ty {
                    axiom_ast::TypeDef::Record {
                        fields, invariants, ..
                    } => {
                        for field in fields {
                            collect_type_symbols(&field.ty, &mut pending);
                        }
                        for inv in invariants {
                            collect_expr_symbols(inv, &mut pending);
                        }
                    }
                    axiom_ast::TypeDef::Enum { variants, .. } => {
                        for variant in variants {
                            for field in &variant.fields {
                                collect_type_symbols(&field.ty, &mut pending);
                            }
                        }
                    }
                }
            }
        }

        if sym != func.name {
            if let Some(other_func) = module.functions.iter().find(|f| f.name == sym) {
                if visited_funcs.insert(sym.clone()) {
                    deps.push(compute_function_hash(other_func));
                    for param in &other_func.params {
                        collect_type_symbols(&param.ty, &mut pending);
                    }
                    collect_type_symbols(&other_func.return_type, &mut pending);
                    for req in &other_func.requires {
                        collect_expr_symbols(req, &mut pending);
                    }
                    for ens in &other_func.ensures {
                        collect_expr_symbols(ens, &mut pending);
                    }
                    collect_expr_symbols(&other_func.body, &mut pending);
                    for effect_name in &other_func.effects {
                        if visited_effects.insert(effect_name.clone()) {
                            if let Some(eff) =
                                module.effects.iter().find(|e| &e.name == effect_name)
                            {
                                deps.push(axiom_db::compute_effect_hash(eff));
                            }
                        }
                    }
                }
            }
        }
    }

    deps.sort();
    deps.dedup();
    deps
}

/// High-level deep-module workspace providing a unified, formally verified workflow
/// for multi-agent hole resolution, verification, and assembly.
///
/// It encapsulates CAS storage, optimistic rebase, dependent-closure cascade verification,
/// and cryptographic receipt ledger behind a minimal, impenetrable interface.
#[derive(Debug, Clone)]
pub struct VerifiedWorkspace {
    inner: AgentTaskPool,
}

impl VerifiedWorkspace {
    /// Open a verified workspace with a skeleton module and underlying AST database.
    pub fn open(skeleton_module: Module, db: AstDatabase) -> Result<Self, PoolError> {
        Ok(Self {
            inner: AgentTaskPool::open_with_database(skeleton_module, db)?,
        })
    }

    /// Open or initialize a verified workspace backed by persistent files.
    pub fn open_persisted(
        skeleton_path: &std::path::Path,
        db_path: &std::path::Path,
    ) -> Result<Self, PoolError> {
        Ok(Self {
            inner: AgentTaskPool::open_persisted(skeleton_path, db_path)?,
        })
    }

    /// Parse an Axiom skeleton source string and initialize an in-memory verified workspace.
    pub fn from_source(source: &str) -> Result<Self, PoolError> {
        Ok(Self {
            inner: AgentTaskPool::from_source(source)?,
        })
    }

    /// Set the verification policy for this workspace.
    pub fn with_policy(mut self, policy: PoolVerificationPolicy) -> Self {
        self.inner = self.inner.with_policy(policy);
        self
    }

    /// Set verification policy mutably.
    pub fn set_policy(&mut self, policy: PoolVerificationPolicy) {
        self.inner.set_policy(policy);
    }

    /// Current verification policy of the workspace.
    pub fn policy(&self) -> PoolVerificationPolicy {
        self.inner.policy()
    }

    /// Dispatch task envelopes for all remaining holes.
    /// Each envelope encapsulates isolated readonly context capsules cutting off irrelevant code.
    pub fn dispatch_tasks(&self) -> Vec<TaskEnvelope> {
        self.pending_holes()
            .iter()
            .filter_map(|id| self.inner.envelope_for_hole(id).cloned())
            .collect()
    }

    /// Retrieve the task envelope for a specific hole.
    pub fn envelope_for_hole(&self, hole_id: &str) -> Option<&TaskEnvelope> {
        self.inner.envelope_for_hole(hole_id)
    }

    /// Retrieve the original HoleTask specification for a specific hole.
    pub fn task_for_hole(&self, hole_id: &str) -> Option<&HoleTask> {
        self.inner.task_for_hole(hole_id)
    }

    /// Return all hole tasks originally defined in the skeleton module.
    pub fn all_tasks(&self) -> &[HoleTask] {
        self.inner.all_tasks()
    }

    /// Return hole IDs that are still pending resolution in source order.
    pub fn pending_holes(&self) -> Vec<String> {
        self.inner.pending_hole_ids()
    }

    /// Return whether all holes in the workspace have been filled.
    pub fn holes_complete(&self) -> bool {
        self.inner.holes_complete()
    }

    /// Check whether all contracted functions across the entire module are formally proved.
    pub fn module_verified(&self) -> bool {
        self.inner.module_verified()
    }

    /// Check whether the workspace is fully verified: all holes filled AND all contracts proved.
    pub fn is_fully_verified(&self) -> bool {
        self.inner.is_fully_verified()
    }

    /// Submit a solution for a hole.
    ///
    /// Executes full pipeline: SMT theorem proving, dependent-closure cascade validation,
    /// optimistic AST rebase, and content-addressed receipt ledger commit.
    pub fn submit_solution(
        &mut self,
        hole_id: &str,
        source: &str,
    ) -> Result<SubmitOutcomeDto, PoolError> {
        self.submit_source(hole_id, source)
    }

    /// Submit a source code expression solution for a hole.
    pub fn submit_source(
        &mut self,
        hole_id: &str,
        source: &str,
    ) -> Result<SubmitOutcomeDto, PoolError> {
        let outcome =
            self.inner
                .submit_solution_with_outcome(hole_id, source, "verified-workspace")?;
        Ok(outcome.to_dto(hole_id))
    }

    /// Assemble the finalized, fully verified module with all holes resolved.
    /// Fails closed if any holes remain unsolved or lack formal proof.
    pub fn assemble_verified_module(&self) -> Result<Module, PoolError> {
        self.inner.assemble_verified_module()
    }

    /// Run the automatic self-healing repair loop on a failing hole using a named engine ("mock" or "codex").
    pub fn solve_and_heal(
        &mut self,
        hole_id: &str,
        engine: &str,
        max_steps: usize,
    ) -> Result<auto_heal::AutoHealOutcome, PoolError> {
        auto_heal::solve_and_heal_with_engine(&mut self.inner, hole_id, engine, max_steps)
    }

    /// Run the automated self-healing loop using a custom strategy closure.
    pub fn solve_and_heal_with_strategy<F>(
        &mut self,
        hole_id: &str,
        max_steps: usize,
        strategy: F,
    ) -> Result<auto_heal::AutoHealOutcome, PoolError>
    where
        F: FnMut(usize, Option<&str>) -> String,
    {
        auto_heal::solve_and_heal_with_strategy(&mut self.inner, hole_id, max_steps, strategy)
    }

    /// Readonly access to verified audit commits history.
    pub fn commits(&self) -> &[CommitRecord] {
        self.inner.commits()
    }

    /// Current root module hash in CAS.
    pub fn current_root(&self) -> Option<NodeHash> {
        self.inner.current_root()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_between_parsing_and_reading_sources_invalidates_the_workspace() {
        let path = std::env::temp_dir().join(format!("axiom-heal-edit-{}.ax", std::process::id()));
        let source = "fn f(x: Int) -> Int ensures { result == x } { ?h }";
        std::fs::write(&path, source).unwrap();
        let (module, paths) = load_module_with_imports(&path).unwrap();
        std::fs::write(&path, source.replace("result == x", "result == 0")).unwrap();
        let (tasks, workspace) = read_workspace_inputs(&path, &module, &paths).unwrap();
        let mut pool = AgentTaskPool::new_with_tasks(module, tasks);
        pool.workspace = Some(workspace);

        assert!(pool.ensure_current_sources().is_err());
        assert!(pool.refresh_for_heal().unwrap());
        assert_eq!(
            pool.task_for_hole("h").unwrap().contracts.ensures,
            ["result == 0"]
        );
        pool.ensure_current_sources().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(read_workspace_inputs(&path, &pool.verified_module, &paths).is_err());
    }

    #[test]
    fn envelope_dependency_hashes_track_nested_invariants_and_transitive_ghost_helpers() {
        let base_source = r#"
            ghost fn leaf_helper(v: Int) -> Bool {
                v >= 0
            }

            ghost fn mid_helper(v: Int) -> Bool {
                leaf_helper(v)
            }

            type Inner = {
                x: Int,
            } invariant {
                mid_helper(x),
            }

            type Outer = {
                inner: Inner,
            }

            fn use_outer(o: Outer) -> Int
                ensures { result >= 0 }
            {
                ?body
            }
        "#;

        let changed_invariant_source =
            base_source.replace("mid_helper(x),", "mid_helper(x), x < 100,");
        let changed_ghost_source = base_source.replace("v >= 0", "v >= 1");

        let base_pool = AgentTaskPool::from_source(base_source).expect("base parses");
        let inv_pool = AgentTaskPool::from_source(&changed_invariant_source)
            .expect("changed invariant parses");
        let ghost_pool =
            AgentTaskPool::from_source(&changed_ghost_source).expect("changed ghost parses");

        let base_deps = &base_pool
            .envelope_for_hole("body")
            .expect("base envelope")
            .dependency_hashes;
        let inv_deps = &inv_pool
            .envelope_for_hole("body")
            .expect("inv envelope")
            .dependency_hashes;
        let ghost_deps = &ghost_pool
            .envelope_for_hole("body")
            .expect("ghost envelope")
            .dependency_hashes;

        assert_ne!(
            base_deps, inv_deps,
            "changing a nested record invariant must change dependency_hashes"
        );
        assert_ne!(
            base_deps, ghost_deps,
            "changing a transitive ghost helper must change dependency_hashes"
        );
    }

    #[test]
    fn submit_rejects_if_then_else_with_parse_error_not_raw_type_error() {
        let source = r#"
            fn abs_val(x: Int) -> Int
                ensures { result >= 0 }
            {
                ?body
            }
        "#;
        let mut pool = AgentTaskPool::from_source(source).expect("source parses");
        let err = pool
            .submit_solution_with_outcome("body", "if x < 0 then -x else x", "test-agent")
            .expect_err("if..then..else must be rejected");
        match err {
            PoolError::Parse(parse_err) => {
                assert!(
                    parse_err.message.contains("not `then`")
                        || parse_err.message.contains("expected `{`"),
                    "expected actionable syntax message, got: {}",
                    parse_err.message
                );
            }
            other => panic!("expected PoolError::Parse, got: {other:?}"),
        }
    }

    #[test]
    fn submit_accepts_type_prefixed_record_update_and_rejects_record_pattern() {
        let source = r#"
            type Vault = {
                id: Int,
                liquid: Decimal,
                staked: Decimal,
            } invariant {
                liquid >= 0.0d,
                staked >= 0.0d,
                liquid <= 1000000000.0d,
                staked <= 1000000000.0d,
            }

            fn rebalance(v: Vault, amount: Decimal) -> Vault
                requires {
                    amount >= 0.0d,
                    amount <= v.liquid,
                    v.staked + amount <= 1000000000.0d,
                }
                ensures {
                    result.liquid + result.staked == v.liquid + v.staked,
                }
            {
                ?body
            }
        "#;
        let mut pool = AgentTaskPool::from_source(source).expect("source parses");

        let pat_err = pool
            .submit_solution_with_outcome(
                "body",
                "match v { Vault { id, liquid, staked } => v }",
                "test-agent",
            )
            .expect_err("record pattern destructuring must fail");
        match pat_err {
            PoolError::Parse(parse_err) => {
                assert!(
                    parse_err.message.contains("record pattern destructuring"),
                    "expected actionable record-pattern diagnostic, got: {}",
                    parse_err.message
                );
            }
            other => panic!("expected PoolError::Parse, got: {other:?}"),
        }

        let outcome = pool
            .submit_solution_with_outcome(
                "body",
                "Vault { ...v, liquid: v.liquid - amount, staked: v.staked + amount }",
                "test-agent",
            )
            .expect("type-prefixed record update must parse and verify");
        assert!(
            outcome.to_dto("body").proved,
            "expected type-prefixed record update to prove"
        );
    }

    #[test]
    fn diagnose_pool_error_hint_covers_all_common_llm_traps() {
        let parse_err = |msg: &str| {
            PoolError::Parse(ParseError {
                line: 1,
                column: 1,
                message: msg.to_string(),
            })
        };

        // 1. Ghost function call in non-ghost body (t01, t02, t06, t07).
        let ghost_hint = diagnose_pool_error_hint(
            &PoolError::TypeError(
                "in `calc`: cannot call ghost function `tier_rate_bps` from a non-ghost function body".into(),
            ),
            "tier_rate_bps(tier, amount)",
        )
        .expect("ghost hint");
        assert!(ghost_hint.contains("ghost fn") && ghost_hint.contains("inline"));

        // 2. Rust `::` path syntax.
        let path_hint = diagnose_pool_error_hint(&parse_err("unexpected token `:`"), "Tier::Gold")
            .expect("path hint");
        assert!(path_hint.contains("dot syntax") && path_hint.contains("Option.Some"));

        // 3. Tuple match (t06).
        let tuple_hint = diagnose_pool_error_hint(
            &parse_err("unexpected token `,`"),
            "match (e.state, event) { _ => e }",
        )
        .expect("tuple match hint");
        assert!(tuple_hint.contains("single value") && tuple_hint.contains("nested `match a"));

        // 4. Match guard (t06).
        let guard_hint = diagnose_pool_error_hint(
            &parse_err("expected `=>`"),
            "match x {\n  v if v > 0 => v,\n  _ => 0\n}",
        )
        .expect("match guard hint");
        assert!(guard_hint.contains("guard") && guard_hint.contains("if cond {"));

        // 5. Rust trailing two-dot spread (t01, t06, t07).
        let spread_hint = diagnose_pool_error_hint(
            &parse_err("expected field name"),
            "Escrow { held: 10.0d, ..e }",
        )
        .expect("spread hint");
        assert!(spread_hint.contains("...base"));

        // 6. Range syntax `0..n` inside forall must NOT trigger struct spread hint.
        let range_hint = diagnose_pool_error_hint(
            &parse_err("unexpected token `:`"),
            "forall i in 0..len(xs) { xs[i] >= 0 }",
        );
        assert!(range_hint.is_none());

        // 7. `if ... then ...`.
        let if_hint = diagnose_pool_error_hint(
            &parse_err("expected `{`, not `then`"),
            "if x > 0 then 1 else 0",
        )
        .expect("if then hint");
        assert!(if_hint.contains("if cond { a } else { b }"));

        // 8. Semicolon between match arms.
        let semi_hint =
            diagnose_pool_error_hint(&parse_err("expected `,`"), "match x { 0 => 1; _ => 2 }")
                .expect("semicolon match arm hint");
        assert!(semi_hint.contains("commas"));

        // 9. Decimal/Int/Float mismatch.
        let dec_hint = diagnose_pool_error_hint(
            &PoolError::TypeError(
                "cannot apply `Add` between `Decimal` and `Int`: Decimal and Int may only be mixed with Multiply or Divide".into(),
            ),
            "price + 1",
        )
        .expect("decimal hint");
        assert!(dec_hint.contains("0.0d") && dec_hint.contains("mul_div_floor"));

        // 10. Record update type mismatch (t01).
        let rec_hint = diagnose_pool_error_hint(
            &PoolError::TypeError(
                "record update type mismatch: expected `V2.Account`, got base of type `V1.Account`"
                    .into(),
            ),
            "V2.Account { ...old, reserve: 0.0d }",
        )
        .expect("record update hint");
        assert!(rec_hint.contains("base record type"));

        // 11. Undeclared effect vs external std:: call.
        let eff_hint = diagnose_pool_error_hint(
            &PoolError::EffectViolation(
                "function `reserve` requires effect `AuditLog` through `AuditLog.record` but does not declare it".into(),
            ),
            "AuditLog.record(1)",
        )
        .expect("effect hint");
        assert!(eff_hint.contains("with [...]"));

        let ext_hint = diagnose_pool_error_hint(
            &PoolError::EffectViolation(
                "function `reserve` makes disallowed external host call `std::fs::read` without an effect wrapper".into(),
            ),
            "std::fs::read(1)",
        )
        .expect("external call hint");
        assert!(ext_hint.contains("std::"));

        // 12. Candidate contains hole.
        let hole_hint =
            diagnose_pool_error_hint(&PoolError::CandidateContainsHole("h".into()), "?other")
                .expect("hole hint");
        assert!(hole_hint.contains("?hole"));

        // 13. `fn` wrapper and `return` statement.
        let fn_hint = diagnose_pool_error_hint(
            &parse_err("unexpected keyword `fn`"),
            "fn foo(x: Int) { x }",
        )
        .expect("fn wrapper hint");
        assert!(fn_hint.contains("raw pure Axiom expression"));

        let ret_hint =
            diagnose_pool_error_hint(&parse_err("unexpected identifier"), "return x + 1")
                .expect("return hint");
        assert!(ret_hint.contains("remove `return`"));

        // 14. Unqualified variant / unknown identifier.
        let qual_hint = diagnose_pool_error_hint(
            &PoolError::TypeError("unknown identifier `Pending`".into()),
            "Pending",
        )
        .expect("qualify hint");
        assert!(qual_hint.contains("EnumType.Variant"));
    }

    #[test]
    fn submit_outcome_dto_from_pool_error_classifies_candidate_vs_infra() {
        let parse_dto = SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::Parse(ParseError {
                line: 1,
                column: 10,
                message: "expected `{`, not `then`".into(),
            }),
            "if x > 0 then 1 else 0",
        )
        .expect("parse error must convert to DTO");
        assert_eq!(parse_dto.status, SubmitStatus::Rejected);
        assert!(!parse_dto.proved);
        assert_eq!(parse_dto.error_kind.as_deref(), Some("parse_error"));
        assert!(parse_dto.repair_hint.is_some());

        let type_dto = SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::TypeError(
                "cannot call ghost function `g` from a non-ghost function body".into(),
            ),
            "g(x)",
        )
        .expect("type error must convert to DTO");
        assert_eq!(type_dto.error_kind.as_deref(), Some("type_error"));
        assert!(type_dto.repair_hint.is_some());

        let eff_dto = SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::EffectViolation("requires effect `Log`".into()),
            "Log.write(1)",
        )
        .expect("effect error must convert to DTO");
        assert_eq!(eff_dto.error_kind.as_deref(), Some("effect_violation"));

        let hole_dto = SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::CandidateContainsHole("h0".into()),
            "?h0",
        )
        .expect("candidate hole error must convert to DTO");
        assert_eq!(
            hole_dto.error_kind.as_deref(),
            Some("candidate_contains_hole")
        );

        assert!(
            SubmitOutcomeDto::from_pool_error("h0", &PoolError::UnknownHole("h0".into()), "1",)
                .is_none()
        );
        assert!(SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::AlreadyResolved("h0".into()),
            "1",
        )
        .is_none());
        assert!(SubmitOutcomeDto::from_pool_error(
            "h0",
            &PoolError::CasFailure("boom".into()),
            "1",
        )
        .is_none());
    }

    #[test]
    fn from_source_populates_doc_comment_and_prompt_renders_spec_and_mul_div_floor() {
        let source = r#"
            /// Computes non-negative clamped value.
            fn clamp_nonneg(x: Int) -> Int
                ensures { result >= 0 }
            {
                ?clamp_h
            }
        "#;
        let pool = AgentTaskPool::from_source(source).expect("source parses");
        let task = pool.task_for_hole("clamp_h").expect("task exists");
        assert_eq!(
            task.doc_comment.as_deref(),
            Some("Computes non-negative clamped value.")
        );
        let prompt = auto_heal::build_hole_prompt(task, None, None);
        assert!(prompt.contains("Specification / Doc Comment:"));
        assert!(prompt.contains("Computes non-negative clamped value."));
        assert!(prompt.contains("mul_div_floor(a, b, c)"));
    }
}
