//! Lexically scoped type environment and expression type inference.
//!
//! Provides a unified, sound type checker for both SMT verification and code generation,
//! preventing name collisions across functions and accurately tracking local variable types.

use std::collections::HashMap;

use crate::{BinaryOperator, Expr, FunctionDecl, Literal, Module, Type, TypeDef, UnaryOperator};

/// 词法作用域类型环境，支持局部变量、参数、遮蔽 (shadowing) 与跨语句类型推导
#[derive(Debug, Clone)]
pub struct TypeEnv<'a> {
    module: &'a Module,
    current_func: Option<&'a FunctionDecl>,
    typed: Option<&'a crate::TypedModule<'a>>,
    scopes: Vec<HashMap<String, Type>>,
}

impl<'a> TypeEnv<'a> {
    /// 为指定模块与当前函数构造初始类型环境
    pub fn new(module: &'a Module, current_func: Option<&'a FunctionDecl>) -> Self {
        let mut root_scope = HashMap::new();
        if let Some(func) = current_func {
            for param in &func.params {
                root_scope.insert(param.name.clone(), param.ty.clone());
            }
            root_scope.insert("result".to_string(), func.return_type.clone());
        }

        Self {
            module,
            current_func,
            typed: None,
            scopes: vec![root_scope],
        }
    }

    pub fn with_types(mut self, typed: Option<&'a crate::TypedModule<'a>>) -> Self {
        self.typed = typed.filter(|t| std::ptr::eq(t.module(), self.module));
        self
    }

    /// 进入新的词法作用域块
    pub fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    /// 退出当前词法作用域块
    pub fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    /// 在当前最顶层作用域中注册局部变量类型（支持同名变量遮蔽）
    pub fn insert(&mut self, name: String, ty: Type) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, ty);
        }
    }

    /// 从当前作用域逐级向外查找符号类型
    pub fn lookup(&self, name: &str) -> Option<Type> {
        for scope in self.scopes.iter().rev() {
            if let Some(ty) = scope.get(name) {
                return Some(ty.clone());
            }
        }
        None
    }

    /// 获取当前函数
    pub fn current_func(&self) -> Option<&'a FunctionDecl> {
        self.current_func
    }

    /// 获取所属模块
    pub fn module(&self) -> &'a Module {
        self.module
    }

    /// 递归将模式绑定的标识符（含 Enum Variant 载荷字段）注入当前类型环境
    pub fn bind_pattern_into(&mut self, pattern: &crate::Pattern, expected_ty: Option<&Type>) {
        match pattern {
            crate::Pattern::Ident(id) => {
                if let Some(ty) = expected_ty {
                    self.insert(id.clone(), ty.clone());
                }
            }
            crate::Pattern::Variant {
                enum_name,
                variant_name,
                fields,
            } => {
                let resolved_variant =
                    self.resolve_variant_def(enum_name.as_deref(), expected_ty, variant_name);
                if let Some(variant) = resolved_variant {
                    for (pat, field_def) in fields.iter().zip(variant.fields.iter()) {
                        self.bind_pattern_into(pat, Some(&field_def.ty));
                    }
                } else if let Some(exp) = expected_ty {
                    if let Some(inner) = exp.as_option_inner() {
                        if variant_name == "Some"
                            && fields.len() == 1
                            && matches!(enum_name.as_deref(), None | Some("Option"))
                        {
                            self.bind_pattern_into(&fields[0], Some(&inner));
                        }
                    } else if let Some((ok_ty, err_ty)) = exp.as_result_parts() {
                        if fields.len() == 1
                            && matches!(enum_name.as_deref(), None | Some("Result"))
                        {
                            if variant_name == "Ok" {
                                self.bind_pattern_into(&fields[0], Some(&ok_ty));
                            } else if variant_name == "Err" {
                                self.bind_pattern_into(&fields[0], Some(&err_ty));
                            }
                        }
                    }
                }
            }
            crate::Pattern::Wildcard | crate::Pattern::Literal(_) => {}
        }
    }

    fn resolve_variant_def(
        &self,
        enum_name: Option<&str>,
        expected_ty: Option<&Type>,
        variant_name: &str,
    ) -> Option<&'a crate::VariantDef> {
        let target_enum = enum_name.or(match expected_ty {
            Some(Type::Custom(name)) => Some(name.as_str()),
            _ => None,
        });

        if let Some(ename) = target_enum {
            for ty_def in &self.module.types {
                if let TypeDef::Enum { name, variants } = ty_def {
                    if name == ename {
                        return variants.iter().find(|v| v.name == variant_name);
                    }
                }
            }
            return None;
        }

        // Fallback: unique enum variant lookup in module.types
        let mut matches = Vec::new();
        for ty_def in &self.module.types {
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

    fn has_user_enum(&self, enum_name: &str) -> bool {
        self.module
            .types
            .iter()
            .any(|ty_def| matches!(ty_def, TypeDef::Enum { name, .. } if name == enum_name))
    }

    fn has_user_enum_unit_variant(&self, variant_name: &str) -> bool {
        self.module.types.iter().any(|ty_def| {
            matches!(
                ty_def,
                TypeDef::Enum { variants, .. }
                    if variants.iter().any(|v| v.name == variant_name && v.fields.is_empty())
            )
        })
    }

    fn has_user_enum_variant(&self, variant_name: &str) -> bool {
        self.module.types.iter().any(|ty_def| {
            matches!(
                ty_def,
                TypeDef::Enum { variants, .. }
                    if variants.iter().any(|v| v.name == variant_name)
            )
        })
    }

    /// 推导任意表达式的静态类型
    pub fn infer_type(&self, expr: &Expr) -> Option<Type> {
        if let Some(ty) = self.typed.and_then(|t| t.resolved_type(expr)) {
            return Some(ty);
        }
        match expr {
            Expr::Literal(lit) => match lit {
                Literal::Int(_) => Some(Type::Int),
                Literal::Float(_) => Some(Type::Float),
                Literal::Decimal(_) => Some(Type::Decimal),
                Literal::Bool(_) => Some(Type::Bool),
                Literal::String(_) => Some(Type::String),
                Literal::Unit => Some(Type::Unit),
            },
            Expr::Ident(name) => {
                if let Some(ty) = self.lookup(name) {
                    Some(ty)
                } else if name == "None" && !self.has_user_enum_unit_variant("None") {
                    Some(Type::make_option(Type::Custom("_".into())))
                } else {
                    None
                }
            }
            Expr::Hole(_) => None,
            Expr::BinaryOp { left, op, right } => {
                match op {
                    BinaryOperator::Equal
                    | BinaryOperator::NotEqual
                    | BinaryOperator::LessThan
                    | BinaryOperator::LessThanOrEqual
                    | BinaryOperator::GreaterThan
                    | BinaryOperator::GreaterThanOrEqual
                    | BinaryOperator::Is
                    | BinaryOperator::And
                    | BinaryOperator::Or
                    | BinaryOperator::Implies => Some(Type::Bool),
                    BinaryOperator::Add | BinaryOperator::Subtract | BinaryOperator::Modulo => {
                        let lt = self.infer_type(left);
                        let rt = self.infer_type(right);

                        // Decimal 加减取模规则：仅当两侧均为 Decimal，或一侧为 Decimal 且另一侧为 Float 字面量时推导为 Decimal
                        let left_is_dec_or_lit = lt == Some(Type::Decimal)
                            || matches!(left.as_ref(), Expr::Literal(Literal::Float(_)));
                        let right_is_dec_or_lit = rt == Some(Type::Decimal)
                            || matches!(right.as_ref(), Expr::Literal(Literal::Float(_)));
                        if (lt == Some(Type::Decimal) && right_is_dec_or_lit)
                            || (rt == Some(Type::Decimal) && left_is_dec_or_lit)
                        {
                            return Some(Type::Decimal);
                        }
                        if lt == Some(Type::Decimal) || rt == Some(Type::Decimal) {
                            return None;
                        }
                        if lt == Some(Type::Float) || rt == Some(Type::Float) {
                            return Some(Type::Float);
                        }
                        if lt == Some(Type::Int) || rt == Some(Type::Int) {
                            return Some(Type::Int);
                        }
                        None
                    }
                    BinaryOperator::Multiply | BinaryOperator::Divide => {
                        let lt = self.infer_type(left);
                        let rt = self.infer_type(right);

                        // Decimal 乘除规则：
                        // 1. Decimal 与 Decimal 运算得到 Decimal
                        // 2. Decimal 与 Int 运算得到 Decimal
                        // 3. Int 与 Decimal 运算得到 Decimal
                        if lt == Some(Type::Decimal) || rt == Some(Type::Decimal) {
                            return Some(Type::Decimal);
                        }
                        if lt == Some(Type::Float) || rt == Some(Type::Float) {
                            return Some(Type::Float);
                        }
                        if lt == Some(Type::Int) || rt == Some(Type::Int) {
                            return Some(Type::Int);
                        }
                        None
                    }
                }
            }
            Expr::UnaryOp { op, operand } => match op {
                UnaryOperator::Not => Some(Type::Bool),
                UnaryOperator::Negate => self.infer_type(operand),
            },
            Expr::Let { .. } => Some(Type::Unit),
            Expr::Block { statements, tail } => {
                let mut child_env = self.clone();
                child_env.push_scope();
                for stmt in statements {
                    if let Expr::Let { name, value } = stmt {
                        if let Some(v_ty) = child_env.infer_type(value) {
                            child_env.insert(name.clone(), v_ty);
                        }
                    }
                }
                if let Some(tail_expr) = tail {
                    child_env.infer_type(tail_expr)
                } else {
                    Some(Type::Unit)
                }
            }
            Expr::Call { callee, args } => {
                match callee.as_ref() {
                    Expr::Ident(func_name) => {
                        for f in &self.module.functions {
                            if &f.name == func_name {
                                return Some(f.return_type.clone());
                            }
                        }
                        if self.lookup(func_name).is_none() {
                            if args.len() == 1 && !self.has_user_enum_variant(func_name) {
                                let arg_ty = self
                                    .infer_type(&args[0])
                                    .unwrap_or_else(|| Type::Custom("_".into()));
                                match func_name.as_str() {
                                    "Some" => return Some(Type::make_option(arg_ty)),
                                    "Ok" => {
                                        return Some(Type::make_result(
                                            arg_ty,
                                            Type::Custom("_".into()),
                                        ))
                                    }
                                    "Err" => {
                                        return Some(Type::make_result(
                                            Type::Custom("_".into()),
                                            arg_ty,
                                        ))
                                    }
                                    _ => {}
                                }
                            }
                            match func_name.as_str() {
                                "len" if args.len() == 1 => return Some(Type::Int),
                                "push" if args.len() == 2 => {
                                    let list_inner = self
                                        .infer_type(&args[0])
                                        .and_then(|t| t.as_list_inner())?;
                                    let val_ty = self
                                        .infer_type(&args[1])
                                        .unwrap_or_else(|| Type::Custom("_".into()));
                                    let unified =
                                        crate::unify_inferred_types(&list_inner, &val_ty)?;
                                    return Some(Type::make_list(unified));
                                }
                                "concat" if args.len() == 2 => {
                                    let t1 = self.infer_type(&args[0])?;
                                    let t2 = self.infer_type(&args[1])?;
                                    if t1.as_list_inner().is_none() || t2.as_list_inner().is_none()
                                    {
                                        return None;
                                    }
                                    return crate::unify_inferred_types(&t1, &t2);
                                }
                                "mul_div_floor" if args.len() == 3 => {
                                    let a_ty = self.infer_type(&args[0])?;
                                    let b_ok =
                                        matches!(self.infer_type(&args[1]), None | Some(Type::Int));
                                    let c_ok =
                                        matches!(self.infer_type(&args[2]), None | Some(Type::Int));
                                    if matches!(a_ty, Type::Int | Type::Decimal) && b_ok && c_ok {
                                        return Some(a_ty);
                                    }
                                    return None;
                                }
                                _ => {}
                            }
                        }
                    }
                    Expr::FieldAccess { target, field } => {
                        if let Expr::Ident(name) = target.as_ref() {
                            if self.lookup(name).is_none() {
                                for ty_def in &self.module.types {
                                    if let TypeDef::Enum {
                                        name: enum_name,
                                        variants,
                                    } = ty_def
                                    {
                                        if enum_name == name
                                            && variants.iter().any(|v| &v.name == field)
                                        {
                                            return Some(Type::Custom(name.clone()));
                                        }
                                    }
                                }
                                for eff in &self.module.effects {
                                    if &eff.name == name {
                                        if let Some(op) =
                                            eff.operations.iter().find(|o| &o.name == field)
                                        {
                                            return Some(op.return_type.clone());
                                        }
                                    }
                                }
                                if args.len() == 1 && !self.has_user_enum(name) {
                                    let arg_ty = self
                                        .infer_type(&args[0])
                                        .unwrap_or_else(|| Type::Custom("_".into()));
                                    match (name.as_str(), field.as_str()) {
                                        ("Option", "Some") => {
                                            return Some(Type::make_option(arg_ty))
                                        }
                                        ("Result", "Ok") => {
                                            return Some(Type::make_result(
                                                arg_ty,
                                                Type::Custom("_".into()),
                                            ))
                                        }
                                        ("Result", "Err") => {
                                            return Some(Type::make_result(
                                                Type::Custom("_".into()),
                                                arg_ty,
                                            ))
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        if field == "len" && args.is_empty() {
                            let is_effect_or_enum = matches!(
                                target.as_ref(),
                                Expr::Ident(ref name)
                                    if self.lookup(name).is_none()
                                        && (self.has_user_enum(name)
                                            || self.module.effects.iter().any(|e| &e.name == name))
                            );
                            if !is_effect_or_enum {
                                return Some(Type::Int);
                            }
                        }
                    }
                    _ => {}
                }
                None
            }
            Expr::FieldAccess { target, field } => {
                if field == "None" {
                    if let Expr::Ident(name) = target.as_ref() {
                        if name == "Option"
                            && self.lookup(name).is_none()
                            && !self.has_user_enum(name)
                        {
                            return Some(Type::make_option(Type::Custom("_".into())));
                        }
                    }
                }
                let target_ty = self.infer_type(target);
                if let Some(Type::Custom(ref record_name)) = target_ty {
                    for ty_def in &self.module.types {
                        if let TypeDef::Record { name, fields, .. } = ty_def {
                            if name == record_name {
                                for f in fields {
                                    if &f.name == field {
                                        return Some(f.ty.clone());
                                    }
                                }
                            }
                        }
                    }
                }

                // Fallback：若无法推断 target 确切类型，但在唯一的 Record 中匹配到该字段
                let mut matched = Vec::new();
                for ty_def in &self.module.types {
                    if let TypeDef::Record { fields, .. } = ty_def {
                        for f in fields {
                            if &f.name == field {
                                matched.push(f.ty.clone());
                            }
                        }
                    }
                }
                if matched.len() == 1 {
                    matched.pop()
                } else {
                    None
                }
            }
            Expr::RecordInit { ty_name, .. } => {
                ty_name.as_ref().map(|name| Type::Custom(name.clone()))
            }
            Expr::RecordUpdate { base, .. } => self.infer_type(base),
            Expr::Match { target, arms } => {
                let target_ty = self.infer_type(target);
                let mut merged: Option<Type> = None;
                for arm in arms {
                    let mut child_env = self.clone();
                    child_env.push_scope();
                    match &arm.pattern {
                        crate::Pattern::Ident(id) => {
                            child_env.insert(id.clone(), target_ty.clone().unwrap_or(Type::Int));
                        }
                        other => {
                            child_env.bind_pattern_into(other, target_ty.as_ref());
                        }
                    }
                    if let Some(body_ty) = child_env.infer_type(&arm.body) {
                        merged = Some(match merged {
                            None => body_ty,
                            Some(prev) => {
                                crate::unify_inferred_types(&prev, &body_ty).unwrap_or(prev)
                            }
                        });
                    }
                }
                merged
            }
            Expr::ListLit(elems) => {
                if elems.is_empty() {
                    return Some(Type::make_list(Type::Custom("_".into())));
                }
                let mut unified: Option<Type> = None;
                for elem in elems {
                    let elem_ty = self.infer_type(elem)?;
                    unified = Some(match unified {
                        None => elem_ty,
                        Some(prev) => crate::unify_inferred_types(&prev, &elem_ty)?,
                    });
                }
                unified.map(Type::make_list)
            }
            Expr::Index { target, .. } => self.infer_type(target).and_then(|t| t.as_list_inner()),
            Expr::Forall { .. } | Expr::Exists { .. } => Some(Type::Bool),
            Expr::Raw(_) => None,
        }
    }

    /// 在当前环境中推断表达式在指定上下文类型中的有效操作数类型（用于 FloatLiteral 到 Decimal 的上下文精化）
    pub fn infer_effective_operand_type(
        &self,
        expr: &Expr,
        context_ty: Option<&Type>,
    ) -> Option<Type> {
        let base_ty = self.infer_type(expr);
        if let Some(Type::Decimal) = context_ty {
            if matches!(expr, Expr::Literal(Literal::Float(_))) {
                return Some(Type::Decimal);
            }
        }
        base_ty
    }

    /// 判断表达式是否为 Decimal 类型
    pub fn is_decimal(&self, expr: &Expr) -> bool {
        self.infer_type(expr) == Some(Type::Decimal)
    }

    /// 判断表达式是否为 Int 类型
    pub fn is_int(&self, expr: &Expr) -> bool {
        self.infer_type(expr) == Some(Type::Int)
    }

    /// 判断表达式是否为 Float 类型
    pub fn is_float(&self, expr: &Expr) -> bool {
        self.infer_type(expr) == Some(Type::Float)
    }

    /// 严格核验针对指定目标函数的调用实参类型是否与目标形参声明完全匹配
    pub fn check_call_types(&self, callee_name: &str, args: &[Expr]) -> Result<(), String> {
        let Some(target_func) = self.module.functions.iter().find(|f| f.name == callee_name) else {
            // 未知函数调用由未知调用拦截器 (has_unknown_external_callees) 单独拦截
            return Ok(());
        };

        if args.len() != target_func.params.len() {
            return Err(format!(
                "function `{}` expects {} arguments, but {} were provided",
                callee_name,
                target_func.params.len(),
                args.len()
            ));
        }

        for (idx, (param, arg)) in target_func.params.iter().zip(args.iter()).enumerate() {
            let actual_ty = self.infer_type(arg);
            if let Some(ref act) = actual_ty {
                // 如果形参是 Decimal，但实参是浮点字面量，允许字面量精化为 Decimal
                let effective_ty = match (&param.ty, arg) {
                    (Type::Decimal, Expr::Literal(Literal::Float(_))) => Type::Decimal,
                    _ => act.clone(),
                };
                if !crate::types_compatible_with_wildcards(&param.ty, &effective_ty) {
                    return Err(format!(
                        "type mismatch for parameter `{}` (#{}) of function `{}`: expected {:?}, found {:?}",
                        param.name,
                        idx + 1,
                        callee_name,
                        param.ty,
                        act
                    ));
                }
            }
        }

        Ok(())
    }

    /// 递归检查整个表达式中所有模块内函数调用的实参类型健全性
    pub fn check_expr_call_types(&self, expr: &Expr) -> Result<(), String> {
        let mut error = None;
        crate::visit_expr(expr, &mut |e| {
            if error.is_some() {
                return;
            }
            if let Expr::Call { callee, args } = e {
                if let Expr::Ident(ref callee_name) = **callee {
                    if let Err(err) = self.check_call_types(callee_name, args) {
                        error = Some(err);
                    }
                }
            }
        });
        match error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EffectDecl, EffectOp, FieldDef, FunctionParam, MatchArm, Pattern, VariantDef};

    fn fee_module() -> Module {
        Module {
            types: vec![TypeDef::Enum {
                name: "Fee".into(),
                variants: vec![
                    VariantDef {
                        name: "Flat".into(),
                        fields: vec![FieldDef {
                            name: "amount".into(),
                            ty: Type::Decimal,
                        }],
                    },
                    VariantDef {
                        name: "None".into(),
                        fields: vec![],
                    },
                ],
            }],
            functions: vec![],
            effects: vec![EffectDecl {
                name: "Clock".into(),
                operations: vec![EffectOp {
                    name: "now".into(),
                    params: vec![],
                    return_type: Type::Int,
                }],
            }],
        }
    }

    #[test]
    fn infers_variant_pattern_payload_types() {
        let module = fee_module();
        let func = FunctionDecl {
            name: "extract_fee".into(),
            params: vec![FunctionParam {
                name: "f".into(),
                ty: Type::Custom("Fee".into()),
            }],
            return_type: Type::Decimal,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("f".into())),
                arms: vec![
                    MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: Some("Fee".into()),
                            variant_name: "Flat".into(),
                            fields: vec![Pattern::Ident("a".into())],
                        },
                        body: Expr::Ident("a".into()),
                    },
                    MatchArm {
                        pattern: Pattern::Variant {
                            enum_name: None,
                            variant_name: "None".into(),
                            fields: vec![],
                        },
                        body: Expr::Literal(Literal::Decimal(0)),
                    },
                ],
            },
            is_ghost: false,
        };
        let env = TypeEnv::new(&module, Some(&func));
        assert_eq!(env.infer_type(&func.body), Some(Type::Decimal));

        // Unique variant lookup without enum_name or resolved target type
        let unique_match = Expr::Match {
            target: Box::new(Expr::Hole("h".into())),
            arms: vec![MatchArm {
                pattern: Pattern::Variant {
                    enum_name: None,
                    variant_name: "Flat".into(),
                    fields: vec![Pattern::Ident("a".into())],
                },
                body: Expr::Ident("a".into()),
            }],
        };
        assert_eq!(env.infer_type(&unique_match), Some(Type::Decimal));
    }

    #[test]
    fn infers_enum_constructor_and_effect_op_calls() {
        let module = fee_module();
        let env = TypeEnv::new(&module, None);

        let enum_call = Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("Fee".into())),
                field: "Flat".into(),
            }),
            args: vec![Expr::Literal(Literal::Decimal(1_000_000))],
        };
        assert_eq!(env.infer_type(&enum_call), Some(Type::Custom("Fee".into())));

        let effect_call = Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("Clock".into())),
                field: "now".into(),
            }),
            args: vec![],
        };
        assert_eq!(env.infer_type(&effect_call), Some(Type::Int));
    }

    #[test]
    fn decimal_arithmetic_type_inference_discipline() {
        let module = Module::default();
        let func = FunctionDecl {
            name: "arith".into(),
            params: vec![
                FunctionParam {
                    name: "d".into(),
                    ty: Type::Decimal,
                },
                FunctionParam {
                    name: "d2".into(),
                    ty: Type::Decimal,
                },
                FunctionParam {
                    name: "n".into(),
                    ty: Type::Int,
                },
            ],
            return_type: Type::Decimal,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Decimal(0)),
            is_ghost: false,
        };
        let env = TypeEnv::new(&module, Some(&func));

        // Multiply / Divide allow (Decimal, Int) and (Int, Decimal)
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("d".into())),
                op: BinaryOperator::Multiply,
                right: Box::new(Expr::Ident("n".into())),
            }),
            Some(Type::Decimal)
        );
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("n".into())),
                op: BinaryOperator::Divide,
                right: Box::new(Expr::Ident("d".into())),
            }),
            Some(Type::Decimal)
        );

        // Add / Subtract / Modulo allow (Decimal, Decimal) and (Decimal, Literal::Float)
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("d".into())),
                op: BinaryOperator::Add,
                right: Box::new(Expr::Ident("d2".into())),
            }),
            Some(Type::Decimal)
        );
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("d".into())),
                op: BinaryOperator::Add,
                right: Box::new(Expr::Literal(Literal::Float(1.5))),
            }),
            Some(Type::Decimal)
        );

        // Add / Subtract / Modulo do NOT infer Decimal (or Int) for (Decimal, Int)
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("d".into())),
                op: BinaryOperator::Add,
                right: Box::new(Expr::Ident("n".into())),
            }),
            None
        );
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("n".into())),
                op: BinaryOperator::Subtract,
                right: Box::new(Expr::Ident("d".into())),
            }),
            None
        );
        assert_eq!(
            env.infer_type(&Expr::BinaryOp {
                left: Box::new(Expr::Ident("d".into())),
                op: BinaryOperator::Modulo,
                right: Box::new(Expr::Ident("n".into())),
            }),
            None
        );
    }

    #[test]
    fn infers_and_binds_builtin_option_and_result() {
        let module = Module {
            types: vec![],
            functions: vec![FunctionDecl {
                name: "take_opt".into(),
                params: vec![FunctionParam {
                    name: "x".into(),
                    ty: Type::make_option(Type::Int),
                }],
                return_type: Type::Int,
                effects: vec![],
                requires: vec![],
                ensures: vec![],
                body: Expr::Literal(Literal::Int(0)),
                is_ghost: false,
            }],
            effects: vec![],
        };
        let func = FunctionDecl {
            name: "f".into(),
            params: vec![
                FunctionParam {
                    name: "opt".into(),
                    ty: Type::make_option(Type::Int),
                },
                FunctionParam {
                    name: "res".into(),
                    ty: Type::make_result(Type::Decimal, Type::Bool),
                },
                FunctionParam {
                    name: "cond".into(),
                    ty: Type::Bool,
                },
            ],
            return_type: Type::make_option(Type::Int),
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Match {
                target: Box::new(Expr::Ident("cond".into())),
                arms: vec![
                    MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(true)),
                        body: Expr::Ident("None".into()),
                    },
                    MatchArm {
                        pattern: Pattern::Literal(Literal::Bool(false)),
                        body: Expr::Call {
                            callee: Box::new(Expr::Ident("Some".into())),
                            args: vec![Expr::Literal(Literal::Int(42))],
                        },
                    },
                ],
            },
            is_ghost: false,
        };
        let env = TypeEnv::new(&module, Some(&func));

        // Match merges None (Option<_>) and Some(42) (Option<Int>) -> Option<Int>
        assert_eq!(
            env.infer_type(&func.body),
            Some(Type::make_option(Type::Int))
        );
        assert!(func.check_return_type_soundness(&module).is_ok());

        // Qualified Option.None / Option.Some / Result.Ok / Result.Err
        assert_eq!(
            env.infer_type(&Expr::FieldAccess {
                target: Box::new(Expr::Ident("Option".into())),
                field: "None".into(),
            }),
            Some(Type::make_option(Type::Custom("_".into())))
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("Result".into())),
                    field: "Ok".into(),
                }),
                args: vec![Expr::Literal(Literal::Decimal(1))],
            }),
            Some(Type::make_result(Type::Decimal, Type::Custom("_".into())))
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::Ident("Err".into())),
                args: vec![Expr::Literal(Literal::Bool(true))],
            }),
            Some(Type::make_result(Type::Custom("_".into()), Type::Bool))
        );

        // Pattern binding for Option<Int> and Result<Decimal, Bool>
        let opt_match = Expr::Match {
            target: Box::new(Expr::Ident("opt".into())),
            arms: vec![MatchArm {
                pattern: Pattern::Variant {
                    enum_name: None,
                    variant_name: "Some".into(),
                    fields: vec![Pattern::Ident("v".into())],
                },
                body: Expr::Ident("v".into()),
            }],
        };
        assert_eq!(env.infer_type(&opt_match), Some(Type::Int));

        let res_match_ok = Expr::Match {
            target: Box::new(Expr::Ident("res".into())),
            arms: vec![MatchArm {
                pattern: Pattern::Variant {
                    enum_name: Some("Result".into()),
                    variant_name: "Ok".into(),
                    fields: vec![Pattern::Ident("d".into())],
                },
                body: Expr::Ident("d".into()),
            }],
        };
        assert_eq!(env.infer_type(&res_match_ok), Some(Type::Decimal));

        let res_match_err = Expr::Match {
            target: Box::new(Expr::Ident("res".into())),
            arms: vec![MatchArm {
                pattern: Pattern::Variant {
                    enum_name: None,
                    variant_name: "Err".into(),
                    fields: vec![Pattern::Ident("e".into())],
                },
                body: Expr::Ident("e".into()),
            }],
        };
        assert_eq!(env.infer_type(&res_match_err), Some(Type::Bool));

        // Call type check allows Option<_> for Option<Int>, rejects Option<Bool>
        assert!(env
            .check_call_types("take_opt", &[Expr::Ident("None".into())])
            .is_ok());
        assert!(env
            .check_call_types(
                "take_opt",
                &[Expr::Call {
                    callee: Box::new(Expr::Ident("Some".into())),
                    args: vec![Expr::Literal(Literal::Bool(true))],
                }]
            )
            .is_err());

        // User enum with Ok/Err/Some/None variants takes precedence over built-ins
        let user_enum_mod = Module {
            types: vec![TypeDef::Enum {
                name: "CustomRes".into(),
                variants: vec![
                    VariantDef {
                        name: "Ok".into(),
                        fields: vec![FieldDef {
                            name: "x".into(),
                            ty: Type::Int,
                        }],
                    },
                    VariantDef {
                        name: "None".into(),
                        fields: vec![],
                    },
                ],
            }],
            functions: vec![],
            effects: vec![],
        };
        let uenv = TypeEnv::new(&user_enum_mod, None);
        assert_eq!(uenv.infer_type(&Expr::Ident("None".into())), None);
        assert_eq!(
            uenv.infer_type(&Expr::Call {
                callee: Box::new(Expr::Ident("Ok".into())),
                args: vec![Expr::Literal(Literal::Int(1))],
            }),
            None
        );
    }

    #[test]
    fn infers_list_literals_indexing_quantifiers_and_list_ops() {
        let module = Module::default();
        let func = FunctionDecl {
            name: "list_fn".into(),
            params: vec![
                FunctionParam {
                    name: "xs".into(),
                    ty: Type::make_list(Type::Int),
                },
                FunctionParam {
                    name: "ys".into(),
                    ty: Type::make_list(Type::Int),
                },
            ],
            return_type: Type::Bool,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Bool(true)),
            is_ghost: false,
        };
        let env = TypeEnv::new(&module, Some(&func));

        assert_eq!(
            env.infer_type(&Expr::ListLit(vec![])),
            Some(Type::make_list(Type::Custom("_".into())))
        );
        assert_eq!(
            env.infer_type(&Expr::ListLit(vec![
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Int(2)),
            ])),
            Some(Type::make_list(Type::Int))
        );
        assert_eq!(
            env.infer_type(&Expr::ListLit(vec![
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Bool(true)),
            ])),
            None
        );
        assert_eq!(
            env.infer_type(&Expr::Index {
                target: Box::new(Expr::Ident("xs".into())),
                index: Box::new(Expr::Literal(Literal::Int(0))),
            }),
            Some(Type::Int)
        );
        assert_eq!(
            env.infer_type(&Expr::Forall {
                var: "i".into(),
                start: Box::new(Expr::Literal(Literal::Int(0))),
                end: Box::new(Expr::Literal(Literal::Int(1))),
                body: Box::new(Expr::Literal(Literal::Bool(true))),
            }),
            Some(Type::Bool)
        );
        assert_eq!(
            env.infer_type(&Expr::Exists {
                var: "i".into(),
                start: Box::new(Expr::Literal(Literal::Int(0))),
                end: Box::new(Expr::Literal(Literal::Int(1))),
                body: Box::new(Expr::Literal(Literal::Bool(false))),
            }),
            Some(Type::Bool)
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::Ident("len".into())),
                args: vec![Expr::Ident("xs".into())],
            }),
            Some(Type::Int)
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::FieldAccess {
                    target: Box::new(Expr::Ident("xs".into())),
                    field: "len".into(),
                }),
                args: vec![],
            }),
            Some(Type::Int)
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::Ident("push".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Literal(Literal::Int(3))],
            }),
            Some(Type::make_list(Type::Int))
        );
        assert_eq!(
            env.infer_type(&Expr::Call {
                callee: Box::new(Expr::Ident("concat".into())),
                args: vec![Expr::Ident("xs".into()), Expr::Ident("ys".into())],
            }),
            Some(Type::make_list(Type::Int))
        );
    }

    #[test]
    fn infers_mul_div_floor_types_and_shadowing() {
        let module = Module::default();
        let func = FunctionDecl {
            name: "arith_builtin".into(),
            params: vec![
                FunctionParam {
                    name: "i".into(),
                    ty: Type::Int,
                },
                FunctionParam {
                    name: "d".into(),
                    ty: Type::Decimal,
                },
                FunctionParam {
                    name: "f".into(),
                    ty: Type::Float,
                },
            ],
            return_type: Type::Int,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::Literal(Literal::Int(0)),
            is_ghost: false,
        };
        let env = TypeEnv::new(&module, Some(&func));

        let call = |args| Expr::Call {
            callee: Box::new(Expr::Ident("mul_div_floor".into())),
            args,
        };
        assert_eq!(
            env.infer_type(&call(vec![
                Expr::Ident("i".into()),
                Expr::Literal(Literal::Int(251)),
                Expr::Literal(Literal::Int(10000)),
            ])),
            Some(Type::Int)
        );
        assert_eq!(
            env.infer_type(&call(vec![
                Expr::Ident("d".into()),
                Expr::Literal(Literal::Int(251)),
                Expr::Literal(Literal::Int(10000)),
            ])),
            Some(Type::Decimal)
        );
        assert_eq!(
            env.infer_type(&call(vec![
                Expr::Ident("f".into()),
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Int(2)),
            ])),
            None
        );
        assert_eq!(
            env.infer_type(&call(vec![
                Expr::Ident("i".into()),
                Expr::Ident("d".into()),
                Expr::Literal(Literal::Int(2)),
            ])),
            None
        );
        assert_eq!(
            env.infer_type(&call(vec![
                Expr::Ident("i".into()),
                Expr::Literal(Literal::Int(2)),
            ])),
            None
        );

        let mut shadowed_env = env.clone();
        shadowed_env.insert("mul_div_floor".into(), Type::Int);
        assert_eq!(
            shadowed_env.infer_type(&call(vec![
                Expr::Ident("i".into()),
                Expr::Literal(Literal::Int(1)),
                Expr::Literal(Literal::Int(2)),
            ])),
            None
        );
    }
}
