//! Strict static type checker for Axiom AST.

use std::collections::{HashMap, HashSet};

use axiom_ast::{
    expr_contains_hole, BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type,
    TypeDef, UnaryOperator,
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
        matches!(ty, Type::Custom(name) if self.records_with_invariants.contains(name))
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
                    check_no_unresolved_qualified_type(
                        &field.ty,
                        name,
                        &format!("record `{name}` field `{}`", field.name),
                    )?;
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
                        check_no_unresolved_qualified_type(
                            &field.ty,
                            name,
                            &format!("enum `{name}.{}` field `{}`", variant.name, field.name),
                        )?;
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
                check_no_unresolved_qualified_type(
                    &param.ty,
                    &eff.name,
                    &format!(
                        "effect operation `{}.{}` parameter `{}`",
                        eff.name, op.name, param.name
                    ),
                )?;
            }
            check_no_unresolved_qualified_type(
                &op.return_type,
                &eff.name,
                &format!("effect operation `{}.{}` return type", eff.name, op.name),
            )?;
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
            check_no_unresolved_qualified_type(
                &param.ty,
                &func.name,
                &format!("function `{}` parameter `{}`", func.name, param.name),
            )?;
        }
        check_no_unresolved_qualified_type(
            &func.return_type,
            &func.name,
            &format!("function `{}` return type", func.name),
        )?;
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
                match infer_expr_type_with_mode(inv, &mut inv_env, &ctx, true) {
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
    let ctx = validate_module_declarations_and_invariants(module)?;
    for func in &module.functions {
        check_function_types_with_ctx(func, &ctx)?;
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
        match infer_expr_type_with_mode(req, &mut req_env, ctx, true) {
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
        match infer_expr_type_with_mode(ens, &mut ens_env, ctx, true) {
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

    match infer_expr_type_with_mode(&func.body, &mut env, ctx, func.is_ghost) {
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

fn infer_expr_type_with_mode(
    expr: &Expr,
    env: &mut HashMap<String, Type>,
    ctx: &ModuleContext,
    allow_ghost: bool,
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
                Ok(ty.clone())
            } else if name == "Ok" || name == "Err" {
                Ok(Type::Custom("Result".to_string()))
            } else if name == "Some" || name == "None" {
                Ok(Type::Custom("Option".to_string()))
            } else {
                // Check if it corresponds to an enum unit variant
                for (enum_name, variants) in &ctx.enums {
                    if let Some(fields) = variants.get(name) {
                        if fields.is_empty() {
                            return Ok(Type::Custom(enum_name.clone()));
                        }
                    }
                }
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
            for s in statements {
                infer_expr_type_with_mode(s, &mut block_env, ctx, allow_ghost)?;
            }
            if let Some(t) = tail {
                infer_expr_type_with_mode(t, &mut block_env, ctx, allow_ghost)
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
                        if name_str == "Ok" || name_str == "Err" {
                            matches!(&l, Type::Custom(s) if s.starts_with("Result"))
                        } else if name_str == "Some" || name_str == "None" {
                            matches!(&l, Type::Custom(s) if s.starts_with("Option"))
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
            let mut first_ty = None;
            for arm in arms {
                let mut arm_env = env.clone();
                bind_pattern_types(&arm.pattern, &target_ty, &mut arm_env, ctx)?;
                let arm_ty = infer_expr_type_with_mode(&arm.body, &mut arm_env, ctx, allow_ghost)?;
                if let Some(ref prev_ty) = first_ty {
                    if !is_type_compatible(prev_ty, &arm_ty)
                        && !is_type_compatible(&arm_ty, prev_ty)
                    {
                        return Err(format!(
                            "match arms return incompatible types `{:?}` and `{:?}`",
                            prev_ty, arm_ty
                        ));
                    }
                } else {
                    first_ty = Some(arm_ty);
                }
            }
            check_match_exhaustiveness(&target_ty, arms, ctx)?;
            Ok(first_ty.unwrap_or(Type::Unit))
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
        Expr::RecordUpdate { base, updates } => {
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
            let Type::Custom(ref name) = base_ty else {
                return Err(format!(
                    "cannot perform record update on non-record type `{base_ty:?}`"
                ));
            };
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
            for arg in args {
                arg_types.push(infer_expr_type_with_mode(arg, env, ctx, allow_ghost)?);
            }
            if let Expr::Ident(ref callee_name) = **callee {
                if !allow_ghost && ctx.ghost_functions.contains(callee_name) {
                    return Err(format!(
                        "cannot call ghost function `{}` from a non-ghost function body",
                        callee_name
                    ));
                }
                if callee_name == "Ok" || callee_name == "Err" {
                    return Ok(Type::Custom("Result".to_string()));
                }
                if callee_name == "Some" || callee_name == "None" {
                    return Ok(Type::Custom("Option".to_string()));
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
                    return Err(format!("undefined callee `{target_name}.{field}`"));
                }
                return Err(format!("cannot call unknown method `{field}`"));
            }
            Err("invalid call target".into())
        }
        Expr::Raw(_) => Err("Expr::Raw cannot be safely typechecked".into()),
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

fn parse_type_str(s: &str) -> Type {
    match s.trim() {
        "Int" => Type::Int,
        "Float" => Type::Float,
        "Decimal" => Type::Decimal,
        "Bool" => Type::Bool,
        "String" => Type::String,
        "()" => Type::Unit,
        other => Type::Custom(other.to_string()),
    }
}

fn extract_first_type_arg(ty: &Type) -> Option<Type> {
    if let Type::Custom(ref s) = ty {
        if let Some(start) = s.find('<') {
            if let Some(end) = s.rfind('>') {
                let inner = &s[start + 1..end];
                let first = inner.split(',').next()?.trim();
                return Some(parse_type_str(first));
            }
        }
    }
    None
}

fn extract_second_type_arg(ty: &Type) -> Option<Type> {
    if let Type::Custom(ref s) = ty {
        if let Some(start) = s.find('<') {
            if let Some(end) = s.rfind('>') {
                let inner = &s[start + 1..end];
                let mut parts = inner.split(',');
                let _ = parts.next()?;
                let second = parts.next()?.trim();
                return Some(parse_type_str(second));
            }
        }
    }
    None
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
                if variant_name == "Some" {
                    if let Some(inner_ty) = extract_first_type_arg(target_ty) {
                        if let Some(first_field) = fields.first() {
                            return bind_pattern_types(first_field, &inner_ty, env, ctx);
                        }
                    }
                    for pat in fields {
                        if let Pattern::Ident(pname) = pat {
                            env.insert(pname.clone(), Type::Int);
                        }
                    }
                    return Ok(());
                }
                if variant_name == "None" {
                    return Ok(());
                }
                if variant_name == "Ok" {
                    if let Some(inner_ty) = extract_first_type_arg(target_ty) {
                        if let Some(first_field) = fields.first() {
                            return bind_pattern_types(first_field, &inner_ty, env, ctx);
                        }
                    }
                    return Ok(());
                }
                if variant_name == "Err" {
                    if let Some(inner_ty) = extract_second_type_arg(target_ty) {
                        if let Some(first_field) = fields.first() {
                            return bind_pattern_types(first_field, &inner_ty, env, ctx);
                        }
                    }
                    return Ok(());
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
                if (enum_name == "Option" || enum_name.starts_with("Option<")) && name == "None" {
                    return false;
                }
            }
            true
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
    if arms
        .iter()
        .any(|arm| is_pattern_irrefutable(&arm.pattern, target_ty, ctx))
    {
        return Ok(());
    }

    match target_ty {
        Type::Bool => {
            let mut has_true = false;
            let mut has_false = false;
            for arm in arms {
                match &arm.pattern {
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
        Type::Custom(enum_name) if ctx.enums.contains_key(enum_name) => {
            let variants = &ctx.enums[enum_name];
            let mut covered: HashSet<&str> = HashSet::new();
            for arm in arms {
                match &arm.pattern {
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
            if missing.is_empty() {
                Ok(())
            } else {
                missing.sort_unstable();
                Err(format!(
                    "non-exhaustive match on enum `{enum_name}`: missing variant(s): {}",
                    missing.join(", ")
                ))
            }
        }
        Type::Custom(s) if s == "Option" || s.starts_with("Option<") => {
            let inner_ty = extract_first_type_arg(target_ty);
            let mut has_some = false;
            let mut has_none = false;
            for arm in arms {
                match &arm.pattern {
                    Pattern::Ident(name) if name == "None" => has_none = true,
                    Pattern::Variant {
                        enum_name,
                        variant_name,
                        fields,
                    } if enum_name.is_none() || enum_name.as_deref() == Some("Option") => {
                        if variant_name == "None" && fields.is_empty() {
                            has_none = true;
                        } else if variant_name == "Some" && fields.len() == 1 {
                            let sub_ok = match inner_ty {
                                Some(ref ty) => is_pattern_irrefutable(&fields[0], ty, ctx),
                                None => matches!(&fields[0], Pattern::Wildcard | Pattern::Ident(_)),
                            };
                            if sub_ok {
                                has_some = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if has_some && has_none {
                Ok(())
            } else {
                let mut missing = Vec::new();
                if !has_none {
                    missing.push("None");
                }
                if !has_some {
                    missing.push("Some");
                }
                Err(format!(
                    "non-exhaustive match on `{s}`: missing variant(s): {}",
                    missing.join(", ")
                ))
            }
        }
        Type::Custom(s) if s == "Result" || s.starts_with("Result<") => {
            let ok_ty = extract_first_type_arg(target_ty);
            let err_ty = extract_second_type_arg(target_ty);
            let mut has_ok = false;
            let mut has_err = false;
            for arm in arms {
                if let Pattern::Variant {
                    enum_name,
                    variant_name,
                    fields,
                } = &arm.pattern
                {
                    if enum_name.is_none() || enum_name.as_deref() == Some("Result") {
                        if variant_name == "Ok" && fields.len() == 1 {
                            let sub_ok = match ok_ty {
                                Some(ref ty) => is_pattern_irrefutable(&fields[0], ty, ctx),
                                None => matches!(&fields[0], Pattern::Wildcard | Pattern::Ident(_)),
                            };
                            if sub_ok {
                                has_ok = true;
                            }
                        } else if variant_name == "Err" && fields.len() == 1 {
                            let sub_ok = match err_ty {
                                Some(ref ty) => is_pattern_irrefutable(&fields[0], ty, ctx),
                                None => matches!(&fields[0], Pattern::Wildcard | Pattern::Ident(_)),
                            };
                            if sub_ok {
                                has_err = true;
                            }
                        }
                    }
                }
            }
            if has_ok && has_err {
                Ok(())
            } else {
                let mut missing = Vec::new();
                if !has_err {
                    missing.push("Err");
                }
                if !has_ok {
                    missing.push("Ok");
                }
                Err(format!(
                    "non-exhaustive match on `{s}`: missing variant(s): {}",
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
    if expected == actual {
        return true;
    }
    match (expected, actual) {
        (Type::Float, Type::Int) => true,
        (Type::Custom(e), Type::Custom(a)) => {
            if e == a {
                return true;
            }
            if e.starts_with("Result") && a.starts_with("Result") {
                return true;
            }
            if e.starts_with("Option") && a.starts_with("Option") {
                return true;
            }
            false
        }
        _ => false,
    }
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
}
