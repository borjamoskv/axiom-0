//! Iterative evaluation and head reduction. A pending elimination retains its
//! arguments below the target on the value stack. Resuming a solved head uses
//! the same elimination rules as evaluating the original expression.
use super::{Closure, Neutral, Value, stuck_head};
#[cfg(feature = "std")]
use crate::ast::MetaId;
use crate::ast::{Ast, Expr, ExprId, Level, Plicity, Quantity};
use crate::stack::Stack;
use crate::turbine::TurbineEngine;
use alloc::{boxed::Box, rc::Rc, vec::Vec};

#[derive(Clone)]
enum Env<'a> {
    Input(&'a [Value]),
    Local(Rc<Vec<Value>>),
}

impl Env<'_> {
    fn values(&self) -> &[Value] {
        match self {
            Self::Input(env) => env,
            Self::Local(env) => env,
        }
    }
}

#[derive(Clone, Copy)]
enum Op {
    App(Plicity),
    Fst,
    Snd,
    If,
    Ind(u128),
    J,
}

enum Task<'a> {
    Eval(ExprId, Env<'a>),
    Branch(ExprId, ExprId, Env<'a>),
    Push(Value),
    Swap,
    Pair,
    Id,
    Refl,
    Succ(u128),
    Pi(Option<Plicity>, Quantity, Closure),
    Force,
    Eliminate(Op, bool),
    // Keep the two large operands on the value stack, not in every frame.
    Fold {
        index: u128,
        count: u128,
    },
    #[cfg(feature = "std")]
    Substitute(Value, Rc<Vec<Value>>),
    #[cfg(feature = "std")]
    Meta(MetaId, usize),
    #[cfg(feature = "std")]
    Rebind(Binder, ExprId, usize),
}

struct Machine<'a> {
    ast: &'a Ast,
    #[cfg(feature = "std")]
    turbine: Option<&'a TurbineEngine>,
    tasks: Stack<Task<'a>, 8>,
    values: Stack<Value, 4>,
}

pub(super) fn eval(
    ast: &Ast,
    expr: ExprId,
    env: &[Value],
    turbine: Option<&TurbineEngine>,
) -> Value {
    Machine::new(ast, turbine).run(Task::Eval(expr, Env::Input(env)))
}

pub(super) fn apply(
    ast: &Ast,
    p: Plicity,
    fun: Value,
    arg: Value,
    turbine: Option<&TurbineEngine>,
) -> Value {
    let mut machine = Machine::new(ast, turbine);
    machine.values.push(arg);
    machine.values.push(fun);
    machine.tasks.push(Task::Eliminate(Op::App(p), false));
    machine.run(Task::Force)
}

#[cfg(feature = "std")]
pub(super) fn force(ast: &Ast, value: Value, turbine: &TurbineEngine) -> Value {
    if !matches!(value, Value::Meta(..) | Value::Neutral(_)) {
        return value;
    }
    let mut machine = Machine::new(ast, Some(turbine));
    machine.values.push(value);
    machine.run(Task::Force)
}

impl<'a> Machine<'a> {
    fn new(ast: &'a Ast, turbine: Option<&'a TurbineEngine>) -> Self {
        #[cfg(not(feature = "std"))]
        let _ = turbine;
        Self {
            ast,
            #[cfg(feature = "std")]
            turbine,
            tasks: Stack::new(),
            values: Stack::new(),
        }
    }

    fn run(mut self, first: Task<'a>) -> Value {
        let mut task = first;
        loop {
            if self.execute(task).is_none() {
                return Value::Unit;
            }
            match self.tasks.pop() {
                Some(next) => task = next,
                None => return self.values.pop().unwrap_or(Value::Unit),
            }
        }
    }

    fn execute(&mut self, task: Task<'a>) -> Option<()> {
        use Task::*;
        let value = match task {
            Eval(id, env) => return self.expression(id, env),
            Push(value) => value,
            Force => {
                #[cfg(feature = "std")]
                if let Some(turbine) = self.turbine {
                    self.force_head(turbine)?;
                }
                return Some(());
            }
            Swap => {
                let top = self.values.pop()?;
                let below = self.values.pop()?;
                self.values.push(top);
                self.values.push(below);
                return Some(());
            }
            Branch(yes, no, env) => {
                match self.values.pop()? {
                    Value::True => self.tasks.push(Eval(yes, env)),
                    Value::False => self.tasks.push(Eval(no, env)),
                    v @ (Value::Meta(..) | Value::Neutral(_)) => {
                        self.tasks.push(Eliminate(Op::If, false));
                        self.tasks.push(Push(v));
                        self.tasks.push(Eval(no, env.clone()));
                        self.tasks.push(Eval(yes, env));
                    }
                    other => self.values.push(other),
                }
                return Some(());
            }
            Pair => {
                let b = self.values.pop()?;
                Value::Pair(Box::new(self.values.pop()?), Box::new(b))
            }
            Id => {
                let b = self.values.pop()?;
                let a = self.values.pop()?;
                Value::IdType(Box::new(self.values.pop()?), Box::new(a), Box::new(b))
            }
            Refl => Value::Refl(Box::new(self.values.pop()?)),
            Succ(count) => self.values.pop()?.add_successors(count),
            Pi(p, q, c) => {
                let dom = Box::new(self.values.pop()?);
                match p {
                    Some(p) => Value::Pi(p, q, dom, c),
                    None => Value::Sigma(q, dom, c),
                }
            }
            Eliminate(op, resume) => return self.eliminate(op, resume),
            Fold { index, count } => {
                let result = self.values.pop()?;
                let tail = self.values.pop()?;
                let step = self.values.pop()?;
                let (fun, base) = if index + 1 < count {
                    let pair = (step.clone(), tail.clone());
                    self.values.push(step);
                    self.values.push(tail);
                    self.tasks.push(Fold {
                        index: index + 1,
                        count,
                    });
                    pair
                } else {
                    (step, tail)
                };
                self.values.push(result);
                let pred = Value::prefix(index, base);
                // The previous result remains below the step applied to the predecessor.
                self.schedule(Op::App(Plicity::Explicit));
                self.schedule(Op::App(Plicity::Explicit));
                self.values.push(pred);
                self.values.push(fun);
                return Some(());
            }
            #[cfg(feature = "std")]
            Substitute(v, spine) => return self.substitute(v, spine),
            #[cfg(feature = "std")]
            Meta(id, n) => Value::Meta(id, self.values.take_last(n)?),
            #[cfg(feature = "std")]
            Rebind(binder, body, n) => {
                let env = self.values.take_last(n)?;
                let c = super::Closure { env, body };
                match binder {
                    Binder::Lambda(p, q) => Value::Lam(p, q, c),
                    Binder::Type(p, q) => {
                        self.tasks.push(Pi(p, q, c));
                        return Some(());
                    }
                }
            }
        };
        self.values.push(value);
        Some(())
    }

    fn schedule(&mut self, op: Op) {
        self.tasks.push(Task::Eliminate(op, false));
        #[cfg(feature = "std")]
        if self.turbine.is_some() {
            self.tasks.push(Task::Force);
        }
    }

    fn expression(&mut self, id: ExprId, env: Env<'a>) -> Option<()> {
        use Task::*;
        let Ok(node) = self.ast.expr(id) else {
            self.values.push(Value::Unit);
            return Some(());
        };
        match node {
            Expr::Var(l) => self.values.push(
                env.values()
                    .get(l.0)
                    .cloned()
                    .unwrap_or(Value::Neutral(Neutral::Var(l))),
            ),
            Expr::Unit => self.values.push(Value::Unit),
            Expr::UnitType => self.values.push(Value::UnitType),
            Expr::Bool => self.values.push(Value::Bool),
            Expr::True => self.values.push(Value::True),
            Expr::False => self.values.push(Value::False),
            Expr::NatType => self.values.push(Value::NatType),
            Expr::Zero => self.values.push(Value::Zero),
            Expr::Universe(i) => self.values.push(Value::Universe(i)),
            Expr::Meta(id) => self.values.push(Value::Meta(id, Vec::new())),
            Expr::Hole => {
                #[cfg(feature = "std")]
                if let Some(t) = self.turbine {
                    let meta = t
                        .expr_to_meta
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&id)
                        .copied();
                    if let Some(m) = meta {
                        self.values.push(Value::Meta(m, env.values().to_vec()));
                        return Some(());
                    }
                }
                self.values
                    .push(Value::Neutral(Neutral::Var(Level(usize::MAX))));
            }
            Expr::If { cond, conseq, alt } => {
                self.tasks.push(Branch(conseq, alt, env.clone()));
                self.tasks.push(Force);
                self.tasks.push(Eval(cond, env));
            }
            Expr::Pi {
                quantity,
                domain,
                codomain,
                ..
            }
            | Expr::Sigma {
                quantity,
                domain,
                codomain,
            } => {
                let p = if let Expr::Pi { plicity, .. } = node {
                    Some(plicity)
                } else {
                    None
                };
                self.tasks.push(Pi(
                    p,
                    quantity,
                    super::Closure {
                        env: env.values().to_vec(),
                        body: codomain,
                    },
                ));
                self.tasks.push(Eval(domain, env));
            }
            Expr::Lambda {
                plicity,
                quantity,
                body,
            } => self.values.push(Value::Lam(
                plicity,
                quantity,
                super::Closure {
                    env: env.values().to_vec(),
                    body,
                },
            )),
            Expr::Pair { first, second } => {
                self.tasks.push(Pair);
                self.tasks.push(Eval(second, env.clone()));
                self.tasks.push(Eval(first, env));
            }
            Expr::Fst(body) | Expr::Snd(body) => {
                self.schedule(if matches!(node, Expr::Fst(_)) {
                    Op::Fst
                } else {
                    Op::Snd
                });
                self.tasks.push(Eval(body, env));
            }
            Expr::App {
                plicity,
                function,
                argument,
            } => {
                self.schedule(Op::App(plicity));
                self.tasks.push(Swap);
                self.tasks.push(Eval(argument, env.clone()));
                #[cfg(feature = "std")]
                if let Some(t) = self.turbine {
                    let ids = t
                        .inserted_implicits
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&id)
                        .cloned();
                    for meta in ids.into_iter().flatten().rev() {
                        self.schedule(Op::App(Plicity::Implicit));
                        self.tasks.push(Swap);
                        self.tasks
                            .push(Push(Value::Meta(meta, env.values().to_vec())));
                    }
                }
                self.tasks.push(Eval(function, env));
            }
            Expr::Ann { term, .. } => self.tasks.push(Eval(term, env)),
            Expr::Succ(mut n) => {
                let mut count = 1;
                while let Ok(Expr::Succ(next)) = self.ast.expr(n) {
                    count += 1;
                    n = next;
                }
                self.tasks.push(Succ(count));
                self.tasks.push(Eval(n, env));
            }
            Expr::Ind { mot, z, s, target } => {
                self.schedule(Op::Ind(0));
                for child in [target, s, z, mot] {
                    self.tasks.push(Eval(child, env.clone()));
                }
            }
            Expr::J { mot, base, target } => {
                self.schedule(Op::J);
                for child in [target, base, mot] {
                    self.tasks.push(Eval(child, env.clone()));
                }
            }
            Expr::IdType { ty, lhs, rhs } => {
                self.tasks.push(Id);
                for child in [rhs, lhs, ty] {
                    self.tasks.push(Eval(child, env.clone()));
                }
            }
            Expr::Refl(x) => {
                self.tasks.push(Refl);
                self.tasks.push(Eval(x, env));
            }
        }
        Some(())
    }

    fn eliminate(&mut self, op: Op, resume: bool) -> Option<()> {
        let target = self.values.pop()?;
        // Never re-force a rebuilt stuck head: it has already been inspected.
        if resume && !matches!(target, Value::Meta(..) | Value::Neutral(_)) {
            self.tasks.push(Task::Force);
        }
        let value = match op {
            Op::App(p) => {
                let arg = self.values.pop()?;
                match stuck_head(target) {
                    Ok(head) => Value::Neutral(Neutral::App(p, Box::new(head), Box::new(arg))),
                    Err(Value::Lam(_, _, mut c)) => {
                        c.env.push(arg);
                        self.tasks
                            .push(Task::Eval(c.body, Env::Local(Rc::new(c.env))));
                        return Some(());
                    }
                    Err(other) => other,
                }
            }
            Op::Fst | Op::Snd => match stuck_head(target) {
                Ok(head) => Value::Neutral(if matches!(op, Op::Fst) {
                    Neutral::Fst(Box::new(head))
                } else {
                    Neutral::Snd(Box::new(head))
                }),
                Err(Value::Pair(a, b)) => {
                    if matches!(op, Op::Fst) {
                        b.discard();
                        *a
                    } else {
                        a.discard();
                        *b
                    }
                }
                Err(other) => other,
            },
            Op::If => {
                let no = self.values.pop()?;
                let yes = self.values.pop()?;
                match stuck_head(target) {
                    Ok(head) => {
                        Value::Neutral(Neutral::If(Box::new(head), Box::new(yes), Box::new(no)))
                    }
                    Err(Value::True) => {
                        no.discard();
                        yes
                    }
                    Err(Value::False) => {
                        yes.discard();
                        no
                    }
                    Err(other) => other,
                }
            }
            Op::J => {
                let base = self.values.pop()?;
                let mot = self.values.pop()?;
                match stuck_head(target) {
                    Ok(head) => {
                        Value::Neutral(Neutral::J(Box::new(mot), Box::new(base), Box::new(head)))
                    }
                    Err(Value::Refl(x)) => {
                        x.discard();
                        mot.discard();
                        base
                    }
                    Err(other) => other,
                }
            }
            Op::Ind(count) => {
                if let Value::Succ(_) | Value::SuccRun(..) = target {
                    let (more, tail) = target.successors();
                    self.schedule(Op::Ind(count + more));
                    self.values.push(tail.clone());
                    target.discard();
                    return Some(());
                }
                let step = self.values.pop()?;
                let base = self.values.pop()?;
                let mot = self.values.pop()?;
                if count > 0 {
                    self.values.push(step.clone());
                    self.values.push(target.clone());
                    self.tasks.push(Task::Fold { index: 0, count });
                }
                match stuck_head(target) {
                    Ok(head) => Value::Neutral(Neutral::Ind(
                        Box::new(mot),
                        Box::new(base),
                        Box::new(step),
                        Box::new(head),
                    )),
                    Err(Value::Zero) => base,
                    Err(other) => other,
                }
            }
        };
        self.values.push(value);
        Some(())
    }

    #[cfg(feature = "std")]
    fn force_head(&mut self, turbine: &TurbineEngine) -> Option<()> {
        let mut current = self.values.pop()?;
        loop {
            let (id, spine) = match current {
                Value::Meta(id, spine) | Value::Neutral(Neutral::Meta(id, spine)) => (id, spine),
                Value::Neutral(Neutral::Var(_)) => break,
                Value::Neutral(neutral) => {
                    let (op, head, args) = peel(neutral)?;
                    self.tasks.push(Task::Eliminate(op, true));
                    self.values.extend(args);
                    current = Value::Neutral(head);
                    continue;
                }
                _ => break,
            };
            let Some((solution, substitute)) = turbine.read_solution(id, &spine) else {
                current = Value::Meta(id, spine);
                break;
            };
            if substitute {
                self.tasks.push(Task::Force);
                self.tasks.push(Task::Substitute(solution, Rc::new(spine)));
                return Some(());
            }
            current = solution;
        }
        self.values.push(current);
        Some(())
    }

    // Substitution is simultaneous: a replacement already belongs to the
    // caller. Transform captured environments, never the closure's bound body.
    #[cfg(feature = "std")]
    fn substitute(&mut self, value: Value, spine: Rc<Vec<Value>>) -> Option<()> {
        use Task::*;
        let visit = |v| Substitute(v, Rc::clone(&spine));
        match value {
            Value::Neutral(Neutral::Var(Level(i))) => self.values.push(spine.get(i)?.clone()),
            Value::Meta(m, args) | Value::Neutral(Neutral::Meta(m, args)) => {
                self.tasks.push(Meta(m, args.len()));
                self.tasks.extend(args.into_iter().rev().map(visit));
            }
            Value::Neutral(n) => {
                let (op, head, args) = peel(n)?;
                self.schedule(op);
                self.tasks.push(visit(Value::Neutral(head)));
                self.tasks.extend(args.into_iter().rev().map(visit));
            }
            Value::Succ(child) => {
                self.tasks.push(Succ(1));
                self.tasks.push(visit(*child));
            }
            Value::SuccRun(count, child) => {
                self.tasks.push(Succ(count.get() as u128));
                self.tasks.push(visit(*child));
            }
            Value::Refl(child) => {
                self.tasks.push(Refl);
                self.tasks.push(visit(*child));
            }
            Value::IdType(t, x, y) => {
                self.tasks.push(Id);
                self.tasks.extend([*y, *x, *t].into_iter().map(visit));
            }
            Value::Pair(a, b) => {
                self.tasks.push(Pair);
                self.tasks.push(visit(*b));
                self.tasks.push(visit(*a));
            }
            Value::Lam(p, q, c) => self.rebind(Binder::Lambda(p, q), c, spine),
            Value::Pi(p, q, d, c) => {
                self.rebind(Binder::Type(Some(p), q), c, spine.clone());
                self.tasks.push(visit(*d));
            }
            Value::Sigma(q, d, c) => {
                self.rebind(Binder::Type(None, q), c, spine.clone());
                self.tasks.push(visit(*d));
            }
            leaf => self.values.push(leaf),
        }
        Some(())
    }

    #[cfg(feature = "std")]
    fn rebind(&mut self, binder: Binder, c: Closure, spine: Rc<Vec<Value>>) {
        self.tasks.push(Task::Rebind(binder, c.body, c.env.len()));
        self.tasks.extend(
            c.env
                .into_iter()
                .rev()
                .map(|v| Task::Substitute(v, spine.clone())),
        );
    }
}

#[cfg(feature = "std")]
enum Binder {
    Lambda(Plicity, Quantity),
    Type(Option<Plicity>, Quantity),
}

#[cfg(feature = "std")]
fn peel(neutral: Neutral) -> Option<(Op, Neutral, Vec<Value>)> {
    use alloc::vec;
    Some(match neutral {
        Neutral::If(h, y, n) => (Op::If, *h, vec![*y, *n]),
        Neutral::App(p, h, a) => (Op::App(p), *h, vec![*a]),
        Neutral::Fst(h) => (Op::Fst, *h, Vec::new()),
        Neutral::Snd(h) => (Op::Snd, *h, Vec::new()),
        Neutral::Ind(m, z, s, h) => (Op::Ind(0), *h, vec![*m, *z, *s]),
        Neutral::J(m, b, h) => (Op::J, *h, vec![*m, *b]),
        Neutral::Meta(..) | Neutral::Var(_) => return None,
    })
}
