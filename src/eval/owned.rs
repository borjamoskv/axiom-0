//! Heap-based copies for values supplied through the public AST and solver
//! APIs. The syntax depth bound cannot bound a semantic value or its captures.
use super::{Closure, Level, Neutral as N, Value as V};
use alloc::{boxed::Box, vec::Vec};

enum CopyTo<'a> {
    Value(&'a V, &'a mut V),
    Head(&'a N, &'a mut N),
}
use CopyTo::{Head, Value};

impl Clone for V {
    fn clone(&self) -> Self {
        // Open contexts consist mostly of these leaves. Avoid starting
        // a copy machine and allocating a work list for each variable.
        if let V::Neutral(N::Var(level)) = self {
            return V::Neutral(N::Var(*level));
        }
        let mut result = V::Unit;
        copy(Value(self, &mut result));
        result
    }
}

impl Clone for N {
    fn clone(&self) -> Self {
        let mut result = N::Var(Level(0));
        copy(Head(self, &mut result));
        result
    }
}

fn slots(n: usize) -> Vec<V> {
    let mut values = Vec::with_capacity(n);
    values.resize_with(n, || V::Unit);
    values
}

fn blank(c: &Closure) -> Closure {
    Closure {
        body: c.body,
        env: slots(c.env.len()),
    }
}

fn copy(first: CopyTo<'_>) {
    let val = || Box::new(V::Unit);
    let head = || Box::new(N::Var(Level(0)));
    let mut work = Vec::new();
    let mut next = Some(first);
    while let Some(item) = next {
        match item {
            Value(src, out) => {
                *out = match src {
                    V::Unit => V::Unit,
                    V::UnitType => V::UnitType,
                    V::Zero => V::Zero,
                    V::NatType => V::NatType,
                    V::True => V::True,
                    V::False => V::False,
                    V::Bool => V::Bool,
                    V::Universe(i) => V::Universe(*i),
                    V::Succ(_) => V::Succ(val()),
                    V::SuccRun(k, _) => V::SuccRun(*k, val()),
                    V::Refl(_) => V::Refl(val()),
                    V::Pair(..) => V::Pair(val(), val()),
                    V::IdType(..) => V::IdType(val(), val(), val()),
                    V::Pi(p, q, _, c) => V::Pi(*p, *q, val(), blank(c)),
                    V::Sigma(q, _, c) => V::Sigma(*q, val(), blank(c)),
                    V::Lam(p, q, c) => V::Lam(*p, *q, blank(c)),
                    V::Meta(m, args) => V::Meta(*m, slots(args.len())),
                    V::Neutral(_) => V::Neutral(N::Var(Level(0))),
                };
                match (src, out) {
                    (V::Succ(x), V::Succ(y))
                    | (V::SuccRun(_, x), V::SuccRun(_, y))
                    | (V::Refl(x), V::Refl(y)) => work.push(Value(x, y)),
                    (V::Pair(a, b), V::Pair(x, y)) => work.extend([Value(a, x), Value(b, y)]),
                    (V::IdType(t, a, b), V::IdType(u, x, y)) => {
                        work.extend([Value(t, u), Value(a, x), Value(b, y)])
                    }
                    (V::Pi(_, _, a, c), V::Pi(_, _, b, d))
                    | (V::Sigma(_, a, c), V::Sigma(_, b, d)) => {
                        work.push(Value(a, b));
                        work.extend(c.env.iter().zip(&mut d.env).map(|(x, y)| Value(x, y)));
                    }
                    (V::Lam(_, _, c), V::Lam(_, _, d)) => {
                        work.extend(c.env.iter().zip(&mut d.env).map(|(x, y)| Value(x, y)))
                    }
                    (V::Meta(_, a), V::Meta(_, b)) => {
                        work.extend(a.iter().zip(b).map(|(x, y)| Value(x, y)))
                    }
                    (V::Neutral(a), V::Neutral(b)) => work.push(Head(a, b)),
                    _ => {}
                }
            }
            Head(src, out) => {
                *out = match src {
                    N::Var(l) => N::Var(*l),
                    N::Meta(m, args) => N::Meta(*m, slots(args.len())),
                    N::App(p, ..) => N::App(*p, head(), val()),
                    N::Fst(_) => N::Fst(head()),
                    N::Snd(_) => N::Snd(head()),
                    N::If(..) => N::If(head(), val(), val()),
                    N::Ind(..) => N::Ind(val(), val(), val(), head()),
                    N::J(..) => N::J(val(), val(), head()),
                };
                match (src, out) {
                    (N::Meta(_, a), N::Meta(_, b)) => {
                        work.extend(a.iter().zip(b).map(|(x, y)| Value(x, y)))
                    }
                    (N::Fst(h), N::Fst(k)) | (N::Snd(h), N::Snd(k)) => work.push(Head(h, k)),
                    (N::App(_, h, a), N::App(_, k, b)) => work.extend([Head(h, k), Value(a, b)]),
                    (N::If(h, a, b), N::If(k, x, y)) | (N::J(a, b, h), N::J(x, y, k)) => {
                        work.extend([Head(h, k), Value(a, x), Value(b, y)])
                    }
                    (N::Ind(m, a, b, h), N::Ind(n, x, y, k)) => {
                        work.extend([Head(h, k), Value(m, n), Value(a, x), Value(b, y)])
                    }
                    _ => {}
                }
            }
        }
        next = work.pop();
    }
}

impl V {
    /// Release a potentially deep, owned value without recursive Box destruction.
    pub fn discard(self) {
        let mut work = Vec::new();
        let mut next = Some(self);
        while let Some(value) = next {
            match value {
                V::Succ(n) | V::SuccRun(_, n) | V::Refl(n) => work.push(*n),
                V::Pair(a, b) => work.extend([*a, *b]),
                V::IdType(t, a, b) => work.extend([*t, *a, *b]),
                V::Pi(_, _, d, c) | V::Sigma(_, d, c) => {
                    work.push(*d);
                    work.extend(c.env);
                }
                V::Lam(_, _, c) => work.extend(c.env),
                V::Meta(_, args) | V::Neutral(N::Meta(_, args)) => work.extend(args),
                V::Neutral(N::App(_, h, a)) => work.extend([V::Neutral(*h), *a]),
                V::Neutral(N::Fst(h) | N::Snd(h)) => work.push(V::Neutral(*h)),
                V::Neutral(N::If(h, a, b) | N::J(a, b, h)) => work.extend([V::Neutral(*h), *a, *b]),
                V::Neutral(N::Ind(m, z, s, h)) => work.extend([V::Neutral(*h), *m, *z, *s]),
                V::Unit
                | V::UnitType
                | V::Zero
                | V::NatType
                | V::False
                | V::True
                | V::Bool
                | V::Universe(_)
                | V::Neutral(N::Var(_)) => {}
            }
            next = work.pop();
        }
    }
}
