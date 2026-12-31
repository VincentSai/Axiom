//! Strict static type checker for Axiom AST.

use std::collections::{HashMap, HashSet};

use axiom_ast::{
    expr_contains_hole, split_generic_args, types_compatible_with_wildcards, unify_inferred_types,
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, UnaryOperator,
};

#[derive(Debug, Clone, PartialEq)]
pub struct TypeError {
    pub function_name: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleContext {
    pub records: HashMap<String, HashMap<String, Type>>,
    pub records_with_invariants: HashSet<String>,
    pub enums: HashMap<String, HashMap<String, Vec<Type>>>,
    pub functions: HashMap<String, (Vec<Type>, Type)>,
    pub ghost_functions: HashSet<String>,
    pub effects: HashMap<String, HashMap<String, (Vec<Type>, Type)>>,
}

impl ModuleContext {
    pub fn from_module(module: &Module) -> Self {
        let mut ctx = ModuleContext::default();
        let mut inv_records = HashSet::new();
        for ty_def in &module.types {
            match ty_def {
                TypeDef::Record {
                    name,
                    fields,
                    invariants,
                } => {
                    let mut field_map = HashMap::new();
                    for f in fields {
                        field_map.insert(f.name.clone(), f.ty.clone());
                    }
                    ctx.records.insert(name.clone(), field_map);
                    if !invariants.is_empty() {
                        inv_records.insert(name.clone());
                    }
                }
                TypeDef::Enum { name, variants } => {
                    let mut var_map = HashMap::new();
                    for v in variants {
                        let f_types = v.fields.iter().map(|f| f.ty.clone()).collect();
                        var_map.insert(v.name.clone(), f_types);
                    }
                    ctx.enums.insert(name.clone(), var_map);
                }
            }
        }
        // Propagate invariant presence transitively to enclosing records (cycle-safe fixed point).
        loop {
            let mut changed = false;
            for (rec_name, fields) in &ctx.records {
                if inv_records.contains(rec_name) {
                    continue;
                }
                if fields
                    .values()
                    .any(|fty| matches!(fty, Type::Custom(inner) if inv_records.contains(inner)))
                {
                    inv_records.insert(rec_name.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        ctx.records_with_invariants = inv_records;
        for eff in &module.effects {
            let mut op_map = HashMap::new();
            for op in &eff.operations {
                let param_types = op.params.iter().map(|p| p.ty.clone()).collect();
                op_map.insert(op.name.clone(), (param_types, op.return_type.clone()));
            }
            ctx.effects.insert(eff.name.clone(), op_map);
        }
        for func in &module.functions {
            let param_types = func.params.iter().map(|p| p.ty.clone()).collect();
            ctx.functions
                .insert(func.name.clone(), (param_types, func.return_type.clone()));
            if func.is_ghost {
                ctx.ghost_functions.insert(func.name.clone());
            }
        }
        ctx
    }

    pub fn type_has_invariants(&self, ty: &Type) -> bool {
        let mut visiting = HashSet::new();
        self.type_has_invariants_inner(ty, &mut visiting)
    }

    fn type_has_invariants_inner(&self, ty: &Type, visiting: &mut HashSet<String>) -> bool {
        if let Some(inner) = ty.as_option_inner() {
            return self.type_has_invariants_inner(&inner, visiting);
        }
        if let Some((ok, err)) = ty.as_result_parts() {
            return self.type_has_invariants_inner(&ok, visiting)
                || self.type_has_invariants_inner(&err, visiting);
        }
        if let Some(inner) = ty.as_list_inner() {
            return self.type_has_invariants_inner(&inner, visiting);
        }
        let Type::Custom(type_name) = ty else {
            return false;
        };
        if !visiting.insert(type_name.clone()) {
            return false;
        }
        let found = if self.records_with_invariants.contains(type_name) {
            true
        } else if let Some(fields) = self.records.get(type_name) {
            fields
                .values()
                .any(|f| self.type_has_invariants_inner(f, visiting))
        } else if let Some(variants) = self.enums.get(type_name) {
            variants.values().any(|ftys| {
                ftys.iter()
                    .any(|f| self.type_has_invariants_inner(f, visiting))
            })
        } else {
            false
        };
        visiting.remove(type_name);
        found
    }

    pub fn function_has_invariants(&self, func: &FunctionDecl) -> bool {
        self.type_has_invariants(&func.return_type)
            || func.params.iter().any(|p| self.type_has_invariants(&p.ty))
    }
}

fn validate_unique_params(
    params: &[axiom_ast::FunctionParam],
    owner_name: &str,
    owner_desc: &str,
) -> Result<(), TypeError> {
    let mut seen = HashSet::new();
    for param in params {
        if !seen.insert(param.name.as_str()) {
            return Err(TypeError {
                function_name: owner_name.to_string(),
                message: format!("duplicate parameter `{}` in {}", param.name, owner_desc),
            });
        }
    }
    Ok(())
}

fn check_no_unresolved_qualified_type(
    ty: &Type,
    owner_name: &str,
    context: &str,
) -> Result<(), TypeError> {
    if let Type::Custom(raw) = ty {
        check_no_unresolved_qualified_type_str(raw, owner_name, context)?;
    }
    Ok(())
}

fn validate_generic_type_arities(
    ty: &Type,
    owner_name: &str,
    context: &str,
) -> Result<(), TypeError> {
    let Type::Custom(raw) = ty else {
        return Ok(());
    };
    let s = raw.trim();
    if let Some((base, args)) = split_generic_args(s) {
        match base {
            "Option" if args.len() != 1 => {
                return Err(TypeError {
                    function_name: owner_name.to_string(),
                    message: format!(
                        "generic type `Option` expects 1 type argument, got {} in {context}",
                        args.len()
                    ),
                });
            }
            "Result" if args.len() != 2 => {
                return Err(TypeError {
                    function_name: owner_name.to_string(),
                    message: format!(
                        "generic type `Result` expects 2 type arguments, got {} in {context}",
                        args.len()
                    ),
                });
            }
            "List" if args.len() != 1 => {
                return Err(TypeError {
                    function_name: owner_name.to_string(),
                    message: format!(
                        "generic type `List` expects 1 type argument, got {} in {context}",
                        args.len()
                    ),
                });
            }
            _ => {}
        }
        for arg in &args {
            validate_generic_type_arities(arg, owner_name, context)?;
        }
        return Ok(());
    }
    if s == "Option" || s.starts_with("Option<") {
        return Err(TypeError {
            function_name: owner_name.to_string(),
            message: format!(
                "generic type `Option` expects 1 type argument in {context} (got `{s}`)"
            ),
        });
    }
    if s == "Result" || s.starts_with("Result<") {
        return Err(TypeError {
            function_name: owner_name.to_string(),
            message: format!(
                "generic type `Result` expects 2 type arguments in {context} (got `{s}`)"
            ),
        });
    }
    if s == "List" || s.starts_with("List<") {
        return Err(TypeError {
            function_name: owner_name.to_string(),
            message: format!(
                "generic type `List` expects 1 type argument in {context} (got `{s}`)"
            ),
        });
    }
    Ok(())
}

fn check_no_unresolved_qualified_type_str(
    raw: &str,
    owner_name: &str,
    context: &str,
) -> Result<(), TypeError> {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.find('<'), trimmed.rfind('>')) {
        let base = trimmed[..lt].trim();
        if base.contains('.') {
            return Err(TypeError {
                function_name: owner_name.to_string(),
                message: format!("unresolved qualified type `{base}` in {context}"),
            });
        }
        let inner = &trimmed[lt + 1..gt];
        let mut depth = 0usize;
        let mut start = 0usize;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    check_no_unresolved_qualified_type_str(
                        &inner[start..idx],
                        owner_name,
                        context,
                    )?;
                    start = idx + 1;
                }
                _ => {}
            }
        }
        check_no_unresolved_qualified_type_str(&inner[start..], owner_name, context)?;
        return Ok(());
    }
    if trimmed.contains('.') {
        return Err(TypeError {
            function_name: owner_name.to_string(),
            message: format!("unresolved qualified type `{trimmed}` in {context}"),
        });
    }
    Ok(())
}

fn validate_module_declarations(module: &Module) -> Result<(), TypeError> {
    let mut type_names = HashSet::new();
    for ty_def in &module.types {
        match ty_def {
            TypeDef::Record { name, fields, .. } => {
                if !type_names.insert(name.as_str()) {
                    return Err(TypeError {
                        function_name: name.clone(),
                        message: format!("duplicate type declaration `{name}`"),
                    });
                }
                let mut field_names = HashSet::new();
                for field in fields {
                    if !field_names.insert(field.name.as_str()) {
                        return Err(TypeError {
                            function_name: name.clone(),
                            message: format!("duplicate field `{}` in record `{name}`", field.name),
                        });
                    }
                    let field_ctx = format!("record `{name}` field `{}`", field.name);
                    check_no_unresolved_qualified_type(&field.ty, name, &field_ctx)?;
                    validate_generic_type_arities(&field.ty, name, &field_ctx)?;
                }
            }
            TypeDef::Enum { name, variants } => {
                if !type_names.insert(name.as_str()) {
                    return Err(TypeError {
                        function_name: name.clone(),
                        message: format!("duplicate type declaration `{name}`"),
                    });
                }
                let mut variant_names = HashSet::new();
                for variant in variants {
                    if !variant_names.insert(variant.name.as_str()) {
                        return Err(TypeError {
                            function_name: name.clone(),
                            message: format!(
                                "duplicate variant `{}` in enum `{name}`",
                                variant.name
                            ),
                        });
                    }
                    for field in &variant.fields {
                        let field_ctx =
                            format!("enum `{name}.{}` field `{}`", variant.name, field.name);
                        check_no_unresolved_qualified_type(&field.ty, name, &field_ctx)?;
                        validate_generic_type_arities(&field.ty, name, &field_ctx)?;
                    }
                }
            }
        }
    }

    let mut effect_names = HashSet::new();
    for eff in &module.effects {
        if !effect_names.insert(eff.name.as_str()) {
            return Err(TypeError {
                function_name: eff.name.clone(),
                message: format!("duplicate effect declaration `{}`", eff.name),
            });
        }
        let mut op_names = HashSet::new();
        for op in &eff.operations {
            if !op_names.insert(op.name.as_str()) {
                return Err(TypeError {
                    function_name: eff.name.clone(),
                    message: format!("duplicate operation `{}` in effect `{}`", op.name, eff.name),
                });
            }
            validate_unique_params(
                &op.params,
                &eff.name,
                &format!("effect operation `{}.{}`", eff.name, op.name),
            )?;
            for param in &op.params {
                let param_ctx = format!(
                    "effect operation `{}.{}` parameter `{}`",
                    eff.name, op.name, param.name
                );
                check_no_unresolved_qualified_type(&param.ty, &eff.name, &param_ctx)?;
                validate_generic_type_arities(&param.ty, &eff.name, &param_ctx)?;
            }
            let ret_ctx = format!("effect operation `{}.{}` return type", eff.name, op.name);
            check_no_unresolved_qualified_type(&op.return_type, &eff.name, &ret_ctx)?;
            validate_generic_type_arities(&op.return_type, &eff.name, &ret_ctx)?;
        }
    }

    let mut func_names = HashSet::new();
    for func in &module.functions {
        if !func_names.insert(func.name.as_str()) {
            return Err(TypeError {
                function_name: func.name.clone(),
                message: format!("duplicate function declaration `{}`", func.name),
            });
        }
        validate_unique_params(
            &func.params,
            &func.name,
            &format!("function `{}`", func.name),
        )?;
        for param in &func.params {
            let param_ctx = format!("function `{}` parameter `{}`", func.name, param.name);
            check_no_unresolved_qualified_type(&param.ty, &func.name, &param_ctx)?;
            validate_generic_type_arities(&param.ty, &func.name, &param_ctx)?;
        }
        let ret_ctx = format!("function `{}` return type", func.name);
        check_no_unresolved_qualified_type(&func.return_type, &func.name, &ret_ctx)?;
        validate_generic_type_arities(&func.return_type, &func.name, &ret_ctx)?;
    }

    Ok(())
}

pub fn validate_module_declarations_and_invariants(
    module: &Module,
) -> Result<ModuleContext, TypeError> {
    validate_module_declarations(module)?;
    let ctx = ModuleContext::from_module(module);
    for ty_def in &module.types {
        if let TypeDef::Record {
            name,
            fields,
            invariants,
        } = ty_def
        {
            let mut inv_base_env = HashMap::new();
            inv_base_env.insert("self".to_string(), Type::Custom(name.clone()));
            for field in fields {
                inv_base_env.insert(field.name.clone(), field.ty.clone());
            }
            for (i, inv) in invariants.iter().enumerate() {
                let mut inv_env = inv_base_env.clone();
                match infer_expr_type_with_expected(
                    inv,
                    &mut inv_env,
                    &ctx,
                    true,
                    Some(&Type::Bool),
                ) {
                    Ok(ty) => {
                        if ty != Type::Bool {
                            return Err(TypeError {
                                function_name: name.clone(),
                                message: format!(
                                    "`invariant` clause #{} on record `{}` must evaluate to Bool, got `{:?}`",
                                    i + 1,
                                    name,
                                    ty
                                ),
                            });
                        }
                    }
                    Err(err_msg) => {
                        return Err(TypeError {
                            function_name: name.clone(),
                            message: format!(
                                "type error in `invariant` clause #{} on record `{}`: {}",
                                i + 1,
                                name,
                                err_msg
                            ),
                        });
                    }
                }
            }
        }
    }
    Ok(ctx)
}

pub fn check_module_types(module: &Module) -> Result<(), TypeError> {
    check_typed_module(&axiom_ast::TypedModule::resolve(module))
}

pub fn check_typed_module(typed: &axiom_ast::TypedModule) -> Result<(), TypeError> {
    let module = typed.module();
    let ctx = validate_module_declarations_and_invariants(module)?;
    for func in &module.functions {
        check_typed_function(func, &ctx, Some(typed))?;
    }
    Ok(())
}

pub fn check_module_types_skip_holes(module: &Module) -> Result<(), TypeError> {
    let ctx = validate_module_declarations_and_invariants(module)?;
    for func in &module.functions {
        if expr_contains_hole(&func.body) {
            continue;
        }
        check_function_types_with_ctx(func, &ctx)?;
    }
    Ok(())
}

pub fn check_function_types(func: &FunctionDecl) -> Result<(), TypeError> {
    let ctx = ModuleContext::default();
    check_function_types_with_ctx(func, &ctx)
}

pub fn check_function_types_with_ctx(
    func: &FunctionDecl,
    ctx: &ModuleContext,
) -> Result<(), TypeError> {
    check_typed_function(func, ctx, None)
}

pub(crate) fn check_typed_function(
    func: &FunctionDecl,
    ctx: &ModuleContext,
    typed: Option<&axiom_ast::TypedModule>,
) -> Result<(), TypeError> {
    validate_unique_params(
        &func.params,
        &func.name,
        &format!("function `{}`", func.name),
    )?;

    let has_invariants = ctx.function_has_invariants(func);
    if (func.has_contracts() || has_invariants) && func.contains_raw() {
        let message = if func.has_contracts() {
            format!(
                "Expr::Raw is forbidden in contracted functions to ensure formal verification integrity: `{}`",
                func.name
            )
        } else {
            format!(
                "Expr::Raw is forbidden in invariant-bearing functions to ensure formal verification integrity: `{}`",
                func.name
            )
        };
        return Err(TypeError {
            function_name: func.name.clone(),
            message,
        });
    }

    let mut env = HashMap::new();
    for p in &func.params {
        env.insert(p.name.clone(), p.ty.clone());
    }

    // 1. Verify requires contracts evaluate to Bool
    for (i, req) in func.requires.iter().enumerate() {
        let mut req_env = env.clone();
        match infer_expr_type_with_expected(req, &mut req_env, ctx, true, Some(&Type::Bool)) {
            Ok(ty) => {
                if ty != Type::Bool {
                    return Err(TypeError {
                        function_name: func.name.clone(),
                        message: format!(
                            "`requires` clause #{} must evaluate to Bool, got `{:?}`",
                            i + 1,
                            ty
                        ),
                    });
                }
            }
            Err(err_msg) => {
                return Err(TypeError {
                    function_name: func.name.clone(),
                    message: format!("type error in `requires` clause #{}: {}", i + 1, err_msg),
                });
            }
        }
    }

    // 2. Verify ensures contracts evaluate to Bool (with `result` in scope)
    for (i, ens) in func.ensures.iter().enumerate() {
        let mut ens_env = env.clone();
        ens_env.insert("result".to_string(), func.return_type.clone());
        match infer_expr_type_with_expected(ens, &mut ens_env, ctx, true, Some(&Type::Bool)) {
            Ok(ty) => {
                if ty != Type::Bool {
                    return Err(TypeError {
                        function_name: func.name.clone(),
                        message: format!(
                            "`ensures` clause #{} must evaluate to Bool, got `{:?}`",
                            i + 1,
                            ty
                        ),
                    });
                }
            }
            Err(err_msg) => {
                return Err(TypeError {
                    function_name: func.name.clone(),
                    message: format!("type error in `ensures` clause #{}: {}", i + 1, err_msg),
                });
            }
        }
    }

    // 3. Verify function body evaluates to declared return type
    if matches!(func.body, Expr::Raw(_)) {
        // Non-contracted legacy functions with raw body are accepted without formal guarantee
        return Ok(());
    }

    match typed
        .and_then(|t| t.resolved_type(&func.body))
        .map(Ok)
        .unwrap_or_else(|| {
            infer_expr_type_with_expected(
                &func.body,
                &mut env,
                ctx,
                func.is_ghost,
                Some(&func.return_type),
            )
        }) {
        Ok(inferred) => {
            if !is_type_compatible(&func.return_type, &inferred) {
                return Err(TypeError {
                    function_name: func.name.clone(),
                    message: format!(
                        "Function `{}` declared return type `{:?}`, but body evaluates to `{:?}`",
                        func.name, func.return_type, inferred
                    ),
                });
            }
        }
        Err(err_msg) => {
            return Err(TypeError {
                function_name: func.name.clone(),
                message: format!("Type error in function `{}`: {}", func.name, err_msg),
            });
        }
    }

    Ok(())
}

pub use axiom_ast::expr_contains_raw;

fn type_contains_wildcard(ty: &Type) -> bool {
    if ty.is_wildcard() {
        return true;
    }
    if let Some(inner) = ty.as_option_inner() {
        return type_contains_wildcard(&inner);
    }
    if let Some((ok, err)) = ty.as_result_parts() {
        return type_contains_wildcard(&ok) || type_contains_wildcard(&err);
    }
    if let Some(inner) = ty.as_list_inner() {
        return type_contains_wildcard(&inner);
    }
    false
}

fn expr_may_produce_wildcard(expr: &Expr) -> bool {
    match expr {
        Expr::ListLit(elems) => elems.is_empty() || elems.iter().any(expr_may_produce_wildcard),
        Expr::Ident(name) => name == "None",
        Expr::FieldAccess { target, field } => {
            field == "None" && matches!(target.as_ref(), Expr::Ident(en) if en == "Option")
        }
        Expr::Call { callee, args } => {
            let is_res_or_opt = match callee.as_ref() {
                Expr::Ident(name) => matches!(name.as_str(), "Ok" | "Err" | "Some"),
                Expr::FieldAccess { target, field } => matches!(
                    target.as_ref(),
                    Expr::Ident(en)
                        if (en == "Result" && matches!(field.as_str(), "Ok" | "Err"))
                            || (en == "Option" && field == "Some")
                ),
                _ => false,
            };
            is_res_or_opt || args.iter().any(expr_may_produce_wildcard)
        }
        Expr::Block { .. } | Expr::Match { .. } => true,
        _ => false,
    }
}

fn pattern_binds_ident(pattern: &Pattern, name: &str) -> bool {
    match pattern {
        Pattern::Ident(id) => id == name,
        Pattern::Variant { fields, .. } => fields.iter().any(|f| pattern_binds_ident(f, name)),
        Pattern::Wildcard | Pattern::Literal(_) => false,
    }
}

fn infer_best_effort(
    expr: &Expr,
    env: &HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
) -> Option<Type> {
    let mut tmp = env.clone();
    infer_expr_type_with_expected(expr, &mut tmp, ctx, allow_ghost, None).ok()
}

#[allow(clippy::too_many_arguments)]
fn collect_ident_constraints_in_block(
    name: &str,
    stmts: &[Expr],
    tail: Option<&Expr>,
    expected_ty: Option<&Type>,
    env: &HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
    out: &mut Vec<Type>,
) {
    let mut local_env = env.clone();
    for (i, stmt) in stmts.iter().enumerate() {
        if let Expr::Let { name: lhs, value } = stmt {
            if let Expr::Ident(id) = value.as_ref() {
                if id == name {
                    collect_ident_constraints_in_block(
                        lhs,
                        &stmts[i + 1..],
                        tail,
                        expected_ty,
                        &local_env,
                        ctx,
                        allow_ghost,
                        out,
                    );
                }
            } else {
                collect_ident_constraints_in_expr(
                    name,
                    value,
                    None,
                    &local_env,
                    ctx,
                    allow_ghost,
                    out,
                );
            }
            if lhs == name {
                return;
            }
            if let Some(v_ty) = infer_best_effort(value, &local_env, ctx, allow_ghost) {
                local_env.insert(lhs.clone(), v_ty);
            }
        } else {
            collect_ident_constraints_in_expr(name, stmt, None, &local_env, ctx, allow_ghost, out);
        }
    }
    if let Some(t) = tail {
        collect_ident_constraints_in_expr(name, t, expected_ty, &local_env, ctx, allow_ghost, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_ident_constraints_in_expr(
    name: &str,
    expr: &Expr,
    expected_ty: Option<&Type>,
    env: &HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
    out: &mut Vec<Type>,
) {
    match expr {
        Expr::Ident(id) if id == name => {
            if let Some(exp) = expected_ty {
                out.push(exp.clone());
            }
        }
        Expr::Block { statements, tail } => {
            collect_ident_constraints_in_block(
                name,
                statements,
                tail.as_deref(),
                expected_ty,
                env,
                ctx,
                allow_ghost,
                out,
            );
        }
        Expr::Match { target, arms } => {
            collect_ident_constraints_in_expr(name, target, None, env, ctx, allow_ghost, out);
            for arm in arms {
                if !pattern_binds_ident(&arm.pattern, name) {
                    collect_ident_constraints_in_expr(
                        name,
                        &arm.body,
                        expected_ty,
                        env,
                        ctx,
                        allow_ghost,
                        out,
                    );
                }
            }
        }
        Expr::Call { callee, args } => {
            if let Expr::Ident(callee_name) = callee.as_ref() {
                if !env.contains_key(callee_name) {
                    if let Some((param_tys, _)) = ctx.functions.get(callee_name) {
                        for (arg, param_ty) in args.iter().zip(param_tys) {
                            collect_ident_constraints_in_expr(
                                name,
                                arg,
                                Some(param_ty),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                        }
                        return;
                    }
                    for variants in ctx.enums.values() {
                        if let Some(field_tys) = variants.get(callee_name) {
                            for (arg, field_ty) in args.iter().zip(field_tys) {
                                collect_ident_constraints_in_expr(
                                    name,
                                    arg,
                                    Some(field_ty),
                                    env,
                                    ctx,
                                    allow_ghost,
                                    out,
                                );
                            }
                            return;
                        }
                    }
                    match (callee_name.as_str(), args.as_slice()) {
                        ("Some", [arg]) => {
                            let inner = expected_ty.and_then(Type::as_option_inner);
                            collect_ident_constraints_in_expr(
                                name,
                                arg,
                                inner.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        ("Ok", [arg]) => {
                            let ok_ty = expected_ty
                                .and_then(Type::as_result_parts)
                                .map(|(ok, _)| ok);
                            collect_ident_constraints_in_expr(
                                name,
                                arg,
                                ok_ty.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        ("Err", [arg]) => {
                            let err_ty = expected_ty
                                .and_then(Type::as_result_parts)
                                .map(|(_, err)| err);
                            collect_ident_constraints_in_expr(
                                name,
                                arg,
                                err_ty.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        ("push", [xs, val]) => {
                            let xs_exp = expected_ty
                                .filter(|t| t.as_list_inner().is_some())
                                .cloned()
                                .or_else(|| {
                                    infer_best_effort(val, env, ctx, allow_ghost)
                                        .map(Type::make_list)
                                });
                            let val_exp = expected_ty.and_then(Type::as_list_inner).or_else(|| {
                                infer_best_effort(xs, env, ctx, allow_ghost)
                                    .and_then(|t| t.as_list_inner())
                            });
                            collect_ident_constraints_in_expr(
                                name,
                                xs,
                                xs_exp.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            collect_ident_constraints_in_expr(
                                name,
                                val,
                                val_exp.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        ("concat", [xs, ys]) => {
                            let xs_exp = expected_ty
                                .filter(|t| t.as_list_inner().is_some())
                                .cloned()
                                .or_else(|| {
                                    infer_best_effort(ys, env, ctx, allow_ghost)
                                        .filter(|t| t.as_list_inner().is_some())
                                });
                            let ys_exp = expected_ty
                                .filter(|t| t.as_list_inner().is_some())
                                .cloned()
                                .or_else(|| {
                                    infer_best_effort(xs, env, ctx, allow_ghost)
                                        .filter(|t| t.as_list_inner().is_some())
                                });
                            collect_ident_constraints_in_expr(
                                name,
                                xs,
                                xs_exp.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            collect_ident_constraints_in_expr(
                                name,
                                ys,
                                ys_exp.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        ("mul_div_floor", [a, b, c]) => {
                            let a_exp = expected_ty
                                .filter(|t| matches!(t, Type::Int | Type::Decimal))
                                .cloned();
                            collect_ident_constraints_in_expr(
                                name,
                                a,
                                a_exp.as_ref(),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            collect_ident_constraints_in_expr(
                                name,
                                b,
                                Some(&Type::Int),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            collect_ident_constraints_in_expr(
                                name,
                                c,
                                Some(&Type::Int),
                                env,
                                ctx,
                                allow_ghost,
                                out,
                            );
                            return;
                        }
                        _ => {}
                    }
                }
            } else if let Expr::FieldAccess { target, field } = callee.as_ref() {
                if let Expr::Ident(target_name) = target.as_ref() {
                    if !env.contains_key(target_name) {
                        if let Some(variants) = ctx.enums.get(target_name) {
                            if let Some(field_tys) = variants.get(field) {
                                for (arg, field_ty) in args.iter().zip(field_tys) {
                                    collect_ident_constraints_in_expr(
                                        name,
                                        arg,
                                        Some(field_ty),
                                        env,
                                        ctx,
                                        allow_ghost,
                                        out,
                                    );
                                }
                                return;
                            }
                        } else if let Some(ops) = ctx.effects.get(target_name) {
                            if let Some((param_tys, _)) = ops.get(field) {
                                for (arg, param_ty) in args.iter().zip(param_tys) {
                                    collect_ident_constraints_in_expr(
                                        name,
                                        arg,
                                        Some(param_ty),
                                        env,
                                        ctx,
                                        allow_ghost,
                                        out,
                                    );
                                }
                                return;
                            }
                        } else if args.len() == 1 {
                            match (target_name.as_str(), field.as_str()) {
                                ("Option", "Some") => {
                                    let inner = expected_ty.and_then(Type::as_option_inner);
                                    collect_ident_constraints_in_expr(
                                        name,
                                        &args[0],
                                        inner.as_ref(),
                                        env,
                                        ctx,
                                        allow_ghost,
                                        out,
                                    );
                                    return;
                                }
                                ("Result", "Ok") => {
                                    let ok_ty = expected_ty
                                        .and_then(Type::as_result_parts)
                                        .map(|(ok, _)| ok);
                                    collect_ident_constraints_in_expr(
                                        name,
                                        &args[0],
                                        ok_ty.as_ref(),
                                        env,
                                        ctx,
                                        allow_ghost,
                                        out,
                                    );
                                    return;
                                }
                                ("Result", "Err") => {
                                    let err_ty = expected_ty
                                        .and_then(Type::as_result_parts)
                                        .map(|(_, err)| err);
                                    collect_ident_constraints_in_expr(
                                        name,
                                        &args[0],
                                        err_ty.as_ref(),
                                        env,
                                        ctx,
                                        allow_ghost,
                                        out,
                                    );
                                    return;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            collect_ident_constraints_in_expr(name, callee, None, env, ctx, allow_ghost, out);
            for arg in args {
                collect_ident_constraints_in_expr(name, arg, None, env, ctx, allow_ghost, out);
            }
        }
        Expr::BinaryOp { left, op, right } => {
            if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                let lt = infer_best_effort(left, env, ctx, allow_ghost);
                let rt = infer_best_effort(right, env, ctx, allow_ghost);
                collect_ident_constraints_in_expr(
                    name,
                    left,
                    rt.as_ref(),
                    env,
                    ctx,
                    allow_ghost,
                    out,
                );
                collect_ident_constraints_in_expr(
                    name,
                    right,
                    lt.as_ref(),
                    env,
                    ctx,
                    allow_ghost,
                    out,
                );
            } else {
                collect_ident_constraints_in_expr(name, left, None, env, ctx, allow_ghost, out);
                collect_ident_constraints_in_expr(name, right, None, env, ctx, allow_ghost, out);
            }
        }
        Expr::UnaryOp { operand, .. } => {
            collect_ident_constraints_in_expr(name, operand, None, env, ctx, allow_ghost, out);
        }
        Expr::FieldAccess { target, .. } => {
            collect_ident_constraints_in_expr(name, target, None, env, ctx, allow_ghost, out);
        }
        Expr::ListLit(elems) => {
            let elem_exp = expected_ty.and_then(Type::as_list_inner);
            for elem in elems {
                collect_ident_constraints_in_expr(
                    name,
                    elem,
                    elem_exp.as_ref(),
                    env,
                    ctx,
                    allow_ghost,
                    out,
                );
            }
        }
        Expr::Index { target, index } => {
            collect_ident_constraints_in_expr(name, target, None, env, ctx, allow_ghost, out);
            collect_ident_constraints_in_expr(
                name,
                index,
                Some(&Type::Int),
                env,
                ctx,
                allow_ghost,
                out,
            );
        }
        Expr::RecordInit { ty_name, fields } => {
            let rec_fields = ty_name.as_ref().and_then(|rn| ctx.records.get(rn));
            for (f_name, f_val) in fields {
                let f_exp = rec_fields.and_then(|fs| fs.get(f_name));
                collect_ident_constraints_in_expr(name, f_val, f_exp, env, ctx, allow_ghost, out);
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let base_exp = ty_name.as_ref().map(|n| Type::Custom(n.clone()));
            collect_ident_constraints_in_expr(
                name,
                base,
                base_exp.as_ref(),
                env,
                ctx,
                allow_ghost,
                out,
            );
            let rec_fields =
                match base_exp.or_else(|| infer_best_effort(base, env, ctx, allow_ghost)) {
                    Some(Type::Custom(ref rn)) => ctx.records.get(rn),
                    _ => None,
                };
            for (f_name, f_val) in updates {
                let f_exp = rec_fields.and_then(|fs| fs.get(f_name));
                collect_ident_constraints_in_expr(name, f_val, f_exp, env, ctx, allow_ghost, out);
            }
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
            collect_ident_constraints_in_expr(
                name,
                start,
                Some(&Type::Int),
                env,
                ctx,
                allow_ghost,
                out,
            );
            collect_ident_constraints_in_expr(
                name,
                end,
                Some(&Type::Int),
                env,
                ctx,
                allow_ghost,
                out,
            );
            if var != name {
                collect_ident_constraints_in_expr(
                    name,
                    body,
                    Some(&Type::Bool),
                    env,
                    ctx,
                    allow_ghost,
                    out,
                );
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn infer_let_binding_expected_type(
    name: &str,
    rest: &[Expr],
    tail: Option<&Expr>,
    expected_ty: Option<&Type>,
    env: &HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
) -> Option<Type> {
    let mut constraints = Vec::new();
    collect_ident_constraints_in_block(
        name,
        rest,
        tail,
        expected_ty,
        env,
        ctx,
        allow_ghost,
        &mut constraints,
    );
    let mut resolved: Option<Type> = None;
    for cand in constraints {
        resolved = match resolved {
            None => Some(cand),
            Some(curr) => Some(unify_inferred_types(&curr, &cand)?),
        };
    }
    resolved.filter(|ty| !type_contains_wildcard(ty))
}

fn infer_expr_type_with_mode(
    expr: &Expr,
    env: &mut HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
) -> Result<Type, String> {
    infer_expr_type_with_expected(expr, env, ctx, allow_ghost, None)
}

fn infer_expr_type_with_expected(
    expr: &Expr,
    env: &mut HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
    expected_ty: Option<&Type>,
) -> Result<Type, String> {
    match expr {
        Expr::Literal(Literal::Int(_)) => Ok(Type::Int),
        Expr::Literal(Literal::Float(_)) => Ok(Type::Float),
        Expr::Literal(Literal::Decimal(_)) => Ok(Type::Decimal),
        Expr::Literal(Literal::Bool(_)) => Ok(Type::Bool),
        Expr::Literal(Literal::String(_)) => Ok(Type::String),
        Expr::Literal(Literal::Unit) => Ok(Type::Unit),
        Expr::Ident(name) => {
            if let Some(ty) = env.get(name) {
                return Ok(ty.clone());
            }
            // Check if it corresponds to a user-defined enum unit variant
            for (enum_name, variants) in &ctx.enums {
                if let Some(fields) = variants.get(name) {
                    if fields.is_empty() {
                        return Ok(Type::Custom(enum_name.clone()));
                    }
                }
            }
            if name == "None" {
                if let Some(exp) = expected_ty.filter(|t| t.as_option_inner().is_some()) {
                    Ok(exp.clone())
                } else {
                    Ok(Type::make_option(Type::Custom("_".to_string())))
                }
            } else if name == "Some" || name == "Ok" || name == "Err" {
                Err(format!("constructor `{name}` requires 1 argument"))
            } else {
                Err(format!("undefined variable `{}`", name))
            }
        }
        Expr::Hole(_) => Ok(Type::Unit),
        Expr::Let { name, value } => {
            let ty = infer_expr_type_with_mode(value, env, ctx, allow_ghost)?;
            env.insert(name.clone(), ty.clone());
            Ok(ty)
        }
        Expr::Block { statements, tail } => {
            let mut block_env = env.clone();
            for (i, s) in statements.iter().enumerate() {
                if let Expr::Let { name, value } = s {
                    let hint_ty = if expr_may_produce_wildcard(value) {
                        infer_let_binding_expected_type(
                            name,
                            &statements[i + 1..],
                            tail.as_deref(),
                            expected_ty,
                            &block_env,
                            ctx,
                            allow_ghost,
                        )
                    } else {
                        None
                    };
                    let val_ty = infer_expr_type_with_expected(
                        value,
                        &mut block_env,
                        ctx,
                        allow_ghost,
                        hint_ty.as_ref(),
                    )?;
                    if type_contains_wildcard(&val_ty) {
                        return Err(format!(
                            "cannot infer concrete type for local binding `{name}` (inferred `{}`)",
                            val_ty.format_canonical()
                        ));
                    }
                    block_env.insert(name.clone(), val_ty);
                } else {
                    infer_expr_type_with_expected(s, &mut block_env, ctx, allow_ghost, None)?;
                }
            }
            if let Some(t) = tail {
                infer_expr_type_with_expected(t, &mut block_env, ctx, allow_ghost, expected_ty)
            } else {
                Ok(Type::Unit)
            }
        }
        Expr::UnaryOp { op, operand } => {
            let inner = infer_expr_type_with_mode(operand, env, ctx, allow_ghost)?;
            match op {
                UnaryOperator::Negate => {
                    if is_numeric(&inner) {
                        Ok(inner)
                    } else {
                        Err(format!(
                            "cannot apply unary negation '-' to non-numeric type `{:?}`",
                            inner
                        ))
                    }
                }
                UnaryOperator::Not => {
                    if inner == Type::Bool {
                        Ok(Type::Bool)
                    } else {
                        Err(format!(
                            "cannot apply logical not '!' to non-boolean type `{:?}`",
                            inner
                        ))
                    }
                }
            }
        }
        Expr::BinaryOp { left, op, right } => {
            if *op == BinaryOperator::Is {
                let l = infer_expr_type_with_mode(left, env, ctx, allow_ghost)?;
                let is_variant_match = match right.as_ref() {
                    Expr::Ident(name) => {
                        let name_str = name.as_str();
                        let is_user_enum_variant = if let Type::Custom(enum_name) = &l {
                            ctx.enums
                                .get(enum_name)
                                .is_some_and(|variants| variants.contains_key(name_str))
                        } else {
                            false
                        };
                        if is_user_enum_variant {
                            true
                        } else if name_str == "Ok" || name_str == "Err" {
                            if l.as_result_parts().is_some() {
                                true
                            } else {
                                return Err(format!(
                                    "cannot test variant `{name_str}` with `is` on non-Result type `{l:?}`"
                                ));
                            }
                        } else if name_str == "Some" || name_str == "None" {
                            if l.as_option_inner().is_some() {
                                true
                            } else {
                                return Err(format!(
                                    "cannot test variant `{name_str}` with `is` on non-Option type `{l:?}`"
                                ));
                            }
                        } else if let Type::Custom(enum_name) = &l {
                            if let Some(variants) = ctx.enums.get(enum_name) {
                                variants.contains_key(name_str)
                            } else {
                                ctx.enums.values().any(|vars| vars.contains_key(name_str))
                            }
                        } else {
                            ctx.enums.values().any(|vars| vars.contains_key(name_str))
                        }
                    }
                    Expr::FieldAccess { target, field } => {
                        let field_str = field.as_str();
                        if let Expr::Ident(enum_name) = target.as_ref() {
                            if let Some(variants) = ctx.enums.get(enum_name) {
                                variants.contains_key(field_str)
                            } else if enum_name == "Option"
                                && (field_str == "Some" || field_str == "None")
                            {
                                if l.as_option_inner().is_some() {
                                    true
                                } else {
                                    return Err(format!(
                                        "cannot test variant `Option.{field_str}` with `is` on non-Option type `{l:?}`"
                                    ));
                                }
                            } else if enum_name == "Result"
                                && (field_str == "Ok" || field_str == "Err")
                            {
                                if l.as_result_parts().is_some() {
                                    true
                                } else {
                                    return Err(format!(
                                        "cannot test variant `Result.{field_str}` with `is` on non-Result type `{l:?}`"
                                    ));
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }
                    _ => false,
                };

                if is_variant_match {
                    return Ok(Type::Bool);
                }

                let r = infer_expr_type_with_mode(right, env, ctx, allow_ghost)?;
                if l != r && !is_type_compatible(&l, &r) && !is_type_compatible(&r, &l) {
                    return Err(format!(
                        "cannot compare equality between incompatible types `{:?}` and `{:?}`",
                        l, r
                    ));
                }
                return Ok(Type::Bool);
            }

            let mut l = infer_expr_type_with_mode(left, env, ctx, allow_ghost)?;
            let mut r = infer_expr_type_with_mode(right, env, ctx, allow_ghost)?;

            // Contextual literal refinement for Decimal
            if l == Type::Decimal && matches!(right.as_ref(), Expr::Literal(Literal::Float(_))) {
                r = Type::Decimal;
            } else if r == Type::Decimal
                && matches!(left.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                l = Type::Decimal;
            }

            // Strictly forbid mixing Decimal with Float
            if (l == Type::Decimal && r == Type::Float) || (l == Type::Float && r == Type::Decimal)
            {
                return Err(format!(
                    "cannot operate between incompatible types `{:?}` and `{:?}`: Decimal (fixed-point) cannot be mixed with Float (IEEE-754)",
                    l, r
                ));
            }

            // Strict Decimal/Int discipline: only Multiply and Divide are allowed
            if ((l == Type::Decimal && r == Type::Int) || (l == Type::Int && r == Type::Decimal))
                && !matches!(op, BinaryOperator::Multiply | BinaryOperator::Divide)
            {
                return Err(format!(
                    "cannot apply `{op:?}` between `{l:?}` and `{r:?}`: Decimal and Int may only be mixed with Multiply or Divide"
                ));
            }

            match op {
                BinaryOperator::Add => {
                    if l == Type::String && r == Type::String {
                        return Ok(Type::String);
                    }
                    if !is_numeric(&l) || !is_numeric(&r) {
                        return Err(format!(
                            "cannot apply arithmetic operator to types `{:?}` and `{:?}`",
                            l, r
                        ));
                    }
                    if l == r {
                        Ok(l)
                    } else if l == Type::Decimal || r == Type::Decimal {
                        Ok(Type::Decimal)
                    } else if is_type_compatible(&Type::Float, &l)
                        && is_type_compatible(&Type::Float, &r)
                    {
                        Ok(Type::Float)
                    } else {
                        Ok(l)
                    }
                }
                BinaryOperator::Subtract
                | BinaryOperator::Multiply
                | BinaryOperator::Divide
                | BinaryOperator::Modulo => {
                    if !is_numeric(&l) || !is_numeric(&r) {
                        return Err(format!(
                            "cannot apply arithmetic operator to types `{:?}` and `{:?}`",
                            l, r
                        ));
                    }
                    if l == r {
                        Ok(l)
                    } else if l == Type::Decimal || r == Type::Decimal {
                        Ok(Type::Decimal)
                    } else if is_type_compatible(&Type::Float, &l)
                        && is_type_compatible(&Type::Float, &r)
                    {
                        Ok(Type::Float)
                    } else {
                        Ok(l)
                    }
                }
                BinaryOperator::GreaterThan
                | BinaryOperator::GreaterThanOrEqual
                | BinaryOperator::LessThan
                | BinaryOperator::LessThanOrEqual => {
                    if !is_numeric(&l) || !is_numeric(&r) {
                        return Err(format!(
                            "cannot apply comparison operator to types `{:?}` and `{:?}`",
                            l, r
                        ));
                    }
                    Ok(Type::Bool)
                }
                BinaryOperator::Equal | BinaryOperator::NotEqual => {
                    if l != r && !is_type_compatible(&l, &r) && !is_type_compatible(&r, &l) {
                        return Err(format!(
                            "cannot compare equality between incompatible types `{:?}` and `{:?}`",
                            l, r
                        ));
                    }
                    Ok(Type::Bool)
                }
                BinaryOperator::And | BinaryOperator::Or | BinaryOperator::Implies => {
                    if l != Type::Bool || r != Type::Bool {
                        return Err(format!(
                            "logical operator requires Bool operands, got `{:?}` and `{:?}`",
                            l, r
                        ));
                    }
                    Ok(Type::Bool)
                }
                BinaryOperator::Is => unreachable!(),
            }
        }
        Expr::Match { target, arms } => {
            let target_ty = infer_expr_type_with_mode(target, env, ctx, allow_ghost)?;
            if arms.is_empty() {
                return Err("match expression must have at least one arm".to_string());
            }
            let mut acc_ty: Option<Type> = None;
            for arm in arms {
                let mut arm_env = env.clone();
                bind_pattern_types(&arm.pattern, &target_ty, &mut arm_env, ctx)?;
                let arm_ty = infer_expr_type_with_expected(
                    &arm.body,
                    &mut arm_env,
                    ctx,
                    allow_ghost,
                    expected_ty,
                )?;
                if let Some(ref prev_ty) = acc_ty {
                    match unify_inferred_types(prev_ty, &arm_ty) {
                        Some(unified) => acc_ty = Some(unified),
                        None => {
                            return Err(format!(
                                "match arms return incompatible types `{:?}` and `{:?}`",
                                prev_ty, arm_ty
                            ));
                        }
                    }
                } else {
                    acc_ty = Some(arm_ty);
                }
            }
            check_match_exhaustiveness(&target_ty, arms, ctx)?;
            Ok(acc_ty.unwrap_or(Type::Unit))
        }
        Expr::RecordInit { ty_name, fields } => {
            let mut seen_fields = HashSet::new();
            let mut inferred_fields = Vec::with_capacity(fields.len());
            for (fname, fexpr) in fields {
                if !seen_fields.insert(fname.as_str()) {
                    return Err(match ty_name {
                        Some(name) => {
                            format!("duplicate field `{fname}` in record `{name}` initializer")
                        }
                        None => format!("duplicate field `{fname}` in record initializer"),
                    });
                }
                let fty = infer_expr_type_with_mode(fexpr, env, ctx, allow_ghost)?;
                inferred_fields.push((fname, fty));
            }
            if let Some(ref name) = ty_name {
                let Some(expected_fields) = ctx.records.get(name) else {
                    return Err(format!("unknown record type `{name}`"));
                };
                for (fname, fty) in inferred_fields {
                    if let Some(expected_ty) = expected_fields.get(fname) {
                        if !is_type_compatible(expected_ty, &fty) {
                            return Err(format!(
                                "field `{}` of `{}` expects `{:?}`, got `{:?}`",
                                fname, name, expected_ty, fty
                            ));
                        }
                    } else {
                        return Err(format!("record type `{}` has no field `{}`", name, fname));
                    }
                }
                let mut missing: Vec<&str> = expected_fields
                    .keys()
                    .map(String::as_str)
                    .filter(|k| !seen_fields.contains(k))
                    .collect();
                if !missing.is_empty() {
                    missing.sort_unstable();
                    return Err(format!(
                        "missing required field(s) in record `{name}`: {}",
                        missing.join(", ")
                    ));
                }
                Ok(Type::Custom(name.clone()))
            } else {
                Ok(Type::Unit)
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            if let Some(ref expected_name) = ty_name {
                if !ctx.records.contains_key(expected_name) {
                    if ctx.enums.contains_key(expected_name) {
                        return Err(format!(
                            "type `{expected_name}` in record update is an enum, not a record"
                        ));
                    }
                    return Err(format!(
                        "unknown record type `{expected_name}` in record update"
                    ));
                }
            }
            let mut base_ty = infer_expr_type_with_mode(base, env, ctx, allow_ghost)?;
            let mut seen_updates = HashSet::new();
            let mut update_types = Vec::with_capacity(updates.len());
            for (fname, fexpr) in updates {
                if !seen_updates.insert(fname.as_str()) {
                    return Err(format!("duplicate field `{fname}` in record update"));
                }
                let fty = infer_expr_type_with_mode(fexpr, env, ctx, allow_ghost)?;
                update_types.push((fname, fty));
            }
            if matches!(base.as_ref(), Expr::Hole(_)) {
                if let Some(ref expected_name) = ty_name {
                    base_ty = Type::Custom(expected_name.clone());
                } else {
                    let update_field_names: Vec<&str> =
                        updates.iter().map(|(f, _)| f.as_str()).collect();
                    for (rec_name, rec_fields) in &ctx.records {
                        if update_field_names
                            .iter()
                            .all(|f| rec_fields.contains_key(*f))
                        {
                            base_ty = Type::Custom(rec_name.clone());
                            break;
                        }
                    }
                    if matches!(base_ty, Type::Unit) {
                        return Ok(base_ty);
                    }
                }
            }
            let Type::Custom(ref name) = base_ty else {
                return Err(format!(
                    "cannot perform record update on non-record type `{base_ty:?}`"
                ));
            };
            if let Some(ref expected_name) = ty_name {
                if expected_name != name {
                    return Err(format!(
                        "record update type mismatch: expected `{expected_name}`, got base of type `{name}`"
                    ));
                }
            }
            let Some(expected_fields) = ctx.records.get(name) else {
                return Err(format!("unknown record type `{name}` in record update"));
            };
            for (fname, fty) in update_types {
                if let Some(expected_ty) = expected_fields.get(fname) {
                    if !is_type_compatible(expected_ty, &fty) {
                        return Err(format!(
                            "update field `{}` of `{}` expects `{:?}`, got `{:?}`",
                            fname, name, expected_ty, fty
                        ));
                    }
                } else {
                    return Err(format!("record type `{}` has no field `{}`", name, fname));
                }
            }
            Ok(base_ty)
        }
        Expr::FieldAccess { target, field } => {
            if let Expr::Ident(ref name) = **target {
                if let Some(variants) = ctx.enums.get(name) {
                    if variants.contains_key(field) {
                        return Ok(Type::Custom(name.clone()));
                    }
                }
                if let Some(ops) = ctx.effects.get(name) {
                    if let Some((_, ret_ty)) = ops.get(field) {
                        return Ok(ret_ty.clone());
                    }
                }
                if !env.contains_key(name) {
                    if name == "Option" && field == "None" {
                        if let Some(exp) = expected_ty.filter(|t| t.as_option_inner().is_some()) {
                            return Ok(exp.clone());
                        }
                        return Ok(Type::make_option(Type::Custom("_".to_string())));
                    }
                    if name == "Option" && field == "Some" {
                        return Err("constructor `Option.Some` requires 1 argument".to_string());
                    }
                    if name == "Result" && (field == "Ok" || field == "Err") {
                        return Err(format!("constructor `Result.{field}` requires 1 argument"));
                    }
                }
            }
            let target_ty = infer_expr_type_with_mode(target, env, ctx, allow_ghost)?;
            if let Type::Custom(ref name) = target_ty {
                if let Some(expected_fields) = ctx.records.get(name) {
                    if let Some(fty) = expected_fields.get(field) {
                        return Ok(fty.clone());
                    } else {
                        return Err(format!("record `{}` has no field `{}`", name, field));
                    }
                }
            }
            Err(format!(
                "cannot access field `{field}` on type `{target_ty:?}`"
            ))
        }
        Expr::Call { callee, args } => {
            let mut arg_types = Vec::new();
            for (arg_idx, arg) in args.iter().enumerate() {
                let arg_exp: Option<Type> = match callee.as_ref() {
                    Expr::Ident(name) if !env.contains_key(name) => match name.as_str() {
                        "Some" if arg_idx == 0 => expected_ty.and_then(Type::as_option_inner),
                        "Ok" if arg_idx == 0 => expected_ty
                            .and_then(Type::as_result_parts)
                            .map(|(ok, _)| ok),
                        "Err" if arg_idx == 0 => expected_ty
                            .and_then(Type::as_result_parts)
                            .map(|(_, err)| err),
                        "push" if arg_idx == 0 => {
                            expected_ty.filter(|t| t.as_list_inner().is_some()).cloned()
                        }
                        "push" if arg_idx == 1 => expected_ty.and_then(Type::as_list_inner),
                        "concat" => expected_ty.filter(|t| t.as_list_inner().is_some()).cloned(),
                        "mul_div_floor" if arg_idx == 1 || arg_idx == 2 => Some(Type::Int),
                        _ => None,
                    },
                    Expr::FieldAccess { target, field } => match target.as_ref() {
                        Expr::Ident(name) if !env.contains_key(name) && arg_idx == 0 => {
                            match (name.as_str(), field.as_str()) {
                                ("Option", "Some") => expected_ty.and_then(Type::as_option_inner),
                                ("Result", "Ok") => expected_ty
                                    .and_then(Type::as_result_parts)
                                    .map(|(ok, _)| ok),
                                ("Result", "Err") => expected_ty
                                    .and_then(Type::as_result_parts)
                                    .map(|(_, err)| err),
                                _ => None,
                            }
                        }
                        _ => None,
                    },
                    _ => None,
                };
                arg_types.push(infer_expr_type_with_expected(
                    arg,
                    env,
                    ctx,
                    allow_ghost,
                    arg_exp.as_ref(),
                )?);
            }
            if let Expr::Ident(ref callee_name) = **callee {
                if !allow_ghost && ctx.ghost_functions.contains(callee_name) {
                    return Err(format!(
                        "cannot call ghost function `{}` from a non-ghost function body",
                        callee_name
                    ));
                }
                for (enum_name, variants) in &ctx.enums {
                    if let Some(field_tys) = variants.get(callee_name) {
                        check_call_args("enum variant", callee_name, field_tys, &arg_types)?;
                        return Ok(Type::Custom(enum_name.clone()));
                    }
                }
                if let Some((param_tys, ret_ty)) = ctx.functions.get(callee_name) {
                    check_call_args("function", callee_name, param_tys, &arg_types)?;
                    return Ok(ret_ty.clone());
                }
                if !env.contains_key(callee_name) {
                    match callee_name.as_str() {
                        "Some" => {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Some` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            return Ok(Type::make_option(arg_types[0].clone()));
                        }
                        "Ok" => {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Ok` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            let inferred =
                                Type::make_result(arg_types[0].clone(), Type::Custom("_".into()));
                            if let Some(exp) = expected_ty.filter(|t| t.as_result_parts().is_some())
                            {
                                if let Some(unified) = unify_inferred_types(exp, &inferred) {
                                    return Ok(unified);
                                }
                            }
                            return Ok(inferred);
                        }
                        "Err" => {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Err` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            let inferred =
                                Type::make_result(Type::Custom("_".into()), arg_types[0].clone());
                            if let Some(exp) = expected_ty.filter(|t| t.as_result_parts().is_some())
                            {
                                if let Some(unified) = unify_inferred_types(exp, &inferred) {
                                    return Ok(unified);
                                }
                            }
                            return Ok(inferred);
                        }
                        "None" => {
                            return Err(format!(
                                "constructor `None` takes 0 arguments, got {}",
                                arg_types.len()
                            ));
                        }
                        "len" => {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "built-in `len` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            if arg_types[0].as_list_inner().is_none() {
                                return Err(format!(
                                    "argument #1 to `len` expects `List<T>`, got `{:?}`",
                                    arg_types[0]
                                ));
                            }
                            return Ok(Type::Int);
                        }
                        "push" => {
                            if arg_types.len() != 2 {
                                return Err(format!(
                                    "built-in `push` expects 2 arguments, got {}",
                                    arg_types.len()
                                ));
                            }
                            let Some(elem_ty) = arg_types[0].as_list_inner() else {
                                return Err(format!(
                                    "argument #1 to `push` expects `List<T>`, got `{:?}`",
                                    arg_types[0]
                                ));
                            };
                            if !is_type_compatible(&elem_ty, &arg_types[1]) {
                                return Err(format!(
                                    "argument #2 to `push` expects `{elem_ty:?}`, got `{:?}`",
                                    arg_types[1]
                                ));
                            }
                            let unified = unify_inferred_types(&elem_ty, &arg_types[1])
                                .ok_or_else(|| {
                                    format!(
                                        "argument #2 to `push` expects `{elem_ty:?}`, got `{:?}`",
                                        arg_types[1]
                                    )
                                })?;
                            return Ok(Type::make_list(unified));
                        }
                        "concat" => {
                            if arg_types.len() != 2 {
                                return Err(format!(
                                    "built-in `concat` expects 2 arguments, got {}",
                                    arg_types.len()
                                ));
                            }
                            if arg_types[0].as_list_inner().is_none() {
                                return Err(format!(
                                    "argument #1 to `concat` expects `List<T>`, got `{:?}`",
                                    arg_types[0]
                                ));
                            }
                            if arg_types[1].as_list_inner().is_none() {
                                return Err(format!(
                                    "argument #2 to `concat` expects `List<T>`, got `{:?}`",
                                    arg_types[1]
                                ));
                            }
                            let unified = unify_inferred_types(&arg_types[0], &arg_types[1])
                                .ok_or_else(|| {
                                    format!(
                                        "cannot concatenate lists of incompatible types `{:?}` and `{:?}`",
                                        arg_types[0], arg_types[1]
                                    )
                                })?;
                            return Ok(unified);
                        }
                        "mul_div_floor" => {
                            if arg_types.len() != 3 {
                                return Err(format!(
                                    "built-in `mul_div_floor` expects 3 arguments, got {}",
                                    arg_types.len()
                                ));
                            }
                            if !matches!(arg_types[0], Type::Int | Type::Decimal) {
                                return Err(format!(
                                    "argument #1 to `mul_div_floor` expects `Int` or `Decimal`, got `{:?}`",
                                    arg_types[0]
                                ));
                            }
                            if arg_types[1] != Type::Int {
                                return Err(format!(
                                    "argument #2 to `mul_div_floor` expects `Int`, got `{:?}`",
                                    arg_types[1]
                                ));
                            }
                            if arg_types[2] != Type::Int {
                                return Err(format!(
                                    "argument #3 to `mul_div_floor` expects `Int`, got `{:?}`",
                                    arg_types[2]
                                ));
                            }
                            return Ok(arg_types[0].clone());
                        }
                        _ => {}
                    }
                }
                return Err(format!("undefined function `{callee_name}`"));
            }
            if let Expr::FieldAccess { target, field } = callee.as_ref() {
                if field == "to_string" {
                    infer_expr_type_with_mode(target, env, ctx, allow_ghost)?;
                    return Ok(Type::String);
                }
                if let Expr::Ident(ref target_name) = **target {
                    if let Some(ops) = ctx.effects.get(target_name) {
                        if let Some((param_tys, ret_ty)) = ops.get(field) {
                            check_call_args(
                                "effect operation",
                                &format!("{target_name}.{field}"),
                                param_tys,
                                &arg_types,
                            )?;
                            return Ok(ret_ty.clone());
                        }
                        return Err(format!("effect `{target_name}` has no operation `{field}`"));
                    }
                    if let Some(variants) = ctx.enums.get(target_name) {
                        if let Some(field_tys) = variants.get(field) {
                            check_call_args(
                                "enum variant",
                                &format!("{target_name}.{field}"),
                                field_tys,
                                &arg_types,
                            )?;
                            return Ok(Type::Custom(target_name.clone()));
                        }
                        return Err(format!("enum `{target_name}` has no variant `{field}`"));
                    }
                    if !env.contains_key(target_name) {
                        if target_name == "Option" && field == "Some" {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Option.Some` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            return Ok(Type::make_option(arg_types[0].clone()));
                        }
                        if target_name == "Option" && field == "None" {
                            return Err(format!(
                                "constructor `Option.None` takes 0 arguments, got {}",
                                arg_types.len()
                            ));
                        }
                        if target_name == "Result" && field == "Ok" {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Result.Ok` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            let inferred =
                                Type::make_result(arg_types[0].clone(), Type::Custom("_".into()));
                            if let Some(exp) = expected_ty.filter(|t| t.as_result_parts().is_some())
                            {
                                if let Some(unified) = unify_inferred_types(exp, &inferred) {
                                    return Ok(unified);
                                }
                            }
                            return Ok(inferred);
                        }
                        if target_name == "Result" && field == "Err" {
                            if arg_types.len() != 1 {
                                return Err(format!(
                                    "constructor `Result.Err` expects 1 argument, got {}",
                                    arg_types.len()
                                ));
                            }
                            let inferred =
                                Type::make_result(Type::Custom("_".into()), arg_types[0].clone());
                            if let Some(exp) = expected_ty.filter(|t| t.as_result_parts().is_some())
                            {
                                if let Some(unified) = unify_inferred_types(exp, &inferred) {
                                    return Ok(unified);
                                }
                            }
                            return Ok(inferred);
                        }
                    }
                    if field != "len" {
                        return Err(format!("undefined callee `{target_name}.{field}`"));
                    }
                }
                if field == "len" {
                    if !arg_types.is_empty() {
                        return Err(format!(
                            "method `len` expects 0 arguments, got {}",
                            arg_types.len()
                        ));
                    }
                    let target_ty = infer_expr_type_with_mode(target, env, ctx, allow_ghost)?;
                    if target_ty.as_list_inner().is_none() {
                        return Err(format!(
                            "cannot call method `len` on non-list type `{target_ty:?}`"
                        ));
                    }
                    return Ok(Type::Int);
                }
                return Err(format!("cannot call unknown method `{field}`"));
            }
            Err("invalid call target".into())
        }
        Expr::Raw(_) => Err("Expr::Raw cannot be safely typechecked".into()),
        Expr::ListLit(elems) => {
            if elems.is_empty() {
                if let Some(exp) = expected_ty.filter(|t| t.as_list_inner().is_some()) {
                    Ok(exp.clone())
                } else {
                    Ok(Type::make_list(Type::Custom("_".to_string())))
                }
            } else {
                let mut elem_ty = infer_expr_type_with_mode(&elems[0], env, ctx, allow_ghost)?;
                for elem in &elems[1..] {
                    let next_ty = infer_expr_type_with_mode(elem, env, ctx, allow_ghost)?;
                    match unify_inferred_types(&elem_ty, &next_ty) {
                        Some(unified) => elem_ty = unified,
                        None => {
                            return Err(format!(
                                "list literal elements have incompatible types `{elem_ty:?}` and `{next_ty:?}`"
                            ));
                        }
                    }
                }
                Ok(Type::make_list(elem_ty))
            }
        }
        Expr::Index { target, index } => {
            let target_ty = infer_expr_type_with_mode(target, env, ctx, allow_ghost)?;
            let Some(elem_ty) = target_ty.as_list_inner() else {
                return Err(format!("cannot index into non-list type `{target_ty:?}`"));
            };
            let index_ty = infer_expr_type_with_mode(index, env, ctx, allow_ghost)?;
            if index_ty != Type::Int {
                return Err(format!("list index must be `Int`, got `{index_ty:?}`"));
            }
            Ok(elem_ty)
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
            let kw = if matches!(expr, Expr::Forall { .. }) {
                "forall"
            } else {
                "exists"
            };
            let start_ty = infer_expr_type_with_mode(start, env, ctx, allow_ghost)?;
            if start_ty != Type::Int {
                return Err(format!(
                    "`{kw}` range start must be `Int`, got `{start_ty:?}`"
                ));
            }
            let end_ty = infer_expr_type_with_mode(end, env, ctx, allow_ghost)?;
            if end_ty != Type::Int {
                return Err(format!("`{kw}` range end must be `Int`, got `{end_ty:?}`"));
            }
            let mut body_env = env.clone();
            body_env.insert(var.clone(), Type::Int);
            let body_ty = infer_expr_type_with_mode(body, &mut body_env, ctx, allow_ghost)?;
            if body_ty != Type::Bool {
                return Err(format!(
                    "`{kw}` body must evaluate to `Bool`, got `{body_ty:?}`"
                ));
            }
            Ok(Type::Bool)
        }
    }
}

fn check_call_args(
    kind: &str,
    callee_name: &str,
    expected_tys: &[Type],
    arg_types: &[Type],
) -> Result<(), String> {
    if arg_types.len() != expected_tys.len() {
        return Err(format!(
            "{kind} `{callee_name}` expects {} arguments, got {}",
            expected_tys.len(),
            arg_types.len()
        ));
    }
    for (i, (expected_arg, actual_arg)) in expected_tys.iter().zip(arg_types.iter()).enumerate() {
        if !is_type_compatible(expected_arg, actual_arg) {
            return Err(format!(
                "argument #{} to `{callee_name}` expects `{expected_arg:?}`, got `{actual_arg:?}`",
                i + 1
            ));
        }
    }
    Ok(())
}

fn bind_pattern_types(
    pattern: &Pattern,
    target_ty: &Type,
    env: &mut HashMap<String, Type>,
    ctx: &ModuleContext,
) -> Result<(), String> {
    match pattern {
        Pattern::Wildcard => Ok(()),
        Pattern::Literal(lit) => {
            let lit_ty = match lit {
                Literal::Int(_) => Type::Int,
                Literal::Float(_) => Type::Float,
                Literal::Decimal(_) => Type::Decimal,
                Literal::Bool(_) => Type::Bool,
                Literal::String(_) => Type::String,
                Literal::Unit => Type::Unit,
            };
            if !is_type_compatible(target_ty, &lit_ty) && !is_type_compatible(&lit_ty, target_ty) {
                return Err(format!(
                    "pattern literal `{:?}` incompatible with match target `{:?}`",
                    lit_ty, target_ty
                ));
            }
            Ok(())
        }
        Pattern::Ident(name) => {
            if let Type::Custom(enum_name) = target_ty {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    if variants.contains_key(name) {
                        return Ok(());
                    }
                }
            }
            if target_ty.as_option_inner().is_some() && name == "None" {
                return Ok(());
            }
            env.insert(name.clone(), target_ty.clone());
            Ok(())
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let enum_key = enum_name
                .as_ref()
                .unwrap_or(if let Type::Custom(n) = target_ty {
                    n
                } else {
                    variant_name
                });
            let is_user_enum_variant = ctx
                .enums
                .get(enum_key)
                .is_some_and(|variants| variants.contains_key(variant_name));
            if !is_user_enum_variant {
                let is_builtin_option = (enum_name.is_none()
                    || enum_name.as_deref() == Some("Option"))
                    && matches!(variant_name.as_str(), "Some" | "None");
                let is_builtin_result = (enum_name.is_none()
                    || enum_name.as_deref() == Some("Result"))
                    && matches!(variant_name.as_str(), "Ok" | "Err");

                if is_builtin_option {
                    let Some(inner_ty) = target_ty.as_option_inner() else {
                        return Err(format!(
                            "pattern `{variant_name}` does not match non-Option type `{target_ty:?}`"
                        ));
                    };
                    match variant_name.as_str() {
                        "Some" => {
                            if fields.len() != 1 {
                                return Err(format!(
                                    "pattern `Some` expects 1 field, got {}",
                                    fields.len()
                                ));
                            }
                            return bind_pattern_types(&fields[0], &inner_ty, env, ctx);
                        }
                        "None" => {
                            if !fields.is_empty() {
                                return Err(format!(
                                    "pattern `None` expects 0 fields, got {}",
                                    fields.len()
                                ));
                            }
                            return Ok(());
                        }
                        _ => unreachable!(),
                    }
                }
                if is_builtin_result {
                    let Some((ok_ty, err_ty)) = target_ty.as_result_parts() else {
                        return Err(format!(
                            "pattern `{variant_name}` does not match non-Result type `{target_ty:?}`"
                        ));
                    };
                    if fields.len() != 1 {
                        return Err(format!(
                            "pattern `{variant_name}` expects 1 field, got {}",
                            fields.len()
                        ));
                    }
                    let payload_ty = if variant_name == "Ok" {
                        &ok_ty
                    } else {
                        &err_ty
                    };
                    return bind_pattern_types(&fields[0], payload_ty, env, ctx);
                }
            }
            if let Some(variants) = ctx.enums.get(enum_key) {
                if let Some(field_tys) = variants.get(variant_name) {
                    if fields.len() != field_tys.len() {
                        return Err(format!(
                            "variant `{}` expects {} fields, got {}",
                            variant_name,
                            field_tys.len(),
                            fields.len()
                        ));
                    }
                    for (pat, fty) in fields.iter().zip(field_tys.iter()) {
                        bind_pattern_types(pat, fty, env, ctx)?;
                    }
                    return Ok(());
                }
            }
            for pat in fields {
                if let Pattern::Ident(pname) = pat {
                    env.insert(pname.clone(), Type::Int);
                }
            }
            Ok(())
        }
    }
}

fn is_pattern_irrefutable(pattern: &Pattern, ty: &Type, ctx: &ModuleContext) -> bool {
    match pattern {
        Pattern::Wildcard => true,
        Pattern::Ident(name) => {
            if let Type::Custom(enum_name) = ty {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    if variants.contains_key(name) {
                        return false;
                    }
                }
            }
            !(ty.as_option_inner().is_some() && name == "None")
        }
        Pattern::Literal(Literal::Unit) => *ty == Type::Unit,
        Pattern::Literal(_) => false,
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            if let Type::Custom(target_enum) = ty {
                if let Some(en) = enum_name {
                    if en != target_enum {
                        return false;
                    }
                }
                if let Some(variants) = ctx.enums.get(target_enum) {
                    if variants.len() == 1 {
                        if let Some(field_tys) = variants.get(variant_name) {
                            return fields.len() == field_tys.len()
                                && fields
                                    .iter()
                                    .zip(field_tys.iter())
                                    .all(|(p, fty)| is_pattern_irrefutable(p, fty, ctx));
                        }
                    }
                }
            }
            false
        }
    }
}

fn check_match_exhaustiveness(
    target_ty: &Type,
    arms: &[axiom_ast::MatchArm],
    ctx: &ModuleContext,
) -> Result<(), String> {
    let patterns: Vec<&Pattern> = arms.iter().map(|arm| &arm.pattern).collect();
    check_patterns_exhaustive(target_ty, &patterns, ctx)
}

fn check_patterns_exhaustive(
    target_ty: &Type,
    patterns: &[&Pattern],
    ctx: &ModuleContext,
) -> Result<(), String> {
    if patterns
        .iter()
        .any(|pat| is_pattern_irrefutable(pat, target_ty, ctx))
    {
        return Ok(());
    }

    if let Type::Custom(enum_name) = target_ty {
        if let Some(variants) = ctx.enums.get(enum_name) {
            let mut covered: HashSet<&str> = HashSet::new();
            for pat in patterns {
                match pat {
                    Pattern::Ident(name) => {
                        if let Some(field_tys) = variants.get(name) {
                            if field_tys.is_empty() {
                                covered.insert(name.as_str());
                            }
                        }
                    }
                    Pattern::Variant {
                        enum_name: pat_en,
                        variant_name,
                        fields,
                    } => {
                        let enum_matches = pat_en.is_none() || pat_en.as_deref() == Some(enum_name);
                        if enum_matches {
                            if let Some(field_tys) = variants.get(variant_name) {
                                if fields.len() == field_tys.len()
                                    && fields
                                        .iter()
                                        .zip(field_tys.iter())
                                        .all(|(p, fty)| is_pattern_irrefutable(p, fty, ctx))
                                {
                                    covered.insert(variant_name.as_str());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            let mut missing: Vec<&str> = variants
                .keys()
                .map(String::as_str)
                .filter(|v| !covered.contains(v))
                .collect();
            return if missing.is_empty() {
                Ok(())
            } else {
                missing.sort_unstable();
                Err(format!(
                    "non-exhaustive match on enum `{enum_name}`: missing variant(s): {}",
                    missing.join(", ")
                ))
            };
        }
    }

    if let Some(inner_ty) = target_ty.as_option_inner() {
        let mut has_some = false;
        let mut has_none = false;
        let mut some_subs: Vec<&Pattern> = Vec::new();
        for pat in patterns {
            match pat {
                Pattern::Ident(name) if name == "None" => has_none = true,
                Pattern::Variant {
                    enum_name,
                    variant_name,
                    fields,
                } if enum_name.is_none() || enum_name.as_deref() == Some("Option") => {
                    if variant_name == "None" && fields.is_empty() {
                        has_none = true;
                    } else if variant_name == "Some" && fields.len() == 1 {
                        if is_pattern_irrefutable(&fields[0], &inner_ty, ctx) {
                            has_some = true;
                        } else {
                            some_subs.push(&fields[0]);
                        }
                    }
                }
                _ => {}
            }
        }
        let some_covered = has_some
            || (!some_subs.is_empty()
                && check_patterns_exhaustive(&inner_ty, &some_subs, ctx).is_ok());
        return if some_covered && has_none {
            Ok(())
        } else {
            let mut missing = Vec::new();
            if !has_none {
                missing.push("None");
            }
            if !some_covered {
                missing.push("Some");
            }
            Err(format!(
                "non-exhaustive match on `{}`: missing variant(s): {}",
                target_ty.format_canonical(),
                missing.join(", ")
            ))
        };
    }

    if let Some((ok_ty, err_ty)) = target_ty.as_result_parts() {
        let mut has_ok = false;
        let mut has_err = false;
        let mut ok_subs: Vec<&Pattern> = Vec::new();
        let mut err_subs: Vec<&Pattern> = Vec::new();
        for pat in patterns {
            if let Pattern::Variant {
                enum_name,
                variant_name,
                fields,
            } = pat
            {
                if enum_name.is_none() || enum_name.as_deref() == Some("Result") {
                    if variant_name == "Ok" && fields.len() == 1 {
                        if is_pattern_irrefutable(&fields[0], &ok_ty, ctx) {
                            has_ok = true;
                        } else {
                            ok_subs.push(&fields[0]);
                        }
                    } else if variant_name == "Err" && fields.len() == 1 {
                        if is_pattern_irrefutable(&fields[0], &err_ty, ctx) {
                            has_err = true;
                        } else {
                            err_subs.push(&fields[0]);
                        }
                    }
                }
            }
        }
        let ok_covered = has_ok
            || (!ok_subs.is_empty() && check_patterns_exhaustive(&ok_ty, &ok_subs, ctx).is_ok());
        let err_covered = has_err
            || (!err_subs.is_empty() && check_patterns_exhaustive(&err_ty, &err_subs, ctx).is_ok());
        return if ok_covered && err_covered {
            Ok(())
        } else {
            let mut missing = Vec::new();
            if !err_covered {
                missing.push("Err");
            }
            if !ok_covered {
                missing.push("Ok");
            }
            Err(format!(
                "non-exhaustive match on `{}`: missing variant(s): {}",
                target_ty.format_canonical(),
                missing.join(", ")
            ))
        };
    }

    match target_ty {
        Type::Bool => {
            let mut has_true = false;
            let mut has_false = false;
            for pat in patterns {
                match pat {
                    Pattern::Literal(Literal::Bool(true)) => has_true = true,
                    Pattern::Literal(Literal::Bool(false)) => has_false = true,
                    _ => {}
                }
            }
            if has_true && has_false {
                Ok(())
            } else {
                let mut missing = Vec::new();
                if !has_true {
                    missing.push("true");
                }
                if !has_false {
                    missing.push("false");
                }
                Err(format!(
                    "non-exhaustive match on Bool: missing {}",
                    missing.join(", ")
                ))
            }
        }
        _ => Err(format!(
            "non-exhaustive match on `{target_ty:?}`: catch-all `_` arm required"
        )),
    }
}

fn is_numeric(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Float | Type::Decimal)
}

fn is_type_compatible(expected: &Type, actual: &Type) -> bool {
    types_compatible_with_wildcards(expected, actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_ast::{BinaryOperator, Expr, FunctionDecl, FunctionParam, Literal, Type};

    #[test]
    fn contracted_function_rejects_expr_raw_as_body() {
        let func = FunctionDecl {
            name: "transfer".into(),
            params: vec![FunctionParam {
                name: "amount".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![Expr::BinaryOp {
                op: BinaryOperator::GreaterThanOrEqual,
                left: Box::new(Expr::Ident("amount".into())),
                right: Box::new(Expr::Literal(Literal::Int(0))),
            }],
            ensures: vec![],
            body: Expr::Raw("amount + 10".into()),
            is_ghost: false,
        };
        let ctx = ModuleContext::default();
        let res = check_function_types_with_ctx(&func, &ctx);
        assert!(
            res.is_err(),
            "contracted function must reject Expr::Raw body"
        );
        let err = res.unwrap_err();
        assert!(
            err.message
                .contains("Expr::Raw is forbidden in contracted functions"),
            "expected error message about Expr::Raw forbidden, got: {}",
            err.message
        );
    }

    #[test]
    fn decimal_and_float_mixing_is_rejected() {
        let func = FunctionDecl {
            name: "mix_decimal_float".into(),
            params: vec![
                FunctionParam {
                    name: "amount".into(),
                    ty: Type::Decimal,
                },
                FunctionParam {
                    name: "rate".into(),
                    ty: Type::Float,
                },
            ],
            return_type: Type::Decimal,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                op: BinaryOperator::Multiply,
                left: Box::new(Expr::Ident("amount".into())),
                right: Box::new(Expr::Ident("rate".into())),
            },
            is_ghost: false,
        };
        let ctx = ModuleContext::default();
        let res = check_function_types_with_ctx(&func, &ctx);
        assert!(res.is_err(), "mixing Decimal and Float must fail typecheck");
        let err = res.unwrap_err();
        assert!(
            err.message
                .contains("Decimal (fixed-point) cannot be mixed with Float (IEEE-754)"),
            "unexpected error message: {}",
            err.message
        );
    }

    #[test]
    fn integer_literal_returned_for_decimal_is_rejected() {
        let func = FunctionDecl {
            name: "helper".into(),
            params: vec![],
            return_type: Type::Decimal,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Int(2)),
            is_ghost: false,
        };
        let ctx = ModuleContext::default();
        let res = check_function_types_with_ctx(&func, &ctx);
        assert!(
            res.is_err(),
            "returning integer literal 2 for Decimal return type MUST fail typecheck"
        );
        let err = res.unwrap_err();
        assert!(
            err.message
                .contains("declared return type `Decimal`, but body evaluates to `Int`"),
            "expected return type mismatch error, got: {}",
            err.message
        );
    }

    #[test]
    fn ghost_function_call_rules_enforced() {
        let ghost_helper = FunctionDecl {
            name: "is_nonneg".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                op: BinaryOperator::GreaterThanOrEqual,
                left: Box::new(Expr::Ident("x".into())),
                right: Box::new(Expr::Literal(Literal::Int(0))),
            },
            is_ghost: true,
        };

        let ghost_caller = FunctionDecl {
            name: "both_nonneg".into(),
            params: vec![
                FunctionParam {
                    name: "a".into(),
                    ty: Type::Int,
                },
                FunctionParam {
                    name: "b".into(),
                    ty: Type::Int,
                },
            ],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                op: BinaryOperator::And,
                left: Box::new(Expr::Call {
                    callee: Box::new(Expr::Ident("is_nonneg".into())),
                    args: vec![Expr::Ident("a".into())],
                }),
                right: Box::new(Expr::Call {
                    callee: Box::new(Expr::Ident("is_nonneg".into())),
                    args: vec![Expr::Ident("b".into())],
                }),
            },
            is_ghost: true,
        };

        let valid_runtime = FunctionDecl {
            name: "identity".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![Expr::Call {
                callee: Box::new(Expr::Ident("is_nonneg".into())),
                args: vec![Expr::Ident("x".into())],
            }],
            ensures: vec![Expr::Call {
                callee: Box::new(Expr::Ident("is_nonneg".into())),
                args: vec![Expr::Ident("result".into())],
            }],
            body: Expr::Ident("x".into()),
            is_ghost: false,
        };

        let valid_module = Module {
            types: vec![TypeDef::Record {
                name: "Positive".into(),
                fields: vec![axiom_ast::FieldDef {
                    name: "value".into(),
                    ty: Type::Int,
                }],
                invariants: vec![Expr::Call {
                    callee: Box::new(Expr::Ident("is_nonneg".into())),
                    args: vec![Expr::Ident("value".into())],
                }],
            }],
            effects: vec![],
            functions: vec![ghost_helper.clone(), ghost_caller, valid_runtime],
        };
        assert!(
            check_module_types(&valid_module).is_ok(),
            "ghost calls in requires, ensures, invariant, and ghost bodies must be allowed"
        );

        let invalid_runtime = FunctionDecl {
            name: "bad_runtime".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Call {
                callee: Box::new(Expr::Ident("is_nonneg".into())),
                args: vec![Expr::Ident("x".into())],
            },
            is_ghost: false,
        };
        let invalid_module = Module {
            types: vec![],
            effects: vec![],
            functions: vec![ghost_helper, invalid_runtime],
        };
        let err = check_module_types(&invalid_module)
            .expect_err("non-ghost body calling ghost fn must fail typecheck");
        assert_eq!(err.function_name, "bad_runtime");
        assert!(
            err.message.contains("cannot call ghost function"),
            "unexpected error message: {}",
            err.message
        );
    }

    #[test]
    fn standalone_check_function_types_rejects_duplicate_params() {
        let func = FunctionDecl {
            name: "dup".into(),
            params: vec![
                FunctionParam {
                    name: "x".into(),
                    ty: Type::Int,
                },
                FunctionParam {
                    name: "x".into(),
                    ty: Type::Int,
                },
            ],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Ident("x".into()),
            is_ghost: false,
        };
        let err = check_function_types(&func)
            .expect_err("standalone check_function_types must reject duplicate parameter");
        assert_eq!(err.function_name, "dup");
        assert!(err.message.contains("duplicate parameter"));
        assert!(err.message.contains('x'));
    }

    #[test]
    fn check_module_types_skip_holes_ignores_hole_bodies_only() {
        let with_hole = FunctionDecl {
            name: "pending".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Hole("h1".into()),
            is_ghost: false,
        };
        let valid_fn = FunctionDecl {
            name: "ok".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Int(1)),
            is_ghost: false,
        };
        let bad_fn = FunctionDecl {
            name: "bad".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Bool(true)),
            is_ghost: false,
        };

        let ok_mod = Module {
            types: vec![],
            effects: vec![],
            functions: vec![with_hole.clone(), valid_fn],
        };
        assert!(check_module_types_skip_holes(&ok_mod).is_ok());

        let bad_mod = Module {
            types: vec![],
            effects: vec![],
            functions: vec![with_hole, bad_fn],
        };
        let err = check_module_types_skip_holes(&bad_mod)
            .expect_err("hole-free ill-typed function must still fail");
        assert_eq!(err.function_name, "bad");
    }

    fn mk_color_module(func: FunctionDecl) -> Module {
        Module {
            types: vec![TypeDef::Enum {
                name: "Color".into(),
                variants: vec![
                    axiom_ast::VariantDef {
                        name: "Red".into(),
                        fields: vec![],
                    },
                    axiom_ast::VariantDef {
                        name: "Green".into(),
                        fields: vec![],
                    },
                    axiom_ast::VariantDef {
                        name: "Blue".into(),
                        fields: vec![],
                    },
                ],
            }],
            effects: vec![],
            functions: vec![func],
        }
    }

    #[test]
    fn match_empty_arms_is_rejected() {
        let func = FunctionDecl {
            name: "empty_match".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Unit,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("x".into())),
                arms: vec![],
            },
            is_ghost: false,
        };
        let err = check_function_types(&func).expect_err("empty match must fail");
        assert!(
            err.message
                .contains("match expression must have at least one arm"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn match_exhaustiveness_enforced_for_bool_enums_and_open_types() {
        // Bool missing false
        let bad_bool = FunctionDecl {
            name: "bad_bool".into(),
            params: vec![FunctionParam {
                name: "b".into(),
                ty: Type::Bool,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("b".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Literal(Literal::Bool(true)),
                    body: Expr::Literal(Literal::Int(1)),
                }],
            },
            is_ghost: false,
        };
        let err = check_function_types(&bad_bool).expect_err("Bool missing false must fail");
        assert!(err.message.contains("false"), "got: {}", err.message);

        // Enum missing Blue (and Red matched as bare Pattern::Ident)
        let bad_enum = FunctionDecl {
            name: "bad_enum".into(),
            params: vec![FunctionParam {
                name: "c".into(),
                ty: Type::Custom("Color".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("c".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Ident("Red".into()),
                        body: Expr::Literal(Literal::Int(1)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: Some("Color".into()),
                            variant_name: "Green".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Int(2)),
                    },
                ],
            },
            is_ghost: false,
        };
        let err = check_module_types(&mk_color_module(bad_enum))
            .expect_err("Color missing Blue must fail");
        assert!(err.message.contains("Blue"), "got: {}", err.message);

        // Enum covering all variants (mixed qualified/unqualified)
        let good_enum = FunctionDecl {
            name: "good_enum".into(),
            params: vec![FunctionParam {
                name: "c".into(),
                ty: Type::Custom("Color".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("c".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: Some("Color".into()),
                            variant_name: "Red".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Int(1)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Green".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Int(2)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Ident("Blue".into()),
                        body: Expr::Literal(Literal::Int(3)),
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_module_types(&mk_color_module(good_enum)).is_ok());

        // Int without catch-all rejected
        let bad_int = FunctionDecl {
            name: "bad_int".into(),
            params: vec![FunctionParam {
                name: "n".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("n".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Literal(Literal::Int(0)),
                    body: Expr::Literal(Literal::Int(1)),
                }],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_int).is_err());

        // Payload variant with refutable sub-pattern rejected
        let wrapper_enum = TypeDef::Enum {
            name: "Wrap".into(),
            variants: vec![axiom_ast::VariantDef {
                name: "Flag".into(),
                fields: vec![axiom_ast::FieldDef {
                    name: "v".into(),
                    ty: Type::Bool,
                }],
            }],
        };
        let bad_nested = FunctionDecl {
            name: "bad_nested".into(),
            params: vec![FunctionParam {
                name: "w".into(),
                ty: Type::Custom("Wrap".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("w".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: Some("Wrap".into()),
                        variant_name: "Flag".into(),
                        fields: vec![Pattern::Literal(Literal::Bool(true))],
                    },
                    body: Expr::Literal(Literal::Int(1)),
                }],
            },
            is_ghost: false,
        };
        let bad_nested_mod = Module {
            types: vec![wrapper_enum],
            effects: vec![],
            functions: vec![bad_nested],
        };
        let err = check_module_types(&bad_nested_mod)
            .expect_err("refutable nested field must not satisfy variant coverage");
        assert!(err.message.contains("Flag"), "got: {}", err.message);

        // Option missing Some rejected, both arms accepted
        let bad_opt = FunctionDecl {
            name: "bad_opt".into(),
            params: vec![FunctionParam {
                name: "o".into(),
                ty: Type::Custom("Option<Int>".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("o".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: None,
                        variant_name: "None".into(),
                        fields: vec![],
                    },
                    body: Expr::Literal(Literal::Int(0)),
                }],
            },
            is_ghost: false,
        };
        let err = check_function_types(&bad_opt).expect_err("Option missing Some must fail");
        assert!(err.message.contains("Some"), "got: {}", err.message);

        let good_opt = FunctionDecl {
            name: "good_opt".into(),
            params: vec![FunctionParam {
                name: "o".into(),
                ty: Type::Custom("Option<Int>".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("o".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "None".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Int(0)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Some".into(),
                            fields: vec![Pattern::Ident("v".into())],
                        },
                        body: Expr::Ident("v".into()),
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&good_opt).is_ok());

        // Result missing Err rejected, both arms accepted
        let bad_res = FunctionDecl {
            name: "bad_res".into(),
            params: vec![FunctionParam {
                name: "r".into(),
                ty: Type::Custom("Result<Int, Int>".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("r".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: None,
                        variant_name: "Ok".into(),
                        fields: vec![Pattern::Ident("v".into())],
                    },
                    body: Expr::Ident("v".into()),
                }],
            },
            is_ghost: false,
        };
        let err = check_function_types(&bad_res).expect_err("Result missing Err must fail");
        assert!(err.message.contains("Err"), "got: {}", err.message);
    }

    #[test]
    fn generic_type_arities_validated_in_declarations() {
        let mk_mod_with_fn_ret = |ty: Type| Module {
            types: vec![],
            effects: vec![],
            functions: vec![FunctionDecl {
                name: "f".into(),
                params: vec![],
                return_type: ty,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Hole("h".into()),
                is_ghost: false,
            }],
        };

        for (bad_ty, expected) in [
            (Type::Custom("Option".into()), "`Option` expects 1"),
            (
                Type::Custom("Option<Int, Bool>".into()),
                "`Option` expects 1",
            ),
            (Type::Custom("Option<>".into()), "`Option` expects 1"),
            (Type::Custom("Result".into()), "`Result` expects 2"),
            (Type::Custom("Result<Int>".into()), "`Result` expects 2"),
            (
                Type::Custom("Result<Int, Bool, String>".into()),
                "`Result` expects 2",
            ),
            (Type::Custom("List".into()), "`List` expects 1"),
            (Type::Custom("List<Int, Bool>".into()), "`List` expects 1"),
            (
                Type::Custom("Result<Option<Int, Bool>, Int>".into()),
                "`Option` expects 1",
            ),
            (Type::Custom("Option<List>".into()), "`List` expects 1"),
        ] {
            let err = check_module_types_skip_holes(&mk_mod_with_fn_ret(bad_ty.clone()))
                .unwrap_err_or_else(|| panic!("expected arity error for {bad_ty:?}"));
            assert!(
                err.message.contains(expected),
                "for {bad_ty:?}, expected `{expected}`, got: {}",
                err.message
            );
        }

        // Also checked in record fields, enum variant fields, and effect ops.
        let bad_record = Module {
            types: vec![TypeDef::Record {
                name: "R".into(),
                fields: vec![axiom_ast::FieldDef {
                    name: "x".into(),
                    ty: Type::Custom("Result<Int>".into()),
                }],
                invariants: vec![],
            }],
            effects: vec![],
            functions: vec![],
        };
        assert!(check_module_types(&bad_record).is_err());

        let bad_enum = Module {
            types: vec![TypeDef::Enum {
                name: "E".into(),
                variants: vec![axiom_ast::VariantDef {
                    name: "V".into(),
                    fields: vec![axiom_ast::FieldDef {
                        name: "x".into(),
                        ty: Type::Custom("Option<Int, Int>".into()),
                    }],
                }],
            }],
            effects: vec![],
            functions: vec![],
        };
        assert!(check_module_types(&bad_enum).is_err());

        let bad_eff = Module {
            types: vec![],
            effects: vec![axiom_ast::EffectDecl {
                name: "IO".into(),
                operations: vec![axiom_ast::EffectOp {
                    name: "read".into(),
                    params: vec![],
                    return_type: Type::Custom("List".into()),
                }],
            }],
            functions: vec![],
        };
        assert!(check_module_types(&bad_eff).is_err());
    }

    trait ExpectErrHelper<E> {
        fn unwrap_err_or_else<F: FnOnce() -> String>(self, msg: F) -> E;
    }

    impl<T, E> ExpectErrHelper<E> for Result<T, E> {
        fn unwrap_err_or_else<F: FnOnce() -> String>(self, msg: F) -> E {
            match self {
                Err(e) => e,
                Ok(_) => panic!("{}", msg()),
            }
        }
    }

    #[test]
    fn option_and_result_mismatch_rejected_across_contexts() {
        // Return type mismatch: Option<Int> vs Option<Bool>
        let bad_opt_ret = FunctionDecl {
            name: "bad_opt_ret".into(),
            params: vec![],
            return_type: Type::Custom("Option<Int>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Call {
                callee: Box::new(Expr::Ident("Some".into())),
                args: vec![Expr::Literal(Literal::Bool(true))],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_opt_ret).is_err());

        // Return type ok: None matches Option<Int>
        let good_opt_none = FunctionDecl {
            name: "good_opt_none".into(),
            params: vec![],
            return_type: Type::Custom("Option<Int>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Ident("None".into()),
            is_ghost: false,
        };
        assert!(check_function_types(&good_opt_none).is_ok());

        // Qualified Option.None matches Option<Int>
        let good_opt_qual_none = FunctionDecl {
            name: "good_opt_qual_none".into(),
            params: vec![],
            return_type: Type::Custom("Option<Int>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::FieldAccess {
                target: Box::new(Expr::Ident("Option".into())),
                field: "None".into(),
            },
            is_ghost: false,
        };
        assert!(check_function_types(&good_opt_qual_none).is_ok());

        // Call arg mismatch: takes_opt(Some(true)) where takes_opt(Option<Int>)
        let takes_opt = FunctionDecl {
            name: "takes_opt".into(),
            params: vec![FunctionParam {
                name: "o".into(),
                ty: Type::Custom("Option<Int>".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Int(0)),
            is_ghost: false,
        };
        let bad_call = FunctionDecl {
            name: "bad_call".into(),
            params: vec![],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Call {
                callee: Box::new(Expr::Ident("takes_opt".into())),
                args: vec![Expr::Call {
                    callee: Box::new(Expr::Ident("Some".into())),
                    args: vec![Expr::Literal(Literal::Bool(true))],
                }],
            },
            is_ghost: false,
        };
        let call_mod = Module {
            types: vec![],
            effects: vec![],
            functions: vec![takes_opt, bad_call],
        };
        assert!(check_module_types(&call_mod).is_err());

        // Match arm mismatch: Some(1) vs Some(true) (even with leading None arm)
        let bad_match_arms = FunctionDecl {
            name: "bad_match_arms".into(),
            params: vec![FunctionParam {
                name: "n".into(),
                ty: Type::Int,
            }],
            return_type: Type::Custom("Option<Int>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("n".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Int(0)),
                        body: Expr::Ident("None".into()),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Int(1)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Some".into())),
                            args: vec![Expr::Literal(Literal::Int(1))],
                        },
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Wildcard,
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Some".into())),
                            args: vec![Expr::Literal(Literal::Bool(true))],
                        },
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_match_arms).is_err());

        // Equality mismatch: Option<Int> == Option<Bool>
        let bad_opt_eq = FunctionDecl {
            name: "bad_opt_eq".into(),
            params: vec![
                FunctionParam {
                    name: "a".into(),
                    ty: Type::Custom("Option<Int>".into()),
                },
                FunctionParam {
                    name: "b".into(),
                    ty: Type::Custom("Option<Bool>".into()),
                },
            ],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                left: Box::new(Expr::Ident("a".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("b".into())),
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_opt_eq).is_err());

        // Equality ok: Option<Int> == None
        let good_opt_eq = FunctionDecl {
            name: "good_opt_eq".into(),
            params: vec![FunctionParam {
                name: "a".into(),
                ty: Type::Custom("Option<Int>".into()),
            }],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                left: Box::new(Expr::Ident("a".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("None".into())),
            },
            is_ghost: false,
        };
        assert!(check_function_types(&good_opt_eq).is_ok());

        // Result<Int, Bool> vs Result<Int, Int> and Result<Bool, Bool>
        for (expected, actual_fn, arg_lit) in [
            ("Result<Int, Bool>", "Err", Literal::Int(1)),
            ("Result<Int, Bool>", "Ok", Literal::Bool(true)),
        ] {
            let f = FunctionDecl {
                name: "bad_res".into(),
                params: vec![],
                return_type: Type::Custom(expected.into()),
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Call {
                    callee: Box::new(Expr::Ident(actual_fn.into())),
                    args: vec![Expr::Literal(arg_lit)],
                },
                is_ghost: false,
            };
            assert!(
                check_function_types(&f).is_err(),
                "expected {expected} vs {actual_fn} mismatch to fail"
            );
        }

        // Result equality mismatch: Result<Int, Bool> == Result<Int, Int>
        let bad_res_eq = FunctionDecl {
            name: "bad_res_eq".into(),
            params: vec![
                FunctionParam {
                    name: "a".into(),
                    ty: Type::Custom("Result<Int, Bool>".into()),
                },
                FunctionParam {
                    name: "b".into(),
                    ty: Type::Custom("Result<Int, Int>".into()),
                },
            ],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                left: Box::new(Expr::Ident("a".into())),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("b".into())),
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_res_eq).is_err());

        // Result match arms unify Ok(1) and Err(true) -> Result<Int, Bool>
        let good_res_unify = FunctionDecl {
            name: "good_res_unify".into(),
            params: vec![FunctionParam {
                name: "b".into(),
                ty: Type::Bool,
            }],
            return_type: Type::Custom("Result<Int, Bool>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("b".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(true)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Ok".into())),
                            args: vec![Expr::Literal(Literal::Int(1))],
                        },
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(false)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Err".into())),
                            args: vec![Expr::Literal(Literal::Bool(true))],
                        },
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&good_res_unify).is_ok());

        // Result match arms Ok(1) vs Ok(true) rejected
        let bad_res_match = FunctionDecl {
            name: "bad_res_match".into(),
            params: vec![FunctionParam {
                name: "b".into(),
                ty: Type::Bool,
            }],
            return_type: Type::Custom("Result<Int, Bool>".into()),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("b".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(true)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Ok".into())),
                            args: vec![Expr::Literal(Literal::Int(1))],
                        },
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(false)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Ok".into())),
                            args: vec![Expr::Literal(Literal::Bool(true))],
                        },
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_res_match).is_err());
    }

    #[test]
    fn nested_result_pattern_binding_and_exhaustiveness() {
        let nested_ty = Type::Custom("Result<Result<Int, Bool>, Decimal>".into());

        // Exhaustive nested match with exact inner variable types
        let good = FunctionDecl {
            name: "nested_ok".into(),
            params: vec![FunctionParam {
                name: "r".into(),
                ty: nested_ty.clone(),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("r".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: Some("Result".into()),
                            variant_name: "Ok".into(),
                            fields: vec![Pattern::Variant {
                                enum_name: None,
                                variant_name: "Ok".into(),
                                fields: vec![Pattern::Ident("n".into())],
                            }],
                        },
                        body: Expr::BinaryOp {
                            left: Box::new(Expr::Ident("n".into())),
                            op: BinaryOperator::Add,
                            right: Box::new(Expr::Literal(Literal::Int(1))),
                        },
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Ok".into(),
                            fields: vec![Pattern::Variant {
                                enum_name: Some("Result".into()),
                                variant_name: "Err".into(),
                                fields: vec![Pattern::Ident("flag".into())],
                            }],
                        },
                        body: Expr::Match {
                            target: Box::new(Expr::Ident("flag".into())),
                            arms: vec![
                                axiom_ast::MatchArm {
                                    pattern: Pattern::Literal(Literal::Bool(true)),
                                    body: Expr::Literal(Literal::Int(1)),
                                },
                                axiom_ast::MatchArm {
                                    pattern: Pattern::Literal(Literal::Bool(false)),
                                    body: Expr::Literal(Literal::Int(0)),
                                },
                            ],
                        },
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Err".into(),
                            fields: vec![Pattern::Ident("d".into())],
                        },
                        body: Expr::Match {
                            target: Box::new(Expr::BinaryOp {
                                left: Box::new(Expr::Ident("d".into())),
                                op: BinaryOperator::GreaterThan,
                                right: Box::new(Expr::Literal(Literal::Decimal(0))),
                            }),
                            arms: vec![
                                axiom_ast::MatchArm {
                                    pattern: Pattern::Literal(Literal::Bool(true)),
                                    body: Expr::Literal(Literal::Int(2)),
                                },
                                axiom_ast::MatchArm {
                                    pattern: Pattern::Literal(Literal::Bool(false)),
                                    body: Expr::Literal(Literal::Int(3)),
                                },
                            ],
                        },
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&good).is_ok());

        // Non-exhaustive: missing Ok(Err(_))
        let missing_inner = FunctionDecl {
            name: "missing_inner".into(),
            params: vec![FunctionParam {
                name: "r".into(),
                ty: nested_ty.clone(),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("r".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Ok".into(),
                            fields: vec![Pattern::Variant {
                                enum_name: None,
                                variant_name: "Ok".into(),
                                fields: vec![Pattern::Ident("n".into())],
                            }],
                        },
                        body: Expr::Ident("n".into()),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Err".into(),
                            fields: vec![Pattern::Wildcard],
                        },
                        body: Expr::Literal(Literal::Int(0)),
                    },
                ],
            },
            is_ghost: false,
        };
        let err = check_function_types(&missing_inner).expect_err("missing Ok(Err) must fail");
        assert!(err.message.contains("Ok"), "got: {}", err.message);

        // Wrong inner binding type: `d` is Decimal, not Int
        let bad_binding = FunctionDecl {
            name: "bad_binding".into(),
            params: vec![FunctionParam {
                name: "r".into(),
                ty: nested_ty,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("r".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Ok".into(),
                            fields: vec![Pattern::Wildcard],
                        },
                        body: Expr::Literal(Literal::Int(0)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Err".into(),
                            fields: vec![Pattern::Ident("d".into())],
                        },
                        body: Expr::Ident("d".into()),
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_binding).is_err());
    }

    #[test]
    fn constructor_call_arity_and_bare_identifiers_enforced() {
        for (name, args) in [
            ("Some", vec![]),
            (
                "Some",
                vec![
                    Expr::Literal(Literal::Int(1)),
                    Expr::Literal(Literal::Int(2)),
                ],
            ),
            ("Ok", vec![]),
            (
                "Err",
                vec![
                    Expr::Literal(Literal::Int(1)),
                    Expr::Literal(Literal::Int(2)),
                ],
            ),
            ("None", vec![Expr::Literal(Literal::Int(1))]),
        ] {
            let f = FunctionDecl {
                name: "bad_ctor".into(),
                params: vec![],
                return_type: Type::Int,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Call {
                    callee: Box::new(Expr::Ident(name.into())),
                    args,
                },
                is_ghost: false,
            };
            let err = check_function_types(&f)
                .unwrap_err_or_else(|| panic!("expected arity error for `{name}`"));
            assert!(
                err.message.contains("constructor"),
                "unexpected error for `{name}`: {}",
                err.message
            );
        }

        // Bare Some / Ok / Err as standalone value identifiers must fail
        for bare in ["Some", "Ok", "Err"] {
            let f = FunctionDecl {
                name: "bare_ctor".into(),
                params: vec![],
                return_type: Type::Int,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Ident(bare.into()),
                is_ghost: false,
            };
            let err = check_function_types(&f)
                .unwrap_err_or_else(|| panic!("expected error for bare `{bare}`"));
            assert!(
                err.message.contains("requires 1 argument"),
                "unexpected error for bare `{bare}`: {}",
                err.message
            );
        }

        // Qualified Option.Some / Result.Ok / Result.Err / Option.None arity checks
        for (en, vn, args) in [
            ("Option", "Some", vec![]),
            ("Option", "None", vec![Expr::Literal(Literal::Int(1))]),
            (
                "Result",
                "Ok",
                vec![
                    Expr::Literal(Literal::Int(1)),
                    Expr::Literal(Literal::Int(2)),
                ],
            ),
            ("Result", "Err", vec![]),
        ] {
            let f = FunctionDecl {
                name: "bad_qual_ctor".into(),
                params: vec![],
                return_type: Type::Int,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Call {
                    callee: Box::new(Expr::FieldAccess {
                        target: Box::new(Expr::Ident(en.into())),
                        field: vn.into(),
                    }),
                    args,
                },
                is_ghost: false,
            };
            assert!(
                check_function_types(&f).is_err(),
                "expected arity error for {en}.{vn}"
            );
        }

        // Pattern arity and target type mismatch
        let bad_pat_on_int = FunctionDecl {
            name: "bad_pat_on_int".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("x".into())),
                arms: vec![axiom_ast::MatchArm {
                    pattern: Pattern::Variant {
                        enum_name: None,
                        variant_name: "Some".into(),
                        fields: vec![Pattern::Wildcard],
                    },
                    body: Expr::Literal(Literal::Int(0)),
                }],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_pat_on_int).is_err());

        let bad_pat_arity = FunctionDecl {
            name: "bad_pat_arity".into(),
            params: vec![FunctionParam {
                name: "o".into(),
                ty: Type::Custom("Option<Int>".into()),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("o".into())),
                arms: vec![
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "Some".into(),
                            fields: vec![Pattern::Wildcard, Pattern::Wildcard],
                        },
                        body: Expr::Literal(Literal::Int(1)),
                    },
                    axiom_ast::MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "None".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Int(0)),
                    },
                ],
            },
            is_ghost: false,
        };
        assert!(check_function_types(&bad_pat_arity).is_err());
    }

    #[test]
    fn binary_is_strict_for_option_and_result_and_preserves_user_enums() {
        let mk_is_fn = |param_ty: Type, right: Expr| FunctionDecl {
            name: "test_is".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: param_ty,
            }],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                left: Box::new(Expr::Ident("x".into())),
                op: BinaryOperator::Is,
                right: Box::new(right),
            },
            is_ghost: false,
        };

        // Accepted
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Option<Int>".into()),
            Expr::Ident("Some".into())
        ))
        .is_ok());
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Option<Int>".into()),
            Expr::FieldAccess {
                target: Box::new(Expr::Ident("Option".into())),
                field: "None".into(),
            }
        ))
        .is_ok());
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Result<Int, Bool>".into()),
            Expr::Ident("Ok".into())
        ))
        .is_ok());
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Result<Int, Bool>".into()),
            Expr::FieldAccess {
                target: Box::new(Expr::Ident("Result".into())),
                field: "Err".into(),
            }
        ))
        .is_ok());

        // Rejected
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Result<Int, Int>".into()),
            Expr::Ident("Some".into())
        ))
        .is_err());
        assert!(check_function_types(&mk_is_fn(Type::Int, Expr::Ident("Some".into()))).is_err());
        assert!(check_function_types(&mk_is_fn(
            Type::Custom("Option<Int>".into()),
            Expr::Ident("Ok".into())
        ))
        .is_err());
        assert!(check_function_types(&mk_is_fn(Type::Int, Expr::Ident("Err".into()))).is_err());
        assert!(check_function_types(&mk_is_fn(
            Type::Int,
            Expr::FieldAccess {
                target: Box::new(Expr::Ident("Option".into())),
                field: "Some".into(),
            }
        ))
        .is_err());

        // User-defined enum with Ok / Err variants still works!
        let user_enum_mod = Module {
            types: vec![TypeDef::Enum {
                name: "MyStatus".into(),
                variants: vec![
                    axiom_ast::VariantDef {
                        name: "Ok".into(),
                        fields: vec![],
                    },
                    axiom_ast::VariantDef {
                        name: "Err".into(),
                        fields: vec![axiom_ast::FieldDef {
                            name: "code".into(),
                            ty: Type::Int,
                        }],
                    },
                ],
            }],
            effects: vec![],
            functions: vec![
                mk_is_fn(Type::Custom("MyStatus".into()), Expr::Ident("Ok".into())),
                FunctionDecl {
                    name: "mk_ok".into(),
                    params: vec![],
                    return_type: Type::Custom("MyStatus".into()),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Ident("Ok".into()),
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "mk_err".into(),
                    params: vec![],
                    return_type: Type::Custom("MyStatus".into()),
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Call {
                        callee: Box::new(Expr::Ident("Err".into())),
                        args: vec![Expr::Literal(Literal::Int(42))],
                    },
                    is_ghost: false,
                },
                FunctionDecl {
                    name: "match_status".into(),
                    params: vec![FunctionParam {
                        name: "s".into(),
                        ty: Type::Custom("MyStatus".into()),
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: Expr::Match {
                        target: Box::new(Expr::Ident("s".into())),
                        arms: vec![
                            axiom_ast::MatchArm {
                                pattern: Pattern::Ident("Ok".into()),
                                body: Expr::Literal(Literal::Int(0)),
                            },
                            axiom_ast::MatchArm {
                                pattern: Pattern::Variant {
                                    enum_name: None,
                                    variant_name: "Err".into(),
                                    fields: vec![Pattern::Ident("code".into())],
                                },
                                body: Expr::Ident("code".into()),
                            },
                        ],
                    },
                    is_ghost: false,
                },
            ],
        };
        assert!(check_module_types(&user_enum_mod).is_ok());
    }

    #[test]
    fn type_has_invariants_recurses_through_option_result_and_enum() {
        let module = Module {
            types: vec![
                TypeDef::Record {
                    name: "Pos".into(),
                    fields: vec![axiom_ast::FieldDef {
                        name: "v".into(),
                        ty: Type::Int,
                    }],
                    invariants: vec![Expr::BinaryOp {
                        left: Box::new(Expr::Ident("v".into())),
                        op: BinaryOperator::GreaterThan,
                        right: Box::new(Expr::Literal(Literal::Int(0))),
                    }],
                },
                TypeDef::Enum {
                    name: "Wrap".into(),
                    variants: vec![
                        axiom_ast::VariantDef {
                            name: "Empty".into(),
                            fields: vec![],
                        },
                        axiom_ast::VariantDef {
                            name: "HasPos".into(),
                            fields: vec![axiom_ast::FieldDef {
                                name: "p".into(),
                                ty: Type::Custom("Pos".into()),
                            }],
                        },
                    ],
                },
            ],
            effects: vec![],
            functions: vec![],
        };
        let ctx = ModuleContext::from_module(&module);
        assert!(ctx.type_has_invariants(&Type::Custom("Pos".into())));
        assert!(ctx.type_has_invariants(&Type::Custom("Option<Pos>".into())));
        assert!(ctx.type_has_invariants(&Type::Custom("Result<Pos, Int>".into())));
        assert!(ctx.type_has_invariants(&Type::Custom("Result<Int, Option<Pos>>".into())));
        assert!(ctx.type_has_invariants(&Type::Custom("Wrap".into())));
        assert!(!ctx.type_has_invariants(&Type::Custom("Option<Int>".into())));
        assert!(!ctx.type_has_invariants(&Type::Custom("Result<Int, Bool>".into())));
        assert!(ctx.type_has_invariants(&Type::make_list(Type::Custom("Pos".into()))));
        assert!(
            ctx.type_has_invariants(&Type::make_option(Type::make_list(Type::Custom(
                "Pos".into()
            ))))
        );
        assert!(!ctx.type_has_invariants(&Type::make_list(Type::Int)));
    }

    #[test]
    fn list_literals_and_indexing_typecheck() {
        let valid_list = FunctionDecl {
            name: "nums".into(),
            params: vec![],
            return_type: Type::make_list(Type::Int),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::ListLit(vec![
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Int(2)),
            ]),
            is_ghost: false,
        };
        assert!(check_function_types(&valid_list).is_ok());

        let empty_list = FunctionDecl {
            name: "empty".into(),
            params: vec![],
            return_type: Type::make_list(Type::Int),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::ListLit(vec![]),
            is_ghost: false,
        };
        assert!(check_function_types(&empty_list).is_ok());

        let heterogeneous = FunctionDecl {
            name: "mixed".into(),
            params: vec![],
            return_type: Type::make_list(Type::Int),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::ListLit(vec![
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Bool(true)),
            ]),
            is_ghost: false,
        };
        let err = check_function_types(&heterogeneous).expect_err("heterogeneous list must fail");
        assert!(
            err.message.contains("incompatible types"),
            "unexpected error: {}",
            err.message
        );

        let valid_index = FunctionDecl {
            name: "at".into(),
            params: vec![
                FunctionParam {
                    name: "xs".into(),
                    ty: Type::make_list(Type::Int),
                },
                FunctionParam {
                    name: "i".into(),
                    ty: Type::Int,
                },
            ],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Index {
                target: Box::new(Expr::Ident("xs".into())),
                index: Box::new(Expr::Ident("i".into())),
            },
            is_ghost: false,
        };
        assert!(check_function_types(&valid_index).is_ok());

        let index_non_list = FunctionDecl {
            name: "idx_int".into(),
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Index {
                target: Box::new(Expr::Ident("x".into())),
                index: Box::new(Expr::Literal(Literal::Int(0))),
            },
            is_ghost: false,
        };
        let err = check_function_types(&index_non_list).expect_err("indexing non-list must fail");
        assert!(
            err.message.contains("non-list"),
            "unexpected error: {}",
            err.message
        );

        let index_non_int = FunctionDecl {
            name: "idx_bool".into(),
            params: vec![FunctionParam {
                name: "xs".into(),
                ty: Type::make_list(Type::Int),
            }],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Index {
                target: Box::new(Expr::Ident("xs".into())),
                index: Box::new(Expr::Literal(Literal::Bool(true))),
            },
            is_ghost: false,
        };
        let err = check_function_types(&index_non_int).expect_err("non-Int index must fail");
        assert!(
            err.message.contains("index must be `Int`"),
            "unexpected error: {}",
            err.message
        );
    }

    #[test]
    fn list_builtins_and_user_shadowing() {
        let mk_list_fn =
            |name: &str, params: Vec<FunctionParam>, ret: Type, body: Expr| FunctionDecl {
                name: name.into(),
                params,
                return_type: ret,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body,
                is_ghost: false,
            };

        let xs_param = FunctionParam {
            name: "xs".into(),
            ty: Type::make_list(Type::Int),
        };
        let ys_param = FunctionParam {
            name: "ys".into(),
            ty: Type::make_list(Type::Int),
        };

        // Valid len(xs), xs.len(), push(xs, v), concat(xs, ys)
        assert!(check_function_types(&mk_list_fn(
            "f_len",
            vec![xs_param.clone()],
            Type::Int,
            Expr::Call {
                callee: Box::new(Expr::Ident("len".into())),
                args: vec![Expr::Ident("xs".into())],
            },
        ))
        .is_ok());

        assert!(check_function_types(&mk_list_fn(
            "f_method_len",
            vec![xs_param.clone()],
            Type::Int,
            Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("xs".into())),
                    field: "len".into(),
                }),
                args: vec![],
            },
        ))
        .is_ok());

        assert!(check_function_types(&mk_list_fn(
            "f_push",
            vec![xs_param.clone()],
            Type::make_list(Type::Int),
            Expr::Call {
                callee: Box::new(Expr::Ident("push".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Literal(Literal::Int(3))],
            },
        ))
        .is_ok());

        assert!(check_function_types(&mk_list_fn(
            "f_push_empty",
            vec![],
            Type::make_list(Type::Int),
            Expr::Call {
                callee: Box::new(Expr::Ident("push".into())),
                args: vec![Expr::ListLit(vec![]), Expr::Literal(Literal::Int(1))],
            },
        ))
        .is_ok());

        assert!(check_function_types(&mk_list_fn(
            "f_concat",
            vec![xs_param.clone(), ys_param.clone()],
            Type::make_list(Type::Int),
            Expr::Call {
                callee: Box::new(Expr::Ident("concat".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Ident("ys".into())],
            },
        ))
        .is_ok());

        // Mismatched / invalid calls
        assert!(check_function_types(&mk_list_fn(
            "bad_len_nonlist",
            vec![],
            Type::Int,
            Expr::Call {
                callee: Box::new(Expr::Ident("len".into())),
                args: vec![Expr::Literal(Literal::Int(1))],
            },
        ))
        .is_err());

        assert!(check_function_types(&mk_list_fn(
            "bad_method_len_nonlist",
            vec![FunctionParam {
                name: "x".into(),
                ty: Type::Int,
            }],
            Type::Int,
            Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("x".into())),
                    field: "len".into(),
                }),
                args: vec![],
            },
        ))
        .is_err());

        assert!(check_function_types(&mk_list_fn(
            "bad_method_len_arity",
            vec![xs_param.clone()],
            Type::Int,
            Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("xs".into())),
                    field: "len".into(),
                }),
                args: vec![Expr::Literal(Literal::Int(1))],
            },
        ))
        .is_err());

        assert!(check_function_types(&mk_list_fn(
            "bad_push_elem",
            vec![xs_param.clone()],
            Type::make_list(Type::Int),
            Expr::Call {
                callee: Box::new(Expr::Ident("push".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Literal(Literal::Bool(true))],
            },
        ))
        .is_err());

        assert!(check_function_types(&mk_list_fn(
            "bad_concat_elem",
            vec![
                xs_param,
                FunctionParam {
                    name: "bs".into(),
                    ty: Type::make_list(Type::Bool),
                },
            ],
            Type::make_list(Type::Int),
            Expr::Call {
                callee: Box::new(Expr::Ident("concat".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Ident("bs".into())],
            },
        ))
        .is_err());

        // User-defined `len` shadows builtin
        let shadow_mod = Module {
            types: vec![],
            effects: vec![],
            functions: vec![
                mk_list_fn(
                    "len",
                    vec![FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    Type::Bool,
                    Expr::Literal(Literal::Bool(true)),
                ),
                mk_list_fn(
                    "caller",
                    vec![],
                    Type::Bool,
                    Expr::Call {
                        callee: Box::new(Expr::Ident("len".into())),
                        args: vec![Expr::Literal(Literal::Int(42))],
                    },
                ),
            ],
        };
        assert!(check_module_types(&shadow_mod).is_ok());
    }

    #[test]
    fn forall_and_exists_typecheck() {
        let mk_quant = |is_forall: bool, start: Expr, end: Expr, body: Expr| FunctionDecl {
            name: "q".into(),
            params: vec![FunctionParam {
                name: "xs".into(),
                ty: Type::make_list(Type::Int),
            }],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: if is_forall {
                Expr::Forall {
                    var: "i".into(),
                    start: Box::new(start),
                    end: Box::new(end),
                    body: Box::new(body),
                }
            } else {
                Expr::Exists {
                    var: "i".into(),
                    start: Box::new(start),
                    end: Box::new(end),
                    body: Box::new(body),
                }
            },
            is_ghost: false,
        };

        let valid_body = Expr::BinaryOp {
            left: Box::new(Expr::Index {
                target: Box::new(Expr::Ident("xs".into())),
                index: Box::new(Expr::Ident("i".into())),
            }),
            op: BinaryOperator::GreaterThanOrEqual,
            right: Box::new(Expr::Literal(Literal::Int(0))),
        };
        let len_xs = Expr::Call {
            callee: Box::new(Expr::Ident("len".into())),
            args: vec![Expr::Ident("xs".into())],
        };

        assert!(check_function_types(&mk_quant(
            true,
            Expr::Literal(Literal::Int(0)),
            len_xs.clone(),
            valid_body.clone()
        ))
        .is_ok());
        assert!(check_function_types(&mk_quant(
            false,
            Expr::Literal(Literal::Int(0)),
            len_xs.clone(),
            valid_body.clone()
        ))
        .is_ok());

        // Non-Int bounds rejected
        let err = check_function_types(&mk_quant(
            true,
            Expr::Literal(Literal::Bool(true)),
            len_xs.clone(),
            valid_body.clone(),
        ))
        .expect_err("non-Int start bound must fail");
        assert!(err.message.contains("range start must be `Int`"));

        let err = check_function_types(&mk_quant(
            false,
            Expr::Literal(Literal::Int(0)),
            Expr::Literal(Literal::Bool(false)),
            valid_body,
        ))
        .expect_err("non-Int end bound must fail");
        assert!(err.message.contains("range end must be `Int`"));

        // Non-Bool body rejected
        let err = check_function_types(&mk_quant(
            true,
            Expr::Literal(Literal::Int(0)),
            len_xs,
            Expr::Ident("i".into()),
        ))
        .expect_err("non-Bool body must fail");
        assert!(err.message.contains("body must evaluate to `Bool`"));
    }

    #[test]
    fn typecheck_mul_div_floor_accepts_valid_and_rejects_invalid() {
        let valid_src = r#"
            fn fee_int(a: Int, b: Int, c: Int) -> Int {
                mul_div_floor(a, b, c)
            }
            fn fee_dec(d: Decimal, b: Int, c: Int) -> Decimal {
                mul_div_floor(d, b, c)
            }
            fn fee_dec_lit() -> Decimal {
                mul_div_floor(100.0d, 251, 10000)
            }
        "#;
        let valid_mod = axiom_parser::parse_module(valid_src).expect("valid module parses");
        assert!(check_module_types(&valid_mod).is_ok());

        let invalid_cases = [
            (
                "fn bad_arity_2(a: Int, b: Int) -> Int { mul_div_floor(a, b) }",
                "expects 3 arguments",
            ),
            (
                "fn bad_arity_4(a: Int, b: Int, c: Int) -> Int { mul_div_floor(a, b, c, 1) }",
                "expects 3 arguments",
            ),
            (
                "fn bad_float_arg1(a: Float) -> Float { mul_div_floor(a, 1, 2) }",
                "argument #1 to `mul_div_floor` expects `Int` or `Decimal`",
            ),
            (
                "fn bad_float_lit_arg1() -> Decimal { mul_div_floor(100.0, 251, 10000) }",
                "argument #1 to `mul_div_floor` expects `Int` or `Decimal`",
            ),
            (
                "fn bad_bool_arg1(a: Bool) -> Int { mul_div_floor(a, 1, 2) }",
                "argument #1 to `mul_div_floor` expects `Int` or `Decimal`",
            ),
            (
                "fn bad_str_arg1(a: String) -> Int { mul_div_floor(a, 1, 2) }",
                "argument #1 to `mul_div_floor` expects `Int` or `Decimal`",
            ),
            (
                "type Box = { v: Int } fn bad_rec_arg1(a: Box) -> Int { mul_div_floor(a, 1, 2) }",
                "argument #1 to `mul_div_floor` expects `Int` or `Decimal`",
            ),
            (
                "fn bad_dec_arg2(a: Int, b: Decimal) -> Int { mul_div_floor(a, b, 2) }",
                "argument #2 to `mul_div_floor` expects `Int`",
            ),
            (
                "fn bad_bool_arg3(a: Int, c: Bool) -> Int { mul_div_floor(a, 1, c) }",
                "argument #3 to `mul_div_floor` expects `Int`",
            ),
        ];

        for (src, expected_substr) in invalid_cases {
            let module = axiom_parser::parse_module(src).expect("case parses");
            let err =
                check_module_types(&module).expect_err(&format!("expected type error for: {src}"));
            assert!(
                err.message.contains(expected_substr),
                "case `{src}` produced unexpected message: {}",
                err.message
            );
        }

        // User function shadows built-in `mul_div_floor`
        let shadow_src = r#"
            fn mul_div_floor(x: Bool) -> Bool { x }
            fn caller(v: Bool) -> Bool { mul_div_floor(v) }
        "#;
        let shadow_mod = axiom_parser::parse_module(shadow_src).expect("shadow module parses");
        assert!(check_module_types(&shadow_mod).is_ok());
    }
}
