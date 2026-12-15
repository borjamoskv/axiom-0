use crate::ast::{Ast, Expr, ExprId, Level, MetaId, Quantity};
use alloc::{boxed::Box, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Unit,
    NatType,
    Zero,
    Succ(Box<Value>),
    /// A nonempty run of Peano successors over a possibly open tail.
    /// Use [`Value::successors`] to inspect either representation.
    SuccRun(core::num::NonZeroUsize, Box<Value>),
    UnitType,
    Universe(u32),
    Pi(crate::ast::Plicity, Quantity, Box<Value>, Closure),
    Lam(crate::ast::Plicity, Quantity, Closure),
    Sigma(Quantity, Box<Value>, Closure),
    Pair(Box<Value>, Box<Value>),
    Bool,
    True,
    False,
    IdType(Box<Value>, Box<Value>, Box<Value>),
    Refl(Box<Value>),
    Meta(MetaId, Vec<Value>),
    Neutral(Neutral),
}

impl Value {
    // Keep the familiar shape for small numerals. Bound the depth of derived
    // Clone, Debug and Drop even when a short program computes a large Nat.
    const INLINE_SUCC: usize = 128;

    /// Count all leading successors and borrow the remainder. The wide sum
    /// accommodates a machine word per node, even for nested runs.
    pub fn successors(&self) -> (u128, &Self) {
        let mut tail = self;
        let mut count = 0u128;
        loop {
            match tail {
                Self::Succ(n) => {
                    count += 1;
                    tail = n;
                }
                Self::SuccRun(k, n) => {
                    count += k.get() as u128;
                    tail = n;
                }
                _ => return (count, tail),
            }
        }
    }

    pub(crate) fn prefix(mut count: u128, mut tail: Self) -> Self {
        while count > Self::INLINE_SUCC as u128 {
            let chunk = count.min(usize::MAX as u128) as usize;
            if let Some(k) = core::num::NonZeroUsize::new(chunk) {
                tail = Self::SuccRun(k, Box::new(tail));
            }
            count -= chunk as u128;
        }
        for _ in 0..count {
            tail = Self::Succ(Box::new(tail));
        }
        tail
    }

    fn add_successors(self, mut count: u128) -> Self {
        let mut tail = self;
        if count + tail.successors().0 <= Self::INLINE_SUCC as u128 {
            return Self::prefix(count, tail);
        }
        loop {
            match tail {
                Self::Succ(n) => {
                    count += 1;
                    tail = *n;
                }
                Self::SuccRun(k, n) => {
                    count += k.get() as u128;
                    tail = *n;
                }
                other => return Self::prefix(count, other),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Neutral {
    Var(Level),
    /// A metavariable blocking an eliminator. A metavariable on its own stays a
    /// [`Value::Meta`]; this head exists so that eliminating one yields a stuck
    /// term instead of the scrutinee itself.
    Meta(MetaId, Vec<Value>),
    If(Box<Neutral>, Box<Value>, Box<Value>),
    Ind(Box<Value>, Box<Value>, Box<Value>, Box<Neutral>),
    J(Box<Value>, Box<Value>, Box<Neutral>),
    App(crate::ast::Plicity, Box<Neutral>, Box<Value>),
    Fst(Box<Neutral>),
    Snd(Box<Neutral>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closure {
    pub env: Vec<Value>,
    pub body: ExprId,
}

impl Closure {
    pub fn instantiate(
        self,
        ast: &Ast,
        arg: Value,
        turbine: Option<&crate::turbine::TurbineEngine>,
    ) -> Value {
        let mut new_env = self.env;
        new_env.push(arg);
        eval(ast, self.body, &new_env, turbine)
    }
}

pub fn eval(
    ast: &Ast,
    expr: ExprId,
    env: &[Value],
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    let Ok(node) = ast.expr(expr) else {
        return Value::Unit;
    };
    match node {
        Expr::Var(level) => {
            if let Some(v) = env.get(level.0) {
                v.clone()
            } else {
                Value::Neutral(Neutral::Var(level))
            }
        }
        Expr::Unit => Value::Unit,
        Expr::UnitType => Value::UnitType,
        Expr::Bool => Value::Bool,
        Expr::True => Value::True,
        Expr::False => Value::False,
        Expr::If { cond, conseq, alt } => {
            match scrutinee(ast, eval(ast, cond, env, turbine), turbine) {
                Value::True => eval(ast, conseq, env, turbine),
                Value::False => eval(ast, alt, env, turbine),
                other => match stuck_head(other) {
                    Ok(head) => Value::Neutral(Neutral::If(
                        Box::new(head),
                        Box::new(eval(ast, conseq, env, turbine)),
                        Box::new(eval(ast, alt, env, turbine)),
                    )),
                    Err(other) => other,
                },
            }
        }
        Expr::Sigma {
            quantity,
            domain,
            codomain,
        } => Value::Sigma(
            quantity,
            Box::new(eval(ast, domain, env, turbine)),
            Closure {
                env: env.to_vec(),
                body: codomain,
            },
        ),
        Expr::Pair { first, second } => Value::Pair(
            Box::new(eval(ast, first, env, turbine)),
            Box::new(eval(ast, second, env, turbine)),
        ),
        Expr::Fst(body) => first_projection(ast, eval(ast, body, env, turbine), turbine),
        Expr::Snd(body) => second_projection(ast, eval(ast, body, env, turbine), turbine),
        Expr::Universe(level) => Value::Universe(level),
        Expr::Pi {
            plicity,
            quantity,
            domain,
            codomain,
        } => Value::Pi(
            plicity,
            quantity,
            Box::new(eval(ast, domain, env, turbine)),
            Closure {
                env: env.to_vec(),
                body: codomain,
            },
        ),
        Expr::Lambda {
            plicity,
            quantity,
            body,
        } => Value::Lam(
            plicity,
            quantity,
            Closure {
                env: env.to_vec(),
                body,
            },
        ),
        Expr::App {
            plicity,
            function,
            argument,
        } => {
            let f_val = eval(ast, function, env, turbine);
            #[cfg(feature = "std")]
            let f_val = {
                let mut f_val = f_val;
                if let Some(turbine) = turbine {
                    // Copy the identifiers out: `apply` re-enters `eval`, which must
                    // not find this read guard still held by its own thread.
                    let implicits = turbine
                        .inserted_implicits
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&expr)
                        .cloned();
                    for imp in implicits.into_iter().flatten() {
                        let imp_val = Value::Meta(imp, env.to_vec());
                        f_val = apply(
                            ast,
                            crate::ast::Plicity::Implicit,
                            f_val,
                            imp_val,
                            Some(turbine),
                        );
                    }
                }
                f_val
            };
            let a_val = eval(ast, argument, env, turbine);
            apply(ast, plicity, f_val, a_val, turbine)
        }
        Expr::Ann { term, .. } => eval(ast, term, env, turbine),
        Expr::Hole => {
            #[cfg(feature = "std")]
            if let Some(turbine) = turbine {
                let meta = turbine
                    .expr_to_meta
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&expr)
                    .copied();
                // A hole stands for a term of its whole local context, so every
                // occurrence carries the environment it is evaluated under.
                return match meta {
                    Some(meta_id) => Value::Meta(meta_id, env.to_vec()),
                    None => Value::Neutral(Neutral::Var(Level(usize::MAX))),
                };
            }
            Value::Neutral(Neutral::Var(Level(usize::MAX)))
        }
        Expr::Meta(id) => Value::Meta(id, Vec::new()),
        Expr::NatType => Value::NatType,
        Expr::Zero => Value::Zero,
        Expr::Succ(mut n) => {
            let mut count = 1;
            while let Ok(Expr::Succ(next)) = ast.expr(n) {
                count += 1;
                n = next;
            }
            eval(ast, n, env, turbine).add_successors(count)
        }
        Expr::Ind { mot, z, s, target } => {
            let mot_val = eval(ast, mot, env, turbine);
            let z_val = eval(ast, z, env, turbine);
            let s_val = eval(ast, s, env, turbine);
            let target_val = eval(ast, target, env, turbine);
            eval_ind(ast, mot_val, z_val, s_val, target_val, turbine)
        }
        Expr::IdType { ty, lhs, rhs } => {
            let ty_val = eval(ast, ty, env, turbine);
            let lhs_val = eval(ast, lhs, env, turbine);
            let rhs_val = eval(ast, rhs, env, turbine);
            Value::IdType(Box::new(ty_val), Box::new(lhs_val), Box::new(rhs_val))
        }
        Expr::Refl(x) => {
            let x_val = eval(ast, x, env, turbine);
            Value::Refl(Box::new(x_val))
        }
        Expr::J { mot, base, target } => {
            let mot_val = eval(ast, mot, env, turbine);
            let base_val = eval(ast, base, env, turbine);
            let target_val = eval(ast, target, env, turbine);
            eval_j(ast, mot_val, base_val, target_val, turbine)
        }
    }
}

pub fn equiv(ast: &Ast, a: &Value, b: &Value, depth: usize) -> bool {
    match (a, b) {
        (Value::Unit, Value::Unit) => true,
        (Value::UnitType, Value::UnitType) => true,
        (Value::NatType, Value::NatType) => true,
        (Value::Zero, Value::Zero) => true,
        (Value::Succ(_) | Value::SuccRun(..), Value::Succ(_) | Value::SuccRun(..)) => {
            let (left, x) = a.successors();
            let (right, y) = b.successors();
            left == right && equiv(ast, x, y, depth)
        }
        (Value::IdType(t1, l1, r1), Value::IdType(t2, l2, r2)) => {
            equiv(ast, t1, t2, depth) && equiv(ast, l1, l2, depth) && equiv(ast, r1, r2, depth)
        }
        (Value::Refl(x1), Value::Refl(x2)) => equiv(ast, x1, x2, depth),
        (Value::Universe(l1), Value::Universe(l2)) => l1 == l2,
        (Value::Pi(p1, q1, d1, c1), Value::Pi(p2, q2, d2, c2)) => {
            if p1 != p2 {
                return false;
            }
            q1 == q2 && equiv(ast, d1, d2, depth) && {
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                let v1 = c1.clone().instantiate(ast, var.clone(), None);
                let v2 = c2.clone().instantiate(ast, var, None);
                equiv(ast, &v1, &v2, depth + 1)
            }
        }
        (Value::Lam(p1, q1, c1), Value::Lam(p2, q2, c2)) => {
            if p1 != p2 {
                return false;
            }
            q1 == q2 && {
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                let v1 = c1.clone().instantiate(ast, var.clone(), None);
                let v2 = c2.clone().instantiate(ast, var, None);
                equiv(ast, &v1, &v2, depth + 1)
            }
        }
        (Value::Lam(p, _q, c), Value::Neutral(n)) => {
            let var = Value::Neutral(Neutral::Var(Level(depth)));
            let v1 = c.clone().instantiate(ast, var.clone(), None);
            let v2 = Value::Neutral(Neutral::App(*p, Box::new(n.clone()), Box::new(var)));
            equiv(ast, &v1, &v2, depth + 1)
        }
        (Value::Neutral(n), Value::Lam(p, _q, c)) => {
            let var = Value::Neutral(Neutral::Var(Level(depth)));
            let v1 = Value::Neutral(Neutral::App(*p, Box::new(n.clone()), Box::new(var.clone())));
            let v2 = c.clone().instantiate(ast, var, None);
            equiv(ast, &v1, &v2, depth + 1)
        }
        (Value::Bool, Value::Bool) => true,
        (Value::True, Value::True) => true,
        (Value::False, Value::False) => true,
        (Value::Pair(f1, s1), Value::Pair(f2, s2)) => {
            equiv(ast, f1, f2, depth) && equiv(ast, s1, s2, depth)
        }
        (Value::Sigma(q1, d1, c1), Value::Sigma(q2, d2, c2)) => {
            q1 == q2 && equiv(ast, d1, d2, depth) && {
                let var = Value::Neutral(Neutral::Var(Level(depth)));
                let v1 = c1.clone().instantiate(ast, var.clone(), None);
                let v2 = c2.clone().instantiate(ast, var, None);
                equiv(ast, &v1, &v2, depth + 1)
            }
        }
        (Value::Neutral(n1), Value::Neutral(n2)) => equiv_neu(ast, n1, n2, depth),
        (Value::Meta(m1, sp1), Value::Meta(m2, sp2)) => {
            m1 == m2
                && sp1.len() == sp2.len()
                && sp1
                    .iter()
                    .zip(sp2.iter())
                    .all(|(a, b)| equiv(ast, a, b, depth))
        }
        _ => false,
    }
}

pub fn equiv_neu(ast: &Ast, n1: &Neutral, n2: &Neutral, depth: usize) -> bool {
    match (n1, n2) {
        (Neutral::Var(l1), Neutral::Var(l2)) => l1 == l2,
        (Neutral::Meta(m1, sp1), Neutral::Meta(m2, sp2)) => {
            m1 == m2
                && sp1.len() == sp2.len()
                && sp1
                    .iter()
                    .zip(sp2.iter())
                    .all(|(a, b)| equiv(ast, a, b, depth))
        }
        (Neutral::If(c1, t1, e1), Neutral::If(c2, t2, e2)) => {
            equiv_neu(ast, c1, c2, depth) && equiv(ast, t1, t2, depth) && equiv(ast, e1, e2, depth)
        }
        (Neutral::App(p1, f1, a1), Neutral::App(p2, f2, a2)) => {
            if p1 != p2 {
                return false;
            }
            equiv_neu(ast, f1, f2, depth) && equiv(ast, a1, a2, depth)
        }
        (Neutral::Fst(n1), Neutral::Fst(n2)) => equiv_neu(ast, n1, n2, depth),
        (Neutral::Snd(n1), Neutral::Snd(n2)) => equiv_neu(ast, n1, n2, depth),
        (Neutral::Ind(m1, z1, s1, t1), Neutral::Ind(m2, z2, s2, t2)) => {
            equiv(ast, m1, m2, depth)
                && equiv(ast, z1, z2, depth)
                && equiv(ast, s1, s2, depth)
                && equiv_neu(ast, t1, t2, depth)
        }
        (Neutral::J(m1, b1, t1), Neutral::J(m2, b2, t2)) => {
            equiv(ast, m1, m2, depth) && equiv(ast, b1, b2, depth) && equiv_neu(ast, t1, t2, depth)
        }
        _ => false,
    }
}

pub fn apply(
    ast: &Ast,
    plicity: crate::ast::Plicity,
    function: Value,
    argument: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    match scrutinee(ast, function, turbine) {
        Value::Lam(_, _, closure) => closure.instantiate(ast, argument, turbine),
        Value::Neutral(neu) => {
            Value::Neutral(Neutral::App(plicity, Box::new(neu), Box::new(argument)))
        }
        Value::Meta(id, spine) => Value::Neutral(Neutral::App(
            plicity,
            Box::new(Neutral::Meta(id, spine)),
            Box::new(argument),
        )),
        other => other,
    }
}

/// Resume eliminations blocked on a metavariable solved since evaluation.
/// A neutral may have a solved head underneath applications or projections.
/// Canonical scrutinees need no solver lookup.
fn scrutinee(ast: &Ast, value: Value, turbine: Option<&crate::turbine::TurbineEngine>) -> Value {
    #[cfg(feature = "std")]
    if let (Value::Meta(..) | Value::Neutral(_), Some(turbine)) = (&value, turbine) {
        return turbine.force(ast, value);
    }
    #[cfg(not(feature = "std"))]
    let _ = (ast, turbine);
    value
}

/// Extracts the head an eliminator is stuck on. A canonical value is returned
/// unchanged: it can only reach an eliminator in a term the checker rejected.
fn stuck_head(value: Value) -> Result<Neutral, Value> {
    match value {
        Value::Neutral(head) => Ok(head),
        Value::Meta(meta, spine) => Ok(Neutral::Meta(meta, spine)),
        other => Err(other),
    }
}

/// First projection of a pair value, shared by evaluation and by the typing
/// rule for the second projection.
pub(crate) fn first_projection(
    ast: &Ast,
    pair: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    match scrutinee(ast, pair, turbine) {
        Value::Pair(first, _) => *first,
        other => match stuck_head(other) {
            Ok(head) => Value::Neutral(Neutral::Fst(Box::new(head))),
            Err(other) => other,
        },
    }
}

fn second_projection(
    ast: &Ast,
    pair: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    match scrutinee(ast, pair, turbine) {
        Value::Pair(_, second) => *second,
        other => match stuck_head(other) {
            Ok(head) => Value::Neutral(Neutral::Snd(Box::new(head))),
            Err(other) => other,
        },
    }
}

/// Brings a value back to head normal form after metavariables were solved.
///
/// A term stuck on a metavariable stays as it was built when that metavariable
/// is solved later: nothing re-runs its eliminators. This does, at the head
/// only, with the reductions evaluation itself uses.
#[cfg(feature = "std")]
pub(crate) fn renormalise(
    ast: &Ast,
    value: Value,
    turbine: &crate::turbine::TurbineEngine,
) -> Value {
    let mut current = value;
    loop {
        // Only successful reductions restart the loop. A blocked eliminator
        // retains its updated head and returns immediately.
        let head = |n: Box<Neutral>| renormalise(ast, Value::Neutral(*n), turbine);
        current = match current {
            Value::Meta(id, spine) | Value::Neutral(Neutral::Meta(id, spine)) => {
                let Some(solution) = turbine.read_solution(ast, id, &spine) else {
                    return Value::Meta(id, spine);
                };
                solution
            }
            Value::Neutral(Neutral::App(p, fun, arg)) => match stuck_head(head(fun)) {
                Ok(n) => return Value::Neutral(Neutral::App(p, Box::new(n), arg)),
                Err(fun) => apply(ast, p, fun, *arg, Some(turbine)),
            },
            Value::Neutral(Neutral::Fst(pair)) => match stuck_head(head(pair)) {
                Ok(n) => return Value::Neutral(Neutral::Fst(Box::new(n))),
                Err(pair) => first_projection(ast, pair, Some(turbine)),
            },
            Value::Neutral(Neutral::Snd(pair)) => match stuck_head(head(pair)) {
                Ok(n) => return Value::Neutral(Neutral::Snd(Box::new(n))),
                Err(pair) => second_projection(ast, pair, Some(turbine)),
            },
            Value::Neutral(Neutral::If(cond, yes, no)) => match stuck_head(head(cond)) {
                Ok(n) => return Value::Neutral(Neutral::If(Box::new(n), yes, no)),
                Err(Value::True) => *yes,
                Err(Value::False) => *no,
                Err(other) => return other,
            },
            Value::Neutral(Neutral::Ind(mot, z, s, target)) => match stuck_head(head(target)) {
                Ok(n) => return Value::Neutral(Neutral::Ind(mot, z, s, Box::new(n))),
                Err(target) => eval_ind(ast, *mot, *z, *s, target, Some(turbine)),
            },
            Value::Neutral(Neutral::J(mot, base, target)) => match stuck_head(head(target)) {
                Ok(n) => return Value::Neutral(Neutral::J(mot, base, Box::new(n))),
                Err(target) => eval_j(ast, *mot, *base, target, Some(turbine)),
            },
            other => return other,
        };
    }
}

fn eval_ind(
    ast: &Ast,
    mot: Value,
    z: Value,
    s: Value,
    target: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    // Peel the target once. Fold from the base (or a stuck eliminator)
    // outwards, passing each step its actual predecessor and previous result.
    let mut tail = target;
    let mut count = 0u128;
    let mut result = loop {
        tail = scrutinee(ast, tail, turbine);
        match tail {
            Value::Succ(n) => {
                count += 1;
                tail = *n;
            }
            Value::SuccRun(k, n) => {
                count += k.get() as u128;
                tail = *n;
            }
            Value::Zero => break z,
            _ => {
                break match stuck_head(tail.clone()) {
                    Ok(head) => Value::Neutral(Neutral::Ind(
                        Box::new(mot),
                        Box::new(z),
                        Box::new(s.clone()),
                        Box::new(head),
                    )),
                    Err(other) => other,
                };
            }
        }
    };
    for i in 0..count {
        let predecessor = Value::prefix(i, tail.clone());
        let step = apply(
            ast,
            crate::ast::Plicity::Explicit,
            s.clone(),
            predecessor,
            turbine,
        );
        result = apply(ast, crate::ast::Plicity::Explicit, step, result, turbine);
    }
    result
}

fn eval_j(
    ast: &Ast,
    mot: Value,
    base: Value,
    target: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    match scrutinee(ast, target, turbine) {
        Value::Refl(_) => base,
        other => match stuck_head(other) {
            Ok(head) => Value::Neutral(Neutral::J(Box::new(mot), Box::new(base), Box::new(head))),
            Err(other) => other,
        },
    }
}
