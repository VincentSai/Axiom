//! Mutation-based contract falsification to detect overly weak `ensures` clauses.

use std::collections::HashSet;

use axiom_ast::{
    expr_contains_hole, BinaryOperator, Expr, FunctionDecl, Literal, MatchArm, Module, Pattern,
    Type, TypeDef, TypeEnv, UnaryOperator, DECIMAL_SCALE,
};
use serde::{Deserialize, Serialize};

use crate::z3_solver::{SealedSolverBinary, Z3PersistentWorker};
use crate::SmtResult;

/// Default maximum number of deterministic AST mutants evaluated per function.
pub const DEFAULT_MAX_MUTANTS: usize = 10;

/// Overall outcome of contract strength (mutation) checking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FalsificationStatus {
    Strong,
    WeakContract,
    Skipped,
}

/// A mutated function body that still satisfied the function's contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurvivingMutant {
    pub mutation: String,
    pub mutated_expr: String,
    pub proof_level: String,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// Report summarizing contract mutation testing for a single function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FalsificationReport {
    pub status: FalsificationStatus,
    pub mutants_tested: usize,
    pub mutants_killed: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mutants_equivalent: usize,
    #[serde(default)]
    pub mutants_total_generated: usize,
    pub surviving_mutants: Vec<SurvivingMutant>,
    pub summary: String,
}

struct Mutant {
    mutation: String,
    body: Expr,
}

/// Runs deterministic AST mutations against `func.body` using `DEFAULT_MAX_MUTANTS`
/// and re-verifies each mutant against `func`'s contracts to detect overly weak `ensures` specifications.
pub fn check_contract_strength(func: &FunctionDecl, module: &Module) -> FalsificationReport {
    check_contract_strength_with_limit(func, module, DEFAULT_MAX_MUTANTS)
}

/// Runs deterministic AST mutations against `func.body` with a configurable mutant budget
/// and re-verifies each mutant against `func`'s contracts.
pub fn check_contract_strength_with_limit(
    func: &FunctionDecl,
    module: &Module,
    max_mutants: usize,
) -> FalsificationReport {
    check_contract_strength_impl(
        func,
        module,
        max_mutants,
        &axiom_ast::capability::ModuleCapabilityMap::from_module(module),
        None,
    )
}

pub(crate) fn check_contract_strength_with_solver(
    func: &FunctionDecl,
    module: &Module,
    max_mutants: usize,
    cap_map: &axiom_ast::capability::ModuleCapabilityMap,
    sealed_solver: &SealedSolverBinary,
    worker: &mut Z3PersistentWorker,
) -> FalsificationReport {
    check_contract_strength_impl(
        func,
        module,
        max_mutants,
        cap_map,
        Some((sealed_solver, worker)),
    )
}

pub(crate) fn check_contract_strength_impl(
    func: &FunctionDecl,
    module: &Module,
    max_mutants: usize,
    cap_map: &axiom_ast::capability::ModuleCapabilityMap,
    mut solver: Option<(&SealedSolverBinary, &mut Z3PersistentWorker)>,
) -> FalsificationReport {
    let has_return_invariant = crate::smtlib2::return_type_invariant_record_name(func, module)
        .is_some()
        || module.type_has_record_invariants(&func.return_type);
    if func.ensures.is_empty() && !has_return_invariant {
        return skipped_report("function has no ensures contracts");
    }
    if !func.effects.is_empty() {
        return skipped_report("function has side effects");
    }
    if func.contains_raw() || expr_contains_hole(&func.body) {
        return skipped_report("function contains Expr::Raw or unresolved hole");
    }

    if let Some(summary) = cap_map.get(&func.name) {
        if summary.transitive_float_tainted {
            return skipped_report(
                "floating-point arithmetic is excluded from sound formal verification",
            );
        }
        if summary.transitive_has_unknown_external_callees {
            return skipped_report("function calls unknown external functions");
        }
    }

    let (mutants, mutants_total_generated) = generate_mutants(func, module, max_mutants);
    if mutants.is_empty() {
        return skipped_report("no applicable mutations for function body");
    }

    let mut mutants_tested = 0usize;
    let mut mutants_killed = 0usize;
    let mut mutants_equivalent = 0usize;
    let mut surviving_mutants = Vec::new();

    for mutant in mutants {
        let mut mutated_func = func.clone();
        mutated_func.body = mutant.body;

        let mut mutated_module = module.clone();
        if let Some(slot) = mutated_module
            .functions
            .iter_mut()
            .find(|f| f.name == func.name)
        {
            *slot = mutated_func.clone();
        } else {
            mutated_module.functions.push(mutated_func.clone());
        }

        let mutated_expr = format_expr_compact(&mutated_func.body);

        let verify_res = match solver.as_mut() {
            Some((sealed, worker)) => {
                crate::obligations::verify_function_with_obligations_using_solver(
                    &mutated_func,
                    &mutated_module,
                    sealed,
                    worker,
                    &axiom_ast::capability::ModuleCapabilityMap::from_module(&mutated_module),
                    false,
                    None,
                )
                .0
            }
            None => {
                crate::obligations::verify_function_with_obligations(&mutated_func, &mutated_module)
                    .0
            }
        };

        match verify_res {
            SmtResult::Proved { .. } => {
                if is_mutant_semantically_equivalent(
                    func,
                    &mutated_func,
                    module,
                    solver
                        .as_mut()
                        .map(|(sealed, worker)| (*sealed, &mut **worker)),
                ) {
                    mutants_equivalent += 1;
                    continue;
                }
                mutants_tested += 1;
                surviving_mutants.push(SurvivingMutant {
                    mutation: mutant.mutation,
                    mutated_expr,
                    proof_level: "Proved".into(),
                });
            }
            SmtResult::Sampled { .. } => {
                mutants_tested += 1;
                surviving_mutants.push(SurvivingMutant {
                    mutation: mutant.mutation,
                    mutated_expr,
                    proof_level: "Sampled".into(),
                });
            }
            SmtResult::CounterExample(_) => {
                mutants_tested += 1;
                mutants_killed += 1;
            }
            SmtResult::Skipped(_) | SmtResult::Unknown(_) | SmtResult::VacuousContract { .. } => {
                // Do not falsely count inconclusive mutants as killed or surviving.
            }
        }
    }

    if mutants_tested == 0 {
        let reason = if mutants_equivalent > 0 {
            format!(
                "all {mutants_equivalent} generated mutant(s) were mathematically equivalent to original"
            )
        } else {
            "all generated mutants were skipped or inconclusive".to_string()
        };
        let mut rep = skipped_report(reason);
        rep.mutants_equivalent = mutants_equivalent;
        rep.mutants_total_generated = mutants_total_generated;
        return rep;
    }

    let trunc_note = if mutants_total_generated > mutants_tested + mutants_equivalent {
        format!(" (truncated from {mutants_total_generated} generated)")
    } else {
        String::new()
    };
    let equiv_note = if mutants_equivalent > 0 {
        format!(", {mutants_equivalent} equivalent skipped")
    } else {
        String::new()
    };

    if surviving_mutants.is_empty() {
        FalsificationReport {
            status: FalsificationStatus::Strong,
            mutants_tested,
            mutants_killed,
            mutants_equivalent,
            mutants_total_generated,
            surviving_mutants,
            summary: format!(
                "all {mutants_killed}/{mutants_tested} mutant(s) killed{equiv_note}{trunc_note}"
            ),
        }
    } else {
        let survived = surviving_mutants.len();
        FalsificationReport {
            status: FalsificationStatus::WeakContract,
            mutants_tested,
            mutants_killed,
            mutants_equivalent,
            mutants_total_generated,
            surviving_mutants,
            summary: format!(
                "{survived}/{mutants_tested} mutant(s) survived ({mutants_killed} killed){equiv_note}; ensures contract may be too weak{trunc_note}"
            ),
        }
    }
}

fn is_mutant_semantically_equivalent(
    orig_func: &FunctionDecl,
    mutated_func: &FunctionDecl,
    module: &Module,
    solver: Option<(&SealedSolverBinary, &mut Z3PersistentWorker)>,
) -> bool {
    let Ok(eq_query) =
        crate::smtlib2::generate_equivalence_smtlib2_with_module(orig_func, mutated_func, module)
    else {
        return false;
    };

    let result = match solver {
        Some((_, worker)) => worker.run_query(&eq_query),
        None => {
            let Some(z3_path) = crate::z3_solver::find_z3_executable() else {
                return false;
            };
            let Ok(sealed) = SealedSolverBinary::seal_from_path(&z3_path) else {
                return false;
            };
            let res = crate::z3_solver::run_z3_query(&sealed.sealed_path, &eq_query);
            if !sealed.verify_post_integrity() {
                return false;
            }
            res
        }
    };

    matches!(result, Ok(crate::z3_solver::Z3Result::Unsat))
}

fn skipped_report(reason: impl Into<String>) -> FalsificationReport {
    FalsificationReport {
        status: FalsificationStatus::Skipped,
        mutants_tested: 0,
        mutants_killed: 0,
        mutants_equivalent: 0,
        mutants_total_generated: 0,
        surviving_mutants: Vec::new(),
        summary: reason.into(),
    }
}

fn is_high_priority_mutant(mutation: &str) -> bool {
    mutation == "swap if/else branches"
        || mutation == "drop logical negation (!)"
        || (mutation.starts_with("condition: ")
            && (mutation.contains("comparison flip")
                || mutation.contains("logical flip")
                || mutation.contains("drop logical negation")))
}

fn generate_mutants(
    func: &FunctionDecl,
    module: &Module,
    max_mutants: usize,
) -> (Vec<Mutant>, usize) {
    let original_rendered = format_expr_compact(&func.body);
    let mut seen = HashSet::new();
    seen.insert(original_rendered.clone());

    let mut out = Vec::new();
    let mut push = |mutation: String, body: Expr| {
        let rendered = format_expr_compact(&body);
        if seen.insert(rendered) {
            out.push(Mutant { mutation, body });
        }
    };

    // 1. Top-level constant zero / false / None / [] / unit-enum replacement
    if func.return_type.as_option_inner().is_some() {
        let none_expr = Expr::Ident("None".into());
        if format_expr_compact(&none_expr) != original_rendered {
            push("constant None replacement".into(), none_expr);
        }
    }
    if func.return_type.as_list_inner().is_some() {
        let empty_list = Expr::ListLit(vec![]);
        if format_expr_compact(&empty_list) != original_rendered {
            push("constant empty list replacement".into(), empty_list);
        }
    }
    match &func.return_type {
        Type::Int => {
            push(
                "constant zero replacement".into(),
                Expr::Literal(Literal::Int(0)),
            );
        }
        Type::Decimal => {
            push(
                "constant zero replacement".into(),
                Expr::Literal(Literal::Decimal(0)),
            );
        }
        Type::Bool => {
            push(
                "constant false replacement".into(),
                Expr::Literal(Literal::Bool(false)),
            );
        }
        Type::Custom(enum_name) => {
            if let Some(variants) = module.types.iter().find_map(|def| match def {
                TypeDef::Enum { name, variants } if name == enum_name => Some(variants),
                _ => None,
            }) {
                // Seed up to 2 top-level unit-variant replacements so weak whole-body contracts are caught
                // while leaving mutant budget for per-arm structural mutations.
                let mut added = 0usize;
                for v in variants {
                    if !v.fields.is_empty() {
                        continue;
                    }
                    let candidate = Expr::FieldAccess {
                        target: Box::new(Expr::Ident(enum_name.clone())),
                        field: v.name.clone(),
                    };
                    if format_expr_compact(&candidate) == original_rendered {
                        continue;
                    }
                    push(
                        format!("constant enum replacement -> {enum_name}.{}", v.name),
                        candidate,
                    );
                    added += 1;
                    if added >= 2 {
                        break;
                    }
                }
            }
        }
        _ => {}
    }

    // 2. Top-level numeric / bool negation
    match func.return_type {
        Type::Int | Type::Decimal => {
            let negated = match &func.body {
                Expr::UnaryOp {
                    op: UnaryOperator::Negate,
                    operand,
                } => (**operand).clone(),
                other => Expr::UnaryOp {
                    op: UnaryOperator::Negate,
                    operand: Box::new(other.clone()),
                },
            };
            push("numeric negation".into(), negated);
        }
        Type::Bool => {
            let (label, inverted) = match &func.body {
                Expr::UnaryOp {
                    op: UnaryOperator::Not,
                    operand,
                } => ("drop logical negation (!)", (**operand).clone()),
                other => (
                    "boolean negation",
                    Expr::UnaryOp {
                        op: UnaryOperator::Not,
                        operand: Box::new(other.clone()),
                    },
                ),
            };
            push(label.into(), inverted);
        }
        _ => {}
    }

    // 3. Deterministic structural AST mutators (op flips, comparison flips, condition flips,
    // literal +/- 1, record field/update mutations, and call argument mutations)
    let mut env = TypeEnv::new(module, Some(func));
    let mut structural = Vec::new();
    collect_structural_mutants(&func.body, &mut env, &mut |mutation, body| {
        structural.push((mutation, body));
    });
    // Prioritize high-signal branch-swap, logical-negation-drop, and condition flip mutants so
    // lower-signal literal tweaks cannot starve them out of max_mutants.
    let mut high_priority = Vec::new();
    let mut rest = Vec::new();
    for entry in structural {
        if is_high_priority_mutant(&entry.0) {
            high_priority.push(entry);
        } else {
            rest.push(entry);
        }
    }
    for (mutation, body) in high_priority.into_iter().chain(rest) {
        push(mutation, body);
    }

    // 4. Fallback: zero-out individual numeric identifier operands inside top-level arithmetic
    if let Expr::BinaryOp { left, op, right } = &func.body {
        if matches!(
            op,
            BinaryOperator::Add
                | BinaryOperator::Subtract
                | BinaryOperator::Multiply
                | BinaryOperator::Divide
        ) {
            let zero_lit = if func.return_type == Type::Decimal {
                Expr::Literal(Literal::Decimal(0))
            } else {
                Expr::Literal(Literal::Int(0))
            };
            if matches!(left.as_ref(), Expr::Ident(_)) {
                push(
                    "replace left operand with zero".into(),
                    Expr::BinaryOp {
                        left: Box::new(zero_lit.clone()),
                        op: op.clone(),
                        right: right.clone(),
                    },
                );
            }
            if matches!(right.as_ref(), Expr::Ident(_)) {
                push(
                    "replace right operand with zero".into(),
                    Expr::BinaryOp {
                        left: left.clone(),
                        op: op.clone(),
                        right: Box::new(zero_lit),
                    },
                );
            }
        }
    }

    let total_generated = out.len();
    out.truncate(max_mutants);
    (out, total_generated)
}

fn collect_structural_mutants(
    expr: &Expr,
    env: &mut TypeEnv<'_>,
    emit: &mut dyn FnMut(String, Expr),
) {
    match expr {
        Expr::Literal(Literal::Int(n)) => {
            if let Some(plus) = n.checked_add(1) {
                emit(
                    format!("literal {n} -> {plus}"),
                    Expr::Literal(Literal::Int(plus)),
                );
            }
            if let Some(minus) = n.checked_sub(1) {
                emit(
                    format!("literal {n} -> {minus}"),
                    Expr::Literal(Literal::Int(minus)),
                );
            }
            if *n != 0 {
                emit(format!("literal {n} -> 0"), Expr::Literal(Literal::Int(0)));
            }
        }
        Expr::Literal(Literal::Decimal(micros)) => {
            if let Some(plus) = micros.checked_add(DECIMAL_SCALE) {
                emit(
                    "decimal literal +1.0".into(),
                    Expr::Literal(Literal::Decimal(plus)),
                );
            }
            if let Some(minus) = micros.checked_sub(DECIMAL_SCALE) {
                emit(
                    "decimal literal -1.0".into(),
                    Expr::Literal(Literal::Decimal(minus)),
                );
            }
            if *micros != 0 {
                emit(
                    "decimal literal -> 0.0".into(),
                    Expr::Literal(Literal::Decimal(0)),
                );
            }
        }
        Expr::Literal(Literal::Bool(true)) => {
            emit(
                "bool literal true -> false".into(),
                Expr::Literal(Literal::Bool(false)),
            );
        }
        Expr::Literal(Literal::Bool(false)) => {
            emit(
                "bool literal false -> true".into(),
                Expr::Literal(Literal::Bool(true)),
            );
        }
        Expr::BinaryOp { left, op, right } => {
            if let Some((flipped, label)) = flip_binary_op(op) {
                emit(
                    label.into(),
                    Expr::BinaryOp {
                        left: left.clone(),
                        op: flipped,
                        right: right.clone(),
                    },
                );
            }
            collect_structural_mutants(left, env, &mut |mutation, new_left| {
                emit(
                    mutation,
                    Expr::BinaryOp {
                        left: Box::new(new_left),
                        op: op.clone(),
                        right: right.clone(),
                    },
                );
            });
            collect_structural_mutants(right, env, &mut |mutation, new_right| {
                emit(
                    mutation,
                    Expr::BinaryOp {
                        left: left.clone(),
                        op: op.clone(),
                        right: Box::new(new_right),
                    },
                );
            });
        }
        Expr::UnaryOp { op, operand } => {
            if *op == UnaryOperator::Not {
                emit("drop logical negation (!)".into(), (**operand).clone());
            }
            collect_structural_mutants(operand, env, &mut |mutation, new_op| {
                emit(
                    mutation,
                    Expr::UnaryOp {
                        op: op.clone(),
                        operand: Box::new(new_op),
                    },
                );
            });
        }
        Expr::Block { statements, tail } => {
            if let Some(tail_expr) = tail {
                env.push_scope();
                for stmt in statements {
                    if let Expr::Let { name, value } = stmt {
                        if let Some(ty) = env.infer_type(value) {
                            env.insert(name.clone(), ty);
                        }
                    }
                }
                collect_structural_mutants(tail_expr, env, &mut |mutation, new_tail| {
                    emit(
                        mutation,
                        Expr::Block {
                            statements: statements.clone(),
                            tail: Some(Box::new(new_tail)),
                        },
                    );
                });
                env.pop_scope();
            }
            env.push_scope();
            for (idx, stmt) in statements.iter().enumerate() {
                if let Expr::Let { name, value } = stmt {
                    collect_structural_mutants(value, env, &mut |mutation, new_val| {
                        let mut new_stmts = statements.clone();
                        new_stmts[idx] = Expr::Let {
                            name: name.clone(),
                            value: Box::new(new_val),
                        };
                        emit(
                            mutation,
                            Expr::Block {
                                statements: new_stmts,
                                tail: tail.clone(),
                            },
                        );
                    });
                    if let Some(ty) = env.infer_type(value) {
                        env.insert(name.clone(), ty);
                    }
                }
            }
            env.pop_scope();
        }
        Expr::Match { target, arms } => {
            collect_structural_mutants(target, env, &mut |mutation, new_target| {
                emit(
                    format!("condition: {mutation}"),
                    Expr::Match {
                        target: Box::new(new_target),
                        arms: arms.clone(),
                    },
                );
            });
            if is_bool_if_else(arms) && arms[0].body != arms[1].body {
                let mut swapped_arms = arms.clone();
                let body_0 = arms[0].body.clone();
                let body_1 = arms[1].body.clone();
                swapped_arms[0].body = body_1;
                swapped_arms[1].body = body_0;
                emit(
                    "swap if/else branches".into(),
                    Expr::Match {
                        target: target.clone(),
                        arms: swapped_arms,
                    },
                );
            }
            for (idx, arm) in arms.iter().enumerate() {
                collect_structural_mutants(&arm.body, env, &mut |mutation, new_body| {
                    let mut new_arms = arms.clone();
                    new_arms[idx].body = new_body;
                    emit(
                        mutation,
                        Expr::Match {
                            target: target.clone(),
                            arms: new_arms,
                        },
                    );
                });
            }
        }
        Expr::RecordInit { ty_name, fields } => {
            for (idx, (field_name, field_val)) in fields.iter().enumerate() {
                let field_ty = resolve_record_field_type(env, ty_name.as_deref(), field_name);
                let label = format!("record field {field_name}");
                collect_structural_mutants(field_val, env, &mut |mutation, new_val| {
                    let mut new_fields = fields.clone();
                    new_fields[idx].1 = new_val;
                    emit(
                        mutation,
                        Expr::RecordInit {
                            ty_name: ty_name.clone(),
                            fields: new_fields,
                        },
                    );
                });
                emit_value_mutants(
                    field_val,
                    field_ty.as_ref(),
                    &label,
                    env,
                    &mut |mutation, new_val| {
                        let mut new_fields = fields.clone();
                        new_fields[idx].1 = new_val;
                        emit(
                            mutation,
                            Expr::RecordInit {
                                ty_name: ty_name.clone(),
                                fields: new_fields,
                            },
                        );
                    },
                );
            }
        }
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            // Drop individual updates (forgetting to update a field)
            for (idx, (field_name, _)) in updates.iter().enumerate() {
                let label = format!("drop record update {field_name}");
                if updates.len() == 1 {
                    emit(label, (**base).clone());
                } else {
                    let mut new_updates = updates.clone();
                    new_updates.remove(idx);
                    emit(
                        label,
                        Expr::RecordUpdate {
                            ty_name: ty_name.clone(),
                            base: base.clone(),
                            updates: new_updates,
                        },
                    );
                }
            }
            let base_record_name = match env.infer_type(base) {
                Some(Type::Custom(name)) => Some(name),
                _ => None,
            };
            for (idx, (field_name, field_val)) in updates.iter().enumerate() {
                let field_ty =
                    resolve_record_field_type(env, base_record_name.as_deref(), field_name);
                let label = format!("update field {field_name}");
                collect_structural_mutants(field_val, env, &mut |mutation, new_val| {
                    let mut new_updates = updates.clone();
                    new_updates[idx].1 = new_val;
                    emit(
                        mutation,
                        Expr::RecordUpdate {
                            ty_name: ty_name.clone(),
                            base: base.clone(),
                            updates: new_updates,
                        },
                    );
                });
                emit_value_mutants(
                    field_val,
                    field_ty.as_ref(),
                    &label,
                    env,
                    &mut |mutation, new_val| {
                        let mut new_updates = updates.clone();
                        new_updates[idx].1 = new_val;
                        emit(
                            mutation,
                            Expr::RecordUpdate {
                                ty_name: ty_name.clone(),
                                base: base.clone(),
                                updates: new_updates,
                            },
                        );
                    },
                );
            }
        }
        Expr::Call { callee, args } => {
            let callee_params = if let Expr::Ident(name) = callee.as_ref() {
                env.module()
                    .functions
                    .iter()
                    .find(|f| &f.name == name)
                    .map(|f| f.params.clone())
            } else {
                None
            };
            for (idx, arg) in args.iter().enumerate() {
                let param_ty = callee_params
                    .as_ref()
                    .and_then(|ps| ps.get(idx))
                    .map(|p| &p.ty);
                let label = format!("call arg {idx}");
                collect_structural_mutants(arg, env, &mut |mutation, new_arg| {
                    let mut new_args = args.clone();
                    new_args[idx] = new_arg;
                    emit(
                        mutation,
                        Expr::Call {
                            callee: callee.clone(),
                            args: new_args,
                        },
                    );
                });
                emit_value_mutants(arg, param_ty, &label, env, &mut |mutation, new_arg| {
                    let mut new_args = args.clone();
                    new_args[idx] = new_arg;
                    emit(
                        mutation,
                        Expr::Call {
                            callee: callee.clone(),
                            args: new_args,
                        },
                    );
                });
            }
        }
        Expr::FieldAccess { target, field } => {
            if let Expr::Ident(enum_name) = target.as_ref() {
                if env.lookup(enum_name).is_none() {
                    if let Some(variants) = env.module().types.iter().find_map(|def| match def {
                        TypeDef::Enum { name, variants } if name == enum_name => Some(variants),
                        _ => None,
                    }) {
                        let is_unit_variant = variants
                            .iter()
                            .any(|v| v.name == *field && v.fields.is_empty());
                        if is_unit_variant {
                            for alt in variants {
                                if alt.name != *field && alt.fields.is_empty() {
                                    emit(
                                        format!(
                                            "enum variant {enum_name}.{field} -> {enum_name}.{}",
                                            alt.name
                                        ),
                                        Expr::FieldAccess {
                                            target: Box::new(Expr::Ident(enum_name.clone())),
                                            field: alt.name.clone(),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        Expr::ListLit(elems) => {
            for (idx, elem) in elems.iter().enumerate() {
                if !elems.is_empty() {
                    let mut dropped = elems.clone();
                    dropped.remove(idx);
                    emit(format!("drop list element {idx}"), Expr::ListLit(dropped));
                }
                collect_structural_mutants(elem, env, &mut |mutation, new_elem| {
                    let mut new_elems = elems.clone();
                    new_elems[idx] = new_elem;
                    emit(mutation, Expr::ListLit(new_elems));
                });
            }
        }
        Expr::Index { target, index } => {
            collect_structural_mutants(target, env, &mut |mutation, new_target| {
                emit(
                    mutation,
                    Expr::Index {
                        target: Box::new(new_target),
                        index: index.clone(),
                    },
                );
            });
            collect_structural_mutants(index, env, &mut |mutation, new_index| {
                emit(
                    format!("index: {mutation}"),
                    Expr::Index {
                        target: target.clone(),
                        index: Box::new(new_index),
                    },
                );
            });
        }
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => {
            collect_structural_mutants(start, env, &mut |mutation, new_start| {
                emit(
                    format!("forall start: {mutation}"),
                    Expr::Forall {
                        var: var.clone(),
                        start: Box::new(new_start),
                        end: end.clone(),
                        body: body.clone(),
                    },
                );
            });
            collect_structural_mutants(end, env, &mut |mutation, new_end| {
                emit(
                    format!("forall end: {mutation}"),
                    Expr::Forall {
                        var: var.clone(),
                        start: start.clone(),
                        end: Box::new(new_end),
                        body: body.clone(),
                    },
                );
            });
            env.push_scope();
            env.insert(var.clone(), Type::Int);
            collect_structural_mutants(body, env, &mut |mutation, new_body| {
                emit(
                    format!("forall body: {mutation}"),
                    Expr::Forall {
                        var: var.clone(),
                        start: start.clone(),
                        end: end.clone(),
                        body: Box::new(new_body),
                    },
                );
            });
            env.pop_scope();
        }
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => {
            collect_structural_mutants(start, env, &mut |mutation, new_start| {
                emit(
                    format!("exists start: {mutation}"),
                    Expr::Exists {
                        var: var.clone(),
                        start: Box::new(new_start),
                        end: end.clone(),
                        body: body.clone(),
                    },
                );
            });
            collect_structural_mutants(end, env, &mut |mutation, new_end| {
                emit(
                    format!("exists end: {mutation}"),
                    Expr::Exists {
                        var: var.clone(),
                        start: start.clone(),
                        end: Box::new(new_end),
                        body: body.clone(),
                    },
                );
            });
            env.push_scope();
            env.insert(var.clone(), Type::Int);
            collect_structural_mutants(body, env, &mut |mutation, new_body| {
                emit(
                    format!("exists body: {mutation}"),
                    Expr::Exists {
                        var: var.clone(),
                        start: start.clone(),
                        end: end.clone(),
                        body: Box::new(new_body),
                    },
                );
            });
            env.pop_scope();
        }
        _ => {}
    }
}

fn resolve_record_field_type(
    env: &TypeEnv<'_>,
    ty_name: Option<&str>,
    field_name: &str,
) -> Option<Type> {
    let record_name = ty_name?;
    env.module().types.iter().find_map(|def| match def {
        TypeDef::Record { name, fields, .. } if name == record_name => fields
            .iter()
            .find(|f| f.name == field_name)
            .map(|f| f.ty.clone()),
        _ => None,
    })
}

fn emit_value_mutants(
    expr: &Expr,
    explicit_ty: Option<&Type>,
    label_prefix: &str,
    env: &TypeEnv<'_>,
    emit: &mut dyn FnMut(String, Expr),
) {
    let is_ident_or_field = matches!(expr, Expr::Ident(_) | Expr::FieldAccess { .. });
    let is_literal = matches!(
        expr,
        Expr::Literal(Literal::Int(_) | Literal::Decimal(_) | Literal::Bool(_))
    );
    if !is_ident_or_field && !is_literal {
        return;
    }

    let ty = explicit_ty.cloned().or_else(|| env.infer_type(expr));
    match ty {
        Some(Type::Int) => {
            if is_ident_or_field {
                emit(
                    format!("{label_prefix} -> 0"),
                    Expr::Literal(Literal::Int(0)),
                );
                emit(
                    format!("negate {label_prefix}"),
                    Expr::UnaryOp {
                        op: UnaryOperator::Negate,
                        operand: Box::new(expr.clone()),
                    },
                );
            } else if matches!(expr, Expr::Literal(Literal::Int(n)) if *n != 0) {
                emit(
                    format!("negate {label_prefix}"),
                    Expr::UnaryOp {
                        op: UnaryOperator::Negate,
                        operand: Box::new(expr.clone()),
                    },
                );
            }
        }
        Some(Type::Decimal) => {
            if is_ident_or_field {
                emit(
                    format!("{label_prefix} -> 0.0"),
                    Expr::Literal(Literal::Decimal(0)),
                );
                emit(
                    format!("negate {label_prefix}"),
                    Expr::UnaryOp {
                        op: UnaryOperator::Negate,
                        operand: Box::new(expr.clone()),
                    },
                );
            } else if matches!(expr, Expr::Literal(Literal::Decimal(m)) if *m != 0) {
                emit(
                    format!("negate {label_prefix}"),
                    Expr::UnaryOp {
                        op: UnaryOperator::Negate,
                        operand: Box::new(expr.clone()),
                    },
                );
            }
        }
        Some(Type::Bool) if is_ident_or_field => {
            emit(
                format!("{label_prefix} -> false"),
                Expr::Literal(Literal::Bool(false)),
            );
            emit(
                format!("invert {label_prefix}"),
                Expr::UnaryOp {
                    op: UnaryOperator::Not,
                    operand: Box::new(expr.clone()),
                },
            );
        }
        Some(Type::Custom(enum_name)) if is_ident_or_field => {
            let is_unit_enum_literal = matches!(
                expr,
                Expr::FieldAccess { target, .. }
                    if matches!(target.as_ref(), Expr::Ident(id) if id == &enum_name && env.lookup(id).is_none())
            );
            if !is_unit_enum_literal {
                if let Some(variants) = env.module().types.iter().find_map(|def| match def {
                    TypeDef::Enum { name, variants } if name == &enum_name => Some(variants),
                    _ => None,
                }) {
                    for alt in variants {
                        if alt.fields.is_empty() {
                            emit(
                                format!("{label_prefix} -> {enum_name}.{}", alt.name),
                                Expr::FieldAccess {
                                    target: Box::new(Expr::Ident(enum_name.clone())),
                                    field: alt.name.clone(),
                                },
                            );
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn is_bool_if_else(arms: &[MatchArm]) -> bool {
    if arms.len() != 2 {
        return false;
    }
    matches!(
        (&arms[0].pattern, &arms[1].pattern),
        (
            Pattern::Literal(Literal::Bool(true)),
            Pattern::Literal(Literal::Bool(false))
        ) | (
            Pattern::Literal(Literal::Bool(false)),
            Pattern::Literal(Literal::Bool(true))
        )
    )
}

fn flip_binary_op(op: &BinaryOperator) -> Option<(BinaryOperator, &'static str)> {
    match op {
        BinaryOperator::Add => Some((BinaryOperator::Subtract, "operator flip + -> -")),
        BinaryOperator::Subtract => Some((BinaryOperator::Add, "operator flip - -> +")),
        BinaryOperator::Multiply => Some((BinaryOperator::Divide, "operator flip * -> /")),
        BinaryOperator::Divide => Some((BinaryOperator::Multiply, "operator flip / -> *")),
        BinaryOperator::LessThan => {
            Some((BinaryOperator::LessThanOrEqual, "comparison flip < -> <="))
        }
        BinaryOperator::LessThanOrEqual => {
            Some((BinaryOperator::LessThan, "comparison flip <= -> <"))
        }
        BinaryOperator::GreaterThan => Some((
            BinaryOperator::GreaterThanOrEqual,
            "comparison flip > -> >=",
        )),
        BinaryOperator::GreaterThanOrEqual => {
            Some((BinaryOperator::GreaterThan, "comparison flip >= -> >"))
        }
        BinaryOperator::Equal => Some((BinaryOperator::NotEqual, "comparison flip == -> !=")),
        BinaryOperator::NotEqual => Some((BinaryOperator::Equal, "comparison flip != -> ==")),
        BinaryOperator::And => Some((BinaryOperator::Or, "logical flip && -> ||")),
        BinaryOperator::Or => Some((BinaryOperator::And, "logical flip || -> &&")),
        _ => None,
    }
}

fn format_expr_compact(expr: &Expr) -> String {
    match expr {
        Expr::Literal(lit) => match lit {
            Literal::Int(n) => n.to_string(),
            Literal::Float(f) if f.fract() == 0.0 => format!("{f:.1}"),
            Literal::Float(f) => f.to_string(),
            Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
            Literal::Bool(b) => b.to_string(),
            Literal::String(s) => format!("{s:?}"),
            Literal::Unit => "()".into(),
        },
        Expr::Ident(name) => name.clone(),
        Expr::Hole(id) => format!("?{id}"),
        Expr::UnaryOp { op, operand } => {
            let prefix = match op {
                UnaryOperator::Negate => "-",
                UnaryOperator::Not => "!",
            };
            match operand.as_ref() {
                Expr::BinaryOp { .. } => format!("{prefix}({})", format_expr_compact(operand)),
                _ => format!("{prefix}{}", format_expr_compact(operand)),
            }
        }
        Expr::BinaryOp { left, op, right } => {
            let sym = match op {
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
                BinaryOperator::Is => "is",
                BinaryOperator::And => "&&",
                BinaryOperator::Or => "||",
                BinaryOperator::Implies => "=>",
            };
            format!(
                "{} {sym} {}",
                format_expr_compact(left),
                format_expr_compact(right)
            )
        }
        Expr::Let { name, value } => format!("let {name} = {}", format_expr_compact(value)),
        Expr::Block { statements, tail } => {
            let mut parts: Vec<String> = statements.iter().map(format_expr_compact).collect();
            if let Some(t) = tail {
                parts.push(format_expr_compact(t));
            }
            format!("{{ {} }}", parts.join("; "))
        }
        Expr::Call { callee, args } => format!(
            "{}({})",
            format_expr_compact(callee),
            args.iter()
                .map(format_expr_compact)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::FieldAccess { target, field } => format!("{}.{field}", format_expr_compact(target)),
        Expr::RecordInit { ty_name, fields } => format!(
            "{} {{ {} }}",
            ty_name.as_deref().unwrap_or(""),
            fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", format_expr_compact(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::RecordUpdate {
            ty_name,
            base,
            updates,
        } => {
            let prefix = ty_name
                .as_deref()
                .map(|n| format!("{n} "))
                .unwrap_or_default();
            format!(
                "{prefix}{{ ...{}, {} }}",
                format_expr_compact(base),
                updates
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", format_expr_compact(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        Expr::Match { target, arms } => format!(
            "match {} {{ {} }}",
            format_expr_compact(target),
            arms.iter()
                .map(|arm| format!(
                    "{} => {}",
                    format_pattern_compact(&arm.pattern),
                    format_expr_compact(&arm.body)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::Raw(src) => src.clone(),
        Expr::ListLit(elems) => format!(
            "[{}]",
            elems
                .iter()
                .map(format_expr_compact)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::Index { target, index } => format!(
            "{}[{}]",
            format_expr_compact(target),
            format_expr_compact(index)
        ),
        Expr::Forall {
            var,
            start,
            end,
            body,
        } => format!(
            "forall {var} in {}..{} {{ {} }}",
            format_expr_compact(start),
            format_expr_compact(end),
            format_expr_compact(body)
        ),
        Expr::Exists {
            var,
            start,
            end,
            body,
        } => format!(
            "exists {var} in {}..{} {{ {} }}",
            format_expr_compact(start),
            format_expr_compact(end),
            format_expr_compact(body)
        ),
    }
}

fn format_pattern_compact(pattern: &axiom_ast::Pattern) -> String {
    match pattern {
        axiom_ast::Pattern::Wildcard => "_".into(),
        axiom_ast::Pattern::Ident(name) => name.clone(),
        axiom_ast::Pattern::Literal(lit) => match lit {
            Literal::Int(n) => n.to_string(),
            Literal::Float(f) if f.fract() == 0.0 => format!("{f:.1}"),
            Literal::Float(f) => f.to_string(),
            Literal::Decimal(micros) => axiom_ast::format_decimal_micros(*micros),
            Literal::Bool(b) => b.to_string(),
            Literal::String(s) => format!("{s:?}"),
            Literal::Unit => "()".into(),
        },
        axiom_ast::Pattern::Variant {
            enum_name,
            variant_name,
            fields,
        } => {
            let head = match enum_name {
                Some(en) => format!("{en}.{variant_name}"),
                None => variant_name.clone(),
            };
            if fields.is_empty() {
                head
            } else {
                format!(
                    "{head}({})",
                    fields
                        .iter()
                        .map(format_pattern_compact)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{format_expr_compact, generate_mutants};
    use axiom_ast::{BinaryOperator, Expr, FunctionDecl, FunctionParam, Literal, Module, Type};

    #[test]
    fn negative_fractional_decimal_mutant_is_not_deduplicated() {
        let func = FunctionDecl {
            name: "add_half".into(),
            is_ghost: false,
            params: vec![FunctionParam {
                name: "x".into(),
                ty: Type::Decimal,
            }],
            return_type: Type::Decimal,
            effects: vec![],
            requires: vec![],
            ensures: vec![],
            body: Expr::BinaryOp {
                left: Box::new(Expr::Ident("x".into())),
                op: BinaryOperator::Add,
                right: Box::new(Expr::Literal(Literal::Decimal(500_000))),
            },
        };
        let module = Module {
            types: vec![],
            effects: vec![],
            functions: vec![func.clone()],
        };

        assert_eq!(
            format_expr_compact(&Expr::Literal(Literal::Decimal(-500_000))),
            "-0.500000d"
        );
        let (mutants, _total) = generate_mutants(&func, &module, 20);
        let minus_one = mutants
            .iter()
            .find(|m| m.mutation == "decimal literal -1.0")
            .expect("decimal literal -1.0 mutant should not be deduplicated away");
        assert_eq!(format_expr_compact(&minus_one.body), "x + -0.500000d");
    }
}
