//! Structural conversion without a solver. Traverse borrowed subtrees directly.
//! Only opening a binder creates new owned values for later comparison.
use super::{Ast, Level, Neutral, Value};
use alloc::{boxed::Box, vec, vec::Vec};

enum Node<'a> {
    Values(&'a Value, &'a Value),
    Heads(&'a Neutral, &'a Neutral),
}
use Node::*;

pub fn equiv(ast: &Ast, a: &Value, b: &Value, depth: usize) -> bool {
    compare(ast, Values(a, b), depth)
}

pub fn equiv_neu(ast: &Ast, a: &Neutral, b: &Neutral, depth: usize) -> bool {
    compare(ast, Heads(a, b), depth)
}

fn compare(ast: &Ast, root: Node<'_>, depth: usize) -> bool {
    let mut opened = Vec::new();
    if !structural(ast, root, depth, &mut opened) {
        return false;
    }
    while let Some((a, b, d)) = opened.pop() {
        if !structural(ast, Values(&a, &b), d, &mut opened) {
            return false;
        }
    }
    true
}

fn structural(
    ast: &Ast,
    root: Node<'_>,
    depth: usize,
    opened: &mut Vec<(Value, Value, usize)>,
) -> bool {
    let mut work = vec![root];
    while let Some(task) = work.pop() {
        match task {
            Values(Value::Unit, Value::Unit)
            | Values(Value::UnitType, Value::UnitType)
            | Values(Value::NatType, Value::NatType)
            | Values(Value::Zero, Value::Zero)
            | Values(Value::Bool, Value::Bool)
            | Values(Value::True, Value::True)
            | Values(Value::False, Value::False) => {}
            Values(Value::Universe(x), Value::Universe(y)) if x == y => {}
            Values(
                a @ (Value::Succ(_) | Value::SuccRun(..)),
                b @ (Value::Succ(_) | Value::SuccRun(..)),
            ) => {
                let (l, x) = a.successors();
                let (r, y) = b.successors();
                if l != r {
                    return false;
                }
                work.push(Values(x, y));
            }
            Values(Value::Refl(x), Value::Refl(y)) => work.push(Values(x, y)),
            Values(Value::IdType(t, x, y), Value::IdType(u, a, b)) => {
                work.extend([Values(y, b), Values(x, a), Values(t, u)])
            }
            Values(Value::Pair(x, y), Value::Pair(a, b)) => {
                work.extend([Values(y, b), Values(x, a)])
            }
            Values(Value::Pi(p, ..), Value::Pi(q, ..)) if p != q => return false,
            Values(Value::Pi(_, q, x, c), Value::Pi(_, r, y, e))
            | Values(Value::Sigma(q, x, c), Value::Sigma(r, y, e))
                if q == r =>
            {
                work.push(Values(x, y));
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                opened.push((
                    c.clone().instantiate(ast, var.clone(), None),
                    e.clone().instantiate(ast, var, None),
                    depth + 1,
                ));
            }
            Values(Value::Lam(p, q, c), Value::Lam(o, r, e)) if p == o && q == r => {
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                opened.push((
                    c.clone().instantiate(ast, var.clone(), None),
                    e.clone().instantiate(ast, var, None),
                    depth + 1,
                ));
            }
            Values(Value::Lam(p, _, c), Value::Neutral(n))
            | Values(Value::Neutral(n), Value::Lam(p, _, c)) => {
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                opened.push((
                    c.clone().instantiate(ast, var.clone(), None),
                    Value::Neutral(Neutral::App(*p, Box::new(n.clone()), Box::new(var))),
                    depth + 1,
                ));
            }
            Values(Value::Neutral(a), Value::Neutral(b)) => work.push(Heads(a, b)),
            Values(Value::Meta(m, x), Value::Meta(n, y))
            | Heads(Neutral::Meta(m, x), Neutral::Meta(n, y))
                if m == n && x.len() == y.len() =>
            {
                work.extend(x.iter().zip(y).rev().map(|(x, y)| Values(x, y)));
            }
            Heads(Neutral::Var(l), Neutral::Var(r)) if l == r => {}
            Heads(Neutral::If(c, x, y), Neutral::If(k, u, v)) => {
                work.extend([Values(y, v), Values(x, u), Heads(c, k)])
            }
            Heads(Neutral::App(p, f, x), Neutral::App(q, g, y)) if p == q => {
                work.extend([Values(x, y), Heads(f, g)])
            }
            Heads(Neutral::Fst(x), Neutral::Fst(y)) | Heads(Neutral::Snd(x), Neutral::Snd(y)) => {
                work.push(Heads(x, y))
            }
            Heads(Neutral::Ind(m, z, s, t), Neutral::Ind(n, w, r, u)) => {
                work.extend([Heads(t, u), Values(s, r), Values(z, w), Values(m, n)])
            }
            Heads(Neutral::J(m, b, t), Neutral::J(n, c, u)) => {
                work.extend([Heads(t, u), Values(b, c), Values(m, n)])
            }
            _ => return false,
        }
    }
    true
}
