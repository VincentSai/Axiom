use axiom_ast::{BinaryOperator, Expr, Literal, Type};
use axiom_parser::{load_module_with_imports, parse_expr, parse_module};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("axiom_{prefix}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn write(&self, rel: &str, contents: &str) -> PathBuf {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&full, contents).unwrap();
        full
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn parses_list_literals_and_trailing_comma() {
    assert_eq!(parse_expr("[]").unwrap(), Expr::ListLit(vec![]));
    assert_eq!(
        parse_expr("[1, 2, 3,]").unwrap(),
        Expr::ListLit(vec![
            Expr::Literal(Literal::Int(1)),
            Expr::Literal(Literal::Int(2)),
            Expr::Literal(Literal::Int(3)),
        ])
    );
    assert_eq!(
        parse_expr("[1 + 2, len(xs)]").unwrap(),
        Expr::ListLit(vec![
            Expr::BinaryOp {
                left: Box::new(Expr::Literal(Literal::Int(1))),
                op: BinaryOperator::Add,
                right: Box::new(Expr::Literal(Literal::Int(2))),
            },
            Expr::Call {
                callee: Box::new(Expr::Ident("len".into())),
                args: vec![Expr::Ident("xs".into())],
            },
        ])
    );
}

#[test]
fn parses_indexing_field_access_nested_and_method_len() {
    assert_eq!(
        parse_expr("xs[i]").unwrap(),
        Expr::Index {
            target: Box::new(Expr::Ident("xs".into())),
            index: Box::new(Expr::Ident("i".into())),
        }
    );
    assert_eq!(
        parse_expr("xs[i].field").unwrap(),
        Expr::FieldAccess {
            target: Box::new(Expr::Index {
                target: Box::new(Expr::Ident("xs".into())),
                index: Box::new(Expr::Ident("i".into())),
            }),
            field: "field".into(),
        }
    );
    assert_eq!(
        parse_expr("matrix[i][j]").unwrap(),
        Expr::Index {
            target: Box::new(Expr::Index {
                target: Box::new(Expr::Ident("matrix".into())),
                index: Box::new(Expr::Ident("i".into())),
            }),
            index: Box::new(Expr::Ident("j".into())),
        }
    );
    assert_eq!(
        parse_expr("xs.len()").unwrap(),
        Expr::Call {
            callee: Box::new(Expr::FieldAccess {
                target: Box::new(Expr::Ident("xs".into())),
                field: "len".into(),
            }),
            args: vec![],
        }
    );
}

#[test]
fn parses_forall_and_exists_with_range_guards() {
    let fa = parse_expr("forall i in 0..len(xs) { xs[i] >= 0 }").unwrap();
    assert_eq!(
        fa,
        Expr::Forall {
            var: "i".into(),
            start: Box::new(Expr::Literal(Literal::Int(0))),
            end: Box::new(Expr::Call {
                callee: Box::new(Expr::Ident("len".into())),
                args: vec![Expr::Ident("xs".into())],
            }),
            body: Box::new(Expr::BinaryOp {
                left: Box::new(Expr::Index {
                    target: Box::new(Expr::Ident("xs".into())),
                    index: Box::new(Expr::Ident("i".into())),
                }),
                op: BinaryOperator::GreaterThanOrEqual,
                right: Box::new(Expr::Literal(Literal::Int(0))),
            }),
        }
    );

    let ex = parse_expr("exists i in a..b { xs[i] == target }").unwrap();
    assert_eq!(
        ex,
        Expr::Exists {
            var: "i".into(),
            start: Box::new(Expr::Ident("a".into())),
            end: Box::new(Expr::Ident("b".into())),
            body: Box::new(Expr::BinaryOp {
                left: Box::new(Expr::Index {
                    target: Box::new(Expr::Ident("xs".into())),
                    index: Box::new(Expr::Ident("i".into())),
                }),
                op: BinaryOperator::Equal,
                right: Box::new(Expr::Ident("target".into())),
            }),
        }
    );

    // Ensure whitespace before `..` also does not trigger FieldAccess.
    let spaced = parse_expr("exists i in a .. b { xs[i] == target }").unwrap();
    assert_eq!(spaced, ex);
}

#[test]
fn rejects_quantifier_keywords_as_import_alias() {
    for kw in ["forall", "exists", "in"] {
        let src = format!("import \"other.ax\" as {kw};\nfn f() -> Int {{ 0 }}\n");
        let err = parse_module(&src).expect_err("reserved keyword should be rejected as alias");
        assert!(
            err.message.contains("reserved keyword"),
            "unexpected error for `{kw}`: {err}"
        );
    }
}

#[test]
fn aliased_imports_rewrite_list_types_and_respect_quantifier_shadowing() {
    let dir = TempDir::new("list_forall_alias");
    dir.write(
        "geo.ax",
        r#"
type Point = { x: Int, y: Int }
type Status = | Ok | Err
fn origin() -> Point { Point { x: 0, y: 0 } }
"#,
    );
    let entry = dir.write(
        "entry.ax",
        r#"
import "geo.ax" as A;
fn check(pts: List<A.Point>, lo: Int, hi: Int) -> Bool
    requires {
        forall A in lo..hi { A >= 0 },
        forall k in 0..len(pts) { pts[k].x >= 0 },
    }
    ensures {
        exists j in 0..len([A.origin(), pts[0]]) { [A.origin(), pts[0]][j].x >= 0 },
    }
{
    forall A in 0..A.origin().x { A == 0 }
}
"#,
    );

    let (module, _) = load_module_with_imports(&entry).expect("aliased module should load");
    let check_fn = module
        .functions
        .iter()
        .find(|f| f.name == "check")
        .expect("check function should exist");
    assert_eq!(
        check_fn.params[0].ty,
        Type::Custom("List<geo__Point>".into())
    );

    // In `forall A in 0..A.origin().x { A == 0 }`, `end` is NOT shadowed (rewritten to `geo__origin()`),
    // while `body` IS shadowed (`A` stays bare `Expr::Ident("A")`).
    match &check_fn.body {
        Expr::Forall { var, end, body, .. } => {
            assert_eq!(var, "A");
            assert!(
                matches!(
                    end.as_ref(),
                    Expr::FieldAccess { target, field }
                        if field == "x"
                            && matches!(
                                target.as_ref(),
                                Expr::Call { callee, .. }
                                    if matches!(callee.as_ref(), Expr::Ident(n) if n == "geo__origin")
                            )
                ),
                "expected end to rewrite A.origin() -> geo__origin(), got: {end:?}"
            );
            assert!(
                matches!(
                    body.as_ref(),
                    Expr::BinaryOp { left, .. }
                        if matches!(left.as_ref(), Expr::Ident(n) if n == "A")
                ),
                "expected body to keep shadowed A, got: {body:?}"
            );
        }
        other => panic!("expected Forall body, got: {other:?}"),
    }

    // In `ensures`, `A.origin()` inside `ListLit` and `Index` must be rewritten.
    match &check_fn.ensures[0] {
        Expr::Exists { end, body, .. } => {
            match end.as_ref() {
                Expr::Call { args, .. } => match &args[0] {
                    Expr::ListLit(elems) => {
                        assert!(matches!(
                            &elems[0],
                            Expr::Call { callee, .. }
                                if matches!(callee.as_ref(), Expr::Ident(n) if n == "geo__origin")
                        ));
                    }
                    other => panic!("expected ListLit inside len(), got: {other:?}"),
                },
                other => panic!("expected len(...) call, got: {other:?}"),
            }
            match body.as_ref() {
                Expr::BinaryOp { left, .. } => match left.as_ref() {
                    Expr::FieldAccess { target, field } if field == "x" => match target.as_ref() {
                        Expr::Index { target: list, .. } => match list.as_ref() {
                            Expr::ListLit(elems) => {
                                assert!(matches!(
                                    &elems[0],
                                    Expr::Call { callee, .. }
                                        if matches!(callee.as_ref(), Expr::Ident(n) if n == "geo__origin")
                                ));
                            }
                            other => panic!("expected ListLit in Index target, got: {other:?}"),
                        },
                        other => panic!("expected Index in FieldAccess target, got: {other:?}"),
                    },
                    other => panic!("expected FieldAccess on lhs, got: {other:?}"),
                },
                other => panic!("expected BinaryOp in Exists body, got: {other:?}"),
            }
        }
        other => panic!("expected Exists in ensures, got: {other:?}"),
    }
}
