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
            scopes: vec![root_scope],
        }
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

    /// 推导任意表达式的静态类型
    pub fn infer_type(&self, expr: &Expr) -> Option<Type> {
        match expr {
            Expr::Literal(lit) => match lit {
                Literal::Int(_) => Some(Type::Int),
                Literal::Float(_) => Some(Type::Float),
                Literal::Decimal(_) => Some(Type::Decimal),
                Literal::Bool(_) => Some(Type::Bool),
                Literal::String(_) => Some(Type::String),
                Literal::Unit => Some(Type::Unit),
            },
            Expr::Ident(name) => self.lookup(name),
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
            Expr::Call { callee, .. } => {
                match callee.as_ref() {
                    Expr::Ident(func_name) => {
                        for f in &self.module.functions {
                            if &f.name == func_name {
                                return Some(f.return_type.clone());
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
                            }
                        }
                    }
                    _ => {}
                }
                None
            }
            Expr::FieldAccess { target, field } => {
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
                        return Some(body_ty);
                    }
                }
                None
            }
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
                if effective_ty != param.ty {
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
}
