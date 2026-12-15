//! Iterative specialization. Bindings and pending eliminations are persistent
//! paths. A static argument keeps the index of its original lexical scope.
use super::{CodegenError, CompileError, Quantity, RuntimeTerm as T};
use crate::stack::Stack;
use alloc::{boxed::Box, vec, vec::Vec};

#[derive(Clone, Copy)]
enum Binding<'a> {
    Local(usize),
    Static(&'a T, usize),
}

#[derive(Clone, Copy)]
enum Op<'a> {
    Apply(Binding<'a>),
    First,
    Second,
}

struct Scalar {
    term: T,
    uses: Vec<Quantity>,
}

#[derive(Clone, Copy)]
enum Failure {
    NeedsEliminator,
    Unsupported(&'static str),
}

type ResultTerm = Result<Scalar, Failure>;

struct Lower {
    remaining: usize,
}

// Zero is the empty path. Children share the tail rather than copying the
// context at every binder. Popping an extension reclaims its slot.
#[derive(Clone, Copy)]
struct Scope {
    env: usize,
    ops: usize,
    depth: usize,
    fuel: usize,
}

enum Frame<'a> {
    Visit(&'a T, Scope),
    Argument(&'a T, &'a T, Scope, usize),
    Apply,
    Then(&'a T, Scope),
    Else(&'a T, Scope),
    Branch,
    Fold,
    Step(&'a T, Scope),
    Succ(usize),
    Unbind,
    PopOp,
}

impl Lower {
    fn scalar(&mut self, term: &T, depth: usize, fuel: usize) -> ResultTerm {
        use Failure::*;
        use Frame::*;
        let invalid = Unsupported("invalid specialization frame");
        let mut env: Vec<(Binding<'_>, usize, usize)> = Vec::new();
        // Apply export parameters in runtime order, including for partial applications.
        let mut ops: Vec<_> = (0..depth)
            .rev()
            .enumerate()
            .map(|(i, level)| (Op::Apply(Binding::Local(level)), i))
            .collect();
        let mut work = Stack::<_, 8>::new();
        let mut values = Stack::<Scalar, 8>::new();
        work.push(Visit(
            term,
            Scope {
                env: 0,
                ops: ops.len(),
                depth,
                fuel,
            },
        ));
        // Only a call argument can recover from NeedsEliminator. Unwind
        // through its pending siblings and discard their partial results.
        let mut blocked = false;
        while let Some(frame) = work.pop() {
            match frame {
                Unbind => {
                    env.pop();
                    continue;
                }
                PopOp => {
                    ops.pop();
                    continue;
                }
                Argument(function, arg, mut scope, checkpoint) => {
                    let binding = if blocked {
                        blocked = false;
                        while values.len() > checkpoint {
                            values.pop();
                        }
                        Binding::Static(arg, scope.env)
                    } else {
                        work.push(Apply);
                        let level = scope.depth;
                        scope.depth += 1;
                        Binding::Local(level)
                    };
                    ops.push((Op::Apply(binding), scope.ops));
                    scope.ops = ops.len();
                    work.extend([PopOp, Visit(function, scope)]);
                }
                _ if blocked => continue,
                Visit(t, mut scope) => {
                    if self.remaining == 0 || scope.fuel == 0 {
                        return Err(Unsupported("static specialization limit exceeded"));
                    }
                    self.remaining -= 1;
                    scope.fuel -= 1;
                    let depth = scope.depth;
                    let op = scope.ops.checked_sub(1).and_then(|i| ops.get(i)).copied();
                    match t {
                        T::App(function, arg) => {
                            work.extend([
                                Argument(function, arg, scope, values.len()),
                                Visit(arg, Scope { ops: 0, ..scope }),
                            ]);
                        }
                        T::Lam(body) => {
                            let Some((Op::Apply(binding), rest)) = op else {
                                blocked = true;
                                continue;
                            };
                            let level = scope.env.checked_sub(1).map_or(0, |i| env[i].2 + 1);
                            env.push((binding, scope.env, level));
                            work.extend([
                                Unbind,
                                Visit(
                                    body,
                                    Scope {
                                        env: env.len(),
                                        ops: rest,
                                        ..scope
                                    },
                                ),
                            ]);
                        }
                        T::Fst(pair) | T::Snd(pair) => {
                            let pick = if matches!(t, T::Fst(_)) {
                                Op::First
                            } else {
                                Op::Second
                            };
                            ops.push((pick, scope.ops));
                            work.extend([
                                PopOp,
                                Visit(
                                    pair,
                                    Scope {
                                        ops: ops.len(),
                                        ..scope
                                    },
                                ),
                            ]);
                        }
                        T::Pair(a, b) => match op {
                            Some((Op::First, rest)) => {
                                work.push(Visit(a, Scope { ops: rest, ..scope }))
                            }
                            Some((Op::Second, rest)) => {
                                work.push(Visit(b, Scope { ops: rest, ..scope }))
                            }
                            _ => blocked = true,
                        },
                        T::Var(i) => {
                            let mut cursor = scope.env;
                            let binding = loop {
                                let Some(index) = cursor.checked_sub(1) else {
                                    break None;
                                };
                                let (entry, parent, level) = env[index];
                                if level == *i {
                                    break Some(entry);
                                }
                                cursor = parent;
                            };
                            match binding {
                                Some(Binding::Static(value, saved)) => work.push(Visit(
                                    value,
                                    Scope {
                                        env: saved,
                                        ..scope
                                    },
                                )),
                                Some(Binding::Local(level)) if op.is_none() && level < depth => {
                                    let mut uses = vec![Quantity::Zero; depth];
                                    uses[level] = Quantity::One;
                                    values.push(Scalar {
                                        term: T::Var(level),
                                        uses,
                                    });
                                }
                                _ => {
                                    return Err(Unsupported(
                                        "invalid scalar variable or application",
                                    ));
                                }
                            }
                        }
                        T::If { cond, .. } => {
                            work.extend([Then(t, scope), Visit(cond, Scope { ops: 0, ..scope })])
                        }
                        _ if op.is_some() => return Err(Unsupported("non-scalar elimination")),
                        T::NatRec { base, step, target } => work.extend([
                            Fold,
                            Step(step, scope),
                            Visit(base, scope),
                            Visit(target, scope),
                        ]),
                        T::Succ(arg) => {
                            let mut child = arg.as_ref();
                            let mut count = 1;
                            while let T::Succ(inner) = child {
                                if scope.fuel == 0 || self.remaining == 0 {
                                    return Err(Unsupported(
                                        "static specialization limit exceeded",
                                    ));
                                }
                                scope.fuel -= 1;
                                self.remaining -= 1;
                                count += 1;
                                child = inner;
                            }
                            work.extend([Succ(count), Visit(child, scope)]);
                        }
                        T::Bool(_) | T::Nat(_) | T::Unit | T::Erased => values.push(Scalar {
                            term: t.clone(),
                            uses: vec![Quantity::Zero; depth],
                        }),
                        T::Closure(..) => return Err(Unsupported("runtime closure")),
                    }
                }
                Step(step, scope) => {
                    ops.push((Op::Apply(Binding::Local(scope.depth + 1)), 0));
                    ops.push((Op::Apply(Binding::Local(scope.depth)), ops.len()));
                    work.extend([
                        PopOp,
                        PopOp,
                        Visit(
                            step,
                            Scope {
                                ops: ops.len(),
                                depth: scope.depth + 2,
                                ..scope
                            },
                        ),
                    ]);
                }
                Succ(count) => {
                    let mut value = values.pop().ok_or(invalid)?;
                    for _ in 0..count {
                        value.term = T::Succ(Box::new(value.term));
                    }
                    values.push(value);
                }
                Apply => {
                    let mut body = values.pop().ok_or(invalid)?;
                    let arg = values.pop().ok_or(invalid)?;
                    let count = body
                        .uses
                        .pop()
                        .ok_or(Unsupported("missing argument level"))?;
                    for (slot, value) in body.uses.iter_mut().zip(arg.uses) {
                        *slot = slot.plus(value.times(count));
                    }
                    body.term = T::App(Box::new(T::Lam(Box::new(body.term))), Box::new(arg.term));
                    values.push(body);
                }
                Then(T::If { alt, conseq, .. }, scope) => {
                    work.extend([Else(alt, scope), Visit(conseq, scope)])
                }
                Then(..) => return Err(invalid),
                Else(alt, scope) => work.extend([Branch, Visit(alt, scope)]),
                Branch => {
                    let no = values.pop().ok_or(invalid)?;
                    let yes = values.pop().ok_or(invalid)?;
                    let mut test = values.pop().ok_or(invalid)?;
                    for ((total, a), b) in test.uses.iter_mut().zip(yes.uses).zip(no.uses) {
                        *total = total.plus(a.branch(b));
                    }
                    test.term = T::If {
                        cond: Box::new(test.term),
                        conseq: Box::new(yes.term),
                        alt: Box::new(no.term),
                    };
                    values.push(test);
                }
                Fold => {
                    let step = values.pop().ok_or(invalid)?;
                    let base = values.pop().ok_or(invalid)?;
                    let mut result = values.pop().ok_or(invalid)?;
                    let accumulator = *step.uses.last().ok_or(invalid)?;
                    for ((slot, b), s) in result.uses.iter_mut().zip(base.uses).zip(step.uses) {
                        *slot = slot.plus(b.fold_usage(s, accumulator));
                    }
                    result.term = T::NatRec {
                        base: Box::new(base.term),
                        step: Box::new(T::Lam(Box::new(T::Lam(Box::new(step.term))))),
                        target: Box::new(result.term),
                    };
                    values.push(result);
                }
            }
        }
        if blocked {
            return Err(NeedsEliminator);
        }
        values.pop().ok_or(invalid)
    }
}

pub(super) fn specialize(term: &T, quantities: &[Quantity]) -> Result<T, CompileError> {
    let mut lower = Lower { remaining: 65_536 };
    let value = lower
        .scalar(term, quantities.len(), super::codegen::MAX_C_DEPTH)
        .map_err(|error| {
            let reason = match error {
                Failure::NeedsEliminator => "function or pair escapes scalar specialization",
                Failure::Unsupported(reason) => reason,
            };
            CompileError::Backend(CodegenError::UnsupportedTerm(reason))
        })?;
    for (parameter, (&declared, observed)) in quantities.iter().zip(value.uses).enumerate() {
        if !declared.permits(observed) {
            return Err(CompileError::RuntimeUsage {
                parameter,
                observed,
            });
        }
    }
    Ok(value.term)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_is_shared_across_branches_and_depth_is_path_local() {
        let term = T::If {
            cond: Box::new(T::Bool(true)),
            conseq: Box::new(T::Nat(1)),
            alt: Box::new(T::Nat(0)),
        };
        let check = |remaining, depth| Lower { remaining }.scalar(&term, 0, depth);
        assert!(check(4, 2).is_ok());
        for result in [check(3, 2), check(4, 1)] {
            assert!(matches!(
                result,
                Err(Failure::Unsupported("static specialization limit exceeded"))
            ));
        }
    }
}
