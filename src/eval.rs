use crate::ast::{Ast, ExprId, Level, MetaId, Quantity};
use alloc::{boxed::Box, vec::Vec};

#[derive(Debug, PartialEq, Eq)]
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
    // Debug and Drop even when a short program computes a large Nat.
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

#[derive(Debug, PartialEq, Eq)]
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
    machine::eval(ast, expr, env, turbine)
}

mod machine;
mod owned;

mod conversion;
pub use conversion::{equiv, equiv_neu};

pub fn apply(
    ast: &Ast,
    plicity: crate::ast::Plicity,
    function: Value,
    argument: Value,
    turbine: Option<&crate::turbine::TurbineEngine>,
) -> Value {
    machine::apply(ast, plicity, function, argument, turbine)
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

/// Resume saved eliminations after solving a metavariable.
#[cfg(feature = "std")]
pub(crate) fn renormalise(
    ast: &Ast,
    value: Value,
    turbine: &crate::turbine::TurbineEngine,
) -> Value {
    machine::force(ast, value, turbine)
}
