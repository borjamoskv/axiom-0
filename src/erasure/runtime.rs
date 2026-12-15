use super::{Box, RuntimeTerm as R};
use crate::stack::Stack;

use alloc::borrow::Cow::{self, Borrowed, Owned};

// Borrow input subtrees, including untaken branches. Beta reduction and
// induction also schedule owned terms that are built during evaluation.
enum Frame<'a> {
    Visit(Cow<'a, R>),
    Succ,
    Project(bool),
    Argument(Cow<'a, R>),
    Call(R),
    Restore(Cow<'a, [R]>),
    Branch(Cow<'a, R>, Cow<'a, R>),
    Second(Cow<'a, R>),
    Pair(R),
    Recur(Cow<'a, R>, Cow<'a, R>),
    Base(Cow<'a, R>, u64),
    Step(R, u64),
    Fold(R, u64, u64),
}

/// Evaluate an extracted term with explicit continuations for calls and folds.
pub fn eval_runtime(term: &R, env: &[R]) -> R {
    use Frame::*;
    let mut work = Stack::<_, 8>::new();
    let mut env = Borrowed(env);
    let mut value = R::Unit;
    work.push(Visit(Borrowed(term)));
    while let Some(frame) = work.pop() {
        value = match frame {
            Visit(Borrowed(t)) => {
                match t {
                    R::Succ(x) => work.extend([Succ, Visit(Borrowed(x))]),
                    R::Fst(p) => work.extend([Project(true), Visit(Borrowed(p))]),
                    R::Snd(p) => work.extend([Project(false), Visit(Borrowed(p))]),
                    R::App(f, a) => work.extend([Argument(Borrowed(a)), Visit(Borrowed(f))]),
                    R::Pair(a, b) => work.extend([Second(Borrowed(b)), Visit(Borrowed(a))]),
                    R::If { cond, conseq, alt } => work.extend([
                        Branch(Borrowed(conseq), Borrowed(alt)),
                        Visit(Borrowed(cond)),
                    ]),
                    R::NatRec { base, step, target } => work.extend([
                        Recur(Borrowed(base), Borrowed(step)),
                        Visit(Borrowed(target)),
                    ]),
                    _ => work.push(Visit(Owned(t.clone()))),
                }
                continue;
            }
            Visit(Owned(t)) => match t {
                R::Erased => R::Unit,
                R::Var(i) => env.get(i).cloned().unwrap_or(t),
                R::Lam(body) => R::Closure(body, env.to_vec()),
                R::Succ(x) => {
                    work.extend([Succ, Visit(Owned(*x))]);
                    continue;
                }
                R::Fst(p) => {
                    work.extend([Project(true), Visit(Owned(*p))]);
                    continue;
                }
                R::Snd(p) => {
                    work.extend([Project(false), Visit(Owned(*p))]);
                    continue;
                }
                R::App(f, a) => {
                    work.extend([Argument(Owned(*a)), Visit(Owned(*f))]);
                    continue;
                }
                R::Pair(a, b) => {
                    work.extend([Second(Owned(*b)), Visit(Owned(*a))]);
                    continue;
                }
                R::If { cond, conseq, alt } => {
                    work.extend([Branch(Owned(*conseq), Owned(*alt)), Visit(Owned(*cond))]);
                    continue;
                }
                R::NatRec { base, step, target } => {
                    work.extend([Recur(Owned(*base), Owned(*step)), Visit(Owned(*target))]);
                    continue;
                }
                R::Closure(..) | R::Unit | R::Nat(_) | R::Bool(_) => t,
            },
            Succ => match value {
                R::Nat(n) => R::Nat(n.saturating_add(1)),
                other => R::Succ(Box::new(other)),
            },
            Project(first) => match value {
                R::Pair(a, b) => {
                    if first {
                        *a
                    } else {
                        *b
                    }
                }
                v if v.is_stuck() => {
                    if first {
                        R::Fst(Box::new(v))
                    } else {
                        R::Snd(Box::new(v))
                    }
                }
                v => v,
            },
            Argument(arg) => {
                work.extend([Call(value), Visit(arg)]);
                R::Unit
            }
            Call(f) => {
                let (body, mut captured) = match f {
                    R::Closure(body, captured) => (body, captured),
                    R::Lam(body) => (body, env.to_vec()),
                    other => {
                        value = R::App(Box::new(other), Box::new(value));
                        continue;
                    }
                };
                captured.push(value);
                work.extend([
                    Restore(core::mem::replace(&mut env, Owned(captured))),
                    Visit(Owned(*body)),
                ]);
                R::Unit
            }
            Restore(saved) => {
                env = saved;
                continue;
            }
            Branch(conseq, alt) => match value {
                R::Bool(b) => {
                    work.push(Visit(if b { conseq } else { alt }));
                    continue;
                }
                v => R::If {
                    cond: Box::new(v),
                    conseq: Box::new(conseq.into_owned()),
                    alt: Box::new(alt.into_owned()),
                },
            },
            Second(b) => {
                work.extend([Pair(value), Visit(b)]);
                R::Unit
            }
            Pair(a) => R::Pair(Box::new(a), Box::new(value)),
            Recur(base, step) => match value {
                R::Nat(n) => {
                    if n != 0 {
                        work.push(Base(step, n))
                    }
                    work.push(Visit(base));
                    continue;
                }
                v => R::NatRec {
                    base: Box::new(base.into_owned()),
                    step: Box::new(step.into_owned()),
                    target: Box::new(v),
                },
            },
            Base(step, n) => {
                work.extend([Step(value, n), Visit(step)]);
                R::Unit
            }
            Step(acc, n) => {
                work.push(Fold(value, 0, n));
                acc
            }
            Fold(step, i, n) => {
                let f = R::App(Box::new(step.clone()), Box::new(R::Nat(i)));
                if i + 1 < n {
                    work.push(Fold(step, i + 1, n))
                }
                work.push(Visit(Owned(R::App(Box::new(f), Box::new(value)))));
                R::Unit
            }
        }
    }
    value
}

// Runtime terms also enter through the public interpreter without passing
// through the AST depth check. Copy their children using destination slots.
impl Clone for R {
    fn clone(&self) -> Self {
        let mut result = R::Unit;
        let mut work = Stack::<_, 8>::new();
        work.push((self, &mut result));
        let slot = || Box::new(R::Unit);
        while let Some((source, dest)) = work.pop() {
            *dest = match source {
                R::Erased => R::Erased,
                R::Unit => R::Unit,
                R::Bool(b) => R::Bool(*b),
                R::Nat(n) => R::Nat(*n),
                R::Var(i) => R::Var(*i),
                R::Succ(_) => R::Succ(slot()),
                R::Lam(_) => R::Lam(slot()),
                R::Fst(_) => R::Fst(slot()),
                R::Snd(_) => R::Snd(slot()),
                R::Closure(_, env) => R::Closure(slot(), (0..env.len()).map(|_| R::Unit).collect()),
                R::App(..) => R::App(slot(), slot()),
                R::Pair(..) => R::Pair(slot(), slot()),
                R::If { .. } => R::If {
                    cond: slot(),
                    conseq: slot(),
                    alt: slot(),
                },
                R::NatRec { .. } => R::NatRec {
                    base: slot(),
                    step: slot(),
                    target: slot(),
                },
            };
            match (source, dest) {
                (R::Succ(a), R::Succ(x))
                | (R::Lam(a), R::Lam(x))
                | (R::Fst(a), R::Fst(x))
                | (R::Snd(a), R::Snd(x)) => work.push((a, x)),
                (R::Closure(a, b), R::Closure(x, y)) => {
                    work.push((a, x));
                    work.extend(b.iter().zip(y));
                }
                (R::Pair(a, b), R::Pair(x, y)) | (R::App(a, b), R::App(x, y)) => {
                    work.push((a, x));
                    work.push((b, y));
                }
                (
                    R::If {
                        cond: a,
                        conseq: b,
                        alt: c,
                    },
                    R::If {
                        cond: x,
                        conseq: y,
                        alt: z,
                    },
                )
                | (
                    R::NatRec {
                        base: a,
                        step: b,
                        target: c,
                    },
                    R::NatRec {
                        base: x,
                        step: y,
                        target: z,
                    },
                ) => {
                    work.push((a, x));
                    work.push((b, y));
                    work.push((c, z));
                }
                _ => {}
            }
        }
        result
    }
}
