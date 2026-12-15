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

#[test]
fn a_type_valued_metavariable_cannot_be_solved_above_its_universe() {
    for source in [
        // A hole of type `type` forced to be `type` itself.
        "((fn X -> fn p -> X) : fn (X : type) -> fn (p : Id(type 1, X, type)) -> type) ? refl(type)",
        // The type of `X` is a hole in `type`, then solved to `type`.
        "((fn (X : ((?) : type)) -> fn (x : (X : type)) -> (X : type)) : type)",
        // An implicit `A : type` inferred from an argument that lives in `type 1`.
        "((fn {A} -> fn a -> A) : fn {A : type} -> fn (a : A) -> type) type",
        // Impredicative instantiation of the identity through a hole.
        "((fn A -> fn a -> a) : fn (A : type) -> fn (a : A) -> A) ? ((fn X -> fn x -> x) : fn (X : type) -> fn (x : X) -> X)",
    ] {
        assert!(elaborate(source).is_err(), "{source}");
    }
}

#[test]
fn a_type_valued_metavariable_is_solved_within_its_universe() {
    for source in [
        "((fn A -> fn a -> a) : fn (A : type 1) -> fn (a : A) -> A) ? Nat",
        "((fn {A} -> fn a -> A) : fn {A : type 2} -> fn (a : A) -> type 2) type",
        "(fn B -> fn y -> ((fn A -> fn a -> a) : fn (A : type) -> fn (a : A) -> A) ? y) : fn (B : type) -> fn (y : B) -> B",
    ] {
        assert!(elaborate(source).is_ok(), "{source}");
    }
}

/// Two roots that share the application nodes `f True`, `f False`, `f True`
/// and `f False`. The first types `f` with an implicit argument, so implicit
/// arguments are inserted at those nodes; the second types `f` as `Bool -> Bool`:
///
/// 1. `(fn f -> (n1, (n2, (n3, n4)))) : fn (f : fn {A : type} -> fn (a : A) -> A) -> ...`
/// 2. `((fn f -> fn p -> p) : fn (f : Bool -> Bool) -> fn (p : Id(Bool, n1, n2)) -> Id(Bool, n3, n4)) (fn b -> b) refl(?)`
fn roots_sharing_applications() -> (Ast, ExprId, ExprId) {
    let mut ast = Ast::new();
    let mut push = |expr| ast.push(expr).unwrap();
    let explicit = Plicity::Explicit;
    let omega = Quantity::Omega;

    let mut shared = Vec::new();
    for argument in [Expr::True, Expr::False, Expr::True, Expr::False] {
        let function = push(Expr::Var(Level(0)));
        let argument = push(argument);
        shared.push(push(Expr::App {
            plicity: explicit,
            function,
            argument,
        }));
    }
    let (n1, n2, n3, n4) = (shared[0], shared[1], shared[2], shared[3]);

    let mut tuple = n4;
    let mut tuple_type = push(Expr::Bool);
    for component in [n3, n2, n1] {
        tuple = push(Expr::Pair {
            first: component,
            second: tuple,
        });
        let domain = push(Expr::Bool);
        tuple_type = push(Expr::Sigma {
            quantity: omega,
            domain,
            codomain: tuple_type,
        });
    }
    let body = push(Expr::Lambda {
        plicity: explicit,
        quantity: omega,
        body: tuple,
    });
    let universe = push(Expr::Universe(0));
    let domain = push(Expr::Var(Level(0)));
    let codomain = push(Expr::Var(Level(0)));
    let arrow = push(Expr::Pi {
        plicity: explicit,
        quantity: omega,
        domain,
        codomain,
    });
    let polymorphic = push(Expr::Pi {
        plicity: Plicity::Implicit,
        quantity: omega,
        domain: universe,
        codomain: arrow,
    });
    let ty = push(Expr::Pi {
        plicity: explicit,
        quantity: omega,
        domain: polymorphic,
        codomain: tuple_type,
    });
    let first = push(Expr::Ann { term: body, ty });

    let proof = push(Expr::Var(Level(1)));
    let inner = push(Expr::Lambda {
        plicity: explicit,
        quantity: omega,
        body: proof,
    });
    let outer = push(Expr::Lambda {
        plicity: explicit,
        quantity: omega,
        body: inner,
    });
    let mut bool_type = || push(Expr::Bool);
    let (domain, codomain, carrier12, carrier34) =
        (bool_type(), bool_type(), bool_type(), bool_type());
    let monomorphic = push(Expr::Pi {
        plicity: explicit,
        quantity: omega,
        domain,
        codomain,
    });
    let premise = push(Expr::IdType {
        ty: carrier12,
        lhs: n1,
        rhs: n2,
    });
    let conclusion = push(Expr::IdType {
        ty: carrier34,
        lhs: n3,
        rhs: n4,
    });
    let implication = push(Expr::Pi {
        plicity: explicit,
        quantity: omega,
        domain: premise,
        codomain: conclusion,
    });
    let ty = push(Expr::Pi {
        plicity: explicit,
        quantity: omega,
        domain: monomorphic,
        codomain: implication,
    });
    let transport = push(Expr::Ann { term: outer, ty });
    let variable = push(Expr::Var(Level(0)));
    let identity = push(Expr::Lambda {
        plicity: explicit,
        quantity: omega,
        body: variable,
    });
    let hole = push(Expr::Hole);
    let reflexivity = push(Expr::Refl(hole));
    let applied = push(Expr::App {
        plicity: explicit,
        function: transport,
        argument: identity,
    });
    let second = push(Expr::App {
        plicity: explicit,
        function: applied,
        argument: reflexivity,
    });
    (ast, first, second)
}

#[test]
fn inserted_implicits_do_not_leak_into_another_elaboration() {
    // On its own the second root is rejected: it needs `True = False`.
    let (ast, _, second) = roots_sharing_applications();
    let turbine = TurbineEngine::for_ast(&ast);
    assert!(synthesize_with_turbine(&ast, second, &[], &turbine).is_err());

    // After the first root the shared nodes carry inserted implicit arguments.
    let (ast, first, second) = roots_sharing_applications();
    let turbine = TurbineEngine::for_ast(&ast);
    assert!(synthesize_with_turbine(&ast, first, &[], &turbine).is_ok());
    assert!(matches!(
        synthesize_with_turbine(&ast, second, &[], &turbine),
        Err(Error::SharedExpression(_))
    ));

    // In the other order they have already been read without any.
    let (ast, first, second) = roots_sharing_applications();
    let turbine = TurbineEngine::for_ast(&ast);
    assert!(synthesize_with_turbine(&ast, second, &[], &turbine).is_err());
    assert!(matches!(
        synthesize_with_turbine(&ast, first, &[], &turbine),
        Err(Error::SharedExpression(_))
    ));
}

#[test]
fn a_parallel_batch_never_accepts_through_leaked_implicits() {
    for _ in 0..64 {
        let (ast, first, second) = roots_sharing_applications();
        let turbine = TurbineEngine::for_ast(&ast);
        let results = turbine.elaborate_batch_parallel(&ast, &[first, second], &[]);
        assert!(results[1].is_err());
    }
}

#[test]
fn a_declared_type_stuck_on_a_later_solution_is_still_checked() {
    // `X` is declared at a type stuck on the first hole. Once that hole is
    // solved the type is `type`, and `X` must not be solved to `type` itself.
    for source in [
        "((fn c -> fn X -> fn q -> fn p -> J(fn y -> fn e -> if y then type else type, X, q)) : fn (c : Bool) -> fn (X : if c then type else type) -> fn (q : Id(Bool, c, True)) -> fn (p : Id(type 1, J(fn y -> fn e -> if y then type else type, X, q), type)) -> type) ? ? refl(True) refl(type)",
        "((fn P -> fn X -> fn q -> fn p -> J(fn y -> fn e -> (y).1, X, q)) : fn (P : sigma (U : type 1) * UnitType) -> fn (X : (P).1) -> fn (q : Id(sigma (U : type 1) * UnitType, P, (type, ()))) -> fn (p : Id(type 1, J(fn y -> fn e -> (y).1, X, q), type)) -> type) ? ? refl((type, ())) refl(type)",
        "((fn c -> fn X -> fn q -> fn p -> J(fn y -> fn e -> ind(fn n -> type 1, type, fn n -> fn ih -> type, y), X, q)) : fn (c : Nat) -> fn (X : ind(fn n -> type 1, type, fn n -> fn ih -> type, c)) -> fn (q : Id(Nat, c, Z)) -> fn (p : Id(type 1, J(fn y -> fn e -> ind(fn n -> type 1, type, fn n -> fn ih -> type, y), X, q), type)) -> type) ? ? refl(Z) refl(type)",
    ] {
        assert!(elaborate(source).is_err(), "{source}");
    }
    // The same shape with a solution that does fit: `X := Nat`.
    let fits = "((fn c -> fn X -> fn q -> fn p -> J(fn y -> fn e -> if y then type else type, X, q)) : fn (c : Bool) -> fn (X : if c then type else type) -> fn (q : Id(Bool, c, True)) -> fn (p : Id(type 1, J(fn y -> fn e -> if y then type else type, X, q), Nat)) -> type) ? ? refl(True) refl(Nat)";
    assert!(elaborate(fits).is_ok());
}

#[test]
fn implicit_types_built_from_neutral_terms_are_accepted() {
    for source in [
        // A type family applied to an argument.
        format!(
            "(fn P -> fn x -> {IDENTITY} x) : fn (P : fn (n : Nat) -> type) -> fn (x : P Z) -> P Z"
        ),
        // A conditional between types.
        format!(
            "(fn b -> fn x -> {IDENTITY} x) : fn (b : Bool) -> fn (x : if b then Nat else Bool) -> if b then Nat else Bool"
        ),
        // An application whose head is a conditional between families.
        format!(
            "(fn b -> fn F -> fn G -> fn x -> {IDENTITY} x) : fn (b : Bool) -> fn (F : fn (n : Nat) -> type) -> fn (G : fn (n : Nat) -> type) -> fn (x : (if b then F else G) Z) -> (if b then F else G) Z"
        ),
        // A term-level hole at an abstract type.
        "(fn B -> fn y -> refl(y)) : fn (B : type) -> fn (y : B) -> Id(B, ?, y)".to_string(),
    ] {
        assert!(elaborate(&source).is_ok(), "{source}");
    }
}

#[test]
fn unreadable_meta_requires_an_unapplied_universe_bound() {
    let (ast, expr) = parse("Nat");
    let turbine = TurbineEngine::for_ast(&ast);
    let mut checker = Checker::with_turbine(&ast, &turbine);
    let meta = turbine.new_meta_in_context(1);
    let var = Value::Neutral(Neutral::Var(Level(0)));
    assert!(turbine.solve_meta(meta, var.clone()));
    checker.metas.push(MetaRecord {
        expr,
        meta,
        context: vec![Value::Universe(1)],
        expected: var,
        restrictions: Some(Vec::new()),
    });
    let occurrence = Value::Meta(meta, vec![Value::Universe(0)]);
    assert!(matches!(
        checker.sort_of(&occurrence, &[], &turbine),
        Sort::Unknown
    ));
    checker.metas[0].expected = Value::Universe(1);
    assert!(matches!(
        checker.sort_of(&occurrence, &[], &turbine),
        Sort::Type(1)
    ));
    let applied = crate::eval::apply(
        &ast,
        Plicity::Explicit,
        occurrence,
        Value::True,
        Some(&turbine),
    );
    assert!(matches!(
        checker.sort_of(&applied, &[], &turbine),
        Sort::Unknown
    ));
}

fn pending_if(meta: MetaId, yes: Value, no: Value) -> Value {
    Value::Neutral(Neutral::If(
        Box::new(Neutral::Meta(meta, vec![])),
        Box::new(yes),
        Box::new(no),
    ))
}

#[test]
fn unification_reduces_the_second_component_after_solving_the_first() {
    let ast = Ast::new();
    let turbine = TurbineEngine::for_ast(&ast);
    let c = turbine.new_meta();
    let left = Value::Pair(
        Box::new(Value::Meta(c, vec![])),
        Box::new(pending_if(c, Value::True, Value::False)),
    );
    let right = Value::Pair(Box::new(Value::True), Box::new(Value::True));
    assert!(Checker::unify(&ast, &left, &right, 0, &turbine));
}

#[test]
fn head_reduction_continues_through_solutions_projections_and_branches() {
    let ast = Ast::new();
    let turbine = TurbineEngine::for_ast(&ast);
    let c = turbine.new_meta();
    let pair = turbine.new_meta();
    let projection = Value::Neutral(Neutral::Fst(Box::new(Neutral::Meta(pair, vec![]))));
    let inner = pending_if(c, Value::Universe(1), Value::Universe(0));
    let outer = pending_if(c, inner, Value::Universe(0));
    assert!(turbine.solve_meta(pair, Value::Pair(Box::new(outer), Box::new(Value::Unit))));
    assert_eq!(
        crate::eval::renormalise(&ast, projection.clone(), &turbine),
        pending_if(
            c,
            pending_if(c, Value::Universe(1), Value::Universe(0)),
            Value::Universe(0)
        )
    );
    assert!(turbine.solve_meta(c, Value::True));
    assert_eq!(
        crate::eval::renormalise(&ast, projection, &turbine),
        Value::Universe(1)
    );
}

#[test]
fn delayed_applications_preserve_each_arguments_plicity() {
    let ast = Ast::new();
    let turbine = TurbineEngine::for_ast(&ast);
    let m = turbine.new_meta_in_context(1);
    let f = Value::Neutral(Neutral::Var(Level(0)));
    let apply = |p, fun, arg| crate::eval::apply(&ast, p, fun, arg, Some(&turbine));
    let delayed = apply(
        Plicity::Implicit,
        Value::Meta(m, vec![f.clone()]),
        Value::True,
    );
    let both = apply(Plicity::Explicit, delayed.clone(), Value::False);
    assert!(turbine.solve_meta(m, f.clone()));
    let implicit = apply(Plicity::Implicit, f.clone(), Value::True);
    assert_eq!(turbine.force(&ast, delayed.clone()), implicit);
    assert!(Checker::unify(
        &ast,
        &both,
        &apply(Plicity::Explicit, implicit, Value::False),
        1,
        &turbine
    ));
    assert!(!Checker::unify(
        &ast,
        &delayed,
        &apply(Plicity::Explicit, f, Value::True),
        1,
        &turbine
    ));
}

#[test]
fn solved_functions_select_the_correct_branch_during_evaluation() {
    for (argument, expected) in [
        ("True", Value::Zero),
        ("False", Value::Succ(Box::new(Value::Zero))),
    ] {
        let source = format!(
            "((fn f -> fn p -> if f {{{argument}}} then Z else S(Z)) :
                fn (f : fn {{b : Bool}} -> Bool) ->
                fn (p : Id(fn {{b : Bool}} -> Bool, f, fn {{b}} -> b)) -> Nat)
                ? refl(fn {{b}} -> b)"
        );
        let (ast, root) = parse(&source);
        let turbine = TurbineEngine::for_ast(&ast);
        let result = synthesize_with_turbine(&ast, root, &[], &turbine).unwrap();
        assert_eq!(result.ty, Value::NatType);
        assert_eq!(eval(&ast, root, &[], Some(&turbine)), expected);
    }
}

#[test]
fn application_resumes_a_conditional_saved_before_solving_its_guard() {
    let (ast, root) = parse("fn x -> x");
    let turbine = TurbineEngine::for_ast(&ast);
    let guard = turbine.new_meta();
    let identity = eval(&ast, root, &[], Some(&turbine));
    let other = Value::Neutral(Neutral::Var(Level(0)));
    let function = pending_if(guard, identity, other);
    let call = |f| crate::eval::apply(&ast, Plicity::Explicit, f, Value::True, Some(&turbine));
    let blocked = call(function.clone());
    assert!(matches!(blocked, Value::Neutral(Neutral::App(..))));
    assert!(turbine.solve_meta(guard, Value::True));
    assert_eq!(call(function), Value::True);
    assert_eq!(turbine.force(&ast, blocked), Value::True);
}

#[test]
fn inferred_arguments_cannot_restore_an_erased_variable() {
    for argument in [
        "((fn y -> fn p -> y) : fn (y : Nat) -> fn (p : Id(Nat, y, x)) -> Nat) ? refl(x)",
        "((fn {y} -> fn p -> y) : fn {y : Nat} -> fn (p : Id(Nat, y, x)) -> Nat) refl(x)",
    ] {
        let source = format!("(fn :^0 x -> {argument}) : fn :^0 (x : Nat) -> Nat");
        let result = elaborate(&source);
        assert!(
            matches!(
                result,
                Err(Error::UsageMismatch {
                    declared: Quantity::Zero,
                    ..
                })
            ),
            "{result:?}"
        );
    }
}

#[test]
fn inferred_function_and_pair_types_support_immediate_elimination() {
    for source in [
        format!("{IDENTITY} ((fn x -> x) : Nat -> Nat) Z"),
        format!("({IDENTITY} ((Z,True) : sigma (n : Nat) * Bool)).1"),
        format!("({IDENTITY} ((True,Z) : sigma (b : Bool) * Nat)).2"),
        format!("J(fn y -> fn p -> Nat, Z, {IDENTITY} refl(Z))"),
    ] {
        let result = elaborate(&source);
        assert!(
            matches!(
                result,
                Ok(Elaboration {
                    ty: Value::NatType,
                    ..
                })
            ),
            "{source} {result:?}"
        );
    }
}

#[test]
fn inferred_arguments_do_not_duplicate_linear_variables() {
    let source = "(fn :^1 x -> (x, ((fn {y} -> fn p -> y) : fn {y : Nat} -> fn (p : Id(Nat,y,x)) -> Nat) refl(x))) : fn :^1 (x : Nat) -> sigma :^1 (n : Nat) * Nat";
    let result = elaborate(source);
    assert!(
        matches!(
            result,
            Err(Error::UsageMismatch {
                declared: Quantity::One,
                observed: Quantity::Omega,
                ..
            })
        ),
        "{result:?}"
    );
}

#[test]
fn erased_and_closed_inference_preserves_quantities() {
    for source in [
        "(fn :^0 x -> ((fn :^0 y -> fn p -> Z) : fn :^0 (y : Nat) -> fn (p : Id(Nat,y,x)) -> Nat) ? refl(x)) : fn :^0 (x : Nat) -> Nat",
        "(fn :^0 x -> ((fn :^0 {y} -> fn p -> Z) : fn :^0 {y : Nat} -> fn (p : Id(Nat,y,x)) -> Nat) refl(x)) : fn :^0 (x : Nat) -> Nat",
        "(fn :^0 x -> ((fn y -> fn p -> y) : fn (y : Nat) -> fn (p : Id(Nat,y,Z)) -> Nat) ? refl(Z)) : fn :^0 (x : Nat) -> Nat",
        "(fn :^0 x -> refl(x)) : fn :^0 (x : Nat) -> Id(Nat,?,x)",
    ] {
        let result = elaborate(source);
        assert!(result.is_ok(), "{source} {result:?}");
    }
}

#[test]
fn inferred_step_arguments_respect_erased_predecessors() {
    let result = elaborate(
        "ind(fn n -> Nat, Z, fn :^0 x -> fn ih -> ((fn y -> fn p -> y) : fn (y : Nat) -> fn (p : Id(Nat,y,x)) -> Nat) ? refl(x), S(Z))",
    );
    assert!(
        matches!(
            result,
            Err(Error::UsageMismatch {
                declared: Quantity::Zero,
                ..
            })
        ),
        "{result:?}"
    );
}

#[test]
fn inferred_open_arguments_report_external_dependencies() {
    let source = "((fn y -> fn p -> y) : fn (y : Nat) -> fn (p : Id(Nat,y,x)) -> Nat) ? refl(x)";
    let mut ast = Ast::new();
    let tokens = Lexer::new(source).tokenize_all().unwrap();
    let root = Parser::new(&tokens, &mut ast, &["x".into()])
        .parse_expression()
        .unwrap();
    let engine = TurbineEngine::for_ast(&ast);
    let result = synthesize_with_turbine(&ast, root, &[Value::NatType], &engine).unwrap();
    assert_eq!(result.usages, vec![Quantity::Omega]);
}

#[test]
fn inferred_dependent_family_instantiates_without_capturing_the_caller() {
    let result = elaborate(&implicit_family_instance("Nat"));
    assert!(result.is_ok(), "{result:?}");
    assert!(elaborate(&implicit_family_instance("W")).is_err());
}

#[test]
fn substitution_is_simultaneous_and_requires_exact_arity() {
    let ast = Ast::new();
    let turbine = TurbineEngine::for_ast(&ast);
    let var = |i| Value::Neutral(Neutral::Var(Level(i)));
    let m = turbine.new_meta_in_context(2);
    let at = |a, b| Value::Meta(m, vec![a, b]);
    let pair = |a, b| Value::Pair(Box::new(a), Box::new(b));
    let solution = pair(var(0), var(1));
    assert!(Checker::unify(
        &ast,
        &at(var(0), var(1)),
        &solution,
        2,
        &turbine
    ));
    assert_eq!(
        turbine.force(&ast, at(var(1), var(0))),
        pair(var(1), var(0))
    );
    assert_eq!(
        turbine.force(&ast, at(Value::Zero, Value::True)),
        pair(Value::Zero, Value::True)
    );
    let short = Value::Meta(m, vec![Value::True]);
    assert_eq!(turbine.force(&ast, short.clone()), short);
    let long = Value::Meta(m, vec![Value::True, Value::Zero, Value::False]);
    assert_eq!(turbine.force(&ast, long.clone()), long);
}

#[test]
fn substitution_rebinds_closures_and_resumes_eliminators() {
    let (ast, root) = parse("fn x -> fn y -> (x,y)");
    let engine = TurbineEngine::for_ast(&ast);
    let var = Value::Neutral(Neutral::Var(Level(0)));
    let apply = |f, a| crate::eval::apply(&ast, Plicity::Explicit, f, a, Some(&engine));
    let instantiate = |solution: Value, arg: Value| {
        let id = engine.new_meta_in_context(1);
        assert!(Checker::unify(
            &ast,
            &Value::Meta(id, vec![var.clone()]),
            &solution,
            1,
            &engine
        ));
        engine.force(&ast, Value::Meta(id, vec![arg]))
    };
    let closure = apply(eval(&ast, root, &[], None), var.clone());
    let rebound = instantiate(closure, Value::True);
    assert_eq!(
        apply(rebound, Value::False),
        Value::Pair(Box::new(Value::True), Box::new(Value::False))
    );
    let fst = Neutral::Fst(Box::new(Neutral::Var(Level(0))));
    let conditional = Value::Neutral(Neutral::If(
        Box::new(fst),
        Box::new(Value::Zero),
        Box::new(Value::Unit),
    ));
    assert_eq!(
        instantiate(
            conditional,
            Value::Pair(Box::new(Value::True), Box::new(Value::False))
        ),
        Value::Zero
    );
    let app = Value::Neutral(Neutral::App(
        Plicity::Implicit,
        Box::new(Neutral::Var(Level(0))),
        Box::new(Value::True),
    ));
    assert_eq!(
        instantiate(app, Value::Neutral(Neutral::Var(Level(3)))),
        Value::Neutral(Neutral::App(
            Plicity::Implicit,
            Box::new(Neutral::Var(Level(3))),
            Box::new(Value::True)
        ))
    );
}
