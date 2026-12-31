//! Core abstract syntax tree definitions for Axiom.

pub mod analysis;
pub mod capability;
pub mod merge;
pub mod type_env;
mod typed_scale;
pub use typed_scale::TypedModule;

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

/// Parses a textual type name into its structured `Type` representation.
pub fn parse_type_name(s: &str) -> Type {
    let trimmed = s.trim();
    match trimmed {
        "Int" => Type::Int,
        "Float" => Type::Float,
        "Decimal" => Type::Decimal,
        "Bool" => Type::Bool,
        "String" => Type::String,
        "()" | "Unit" => Type::Unit,
        _ => Type::Custom(trimmed.to_string()),
    }
}

/// Parses `Name<T1, T2, ...>` into `(Name, vec![T1, T2, ...])` with depth tracking
/// over `<`/`>` and `(`/`)`. Returns `None` if there is no `<...>`, brackets are
/// unbalanced, any type argument is empty, or trailing characters follow `>`.
pub fn split_generic_args(s: &str) -> Option<(&str, Vec<Type>)> {
    let trimmed = s.trim();
    let open = trimmed.find('<')?;
    let name = trimmed[..open].trim();
    if name.is_empty()
        || name.contains(['>', '(', ')', ',', '<'])
        || name.chars().any(char::is_whitespace)
    {
        return None;
    }

    let mut angle_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut arg_start = open + 1;
    let mut args = Vec::new();
    let mut closed_at = None;

    for (offset, c) in trimmed[open..].char_indices() {
        let pos = open + offset;
        match c {
            '<' => angle_depth += 1,
            '>' => {
                if angle_depth == 0 {
                    return None;
                }
                angle_depth -= 1;
                if angle_depth == 0 {
                    if paren_depth != 0 {
                        return None;
                    }
                    let arg = trimmed[arg_start..pos].trim();
                    if arg.is_empty() {
                        return None;
                    }
                    args.push(parse_type_name(arg));
                    closed_at = Some(pos + c.len_utf8());
                    break;
                }
            }
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth == 0 {
                    return None;
                }
                paren_depth -= 1;
            }
            ',' if angle_depth == 1 && paren_depth == 0 => {
                let arg = trimmed[arg_start..pos].trim();
                if arg.is_empty() {
                    return None;
                }
                args.push(parse_type_name(arg));
                arg_start = pos + c.len_utf8();
            }
            _ => {}
        }
    }

    if closed_at != Some(trimmed.len()) || angle_depth != 0 || paren_depth != 0 {
        return None;
    }
    Some((name, args))
}

fn type_to_sort_token(ty: &Type) -> Option<String> {
    match ty {
        Type::Int => Some("Int".to_string()),
        Type::Decimal => Some("Decimal".to_string()),
        Type::Bool => Some("Bool".to_string()),
        Type::Unit => Some("Unit".to_string()),
        Type::Float | Type::String => None,
        Type::Custom(s) => {
            if let Some(t) = ty.as_option_inner() {
                Some(format!("__ax_Opt__{}__end", type_to_sort_token(&t)?))
            } else if let Some((ok, err)) = ty.as_result_parts() {
                Some(format!(
                    "__ax_Res__{}__sep__{}__end",
                    type_to_sort_token(&ok)?,
                    type_to_sort_token(&err)?
                ))
            } else if let Some(inner) = ty.as_list_inner() {
                Some(format!("__ax_List__{}__end", type_to_sort_token(&inner)?))
            } else if s.is_empty()
                || s == "_"
                || s.contains('<')
                || s.contains('>')
                || s.contains('.')
                || s.chars().any(char::is_whitespace)
            {
                None
            } else {
                Some(s.clone())
            }
        }
    }
}

/// Checks compatibility between an expected type and an actual type, allowing
/// `_` wildcards recursively inside `Option`, `Result`, and `List`, plus `Int -> Float`.
pub fn types_compatible_with_wildcards(expected: &Type, actual: &Type) -> bool {
    if expected == actual || expected.is_wildcard() || actual.is_wildcard() {
        return true;
    }
    if matches!((expected, actual), (Type::Float, Type::Int)) {
        return true;
    }
    if let (Some(e), Some(a)) = (expected.as_option_inner(), actual.as_option_inner()) {
        return types_compatible_with_wildcards(&e, &a);
    }
    if let (Some((e1, e2)), Some((a1, a2))) = (expected.as_result_parts(), actual.as_result_parts())
    {
        return types_compatible_with_wildcards(&e1, &a1)
            && types_compatible_with_wildcards(&e2, &a2);
    }
    if let (Some(e), Some(a)) = (expected.as_list_inner(), actual.as_list_inner()) {
        return types_compatible_with_wildcards(&e, &a);
    }
    false
}

/// Unifies two inferred types by recursively merging `_` wildcards and widening
/// `(Float, Int)` / `(Int, Float)` to `Float`. Returns `None` on mismatch.
pub fn unify_inferred_types(t1: &Type, t2: &Type) -> Option<Type> {
    if t1 == t2 {
        return Some(t1.clone());
    }
    if t1.is_wildcard() {
        return Some(t2.clone());
    }
    if t2.is_wildcard() {
        return Some(t1.clone());
    }
    if matches!(
        (t1, t2),
        (Type::Float, Type::Int) | (Type::Int, Type::Float)
    ) {
        return Some(Type::Float);
    }
    if let (Some(a), Some(b)) = (t1.as_option_inner(), t2.as_option_inner()) {
        return Some(Type::make_option(unify_inferred_types(&a, &b)?));
    }
    if let (Some((a1, a2)), Some((b1, b2))) = (t1.as_result_parts(), t2.as_result_parts()) {
        return Some(Type::make_result(
            unify_inferred_types(&a1, &b1)?,
            unify_inferred_types(&a2, &b2)?,
        ));
    }
    if let (Some(a), Some(b)) = (t1.as_list_inner(), t2.as_list_inner()) {
        return Some(Type::make_list(unify_inferred_types(&a, &b)?));
    }
    None
}

impl Type {
    /// Returns the inner type `T` when `self` is `Option<T>`.
    pub fn as_option_inner(&self) -> Option<Type> {
        let Type::Custom(s) = self else {
            return None;
        };
        let (name, mut args) = split_generic_args(s)?;
        if name == "Option" && args.len() == 1 {
            args.pop()
        } else {
            None
        }
    }

    /// Returns `(T, E)` when `self` is `Result<T, E>`.
    pub fn as_result_parts(&self) -> Option<(Type, Type)> {
        let Type::Custom(s) = self else {
            return None;
        };
        let (name, mut args) = split_generic_args(s)?;
        if name == "Result" && args.len() == 2 {
            let err = args.pop()?;
            let ok = args.pop()?;
            Some((ok, err))
        } else {
            None
        }
    }

    /// Returns the inner type `T` when `self` is `List<T>`.
    pub fn as_list_inner(&self) -> Option<Type> {
        let Type::Custom(s) = self else {
            return None;
        };
        let (name, mut args) = split_generic_args(s)?;
        if name == "List" && args.len() == 1 {
            args.pop()
        } else {
            None
        }
    }

    /// Returns `true` when `self` is the inference wildcard type `_`.
    pub fn is_wildcard(&self) -> bool {
        matches!(self, Type::Custom(s) if s == "_")
    }

    /// Formats `self` as its canonical Axiom type string.
    pub fn format_canonical(&self) -> String {
        match self {
            Type::Int => "Int".to_string(),
            Type::Float => "Float".to_string(),
            Type::Decimal => "Decimal".to_string(),
            Type::Bool => "Bool".to_string(),
            Type::String => "String".to_string(),
            Type::Unit => "()".to_string(),
            Type::Custom(name) => name.clone(),
        }
    }

    /// Constructs `Option<inner>`.
    pub fn make_option(inner: Type) -> Type {
        Type::Custom(format!("Option<{}>", inner.format_canonical()))
    }

    /// Constructs `Result<ok, err>`.
    pub fn make_result(ok: Type, err: Type) -> Type {
        Type::Custom(format!(
            "Result<{}, {}>",
            ok.format_canonical(),
            err.format_canonical()
        ))
    }

    /// Constructs `List<inner>`.
    pub fn make_list(inner: Type) -> Type {
        Type::Custom(format!("List<{}>", inner.format_canonical()))
    }

    /// Returns an injective, collision-free SMT-LIB2 sort identifier for `Option<T>`
    /// or `Result<T, E>` instantiations whose type arguments are SMT-representable.
    pub fn smt_monomorphized_sort_name(&self) -> Option<String> {
        if self.as_option_inner().is_some() || self.as_result_parts().is_some() {
            type_to_sort_token(self)
        } else {
            None
        }
    }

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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ty_name: Option<String>,
        base: Box<Expr>,
        updates: Vec<(String, Expr)>,
    },
    Match {
        target: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    ListLit(Vec<Expr>),
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Forall {
        var: String,
        start: Box<Expr>,
        end: Box<Expr>,
        body: Box<Expr>,
    },
    Exists {
        var: String,
        start: Box<Expr>,
        end: Box<Expr>,
        body: Box<Expr>,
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
    /// Contracts checked by the proof, submission and emission gates. Ghost helpers
    /// with only preconditions are checked at use sites, never on their own.
    pub fn has_effective_contracts(&self, function: &FunctionDecl) -> bool {
        !function.ensures.is_empty()
            || (!function.is_ghost && !function.requires.is_empty())
            || self.type_has_record_invariants(&function.return_type)
    }

    /// Cycle-safe recursive check returning `true` if `ty` is a `Record` with invariants,
    /// contains a nested `Record` field with invariants, is an `Enum` with a variant payload
    /// containing a `Record` with invariants, or is `Option<T>` / `Result<T, E>` whose inner
    /// type(s) have record invariants.
    pub fn type_has_record_invariants(&self, ty: &Type) -> bool {
        let mut visiting = std::collections::HashSet::new();
        self.type_has_record_invariants_inner(ty, &mut visiting)
    }

    fn type_has_record_invariants_inner(
        &self,
        ty: &Type,
        visiting: &mut std::collections::HashSet<String>,
    ) -> bool {
        if let Some(inner) = ty.as_option_inner() {
            return self.type_has_record_invariants_inner(&inner, visiting);
        }
        if let Some((ok, err)) = ty.as_result_parts() {
            return self.type_has_record_invariants_inner(&ok, visiting)
                || self.type_has_record_invariants_inner(&err, visiting);
        }
        if let Some(inner) = ty.as_list_inner() {
            return self.type_has_record_invariants_inner(&inner, visiting);
        }
        let Type::Custom(type_name) = ty else {
            return false;
        };
        if !visiting.insert(type_name.clone()) {
            return false;
        }
        let found = self.types.iter().any(|def| match def {
            TypeDef::Record {
                name,
                fields,
                invariants,
            } if name == type_name => {
                !invariants.is_empty()
                    || fields
                        .iter()
                        .any(|f| self.type_has_record_invariants_inner(&f.ty, visiting))
            }
            TypeDef::Enum { name, variants } if name == type_name => variants.iter().any(|v| {
                v.fields
                    .iter()
                    .any(|f| self.type_has_record_invariants_inner(&f.ty, visiting))
            }),
            _ => false,
        });
        visiting.remove(type_name);
        found
    }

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
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => Expr::RecordUpdate {
            ty_name: ty_name.clone(),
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
        Expr::ListLit(elems) => Expr::ListLit(
            elems
                .iter()
                .map(|elem| rewrite_invariant_expr(elem, target_expr, field_names, shadowed))
                .collect(),
        ),
        Expr::Index { target, index } => Expr::Index {
            target: Box::new(rewrite_invariant_expr(
                target,
                target_expr,
                field_names,
                shadowed,
            )),
            index: Box::new(rewrite_invariant_expr(
                index,
                target_expr,
                field_names,
                shadowed,
            )),
        },
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = rewrite_invariant_expr(start, target_expr, field_names, shadowed);
            let new_end = rewrite_invariant_expr(end, target_expr, field_names, shadowed);
            let mut body_shadowed = shadowed.clone();
            body_shadowed.insert(var.clone());
            let new_body = rewrite_invariant_expr(body, target_expr, field_names, &body_shadowed);
            Expr::Forall {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            }
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let new_start = rewrite_invariant_expr(start, target_expr, field_names, shadowed);
            let new_end = rewrite_invariant_expr(end, target_expr, field_names, shadowed);
            let mut body_shadowed = shadowed.clone();
            body_shadowed.insert(var.clone());
            let new_body = rewrite_invariant_expr(body, target_expr, field_names, &body_shadowed);
            Expr::Exists {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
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
        Expr::RecordUpdate { base, updates, .. } => {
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
        Expr::ListLit(elems) => {
            for elem in elems {
                visit_expr(elem, f);
            }
        }
        Expr::Index { target, index } => {
            visit_expr(target, f);
            visit_expr(index, f);
        }
        Expr::Forall {
            start, end, body, ..
        }
        | Expr::Exists {
            start, end, body, ..
        } => {
            visit_expr(start, f);
            visit_expr(end, f);
            visit_expr(body, f);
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
        Expr::RecordUpdate { base, updates, .. } => {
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
        Expr::ListLit(elems) => {
            for elem in elems {
                if visit_expr_mut_control(elem, f) == VisitControl::Break {
                    return VisitControl::Break;
                }
            }
            VisitControl::Continue
        }
        Expr::Index { target, index } => {
            if visit_expr_mut_control(target, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            visit_expr_mut_control(index, f)
        }
        Expr::Forall {
            start, end, body, ..
        }
        | Expr::Exists {
            start, end, body, ..
        } => {
            if visit_expr_mut_control(start, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            if visit_expr_mut_control(end, f) == VisitControl::Break {
                return VisitControl::Break;
            }
            visit_expr_mut_control(body, f)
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
            if !types_compatible_with_wildcards(&self.return_type, &effective_ty) {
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
    use super::*;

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

    #[test]
    fn split_generic_args_and_parse_type_name() {
        assert_eq!(parse_type_name(" Int "), Type::Int);
        assert_eq!(parse_type_name("Float"), Type::Float);
        assert_eq!(parse_type_name("Decimal"), Type::Decimal);
        assert_eq!(parse_type_name("Bool"), Type::Bool);
        assert_eq!(parse_type_name("String"), Type::String);
        assert_eq!(parse_type_name("()"), Type::Unit);
        assert_eq!(parse_type_name("Unit"), Type::Unit);
        assert_eq!(parse_type_name("Account"), Type::Custom("Account".into()));

        assert_eq!(
            split_generic_args("Option<Int>"),
            Some(("Option", vec![Type::Int]))
        );
        assert_eq!(
            split_generic_args("Result<Int, Bool>"),
            Some(("Result", vec![Type::Int, Type::Bool]))
        );
        assert_eq!(
            split_generic_args("Result<Option<Decimal>, Unit>"),
            Some(("Result", vec![Type::make_option(Type::Decimal), Type::Unit]))
        );
        assert_eq!(
            split_generic_args("Option<(Int, Bool)>"),
            Some(("Option", vec![Type::Custom("(Int, Bool)".into())]))
        );
        assert_eq!(split_generic_args("Int"), None);
        assert_eq!(split_generic_args("Option<>"), None);
        assert_eq!(split_generic_args("Result<Int, >"), None);
        assert_eq!(split_generic_args("Result<, Int>"), None);
        assert_eq!(split_generic_args("Option<Int"), None);
        assert_eq!(split_generic_args("Option<Int>>"), None);
        assert_eq!(split_generic_args("Option<Int> extra"), None);
        assert_eq!(split_generic_args("Option<(Int, Bool>"), None);
        assert_eq!(split_generic_args("<Int>"), None);

        assert_eq!(
            Type::make_option(Type::Int).as_option_inner(),
            Some(Type::Int)
        );
        assert_eq!(
            Type::make_result(Type::Int, Type::Bool).as_result_parts(),
            Some((Type::Int, Type::Bool))
        );
        assert_eq!(
            Type::Custom("List<Decimal>".into()).as_list_inner(),
            Some(Type::Decimal)
        );
        assert_eq!(
            Type::Custom("Option<Int, Bool>".into()).as_option_inner(),
            None
        );
        assert_eq!(Type::Custom("Result<Int>".into()).as_result_parts(), None);
        assert!(Type::Custom("_".into()).is_wildcard());
        assert!(!Type::Int.is_wildcard());
    }

    #[test]
    fn smt_monomorphized_sort_name_is_injective() {
        assert_eq!(Type::Int.smt_monomorphized_sort_name(), None);
        assert_eq!(
            Type::Custom("Account".into()).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::Int).smt_monomorphized_sort_name(),
            Some("__ax_Opt__Int__end".into())
        );
        assert_eq!(
            Type::make_option(Type::Unit).smt_monomorphized_sort_name(),
            Some("__ax_Opt__Unit__end".into())
        );
        assert_eq!(
            Type::make_option(Type::Float).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::String).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::Custom("_".into())).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::Custom("Foo.Bar".into())).smt_monomorphized_sort_name(),
            None
        );

        let left_nested = Type::make_result(Type::make_result(Type::Int, Type::Bool), Type::Int);
        let right_nested = Type::make_result(Type::Int, Type::make_result(Type::Bool, Type::Int));
        let s1 = left_nested.smt_monomorphized_sort_name().unwrap();
        let s2 = right_nested.smt_monomorphized_sort_name().unwrap();
        assert_ne!(s1, s2);
        assert!(s1.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        assert!(s2.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));

        // List<T> inside Option / Result
        let opt_list_int = Type::make_option(Type::make_list(Type::Int));
        assert_eq!(
            opt_list_int.smt_monomorphized_sort_name(),
            Some("__ax_Opt____ax_List__Int__end__end".into())
        );
        let res_list_int_bool = Type::make_result(Type::make_list(Type::Int), Type::Bool);
        assert_eq!(
            res_list_int_bool.smt_monomorphized_sort_name(),
            Some("__ax_Res____ax_List__Int__end__sep__Bool__end".into())
        );
        let opt_list_opt_int = Type::make_option(Type::make_list(Type::make_option(Type::Int)));
        let list_opt_int_in_opt = Type::make_option(Type::make_option(Type::make_list(Type::Int)));
        let l1 = opt_list_opt_int.smt_monomorphized_sort_name().unwrap();
        let l2 = list_opt_int_in_opt.smt_monomorphized_sort_name().unwrap();
        assert_ne!(l1, l2);
        assert!(l1.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        assert!(l2.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));

        assert_eq!(
            Type::make_list(Type::Int).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::make_list(Type::Float)).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::make_list(Type::String)).smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_option(Type::make_list(Type::Custom("_".into())))
                .smt_monomorphized_sort_name(),
            None
        );
        assert_eq!(
            Type::make_result(Type::Int, Type::make_list(Type::Float))
                .smt_monomorphized_sort_name(),
            None
        );
    }

    #[test]
    fn wildcard_compatibility_and_unification() {
        let opt_w = Type::make_option(Type::Custom("_".into()));
        let opt_i = Type::make_option(Type::Int);
        let opt_b = Type::make_option(Type::Bool);
        assert!(types_compatible_with_wildcards(&opt_i, &opt_w));
        assert!(types_compatible_with_wildcards(&opt_w, &opt_i));
        assert!(!types_compatible_with_wildcards(&opt_i, &opt_b));
        assert!(types_compatible_with_wildcards(&Type::Float, &Type::Int));
        assert!(!types_compatible_with_wildcards(&Type::Int, &Type::Float));

        let res_iw = Type::make_result(Type::Int, Type::Custom("_".into()));
        let res_wb = Type::make_result(Type::Custom("_".into()), Type::Bool);
        let res_ib = Type::make_result(Type::Int, Type::Bool);
        let res_ii = Type::make_result(Type::Int, Type::Int);
        assert!(types_compatible_with_wildcards(&res_ib, &res_iw));
        assert!(types_compatible_with_wildcards(&res_ib, &res_wb));
        assert!(!types_compatible_with_wildcards(&res_ib, &res_ii));

        assert_eq!(unify_inferred_types(&opt_w, &opt_i), Some(opt_i.clone()));
        assert_eq!(unify_inferred_types(&res_iw, &res_wb), Some(res_ib.clone()));
        assert_eq!(unify_inferred_types(&opt_i, &opt_b), None);
        assert_eq!(unify_inferred_types(&res_ib, &res_ii), None);
        assert_eq!(
            unify_inferred_types(&Type::Float, &Type::Int),
            Some(Type::Float)
        );
        assert_eq!(
            unify_inferred_types(&Type::Int, &Type::Float),
            Some(Type::Float)
        );
        assert!(types_compatible_with_wildcards(
            &Type::Custom("List<Int>".into()),
            &Type::Custom("List<_>".into())
        ));
    }

    #[test]
    fn type_has_record_invariants_recursive_and_cycle_safe() {
        let module = Module {
            types: vec![
                TypeDef::Record {
                    name: "Positive".into(),
                    fields: vec![FieldDef {
                        name: "v".into(),
                        ty: Type::Int,
                    }],
                    invariants: vec![Expr::BinaryOp {
                        left: Box::new(Expr::Ident("v".into())),
                        op: BinaryOperator::GreaterThan,
                        right: Box::new(Expr::Literal(Literal::Int(0))),
                    }],
                },
                TypeDef::Record {
                    name: "Wrapper".into(),
                    fields: vec![FieldDef {
                        name: "inner".into(),
                        ty: Type::Custom("Positive".into()),
                    }],
                    invariants: vec![],
                },
                TypeDef::Enum {
                    name: "MaybePos".into(),
                    variants: vec![VariantDef {
                        name: "Has".into(),
                        fields: vec![FieldDef {
                            name: "p".into(),
                            ty: Type::Custom("Positive".into()),
                        }],
                    }],
                },
                TypeDef::Record {
                    name: "Cycle".into(),
                    fields: vec![FieldDef {
                        name: "next".into(),
                        ty: Type::Custom("Cycle".into()),
                    }],
                    invariants: vec![],
                },
            ],
            functions: vec![],
            effects: vec![],
        };

        assert!(module.type_has_record_invariants(&Type::Custom("Positive".into())));
        assert!(module.type_has_record_invariants(&Type::Custom("Wrapper".into())));
        assert!(module.type_has_record_invariants(&Type::Custom("MaybePos".into())));
        assert!(
            module.type_has_record_invariants(&Type::make_option(Type::Custom("Positive".into())))
        );
        assert!(module.type_has_record_invariants(&Type::make_result(
            Type::Int,
            Type::Custom("Wrapper".into())
        )));
        assert!(!module.type_has_record_invariants(&Type::Custom("Cycle".into())));
        assert!(!module.type_has_record_invariants(&Type::make_option(Type::Int)));
        assert!(
            module.type_has_record_invariants(&Type::make_list(Type::Custom("Positive".into())))
        );
        assert!(!module.type_has_record_invariants(&Type::make_list(Type::Int)));
        assert!(!module.type_has_record_invariants(&Type::Int));
    }
}
