//! Static effect checking and runtime handler resolution for Axiom.

pub mod checker;
pub mod handler;

pub use checker::{check_module_effects, EffectError};
pub use handler::{EffectHandler, HandlerError, HandlerRegistry, SharedEffectHandler};

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_ast::{Expr, FieldDef, FunctionDecl, FunctionParam, Literal, Module, Type, TypeDef};

    #[test]
    fn mul_div_floor_allowed_in_pure_contracts_invariants_and_ghost() {
        let mdf_call = Expr::Call {
            callee: Box::new(Expr::Ident("mul_div_floor".into())),
            args: vec![
                Expr::Ident("x".into()),
                Expr::Literal(Literal::Int(251)),
                Expr::Literal(Literal::Int(10000)),
            ],
        };
        let module = Module {
            types: vec![TypeDef::Record {
                name: "FeeBox".into(),
                fields: vec![FieldDef {
                    name: "x".into(),
                    ty: Type::Int,
                }],
                invariants: vec![mdf_call.clone()],
            }],
            effects: vec![],
            functions: vec![
                FunctionDecl {
                    name: "ghost_fee".into(),
                    params: vec![FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![],
                    ensures: vec![],
                    body: mdf_call.clone(),
                    is_ghost: true,
                },
                FunctionDecl {
                    name: "pure_fee".into(),
                    params: vec![FunctionParam {
                        name: "x".into(),
                        ty: Type::Int,
                    }],
                    return_type: Type::Int,
                    effects: vec![],
                    requires: vec![mdf_call.clone()],
                    ensures: vec![mdf_call.clone()],
                    body: mdf_call,
                    is_ghost: false,
                },
            ],
        };
        assert!(check_module_effects(&module).is_ok());
    }
}
