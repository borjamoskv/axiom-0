//! Depth-first conversion under the turbine's unification lock.
use super::{Checker, Value};
use crate::ast::{Ast, Level, MetaId};
use crate::eval::{Closure, Neutral};
use crate::turbine::TurbineEngine;
use std::collections::HashSet;

type Key = (MetaId, MetaId, usize);

enum Work {
    Compare(Value, Value, usize),
    Heads(Neutral, Neutral, usize),
    Bodies(Closure, Closure, usize),
    Remember(Key, usize),
}

/// Only identity substitutions have an occurrence determined by ID alone.
/// In particular, two different instantiations of one binder cannot share a hit.
fn identity(value: &Value, turbine: &TurbineEngine) -> Option<MetaId> {
    let Value::Meta(id, spine) = value else {
        return None;
    };
    if spine
        .iter()
        .enumerate()
        .all(|(i, v)| matches!(v, Value::Neutral(Neutral::Var(Level(l))) if *l == i))
        && turbine.meta_context_len(*id) == Some(spine.len())
    {
        Some(*id)
    } else {
        None
    }
}

pub(super) fn compare(
    ast: &Ast,
    a: &Value,
    b: &Value,
    depth: usize,
    turbine: &TurbineEngine,
) -> bool {
    use Work::*;
    // Avoid recursive Clone on long unary values supplied by API callers.
    let operand = |value: &Value| {
        let (count, tail) = value.successors();
        Value::prefix(count, tail.clone())
    };
    let mut pending = vec![Compare(operand(a), operand(b), depth)];
    let mut equal = HashSet::new();
    let mut generation = 0;
    while let Some(task) = pending.pop() {
        let (a, b, d) = match task {
            Remember(key, started) => {
                if started == generation {
                    equal.insert(key);
                }
                continue;
            }
            Bodies(left, right, d) => {
                // Delay opening bodies until domain constraints have been solved.
                let var = Value::Neutral(Neutral::Var(Level(d)));
                let x = left.instantiate(ast, var.clone(), Some(turbine));
                let y = right.instantiate(ast, var, Some(turbine));
                pending.push(Compare(x, y, d + 1));
                continue;
            }
            Heads(left, right, d) => {
                match (left, right) {
                    (Neutral::Var(l), Neutral::Var(r)) if l == r => {}
                    (Neutral::Meta(m, x), Neutral::Meta(n, y)) if m == n && x.len() == y.len() => {
                        pending.extend(x.into_iter().zip(y).rev().map(|(x, y)| Compare(x, y, d)));
                    }
                    (Neutral::If(c, x, y), Neutral::If(k, u, v)) => {
                        pending.push(Compare(*y, *v, d));
                        pending.push(Compare(*x, *u, d));
                        pending.push(Heads(*c, *k, d));
                    }
                    (Neutral::App(p, f, x), Neutral::App(q, g, y)) if p == q => {
                        pending.push(Compare(*x, *y, d));
                        pending.push(Heads(*f, *g, d));
                    }
                    (Neutral::Fst(x), Neutral::Fst(y)) | (Neutral::Snd(x), Neutral::Snd(y)) => {
                        pending.push(Heads(*x, *y, d))
                    }
                    (Neutral::Ind(m, z, s, t), Neutral::Ind(n, w, r, u)) => {
                        pending.push(Heads(*t, *u, d));
                        pending.push(Compare(*s, *r, d));
                        pending.push(Compare(*z, *w, d));
                        pending.push(Compare(*m, *n, d));
                    }
                    (Neutral::J(m, b, t), Neutral::J(n, c, u)) => {
                        pending.push(Heads(*t, *u, d));
                        pending.push(Compare(*b, *c, d));
                        pending.push(Compare(*m, *n, d));
                    }
                    _ => return false,
                }
                continue;
            }
            Compare(x, y, d) => (x, y, d),
        };
        // A postorder marker is reached only if all children succeeded.
        if let (Value::Meta(..), Value::Meta(..)) = (&a, &b) {
            if let (Some(m), Some(n)) = (identity(&a, turbine), identity(&b, turbine)) {
                let key = (m, n, d);
                if equal.contains(&key) {
                    continue;
                }
                pending.push(Remember(key, generation));
            }
        }
        let a = turbine.force(ast, a);
        let b = turbine.force(ast, b);
        // Push siblings in reverse to preserve left-to-right solution order.
        match (a, b) {
            (Value::Meta(m, x), Value::Meta(n, y)) if m == n && x.len() == y.len() => {
                pending.extend(x.into_iter().zip(y).rev().map(|(x, y)| Compare(x, y, d)));
            }
            (Value::Meta(m, sp), val) | (val, Value::Meta(m, sp)) => {
                if Checker::assign_meta(ast, m, &sp, &val, d, turbine) {
                    val.discard();
                } else {
                    let Value::Meta(n, other) = val else {
                        val.discard();
                        return false;
                    };
                    if !Checker::assign_meta(ast, n, &other, &Value::Meta(m, sp), d, turbine) {
                        return false;
                    }
                }
                generation += 1;
                equal.clear();
            }
            (Value::Unit, Value::Unit)
            | (Value::UnitType, Value::UnitType)
            | (Value::NatType, Value::NatType)
            | (Value::Zero, Value::Zero)
            | (Value::Bool, Value::Bool)
            | (Value::True, Value::True)
            | (Value::False, Value::False) => {}
            (Value::Universe(i), Value::Universe(j)) if i == j => {}
            (
                x @ (Value::Succ(_) | Value::SuccRun(..)),
                y @ (Value::Succ(_) | Value::SuccRun(..)),
            ) => {
                let (l, u) = x.successors();
                let (r, v) = y.successors();
                let common = l.min(r);
                pending.push(Compare(
                    Value::prefix(l - common, u.clone()),
                    Value::prefix(r - common, v.clone()),
                    d,
                ));
            }
            (Value::Refl(x), Value::Refl(y)) => pending.push(Compare(*x, *y, d)),
            (Value::IdType(t, l, r), Value::IdType(u, x, y)) => {
                pending.push(Compare(*r, *y, d));
                pending.push(Compare(*l, *x, d));
                pending.push(Compare(*t, *u, d));
            }
            (Value::Pair(x, y), Value::Pair(u, v)) => {
                pending.push(Compare(*y, *v, d));
                pending.push(Compare(*x, *u, d));
            }
            (Value::Sigma(q, x, c), Value::Sigma(r, y, e)) if q == r => {
                pending.push(Bodies(c, e, d));
                pending.push(Compare(*x, *y, d));
            }
            (Value::Pi(p, q, x, c), Value::Pi(o, r, y, e)) if p == o && q == r => {
                pending.push(Bodies(c, e, d));
                pending.push(Compare(*x, *y, d));
            }
            (Value::Lam(p, q, c), Value::Lam(o, r, e)) if p == o && q == r => {
                pending.push(Bodies(c, e, d))
            }
            (Value::Lam(p, _, c), Value::Neutral(n)) => {
                let var = Value::Neutral(Neutral::Var(Level(d)));
                let x = c.instantiate(ast, var.clone(), Some(turbine));
                let y = Value::Neutral(Neutral::App(p, Box::new(n), Box::new(var)));
                pending.push(Compare(x, y, d + 1));
            }
            (Value::Neutral(n), Value::Lam(p, _, c)) => {
                let var = Value::Neutral(Neutral::Var(Level(d)));
                let y = c.instantiate(ast, var.clone(), Some(turbine));
                let x = Value::Neutral(Neutral::App(p, Box::new(n), Box::new(var)));
                pending.push(Compare(x, y, d + 1));
            }
            (Value::Neutral(n), Value::Neutral(m)) => pending.push(Heads(n, m, d)),
            _ => return false,
        }
    }
    true
}
