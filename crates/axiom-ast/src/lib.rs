//! Core abstract syntax tree definitions for Axiom.

pub mod analysis;
pub mod capability;
pub mod merge;
pub mod type_env;

pub use capability::{FunctionCapabilitySummary, ModuleCapabilityMap};
pub use type_env::TypeEnv;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Type {
    Int,
    Float,
    Decimal,
    Bool,
    String,
    Unit,
    Custom(String),
}

impl Type {
    /// 检查类型自身或其泛型容器嵌套（如 List<Decimal>, Option<Decimal>, Result<Decimal, String>）中是否包含 Decimal
    pub fn contains_decimal(&self) -> bool {
        match self {
            Type::Decimal => true,
            Type::Custom(name) => type_str_contains_decimal(name),
            _ => false,
        }
    }
}

fn type_str_contains_decimal(s: &str) -> bool {
    let s = s.trim();
    if s == "Decimal" {
        return true;
    }
    if let Some(open) = s.find('<') {
        if s.ends_with('>') {
            let inner = &s[open + 1..s.len() - 1];
            let mut depth = 0usize;
            let mut start = 0usize;
            for (i, c) in inner.char_indices() {
                match c {
                    '<' | '(' => depth += 1,
                    '>' | ')' => depth = depth.saturating_sub(1),
                    ',' if depth == 0 => {
                        if type_str_contains_decimal(&inner[start..i]) {
                            return true;
                        }
                        start = i + 1;
                    }
                    _ => {}
                }
            }
            return type_str_contains_decimal(&inner[start..]);
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldDef {
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TypeDef {
    Record {
        name: String,
        fields: Vec<FieldDef>,
        #[serde(default)]
        invariants: Vec<Expr>,
    },
    Enum {
        name: String,
        variants: Vec<VariantDef>,
    },
}

pub const DECIMAL_SCALE: i64 = 1_000_000;

pub fn float_to_decimal_micros(f: f64) -> i64 {
    (f * (DECIMAL_SCALE as f64)).round() as i64
}

pub fn decimal_micros_to_float(micros: i64) -> f64 {
    (micros as f64) / (DECIMAL_SCALE as f64)
}

pub fn format_decimal_micros(micros: i64) -> String {
    let sign = if micros < 0 { "-" } else { "" };
    let abs = micros.unsigned_abs();
    let scale = DECIMAL_SCALE as u64;
    format!("{sign}{}.{:06}d", abs / scale, abs % scale)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Literal {
    Int(i64),
    Float(f64),
    Decimal(i64),
    Bool(bool),
    String(String),
    Unit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Pattern {
    Wildcard,
    Literal(Literal),
    Ident(String),
    Variant {
        enum_name: Option<String>,
        variant_name: String,
        fields: Vec<Pattern>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BinaryOperator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    GreaterThan,
    GreaterThanOrEqual,
    LessThan,
    LessThanOrEqual,
    Equal,
    NotEqual,
    Is,
    And,
    Or,
    Implies,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UnaryOperator {
    Negate,
    Not,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Expr {
    Literal(Literal),
    Ident(String),
    Hole(String),
    BinaryOp {
        left: Box<Expr>,
        op: BinaryOperator,
        right: Box<Expr>,
    },
    UnaryOp {
        op: UnaryOperator,
        operand: Box<Expr>,
    },
    Let {
        name: String,
        value: Box<Expr>,
    },
    Block {
        statements: Vec<Expr>,
        tail: Option<Box<Expr>>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    FieldAccess {
        target: Box<Expr>,
        field: String,
    },
    RecordInit {
        ty_name: Option<String>,
        fields: Vec<(String, Expr)>,
    },
    RecordUpdate {
        base: Box<Expr>,
        updates: Vec<(String, Expr)>,
    },
    Match {
        target: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Raw(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionParam {
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectOp {
    pub name: String,
    pub params: Vec<FunctionParam>,
    pub return_type: Type,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectDecl {
    pub name: String,
    pub operations: Vec<EffectOp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionDecl {
    pub name: String,
    pub params: Vec<FunctionParam>,
    pub return_type: Type,
    pub effects: Vec<String>,
    pub requires: Vec<Expr>,
    pub ensures: Vec<Expr>,
    pub body: Expr,
    #[serde(default)]
    pub is_ghost: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Module {
    pub types: Vec<TypeDef>,
    pub functions: Vec<FunctionDecl>,
    pub effects: Vec<EffectDecl>,
}

impl Module {
    /// Expands record invariants for an arbitrary target expression of type `ty`,
    /// returning `(record_name, expanded_expr)` pairs. Recursively expands nested
    /// record field invariants while guarding against cyclic record definitions.
    pub fn expand_record_invariants_for_expr(
        &self,
        target_expr: &Expr,
        ty: &Type,
    ) -> Vec<(String, Expr)> {
        let mut visiting = std::collections::HashSet::new();
        let mut out = Vec::new();
        self.expand_record_invariants_for_expr_inner(target_expr, ty, &mut visiting, &mut out);
        out
    }

    /// Expands record invariants for a variable of type `ty` by rewriting bare field
    /// identifiers and `self.<field>` accesses to `<var_name>.<field>`, recursively
    /// including nested record field invariants.
    pub fn expand_record_invariants_for_var(&self, var_name: &str, ty: &Type) -> Vec<Expr> {
        self.expand_record_invariants_for_expr(&Expr::Ident(var_name.to_string()), ty)
            .into_iter()
            .map(|(_, expr)| expr)
            .collect()
    }

    fn expand_record_invariants_for_expr_inner(
        &self,
        target_expr: &Expr,
        ty: &Type,
        visiting: &mut std::collections::HashSet<String>,
        out: &mut Vec<(String, Expr)>,
    ) {
        let Type::Custom(rec_name) = ty else {
            return;
        };
        if !visiting.insert(rec_name.clone()) {
            return;
        }
        let Some((fields, invariants)) = self.types.iter().find_map(|def| match def {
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
            let field_names: std::collections::HashSet<&str> =
                fields.iter().map(|f| f.name.as_str()).collect();
            let shadowed = std::collections::HashSet::new();
            for inv in invariants {
                out.push((
                    rec_name.clone(),
                    rewrite_invariant_expr(inv, target_expr, &field_names, &shadowed),
                ));
            }
        }
        for field in fields {
            let field_expr = Expr::FieldAccess {
                target: Box::new(target_expr.clone()),
                field: field.name.clone(),
            };
            self.expand_record_invariants_for_expr_inner(&field_expr, &field.ty, visiting, out);
        }
        visiting.remove(rec_name);
    }
}

fn collect_pattern_bindings(pattern: &Pattern, bindings: &mut std::collections::HashSet<String>) {
    match pattern {
        Pattern::Ident(name) => {
            bindings.insert(name.clone());
        }
        Pattern::Variant { fields, .. } => {
            for field in fields {
                collect_pattern_bindings(field, bindings);
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn rewrite_invariant_expr(
    expr: &Expr,
    target_expr: &Expr,
    field_names: &std::collections::HashSet<&str>,
    shadowed: &std::collections::HashSet<String>,
) -> Expr {
    match expr {
        Expr::Literal(_) | Expr::Hole(_) | Expr::Raw(_) => expr.clone(),
        Expr::Ident(name) => {
            if name == "self" && !shadowed.contains("self") {
                target_expr.clone()
            } else if !shadowed.contains(name.as_str()) && field_names.contains(name.as_str()) {
                Expr::FieldAccess {
                    target: Box::new(target_expr.clone()),
                    field: name.clone(),
                }
            } else {
                expr.clone()
            }
        }
        Expr::FieldAccess { target, field } => {
            if matches!(target.as_ref(), Expr::Ident(id) if id == "self" && !shadowed.contains("self"))
            {
                Expr::FieldAccess {
                    target: Box::new(target_expr.clone()),
                    field: field.clone(),
                }
            } else {
                Expr::FieldAccess {
                    target: Box::new(rewrite_invariant_expr(
                        target,
                        target_expr,
                        field_names,
                        shadowed,
                    )),
                    field: field.clone(),
                }
            }
        }
        Expr::BinaryOp { left, op, right } => Expr::BinaryOp {
            left: Box::new(rewrite_invariant_expr(
                left,
                target_expr,
                field_names,
                shadowed,
            )),
            op: op.clone(),
            right: Box::new(rewrite_invariant_expr(
                right,
                target_expr,
                field_names,
                shadowed,
            )),
        },
        Expr::UnaryOp { op, operand } => Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(rewrite_invariant_expr(
                operand,
                target_expr,
                field_names,
                shadowed,
            )),
        },
        Expr::Let { name, value } => Expr::Let {
            name: name.clone(),
            value: Box::new(rewrite_invariant_expr(
                value,
                target_expr,
                field_names,
                shadowed,
            )),
        },
        Expr::Block { statements, tail } => {
            let mut local_shadowed = shadowed.clone();
            let mut new_statements = Vec::with_capacity(statements.len());
            for stmt in statements {
                match stmt {
                    Expr::Let { name, value } => {
                        let new_value = rewrite_invariant_expr(
                            value,
                            target_expr,
                            field_names,
                            &local_shadowed,
                        );
                        local_shadowed.insert(name.clone());
                        new_statements.push(Expr::Let {
                            name: name.clone(),
                            value: Box::new(new_value),
                        });
                    }
                    other => {
                        new_statements.push(rewrite_invariant_expr(
                            other,
                            target_expr,
                            field_names,
                            &local_shadowed,
                        ));
                    }
                }
            }
            let new_tail = tail.as_ref().map(|t| {
                Box::new(rewrite_invariant_expr(
                    t,
                    target_expr,
                    field_names,
                    &local_shadowed,
                ))
            });
            Expr::Block {
                statements: new_statements,
                tail: new_tail,
            }
        }
        Expr::Call { callee, args } => {
            let new_callee = if matches!(callee.as_ref(), Expr::Ident(_)) {
                callee.clone()
            } else {
                Box::new(rewrite_invariant_expr(
                    callee,
                    target_expr,
                    field_names,
                    shadowed,
                ))
            };
            let new_args = args
                .iter()
                .map(|arg| rewrite_invariant_expr(arg, target_expr, field_names, shadowed))
                .collect();
            Expr::Call {
                callee: new_callee,
                args: new_args,
            }
        }
        Expr::RecordInit { ty_name, fields } => Expr::RecordInit {
            ty_name: ty_name.clone(),
            fields: fields
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        rewrite_invariant_expr(v, target_expr, field_names, shadowed),
                    )
                })
                .collect(),
        },
        Expr::RecordUpdate { base, updates } => Expr::RecordUpdate {
            base: Box::new(rewrite_invariant_expr(
                base,
                target_expr,
                field_names,
                shadowed,
            )),
            updates: updates
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        rewrite_invariant_expr(v, target_expr, field_names, shadowed),
                    )
                })
                .collect(),
        },
        Expr::Match { target, arms } => {
            let new_target = rewrite_invariant_expr(target, target_expr, field_names, shadowed);
            let new_arms = arms
                .iter()
                .map(|arm| {
                    let mut arm_shadowed = shadowed.clone();
                    collect_pattern_bindings(&arm.pattern, &mut arm_shadowed);
                    MatchArm {
                        pattern: arm.pattern.clone(),
                        body: rewrite_invariant_expr(
                            &arm.body,
                            target_expr,
                            field_names,
                            &arm_shadowed,
                        ),
                    }
                })
                .collect();
            Expr::Match {
                target: Box::new(new_target),
                arms: new_arms,
            }
        }
    }
}

/// Recursively traverses an expression tree, invoking the callback for each sub-expression.
pub fn visit_expr<F: FnMut(&Expr)>(expr: &Expr, f: &mut F) {
    f(expr);
    match expr {
        Expr::Literal(_) | Expr::Ident(_) | Expr::Hole(_) | Expr::Raw(_) => {}
        Expr::BinaryOp { left, right, .. } => {
            visit_expr(left, f);
            visit_expr(right, f);
        }
        Expr::UnaryOp { operand, .. } => {
            visit_expr(operand, f);
        }
        Expr::Let { value, .. } => {
            visit_expr(value, f);
        }
        Expr::Block { statements, tail } => {
            for stmt in statements {
                visit_expr(stmt, f);
            }
            if let Some(tail_expr) = tail {
                visit_expr(tail_expr, f);
            }
        }
        Expr::Call { callee, args } => {
            visit_expr(callee, f);
            for arg in args {
                visit_expr(arg, f);
            }
        }
        Expr::FieldAccess { target, .. } => {
            visit_expr(target, f);
        }
        Expr::RecordInit { fields, .. } => {
            for (_, val) in fields {
                visit_expr(val, f);
            }
        }
        Expr::RecordUpdate { base, updates } => {
            visit_expr(base, f);
            for (_, val) in updates {
                visit_expr(val, f);
            }
        }
        Expr::Match { target, arms } => {
            visit_expr(target, f);
            for arm in arms {
                visit_expr(&arm.body, f);
            }
        }
    }
}

/// Control flow for expression AST visitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisitControl {
    /// Continue recursion into child expressions.
    Continue,
    /// Skip visiting the child expressions of the current node.
    SkipChildren,
    /// Stop the traversal entirely.
    Break,
}

/// Recursively traverses and mutates an expression tree with explicit control flow.
pub fn visit_expr_mut_control<F: FnMut(&mut Expr) -> VisitControl>(
    expr: &mut Expr,
    f: &mut F,
) -> VisitControl {
    match f(expr) {
        VisitControl::Break => return VisitControl::Break,
        VisitControl::SkipChildren => return VisitControl::Continue,
        VisitControl::Continue => {}
    }

    match expr {
        Expr::Literal(_) | Expr::Ident(_) | Expr::Hole(_) | Expr::Raw(_) => VisitControl::Continue,
        Expr::BinaryOp { left, right, .. } => {
            if visit_expr_mut_control(left, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            visit_expr_mut_control(right, f)
        }
        Expr::UnaryOp { operand, .. } => visit_expr_mut_control(operand, f),
        Expr::Let { value, .. } => visit_expr_mut_control(value, f),
        Expr::Block { statements, tail } => {
            for stmt in statements {
                if visit_expr_mut_control(stmt, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            if let Some(tail_expr) = tail {
                visit_expr_mut_control(tail_expr, f)
            } else {
                VisitControl::Continue
            }
        }
        Expr::Call { callee, args } => {
            if visit_expr_mut_control(callee, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            for arg in args {
                if visit_expr_mut_control(arg, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            VisitControl::Continue
        }
        Expr::FieldAccess { target, .. } => visit_expr_mut_control(target, f),
        Expr::RecordInit { fields, .. } => {
            for (_, val) in fields {
                if visit_expr_mut_control(val, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            VisitControl::Continue
        }
        Expr::RecordUpdate { base, updates } => {
            if visit_expr_mut_control(base, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            for (_, val) in updates {
                if visit_expr_mut_control(val, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            VisitControl::Continue
        }
        Expr::Match { target, arms } => {
            if visit_expr_mut_control(target, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            for arm in arms {
                if visit_expr_mut_control(&mut arm.body, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            VisitControl::Continue
        }
    }
}

/// Recursively traverses and mutates an expression tree.
pub fn visit_expr_mut<F: FnMut(&mut Expr)>(expr: &mut Expr, mut f: F) {
    visit_expr_mut_control(expr, &mut |e| {
        f(e);
        VisitControl::Continue
    });
}

/// Checks whether an expression contains any hole (`?hole_id`).
pub fn expr_contains_hole(expr: &Expr) -> bool {
    let mut contains = false;
    visit_expr(expr, &mut |e| {
        if matches!(e, Expr::Hole(_)) {
            contains = true;
        }
    });
    contains
}

/// Checks whether an expression contains any raw escape hatch (`Expr::Raw`).
pub fn expr_contains_raw(expr: &Expr) -> bool {
    let mut contains = false;
    visit_expr(expr, &mut |e| {
        if matches!(e, Expr::Raw(_)) {
            contains = true;
        }
    });
    contains
}

impl FunctionDecl {
    /// Checks whether the function body or any contract clause contains `Expr::Raw`.
    pub fn contains_raw(&self) -> bool {
        expr_contains_raw(&self.body)
            || self.requires.iter().any(expr_contains_raw)
            || self.ensures.iter().any(expr_contains_raw)
    }

    /// Checks whether the function has formal verification contracts.
    pub fn has_contracts(&self) -> bool {
        !self.requires.is_empty() || !self.ensures.is_empty()
    }

    /// Checks whether all calls within the function body and contracts satisfy parameter type agreement.
    pub fn check_call_types(&self, module: &Module) -> Result<(), String> {
        let env = TypeEnv::new(module, Some(self));
        env.check_expr_call_types(&self.body)?;
        for req in &self.requires {
            env.check_expr_call_types(req)?;
        }
        for ens in &self.ensures {
            env.check_expr_call_types(ens)?;
        }
        Ok(())
    }

    /// Checks whether the inferred return type of the function body matches its declared return type.
    pub fn check_return_type_soundness(&self, module: &Module) -> Result<(), String> {
        let env = TypeEnv::new(module, Some(self));
        if let Some(inferred_ty) = env.infer_type(&self.body) {
            let effective_ty = match (&self.return_type, &self.body) {
                (Type::Decimal, Expr::Literal(Literal::Float(_))) => Type::Decimal,
                _ => inferred_ty,
            };
            if effective_ty != self.return_type {
                return Err(format!(
                    "function `{}` declared return type `{:?}`, but body evaluates to `{:?}`",
                    self.name, self.return_type, effective_ty
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::format_decimal_micros;

    #[test]
    fn format_decimal_micros_preserves_sign_and_handles_extremes() {
        assert_eq!(format_decimal_micros(0), "0.000000d");
        assert_eq!(format_decimal_micros(500_000), "0.500000d");
        assert_eq!(format_decimal_micros(-500_000), "-0.500000d");
        assert_eq!(format_decimal_micros(-1), "-0.000001d");
        assert_eq!(format_decimal_micros(-1_250_000), "-1.250000d");
        assert_eq!(format_decimal_micros(i64::MIN), "-9223372036854.775808d");
        assert_eq!(format_decimal_micros(i64::MAX), "9223372036854.775807d");
    }
}
