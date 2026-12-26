//! Inter-procedural cascading formal verification across dependency closures.
//!
//! When a symbol or function implementation changes, this module computes the
//! transitive downstream closure and verifies all affected contracted functions,
//! ensuring that local proofs do not silently break global contracts.

use std::collections::HashMap;

use axiom_ast::analysis::CallGraph;
use axiom_ast::Module;
use serde::{Deserialize, Serialize};

use crate::smtlib2::is_uncontracted_ghost_helper;
use crate::{verify_module_with_obligations, ObligationOutcome, ObligationReport, SmtResult};

/// 级联验证报告
#[derive(Debug, Clone, PartialEq)]
pub struct CascadeVerificationReport {
    /// 触发本次重验证的变更符号列表
    pub triggers: Vec<String>,
    /// 经过闭包展开后全部受影响并实际执行 SMT 检验的函数列表
    pub verified_functions: Vec<String>,
    /// 每个受检契约函数的 SMT 证明结果
    pub results: HashMap<String, SmtResult>,
    /// 级联失败/反例列表（若非空则证明级联受阻）
    pub failures: Vec<CascadeFailure>,
    /// 下游依赖闭包中尚包含未填洞的在途函数列表（待决下游依赖）
    pub pending_dependents: Vec<String>,
}

impl CascadeVerificationReport {
    /// 检查闭包内所有受影响契约函数是否全部证明通过（All Proved）且无在途待决依赖
    pub fn is_all_proved(&self) -> bool {
        self.failures.is_empty()
            && self.pending_dependents.is_empty()
            && self.results.values().all(|r| r.is_proved())
    }

    /// 检查是否存在契约破坏或致命失败
    pub fn has_failures(&self) -> bool {
        !self.failures.is_empty()
    }

    /// 是否仅因下游存在在途依赖而暂时未全闭合
    pub fn has_pending_dependents_only(&self) -> bool {
        self.failures.is_empty() && !self.pending_dependents.is_empty()
    }
}

/// 级联契约破坏诊断信息
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CascadeFailure {
    /// 验证失败的下游契约函数
    pub function_name: String,
    /// 导致其失败的上游触发符号
    pub trigger_symbol: String,
    /// 失败原因摘要
    pub reason: String,
    /// 失败或未知的证明义务明细
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_obligations: Vec<ObligationReport>,
}

/// 针对变更符号集合，计算下游传递影响闭包并执行级联 SMT 定理证明
pub fn verify_dependent_closure(
    module: &Module,
    changed_symbols: &[&str],
) -> CascadeVerificationReport {
    let graph = CallGraph::from_module(module);
    let closure = graph.transitive_dependents(changed_symbols);

    // 1. 搜集当前模块中所有仍包含 hole 的函数名称集合
    let hole_functions: Vec<&str> = module
        .functions
        .iter()
        .filter(|f| axiom_ast::expr_contains_hole(&f.body))
        .map(|f| f.name.as_str())
        .collect();

    // 2. 计算所有仍包含洞的函数的下游传递影响闭包（所有直接或间接依赖这些洞的函数）
    let pending_closure = graph.transitive_dependents(&hole_functions);

    let mut report = CascadeVerificationReport {
        triggers: changed_symbols.iter().map(|s| s.to_string()).collect(),
        verified_functions: Vec::new(),
        results: HashMap::new(),
        failures: Vec::new(),
        pending_dependents: Vec::new(),
    };

    let trigger_sym = changed_symbols.first().copied().unwrap_or("unknown");

    let mut ready_funcs = Vec::new();

    for func in &module.functions {
        let has_return_invariant = !module
            .expand_record_invariants_for_var("result", &func.return_type)
            .is_empty();
        let is_contracted = func.has_contracts() || has_return_invariant;
        if closure.contains(&func.name)
            && is_contracted
            && !is_uncontracted_ghost_helper(func, module)
        {
            report.verified_functions.push(func.name.clone());

            let is_downstream = !changed_symbols.contains(&func.name.as_str());

            // 若下游函数自身带洞，或者在其依赖链上存在尚未填完的洞，说明下游在途尚未完工，记为待决依赖，不可判定为破坏失败
            if is_downstream && pending_closure.contains(&func.name) {
                report.pending_dependents.push(func.name.clone());
                report.results.insert(
                    func.name.clone(),
                    SmtResult::Skipped("contains or depends on in-flight unresolved holes".into()),
                );
                continue;
            }

            ready_funcs.push(func);
        }
    }

    let batch_results = verify_module_with_obligations(module, &ready_funcs, false, 0);
    for (func_name, result, obligations, _falsification) in batch_results {
        if !result.is_proved() {
            let reason = match &result {
                SmtResult::CounterExample(ce) => {
                    format!("SMT counterexample found: {ce:?}")
                }
                SmtResult::VacuousContract { reason } => {
                    format!("vacuous contract: {reason}")
                }
                SmtResult::Unknown(r) => format!("solver unknown: {r}"),
                SmtResult::Skipped(r) => format!("verification skipped: {r}"),
                SmtResult::Sampled { points_checked } => {
                    format!("sampled {points_checked} points but not strictly proved")
                }
                SmtResult::Proved { .. } => unreachable!(),
            };
            let failed_obligations = obligations
                .into_iter()
                .filter(|o| {
                    matches!(
                        o.outcome,
                        ObligationOutcome::Failed { .. } | ObligationOutcome::Unknown(_)
                    )
                })
                .collect();

            report.failures.push(CascadeFailure {
                function_name: func_name.clone(),
                trigger_symbol: trigger_sym.to_string(),
                reason,
                failed_obligations,
            });
        }
        report.results.insert(func_name, result);
    }

    report
}
