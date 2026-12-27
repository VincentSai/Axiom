//! Coordination of independently produced implementations for holes in an Axiom module.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use axiom_ast::{Expr, Module};
use axiom_db::{
    compute_contract_hash, compute_envelope_hash, compute_expr_hash, compute_function_hash,
    AstDatabase, Candidate, CasError, CommitRecord, DraftCasExpectation, NodeHash, ProofLevel,
    TaskEnvelope,
};
use axiom_hole_extractor::extract_holes;
pub use axiom_hole_extractor::HoleTask;
use axiom_parser::{
    load_module_with_imports, parse_expr, parse_module, parse_strict_expr, LoadError, ParseError,
};
use axiom_smt::verify_function_with_obligations;
pub use axiom_smt::{ObligationOutcome, ObligationReport, SmtResult};
use serde::{Deserialize, Serialize};

use axiom_ast::merge::{merge_modules_3way, AstConflictReport};
use axiom_smt::cascade::verify_dependent_closure;

pub mod auto_heal;
pub mod llm;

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
    pub reason: Option<String>,
    pub conflict_report: Option<AstConflictReport>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_obligations: Vec<ObligationReport>,
}

impl SubmitOutcome {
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
                    Some(format!("{ce:?}")),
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
            reason,
            conflict_report: self.conflict_report.clone(),
            failed_obligations: self.failed_obligations.clone(),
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

/// A pool of hole tasks backed by a module whose accepted solutions are SMT-verified and committed via CAS.
#[derive(Debug, Clone)]
pub struct AgentTaskPool {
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
        let db = AstDatabase::in_memory();
        Self::open_with_database(skeleton_module, db)
            .expect("in-memory database pool initialization cannot fail")
    }

    /// Open or initialize a task pool backed by a shared AST database instance.
    ///
    /// Single Source of Truth (SSOT):
    /// - If the database already contains a `root_ref`, the authoritative module is loaded
    ///   directly from CAS storage, completely replacing the passed skeleton text.
    /// - Hole evidence ledger is rehydrated from stored commits and receipts.
    /// - Pending holes are derived dynamically by extracting unresolved holes from the authoritative AST.
    pub fn open_with_database(
        skeleton_module: Module,
        mut db: AstDatabase,
    ) -> Result<Self, PoolError> {
        let mut seen_holes = HashSet::new();
        let tasks = extract_holes(&skeleton_module)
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
        let skeleton_module = load_module_from_path(skeleton_path)?;
        let db = AstDatabase::open(db_path).map_err(|e| PoolError::CasFailure(e.to_string()))?;
        Self::open_with_database(skeleton_module, db)
    }

    /// Load an Axiom skeleton module (including multi-file `import`s) and create its in-memory task pool.
    pub fn from_file(source_path: &Path) -> Result<Self, PoolError> {
        Ok(Self::new(load_module_from_path(source_path)?))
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
        Ok(Self::new(parse_module(source)?))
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

        axiom_effects::check_module_effects(&candidate_module)
            .map_err(|e| PoolError::EffectViolation(e.to_string()))?;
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
        let current_status = self
            .hole_status(hole_id)
            .ok_or_else(|| PoolError::UnknownHole(hole_id.to_owned()))?;

        // 仅拦截已被正式证明（Verified）的洞；处于 Provisional 的草稿解允许继续提交升级为正式证明！
        if current_status == HoleStatus::Verified {
            return Err(PoolError::AlreadyResolved(hole_id.to_owned()));
        }

        let was_provisional = current_status == HoleStatus::Provisional;

        let solution = parse_strict_expr(solution_source)?;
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

        axiom_effects::check_module_effects(&candidate_module)
            .map_err(|e| PoolError::EffectViolation(e.to_string()))?;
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
                    && self.policy == PoolVerificationPolicy::Permissive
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
                if self.policy == PoolVerificationPolicy::Permissive {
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
            let failed_funcs: Vec<String> = cascade_report
                .failures
                .iter()
                .map(|f| f.function_name.clone())
                .collect();
            let failure_reasons: Vec<String> = cascade_report
                .failures
                .iter()
                .map(|f| format!("{}: {}", f.function_name, f.reason))
                .collect();
            let cascade_failed_obligations: Vec<ObligationReport> = cascade_report
                .failures
                .iter()
                .flat_map(|f| f.failed_obligations.iter().cloned())
                .collect();
            cas_events.push(CasEvent::CascadeVerificationFailed {
                failed_functions: failed_funcs,
                reasons: failure_reasons,
            });

            let representative_result = cascade_report
                .results
                .values()
                .find(|r| matches!(r, SmtResult::CounterExample(_)))
                .cloned()
                .or_else(|| {
                    cascade_report
                        .results
                        .values()
                        .find(|r| !r.is_proved())
                        .cloned()
                })
                .unwrap_or(SmtResult::Unknown("cascade verification failed".into()));

            return Ok(SubmitOutcome {
                smt_result: representative_result,
                cas_events,
                upgraded_to_verified: false,
                conflict_report: None,
                failed_obligations: cascade_failed_obligations,
            });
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

                axiom_effects::check_module_effects(&rebased_module)
                    .map_err(|e| PoolError::EffectViolation(e.to_string()))?;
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
                    let failed_funcs: Vec<String> = cascade_report
                        .failures
                        .iter()
                        .map(|f| f.function_name.clone())
                        .collect();
                    let failure_reasons: Vec<String> = cascade_report
                        .failures
                        .iter()
                        .map(|f| format!("{}: {}", f.function_name, f.reason))
                        .collect();
                    let cascade_failed_obligations: Vec<ObligationReport> = cascade_report
                        .failures
                        .iter()
                        .flat_map(|f| f.failed_obligations.iter().cloned())
                        .collect();
                    cas_events.push(CasEvent::CascadeVerificationFailed {
                        failed_functions: failed_funcs,
                        reasons: failure_reasons,
                    });

                    let representative_result = cascade_report
                        .results
                        .values()
                        .find(|r| matches!(r, SmtResult::CounterExample(_)))
                        .cloned()
                        .or_else(|| {
                            cascade_report
                                .results
                                .values()
                                .find(|r| !r.is_proved())
                                .cloned()
                        })
                        .unwrap_or(SmtResult::Unknown("cascade verification failed".into()));

                    return Ok(SubmitOutcome {
                        smt_result: representative_result,
                        cas_events,
                        upgraded_to_verified: false,
                        conflict_report: None,
                        failed_obligations: cascade_failed_obligations,
                    });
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
        let contracted_functions: Vec<&axiom_ast::FunctionDecl> = self
            .verified_module
            .functions
            .iter()
            .filter(|f| has_effective_contracts(f, &self.verified_module))
            .collect();
        if contracted_functions.is_empty() {
            return true;
        }
        contracted_functions.into_iter().all(|func| {
            let (res, _) = verify_function_with_obligations(func, &self.verified_module);
            res.is_proved()
        })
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

        // [Ticket 17 / Review Spec 2]: 唯一发布强门禁：全模块契约覆盖校验
        for func in &self.verified_module.functions {
            if has_effective_contracts(func, &self.verified_module) {
                let (res, obligations) =
                    verify_function_with_obligations(func, &self.verified_module);
                if !res.is_proved() {
                    let failed = extract_failed_obligations(&obligations);
                    let reason = if failed.is_empty() {
                        format!("{res:?}")
                    } else {
                        let details = failed
                            .iter()
                            .map(|ob| format!("{} ({:?})", ob.id, ob.kind))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{res:?}; failed obligations: {details}")
                    };
                    return Err(PoolError::ModuleVerificationFailed {
                        function_name: func.name.clone(),
                        reason,
                    });
                }
            }
        }

        Ok(self.verified_module.clone())
    }

    /// Assemble a provisional module draft (for inspection, review, or debugging).
    /// May contain unresolved holes or provisional implementations.
    pub fn assemble_provisional_module(&self) -> Module {
        self.provisional_module.clone()
    }
}

fn is_uncontracted_ghost_helper(func: &axiom_ast::FunctionDecl, module: &Module) -> bool {
    func.is_ghost
        && func.ensures.is_empty()
        && !module.type_has_record_invariants(&func.return_type)
}

fn has_effective_postconditions(func: &axiom_ast::FunctionDecl, module: &Module) -> bool {
    !func.ensures.is_empty() || module.type_has_record_invariants(&func.return_type)
}

fn has_effective_contracts(func: &axiom_ast::FunctionDecl, module: &Module) -> bool {
    if is_uncontracted_ghost_helper(func, module) {
        return false;
    }
    func.has_contracts() || module.type_has_record_invariants(&func.return_type)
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

fn load_module_from_path(source_path: &Path) -> Result<Module, PoolError> {
    match load_module_with_imports(source_path) {
        Ok((module, _)) => Ok(module),
        Err(LoadError::Parse { error, .. }) => Err(PoolError::Parse(error)),
        Err(other) => Err(PoolError::Load(other.to_string())),
    }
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

/// Lexically locate the unique `?hole_id` token in `source` and replace it verbatim
/// with `replacement_expr`, preserving all comments and surrounding formatting.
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
            parse_strict_expr(replacement_expr)?;
            let mut patched =
                String::with_capacity(source.len() - (end - start) + replacement_expr.len());
            patched.push_str(&source[..*start]);
            patched.push_str(replacement_expr);
            patched.push_str(&source[*end..]);
            parse_module(&patched)?;
            Ok(patched)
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
}
