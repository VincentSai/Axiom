//! 全模块函数能力分析摘要与边界安全门禁 (Function Capability Summary & Safety Gates).
//!
//! 作为编译期与形式化验证期的全模块函数能力快照分析工具，提供单一权威的函数纯度判定、
//! Effect 传递闭包、浮点污染闭包、Decimal 微元使用、潜在算术溢出以及未知外部调用安全门禁。
//! 本模块并非独立全指令集 IR，而是轻量级、面向契约与安全证明的函数属性分析摘要表 (Capability Map)。

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

use crate::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeEnv, UnaryOperator,
};

/// 描述单个函数能力特征与边界属性的统一 IR 摘要
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionCapabilitySummary {
    /// 函数名称
    pub name: String,
    /// 是否包含前置/后置形式化契约 (requires / ensures)
    pub has_contracts: bool,
    /// 是否为纯函数 (Pure):
    /// 1. 自身没有声明 effects
    /// 2. 不包含任何未声明的未知外部调用 (transitive_has_unknown_external_callees == false)
    /// 3. 所调用的全部传递下游函数也均为纯函数 (transitive_effects.is_empty())
    pub is_pure: bool,
    /// 本地直接是否包含未受严格实数理论证明支持的浮点运算或类型:
    /// - 参数或返回值类型为 Float
    /// - 契约或函数体中包含 Float 字面量、Float 算术/比较/否定
    pub local_float_tainted: bool,
    /// 传递闭包中是否被浮点污染:
    /// 自身为 local_float_tainted，或其传递调用的任何下游模块内函数为 local_float_tainted
    pub transitive_float_tainted: bool,
    /// 是否包含 Decimal 运算/类型/字段访问
    pub has_decimal: bool,
    /// 是否包含可能发生溢出的整数算术运算 (+, -, *, /, %)
    pub may_overflow: bool,
    /// 直接调用的模块内已知函数集合
    pub direct_callees: HashSet<String>,
    /// 传递调用的全量模块内已知函数闭包 (Transitive Callee Closure)
    pub transitive_callees: HashSet<String>,
    /// 本地是否直接包含未知的外部函数调用（即调用的符号未在当前 Module 中声明）
    pub has_unknown_external_callees: bool,
    /// 传递闭包中是否包含任何未知外部函数调用（自身直接调用或下游传递调用）
    pub transitive_has_unknown_external_callees: bool,
    /// 自身显式声明的 Effect 列表
    pub declared_effects: Vec<String>,
    /// 传递累积的所有下游 Effect 集合
    pub transitive_effects: HashSet<String>,
}

/// 模块级全量函数能力映射表与查询接口
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ModuleCapabilityMap {
    summaries: HashMap<String, FunctionCapabilitySummary>,
}

impl ModuleCapabilityMap {
    /// 从模块 AST 构建不可变的全模块函数能力快照
    pub fn from_module(module: &Module) -> Self {
        let known_functions: HashSet<String> =
            module.functions.iter().map(|f| f.name.clone()).collect();
        let known_enums: HashMap<&str, &Vec<crate::VariantDef>> = module
            .types
            .iter()
            .filter_map(|ty_def| match ty_def {
                crate::TypeDef::Enum { name, variants } => Some((name.as_str(), variants)),
                _ => None,
            })
            .collect();
        let known_effects: HashSet<&str> =
            module.effects.iter().map(|eff| eff.name.as_str()).collect();

        // 1. 本地特征扫描
        let mut local_summaries = HashMap::new();
        for func in &module.functions {
            let mut direct_callees = HashSet::new();
            let mut has_unknown_callees = false;

            // 检查直接调用
            let mut extract_calls = |expr: &Expr| {
                crate::visit_expr(expr, &mut |e| {
                    if let Expr::Call { callee, args } = e {
                        if let Expr::Ident(ref name) = **callee {
                            if known_functions.contains(name) {
                                direct_callees.insert(name.clone());
                            } else {
                                let is_builtin_ctor =
                                    matches!(name.as_str(), "Some" | "Ok" | "Err")
                                        && args.len() == 1
                                        && !func.params.iter().any(|p| p.name == *name);
                                let is_builtin_list_op = ((name == "len" && args.len() == 1)
                                    || (matches!(name.as_str(), "push" | "concat")
                                        && args.len() == 2))
                                    && !func.params.iter().any(|p| p.name == *name);
                                let is_builtin_arith_op = name == "mul_div_floor"
                                    && args.len() == 3
                                    && !func.params.iter().any(|p| p.name == *name);
                                if !is_builtin_ctor && !is_builtin_list_op && !is_builtin_arith_op {
                                    has_unknown_callees = true;
                                }
                            }
                        } else if let Expr::FieldAccess { target, field } = callee.as_ref() {
                            let is_enum_ctor = matches!(
                                target.as_ref(),
                                Expr::Ident(ref enum_name)
                                    if !func.params.iter().any(|p| p.name == *enum_name)
                                        && known_enums.get(enum_name.as_str()).is_some_and(
                                            |variants| {
                                                variants.iter().any(|v| {
                                                    &v.name == field && v.fields.len() == args.len()
                                                })
                                            }
                                        )
                            );
                            let is_builtin_qualified_ctor = matches!(
                                target.as_ref(),
                                Expr::Ident(ref en)
                                    if !func.params.iter().any(|p| p.name == *en)
                                        && !known_enums.contains_key(en.as_str())
                                        && ((en == "Option"
                                            && field == "Some"
                                            && args.len() == 1)
                                            || (en == "Result"
                                                && matches!(field.as_str(), "Ok" | "Err")
                                                && args.len() == 1))
                            );
                            let target_is_effect_or_enum = matches!(
                                target.as_ref(),
                                Expr::Ident(ref id)
                                    if !func.params.iter().any(|p| p.name == *id)
                                        && (known_effects.contains(id.as_str())
                                            || known_enums.contains_key(id.as_str()))
                            );
                            let is_list_len_method =
                                field == "len" && args.is_empty() && !target_is_effect_or_enum;
                            if !is_enum_ctor && !is_builtin_qualified_ctor && !is_list_len_method {
                                has_unknown_callees = true;
                            }
                        } else {
                            has_unknown_callees = true;
                        }
                    }
                });
            };

            let mut expanded_invariants = Vec::new();
            for param in &func.params {
                expanded_invariants
                    .extend(module.expand_record_invariants_for_var(&param.name, &param.ty));
            }
            expanded_invariants
                .extend(module.expand_record_invariants_for_var("result", &func.return_type));

            extract_calls(&func.body);
            for req in &func.requires {
                extract_calls(req);
            }
            for ens in &func.ensures {
                extract_calls(ens);
            }
            for inv in &expanded_invariants {
                extract_calls(inv);
            }

            let mut type_env = TypeEnv::new(module, Some(func));

            let local_float = function_has_local_unsupported_float(
                func,
                module,
                &expanded_invariants,
                &mut type_env,
            );
            let has_decimal = function_has_decimal_usage(func, module, &mut type_env);
            let may_overflow = function_may_overflow(func, module, &mut type_env);

            let summary = FunctionCapabilitySummary {
                name: func.name.clone(),
                has_contracts: func.has_contracts(),
                is_pure: false, // 待传递闭包计算后决定
                local_float_tainted: local_float,
                transitive_float_tainted: local_float,
                has_decimal,
                may_overflow,
                direct_callees,
                transitive_callees: HashSet::new(),
                has_unknown_external_callees: has_unknown_callees,
                transitive_has_unknown_external_callees: has_unknown_callees,
                declared_effects: func.effects.clone(),
                transitive_effects: HashSet::new(),
            };
            local_summaries.insert(func.name.clone(), summary);
        }

        // 2. 传递闭包传播 (Transitive Propagation)
        let mut final_summaries = local_summaries.clone();

        for summary in final_summaries.values_mut() {
            let mut visited = HashSet::new();
            let mut queue = VecDeque::new();

            for callee in &summary.direct_callees {
                if visited.insert(callee.clone()) {
                    queue.push_back(callee.clone());
                }
            }

            let mut trans_float = summary.local_float_tainted;
            let mut trans_unknown = summary.has_unknown_external_callees;
            let mut trans_effects = HashSet::new();

            while let Some(current) = queue.pop_front() {
                if let Some(callee_summary) = local_summaries.get(&current) {
                    if callee_summary.local_float_tainted {
                        trans_float = true;
                    }
                    if callee_summary.has_unknown_external_callees {
                        trans_unknown = true;
                    }
                    for eff in &callee_summary.declared_effects {
                        trans_effects.insert(eff.clone());
                    }

                    for next_callee in &callee_summary.direct_callees {
                        if visited.insert(next_callee.clone()) {
                            queue.push_back(next_callee.clone());
                        }
                    }
                }
            }

            summary.transitive_callees = visited;
            summary.transitive_float_tainted = trans_float;
            summary.transitive_has_unknown_external_callees = trans_unknown;
            summary.transitive_effects = trans_effects;

            // 纯函数判定规则：
            // 自身无 effect、下游传递无 effect、且无未知外部黑盒调用
            summary.is_pure = summary.declared_effects.is_empty()
                && summary.transitive_effects.is_empty()
                && !summary.transitive_has_unknown_external_callees;
        }

        Self {
            summaries: final_summaries,
        }
    }

    /// 获取指定函数的能力摘要
    pub fn get(&self, name: &str) -> Option<&FunctionCapabilitySummary> {
        self.summaries.get(name)
    }

    /// 判断函数是否处于传递浮点污染状态
    pub fn is_transitive_float_tainted(&self, name: &str) -> bool {
        self.summaries
            .get(name)
            .map(|s| s.transitive_float_tainted)
            .unwrap_or(false)
    }

    /// 判断函数是否为严格纯函数
    pub fn is_pure(&self, name: &str) -> bool {
        self.summaries.get(name).map(|s| s.is_pure).unwrap_or(false)
    }

    /// 判断函数自身或其传递调用中是否包含未知外部调用
    pub fn has_unknown_external_callees(&self, name: &str) -> bool {
        self.summaries
            .get(name)
            .map(|s| s.transitive_has_unknown_external_callees)
            .unwrap_or(true) // 未知函数自身默认视为包含未知外部调用 (Fail-Closed)
    }

    /// 获取模块所有函数的摘要表引用
    pub fn all_summaries(&self) -> &HashMap<String, FunctionCapabilitySummary> {
        &self.summaries
    }

    /// 模块中是否有任何函数涉及浮点运算或浮点污染
    pub fn has_any_float(&self) -> bool {
        self.summaries.values().any(|s| s.transitive_float_tainted)
    }

    /// 模块中是否有任何函数涉及 Decimal 运算或类型
    pub fn has_any_decimal(&self) -> bool {
        self.summaries.values().any(|s| s.has_decimal)
    }

    /// 模块中是否有任何函数涉及未知外部调用
    pub fn has_any_unknown_external_callees(&self) -> bool {
        self.summaries
            .values()
            .any(|s| s.transitive_has_unknown_external_callees)
    }
}

// ---------------------------------------------------------------------------
// 局部特征递归检测辅助函数
// ---------------------------------------------------------------------------

/// Recursively checks whether a type contains `Type::Float` directly, inside
/// generic container arguments (`List<Float>`, `Option<Float>`, `Result<..., Float>`),
/// or within referenced `Record` fields / `Enum` variant payloads, guarded against cycles.
pub fn type_contains_float(ty: &Type, module: &Module, visiting: &mut HashSet<String>) -> bool {
    match ty {
        Type::Float => true,
        Type::Custom(name) => {
            let trimmed = name.trim();
            if trimmed == "Float" {
                return true;
            }
            if let Some(open) = trimmed.find('<') {
                if trimmed.ends_with('>') {
                    let inner = &trimmed[open + 1..trimmed.len() - 1];
                    let mut depth = 0usize;
                    let mut start = 0usize;
                    for (i, c) in inner.char_indices() {
                        match c {
                            '<' | '(' => depth += 1,
                            '>' | ')' => depth = depth.saturating_sub(1),
                            ',' if depth == 0 => {
                                let arg = inner[start..i].trim();
                                if type_contains_float(
                                    &Type::Custom(arg.to_string()),
                                    module,
                                    visiting,
                                ) {
                                    return true;
                                }
                                start = i + 1;
                            }
                            _ => {}
                        }
                    }
                    let last = inner[start..].trim();
                    if type_contains_float(&Type::Custom(last.to_string()), module, visiting) {
                        return true;
                    }
                }
            }
            if !visiting.insert(trimmed.to_string()) {
                return false;
            }
            let found = module.types.iter().any(|def| match def {
                crate::TypeDef::Record { name, fields, .. } if name == trimmed => fields
                    .iter()
                    .any(|f| type_contains_float(&f.ty, module, visiting)),
                crate::TypeDef::Enum { name, variants } if name == trimmed => {
                    variants.iter().any(|v| {
                        v.fields
                            .iter()
                            .any(|f| type_contains_float(&f.ty, module, visiting))
                    })
                }
                _ => false,
            });
            visiting.remove(trimmed);
            found
        }
        _ => false,
    }
}

fn expr_contains_float_operation(expr: &Expr, type_env: &mut TypeEnv) -> bool {
    match expr {
        Expr::Literal(Literal::Float(_)) => true,
        Expr::Ident(name) => type_env.lookup(name) == Some(Type::Float),
        Expr::Call { callee, args } => {
            if let Expr::Ident(fn_name) = callee.as_ref() {
                if let Some(f) = type_env
                    .module()
                    .functions
                    .iter()
                    .find(|f| &f.name == fn_name)
                {
                    if type_contains_float(&f.return_type, type_env.module(), &mut HashSet::new()) {
                        return true;
                    }
                }
            }
            args.iter()
                .any(|a| expr_contains_float_operation(a, type_env))
        }
        Expr::BinaryOp { left, right, .. } => {
            let lt = type_env.infer_type(left);
            let rt = type_env.infer_type(right);
            if (lt == Some(Type::Float) || rt == Some(Type::Float))
                && lt != Some(Type::Decimal)
                && rt != Some(Type::Decimal)
            {
                return true;
            }
            let left_is_decimal_ctx_lit = matches!(left.as_ref(), Expr::Literal(Literal::Float(_)))
                && rt == Some(Type::Decimal);
            let right_is_decimal_ctx_lit =
                matches!(right.as_ref(), Expr::Literal(Literal::Float(_)))
                    && lt == Some(Type::Decimal);
            let left_tainted =
                !left_is_decimal_ctx_lit && expr_contains_float_operation(left, type_env);
            let right_tainted =
                !right_is_decimal_ctx_lit && expr_contains_float_operation(right, type_env);
            left_tainted || right_tainted
        }
        Expr::UnaryOp { op, operand } => {
            if *op == UnaryOperator::Negate && type_env.infer_type(operand) == Some(Type::Float) {
                return true;
            }
            expr_contains_float_operation(operand, type_env)
        }
        Expr::Block { statements, tail } => {
            let mut child_env = type_env.clone();
            child_env.push_scope();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    if expr_contains_float_operation(value, &mut child_env) {
                        return true;
                    }
                    if let Some(ty) = child_env.infer_type(value) {
                        child_env.insert(name.clone(), ty);
                    }
                } else if expr_contains_float_operation(stmt, &mut child_env) {
                    return true;
                }
            }
            if let Some(t) = tail {
                expr_contains_float_operation(t, &mut child_env)
            } else {
                false
            }
        }
        Expr::Match { target, arms } => {
            if expr_contains_float_operation(target, type_env) {
                return true;
            }
            let target_ty = type_env.infer_type(target);
            for arm in arms {
                let mut child_env = type_env.clone();
                child_env.push_scope();
                child_env.bind_pattern_into(&arm.pattern, target_ty.as_ref());
                if expr_contains_float_operation(&arm.body, &mut child_env) {
                    return true;
                }
            }
            false
        }
        Expr::Let { name, value } => {
            if expr_contains_float_operation(value, type_env) {
                return true;
            }
            if let Some(ty) = type_env.infer_type(value) {
                type_env.insert(name.clone(), ty);
            }
            false
        }
        Expr::RecordInit { fields, .. } => fields
            .iter()
            .any(|(_, v)| expr_contains_float_operation(v, type_env)),
        Expr::RecordUpdate { base, updates, .. } => {
            expr_contains_float_operation(base, type_env)
                || updates
                    .iter()
                    .any(|(_, v)| expr_contains_float_operation(v, type_env))
        }
        Expr::FieldAccess { target, .. } => expr_contains_float_operation(target, type_env),
        Expr::ListLit(elems) => elems
            .iter()
            .any(|elem| expr_contains_float_operation(elem, type_env)),
        Expr::Index { target, index } => {
            expr_contains_float_operation(target, type_env)
                || expr_contains_float_operation(index, type_env)
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        }
        | Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            if expr_contains_float_operation(start, type_env)
                || expr_contains_float_operation(end, type_env)
            {
                return true;
            }
            let mut child_env = type_env.clone();
            child_env.push_scope();
            child_env.insert(var.clone(), Type::Int);
            expr_contains_float_operation(body, &mut child_env)
        }
        _ => false,
    }
}

fn function_has_local_unsupported_float(
    func: &FunctionDecl,
    module: &Module,
    expanded_invariants: &[Expr],
    type_env: &mut TypeEnv,
) -> bool {
    if type_contains_float(&func.return_type, module, &mut HashSet::new()) {
        return true;
    }
    if func
        .params
        .iter()
        .any(|p| type_contains_float(&p.ty, module, &mut HashSet::new()))
    {
        return true;
    }
    if expr_contains_float_operation(&func.body, type_env) {
        return true;
    }
    for req in &func.requires {
        if expr_contains_float_operation(req, type_env) {
            return true;
        }
    }
    for ens in &func.ensures {
        if expr_contains_float_operation(ens, type_env) {
            return true;
        }
    }
    for inv in expanded_invariants {
        if expr_contains_float_operation(inv, type_env) {
            return true;
        }
    }
    false
}

fn expr_contains_decimal(expr: &Expr, type_env: &mut TypeEnv) -> bool {
    if type_env.infer_type(expr) == Some(Type::Decimal) {
        return true;
    }
    match expr {
        Expr::Literal(Literal::Decimal(_)) => true,
        Expr::Ident(name) => type_env.lookup(name) == Some(Type::Decimal),
        Expr::BinaryOp { left, right, .. } => {
            expr_contains_decimal(left, type_env) || expr_contains_decimal(right, type_env)
        }
        Expr::UnaryOp { operand, .. } => expr_contains_decimal(operand, type_env),
        Expr::Call { callee: _, args } => args.iter().any(|a| expr_contains_decimal(a, type_env)),
        Expr::Block { statements, tail } => {
            let mut child_env = type_env.clone();
            child_env.push_scope();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    if expr_contains_decimal(value, &mut child_env) {
                        return true;
                    }
                    if let Some(ty) = child_env.infer_type(value) {
                        child_env.insert(name.clone(), ty);
                    }
                } else if expr_contains_decimal(stmt, &mut child_env) {
                    return true;
                }
            }
            if let Some(t) = tail {
                expr_contains_decimal(t, &mut child_env)
            } else {
                false
            }
        }
        Expr::Match { target, arms } => {
            if expr_contains_decimal(target, type_env) {
                return true;
            }
            let target_ty = type_env.infer_type(target);
            for arm in arms {
                let mut child_env = type_env.clone();
                child_env.push_scope();
                if let Pattern::Ident(ref id) = arm.pattern {
                    if let Some(ref ty) = target_ty {
                        child_env.insert(id.clone(), ty.clone());
                    }
                }
                if expr_contains_decimal(&arm.body, &mut child_env) {
                    return true;
                }
            }
            false
        }
        Expr::RecordInit { fields, .. } => fields
            .iter()
            .any(|(_, v)| expr_contains_decimal(v, type_env)),
        Expr::RecordUpdate { base, updates, .. } => {
            expr_contains_decimal(base, type_env)
                || updates
                    .iter()
                    .any(|(_, v)| expr_contains_decimal(v, type_env))
        }
        Expr::FieldAccess { target, .. } => expr_contains_decimal(target, type_env),
        Expr::ListLit(elems) => elems
            .iter()
            .any(|elem| expr_contains_decimal(elem, type_env)),
        Expr::Index { target, index } => {
            expr_contains_decimal(target, type_env) || expr_contains_decimal(index, type_env)
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        }
        | Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            if expr_contains_decimal(start, type_env) || expr_contains_decimal(end, type_env) {
                return true;
            }
            let mut child_env = type_env.clone();
            child_env.push_scope();
            child_env.insert(var.clone(), Type::Int);
            expr_contains_decimal(body, &mut child_env)
        }
        _ => false,
    }
}

fn function_has_decimal_usage(
    func: &FunctionDecl,
    _module: &Module,
    type_env: &mut TypeEnv,
) -> bool {
    if func.return_type.contains_decimal() {
        return true;
    }
    if func.params.iter().any(|p| p.ty.contains_decimal()) {
        return true;
    }
    if expr_contains_decimal(&func.body, type_env) {
        return true;
    }
    for req in &func.requires {
        if expr_contains_decimal(req, type_env) {
            return true;
        }
    }
    for ens in &func.ensures {
        if expr_contains_decimal(ens, type_env) {
            return true;
        }
    }
    false
}

fn expr_may_overflow(expr: &Expr, type_env: &mut TypeEnv) -> bool {
    match expr {
        Expr::BinaryOp { left, op, right } => {
            match op {
                BinaryOperator::Add
                | BinaryOperator::Subtract
                | BinaryOperator::Multiply
                | BinaryOperator::Divide
                | BinaryOperator::Modulo => {
                    let lt = type_env.infer_type(left);
                    let rt = type_env.infer_type(right);
                    if lt == Some(Type::Int) || rt == Some(Type::Int) {
                        return true;
                    }
                }
                _ => {}
            }
            expr_may_overflow(left, type_env) || expr_may_overflow(right, type_env)
        }
        Expr::UnaryOp { operand, .. } => expr_may_overflow(operand, type_env),
        Expr::Call { callee: _, args } => args.iter().any(|a| expr_may_overflow(a, type_env)),
        Expr::Block { statements, tail } => {
            let mut child_env = type_env.clone();
            child_env.push_scope();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    if expr_may_overflow(value, &mut child_env) {
                        return true;
                    }
                    if let Some(ty) = child_env.infer_type(value) {
                        child_env.insert(name.clone(), ty);
                    }
                } else if expr_may_overflow(stmt, &mut child_env) {
                    return true;
                }
            }
            if let Some(t) = tail {
                expr_may_overflow(t, &mut child_env)
            } else {
                false
            }
        }
        Expr::Match { target, arms } => {
            if expr_may_overflow(target, type_env) {
                return true;
            }
            let target_ty = type_env.infer_type(target);
            for arm in arms {
                let mut child_env = type_env.clone();
                child_env.push_scope();
                if let Pattern::Ident(ref id) = arm.pattern {
                    if let Some(ref ty) = target_ty {
                        child_env.insert(id.clone(), ty.clone());
                    }
                }
                if expr_may_overflow(&arm.body, &mut child_env) {
                    return true;
                }
            }
            false
        }
        Expr::RecordInit { fields, .. } => {
            fields.iter().any(|(_, v)| expr_may_overflow(v, type_env))
        }
        Expr::RecordUpdate { base, updates, .. } => {
            expr_may_overflow(base, type_env)
                || updates.iter().any(|(_, v)| expr_may_overflow(v, type_env))
        }
        Expr::FieldAccess { target, .. } => expr_may_overflow(target, type_env),
        Expr::ListLit(elems) => elems.iter().any(|elem| expr_may_overflow(elem, type_env)),
        Expr::Index { target, index } => {
            expr_may_overflow(target, type_env) || expr_may_overflow(index, type_env)
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        }
        | Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            if expr_may_overflow(start, type_env) || expr_may_overflow(end, type_env) {
                return true;
            }
            let mut child_env = type_env.clone();
            child_env.push_scope();
            child_env.insert(var.clone(), Type::Int);
            expr_may_overflow(body, &mut child_env)
        }
        _ => false,
    }
}

fn function_may_overflow(func: &FunctionDecl, _module: &Module, type_env: &mut TypeEnv) -> bool {
    if expr_may_overflow(&func.body, type_env) {
        return true;
    }
    for req in &func.requires {
        if expr_may_overflow(req, type_env) {
            return true;
        }
    }
    for ens in &func.ensures {
        if expr_may_overflow(ens, type_env) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_type_contains_decimal_nested() {
        assert!(Type::Decimal.contains_decimal());
        assert!(!Type::Int.contains_decimal());
        assert!(!Type::Float.contains_decimal());
        assert!(Type::Custom("List<Decimal>".into()).contains_decimal());
        assert!(Type::Custom("Option<Decimal>".into()).contains_decimal());
        assert!(Type::Custom("Result<Decimal, String>".into()).contains_decimal());
        assert!(Type::Custom("Result<String, Decimal>".into()).contains_decimal());
        assert!(!Type::Custom("List<Int>".into()).contains_decimal());
        assert!(!Type::Custom("Result<Int, String>".into()).contains_decimal());
    }

    #[test]
    fn test_module_capability_map_nested_decimal() {
        let module = Module {
            types: vec![],
            effects: vec![],
            functions: vec![FunctionDecl {
                name: "calculate_balances".into(),
                params: vec![crate::FunctionParam {
                    name: "amounts".into(),
                    ty: Type::Custom("List<Decimal>".into()),
                }],
                return_type: Type::Custom("Option<Decimal>".into()),
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Literal(Literal::Decimal(100_000_000)),
                is_ghost: false,
            }],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        assert!(cap_map.has_any_decimal());
        let summary = cap_map.get("calculate_balances").unwrap();
        assert!(summary.has_decimal);
        assert!(summary.is_pure);
        assert!(!summary.transitive_float_tainted);
    }

    #[test]
    fn test_record_with_float_field_and_generics_taint_function() {
        let module = Module {
            types: vec![
                crate::TypeDef::Record {
                    name: "Metrics".into(),
                    fields: vec![crate::FieldDef {
                        name: "ratio".into(),
                        ty: Type::Float,
                    }],
                    invariants: vec![],
                },
                crate::TypeDef::Enum {
                    name: "Reading".into(),
                    variants: vec![crate::VariantDef {
                        name: "Sample".into(),
                        fields: vec![crate::FieldDef {
                            name: "v".into(),
                            ty: Type::Custom("Option<Float>".into()),
                        }],
                    }],
                },
            ],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "use_metrics".into(),
                    params: vec![crate::FunctionParam {
                        name: "m".into(),
                        ty: Type::Custom("Metrics".into()),
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Literal(Literal::Int(1)),
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "use_reading".into(),
                    params: vec![crate::FunctionParam {
                        name: "r".into(),
                        ty: Type::Custom("Reading".into()),
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Literal(Literal::Int(1)),
                    is_ghost: false,
                },
            ],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        assert!(cap_map.is_transitive_float_tainted("use_metrics"));
        assert!(cap_map.is_transitive_float_tainted("use_reading"));
        assert!(type_contains_float(
            &Type::Custom("Result<String, List<Float>>".into()),
            &module,
            &mut HashSet::new()
        ));
    }

    #[test]
    fn test_record_invariant_float_and_calls_taint_function() {
        let module = Module {
            types: vec![
                crate::TypeDef::Record {
                    name: "FloatInv".into(),
                    fields: vec![crate::FieldDef {
                        name: "n".into(),
                        ty: Type::Int,
                    }],
                    invariants: vec![Expr::BinaryOp {
                        left: Box::new(Expr::Literal(Literal::Float(0.1))),
                        op: BinaryOperator::LessThan,
                        right: Box::new(Expr::Literal(Literal::Float(0.2))),
                    }],
                },
                crate::TypeDef::Record {
                    name: "GhostInv".into(),
                    fields: vec![crate::FieldDef {
                        name: "n".into(),
                        ty: Type::Int,
                    }],
                    invariants: vec![Expr::Call {
                        callee: Box::new(Expr::Ident("helper_float".into())),
                        args: vec![Expr::Ident("n".into())],
                    }],
                },
                crate::TypeDef::Record {
                    name: "ExtInv".into(),
                    fields: vec![crate::FieldDef {
                        name: "n".into(),
                        ty: Type::Int,
                    }],
                    invariants: vec![Expr::Call {
                        callee: Box::new(Expr::Ident("mystery_ext".into())),
                        args: vec![Expr::Ident("n".into())],
                    }],
                },
            ],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "helper_float".into(),
                    params: vec![crate::FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Bool,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::Literal(Literal::Float(0.1))),
                        op: BinaryOperator::GreaterThan,
                        right: Box::new(Expr::Literal(Literal::Float(0.0))),
                    },
                    is_ghost: true,
                },
                FunctionDecl {
                    name: "f_float_inv".into(),
                    params: vec![crate::FunctionParam {
                        name: "a".into(),
                        ty: Type::Custom("FloatInv".into()),
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Literal(Literal::Int(0)),
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "f_ret_ghost_inv".into(),
                    params: vec![],
                    return_type: Type::Custom("GhostInv".into()),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::RecordInit {
                        ty_name: Some("GhostInv".into()),
                        fields: vec![("n".into(), Expr::Literal(Literal::Int(1)))],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "f_ext_inv".into(),
                    params: vec![crate::FunctionParam {
                        name: "e".into(),
                        ty: Type::Custom("ExtInv".into()),
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Literal(Literal::Int(0)),
                    is_ghost: false,
                },
            ],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        assert!(cap_map.is_transitive_float_tainted("f_float_inv"));
        assert!(cap_map
            .get("f_ret_ghost_inv")
            .unwrap()
            .direct_callees
            .contains("helper_float"));
        assert!(cap_map.is_transitive_float_tainted("f_ret_ghost_inv"));
        assert!(cap_map.has_unknown_external_callees("f_ext_inv"));
    }

    #[test]
    fn test_decimal_contextual_literal_does_not_taint_but_bare_float_does() {
        let module = Module {
            types: vec![crate::TypeDef::Record {
                name: "Account".into(),
                fields: vec![crate::FieldDef {
                    name: "balance".into(),
                    ty: Type::Decimal,
                }],
                invariants: vec![Expr::BinaryOp {
                    left: Box::new(Expr::Ident("balance".into())),
                    op: BinaryOperator::GreaterThanOrEqual,
                    right: Box::new(Expr::Literal(Literal::Float(0.0))),
                }],
            }],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "valid_decimal".into(),
                    params: vec![crate::FunctionParam {
                        name: "acc".into(),
                        ty: Type::Custom("Account".into()),
                    }],
                    return_type: Type::Bool,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::BinaryOp {
                        left: Box::new(Expr::FieldAccess {
                            target: Box::new(Expr::Ident("acc".into())),
                            field: "balance".into(),
                        }),
                        op: BinaryOperator::GreaterThanOrEqual,
                        right: Box::new(Expr::Literal(Literal::Float(0.0))),
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "bare_float_let".into(),
                    params: vec![],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Block {
                        statements: vec![Expr::Let {
                            name: "x".into(),
                            value: Box::new(Expr::Literal(Literal::Float(0.1))),
                        }],
                        tail: Some(Box::new(Expr::Literal(Literal::Int(1)))),
                    },
                    is_ghost: false,
                },
            ],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        assert!(
            !cap_map.is_transitive_float_tainted("valid_decimal"),
            "Decimal >= 0.0 contextual literal must not falsely taint"
        );
        assert!(
            cap_map.is_transitive_float_tainted("bare_float_let"),
            "bare `let x = 0.1; 1` must taint"
        );
    }

    #[test]
    fn test_builtin_adt_constructors_are_pure_and_float_nested_generics_taint() {
        let module = Module {
            types: vec![crate::TypeDef::Record {
                name: "RecordWithFloat".into(),
                fields: vec![crate::FieldDef {
                    name: "ratio".into(),
                    ty: Type::Float,
                }],
                invariants: vec![],
            }],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "wrap_some".into(),
                    params: vec![crate::FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::make_option(Type::Int),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::Ident("Some".into())),
                        args: vec![Expr::Ident("x".into())],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "wrap_ok_err".into(),
                    params: vec![
                        crate::FunctionParam {
                            name: "flag".into(),
                            ty: Type::Bool,
                        },
                        crate::FunctionParam {
                            name: "x".into(),
                            ty: Type::Int,
                        },
                    ],
                    return_type: Type::make_result(Type::Int, Type::Bool),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Match {
                        target: Box::new(Expr::Ident("flag".into())),
                        arms: vec![
                            crate::MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(true)),
                                body: Expr::Call {
                                    callee: Box::new(Expr::Ident("Ok".into())),
                                    args: vec![Expr::Ident("x".into())],
                                },
                            },
                            crate::MatchArm {
                                pattern: Pattern::Literal(Literal::Bool(false)),
                                body: Expr::Call {
                                    callee: Box::new(Expr::Ident("Err".into())),
                                    args: vec![Expr::Literal(Literal::Bool(false))],
                                },
                            },
                        ],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "wrap_qualified".into(),
                    params: vec![crate::FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::make_result(Type::Int, Type::Int),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::FieldAccess {
                            target: Box::new(Expr::Ident("Result".into())),
                            field: "Ok".into(),
                        }),
                        args: vec![Expr::Ident("x".into())],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "shadowed_some".into(),
                    params: vec![crate::FunctionParam {
                        name: "Some".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::Ident("Some".into())),
                        args: vec![Expr::Literal(Literal::Int(1))],
                    },
                    is_ghost: false,
                },
            ],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        assert!(!cap_map.has_unknown_external_callees("wrap_some"));
        assert!(cap_map.is_pure("wrap_some"));
        assert!(!cap_map.has_unknown_external_callees("wrap_ok_err"));
        assert!(cap_map.is_pure("wrap_ok_err"));
        assert!(!cap_map.has_unknown_external_callees("wrap_qualified"));
        assert!(cap_map.is_pure("wrap_qualified"));
        assert!(cap_map.has_unknown_external_callees("shadowed_some"));

        assert!(type_contains_float(
            &Type::make_option(Type::Float),
            &module,
            &mut HashSet::new()
        ));
        assert!(type_contains_float(
            &Type::make_result(Type::Int, Type::Float),
            &module,
            &mut HashSet::new()
        ));
        assert!(type_contains_float(
            &Type::make_option(Type::Custom("RecordWithFloat".into())),
            &module,
            &mut HashSet::new()
        ));
    }

    #[test]
    fn test_list_float_taint_and_pure_list_ops() {
        let module = Module {
            types: vec![crate::TypeDef::Record {
                name: "RecordWithFloat".into(),
                fields: vec![crate::FieldDef {
                    name: "x".into(),
                    ty: Type::Float,
                }],
                invariants: vec![],
            }],
            effects: vec![],
            functions: vec![FunctionDecl {
                name: "list_ops".into(),
                params: vec![
                    crate::FunctionParam {
                        name: "xs".into(),
                        ty: Type::make_list(Type::Int),
                    },
                    crate::FunctionParam {
                        name: "ys".into(),
                        ty: Type::make_list(Type::Int),
                    },
                ],
                return_type: Type::Int,
                effects: vec![],
                requires: vec![Expr::Forall {
                    var: "i".into(),
                    start: Box::new(Expr::Literal(Literal::Int(0))),
                    end: Box::new(Expr::Call {
                        callee: Box::new(Expr::FieldAccess {
                            target: Box::new(Expr::Ident("xs".into())),
                            field: "len".into(),
                        }),
                        args: vec![],
                    }),
                    body: Box::new(Expr::BinaryOp {
                        left: Box::new(Expr::Index {
                            target: Box::new(Expr::Ident("xs".into())),
                            index: Box::new(Expr::Ident("i".into())),
                        }),
                        op: BinaryOperator::GreaterThanOrEqual,
                        right: Box::new(Expr::Literal(Literal::Int(0))),
                    }),
                }],
                ensures: vec![],
                body: Expr::Block {
                    statements: vec![
                        Expr::Let {
                            name: "zs".into(),
                            value: Box::new(Expr::Call {
                                callee: Box::new(Expr::Ident("push".into())),
                                args: vec![
                                    Expr::Ident("xs".into()),
                                    Expr::Literal(Literal::Int(1)),
                                ],
                            }),
                        },
                        Expr::Let {
                            name: "ws".into(),
                            value: Box::new(Expr::Call {
                                callee: Box::new(Expr::Ident("concat".into())),
                                args: vec![Expr::Ident("zs".into()), Expr::Ident("ys".into())],
                            }),
                        },
                    ],
                    tail: Some(Box::new(Expr::Call {
                        callee: Box::new(Expr::Ident("len".into())),
                        args: vec![Expr::Ident("ws".into())],
                    })),
                },
                is_ghost: false,
            }],
        };

        assert!(type_contains_float(
            &Type::make_list(Type::Float),
            &module,
            &mut HashSet::new()
        ));
        assert!(type_contains_float(
            &Type::make_list(Type::Custom("RecordWithFloat".into())),
            &module,
            &mut HashSet::new()
        ));

        let cap_map = ModuleCapabilityMap::from_module(&module);
        let summary = cap_map.get("list_ops").unwrap();
        assert!(!summary.has_unknown_external_callees);
        assert!(summary.is_pure);
    }

    #[test]
    fn mul_div_floor_is_pure_and_not_unknown_external() {
        let module = Module {
            types: vec![],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "fee".into(),
                    params: vec![crate::FunctionParam {
                        name: "a".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::Ident("mul_div_floor".into())),
                        args: vec![
                            Expr::Ident("a".into()),
                            Expr::Literal(Literal::Int(251)),
                            Expr::Literal(Literal::Int(10000)),
                        ],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "shadowed".into(),
                    params: vec![crate::FunctionParam {
                        name: "mul_div_floor".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::Ident("mul_div_floor".into())),
                        args: vec![
                            Expr::Literal(Literal::Int(1)),
                            Expr::Literal(Literal::Int(2)),
                            Expr::Literal(Literal::Int(3)),
                        ],
                    },
                    is_ghost: false,
                },
            ],
        };

        let cap_map = ModuleCapabilityMap::from_module(&module);
        let fee_summary = cap_map.get("fee").unwrap();
        assert!(!fee_summary.has_unknown_external_callees);
        assert!(fee_summary.is_pure);
        assert!(
            cap_map
                .get("shadowed")
                .unwrap()
                .has_unknown_external_callees
        );
    }
}
