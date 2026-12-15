//! Specialize known functions and pairs before scalar C emission. Every
//! residual term carries one usage count per runtime level.
use super::{CodegenError, CompileError, Quantity, RuntimeTerm as T};
use alloc::{boxed::Box, vec, vec::Vec};

#[derive(Clone, Copy)]
enum Binding<'a> {
    Local(usize),
    // A non-scalar argument must keep its lexical environment at the call site.
    Static(&'a T, &'a [Self]),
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

enum Failure {
    NeedsEliminator,
    Unsupported(&'static str),
}

type ResultTerm = Result<Scalar, Failure>;

// Bound both higher-order expansion and recursive traversal. Never fall back to
// unverified code if specialization would exceed the available work budget.
struct Lower {
    remaining: usize,
}

impl Lower {
    fn scalar<'a>(
        &mut self,
        term: &'a T,
        env: &'a [Binding<'a>],
        ops: &[Op<'a>],
        depth: usize,
        fuel: usize,
    ) -> ResultTerm {
        use Failure::*;
        if self.remaining == 0 || fuel == 0 {
            return Err(Unsupported("static specialization limit exceeded"));
        }
        self.remaining -= 1;
        let next = fuel - 1;
        match term {
            T::App(function, arg) => {
                let mut pending = ops.to_vec();
                match self.scalar(arg, env, &[], depth, next) {
                    Ok(arg) => {
                        // Keep a scalar let-binding so even a repeated argument is
                        // evaluated only once. The callee cannot capture the caller's locals.
                        pending.push(Op::Apply(Binding::Local(depth)));
                        let mut body = self.scalar(function, env, &pending, depth + 1, next)?;
                        let count = body
                            .uses
                            .pop()
                            .ok_or(Unsupported("missing argument level"))?;
                        for (slot, value) in body.uses.iter_mut().zip(arg.uses) {
                            *slot = slot.plus(value.times(count));
                        }
                        body.term =
                            T::App(Box::new(T::Lam(Box::new(body.term))), Box::new(arg.term));
                        Ok(body)
                    }
                    Err(NeedsEliminator) => {
                        pending.push(Op::Apply(Binding::Static(arg, env)));
                        self.scalar(function, env, &pending, depth, next)
                    }
                    Err(error) => Err(error),
                }
            }
            T::Lam(body) => {
                let Some((Op::Apply(arg), rest)) = ops.split_last() else {
                    return Err(NeedsEliminator);
                };
                let mut inner = env.to_vec();
                inner.push(*arg);
                self.scalar(body, &inner, rest, depth, next)
            }
            T::Fst(pair) | T::Snd(pair) => {
                let mut pending = ops.to_vec();
                pending.push(if matches!(term, T::Fst(_)) {
                    Op::First
                } else {
                    Op::Second
                });
                self.scalar(pair, env, &pending, depth, next)
            }
            T::Pair(a, b) => match ops.split_last() {
                Some((Op::First, rest)) => self.scalar(a, env, rest, depth, next),
                Some((Op::Second, rest)) => self.scalar(b, env, rest, depth, next),
                _ => Err(NeedsEliminator),
            },
            T::Var(i) => match env.get(*i) {
                Some(Binding::Static(value, saved)) => self.scalar(value, saved, ops, depth, next),
                Some(Binding::Local(level)) if ops.is_empty() && *level < depth => {
                    let mut uses = vec![Quantity::Zero; depth];
                    uses[*level] = Quantity::One;
                    Ok(Scalar {
                        term: T::Var(*level),
                        uses,
                    })
                }
                _ => Err(Unsupported("invalid scalar variable or application")),
            },
            T::If { cond, conseq, alt } => {
                let mut test = self.scalar(cond, env, &[], depth, next)?;
                let yes = self.scalar(conseq, env, ops, depth, next)?;
                let no = self.scalar(alt, env, ops, depth, next)?;
                for ((total, a), b) in test.uses.iter_mut().zip(yes.uses).zip(no.uses) {
                    *total = total.plus(a.branch(b));
                }
                test.term = T::If {
                    cond: Box::new(test.term),
                    conseq: Box::new(yes.term),
                    alt: Box::new(no.term),
                };
                Ok(test)
            }
            _ if !ops.is_empty() => Err(Unsupported("non-scalar elimination")),
            T::NatRec { base, step, target } => {
                let mut result = self.scalar(target, env, &[], depth, next)?;
                let base = self.scalar(base, env, &[], depth, next)?;
                let args = [
                    Op::Apply(Binding::Local(depth + 1)),
                    Op::Apply(Binding::Local(depth)),
                ];
                let step = self.scalar(step, env, &args, depth + 2, next)?;
                let accumulator = step.uses[depth + 1];
                for ((slot, b), s) in result.uses.iter_mut().zip(base.uses).zip(step.uses) {
                    *slot = slot.plus(b.fold_usage(s, accumulator));
                }
                result.term = T::NatRec {
                    base: Box::new(base.term),
                    step: Box::new(T::Lam(Box::new(T::Lam(Box::new(step.term))))),
                    target: Box::new(result.term),
                };
                Ok(result)
            }
            T::Succ(arg) => {
                let mut value = self.scalar(arg, env, &[], depth, next)?;
                value.term = T::Succ(Box::new(value.term));
                Ok(value)
            }
            T::Bool(_) | T::Nat(_) | T::Unit | T::Erased => Ok(Scalar {
                term: term.clone(),
                uses: vec![Quantity::Zero; depth],
            }),
            T::Closure(..) => Err(Unsupported("runtime closure")),
        }
    }
}

pub(super) fn specialize(term: &T, quantities: &[Quantity]) -> Result<T, CompileError> {
    // Apply the export's parameters in runtime order, including for partial applications.
    let ops: Vec<_> = (0..quantities.len())
        .rev()
        .map(|i| Op::Apply(Binding::Local(i)))
        .collect();
    let mut lower = Lower { remaining: 65_536 };
    let value = lower
        .scalar(
            term,
            &[],
            &ops,
            quantities.len(),
            super::codegen::MAX_C_DEPTH,
        )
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
        let check = |remaining, depth| Lower { remaining }.scalar(&term, &[], &[], 0, depth);
        assert!(check(4, 2).is_ok());
        for result in [check(3, 2), check(4, 1)] {
            assert!(matches!(
                result,
                Err(Failure::Unsupported("static specialization limit exceeded"))
            ));
        }
    }
}
