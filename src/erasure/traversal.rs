//! Iterative extraction. Source levels and retained runtime levels diverge
//! whenever a binder is erased. Only Leave changes the context on return.
use super::*;
use crate::{
    ast::Plicity,
    eval::{Neutral, Value, apply, eval, first_projection},
    stack::Stack,
};
use RuntimeTerm as R;

#[derive(Default)]
struct Context {
    types: Vec<Option<Value>>,
    values: Vec<Value>,
    levels: Vec<Option<usize>>,
    depth: usize,
}

impl Context {
    fn fresh(&self) -> Value {
        Value::Neutral(Neutral::Var(Level(self.values.len())))
    }

    fn bind(&mut self, ty: Option<Value>, keep: bool) {
        self.values.push(self.fresh());
        self.types.push(ty);
        self.levels.push(keep.then_some(self.depth));
        self.depth += usize::from(keep);
    }

    fn variable(&self, l: usize) -> R {
        if self
            .types
            .get(l)
            .and_then(Option::as_ref)
            .is_some_and(is_type_or_proof_value)
        {
            return R::Erased;
        }
        match self.levels.get(l) {
            Some(Some(i)) => R::Var(*i),
            Some(None) => R::Erased,
            None => R::Var(l.saturating_sub(self.levels.len() - self.depth)),
        }
    }

    fn infer(&self, ast: &Ast, id: ExprId) -> Result<Option<Value>, AstError> {
        enum Op {
            Visit(ExprId),
            First,
            Second(ExprId),
            Argument(ExprId),
            Fallback(ExprId),
        }
        use Op::*;
        let mut work = Stack::<_, 8>::new();
        work.push(Visit(id));
        let mut ty = None;
        while let Some(op) = work.pop() {
            match op {
                Visit(id) => match ast.expr(id)? {
                    Expr::Var(Level(l)) => ty = self.types.get(l).cloned().flatten(),
                    Expr::Ann { ty: t, .. } => ty = Some(eval(ast, t, &self.values, None)),
                    Expr::Fst(p) => work.extend([First, Visit(p)]),
                    Expr::Snd(p) => work.extend([Second(p), Visit(p)]),
                    Expr::App {
                        function, argument, ..
                    } => work.extend([Argument(argument), Visit(function)]),
                    Expr::If { conseq, alt, .. } => work.extend([Fallback(alt), Visit(conseq)]),
                    Expr::J { base, .. } => work.push(Visit(base)),
                    Expr::Ind { mot, target, .. } => {
                        ty = Some(apply(
                            ast,
                            Plicity::Explicit,
                            eval(ast, mot, &self.values, None),
                            eval(ast, target, &self.values, None),
                            None,
                        ))
                    }
                    _ => {
                        let types: Vec<_> = self
                            .types
                            .iter()
                            .map(|t| t.clone().unwrap_or(Value::Universe(0)))
                            .collect();
                        ty = crate::elaborator::synthesize_in_env(ast, id, &self.values, &types)
                            .ok()
                            .map(|e| e.ty);
                    }
                },
                Fallback(alt) => {
                    if ty.is_none() {
                        work.push(Visit(alt))
                    }
                }
                First => {
                    ty = match ty {
                        Some(Value::Sigma(_, dom, _)) => Some(*dom),
                        _ => None,
                    }
                }
                Second(p) => {
                    ty = match ty {
                        Some(Value::Sigma(_, _, cod)) => Some(cod.instantiate(
                            ast,
                            first_projection(ast, eval(ast, p, &self.values, None), None),
                            None,
                        )),
                        _ => None,
                    }
                }
                Argument(a) => {
                    ty = match ty {
                        Some(Value::Pi(_, _, _, cod)) => {
                            Some(cod.instantiate(ast, eval(ast, a, &self.values, None), None))
                        }
                        _ => None,
                    }
                }
            }
        }
        Ok(ty)
    }
}

// Untyped lambda spines have no synthesizable Pi. Skip the binders
// consumed by earlier applications without building a quantity vector.
fn erased_parameter(ast: &Ast, mut id: ExprId) -> Result<bool, AstError> {
    let mut skip = 0;
    loop {
        match ast.expr(id)? {
            Expr::App { function, .. } => {
                skip += 1;
                id = function;
            }
            Expr::Ann { term, ty } => {
                id = if matches!(ast.expr(ty)?, Expr::Pi { .. }) {
                    ty
                } else {
                    term
                }
            }
            Expr::Lambda { quantity, body, .. }
            | Expr::Pi {
                quantity,
                codomain: body,
                ..
            } => {
                if skip == 0 {
                    return Ok(quantity == Quantity::Zero);
                }
                skip -= 1;
                id = body;
            }
            _ => return Ok(false),
        }
    }
}

enum Frame {
    Visit(ExprId, Option<Value>),
    Leave,
    Succ(u64),
    Pair(bool, bool),
    Project(bool, Option<(bool, bool)>),
    App,
    Branch,
    Step(ExprId, Value),
    Rec,
}

fn boxed(term: R) -> Box<R> {
    Box::new(normalize_erased_root(term))
}

pub(super) fn erase(ast: &Ast, root: ExprId) -> Result<R, AstError> {
    use Frame::*;
    let mut ctx = Context::default();
    let mut work = Stack::<_, 6>::new();
    let mut out = Stack::<_, 4>::new();
    // A literal pair reports its layout alongside the unboxed result.
    // Projections can then reuse it instead of extracting both children again.
    let mut layout = None;
    work.push(Visit(root, None));
    while let Some(frame) = work.pop() {
        let child_layout = layout.take();
        let mut pop = || out.pop().ok_or(AstError::UnknownExpr(root));
        let result = match frame {
            Visit(id, expected) => match ast.expr(id)? {
                Expr::Universe(_)
                | Expr::UnitType
                | Expr::NatType
                | Expr::Bool
                | Expr::IdType { .. }
                | Expr::Refl(_)
                | Expr::Pi { .. }
                | Expr::Sigma { .. }
                | Expr::Hole
                | Expr::Meta(_) => R::Erased,
                Expr::Unit => R::Unit,
                Expr::True => R::Bool(true),
                Expr::False => R::Bool(false),
                Expr::Zero => R::Nat(0),
                Expr::Var(Level(l)) => ctx.variable(l),
                Expr::Succ(mut tail) => {
                    let mut n = 1;
                    while let Expr::Succ(inner) = ast.expr(tail)? {
                        n += 1;
                        tail = inner;
                    }
                    work.extend([Succ(n), Visit(tail, None)]);
                    continue;
                }
                Expr::J { base, .. } => {
                    work.push(Visit(base, expected));
                    continue;
                }
                Expr::Ann { term, ty } => {
                    work.push(Visit(term, Some(eval(ast, ty, &ctx.values, None))));
                    continue;
                }
                Expr::Lambda { quantity, body, .. } => {
                    let (dom, cod) =
                        extract_pi_domain_and_codomain(ast, expected.as_ref(), ctx.values.len());
                    let keep = quantity != Quantity::Zero
                        && !dom.as_ref().is_some_and(is_type_or_proof_value);
                    ctx.bind(dom, keep);
                    work.extend([Leave, Visit(body, cod)]);
                    continue;
                }
                Expr::App {
                    function, argument, ..
                } => {
                    let ty = ctx.infer(ast, function)?;
                    let (skip, dom) = match &ty {
                        Some(Value::Pi(_, q, d, _)) => (
                            *q == Quantity::Zero || is_type_or_proof_value(d),
                            Some((**d).clone()),
                        ),
                        _ => (erased_parameter(ast, function)?, None),
                    };
                    if !skip {
                        work.extend([App, Visit(argument, dom)])
                    }
                    work.push(Visit(function, ty));
                    continue;
                }
                Expr::Pair { first, second } => {
                    let (zero, dom, cod) = match expected {
                        Some(Value::Sigma(q, d, c)) => (
                            q == Quantity::Zero,
                            Some(*d),
                            Some(c.instantiate(ast, eval(ast, first, &ctx.values, None), None)),
                        ),
                        _ => (false, None, None),
                    };
                    work.extend([
                        Pair(
                            zero || dom.as_ref().is_some_and(is_type_or_proof_value),
                            cod.as_ref().is_some_and(is_type_or_proof_value),
                        ),
                        Visit(second, cod),
                        Visit(first, dom),
                    ]);
                    continue;
                }
                expr @ (Expr::Fst(p) | Expr::Snd(p)) => {
                    let flags = match ctx.infer(ast, p)? {
                        Some(Value::Sigma(q, d, c)) => Some((
                            q == Quantity::Zero || is_type_or_proof_value(&d),
                            is_type_or_proof_value(&c.instantiate(ast, ctx.fresh(), None)),
                        )),
                        _ => None,
                    };
                    work.extend([Project(matches!(expr, Expr::Fst(_)), flags), Visit(p, None)]);
                    continue;
                }
                Expr::If { cond, conseq, alt } => {
                    work.extend([
                        Branch,
                        Visit(alt, expected.clone()),
                        Visit(conseq, expected),
                        Visit(cond, Some(Value::Bool)),
                    ]);
                    continue;
                }
                Expr::Ind {
                    mot, z, s, target, ..
                } => {
                    let m = eval(ast, mot, &ctx.values, None);
                    let base = apply(ast, Plicity::Explicit, m.clone(), Value::Zero, None);
                    work.extend([
                        Rec,
                        Visit(target, Some(Value::NatType)),
                        Step(s, m),
                        Visit(z, Some(base)),
                    ]);
                    continue;
                }
            },
            Step(s, m) => {
                // NatRec always supplies both predecessor and accumulator.
                if let Expr::Lambda { body, .. } = ast.expr(s)? {
                    let n = ctx.fresh();
                    ctx.bind(Some(Value::NatType), true);
                    work.push(Leave);
                    if let Expr::Lambda { body: inner, .. } = ast.expr(body)? {
                        ctx.bind(
                            Some(apply(ast, Plicity::Explicit, m.clone(), n.clone(), None)),
                            true,
                        );
                        let ty = apply(ast, Plicity::Explicit, m, Value::Succ(Box::new(n)), None);
                        work.extend([Leave, Visit(inner, Some(ty))]);
                    } else {
                        work.push(Visit(body, None))
                    }
                } else {
                    work.push(Visit(s, None))
                }
                continue;
            }
            Leave => {
                ctx.values.pop();
                ctx.types.pop();
                if ctx.levels.pop().flatten().is_some() {
                    ctx.depth -= 1;
                    R::Lam(boxed(pop()?))
                } else {
                    continue;
                }
            }
            Succ(n) => {
                let mut tail = pop()?;
                if let R::Nat(v) = tail {
                    R::Nat(v.saturating_add(n))
                } else {
                    for _ in 0..n {
                        tail = R::Succ(Box::new(tail))
                    }
                    tail
                }
            }
            Pair(a, b) => {
                let second = pop()?;
                let first = pop()?;
                let flags = (a || first.is_proof_erased(), b || second.is_proof_erased());
                layout = Some(flags);
                match flags {
                    (true, true) => R::Erased,
                    (false, true) => first,
                    (true, false) => second,
                    _ => R::Pair(boxed(first), boxed(second)),
                }
            }
            Project(first, flags) => {
                let p = pop()?;
                let (a, b) = flags.or(child_layout).unwrap_or_default();
                let erased = if first { a } else { b };
                if erased {
                    R::Erased
                } else if a || b {
                    p
                } else if let R::Pair(x, y) = p {
                    if first { *x } else { *y }
                } else if first {
                    R::Fst(boxed(p))
                } else {
                    R::Snd(boxed(p))
                }
            }
            App => {
                let arg = pop()?;
                R::App(boxed(pop()?), boxed(arg))
            }
            Branch => {
                let alt = boxed(pop()?);
                let conseq = boxed(pop()?);
                R::If {
                    cond: boxed(pop()?),
                    conseq,
                    alt,
                }
            }
            Rec => {
                let target = boxed(pop()?);
                let step = boxed(pop()?);
                R::NatRec {
                    base: boxed(pop()?),
                    step,
                    target,
                }
            }
        };
        out.push(result);
    }
    out.pop().ok_or(AstError::UnknownExpr(root))
}
