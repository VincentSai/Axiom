//! Extraction of structured implementation tasks from Axiom holes.

use std::collections::{HashSet, VecDeque};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, TypeEnv,
    UnaryOperator, VariantDef,
};
use axiom_parser::{parse_module, ParseError};
use serde::{Deserialize, Serialize};

const HOLE_TASK_SCHEMA: &str = "https://axiom-lang.org/schemas/hole-task.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoleParameter {
    pub name: String,
    pub r#type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contracts {
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeInvariantContext {
    pub type_name: String,
    pub invariants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhostHelperContext {
    pub name: String,
    pub signature: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeDefinitionContext {
    pub name: String,
    pub kind: String,
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectSignatureContext {
    pub effect_name: String,
    pub operations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperFunctionContext {
    pub name: String,
    pub signature: String,
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoleTask {
    #[serde(rename = "$schema")]
    pub schema: String,
    pub hole_id: String,
    pub target_function: String,
    pub parameters: Vec<HoleParameter>,
    pub return_type: String,
    pub allowed_effects: Vec<String>,
    pub contracts: Contracts,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_invariants: Vec<TypeInvariantContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ghost_helpers: Vec<GhostHelperContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_definitions: Vec<TypeDefinitionContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_signatures: Vec<EffectSignatureContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_helpers: Vec<HelperFunctionContext>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_bindings: Vec<HoleParameter>,
}

impl HoleTask {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("HoleTask serialization cannot fail")
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("HoleTask serialization cannot fail")
    }
}

struct HoleOccurrence<'a> {
    hole_id: &'a str,
    local_bindings: Vec<HoleParameter>,
}

pub fn extract_holes(module: &Module) -> Vec<HoleTask> {
    module
        .functions
        .iter()
        .flat_map(|function| {
            let mut occurrences = Vec::new();
            let mut env = TypeEnv::new(module, Some(function));
            let mut scopes: Vec<Vec<HoleParameter>> = vec![Vec::new()];
            collect_hole_occurrences(
                module,
                &function.body,
                &mut env,
                &mut scopes,
                &mut occurrences,
            );
            occurrences
                .into_iter()
                .map(|occ| build_task(module, function, occ.hole_id, occ.local_bindings))
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn extract_holes_from_source(source: &str) -> Result<Vec<HoleTask>, ParseError> {
    parse_module(source).map(|module| extract_holes(&module))
}

fn build_task(
    module: &Module,
    function: &FunctionDecl,
    hole_id: &str,
    local_bindings: Vec<HoleParameter>,
) -> HoleTask {
    let (type_invariants, invariant_exprs) = collect_type_invariants(module, function);
    let ghost_helpers = collect_ghost_helpers(module, function, &invariant_exprs);
    let type_definitions =
        collect_type_definitions(module, function, &invariant_exprs, &local_bindings);
    let effect_signatures = collect_effect_signatures(module, function);
    let available_helpers = collect_available_helpers(module, function);
    HoleTask {
        schema: HOLE_TASK_SCHEMA.into(),
        hole_id: hole_id.into(),
        target_function: function.name.clone(),
        parameters: function
            .params
            .iter()
            .map(|parameter| HoleParameter {
                name: parameter.name.clone(),
                r#type: format_type(&parameter.ty),
            })
            .collect(),
        return_type: format_type(&function.return_type),
        allowed_effects: function.effects.clone(),
        contracts: Contracts {
            requires: function.requires.iter().map(format_expr).collect(),
            ensures: function.ensures.iter().map(format_expr).collect(),
        },
        type_invariants,
        ghost_helpers,
        type_definitions,
        effect_signatures,
        available_helpers,
        local_bindings,
    }
}

fn collect_type_names_from_raw(raw: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let mut chars = raw.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_ascii_alphanumeric() || next_ch == '_' {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let ident = &raw[start..end];
            if seen.insert(ident.to_string()) {
                out.push(ident.to_string());
            }
        }
    }
}

fn collect_referenced_type_names(ty: &Type, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let Type::Custom(raw) = ty else {
        return;
    };
    collect_type_names_from_raw(raw, seen, out);
}

fn collect_expr_type_candidates(expr: &Expr, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    axiom_ast::visit_expr(expr, &mut |e| match e {
        Expr::RecordInit {
            ty_name: Some(name),
            ..
        } => {
            if seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        Expr::Ident(name) => {
            if seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        Expr::FieldAccess { target, .. } => {
            if let Expr::Ident(name) = target.as_ref() {
                if seen.insert(name.clone()) {
                    out.push(name.clone());
                }
            }
        }
        _ => {}
    });
}

fn type_def_name(def: &TypeDef) -> &str {
    match def {
        TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name,
    }
}

fn format_type_def(def: &TypeDef) -> TypeDefinitionContext {
    match def {
        TypeDef::Record { name, fields, .. } => {
            let definition = if fields.is_empty() {
                format!("type {name} = {{}}")
            } else {
                let fields_str = fields
                    .iter()
                    .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("type {name} = {{ {fields_str} }}")
            };
            TypeDefinitionContext {
                name: name.clone(),
                kind: "record".into(),
                definition,
            }
        }
        TypeDef::Enum { name, variants } => {
            let variants_str = variants
                .iter()
                .map(|v| {
                    if v.fields.is_empty() {
                        v.name.clone()
                    } else {
                        let fields_str = v
                            .fields
                            .iter()
                            .map(|f| format!("{}: {}", f.name, format_type(&f.ty)))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("{}({fields_str})", v.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(" | ");
            let definition = if variants_str.is_empty() {
                format!("type {name} =")
            } else {
                format!("type {name} = | {variants_str}")
            };
            TypeDefinitionContext {
                name: name.clone(),
                kind: "enum".into(),
                definition,
            }
        }
    }
}

fn collect_type_definitions(
    module: &Module,
    function: &FunctionDecl,
    invariant_exprs: &[&Expr],
    local_bindings: &[HoleParameter],
) -> Vec<TypeDefinitionContext> {
    let mut seen_candidates = HashSet::new();
    let mut initial = Vec::new();

    for param in &function.params {
        collect_referenced_type_names(&param.ty, &mut seen_candidates, &mut initial);
    }
    collect_referenced_type_names(&function.return_type, &mut seen_candidates, &mut initial);
    for req in &function.requires {
        collect_expr_type_candidates(req, &mut seen_candidates, &mut initial);
    }
    for ens in &function.ensures {
        collect_expr_type_candidates(ens, &mut seen_candidates, &mut initial);
    }
    for inv in invariant_exprs {
        collect_expr_type_candidates(inv, &mut seen_candidates, &mut initial);
    }
    for binding in local_bindings {
        collect_type_names_from_raw(&binding.r#type, &mut seen_candidates, &mut initial);
    }

    let mut queue: VecDeque<String> = initial.into_iter().collect();
    let mut emitted = HashSet::new();
    let mut defs = Vec::new();

    while let Some(type_name) = queue.pop_front() {
        if let Some(def) = module.types.iter().find(|d| type_def_name(d) == type_name) {
            if !emitted.insert(type_name) {
                continue;
            }
            defs.push(format_type_def(def));

            let mut nested = Vec::new();
            match def {
                TypeDef::Record {
                    fields, invariants, ..
                } => {
                    for field in fields {
                        collect_referenced_type_names(&field.ty, &mut seen_candidates, &mut nested);
                    }
                    for inv in invariants {
                        collect_expr_type_candidates(inv, &mut seen_candidates, &mut nested);
                    }
                }
                TypeDef::Enum { variants, .. } => {
                    for variant in variants {
                        for field in &variant.fields {
                            collect_referenced_type_names(
                                &field.ty,
                                &mut seen_candidates,
                                &mut nested,
                            );
                        }
                    }
                }
            }
            for name in nested {
                queue.push_back(name);
            }
        }
    }

    defs
}

fn collect_effect_signatures(
    module: &Module,
    function: &FunctionDecl,
) -> Vec<EffectSignatureContext> {
    let mut seen = HashSet::new();
    let mut contexts = Vec::new();
    for effect_name in &function.effects {
        if !seen.insert(effect_name.clone()) {
            continue;
        }
        if let Some(effect) = module.effects.iter().find(|e| &e.name == effect_name) {
            let operations = effect
                .operations
                .iter()
                .map(|op| {
                    let params = op
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, format_type(&p.ty)))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!(
                        "fn {}({}): {}",
                        op.name,
                        params,
                        format_type(&op.return_type)
                    )
                })
                .collect();
            contexts.push(EffectSignatureContext {
                effect_name: effect.name.clone(),
                operations,
            });
        }
    }
    contexts
}

fn format_function_signature(function: &FunctionDecl) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, format_type(&parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let prefix = if function.is_ghost { "ghost fn" } else { "fn" };
    format!(
        "{prefix} {}({}) -> {}",
        function.name,
        params,
        format_type(&function.return_type)
    )
}

fn collect_available_helpers(
    module: &Module,
    function: &FunctionDecl,
) -> Vec<HelperFunctionContext> {
    module
        .functions
        .iter()
        .filter(|f| !f.is_ghost && f.effects.is_empty() && f.name != function.name)
        .map(|f| HelperFunctionContext {
            name: f.name.clone(),
            signature: format_function_signature(f),
            requires: f.requires.iter().map(format_expr).collect(),
            ensures: f.ensures.iter().map(format_expr).collect(),
        })
        .collect()
}

fn collect_type_invariants<'a>(
    module: &'a Module,
    function: &FunctionDecl,
) -> (Vec<TypeInvariantContext>, Vec<&'a Expr>) {
    let mut seen = HashSet::new();
    let mut referenced_names = Vec::new();
    for param in &function.params {
        collect_referenced_type_names(&param.ty, &mut seen, &mut referenced_names);
    }
    collect_referenced_type_names(&function.return_type, &mut seen, &mut referenced_names);

    let mut contexts = Vec::new();
    let mut invariant_exprs = Vec::new();
    for type_name in referenced_names {
        if let Some((name, invariants)) = module.types.iter().find_map(|def| match def {
            TypeDef::Record {
                name, invariants, ..
            } if name == &type_name && !invariants.is_empty() => Some((name, invariants)),
            _ => None,
        }) {
            contexts.push(TypeInvariantContext {
                type_name: name.clone(),
                invariants: invariants.iter().map(format_expr).collect(),
            });
            invariant_exprs.extend(invariants.iter());
        }
    }
    (contexts, invariant_exprs)
}

fn collect_called_ident_names(expr: &Expr, out: &mut Vec<String>) {
    axiom_ast::visit_expr(expr, &mut |e| {
        if let Expr::Call { callee, .. } = e {
            if let Expr::Ident(name) = callee.as_ref() {
                out.push(name.clone());
            }
        }
    });
}

fn format_ghost_signature(function: &FunctionDecl) -> String {
    let params = function
        .params
        .iter()
        .map(|parameter| format!("{}: {}", parameter.name, format_type(&parameter.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "ghost fn {}({}) -> {}",
        function.name,
        params,
        format_type(&function.return_type)
    )
}

fn enqueue_ghost_helpers<'a>(
    module: &'a Module,
    expr: &Expr,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<&'a FunctionDecl>,
    helpers: &mut Vec<GhostHelperContext>,
) {
    let mut called_names = Vec::new();
    collect_called_ident_names(expr, &mut called_names);
    for callee_name in called_names {
        if let Some(ghost_fn) = module
            .functions
            .iter()
            .find(|f| f.is_ghost && f.name == callee_name)
        {
            if visited.insert(ghost_fn.name.clone()) {
                helpers.push(GhostHelperContext {
                    name: ghost_fn.name.clone(),
                    signature: format_ghost_signature(ghost_fn),
                    body: format_expr(&ghost_fn.body),
                });
                queue.push_back(ghost_fn);
            }
        }
    }
}

fn collect_ghost_helpers(
    module: &Module,
    function: &FunctionDecl,
    invariant_exprs: &[&Expr],
) -> Vec<GhostHelperContext> {
    let mut visited = HashSet::new();
    let mut queue: VecDeque<&FunctionDecl> = VecDeque::new();
    let mut helpers = Vec::new();

    for req in &function.requires {
        enqueue_ghost_helpers(module, req, &mut visited, &mut queue, &mut helpers);
    }
    for ens in &function.ensures {
        enqueue_ghost_helpers(module, ens, &mut visited, &mut queue, &mut helpers);
    }
    for inv in invariant_exprs {
        enqueue_ghost_helpers(module, inv, &mut visited, &mut queue, &mut helpers);
    }

    while let Some(ghost_fn) = queue.pop_front() {
        for req in &ghost_fn.requires {
            enqueue_ghost_helpers(module, req, &mut visited, &mut queue, &mut helpers);
        }
        for ens in &ghost_fn.ensures {
            enqueue_ghost_helpers(module, ens, &mut visited, &mut queue, &mut helpers);
        }
        enqueue_ghost_helpers(
            module,
            &ghost_fn.body,
            &mut visited,
            &mut queue,
            &mut helpers,
        );
    }

    helpers
}

fn flatten_local_bindings(scopes: &[Vec<HoleParameter>]) -> Vec<HoleParameter> {
    let mut out: Vec<HoleParameter> = Vec::new();
    for scope in scopes {
        for binding in scope {
            if let Some(existing) = out.iter_mut().find(|b| b.name == binding.name) {
                existing.r#type = binding.r#type.clone();
            } else {
                out.push(binding.clone());
            }
        }
    }
    out
}

fn resolve_variant_def<'a>(
    module: &'a Module,
    enum_name: Option<&str>,
    expected_ty: Option<&Type>,
    variant_name: &str,
) -> Option<&'a VariantDef> {
    let target_enum = enum_name.or(match expected_ty {
        Some(Type::Custom(name)) => Some(name.as_str()),
        _ => None,
    });

    if let Some(ename) = target_enum {
        for ty_def in &module.types {
            if let TypeDef::Enum { name, variants } = ty_def {
                if name == ename {
                    return variants.iter().find(|v| v.name == variant_name);
                }
            }
        }
        return None;
    }

    let mut matches = Vec::new();
    for ty_def in &module.types {
        if let TypeDef::Enum { variants, .. } = ty_def {
            for v in variants {
                if v.name == variant_name {
                    matches.push(v);
                }
            }
        }
    }
    if matches.len() == 1 {
        matches.pop()
    } else {
        None
    }
}

fn bind_pattern_with_tracking(
    module: &Module,
    pattern: &Pattern,
    expected_ty: Option<&Type>,
    env: &mut TypeEnv<'_>,
    scope: &mut Vec<HoleParameter>,
) {
    match pattern {
        Pattern::Ident(id) => {
            let ty_str = expected_ty
                .map(format_type)
                .unwrap_or_else(|| "Unknown".into());
            if let Some(ty) = expected_ty {
                env.insert(id.clone(), ty.clone());
            }
            scope.push(HoleParameter {
                name: id.clone(),
                r#type: ty_str,
            });
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            if let Some(variant) =
                resolve_variant_def(module, enum_name.as_deref(), expected_ty, variant_name)
            {
                for (pat, field_def) in fields.iter().zip(variant.fields.iter()) {
                    bind_pattern_with_tracking(module, pat, Some(&field_def.ty), env, scope);
                }
            } else {
                for pat in fields {
                    bind_pattern_with_tracking(module, pat, None, env, scope);
                }
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn collect_hole_occurrences<'a>(
    module: &Module,
    expression: &'a Expr,
    env: &mut TypeEnv<'_>,
    scopes: &mut Vec<Vec<HoleParameter>>,
    out: &mut Vec<HoleOccurrence<'a>>,
) {
    match expression {
        Expr::Hole(hole_id) => out.push(HoleOccurrence {
            hole_id,
            local_bindings: flatten_local_bindings(scopes),
        }),
        Expr::BinaryOp { left, right, .. } => {
            collect_hole_occurrences(module, left, env, scopes, out);
            collect_hole_occurrences(module, right, env, scopes, out);
        }
        Expr::UnaryOp { operand, .. } | Expr::Let { value: operand, .. } => {
            collect_hole_occurrences(module, operand, env, scopes, out);
        }
        Expr::Block { statements, tail } => {
            env.push_scope();
            scopes.push(Vec::new());
            for statement in statements {
                collect_hole_occurrences(module, statement, env, scopes, out);
                if let Expr::Let { name, value } = statement {
                    let ty_opt = env.infer_type(value);
                    let ty_str = ty_opt
                        .as_ref()
                        .map(format_type)
                        .unwrap_or_else(|| "Unknown".into());
                    if let Some(ty) = ty_opt {
                        env.insert(name.clone(), ty);
                    }
                    if let Some(scope) = scopes.last_mut() {
                        scope.push(HoleParameter {
                            name: name.clone(),
                            r#type: ty_str,
                        });
                    }
                }
            }
            if let Some(tail) = tail {
                collect_hole_occurrences(module, tail, env, scopes, out);
            }
            scopes.pop();
            env.pop_scope();
        }
        Expr::Call { callee, args } => {
            collect_hole_occurrences(module, callee, env, scopes, out);
            for argument in args {
                collect_hole_occurrences(module, argument, env, scopes, out);
            }
        }
        Expr::FieldAccess { target, .. } => {
            collect_hole_occurrences(module, target, env, scopes, out);
        }
        Expr::RecordInit { fields, .. } => {
            for (_, value) in fields {
                collect_hole_occurrences(module, value, env, scopes, out);
            }
        }
        Expr::RecordUpdate { base, updates, .. } => {
            collect_hole_occurrences(module, base, env, scopes, out);
            for (_, value) in updates {
                collect_hole_occurrences(module, value, env, scopes, out);
            }
        }
        Expr::Match { target, arms } => {
            collect_hole_occurrences(module, target, env, scopes, out);
            let target_ty = env.infer_type(target);
            for arm in arms {
                env.push_scope();
                let mut arm_scope = Vec::new();
                bind_pattern_with_tracking(
                    module,
                    &arm.pattern,
                    target_ty.as_ref(),
                    env,
                    &mut arm_scope,
                );
                scopes.push(arm_scope);
                collect_hole_occurrences(module, &arm.body, env, scopes, out);
                scopes.pop();
                env.pop_scope();
            }
        }
        Expr::ListLit(elems) => {
            for elem in elems {
                collect_hole_occurrences(module, elem, env, scopes, out);
            }
        }
        Expr::Index { target, index } => {
            collect_hole_occurrences(module, target, env, scopes, out);
            collect_hole_occurrences(module, index, env, scopes, out);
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
            collect_hole_occurrences(module, start, env, scopes, out);
            collect_hole_occurrences(module, end, env, scopes, out);
            env.push_scope();
            env.insert(var.clone(), Type::Int);
            scopes.push(vec![HoleParameter {
                name: var.clone(),
                r#type: "Int".into(),
            }]);
            collect_hole_occurrences(module, body, env, scopes, out);
            scopes.pop();
            env.pop_scope();
        }
        Expr::Literal(_) | Expr::Ident(_) | Expr::Raw(_) => {}
    }
}

fn format_type(ty: &Type) -> String {
    match ty {
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "Bool".into(),
        Type::String => "String".into(),
        Type::Unit => "()".into(),
        Type::Custom(name) => name.clone(),
    }
}

fn format_expr(expression: &Expr) -> String {
    format_expr_at_precedence(expression, 0)
}

fn format_expr_at_precedence(expression: &Expr, parent_precedence: u8) -> String {
    let (text, precedence) = match expression {
        Expr::Literal(literal) => (format_literal(literal), 8),
        Expr::Ident(name) => (name.clone(), 8),
        Expr::Hole(hole_id) => (format!("?{hole_id}"), 8),
        Expr::BinaryOp { left, op, right } => {
            let (operator, precedence, right_precedence) = match op {
                BinaryOperator::Implies => ("=>", 1, 1),
                BinaryOperator::Or => ("||", 1, 2),
                BinaryOperator::And => ("&&", 2, 3),
                BinaryOperator::GreaterThan => (">", 3, 4),
                BinaryOperator::GreaterThanOrEqual => (">=", 3, 4),
                BinaryOperator::LessThan => ("<", 3, 4),
                BinaryOperator::LessThanOrEqual => ("<=", 3, 4),
                BinaryOperator::Equal => ("==", 3, 4),
                BinaryOperator::NotEqual => ("!=", 3, 4),
                BinaryOperator::Is => ("is", 3, 4),
                BinaryOperator::Add => ("+", 4, 5),
                BinaryOperator::Subtract => ("-", 4, 5),
                BinaryOperator::Multiply => ("*", 5, 6),
                BinaryOperator::Divide => ("/", 5, 6),
                BinaryOperator::Modulo => ("%", 5, 6),
            };
            (
                format!(
                    "{} {operator} {}",
                    format_expr_at_precedence(left, precedence),
                    format_expr_at_precedence(right, right_precedence)
                ),
                precedence,
            )
        }
        Expr::UnaryOp { op, operand } => {
            let operator = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            (
                format!("{operator}{}", format_expr_at_precedence(operand, 6)),
                6,
            )
        }
        Expr::Let { name, value } => (format!("let {name} = {}", format_expr(value)), 0),
        Expr::Block { statements, tail } => {
            let mut parts = statements.iter().map(format_expr).collect::<Vec<_>>();
            if let Some(tail) = tail {
                parts.push(format_expr(tail));
            }
            (format!("{{ {} }}", parts.join("; ")), 8)
        }
        Expr::Call { callee, args } => (
            format!(
                "{}({})",
                format_expr_at_precedence(callee, 7),
                args.iter().map(format_expr).collect::<Vec<_>>().join(", ")
            ),
            7,
        ),
        Expr::FieldAccess { target, field } => (
            format!("{}.{field}", format_expr_at_precedence(target, 7)),
            7,
        ),
        Expr::RecordInit { ty_name, fields } => {
            let name = ty_name.as_deref().unwrap_or("");
            let fields = fields
                .iter()
                .map(|(field, value)| format!("{field}: {}", format_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            (format!("{name} {{ {fields} }}"), 8)
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let prefix = ty_name
                .as_deref()
                .map(|n| format!("{n} "))
                .unwrap_or_default();
            let updates = updates
                .iter()
                .map(|(field, value)| format!("{field}: {}", format_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            let separator = if updates.is_empty() { "" } else { ", " };
            (
                format!("{prefix}{{ ...{}{separator}{updates} }}", format_expr(base)),
                8,
            )
        }
        Expr::Match { target, arms } => {
            let arms = arms
                .iter()
                .map(|arm| {
                    format!(
                        "{} => {}",
                        format_pattern(&arm.pattern),
                        format_expr(&arm.body)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            (format!("match {} {{ {arms} }}", format_expr(target)), 8)
        }
        Expr::ListLit(elems) => (
            format!(
                "[{}]",
                elems.iter().map(format_expr).collect::<Vec<_>>().join(", ")
            ),
            8,
        ),
        Expr::Index { target, index } => (
            format!(
                "{}[{}]",
                format_expr_at_precedence(target, 7),
                format_expr(index)
            ),
            7,
        ),
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => (
            format!(
                "forall {var} in {}..{} {{ {} }}",
                format_expr(start),
                format_expr(end),
                format_expr(body)
            ),
            8,
        ),
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => (
            format!(
                "exists {var} in {}..{} {{ {} }}",
                format_expr(start),
                format_expr(end),
                format_expr(body)
            ),
            8,
        ),
        Expr::Raw(source) => (source.clone(), 8),
    };

    if precedence < parent_precedence {
        format!("({text})")
    } else {
        text
    }
}

fn format_literal(literal: &Literal) -> String {
    match literal {
        Literal::Int(value) => value.to_string(),
        Literal::Float(value) if value.fract() == 0.0 => format!("{value:.1}"),
        Literal::Float(value) => value.to_string(),
        Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
        Literal::Bool(value) => value.to_string(),
        Literal::String(value) => {
            serde_json::to_string(value).expect("string literal serialization cannot fail")
        }
        Literal::Unit => "()".into(),
    }
}

fn format_pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Wildcard => "_".into(),
        Pattern::Literal(literal) => format_literal(literal),
        Pattern::Ident(name) => name.clone(),
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let prefix = enum_name
                .as_ref()
                .map(|name| format!("{name}."))
                .unwrap_or_default();
            if fields.is_empty() {
                format!("{prefix}{variant_name}")
            } else {
                format!(
                    "{prefix}{variant_name}({})",
                    fields
                        .iter()
                        .map(format_pattern)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    }
}
