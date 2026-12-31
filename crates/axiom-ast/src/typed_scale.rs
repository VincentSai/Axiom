//! Resolved scalar nodes for Decimal scaling. A table borrows exactly one immutable
//! module. Node addresses identify occurrences, never dereference memory and are
//! never serialized. Clones (including mutants) have distinct identities.
use crate::{BinaryOperator, Expr, FunctionDecl, Literal, Module, Type};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
pub struct TypedModule<'a> {
    module: &'a Module,
    nodes: HashMap<usize, Type>,
    enabled: bool,
    counts: Option<[AtomicUsize; 2]>,
}

impl<'a> TypedModule<'a> {
    pub fn resolve(module: &'a Module) -> Self {
        let mut nodes = HashMap::new();
        for func in &module.functions {
            if let Some(body) = resolve_scale_body(func) {
                nodes.extend(body);
            }
        }
        Self {
            module,
            nodes,
            enabled: true,
            counts: None,
        }
    }

    pub fn module(&self) -> &'a Module {
        self.module
    }

    /// Instrument the same set of eligible nodes in either pipeline.
    pub fn measured(module: &'a Module, enabled: bool) -> Self {
        Self {
            enabled,
            counts: Some(Default::default()),
            ..Self::resolve(module)
        }
    }

    /// (Legacy inference requests, reused types) for the eligible subset only.
    pub fn inference_counts(&self) -> (usize, usize) {
        self.counts
            .as_ref()
            .map(|c| (c[0].load(Ordering::Relaxed), c[1].load(Ordering::Relaxed)))
            .unwrap_or_default()
    }

    pub fn resolved_type(&self, expr: &Expr) -> Option<Type> {
        let ty = self.nodes.get(&node(expr))?;
        if let Some(c) = &self.counts {
            c[usize::from(self.enabled)].fetch_add(1, Ordering::Relaxed);
        }
        self.enabled.then(|| ty.clone())
    }
}

fn node(expr: &Expr) -> usize {
    std::ptr::from_ref(expr) as usize
}

// All-or-nothing lowering. No calls, effects, conversions, shadowing, contracts,
// Float, or speculative types. Unsupported bodies go through ordinary inference.
fn resolve_scale_body(func: &FunctionDecl) -> Option<HashMap<usize, Type>> {
    if func.return_type != Type::Decimal {
        return None;
    }
    let mut locals = HashMap::new();
    for p in &func.params {
        if !matches!(p.ty, Type::Decimal | Type::Int)
            || locals.insert(p.name.as_str(), p.ty.clone()).is_some()
        {
            return None;
        }
    }
    let mut nodes = HashMap::new();
    let mut scaled = false;
    let tail = if let Expr::Block { statements, tail } = &func.body {
        for stmt in statements {
            let Expr::Let { name, value } = stmt else {
                return None;
            };
            let ty = resolve_expr(value, &locals, &mut nodes, &mut scaled)?;
            if locals.insert(name, ty).is_some() {
                return None;
            }
        }
        tail.as_deref()?
    } else {
        &func.body
    };
    let ty = resolve_expr(tail, &locals, &mut nodes, &mut scaled)?;
    if !scaled || ty != Type::Decimal {
        return None;
    }
    nodes.insert(node(&func.body), ty);
    Some(nodes)
}

fn resolve_expr(
    expr: &Expr,
    locals: &HashMap<&str, Type>,
    nodes: &mut HashMap<usize, Type>,
    scaled: &mut bool,
) -> Option<Type> {
    let ty = match expr {
        Expr::Ident(name) => locals.get(name.as_str())?.clone(),
        Expr::Literal(Literal::Int(_)) => Type::Int,
        Expr::Literal(Literal::Decimal(_)) => Type::Decimal,
        Expr::BinaryOp {
            op: BinaryOperator::Multiply | BinaryOperator::Divide,
            left,
            right,
        } => {
            let l = resolve_expr(left, locals, nodes, scaled)?;
            let r = resolve_expr(right, locals, nodes, scaled)?;
            if l == Type::Decimal || r == Type::Decimal {
                *scaled = true;
                Type::Decimal
            } else {
                Type::Int
            }
        }
        _ => return None,
    };
    nodes.insert(node(expr), ty.clone());
    Some(ty)
}
