//! Regression and measurement cases for deep inputs and shared solutions.
use super::*;
use crate::{
    ast::Command,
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
    let input = format!("(True{}){}", ".1".repeat(80), ".2".repeat(80));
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
    let input = format!("True{}", ".1".repeat(127));
    let (ast, root) = parse(&input).unwrap();
    assert_eq!(ast.height(root).unwrap(), 128);
    assert!(matches!(
        synthesize(&ast, root, &[]),
        Err(Error::TypeMismatch { .. })
    ));
    let nested = format!("{}Z{}", "S(".repeat(127), ")".repeat(127));
    let (ast, root) = parse(&nested).unwrap();
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
    assert!(
        matches!(parse(&format!("{input}.2")), Err(ParseError::NestingLimitExceeded{limit:128, span:Some(span)}) if span.start()==input.len())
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
        limit: 128,
    };
    assert_eq!(synthesize(&ast, root, &[]).unwrap_err(), error);
    assert_eq!(check(&ast, root, Value::Bool, &[]).unwrap_err(), error);
}
