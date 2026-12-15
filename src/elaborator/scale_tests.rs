//! Regression and measurement cases for deep inputs and shared solutions.
use super::*;
use crate::{
    ast::{Command, MAX_TERM_DEPTH},
    lexer::Lexer,
    parser::{ParseError, Parser},
};

fn parse(input: &str) -> Result<(Ast, ExprId), ParseError> {
    let mut ast = Ast::new();
    let tokens = Lexer::new(input).tokenize_all().unwrap();
    let Command::Eval(root) = Parser::new(&tokens, &mut ast, &[]).parse_command()? else {
        panic!("expected expression")
    };
    Ok((ast, root))
}

#[test]
fn flat_and_grouped_eliminators_respect_the_depth_limit() {
    for suffix in [" True", " {True}", ".1", ".2"] {
        let input = format!("True{}", suffix.repeat(20_000));
        assert!(
            matches!(
                parse(&input),
                Err(ParseError::NestingLimitExceeded { span: Some(_), .. })
            ),
            "{suffix}"
        );
    }
    let input = format!(
        "(True{}){}",
        ".1".repeat(MAX_TERM_DEPTH / 2),
        ".2".repeat(MAX_TERM_DEPTH / 2)
    );
    assert!(matches!(
        parse(&input),
        Err(ParseError::NestingLimitExceeded { .. })
    ));
    assert!(parse(&format!("True{}", ".1".repeat(20))).is_ok());
}

fn computed_nat(doublings: usize) -> String {
    let mut source = "S(Z)".to_string();
    for _ in 0..doublings {
        source = format!("ind(fn n -> Nat, Z, fn n -> fn ih -> S(S(ih)), {source})");
    }
    source
}

#[test]
fn large_computed_naturals_check_and_compare() {
    let n = computed_nat(14);
    let (numeric, id) = parse(&n).unwrap();
    assert_eq!(
        eval(&numeric, id, &[], None).successors(),
        (16_384, &Value::Zero)
    );
    let (ast, root) = parse(&format!("refl({n}) : Id(Nat, {n}, {n})")).unwrap();
    assert!(synthesize(&ast, root, &[]).is_ok());
    #[cfg(feature = "std")]
    {
        let (ast, root) = parse(&format!("refl({n}) : Id(Nat, ?, {n})")).unwrap();
        let turbine = crate::turbine::TurbineEngine::for_ast(&ast);
        assert!(synthesize_with_turbine(&ast, root, &[], &turbine).is_ok());
    }
}

#[cfg(feature = "std")]
fn tower(turbine: &crate::turbine::TurbineEngine, levels: usize, leaf: Value) -> Value {
    use crate::{ast::Plicity, eval::Neutral};
    let f = Neutral::Var(Level(0));
    let mut v = leaf;
    for _ in 0..levels {
        let id = turbine.new_meta_in_context(1);
        let x = Neutral::App(Plicity::Explicit, Box::new(f.clone()), Box::new(v.clone()));
        let fx = Neutral::App(Plicity::Explicit, Box::new(x), Box::new(v));
        assert!(turbine.solve_meta(id, Value::Neutral(fx)));
        v = Value::Meta(id, vec![Value::Neutral(f.clone())]);
    }
    v
}

#[cfg(feature = "std")]
#[test]
fn shared_solution_comparisons() {
    let ast = Ast::new();
    let turbine = crate::turbine::TurbineEngine::for_ast(&ast);
    for levels in [12, 16, 20, 64] {
        let lhs = tower(&turbine, levels, Value::True);
        let rhs = tower(&turbine, levels, Value::True);
        let start = std::time::Instant::now();
        assert!(Checker::unify(&ast, &lhs, &rhs, 1, &turbine));
        eprintln!("levels={levels} elapsed={:?}", start.elapsed());
        let different = tower(&turbine, levels, Value::False);
        assert!(!Checker::unify(&ast, &lhs, &different, 1, &turbine));
    }
}

#[test]
fn successor_runs_preserve_counts_and_predecessors() {
    for count in [0, 1, 127, 128, 129, 130, 16_384] {
        let v = Value::prefix(count, Value::Zero);
        assert_eq!(v.successors(), (count, &Value::Zero));
        let (ast, root) =
            parse("fn target -> ind(fn n -> Nat, Z, fn n -> fn ih -> n, target)").unwrap();
        let result = crate::eval::apply(
            &ast,
            crate::ast::Plicity::Explicit,
            eval(&ast, root, &[], None),
            v,
            None,
        );
        assert_eq!(result.successors(), (count.saturating_sub(1), &Value::Zero));
    }
}

#[test]
fn compact_and_unary_open_numerals_are_convertible() {
    let ast = Ast::new();
    let tail = Value::Neutral(crate::eval::Neutral::Var(Level(0)));
    let compact = Value::prefix(130, tail.clone());
    let unary = (0..130).fold(tail, |v, _| Value::Succ(Box::new(v)));
    assert!(equiv(&ast, &compact, &unary, 1));
    assert!(!equiv(&ast, &compact, &Value::prefix(130, Value::Zero), 1));
    #[cfg(feature = "std")]
    {
        let engine = crate::turbine::TurbineEngine::for_ast(&ast);
        assert!(Checker::unify(&ast, &compact, &unary, 1, &engine));
        let hole = Value::Meta(engine.new_meta(), Vec::new());
        let left = Value::prefix(129, hole.clone());
        assert!(Checker::unify(
            &ast,
            &left,
            &Value::prefix(131, Value::Zero),
            0,
            &engine
        ));
        assert_eq!(engine.force(&ast, hole).successors(), (2, &Value::Zero));
    }
}

#[cfg(feature = "std")]
#[test]
fn a_comparison_hit_requires_the_same_context() {
    use crate::eval::Neutral;
    let ast = Ast::new();
    let engine = crate::turbine::TurbineEngine::for_ast(&ast);
    let id = engine.new_meta_in_context(1);
    let variable = Value::Neutral(Neutral::Var(Level(0)));
    assert!(engine.solve_meta(id, variable.clone()));
    let pair = |v| {
        Value::Pair(
            Box::new(Value::Meta(id, vec![variable.clone()])),
            Box::new(Value::Meta(id, vec![v])),
        )
    };
    assert!(!Checker::unify(
        &ast,
        &pair(Value::True),
        &pair(Value::False),
        1,
        &engine
    ));
}

#[test]
fn parser_accepts_the_last_in_range_projection_and_rejects_the_next() {
    let input = format!("True{}", ".1".repeat(MAX_TERM_DEPTH - 1));
    let (ast, root) = parse(&input).unwrap();
    assert_eq!(ast.height(root).unwrap(), MAX_TERM_DEPTH);
    assert!(matches!(
        synthesize(&ast, root, &[]),
        Err(Error::TypeMismatch { .. })
    ));
    let nested = format!(
        "{}Z{}",
        "S(".repeat(MAX_TERM_DEPTH - 1),
        ")".repeat(MAX_TERM_DEPTH - 1)
    );
    let (ast, root) = parse(&nested).unwrap();
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
    assert!(
        matches!(parse(&format!("{input}.2")), Err(ParseError::NestingLimitExceeded{limit:MAX_TERM_DEPTH, span:Some(span)}) if span.start()==input.len())
    );
}

#[test]
fn raw_successor_chains_check_their_tail_once() {
    for base in [Expr::True, Expr::Zero] {
        let mut ast = Ast::new();
        let tail = ast.push(base.clone()).unwrap();
        let mut root = tail;
        for _ in 0..50_000 {
            root = ast.push(Expr::Succ(root)).unwrap();
        }
        let result = synthesize(&ast, root, &[]);
        if base == Expr::Zero {
            assert_eq!(result.unwrap().ty, Value::NatType);
            assert_eq!(
                eval(&ast, root, &[], None).successors(),
                (50_000, &Value::Zero)
            );
        } else {
            assert!(matches!(result,Err(Error::TypeMismatch { expr, .. }) if expr == tail));
        }
    }
}

#[test]
fn nested_induction_near_depth_limit() {
    let source = format!(
        "{}Z{}",
        "ind(fn n -> Nat, Z, fn n -> fn ih -> ih, ".repeat(124),
        ")".repeat(124)
    );
    let (ast, root) = parse(&source).unwrap();
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
    assert_eq!(eval(&ast, root, &[], None), Value::Zero);
}

#[test]
fn syntax_only_spines_are_bounded_before_checking() {
    let input = format!("True{}", " True".repeat(20_000));
    let tokens = Lexer::new(&input).tokenize_all().unwrap();
    let mut ast = Ast::new();
    let root = Parser::new(&tokens, &mut ast, &[])
        .parse_expression()
        .unwrap();
    assert_eq!(ast.expression_count(), 40_001);
    let error = Error::NestingLimitExceeded {
        expr: root,
        limit: MAX_TERM_DEPTH,
    };
    assert_eq!(synthesize(&ast, root, &[]).unwrap_err(), error);
    assert_eq!(check(&ast, root, Value::Bool, &[]).unwrap_err(), error);
}

#[test]
fn evaluation_uses_heap_frames_for_long_beta_chains() {
    use crate::ast::Plicity;
    let mut ast = Ast::new();
    let x = ast.push(Expr::Var(Level(0))).unwrap();
    let id = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::One,
            body: x,
        })
        .unwrap();
    let mut arg = ast.push(Expr::True).unwrap();
    for _ in 0..30_000 {
        arg = ast
            .push(Expr::App {
                plicity: Plicity::Explicit,
                function: id,
                argument: arg,
            })
            .unwrap();
    }
    assert_eq!(eval(&ast, arg, &[], None), Value::True);
}

#[cfg(feature = "std")]
#[test]
fn long_meta_chains_detect_a_back_edge_and_still_reduce() {
    use crate::turbine::TurbineEngine;
    let ast = Ast::new();
    let engine = TurbineEngine::for_ast(&ast);
    let meta = |id| Value::Meta(id, Vec::new());
    let first = engine.new_meta();
    let mut last = first;
    for _ in 0..20_000 {
        let next = engine.new_meta();
        assert!(Checker::unify(&ast, &meta(last), &meta(next), 0, &engine));
        last = next;
    }
    let cycle = Value::Refl(Box::new(meta(first)));
    assert!(!Checker::unify(&ast, &meta(last), &cycle, 0, &engine));
    assert!(!engine.is_solved(last));
    assert!(Checker::unify(&ast, &meta(last), &Value::Zero, 0, &engine));
    assert_eq!(engine.force(&ast, meta(first)), Value::Zero);
}

#[cfg(feature = "std")]
#[test]
fn delayed_conditionals_resume_without_recursive_head_reduction() {
    use crate::eval::Neutral;
    use crate::turbine::TurbineEngine;
    let ast = Ast::new();
    let engine = TurbineEngine::for_ast(&ast);
    let id = engine.new_meta();
    let mut head = Neutral::Meta(id, Vec::new());
    for _ in 0..25_000 {
        head = Neutral::If(
            Box::new(head),
            Box::new(Value::False),
            Box::new(Value::True),
        );
    }
    assert!(engine.solve_meta(id, Value::True));
    assert_eq!(engine.force(&ast, Value::Neutral(head)), Value::True);
}

#[test]
fn conversion_compares_deep_neutral_spines() {
    use crate::eval::{Neutral, equiv_neu};
    let ast = Ast::new();
    let chain = |level| {
        let mut h = Neutral::Var(Level(level));
        for _ in 0..25_000 {
            h = Neutral::Fst(Box::new(h));
        }
        h
    };
    let a = chain(0);
    let b = chain(1);
    let same = equiv_neu(&ast, &a, &a, 2);
    let distinct = !equiv_neu(&ast, &a, &b, 2);
    let copied = a.clone();
    assert!(equiv_neu(&ast, &a, &copied, 2));
    for h in [a, b, copied] {
        Value::Neutral(h).discard();
    }
    assert!(same && distinct);
}

#[cfg(feature = "std")]
#[test]
fn deep_solution_is_copied_instantiated_and_released_iteratively() {
    use crate::{eval::Neutral, turbine::TurbineEngine};
    let ast = Ast::new();
    let engine = TurbineEngine::for_ast(&ast);
    let id = engine.new_meta_in_context(1);
    let var = Value::Neutral(Neutral::Var(Level(0)));
    let mut value = var.clone();
    for _ in 0..20_000 {
        value = Value::Refl(Box::new(value));
    }
    let ok = Checker::unify(&ast, &Value::Meta(id, vec![var]), &value, 1, &engine);
    value.discard();
    assert!(ok);
    let mut result = engine.force(&ast, Value::Meta(id, vec![Value::True]));
    let mut count = 0;
    while let Value::Refl(next) = result {
        count += 1;
        result = *next;
    }
    assert_eq!(count, 20_000);
    assert_eq!(result, Value::True);
}

#[test]
fn literal_runs_use_structural_depth_and_keep_spans() {
    let n = 50_000;
    let input = format!("{}Z{}", "S(".repeat(n), ")".repeat(n));
    let (ast, root) = parse(&input).unwrap();
    assert_eq!(ast.expression_count(), n + 1);
    assert_eq!(ast.height(root).unwrap(), 2);
    assert_eq!(
        ast.span(root).unwrap(),
        crate::ast::Span::new(0, input.len())
    );
    let Expr::Succ(inner) = ast.expr(root).unwrap() else {
        panic!("expected successor")
    };
    assert_eq!(
        ast.span(inner).unwrap(),
        crate::ast::Span::new(2, input.len() - 1)
    );
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
    assert_eq!(
        crate::erasure::erase_expression(&ast, root).unwrap(),
        crate::erasure::RuntimeTerm::Nat(n as u64)
    );
    assert!(parse("S(S(Z)").is_err());
    let (ast, root) = parse("S(S(Z) : Nat)").unwrap();
    assert_eq!(eval(&ast, root, &[], None).successors(), (2, &Value::Zero));
}

#[test]
fn nesting_budget_applies_to_nonliteral_arguments() {
    let source = |n| format!("{}True{}", "(".repeat(n), ")".repeat(n));
    assert!(parse(&source(MAX_TERM_DEPTH - 1)).is_ok());
    assert!(matches!(
        parse(&source(MAX_TERM_DEPTH)),
        Err(ParseError::NestingLimitExceeded {
            limit: MAX_TERM_DEPTH,
            ..
        })
    ));
}

#[test]
fn visited_bits_cover_sparse_and_repeated_nodes() {
    let mut ast = Ast::new();
    let leaf = ast.push(Expr::True).unwrap();
    for _ in 0..8192 {
        ast.push(Expr::Unit).unwrap();
    }
    let root = ast
        .push(Expr::If {
            cond: leaf,
            conseq: leaf,
            alt: leaf,
        })
        .unwrap();
    let mut checker = Checker::new(&ast);
    assert!(checker.seen.extra.is_empty());
    assert!(
        matches!(checker.traverse(root,None,&[],&[]),Err(Error::SharedExpression(id)) if id==leaf)
    );
    assert!(checker.seen.extra.len() <= ast.expression_count() / usize::BITS as usize);
    let mut seen = Visited::default();
    for index in (0..=257).rev() {
        assert!(seen.insert(index));
    }
    for index in 0..=257 {
        assert!(!seen.insert(index));
    }
}

#[test]
fn nested_lambda_snapshots_preserve_the_declared_type() {
    use crate::turbine::{AtomicElabSnapshot, TurbineEngine, TypeTag};
    let n = MAX_TERM_DEPTH - 4;
    let source = format!(
        "({}True) : {}Bool",
        "fn x -> ".repeat(n),
        "fn (x : Bool) -> ".repeat(n)
    );
    let (ast, root) = parse(&source).unwrap();
    let engine = TurbineEngine::for_ast(&ast);
    let checked = synthesize_with_turbine(&ast, root, &[], &engine).unwrap();
    assert!(matches!(checked.ty, Value::Pi(..)));
    let Expr::Ann { mut term, .. } = ast.expr(root).unwrap() else {
        panic!("expected annotation")
    };
    for _ in 0..n {
        let snap = AtomicElabSnapshot::from_words(engine.try_snapshot(term, 1).unwrap().value);
        assert_eq!(snap.type_tag, TypeTag::Pi);
        assert_eq!(snap.quantity, Quantity::Omega);
        let Expr::Lambda { body, .. } = ast.expr(term).unwrap() else {
            panic!("expected lambda")
        };
        term = body;
    }
}
