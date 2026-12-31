//! Transpilation from the Axiom AST to standalone Rust source.

use std::collections::{HashMap, HashSet};
use std::fmt;

use axiom_ast::capability::ModuleCapabilityMap;
use axiom_ast::{
    BinaryOperator, EffectDecl, Expr, FunctionDecl, Literal, MatchArm, Module, Pattern, Type,
    TypeDef, UnaryOperator,
};
use axiom_parser::{parse_module, ParseError};

#[derive(Debug, Clone, PartialEq)]
pub enum TranspileError {
    Parse(ParseError),
    ContainsHole(String),
    UnsupportedExpression(String),
}

impl fmt::Display for TranspileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(error) => write!(formatter, "failed to parse Axiom source: {error}"),
            Self::ContainsHole(name) => {
                write!(formatter, "module contains unresolved hole `?{name}`")
            }
            Self::UnsupportedExpression(kind) => {
                write!(formatter, "cannot transpile unsupported expression: {kind}")
            }
        }
    }
}

impl std::error::Error for TranspileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ParseError> for TranspileError {
    fn from(error: ParseError) -> Self {
        Self::Parse(error)
    }
}

pub fn transpile_to_rust(module: &Module) -> Result<String, TranspileError> {
    transpile_typed(&axiom_ast::TypedModule::resolve(module))
}

pub fn transpile_typed(typed: &axiom_ast::TypedModule) -> Result<String, TranspileError> {
    let module = typed.module();
    let mut output = String::new();
    let capabilities = ModuleCapabilityMap::from_module(module);

    if module_has_decimal(module) || capabilities.has_any_decimal() {
        output.push_str("pub type Decimal = i64;\n\n");
    }

    for definition in &module.types {
        output.push_str(&transpile_type_definition(definition, module));
        output.push('\n');
    }
    for effect in &module.effects {
        output.push_str(&transpile_effect_definition(effect));
        output.push('\n');
    }

    let mut func_effects = HashMap::new();
    for f in module.functions.iter().filter(|f| !f.is_ghost) {
        func_effects.insert(f.name.as_str(), f.effects.as_slice());
    }

    let enum_names: Vec<&str> = module
        .types
        .iter()
        .filter_map(|t| match t {
            TypeDef::Enum { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();

    for function in module.functions.iter().filter(|f| !f.is_ghost) {
        output.push_str(&transpile_function(
            function,
            typed,
            &func_effects,
            &enum_names,
            &capabilities,
        )?);
        output.push('\n');
    }
    Ok(output)
}

fn is_copy_type(ty: &Type, module: &Module, visiting: &mut HashSet<String>) -> bool {
    match ty {
        Type::Int | Type::Float | Type::Decimal | Type::Bool | Type::Unit => true,
        Type::String => false,
        Type::Custom(name) => is_copy_type_str(name, module, visiting),
    }
}

fn is_copy_type_str(s: &str, module: &Module, visiting: &mut HashSet<String>) -> bool {
    let s = s.trim();
    match s {
        "Int" | "Float" | "Decimal" | "Bool" | "()" | "Unit" => true,
        "String" => false,
        _ if s.starts_with("List<") && s.ends_with('>') => false,
        _ if s.starts_with("Option<") && s.ends_with('>') => {
            let inner = &s[7..s.len() - 1];
            is_copy_type_str(inner, module, visiting)
        }
        _ if s.starts_with("Result<") && s.ends_with('>') => {
            let inner = &s[7..s.len() - 1];
            if let Some(idx) = find_top_level_comma(inner) {
                let left = &inner[..idx];
                let right = &inner[idx + 1..];
                is_copy_type_str(left, module, visiting)
                    && is_copy_type_str(right, module, visiting)
            } else {
                false
            }
        }
        _ => {
            if !visiting.insert(s.to_string()) {
                return false;
            }
            let is_copy = match module.types.iter().find(|t| match t {
                TypeDef::Record { name, .. } | TypeDef::Enum { name, .. } => name == s,
            }) {
                Some(TypeDef::Record { fields, .. }) => {
                    fields.iter().all(|f| is_copy_type(&f.ty, module, visiting))
                }
                Some(TypeDef::Enum { variants, .. }) => variants.iter().all(|v| {
                    v.fields
                        .iter()
                        .all(|f| is_copy_type(&f.ty, module, visiting))
                }),
                None => false,
            };
            visiting.remove(s);
            is_copy
        }
    }
}

fn transpile_type_definition(definition: &TypeDef, module: &Module) -> String {
    match definition {
        TypeDef::Record { name, fields, .. } => {
            let mut visiting = HashSet::from([name.clone()]);
            let all_copy = fields
                .iter()
                .all(|f| is_copy_type(&f.ty, module, &mut visiting));
            let derives = if all_copy {
                "#[derive(Debug, Clone, Copy, PartialEq)]"
            } else {
                "#[derive(Debug, Clone, PartialEq)]"
            };
            let allow_attr = if name.contains("__") {
                "#[allow(non_camel_case_types)]\n"
            } else {
                ""
            };
            let fields = fields
                .iter()
                .map(|field| format!("    pub {}: {},", field.name, rust_type(&field.ty)))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{derives}\n{allow_attr}pub struct {name} {{\n{fields}\n}}\n")
        }
        TypeDef::Enum { name, variants } => {
            let mut visiting = HashSet::from([name.clone()]);
            let all_copy = variants.iter().all(|v| {
                v.fields
                    .iter()
                    .all(|f| is_copy_type(&f.ty, module, &mut visiting))
            });
            let derives = if all_copy {
                "#[derive(Debug, Clone, Copy, PartialEq)]"
            } else {
                "#[derive(Debug, Clone, PartialEq)]"
            };
            let allow_attr = if name.contains("__") {
                "#[allow(non_camel_case_types)]\n"
            } else {
                ""
            };
            let variants = variants
                .iter()
                .map(|variant| {
                    if variant.fields.is_empty() {
                        format!("    {},", variant.name)
                    } else {
                        let fields = variant
                            .fields
                            .iter()
                            .map(|field| rust_type(&field.ty))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!("    {}({fields}),", variant.name)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("{derives}\n{allow_attr}pub enum {name} {{\n{variants}\n}}\n")
        }
    }
}

pub fn transpile_source_to_rust(source: &str) -> Result<String, TranspileError> {
    transpile_to_rust(&parse_module(source)?)
}

fn transpile_effect_definition(effect: &EffectDecl) -> String {
    let mut ops = Vec::new();
    for op in &effect.operations {
        let mut params = vec!["&mut self".to_string()];
        for p in &op.params {
            params.push(format!("{}: {}", p.name, rust_type(&p.ty)));
        }
        let ret_str = if op.return_type == Type::Unit {
            String::new()
        } else {
            format!(" -> {}", rust_type(&op.return_type))
        };
        ops.push(format!(
            "    fn {}({}){};",
            op.name,
            params.join(", "),
            ret_str
        ));
    }
    let allow_attr = if effect.name.contains("__") {
        "#[allow(non_camel_case_types)]\n"
    } else {
        ""
    };
    format!(
        "{allow_attr}pub trait {} {{\n{}\n}}\n",
        effect.name,
        ops.join("\n")
    )
}

fn camel_to_snake(s: &str) -> String {
    let mut result = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                result.push('_');
            }
            result.push(c.to_ascii_lowercase());
        } else {
            result.push(c);
        }
    }
    result
}

/// Returns `true` if `root` (or any transitively called module function) invokes a callee that
/// is neither a module function, enum/builtin constructor, list builtin, nor a declared operation
/// of an effect listed in the calling function's `with [...]` clause.
fn function_has_non_effect_unknown_callees(root: &FunctionDecl, module: &Module) -> bool {
    let mut visited = HashSet::new();
    let mut stack = vec![root];
    visited.insert(root.name.as_str());

    while let Some(cur) = stack.pop() {
        let mut unknown = false;
        let mut check_expr = |expr: &Expr| {
            axiom_ast::visit_expr(expr, &mut |e| {
                let Expr::Call { callee, args } = e else {
                    return;
                };
                match callee.as_ref() {
                    Expr::Ident(name) => {
                        if let Some(target_fn) = module.functions.iter().find(|f| &f.name == name) {
                            if visited.insert(target_fn.name.as_str()) {
                                stack.push(target_fn);
                            }
                            return;
                        }
                        let shadowed = cur.params.iter().any(|p| p.name == *name);
                        let is_builtin_ctor = !shadowed
                            && matches!(name.as_str(), "Some" | "Ok" | "Err")
                            && args.len() == 1;
                        let is_builtin_list = !shadowed
                            && ((name == "len" && args.len() == 1)
                                || (matches!(name.as_str(), "push" | "concat") && args.len() == 2));
                        let is_builtin_arith =
                            !shadowed && name == "mul_div_floor" && args.len() == 3;
                        if !is_builtin_ctor && !is_builtin_list && !is_builtin_arith {
                            unknown = true;
                        }
                    }
                    Expr::FieldAccess { target, field } => {
                        let Expr::Ident(target_name) = target.as_ref() else {
                            if !(field == "len" && args.is_empty()) {
                                unknown = true;
                            }
                            return;
                        };
                        let shadowed = cur.params.iter().any(|p| p.name == *target_name);
                        let is_declared_effect_op = !shadowed
                            && cur.effects.iter().any(|e| e == target_name)
                            && module.effects.iter().any(|eff| {
                                &eff.name == target_name
                                    && eff.operations.iter().any(|op| {
                                        &op.name == field && op.params.len() == args.len()
                                    })
                            });
                        let is_user_enum_ctor = !shadowed
                            && module.types.iter().any(|td| match td {
                                TypeDef::Enum { name, variants } if name == target_name => variants
                                    .iter()
                                    .any(|v| &v.name == field && v.fields.len() == args.len()),
                                _ => false,
                            });
                        let is_builtin_qualified = !shadowed
                            && !module
                                .types
                                .iter()
                                .any(|td| matches!(td, TypeDef::Enum { name, .. } if name == target_name))
                            && ((target_name == "Option" && field == "Some" && args.len() == 1)
                                || (target_name == "Result"
                                    && matches!(field.as_str(), "Ok" | "Err")
                                    && args.len() == 1));
                        let target_is_effect_or_enum = !shadowed
                            && (module.effects.iter().any(|eff| &eff.name == target_name)
                                || module.types.iter().any(
                                    |td| matches!(td, TypeDef::Enum { name, .. } if name == target_name),
                                ));
                        let is_list_len =
                            field == "len" && args.is_empty() && !target_is_effect_or_enum;
                        if !is_declared_effect_op
                            && !is_user_enum_ctor
                            && !is_builtin_qualified
                            && !is_list_len
                        {
                            unknown = true;
                        }
                    }
                    _ => unknown = true,
                }
            });
        };

        check_expr(&cur.body);
        for req in &cur.requires {
            check_expr(req);
        }
        for ens in &cur.ensures {
            check_expr(ens);
        }
        for param in &cur.params {
            for (_, inv) in module
                .expand_record_invariants_for_expr(&Expr::Ident(param.name.clone()), &param.ty)
            {
                check_expr(&inv);
            }
        }
        for (_, inv) in module
            .expand_record_invariants_for_expr(&Expr::Ident("result".into()), &cur.return_type)
        {
            check_expr(&inv);
        }
        if unknown {
            return true;
        }
    }
    false
}

#[derive(Clone)]
struct TranspileContext<'a> {
    module: &'a Module,
    current_effects: &'a [String],
    func_effects: &'a HashMap<&'a str, &'a [String]>,
    enum_names: &'a [&'a str],
    type_env: axiom_ast::TypeEnv<'a>,
    capabilities: &'a ModuleCapabilityMap,
}

fn transpile_function(
    function: &FunctionDecl,
    typed: &axiom_ast::TypedModule,
    func_effects: &HashMap<&str, &[String]>,
    enum_names: &[&str],
    capabilities: &ModuleCapabilityMap,
) -> Result<String, TranspileError> {
    let module = typed.module();
    let mut params_vec: Vec<String> = function
        .params
        .iter()
        .map(|param| format!("{}: {}", param.name, rust_type(&param.ty)))
        .collect();

    for eff in &function.effects {
        let handler_name = camel_to_snake(eff);
        params_vec.push(format!("{handler_name}: &mut impl {eff}"));
    }

    let params = params_vec.join(", ");

    let type_env = axiom_ast::TypeEnv::new(module, Some(function)).with_types(Some(typed));
    let ctx = TranspileContext {
        module,
        current_effects: &function.effects,
        func_effects,
        enum_names,
        type_env,
        capabilities,
    };

    let mut all_return_invariants = Vec::new();
    collect_runtime_type_invariants(
        module,
        &Expr::Ident("result".into()),
        &function.return_type,
        &mut HashSet::new(),
        0,
        &mut all_return_invariants,
    );
    let has_return_invariants = !all_return_invariants.is_empty();
    let enforces_contracts = function.has_contracts() || has_return_invariants;

    if enforces_contracts && function.contains_raw() {
        return Err(TranspileError::UnsupportedExpression(format!(
            "Expr::Raw is forbidden in contracted function `{}` to guarantee formal verification soundness",
            function.name
        )));
    }

    if let Some(summary) = ctx.capabilities.get(&function.name) {
        if enforces_contracts && summary.transitive_has_unknown_external_callees {
            let only_declared_effects = (!summary.declared_effects.is_empty()
                || !summary.transitive_effects.is_empty())
                && !function_has_non_effect_unknown_callees(function, module);
            if !only_declared_effects {
                return Err(TranspileError::UnsupportedExpression(format!(
                    "Contracted function `{}` transitively invokes unknown external callees, which violates formal verification safety boundaries",
                    function.name
                )));
            }
        }
    }

    if let Err(err) = function.check_return_type_soundness(module) {
        return Err(TranspileError::UnsupportedExpression(format!(
            "Function `{}` violates return type soundness: {err}",
            function.name
        )));
    }

    let mut body_code = String::new();

    let non_copy_params: Vec<&str> = function
        .params
        .iter()
        .filter(|p| !is_copy_type(&p.ty, module, &mut HashSet::new()))
        .map(|p| p.name.as_str())
        .collect();

    // 1. Generate parameter record type invariants and requires preconditions
    //    (erase clauses that reference ghost functions)
    let mut has_entry_checks = false;
    for param in &function.params {
        let mut param_invs = Vec::new();
        collect_runtime_type_invariants(
            module,
            &Expr::Ident(param.name.clone()),
            &param.ty,
            &mut HashSet::new(),
            0,
            &mut param_invs,
        );
        for (rec_name, inv) in param_invs
            .into_iter()
            .filter(|(_, inv)| !expr_calls_ghost(inv, module))
        {
            let inv_str = transpile_expr(&inv, &ctx)?;
            let msg = format_assert_message(&format!(
                "type invariant failed for `{rec_name}` on parameter `{}`: {inv_str}",
                param.name
            ));
            let bindings: Vec<String> = non_copy_params
                .iter()
                .filter(|p_name| expr_mentions_ident(&inv, p_name))
                .map(|p_name| format!("let {p_name} = {p_name}.clone();"))
                .collect();
            body_code.push_str(&format_debug_assert(&inv_str, &msg, &bindings, false));
            has_entry_checks = true;
        }
    }

    let runtime_requires: Vec<&Expr> = function
        .requires
        .iter()
        .filter(|req| !expr_calls_ghost(req, module))
        .collect();
    for req in &runtime_requires {
        let req_str = transpile_expr(req, &ctx)?;
        let msg = format_assert_message(&format!("requires clause failed: {req_str}"));
        let bindings: Vec<String> = non_copy_params
            .iter()
            .filter(|p_name| expr_mentions_ident(req, p_name))
            .map(|p_name| format!("let {p_name} = {p_name}.clone();"))
            .collect();
        body_code.push_str(&format_debug_assert(&req_str, &msg, &bindings, false));
        has_entry_checks = true;
    }

    // 2. Generate function body, postconditions & return type record invariants
    //    (erase clauses that reference ghost functions)
    let runtime_ensures: Vec<&Expr> = function
        .ensures
        .iter()
        .filter(|ens| !expr_calls_ghost(ens, module))
        .collect();
    let runtime_return_invariants: Vec<(String, Expr)> = all_return_invariants
        .into_iter()
        .filter(|(_, inv)| !expr_calls_ghost(inv, module))
        .collect();

    // Snapshot non-Copy parameters referenced by postconditions/return invariants before body runs.
    let pre_snapshot_params: Vec<&str> = non_copy_params
        .iter()
        .copied()
        .filter(|p_name| {
            *p_name != "result"
                && (runtime_ensures
                    .iter()
                    .any(|ens| expr_mentions_ident(ens, p_name))
                    || runtime_return_invariants
                        .iter()
                        .any(|(_, inv)| expr_mentions_ident(inv, p_name)))
        })
        .collect();
    for p_name in &pre_snapshot_params {
        body_code.push_str(&format!(
            "    #[cfg(debug_assertions)]\n    let __axiom_pre_{p_name} = {p_name}.clone();\n"
        ));
    }

    let return_is_non_copy = !is_copy_type(&function.return_type, module, &mut HashSet::new());

    let body_expr = transpile_expr(&function.body, &ctx)?;
    if runtime_ensures.is_empty() && runtime_return_invariants.is_empty() {
        if !has_entry_checks {
            body_code.push_str(&format!("    {body_expr}\n"));
        } else {
            body_code.push_str(&format!(
                "    let result = {{\n        {body_expr}\n    }};\n    result\n"
            ));
        }
    } else {
        // An Err-only (or None-only) body leaves the success payload ambiguous
        // when runtime invariant checks access its fields before the return.
        let annotation = if function.return_type.as_result_parts().is_some()
            || function.return_type.as_option_inner().is_some()
        {
            format!(": {}", rust_type(&function.return_type))
        } else {
            String::new()
        };
        body_code.push_str(&format!(
            "    let result{annotation} = {{\n        {body_expr}\n    }};\n"
        ));
        for ens in &runtime_ensures {
            let ens_str = transpile_expr(ens, &ctx)?;
            let msg = format_assert_message(&format!("ensures clause failed: {ens_str}"));
            let mut bindings: Vec<String> = pre_snapshot_params
                .iter()
                .filter(|p_name| expr_mentions_ident(ens, p_name))
                .map(|p_name| format!("let {p_name} = __axiom_pre_{p_name}.clone();"))
                .collect();
            let uses_pre_snapshot = !bindings.is_empty();
            if return_is_non_copy && expr_mentions_ident(ens, "result") {
                bindings.push("let result = result.clone();".to_string());
            }
            body_code.push_str(&format_debug_assert(
                &ens_str,
                &msg,
                &bindings,
                uses_pre_snapshot,
            ));
        }
        for (rec_name, inv) in &runtime_return_invariants {
            let inv_str = transpile_expr(inv, &ctx)?;
            let msg = format_assert_message(&format!(
                "return type invariant failed for `{rec_name}`: {inv_str}"
            ));
            let mut bindings: Vec<String> = pre_snapshot_params
                .iter()
                .filter(|p_name| expr_mentions_ident(inv, p_name))
                .map(|p_name| format!("let {p_name} = __axiom_pre_{p_name}.clone();"))
                .collect();
            let uses_pre_snapshot = !bindings.is_empty();
            if return_is_non_copy && expr_mentions_ident(inv, "result") {
                bindings.push("let result = result.clone();".to_string());
            }
            body_code.push_str(&format_debug_assert(
                &inv_str,
                &msg,
                &bindings,
                uses_pre_snapshot,
            ));
        }
        body_code.push_str("    result\n");
    }

    let allow_non_snake = function.name.contains("__")
        || function.params.iter().any(|p| p.name.contains("__"))
        || function
            .effects
            .iter()
            .any(|eff| camel_to_snake(eff).contains("__"));
    let allow_attr = if allow_non_snake {
        "#[allow(non_snake_case)]\n"
    } else {
        ""
    };

    Ok(format!(
        "{allow_attr}pub fn {}({params}) -> {} {{\n{body_code}}}\n",
        function.name,
        rust_type(&function.return_type)
    ))
}

fn collect_runtime_type_invariants(
    module: &Module,
    target_expr: &Expr,
    ty: &Type,
    visiting: &mut HashSet<String>,
    depth: usize,
    out: &mut Vec<(String, Expr)>,
) {
    if depth > 8 {
        return;
    }
    if let Some(elem_ty) = ty.as_list_inner() {
        let idx_name = format!("__axiom_inv_i_{depth}");
        let elem_expr = Expr::Index {
            target: Box::new(target_expr.clone()),
            index: Box::new(Expr::Ident(idx_name.clone())),
        };
        let mut inner = Vec::new();
        collect_runtime_type_invariants(
            module,
            &elem_expr,
            &elem_ty,
            visiting,
            depth + 1,
            &mut inner,
        );
        for (rec_name, inv_expr) in inner {
            out.push((
                rec_name,
                Expr::Forall {
                    var: idx_name.clone(),
                    start: Box::new(Expr::Literal(Literal::Int(0))),
                    end: Box::new(Expr::Call {
                        callee: Box::new(Expr::Ident("len".into())),
                        args: vec![target_expr.clone()],
                    }),
                    body: Box::new(inv_expr),
                },
            ));
        }
        return;
    }
    if let Some(inner_ty) = ty.as_option_inner() {
        let val_name = format!("__axiom_inv_opt_{depth}");
        let mut inner = Vec::new();
        collect_runtime_type_invariants(
            module,
            &Expr::Ident(val_name.clone()),
            &inner_ty,
            visiting,
            depth + 1,
            &mut inner,
        );
        for (rec_name, inv_expr) in inner {
            out.push((
                rec_name,
                Expr::Match {
                    target: Box::new(target_expr.clone()),
                    arms: vec![
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Option".into()),
                                variant_name: "Some".into(),
                                fields: vec![Pattern::Ident(val_name.clone())],
                            },
                            body: inv_expr,
                        },
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Option".into()),
                                variant_name: "None".into(),
                                fields: vec![],
                            },
                            body: Expr::Literal(Literal::Bool(true)),
                        },
                    ],
                },
            ));
        }
        return;
    }
    if let Some((ok_ty, err_ty)) = ty.as_result_parts() {
        let ok_name = format!("__axiom_inv_ok_{depth}");
        let mut ok_inner = Vec::new();
        collect_runtime_type_invariants(
            module,
            &Expr::Ident(ok_name.clone()),
            &ok_ty,
            visiting,
            depth + 1,
            &mut ok_inner,
        );
        for (rec_name, inv_expr) in ok_inner {
            out.push((
                rec_name,
                Expr::Match {
                    target: Box::new(target_expr.clone()),
                    arms: vec![
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Result".into()),
                                variant_name: "Ok".into(),
                                fields: vec![Pattern::Ident(ok_name.clone())],
                            },
                            body: inv_expr,
                        },
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Result".into()),
                                variant_name: "Err".into(),
                                fields: vec![Pattern::Wildcard],
                            },
                            body: Expr::Literal(Literal::Bool(true)),
                        },
                    ],
                },
            ));
        }
        let err_name = format!("__axiom_inv_err_{depth}");
        let mut err_inner = Vec::new();
        collect_runtime_type_invariants(
            module,
            &Expr::Ident(err_name.clone()),
            &err_ty,
            visiting,
            depth + 1,
            &mut err_inner,
        );
        for (rec_name, inv_expr) in err_inner {
            out.push((
                rec_name,
                Expr::Match {
                    target: Box::new(target_expr.clone()),
                    arms: vec![
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Result".into()),
                                variant_name: "Ok".into(),
                                fields: vec![Pattern::Wildcard],
                            },
                            body: Expr::Literal(Literal::Bool(true)),
                        },
                        MatchArm {
                            pattern: Pattern::Variant {
                                enum_name: Some("Result".into()),
                                variant_name: "Err".into(),
                                fields: vec![Pattern::Ident(err_name.clone())],
                            },
                            body: inv_expr,
                        },
                    ],
                },
            ));
        }
        return;
    }
    let Type::Custom(rec_name) = ty else {
        return;
    };
    if !visiting.insert(rec_name.clone()) {
        return;
    }
    let Some((fields, invariants)) = module.types.iter().find_map(|def| match def {
        TypeDef::Record {
            name,
            fields,
            invariants,
        } if name == rec_name => Some((fields, invariants)),
        _ => None,
    }) else {
        visiting.remove(rec_name);
        return;
    };
    if !invariants.is_empty() {
        let expanded = module.expand_record_invariants_for_expr(target_expr, ty);
        for (r, e) in expanded {
            if r == *rec_name {
                out.push((r, e));
            }
        }
    }
    for field in fields {
        let field_expr = Expr::FieldAccess {
            target: Box::new(target_expr.clone()),
            field: field.name.clone(),
        };
        collect_runtime_type_invariants(module, &field_expr, &field.ty, visiting, depth, out);
    }
    visiting.remove(rec_name);
}

fn format_debug_assert(cond_str: &str, msg: &str, bindings: &[String], cfg_gate: bool) -> String {
    let gate = if cfg_gate {
        "    #[cfg(debug_assertions)]\n"
    } else {
        ""
    };
    if bindings.is_empty() {
        format!("{gate}    debug_assert!({cond_str}, {msg});\n")
    } else {
        let mut out = format!("{gate}    debug_assert!({{\n");
        for binding in bindings {
            out.push_str(&format!("        {binding}\n"));
        }
        out.push_str(&format!("        {cond_str}\n    }}, {msg});\n"));
        out
    }
}

fn expr_mentions_ident(expr: &Expr, target_name: &str) -> bool {
    let mut found = false;
    axiom_ast::visit_expr(expr, &mut |node| {
        if matches!(node, Expr::Ident(id) if id == target_name) {
            found = true;
        }
    });
    found
}

fn pattern_binds_ident(pattern: &Pattern, target_name: &str) -> bool {
    match pattern {
        Pattern::Ident(name) => name == target_name,
        Pattern::Variant { fields, .. } => {
            fields.iter().any(|f| pattern_binds_ident(f, target_name))
        }
        Pattern::Wildcard | Pattern::Literal(_) => false,
    }
}

fn expr_mentions_free_var(expr: &Expr, target_name: &str) -> bool {
    match expr {
        Expr::Ident(name) => name == target_name,
        Expr::Literal(_) | Expr::Hole(_) => false,
        Expr::Raw(raw) => raw.contains(target_name),
        Expr::BinaryOp { left, right, .. } => {
            expr_mentions_free_var(left, target_name) || expr_mentions_free_var(right, target_name)
        }
        Expr::UnaryOp { operand, .. } => expr_mentions_free_var(operand, target_name),
        Expr::Let { value, .. } => expr_mentions_free_var(value, target_name),
        Expr::Block { statements, tail } => {
            for stmt in statements {
                if expr_mentions_free_var(stmt, target_name) {
                    return true;
                }
                if matches!(stmt, Expr::Let { name, .. } if name == target_name) {
                    return false;
                }
            }
            tail.as_deref()
                .is_some_and(|t| expr_mentions_free_var(t, target_name))
        }
        Expr::Call { callee, args } => {
            expr_mentions_free_var(callee, target_name)
                || args.iter().any(|a| expr_mentions_free_var(a, target_name))
        }
        Expr::FieldAccess { target, .. } => expr_mentions_free_var(target, target_name),
        Expr::RecordInit { fields, .. } => fields
            .iter()
            .any(|(_, v)| expr_mentions_free_var(v, target_name)),
        Expr::RecordUpdate { base, updates, .. } => {
            expr_mentions_free_var(base, target_name)
                || updates
                    .iter()
                    .any(|(_, v)| expr_mentions_free_var(v, target_name))
        }
        Expr::Match { target, arms } => {
            expr_mentions_free_var(target, target_name)
                || arms.iter().any(|arm| {
                    !pattern_binds_ident(&arm.pattern, target_name)
                        && expr_mentions_free_var(&arm.body, target_name)
                })
        }
        Expr::ListLit(elems) => elems.iter().any(|e| expr_mentions_free_var(e, target_name)),
        Expr::Index { target, index } => {
            expr_mentions_free_var(target, target_name)
                || expr_mentions_free_var(index, target_name)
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
            expr_mentions_free_var(start, target_name)
                || expr_mentions_free_var(end, target_name)
                || (var != target_name && expr_mentions_free_var(body, target_name))
        }
    }
}

fn format_assert_message(msg: &str) -> String {
    if msg.contains('{') || msg.contains('}') {
        format!("\"{{}}\", {msg:?}")
    } else {
        format!("{msg:?}")
    }
}

fn expr_calls_ghost(expr: &Expr, module: &Module) -> bool {
    let mut found = false;
    axiom_ast::visit_expr(expr, &mut |node| {
        if let Expr::Call { callee, .. } = node {
            if let Expr::Ident(name) = callee.as_ref() {
                if module
                    .functions
                    .iter()
                    .any(|f| f.is_ghost && &f.name == name)
                {
                    found = true;
                }
            }
        }
    });
    found
}

fn rust_type(ty: &Type) -> String {
    match ty {
        Type::Int => "i64".into(),
        Type::Float => "f64".into(),
        Type::Decimal => "Decimal".into(),
        Type::Bool => "bool".into(),
        Type::String => "String".into(),
        Type::Unit => "()".into(),
        Type::Custom(name) => rust_type_str(name),
    }
}

fn rust_type_str(s: &str) -> String {
    let s = s.trim();
    if s == "Int" {
        "i64".into()
    } else if s == "Float" {
        "f64".into()
    } else if s == "Decimal" {
        "Decimal".into()
    } else if s == "Bool" {
        "bool".into()
    } else if s == "String" {
        "String".into()
    } else if s == "()" || s == "Unit" {
        "()".into()
    } else if s.starts_with("List<") && s.ends_with('>') {
        let inner = &s[5..s.len() - 1];
        format!("Vec<{}>", rust_type_str(inner))
    } else if s.starts_with("Option<") && s.ends_with('>') {
        let inner = &s[7..s.len() - 1];
        format!("Option<{}>", rust_type_str(inner))
    } else if s.starts_with("Result<") && s.ends_with('>') {
        let inner = &s[7..s.len() - 1];
        if let Some(idx) = find_top_level_comma(inner) {
            let left = rust_type_str(&inner[..idx]);
            let right = rust_type_str(&inner[idx + 1..]);
            format!("Result<{left}, {right}>")
        } else {
            format!("Result<{}>", rust_type_str(inner))
        }
    } else {
        s.to_string()
    }
}

fn find_top_level_comma(s: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            ',' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

pub fn type_contains_decimal(ty: &Type) -> bool {
    ty.contains_decimal()
}

fn expr_mentions_decimal(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(Literal::Decimal(_)) => true,
        Expr::BinaryOp { left, right, .. } => {
            expr_mentions_decimal(left) || expr_mentions_decimal(right)
        }
        Expr::UnaryOp { operand, .. } => expr_mentions_decimal(operand),
        Expr::Call { callee, args } => {
            expr_mentions_decimal(callee) || args.iter().any(expr_mentions_decimal)
        }
        Expr::Block { statements, tail } => {
            statements.iter().any(expr_mentions_decimal)
                || tail.as_ref().is_some_and(|t| expr_mentions_decimal(t))
        }
        Expr::Let { value, .. } => expr_mentions_decimal(value),
        Expr::Match { target, arms } => {
            expr_mentions_decimal(target) || arms.iter().any(|arm| expr_mentions_decimal(&arm.body))
        }
        Expr::RecordInit { fields, .. } => fields.iter().any(|(_, v)| expr_mentions_decimal(v)),
        Expr::RecordUpdate { base, updates, .. } => {
            expr_mentions_decimal(base) || updates.iter().any(|(_, v)| expr_mentions_decimal(v))
        }
        Expr::FieldAccess { target, .. } => expr_mentions_decimal(target),
        Expr::ListLit(elems) => elems.iter().any(expr_mentions_decimal),
        Expr::Index { target, index } => {
            expr_mentions_decimal(target) || expr_mentions_decimal(index)
        }
        Expr::Forall {
            start, end, body, ..
        }
        | Expr::Exists {
            start, end, body, ..
        } => {
            expr_mentions_decimal(start)
                || expr_mentions_decimal(end)
                || expr_mentions_decimal(body)
        }
        _ => false,
    }
}

fn module_has_decimal(module: &Module) -> bool {
    module.types.iter().any(|t| match t {
        TypeDef::Record { fields, .. } => fields.iter().any(|f| type_contains_decimal(&f.ty)),
        TypeDef::Enum { variants, .. } => variants
            .iter()
            .any(|v| v.fields.iter().any(|f| type_contains_decimal(&f.ty))),
    }) || module.effects.iter().any(|e| {
        e.operations.iter().any(|op| {
            type_contains_decimal(&op.return_type)
                || op.params.iter().any(|p| type_contains_decimal(&p.ty))
        })
    }) || module.functions.iter().filter(|f| !f.is_ghost).any(|f| {
        type_contains_decimal(&f.return_type)
            || f.params.iter().any(|p| type_contains_decimal(&p.ty))
            || expr_mentions_decimal(&f.body)
            || f.requires.iter().any(expr_mentions_decimal)
            || f.ensures.iter().any(expr_mentions_decimal)
    })
}

const PREC_TOP: u8 = 0;
const PREC_OR: u8 = 1;
const PREC_AND: u8 = 2;
const PREC_CMP: u8 = 3;
const PREC_ADD: u8 = 4;
const PREC_MUL: u8 = 5;
const PREC_CAST: u8 = 6;
const PREC_UNARY: u8 = 7;
const PREC_ATOM: u8 = 8;

fn wrap_if_needed(rendered: String, expr_prec: u8, min_prec: u8) -> String {
    if expr_prec < min_prec {
        format!("({rendered})")
    } else {
        rendered
    }
}

fn binary_op_prec(op: &BinaryOperator) -> (u8, u8, u8) {
    match op {
        BinaryOperator::Or => (PREC_OR, PREC_OR, PREC_OR + 1),
        BinaryOperator::And => (PREC_AND, PREC_AND, PREC_AND + 1),
        BinaryOperator::Equal
        | BinaryOperator::NotEqual
        | BinaryOperator::Is
        | BinaryOperator::LessThan
        | BinaryOperator::LessThanOrEqual
        | BinaryOperator::GreaterThan
        | BinaryOperator::GreaterThanOrEqual => (PREC_CMP, PREC_CMP + 1, PREC_CMP + 1),
        BinaryOperator::Add | BinaryOperator::Subtract => (PREC_ADD, PREC_ADD, PREC_ADD + 1),
        BinaryOperator::Multiply | BinaryOperator::Divide | BinaryOperator::Modulo => {
            (PREC_MUL, PREC_MUL, PREC_MUL + 1)
        }
        BinaryOperator::Implies => (PREC_OR, PREC_UNARY, PREC_OR + 1),
    }
}

fn is_negative_literal(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Literal(Literal::Int(v)) if *v < 0
    ) || matches!(
        expr,
        Expr::Literal(Literal::Float(v)) if v.is_sign_negative()
    ) || matches!(
        expr,
        Expr::Literal(Literal::Decimal(v)) if *v < 0
    )
}

fn format_record_field(
    name: &str,
    value: &Expr,
    ctx: &TranspileContext,
) -> Result<String, TranspileError> {
    if matches!(value, Expr::Ident(id) if id == name) {
        Ok(name.to_string())
    } else {
        Ok(format!("{name}: {}", transpile_expr(value, ctx)?))
    }
}

fn transpile_expr(expr: &Expr, ctx: &TranspileContext) -> Result<String, TranspileError> {
    transpile_expr_with_prec(expr, ctx, PREC_TOP)
}

fn fresh_list_name(ctx: &TranspileContext<'_>) -> String {
    let mut list = "__axiom_list".to_owned();
    while ctx.type_env.lookup(&list).is_some()
        || ctx.module.functions.iter().any(|f| f.name == list)
        || ctx
            .current_effects
            .iter()
            .any(|e| camel_to_snake(e) == list)
    {
        list.push('_');
    }
    list
}

fn transpile_expr_with_prec(
    expr: &Expr,
    ctx: &TranspileContext,
    min_prec: u8,
) -> Result<String, TranspileError> {
    match expr {
        Expr::Literal(literal) => {
            let prec = if is_negative_literal(expr) {
                PREC_UNARY
            } else {
                PREC_ATOM
            };
            Ok(wrap_if_needed(transpile_literal(literal), prec, min_prec))
        }
        Expr::Ident(name) => Ok(name.clone()),
        Expr::Hole(name) => Err(TranspileError::ContainsHole(name.clone())),
        Expr::BinaryOp { left, op, right } => {
            if matches!(op, BinaryOperator::Is) {
                if let Some(pat) = resolve_is_pattern(left, right, ctx) {
                    let left_str = transpile_expr_with_prec(left, ctx, PREC_TOP)?;
                    return Ok(wrap_if_needed(
                        format!("matches!({left_str}, {pat})"),
                        PREC_ATOM,
                        min_prec,
                    ));
                }
            }
            if matches!(op, BinaryOperator::Implies) {
                let left_str = transpile_expr_with_prec(left, ctx, PREC_UNARY)?;
                let right_str = transpile_expr_with_prec(right, ctx, PREC_OR + 1)?;
                return Ok(wrap_if_needed(
                    format!("!{left_str} || {right_str}"),
                    PREC_OR,
                    min_prec,
                ));
            }
            let mut left_ty = ctx.type_env.infer_type(left);
            let mut right_ty = ctx.type_env.infer_type(right);
            let mut left_coerced: Option<(String, u8)> = None;
            let mut right_coerced: Option<(String, u8)> = None;

            if left_ty == Some(Type::Decimal) {
                if let Expr::Literal(Literal::Float(f)) = right.as_ref() {
                    let micros = axiom_ast::float_to_decimal_micros(*f);
                    let prec = if micros < 0 { PREC_UNARY } else { PREC_ATOM };
                    right_coerced = Some((format!("{micros}_i64"), prec));
                    right_ty = Some(Type::Decimal);
                }
            } else if right_ty == Some(Type::Decimal) {
                if let Expr::Literal(Literal::Float(f)) = left.as_ref() {
                    let micros = axiom_ast::float_to_decimal_micros(*f);
                    let prec = if micros < 0 { PREC_UNARY } else { PREC_ATOM };
                    left_coerced = Some((format!("{micros}_i64"), prec));
                    left_ty = Some(Type::Decimal);
                }
            }

            let render_operand = |operand: &Expr,
                                  coerced: &Option<(String, u8)>,
                                  operand_min_prec: u8|
             -> Result<String, TranspileError> {
                if let Some((ref text, prec)) = coerced {
                    Ok(wrap_if_needed(text.clone(), *prec, operand_min_prec))
                } else {
                    transpile_expr_with_prec(operand, ctx, operand_min_prec)
                }
            };

            if matches!(
                (left_ty.as_ref(), right_ty.as_ref(), op),
                (
                    Some(Type::Decimal),
                    Some(Type::Int),
                    BinaryOperator::Add | BinaryOperator::Subtract | BinaryOperator::Modulo
                ) | (
                    Some(Type::Int),
                    Some(Type::Decimal),
                    BinaryOperator::Add | BinaryOperator::Subtract | BinaryOperator::Modulo
                )
            ) {
                return Err(TranspileError::UnsupportedExpression(format!(
                    "mixed Decimal and Int operands are not supported for `{}`",
                    binary_operator(op)
                )));
            }

            let scaled_expr = match (left_ty.as_ref(), right_ty.as_ref(), op) {
                (Some(Type::Decimal), Some(Type::Decimal), BinaryOperator::Multiply) => {
                    let l = render_operand(left, &left_coerced, PREC_CAST)?;
                    let r = render_operand(right, &right_coerced, PREC_CAST)?;
                    Some(format!(
                        "({l} as i128 * {r} as i128 / 1_000_000_i128) as i64"
                    ))
                }
                (Some(Type::Decimal), Some(Type::Decimal), BinaryOperator::Divide) => {
                    let l = render_operand(left, &left_coerced, PREC_CAST)?;
                    let r = render_operand(right, &right_coerced, PREC_CAST)?;
                    Some(format!(
                        "({l} as i128 * 1_000_000_i128 / {r} as i128) as i64"
                    ))
                }
                (Some(Type::Decimal), Some(Type::Int), BinaryOperator::Multiply)
                | (Some(Type::Int), Some(Type::Decimal), BinaryOperator::Multiply) => {
                    let l = render_operand(left, &left_coerced, PREC_CAST)?;
                    let r = render_operand(right, &right_coerced, PREC_CAST)?;
                    Some(format!("({l} as i128 * {r} as i128) as i64"))
                }
                (Some(Type::Decimal), Some(Type::Int), BinaryOperator::Divide) => {
                    let l = render_operand(left, &left_coerced, PREC_CAST)?;
                    let r = render_operand(right, &right_coerced, PREC_CAST)?;
                    Some(format!("({l} as i128 / {r} as i128) as i64"))
                }
                (Some(Type::Int), Some(Type::Decimal), BinaryOperator::Divide) => {
                    let l = render_operand(left, &left_coerced, PREC_CAST)?;
                    let r = render_operand(right, &right_coerced, PREC_CAST)?;
                    Some(format!(
                        "({l} as i128 * 1_000_000_000_000_i128 / {r} as i128) as i64"
                    ))
                }
                _ => None,
            };

            if let Some(rendered) = scaled_expr {
                return Ok(wrap_if_needed(rendered, PREC_CAST, min_prec));
            }

            if matches!(op, BinaryOperator::Add)
                && left_ty == Some(Type::String)
                && (right_ty == Some(Type::String)
                    || matches!(
                        right.as_ref(),
                        Expr::Call { callee, args }
                            if args.is_empty()
                                && matches!(callee.as_ref(), Expr::FieldAccess { field, .. } if field == "to_string")
                    ))
            {
                let l = render_operand(left, &left_coerced, PREC_ADD)?;
                let r = render_operand(right, &right_coerced, PREC_UNARY)?;
                return Ok(wrap_if_needed(format!("{l} + &{r}"), PREC_ADD, min_prec));
            }

            let (op_prec, left_min_prec, right_min_prec) = binary_op_prec(op);
            let mut left_str = render_operand(left, &left_coerced, left_min_prec)?;
            let mut right_str = render_operand(right, &right_coerced, right_min_prec)?;
            // Rust parses `<` immediately after `as i64` as generic arguments (e.g. `xs.len() as i64 < n`).
            if matches!(
                op,
                BinaryOperator::LessThan | BinaryOperator::LessThanOrEqual
            ) && left_str.ends_with(" as i64")
            {
                left_str = format!("({left_str})");
            }
            // Avoid emitting ambiguous-looking `a - -b` when subtracting a negative literal or negate.
            if matches!(op, BinaryOperator::Subtract)
                && (matches!(
                    right.as_ref(),
                    Expr::UnaryOp {
                        op: UnaryOperator::Negate,
                        ..
                    }
                ) || is_negative_literal(right)
                    || right_coerced
                        .as_ref()
                        .is_some_and(|(_, p)| *p == PREC_UNARY))
                && !right_str.starts_with('(')
            {
                right_str = format!("({right_str})");
            }
            Ok(wrap_if_needed(
                format!("{left_str} {} {right_str}", binary_operator(op)),
                op_prec,
                min_prec,
            ))
        }
        Expr::UnaryOp { op, operand } => {
            let operand_min_prec = match op {
                UnaryOperator::Negate
                    if matches!(
                        operand.as_ref(),
                        Expr::UnaryOp {
                            op: UnaryOperator::Negate,
                            ..
                        }
                    ) || is_negative_literal(operand) =>
                {
                    PREC_ATOM
                }
                _ => PREC_UNARY,
            };
            let op_str = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            let operand_str = transpile_expr_with_prec(operand, ctx, operand_min_prec)?;
            Ok(wrap_if_needed(
                format!("{op_str}{operand_str}"),
                PREC_UNARY,
                min_prec,
            ))
        }
        Expr::Let { name, value } => Ok(format!("let {name} = {};", transpile_expr(value, ctx)?)),
        Expr::Block { statements, tail } => {
            let mut block_ctx = ctx.clone();
            block_ctx.type_env.push_scope();
            let mut rendered = String::from("{\n");
            for statement in statements {
                rendered.push_str("        ");
                rendered.push_str(&transpile_expr(statement, &block_ctx)?);
                if let Expr::Let { name, value } = statement {
                    if let Some(v_ty) = block_ctx.type_env.infer_type(value) {
                        block_ctx.type_env.insert(name.clone(), v_ty);
                    }
                } else {
                    rendered.push(';');
                }
                rendered.push('\n');
            }
            if let Some(tail) = tail {
                rendered.push_str("        ");
                rendered.push_str(&transpile_expr(tail, &block_ctx)?);
                rendered.push('\n');
            }
            rendered.push_str("    }");
            Ok(rendered)
        }
        Expr::Call { callee, args } => {
            // Case 1: Effect method call, e.g. Render.clear_screen() or Input.get_movement_axis()
            if let Expr::FieldAccess { target, field } = callee.as_ref() {
                if let Expr::Ident(target_name) = target.as_ref() {
                    let is_effect = ctx.current_effects.iter().any(|e| e == target_name)
                        || ctx.module.effects.iter().any(|e| &e.name == target_name);
                    if is_effect {
                        let handler_name = camel_to_snake(target_name);
                        let args_str = args
                            .iter()
                            .map(|a| transpile_expr(a, ctx))
                            .collect::<Result<Vec<_>, _>>()?
                            .join(", ");
                        return Ok(format!("{handler_name}.{field}({args_str})"));
                    }
                    let is_user_enum = ctx.enum_names.iter().any(|&e| e == target_name);
                    let is_builtin_variant = ctx.type_env.lookup(target_name).is_none()
                        && ((target_name == "Option" && field == "Some")
                            || (target_name == "Result" && matches!(field.as_str(), "Ok" | "Err")));
                    if is_user_enum || is_builtin_variant {
                        let args_str = args
                            .iter()
                            .map(|a| transpile_expr(a, ctx))
                            .collect::<Result<Vec<_>, _>>()?
                            .join(", ");
                        return Ok(format!("{target_name}::{field}({args_str})"));
                    }
                }
            }

            // Case 1b: Built-in list operations (`xs.len()`, `len(xs)`, `push(xs, v)`, `concat(xs, ys)`)
            if let Expr::FieldAccess { target, field } = callee.as_ref() {
                if field == "len" && args.is_empty() {
                    let xs_str = transpile_expr_with_prec(target, ctx, PREC_ATOM)?;
                    return Ok(wrap_if_needed(
                        format!("{xs_str}.len() as i64"),
                        PREC_CAST,
                        min_prec,
                    ));
                }
            }
            if let Expr::Ident(func_name) = callee.as_ref() {
                let is_user_fn = ctx.module.functions.iter().any(|f| &f.name == func_name);
                let is_effect = ctx.module.effects.iter().any(|e| &e.name == func_name);
                let is_enum = ctx.enum_names.contains(&func_name.as_str());
                let is_local = ctx.type_env.lookup(func_name).is_some();
                if !is_user_fn && !is_effect && !is_enum && !is_local {
                    match (func_name.as_str(), args.as_slice()) {
                        ("len", [xs]) => {
                            let xs_str = transpile_expr_with_prec(xs, ctx, PREC_ATOM)?;
                            return Ok(wrap_if_needed(
                                format!("{xs_str}.len() as i64"),
                                PREC_CAST,
                                min_prec,
                            ));
                        }
                        ("push", [xs, v]) => {
                            let list = fresh_list_name(ctx);
                            let xs_str = transpile_expr(xs, ctx)?;
                            let v_str = transpile_expr(v, ctx)?;
                            return Ok(wrap_if_needed(
                                format!(
                                    "{{ let mut {list} = ({xs_str}).clone(); {list}.push({v_str}); {list} }}"
                                ),
                                PREC_TOP,
                                min_prec,
                            ));
                        }
                        ("concat", [xs, ys]) => {
                            let list = fresh_list_name(ctx);
                            let xs_str = transpile_expr(xs, ctx)?;
                            let ys_str = transpile_expr(ys, ctx)?;
                            let rendered = if matches!(ys, Expr::ListLit(elems) if elems.is_empty())
                            {
                                // Use `append(&mut Vec::new())` so `[]` avoids E0283 ambiguity
                                // between `Extend<T>` and `Extend<&T>`.
                                format!(
                                    "{{ let mut {list} = ({xs_str}).clone(); {list}.append(&mut Vec::new()); {list} }}"
                                )
                            } else {
                                format!(
                                    "{{ let mut {list} = ({xs_str}).clone(); {list}.extend(({ys_str}).clone()); {list} }}"
                                )
                            };
                            return Ok(wrap_if_needed(rendered, PREC_TOP, min_prec));
                        }
                        ("mul_div_floor", [a, b, c]) => {
                            let a_str = transpile_expr(a, ctx)?;
                            let b_str = transpile_expr(b, ctx)?;
                            let c_str = transpile_expr(c, ctx)?;
                            let rendered = format!(
                                "{{ let (__ax_a, __ax_b, __ax_c) = (({a_str}) as i128, ({b_str}) as i128, ({c_str}) as i128); debug_assert!(__ax_c > 0, \"mul_div_floor divisor must be positive\"); let __ax_q = (__ax_a * __ax_b).div_euclid(__ax_c); debug_assert!(__ax_q >= i64::MIN as i128 && __ax_q <= i64::MAX as i128, \"mul_div_floor result overflowed i64\"); __ax_q as i64 }}"
                            );
                            return Ok(wrap_if_needed(rendered, PREC_TOP, min_prec));
                        }
                        _ => {}
                    }
                }
            }

            // Case 2: Standard call or internal function call with effect propagation
            if let Expr::Ident(func_name) = callee.as_ref() {
                if let Err(err) = ctx.type_env.check_call_types(func_name, args) {
                    return Err(TranspileError::UnsupportedExpression(format!(
                        "call argument type mismatch: {err}"
                    )));
                }
            }

            let callee_str = transpile_expr_with_prec(callee, ctx, PREC_ATOM)?;
            let mut args_rendered = args
                .iter()
                .map(|a| transpile_expr(a, ctx))
                .collect::<Result<Vec<_>, _>>()?;

            if let Expr::Ident(func_name) = callee.as_ref() {
                if let Some(needed_effects) = ctx.func_effects.get(func_name.as_str()) {
                    for eff in *needed_effects {
                        if ctx.current_effects.iter().any(|e| e == eff) {
                            args_rendered.push(camel_to_snake(eff));
                        }
                    }
                }
            }

            let args_str = args_rendered.join(", ");
            Ok(format!("{callee_str}({args_str})"))
        }
        Expr::FieldAccess { target, field } => {
            if let Expr::Ident(target_name) = target.as_ref() {
                if ctx.enum_names.iter().any(|&e| e == target_name) {
                    return Ok(format!("{target_name}::{field}"));
                }
                if ctx.current_effects.iter().any(|e| e == target_name)
                    || ctx.module.effects.iter().any(|e| &e.name == target_name)
                {
                    let handler_name = camel_to_snake(target_name);
                    return Ok(format!("{handler_name}.{field}"));
                }
                if target_name == "Option"
                    && field == "None"
                    && ctx.type_env.lookup(target_name).is_none()
                {
                    return Ok("Option::None".to_string());
                }
            }
            let target_str = transpile_expr_with_prec(target, ctx, PREC_ATOM)?;
            Ok(format!("{target_str}.{field}"))
        }
        Expr::RecordInit { ty_name, fields } => {
            let name = ty_name.as_deref().unwrap_or("Record");
            let fields_str = fields
                .iter()
                .map(|(k, v)| format_record_field(k, v, ctx))
                .collect::<Result<Vec<_>, TranspileError>>()?
                .join(", ");
            Ok(format!("{name} {{ {fields_str} }}"))
        }
        Expr::RecordUpdate { base, updates, .. } => {
            let base_str = transpile_expr(base, ctx)?;
            let updates_str = updates
                .iter()
                .map(|(k, v)| format_record_field(k, v, ctx))
                .collect::<Result<Vec<_>, TranspileError>>()?
                .join(", ");

            let ty_name = match ctx.type_env.infer_type(base) {
                Some(Type::Custom(name)) if is_record_type(ctx.module, &name) => name,
                _ => find_record_type_for_expr(
                    base,
                    updates,
                    ctx.module,
                    ctx.type_env.current_func(),
                )
                .ok_or_else(|| {
                    TranspileError::UnsupportedExpression(format!(
                        "cannot infer record type for record update on `{base_str}`"
                    ))
                })?,
            };
            if updates.is_empty() {
                Ok(format!("{ty_name} {{ ..{base_str} }}"))
            } else {
                Ok(format!("{ty_name} {{ {updates_str}, ..{base_str} }}"))
            }
        }
        Expr::Match { target, arms } => {
            let mut target_str = transpile_expr(target, ctx)?;
            if matches!(
                target.as_ref(),
                Expr::RecordInit { .. } | Expr::RecordUpdate { .. }
            ) {
                target_str = format!("({target_str})");
            }
            let target_ty = ctx.type_env.infer_type(target);
            let mut arms_rendered = Vec::new();
            for arm in arms {
                let mut arm_ctx = ctx.clone();
                arm_ctx.type_env.push_scope();
                bind_pattern_types_in_env(
                    &arm.pattern,
                    target_ty.as_ref(),
                    &mut arm_ctx.type_env,
                    ctx.module,
                );
                let pat_str =
                    transpile_pattern_with_type(&arm.pattern, target_ty.as_ref(), ctx.module);
                let body_str = transpile_expr(&arm.body, &arm_ctx)?;
                arms_rendered.push(format!("        {pat_str} => {body_str},"));
            }
            Ok(format!(
                "match {target_str} {{\n{}\n    }}",
                arms_rendered.join("\n")
            ))
        }
        Expr::Raw(s) => Ok(wrap_if_needed(s.clone(), PREC_TOP, min_prec)),
        Expr::ListLit(elems) => {
            if elems.is_empty() {
                Ok("Vec::new()".into())
            } else {
                let rendered = elems
                    .iter()
                    .map(|e| transpile_expr(e, ctx))
                    .collect::<Result<Vec<_>, _>>()?
                    .join(", ");
                Ok(format!("vec![{rendered}]"))
            }
        }
        Expr::Index { target, index } => {
            let target_str = transpile_expr_with_prec(target, ctx, PREC_ATOM)?;
            let index_str = transpile_expr_with_prec(index, ctx, PREC_CAST)?;
            let is_copy = ctx
                .type_env
                .infer_type(target)
                .and_then(|t| t.as_list_inner())
                .is_some_and(|elem_ty| is_copy_type(&elem_ty, ctx.module, &mut HashSet::new()));
            let suffix = if is_copy { "" } else { ".clone()" };
            Ok(format!("{target_str}[{index_str} as usize]{suffix}"))
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let start_str = transpile_expr(start, ctx)?;
            let end_str = transpile_expr(end, ctx)?;
            let mut child_ctx = ctx.clone();
            child_ctx.type_env.push_scope();
            child_ctx.type_env.insert(var.clone(), Type::Int);
            let body_str = transpile_expr(body, &child_ctx)?;
            let binder = if expr_mentions_free_var(body, var) {
                var.as_str()
            } else {
                "_"
            };
            Ok(format!(
                "(core::ops::Range::<i64> {{ start: {start_str}, end: {end_str} }}).all(|{binder}| {body_str})"
            ))
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let start_str = transpile_expr(start, ctx)?;
            let end_str = transpile_expr(end, ctx)?;
            let mut child_ctx = ctx.clone();
            child_ctx.type_env.push_scope();
            child_ctx.type_env.insert(var.clone(), Type::Int);
            let body_str = transpile_expr(body, &child_ctx)?;
            let binder = if expr_mentions_free_var(body, var) {
                var.as_str()
            } else {
                "_"
            };
            Ok(format!(
                "(core::ops::Range::<i64> {{ start: {start_str}, end: {end_str} }}).any(|{binder}| {body_str})"
            ))
        }
    }
}

fn parse_type_str(s: &str) -> Type {
    match s.trim() {
        "Int" => Type::Int,
        "Float" => Type::Float,
        "Decimal" => Type::Decimal,
        "Bool" => Type::Bool,
        "String" => Type::String,
        "()" | "Unit" => Type::Unit,
        other => Type::Custom(other.to_string()),
    }
}

fn resolve_is_pattern(left: &Expr, right: &Expr, ctx: &TranspileContext) -> Option<String> {
    let left_ty = ctx.type_env.infer_type(left);
    match right {
        Expr::FieldAccess { target, field } => {
            if let Expr::Ident(enum_name) = target.as_ref() {
                if ctx.type_env.lookup(enum_name).is_some() {
                    return None;
                }
                for ty_def in &ctx.module.types {
                    if let TypeDef::Enum { name, variants } = ty_def {
                        if name == enum_name {
                            if let Some(variant) = variants.iter().find(|v| v.name == *field) {
                                return Some(if variant.fields.is_empty() {
                                    format!("{enum_name}::{field}")
                                } else {
                                    format!("{enum_name}::{field}(..)")
                                });
                            }
                        }
                    }
                }
                if !ctx.enum_names.contains(&enum_name.as_str()) {
                    match (enum_name.as_str(), field.as_str()) {
                        ("Option", "Some")
                            if left_ty.is_none()
                                || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Option" || s.starts_with("Option<")) =>
                        {
                            return Some("Option::Some(..)".into());
                        }
                        ("Option", "None")
                            if left_ty.is_none()
                                || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Option" || s.starts_with("Option<")) =>
                        {
                            return Some("Option::None".into());
                        }
                        ("Result", "Ok")
                            if left_ty.is_none()
                                || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Result" || s.starts_with("Result<")) =>
                        {
                            return Some("Result::Ok(..)".into());
                        }
                        ("Result", "Err")
                            if left_ty.is_none()
                                || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Result" || s.starts_with("Result<")) =>
                        {
                            return Some("Result::Err(..)".into());
                        }
                        _ => {}
                    }
                }
            }
            None
        }
        Expr::Ident(name) => {
            if ctx.type_env.lookup(name).is_some() {
                return None;
            }
            match name.as_str() {
                "Ok" if left_ty.is_none()
                    || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Result" || s.starts_with("Result<")) =>
                {
                    return Some("Ok(..)".into());
                }
                "Err"
                    if left_ty.is_none()
                        || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Result" || s.starts_with("Result<")) =>
                {
                    return Some("Err(..)".into());
                }
                "Some"
                    if left_ty.is_none()
                        || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Option" || s.starts_with("Option<")) =>
                {
                    return Some("Some(..)".into());
                }
                "None"
                    if left_ty.is_none()
                        || matches!(left_ty, Some(Type::Custom(ref s)) if s == "Option" || s.starts_with("Option<")) =>
                {
                    return Some("None".into());
                }
                _ => {}
            }
            if let Some(Type::Custom(enum_name)) = left_ty {
                for ty_def in &ctx.module.types {
                    if let TypeDef::Enum { name: en, variants } = ty_def {
                        if en == &enum_name {
                            if let Some(variant) = variants.iter().find(|v| v.name == *name) {
                                return Some(if variant.fields.is_empty() {
                                    format!("{enum_name}::{name}")
                                } else {
                                    format!("{enum_name}::{name}(..)")
                                });
                            }
                        }
                    }
                }
                return None;
            }
            if left_ty.is_none() {
                let mut matches_found = Vec::new();
                for ty_def in &ctx.module.types {
                    if let TypeDef::Enum { name: en, variants } = ty_def {
                        if let Some(variant) = variants.iter().find(|v| v.name == *name) {
                            matches_found.push(if variant.fields.is_empty() {
                                format!("{en}::{name}")
                            } else {
                                format!("{en}::{name}(..)")
                            });
                        }
                    }
                }
                if matches_found.len() == 1 {
                    return matches_found.pop();
                }
            }
            None
        }
        _ => None,
    }
}

fn is_unit_enum_variant(name: &str, module: &Module) -> bool {
    module.types.iter().any(|ty_def| {
        matches!(
            ty_def,
            TypeDef::Enum { variants, .. }
                if variants.iter().any(|v| v.fields.is_empty() && v.name == name)
        )
    })
}

fn bind_pattern_types_in_env(
    pattern: &Pattern,
    target_ty: Option<&Type>,
    env: &mut axiom_ast::TypeEnv,
    module: &Module,
) {
    match pattern {
        Pattern::Wildcard | Pattern::Literal(_) => {}
        Pattern::Ident(id) => {
            if let Some(ty) = target_ty {
                if !is_unit_enum_variant(id, module) {
                    env.insert(id.clone(), ty.clone());
                }
            }
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            if fields.is_empty() {
                return;
            }

            if let Some(en) = enum_name {
                for ty_def in &module.types {
                    if let TypeDef::Enum { name, variants } = ty_def {
                        if name == en {
                            if let Some(variant) = variants
                                .iter()
                                .find(|v| v.name == *variant_name && v.fields.len() == fields.len())
                            {
                                for (sub_pat, field_def) in fields.iter().zip(variant.fields.iter())
                                {
                                    bind_pattern_types_in_env(
                                        sub_pat,
                                        Some(&field_def.ty),
                                        env,
                                        module,
                                    );
                                }
                                return;
                            }
                        }
                    }
                }
            }

            if let Some(Type::Custom(ty_str)) = target_ty {
                let ty_str = ty_str.trim();
                let matches_option = enum_name.is_none() || enum_name.as_deref() == Some("Option");
                if matches_option
                    && variant_name == "Some"
                    && fields.len() == 1
                    && ty_str.starts_with("Option<")
                    && ty_str.ends_with('>')
                {
                    let inner_ty = parse_type_str(&ty_str[7..ty_str.len() - 1]);
                    bind_pattern_types_in_env(&fields[0], Some(&inner_ty), env, module);
                    return;
                }

                let matches_result = enum_name.is_none() || enum_name.as_deref() == Some("Result");
                if matches_result
                    && fields.len() == 1
                    && ty_str.starts_with("Result<")
                    && ty_str.ends_with('>')
                {
                    let inner = &ty_str[7..ty_str.len() - 1];
                    if let Some(comma_idx) = find_top_level_comma(inner) {
                        let inner_ty = match variant_name.as_str() {
                            "Ok" => Some(parse_type_str(&inner[..comma_idx])),
                            "Err" => Some(parse_type_str(&inner[comma_idx + 1..])),
                            _ => None,
                        };
                        if let Some(inner_ty) = inner_ty {
                            bind_pattern_types_in_env(&fields[0], Some(&inner_ty), env, module);
                            return;
                        }
                    }
                }

                if enum_name.is_none() {
                    for ty_def in &module.types {
                        if let TypeDef::Enum { name, variants } = ty_def {
                            if name == ty_str {
                                if let Some(variant) = variants.iter().find(|v| {
                                    v.name == *variant_name && v.fields.len() == fields.len()
                                }) {
                                    for (sub_pat, field_def) in
                                        fields.iter().zip(variant.fields.iter())
                                    {
                                        bind_pattern_types_in_env(
                                            sub_pat,
                                            Some(&field_def.ty),
                                            env,
                                            module,
                                        );
                                    }
                                    return;
                                }
                            }
                        }
                    }
                }
            }

            if enum_name.is_none() {
                let mut matched_variants = Vec::new();
                for ty_def in &module.types {
                    if let TypeDef::Enum { variants, .. } = ty_def {
                        for variant in variants {
                            if variant.name == *variant_name && variant.fields.len() == fields.len()
                            {
                                matched_variants.push(variant);
                            }
                        }
                    }
                }
                if matched_variants.len() == 1 {
                    for (sub_pat, field_def) in fields.iter().zip(matched_variants[0].fields.iter())
                    {
                        bind_pattern_types_in_env(sub_pat, Some(&field_def.ty), env, module);
                    }
                }
            }
        }
    }
}

fn is_record_type(module: &Module, type_name: &str) -> bool {
    module
        .types
        .iter()
        .any(|t| matches!(t, TypeDef::Record { name, .. } if name == type_name))
}

fn find_var_record_type_in_func(
    func: &FunctionDecl,
    name: &str,
    module: &Module,
) -> Option<String> {
    for param in &func.params {
        if param.name == name {
            if let Type::Custom(ty_name) = &param.ty {
                if is_record_type(module, ty_name) {
                    return Some(ty_name.clone());
                }
            }
        }
    }
    if let Some(ty_name) = find_type_in_block(&func.body, name) {
        if is_record_type(module, &ty_name) {
            return Some(ty_name);
        }
    }
    None
}

fn find_record_type_for_expr(
    base: &Expr,
    updates: &[(String, Expr)],
    module: &Module,
    current_func: Option<&FunctionDecl>,
) -> Option<String> {
    if let Expr::Ident(name) = base {
        if let Some(func) = current_func {
            if let Some(ty_name) = find_var_record_type_in_func(func, name, module) {
                return Some(ty_name);
            }
        }
    }

    let update_keys: Vec<&str> = updates.iter().map(|(k, _)| k.as_str()).collect();
    let mut candidate_records = Vec::new();
    for ty_def in &module.types {
        if let TypeDef::Record { name, fields, .. } = ty_def {
            if update_keys
                .iter()
                .all(|k| fields.iter().any(|f| &f.name == k))
            {
                candidate_records.push(name.clone());
            }
        }
    }

    if candidate_records.len() == 1 {
        return Some(candidate_records.remove(0));
    }

    if let Expr::Ident(name) = base {
        for func in &module.functions {
            if func.is_ghost {
                continue;
            }
            if current_func.is_some_and(|cf| std::ptr::eq(cf, func)) {
                continue;
            }
            if let Some(ty_name) = find_var_record_type_in_func(func, name, module) {
                return Some(ty_name);
            }
        }
    }

    let all_records: Vec<String> = module
        .types
        .iter()
        .filter_map(|t| match t {
            TypeDef::Record { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect();
    if all_records.len() == 1 {
        return Some(all_records[0].clone());
    }

    None
}

fn find_type_in_block(expr: &Expr, target_var: &str) -> Option<String> {
    match expr {
        Expr::Let { name, value } => {
            if name == target_var {
                if let Expr::RecordInit {
                    ty_name: Some(ref ty),
                    ..
                } = **value
                {
                    return Some(ty.clone());
                }
            }
            find_type_in_block(value, target_var)
        }
        Expr::Block { statements, tail } => {
            for stmt in statements {
                if let Some(found) = find_type_in_block(stmt, target_var) {
                    return Some(found);
                }
            }
            if let Some(tail_expr) = tail {
                find_type_in_block(tail_expr, target_var)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn resolve_variant_field_types(
    resolved_enum: Option<&str>,
    variant_name: &str,
    arity: usize,
    target_ty: Option<&Type>,
    module: &Module,
) -> Vec<Option<Type>> {
    if let Some(en) = resolved_enum {
        for ty_def in &module.types {
            if let TypeDef::Enum { name, variants } = ty_def {
                if name == en {
                    if let Some(variant) = variants
                        .iter()
                        .find(|v| v.name == variant_name && v.fields.len() == arity)
                    {
                        return variant.fields.iter().map(|f| Some(f.ty.clone())).collect();
                    }
                }
            }
        }
    }
    if arity == 1 {
        if let Some(ty) = target_ty {
            if variant_name == "Some" {
                if let Some(inner) = ty.as_option_inner() {
                    return vec![Some(inner)];
                }
            }
            if let Some((ok_ty, err_ty)) = ty.as_result_parts() {
                match variant_name {
                    "Ok" => return vec![Some(ok_ty)],
                    "Err" => return vec![Some(err_ty)],
                    _ => {}
                }
            }
        }
    }
    vec![None; arity]
}

fn transpile_pattern_with_type(
    pattern: &Pattern,
    target_ty: Option<&Type>,
    module: &Module,
) -> String {
    match pattern {
        Pattern::Wildcard => "_".into(),
        Pattern::Literal(lit) => transpile_literal(lit),
        Pattern::Ident(name) => {
            if let Some(Type::Custom(ty_str)) = target_ty {
                let ty_str = ty_str.trim();
                for ty_def in &module.types {
                    if let TypeDef::Enum {
                        name: enum_name,
                        variants,
                    } = ty_def
                    {
                        if enum_name == ty_str
                            && variants
                                .iter()
                                .any(|v| v.name == *name && v.fields.is_empty())
                        {
                            return format!("{enum_name}::{name}");
                        }
                    }
                }
            }
            name.clone()
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let resolved_enum = enum_name.as_deref().or_else(|| {
                let Some(Type::Custom(ty_str)) = target_ty else {
                    return None;
                };
                let ty_str = ty_str.trim();
                module.types.iter().find_map(|ty_def| match ty_def {
                    TypeDef::Enum { name, variants }
                        if name == ty_str
                            && variants.iter().any(|v| {
                                v.name == *variant_name && v.fields.len() == fields.len()
                            }) =>
                    {
                        Some(name.as_str())
                    }
                    _ => None,
                })
            });
            let prefix = match resolved_enum {
                Some(e) => format!("{e}::{variant_name}"),
                None => variant_name.clone(),
            };
            if fields.is_empty() {
                prefix
            } else {
                let field_tys = resolve_variant_field_types(
                    resolved_enum,
                    variant_name,
                    fields.len(),
                    target_ty,
                    module,
                );
                let fields_str = fields
                    .iter()
                    .enumerate()
                    .map(|(i, sub)| {
                        let sub_ty = field_tys.get(i).and_then(|t| t.as_ref());
                        transpile_pattern_with_type(sub, sub_ty, module)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{prefix}({fields_str})")
            }
        }
    }
}

fn transpile_literal(literal: &Literal) -> String {
    match literal {
        Literal::Int(value) => value.to_string(),
        Literal::Float(value) => format!("{value:?}"),
        Literal::Decimal(value) => format!("{value}_i64"),
        Literal::Bool(value) => value.to_string(),
        Literal::String(value) => format!("String::from({value:?})"),
        Literal::Unit => "()".into(),
    }
}

fn binary_operator(operator: &BinaryOperator) -> &'static str {
    match operator {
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
        BinaryOperator::Is => "==",
        BinaryOperator::And => "&&",
        BinaryOperator::Or => "||",
        BinaryOperator::Implies => "=>",
    }
}
