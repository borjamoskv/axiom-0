//! Soundness regressions for metavariables: holes, inserted implicit arguments
//! and their solutions. Every term rejected here was accepted before
//! metavariables were locked to the scope they were created in.

use super::*;
use crate::ast::{Command, MetaId, Plicity};
use crate::eval::{Closure, Neutral};
use crate::lexer::Lexer;
use crate::parser::Parser;
use crate::turbine::TurbineEngine;

fn parse(source: &str) -> (Ast, ExprId) {
    let mut ast = Ast::new();
    let tokens = Lexer::new(source).tokenize_all().unwrap();
    let command = Parser::new(&tokens, &mut ast, &[]).parse_command().unwrap();
    let Command::Eval(root) = command else {
        panic!("expected an expression");
    };
    (ast, root)
}

fn elaborate(source: &str) -> Result<Elaboration, Error> {
    let (ast, root) = parse(source);
    let turbine = TurbineEngine::for_ast(&ast);
    synthesize_with_turbine(&ast, root, &[], &turbine)
}

/// Returns its implicit term argument `b`, which no explicit argument determines.
const UNDETERMINED_IMPLICIT: &str = "(fn B -> ((fn {X} -> fn {b} -> fn u -> b) : fn {X : type} -> fn {b : X} -> fn (u : UnitType) -> X) ()) : fn (B : type) -> B";

/// The polymorphic identity with an inferred type argument.
const IDENTITY: &str = "((fn {A} -> fn a -> a) : fn {A : type} -> fn (a : A) -> A)";

#[test]
fn unsolved_hole_is_not_a_proof() {
    assert!(matches!(
        elaborate("(fn B -> ?) : fn (B : type) -> B"),
        Err(Error::UnsolvedMeta { .. })
    ));
}

#[test]
fn undetermined_implicit_argument_is_rejected() {
    assert!(matches!(
        elaborate(UNDETERMINED_IMPLICIT),
        Err(Error::UnsolvedMeta { .. })
    ));
}

/// Applies a family `G B y = B`, whose body reaches `B` through an implicit
/// argument solved under `G`'s own binders, to `Nat` and `Z` beneath `W`.
fn implicit_family_instance(result: &str) -> String {
    let type_of = "((fn {A} -> fn x -> A) : fn {A : type} -> fn (x : A) -> type)";
    let family = format!("((fn B -> fn y -> {type_of} y) : fn (B : type) -> fn (y : B) -> type)");
    format!(
        "(((fn g -> fn elt -> fn W -> elt Nat Z) : \
         fn (g : fn (B : type) -> fn (y : B) -> type) -> \
         fn (elt : fn (B : type) -> fn (y : B) -> g B y) -> \
         fn (W : type) -> g Nat Z) {family} (fn B -> fn y -> y)) : fn (W : type) -> {result}"
    )
}

#[test]
fn meta_solution_does_not_escape_its_binder_scope() {
    // The term has type `fn (W : type) -> Nat`. The solution `A := B` was found
    // under `G`'s binders and must not be read back as the unrelated variable `W`,
    // which happens to share `B`'s level.
    assert!(elaborate(&implicit_family_instance("W")).is_err());
}

#[test]
fn meta_is_not_solved_from_an_instantiated_copy() {
    // `h Nat` evaluates the undetermined implicit under `B := Nat`. Solving it
    // there with `Z` would fix a constant for every `B`.
    let source = format!(
        "((fn h -> fn p -> h) : fn (h : fn (B : type) -> B) -> fn (p : Id(Nat, h Nat, Z)) -> fn (B : type) -> B) ({UNDETERMINED_IMPLICIT}) refl(Z)"
    );
    assert!(elaborate(&source).is_err());
}

#[test]
fn projecting_from_a_hole_does_not_collapse_to_the_hole() {
    assert!(elaborate("(fn B -> (? : sigma (X : type) * X).2) : fn (B : type) -> B").is_err());
}

#[test]
fn distinct_holes_under_closures_are_not_identified() {
    let mut ast = Ast::new();
    let first = ast.push(Expr::Hole).unwrap();
    let second = ast.push(Expr::Hole).unwrap();
    let turbine = TurbineEngine::for_ast(&ast);
    // Each hole sits under one captured variable and the lambda's own binder.
    let (zero, one) = (
        turbine.new_meta_in_context(2),
        turbine.new_meta_in_context(2),
    );
    assert!(turbine.solve_meta(zero, Value::Zero));
    assert!(turbine.solve_meta(one, Value::Succ(Box::new(Value::Zero))));
    {
        let mut holes = turbine.expr_to_meta.write().unwrap();
        holes.insert(first, zero);
        holes.insert(second, one);
    }
    let head = Neutral::Var(Level(0));
    let applied_to_lambda = |body| {
        Value::Neutral(Neutral::App(
            Plicity::Explicit,
            Box::new(head.clone()),
            Box::new(Value::Lam(
                Plicity::Explicit,
                Quantity::Omega,
                Closure {
                    env: vec![Value::Neutral(head.clone())],
                    body,
                },
            )),
        ))
    };
    assert!(!Checker::unify(
        &ast,
        &applied_to_lambda(first),
        &applied_to_lambda(second),
        1,
        &turbine
    ));
}

#[test]
fn raw_meta_nodes_are_not_checkable() {
    let mut ast = Ast::new();
    let node = ast.push(Expr::Meta(MetaId(0))).unwrap();
    let turbine = TurbineEngine::for_ast(&ast);
    assert_eq!(turbine.new_meta(), MetaId(0));
    assert!(check_with_turbine(&ast, node, Value::NatType, &[], &turbine).is_err());
}

#[test]
fn holes_cannot_be_solved_in_terms_of_each_other() {
    // The first hole is solved to `fn u -> ?second`. The second then meets the
    // first one applied under `z := Z`, where that solution cannot be read back.
    // Assigning it would close a cycle with no term at either end.
    let cycle = "(fn B -> ((fn F -> fn p -> F Z ()) : fn (F : fn (z : Nat) -> fn (u : UnitType) -> B) -> fn (p : fn (z : Nat) -> Id(fn (u : UnitType) -> B, F z, fn u -> F Z u)) -> B) (fn z -> ?) (fn z -> refl(fn u -> ?))) : fn (B : type) -> B";
    assert!(elaborate(cycle).is_err());
    assert!(elaborate(&format!("({cycle}) Id(Nat, Z, S(Z))")).is_err());
}

#[test]
fn direct_assignment_refuses_what_it_cannot_inspect() {
    let mut ast = Ast::new();
    let body = ast.push(Expr::Meta(MetaId(0))).unwrap();
    let turbine = TurbineEngine::for_ast(&ast);
    let meta = turbine.new_meta();
    let self_referential = Value::Lam(
        Plicity::Explicit,
        Quantity::Omega,
        Closure { env: vec![], body },
    );
    assert!(!turbine.solve_meta(meta, self_referential));
    assert!(!turbine.is_solved(meta));
    assert!(!turbine.solve_meta(meta, Value::Meta(meta, vec![])));
    assert!(turbine.solve_meta(meta, Value::NatType));
}

#[test]
fn a_hole_is_bound_to_one_metavariable_per_engine() {
    let (ast, root) = parse("((fn A -> fn a -> a) : fn (A : type) -> fn (a : A) -> A) ? True");
    let Ok(Expr::App { function, .. }) = ast.expr(root) else {
        panic!("expected an application");
    };
    let Ok(Expr::App { argument: hole, .. }) = ast.expr(function) else {
        panic!("expected an inner application");
    };
    let turbine = TurbineEngine::for_ast(&ast);
    let meta_of_hole = || turbine.expr_to_meta.read().unwrap().get(&hole).copied();

    let first = synthesize_with_turbine(&ast, root, &[], &turbine).unwrap();
    assert_eq!(turbine.force(&ast, first.ty), Value::Bool);
    let bound = meta_of_hole();
    assert!(bound.is_some());

    // A second elaboration must not rebind the hole behind the first one's back.
    assert_eq!(
        synthesize_with_turbine(&ast, root, &[], &turbine).unwrap_err(),
        Error::SharedExpression(hole)
    );
    assert_eq!(meta_of_hole(), bound);
}

#[test]
fn solved_holes_and_implicit_arguments_still_elaborate() {
    for source in [
        "((fn A -> fn a -> a) : fn (A : type) -> fn (a : A) -> A) ? True".to_string(),
        format!("{IDENTITY} True"),
    ] {
        let (ast, root) = parse(&source);
        let turbine = TurbineEngine::for_ast(&ast);
        let elaboration = synthesize_with_turbine(&ast, root, &[], &turbine).unwrap();
        assert_eq!(turbine.force(&ast, elaboration.ty), Value::Bool, "{source}");
        assert_eq!(
            turbine.force(&ast, eval(&ast, root, &[], Some(&turbine))),
            Value::True,
            "{source}"
        );
    }
}

#[test]
fn implicit_solved_to_a_bound_variable_is_usable_in_its_own_scope() {
    let source = format!("(fn B -> fn y -> {IDENTITY} y) : fn (B : type) -> fn (y : B) -> B");
    assert!(elaborate(&source).is_ok());
}
