//! SMT-LIB2 generator for Axiom functions and contracts.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use axiom_ast::{
    BinaryOperator, Expr, FunctionDecl, Literal, Module, Pattern, Type, TypeDef, UnaryOperator,
    VariantDef,
};

use crate::obligations::ObligationKind;

/// A single generated SMT proof obligation with structured metadata.
#[derive(Debug, Clone)]
pub struct GeneratedObligation {
    pub id: String,
    pub kind: ObligationKind,
    pub description: String,
    /// SMT-LIB2 boolean formula that must hold (asserted negated during `check-sat`).
    pub smt_expr: String,
}

/// Structured SMT-LIB2 verification query supporting both fast-path combined checking
/// and slow-path per-obligation isolation without rebuilding declarations or body bindings.
#[derive(Debug, Clone)]
pub struct StructuredSmtQuery {
    /// Header, declarations, input range bounds, preconditions, and function body binding.
    pub preamble: String,
    /// Combined whole-function SMT-LIB2 script (identical to `generate_smtlib2_with_module`).
    pub combined_query: String,
    /// Ordered list of all obligations combined in `combined_query`.
    pub obligations: Vec<GeneratedObligation>,
    /// Flattened `(Seq ...)` parameter constant names declared in `preamble`,
    /// used strictly for refutation-only bounded witness fallback on `Unknown`.
    pub seq_param_names: Vec<String>,
}

#[derive(Debug, Clone)]
struct SafetyObligation {
    smt_expr: String,
    kind: ObligationKind,
    description: String,
}

/// Minimum boundary of signed 64-bit physical machine word integer.
pub const I64_MIN: i64 = -9223372036854775808;
/// Maximum boundary of signed 64-bit physical machine word integer.
pub const I64_MAX: i64 = 9223372036854775807;
/// Minimum boundary of signed 128-bit integer for intermediate arithmetic.
pub const I128_MIN: i128 = -170141183460469231731687303715884105728;
/// Maximum boundary of signed 128-bit integer for intermediate arithmetic.
pub const I128_MAX: i128 = 170141183460469231731687303715884105727;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatatypeDecl {
    Unit,
    Enum(String),
    Record(String),
}

const UNIT_SORT_NAME: &str = "__ax_Unit";
const UNIT_CTOR_NAME: &str = "__ax_Unit__mk";

/// Context containing module records, supported non-recursive enums, and function definitions.
#[derive(Debug, Clone, Default)]
pub struct SmtContext<'a> {
    pub module: Option<&'a Module>,
    pub records: HashMap<String, Vec<(String, Type)>>,
    pub record_dts: HashSet<String>,
    pub enums: HashMap<String, Vec<VariantDef>>,
    pub enum_decl_order: Vec<String>,
    pub datatype_decl_order: Vec<DatatypeDecl>,
    pub functions: HashMap<String, &'a FunctionDecl>,
    pub current_func: Option<&'a FunctionDecl>,
    pub local_decimals: HashMap<String, bool>,
    /// Lexically scoped record bindings mapped to their flattened `(field_key, smt_symbol)` pairs.
    pub local_records: HashMap<String, Vec<(String, String)>>,
    /// Lexically scoped datatype-encoded record bindings mapped to `(smt_expr, record_type_name)`.
    pub local_dt_records: HashMap<String, (String, String)>,
    /// Direct SMT expression bindings for pattern-bound variables during safety obligation collection.
    pub local_smt_bindings: HashMap<String, String>,
    /// Declared parameter types for hygienic `let` bindings introduced while inlining calls.
    pub inlined_param_types: RefCell<HashMap<String, Type>>,
    pub type_env: Option<axiom_ast::TypeEnv<'a>>,
    pub reserved_names: RefCell<HashSet<String>>,
    pub call_id_counter: Cell<usize>,
}

fn enum_ctor_name(enum_name: &str, variant_name: &str) -> String {
    format!("{enum_name}__{variant_name}")
}

fn enum_accessor_name(enum_name: &str, variant_name: &str, idx: usize) -> String {
    format!("{enum_name}__{variant_name}__f{idx}")
}

fn record_ctor_name(rec_name: &str) -> String {
    format!("{rec_name}__mk")
}

fn record_field_accessor_name(rec_name: &str, field_name: &str) -> String {
    format!("{rec_name}__f_{field_name}")
}

type SupportedDatatypes = (
    HashMap<String, Vec<VariantDef>>,
    Vec<String>,
    HashSet<String>,
    Vec<DatatypeDecl>,
);

fn is_synthetic_adt_sort(name: &str) -> bool {
    name.starts_with("__ax_Opt__") || name.starts_with("__ax_Res__")
}

fn synthetic_option_result_variants(ty: &Type) -> Option<Vec<VariantDef>> {
    if let Some(inner) = ty.as_option_inner() {
        Some(vec![
            VariantDef {
                name: "None".to_string(),
                fields: vec![],
            },
            VariantDef {
                name: "Some".to_string(),
                fields: vec![axiom_ast::FieldDef {
                    name: "value".to_string(),
                    ty: inner,
                }],
            },
        ])
    } else if let Some((ok_ty, err_ty)) = ty.as_result_parts() {
        Some(vec![
            VariantDef {
                name: "Ok".to_string(),
                fields: vec![axiom_ast::FieldDef {
                    name: "value".to_string(),
                    ty: ok_ty,
                }],
            },
            VariantDef {
                name: "Err".to_string(),
                fields: vec![axiom_ast::FieldDef {
                    name: "error".to_string(),
                    ty: err_ty,
                }],
            },
        ])
    } else {
        None
    }
}

fn collect_supported_enums(module: &Module) -> SupportedDatatypes {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum VisitState {
        Visiting,
        Supported,
        Unsupported,
    }

    let all_enums: HashMap<String, &Vec<VariantDef>> = module
        .types
        .iter()
        .filter_map(|ty_def| match ty_def {
            TypeDef::Enum { name, variants } => Some((name.clone(), variants)),
            _ => None,
        })
        .collect();

    let all_records: HashMap<String, &Vec<axiom_ast::FieldDef>> = module
        .types
        .iter()
        .filter_map(|ty_def| match ty_def {
            TypeDef::Record { name, fields, .. } => Some((name.clone(), fields)),
            _ => None,
        })
        .collect();

    struct Collector<'m> {
        all_enums: &'m HashMap<String, &'m Vec<VariantDef>>,
        all_records: &'m HashMap<String, &'m Vec<axiom_ast::FieldDef>>,
        states: HashMap<String, VisitState>,
        order: Vec<DatatypeDecl>,
        synthetic_enums: HashMap<String, Vec<VariantDef>>,
        list_elem_types: Vec<Type>,
    }

    impl<'m> Collector<'m> {
        fn visit_field_type(&mut self, ty: &Type) -> bool {
            if let Some(elem_ty) = ty.as_list_inner() {
                return self.visit_field_type(&elem_ty);
            }
            match ty {
                Type::Int | Type::Decimal | Type::Bool | Type::Unit => true,
                Type::Float | Type::String => false,
                Type::Custom(dep_name) => {
                    if let Some(sort_name) = ty.smt_monomorphized_sort_name() {
                        if self.all_enums.contains_key(&sort_name)
                            || self.all_records.contains_key(&sort_name)
                        {
                            return false;
                        }
                        self.visit_option_or_result(&sort_name, ty)
                    } else if self.all_enums.contains_key(dep_name)
                        || self.all_records.contains_key(dep_name)
                    {
                        self.visit_named_type(dep_name)
                    } else {
                        // Fail-closed: _, unknown/unsupported generic types are excluded.
                        false
                    }
                }
            }
        }

        fn visit_option_or_result(&mut self, sort_name: &str, ty: &Type) -> bool {
            if let Some(state) = self.states.get(sort_name) {
                return *state == VisitState::Supported;
            }
            let Some(variants) = synthetic_option_result_variants(ty) else {
                self.states
                    .insert(sort_name.to_string(), VisitState::Unsupported);
                return false;
            };
            self.states
                .insert(sort_name.to_string(), VisitState::Visiting);

            for variant in &variants {
                for field in &variant.fields {
                    if !self.visit_field_type(&field.ty) {
                        self.states
                            .insert(sort_name.to_string(), VisitState::Unsupported);
                        return false;
                    }
                }
            }

            self.states
                .insert(sort_name.to_string(), VisitState::Supported);
            self.synthetic_enums.insert(sort_name.to_string(), variants);
            self.order.push(DatatypeDecl::Enum(sort_name.to_string()));
            true
        }

        fn visit_named_type(&mut self, name: &str) -> bool {
            if let Some(state) = self.states.get(name) {
                return *state == VisitState::Supported;
            }
            if let Some(variants) = self.all_enums.get(name) {
                if variants.is_empty() {
                    self.states
                        .insert(name.to_string(), VisitState::Unsupported);
                    return false;
                }
                self.states.insert(name.to_string(), VisitState::Visiting);

                for variant in *variants {
                    for field in &variant.fields {
                        if !self.visit_field_type(&field.ty) {
                            self.states
                                .insert(name.to_string(), VisitState::Unsupported);
                            return false;
                        }
                    }
                }

                self.states.insert(name.to_string(), VisitState::Supported);
                self.order.push(DatatypeDecl::Enum(name.to_string()));
                true
            } else if let Some(fields) = self.all_records.get(name) {
                self.states.insert(name.to_string(), VisitState::Visiting);

                for field in *fields {
                    if !self.visit_field_type(&field.ty) {
                        self.states
                            .insert(name.to_string(), VisitState::Unsupported);
                        return false;
                    }
                }

                self.states.insert(name.to_string(), VisitState::Supported);
                self.order.push(DatatypeDecl::Record(name.to_string()));
                true
            } else {
                false
            }
        }

        fn scan_type_for_option_result(&mut self, ty: &Type) {
            if let Some(sort_name) = ty.smt_monomorphized_sort_name() {
                if !self.all_enums.contains_key(&sort_name)
                    && !self.all_records.contains_key(&sort_name)
                {
                    let _ = self.visit_option_or_result(&sort_name, ty);
                }
            }
            if let Some(inner) = ty.as_option_inner() {
                self.scan_type_for_option_result(&inner);
            } else if let Some((ok_ty, err_ty)) = ty.as_result_parts() {
                self.scan_type_for_option_result(&ok_ty);
                self.scan_type_for_option_result(&err_ty);
            } else if let Some(inner) = ty.as_list_inner() {
                if self.visit_field_type(&inner) {
                    self.list_elem_types.push(inner.clone());
                }
                self.scan_type_for_option_result(&inner);
            }
        }

        fn scan_expr_for_list_records(&mut self, expr: &Expr) {
            match expr {
                Expr::ListLit(elems) => {
                    for e in elems {
                        if let Expr::RecordInit {
                            ty_name: Some(name),
                            ..
                        } = e
                        {
                            if self.all_records.contains_key(name) && self.visit_named_type(name) {
                                self.list_elem_types.push(Type::Custom(name.clone()));
                            }
                        }
                        self.scan_expr_for_list_records(e);
                    }
                }
                Expr::Index { target, index } => {
                    self.scan_expr_for_list_records(target);
                    self.scan_expr_for_list_records(index);
                }
                Expr::Forall {
                    start, end, body, ..
                }
                | Expr::Exists {
                    start, end, body, ..
                } => {
                    self.scan_expr_for_list_records(start);
                    self.scan_expr_for_list_records(end);
                    self.scan_expr_for_list_records(body);
                }
                Expr::BinaryOp { left, right, .. } => {
                    self.scan_expr_for_list_records(left);
                    self.scan_expr_for_list_records(right);
                }
                Expr::UnaryOp { operand, .. } => self.scan_expr_for_list_records(operand),
                Expr::Let { value, .. } => self.scan_expr_for_list_records(value),
                Expr::Block { statements, tail } => {
                    for s in statements {
                        self.scan_expr_for_list_records(s);
                    }
                    if let Some(t) = tail {
                        self.scan_expr_for_list_records(t);
                    }
                }
                Expr::Call { callee, args } => {
                    if let Expr::Ident(name) = callee.as_ref() {
                        if name == "push" && args.len() == 2 {
                            if let Expr::RecordInit {
                                ty_name: Some(rec_name),
                                ..
                            } = &args[1]
                            {
                                if self.all_records.contains_key(rec_name)
                                    && self.visit_named_type(rec_name)
                                {
                                    self.list_elem_types.push(Type::Custom(rec_name.clone()));
                                }
                            }
                        }
                    }
                    self.scan_expr_for_list_records(callee);
                    for a in args {
                        self.scan_expr_for_list_records(a);
                    }
                }
                Expr::FieldAccess { target, .. } => self.scan_expr_for_list_records(target),
                Expr::RecordInit { fields, .. } => {
                    for (_, v) in fields {
                        self.scan_expr_for_list_records(v);
                    }
                }
                Expr::RecordUpdate { base, updates, .. } => {
                    self.scan_expr_for_list_records(base);
                    for (_, v) in updates {
                        self.scan_expr_for_list_records(v);
                    }
                }
                Expr::Match { target, arms } => {
                    self.scan_expr_for_list_records(target);
                    for arm in arms {
                        self.scan_expr_for_list_records(&arm.body);
                    }
                }
                _ => {}
            }
        }
    }

    let mut collector = Collector {
        all_enums: &all_enums,
        all_records: &all_records,
        states: HashMap::new(),
        order: Vec::new(),
        synthetic_enums: HashMap::new(),
        list_elem_types: Vec::new(),
    };

    for ty_def in &module.types {
        match ty_def {
            TypeDef::Enum { name, variants } => {
                collector.visit_named_type(name);
                for v in variants {
                    for f in &v.fields {
                        collector.scan_type_for_option_result(&f.ty);
                    }
                }
            }
            TypeDef::Record { fields, .. } => {
                for f in fields {
                    collector.scan_type_for_option_result(&f.ty);
                }
            }
        }
    }

    for func in &module.functions {
        for p in &func.params {
            collector.scan_type_for_option_result(&p.ty);
        }
        collector.scan_type_for_option_result(&func.return_type);
        for req in &func.requires {
            collector.scan_expr_for_list_records(req);
        }
        for ens in &func.ensures {
            collector.scan_expr_for_list_records(ens);
        }
        collector.scan_expr_for_list_records(&func.body);
    }

    let states = collector.states;
    let full_order = collector.order;
    let synthetic_enums = collector.synthetic_enums;
    let list_elem_types = collector.list_elem_types;

    // Collect only records (and Unit) directly or transitively referenced from supported Enum /
    // monomorphized Option / Result variant payloads or List<T> element types.
    struct DepCollector<'m> {
        all_enums: &'m HashMap<String, &'m Vec<VariantDef>>,
        synthetic_enums: &'m HashMap<String, Vec<VariantDef>>,
        all_records: &'m HashMap<String, &'m Vec<axiom_ast::FieldDef>>,
        states: &'m HashMap<String, VisitState>,
        needed_records: HashSet<String>,
        visited_enums: HashSet<String>,
        needed_unit: bool,
    }

    impl<'m> DepCollector<'m> {
        fn visit(&mut self, ty: &Type) {
            if *ty == Type::Unit {
                self.needed_unit = true;
                return;
            }
            if let Some(inner) = ty.as_list_inner() {
                self.visit(&inner);
                return;
            }
            let sort_name = if let Some(s) = ty.smt_monomorphized_sort_name() {
                s
            } else if let Type::Custom(name) = ty {
                name.clone()
            } else {
                return;
            };
            if self.states.get(&sort_name) != Some(&VisitState::Supported) {
                return;
            }
            if let Some(fields) = self.all_records.get(&sort_name) {
                if self.needed_records.insert(sort_name) {
                    for field in *fields {
                        self.visit(&field.ty);
                    }
                }
            } else if let Some(variants) = self
                .all_enums
                .get(&sort_name)
                .copied()
                .or_else(|| self.synthetic_enums.get(&sort_name))
            {
                if self.visited_enums.insert(sort_name) {
                    for variant in variants {
                        for field in &variant.fields {
                            self.visit(&field.ty);
                        }
                    }
                }
            }
        }
    }

    let mut deps = DepCollector {
        all_enums: &all_enums,
        synthetic_enums: &synthetic_enums,
        all_records: &all_records,
        states: &states,
        needed_records: HashSet::new(),
        visited_enums: HashSet::new(),
        needed_unit: false,
    };
    let mut supported = HashMap::new();
    for entry in &full_order {
        if let DatatypeDecl::Enum(enum_name) = entry {
            let variants_opt = all_enums
                .get(enum_name)
                .map(|v| (*v).clone())
                .or_else(|| synthetic_enums.get(enum_name).cloned());
            if let Some(variants) = variants_opt {
                supported.insert(enum_name.clone(), variants.clone());
                deps.visited_enums.insert(enum_name.clone());
                for variant in &variants {
                    for field in &variant.fields {
                        deps.visit(&field.ty);
                    }
                }
            }
        }
    }
    for elem_ty in &list_elem_types {
        deps.visit(elem_ty);
    }
    let needed_records = deps.needed_records;
    let needed_unit = deps.needed_unit;

    let mut datatype_decl_order = Vec::new();
    if needed_unit {
        datatype_decl_order.push(DatatypeDecl::Unit);
    }
    let mut enum_order = Vec::new();
    for entry in full_order {
        match entry {
            DatatypeDecl::Enum(ref name) => {
                enum_order.push(name.clone());
                datatype_decl_order.push(entry);
            }
            DatatypeDecl::Record(ref name) if needed_records.contains(name) => {
                datatype_decl_order.push(entry);
            }
            DatatypeDecl::Record(_) | DatatypeDecl::Unit => {}
        }
    }

    (supported, enum_order, needed_records, datatype_decl_order)
}

fn emit_enum_declarations(ctx: &SmtContext) -> String {
    if ctx.datatype_decl_order.is_empty() {
        return String::new();
    }
    let mut out = String::from("; Algebraic Data Type (Enum / Payload Record) Declarations\n");
    for decl in &ctx.datatype_decl_order {
        match decl {
            DatatypeDecl::Unit => {
                out.push_str(&format!(
                    "(declare-datatype {UNIT_SORT_NAME} (({UNIT_CTOR_NAME})))\n"
                ));
            }
            DatatypeDecl::Enum(enum_name) => {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    let mut ctors = Vec::with_capacity(variants.len());
                    for variant in variants {
                        let ctor = enum_ctor_name(enum_name, &variant.name);
                        if variant.fields.is_empty() {
                            ctors.push(format!("({ctor})"));
                        } else {
                            let mut fields_smt = Vec::with_capacity(variant.fields.len());
                            for (idx, field) in variant.fields.iter().enumerate() {
                                let acc = enum_accessor_name(enum_name, &variant.name, idx);
                                let sort = axiom_type_to_smt_sort(&field.ty);
                                fields_smt.push(format!("({acc} {sort})"));
                            }
                            ctors.push(format!("({ctor} {})", fields_smt.join(" ")));
                        }
                    }
                    out.push_str(&format!(
                        "(declare-datatype {enum_name} ({}))\n",
                        ctors.join(" ")
                    ));
                }
            }
            DatatypeDecl::Record(rec_name) => {
                if let Some(fields) = ctx.records.get(rec_name) {
                    let ctor = record_ctor_name(rec_name);
                    if fields.is_empty() {
                        out.push_str(&format!("(declare-datatype {rec_name} (({ctor})))\n"));
                    } else {
                        let fields_smt: Vec<String> = fields
                            .iter()
                            .map(|(f_name, f_ty)| {
                                let acc = record_field_accessor_name(rec_name, f_name);
                                let sort = axiom_type_to_smt_sort(f_ty);
                                format!("({acc} {sort})")
                            })
                            .collect();
                        out.push_str(&format!(
                            "(declare-datatype {rec_name} (({ctor} {})))\n",
                            fields_smt.join(" ")
                        ));
                    }
                }
            }
        }
    }
    out.push('\n');
    out
}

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

fn is_supported_smt_type(
    ty: &Type,
    records: &HashMap<String, Vec<(String, Type)>>,
    enums: &HashMap<String, Vec<VariantDef>>,
    depth: usize,
) -> bool {
    if depth > 8 || type_contains_wildcard(ty) {
        return false;
    }
    if let Some(elem_ty) = ty.as_list_inner() {
        return is_supported_smt_type(&elem_ty, records, enums, depth + 1);
    }
    if let Some(sort) = ty.smt_monomorphized_sort_name() {
        return enums.contains_key(&sort);
    }
    match ty {
        Type::Int | Type::Decimal | Type::Bool | Type::Unit => true,
        Type::Float | Type::String => false,
        Type::Custom(name) => {
            if let Some(fields) = records.get(name) {
                fields
                    .iter()
                    .all(|(_, f_ty)| is_supported_smt_type(f_ty, records, enums, depth + 1))
            } else {
                enums.contains_key(name)
            }
        }
    }
}

fn resolve_concrete_list_elem_ty(
    expected_ty: Option<&Type>,
    list_ty: Option<&Type>,
    fallback_elem_ty: Option<&Type>,
) -> Option<Type> {
    expected_ty
        .and_then(Type::as_list_inner)
        .filter(|t| !type_contains_wildcard(t))
        .or_else(|| {
            list_ty
                .and_then(Type::as_list_inner)
                .filter(|t| !type_contains_wildcard(t))
        })
        .or_else(|| {
            fallback_elem_ty
                .filter(|t| !type_contains_wildcard(t))
                .cloned()
        })
}

enum BuiltinListOp<'a> {
    Len(&'a Expr),
    Push(&'a Expr, &'a Expr),
    Concat(&'a Expr, &'a Expr),
}

fn as_builtin_list_op<'a>(
    callee: &'a Expr,
    args: &'a [Expr],
    ctx: &SmtContext,
) -> Option<BuiltinListOp<'a>> {
    match callee {
        Expr::Ident(name) => {
            if ctx.functions.contains_key(name) || is_bound_var(name, ctx) {
                return None;
            }
            match (name.as_str(), args) {
                ("len", [xs]) => Some(BuiltinListOp::Len(xs)),
                ("push", [xs, val]) => Some(BuiltinListOp::Push(xs, val)),
                ("concat", [xs, ys]) => Some(BuiltinListOp::Concat(xs, ys)),
                _ => None,
            }
        }
        Expr::FieldAccess { target, field } if field == "len" && args.is_empty() => {
            if matches!(
                target.as_ref(),
                Expr::Ident(name)
                    if !is_bound_var(name, ctx)
                        && (ctx.has_user_enum(name)
                            || ctx.module.is_some_and(|m| m.effects.iter().any(|e| &e.name == name)))
            ) {
                return None;
            }
            Some(BuiltinListOp::Len(target))
        }
        _ => None,
    }
}

fn as_builtin_mul_div_floor<'a>(
    callee: &'a Expr,
    args: &'a [Expr],
    ctx: &SmtContext,
) -> Option<(&'a Expr, &'a Expr, &'a Expr)> {
    let Expr::Ident(name) = callee else {
        return None;
    };
    if name != "mul_div_floor" || ctx.functions.contains_key(name) || is_bound_var(name, ctx) {
        return None;
    }
    match args {
        [a, b, c] => Some((a, b, c)),
        _ => None,
    }
}

fn axiom_type_to_smt_sort(ty: &Type) -> String {
    if let Some(elem_ty) = ty.as_list_inner() {
        return format!("(Seq {})", axiom_type_to_smt_sort(&elem_ty));
    }
    if let Some(sort) = ty.smt_monomorphized_sort_name() {
        return sort;
    }
    match ty {
        Type::Int | Type::Decimal => "Int".into(),
        Type::Float => "Real".into(),
        Type::Bool => "Bool".into(),
        Type::Unit => UNIT_SORT_NAME.into(),
        Type::Custom(name) => name.clone(),
        _ => "Int".into(),
    }
}

fn list_payload_obligations(
    expr_smt: &str,
    elem_ty: &Type,
    ctx: &SmtContext,
) -> Vec<(ObligationKind, String)> {
    let mut out = Vec::new();
    out.push((
        ObligationKind::Overflow,
        format!("(and (>= (seq.len {expr_smt}) 0) (<= (seq.len {expr_smt}) 9223372036854775807))"),
    ));

    let idx_id = ctx.next_call_id();
    let idx_var = format!("__ax_idx_{idx_id}");
    let nth_expr = format!("(seq.nth {expr_smt} {idx_var})");
    let guard = format!("(and (<= 0 {idx_var}) (< {idx_var} (seq.len {expr_smt})))");

    let elem_obs: Vec<(ObligationKind, String)> = match elem_ty {
        Type::Int | Type::Decimal => vec![(
            ObligationKind::Overflow,
            format!(
                "(and (>= {nth_expr} (- 9223372036854775808)) (<= {nth_expr} 9223372036854775807))"
            ),
        )],
        Type::Bool | Type::Unit => Vec::new(),
        _ => {
            if let Some(inner_elem) = elem_ty.as_list_inner() {
                list_payload_obligations(&nth_expr, &inner_elem, ctx)
            } else if let Some(enum_sort) = ctx.smt_enum_key_for_type(elem_ty) {
                enum_payload_obligations(&nth_expr, &enum_sort, ctx)
            } else if let Type::Custom(rec_name) = elem_ty {
                if ctx.record_dts.contains(rec_name) {
                    record_dt_payload_obligations(&nth_expr, rec_name, ctx)
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        }
    };

    for (kind, clause) in elem_obs {
        out.push((
            kind,
            format!("(forall (({idx_var} Int)) (=> {guard} {clause}))"),
        ));
    }
    out
}

fn collect_flattened_list_obligations(
    prefix: &str,
    ty: &Type,
    ctx: &SmtContext,
    out: &mut Vec<(String, ObligationKind, String)>,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    if let Some(elem_ty) = ty.as_list_inner() {
        let sym = prefix.replace('.', "_");
        for (kind, clause) in list_payload_obligations(&sym, &elem_ty, ctx) {
            out.push((sym.clone(), kind, clause));
        }
    } else if let Type::Custom(rec_name) = ty {
        if let Some(fields) = ctx.records.get(rec_name) {
            for (f_name, f_ty) in fields {
                let field_prefix = format!("{prefix}.{f_name}");
                collect_flattened_list_obligations(&field_prefix, f_ty, ctx, out, depth + 1);
            }
        }
    }
}

fn emit_list_param_bounds(prefix: &str, ty: &Type, ctx: &SmtContext, out: &mut String) {
    let mut obs = Vec::new();
    collect_flattened_list_obligations(prefix, ty, ctx, &mut obs, 0);
    for (_, _, clause) in obs {
        out.push_str(&format!("(assert {clause})\n"));
    }
}

/// Emits a sound SMT-LIB2 `Seq` theory indexing lemma for `result = push(xs, v)` or
/// `result = concat(a, b)` (including `Option.Some(...)` / `Result.Ok(...)` / `Result.Err(...)`
/// wrappers and simple `match` arms returning them) so Z3 can discharge quantified
/// element-preservation and element-bound/invariant postconditions without incomplete quantifier loops.
fn emit_result_seq_indexing_lemma(
    result_smt: &str,
    body: &Expr,
    return_ty: &Type,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    out: &mut String,
) {
    emit_seq_indexing_lemma_with_guard(result_smt, body, return_ty, None, var_types, ctx, out);
}

fn emit_record_seq_indexing_lemmas(
    prefix: &str,
    body: &Expr,
    return_ty: &Type,
    guard: Option<&str>,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    out: &mut String,
) {
    let Type::Custom(rec_name) = return_ty else {
        return;
    };
    let Some(rec_fields) = ctx.records.get(rec_name) else {
        return;
    };

    match body {
        Expr::RecordInit { fields, .. } => {
            for (f_name, f_expr) in fields {
                let Some((_, f_ty)) = rec_fields.iter().find(|(n, _)| n == f_name) else {
                    continue;
                };
                let field_sym = format!("{prefix}_{f_name}");
                if f_ty.as_list_inner().is_some() || ctx.smt_enum_key_for_type(f_ty).is_some() {
                    emit_seq_indexing_lemma_with_guard(
                        &field_sym, f_expr, f_ty, guard, var_types, ctx, out,
                    );
                } else if matches!(f_ty, Type::Custom(n) if ctx.records.contains_key(n)) {
                    emit_record_seq_indexing_lemmas(
                        &field_sym, f_expr, f_ty, guard, var_types, ctx, out,
                    );
                }
            }
        }
        Expr::RecordUpdate { updates, .. } => {
            for (f_name, f_expr) in updates {
                let Some((_, f_ty)) = rec_fields.iter().find(|(n, _)| n == f_name) else {
                    continue;
                };
                let field_sym = format!("{prefix}_{f_name}");
                if f_ty.as_list_inner().is_some() || ctx.smt_enum_key_for_type(f_ty).is_some() {
                    emit_seq_indexing_lemma_with_guard(
                        &field_sym, f_expr, f_ty, guard, var_types, ctx, out,
                    );
                } else if matches!(f_ty, Type::Custom(n) if ctx.records.contains_key(n)) {
                    emit_record_seq_indexing_lemmas(
                        &field_sym, f_expr, f_ty, guard, var_types, ctx, out,
                    );
                }
            }
        }
        Expr::Block {
            statements,
            tail: Some(tail),
        } if statements.is_empty() => {
            emit_record_seq_indexing_lemmas(prefix, tail, return_ty, guard, var_types, ctx, out);
        }
        Expr::Match { target, arms } if ctx.infer_type(target) == Some(Type::Bool) => {
            let Ok(target_smt) =
                expr_to_smt_with_expected(target, var_types, ctx, Some(&Type::Bool))
            else {
                return;
            };
            for arm in arms {
                let branch_test = match &arm.pattern {
                    Pattern::Literal(Literal::Bool(true)) => target_smt.clone(),
                    Pattern::Literal(Literal::Bool(false)) => format!("(not {target_smt})"),
                    _ => continue,
                };
                let combined_guard = match guard {
                    Some(g) => format!("(and {g} {branch_test})"),
                    None => branch_test,
                };
                emit_record_seq_indexing_lemmas(
                    prefix,
                    &arm.body,
                    return_ty,
                    Some(&combined_guard),
                    var_types,
                    ctx,
                    out,
                );
            }
        }
        _ => {}
    }
}

fn emit_seq_indexing_lemma_with_guard(
    result_smt: &str,
    body: &Expr,
    return_ty: &Type,
    guard: Option<&str>,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    out: &mut String,
) {
    let emit_assert = |clause: String, out: &mut String| match guard {
        Some(g) => out.push_str(&format!("(assert (=> {g} {clause}))\n")),
        None => out.push_str(&format!("(assert {clause})\n")),
    };

    // Unwrap transparent empty-statement blocks `{ expr }`.
    if let Expr::Block {
        statements,
        tail: Some(tail),
    } = body
    {
        if statements.is_empty() {
            emit_seq_indexing_lemma_with_guard(
                result_smt, tail, return_ty, guard, var_types, ctx, out,
            );
            return;
        }
    }

    // Handle `if cond { ... } else { ... }` (parsed as `match cond { true => ..., false => ... }`)
    // and enum `match target { Variant(x) => ..., ... }` by recursing per arm with a guard.
    if let Expr::Match { target, arms } = body {
        let Some(target_ty) = ctx.infer_type(target) else {
            return;
        };
        if target_ty == Type::Bool {
            let Ok(target_smt) =
                expr_to_smt_with_expected(target, var_types, ctx, Some(&Type::Bool))
            else {
                return;
            };
            for arm in arms {
                let branch_test = match &arm.pattern {
                    Pattern::Literal(Literal::Bool(true)) => target_smt.clone(),
                    Pattern::Literal(Literal::Bool(false)) => format!("(not {target_smt})"),
                    _ => continue,
                };
                let arm_guard = match guard {
                    Some(g) => format!("(and {g} {branch_test})"),
                    None => branch_test,
                };
                emit_seq_indexing_lemma_with_guard(
                    result_smt,
                    &arm.body,
                    return_ty,
                    Some(&arm_guard),
                    var_types,
                    ctx,
                    out,
                );
            }
            return;
        }
        let Some(target_enum_key) = ctx.smt_enum_key_for_type(&target_ty) else {
            return;
        };
        let Some(variants) = ctx.enums.get(&target_enum_key) else {
            return;
        };
        let Ok(target_smt) = expr_to_smt_with_expected(target, var_types, ctx, Some(&target_ty))
        else {
            return;
        };
        for arm in arms {
            let Pattern::Variant {
                enum_name,
                variant_name,
                fields,
            } = &arm.pattern
            else {
                continue;
            };
            if let Some(en) = enum_name {
                if en != "Option" && en != "Result" && en != &target_enum_key {
                    continue;
                }
            }
            let Some(variant) = variants
                .iter()
                .find(|v| v.name == *variant_name && v.fields.len() == fields.len())
            else {
                continue;
            };
            let mut arm_ctx = ctx.clone();
            let mut ok_bind = true;
            for (idx, (sub_pat, field_def)) in fields.iter().zip(variant.fields.iter()).enumerate()
            {
                match sub_pat {
                    Pattern::Wildcard => {}
                    Pattern::Ident(var_name) => {
                        let acc_smt = format!(
                            "({} {target_smt})",
                            enum_accessor_name(&target_enum_key, variant_name, idx)
                        );
                        arm_ctx.local_smt_bindings.insert(var_name.clone(), acc_smt);
                        if let Some(ref mut env) = arm_ctx.type_env {
                            env.push_scope();
                            env.insert(var_name.clone(), field_def.ty.clone());
                        }
                    }
                    _ => {
                        ok_bind = false;
                        break;
                    }
                }
            }
            if !ok_bind {
                continue;
            }
            let arm_ctor = enum_ctor_name(&target_enum_key, variant_name);
            let arm_test = format!("((_ is {arm_ctor}) {target_smt})");
            let arm_guard = match guard {
                Some(g) => format!("(and {g} {arm_test})"),
                None => arm_test,
            };
            emit_seq_indexing_lemma_with_guard(
                result_smt,
                &arm.body,
                return_ty,
                Some(&arm_guard),
                var_types,
                &arm_ctx,
                out,
            );
        }
        return;
    }

    if let Some(elem_ty) = return_ty.as_list_inner() {
        let Expr::Call { callee, args } = body else {
            return;
        };
        let Some(list_op) = as_builtin_list_op(callee, args, ctx) else {
            return;
        };
        let k_var = format!("__ax_k_{}", ctx.next_call_id());
        match list_op {
            BuiltinListOp::Push(xs, val) => {
                let Ok(xs_smt) = expr_to_smt_with_expected(xs, var_types, ctx, Some(return_ty))
                else {
                    return;
                };
                let val_res = match &elem_ty {
                    Type::Decimal => expr_to_smt_with_decimal_hint(val, var_types, ctx),
                    Type::Custom(rec_name) if ctx.record_dts.contains(rec_name) => {
                        record_expr_to_dt_smt(val, rec_name, var_types, ctx)
                    }
                    _ => expr_to_smt_with_expected(val, var_types, ctx, Some(&elem_ty)),
                };
                let Ok(val_smt) = val_res else {
                    return;
                };
                emit_assert(
                    format!("(= (seq.len {result_smt}) (+ (seq.len {xs_smt}) 1))"),
                    out,
                );
                emit_assert(
                    format!("(= (seq.nth {result_smt} (seq.len {xs_smt})) {val_smt})"),
                    out,
                );
                emit_assert(
                    format!(
                        "(forall (({k_var} Int)) (=> (and (<= 0 {k_var}) (< {k_var} (seq.len {result_smt}))) (= (seq.nth {result_smt} {k_var}) (ite (< {k_var} (seq.len {xs_smt})) (seq.nth {xs_smt} {k_var}) {val_smt}))))"
                    ),
                    out,
                );
            }
            BuiltinListOp::Concat(xs, ys) => {
                let Ok(xs_smt) = expr_to_smt_with_expected(xs, var_types, ctx, Some(return_ty))
                else {
                    return;
                };
                let Ok(ys_smt) = expr_to_smt_with_expected(ys, var_types, ctx, Some(return_ty))
                else {
                    return;
                };
                emit_assert(
                    format!("(= (seq.len {result_smt}) (+ (seq.len {xs_smt}) (seq.len {ys_smt})))"),
                    out,
                );
                emit_assert(
                    format!(
                        "(forall (({k_var} Int)) (=> (and (<= 0 {k_var}) (< {k_var} (seq.len {result_smt}))) (= (seq.nth {result_smt} {k_var}) (ite (< {k_var} (seq.len {xs_smt})) (seq.nth {xs_smt} {k_var}) (seq.nth {ys_smt} (- {k_var} (seq.len {xs_smt})))))))"
                    ),
                    out,
                );
            }
            BuiltinListOp::Len(_) => {}
        }
        return;
    }

    // Handle qualified `Option.Some(...)` / `Result.Ok(...)` / `Result.Err(...)`
    // and bare `Some(...)` / `Ok(...)` / `Err(...)`.
    if let Expr::Call { callee, args } = body {
        if args.len() != 1 {
            return;
        }
        let Some(ret_enum_key) = ctx.smt_enum_key_for_type(return_ty) else {
            return;
        };
        let (variant_name, inner_ty) = match callee.as_ref() {
            Expr::FieldAccess { target, field } => {
                let Expr::Ident(enum_ident) = target.as_ref() else {
                    return;
                };
                let inner = match (enum_ident.as_str(), field.as_str()) {
                    ("Option", "Some") => return_ty.as_option_inner(),
                    ("Result", "Ok") => return_ty.as_result_parts().map(|(ok, _)| ok),
                    ("Result", "Err") => return_ty.as_result_parts().map(|(_, err)| err),
                    _ => None,
                };
                (field.as_str(), inner)
            }
            Expr::Ident(ident) => {
                let inner = match ident.as_str() {
                    "Some" => return_ty.as_option_inner(),
                    "Ok" => return_ty.as_result_parts().map(|(ok, _)| ok),
                    "Err" => return_ty.as_result_parts().map(|(_, err)| err),
                    _ => None,
                };
                (ident.as_str(), inner)
            }
            _ => return,
        };
        let Some(inner_ty) = inner_ty else {
            return;
        };
        if inner_ty.as_list_inner().is_none() {
            return;
        }
        let ctor = enum_ctor_name(&ret_enum_key, variant_name);
        let acc = format!(
            "({} {result_smt})",
            enum_accessor_name(&ret_enum_key, variant_name, 0)
        );
        let test = format!("((_ is {ctor}) {result_smt})");
        let combined_guard = match guard {
            Some(g) => format!("(and {g} {test})"),
            None => test,
        };
        emit_seq_indexing_lemma_with_guard(
            &acc,
            &args[0],
            &inner_ty,
            Some(&combined_guard),
            var_types,
            ctx,
            out,
        );
    }
}

fn record_dt_field_bound_obligations(
    expr_smt: &str,
    rec_name: &str,
    ctx: &SmtContext,
    out: &mut Vec<(ObligationKind, String)>,
) {
    let Some(fields) = ctx.records.get(rec_name) else {
        return;
    };
    for (f_name, f_ty) in fields {
        let acc = format!(
            "({} {expr_smt})",
            record_field_accessor_name(rec_name, f_name)
        );
        match f_ty {
            Type::Int | Type::Decimal => {
                out.push((
                    ObligationKind::Overflow,
                    format!(
                        "(and (>= {acc} (- 9223372036854775808)) (<= {acc} 9223372036854775807))"
                    ),
                ));
            }
            _ => {
                if let Some(elem_ty) = f_ty.as_list_inner() {
                    out.extend(list_payload_obligations(&acc, &elem_ty, ctx));
                } else if let Some(nested_enum) = ctx.smt_enum_key_for_type(f_ty) {
                    out.extend(enum_payload_obligations(&acc, &nested_enum, ctx));
                } else if let Type::Custom(nested_rec) = f_ty {
                    if ctx.record_dts.contains(nested_rec) {
                        record_dt_field_bound_obligations(&acc, nested_rec, ctx, out);
                    }
                }
            }
        }
    }
}

fn record_dt_payload_obligations(
    expr_smt: &str,
    rec_name: &str,
    ctx: &SmtContext,
) -> Vec<(ObligationKind, String)> {
    let mut out = Vec::new();
    record_dt_field_bound_obligations(expr_smt, rec_name, ctx, &mut out);

    if let Some(module) = ctx.module {
        let synthetic_id = format!("__axiom_dt_rec_{}", ctx.next_call_id());
        let mut temp_ctx = ctx.clone();
        temp_ctx.local_dt_records.insert(
            synthetic_id.clone(),
            (expr_smt.to_string(), rec_name.to_string()),
        );
        temp_ctx
            .local_smt_bindings
            .insert(synthetic_id.clone(), expr_smt.to_string());
        if let Some(ref mut env) = temp_ctx.type_env {
            env.push_scope();
            env.insert(synthetic_id.clone(), Type::Custom(rec_name.to_string()));
        }
        let mut temp_var_types = HashMap::new();
        temp_var_types.insert(synthetic_id.clone(), rec_name.to_string());

        for (inv_rec_name, inv_expr) in module.expand_record_invariants_for_expr(
            &Expr::Ident(synthetic_id),
            &Type::Custom(rec_name.to_string()),
        ) {
            if let Ok(inlined) = inline_calls(&inv_expr, &temp_ctx, 0) {
                if let Ok(inv_smt) = expr_to_smt(&inlined, &temp_var_types, &temp_ctx) {
                    out.push((ObligationKind::TypeInvariant(inv_rec_name), inv_smt));
                }
            }
        }
    }
    out
}

fn enum_payload_obligations(
    expr_smt: &str,
    enum_name: &str,
    ctx: &SmtContext,
) -> Vec<(ObligationKind, String)> {
    let Some(variants) = ctx.enums.get(enum_name) else {
        return Vec::new();
    };
    let mut clauses = Vec::new();
    for variant in variants {
        let ctor = enum_ctor_name(enum_name, &variant.name);
        let mut field_clauses: Vec<(ObligationKind, String)> = Vec::new();
        for (idx, field) in variant.fields.iter().enumerate() {
            let acc = format!(
                "({} {expr_smt})",
                enum_accessor_name(enum_name, &variant.name, idx)
            );
            match &field.ty {
                Type::Int | Type::Decimal => {
                    field_clauses.push((
                        ObligationKind::Overflow,
                        format!(
                            "(and (>= {acc} (- 9223372036854775808)) (<= {acc} 9223372036854775807))"
                        ),
                    ));
                }
                _ => {
                    if let Some(elem_ty) = field.ty.as_list_inner() {
                        field_clauses.extend(list_payload_obligations(&acc, &elem_ty, ctx));
                    } else if let Some(nested_enum) = ctx.smt_enum_key_for_type(&field.ty) {
                        field_clauses.extend(enum_payload_obligations(&acc, &nested_enum, ctx));
                    } else if let Type::Custom(nested_rec) = &field.ty {
                        if ctx.record_dts.contains(nested_rec) {
                            field_clauses
                                .extend(record_dt_payload_obligations(&acc, nested_rec, ctx));
                        }
                    }
                }
            }
        }
        for (kind, clause) in field_clauses {
            clauses.push((kind, format!("(=> ((_ is {ctor}) {expr_smt}) {clause})")));
        }
    }
    clauses
}

fn enum_payload_bound_clauses(expr_smt: &str, enum_name: &str, ctx: &SmtContext) -> Vec<String> {
    enum_payload_obligations(expr_smt, enum_name, ctx)
        .into_iter()
        .map(|(_, clause)| clause)
        .collect()
}

fn emit_enum_param_bounds(var_name: &str, enum_name: &str, ctx: &SmtContext, out: &mut String) {
    for clause in enum_payload_bound_clauses(var_name, enum_name, ctx) {
        out.push_str(&format!("(assert {clause})\n"));
    }
}

fn is_bound_var(name: &str, ctx: &SmtContext) -> bool {
    if ctx.local_records.contains_key(name)
        || ctx.local_dt_records.contains_key(name)
        || ctx.local_decimals.contains_key(name)
        || ctx.local_smt_bindings.contains_key(name)
    {
        return true;
    }
    if let Some(ref env) = ctx.type_env {
        if env.lookup(name).is_some() {
            return true;
        }
    }
    if let Some(f) = ctx.current_func {
        if f.params.iter().any(|p| p.name == name) {
            return true;
        }
    }
    false
}

fn resolve_enum_unit_variant(expr: &Expr, ctx: &SmtContext) -> Option<(String, String)> {
    if let Expr::FieldAccess { target, field } = expr {
        if let Expr::Ident(enum_name) = target.as_ref() {
            if !is_bound_var(enum_name, ctx) {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    if let Some(variant) = variants.iter().find(|v| v.name == *field) {
                        if variant.fields.is_empty() {
                            return Some((enum_name.clone(), field.clone()));
                        }
                    }
                }
            }
        }
    }
    None
}

fn is_builtin_option_none_expr(expr: &Expr, ctx: &SmtContext) -> bool {
    match expr {
        Expr::Ident(name) => {
            name == "None" && !is_bound_var("None", ctx) && !ctx.has_user_enum_unit_variant("None")
        }
        Expr::FieldAccess { target, field } => {
            field == "None"
                && matches!(
                    target.as_ref(),
                    Expr::Ident(en)
                        if en == "Option"
                            && !is_bound_var("Option", ctx)
                            && !ctx.has_user_enum("Option")
                )
        }
        _ => false,
    }
}

fn is_builtin_option_result_callee(
    callee: &Expr,
    ctx: &SmtContext,
) -> Option<(&'static str, &'static str)> {
    match callee {
        Expr::Ident(name) => {
            if is_bound_var(name, ctx) || ctx.has_user_enum_variant(name) {
                return None;
            }
            match name.as_str() {
                "Some" => Some(("Option", "Some")),
                "Ok" => Some(("Result", "Ok")),
                "Err" => Some(("Result", "Err")),
                _ => None,
            }
        }
        Expr::FieldAccess { target, field } => {
            let Expr::Ident(en) = target.as_ref() else {
                return None;
            };
            if is_bound_var(en, ctx) || ctx.has_user_enum(en) {
                return None;
            }
            match (en.as_str(), field.as_str()) {
                ("Option", "Some") => Some(("Option", "Some")),
                ("Result", "Ok") => Some(("Result", "Ok")),
                ("Result", "Err") => Some(("Result", "Err")),
                _ => None,
            }
        }
        _ => None,
    }
}

fn resolve_option_none_ctor(
    expected_ty: Option<&Type>,
    ctx: &SmtContext,
) -> Result<String, String> {
    let Some(exp) = expected_ty else {
        return Err(
            "cannot determine concrete Option<T> type for `None` in SMT translation".into(),
        );
    };
    if exp.as_option_inner().is_none() {
        return Err(format!(
            "cannot use `None` where type `{}` is expected in SMT translation",
            exp.format_canonical()
        ));
    }
    let sort = ctx.smt_enum_key_for_type(exp).ok_or_else(|| {
        format!(
            "unsupported Option type `{}` for `None` in SMT translation",
            exp.format_canonical()
        )
    })?;
    Ok(enum_ctor_name(&sort, "None"))
}

fn resolve_builtin_ctor_sort<'c>(
    kind: &str,
    variant: &str,
    arg: &Expr,
    expected_ty: Option<&Type>,
    ctx: &'c SmtContext,
) -> Result<(String, &'c VariantDef), String> {
    let sort = if let Some(exp) = expected_ty {
        let matches_kind = (kind == "Option" && exp.as_option_inner().is_some())
            || (kind == "Result" && exp.as_result_parts().is_some());
        if matches_kind {
            ctx.smt_enum_key_for_type(exp).ok_or_else(|| {
                format!(
                    "unsupported {kind} type `{}` for `{variant}` in SMT translation",
                    exp.format_canonical()
                )
            })?
        } else {
            return Err(format!(
                "cannot use `{kind}.{variant}` where type `{}` is expected in SMT translation",
                exp.format_canonical()
            ));
        }
    } else if kind == "Option" && variant == "Some" {
        let arg_ty = ctx.infer_type(arg).ok_or_else(|| {
            "cannot determine concrete Option<T> type for `Some(...)` in SMT translation"
                .to_string()
        })?;
        let opt_ty = Type::make_option(arg_ty);
        ctx.smt_enum_key_for_type(&opt_ty).ok_or_else(|| {
            format!(
                "unsupported Option type `{}` for `Some(...)` in SMT translation",
                opt_ty.format_canonical()
            )
        })?
    } else {
        return Err(format!(
            "cannot determine concrete {kind} type for `{variant}(...)` in SMT translation"
        ));
    };
    let variant_def = ctx.enums[&sort]
        .iter()
        .find(|v| v.name == variant)
        .ok_or_else(|| format!("internal error: missing variant `{variant}` on `{sort}`"))?;
    Ok((sort, variant_def))
}

fn is_option_none_ident_pattern(
    pattern: &Pattern,
    target_ty: Option<&Type>,
    ctx: &SmtContext,
) -> bool {
    if let Pattern::Ident(name) = pattern {
        if name == "None" && !ctx.has_user_enum_unit_variant("None") {
            if let Some(t_ty) = target_ty {
                if t_ty.as_option_inner().is_some() {
                    return ctx.smt_enum_key_for_type(t_ty).is_some();
                }
            }
        }
    }
    false
}

fn is_catch_all_pattern(pattern: &Pattern, target_ty: Option<&Type>, ctx: &SmtContext) -> bool {
    match pattern {
        Pattern::Wildcard => true,
        Pattern::Ident(_) => !is_option_none_ident_pattern(pattern, target_ty, ctx),
        _ => false,
    }
}

fn infer_enum_name_for_is(
    left: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Option<String> {
    if let Some(ty) = ctx.infer_type(left) {
        if let Some(key) = ctx.smt_enum_key_for_type(&ty) {
            return Some(key);
        }
    }
    if let Some(path) = expr_to_field_path(left) {
        let key = path.replace('.', "_");
        if let Some(smt_ty) = var_types.get(&key) {
            if ctx.enums.contains_key(smt_ty) {
                return Some(smt_ty.clone());
            }
        }
    }
    let empty_subs = HashMap::new();
    let inferred = infer_expr_type(left, var_types, &empty_subs);
    if ctx.enums.contains_key(&inferred) {
        return Some(inferred);
    }
    None
}

fn resolve_is_enum_variant(
    left: &Expr,
    right: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Option<(String, String)> {
    match right {
        Expr::FieldAccess { target, field } => {
            if let Expr::Ident(enum_name) = target.as_ref() {
                if !is_bound_var(enum_name, ctx) {
                    if let Some(variants) = ctx.enums.get(enum_name) {
                        if variants.iter().any(|v| v.name == *field) {
                            if let Some(left_enum) = infer_enum_name_for_is(left, var_types, ctx) {
                                if &left_enum != enum_name {
                                    return None;
                                }
                            }
                            return Some((enum_name.clone(), field.clone()));
                        }
                    } else if (enum_name == "Option" || enum_name == "Result")
                        && !ctx.has_user_enum(enum_name)
                    {
                        if let Some(left_enum) = infer_enum_name_for_is(left, var_types, ctx) {
                            let matches_kind = (enum_name == "Option"
                                && left_enum.starts_with("__ax_Opt__"))
                                || (enum_name == "Result" && left_enum.starts_with("__ax_Res__"));
                            if matches_kind
                                && ctx
                                    .enums
                                    .get(&left_enum)
                                    .is_some_and(|vs| vs.iter().any(|v| v.name == *field))
                            {
                                return Some((left_enum, field.clone()));
                            }
                        }
                    }
                }
            }
            None
        }
        Expr::Ident(variant_name) => {
            if is_bound_var(variant_name, ctx) {
                return None;
            }
            if let Some(left_enum) = infer_enum_name_for_is(left, var_types, ctx) {
                if let Some(variants) = ctx.enums.get(&left_enum) {
                    if variants.iter().any(|v| v.name == *variant_name) {
                        return Some((left_enum, variant_name.clone()));
                    }
                }
                return None;
            }
            if ctx.infer_type(left).is_none() {
                let mut matches = Vec::new();
                for (en, variants) in &ctx.enums {
                    if is_synthetic_adt_sort(en) {
                        continue;
                    }
                    if variants.iter().any(|v| v.name == *variant_name) {
                        matches.push(en.clone());
                    }
                }
                if matches.len() == 1 {
                    return Some((matches.pop().unwrap(), variant_name.clone()));
                }
            }
            None
        }
        _ => None,
    }
}

fn is_enum_payload_variant_missing_args(expr: &Expr, ctx: &SmtContext) -> bool {
    if let Expr::FieldAccess { target, field } = expr {
        if let Expr::Ident(enum_name) = target.as_ref() {
            if !is_bound_var(enum_name, ctx) {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    if let Some(variant) = variants.iter().find(|v| v.name == *field) {
                        return !variant.fields.is_empty();
                    }
                }
            }
        }
    }
    false
}

fn is_enum_variant_callee(callee: &Expr, ctx: &SmtContext) -> Option<(String, VariantDef)> {
    if let Expr::FieldAccess { target, field } = callee {
        if let Expr::Ident(enum_name) = target.as_ref() {
            if !is_bound_var(enum_name, ctx) {
                if let Some(variants) = ctx.enums.get(enum_name) {
                    if let Some(variant) = variants.iter().find(|v| v.name == *field) {
                        return Some((enum_name.clone(), variant.clone()));
                    }
                }
            }
        }
    }
    None
}

fn remove_pattern_bindings(pattern: &Pattern, subs: &mut HashMap<String, Expr>) {
    match pattern {
        Pattern::Ident(id) => {
            subs.remove(id);
        }
        Pattern::Variant { fields, .. } => {
            for field in fields {
                remove_pattern_bindings(field, subs);
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn remove_pattern_dt_bindings(pattern: &Pattern, bindings: &mut HashMap<String, (String, String)>) {
    match pattern {
        Pattern::Ident(id) => {
            bindings.remove(id);
        }
        Pattern::Variant { fields, .. } => {
            for field in fields {
                remove_pattern_dt_bindings(field, bindings);
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn remove_pattern_smt_bindings(pattern: &Pattern, bindings: &mut HashMap<String, String>) {
    match pattern {
        Pattern::Ident(id) => {
            bindings.remove(id);
        }
        Pattern::Variant { fields, .. } => {
            for field in fields {
                remove_pattern_smt_bindings(field, bindings);
            }
        }
        Pattern::Wildcard | Pattern::Literal(_) => {}
    }
}

fn resolve_variant_pattern<'c>(
    enum_name: Option<&str>,
    variant_name: &str,
    fields: &[Pattern],
    target_ty: Option<&Type>,
    ctx: &'c SmtContext,
) -> Result<(String, &'c VariantDef), String> {
    let resolved_enum = if let Some(en) = enum_name {
        if ctx.enums.contains_key(en) {
            if let Some(t_ty) = target_ty {
                let target_key = ctx.smt_enum_key_for_type(t_ty);
                if target_key.as_deref() != Some(en) {
                    return Err(format!(
                        "enum pattern `{en}.{variant_name}` does not match target type `{}`",
                        t_ty.format_canonical()
                    ));
                }
            }
            en.to_string()
        } else if (en == "Option" || en == "Result") && !ctx.has_user_enum(en) {
            let Some(t_ty) = target_ty else {
                return Err(format!(
                    "cannot determine concrete {en} type for pattern `{en}.{variant_name}`"
                ));
            };
            let matches_kind = (en == "Option" && t_ty.as_option_inner().is_some())
                || (en == "Result" && t_ty.as_result_parts().is_some());
            if !matches_kind {
                return Err(format!(
                    "pattern `{en}.{variant_name}` does not match target type `{}`",
                    t_ty.format_canonical()
                ));
            }
            ctx.smt_enum_key_for_type(t_ty).ok_or_else(|| {
                format!(
                    "unsupported or unknown `{}` type in match pattern",
                    t_ty.format_canonical()
                )
            })?
        } else {
            return Err(format!(
                "unsupported or unknown enum `{en}` in match pattern"
            ));
        }
    } else if let Some(t_ty) = target_ty {
        if let Some(sort) = ctx.smt_enum_key_for_type(t_ty) {
            sort
        } else {
            return Err(format!(
                "unsupported or unknown enum `{}` in match pattern",
                t_ty.format_canonical()
            ));
        }
    } else {
        let mut matches = Vec::new();
        for (en, variants) in &ctx.enums {
            if is_synthetic_adt_sort(en) {
                continue;
            }
            if variants.iter().any(|v| v.name == variant_name) {
                matches.push(en.clone());
            }
        }
        if matches.len() == 1 {
            matches.pop().unwrap()
        } else if matches.is_empty() {
            return Err(format!(
                "unknown or unsupported enum variant `{variant_name}` in match pattern"
            ));
        } else {
            return Err(format!(
                "ambiguous unqualified enum variant `{variant_name}` in match pattern"
            ));
        }
    };

    let variant_def = ctx.enums[&resolved_enum]
        .iter()
        .find(|v| v.name == variant_name)
        .ok_or_else(|| format!("enum `{resolved_enum}` has no variant `{variant_name}`"))?;

    if fields.len() != variant_def.fields.len() {
        return Err(format!(
            "enum variant `{resolved_enum}.{variant_name}` expects {} field(s), got {}",
            variant_def.fields.len(),
            fields.len()
        ));
    }

    Ok((resolved_enum, variant_def))
}

fn is_pattern_irrefutable(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Wildcard | Pattern::Ident(_) | Pattern::Literal(Literal::Unit) => true,
        Pattern::Literal(_) | Pattern::Variant { .. } => false,
    }
}

fn is_exhaustive_enum_match(
    arms: &[&axiom_ast::MatchArm],
    target_ty: Option<&Type>,
    ctx: &SmtContext,
) -> bool {
    let resolved_enum = target_ty
        .and_then(|ty| ctx.smt_enum_key_for_type(ty))
        .or_else(|| {
            arms.iter().find_map(|arm| match &arm.pattern {
                Pattern::Variant {
                    enum_name: Some(en),
                    ..
                } if ctx.enums.contains_key(en) => Some(en.clone()),
                _ => None,
            })
        });
    let Some(enum_name) = resolved_enum else {
        return false;
    };
    let Some(variants) = ctx.enums.get(&enum_name) else {
        return false;
    };
    let mut covered = HashSet::new();
    for arm in arms {
        if is_option_none_ident_pattern(&arm.pattern, target_ty, ctx) {
            if let Some(variant_def) = variants.iter().find(|v| v.name == "None") {
                covered.insert(variant_def.name.as_str());
            }
            continue;
        }
        if let Pattern::Variant {
            enum_name: pat_en,
            variant_name,
            fields,
        } = &arm.pattern
        {
            let target_hint = target_ty
                .cloned()
                .unwrap_or_else(|| Type::Custom(enum_name.clone()));
            if let Ok((en, variant_def)) = resolve_variant_pattern(
                pat_en.as_deref(),
                variant_name,
                fields,
                Some(&target_hint),
                ctx,
            ) {
                if en == enum_name && fields.iter().all(is_pattern_irrefutable) {
                    covered.insert(variant_def.name.as_str());
                }
            }
        }
    }
    covered.len() == variants.len()
}

impl<'a> SmtContext<'a> {
    pub fn from_module(module: &'a Module) -> Self {
        let mut records = HashMap::new();
        for ty_def in &module.types {
            if let TypeDef::Record { name, fields, .. } = ty_def {
                records.insert(
                    name.clone(),
                    fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone()))
                        .collect(),
                );
            }
        }
        let (enums, enum_decl_order, record_dts, datatype_decl_order) =
            collect_supported_enums(module);
        let mut functions = HashMap::new();
        for f in &module.functions {
            functions.insert(f.name.clone(), f);
        }
        let reserved_names = collect_module_reserved_names(module);
        Self {
            module: Some(module),
            records,
            record_dts,
            enums,
            enum_decl_order,
            datatype_decl_order,
            functions,
            current_func: None,
            local_decimals: HashMap::new(),
            local_records: HashMap::new(),
            local_dt_records: HashMap::new(),
            local_smt_bindings: HashMap::new(),
            inlined_param_types: RefCell::new(HashMap::new()),
            type_env: Some(axiom_ast::TypeEnv::new(module, None)),
            reserved_names: RefCell::new(reserved_names),
            call_id_counter: Cell::new(1),
        }
    }

    pub fn smt_enum_key_for_type(&self, ty: &Type) -> Option<String> {
        if let Some(sort) = ty.smt_monomorphized_sort_name() {
            if self.enums.contains_key(&sort) {
                return Some(sort);
            }
        }
        if let Type::Custom(name) = ty {
            if self.enums.contains_key(name) {
                return Some(name.clone());
            }
        }
        None
    }

    fn has_user_enum(&self, enum_name: &str) -> bool {
        self.module.is_some_and(|m| {
            m.types
                .iter()
                .any(|d| matches!(d, TypeDef::Enum { name, .. } if name == enum_name))
        })
    }

    fn has_user_enum_unit_variant(&self, variant_name: &str) -> bool {
        self.module.is_some_and(|m| {
            m.types.iter().any(|d| {
                matches!(
                    d,
                    TypeDef::Enum { variants, .. }
                        if variants
                            .iter()
                            .any(|v| v.name == variant_name && v.fields.is_empty())
                )
            })
        })
    }

    fn has_user_enum_variant(&self, variant_name: &str) -> bool {
        self.module.is_some_and(|m| {
            m.types.iter().any(|d| {
                matches!(
                    d,
                    TypeDef::Enum { variants, .. }
                        if variants.iter().any(|v| v.name == variant_name)
                )
            })
        })
    }

    pub fn next_call_id(&self) -> usize {
        let id = self.call_id_counter.get();
        self.call_id_counter.set(id + 1);
        id
    }

    pub fn alloc_fresh_id(&self, base_name: &str, call_id: usize, seq: usize) -> String {
        let mut reserved = self.reserved_names.borrow_mut();
        let mut candidate = format!("{base_name}__axiom_in_{call_id}_{seq}");
        let mut attempt = 0usize;
        while reserved.contains(&candidate) {
            attempt += 1;
            candidate = format!("{base_name}__axiom_in_{call_id}_{seq}_c{attempt}");
        }
        reserved.insert(candidate.clone());
        candidate
    }

    pub fn infer_type(&self, expr: &Expr) -> Option<Type> {
        if let Expr::Ident(name) = expr {
            if let Some(ty) = self.inlined_param_types.borrow().get(name) {
                return Some(ty.clone());
            }
        }
        if let Expr::Index { target, .. } = expr {
            return self.infer_type(target).and_then(|t| t.as_list_inner());
        }
        if let Some((enum_name, _)) = resolve_enum_unit_variant(expr, self) {
            return Some(Type::Custom(enum_name));
        }
        if let Expr::Call { callee, args } = expr {
            if let Some((enum_name, _)) = is_enum_variant_callee(callee, self) {
                return Some(Type::Custom(enum_name));
            }
            if let Some((a, b, c)) = as_builtin_mul_div_floor(callee, args, self) {
                let a_ty = self.infer_type(a)?;
                let b_ok = matches!(self.infer_type(b), None | Some(Type::Int));
                let c_ok = matches!(self.infer_type(c), None | Some(Type::Int));
                if matches!(a_ty, Type::Int | Type::Decimal) && b_ok && c_ok {
                    return Some(a_ty);
                }
                return None;
            }
        }
        if let Expr::FieldAccess { target, field } = expr {
            if !matches!(target.as_ref(), Expr::Ident(_)) {
                if let Some(Type::Custom(rec_name)) = self.infer_type(target) {
                    if let Some(fields) = self.records.get(&rec_name) {
                        if let Some((_, f_ty)) = fields.iter().find(|(k, _)| k == field) {
                            return Some(f_ty.clone());
                        }
                    }
                }
            }
        }
        if let Some(ref env) = self.type_env {
            return env.infer_type(expr);
        }
        if self.is_decimal(expr) {
            return Some(Type::Decimal);
        }
        None
    }

    pub fn is_decimal(&self, expr: &Expr) -> bool {
        if self.type_env.is_some() {
            return self.infer_type(expr) == Some(Type::Decimal);
        }
        match expr {
            Expr::Literal(Literal::Decimal(_)) => true,
            Expr::Ident(name) => {
                if let Some(&is_dec) = self.local_decimals.get(name) {
                    if is_dec {
                        return true;
                    }
                }
                if name == "result" {
                    if let Some(f) = self.current_func {
                        return f.return_type == Type::Decimal;
                    }
                }
                if let Some(f) = self.current_func {
                    for p in &f.params {
                        if &p.name == name && p.ty == Type::Decimal {
                            return true;
                        }
                    }
                }
                false
            }
            Expr::FieldAccess { field, .. } => {
                for fields in self.records.values() {
                    for (f_name, f_ty) in fields {
                        if f_name == field && *f_ty == Type::Decimal {
                            return true;
                        }
                    }
                }
                false
            }
            Expr::BinaryOp {
                left,
                op:
                    BinaryOperator::Add
                    | BinaryOperator::Subtract
                    | BinaryOperator::Multiply
                    | BinaryOperator::Divide
                    | BinaryOperator::Modulo,
                right,
            } => self.is_decimal(left) || self.is_decimal(right),
            Expr::UnaryOp {
                op: UnaryOperator::Negate,
                operand,
            } => self.is_decimal(operand),
            Expr::Call { callee, args } => {
                if let Expr::Ident(ref name) = **callee {
                    if let Some(target) = self.functions.get(name) {
                        return target.return_type == Type::Decimal;
                    }
                    if let Some((a, _, _)) = as_builtin_mul_div_floor(callee, args, self) {
                        return self.is_decimal(a);
                    }
                }
                false
            }
            Expr::Block { tail: Some(t), .. } => self.is_decimal(t),
            Expr::Match { arms, .. } => {
                if let Some(first) = arms.first() {
                    self.is_decimal(&first.body)
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

/// Translates an Axiom function and its `requires` / `ensures` contracts
/// into a standard SMT-LIB2 verification query.
pub fn generate_smtlib2(func: &FunctionDecl) -> Result<String, String> {
    generate_smtlib2_with_module(func, None)
}

/// Translates an Axiom function and returns query script with obligations count.
pub fn generate_smtlib2_and_obligations(func: &FunctionDecl) -> Result<(String, usize), String> {
    generate_smtlib2_with_module_and_obligations(func, None)
}

/// Translates an Axiom function with full module context into SMT-LIB2 format.
pub fn generate_smtlib2_with_module(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<String, String> {
    generate_smtlib2_with_module_and_obligations(func, module).map(|(query, _)| query)
}

/// Translates an Axiom function with full module context into SMT-LIB2 format,
/// and returns the total count of proof obligations checked (ensures + safety).
pub fn generate_smtlib2_with_module_and_obligations(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<(String, usize), String> {
    let structured = generate_structured_smtlib2_with_module(func, module)?;
    let count = structured.obligations.len();
    Ok((structured.combined_query, count))
}

fn first_record_with_invariant_in_type(ty: &Type, module: &Module) -> Option<String> {
    fn visit(ty: &Type, module: &Module, visiting: &mut HashSet<String>) -> Option<String> {
        if let Some(inner) = ty.as_option_inner() {
            return visit(&inner, module, visiting);
        }
        if let Some((ok_ty, err_ty)) = ty.as_result_parts() {
            return visit(&ok_ty, module, visiting).or_else(|| visit(&err_ty, module, visiting));
        }
        if let Some(inner) = ty.as_list_inner() {
            return visit(&inner, module, visiting);
        }
        let Type::Custom(type_name) = ty else {
            return None;
        };
        if !visiting.insert(type_name.clone()) {
            return None;
        }
        let found = module.types.iter().find_map(|def| match def {
            TypeDef::Record {
                name,
                fields,
                invariants,
            } if name == type_name => {
                if !invariants.is_empty() {
                    Some(name.clone())
                } else {
                    fields.iter().find_map(|f| visit(&f.ty, module, visiting))
                }
            }
            TypeDef::Enum { name, variants } if name == type_name => variants
                .iter()
                .find_map(|v| v.fields.iter().find_map(|f| visit(&f.ty, module, visiting))),
            _ => None,
        });
        visiting.remove(type_name);
        found
    }

    let mut visiting = HashSet::new();
    visit(ty, module, &mut visiting)
}

/// Returns the record type name if `func.return_type` is a `Record` (or transitively contains
/// a `Record` inside nested fields, enums, `Option`, or `Result`) with at least one invariant.
pub(crate) fn return_type_invariant_record_name(
    func: &FunctionDecl,
    module: &Module,
) -> Option<String> {
    collect_return_invariants(func, module)
        .into_iter()
        .next()
        .map(|(rec_name, _)| rec_name)
        .or_else(|| first_record_with_invariant_in_type(&func.return_type, module))
}

/// Collects expanded record invariants for all function parameters paired with their exact record name
/// (including nested records).
pub(crate) fn collect_param_invariants(
    func: &FunctionDecl,
    module: &Module,
) -> Vec<(String, Expr)> {
    let mut out = Vec::new();
    for p in &func.params {
        out.extend(module.expand_record_invariants_for_expr(&Expr::Ident(p.name.clone()), &p.ty));
    }
    out
}

/// Collects expanded record invariants for the function return value bound to `"result"`
/// paired with their exact record name (including nested records).
pub(crate) fn collect_return_invariants(
    func: &FunctionDecl,
    module: &Module,
) -> Vec<(String, Expr)> {
    module.expand_record_invariants_for_expr(&Expr::Ident("result".into()), &func.return_type)
}

/// Returns true if `func` is a standalone uncontracted ghost helper function
/// (no explicit `ensures` clauses and no return-type record invariant).
pub(crate) fn is_uncontracted_ghost_helper(func: &FunctionDecl, module: &Module) -> bool {
    func.is_ghost
        && func.ensures.is_empty()
        && return_type_invariant_record_name(func, module).is_none()
}

/// Translates an Axiom function with full module context into a structured SMT-LIB2 query
/// preserving the preamble and individual obligation metadata for per-obligation diagnostics.
pub fn generate_structured_smtlib2_with_module(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<StructuredSmtQuery, String> {
    if !func.effects.is_empty() {
        return Err(format!("function `{}` has side effects", func.name));
    }
    if func.contains_raw() {
        return Err(format!(
            "function `{}` contains Expr::Raw which cannot be verified with SMT",
            func.name
        ));
    }

    let dummy_mod = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    let effective_module = module.unwrap_or(&dummy_mod);
    let param_invariants = collect_param_invariants(func, effective_module);
    let return_invariants = collect_return_invariants(func, effective_module);

    if is_uncontracted_ghost_helper(func, effective_module) {
        return Err(format!(
            "ghost helper function `{}` has no standalone contract",
            func.name
        ));
    }
    let has_payload_return_invariant =
        effective_module.type_has_record_invariants(&func.return_type);
    if func.ensures.is_empty() && return_invariants.is_empty() && !has_payload_return_invariant {
        return Err(format!(
            "function `{}` has no ensures clauses or return invariants",
            func.name
        ));
    }

    let mut ctx = SmtContext::from_module(effective_module);
    ctx.current_func = Some(func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(effective_module, Some(func)));

    let mut preamble = String::new();
    preamble.push_str("; Axiom Formal Verification Query for: ");
    preamble.push_str(&func.name);
    preamble.push_str("\n(reset)\n(set-logic ALL)\n(set-option :produce-models true)\n\n");

    // 0. Declare supported non-recursive Enum datatypes in topological order
    preamble.push_str(&emit_enum_declarations(&ctx));

    // 1. Declare parameters (flattening records into scalar/enum constants)
    let mut flat_params = Vec::new();
    for p in &func.params {
        flatten_type_to_smt(
            &p.name,
            &p.ty,
            &ctx.records,
            &ctx.enums,
            &mut flat_params,
            0,
        )?;
    }
    for (name, smt_ty) in &flat_params {
        preamble.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }

    // 2. Declare result variable (or flattened result record fields)
    let mut flat_results = Vec::new();
    flatten_type_to_smt(
        "result",
        &func.return_type,
        &ctx.records,
        &ctx.enums,
        &mut flat_results,
        0,
    )?;
    for (name, smt_ty) in &flat_results {
        preamble.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }
    preamble.push('\n');

    // 2.5 Physical representation bounds: 64-bit signed integer range for inputs
    preamble.push_str("; Physical representation bounds: 64-bit signed integer range for inputs\n");
    for (name, smt_ty) in &flat_params {
        if smt_ty == "Int" {
            preamble.push_str(&format!(
                "(assert (and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807)))\n",
                name, name
            ));
        } else if ctx.enums.contains_key(smt_ty.as_str()) {
            emit_enum_param_bounds(name, smt_ty, &ctx, &mut preamble);
        }
    }
    for p in &func.params {
        emit_list_param_bounds(&p.name, &p.ty, &ctx, &mut preamble);
    }
    preamble.push('\n');

    let mut var_types: HashMap<String, String> = HashMap::new();
    for (name, smt_ty) in &flat_params {
        var_types.insert(name.clone(), smt_ty.clone());
    }
    for (name, smt_ty) in &flat_results {
        var_types.insert(name.clone(), smt_ty.clone());
    }

    // 3. Assert preconditions (Parameter Record Invariants + Requires)
    if !param_invariants.is_empty() || !func.requires.is_empty() {
        preamble.push_str("; Preconditions (Parameter Type Invariants and Requires)\n");
        for (rec_name, inv) in &param_invariants {
            let inlined_inv = inline_calls(inv, &ctx, 0)?;
            let inv_expr = expr_to_smt(&inlined_inv, &var_types, &ctx)?;
            preamble.push_str(&format!("; Invariant for record `{rec_name}`\n"));
            preamble.push_str(&format!("(assert {})\n", inv_expr));
        }
        for req in &func.requires {
            let inlined_req = inline_calls(req, &ctx, 0)?;
            let req_expr = expr_to_smt(&inlined_req, &var_types, &ctx)?;
            preamble.push_str(&format!("(assert {})\n", req_expr));
        }
        preamble.push('\n');
    }

    // 4. Bind function body to result
    preamble.push_str("; Function Body Definition\n");
    let inlined_body = inline_calls(&func.body, &ctx, 0)?;
    if flat_results.len() == 1 && flat_results[0].0 == "result" {
        let body_expr =
            expr_to_smt_with_expected(&inlined_body, &var_types, &ctx, Some(&func.return_type))?;
        preamble.push_str(&format!("(assert (= result {}))\n", body_expr));
        emit_result_seq_indexing_lemma(
            "result",
            &inlined_body,
            &func.return_type,
            &var_types,
            &ctx,
            &mut preamble,
        );
        preamble.push('\n');
    } else {
        // Returned a record: bind individual fields if body is a RecordInit or let block
        bind_record_body_to_results(&inlined_body, &var_types, &mut preamble, &ctx)?;
        emit_record_seq_indexing_lemmas(
            "result",
            &inlined_body,
            &func.return_type,
            None,
            &var_types,
            &ctx,
            &mut preamble,
        );
    }

    // 5. Collect structured obligations (Ensures, TypeInvariants, result bounds, arithmetic/call safety)
    let mut obligations: Vec<GeneratedObligation> = Vec::new();
    for (idx, ens) in func.ensures.iter().enumerate() {
        let inlined_ens = inline_calls(ens, &ctx, 0)?;
        let ens_expr = expr_to_smt(&inlined_ens, &var_types, &ctx)?;
        obligations.push(GeneratedObligation {
            id: format!("{}::ensures_{idx}", func.name),
            kind: ObligationKind::EnsuresClause(idx),
            description: format!("ensures clause #{idx}"),
            smt_expr: ens_expr,
        });
    }
    for (idx, (rec_name, inv)) in return_invariants.iter().enumerate() {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let inv_expr = expr_to_smt(&inlined_inv, &var_types, &ctx)?;
        obligations.push(GeneratedObligation {
            id: format!("{}::inv_{rec_name}_{idx}", func.name),
            kind: ObligationKind::TypeInvariant(rec_name.clone()),
            description: format!("return record `{rec_name}` invariant #{idx} holds"),
            smt_expr: inv_expr,
        });
    }
    // Safety range obligation: result Ints (and Enum Int/Decimal payloads) must not overflow 64-bit signed integer limits
    for (name, smt_ty) in &flat_results {
        if smt_ty == "Int" {
            let expr = format!(
                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                name, name
            );
            obligations.push(GeneratedObligation {
                id: format!("{}::overflow_{name}", func.name),
                kind: ObligationKind::Overflow,
                description: format!("result `{name}` fits in signed 64-bit integer range"),
                smt_expr: expr,
            });
        } else if ctx.enums.contains_key(smt_ty.as_str()) {
            for (idx, (kind, clause)) in enum_payload_obligations(name, smt_ty, &ctx)
                .into_iter()
                .enumerate()
            {
                let (id, description) = match &kind {
                    ObligationKind::TypeInvariant(rec_name) => (
                        format!("{}::inv_{rec_name}_{name}_v{idx}", func.name),
                        format!(
                            "result `{name}` enum payload record `{rec_name}` invariant #{idx} holds"
                        ),
                    ),
                    _ => (
                        format!("{}::overflow_{name}_v{idx}", func.name),
                        format!(
                            "result `{name}` enum payload variant #{idx} fits in signed 64-bit integer range"
                        ),
                    ),
                };
                obligations.push(GeneratedObligation {
                    id,
                    kind,
                    description,
                    smt_expr: clause,
                });
            }
        }
    }
    let mut return_list_obs = Vec::new();
    collect_flattened_list_obligations("result", &func.return_type, &ctx, &mut return_list_obs, 0);
    for (idx, (sym, kind, clause)) in return_list_obs.into_iter().enumerate() {
        let (id, description) = match &kind {
            ObligationKind::TypeInvariant(rec_name) => (
                format!("{}::inv_{rec_name}_{sym}_l{idx}", func.name),
                format!("result `{sym}` list element record `{rec_name}` invariant #{idx} holds"),
            ),
            _ => (
                format!("{}::overflow_{sym}_l{idx}", func.name),
                format!(
                    "result `{sym}` list length/element #{idx} fits in signed 64-bit integer range"
                ),
            ),
        };
        obligations.push(GeneratedObligation {
            id,
            kind,
            description,
            smt_expr: clause,
        });
    }

    // Collect arithmetic safety and callee contract obligations across body, requires, and ensures clauses
    let mut subexpr_obligations: Vec<SafetyObligation> = Vec::new();
    let mut safety_subs = HashMap::new();
    collect_safety_obligations_recursive(
        &func.body,
        &var_types,
        &mut safety_subs,
        &[],
        &mut subexpr_obligations,
        &ctx,
        0,
    )?;
    for (_, inv) in &param_invariants {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let mut inv_subs = HashMap::new();
        collect_safety_obligations_recursive(
            &inlined_inv,
            &var_types,
            &mut inv_subs,
            &[],
            &mut subexpr_obligations,
            &ctx,
            0,
        )?;
    }
    for req in &func.requires {
        let mut req_subs = HashMap::new();
        collect_safety_obligations_recursive(
            req,
            &var_types,
            &mut req_subs,
            &[],
            &mut subexpr_obligations,
            &ctx,
            0,
        )?;
    }
    for ens in &func.ensures {
        let mut ens_subs = HashMap::new();
        collect_safety_obligations_recursive(
            ens,
            &var_types,
            &mut ens_subs,
            &[],
            &mut subexpr_obligations,
            &ctx,
            0,
        )?;
    }
    for (_, inv) in &return_invariants {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let mut inv_subs = HashMap::new();
        collect_safety_obligations_recursive(
            &inlined_inv,
            &var_types,
            &mut inv_subs,
            &[],
            &mut subexpr_obligations,
            &ctx,
            0,
        )?;
    }
    let mut safety_idx = 0usize;
    for safe_ob in subexpr_obligations {
        if !obligations.iter().any(|ob| ob.smt_expr == safe_ob.smt_expr) {
            obligations.push(GeneratedObligation {
                id: format!("{}::safety_{safety_idx}", func.name),
                kind: safe_ob.kind,
                description: safe_ob.description,
                smt_expr: safe_ob.smt_expr,
            });
            safety_idx += 1;
        }
    }

    let mut combined_query = preamble.clone();
    combined_query.push_str(
        "; Goal: Find any counterexample violating Ensures clauses, Call-Site Preconditions, or 64-bit range safety\n",
    );

    if obligations.len() == 1 {
        combined_query.push_str(&format!("(assert (not {}))\n\n", obligations[0].smt_expr));
    } else {
        let mut all_obs = String::from("(and");
        for ob in &obligations {
            all_obs.push(' ');
            all_obs.push_str(&ob.smt_expr);
        }
        all_obs.push(')');
        combined_query.push_str(&format!("(assert (not {}))\n\n", all_obs));
    }

    // 6. Check satisfiability and retrieve model on counterexample
    combined_query.push_str("(check-sat)\n(get-model)\n");

    let seq_param_names: Vec<String> = flat_params
        .iter()
        .filter(|(_, smt_ty)| smt_ty.starts_with("(Seq "))
        .map(|(name, _)| name.clone())
        .collect();

    Ok(StructuredSmtQuery {
        preamble,
        combined_query,
        obligations,
        seq_param_names,
    })
}

fn flatten_type_to_smt(
    prefix: &str,
    ty: &Type,
    records: &HashMap<String, Vec<(String, Type)>>,
    enums: &HashMap<String, Vec<VariantDef>>,
    out: &mut Vec<(String, String)>,
    depth: usize,
) -> Result<(), String> {
    if depth > 8 {
        return Err("type nesting depth exceeded in SMT flattening".into());
    }
    if let Some(elem_ty) = ty.as_list_inner() {
        if !is_supported_smt_type(&elem_ty, records, enums, depth + 1) {
            return Err(format!(
                "unsupported list element type `{}` in SMT export",
                elem_ty.format_canonical()
            ));
        }
        out.push((prefix.replace('.', "_"), axiom_type_to_smt_sort(ty)));
        return Ok(());
    }
    match ty {
        Type::Int | Type::Decimal => {
            out.push((prefix.replace('.', "_"), "Int".into()));
            Ok(())
        }
        Type::Float => {
            out.push((prefix.replace('.', "_"), "Real".into()));
            Ok(())
        }
        Type::Bool => {
            out.push((prefix.replace('.', "_"), "Bool".into()));
            Ok(())
        }
        Type::Custom(name) => {
            if let Some(sort) = ty.smt_monomorphized_sort_name() {
                if enums.contains_key(&sort) {
                    out.push((prefix.replace('.', "_"), sort));
                    return Ok(());
                }
                return Err(format!(
                    "unsupported generic type `{}` in SMT export",
                    ty.format_canonical()
                ));
            }
            if let Some(fields) = records.get(name) {
                for (f_name, f_ty) in fields {
                    let field_prefix = format!("{}.{}", prefix, f_name);
                    flatten_type_to_smt(&field_prefix, f_ty, records, enums, out, depth + 1)?;
                }
                Ok(())
            } else if enums.contains_key(name) {
                out.push((prefix.replace('.', "_"), name.clone()));
                Ok(())
            } else {
                Err(format!("unsupported custom type `{}` in SMT export", name))
            }
        }
        _ => Err(format!(
            "unsupported parameter type `{:?}` in SMT export",
            ty
        )),
    }
}

fn bind_record_body_to_prefix(
    body: &Expr,
    prefix: &str,
    var_types: &HashMap<String, String>,
    smt: &mut String,
    ctx: &SmtContext,
) -> Result<(), String> {
    let fields = record_expr_to_field_smts(body, var_types, ctx)?;
    for (f_name, full_val) in fields {
        smt.push_str(&format!("(assert (= {prefix}_{f_name} {full_val}))\n"));
    }
    smt.push('\n');
    Ok(())
}

fn bind_record_body_to_results(
    body: &Expr,
    var_types: &HashMap<String, String>,
    smt: &mut String,
    ctx: &SmtContext,
) -> Result<(), String> {
    bind_record_body_to_prefix(body, "result", var_types, smt, ctx)
}

/// Generates an SMT-LIB2 equivalence query checking whether `orig_func` and `mutated_func`
/// produce identical outputs for every valid input satisfying 64-bit parameter bounds,
/// parameter Record invariants, and `orig_func.requires`.
///
/// Z3 returning `Unsat` proves the two bodies are mathematically equivalent on all valid inputs.
pub fn generate_equivalence_smtlib2_with_module(
    orig_func: &FunctionDecl,
    mutated_func: &FunctionDecl,
    module: &Module,
) -> Result<String, String> {
    if !orig_func.effects.is_empty() || !mutated_func.effects.is_empty() {
        return Err(format!(
            "cannot check semantic equivalence for effectful function `{}`",
            orig_func.name
        ));
    }
    if orig_func.contains_raw() || mutated_func.contains_raw() {
        return Err(format!(
            "cannot check semantic equivalence for function `{}` containing Expr::Raw",
            orig_func.name
        ));
    }

    let param_invariants = collect_param_invariants(orig_func, module);

    let mut ctx = SmtContext::from_module(module);
    ctx.current_func = Some(orig_func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(module, Some(orig_func)));
    ctx.functions.insert(orig_func.name.clone(), orig_func);

    let mut mut_ctx = SmtContext::from_module(module);
    mut_ctx.current_func = Some(mutated_func);
    mut_ctx.type_env = Some(axiom_ast::TypeEnv::new(module, Some(mutated_func)));
    mut_ctx
        .functions
        .insert(mutated_func.name.clone(), mutated_func);

    let mut smt = String::new();
    smt.push_str("; Axiom Semantic Equivalence Query for: ");
    smt.push_str(&orig_func.name);
    smt.push_str("\n(reset)\n(set-logic ALL)\n\n");

    // 0. Declare supported non-recursive Enum/Record datatypes in topological order
    smt.push_str(&emit_enum_declarations(&ctx));

    // 1. Declare parameters (flattening records into scalar/enum constants)
    let mut flat_params = Vec::new();
    for p in &orig_func.params {
        flatten_type_to_smt(
            &p.name,
            &p.ty,
            &ctx.records,
            &ctx.enums,
            &mut flat_params,
            0,
        )?;
    }
    for (name, smt_ty) in &flat_params {
        smt.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }

    // 2. Declare flattened orig_result and mut_result constants
    let mut flat_orig_results = Vec::new();
    flatten_type_to_smt(
        "orig_result",
        &orig_func.return_type,
        &ctx.records,
        &ctx.enums,
        &mut flat_orig_results,
        0,
    )?;
    let mut flat_mut_results = Vec::new();
    flatten_type_to_smt(
        "mut_result",
        &orig_func.return_type,
        &ctx.records,
        &ctx.enums,
        &mut flat_mut_results,
        0,
    )?;
    if flat_orig_results.len() != flat_mut_results.len() || flat_orig_results.is_empty() {
        return Err(format!(
            "result flattening mismatch while checking equivalence for `{}`",
            orig_func.name
        ));
    }

    let param_names: HashSet<&str> = flat_params.iter().map(|(n, _)| n.as_str()).collect();
    if flat_orig_results
        .iter()
        .chain(flat_mut_results.iter())
        .any(|(n, _)| param_names.contains(n.as_str()))
    {
        return Err(format!(
            "parameter name collides with equivalence result prefix in `{}`",
            orig_func.name
        ));
    }
    {
        let mut reserved = ctx.reserved_names.borrow_mut();
        for (name, _) in flat_orig_results.iter().chain(flat_mut_results.iter()) {
            reserved.insert(name.clone());
        }
    }

    for (name, smt_ty) in &flat_orig_results {
        smt.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }
    for (name, smt_ty) in &flat_mut_results {
        smt.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }
    smt.push('\n');

    // 2.5 Physical representation bounds: 64-bit signed integer range for inputs
    smt.push_str("; Physical representation bounds: 64-bit signed integer range for inputs\n");
    for (name, smt_ty) in &flat_params {
        if smt_ty == "Int" {
            smt.push_str(&format!(
                "(assert (and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807)))\n",
                name, name
            ));
        } else if ctx.enums.contains_key(smt_ty.as_str()) {
            emit_enum_param_bounds(name, smt_ty, &ctx, &mut smt);
        }
    }
    for p in &orig_func.params {
        emit_list_param_bounds(&p.name, &p.ty, &ctx, &mut smt);
    }
    smt.push('\n');

    let mut var_types: HashMap<String, String> = HashMap::new();
    for (name, smt_ty) in &flat_params {
        var_types.insert(name.clone(), smt_ty.clone());
    }
    for (name, smt_ty) in &flat_orig_results {
        var_types.insert(name.clone(), smt_ty.clone());
    }
    for (name, smt_ty) in &flat_mut_results {
        var_types.insert(name.clone(), smt_ty.clone());
    }

    // 3. Assert preconditions (Parameter Record Invariants + Requires)
    if !param_invariants.is_empty() || !orig_func.requires.is_empty() {
        smt.push_str("; Preconditions (Parameter Type Invariants and Requires)\n");
        for (rec_name, inv) in &param_invariants {
            let inlined_inv = inline_calls(inv, &ctx, 0)?;
            let inv_expr = expr_to_smt(&inlined_inv, &var_types, &ctx)?;
            smt.push_str(&format!("; Invariant for record `{rec_name}`\n"));
            smt.push_str(&format!("(assert {})\n", inv_expr));
        }
        for req in &orig_func.requires {
            let inlined_req = inline_calls(req, &ctx, 0)?;
            let req_expr = expr_to_smt(&inlined_req, &var_types, &ctx)?;
            smt.push_str(&format!("(assert {})\n", req_expr));
        }
        smt.push('\n');
    }

    // 4. Bind original body to orig_result and mutated body to mut_result
    smt.push_str("; Original Function Body Definition\n");
    let orig_inlined = inline_calls(&orig_func.body, &ctx, 0)?;
    if flat_orig_results.len() == 1 && flat_orig_results[0].0 == "orig_result" {
        let body_expr = expr_to_smt_with_expected(
            &orig_inlined,
            &var_types,
            &ctx,
            Some(&orig_func.return_type),
        )?;
        smt.push_str(&format!("(assert (= orig_result {}))\n\n", body_expr));
    } else {
        bind_record_body_to_prefix(&orig_inlined, "orig_result", &var_types, &mut smt, &ctx)?;
    }

    mut_ctx.call_id_counter.set(ctx.call_id_counter.get());
    *mut_ctx.reserved_names.borrow_mut() = ctx.reserved_names.borrow().clone();

    smt.push_str("; Mutated Function Body Definition\n");
    let mut_inlined = inline_calls(&mutated_func.body, &mut_ctx, 0)?;
    if flat_mut_results.len() == 1 && flat_mut_results[0].0 == "mut_result" {
        let body_expr = expr_to_smt_with_expected(
            &mut_inlined,
            &var_types,
            &mut_ctx,
            Some(&orig_func.return_type),
        )?;
        smt.push_str(&format!("(assert (= mut_result {}))\n\n", body_expr));
    } else {
        bind_record_body_to_prefix(&mut_inlined, "mut_result", &var_types, &mut smt, &mut_ctx)?;
    }

    // 5. Assert outputs differ on at least one valid input
    smt.push_str("; Goal: Find any valid input where original and mutated outputs differ\n");
    let eq_terms: Vec<String> = flat_orig_results
        .iter()
        .zip(flat_mut_results.iter())
        .map(|((orig_name, _), (mut_name, _))| format!("(= {orig_name} {mut_name})"))
        .collect();
    let eq_formula = if eq_terms.len() == 1 {
        eq_terms[0].clone()
    } else {
        format!("(and {})", eq_terms.join(" "))
    };
    smt.push_str(&format!("(assert (not {eq_formula}))\n\n"));
    smt.push_str("(check-sat)\n");

    Ok(smt)
}

fn is_record_expr(expr: &Expr, ctx: &SmtContext) -> bool {
    if matches!(expr, Expr::RecordInit { .. } | Expr::RecordUpdate { .. }) {
        return true;
    }
    if let Expr::Ident(ref name) = expr {
        if ctx.local_records.contains_key(name) || ctx.local_dt_records.contains_key(name) {
            return true;
        }
    }
    matches!(
        ctx.infer_type(expr),
        Some(Type::Custom(ref name)) if ctx.records.contains_key(name)
    )
}

fn flatten_dt_record_accessors(
    dt_smt: &str,
    rec_name: &str,
    prefix: &str,
    ctx: &SmtContext,
    out: &mut Vec<(String, String)>,
) {
    let Some(fields) = ctx.records.get(rec_name) else {
        return;
    };
    for (f_name, f_ty) in fields {
        let acc = format!(
            "({} {dt_smt})",
            record_field_accessor_name(rec_name, f_name)
        );
        let key = if prefix.is_empty() {
            f_name.clone()
        } else {
            format!("{prefix}_{f_name}")
        };
        match f_ty {
            Type::Custom(sub_rec) if ctx.records.contains_key(sub_rec) => {
                flatten_dt_record_accessors(&acc, sub_rec, &key, ctx, out);
            }
            _ => {
                out.push((key, acc));
            }
        }
    }
}

fn resolve_dt_record_field_access(expr: &Expr, ctx: &SmtContext) -> Option<(String, Type)> {
    let mut path_parts = Vec::new();
    let mut cur = expr;
    while let Expr::FieldAccess { target, field } = cur {
        path_parts.push(field.as_str());
        cur = target.as_ref();
    }
    path_parts.reverse();
    let Expr::Ident(root_name) = cur else {
        return None;
    };
    let (root_smt, root_rec) = ctx.local_dt_records.get(root_name)?;
    let mut cur_smt = root_smt.clone();
    let mut cur_ty = Type::Custom(root_rec.clone());
    for part in path_parts {
        let Type::Custom(rec_name) = cur_ty else {
            return None;
        };
        let fields = ctx.records.get(&rec_name)?;
        let (_, f_ty) = fields.iter().find(|(k, _)| k == part)?;
        cur_smt = format!(
            "({} {cur_smt})",
            record_field_accessor_name(&rec_name, part)
        );
        cur_ty = f_ty.clone();
    }
    Some((cur_smt, cur_ty))
}

fn assemble_record_dt_smt(
    rec_name: &str,
    prefix: &str,
    flat_fields: &[(String, String)],
    ctx: &SmtContext,
) -> Result<String, String> {
    let fields = ctx
        .records
        .get(rec_name)
        .ok_or_else(|| format!("unknown record `{rec_name}` in datatype construction"))?;
    let ctor = record_ctor_name(rec_name);
    if fields.is_empty() {
        return Ok(ctor);
    }
    let mut args = Vec::with_capacity(fields.len());
    for (f_name, f_ty) in fields {
        let key = if prefix.is_empty() {
            f_name.clone()
        } else {
            format!("{prefix}_{f_name}")
        };
        match f_ty {
            Type::Custom(sub_rec) if ctx.records.contains_key(sub_rec) => {
                args.push(assemble_record_dt_smt(sub_rec, &key, flat_fields, ctx)?);
            }
            _ => {
                let (_, val_smt) =
                    flat_fields.iter().find(|(k, _)| k == &key).ok_or_else(|| {
                        format!(
                            "missing field `{key}` when constructing record datatype `{rec_name}`"
                        )
                    })?;
                args.push(val_smt.clone());
            }
        }
    }
    Ok(format!("({ctor} {})", args.join(" ")))
}

fn record_expr_to_dt_smt(
    expr: &Expr,
    rec_name: &str,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Result<String, String> {
    if let Expr::Ident(name) = expr {
        if let Some((dt_smt, bound_rec)) = ctx.local_dt_records.get(name) {
            if bound_rec == rec_name {
                return Ok(dt_smt.clone());
            }
        }
    }
    if matches!(expr, Expr::FieldAccess { .. }) {
        if let Some((dt_smt, Type::Custom(field_rec))) = resolve_dt_record_field_access(expr, ctx) {
            if field_rec == rec_name {
                return Ok(dt_smt);
            }
        }
    }
    if matches!(expr, Expr::Index { .. }) {
        if let Some(Type::Custom(idx_rec)) = ctx.infer_type(expr) {
            if idx_rec == rec_name && ctx.record_dts.contains(&idx_rec) {
                return expr_to_smt(expr, var_types, ctx);
            }
        }
    }
    let flat_fields = record_expr_to_field_smts(expr, var_types, ctx)?;
    assemble_record_dt_smt(rec_name, "", &flat_fields, ctx)
}

fn record_field_sorts(
    ty: Option<&Type>,
    records: &HashMap<String, Vec<(String, Type)>>,
    enums: &HashMap<String, Vec<VariantDef>>,
) -> HashMap<String, String> {
    let mut sorts = HashMap::new();
    if let Some(Type::Custom(rec_name)) = ty {
        let mut flat = Vec::new();
        if flatten_type_to_smt(
            "__r",
            &Type::Custom(rec_name.clone()),
            records,
            enums,
            &mut flat,
            0,
        )
        .is_ok()
        {
            for (full_name, sort) in flat {
                if let Some(key) = full_name.strip_prefix("__r_") {
                    sorts.insert(key.to_string(), sort);
                }
            }
        }
    }
    sorts
}

fn wrap_with_let_group(smt: &mut String, bindings: &[(String, String)]) {
    if bindings.is_empty() {
        return;
    }
    let pairs = bindings
        .iter()
        .map(|(k, v)| format!("({k} {v})"))
        .collect::<Vec<_>>()
        .join(" ");
    *smt = format!("(let ({pairs}) {smt})");
}

fn wrap_with_let_groups(smt: &mut String, groups: &[Vec<(String, String)>]) {
    for group in groups.iter().rev() {
        wrap_with_let_group(smt, group);
    }
}

fn upsert_field(fields: &mut Vec<(String, String)>, key: String, val: String) {
    if let Some(entry) = fields.iter_mut().find(|(k, _)| k == &key) {
        entry.1 = val;
    } else {
        fields.push((key, val));
    }
}

fn bind_local_record(
    name: &str,
    inferred_ty: Option<&Type>,
    rec_fields: Vec<(String, String)>,
    child_ctx: &mut SmtContext,
    child_var_types: &mut HashMap<String, String>,
) -> Vec<(String, String)> {
    let field_sorts = record_field_sorts(inferred_ty, &child_ctx.records, &child_ctx.enums);
    let call_id = child_ctx.next_call_id();
    let mut seq = 0usize;
    let mut bindings = Vec::with_capacity(rec_fields.len());
    let mut local_map = Vec::with_capacity(rec_fields.len());
    for (f_key, f_smt) in rec_fields {
        seq += 1;
        let fresh = child_ctx.alloc_fresh_id(&format!("{name}_{f_key}"), call_id, seq);
        let sort = field_sorts
            .get(&f_key)
            .cloned()
            .unwrap_or_else(|| "Int".into());
        child_var_types.insert(fresh.clone(), sort);
        bindings.push((fresh.clone(), f_smt));
        local_map.push((f_key, fresh));
    }
    child_ctx.local_records.insert(name.to_string(), local_map);
    child_ctx.local_dt_records.remove(name);
    child_ctx.local_decimals.remove(name);
    child_ctx.local_smt_bindings.remove(name);
    if let Some(ref mut env) = child_ctx.type_env {
        if let Some(v_ty) = inferred_ty {
            env.insert(name.to_string(), v_ty.clone());
        }
    }
    bindings
}

fn merge_record_ite_fields(
    cond_smt: &str,
    then_fields: Vec<(String, String)>,
    else_fields: Vec<(String, String)>,
) -> Result<Vec<(String, String)>, String> {
    if then_fields.len() != else_fields.len() {
        return Err("match arms return records with mismatched field counts".into());
    }
    let mut merged = Vec::with_capacity(then_fields.len());
    for (k, then_smt) in then_fields {
        let (_, else_smt) = else_fields
            .iter()
            .find(|(ek, _)| ek == &k)
            .ok_or_else(|| format!("match arms disagree on record field `{k}`"))?;
        merged.push((k, format!("(ite {cond_smt} {then_smt} {else_smt})")));
    }
    Ok(merged)
}

fn eval_record_match_arm(
    arm: &axiom_ast::MatchArm,
    target: &Expr,
    cond_str: Option<&str>,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Result<Vec<(String, String)>, String> {
    let target_ty = ctx.infer_type(target);
    if is_option_none_ident_pattern(&arm.pattern, target_ty.as_ref(), ctx) {
        return record_expr_to_field_smts(&arm.body, var_types, ctx);
    }
    if let Pattern::Ident(ref id) = arm.pattern {
        let inferred_target_ty = target_ty;
        if is_record_expr(target, ctx) {
            let target_fields = record_expr_to_field_smts(target, var_types, ctx)?;
            let mut arm_ctx = ctx.clone();
            let mut arm_var_types = var_types.clone();
            if let Some(ref mut env) = arm_ctx.type_env {
                env.push_scope();
            }
            let bindings = bind_local_record(
                id,
                inferred_target_ty.as_ref(),
                target_fields,
                &mut arm_ctx,
                &mut arm_var_types,
            );
            let mut arm_fields = record_expr_to_field_smts(&arm.body, &arm_var_types, &arm_ctx)?;
            for (_, val_smt) in &mut arm_fields {
                wrap_with_let_group(val_smt, &bindings);
            }
            return Ok(arm_fields);
        }

        let target_smt = match cond_str {
            Some(s) => s.to_string(),
            None => expr_to_smt(target, var_types, ctx)?,
        };
        let mut arm_var_types = var_types.clone();
        let empty_subs = HashMap::new();
        let target_ty = inferred_target_ty
            .as_ref()
            .map(axiom_type_to_smt_sort)
            .unwrap_or_else(|| infer_expr_type(target, var_types, &empty_subs));
        arm_var_types.insert(id.clone(), target_ty);
        let mut arm_ctx = ctx.clone();
        let target_is_dec = ctx.is_decimal(target);
        arm_ctx.local_decimals.insert(id.clone(), target_is_dec);
        arm_ctx.local_records.remove(id);
        arm_ctx.local_dt_records.remove(id);
        arm_ctx.local_smt_bindings.remove(id);
        if let Some(ref mut env) = arm_ctx.type_env {
            env.push_scope();
            if let Some(ty) = inferred_target_ty {
                env.insert(id.clone(), ty);
            }
        }
        let mut arm_fields = record_expr_to_field_smts(&arm.body, &arm_var_types, &arm_ctx)?;
        for (_, val_smt) in &mut arm_fields {
            *val_smt = format!("(let (({id} {target_smt})) {val_smt})");
        }
        return Ok(arm_fields);
    }

    if let Pattern::Variant { .. } = arm.pattern {
        let target_smt = match cond_str {
            Some(s) => s.to_string(),
            None => expr_to_smt(target, var_types, ctx)?,
        };
        let target_ty = ctx.infer_type(target);
        let (_, bindings) =
            pattern_condition_and_bindings(&arm.pattern, &target_smt, target_ty.as_ref(), ctx)?;
        if !bindings.is_empty() {
            let mut arm_var_types = var_types.clone();
            let mut arm_ctx = ctx.clone();
            if let Some(ref mut env) = arm_ctx.type_env {
                env.push_scope();
            }
            let mut let_bindings = Vec::with_capacity(bindings.len());
            for (var_name, acc_smt, field_ty) in bindings {
                let smt_sort = axiom_type_to_smt_sort(&field_ty);
                arm_var_types.insert(var_name.clone(), smt_sort);
                arm_ctx
                    .local_decimals
                    .insert(var_name.clone(), field_ty == Type::Decimal);
                arm_ctx.local_records.remove(&var_name);
                arm_ctx.local_dt_records.remove(&var_name);
                arm_ctx.local_smt_bindings.remove(&var_name);
                if let Type::Custom(ref rec_name) = field_ty {
                    if ctx.record_dts.contains(rec_name) {
                        arm_ctx
                            .local_dt_records
                            .insert(var_name.clone(), (var_name.clone(), rec_name.clone()));
                    }
                }
                if let Some(ref mut env) = arm_ctx.type_env {
                    env.insert(var_name.clone(), field_ty);
                }
                let_bindings.push((var_name, acc_smt));
            }
            let mut arm_fields = record_expr_to_field_smts(&arm.body, &arm_var_types, &arm_ctx)?;
            for (_, val_smt) in &mut arm_fields {
                wrap_with_let_group(val_smt, &let_bindings);
            }
            return Ok(arm_fields);
        }
    }

    record_expr_to_field_smts(&arm.body, var_types, ctx)
}

fn record_expr_to_field_smts(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Result<Vec<(String, String)>, String> {
    match expr {
        Expr::RecordInit { ty_name, fields } => {
            let rec_field_tys = ty_name.as_ref().and_then(|rn| ctx.records.get(rn));
            let mut out = Vec::new();
            for (f_name, f_expr) in fields {
                if is_record_expr(f_expr, ctx) {
                    let sub_fields = record_expr_to_field_smts(f_expr, var_types, ctx)?;
                    for (sub_k, sub_smt) in sub_fields {
                        upsert_field(&mut out, format!("{f_name}_{sub_k}"), sub_smt);
                    }
                } else {
                    let expected_field_ty = rec_field_tys
                        .and_then(|fs| fs.iter().find(|(k, _)| k == f_name))
                        .map(|(_, ty)| ty);
                    let val_smt = if expected_field_ty == Some(&Type::Decimal) {
                        expr_to_smt_with_decimal_hint(f_expr, var_types, ctx)?
                    } else {
                        expr_to_smt_with_expected(f_expr, var_types, ctx, expected_field_ty)?
                    };
                    upsert_field(&mut out, f_name.clone(), val_smt);
                }
            }
            Ok(out)
        }
        Expr::Ident(var_name) => {
            if let Some((dt_smt, rec_name)) = ctx.local_dt_records.get(var_name) {
                let mut out = Vec::new();
                flatten_dt_record_accessors(dt_smt, rec_name, "", ctx, &mut out);
                return Ok(out);
            }
            if let Some(local_fields) = ctx.local_records.get(var_name) {
                return Ok(local_fields.clone());
            }
            if let Some(Type::Custom(rec_name)) = ctx.infer_type(expr) {
                if ctx.records.contains_key(&rec_name) {
                    let mut flat = Vec::new();
                    flatten_type_to_smt(
                        var_name,
                        &Type::Custom(rec_name),
                        &ctx.records,
                        &ctx.enums,
                        &mut flat,
                        0,
                    )?;
                    let prefix = format!("{}_", var_name.replace('.', "_"));
                    let fields = flat
                        .into_iter()
                        .map(|(full_name, _)| {
                            let key = full_name
                                .strip_prefix(&prefix)
                                .unwrap_or(&full_name)
                                .to_string();
                            (key, full_name)
                        })
                        .collect();
                    return Ok(fields);
                }
            }
            Err(format!(
                "record function body identifier `{var_name}` is not a known record"
            ))
        }
        Expr::Index { .. } => {
            if let Some(Type::Custom(rec_name)) = ctx.infer_type(expr) {
                if ctx.record_dts.contains(&rec_name) {
                    let dt_smt = expr_to_smt(expr, var_types, ctx)?;
                    let mut out = Vec::new();
                    flatten_dt_record_accessors(&dt_smt, &rec_name, "", ctx, &mut out);
                    return Ok(out);
                }
            }
            Err("indexed expression does not resolve to a supported record datatype".into())
        }
        Expr::FieldAccess { .. } => {
            let mut path_parts = Vec::new();
            let mut cur = expr;
            while let Expr::FieldAccess { target, field } = cur {
                path_parts.push(field.as_str());
                cur = target.as_ref();
            }
            path_parts.reverse();
            let base_fields = record_expr_to_field_smts(cur, var_types, ctx)?;
            let prefix = format!("{}_", path_parts.join("_"));
            let sub_fields: Vec<(String, String)> = base_fields
                .into_iter()
                .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|rest| (rest.to_string(), v)))
                .collect();
            if sub_fields.is_empty() {
                return Err(format!(
                    "field path `.{}` does not resolve to a record",
                    path_parts.join(".")
                ));
            }
            Ok(sub_fields)
        }
        Expr::RecordUpdate { base, updates, .. } => {
            let base_rec_tys = match ctx.infer_type(base) {
                Some(Type::Custom(ref rn)) => ctx.records.get(rn),
                _ => None,
            };
            let mut fields = record_expr_to_field_smts(base, var_types, ctx)?;
            for (upd_name, upd_expr) in updates {
                if is_record_expr(upd_expr, ctx) {
                    let sub_fields = record_expr_to_field_smts(upd_expr, var_types, ctx)?;
                    for (sub_k, sub_smt) in sub_fields {
                        upsert_field(&mut fields, format!("{upd_name}_{sub_k}"), sub_smt);
                    }
                } else {
                    let expected_field_ty = base_rec_tys
                        .and_then(|fs| fs.iter().find(|(k, _)| k == upd_name))
                        .map(|(_, ty)| ty);
                    let val_smt = if expected_field_ty == Some(&Type::Decimal) {
                        expr_to_smt_with_decimal_hint(upd_expr, var_types, ctx)?
                    } else {
                        expr_to_smt_with_expected(upd_expr, var_types, ctx, expected_field_ty)?
                    };
                    upsert_field(&mut fields, upd_name.clone(), val_smt);
                }
            }
            Ok(fields)
        }
        Expr::Block { statements, tail } => {
            let mut let_groups: Vec<Vec<(String, String)>> = Vec::new();
            let mut child_ctx = ctx.clone();
            let mut child_var_types = var_types.clone();
            if let Some(ref mut env) = child_ctx.type_env {
                env.push_scope();
            }
            for (stmt_idx, s) in statements.iter().enumerate() {
                if let Expr::Let { name, value } = s {
                    let base_ty = child_ctx
                        .inlined_param_types
                        .borrow()
                        .get(name)
                        .cloned()
                        .or_else(|| child_ctx.infer_type(value));
                    let inferred_ty = match base_ty {
                        Some(ref t) if !type_contains_wildcard(t) => Some(t.clone()),
                        other => infer_let_binding_expected_type(
                            name,
                            other.as_ref(),
                            &statements[stmt_idx + 1..],
                            tail.as_deref(),
                            None,
                            &child_ctx,
                        )
                        .or(other),
                    };
                    if is_record_expr(value, &child_ctx) {
                        let rec_fields =
                            record_expr_to_field_smts(value, &child_var_types, &child_ctx)?;
                        let group = bind_local_record(
                            name,
                            inferred_ty.as_ref(),
                            rec_fields,
                            &mut child_ctx,
                            &mut child_var_types,
                        );
                        let_groups.push(group);
                    } else {
                        let val_smt = expr_to_smt_with_expected(
                            value,
                            &child_var_types,
                            &child_ctx,
                            inferred_ty.as_ref(),
                        )?;
                        let empty_subs = HashMap::new();
                        let smt_ty = inferred_ty
                            .as_ref()
                            .map(axiom_type_to_smt_sort)
                            .unwrap_or_else(|| {
                                infer_expr_type(value, &child_var_types, &empty_subs)
                            });
                        let is_dec = child_ctx.is_decimal(value);
                        child_ctx.local_decimals.insert(name.clone(), is_dec);
                        child_ctx.local_records.remove(name);
                        child_ctx.local_dt_records.remove(name);
                        child_ctx.local_smt_bindings.remove(name);
                        child_var_types.insert(name.clone(), smt_ty);
                        if let Some(ref mut env) = child_ctx.type_env {
                            if let Some(v_ty) = inferred_ty {
                                env.insert(name.clone(), v_ty);
                            }
                        }
                        let_groups.push(vec![(name.clone(), val_smt)]);
                    }
                }
            }
            let Some(tail_expr) = tail else {
                return Err("record block body missing tail expression".into());
            };
            let mut fields = record_expr_to_field_smts(tail_expr, &child_var_types, &child_ctx)?;
            for (_, val_smt) in &mut fields {
                wrap_with_let_groups(val_smt, &let_groups);
            }
            Ok(fields)
        }
        Expr::Match { target, arms } => {
            if arms.is_empty() {
                return Err("empty match expression in SMT translation".into());
            }
            let target_ty = ctx.infer_type(target);
            let mut reachable_arms = Vec::new();
            for arm in arms {
                reachable_arms.push(arm);
                if is_catch_all_pattern(&arm.pattern, target_ty.as_ref(), ctx) {
                    break;
                }
            }

            if reachable_arms.len() == 1
                && is_catch_all_pattern(&reachable_arms[0].pattern, target_ty.as_ref(), ctx)
            {
                return eval_record_match_arm(reachable_arms[0], target, None, var_types, ctx);
            }

            let cond_str = expr_to_smt(target, var_types, ctx)?;
            let last_idx = reachable_arms.len() - 1;
            if is_catch_all_pattern(&reachable_arms[last_idx].pattern, target_ty.as_ref(), ctx) {
                let mut current_else = eval_record_match_arm(
                    reachable_arms[last_idx],
                    target,
                    Some(&cond_str),
                    var_types,
                    ctx,
                )?;
                for arm in reachable_arms[..last_idx].iter().rev() {
                    let (pat_cond_opt, _) = pattern_condition_smt_with_ctx(
                        &arm.pattern,
                        &cond_str,
                        target_ty.as_ref(),
                        ctx,
                    )?;
                    let pat_cond = pat_cond_opt.ok_or_else(|| {
                        "unexpected catch-all before last reachable arm".to_string()
                    })?;
                    let arm_fields =
                        eval_record_match_arm(arm, target, Some(&cond_str), var_types, ctx)?;
                    current_else = merge_record_ite_fields(&pat_cond, arm_fields, current_else)?;
                }
                return Ok(current_else);
            }

            if is_exhaustive_enum_match(&reachable_arms, target_ty.as_ref(), ctx) {
                let mut current_else = eval_record_match_arm(
                    reachable_arms[last_idx],
                    target,
                    Some(&cond_str),
                    var_types,
                    ctx,
                )?;
                for arm in reachable_arms[..last_idx].iter().rev() {
                    let (pat_cond_opt, _) = pattern_condition_smt_with_ctx(
                        &arm.pattern,
                        &cond_str,
                        target_ty.as_ref(),
                        ctx,
                    )?;
                    let pat_cond = pat_cond_opt.ok_or_else(|| {
                        "unexpected catch-all before last reachable arm".to_string()
                    })?;
                    let arm_fields =
                        eval_record_match_arm(arm, target, Some(&cond_str), var_types, ctx)?;
                    current_else = merge_record_ite_fields(&pat_cond, arm_fields, current_else)?;
                }
                return Ok(current_else);
            }

            if reachable_arms.len() == 2 {
                match (&reachable_arms[0].pattern, &reachable_arms[1].pattern) {
                    (
                        Pattern::Literal(Literal::Bool(true)),
                        Pattern::Literal(Literal::Bool(false)),
                    ) => {
                        let true_fields = eval_record_match_arm(
                            reachable_arms[0],
                            target,
                            Some(&cond_str),
                            var_types,
                            ctx,
                        )?;
                        let false_fields = eval_record_match_arm(
                            reachable_arms[1],
                            target,
                            Some(&cond_str),
                            var_types,
                            ctx,
                        )?;
                        return merge_record_ite_fields(&cond_str, true_fields, false_fields);
                    }
                    (
                        Pattern::Literal(Literal::Bool(false)),
                        Pattern::Literal(Literal::Bool(true)),
                    ) => {
                        let false_fields = eval_record_match_arm(
                            reachable_arms[0],
                            target,
                            Some(&cond_str),
                            var_types,
                            ctx,
                        )?;
                        let true_fields = eval_record_match_arm(
                            reachable_arms[1],
                            target,
                            Some(&cond_str),
                            var_types,
                            ctx,
                        )?;
                        return merge_record_ite_fields(&cond_str, true_fields, false_fields);
                    }
                    _ => {}
                }
            }

            Err("complex match pattern translation requires full ADT solver encoding or catch-all default".into())
        }
        _ => Err("record function body must evaluate to a record".into()),
    }
}

fn flatten_block(statements: Vec<Expr>, tail: Option<Box<Expr>>) -> Expr {
    let mut flat_stmts = statements;
    match tail {
        Some(tail_box) => match *tail_box {
            Expr::Block {
                statements: inner_stmts,
                tail: inner_tail,
            } => {
                flat_stmts.extend(inner_stmts);
                if flat_stmts.is_empty() {
                    if let Some(it) = inner_tail {
                        *it
                    } else {
                        Expr::Block {
                            statements: flat_stmts,
                            tail: None,
                        }
                    }
                } else {
                    Expr::Block {
                        statements: flat_stmts,
                        tail: inner_tail,
                    }
                }
            }
            other => {
                if flat_stmts.is_empty() {
                    other
                } else {
                    Expr::Block {
                        statements: flat_stmts,
                        tail: Some(Box::new(other)),
                    }
                }
            }
        },
        None => Expr::Block {
            statements: flat_stmts,
            tail: None,
        },
    }
}

/// Collects all identifiers (types, functions, fields, parameters, let variables, patterns)
/// across the entire module to construct a reserved name set for hygienic symbol generation.
pub fn collect_module_reserved_names(module: &Module) -> HashSet<String> {
    let mut names = HashSet::new();
    let keywords = [
        "result",
        "true",
        "false",
        "Int",
        "Real",
        "Bool",
        "String",
        "Unit",
        "Decimal",
        "let",
        "assert",
        "check-sat",
        "get-model",
        "declare-const",
        "define-fun",
        "and",
        "or",
        "not",
        "ite",
        "mod",
        "div",
        "to_real",
        "to_int",
    ];
    for kw in &keywords {
        names.insert((*kw).to_string());
    }

    for ty in &module.types {
        match ty {
            TypeDef::Record { name, fields, .. } => {
                names.insert(name.clone());
                names.insert(record_ctor_name(name));
                for f in fields {
                    names.insert(f.name.clone());
                    names.insert(record_field_accessor_name(name, &f.name));
                }
            }
            TypeDef::Enum { name, variants } => {
                names.insert(name.clone());
                for v in variants {
                    names.insert(v.name.clone());
                    names.insert(enum_ctor_name(name, &v.name));
                    for (idx, f) in v.fields.iter().enumerate() {
                        names.insert(f.name.clone());
                        names.insert(enum_accessor_name(name, &v.name, idx));
                    }
                }
            }
        }
    }

    for eff in &module.effects {
        names.insert(eff.name.clone());
        for op in &eff.operations {
            names.insert(op.name.clone());
        }
    }

    for func in &module.functions {
        collect_function_reserved_names(func, &mut names);
    }

    names
}

pub fn collect_function_reserved_names(func: &FunctionDecl, names: &mut HashSet<String>) {
    names.insert(func.name.clone());
    for p in &func.params {
        names.insert(p.name.clone());
    }
    for req in &func.requires {
        collect_expr_identifiers(req, names);
    }
    for ens in &func.ensures {
        collect_expr_identifiers(ens, names);
    }
    collect_expr_identifiers(&func.body, names);
}

fn collect_expr_identifiers(expr: &Expr, names: &mut HashSet<String>) {
    match expr {
        Expr::Ident(name) | Expr::Hole(name) => {
            names.insert(name.clone());
        }
        Expr::Let { name, value } => {
            names.insert(name.clone());
            collect_expr_identifiers(value, names);
        }
        Expr::Block { statements, tail } => {
            for s in statements {
                collect_expr_identifiers(s, names);
            }
            if let Some(t) = tail {
                collect_expr_identifiers(t, names);
            }
        }
        Expr::BinaryOp { left, right, .. } => {
            collect_expr_identifiers(left, names);
            collect_expr_identifiers(right, names);
        }
        Expr::UnaryOp { operand, .. } => {
            collect_expr_identifiers(operand, names);
        }
        Expr::Call { callee, args } => {
            collect_expr_identifiers(callee, names);
            for a in args {
                collect_expr_identifiers(a, names);
            }
        }
        Expr::FieldAccess { target, field } => {
            collect_expr_identifiers(target, names);
            names.insert(field.clone());
        }
        Expr::RecordInit { fields, .. } => {
            for (f, v) in fields {
                names.insert(f.clone());
                collect_expr_identifiers(v, names);
            }
        }
        Expr::RecordUpdate { base, updates, .. } => {
            collect_expr_identifiers(base, names);
            for (f, v) in updates {
                names.insert(f.clone());
                collect_expr_identifiers(v, names);
            }
        }
        Expr::Match { target, arms } => {
            collect_expr_identifiers(target, names);
            for arm in arms {
                collect_pattern_identifiers(&arm.pattern, names);
                collect_expr_identifiers(&arm.body, names);
            }
        }
        Expr::ListLit(elems) => {
            for e in elems {
                collect_expr_identifiers(e, names);
            }
        }
        Expr::Index { target, index } => {
            collect_expr_identifiers(target, names);
            collect_expr_identifiers(index, names);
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
            collect_expr_identifiers(start, names);
            collect_expr_identifiers(end, names);
            names.insert(var.clone());
            collect_expr_identifiers(body, names);
        }
        _ => {}
    }
}

fn collect_pattern_identifiers(pattern: &Pattern, names: &mut HashSet<String>) {
    match pattern {
        Pattern::Ident(name) => {
            names.insert(name.clone());
        }
        Pattern::Variant { fields, .. } => {
            for f in fields {
                collect_pattern_identifiers(f, names);
            }
        }
        _ => {}
    }
}

fn alpha_rename_pattern(
    pattern: &Pattern,
    call_id: usize,
    seq: &mut usize,
    renames: &mut HashMap<String, String>,
    ctx: &SmtContext,
) -> Pattern {
    match pattern {
        Pattern::Wildcard => Pattern::Wildcard,
        Pattern::Literal(lit) => Pattern::Literal(lit.clone()),
        Pattern::Ident(name) => {
            *seq += 1;
            let fresh_name = ctx.alloc_fresh_id(name, call_id, *seq);
            renames.insert(name.clone(), fresh_name.clone());
            Pattern::Ident(fresh_name)
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let new_fields = fields
                .iter()
                .map(|f| alpha_rename_pattern(f, call_id, seq, renames, ctx))
                .collect();
            Pattern::Variant {
                enum_name: enum_name.clone(),
                variant_name: variant_name.clone(),
                fields: new_fields,
            }
        }
    }
}

fn alpha_rename_locals(
    expr: &Expr,
    call_id: usize,
    seq: &mut usize,
    renames: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Expr {
    match expr {
        Expr::Ident(name) => {
            if let Some(new_name) = renames.get(name) {
                Expr::Ident(new_name.clone())
            } else {
                Expr::Ident(name.clone())
            }
        }
        Expr::Let { name, value } => {
            let new_value = alpha_rename_locals(value, call_id, seq, renames, ctx);
            *seq += 1;
            let fresh_name = ctx.alloc_fresh_id(name, call_id, *seq);
            Expr::Let {
                name: fresh_name,
                value: Box::new(new_value),
            }
        }
        Expr::Block { statements, tail } => {
            let mut curr_renames = renames.clone();
            let mut new_stmts = Vec::with_capacity(statements.len());
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    let new_val = alpha_rename_locals(value, call_id, seq, &curr_renames, ctx);
                    *seq += 1;
                    let fresh_name = ctx.alloc_fresh_id(name, call_id, *seq);
                    curr_renames.insert(name.clone(), fresh_name.clone());
                    new_stmts.push(Expr::Let {
                        name: fresh_name,
                        value: Box::new(new_val),
                    });
                } else {
                    new_stmts.push(alpha_rename_locals(stmt, call_id, seq, &curr_renames, ctx));
                }
            }
            let new_tail = tail
                .as_ref()
                .map(|t| Box::new(alpha_rename_locals(t, call_id, seq, &curr_renames, ctx)));
            Expr::Block {
                statements: new_stmts,
                tail: new_tail,
            }
        }
        Expr::Match { target, arms } => {
            let new_target = alpha_rename_locals(target, call_id, seq, renames, ctx);
            let new_arms = arms
                .iter()
                .map(|arm| {
                    let mut arm_renames = renames.clone();
                    let new_pattern =
                        alpha_rename_pattern(&arm.pattern, call_id, seq, &mut arm_renames, ctx);
                    let new_body = alpha_rename_locals(&arm.body, call_id, seq, &arm_renames, ctx);
                    axiom_ast::MatchArm {
                        pattern: new_pattern,
                        body: new_body,
                    }
                })
                .collect();
            Expr::Match {
                target: Box::new(new_target),
                arms: new_arms,
            }
        }
        Expr::FieldAccess { target, field } => Expr::FieldAccess {
            target: Box::new(alpha_rename_locals(target, call_id, seq, renames, ctx)),
            field: field.clone(),
        },
        Expr::RecordInit { ty_name, fields } => {
            let new_fields = fields
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        alpha_rename_locals(v, call_id, seq, renames, ctx),
                    )
                })
                .collect();
            Expr::RecordInit {
                ty_name: ty_name.clone(),
                fields: new_fields,
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let new_base = alpha_rename_locals(base, call_id, seq, renames, ctx);
            let new_updates = updates
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        alpha_rename_locals(v, call_id, seq, renames, ctx),
                    )
                })
                .collect();
            Expr::RecordUpdate {
                ty_name: ty_name.clone(),
                base: Box::new(new_base),
                updates: new_updates,
            }
        }
        Expr::Call { callee, args } => {
            let new_callee = alpha_rename_locals(callee, call_id, seq, renames, ctx);
            let new_args = args
                .iter()
                .map(|a| alpha_rename_locals(a, call_id, seq, renames, ctx))
                .collect();
            Expr::Call {
                callee: Box::new(new_callee),
                args: new_args,
            }
        }
        Expr::BinaryOp { left, op, right } => Expr::BinaryOp {
            left: Box::new(alpha_rename_locals(left, call_id, seq, renames, ctx)),
            op: op.clone(),
            right: Box::new(alpha_rename_locals(right, call_id, seq, renames, ctx)),
        },
        Expr::UnaryOp { op, operand } => Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(alpha_rename_locals(operand, call_id, seq, renames, ctx)),
        },
        Expr::ListLit(elems) => Expr::ListLit(
            elems
                .iter()
                .map(|e| alpha_rename_locals(e, call_id, seq, renames, ctx))
                .collect(),
        ),
        Expr::Index { target, index } => Expr::Index {
            target: Box::new(alpha_rename_locals(target, call_id, seq, renames, ctx)),
            index: Box::new(alpha_rename_locals(index, call_id, seq, renames, ctx)),
        },
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = alpha_rename_locals(start, call_id, seq, renames, ctx);
            let new_end = alpha_rename_locals(end, call_id, seq, renames, ctx);
            *seq += 1;
            let fresh_var = ctx.alloc_fresh_id(var, call_id, *seq);
            let mut inner_renames = renames.clone();
            inner_renames.insert(var.clone(), fresh_var.clone());
            let new_body = alpha_rename_locals(body, call_id, seq, &inner_renames, ctx);
            Expr::Forall {
                var: fresh_var,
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
            let new_start = alpha_rename_locals(start, call_id, seq, renames, ctx);
            let new_end = alpha_rename_locals(end, call_id, seq, renames, ctx);
            *seq += 1;
            let fresh_var = ctx.alloc_fresh_id(var, call_id, *seq);
            let mut inner_renames = renames.clone();
            inner_renames.insert(var.clone(), fresh_var.clone());
            let new_body = alpha_rename_locals(body, call_id, seq, &inner_renames, ctx);
            Expr::Exists {
                var: fresh_var,
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            }
        }
        _ => expr.clone(),
    }
}

fn instantiate_callee_body(
    target_func: &FunctionDecl,
    param_subs: &HashMap<String, Expr>,
    call_id: usize,
    seq: &mut usize,
    ctx: &SmtContext,
) -> Expr {
    let renamed_body = alpha_rename_locals(&target_func.body, call_id, seq, &HashMap::new(), ctx);
    substitute_expr(&renamed_body, param_subs)
}

fn inline_calls(expr: &Expr, ctx: &SmtContext, depth: usize) -> Result<Expr, String> {
    if depth > 16 {
        return Err("recursion limit exceeded while inlining SMT calls".into());
    }

    match expr {
        Expr::Call { callee, args } => {
            if let Expr::Ident(ref fn_name) = **callee {
                if let Some(target_func) = ctx.functions.get(fn_name) {
                    if !target_func.effects.is_empty() {
                        return Err(format!(
                            "cannot verify function calling effectful `{fn_name}`"
                        ));
                    }
                    let inlined_args: Vec<Expr> = args
                        .iter()
                        .map(|a| inline_calls(a, ctx, depth + 1))
                        .collect::<Result<_, _>>()?;

                    if inlined_args.len() != target_func.params.len() {
                        return Err(format!(
                            "call to `{fn_name}` argument count mismatch: expected {}, got {}",
                            target_func.params.len(),
                            inlined_args.len()
                        ));
                    }
                    for (param, arg) in target_func.params.iter().zip(&inlined_args) {
                        let actual_ty = ctx.infer_type(arg);
                        if let Some(ref act) = actual_ty {
                            let effective_ty = match (&param.ty, arg) {
                                (Type::Decimal, Expr::Literal(Literal::Float(_))) => Type::Decimal,
                                _ => act.clone(),
                            };
                            if !axiom_ast::types_compatible_with_wildcards(&param.ty, &effective_ty)
                            {
                                return Err(format!(
                                    "call argument type mismatch in inlining `{fn_name}`: parameter `{}` expects {:?}, found {:?}",
                                    param.name, param.ty, act
                                ));
                            }
                        }
                    }

                    let call_id = ctx.next_call_id();
                    let mut seq = 0usize;
                    let mut arg_bindings = Vec::with_capacity(target_func.params.len());
                    let mut param_subs = HashMap::new();

                    for (param, arg) in target_func.params.iter().zip(inlined_args) {
                        let is_record_param = matches!(
                            &param.ty,
                            Type::Custom(name) if ctx.records.contains_key(name)
                        );
                        if is_record_param {
                            // Substitute flattened record arguments directly rather than emitting
                            // an undeclared `(let ((p arg)) ...)` binding in SMT-LIB2.
                            param_subs.insert(param.name.clone(), arg);
                        } else {
                            seq += 1;
                            let fresh_param = ctx.alloc_fresh_id(&param.name, call_id, seq);
                            ctx.inlined_param_types
                                .borrow_mut()
                                .insert(fresh_param.clone(), param.ty.clone());
                            arg_bindings.push(Expr::Let {
                                name: fresh_param.clone(),
                                value: Box::new(arg),
                            });
                            param_subs.insert(param.name.clone(), Expr::Ident(fresh_param));
                        }
                    }

                    let replaced_body =
                        instantiate_callee_body(target_func, &param_subs, call_id, &mut seq, ctx);
                    let inlined_body = inline_calls(&replaced_body, ctx, depth + 1)?;
                    return Ok(flatten_block(arg_bindings, Some(Box::new(inlined_body))));
                }
            }
            // If function is not known in module, keep as-is
            let inlined_callee = inline_calls(callee, ctx, depth + 1)?;
            let inlined_args = args
                .iter()
                .map(|a| inline_calls(a, ctx, depth + 1))
                .collect::<Result<_, _>>()?;
            Ok(Expr::Call {
                callee: Box::new(inlined_callee),
                args: inlined_args,
            })
        }
        Expr::FieldAccess { target, field } => {
            let inlined_target = inline_calls(target, ctx, depth)?;
            if let Expr::RecordInit { fields, .. } = &inlined_target {
                if let Some((_, f_expr)) = fields.iter().find(|(k, _)| k == field) {
                    return Ok(f_expr.clone());
                }
            }
            if let Expr::RecordUpdate { base, updates, .. } = &inlined_target {
                if let Some((_, f_expr)) = updates.iter().rev().find(|(k, _)| k == field) {
                    return Ok(f_expr.clone());
                }
                return inline_calls(
                    &Expr::FieldAccess {
                        target: base.clone(),
                        field: field.clone(),
                    },
                    ctx,
                    depth + 1,
                );
            }
            Ok(Expr::FieldAccess {
                target: Box::new(inlined_target),
                field: field.clone(),
            })
        }
        Expr::RecordInit { ty_name, fields } => {
            let new_fields = fields
                .iter()
                .map(|(k, v)| Ok((k.clone(), inline_calls(v, ctx, depth)?)))
                .collect::<Result<_, String>>()?;
            Ok(Expr::RecordInit {
                ty_name: ty_name.clone(),
                fields: new_fields,
            })
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let new_base = inline_calls(base, ctx, depth)?;
            let new_updates = updates
                .iter()
                .map(|(k, v)| Ok((k.clone(), inline_calls(v, ctx, depth)?)))
                .collect::<Result<_, String>>()?;
            Ok(Expr::RecordUpdate {
                ty_name: ty_name.clone(),
                base: Box::new(new_base),
                updates: new_updates,
            })
        }
        Expr::BinaryOp { left, op, right } => Ok(Expr::BinaryOp {
            left: Box::new(inline_calls(left, ctx, depth)?),
            op: op.clone(),
            right: Box::new(inline_calls(right, ctx, depth)?),
        }),
        Expr::UnaryOp { op, operand } => Ok(Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(inline_calls(operand, ctx, depth)?),
        }),
        Expr::Let { name, value } => Ok(Expr::Let {
            name: name.clone(),
            value: Box::new(inline_calls(value, ctx, depth)?),
        }),
        Expr::Block { statements, tail } => {
            let new_stmts = statements
                .iter()
                .map(|s| inline_calls(s, ctx, depth))
                .collect::<Result<_, _>>()?;
            let new_tail = match tail {
                Some(t) => Some(Box::new(inline_calls(t, ctx, depth)?)),
                None => None,
            };
            Ok(Expr::Block {
                statements: new_stmts,
                tail: new_tail,
            })
        }
        Expr::Match { target, arms } => {
            let new_target = inline_calls(target, ctx, depth)?;
            let new_arms = arms
                .iter()
                .map(|arm| {
                    Ok(axiom_ast::MatchArm {
                        pattern: arm.pattern.clone(),
                        body: inline_calls(&arm.body, ctx, depth)?,
                    })
                })
                .collect::<Result<_, String>>()?;
            Ok(Expr::Match {
                target: Box::new(new_target),
                arms: new_arms,
            })
        }
        Expr::ListLit(elems) => Ok(Expr::ListLit(
            elems
                .iter()
                .map(|e| inline_calls(e, ctx, depth))
                .collect::<Result<_, _>>()?,
        )),
        Expr::Index { target, index } => Ok(Expr::Index {
            target: Box::new(inline_calls(target, ctx, depth)?),
            index: Box::new(inline_calls(index, ctx, depth)?),
        }),
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = inline_calls(start, ctx, depth)?;
            let new_end = inline_calls(end, ctx, depth)?;
            let mut inner_ctx = ctx.clone();
            inner_ctx.local_decimals.insert(var.clone(), false);
            inner_ctx.local_records.remove(var);
            inner_ctx.local_dt_records.remove(var);
            inner_ctx.local_smt_bindings.remove(var);
            if let Some(ref mut env) = inner_ctx.type_env {
                env.push_scope();
                env.insert(var.clone(), Type::Int);
            }
            let new_body = inline_calls(body, &inner_ctx, depth)?;
            Ok(Expr::Forall {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            })
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let new_start = inline_calls(start, ctx, depth)?;
            let new_end = inline_calls(end, ctx, depth)?;
            let mut inner_ctx = ctx.clone();
            inner_ctx.local_decimals.insert(var.clone(), false);
            inner_ctx.local_records.remove(var);
            inner_ctx.local_dt_records.remove(var);
            inner_ctx.local_smt_bindings.remove(var);
            if let Some(ref mut env) = inner_ctx.type_env {
                env.push_scope();
                env.insert(var.clone(), Type::Int);
            }
            let new_body = inline_calls(body, &inner_ctx, depth)?;
            Ok(Expr::Exists {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(new_body),
            })
        }
        _ => Ok(expr.clone()),
    }
}

fn substitute_expr(expr: &Expr, subs: &HashMap<String, Expr>) -> Expr {
    match expr {
        Expr::Ident(name) => {
            if let Some(sub) = subs.get(name) {
                sub.clone()
            } else {
                Expr::Ident(name.clone())
            }
        }
        Expr::FieldAccess { target, field } => {
            let new_target = substitute_expr(target, subs);
            if let Expr::RecordInit { fields, .. } = &new_target {
                if let Some((_, f_expr)) = fields.iter().find(|(k, _)| k == field) {
                    return f_expr.clone();
                }
            }
            Expr::FieldAccess {
                target: Box::new(new_target),
                field: field.clone(),
            }
        }
        Expr::RecordInit { ty_name, fields } => {
            let new_fields = fields
                .iter()
                .map(|(k, v)| (k.clone(), substitute_expr(v, subs)))
                .collect();
            Expr::RecordInit {
                ty_name: ty_name.clone(),
                fields: new_fields,
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let new_base = substitute_expr(base, subs);
            let new_updates = updates
                .iter()
                .map(|(k, v)| (k.clone(), substitute_expr(v, subs)))
                .collect();
            Expr::RecordUpdate {
                ty_name: ty_name.clone(),
                base: Box::new(new_base),
                updates: new_updates,
            }
        }
        Expr::Call { callee, args } => {
            let new_callee = substitute_expr(callee, subs);
            let new_args = args.iter().map(|a| substitute_expr(a, subs)).collect();
            Expr::Call {
                callee: Box::new(new_callee),
                args: new_args,
            }
        }
        Expr::BinaryOp { left, op, right } => Expr::BinaryOp {
            left: Box::new(substitute_expr(left, subs)),
            op: op.clone(),
            right: Box::new(substitute_expr(right, subs)),
        },
        Expr::UnaryOp { op, operand } => Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(substitute_expr(operand, subs)),
        },
        Expr::Let { name, value } => {
            let new_value = substitute_expr(value, subs);
            let mut inner_subs = subs.clone();
            inner_subs.remove(name);
            Expr::Let {
                name: name.clone(),
                value: Box::new(new_value),
            }
        }
        Expr::Block { statements, tail } => {
            let mut new_stmts = Vec::new();
            let mut curr_subs = subs.clone();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    let new_val = substitute_expr(value, &curr_subs);
                    curr_subs.remove(name);
                    new_stmts.push(Expr::Let {
                        name: name.clone(),
                        value: Box::new(new_val),
                    });
                } else {
                    new_stmts.push(substitute_expr(stmt, &curr_subs));
                }
            }
            let new_tail = tail
                .as_ref()
                .map(|t| Box::new(substitute_expr(t, &curr_subs)));
            Expr::Block {
                statements: new_stmts,
                tail: new_tail,
            }
        }
        Expr::Match { target, arms } => {
            let new_target = substitute_expr(target, subs);
            let new_arms = arms
                .iter()
                .map(|arm| {
                    let mut arm_subs = subs.clone();
                    remove_pattern_bindings(&arm.pattern, &mut arm_subs);
                    axiom_ast::MatchArm {
                        pattern: arm.pattern.clone(),
                        body: substitute_expr(&arm.body, &arm_subs),
                    }
                })
                .collect();
            Expr::Match {
                target: Box::new(new_target),
                arms: new_arms,
            }
        }
        Expr::ListLit(elems) => {
            Expr::ListLit(elems.iter().map(|e| substitute_expr(e, subs)).collect())
        }
        Expr::Index { target, index } => Expr::Index {
            target: Box::new(substitute_expr(target, subs)),
            index: Box::new(substitute_expr(index, subs)),
        },
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = substitute_expr(start, subs);
            let new_end = substitute_expr(end, subs);
            let mut inner_subs = subs.clone();
            inner_subs.remove(var);
            Expr::Forall {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(substitute_expr(body, &inner_subs)),
            }
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let new_start = substitute_expr(start, subs);
            let new_end = substitute_expr(end, subs);
            let mut inner_subs = subs.clone();
            inner_subs.remove(var);
            Expr::Exists {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(substitute_expr(body, &inner_subs)),
            }
        }
        _ => expr.clone(),
    }
}

/// 生成符合 Rust 向零截断（Truncation Towards Zero）语义的整数除法 SMT 表达式
pub fn emit_trunc_div_smt(l: &str, r: &str) -> String {
    format!(
        "(ite (>= {l} 0) (ite (>= {r} 0) (div {l} {r}) (- (div {l} (- {r})))) (ite (>= {r} 0) (- (div (- {l}) {r})) (div (- {l}) (- {r}))))",
        l = l,
        r = r
    )
}

/// 生成符合 Rust 规范（余数符号与被除数一致）的整数取模 SMT 表达式
pub fn emit_trunc_mod_smt(l: &str, r: &str) -> String {
    format!(
        "(ite (>= {l} 0) (ite (>= {r} 0) (mod {l} {r}) (mod {l} (- {r}))) (ite (>= {r} 0) (- (mod (- {l}) {r})) (- (mod (- {l}) (- {r})))))",
        l = l,
        r = r
    )
}

fn expr_to_smt_with_decimal_hint(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Result<String, String> {
    if let Expr::Literal(Literal::Float(f)) = expr {
        if !f.is_finite() {
            return Err("non-finite float in SMT query".into());
        }
        let micros = axiom_ast::float_to_decimal_micros(*f);
        if micros < 0 {
            return Ok(format!("(- {})", micros.abs()));
        } else {
            return Ok(micros.to_string());
        }
    }
    expr_to_smt(expr, var_types, ctx)
}

fn check_mixed_decimal_int(
    op: &BinaryOperator,
    lt: Option<&Type>,
    rt: Option<&Type>,
) -> Result<(), String> {
    let is_mixed = matches!(
        (lt, rt),
        (Some(Type::Decimal), Some(Type::Int)) | (Some(Type::Int), Some(Type::Decimal))
    );
    if is_mixed
        && matches!(
            op,
            BinaryOperator::Add
                | BinaryOperator::Subtract
                | BinaryOperator::Modulo
                | BinaryOperator::Equal
                | BinaryOperator::Is
                | BinaryOperator::NotEqual
                | BinaryOperator::LessThan
                | BinaryOperator::LessThanOrEqual
                | BinaryOperator::GreaterThan
                | BinaryOperator::GreaterThanOrEqual
        )
    {
        return Err(format!("cannot mix Decimal and Int in operator {op:?}"));
    }
    Ok(())
}

fn expr_to_smt(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
) -> Result<String, String> {
    expr_to_smt_with_expected(expr, var_types, ctx, None)
}

fn expr_to_smt_with_expected(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    expected_ty: Option<&Type>,
) -> Result<String, String> {
    match expr {
        Expr::Literal(Literal::Int(n)) => {
            if *n == I64_MIN {
                Ok("(- 9223372036854775808)".into())
            } else if *n < 0 {
                Ok(format!("(- {})", n.abs()))
            } else {
                Ok(n.to_string())
            }
        }
        Expr::Literal(Literal::Decimal(n)) => {
            if *n == I64_MIN {
                Ok("(- 9223372036854775808)".into())
            } else if *n < 0 {
                Ok(format!("(- {})", n.abs()))
            } else {
                Ok(n.to_string())
            }
        }
        Expr::Literal(Literal::Float(f)) => {
            if !f.is_finite() {
                return Err("non-finite float in SMT query".into());
            }
            if *f < 0.0 {
                Ok(format!("(- {})", format_float(f.abs())))
            } else {
                Ok(format_float(*f))
            }
        }
        Expr::Literal(Literal::Bool(b)) => Ok(if *b { "true".into() } else { "false".into() }),
        Expr::Literal(Literal::Unit) => Ok(UNIT_CTOR_NAME.into()),
        Expr::Ident(name) => {
            if let Some(bound_smt) = ctx.local_smt_bindings.get(name) {
                return Ok(bound_smt.clone());
            }
            if is_builtin_option_none_expr(expr, ctx) {
                return resolve_option_none_ctor(expected_ty, ctx);
            }
            Ok(name.replace('.', "_"))
        }
        Expr::FieldAccess { .. } => {
            if let Some((enum_name, variant_name)) = resolve_enum_unit_variant(expr, ctx) {
                return Ok(enum_ctor_name(&enum_name, &variant_name));
            }
            if is_builtin_option_none_expr(expr, ctx) {
                return resolve_option_none_ctor(expected_ty, ctx);
            }
            if is_enum_payload_variant_missing_args(expr, ctx) {
                return Err(
                    "enum payload variant requires constructor arguments in SMT translation".into(),
                );
            }
            if let Some((dt_field_smt, _)) = resolve_dt_record_field_access(expr, ctx) {
                return Ok(dt_field_smt);
            }
            if let Expr::FieldAccess { target, field } = expr {
                // `resolve_dt_record_field_access` above already handles DT-sorted record roots.
                // Skip flattened scalar field paths (e.g. `b.primary.balance` when `ledger__Account`
                // is only in `record_dts` because another field is `List<ledger__Account>`) as well
                // as `RecordInit`/`RecordUpdate`/`Block` expressions handled by
                // `record_expr_to_field_smts` below.
                if !matches!(
                    target.as_ref(),
                    Expr::Ident(_)
                        | Expr::RecordInit { .. }
                        | Expr::RecordUpdate { .. }
                        | Expr::Block { .. }
                ) && expr_to_field_path(target).is_none()
                {
                    if let Some(Type::Custom(rec_name)) = ctx.infer_type(target) {
                        if ctx.record_dts.contains(&rec_name) {
                            let target_smt = expr_to_smt(target, var_types, ctx)?;
                            let acc = record_field_accessor_name(&rec_name, field);
                            return Ok(format!("({acc} {target_smt})"));
                        }
                    }
                }
            }
            if let Some(path) = expr_to_field_path(expr) {
                if let Some((root, rest)) = path.split_once('.') {
                    if let Some(local_fields) = ctx.local_records.get(root) {
                        let rel_key = rest.replace('.', "_");
                        if let Some((_, f_smt)) = local_fields.iter().find(|(k, _)| k == &rel_key) {
                            return Ok(f_smt.clone());
                        }
                    }
                }
                Ok(path.replace('.', "_"))
            } else {
                let mut path_parts = Vec::new();
                let mut cur = expr;
                while let Expr::FieldAccess { target, field } = cur {
                    path_parts.push(field.as_str());
                    cur = target.as_ref();
                }
                path_parts.reverse();
                let rel_key = path_parts.join("_");
                let target_fields = record_expr_to_field_smts(cur, var_types, ctx)?;
                if let Some((_, f_smt)) = target_fields.iter().find(|(k, _)| k == &rel_key) {
                    Ok(f_smt.clone())
                } else {
                    Err(format!(
                        "unresolvable field access `.{}` in SMT translation",
                        path_parts.join(".")
                    ))
                }
            }
        }
        Expr::UnaryOp { op, operand } => {
            let inner = expr_to_smt(operand, var_types, ctx)?;
            match op {
                UnaryOperator::Negate => Ok(format!("(- {})", inner)),
                UnaryOperator::Not => Ok(format!("(not {})", inner)),
            }
        }
        Expr::BinaryOp { left, op, right } => {
            // Enum variant tag check (`x is Enum.Variant` or `x is Variant`)
            if *op == BinaryOperator::Is {
                if let Some((enum_name, variant_name)) =
                    resolve_is_enum_variant(left, right, var_types, ctx)
                {
                    let l = expr_to_smt(left, var_types, ctx)?;
                    let ctor = enum_ctor_name(&enum_name, &variant_name);
                    return Ok(format!("((_ is {ctor}) {l})"));
                }
            }

            // Structural equality/inequality for Record values
            if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual)
                && is_record_expr(left, ctx)
                && is_record_expr(right, ctx)
            {
                let l_fields = record_expr_to_field_smts(left, var_types, ctx)?;
                let r_fields = record_expr_to_field_smts(right, var_types, ctx)?;
                if l_fields.len() != r_fields.len() {
                    return Err("cannot compare records with mismatched field counts".into());
                }
                let eq_smt = if l_fields.is_empty() {
                    "true".to_string()
                } else {
                    let mut eqs = Vec::with_capacity(l_fields.len());
                    for (k, lv) in &l_fields {
                        let (_, rv) = r_fields.iter().find(|(rk, _)| rk == k).ok_or_else(|| {
                            format!("cannot compare records: missing field `{k}`")
                        })?;
                        eqs.push(format!("(= {lv} {rv})"));
                    }
                    if eqs.len() == 1 {
                        eqs.into_iter().next().unwrap()
                    } else {
                        format!("(and {})", eqs.join(" "))
                    }
                };
                return if *op == BinaryOperator::NotEqual {
                    Ok(format!("(not {eq_smt})"))
                } else {
                    Ok(eq_smt)
                };
            }

            let mut lt = ctx.infer_type(left);
            let mut rt = ctx.infer_type(right);

            // 上下文精化：仅当一方为 Decimal 且另一方为 FloatLiteral 时，精化为 Decimal
            if lt == Some(Type::Decimal)
                && matches!(right.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                rt = Some(Type::Decimal);
            } else if rt == Some(Type::Decimal)
                && matches!(left.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                lt = Some(Type::Decimal);
            }

            check_mixed_decimal_int(op, lt.as_ref(), rt.as_ref())?;

            let is_expected_hint = |ty: &Type| {
                ctx.smt_enum_key_for_type(ty).is_some()
                    || (ty.as_list_inner().is_some() && !type_contains_wildcard(ty))
            };
            let l_expected = if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                rt.as_ref().filter(|ty| is_expected_hint(ty))
            } else {
                None
            };
            let r_expected = if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                lt.as_ref().filter(|ty| is_expected_hint(ty))
            } else {
                None
            };

            let l = if rt == Some(Type::Decimal)
                && matches!(left.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                expr_to_smt_with_decimal_hint(left, var_types, ctx)?
            } else {
                expr_to_smt_with_expected(left, var_types, ctx, l_expected)?
            };

            let r = if lt == Some(Type::Decimal)
                && matches!(right.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                expr_to_smt_with_decimal_hint(right, var_types, ctx)?
            } else {
                expr_to_smt_with_expected(right, var_types, ctx, r_expected)?
            };

            match (lt, rt) {
                (Some(Type::Decimal), Some(Type::Decimal)) => match op {
                    BinaryOperator::Multiply => {
                        return Ok(emit_trunc_div_smt(&format!("(* {} {})", l, r), "1000000"));
                    }
                    BinaryOperator::Divide => {
                        return Ok(emit_trunc_div_smt(&format!("(* {} 1000000)", l), &r));
                    }
                    _ => {}
                },
                (Some(Type::Decimal), Some(Type::Int)) => match op {
                    BinaryOperator::Multiply => {
                        return Ok(format!("(* {} {})", l, r));
                    }
                    BinaryOperator::Divide => {
                        return Ok(emit_trunc_div_smt(&l, &r));
                    }
                    _ => {}
                },
                (Some(Type::Int), Some(Type::Decimal)) => match op {
                    BinaryOperator::Multiply => {
                        return Ok(format!("(* {} {})", l, r));
                    }
                    BinaryOperator::Divide => {
                        return Ok(emit_trunc_div_smt(&format!("(* {} 1000000000000)", l), &r));
                    }
                    _ => {}
                },
                _ => {
                    if ctx.is_decimal(left) && ctx.is_decimal(right) {
                        match op {
                            BinaryOperator::Multiply => {
                                return Ok(emit_trunc_div_smt(
                                    &format!("(* {} {})", l, r),
                                    "1000000",
                                ));
                            }
                            BinaryOperator::Divide => {
                                return Ok(emit_trunc_div_smt(&format!("(* {} 1000000)", l), &r));
                            }
                            _ => {}
                        }
                    }
                }
            }

            match op {
                BinaryOperator::Divide => {
                    let empty_subs = HashMap::new();
                    let is_real = infer_expr_type(left, var_types, &empty_subs) == "Real"
                        || infer_expr_type(right, var_types, &empty_subs) == "Real";
                    if is_real {
                        Ok(format!("(/ {} {})", l, r))
                    } else {
                        Ok(emit_trunc_div_smt(&l, &r))
                    }
                }
                BinaryOperator::Modulo => Ok(emit_trunc_mod_smt(&l, &r)),
                _ => {
                    let smt_op = match op {
                        BinaryOperator::Add => "+",
                        BinaryOperator::Subtract => "-",
                        BinaryOperator::Multiply => "*",
                        BinaryOperator::Equal | BinaryOperator::Is => "=",
                        BinaryOperator::NotEqual => "distinct",
                        BinaryOperator::LessThan => "<",
                        BinaryOperator::LessThanOrEqual => "<=",
                        BinaryOperator::GreaterThan => ">",
                        BinaryOperator::GreaterThanOrEqual => ">=",
                        BinaryOperator::And => "and",
                        BinaryOperator::Or => "or",
                        BinaryOperator::Implies => "=>",
                        BinaryOperator::Divide | BinaryOperator::Modulo => unreachable!(),
                    };
                    Ok(format!("({} {} {})", smt_op, l, r))
                }
            }
        }
        Expr::Let { name, value } => {
            let val = expr_to_smt(value, var_types, ctx)?;
            Ok(format!("(let (({} {})))", name, val))
        }
        Expr::Block { statements, tail } => {
            if statements.is_empty() {
                if let Some(t) = tail {
                    expr_to_smt_with_expected(t, var_types, ctx, expected_ty)
                } else {
                    Ok("0".into())
                }
            } else {
                build_block_smt(statements, tail.as_deref(), var_types, ctx, expected_ty)
            }
        }
        Expr::Call { callee, args } => {
            if let Some((enum_name, variant_def)) = is_enum_variant_callee(callee, ctx) {
                if args.len() != variant_def.fields.len() {
                    return Err(format!(
                        "enum constructor `{enum_name}.{}` expects {} argument(s), got {}",
                        variant_def.name,
                        variant_def.fields.len(),
                        args.len()
                    ));
                }
                let ctor = enum_ctor_name(&enum_name, &variant_def.name);
                if args.is_empty() {
                    return Ok(ctor);
                }
                let mut arg_smts = Vec::with_capacity(args.len());
                for (arg, field_def) in args.iter().zip(&variant_def.fields) {
                    let arg_smt = match &field_def.ty {
                        Type::Decimal => expr_to_smt_with_decimal_hint(arg, var_types, ctx)?,
                        Type::Custom(rec_name) if ctx.record_dts.contains(rec_name) => {
                            record_expr_to_dt_smt(arg, rec_name, var_types, ctx)?
                        }
                        _ => expr_to_smt_with_expected(arg, var_types, ctx, Some(&field_def.ty))?,
                    };
                    arg_smts.push(arg_smt);
                }
                return Ok(format!("({ctor} {})", arg_smts.join(" ")));
            }
            if let Some((kind, variant)) = is_builtin_option_result_callee(callee, ctx) {
                if args.len() != 1 {
                    return Err(format!(
                        "{kind}.{variant} constructor expects 1 argument, got {}",
                        args.len()
                    ));
                }
                let (sort, variant_def) =
                    resolve_builtin_ctor_sort(kind, variant, &args[0], expected_ty, ctx)?;
                let ctor = enum_ctor_name(&sort, &variant_def.name);
                let field_def = &variant_def.fields[0];
                let arg_smt = match &field_def.ty {
                    Type::Decimal => expr_to_smt_with_decimal_hint(&args[0], var_types, ctx)?,
                    Type::Custom(rec_name) if ctx.record_dts.contains(rec_name) => {
                        record_expr_to_dt_smt(&args[0], rec_name, var_types, ctx)?
                    }
                    _ => expr_to_smt_with_expected(&args[0], var_types, ctx, Some(&field_def.ty))?,
                };
                return Ok(format!("({ctor} {arg_smt})"));
            }
            if let Some(list_op) = as_builtin_list_op(callee, args, ctx) {
                match list_op {
                    BuiltinListOp::Len(xs) => {
                        let xs_ty = ctx.infer_type(xs);
                        let xs_smt = expr_to_smt_with_expected(xs, var_types, ctx, xs_ty.as_ref())?;
                        return Ok(format!("(seq.len {xs_smt})"));
                    }
                    BuiltinListOp::Push(xs, val) => {
                        let xs_ty = ctx.infer_type(xs);
                        let val_ty = ctx.infer_type(val);
                        let elem_ty = resolve_concrete_list_elem_ty(
                            expected_ty,
                            xs_ty.as_ref(),
                            val_ty.as_ref(),
                        )
                        .ok_or_else(|| {
                            "cannot determine concrete element type for list push in SMT"
                                .to_string()
                        })?;
                        if !is_supported_smt_type(&elem_ty, &ctx.records, &ctx.enums, 0) {
                            return Err(format!(
                                "unsupported list element type `{}` in SMT export",
                                elem_ty.format_canonical()
                            ));
                        }
                        let list_ty = Type::make_list(elem_ty.clone());
                        let xs_smt = expr_to_smt_with_expected(xs, var_types, ctx, Some(&list_ty))?;
                        let val_smt = match &elem_ty {
                            Type::Decimal => expr_to_smt_with_decimal_hint(val, var_types, ctx)?,
                            Type::Custom(rec_name) if ctx.record_dts.contains(rec_name) => {
                                record_expr_to_dt_smt(val, rec_name, var_types, ctx)?
                            }
                            _ => expr_to_smt_with_expected(val, var_types, ctx, Some(&elem_ty))?,
                        };
                        return Ok(format!("(seq.++ {xs_smt} (seq.unit {val_smt}))"));
                    }
                    BuiltinListOp::Concat(xs, ys) => {
                        let xs_ty = ctx.infer_type(xs);
                        let ys_ty = ctx.infer_type(ys);
                        let elem_ty = resolve_concrete_list_elem_ty(
                            expected_ty,
                            xs_ty.as_ref(),
                            ys_ty.as_ref().and_then(Type::as_list_inner).as_ref(),
                        )
                        .ok_or_else(|| {
                            "cannot determine concrete element type for list concat in SMT"
                                .to_string()
                        })?;
                        if !is_supported_smt_type(&elem_ty, &ctx.records, &ctx.enums, 0) {
                            return Err(format!(
                                "unsupported list element type `{}` in SMT export",
                                elem_ty.format_canonical()
                            ));
                        }
                        let list_ty = Type::make_list(elem_ty);
                        let xs_smt = expr_to_smt_with_expected(xs, var_types, ctx, Some(&list_ty))?;
                        let ys_smt = expr_to_smt_with_expected(ys, var_types, ctx, Some(&list_ty))?;
                        return Ok(format!("(seq.++ {xs_smt} {ys_smt})"));
                    }
                }
            }
            if let Some((a, b, c)) = as_builtin_mul_div_floor(callee, args, ctx) {
                let a_ty = ctx.infer_type(a);
                let a_smt = match a_ty {
                    Some(Type::Decimal) => expr_to_smt_with_decimal_hint(a, var_types, ctx)?,
                    _ => expr_to_smt_with_expected(a, var_types, ctx, a_ty.as_ref())?,
                };
                let b_smt = expr_to_smt_with_expected(b, var_types, ctx, Some(&Type::Int))?;
                let c_smt = expr_to_smt_with_expected(c, var_types, ctx, Some(&Type::Int))?;
                return Ok(format!("(div (* {a_smt} {b_smt}) {c_smt})"));
            }
            let callee_str = expr_to_smt(callee, var_types, ctx)?;
            let mut s = format!("({}", callee_str);
            for arg in args {
                s.push(' ');
                s.push_str(&expr_to_smt(arg, var_types, ctx)?);
            }
            s.push(')');
            Ok(s)
        }
        Expr::Match { target, arms } => {
            if arms.is_empty() {
                return Err("empty match expression in SMT translation".into());
            }

            let target_ty = ctx.infer_type(target);

            // 1. 按照物理执行顺序收集可达臂，遇到首个 catch-all (Wildcard 或 Ident) 立即截断后续不可达死分支
            let mut reachable_arms = Vec::new();
            for arm in arms {
                reachable_arms.push(arm);
                if is_catch_all_pattern(&arm.pattern, target_ty.as_ref(), ctx) {
                    break;
                }
            }

            let cond_str = expr_to_smt(target, var_types, ctx)?;

            // 2. 若首臂即为不可反驳 catch-all，直接翻译该臂 body（若是 Ident 则建立词法绑定）
            if reachable_arms.len() == 1
                && is_catch_all_pattern(&reachable_arms[0].pattern, target_ty.as_ref(), ctx)
            {
                return eval_scalar_match_arm(
                    reachable_arms[0],
                    target,
                    &cond_str,
                    target_ty.as_ref(),
                    var_types,
                    ctx,
                    expected_ty,
                );
            }

            // 3. 情形 A：最后一条可达臂为 catch-all (通配符或标识符)
            let last_idx = reachable_arms.len() - 1;
            if is_catch_all_pattern(&reachable_arms[last_idx].pattern, target_ty.as_ref(), ctx) {
                let mut current_else = eval_scalar_match_arm(
                    reachable_arms[last_idx],
                    target,
                    &cond_str,
                    target_ty.as_ref(),
                    var_types,
                    ctx,
                    expected_ty,
                )?;

                for arm in reachable_arms[..last_idx].iter().rev() {
                    let (pat_cond_opt, _) = pattern_condition_smt_with_ctx(
                        &arm.pattern,
                        &cond_str,
                        target_ty.as_ref(),
                        ctx,
                    )?;
                    let pat_cond = pat_cond_opt.ok_or_else(|| {
                        "unexpected catch-all before last reachable arm".to_string()
                    })?;
                    let body_smt = eval_scalar_match_arm(
                        arm,
                        target,
                        &cond_str,
                        target_ty.as_ref(),
                        var_types,
                        ctx,
                        expected_ty,
                    )?;
                    current_else = format!("(ite {} {} {})", pat_cond, body_smt, current_else);
                }
                return Ok(current_else);
            }

            // 4. 情形 B：布尔完备匹配 (true 与 false 双臂)
            if reachable_arms.len() == 2 {
                match (&reachable_arms[0].pattern, &reachable_arms[1].pattern) {
                    (
                        Pattern::Literal(Literal::Bool(true)),
                        Pattern::Literal(Literal::Bool(false)),
                    ) => {
                        let true_body = expr_to_smt_with_expected(
                            &reachable_arms[0].body,
                            var_types,
                            ctx,
                            expected_ty,
                        )?;
                        let false_body = expr_to_smt_with_expected(
                            &reachable_arms[1].body,
                            var_types,
                            ctx,
                            expected_ty,
                        )?;
                        return Ok(format!("(ite {} {} {})", cond_str, true_body, false_body));
                    }
                    (
                        Pattern::Literal(Literal::Bool(false)),
                        Pattern::Literal(Literal::Bool(true)),
                    ) => {
                        let false_body = expr_to_smt_with_expected(
                            &reachable_arms[0].body,
                            var_types,
                            ctx,
                            expected_ty,
                        )?;
                        let true_body = expr_to_smt_with_expected(
                            &reachable_arms[1].body,
                            var_types,
                            ctx,
                            expected_ty,
                        )?;
                        return Ok(format!("(ite {} {} {})", cond_str, true_body, false_body));
                    }
                    _ => {}
                }
            }

            // 5. 情形 C：完备的非递归 Enum 匹配（无需 catch-all `_`）
            if is_exhaustive_enum_match(&reachable_arms, target_ty.as_ref(), ctx) {
                let mut current_else = eval_scalar_match_arm(
                    reachable_arms[last_idx],
                    target,
                    &cond_str,
                    target_ty.as_ref(),
                    var_types,
                    ctx,
                    expected_ty,
                )?;
                for arm in reachable_arms[..last_idx].iter().rev() {
                    let (pat_cond_opt, _) = pattern_condition_smt_with_ctx(
                        &arm.pattern,
                        &cond_str,
                        target_ty.as_ref(),
                        ctx,
                    )?;
                    let pat_cond = pat_cond_opt.ok_or_else(|| {
                        "unexpected catch-all before last reachable arm".to_string()
                    })?;
                    let body_smt = eval_scalar_match_arm(
                        arm,
                        target,
                        &cond_str,
                        target_ty.as_ref(),
                        var_types,
                        ctx,
                        expected_ty,
                    )?;
                    current_else = format!("(ite {} {} {})", pat_cond, body_smt, current_else);
                }
                return Ok(current_else);
            }

            Err("complex match pattern translation requires full ADT solver encoding or catch-all default".into())
        }
        Expr::ListLit(elems) => {
            if elems.is_empty() {
                let elem_ty = expected_ty
                    .and_then(Type::as_list_inner)
                    .filter(|t| !type_contains_wildcard(t))
                    .ok_or_else(|| {
                        "cannot determine concrete element type for empty list literal in SMT"
                            .to_string()
                    })?;
                if !is_supported_smt_type(&elem_ty, &ctx.records, &ctx.enums, 0) {
                    return Err(format!(
                        "unsupported list element type `{}` in SMT export",
                        elem_ty.format_canonical()
                    ));
                }
                let elem_sort = axiom_type_to_smt_sort(&elem_ty);
                return Ok(format!("(as seq.empty (Seq {elem_sort}))"));
            }
            let fallback_elem_ty = elems
                .iter()
                .filter_map(|e| ctx.infer_type(e))
                .find(|t| !type_contains_wildcard(t));
            let elem_ty =
                resolve_concrete_list_elem_ty(expected_ty, None, fallback_elem_ty.as_ref())
                    .ok_or_else(|| {
                        "cannot determine concrete element type for list literal in SMT".to_string()
                    })?;
            if !is_supported_smt_type(&elem_ty, &ctx.records, &ctx.enums, 0) {
                return Err(format!(
                    "unsupported list element type `{}` in SMT export",
                    elem_ty.format_canonical()
                ));
            }
            let mut encoded = Vec::with_capacity(elems.len());
            for elem in elems {
                let elem_smt = match &elem_ty {
                    Type::Decimal => expr_to_smt_with_decimal_hint(elem, var_types, ctx)?,
                    Type::Custom(rec_name) if ctx.record_dts.contains(rec_name) => {
                        record_expr_to_dt_smt(elem, rec_name, var_types, ctx)?
                    }
                    _ => expr_to_smt_with_expected(elem, var_types, ctx, Some(&elem_ty))?,
                };
                encoded.push(elem_smt);
            }
            let mut iter = encoded.into_iter().rev();
            let last = iter.next().unwrap();
            let mut acc = format!("(seq.unit {last})");
            for item in iter {
                acc = format!("(seq.++ (seq.unit {item}) {acc})");
            }
            Ok(acc)
        }
        Expr::Index { target, index } => {
            let target_ty = ctx.infer_type(target);
            let target_smt = expr_to_smt_with_expected(target, var_types, ctx, target_ty.as_ref())?;
            let index_smt = expr_to_smt(index, var_types, ctx)?;
            Ok(format!("(seq.nth {target_smt} {index_smt})"))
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
            let start_smt = expr_to_smt(start, var_types, ctx)?;
            let end_smt = expr_to_smt(end, var_types, ctx)?;
            let mut arm_var_types = var_types.clone();
            arm_var_types.insert(var.clone(), "Int".into());
            let mut arm_ctx = ctx.clone();
            arm_ctx.local_decimals.insert(var.clone(), false);
            arm_ctx.local_records.remove(var);
            arm_ctx.local_dt_records.remove(var);
            arm_ctx.local_smt_bindings.remove(var);
            if let Some(ref mut env) = arm_ctx.type_env {
                env.push_scope();
                env.insert(var.clone(), Type::Int);
            }
            let body_smt = expr_to_smt(body, &arm_var_types, &arm_ctx)?;
            if matches!(expr, Expr::Forall { .. }) {
                Ok(format!(
                    "(forall (({var} Int)) (=> (and (<= {start_smt} {var}) (< {var} {end_smt})) {body_smt}))"
                ))
            } else {
                Ok(format!(
                    "(exists (({var} Int)) (and (<= {start_smt} {var}) (< {var} {end_smt}) {body_smt}))"
                ))
            }
        }
        Expr::Raw(_) => Err("Expr::Raw cannot be converted to SMT-LIB2".into()),
        _ => Err("unsupported expression in SMT translation".into()),
    }
}

fn eval_scalar_match_arm(
    arm: &axiom_ast::MatchArm,
    target: &Expr,
    cond_str: &str,
    target_ty: Option<&Type>,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    expected_ty: Option<&Type>,
) -> Result<String, String> {
    if is_option_none_ident_pattern(&arm.pattern, target_ty, ctx) {
        return expr_to_smt_with_expected(&arm.body, var_types, ctx, expected_ty);
    }
    if let Pattern::Ident(ref id) = arm.pattern {
        let mut arm_var_types = var_types.clone();
        let empty_subs = HashMap::new();
        let target_sort = target_ty
            .map(axiom_type_to_smt_sort)
            .unwrap_or_else(|| infer_expr_type(target, var_types, &empty_subs));
        arm_var_types.insert(id.clone(), target_sort);
        let mut arm_ctx = ctx.clone();
        let target_is_dec = ctx.is_decimal(target);
        arm_ctx.local_decimals.insert(id.clone(), target_is_dec);
        arm_ctx.local_records.remove(id);
        arm_ctx.local_dt_records.remove(id);
        arm_ctx.local_smt_bindings.remove(id);
        if let Some(ref mut env) = arm_ctx.type_env {
            env.push_scope();
            if let Some(ty) = target_ty {
                env.insert(id.clone(), ty.clone());
            }
        }
        let body_smt = expr_to_smt_with_expected(&arm.body, &arm_var_types, &arm_ctx, expected_ty)?;
        return Ok(format!("(let (({id} {cond_str})) {body_smt})"));
    }

    if let Pattern::Variant { .. } = arm.pattern {
        let (_, bindings) = pattern_condition_and_bindings(&arm.pattern, cond_str, target_ty, ctx)?;
        if !bindings.is_empty() {
            let mut arm_var_types = var_types.clone();
            let mut arm_ctx = ctx.clone();
            if let Some(ref mut env) = arm_ctx.type_env {
                env.push_scope();
            }
            let mut let_bindings = Vec::with_capacity(bindings.len());
            for (var_name, acc_smt, field_ty) in bindings {
                let smt_sort = axiom_type_to_smt_sort(&field_ty);
                arm_var_types.insert(var_name.clone(), smt_sort);
                arm_ctx
                    .local_decimals
                    .insert(var_name.clone(), field_ty == Type::Decimal);
                arm_ctx.local_records.remove(&var_name);
                arm_ctx.local_dt_records.remove(&var_name);
                arm_ctx.local_smt_bindings.remove(&var_name);
                if let Type::Custom(ref rec_name) = field_ty {
                    if ctx.record_dts.contains(rec_name) {
                        arm_ctx
                            .local_dt_records
                            .insert(var_name.clone(), (var_name.clone(), rec_name.clone()));
                    }
                }
                if let Some(ref mut env) = arm_ctx.type_env {
                    env.insert(var_name.clone(), field_ty);
                }
                let_bindings.push((var_name, acc_smt));
            }
            let mut body_smt =
                expr_to_smt_with_expected(&arm.body, &arm_var_types, &arm_ctx, expected_ty)?;
            wrap_with_let_group(&mut body_smt, &let_bindings);
            return Ok(body_smt);
        }
    }

    expr_to_smt_with_expected(&arm.body, var_types, ctx, expected_ty)
}

type PatternBinding = (String, String, Type);
type PatternMatchInfo = (Vec<String>, Vec<PatternBinding>);

/// 递归提取模式匹配的 SMT 合取条件列表与变量绑定 `(var_name, accessor_smt, field_ty)`。
fn pattern_condition_and_bindings(
    pattern: &Pattern,
    target_smt: &str,
    target_ty: Option<&Type>,
    ctx: &SmtContext,
) -> Result<PatternMatchInfo, String> {
    match pattern {
        Pattern::Literal(Literal::Bool(true)) => Ok((vec![target_smt.to_string()], Vec::new())),
        Pattern::Literal(Literal::Bool(false)) => {
            Ok((vec![format!("(not {})", target_smt)], Vec::new()))
        }
        Pattern::Literal(Literal::Int(n)) | Pattern::Literal(Literal::Decimal(n)) => {
            let n_smt = if *n == I64_MIN {
                "(- 9223372036854775808)".to_string()
            } else if *n < 0 {
                format!("(- {})", n.abs())
            } else {
                n.to_string()
            };
            Ok((vec![format!("(= {} {})", target_smt, n_smt)], Vec::new()))
        }
        Pattern::Literal(Literal::Float(f)) => {
            if f.is_finite() {
                let f_smt = if target_ty == Some(&Type::Decimal) {
                    let micros = axiom_ast::float_to_decimal_micros(*f);
                    if micros < 0 {
                        format!("(- {})", micros.abs())
                    } else {
                        micros.to_string()
                    }
                } else if *f < 0.0 {
                    format!("(- {})", format_float(f.abs()))
                } else {
                    format_float(*f)
                };
                Ok((vec![format!("(= {} {})", target_smt, f_smt)], Vec::new()))
            } else {
                Err("unsupported non-finite float literal pattern".into())
            }
        }
        Pattern::Literal(Literal::Unit) => Ok((
            vec![format!("(= {target_smt} {UNIT_CTOR_NAME})")],
            Vec::new(),
        )),
        Pattern::Wildcard => Ok((Vec::new(), Vec::new())),
        Pattern::Ident(id) => {
            if is_option_none_ident_pattern(pattern, target_ty, ctx) {
                let sort = ctx
                    .smt_enum_key_for_type(target_ty.unwrap())
                    .ok_or_else(|| "unsupported Option type in match pattern".to_string())?;
                let ctor = enum_ctor_name(&sort, "None");
                return Ok((vec![format!("((_ is {ctor}) {target_smt})")], Vec::new()));
            }
            let mut bindings = Vec::new();
            if let Some(ty) = target_ty {
                bindings.push((id.clone(), target_smt.to_string(), ty.clone()));
            }
            Ok((Vec::new(), bindings))
        }
        Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let (resolved_enum, variant_def) = resolve_variant_pattern(
                enum_name.as_deref(),
                variant_name,
                fields,
                target_ty,
                ctx,
            )?;
            let ctor = enum_ctor_name(&resolved_enum, &variant_def.name);
            let mut conds = vec![format!("((_ is {ctor}) {target_smt})")];
            let mut bindings = Vec::new();
            for (idx, (field_pat, field_def)) in fields.iter().zip(&variant_def.fields).enumerate()
            {
                let acc_smt = format!(
                    "({} {target_smt})",
                    enum_accessor_name(&resolved_enum, &variant_def.name, idx)
                );
                let (sub_conds, sub_bindings) =
                    pattern_condition_and_bindings(field_pat, &acc_smt, Some(&field_def.ty), ctx)?;
                conds.extend(sub_conds);
                bindings.extend(sub_bindings);
            }
            Ok((conds, bindings))
        }
        _ => Err("complex match pattern translation requires full ADT solver encoding".into()),
    }
}

/// 提取统一的模式匹配 SMT 条件生成器 (match_cond, neg_cond)
fn pattern_condition_smt_with_ctx(
    pattern: &Pattern,
    target_smt: &str,
    target_ty: Option<&Type>,
    ctx: &SmtContext,
) -> Result<(Option<String>, Option<String>), String> {
    if is_catch_all_pattern(pattern, target_ty, ctx) {
        return Ok((None, None));
    }
    match pattern {
        Pattern::Literal(Literal::Bool(true)) => Ok((
            Some(target_smt.to_string()),
            Some(format!("(not {})", target_smt)),
        )),
        Pattern::Literal(Literal::Bool(false)) => Ok((
            Some(format!("(not {})", target_smt)),
            Some(target_smt.to_string()),
        )),
        _ => {
            let (conds, _) = pattern_condition_and_bindings(pattern, target_smt, target_ty, ctx)?;
            if conds.is_empty() {
                Ok((None, None))
            } else {
                let match_cond = if conds.len() == 1 {
                    conds.into_iter().next().unwrap()
                } else {
                    format!("(and {})", conds.join(" "))
                };
                let neg_cond = format!("(not {})", match_cond);
                Ok((Some(match_cond), Some(neg_cond)))
            }
        }
    }
}

fn expr_to_field_path(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Ident(name) => Some(name.clone()),
        Expr::FieldAccess { target, field } => {
            let base = expr_to_field_path(target)?;
            Some(format!("{}.{}", base, field))
        }
        _ => None,
    }
}

fn pattern_binds_ident(pattern: &Pattern, name: &str) -> bool {
    match pattern {
        Pattern::Ident(id) => id == name,
        Pattern::Variant { fields, .. } => fields.iter().any(|f| pattern_binds_ident(f, name)),
        Pattern::Wildcard | Pattern::Literal(_) => false,
    }
}

fn collect_ident_constraints_in_block(
    name: &str,
    stmts: &[Expr],
    tail: Option<&Expr>,
    expected_ty: Option<&Type>,
    ctx: &SmtContext,
    out: &mut Vec<Type>,
) {
    let mut local_ctx = ctx.clone();
    if let Some(ref mut env) = local_ctx.type_env {
        env.push_scope();
    }
    for (i, stmt) in stmts.iter().enumerate() {
        if let Expr::Let { name: lhs, value } = stmt {
            // Check RHS before shadowing takes effect.
            if let Expr::Ident(id) = value.as_ref() {
                if id == name {
                    collect_ident_constraints_in_block(
                        lhs,
                        &stmts[i + 1..],
                        tail,
                        expected_ty,
                        &local_ctx,
                        out,
                    );
                }
            } else {
                collect_ident_constraints_in_expr(name, value, None, &local_ctx, out);
            }
            if lhs == name {
                // Shadowed: remaining statements and tail refer to the inner binding.
                return;
            }
            if let Some(v_ty) = local_ctx.infer_type(value) {
                if let Some(ref mut env) = local_ctx.type_env {
                    env.insert(lhs.clone(), v_ty);
                }
            }
        } else {
            collect_ident_constraints_in_expr(name, stmt, None, &local_ctx, out);
        }
    }
    if let Some(t) = tail {
        collect_ident_constraints_in_expr(name, t, expected_ty, &local_ctx, out);
    }
}

fn collect_ident_constraints_in_expr(
    name: &str,
    expr: &Expr,
    expected_ty: Option<&Type>,
    ctx: &SmtContext,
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
                ctx,
                out,
            );
        }
        Expr::Match { target, arms } => {
            collect_ident_constraints_in_expr(name, target, None, ctx, out);
            for arm in arms {
                if !pattern_binds_ident(&arm.pattern, name) {
                    collect_ident_constraints_in_expr(name, &arm.body, expected_ty, ctx, out);
                }
            }
        }
        Expr::Call { callee, args } => {
            if let Some((_, variant)) = is_builtin_option_result_callee(callee, ctx) {
                if args.len() == 1 {
                    let arg_exp = match variant {
                        "Some" => expected_ty.and_then(Type::as_option_inner),
                        "Ok" => expected_ty
                            .and_then(Type::as_result_parts)
                            .map(|(ok, _)| ok),
                        "Err" => expected_ty
                            .and_then(Type::as_result_parts)
                            .map(|(_, err)| err),
                        _ => None,
                    };
                    collect_ident_constraints_in_expr(name, &args[0], arg_exp.as_ref(), ctx, out);
                    return;
                }
            }
            if let Some(list_op) = as_builtin_list_op(callee, args, ctx) {
                match list_op {
                    BuiltinListOp::Len(xs) => {
                        collect_ident_constraints_in_expr(name, xs, None, ctx, out);
                    }
                    BuiltinListOp::Push(xs, val) => {
                        let xs_exp = expected_ty
                            .filter(|t| t.as_list_inner().is_some())
                            .cloned()
                            .or_else(|| ctx.infer_type(val).map(Type::make_list));
                        let val_exp = expected_ty
                            .and_then(Type::as_list_inner)
                            .or_else(|| ctx.infer_type(xs).and_then(|t| t.as_list_inner()));
                        collect_ident_constraints_in_expr(name, xs, xs_exp.as_ref(), ctx, out);
                        collect_ident_constraints_in_expr(name, val, val_exp.as_ref(), ctx, out);
                    }
                    BuiltinListOp::Concat(xs, ys) => {
                        let xs_exp = expected_ty
                            .filter(|t| t.as_list_inner().is_some())
                            .cloned()
                            .or_else(|| ctx.infer_type(ys).filter(|t| t.as_list_inner().is_some()));
                        let ys_exp = expected_ty
                            .filter(|t| t.as_list_inner().is_some())
                            .cloned()
                            .or_else(|| ctx.infer_type(xs).filter(|t| t.as_list_inner().is_some()));
                        collect_ident_constraints_in_expr(name, xs, xs_exp.as_ref(), ctx, out);
                        collect_ident_constraints_in_expr(name, ys, ys_exp.as_ref(), ctx, out);
                    }
                }
                return;
            }
            if let Some((a, b, c)) = as_builtin_mul_div_floor(callee, args, ctx) {
                let a_exp = expected_ty.filter(|t| matches!(t, Type::Int | Type::Decimal));
                collect_ident_constraints_in_expr(name, a, a_exp, ctx, out);
                collect_ident_constraints_in_expr(name, b, Some(&Type::Int), ctx, out);
                collect_ident_constraints_in_expr(name, c, Some(&Type::Int), ctx, out);
                return;
            }
            if let Some((_, variant_def)) = is_enum_variant_callee(callee, ctx) {
                for (arg, field_def) in args.iter().zip(&variant_def.fields) {
                    collect_ident_constraints_in_expr(name, arg, Some(&field_def.ty), ctx, out);
                }
                return;
            }
            if let Expr::Ident(fn_name) = callee.as_ref() {
                if let Some(target_func) = ctx.functions.get(fn_name) {
                    for (arg, param) in args.iter().zip(&target_func.params) {
                        collect_ident_constraints_in_expr(name, arg, Some(&param.ty), ctx, out);
                    }
                    return;
                }
            }
            collect_ident_constraints_in_expr(name, callee, None, ctx, out);
            for arg in args {
                collect_ident_constraints_in_expr(name, arg, None, ctx, out);
            }
        }
        Expr::BinaryOp { left, op, right } => {
            if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                let lt = ctx.infer_type(left);
                let rt = ctx.infer_type(right);
                collect_ident_constraints_in_expr(name, left, rt.as_ref(), ctx, out);
                collect_ident_constraints_in_expr(name, right, lt.as_ref(), ctx, out);
            } else {
                collect_ident_constraints_in_expr(name, left, None, ctx, out);
                collect_ident_constraints_in_expr(name, right, None, ctx, out);
            }
        }
        Expr::UnaryOp { operand, .. } => {
            collect_ident_constraints_in_expr(name, operand, None, ctx, out);
        }
        Expr::FieldAccess { target, .. } => {
            collect_ident_constraints_in_expr(name, target, None, ctx, out);
        }
        Expr::ListLit(elems) => {
            let elem_exp = expected_ty.and_then(Type::as_list_inner);
            for elem in elems {
                collect_ident_constraints_in_expr(name, elem, elem_exp.as_ref(), ctx, out);
            }
        }
        Expr::Index { target, index } => {
            collect_ident_constraints_in_expr(name, target, None, ctx, out);
            collect_ident_constraints_in_expr(name, index, Some(&Type::Int), ctx, out);
        }
        Expr::RecordInit { ty_name, fields } => {
            let rec_fields = ty_name.as_ref().and_then(|rn| ctx.records.get(rn));
            for (f_name, f_val) in fields {
                let f_exp = rec_fields
                    .and_then(|fs| fs.iter().find(|(k, _)| k == f_name))
                    .map(|(_, ty)| ty);
                collect_ident_constraints_in_expr(name, f_val, f_exp, ctx, out);
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let base_exp = ty_name.as_ref().map(|n| Type::Custom(n.clone()));
            collect_ident_constraints_in_expr(name, base, base_exp.as_ref(), ctx, out);
            let rec_fields = match base_exp.or_else(|| ctx.infer_type(base)) {
                Some(Type::Custom(ref rn)) => ctx.records.get(rn),
                _ => None,
            };
            for (f_name, f_val) in updates {
                let f_exp = rec_fields
                    .and_then(|fs| fs.iter().find(|(k, _)| k == f_name))
                    .map(|(_, ty)| ty);
                collect_ident_constraints_in_expr(name, f_val, f_exp, ctx, out);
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
            collect_ident_constraints_in_expr(name, start, Some(&Type::Int), ctx, out);
            collect_ident_constraints_in_expr(name, end, Some(&Type::Int), ctx, out);
            if var != name {
                collect_ident_constraints_in_expr(name, body, Some(&Type::Bool), ctx, out);
            }
        }
        _ => {}
    }
}

/// Attempts to infer a concrete (wildcard-free) type for a local `let` binding
/// initialized with `[]`, `Option.None`, `Result.Ok`, or `Result.Err` by unifying
/// downstream uses with `expected_ty`. Returns `None` if unconstrained or conflicting.
fn infer_let_binding_expected_type(
    name: &str,
    base_ty: Option<&Type>,
    rest: &[Expr],
    tail: Option<&Expr>,
    expected_ty: Option<&Type>,
    ctx: &SmtContext,
) -> Option<Type> {
    let mut constraints = Vec::new();
    collect_ident_constraints_in_block(name, rest, tail, expected_ty, ctx, &mut constraints);
    let mut resolved = base_ty.cloned();
    for cand in constraints {
        resolved = match resolved {
            None => Some(cand),
            Some(curr) => Some(axiom_ast::unify_inferred_types(&curr, &cand)?),
        };
    }
    resolved.filter(|ty| !type_contains_wildcard(ty))
}

fn build_block_smt(
    statements: &[Expr],
    tail: Option<&Expr>,
    var_types: &HashMap<String, String>,
    ctx: &SmtContext,
    expected_ty: Option<&Type>,
) -> Result<String, String> {
    if statements.is_empty() {
        if let Some(t) = tail {
            return expr_to_smt_with_expected(t, var_types, ctx, expected_ty);
        }
        return Ok("0".into());
    }

    let first = &statements[0];
    let rest = &statements[1..];

    if let Expr::Let { name, value } = first {
        let base_ty = ctx
            .inlined_param_types
            .borrow()
            .get(name)
            .cloned()
            .or_else(|| ctx.infer_type(value));
        let inferred_ty = match base_ty {
            Some(ref t) if !type_contains_wildcard(t) => Some(t.clone()),
            other => {
                infer_let_binding_expected_type(name, other.as_ref(), rest, tail, expected_ty, ctx)
                    .or(other)
            }
        };
        if is_record_expr(value, ctx) {
            let rec_fields = record_expr_to_field_smts(value, var_types, ctx)?;
            let mut child_ctx = ctx.clone();
            let mut child_var_types = var_types.clone();
            if let Some(ref mut env) = child_ctx.type_env {
                env.push_scope();
            }
            let bindings = bind_local_record(
                name,
                inferred_ty.as_ref(),
                rec_fields,
                &mut child_ctx,
                &mut child_var_types,
            );
            let mut rest_smt =
                build_block_smt(rest, tail, &child_var_types, &child_ctx, expected_ty)?;
            wrap_with_let_group(&mut rest_smt, &bindings);
            return Ok(rest_smt);
        }
        let val_smt = expr_to_smt_with_expected(value, var_types, ctx, inferred_ty.as_ref())?;
        let empty_subs = HashMap::new();
        let val_ty = inferred_ty
            .as_ref()
            .map(axiom_type_to_smt_sort)
            .unwrap_or_else(|| infer_expr_type(value, var_types, &empty_subs));
        let mut child_var_types = var_types.clone();
        child_var_types.insert(name.clone(), val_ty);
        let mut child_ctx = ctx.clone();
        let is_dec = inferred_ty == Some(Type::Decimal) || ctx.is_decimal(value);
        child_ctx.local_decimals.insert(name.clone(), is_dec);
        child_ctx.local_records.remove(name);
        child_ctx.local_dt_records.remove(name);
        child_ctx.local_smt_bindings.remove(name);
        if let Some(ref mut env) = child_ctx.type_env {
            env.push_scope();
            if let Some(v_ty) = inferred_ty {
                env.insert(name.clone(), v_ty);
            }
        }
        let rest_smt = build_block_smt(rest, tail, &child_var_types, &child_ctx, expected_ty)?;
        Ok(format!("(let (({} {})) {})", name, val_smt, rest_smt))
    } else {
        build_block_smt(rest, tail, var_types, ctx, expected_ty)
    }
}

fn format_float(val: f64) -> String {
    let s = val.to_string();
    if s.contains('.') {
        s
    } else {
        format!("{}.0", s)
    }
}

/// Translates ONLY the function's parameters and `requires` preconditions into an SMT-LIB2 query
/// to verify that the preconditions are mathematically satisfiable (preventing vacuous proofs).
pub fn generate_precondition_check_smtlib2(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<String, String> {
    let dummy_mod = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    let effective_module = module.unwrap_or(&dummy_mod);
    let param_invariants = collect_param_invariants(func, effective_module);
    if func.requires.is_empty() && param_invariants.is_empty() {
        return Ok(String::new());
    }

    let mut ctx = SmtContext::from_module(effective_module);
    ctx.current_func = Some(func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(effective_module, Some(func)));

    let mut smt = String::new();
    smt.push_str("; Axiom Precondition Satisfiability (Vacuity) Query for: ");
    smt.push_str(&func.name);
    smt.push_str("\n(reset)\n(set-logic ALL)\n\n");

    smt.push_str(&emit_enum_declarations(&ctx));

    let mut flat_params = Vec::new();
    for p in &func.params {
        flatten_type_to_smt(
            &p.name,
            &p.ty,
            &ctx.records,
            &ctx.enums,
            &mut flat_params,
            0,
        )?;
    }
    for (name, smt_ty) in &flat_params {
        smt.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }
    smt.push('\n');

    for (name, smt_ty) in &flat_params {
        if smt_ty == "Int" {
            smt.push_str(&format!(
                "(assert (and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807)))\n",
                name, name
            ));
        } else if ctx.enums.contains_key(smt_ty.as_str()) {
            emit_enum_param_bounds(name, smt_ty, &ctx, &mut smt);
        }
    }
    for p in &func.params {
        emit_list_param_bounds(&p.name, &p.ty, &ctx, &mut smt);
    }
    smt.push('\n');

    let mut var_types: HashMap<String, String> = HashMap::new();
    for (name, smt_ty) in &flat_params {
        var_types.insert(name.clone(), smt_ty.clone());
    }

    smt.push_str("; Assert all parameter invariants and preconditions\n");
    for (rec_name, inv) in &param_invariants {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let inv_expr = expr_to_smt(&inlined_inv, &var_types, &ctx)?;
        smt.push_str(&format!("; Invariant for record `{rec_name}`\n"));
        smt.push_str(&format!("(assert {})\n", inv_expr));
    }
    for req in &func.requires {
        let inlined_req = inline_calls(req, &ctx, 0)?;
        let req_expr = expr_to_smt(&inlined_req, &var_types, &ctx)?;
        smt.push_str(&format!("(assert {})\n", req_expr));
    }
    smt.push_str("\n(check-sat)\n");

    Ok(smt)
}

fn collect_flattened_list_params(
    prefix: &str,
    ty: &Type,
    ctx: &SmtContext,
    out: &mut Vec<(String, Type)>,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    if ty.as_list_inner().is_some() {
        out.push((prefix.replace('.', "_"), ty.clone()));
    } else if let Type::Custom(rec_name) = ty {
        if let Some(fields) = ctx.records.get(rec_name) {
            for (f_name, f_ty) in fields {
                let field_prefix = format!("{prefix}.{f_name}");
                collect_flattened_list_params(&field_prefix, f_ty, ctx, out, depth + 1);
            }
        }
    }
}

fn ground_elem_domain_clauses(expr_smt: &str, elem_ty: &Type, ctx: &SmtContext) -> Vec<String> {
    match elem_ty {
        Type::Int | Type::Decimal => vec![format!(
            "(and (>= {expr_smt} (- 9223372036854775808)) (<= {expr_smt} 9223372036854775807))"
        )],
        Type::Bool | Type::Unit => Vec::new(),
        _ => {
            if let Some(enum_sort) = ctx.smt_enum_key_for_type(elem_ty) {
                enum_payload_obligations(expr_smt, &enum_sort, ctx)
                    .into_iter()
                    .map(|(_, c)| c)
                    .collect()
            } else if let Type::Custom(rec_name) = elem_ty {
                if ctx.record_dts.contains(rec_name) {
                    record_dt_payload_obligations(expr_smt, rec_name, ctx)
                        .into_iter()
                        .map(|(_, c)| c)
                        .collect()
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        }
    }
}

fn build_ground_seq_witness_shapes(
    list_ty: &Type,
    max_len: usize,
    depth: usize,
    ctx: &SmtContext,
    decls: &mut String,
    counter: &mut usize,
) -> Vec<(String, Vec<String>)> {
    let sort = axiom_type_to_smt_sort(list_ty);
    let mut shapes = vec![(format!("(as seq.empty {sort})"), Vec::new())];
    if max_len == 0 {
        return shapes;
    }
    let Some(elem_ty) = list_ty.as_list_inner() else {
        return shapes;
    };

    if depth >= 3 {
        let id = *counter;
        *counter += 1;
        let c = format!("__ax_wit_{id}");
        let elem_sort = axiom_type_to_smt_sort(&elem_ty);
        decls.push_str(&format!("(declare-const {c} {elem_sort})\n"));
        let bounds = if let Some(inner) = elem_ty.as_list_inner() {
            list_payload_obligations(&c, &inner, ctx)
                .into_iter()
                .map(|(_, clause)| clause)
                .collect()
        } else {
            ground_elem_domain_clauses(&c, &elem_ty, ctx)
        };
        shapes.push((format!("(seq.unit {c})"), bounds));
        return shapes;
    }

    // len == 1 witnesses (quantifier-free for nested List<List<...>> up to depth 3)
    if elem_ty.as_list_inner().is_some() {
        let inner_shapes = build_ground_seq_witness_shapes(
            &elem_ty,
            max_len.min(2),
            depth + 1,
            ctx,
            decls,
            counter,
        );
        for (s, b) in inner_shapes {
            shapes.push((format!("(seq.unit {s})"), b));
        }
    } else {
        let id = *counter;
        *counter += 1;
        let c = format!("__ax_wit_{id}");
        let elem_sort = axiom_type_to_smt_sort(&elem_ty);
        decls.push_str(&format!("(declare-const {c} {elem_sort})\n"));
        let bounds = ground_elem_domain_clauses(&c, &elem_ty, ctx);
        shapes.push((format!("(seq.unit {c})"), bounds));
    }

    // len == 2 witnesses
    if max_len >= 2 {
        if elem_ty.as_list_inner().is_some() {
            let mut s0_list =
                build_ground_seq_witness_shapes(&elem_ty, 1, depth + 1, ctx, decls, counter);
            let mut s1_list =
                build_ground_seq_witness_shapes(&elem_ty, 1, depth + 1, ctx, decls, counter);
            let inner_sort = axiom_type_to_smt_sort(&elem_ty);
            let (s0, mut b0) = s0_list
                .pop()
                .unwrap_or_else(|| (format!("(as seq.empty {inner_sort})"), Vec::new()));
            let (s1, b1) = s1_list
                .pop()
                .unwrap_or_else(|| (format!("(as seq.empty {inner_sort})"), Vec::new()));
            b0.extend(b1);
            shapes.push((format!("(seq.++ (seq.unit {s0}) (seq.unit {s1}))"), b0));
        } else {
            let id0 = *counter;
            *counter += 1;
            let c0 = format!("__ax_wit_{id0}");
            let id1 = *counter;
            *counter += 1;
            let c1 = format!("__ax_wit_{id1}");
            let elem_sort = axiom_type_to_smt_sort(&elem_ty);
            decls.push_str(&format!("(declare-const {c0} {elem_sort})\n"));
            decls.push_str(&format!("(declare-const {c1} {elem_sort})\n"));
            let mut bounds = ground_elem_domain_clauses(&c0, &elem_ty, ctx);
            bounds.extend(ground_elem_domain_clauses(&c1, &elem_ty, ctx));
            shapes.push((format!("(seq.++ (seq.unit {c0}) (seq.unit {c1}))"), bounds));
        }
    }

    shapes
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SExp {
    Atom(String),
    List(Vec<SExp>),
}

impl SExp {
    fn to_smt(&self) -> String {
        match self {
            SExp::Atom(s) => s.clone(),
            SExp::List(items) => {
                let inner = items.iter().map(SExp::to_smt).collect::<Vec<_>>().join(" ");
                format!("({inner})")
            }
        }
    }

    fn as_atom(&self) -> Option<&str> {
        match self {
            SExp::Atom(s) => Some(s.as_str()),
            SExp::List(_) => None,
        }
    }
}

fn tokenize_sexp(input: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'(' || b == b')' {
            tokens.push((b as char).to_string());
            i += 1;
        } else if b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b'"' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            tokens.push(input[start..i].to_owned());
        } else if b == b'|' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'|' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            tokens.push(input[start..i].to_owned());
        } else {
            let start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'('
                && bytes[i] != b')'
                && bytes[i] != b';'
            {
                i += 1;
            }
            tokens.push(input[start..i].to_owned());
        }
    }
    Some(tokens)
}

fn parse_sexp_tokens(tokens: &[String], pos: &mut usize) -> Option<SExp> {
    let tok = tokens.get(*pos)?;
    *pos += 1;
    if tok == "(" {
        let mut items = Vec::new();
        while let Some(next) = tokens.get(*pos) {
            if next == ")" {
                *pos += 1;
                return Some(SExp::List(items));
            }
            items.push(parse_sexp_tokens(tokens, pos)?);
        }
        None
    } else if tok == ")" {
        None
    } else {
        Some(SExp::Atom(tok.clone()))
    }
}

fn sexp_ground_seq_elements(sexp: &SExp) -> Option<Vec<SExp>> {
    let SExp::List(items) = sexp else {
        return None;
    };
    if items.len() == 3
        && items[0].as_atom() == Some("as")
        && items[1].as_atom() == Some("seq.empty")
    {
        return Some(Vec::new());
    }
    if items.len() == 2 && items[0].as_atom() == Some("seq.unit") {
        return Some(vec![items[1].clone()]);
    }
    if items.len() >= 2 && items[0].as_atom() == Some("seq.++") {
        let mut elems = Vec::new();
        for part in &items[1..] {
            elems.extend(sexp_ground_seq_elements(part)?);
        }
        return Some(elems);
    }
    None
}

fn parse_sexp_script(input: &str) -> Option<Vec<SExp>> {
    let tokens = tokenize_sexp(input)?;
    let mut pos = 0usize;
    let mut forms = Vec::new();
    while pos < tokens.len() {
        forms.push(parse_sexp_tokens(&tokens, &mut pos)?);
    }
    Some(forms)
}

fn eval_const_int(sexp: &SExp) -> Option<i128> {
    match sexp {
        SExp::Atom(s) => s.parse::<i128>().ok(),
        SExp::List(items) => match (items.first().and_then(SExp::as_atom), items.len()) {
            (Some("-"), 2) => eval_const_int(&items[1])?.checked_neg(),
            (Some("+"), 3) => eval_const_int(&items[1])?.checked_add(eval_const_int(&items[2])?),
            (Some("-"), 3) => eval_const_int(&items[1])?.checked_sub(eval_const_int(&items[2])?),
            (Some("*"), 3) => eval_const_int(&items[1])?.checked_mul(eval_const_int(&items[2])?),
            _ => None,
        },
    }
}

fn int_to_sexp(k: i128) -> SExp {
    if k >= 0 {
        SExp::Atom(k.to_string())
    } else {
        SExp::List(vec![
            SExp::Atom("-".into()),
            SExp::Atom(k.unsigned_abs().to_string()),
        ])
    }
}

fn extract_bounded_range(cond: &SExp, var: &str) -> Option<(SExp, SExp)> {
    let SExp::List(items) = cond else {
        return None;
    };
    if items.len() != 3 || items[0].as_atom() != Some("and") {
        return None;
    }
    let SExp::List(lo_cmp) = &items[1] else {
        return None;
    };
    let SExp::List(hi_cmp) = &items[2] else {
        return None;
    };
    if lo_cmp.len() == 3
        && lo_cmp[0].as_atom() == Some("<=")
        && lo_cmp[2].as_atom() == Some(var)
        && hi_cmp.len() == 3
        && hi_cmp[0].as_atom() == Some("<")
        && hi_cmp[1].as_atom() == Some(var)
    {
        return Some((lo_cmp[1].clone(), hi_cmp[2].clone()));
    }
    None
}

fn split_forall_guard(guard: &SExp, var: &str) -> Option<(SExp, SExp, Vec<SExp>)> {
    if let Some((lo, hi)) = extract_bounded_range(guard, var) {
        return Some((lo, hi, Vec::new()));
    }
    let SExp::List(items) = guard else {
        return None;
    };
    if items.len() >= 3 && items[0].as_atom() == Some("and") {
        if let Some((lo, hi)) = extract_bounded_range(&items[1], var) {
            return Some((lo, hi, items[2..].to_vec()));
        }
    }
    None
}

fn fold_seq_len(arg: SExp) -> SExp {
    if let Some(elems) = sexp_ground_seq_elements(&arg) {
        return SExp::Atom(elems.len().to_string());
    }
    if let SExp::List(items) = &arg {
        if items.len() == 4 && items[0].as_atom() == Some("ite") {
            let cond = items[1].clone();
            let then_len = fold_seq_len(items[2].clone());
            let else_len = fold_seq_len(items[3].clone());
            if then_len == else_len {
                return then_len;
            }
            return SExp::List(vec![SExp::Atom("ite".into()), cond, then_len, else_len]);
        }
    }
    SExp::List(vec![SExp::Atom("seq.len".into()), arg])
}

fn fold_seq_nth(seq_arg: SExp, idx_arg: SExp, exact_oob_nth: bool) -> SExp {
    if let Some(elems) = sexp_ground_seq_elements(&seq_arg) {
        if exact_oob_nth {
            if let Some(idx) = eval_const_int(&idx_arg) {
                if idx >= 0 && (idx as usize) < elems.len() {
                    return elems[idx as usize].clone();
                }
                return SExp::List(vec![SExp::Atom("seq.nth".into()), seq_arg, idx_arg]);
            }
            if !elems.is_empty() {
                let mut acc =
                    SExp::List(vec![SExp::Atom("seq.nth".into()), seq_arg, idx_arg.clone()]);
                for (i, elem) in elems.iter().enumerate().rev() {
                    acc = SExp::List(vec![
                        SExp::Atom("ite".into()),
                        SExp::List(vec![
                            SExp::Atom("=".into()),
                            idx_arg.clone(),
                            SExp::Atom(i.to_string()),
                        ]),
                        elem.clone(),
                        acc,
                    ]);
                }
                return acc;
            }
            return SExp::List(vec![SExp::Atom("seq.nth".into()), seq_arg, idx_arg]);
        } else {
            if let Some(idx_str) = idx_arg.as_atom() {
                if let Ok(idx) = idx_str.parse::<usize>() {
                    if let Some(elem) = elems.get(idx) {
                        return elem.clone();
                    }
                }
            }
            if !elems.is_empty() {
                let mut acc = elems[elems.len() - 1].clone();
                for (i, elem) in elems[..elems.len() - 1].iter().enumerate().rev() {
                    acc = SExp::List(vec![
                        SExp::Atom("ite".into()),
                        SExp::List(vec![
                            SExp::Atom("=".into()),
                            idx_arg.clone(),
                            SExp::Atom(i.to_string()),
                        ]),
                        elem.clone(),
                        acc,
                    ]);
                }
                return acc;
            }
        }
    }
    if let SExp::List(items) = &seq_arg {
        if items.len() == 4 && items[0].as_atom() == Some("ite") {
            let cond = items[1].clone();
            let then_nth = fold_seq_nth(items[2].clone(), idx_arg.clone(), exact_oob_nth);
            let else_nth = fold_seq_nth(items[3].clone(), idx_arg, exact_oob_nth);
            if then_nth == else_nth {
                return then_nth;
            }
            return SExp::List(vec![SExp::Atom("ite".into()), cond, then_nth, else_nth]);
        }
    }
    SExp::List(vec![SExp::Atom("seq.nth".into()), seq_arg, idx_arg])
}

fn simplify_ground_seq_sexp(sexp: SExp, subs: &HashMap<String, SExp>, exact_oob_nth: bool) -> SExp {
    const MAX_UNROLL: i128 = 4;

    match sexp {
        SExp::Atom(a) => subs.get(&a).cloned().unwrap_or(SExp::Atom(a)),
        SExp::List(items) => {
            if items.len() == 3 && items[0].as_atom() == Some("let") {
                if let SExp::List(bindings) = &items[1] {
                    let mut new_bindings = Vec::with_capacity(bindings.len());
                    let mut body_subs = subs.clone();
                    for b in bindings {
                        if let SExp::List(pair) = b {
                            if pair.len() == 2 {
                                if let Some(var) = pair[0].as_atom() {
                                    let val = simplify_ground_seq_sexp(
                                        pair[1].clone(),
                                        subs,
                                        exact_oob_nth,
                                    );
                                    body_subs.remove(var);
                                    new_bindings.push(SExp::List(vec![pair[0].clone(), val]));
                                    continue;
                                }
                            }
                        }
                        new_bindings.push(b.clone());
                    }
                    let body =
                        simplify_ground_seq_sexp(items[2].clone(), &body_subs, exact_oob_nth);
                    return SExp::List(vec![
                        SExp::Atom("let".into()),
                        SExp::List(new_bindings),
                        body,
                    ]);
                }
            }

            if items.len() == 3 {
                let quant = items[0].as_atom();
                if quant == Some("forall") || quant == Some("exists") {
                    if let SExp::List(binders) = &items[1] {
                        if binders.len() == 1 {
                            if let SExp::List(pair) = &binders[0] {
                                if pair.len() == 2 && pair[1].as_atom() == Some("Int") {
                                    if let Some(var) = pair[0].as_atom() {
                                        let mut inner_subs = subs.clone();
                                        inner_subs.remove(var);
                                        if quant == Some("forall") {
                                            if let SExp::List(body_items) = &items[2] {
                                                if body_items.len() == 3
                                                    && body_items[0].as_atom() == Some("=>")
                                                {
                                                    if let Some((lo_raw, hi_raw, extra)) =
                                                        split_forall_guard(&body_items[1], var)
                                                    {
                                                        let lo_s = simplify_ground_seq_sexp(
                                                            lo_raw,
                                                            &inner_subs,
                                                            exact_oob_nth,
                                                        );
                                                        let hi_s = simplify_ground_seq_sexp(
                                                            hi_raw,
                                                            &inner_subs,
                                                            exact_oob_nth,
                                                        );
                                                        if let (Some(lo), Some(hi)) = (
                                                            eval_const_int(&lo_s),
                                                            eval_const_int(&hi_s),
                                                        ) {
                                                            if hi <= lo {
                                                                return SExp::Atom("true".into());
                                                            }
                                                            if hi - lo <= MAX_UNROLL {
                                                                let consequent = &body_items[2];
                                                                let mut instances = Vec::new();
                                                                for k in lo..hi {
                                                                    let mut k_subs =
                                                                        inner_subs.clone();
                                                                    k_subs.insert(
                                                                        var.to_owned(),
                                                                        int_to_sexp(k),
                                                                    );
                                                                    let inst = if extra.is_empty() {
                                                                        consequent.clone()
                                                                    } else {
                                                                        let rest_conj = if extra
                                                                            .len()
                                                                            == 1
                                                                        {
                                                                            extra[0].clone()
                                                                        } else {
                                                                            let mut conj =
                                                                                vec![SExp::Atom(
                                                                                    "and".into(),
                                                                                )];
                                                                            conj.extend(
                                                                                extra
                                                                                    .iter()
                                                                                    .cloned(),
                                                                            );
                                                                            SExp::List(conj)
                                                                        };
                                                                        SExp::List(vec![
                                                                            SExp::Atom("=>".into()),
                                                                            rest_conj,
                                                                            consequent.clone(),
                                                                        ])
                                                                    };
                                                                    instances.push(
                                                                        simplify_ground_seq_sexp(
                                                                            inst,
                                                                            &k_subs,
                                                                            exact_oob_nth,
                                                                        ),
                                                                    );
                                                                }
                                                                return if instances.len() == 1 {
                                                                    instances.pop().unwrap()
                                                                } else {
                                                                    let mut conj =
                                                                        vec![SExp::Atom(
                                                                            "and".into(),
                                                                        )];
                                                                    conj.extend(instances);
                                                                    SExp::List(conj)
                                                                };
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        } else if let SExp::List(body_items) = &items[2] {
                                            if body_items.len() >= 3
                                                && body_items[0].as_atom() == Some("and")
                                            {
                                                let range_and_inner: Option<(SExp, SExp, SExp)> =
                                                    if body_items.len() == 4 {
                                                        let lo_cmp = &body_items[1];
                                                        let hi_cmp = &body_items[2];
                                                        let synth = SExp::List(vec![
                                                            SExp::Atom("and".into()),
                                                            lo_cmp.clone(),
                                                            hi_cmp.clone(),
                                                        ]);
                                                        extract_bounded_range(&synth, var).map(
                                                            |(lo, hi)| {
                                                                (lo, hi, body_items[3].clone())
                                                            },
                                                        )
                                                    } else if body_items.len() == 3 {
                                                        extract_bounded_range(&body_items[1], var)
                                                            .map(|(lo, hi)| {
                                                                (lo, hi, body_items[2].clone())
                                                            })
                                                    } else {
                                                        None
                                                    };
                                                if let Some((lo_raw, hi_raw, inner)) =
                                                    range_and_inner
                                                {
                                                    let lo_s = simplify_ground_seq_sexp(
                                                        lo_raw,
                                                        &inner_subs,
                                                        exact_oob_nth,
                                                    );
                                                    let hi_s = simplify_ground_seq_sexp(
                                                        hi_raw,
                                                        &inner_subs,
                                                        exact_oob_nth,
                                                    );
                                                    if let (Some(lo), Some(hi)) = (
                                                        eval_const_int(&lo_s),
                                                        eval_const_int(&hi_s),
                                                    ) {
                                                        if hi <= lo {
                                                            return SExp::Atom("false".into());
                                                        }
                                                        if hi - lo <= MAX_UNROLL {
                                                            let mut instances = Vec::new();
                                                            for k in lo..hi {
                                                                let mut k_subs = inner_subs.clone();
                                                                k_subs.insert(
                                                                    var.to_owned(),
                                                                    int_to_sexp(k),
                                                                );
                                                                instances.push(
                                                                    simplify_ground_seq_sexp(
                                                                        inner.clone(),
                                                                        &k_subs,
                                                                        exact_oob_nth,
                                                                    ),
                                                                );
                                                            }
                                                            return if instances.len() == 1 {
                                                                instances.pop().unwrap()
                                                            } else {
                                                                let mut disj =
                                                                    vec![SExp::Atom("or".into())];
                                                                disj.extend(instances);
                                                                SExp::List(disj)
                                                            };
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        let simplified_body = simplify_ground_seq_sexp(
                                            items[2].clone(),
                                            &inner_subs,
                                            exact_oob_nth,
                                        );
                                        return SExp::List(vec![
                                            items[0].clone(),
                                            items[1].clone(),
                                            simplified_body,
                                        ]);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let simplified: Vec<SExp> = items
                .into_iter()
                .map(|it| simplify_ground_seq_sexp(it, subs, exact_oob_nth))
                .collect();
            if simplified.len() == 2 && simplified[0].as_atom() == Some("seq.len") {
                return fold_seq_len(simplified[1].clone());
            }
            if simplified.len() == 3 && simplified[0].as_atom() == Some("seq.nth") {
                return fold_seq_nth(simplified[1].clone(), simplified[2].clone(), exact_oob_nth);
            }
            SExp::List(simplified)
        }
    }
}

fn substitute_and_simplify_ground_seq(expr: &str, subs: &HashMap<String, SExp>) -> String {
    let Some(tokens) = tokenize_sexp(expr) else {
        return expr.to_owned();
    };
    let mut pos = 0usize;
    let Some(sexp) = parse_sexp_tokens(&tokens, &mut pos) else {
        return expr.to_owned();
    };
    if pos != tokens.len() {
        return expr.to_owned();
    }
    simplify_ground_seq_sexp(sexp, subs, false).to_smt()
}

fn collect_shape_decls(
    shape: &str,
    all_decls: &HashMap<String, String>,
    out_decls: &mut String,
    emitted: &mut std::collections::HashSet<String>,
) {
    let Some(tokens) = tokenize_sexp(shape) else {
        return;
    };
    for tok in tokens {
        if let Some(decl_line) = all_decls.get(&tok) {
            if emitted.insert(tok) {
                out_decls.push_str(decl_line);
                out_decls.push('\n');
            }
        }
    }
}

/// Generates one concrete, **quantifier-free**, ground-simplified witness-only SMT-LIB2 query
/// per bounded `Seq` parameter shape tuple (up to `max_len`, capped at 16 combinations).
///
/// Substituting each `(Seq ...)` parameter with its concrete shape term and folding
/// `seq.len` / `seq.nth` avoids both `(forall ...)` and `(or ...)` disjunctions over nested
/// `(Seq (Seq ...))` sorts, allowing even older Z3 releases (such as Ubuntu's Z3 4.8.12) to
/// evaluate satisfiability directly in pure `QF_LIA` / ground theory.
///
/// Soundness contract: ONLY `Z3Result::Sat(_)` from any returned query proves the
/// preconditions are satisfiable (non-vacuous). `Unsat` or `Unknown` from restricted witness
/// queries MUST NEVER be reported as `VacuousContract`.
pub fn generate_bounded_seq_precondition_witness_queries(
    func: &FunctionDecl,
    module: Option<&Module>,
    max_len: usize,
) -> Result<Vec<String>, String> {
    let dummy_mod = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    let effective_module = module.unwrap_or(&dummy_mod);
    let param_invariants = collect_param_invariants(func, effective_module);
    if func.requires.is_empty() && param_invariants.is_empty() {
        return Ok(Vec::new());
    }

    let mut ctx = SmtContext::from_module(effective_module);
    ctx.current_func = Some(func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(effective_module, Some(func)));

    let mut list_params = Vec::new();
    for p in &func.params {
        collect_flattened_list_params(&p.name, &p.ty, &ctx, &mut list_params, 0);
    }
    if list_params.is_empty() {
        return Ok(Vec::new());
    }

    let mut flat_params = Vec::new();
    for p in &func.params {
        flatten_type_to_smt(
            &p.name,
            &p.ty,
            &ctx.records,
            &ctx.enums,
            &mut flat_params,
            0,
        )?;
    }
    let list_param_names: std::collections::HashSet<&str> =
        list_params.iter().map(|(s, _)| s.as_str()).collect();

    let mut var_types: HashMap<String, String> = HashMap::new();
    for (name, smt_ty) in &flat_params {
        var_types.insert(name.clone(), smt_ty.clone());
    }

    // Pre-translate parameter invariants and preconditions once.
    let mut base_invs = Vec::new();
    for (rec_name, inv) in &param_invariants {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let inv_expr = expr_to_smt(&inlined_inv, &var_types, &ctx)?;
        base_invs.push((rec_name.clone(), inv_expr));
    }
    let mut base_reqs = Vec::new();
    for req in &func.requires {
        let inlined_req = inline_calls(req, &ctx, 0)?;
        let req_expr = expr_to_smt(&inlined_req, &var_types, &ctx)?;
        base_reqs.push(req_expr);
    }

    // Build candidate ground shapes per flattened list parameter.
    let mut per_param_shapes: Vec<Vec<(String, Vec<String>)>> = Vec::new();
    let mut all_decls_raw = String::new();
    let mut counter = 0usize;
    for (_, list_ty) in &list_params {
        let mut shapes = build_ground_seq_witness_shapes(
            list_ty,
            max_len,
            0,
            &ctx,
            &mut all_decls_raw,
            &mut counter,
        );
        // Prefer richer non-empty shapes first (helps nested `len(m) > 0 && len(m[0]) > 0`
        // succeed on the very first Z3 query).
        shapes.reverse();
        per_param_shapes.push(shapes);
    }

    let mut decl_map: HashMap<String, String> = HashMap::new();
    for line in all_decls_raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("(declare-const ") {
            if let Some((sym, _)) = rest.split_once(' ') {
                decl_map.insert(sym.to_owned(), trimmed.to_owned());
            }
        }
    }

    // Compute capped Cartesian product (up to 16 concrete combinations).
    const MAX_COMBOS: usize = 16;
    let mut combos: Vec<Vec<(String, String, Vec<String>)>> = vec![Vec::new()];
    for ((sym, _), shapes) in list_params.iter().zip(per_param_shapes.iter()) {
        let mut next = Vec::new();
        'outer: for combo in &combos {
            for (shape, bounds) in shapes {
                let mut c = combo.clone();
                c.push((sym.clone(), shape.clone(), bounds.clone()));
                next.push(c);
                if next.len() >= MAX_COMBOS {
                    break 'outer;
                }
            }
        }
        combos = next;
    }

    let enum_decls = emit_enum_declarations(&ctx);
    let mut queries = Vec::with_capacity(combos.len());

    for combo in combos {
        let mut smt = String::new();
        smt.push_str("; Axiom Concrete Ground Bounded-Seq Precondition Witness Query for: ");
        smt.push_str(&func.name);
        smt.push_str(&format!(
            " (max_len={max_len})\n(reset)\n(set-logic ALL)\n\n"
        ));
        smt.push_str(&enum_decls);

        for (name, smt_ty) in &flat_params {
            if !list_param_names.contains(name.as_str()) {
                smt.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
            }
        }

        let mut witness_decls = String::new();
        let mut emitted_decls = std::collections::HashSet::new();
        let mut subs: HashMap<String, SExp> = HashMap::new();
        let mut branch_bounds = Vec::new();
        for (sym, shape, bounds) in &combo {
            collect_shape_decls(shape, &decl_map, &mut witness_decls, &mut emitted_decls);
            if let Some(tokens) = tokenize_sexp(shape) {
                let mut pos = 0usize;
                if let Some(sexp) = parse_sexp_tokens(&tokens, &mut pos) {
                    if pos == tokens.len() {
                        subs.insert(sym.clone(), sexp);
                    }
                }
            }
            branch_bounds.extend(bounds.iter().cloned());
        }
        smt.push_str(&witness_decls);
        smt.push('\n');

        for (name, smt_ty) in &flat_params {
            if list_param_names.contains(name.as_str()) {
                continue;
            }
            if smt_ty == "Int" {
                smt.push_str(&format!(
                    "(assert (and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807)))\n",
                    name, name
                ));
            } else if ctx.enums.contains_key(smt_ty.as_str()) {
                emit_enum_param_bounds(name, smt_ty, &ctx, &mut smt);
            }
        }

        for b in &branch_bounds {
            smt.push_str(&format!("(assert {b})\n"));
        }
        smt.push('\n');

        smt.push_str("; Assert ground-simplified parameter invariants and preconditions\n");
        for (rec_name, inv_expr) in &base_invs {
            let simplified = substitute_and_simplify_ground_seq(inv_expr, &subs);
            smt.push_str(&format!("; Invariant for record `{rec_name}`\n"));
            smt.push_str(&format!("(assert {simplified})\n"));
        }
        for req_expr in &base_reqs {
            let simplified = substitute_and_simplify_ground_seq(req_expr, &subs);
            smt.push_str(&format!("(assert {simplified})\n"));
        }
        smt.push_str("\n(check-sat)\n");
        queries.push(smt);
    }

    Ok(queries)
}

/// Generates a single concrete ground witness-only bounded-`Seq` precondition query
/// (first candidate from [`generate_bounded_seq_precondition_witness_queries`]).
pub fn generate_bounded_seq_precondition_witness_smtlib2(
    func: &FunctionDecl,
    module: Option<&Module>,
    max_len: usize,
) -> Result<Option<String>, String> {
    Ok(
        generate_bounded_seq_precondition_witness_queries(func, module, max_len)?
            .into_iter()
            .next(),
    )
}

/// Generates concrete, ground-simplified, bounded-`Seq` **refutation-only** SMT-LIB2 queries
/// for a single obligation `ob_smt_expr` (up to `max_len`, capped at 16 combinations).
///
/// Each query preserves all non-`(assert ...)` declarations from `structured.preamble`,
/// binds each flattened `(Seq ...)` parameter `p` to a concrete shape via `(assert (= p <shape>))`
/// (so `(get-model)` still reports `p`), substitutes `p -> <shape>` in all other preamble
/// assertions and in `ob_smt_expr` with exact out-of-bounds `seq.nth` semantics, and finitely
/// unrolls constant-bounded integer `forall`/`exists` quantifiers (`hi - lo <= 4`).
///
/// Soundness contract: ONLY `Z3Result::Sat(ce)` from any returned query is a valid
/// counterexample. `Unsat`, `Unknown`, or errors MUST be ignored and left `Unknown`.
pub fn generate_bounded_seq_refutation_queries(
    func: &FunctionDecl,
    module: Option<&Module>,
    structured: &StructuredSmtQuery,
    ob_id: &str,
    ob_smt_expr: &str,
    max_len: usize,
) -> Result<Vec<String>, String> {
    let dummy_mod = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    let effective_module = module.unwrap_or(&dummy_mod);
    let mut ctx = SmtContext::from_module(effective_module);
    ctx.current_func = Some(func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(effective_module, Some(func)));

    let mut list_params = Vec::new();
    for p in &func.params {
        collect_flattened_list_params(&p.name, &p.ty, &ctx, &mut list_params, 0);
    }
    if list_params.is_empty() {
        return Ok(Vec::new());
    }

    let Some(preamble_forms) = parse_sexp_script(&structured.preamble) else {
        return Ok(Vec::new());
    };
    let Some(ob_tokens) = tokenize_sexp(ob_smt_expr) else {
        return Ok(Vec::new());
    };
    let mut ob_pos = 0usize;
    let Some(ob_sexp) = parse_sexp_tokens(&ob_tokens, &mut ob_pos) else {
        return Ok(Vec::new());
    };
    if ob_pos != ob_tokens.len() {
        return Ok(Vec::new());
    }

    let mut per_param_shapes: Vec<Vec<(String, Vec<String>)>> = Vec::new();
    let mut all_decls_raw = String::new();
    let mut counter = 0usize;
    for (_, list_ty) in &list_params {
        let shapes = build_ground_seq_witness_shapes(
            list_ty,
            max_len,
            0,
            &ctx,
            &mut all_decls_raw,
            &mut counter,
        );
        per_param_shapes.push(shapes);
    }

    let mut decl_map: HashMap<String, String> = HashMap::new();
    for line in all_decls_raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("(declare-const ") {
            if let Some((sym, _)) = rest.split_once(' ') {
                decl_map.insert(sym.to_owned(), trimmed.to_owned());
            }
        }
    }

    const MAX_COMBOS: usize = 16;
    let mut combos: Vec<Vec<(String, String, Vec<String>)>> = vec![Vec::new()];
    for ((sym, _), shapes) in list_params.iter().zip(per_param_shapes.iter()) {
        let mut next = Vec::new();
        'outer: for combo in &combos {
            for (shape, bounds) in shapes {
                let mut c = combo.clone();
                c.push((sym.clone(), shape.clone(), bounds.clone()));
                next.push(c);
                if next.len() >= MAX_COMBOS {
                    break 'outer;
                }
            }
        }
        combos = next;
    }

    let mut queries = Vec::with_capacity(combos.len());
    for combo in combos {
        let mut smt = String::new();
        let mut witness_decls = String::new();
        let mut emitted_decls = std::collections::HashSet::new();
        let mut subs: HashMap<String, SExp> = HashMap::new();
        let mut branch_bounds = Vec::new();

        for (sym, shape, bounds) in &combo {
            collect_shape_decls(shape, &decl_map, &mut witness_decls, &mut emitted_decls);
            if let Some(tokens) = tokenize_sexp(shape) {
                let mut pos = 0usize;
                if let Some(sexp) = parse_sexp_tokens(&tokens, &mut pos) {
                    if pos == tokens.len() {
                        subs.insert(sym.clone(), sexp);
                    }
                }
            }
            branch_bounds.extend(bounds.iter().cloned());
        }

        // Preserve all non-assert declarations/options verbatim.
        for form in &preamble_forms {
            let is_assert = matches!(
                form,
                SExp::List(items) if items.len() == 2 && items[0].as_atom() == Some("assert")
            );
            if !is_assert {
                smt.push_str(&form.to_smt());
                smt.push('\n');
            }
        }
        smt.push_str(&witness_decls);

        // Keep concrete parameter equalities un-substituted so `(get-model)` reports them.
        for (sym, shape, _) in &combo {
            smt.push_str(&format!("(assert (= {sym} {shape}))\n"));
        }
        for b in &branch_bounds {
            smt.push_str(&format!("(assert {b})\n"));
        }

        // Ground-simplify all preamble assertions.
        for form in &preamble_forms {
            if let SExp::List(items) = form {
                if items.len() == 2 && items[0].as_atom() == Some("assert") {
                    let simplified = simplify_ground_seq_sexp(items[1].clone(), &subs, true);
                    if simplified.as_atom() != Some("true") {
                        smt.push_str(&format!("(assert {})\n", simplified.to_smt()));
                    }
                }
            }
        }

        let simplified_ob = simplify_ground_seq_sexp(ob_sexp.clone(), &subs, true);
        smt.push_str(&format!(
            "\n; Refutation-only concrete ground-Seq obligation: {ob_id}\n(assert (not {}))\n\n(check-sat)\n(get-model)\n",
            simplified_ob.to_smt()
        ));
        queries.push(smt);
    }

    Ok(queries)
}

/// Translates the safety obligations and call-site precondition obligations within `func.requires`
/// into a structured SMT-LIB2 well-formedness query so callers can run the fast combined check and
/// fall back to isolated per-obligation checks on `Unknown`.
pub fn generate_structured_requires_well_formedness_smtlib2(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<Option<StructuredSmtQuery>, String> {
    let dummy_mod = Module {
        types: vec![],
        functions: vec![func.clone()],
        effects: vec![],
    };
    let effective_module = module.unwrap_or(&dummy_mod);
    let param_invariants = collect_param_invariants(func, effective_module);
    if func.requires.is_empty() && param_invariants.is_empty() {
        return Ok(None);
    }

    let mut ctx = SmtContext::from_module(effective_module);
    ctx.current_func = Some(func);
    ctx.type_env = Some(axiom_ast::TypeEnv::new(effective_module, Some(func)));

    let mut flat_params = Vec::new();
    for p in &func.params {
        flatten_type_to_smt(
            &p.name,
            &p.ty,
            &ctx.records,
            &ctx.enums,
            &mut flat_params,
            0,
        )?;
    }

    let mut var_types: HashMap<String, String> = HashMap::new();
    for (name, smt_ty) in &flat_params {
        var_types.insert(name.clone(), smt_ty.clone());
    }

    let mut wf_obligations = Vec::new();
    let mut prior_paths = Vec::new();

    for (_, inv) in &param_invariants {
        let inlined_inv = inline_calls(inv, &ctx, 0)?;
        let mut req_subs = HashMap::new();
        collect_safety_obligations_recursive(
            &inlined_inv,
            &var_types,
            &mut req_subs,
            &prior_paths,
            &mut wf_obligations,
            &ctx,
            0,
        )?;
        if let Ok(req_smt) = expr_to_smt(&inlined_inv, &var_types, &ctx) {
            prior_paths.push(req_smt);
        }
    }
    for req in &func.requires {
        let mut req_subs = HashMap::new();
        collect_safety_obligations_recursive(
            req,
            &var_types,
            &mut req_subs,
            &prior_paths,
            &mut wf_obligations,
            &ctx,
            0,
        )?;
        let inlined_req = inline_calls(req, &ctx, 0)?;
        if let Ok(req_smt) = expr_to_smt(&inlined_req, &var_types, &ctx) {
            prior_paths.push(req_smt);
        }
    }

    if wf_obligations.is_empty() {
        return Ok(None);
    }

    let mut preamble = String::new();
    preamble.push_str("; Axiom Precondition Well-Formedness Query for: ");
    preamble.push_str(&func.name);
    preamble.push_str("\n(reset)\n(set-logic ALL)\n(set-option :produce-models true)\n\n");

    preamble.push_str(&emit_enum_declarations(&ctx));

    for (name, smt_ty) in &flat_params {
        preamble.push_str(&format!("(declare-const {} {})\n", name, smt_ty));
    }
    preamble.push('\n');

    for (name, smt_ty) in &flat_params {
        if smt_ty == "Int" {
            preamble.push_str(&format!(
                "(assert (and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807)))\n",
                name, name
            ));
        } else if ctx.enums.contains_key(smt_ty.as_str()) {
            emit_enum_param_bounds(name, smt_ty, &ctx, &mut preamble);
        }
    }
    for p in &func.params {
        emit_list_param_bounds(&p.name, &p.ty, &ctx, &mut preamble);
    }

    let obligations: Vec<GeneratedObligation> = wf_obligations
        .into_iter()
        .enumerate()
        .map(|(idx, ob)| GeneratedObligation {
            id: format!("{}::requires_wf_{idx}", func.name),
            kind: ob.kind,
            description: ob.description,
            smt_expr: ob.smt_expr,
        })
        .collect();

    let mut combined_query = preamble.clone();
    combined_query.push('\n');
    if obligations.len() == 1 {
        combined_query.push_str(&format!("(assert (not {}))\n\n", obligations[0].smt_expr));
    } else {
        let mut all_obs = String::from("(and");
        for ob in &obligations {
            all_obs.push(' ');
            all_obs.push_str(&ob.smt_expr);
        }
        all_obs.push(')');
        combined_query.push_str(&format!("(assert (not {}))\n\n", all_obs));
    }
    combined_query.push_str("(check-sat)\n(get-model)\n");

    Ok(Some(StructuredSmtQuery {
        preamble,
        combined_query,
        obligations,
        seq_param_names: Vec::new(),
    }))
}

/// Translates the safety obligations and call-site precondition obligations within `func.requires`
/// into an SMT-LIB2 query to verify that the preconditions are well-formed (free from division by zero,
/// invalid arguments to callee functions, etc.) WITHOUT assuming the preconditions themselves.
pub fn generate_requires_well_formedness_smtlib2(
    func: &FunctionDecl,
    module: Option<&Module>,
) -> Result<Option<(String, usize)>, String> {
    Ok(
        generate_structured_requires_well_formedness_smtlib2(func, module)?
            .map(|s| (s.combined_query, s.obligations.len())),
    )
}

fn has_balanced_parens(s: &str) -> bool {
    let mut depth = 0isize;
    let mut in_string = false;
    let mut escape = false;
    for ch in s.chars() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    !in_string && depth == 0
}

fn split_top_level_sexprs(inner: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    let mut in_string = false;
    let mut escape = false;

    for (idx, ch) in inner.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                if start.is_none() {
                    start = Some(idx);
                }
                in_string = true;
            }
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                if depth == 0 {
                    if let Some(s) = start.take() {
                        parts.push(&inner[s..=idx]);
                    }
                }
            }
            c if c.is_whitespace() => {
                if depth == 0 {
                    if let Some(s) = start.take() {
                        parts.push(&inner[s..idx]);
                    }
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if in_string || depth != 0 {
        return None;
    }
    if let Some(s) = start {
        parts.push(&inner[s..]);
    }
    Some(parts)
}

fn contains_quantifier_sexpr(s: &str) -> bool {
    s.contains("(forall ") || s.contains("(exists ")
}

/// Builds a strictly harder (weaker-premise) quantifier-free-premise variant of a single
/// obligation query for soundness-preserving `Unknown` fallback.
///
/// Soundness invariant: dropping top-level quantified `(assert ...)` premises from `preamble`
/// and quantified conjuncts from the antecedent of `(=> P Q)` can only enlarge the set of
/// models satisfying `Γ_qf ∧ ¬(P_qf => Q)`. Therefore `Unsat` on the returned query proves
/// the original obligation, while `Sat` and `Unknown` MUST be discarded.
pub fn weaken_query_to_qf_premises(preamble: &str, ob_smt: &str) -> Option<String> {
    let mut changed = false;
    let mut qf_preamble = String::with_capacity(preamble.len());
    for line in preamble.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("(assert ")
            && trimmed.ends_with(')')
            && has_balanced_parens(trimmed)
            && contains_quantifier_sexpr(trimmed)
        {
            changed = true;
            continue;
        }
        qf_preamble.push_str(line);
        qf_preamble.push('\n');
    }

    let trimmed_ob = ob_smt.trim();
    let mut ob_strong = trimmed_ob.to_string();
    if trimmed_ob.starts_with("(=> ")
        && trimmed_ob.ends_with(')')
        && has_balanced_parens(trimmed_ob)
    {
        if let Some(parts) = split_top_level_sexprs(&trimmed_ob[4..trimmed_ob.len() - 1]) {
            if parts.len() == 2 {
                let ante = parts[0].trim();
                let concl = parts[1].trim();
                if ante.starts_with("(and ") && ante.ends_with(')') && has_balanced_parens(ante) {
                    if let Some(conjuncts) = split_top_level_sexprs(&ante[5..ante.len() - 1]) {
                        let kept: Vec<&str> = conjuncts
                            .iter()
                            .copied()
                            .filter(|c| !contains_quantifier_sexpr(c))
                            .collect();
                        if kept.len() < conjuncts.len() {
                            changed = true;
                            ob_strong = match kept.len() {
                                0 => concl.to_string(),
                                1 => format!("(=> {} {concl})", kept[0]),
                                _ => format!("(=> (and {}) {concl})", kept.join(" ")),
                            };
                        }
                    }
                } else if contains_quantifier_sexpr(ante) {
                    changed = true;
                    ob_strong = concl.to_string();
                }
            }
        }
    }

    if !changed {
        return None;
    }

    Some(format!(
        "{qf_preamble}\n; QF-Premise Soundness Fallback\n(assert (not {ob_strong}))\n\n(check-sat)\n"
    ))
}

fn infer_expr_type(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    subs: &HashMap<String, Expr>,
) -> String {
    let mut visiting = Vec::new();
    infer_expr_type_inner(expr, var_types, subs, &mut visiting)
}

fn infer_expr_type_inner<'a>(
    expr: &'a Expr,
    var_types: &HashMap<String, String>,
    subs: &'a HashMap<String, Expr>,
    visiting: &mut Vec<&'a str>,
) -> String {
    match expr {
        Expr::Literal(Literal::Float(_)) => "Real".into(),
        Expr::Literal(Literal::Int(_)) | Expr::Literal(Literal::Decimal(_)) => "Int".into(),
        Expr::Literal(Literal::Bool(_)) => "Bool".into(),
        Expr::Literal(Literal::String(_)) => "String".into(),
        Expr::Ident(name) => {
            if !visiting.contains(&name.as_str()) {
                if let Some(sub) = subs.get(name) {
                    visiting.push(name.as_str());
                    let ty = infer_expr_type_inner(sub, var_types, subs, visiting);
                    visiting.pop();
                    return ty;
                }
            }
            var_types.get(name).cloned().unwrap_or_else(|| "Int".into())
        }
        Expr::FieldAccess { .. } => {
            if let Some(path) = expr_to_field_path(expr) {
                let key = path.replace('.', "_");
                if let Some(ty) = var_types.get(&key) {
                    return ty.clone();
                }
            }
            "Int".into()
        }
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::Equal
            | BinaryOperator::Is
            | BinaryOperator::NotEqual
            | BinaryOperator::LessThan
            | BinaryOperator::LessThanOrEqual
            | BinaryOperator::GreaterThan
            | BinaryOperator::GreaterThanOrEqual
            | BinaryOperator::And
            | BinaryOperator::Or
            | BinaryOperator::Implies => "Bool".into(),
            BinaryOperator::Add
            | BinaryOperator::Subtract
            | BinaryOperator::Multiply
            | BinaryOperator::Divide
            | BinaryOperator::Modulo => {
                let lt = infer_expr_type_inner(left, var_types, subs, visiting);
                let rt = infer_expr_type_inner(right, var_types, subs, visiting);
                if lt == "Real" || rt == "Real" {
                    "Real".into()
                } else {
                    "Int".into()
                }
            }
        },
        Expr::UnaryOp { op, operand } => match op {
            UnaryOperator::Not => "Bool".into(),
            UnaryOperator::Negate => infer_expr_type_inner(operand, var_types, subs, visiting),
        },
        Expr::Block { statements, tail } => {
            let mut local_var_types = var_types.clone();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    let ty = infer_expr_type_inner(value, &local_var_types, subs, visiting);
                    local_var_types.insert(name.clone(), ty);
                }
            }
            if let Some(t) = tail {
                infer_expr_type_inner(t, &local_var_types, subs, visiting)
            } else {
                "Int".into()
            }
        }
        Expr::Match { arms, .. } => {
            if let Some(first_arm) = arms.first() {
                infer_expr_type_inner(&first_arm.body, var_types, subs, visiting)
            } else {
                "Int".into()
            }
        }
        Expr::Forall { .. } | Expr::Exists { .. } => "Bool".into(),
        _ => "Int".into(),
    }
}

fn emit_safety_obligation(
    basic_ob: String,
    kind: ObligationKind,
    description: impl Into<String>,
    path_conditions: &[String],
    obligations: &mut Vec<SafetyObligation>,
) {
    let final_ob = if path_conditions.is_empty() {
        basic_ob
    } else if path_conditions.len() == 1 {
        format!("(=> {} {})", path_conditions[0], basic_ob)
    } else {
        let mut cond_str = String::from("(and");
        for c in path_conditions {
            cond_str.push(' ');
            cond_str.push_str(c);
        }
        cond_str.push(')');
        format!("(=> {} {})", cond_str, basic_ob)
    };

    if !obligations
        .iter()
        .any(|existing| existing.smt_expr == final_ob)
    {
        obligations.push(SafetyObligation {
            smt_expr: final_ob,
            kind,
            description: description.into(),
        });
    }
}

fn substitute_expr_with_subs(expr: &Expr, subs: &HashMap<String, Expr>) -> Expr {
    match expr {
        Expr::Ident(name) => {
            if let Some(sub) = subs.get(name) {
                sub.clone()
            } else {
                Expr::Ident(name.clone())
            }
        }
        Expr::BinaryOp { left, op, right } => Expr::BinaryOp {
            left: Box::new(substitute_expr_with_subs(left, subs)),
            op: op.clone(),
            right: Box::new(substitute_expr_with_subs(right, subs)),
        },
        Expr::UnaryOp { op, operand } => Expr::UnaryOp {
            op: op.clone(),
            operand: Box::new(substitute_expr_with_subs(operand, subs)),
        },
        Expr::Block { statements, tail } => {
            let mut curr_subs = subs.clone();
            let mut new_stmts = Vec::new();
            for stmt in statements {
                if let Expr::Let { name, value } = stmt {
                    let expanded = substitute_expr_with_subs(value, &curr_subs);
                    curr_subs.insert(name.clone(), expanded.clone());
                    new_stmts.push(Expr::Let {
                        name: name.clone(),
                        value: Box::new(expanded),
                    });
                } else {
                    new_stmts.push(substitute_expr_with_subs(stmt, &curr_subs));
                }
            }
            Expr::Block {
                statements: new_stmts,
                tail: tail
                    .as_ref()
                    .map(|t| Box::new(substitute_expr_with_subs(t, &curr_subs))),
            }
        }
        Expr::Let { name, value } => {
            let expanded = substitute_expr_with_subs(value, subs);
            Expr::Let {
                name: name.clone(),
                value: Box::new(expanded),
            }
        }
        Expr::Call { callee, args } => Expr::Call {
            callee: Box::new(substitute_expr_with_subs(callee, subs)),
            args: args
                .iter()
                .map(|a| substitute_expr_with_subs(a, subs))
                .collect(),
        },
        Expr::FieldAccess { target, field } => Expr::FieldAccess {
            target: Box::new(substitute_expr_with_subs(target, subs)),
            field: field.clone(),
        },
        Expr::RecordInit { ty_name, fields } => Expr::RecordInit {
            ty_name: ty_name.clone(),
            fields: fields
                .iter()
                .map(|(k, v)| (k.clone(), substitute_expr_with_subs(v, subs)))
                .collect(),
        },
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => Expr::RecordUpdate {
            ty_name: ty_name.clone(),
            base: Box::new(substitute_expr_with_subs(base, subs)),
            updates: updates
                .iter()
                .map(|(k, v)| (k.clone(), substitute_expr_with_subs(v, subs)))
                .collect(),
        },
        Expr::Match { target, arms } => Expr::Match {
            target: Box::new(substitute_expr_with_subs(target, subs)),
            arms: arms
                .iter()
                .map(|arm| {
                    let mut arm_subs = subs.clone();
                    remove_pattern_bindings(&arm.pattern, &mut arm_subs);
                    axiom_ast::MatchArm {
                        pattern: arm.pattern.clone(),
                        body: substitute_expr_with_subs(&arm.body, &arm_subs),
                    }
                })
                .collect(),
        },
        Expr::ListLit(elems) => Expr::ListLit(
            elems
                .iter()
                .map(|e| substitute_expr_with_subs(e, subs))
                .collect(),
        ),
        Expr::Index { target, index } => Expr::Index {
            target: Box::new(substitute_expr_with_subs(target, subs)),
            index: Box::new(substitute_expr_with_subs(index, subs)),
        },
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            let new_start = substitute_expr_with_subs(start, subs);
            let new_end = substitute_expr_with_subs(end, subs);
            let mut inner_subs = subs.clone();
            inner_subs.remove(var);
            Expr::Forall {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(substitute_expr_with_subs(body, &inner_subs)),
            }
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            let new_start = substitute_expr_with_subs(start, subs);
            let new_end = substitute_expr_with_subs(end, subs);
            let mut inner_subs = subs.clone();
            inner_subs.remove(var);
            Expr::Exists {
                var: var.clone(),
                start: Box::new(new_start),
                end: Box::new(new_end),
                body: Box::new(substitute_expr_with_subs(body, &inner_subs)),
            }
        }
        _ => expr.clone(),
    }
}

fn collect_safety_obligations_recursive(
    expr: &Expr,
    var_types: &HashMap<String, String>,
    subs: &mut HashMap<String, Expr>,
    path_conditions: &[String],
    obligations: &mut Vec<SafetyObligation>,
    ctx: &SmtContext,
    depth: usize,
) -> Result<(), String> {
    if depth > 16 {
        return Err("recursion limit exceeded while collecting SMT obligations".into());
    }
    match expr {
        Expr::BinaryOp { left, op, right } => {
            collect_safety_obligations_recursive(
                left,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            if *op == BinaryOperator::And {
                let left_expanded =
                    inline_calls(&substitute_expr_with_subs(left, subs), ctx, depth)?;
                if let Ok(l_smt) = expr_to_smt(&left_expanded, var_types, ctx) {
                    let mut right_paths = path_conditions.to_vec();
                    right_paths.push(l_smt);
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        &right_paths,
                        obligations,
                        ctx,
                        depth,
                    )?;
                } else {
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        path_conditions,
                        obligations,
                        ctx,
                        depth,
                    )?;
                }
            } else if *op == BinaryOperator::Or {
                let left_expanded =
                    inline_calls(&substitute_expr_with_subs(left, subs), ctx, depth)?;
                if let Ok(l_smt) = expr_to_smt(&left_expanded, var_types, ctx) {
                    let mut right_paths = path_conditions.to_vec();
                    right_paths.push(format!("(not {})", l_smt));
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        &right_paths,
                        obligations,
                        ctx,
                        depth,
                    )?;
                } else {
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        path_conditions,
                        obligations,
                        ctx,
                        depth,
                    )?;
                }
            } else if *op == BinaryOperator::Implies {
                let left_expanded =
                    inline_calls(&substitute_expr_with_subs(left, subs), ctx, depth)?;
                if let Ok(l_smt) = expr_to_smt(&left_expanded, var_types, ctx) {
                    let mut right_paths = path_conditions.to_vec();
                    right_paths.push(l_smt);
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        &right_paths,
                        obligations,
                        ctx,
                        depth,
                    )?;
                } else {
                    collect_safety_obligations_recursive(
                        right,
                        var_types,
                        subs,
                        path_conditions,
                        obligations,
                        ctx,
                        depth,
                    )?;
                }
            } else if *op == BinaryOperator::Is
                && (resolve_is_enum_variant(left, right, var_types, ctx).is_some()
                    || resolve_is_enum_variant(
                        &substitute_expr_with_subs(left, subs),
                        right,
                        var_types,
                        ctx,
                    )
                    .is_some())
            {
                // Enum variant tag check does not evaluate `right` as a value expression.
            } else {
                collect_safety_obligations_recursive(
                    right,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
            }

            let mut lt = ctx.infer_type(left);
            let mut rt = ctx.infer_type(right);

            // 上下文精化：仅当一方为 Decimal 且另一方为 FloatLiteral 时，精化为 Decimal
            if lt == Some(Type::Decimal)
                && matches!(right.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                rt = Some(Type::Decimal);
            } else if rt == Some(Type::Decimal)
                && matches!(left.as_ref(), Expr::Literal(Literal::Float(_)))
            {
                lt = Some(Type::Decimal);
            }

            check_mixed_decimal_int(op, lt.as_ref(), rt.as_ref())?;

            if !matches!(
                op,
                BinaryOperator::Add
                    | BinaryOperator::Subtract
                    | BinaryOperator::Multiply
                    | BinaryOperator::Divide
                    | BinaryOperator::Modulo
            ) {
                return Ok(());
            }

            let left_expanded = inline_calls(&substitute_expr_with_subs(left, subs), ctx, depth)?;
            let right_expanded = inline_calls(&substitute_expr_with_subs(right, subs), ctx, depth)?;

            let is_real = if lt == Some(Type::Decimal) || rt == Some(Type::Decimal) {
                false
            } else {
                infer_expr_type(left, var_types, subs) == "Real"
                    || infer_expr_type(right, var_types, subs) == "Real"
            };

            if !is_real {
                let l_smt = if rt == Some(Type::Decimal)
                    && matches!(left_expanded, Expr::Literal(Literal::Float(_)))
                {
                    expr_to_smt_with_decimal_hint(&left_expanded, var_types, ctx)?
                } else {
                    expr_to_smt(&left_expanded, var_types, ctx)?
                };

                let r_smt = if lt == Some(Type::Decimal)
                    && matches!(right_expanded, Expr::Literal(Literal::Float(_)))
                {
                    expr_to_smt_with_decimal_hint(&right_expanded, var_types, ctx)?
                } else {
                    expr_to_smt(&right_expanded, var_types, ctx)?
                };

                match op {
                    BinaryOperator::Add => {
                        let op_smt = format!("(+ {} {})", l_smt, r_smt);
                        let ob = format!(
                            "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                            op_smt, op_smt
                        );
                        emit_safety_obligation(
                            ob,
                            ObligationKind::Overflow,
                            "addition does not overflow signed 64-bit integer range",
                            path_conditions,
                            obligations,
                        );
                    }
                    BinaryOperator::Subtract => {
                        let op_smt = format!("(- {} {})", l_smt, r_smt);
                        let ob = format!(
                            "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                            op_smt, op_smt
                        );
                        emit_safety_obligation(
                            ob,
                            ObligationKind::Overflow,
                            "subtraction does not overflow signed 64-bit integer range",
                            path_conditions,
                            obligations,
                        );
                    }
                    BinaryOperator::Multiply => {
                        if lt == Some(Type::Decimal) && rt == Some(Type::Decimal) {
                            // 1. i128 intermediate safety obligation
                            let intermediate = format!("(* {} {})", l_smt, r_smt);
                            let intermediate_ob = format!(
                                "(and (>= {} (- 170141183460469231731687303715884105728)) (<= {} 170141183460469231731687303715884105727))",
                                intermediate, intermediate
                            );
                            emit_safety_obligation(
                                intermediate_ob,
                                ObligationKind::DecimalScale,
                                "decimal multiplication intermediate fits in signed 128-bit range",
                                path_conditions,
                                obligations,
                            );

                            // 2. i64 result safety obligation after fixed-point scaling recovery
                            let scaled = emit_trunc_div_smt(&intermediate, "1000000");
                            let result_ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                scaled, scaled
                            );
                            emit_safety_obligation(
                                result_ob,
                                ObligationKind::DecimalScale,
                                "scaled decimal multiplication result fits in signed 64-bit range",
                                path_conditions,
                                obligations,
                            );
                        } else if (lt == Some(Type::Decimal) && rt == Some(Type::Int))
                            || (lt == Some(Type::Int) && rt == Some(Type::Decimal))
                        {
                            let intermediate = format!("(* {} {})", l_smt, r_smt);
                            let intermediate_ob = format!(
                                "(and (>= {} (- 170141183460469231731687303715884105728)) (<= {} 170141183460469231731687303715884105727))",
                                intermediate, intermediate
                            );
                            emit_safety_obligation(
                                intermediate_ob,
                                ObligationKind::DecimalScale,
                                "mixed decimal/int multiplication intermediate fits in signed 128-bit range",
                                path_conditions,
                                obligations,
                            );

                            let result_ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                intermediate, intermediate
                            );
                            emit_safety_obligation(
                                result_ob,
                                ObligationKind::DecimalScale,
                                "mixed decimal/int multiplication result fits in signed 64-bit range",
                                path_conditions,
                                obligations,
                            );
                        } else {
                            let op_smt = format!("(* {} {})", l_smt, r_smt);
                            let ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                op_smt, op_smt
                            );
                            emit_safety_obligation(
                                ob,
                                ObligationKind::Overflow,
                                "multiplication does not overflow signed 64-bit integer range",
                                path_conditions,
                                obligations,
                            );
                        }
                    }
                    BinaryOperator::Divide => {
                        emit_safety_obligation(
                            format!("(not (= {} 0))", r_smt),
                            ObligationKind::DivByZero,
                            "divisor must not be zero",
                            path_conditions,
                            obligations,
                        );
                        if lt == Some(Type::Decimal) && rt == Some(Type::Decimal) {
                            // 1. i128 intermediate safety obligation for left * 1_000_000
                            let intermediate = format!("(* {} 1000000)", l_smt);
                            let intermediate_ob = format!(
                                "(and (>= {} (- 170141183460469231731687303715884105728)) (<= {} 170141183460469231731687303715884105727))",
                                intermediate, intermediate
                            );
                            emit_safety_obligation(
                                intermediate_ob,
                                ObligationKind::DecimalScale,
                                "decimal division scaled dividend fits in signed 128-bit range",
                                path_conditions,
                                obligations,
                            );

                            // 2. i64 result safety obligation after fixed-point scaling recovery
                            let scaled = emit_trunc_div_smt(&intermediate, &r_smt);
                            let result_ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                scaled, scaled
                            );
                            emit_safety_obligation(
                                result_ob,
                                ObligationKind::DecimalScale,
                                "scaled decimal division result fits in signed 64-bit range",
                                path_conditions,
                                obligations,
                            );
                        } else if lt == Some(Type::Decimal) && rt == Some(Type::Int) {
                            let scaled = emit_trunc_div_smt(&l_smt, &r_smt);
                            let result_ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                scaled, scaled
                            );
                            emit_safety_obligation(
                                result_ob,
                                ObligationKind::DecimalScale,
                                "decimal/int division result fits in signed 64-bit range",
                                path_conditions,
                                obligations,
                            );
                        } else if lt == Some(Type::Int) && rt == Some(Type::Decimal) {
                            // 1. i128 intermediate safety obligation for left * 1_000_000_000_000
                            let intermediate = format!("(* {} 1000000000000)", l_smt);
                            let intermediate_ob = format!(
                                "(and (>= {} (- 170141183460469231731687303715884105728)) (<= {} 170141183460469231731687303715884105727))",
                                intermediate, intermediate
                            );
                            emit_safety_obligation(
                                intermediate_ob,
                                ObligationKind::DecimalScale,
                                "int/decimal division scaled dividend fits in signed 128-bit range",
                                path_conditions,
                                obligations,
                            );

                            // 2. i64 result safety obligation after fixed-point scaling recovery
                            let scaled = emit_trunc_div_smt(&intermediate, &r_smt);
                            let result_ob = format!(
                                "(and (>= {} (- 9223372036854775808)) (<= {} 9223372036854775807))",
                                scaled, scaled
                            );
                            emit_safety_obligation(
                                result_ob,
                                ObligationKind::DecimalScale,
                                "scaled int/decimal division result fits in signed 64-bit range",
                                path_conditions,
                                obligations,
                            );
                        } else {
                            emit_safety_obligation(
                                format!(
                                    "(not (and (= {} (- 9223372036854775808)) (= {} (- 1))))",
                                    l_smt, r_smt
                                ),
                                ObligationKind::Overflow,
                                "division does not overflow (I64_MIN / -1)",
                                path_conditions,
                                obligations,
                            );
                        }
                    }
                    BinaryOperator::Modulo => {
                        emit_safety_obligation(
                            format!("(not (= {} 0))", r_smt),
                            ObligationKind::DivByZero,
                            "modulo divisor must not be zero",
                            path_conditions,
                            obligations,
                        );
                        emit_safety_obligation(
                            format!(
                                "(not (and (= {} (- 9223372036854775808)) (= {} (- 1))))",
                                l_smt, r_smt
                            ),
                            ObligationKind::Overflow,
                            "modulo does not overflow (I64_MIN % -1)",
                            path_conditions,
                            obligations,
                        );
                    }
                    _ => {}
                }
            }
        }
        Expr::UnaryOp { op, operand } => {
            collect_safety_obligations_recursive(
                operand,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            if *op == UnaryOperator::Negate {
                let is_real = infer_expr_type(operand, var_types, subs) == "Real";
                if !is_real {
                    let operand_expanded =
                        inline_calls(&substitute_expr_with_subs(operand, subs), ctx, depth)?;
                    let inner_smt = expr_to_smt(&operand_expanded, var_types, ctx)?;
                    let ob = format!("(not (= {} (- 9223372036854775808)))", inner_smt);
                    emit_safety_obligation(
                        ob,
                        ObligationKind::Overflow,
                        "negation does not overflow (operand != I64_MIN)",
                        path_conditions,
                        obligations,
                    );
                }
            }
        }
        Expr::Let { name, value } => {
            collect_safety_obligations_recursive(
                value,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            let expanded_val = substitute_expr_with_subs(value, subs);
            subs.insert(name.clone(), expanded_val);
        }
        Expr::Block { statements, tail } => {
            let mut curr_subs = subs.clone();
            let mut curr_ctx = ctx.clone();
            let mut curr_var_types = var_types.clone();
            if let Some(ref mut env) = curr_ctx.type_env {
                env.push_scope();
            }
            for (stmt_idx, stmt) in statements.iter().enumerate() {
                if let Expr::Let { name, value } = stmt {
                    collect_safety_obligations_recursive(
                        value,
                        &curr_var_types,
                        &mut curr_subs,
                        path_conditions,
                        obligations,
                        &curr_ctx,
                        depth,
                    )?;
                    let expanded_val = substitute_expr_with_subs(value, &curr_subs);
                    let base_ty = curr_ctx
                        .inlined_param_types
                        .borrow()
                        .get(name)
                        .cloned()
                        .or_else(|| curr_ctx.infer_type(value));
                    let val_ty = match base_ty {
                        Some(ref t) if !type_contains_wildcard(t) => Some(t.clone()),
                        other => infer_let_binding_expected_type(
                            name,
                            other.as_ref(),
                            &statements[stmt_idx + 1..],
                            tail.as_deref(),
                            None,
                            &curr_ctx,
                        )
                        .or(other),
                    };
                    let is_dec = val_ty == Some(Type::Decimal) || curr_ctx.is_decimal(value);
                    curr_ctx.local_decimals.insert(name.clone(), is_dec);
                    curr_ctx.local_dt_records.remove(name);
                    curr_ctx.local_smt_bindings.remove(name);
                    if let Some(ref ty) = val_ty {
                        curr_var_types.insert(name.clone(), axiom_type_to_smt_sort(ty));
                    }
                    if let Some(ref mut env) = curr_ctx.type_env {
                        if let Some(ref ty) = val_ty {
                            env.insert(name.clone(), ty.clone());
                        }
                    }
                    curr_subs.insert(name.clone(), expanded_val);
                } else {
                    collect_safety_obligations_recursive(
                        stmt,
                        &curr_var_types,
                        &mut curr_subs,
                        path_conditions,
                        obligations,
                        &curr_ctx,
                        depth,
                    )?;
                }
            }
            if let Some(t) = tail {
                collect_safety_obligations_recursive(
                    t,
                    &curr_var_types,
                    &mut curr_subs,
                    path_conditions,
                    obligations,
                    &curr_ctx,
                    depth,
                )?;
            }
        }
        Expr::Match { target, arms } => {
            collect_safety_obligations_recursive(
                target,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            let target_expanded =
                inline_calls(&substitute_expr_with_subs(target, subs), ctx, depth)?;
            let target_smt_res = expr_to_smt(&target_expanded, var_types, ctx);
            let target_ty = ctx.infer_type(target);

            if let Ok(target_smt) = target_smt_res {
                let mut accumulated_negations: Vec<String> = path_conditions.to_vec();
                for arm in arms {
                    let mut arm_subs = subs.clone();
                    let mut arm_var_types = var_types.clone();
                    let mut arm_ctx = ctx.clone();

                    // 调用统一的模式条件与绑定生成器计算当前臂匹配条件、否定条件及载荷绑定
                    let (match_cond_opt, neg_cond_opt) = pattern_condition_smt_with_ctx(
                        &arm.pattern,
                        &target_smt,
                        target_ty.as_ref(),
                        ctx,
                    )?;
                    let (_, pat_bindings) = pattern_condition_and_bindings(
                        &arm.pattern,
                        &target_smt,
                        target_ty.as_ref(),
                        ctx,
                    )?;

                    if is_option_none_ident_pattern(&arm.pattern, target_ty.as_ref(), ctx) {
                        // Built-in Option `None` unit pattern — do not bind `None` as a variable.
                    } else if let Pattern::Ident(ref id) = arm.pattern {
                        arm_subs.insert(id.clone(), target_expanded.clone());
                        let is_dec = ctx.is_decimal(target);
                        arm_ctx.local_decimals.insert(id.clone(), is_dec);
                        arm_ctx.local_dt_records.remove(id);
                        arm_ctx.local_smt_bindings.remove(id);
                        if let Some(ref mut env) = arm_ctx.type_env {
                            env.push_scope();
                            if let Some(ref ty) = target_ty {
                                env.insert(id.clone(), ty.clone());
                                arm_var_types.insert(id.clone(), axiom_type_to_smt_sort(ty));
                            }
                        }
                    } else if !pat_bindings.is_empty() {
                        remove_pattern_bindings(&arm.pattern, &mut arm_subs);
                        if let Some(ref mut env) = arm_ctx.type_env {
                            env.push_scope();
                        }
                        let bind_id = ctx.next_call_id();
                        for (seq, (var_name, acc_smt, field_ty)) in
                            pat_bindings.into_iter().enumerate()
                        {
                            // Hygienic fresh symbol avoids variable capture when an arm body
                            // binds `let d = x;` and later shadows `x` with `let x = ...;` or
                            // a nested `match` pattern binding.
                            let fresh = arm_ctx.alloc_fresh_id(&var_name, bind_id, seq + 1);
                            let sort = axiom_type_to_smt_sort(&field_ty);
                            let is_dec = field_ty == Type::Decimal;
                            arm_var_types.insert(fresh.clone(), sort.clone());
                            arm_var_types.insert(var_name.clone(), sort);
                            arm_ctx.local_decimals.insert(fresh.clone(), is_dec);
                            arm_ctx.local_decimals.insert(var_name.clone(), is_dec);
                            arm_ctx.local_records.remove(&var_name);
                            arm_ctx.local_dt_records.remove(&var_name);
                            arm_ctx.local_smt_bindings.remove(&var_name);
                            arm_ctx
                                .local_smt_bindings
                                .insert(fresh.clone(), acc_smt.clone());
                            if let Type::Custom(ref rec_name) = field_ty {
                                if ctx.record_dts.contains(rec_name) {
                                    arm_ctx
                                        .local_dt_records
                                        .insert(fresh.clone(), (acc_smt, rec_name.clone()));
                                }
                            }
                            arm_subs.insert(var_name.clone(), Expr::Ident(fresh.clone()));
                            if let Some(ref mut env) = arm_ctx.type_env {
                                env.insert(fresh, field_ty.clone());
                                env.insert(var_name, field_ty);
                            }
                        }
                    }

                    // 当前臂内部生效路径条件 = 之前所有臂的未匹配条件 + 当前臂的匹配条件
                    let mut arm_paths = accumulated_negations.clone();
                    if let Some(mc) = match_cond_opt {
                        arm_paths.push(mc);
                    }

                    let is_catch_all = is_catch_all_pattern(&arm.pattern, target_ty.as_ref(), ctx);

                    // 递归分析当前臂 body
                    collect_safety_obligations_recursive(
                        &arm.body,
                        &arm_var_types,
                        &mut arm_subs,
                        &arm_paths,
                        obligations,
                        &arm_ctx,
                        depth,
                    )?;

                    // [Spec 1, P0] 遇到首个 catch-all 分支，后续所有分支在物理上均为不可达死代码，立即终止分析
                    if is_catch_all {
                        break;
                    }

                    // 将当前臂的否定条件累积到后续分支的路径前提中
                    if let Some(nc) = neg_cond_opt {
                        accumulated_negations.push(nc);
                    }
                }
            } else {
                for arm in arms {
                    let mut arm_subs = subs.clone();
                    let mut arm_var_types = var_types.clone();
                    let mut arm_ctx = ctx.clone();
                    if is_option_none_ident_pattern(&arm.pattern, target_ty.as_ref(), ctx) {
                        // Built-in Option `None` unit pattern — do not bind `None` as a variable.
                    } else if let Pattern::Ident(ref id) = arm.pattern {
                        if is_record_expr(target, ctx) {
                            arm_subs.insert(id.clone(), target_expanded.clone());
                        } else {
                            arm_subs.remove(id);
                        }
                        let is_dec = ctx.is_decimal(target);
                        arm_ctx.local_decimals.insert(id.clone(), is_dec);
                        arm_ctx.local_dt_records.remove(id);
                        arm_ctx.local_smt_bindings.remove(id);
                        if let Some(ref mut env) = arm_ctx.type_env {
                            env.push_scope();
                            if let Some(ref ty) = target_ty {
                                env.insert(id.clone(), ty.clone());
                                arm_var_types.insert(id.clone(), axiom_type_to_smt_sort(ty));
                            }
                        }
                    } else if matches!(arm.pattern, Pattern::Variant { .. }) {
                        remove_pattern_bindings(&arm.pattern, &mut arm_subs);
                        remove_pattern_smt_bindings(&arm.pattern, &mut arm_ctx.local_smt_bindings);
                        remove_pattern_dt_bindings(&arm.pattern, &mut arm_ctx.local_dt_records);
                    }
                    let is_catch_all = is_catch_all_pattern(&arm.pattern, target_ty.as_ref(), ctx);
                    collect_safety_obligations_recursive(
                        &arm.body,
                        &arm_var_types,
                        &mut arm_subs,
                        path_conditions,
                        obligations,
                        &arm_ctx,
                        depth,
                    )?;
                    if is_catch_all {
                        break;
                    }
                }
            }
        }
        Expr::Call { callee, args } => {
            if let Some((enum_name, variant_def)) = is_enum_variant_callee(callee, ctx) {
                if args.len() != variant_def.fields.len() {
                    return Err(format!(
                        "enum constructor `{enum_name}.{}` expects {} argument(s), got {}",
                        variant_def.name,
                        variant_def.fields.len(),
                        args.len()
                    ));
                }
                for arg in args {
                    collect_safety_obligations_recursive(
                        arg,
                        var_types,
                        subs,
                        path_conditions,
                        obligations,
                        ctx,
                        depth,
                    )?;
                }
                return Ok(());
            }
            if let Some((kind, variant)) = is_builtin_option_result_callee(callee, ctx) {
                if args.len() != 1 {
                    return Err(format!(
                        "{kind}.{variant} constructor expects 1 argument, got {}",
                        args.len()
                    ));
                }
                collect_safety_obligations_recursive(
                    &args[0],
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
                return Ok(());
            }
            if let Some(list_op) = as_builtin_list_op(callee, args, ctx) {
                match list_op {
                    BuiltinListOp::Len(xs) => {
                        collect_safety_obligations_recursive(
                            xs,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth,
                        )?;
                    }
                    BuiltinListOp::Push(xs, val) => {
                        collect_safety_obligations_recursive(
                            xs,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth,
                        )?;
                        collect_safety_obligations_recursive(
                            val,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth,
                        )?;
                        let xs_expanded =
                            inline_calls(&substitute_expr_with_subs(xs, subs), ctx, depth)?;
                        let xs_ty = ctx.infer_type(xs);
                        let val_ty = ctx.infer_type(val);
                        let elem_ty =
                            resolve_concrete_list_elem_ty(None, xs_ty.as_ref(), val_ty.as_ref())
                                .ok_or_else(|| {
                                    "cannot determine concrete element type for list push in SMT"
                                        .to_string()
                                })?;
                        let list_ty = Type::make_list(elem_ty.clone());
                        let xs_smt = expr_to_smt_with_expected(
                            &xs_expanded,
                            var_types,
                            ctx,
                            Some(&list_ty),
                        )?;
                        emit_safety_obligation(
                            format!("(<= (+ (seq.len {xs_smt}) 1) 9223372036854775807)"),
                            ObligationKind::Overflow,
                            "list push does not overflow maximum length (len + 1 <= I64_MAX)",
                            path_conditions,
                            obligations,
                        );
                        if !matches!(val, Expr::RecordInit { .. } | Expr::RecordUpdate { .. }) {
                            if let Some(module) = ctx.module {
                                let val_expanded = substitute_expr_with_subs(val, subs);
                                for (rec_name, inv_expr) in module
                                    .expand_record_invariants_for_expr(&val_expanded, &elem_ty)
                                {
                                    let inlined_inv = inline_calls(&inv_expr, ctx, depth + 1)?;
                                    let inv_smt = expr_to_smt(&inlined_inv, var_types, ctx)?;
                                    emit_safety_obligation(
                                        inv_smt,
                                        ObligationKind::TypeInvariant(rec_name.clone()),
                                        format!(
                                            "pushed element record `{rec_name}` invariant holds"
                                        ),
                                        path_conditions,
                                        obligations,
                                    );
                                }
                            }
                        }
                    }
                    BuiltinListOp::Concat(xs, ys) => {
                        collect_safety_obligations_recursive(
                            xs,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth,
                        )?;
                        collect_safety_obligations_recursive(
                            ys,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth,
                        )?;
                        let xs_expanded =
                            inline_calls(&substitute_expr_with_subs(xs, subs), ctx, depth)?;
                        let ys_expanded =
                            inline_calls(&substitute_expr_with_subs(ys, subs), ctx, depth)?;
                        let xs_ty = ctx.infer_type(xs);
                        let ys_ty = ctx.infer_type(ys);
                        let elem_ty = resolve_concrete_list_elem_ty(
                            None,
                            xs_ty.as_ref(),
                            ys_ty.as_ref().and_then(Type::as_list_inner).as_ref(),
                        )
                        .ok_or_else(|| {
                            "cannot determine concrete element type for list concat in SMT"
                                .to_string()
                        })?;
                        let list_ty = Type::make_list(elem_ty);
                        let xs_smt = expr_to_smt_with_expected(
                            &xs_expanded,
                            var_types,
                            ctx,
                            Some(&list_ty),
                        )?;
                        let ys_smt = expr_to_smt_with_expected(
                            &ys_expanded,
                            var_types,
                            ctx,
                            Some(&list_ty),
                        )?;
                        emit_safety_obligation(
                            format!(
                                "(<= (+ (seq.len {xs_smt}) (seq.len {ys_smt})) 9223372036854775807)"
                            ),
                            ObligationKind::Overflow,
                            "list concat does not overflow maximum length (len(a) + len(b) <= I64_MAX)",
                            path_conditions,
                            obligations,
                        );
                    }
                }
                return Ok(());
            }
            if let Some((a, b, c)) = as_builtin_mul_div_floor(callee, args, ctx) {
                collect_safety_obligations_recursive(
                    a,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
                collect_safety_obligations_recursive(
                    b,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
                collect_safety_obligations_recursive(
                    c,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
                let a_expanded = inline_calls(&substitute_expr_with_subs(a, subs), ctx, depth)?;
                let b_expanded = inline_calls(&substitute_expr_with_subs(b, subs), ctx, depth)?;
                let c_expanded = inline_calls(&substitute_expr_with_subs(c, subs), ctx, depth)?;
                let a_ty = ctx.infer_type(a);
                let a_smt = match a_ty {
                    Some(Type::Decimal) => {
                        expr_to_smt_with_decimal_hint(&a_expanded, var_types, ctx)?
                    }
                    _ => expr_to_smt_with_expected(&a_expanded, var_types, ctx, a_ty.as_ref())?,
                };
                let b_smt =
                    expr_to_smt_with_expected(&b_expanded, var_types, ctx, Some(&Type::Int))?;
                let c_smt =
                    expr_to_smt_with_expected(&c_expanded, var_types, ctx, Some(&Type::Int))?;
                emit_safety_obligation(
                    format!("(> {c_smt} 0)"),
                    ObligationKind::DivByZero,
                    "mul_div_floor divisor must be strictly positive",
                    path_conditions,
                    obligations,
                );
                let mut q_path = path_conditions.to_vec();
                q_path.push(format!("(> {c_smt} 0)"));
                let q_smt = format!("(div (* {a_smt} {b_smt}) {c_smt})");
                emit_safety_obligation(
                    format!(
                        "(and (>= {q_smt} (- 9223372036854775808)) (<= {q_smt} 9223372036854775807))"
                    ),
                    ObligationKind::Overflow,
                    "mul_div_floor result fits in signed 64-bit integer range",
                    &q_path,
                    obligations,
                );
                return Ok(());
            }
            collect_safety_obligations_recursive(
                callee,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            for arg in args {
                collect_safety_obligations_recursive(
                    arg,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
            }

            if let Expr::Ident(ref fn_name) = **callee {
                if let Some(target_func) = ctx.functions.get(fn_name) {
                    if !target_func.effects.is_empty() {
                        return Err(format!(
                            "cannot verify function calling effectful `{fn_name}`"
                        ));
                    }
                    let call_id = ctx.next_call_id();
                    let mut seq = 0usize;
                    let mut param_subs = HashMap::new();
                    let mut callee_path_conditions = path_conditions.to_vec();
                    let mut call_ctx = ctx.clone();
                    let mut call_var_types = var_types.clone();
                    if let Some(ref mut env) = call_ctx.type_env {
                        env.push_scope();
                    }
                    for (param, arg) in target_func.params.iter().zip(args) {
                        let arg_expanded = substitute_expr_with_subs(arg, subs);
                        if let Some(module) = ctx.module {
                            for (rec_name, inv_expr) in
                                module.expand_record_invariants_for_expr(&arg_expanded, &param.ty)
                            {
                                let inlined_inv = inline_calls(&inv_expr, ctx, depth + 1)?;
                                collect_safety_obligations_recursive(
                                    &inlined_inv,
                                    var_types,
                                    subs,
                                    path_conditions,
                                    obligations,
                                    ctx,
                                    depth + 1,
                                )?;
                                let inv_smt = expr_to_smt(&inlined_inv, var_types, ctx)?;
                                emit_safety_obligation(
                                    inv_smt.clone(),
                                    ObligationKind::TypeInvariant(rec_name.clone()),
                                    format!(
                                        "callee `{fn_name}` parameter `{}` invariant for `{rec_name}` satisfied",
                                        param.name
                                    ),
                                    path_conditions,
                                    obligations,
                                );
                                callee_path_conditions.push(inv_smt);
                            }
                        }
                        if let Some(enum_key) = ctx.smt_enum_key_for_type(&param.ty) {
                            let inlined_arg = inline_calls(&arg_expanded, ctx, depth + 1)?;
                            let arg_smt = expr_to_smt_with_expected(
                                &inlined_arg,
                                var_types,
                                ctx,
                                Some(&param.ty),
                            )?;
                            for (kind, clause) in enum_payload_obligations(&arg_smt, &enum_key, ctx)
                            {
                                let desc = match &kind {
                                    ObligationKind::TypeInvariant(rec_name) => format!(
                                        "callee `{fn_name}` parameter `{}` payload record `{rec_name}` invariant satisfied",
                                        param.name
                                    ),
                                    _ => format!(
                                        "callee `{fn_name}` parameter `{}` payload fits in signed 64-bit integer range",
                                        param.name
                                    ),
                                };
                                emit_safety_obligation(
                                    clause.clone(),
                                    kind,
                                    desc,
                                    path_conditions,
                                    obligations,
                                );
                                callee_path_conditions.push(clause);
                            }
                            if param.ty.smt_monomorphized_sort_name().is_some() {
                                seq += 1;
                                let fresh_arg = ctx.alloc_fresh_id(&param.name, call_id, seq);
                                call_ctx
                                    .local_smt_bindings
                                    .insert(fresh_arg.clone(), arg_smt);
                                call_ctx
                                    .inlined_param_types
                                    .borrow_mut()
                                    .insert(fresh_arg.clone(), param.ty.clone());
                                call_var_types.insert(fresh_arg.clone(), enum_key);
                                if let Some(ref mut env) = call_ctx.type_env {
                                    env.insert(fresh_arg.clone(), param.ty.clone());
                                }
                                param_subs.insert(param.name.clone(), Expr::Ident(fresh_arg));
                            } else {
                                param_subs.insert(param.name.clone(), arg_expanded);
                            }
                        } else if let Some(elem_ty) = param.ty.as_list_inner() {
                            let inlined_arg = inline_calls(&arg_expanded, ctx, depth + 1)?;
                            let arg_smt = expr_to_smt_with_expected(
                                &inlined_arg,
                                var_types,
                                ctx,
                                Some(&param.ty),
                            )?;
                            for (kind, clause) in list_payload_obligations(&arg_smt, &elem_ty, ctx)
                            {
                                let desc = match &kind {
                                    ObligationKind::TypeInvariant(rec_name) => format!(
                                        "callee `{fn_name}` parameter `{}` list element record `{rec_name}` invariant satisfied",
                                        param.name
                                    ),
                                    _ => format!(
                                        "callee `{fn_name}` parameter `{}` list bounds/elements fit in signed 64-bit integer range",
                                        param.name
                                    ),
                                };
                                emit_safety_obligation(
                                    clause.clone(),
                                    kind,
                                    desc,
                                    path_conditions,
                                    obligations,
                                );
                                callee_path_conditions.push(clause);
                            }
                            seq += 1;
                            let fresh_arg = ctx.alloc_fresh_id(&param.name, call_id, seq);
                            call_ctx
                                .local_smt_bindings
                                .insert(fresh_arg.clone(), arg_smt);
                            call_ctx
                                .inlined_param_types
                                .borrow_mut()
                                .insert(fresh_arg.clone(), param.ty.clone());
                            call_var_types
                                .insert(fresh_arg.clone(), axiom_type_to_smt_sort(&param.ty));
                            if let Some(ref mut env) = call_ctx.type_env {
                                env.insert(fresh_arg.clone(), param.ty.clone());
                            }
                            param_subs.insert(param.name.clone(), Expr::Ident(fresh_arg));
                        } else {
                            param_subs.insert(param.name.clone(), arg_expanded);
                        }
                    }
                    if !target_func.requires.is_empty() {
                        for req in &target_func.requires {
                            let substituted_req = substitute_expr(req, &param_subs);
                            let fully_expanded_req =
                                substitute_expr_with_subs(&substituted_req, subs);
                            collect_safety_obligations_recursive(
                                &fully_expanded_req,
                                &call_var_types,
                                subs,
                                path_conditions,
                                obligations,
                                &call_ctx,
                                depth + 1,
                            )?;
                            let inlined_req = inline_calls(&fully_expanded_req, &call_ctx, 0)?;
                            let req_smt = expr_to_smt(&inlined_req, &call_var_types, &call_ctx)?;
                            emit_safety_obligation(
                                req_smt.clone(),
                                ObligationKind::RequiresWellFormedness,
                                format!("callee `{fn_name}` precondition satisfied"),
                                path_conditions,
                                obligations,
                            );
                            callee_path_conditions.push(req_smt);
                        }
                    }

                    let instantiated_body = instantiate_callee_body(
                        target_func,
                        &param_subs,
                        call_id,
                        &mut seq,
                        &call_ctx,
                    );
                    collect_safety_obligations_recursive(
                        &instantiated_body,
                        &call_var_types,
                        &mut HashMap::new(),
                        &callee_path_conditions,
                        obligations,
                        &call_ctx,
                        depth + 1,
                    )?;
                }
            }
        }
        Expr::FieldAccess { target, .. } => {
            if resolve_enum_unit_variant(expr, ctx).is_some()
                || is_builtin_option_none_expr(expr, ctx)
            {
                return Ok(());
            }
            if is_enum_payload_variant_missing_args(expr, ctx) {
                return Err(
                    "enum payload variant requires constructor arguments in safety verification"
                        .into(),
                );
            }
            collect_safety_obligations_recursive(
                target,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
        }
        Expr::RecordInit { ty_name, fields } => {
            for (_, val) in fields {
                collect_safety_obligations_recursive(
                    val,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
            }
            if let (Some(target_rec_name), Some(module)) = (ty_name, ctx.module) {
                let expanded_expr = substitute_expr_with_subs(expr, subs);
                let invs = module.expand_record_invariants_for_expr(
                    &expanded_expr,
                    &Type::Custom(target_rec_name.clone()),
                );
                for (rec_name, inv_expr) in invs {
                    let inlined_inv = inline_calls(&inv_expr, ctx, depth + 1)?;
                    collect_safety_obligations_recursive(
                        &inlined_inv,
                        var_types,
                        subs,
                        path_conditions,
                        obligations,
                        ctx,
                        depth + 1,
                    )?;
                    let inv_smt = expr_to_smt(&inlined_inv, var_types, ctx)?;
                    emit_safety_obligation(
                        inv_smt,
                        ObligationKind::TypeInvariant(rec_name.clone()),
                        format!("record `{rec_name}` invariant holds at construction"),
                        path_conditions,
                        obligations,
                    );
                }
            }
        }
        Expr::RecordUpdate { base, updates, .. } => {
            collect_safety_obligations_recursive(
                base,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            for (_, val) in updates {
                collect_safety_obligations_recursive(
                    val,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
            }
            if let Some(module) = ctx.module {
                let expanded_expr = substitute_expr_with_subs(expr, subs);
                let inferred_ty = ctx
                    .infer_type(expr)
                    .or_else(|| ctx.infer_type(base))
                    .or_else(|| ctx.infer_type(&expanded_expr));
                if let Some(Type::Custom(target_rec_name)) = inferred_ty {
                    let invs = module.expand_record_invariants_for_expr(
                        &expanded_expr,
                        &Type::Custom(target_rec_name),
                    );
                    for (rec_name, inv_expr) in invs {
                        let inlined_inv = inline_calls(&inv_expr, ctx, depth + 1)?;
                        collect_safety_obligations_recursive(
                            &inlined_inv,
                            var_types,
                            subs,
                            path_conditions,
                            obligations,
                            ctx,
                            depth + 1,
                        )?;
                        let inv_smt = expr_to_smt(&inlined_inv, var_types, ctx)?;
                        emit_safety_obligation(
                            inv_smt,
                            ObligationKind::TypeInvariant(rec_name.clone()),
                            format!("record `{rec_name}` invariant holds after update"),
                            path_conditions,
                            obligations,
                        );
                    }
                }
            }
        }
        Expr::Raw(_) => {
            return Err("Expr::Raw is forbidden in formal safety verification".into());
        }
        Expr::ListLit(elems) => {
            for elem in elems {
                collect_safety_obligations_recursive(
                    elem,
                    var_types,
                    subs,
                    path_conditions,
                    obligations,
                    ctx,
                    depth,
                )?;
                if !matches!(elem, Expr::RecordInit { .. } | Expr::RecordUpdate { .. }) {
                    if let (Some(module), Some(elem_ty)) = (ctx.module, ctx.infer_type(elem)) {
                        if !type_contains_wildcard(&elem_ty) {
                            let elem_expanded = substitute_expr_with_subs(elem, subs);
                            for (rec_name, inv_expr) in
                                module.expand_record_invariants_for_expr(&elem_expanded, &elem_ty)
                            {
                                let inlined_inv = inline_calls(&inv_expr, ctx, depth + 1)?;
                                let inv_smt = expr_to_smt(&inlined_inv, var_types, ctx)?;
                                emit_safety_obligation(
                                    inv_smt,
                                    ObligationKind::TypeInvariant(rec_name.clone()),
                                    format!("list element record `{rec_name}` invariant holds"),
                                    path_conditions,
                                    obligations,
                                );
                            }
                        }
                    }
                }
            }
        }
        Expr::Index { target, index } => {
            collect_safety_obligations_recursive(
                target,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            collect_safety_obligations_recursive(
                index,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            let target_expanded =
                inline_calls(&substitute_expr_with_subs(target, subs), ctx, depth)?;
            let idx_expanded = inline_calls(&substitute_expr_with_subs(index, subs), ctx, depth)?;
            let target_ty = ctx.infer_type(target);
            let target_smt =
                expr_to_smt_with_expected(&target_expanded, var_types, ctx, target_ty.as_ref())?;
            let idx_smt = expr_to_smt(&idx_expanded, var_types, ctx)?;
            emit_safety_obligation(
                format!("(and (<= 0 {idx_smt}) (< {idx_smt} (seq.len {target_smt})))"),
                ObligationKind::IndexOutOfBounds,
                "list index is within bounds (0 <= index < len(list))",
                path_conditions,
                obligations,
            );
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
            collect_safety_obligations_recursive(
                start,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            collect_safety_obligations_recursive(
                end,
                var_types,
                subs,
                path_conditions,
                obligations,
                ctx,
                depth,
            )?;
            let start_expanded = inline_calls(&substitute_expr_with_subs(start, subs), ctx, depth)?;
            let end_expanded = inline_calls(&substitute_expr_with_subs(end, subs), ctx, depth)?;
            let start_smt = expr_to_smt(&start_expanded, var_types, ctx)?;
            let end_smt = expr_to_smt(&end_expanded, var_types, ctx)?;

            let mut inner_subs = subs.clone();
            inner_subs.remove(var);
            let mut inner_var_types = var_types.clone();
            inner_var_types.insert(var.clone(), "Int".into());
            let mut inner_ctx = ctx.clone();
            inner_ctx.local_decimals.insert(var.clone(), false);
            inner_ctx.local_records.remove(var);
            inner_ctx.local_dt_records.remove(var);
            inner_ctx.local_smt_bindings.remove(var);
            if let Some(ref mut env) = inner_ctx.type_env {
                env.push_scope();
                env.insert(var.clone(), Type::Int);
            }
            let inner_paths = vec![format!("(and (<= {start_smt} {var}) (< {var} {end_smt}))")];
            let mut inner_obs = Vec::new();
            collect_safety_obligations_recursive(
                body,
                &inner_var_types,
                &mut inner_subs,
                &inner_paths,
                &mut inner_obs,
                &inner_ctx,
                depth,
            )?;
            for inner_ob in inner_obs {
                emit_safety_obligation(
                    format!("(forall (({var} Int)) {})", inner_ob.smt_expr),
                    inner_ob.kind,
                    inner_ob.description,
                    path_conditions,
                    obligations,
                );
            }
        }
        Expr::Literal(_) | Expr::Ident(_) | Expr::Hole(_) => {}
    }
    Ok(())
}
