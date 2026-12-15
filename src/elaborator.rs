use crate::ast::{Ast, Expr, ExprId, Level, Quantity};
use crate::eval::{Value, equiv, eval};
use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::fmt;

#[cfg(test)]
mod eliminator_tests;
#[cfg(all(test, feature = "std"))]
mod meta_tests;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    SharedExpression(ExprId),
    /// A hole appeared where its type would have to be inferred. Holes are
    /// accepted only in checking position, where the expected type is known.
    CannotInferHole(ExprId),
    /// A hole or inserted implicit argument was left undetermined by unification.
    UnsolvedMeta {
        expr: ExprId,
        meta: crate::ast::MetaId,
    },
    TypeMismatch {
        expr: ExprId,
        expected: String,
        found: String,
    },
    ExpectedFunction {
        expr: ExprId,
        found: String,
    },
    CannotInferLambda(ExprId),
    PlicityMismatch {
        expr: ExprId,
        expected: crate::ast::Plicity,
        found: crate::ast::Plicity,
    },
    QuantityMismatch {
        expr: ExprId,
        expected: Quantity,
        found: Quantity,
    },
    UsageMismatch {
        expr: ExprId,
        declared: Quantity,
        observed: Quantity,
    },
    UnboundVariable {
        expr: ExprId,
        level: Level,
    },
    UniverseOverflow {
        expr: ExprId,
        level: u32,
    },
    ContextLengthMismatch {
        values: usize,
        types: usize,
    },
    UnknownExpr(crate::ast::AstError),
}

impl From<crate::ast::AstError> for Error {
    fn from(err: crate::ast::AstError) -> Self {
        Self::UnknownExpr(err)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self)
    }
}
impl core::error::Error for Error {}

#[derive(Debug)]
pub struct Elaboration {
    pub ty: Value,
    pub usages: Vec<Quantity>, // Usages indexed by De Bruijn level.
}

/// Synthesize in an open context, interpreting each context entry as a neutral variable.
pub fn synthesize(ast: &Ast, root: ExprId, types: &[Value]) -> Result<Elaboration, Error> {
    let env = neutral_environment(types.len());
    synthesize_in_env(ast, root, &env, types)
}

/// Synthesize with semantic values and types at corresponding De Bruijn levels.
pub fn synthesize_in_env(
    ast: &Ast,
    root: ExprId,
    env: &[Value],
    types: &[Value],
) -> Result<Elaboration, Error> {
    validate_context(env, types)?;
    let mut checker = Checker::new(ast);
    checker.synth(root, types.len(), env, types)
}

/// Check in an open context, interpreting each context entry as a neutral variable.
pub fn check(
    ast: &Ast,
    root: ExprId,
    expected: Value,
    types: &[Value],
) -> Result<Elaboration, Error> {
    let env = neutral_environment(types.len());
    check_in_env(ast, root, expected, &env, types)
}

/// Check with semantic values and types at corresponding De Bruijn levels.
pub fn check_in_env(
    ast: &Ast,
    root: ExprId,
    expected: Value,
    env: &[Value],
    types: &[Value],
) -> Result<Elaboration, Error> {
    validate_context(env, types)?;
    let mut checker = Checker::new(ast);
    checker.check(root, expected, types.len(), env, types)
}

fn neutral_environment(depth: usize) -> Vec<Value> {
    (0..depth)
        .map(|level| Value::Neutral(crate::eval::Neutral::Var(Level(level))))
        .collect()
}

fn validate_context(env: &[Value], types: &[Value]) -> Result<(), Error> {
    if env.len() != types.len() {
        return Err(Error::ContextLengthMismatch {
            values: env.len(),
            types: types.len(),
        });
    }
    Ok(())
}

pub fn synthesize_with_turbine(
    ast: &Ast,
    root: ExprId,
    types: &[Value],
    turbine: &crate::turbine::TurbineEngine,
) -> Result<Elaboration, Error> {
    let env = neutral_environment(types.len());
    let mut checker = Checker::with_turbine(ast, turbine);
    let elaboration = checker.synth(root, types.len(), &env, types)?;
    checker.require_solved_metas()?;
    Ok(elaboration)
}

pub fn check_with_turbine(
    ast: &Ast,
    root: ExprId,
    expected: Value,
    types: &[Value],
    turbine: &crate::turbine::TurbineEngine,
) -> Result<Elaboration, Error> {
    let env = neutral_environment(types.len());
    let mut checker = Checker::with_turbine(ast, turbine);
    let elaboration = checker.check(root, expected, types.len(), &env, types)?;
    checker.require_solved_metas()?;
    Ok(elaboration)
}

/// Occurs check for one assignment: whether a metavariable appears in a value
/// once solutions and closure bodies are unfolded.
///
/// Closures are instantiated, so the holes and implicit arguments their bodies
/// introduce are seen. The solution of a solved metavariable is searched
/// directly, whether or not `force` could read it back at that occurrence: it
/// is part of the term either way, and skipping an unreadable one would let two
/// holes be solved in terms of each other with no term at either end.
#[cfg(feature = "std")]
struct Occurs<'a> {
    ast: &'a Ast,
    turbine: &'a crate::turbine::TurbineEngine,
    target: crate::ast::MetaId,
    /// Solved metavariables whose solutions are being searched. Meeting one
    /// again means the committed solutions are already circular.
    unfolding: Vec<crate::ast::MetaId>,
    /// Solved metavariables whose solutions do not lead to the target, so a
    /// solution shared by many occurrences is searched once.
    clean: std::collections::HashSet<crate::ast::MetaId>,
}

#[cfg(feature = "std")]
impl<'a> Occurs<'a> {
    fn new(
        ast: &'a Ast,
        turbine: &'a crate::turbine::TurbineEngine,
        target: crate::ast::MetaId,
    ) -> Self {
        Self {
            ast,
            turbine,
            target,
            unfolding: Vec::new(),
            clean: std::collections::HashSet::new(),
        }
    }

    fn value(&mut self, val: &Value, depth: usize) -> bool {
        match val {
            Value::Meta(m, spine) => {
                *m == self.target
                    || spine.iter().any(|arg| self.value(arg, depth))
                    || self.solution(*m, depth)
            }
            Value::Succ(n) | Value::Refl(n) => self.value(n, depth),
            Value::IdType(ty, lhs, rhs) => {
                self.value(ty, depth) || self.value(lhs, depth) || self.value(rhs, depth)
            }
            Value::Pair(f, s) => self.value(f, depth) || self.value(s, depth),
            Value::Sigma(_q, dom, cod) | Value::Pi(_, _q, dom, cod) => {
                self.value(dom, depth) || self.closure(cod, depth)
            }
            Value::Lam(_p, _q, clos) => self.closure(clos, depth),
            Value::Neutral(neu) => self.neutral(neu, depth),
            Value::Unit
            | Value::UnitType
            | Value::NatType
            | Value::Zero
            | Value::Universe(_)
            | Value::Bool
            | Value::True
            | Value::False => false,
        }
    }

    fn closure(&mut self, closure: &crate::eval::Closure, depth: usize) -> bool {
        let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
        let body = closure
            .clone()
            .instantiate(self.ast, var, Some(self.turbine));
        self.value(&body, depth + 1)
    }

    /// Searches the committed solution of `m`, if it has one.
    fn solution(&mut self, m: crate::ast::MetaId, depth: usize) -> bool {
        if self.clean.contains(&m) {
            return false;
        }
        let Some(solution) = self.turbine.solution_value(m) else {
            return false;
        };
        if self.unfolding.contains(&m) {
            return true;
        }
        // The solution lives in the context `m` was created under: keep fresh
        // variables above it.
        let depth = depth.max(self.turbine.meta_context_len(m).unwrap_or(0));
        self.unfolding.push(m);
        let found = self.value(&solution, depth);
        self.unfolding.pop();
        if !found {
            self.clean.insert(m);
        }
        found
    }

    fn neutral(&mut self, neu: &crate::eval::Neutral, depth: usize) -> bool {
        use crate::eval::Neutral;
        match neu {
            Neutral::Var(_) => false,
            Neutral::Meta(m, spine) => {
                *m == self.target
                    || spine.iter().any(|arg| self.value(arg, depth))
                    || self.solution(*m, depth)
            }
            Neutral::If(cond, conseq, alt) => {
                self.neutral(cond, depth) || self.value(conseq, depth) || self.value(alt, depth)
            }
            Neutral::Ind(mot, z, s, tgt) => {
                self.value(mot, depth)
                    || self.value(z, depth)
                    || self.value(s, depth)
                    || self.neutral(tgt, depth)
            }
            Neutral::J(mot, base, tgt) => {
                self.value(mot, depth) || self.value(base, depth) || self.neutral(tgt, depth)
            }
            Neutral::App(_plic, func, arg) => self.neutral(func, depth) || self.value(arg, depth),
            Neutral::Fst(inner) | Neutral::Snd(inner) => self.neutral(inner, depth),
        }
    }
}

/// What a value is, as far as universe levels are concerned.
#[cfg(feature = "std")]
enum Sort {
    /// A type living in the universe of this level, and so in every larger one.
    Type(u32),
    /// An inhabitant of a type that is not a universe.
    Term,
    Unknown,
}

/// A hole or inserted implicit argument one elaboration relies on.
#[cfg(feature = "std")]
struct MetaRecord {
    /// Expression that introduced the metavariable.
    expr: ExprId,
    meta: crate::ast::MetaId,
    /// Types of the local context it was created under.
    context: Vec<Value>,
    /// Type expected of it in that context.
    expected: Value,
}

pub struct Checker<'a> {
    ast: &'a Ast,
    seen: Vec<bool>,
    turbine: Option<&'a crate::turbine::TurbineEngine>,
    /// Holes and inserted implicit arguments this elaboration relies on.
    #[cfg(feature = "std")]
    metas: Vec<MetaRecord>,
}

impl<'a> Checker<'a> {
    pub fn new(ast: &'a Ast) -> Self {
        Self {
            ast,
            seen: vec![false; ast.expression_count()],
            turbine: None,
            #[cfg(feature = "std")]
            metas: Vec::new(),
        }
    }

    pub fn with_turbine(ast: &'a Ast, turbine: &'a crate::turbine::TurbineEngine) -> Self {
        Self {
            ast,
            seen: vec![false; ast.expression_count()],
            turbine: Some(turbine),
            #[cfg(feature = "std")]
            metas: Vec::new(),
        }
    }

    /// An elaboration is accepted only once unification has determined every
    /// hole and implicit argument it introduced, each within its own type.
    ///
    /// An unsolved one stands for a term nobody supplied, at whatever type was
    /// asked of it. A solved one can still be wrong in one way. Unification is
    /// untyped and relies on both sides having the same type, and the only
    /// subsumption in this kernel is cumulativity: a type of a small universe is
    /// accepted where a larger one is expected. A metavariable declared in
    /// `Universe(l)` can therefore be compared, and solved, at a larger universe,
    /// so its solution is required to be a type of level at most `l`.
    ///
    /// The declared type is renormalised first, because it may have been stuck
    /// on a metavariable solved since. One that is still stuck on a metavariable
    /// could be a universe of any level: there only a type of level 0, which
    /// every universe contains, or a term that is no type at all, is accepted.
    fn require_solved_metas(&self) -> Result<(), Error> {
        #[cfg(feature = "std")]
        if let Some(turbine) = self.turbine {
            for record in &self.metas {
                if !turbine.is_solved(record.meta) {
                    return Err(Error::UnsolvedMeta {
                        expr: record.expr,
                        meta: record.meta,
                    });
                }
            }
            for record in &self.metas {
                let Some(solution) = turbine.solution_value(record.meta) else {
                    continue;
                };
                let expected = crate::eval::renormalise(self.ast, record.expected.clone(), turbine);
                // A term compared only at this exact type: nothing to lift.
                if Self::is_plain_type(&expected) {
                    continue;
                }
                let sort = self.sort_of(&solution, &record.context, turbine);
                let fits = match (&expected, &sort) {
                    (Value::Universe(level), Sort::Type(found)) => found <= level,
                    (Value::Universe(_), _) => false,
                    (_, Sort::Type(0) | Sort::Term) => true,
                    _ => false,
                };
                if !fits {
                    return Err(Error::TypeMismatch {
                        expr: record.expr,
                        expected: format!("{:?}", expected),
                        found: match sort {
                            Sort::Type(found) => format!("{:?}", Value::Universe(found)),
                            Sort::Term | Sort::Unknown => format!("{:?}", solution),
                        },
                    });
                }
            }
        }
        Ok(())
    }

    /// Whether a type in head normal form is certainly not a universe: a
    /// canonical type former, or a type stuck on a variable. Variables are
    /// abstract throughout an elaboration, so such a type never becomes one.
    #[cfg(feature = "std")]
    fn is_plain_type(ty: &Value) -> bool {
        use crate::eval::Neutral;
        fn stuck_on_variable(neutral: &Neutral) -> bool {
            match neutral {
                Neutral::Var(_) => true,
                Neutral::Meta(..) => false,
                Neutral::App(_, head, _)
                | Neutral::Fst(head)
                | Neutral::Snd(head)
                | Neutral::If(head, _, _)
                | Neutral::Ind(_, _, _, head)
                | Neutral::J(_, _, head) => stuck_on_variable(head),
            }
        }
        match ty {
            Value::NatType
            | Value::Bool
            | Value::UnitType
            | Value::Pi(..)
            | Value::Sigma(..)
            | Value::IdType(..) => true,
            Value::Neutral(neutral) => stuck_on_variable(neutral),
            _ => false,
        }
    }

    /// Classifies an inhabitant by its type.
    #[cfg(feature = "std")]
    fn sort_of_inhabitant(&self, ty: Value, turbine: &crate::turbine::TurbineEngine) -> Sort {
        match crate::eval::renormalise(self.ast, ty, turbine) {
            Value::Universe(level) => Sort::Type(level),
            ty if Self::is_plain_type(&ty) => Sort::Term,
            _ => Sort::Unknown,
        }
    }

    /// Classifies a value in a context given by the types of its variables:
    /// a type with its least universe level, or a term that is no type.
    #[cfg(feature = "std")]
    fn sort_of(
        &self,
        value: &Value,
        context: &[Value],
        turbine: &crate::turbine::TurbineEngine,
    ) -> Sort {
        use crate::eval::Neutral;
        match crate::eval::renormalise(self.ast, value.clone(), turbine) {
            Value::Universe(level) => level.checked_add(1).map_or(Sort::Unknown, Sort::Type),
            Value::NatType | Value::Bool | Value::UnitType => Sort::Type(0),
            Value::IdType(carrier, _, _) => match self.sort_of(&carrier, context, turbine) {
                Sort::Type(level) => Sort::Type(level),
                Sort::Term | Sort::Unknown => Sort::Unknown,
            },
            Value::Pi(_, _, domain, codomain) | Value::Sigma(_, domain, codomain) => {
                let Sort::Type(domain_level) = self.sort_of(&domain, context, turbine) else {
                    return Sort::Unknown;
                };
                let var = Value::Neutral(Neutral::Var(Level(context.len())));
                let mut extended = context.to_vec();
                extended.push(*domain);
                let codomain = codomain.instantiate(self.ast, var, Some(turbine));
                match self.sort_of(&codomain, &extended, turbine) {
                    Sort::Type(codomain_level) => Sort::Type(domain_level.max(codomain_level)),
                    Sort::Term | Sort::Unknown => Sort::Unknown,
                }
            }
            Value::Unit
            | Value::Zero
            | Value::Succ(_)
            | Value::True
            | Value::False
            | Value::Lam(..)
            | Value::Pair(..)
            | Value::Refl(_) => Sort::Term,
            // A conditional is whatever both of its branches are; between types
            // it is a type of the larger branch.
            Value::Neutral(Neutral::If(_, conseq, alt)) => {
                match (
                    self.sort_of(&conseq, context, turbine),
                    self.sort_of(&alt, context, turbine),
                ) {
                    (Sort::Type(conseq_level), Sort::Type(alt_level)) => {
                        Sort::Type(conseq_level.max(alt_level))
                    }
                    (Sort::Term, Sort::Term) => Sort::Term,
                    _ => Sort::Unknown,
                }
            }
            Value::Neutral(neutral) => match self.neutral_type(&neutral, context, turbine) {
                Some(ty) => self.sort_of_inhabitant(ty, turbine),
                None => Sort::Unknown,
            },
            // Substitution can turn an abstract type into a universe. Only a
            // closed universe bound survives an unreadable substitution.
            Value::Meta(meta, spine) => {
                let Some(record) = self.metas.iter().find(|r| r.meta == meta) else {
                    return Sort::Unknown;
                };
                if spine.len() != record.context.len() {
                    return Sort::Unknown;
                }
                match crate::eval::renormalise(self.ast, record.expected.clone(), turbine) {
                    Value::Universe(level) => Sort::Type(level),
                    _ => Sort::Unknown,
                }
            }
        }
    }

    /// Type of a stuck term, read off the types of the context's variables.
    /// `None` where the value does not record it: a conditional whose branches
    /// are not themselves stuck terms, and a metavariable under a spine.
    #[cfg(feature = "std")]
    fn neutral_type(
        &self,
        neutral: &crate::eval::Neutral,
        context: &[Value],
        turbine: &crate::turbine::TurbineEngine,
    ) -> Option<Value> {
        use crate::eval::Neutral;
        let explicit = crate::ast::Plicity::Explicit;
        let stuck_type = |head: &Neutral| {
            let ty = self.neutral_type(head, context, turbine)?;
            Some(crate::eval::renormalise(self.ast, ty, turbine))
        };
        match neutral {
            Neutral::Var(level) => context.get(level.0).cloned(),
            Neutral::App(_, function, argument) => match stuck_type(function)? {
                Value::Pi(_, _, _, codomain) => {
                    Some(codomain.instantiate(self.ast, (**argument).clone(), Some(turbine)))
                }
                _ => None,
            },
            Neutral::Fst(pair) => match stuck_type(pair)? {
                Value::Sigma(_, domain, _) => Some(*domain),
                _ => None,
            },
            Neutral::Snd(pair) => match stuck_type(pair)? {
                Value::Sigma(_, _, codomain) => {
                    let first = Value::Neutral(Neutral::Fst(pair.clone()));
                    Some(codomain.instantiate(self.ast, first, Some(turbine)))
                }
                _ => None,
            },
            Neutral::Ind(motive, _, _, target) => Some(crate::eval::apply(
                self.ast,
                explicit,
                (**motive).clone(),
                Value::Neutral((**target).clone()),
                Some(turbine),
            )),
            Neutral::J(motive, _, target) => match stuck_type(target)? {
                Value::IdType(_, _, rhs) => {
                    let at_endpoint = crate::eval::apply(
                        self.ast,
                        explicit,
                        (**motive).clone(),
                        *rhs,
                        Some(turbine),
                    );
                    Some(crate::eval::apply(
                        self.ast,
                        explicit,
                        at_endpoint,
                        Value::Neutral((**target).clone()),
                        Some(turbine),
                    ))
                }
                _ => None,
            },
            // Both branches of a conditional have its type.
            Neutral::If(_, conseq, alt) => {
                [conseq, alt]
                    .into_iter()
                    .find_map(|branch| match &**branch {
                        Value::Neutral(branch) => self.neutral_type(branch, context, turbine),
                        _ => None,
                    })
            }
            Neutral::Meta(..) => None,
        }
    }

    /// Unifies under one transaction so concurrent occurs checks cannot commit a cycle.
    #[cfg(feature = "std")]
    pub fn unify(
        ast: &Ast,
        a: &Value,
        b: &Value,
        depth: usize,
        turbine: &crate::turbine::TurbineEngine,
    ) -> bool {
        let _transaction = turbine
            .unification
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Self::unify_in_transaction(ast, a, b, depth, turbine)
    }

    #[cfg(feature = "std")]
    fn unify_in_transaction(
        ast: &Ast,
        a: &Value,
        b: &Value,
        depth: usize,
        turbine: &crate::turbine::TurbineEngine,
    ) -> bool {
        let a = turbine.force(ast, a.clone());
        let b = turbine.force(ast, b.clone());

        match (a.clone(), b.clone()) {
            (Value::Meta(m1, sp1), Value::Meta(m2, sp2)) if m1 == m2 && sp1.len() == sp2.len() => {
                sp1.iter()
                    .zip(sp2.iter())
                    .all(|(x, y)| Self::unify_in_transaction(ast, x, y, depth, turbine))
            }
            (Value::Meta(m, sp), val) | (val, Value::Meta(m, sp)) => {
                if Self::assign_meta(ast, m, &sp, &val, depth, turbine) {
                    return true;
                }
                // Two distinct metavariables: the other orientation may be assignable.
                match val {
                    Value::Meta(other, other_sp) => Self::assign_meta(
                        ast,
                        other,
                        &other_sp,
                        &Value::Meta(m, sp),
                        depth,
                        turbine,
                    ),
                    _ => false,
                }
            }
            (Value::Unit, Value::Unit) => true,
            (Value::UnitType, Value::UnitType) => true,
            (Value::NatType, Value::NatType) => true,
            (Value::Zero, Value::Zero) => true,
            (Value::Succ(n1), Value::Succ(n2)) => {
                Self::unify_in_transaction(ast, &n1, &n2, depth, turbine)
            }
            (Value::IdType(t1, l1, r1), Value::IdType(t2, l2, r2)) => {
                Self::unify_in_transaction(ast, &t1, &t2, depth, turbine)
                    && Self::unify_in_transaction(ast, &l1, &l2, depth, turbine)
                    && Self::unify_in_transaction(ast, &r1, &r2, depth, turbine)
            }
            (Value::Refl(x1), Value::Refl(x2)) => {
                Self::unify_in_transaction(ast, &x1, &x2, depth, turbine)
            }
            (Value::Bool, Value::Bool) => true,
            (Value::True, Value::True) => true,
            (Value::False, Value::False) => true,
            (Value::Pair(f1, s1), Value::Pair(f2, s2)) => {
                Self::unify_in_transaction(ast, &f1, &f2, depth, turbine)
                    && Self::unify_in_transaction(ast, &s1, &s2, depth, turbine)
            }
            (Value::Sigma(q1, d1, c1), Value::Sigma(q2, d2, c2)) => {
                q1 == q2 && Self::unify_in_transaction(ast, &d1, &d2, depth, turbine) && {
                    let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                    let v1 = c1.instantiate(ast, var.clone(), Some(turbine));
                    let v2 = c2.instantiate(ast, var, Some(turbine));
                    Self::unify_in_transaction(ast, &v1, &v2, depth + 1, turbine)
                }
            }
            (Value::Pi(p1, q1, d1, c1), Value::Pi(p2, q2, d2, c2)) => {
                p1 == p2
                    && q1 == q2
                    && Self::unify_in_transaction(ast, &d1, &d2, depth, turbine)
                    && {
                        let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                        let v1 = c1.instantiate(ast, var.clone(), Some(turbine));
                        let v2 = c2.instantiate(ast, var, Some(turbine));
                        Self::unify_in_transaction(ast, &v1, &v2, depth + 1, turbine)
                    }
            }
            (Value::Lam(p1, q1, c1), Value::Lam(p2, q2, c2)) => {
                p1 == p2 && q1 == q2 && {
                    let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                    let v1 = c1.instantiate(ast, var.clone(), Some(turbine));
                    let v2 = c2.instantiate(ast, var, Some(turbine));
                    Self::unify_in_transaction(ast, &v1, &v2, depth + 1, turbine)
                }
            }
            (Value::Lam(p, _q, c), Value::Neutral(n)) => {
                let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                let v1 = c.instantiate(ast, var.clone(), Some(turbine));
                let v2 = Value::Neutral(crate::eval::Neutral::App(p, Box::new(n), Box::new(var)));
                Self::unify_in_transaction(ast, &v1, &v2, depth + 1, turbine)
            }
            (Value::Neutral(n), Value::Lam(p, _q, c)) => {
                let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                let v1 = Value::Neutral(crate::eval::Neutral::App(
                    p,
                    Box::new(n),
                    Box::new(var.clone()),
                ));
                let v2 = c.instantiate(ast, var, Some(turbine));
                Self::unify_in_transaction(ast, &v1, &v2, depth + 1, turbine)
            }
            (Value::Universe(u1), Value::Universe(u2)) => u1 == u2,
            (Value::Neutral(n1), Value::Neutral(n2)) => {
                Self::unify_neutral(ast, &n1, &n2, depth, turbine)
            }
            _ => false,
        }
    }

    /// Assigns `val` to the metavariable `m` occurring with spine `sp`.
    ///
    /// `force` left `m` in place, so it is unsolved, or solved but unreadable
    /// under this spine; only the former can be assigned. The spine must be the
    /// context `m` was created under, variable for variable: any other spine
    /// admits several solutions, and committing to one of them fixes a term for
    /// every instance from a single instance. The value must not lead back to
    /// `m`, and must live in that context, which the commit itself enforces.
    #[cfg(feature = "std")]
    fn assign_meta(
        ast: &Ast,
        m: crate::ast::MetaId,
        sp: &[Value],
        val: &Value,
        depth: usize,
        turbine: &crate::turbine::TurbineEngine,
    ) -> bool {
        if turbine.is_solved(m) || turbine.meta_context_len(m) != Some(sp.len()) {
            return false;
        }
        let in_creation_context = sp.iter().enumerate().all(|(level, entry)| {
            matches!(
                turbine.force(ast, entry.clone()),
                Value::Neutral(crate::eval::Neutral::Var(Level(bound))) if bound == level
            )
        });
        in_creation_context
            && !Occurs::new(ast, turbine, m).value(val, depth)
            && turbine.solve_meta_in_transaction(m, val.clone())
    }

    /// Structural unification of stuck terms. Unlike `equiv_neu`, every
    /// component goes through the solver: closures are instantiated with the
    /// turbine, so the holes and implicit arguments inside them keep their
    /// identity and their solutions.
    #[cfg(feature = "std")]
    fn unify_neutral(
        ast: &Ast,
        n1: &crate::eval::Neutral,
        n2: &crate::eval::Neutral,
        depth: usize,
        turbine: &crate::turbine::TurbineEngine,
    ) -> bool {
        use crate::eval::Neutral;
        let unify = |a: &Value, b: &Value| Self::unify_in_transaction(ast, a, b, depth, turbine);
        let unify_head = |a: &Neutral, b: &Neutral| Self::unify_neutral(ast, a, b, depth, turbine);
        match (n1, n2) {
            (Neutral::Var(l1), Neutral::Var(l2)) => l1 == l2,
            (Neutral::Meta(m1, sp1), Neutral::Meta(m2, sp2)) => {
                m1 == m2
                    && sp1.len() == sp2.len()
                    && sp1.iter().zip(sp2.iter()).all(|(a, b)| unify(a, b))
            }
            (Neutral::If(c1, t1, e1), Neutral::If(c2, t2, e2)) => {
                unify_head(c1, c2) && unify(t1, t2) && unify(e1, e2)
            }
            (Neutral::App(p1, f1, a1), Neutral::App(p2, f2, a2)) => {
                p1 == p2 && unify_head(f1, f2) && unify(a1, a2)
            }
            (Neutral::Fst(inner1), Neutral::Fst(inner2))
            | (Neutral::Snd(inner1), Neutral::Snd(inner2)) => unify_head(inner1, inner2),
            (Neutral::Ind(m1, z1, s1, t1), Neutral::Ind(m2, z2, s2, t2)) => {
                unify(m1, m2) && unify(z1, z2) && unify(s1, s2) && unify_head(t1, t2)
            }
            (Neutral::J(m1, b1, t1), Neutral::J(m2, b2, t2)) => {
                unify(m1, m2) && unify(b1, b2) && unify_head(t1, t2)
            }
            _ => false,
        }
    }

    /// Explicit conversion is available without the hosted metavariable solver.
    fn convert(&self, a: &Value, b: &Value, depth: usize) -> bool {
        #[cfg(feature = "std")]
        if let Some(turbine) = self.turbine {
            return Self::unify(self.ast, a, b, depth, turbine);
        }
        equiv(self.ast, a, b, depth)
    }

    fn check(
        &mut self,
        expr: ExprId,
        expected: Value,
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        let term = self.ast.expr(expr)?;
        if core::mem::replace(&mut self.seen[expr.index], true) {
            return Err(Error::SharedExpression(expr));
        }

        if let Expr::Lambda {
            plicity,
            quantity,
            body,
        } = term
        {
            if let Value::Pi(plic, decl_q, dom, cod_closure) = expected {
                if plicity != plic {
                    return Err(Error::PlicityMismatch {
                        expr,
                        expected: plic,
                        found: plicity,
                    });
                }
                if quantity != decl_q {
                    return Err(Error::QuantityMismatch {
                        expr,
                        expected: decl_q,
                        found: quantity,
                    });
                }
                let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                let mut new_env = env.to_vec();
                new_env.push(var.clone());

                let expected_body_ty = cod_closure.clone().instantiate(self.ast, var, self.turbine);
                let mut new_types = types.to_vec();
                new_types.push((*dom).clone());

                let mut body_elab =
                    self.check(body, expected_body_ty, depth + 1, &new_env, &new_types)?;

                let observed = if body_elab.usages.len() > depth {
                    body_elab.usages[depth]
                } else {
                    Quantity::Zero
                };
                if !decl_q.permits(observed) {
                    return Err(Error::UsageMismatch {
                        expr,
                        declared: decl_q,
                        observed,
                    });
                }

                // Truncate the usage of the variable we just bound
                if body_elab.usages.len() > depth {
                    body_elab.usages.truncate(depth);
                }

                let out_ty = Value::Pi(plic, decl_q, dom, cod_closure);
                if let Some(turbine) = self.turbine {
                    let snap =
                        crate::turbine::AtomicElabSnapshot::from_value(&out_ty, Quantity::Zero);
                    let _ = turbine.publish(expr, snap);
                }
                return Ok(Elaboration {
                    ty: out_ty,
                    usages: body_elab.usages,
                });
            } else {
                return Err(Error::ExpectedFunction {
                    expr,
                    found: format!("{:?}", expected),
                });
            }
        }

        if let Expr::Pair { first, second } = term {
            if let Value::Sigma(decl_q, dom, cod_closure) = expected.clone() {
                let mut first_elab = self.check(first, (*dom).clone(), depth, env, types)?;
                for u in first_elab.usages.iter_mut() {
                    *u = u.times(decl_q);
                }
                let first_val = eval(self.ast, first, env, self.turbine);
                let expected_second =
                    cod_closure
                        .clone()
                        .instantiate(self.ast, first_val, self.turbine);
                let second_elab = self.check(second, expected_second, depth, env, types)?;

                let max_len = first_elab.usages.len().max(second_elab.usages.len());
                first_elab.usages.resize(max_len, Quantity::Zero);
                for (i, u) in second_elab.usages.into_iter().enumerate() {
                    first_elab.usages[i] = first_elab.usages[i].plus(u);
                }

                let out_ty = Value::Sigma(decl_q, dom, cod_closure);
                if let Some(turbine) = self.turbine {
                    let snap =
                        crate::turbine::AtomicElabSnapshot::from_value(&out_ty, Quantity::Zero);
                    let _ = turbine.publish(expr, snap);
                }
                return Ok(Elaboration {
                    ty: out_ty,
                    usages: first_elab.usages,
                });
            } else {
                return Err(Error::TypeMismatch {
                    expr,
                    expected: "Sigma".into(),
                    found: format!("{:?}", expected),
                });
            }
        }

        if let Expr::True | Expr::False = term {
            if let Value::Bool = expected {
                if let Some(turbine) = self.turbine {
                    let snap = crate::turbine::AtomicElabSnapshot::from_value(
                        &Value::Bool,
                        Quantity::Zero,
                    );
                    let _ = turbine.publish(expr, snap);
                }
                return Ok(Elaboration {
                    ty: Value::Bool,
                    usages: vec![],
                });
            }
        }

        if let Expr::Refl(x) = term {
            if let Value::IdType(ref ty_a, ref lhs, ref rhs) = expected {
                let _x_elab = self.check(x, (**ty_a).clone(), depth, env, types)?;
                let x_val = eval(self.ast, x, env, self.turbine);

                let unified_lhs = self.convert(&x_val, lhs, depth);
                let unified_rhs = self.convert(&x_val, rhs, depth);

                if !unified_lhs || !unified_rhs {
                    return Err(Error::TypeMismatch {
                        expr,
                        expected: format!("Id({:?}, {:?}, {:?})", ty_a, lhs, rhs),
                        found: format!("refl({:?})", x_val),
                    });
                }

                if let Some(turbine) = self.turbine {
                    let snap =
                        crate::turbine::AtomicElabSnapshot::from_value(&expected, Quantity::Zero);
                    let _ = turbine.publish(expr, snap);
                }
                return Ok(Elaboration {
                    ty: expected,
                    usages: vec![],
                });
            } else {
                return Err(Error::TypeMismatch {
                    expr,
                    expected: "IdType".into(),
                    found: format!("{:?}", expected),
                });
            }
        }

        // A hole is a term of the expected type, to be determined by unification.
        // It is bound to one metavariable of its local context; `eval` reads the
        // same binding, and the elaboration fails unless it ends up solved.
        #[cfg(feature = "std")]
        if let (Expr::Hole, Some(turbine)) = (&term, self.turbine) {
            let Some(meta) = turbine.bind_hole(expr, env.len()) else {
                return Err(Error::SharedExpression(expr));
            };
            self.metas.push(MetaRecord {
                expr,
                meta,
                context: types.to_vec(),
                expected: expected.clone(),
            });
            let snap = crate::turbine::AtomicElabSnapshot::from_value(&expected, Quantity::Zero);
            let _ = turbine.publish(expr, snap);
            return Ok(Elaboration {
                ty: expected,
                usages: vec![],
            });
        }

        let elab = self.synth_term(expr, term, depth, env, types)?;

        let unified = self.convert(&elab.ty, &expected, depth);

        if !unified {
            if let (Value::Universe(l1), Value::Universe(l2)) = (&elab.ty, &expected) {
                if l1 <= l2 {
                    return Ok(Elaboration {
                        ty: expected,
                        usages: elab.usages,
                    });
                }
            }
            return Err(Error::TypeMismatch {
                expr,
                expected: format!("{:?}", expected),
                found: format!("{:?}", elab.ty),
            });
        }
        if let Some(turbine) = self.turbine {
            let snap = crate::turbine::AtomicElabSnapshot::from_value(&elab.ty, Quantity::Zero);
            let _ = turbine.publish(expr, snap);
        }
        Ok(Elaboration {
            ty: expected,
            usages: elab.usages,
        })
    }

    fn synth(
        &mut self,
        expr: ExprId,
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        let term = self.ast.expr(expr)?;
        if core::mem::replace(&mut self.seen[expr.index], true) {
            return Err(Error::SharedExpression(expr));
        }
        let elab = self.synth_term(expr, term, depth, env, types)?;
        if let Some(turbine) = self.turbine {
            let snap = crate::turbine::AtomicElabSnapshot::from_value(&elab.ty, Quantity::Zero);
            let _ = turbine.publish(expr, snap);
        }
        Ok(elab)
    }

    fn synth_term(
        &mut self,
        expr: ExprId,
        term: Expr,
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        match term {
            Expr::Var(level) => {
                if let Some(ty) = types.get(level.0) {
                    let mut usages = vec![Quantity::Zero; depth.max(level.0 + 1)];
                    usages[level.0] = Quantity::One;
                    Ok(Elaboration {
                        ty: ty.clone(),
                        usages,
                    })
                } else {
                    Err(Error::UnboundVariable { expr, level })
                }
            }
            Expr::Universe(level) => {
                let successor = level
                    .checked_add(1)
                    .ok_or(Error::UniverseOverflow { expr, level })?;
                Ok(Elaboration {
                    ty: Value::Universe(successor),
                    usages: vec![],
                })
            }
            Expr::UnitType => Ok(Elaboration {
                ty: Value::Universe(0),
                usages: vec![],
            }),
            Expr::Unit => Ok(Elaboration {
                ty: Value::UnitType,
                usages: vec![],
            }),
            Expr::Bool => Ok(Elaboration {
                ty: Value::Universe(0),
                usages: vec![],
            }),
            Expr::True | Expr::False => Ok(Elaboration {
                ty: Value::Bool,
                usages: vec![],
            }),
            Expr::Hole => {
                // With the hosted solver a hole is handled by `check`, which knows
                // its type. Here that type would be a second, untyped unknown.
                #[cfg(feature = "std")]
                if self.turbine.is_some() {
                    return Err(Error::CannotInferHole(expr));
                }
                Err(Error::TypeMismatch {
                    expr,
                    expected: "hole inference requires std and a turbine".into(),
                    found: "?".into(),
                })
            }
            // A raw metavariable node records no type, so it cannot be checked
            // against one. Holes are the only source-level way to introduce one.
            Expr::Meta(id) => Err(Error::TypeMismatch {
                expr,
                expected: "resolved term".into(),
                found: format!("Meta({:?})", id),
            }),
            Expr::If { cond, conseq, alt } => {
                let cond_elab = self.check(cond, Value::Bool, depth, env, types)?;
                let conseq_elab = self.synth(conseq, depth, env, types)?;
                let alt_elab = self.check(alt, conseq_elab.ty.clone(), depth, env, types)?;

                let branch_len = conseq_elab.usages.len().max(alt_elab.usages.len());
                let mut branch_usages = vec![Quantity::Zero; branch_len];
                for (i, slot) in branch_usages.iter_mut().enumerate() {
                    let u_c = conseq_elab.usages.get(i).copied().unwrap_or(Quantity::Zero);
                    let u_a = alt_elab.usages.get(i).copied().unwrap_or(Quantity::Zero);
                    *slot = u_c.branch(u_a);
                }

                let mut usages = cond_elab.usages;
                let max_len = usages.len().max(branch_usages.len());
                usages.resize(max_len, Quantity::Zero);
                for (i, u) in branch_usages.into_iter().enumerate() {
                    usages[i] = usages[i].plus(u);
                }

                Ok(Elaboration {
                    ty: conseq_elab.ty,
                    usages,
                })
            }
            Expr::Fst(body) => {
                let body_elab = self.synth(body, depth, env, types)?;
                if let Value::Sigma(q, dom, _) = body_elab.ty {
                    if q == Quantity::Zero {
                        return Err(Error::UsageMismatch {
                            expr,
                            declared: Quantity::Zero,
                            observed: Quantity::One,
                        });
                    }
                    Ok(Elaboration {
                        ty: *dom,
                        usages: body_elab.usages,
                    })
                } else {
                    Err(Error::TypeMismatch {
                        expr: body,
                        expected: "Sigma".into(),
                        found: format!("{:?}", body_elab.ty),
                    })
                }
            }
            Expr::Snd(body) => {
                let body_elab = self.synth(body, depth, env, types)?;
                if let Value::Sigma(_q, _, cod_closure) = body_elab.ty {
                    let body_val = eval(self.ast, body, env, self.turbine);
                    let fst_val = crate::eval::first_projection(self.ast, body_val, self.turbine);
                    Ok(Elaboration {
                        ty: cod_closure.instantiate(self.ast, fst_val, self.turbine),
                        usages: body_elab.usages,
                    })
                } else {
                    Err(Error::TypeMismatch {
                        expr: body,
                        expected: "Sigma".into(),
                        found: format!("{:?}", body_elab.ty),
                    })
                }
            }
            Expr::Sigma {
                quantity: _,
                domain,
                codomain,
            } => {
                let dom_elab = self.synth(domain, depth, env, types)?;
                let u_dom = match dom_elab.ty {
                    Value::Universe(u) => u,
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: domain,
                            expected: "Universe".into(),
                            found: format!("{:?}", dom_elab.ty),
                        });
                    }
                };
                let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                let mut new_env = env.to_vec();
                new_env.push(var);
                let dom_val = eval(self.ast, domain, env, self.turbine);
                let mut new_types = types.to_vec();
                new_types.push(dom_val);
                let cod_elab = self.synth(codomain, depth + 1, &new_env, &new_types)?;
                let u_cod = match cod_elab.ty {
                    Value::Universe(u) => u,
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: codomain,
                            expected: "Universe".into(),
                            found: format!("{:?}", cod_elab.ty),
                        });
                    }
                };
                Ok(Elaboration {
                    ty: Value::Universe(u_dom.max(u_cod)),
                    usages: vec![],
                })
            }
            Expr::Pi {
                plicity: _,
                quantity: _,
                domain,
                codomain,
            } => {
                let dom_elab = self.synth(domain, depth, env, types)?;
                let u_dom = match dom_elab.ty {
                    Value::Universe(u) => u,
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: domain,
                            expected: "Universe".into(),
                            found: format!("{:?}", dom_elab.ty),
                        });
                    }
                };
                let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
                let mut new_env = env.to_vec();
                new_env.push(var);
                let dom_val = eval(self.ast, domain, env, self.turbine);
                let mut new_types = types.to_vec();
                new_types.push(dom_val);
                let cod_elab = self.synth(codomain, depth + 1, &new_env, &new_types)?;
                let u_cod = match cod_elab.ty {
                    Value::Universe(u) => u,
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: codomain,
                            expected: "Universe".into(),
                            found: format!("{:?}", cod_elab.ty),
                        });
                    }
                };
                Ok(Elaboration {
                    ty: Value::Universe(u_dom.max(u_cod)),
                    usages: vec![],
                })
            }
            Expr::Ann { term, ty } => {
                let ty_elab = self.synth(ty, depth, env, types)?;
                match ty_elab.ty {
                    Value::Universe(_) => {}
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: ty,
                            expected: "Universe".into(),
                            found: format!("{:?}", ty_elab.ty),
                        });
                    }
                };
                let ty_val = eval(self.ast, ty, env, self.turbine);
                let elab = self.check(term, ty_val, depth, env, types)?;
                Ok(elab)
            }
            Expr::App {
                plicity,
                function,
                argument,
            } => {
                let mut f_elab = self.synth(function, depth, env, types)?;

                #[cfg(feature = "std")]
                let mut implicits_to_insert = Vec::new();
                #[cfg(feature = "std")]
                while let Value::Pi(plic, _decl_q, dom, cod) = f_elab.ty.clone() {
                    if plic == crate::ast::Plicity::Implicit
                        && plicity == crate::ast::Plicity::Explicit
                    {
                        if let Some(turbine) = self.turbine {
                            let meta_val_id = turbine.new_meta_in_context(env.len());
                            let meta_val = Value::Meta(meta_val_id, env.to_vec());
                            f_elab.ty = cod.instantiate(self.ast, meta_val, self.turbine);
                            implicits_to_insert.push(meta_val_id);
                            self.metas.push(MetaRecord {
                                expr,
                                meta: meta_val_id,
                                context: types.to_vec(),
                                expected: *dom,
                            });
                            continue;
                        }
                        return Err(Error::TypeMismatch {
                            expr: function,
                            expected: "explicit arguments".to_string(),
                            found: "implicit inference requires std and a turbine".to_string(),
                        });
                    } else {
                        break;
                    }
                }

                #[cfg(not(feature = "std"))]
                if matches!(f_elab.ty, Value::Pi(crate::ast::Plicity::Implicit, ..))
                    && plicity == crate::ast::Plicity::Explicit
                {
                    return Err(Error::TypeMismatch {
                        expr: function,
                        expected: "explicit arguments".to_string(),
                        found: "implicit inference requires std and a turbine".to_string(),
                    });
                }

                // `eval` re-applies inserted arguments at every evaluation of this
                // node through the engine, so the node is recorded even when none
                // were inserted: an elaboration that inserts must not share it.
                #[cfg(feature = "std")]
                if let Some(turbine) = self.turbine {
                    if !turbine.bind_application(expr, implicits_to_insert) {
                        return Err(Error::SharedExpression(expr));
                    }
                }

                if let Value::Pi(plic, decl_q, dom, cod) = f_elab.ty {
                    if plicity != plic {
                        return Err(Error::PlicityMismatch {
                            expr,
                            expected: plic,
                            found: plicity,
                        });
                    }
                    let mut arg_elab = self.check(argument, *dom, depth, env, types)?;

                    // Multiply argument usages by the Pi declared quantity
                    for u in arg_elab.usages.iter_mut() {
                        *u = u.times(decl_q);
                    }

                    // Merge usages using `plus`
                    let max_len = f_elab.usages.len().max(arg_elab.usages.len());
                    f_elab.usages.resize(max_len, Quantity::Zero);
                    for (i, u) in arg_elab.usages.into_iter().enumerate() {
                        f_elab.usages[i] = f_elab.usages[i].plus(u);
                    }

                    let arg_val = eval(self.ast, argument, env, self.turbine);
                    Ok(Elaboration {
                        ty: cod.instantiate(self.ast, arg_val, self.turbine),
                        usages: f_elab.usages,
                    })
                } else {
                    Err(Error::ExpectedFunction {
                        expr: function,
                        found: format!("{:?}", f_elab.ty),
                    })
                }
            }
            Expr::Lambda { .. } => Err(Error::CannotInferLambda(expr)),
            Expr::Pair { .. } => Err(Error::CannotInferLambda(expr)),
            Expr::NatType => {
                let ty = Value::Universe(0);
                Ok(Elaboration { ty, usages: vec![] })
            }
            Expr::Zero => {
                let ty = Value::NatType;
                Ok(Elaboration { ty, usages: vec![] })
            }
            Expr::Succ(n) => {
                let n_elab = self.check(n, Value::NatType, depth, env, types)?;
                Ok(Elaboration {
                    ty: Value::NatType,
                    usages: n_elab.usages,
                })
            }
            Expr::Ind { mot, z, s, target } => {
                self.synth_ind((mot, z, s, target), depth, env, types)
            }
            Expr::IdType { ty, lhs, rhs } => {
                let ty_elab = self.synth(ty, depth, env, types)?;
                let u_level = match ty_elab.ty {
                    Value::Universe(u) => u,
                    _ => {
                        return Err(Error::TypeMismatch {
                            expr: ty,
                            expected: "Universe".into(),
                            found: format!("{:?}", ty_elab.ty),
                        });
                    }
                };
                let ty_val = eval(self.ast, ty, env, self.turbine);
                let _lhs_elab = self.check(lhs, ty_val.clone(), depth, env, types)?;
                let _rhs_elab = self.check(rhs, ty_val, depth, env, types)?;

                Ok(Elaboration {
                    ty: Value::Universe(u_level),
                    usages: vec![],
                })
            }
            Expr::Refl(x) => {
                let x_elab = self.synth(x, depth, env, types)?;
                let x_val = eval(self.ast, x, env, self.turbine);
                let ty = Value::IdType(
                    Box::new(x_elab.ty),
                    Box::new(x_val.clone()),
                    Box::new(x_val),
                );
                Ok(Elaboration { ty, usages: vec![] })
            }
            Expr::J { mot, base, target } => self.synth_j(mot, base, target, depth, env, types),
        }
    }

    fn require_explicit(expr: ExprId, plicity: crate::ast::Plicity) -> Result<(), Error> {
        if plicity != crate::ast::Plicity::Explicit {
            return Err(Error::PlicityMismatch {
                expr,
                expected: crate::ast::Plicity::Explicit,
                found: plicity,
            });
        }
        Ok(())
    }

    /// Check an erased type family against its explicit argument domains.
    /// Later domains may refer to earlier arguments at levels starting at `depth`.
    /// Return usages so direct lambdas enforce the same quantities as annotated ones.
    fn check_motive(
        &mut self,
        expr: ExprId,
        domains: &[Value],
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Vec<Quantity>, Error> {
        if let Some((domain, remaining)) = domains.split_first() {
            if let Expr::Lambda {
                plicity,
                quantity,
                body,
            } = self.ast.expr(expr)?
            {
                if core::mem::replace(&mut self.seen[expr.index], true) {
                    return Err(Error::SharedExpression(expr));
                }
                Self::require_explicit(expr, plicity)?;
                let mut new_env = env.to_vec();
                new_env.push(Value::Neutral(crate::eval::Neutral::Var(Level(depth))));
                let mut new_types = types.to_vec();
                new_types.push(domain.clone());
                let mut usages =
                    self.check_motive(body, remaining, depth + 1, &new_env, &new_types)?;
                let observed = usages.get(depth).copied().unwrap_or(Quantity::Zero);
                if !quantity.permits(observed) {
                    return Err(Error::UsageMismatch {
                        expr,
                        declared: quantity,
                        observed,
                    });
                }
                usages.truncate(depth);
                return Ok(usages);
            }
        }

        let elaboration = self.synth(expr, depth, env, types)?;
        let mut ty = elaboration.ty;
        for (offset, expected_domain) in domains.iter().enumerate() {
            let Value::Pi(plicity, _, domain, codomain) = ty else {
                return Err(Error::ExpectedFunction {
                    expr,
                    found: format!("{:?}", ty),
                });
            };
            Self::require_explicit(expr, plicity)?;
            if !self.convert(&domain, expected_domain, depth + offset) {
                return Err(Error::TypeMismatch {
                    expr,
                    expected: format!("{:?}", expected_domain),
                    found: format!("{:?}", domain),
                });
            }
            let var = Value::Neutral(crate::eval::Neutral::Var(Level(depth + offset)));
            ty = codomain.instantiate(self.ast, var, self.turbine);
        }
        if !matches!(ty, Value::Universe(_)) {
            return Err(Error::TypeMismatch {
                expr,
                expected: "Universe".into(),
                found: format!("{:?}", ty),
            });
        }
        Ok(elaboration.usages)
    }

    fn synth_ind(
        &mut self,
        (mot, z, s, target): (ExprId, ExprId, ExprId, ExprId),
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        let target_elab = self.synth(target, depth, env, types)?;
        let unified_target = self.convert(&target_elab.ty, &Value::NatType, depth);
        if !unified_target {
            return Err(Error::TypeMismatch {
                expr: target,
                expected: "Nat".into(),
                found: format!("{:?}", target_elab.ty),
            });
        }

        let target_val = crate::eval::eval(self.ast, target, env, self.turbine);

        self.check_motive(mot, &[Value::NatType], depth, env, types)?;
        let mot_val = crate::eval::eval(self.ast, mot, env, self.turbine);

        let z_ty = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            mot_val.clone(),
            Value::Zero,
            self.turbine,
        );
        let mut z_elab = self.check(z, z_ty, depth, env, types)?;

        let s_term = self.ast.expr(s)?;
        let (mut s_usages, q_ih_scale) = if let Expr::Lambda {
            plicity,
            quantity: q_n,
            body: s_body1,
        } = s_term
        {
            Self::require_explicit(s, plicity)?;
            let mut env1 = env.to_vec();
            let mut types1 = types.to_vec();
            types1.push(Value::NatType);
            let var_n = Value::Neutral(crate::eval::Neutral::Var(crate::ast::Level(depth)));
            env1.push(var_n.clone());

            let s_body1_term = self.ast.expr(s_body1)?;
            if let Expr::Lambda {
                plicity,
                quantity: q_ih,
                body: s_body2,
            } = s_body1_term
            {
                Self::require_explicit(s_body1, plicity)?;
                let mut env2 = env1;
                let mut types2 = types1;

                let mot_n = crate::eval::apply(
                    self.ast,
                    crate::ast::Plicity::Explicit,
                    mot_val.clone(),
                    var_n.clone(),
                    self.turbine,
                );
                types2.push(mot_n);
                let var_ih =
                    Value::Neutral(crate::eval::Neutral::Var(crate::ast::Level(depth + 1)));
                env2.push(var_ih);

                let succ_n = Value::Succ(Box::new(var_n));
                let mot_succ_n = crate::eval::apply(
                    self.ast,
                    crate::ast::Plicity::Explicit,
                    mot_val.clone(),
                    succ_n,
                    self.turbine,
                );

                let mut s_body_elab = self.check(s_body2, mot_succ_n, depth + 2, &env2, &types2)?;
                let obs_ih = s_body_elab
                    .usages
                    .get(depth + 1)
                    .copied()
                    .unwrap_or(Quantity::Zero);
                if !q_ih.permits(obs_ih) {
                    return Err(Error::UsageMismatch {
                        expr: s_body1,
                        declared: q_ih,
                        observed: obs_ih,
                    });
                }
                let obs_n = s_body_elab
                    .usages
                    .get(depth)
                    .copied()
                    .unwrap_or(Quantity::Zero);
                if !q_n.permits(obs_n) {
                    return Err(Error::UsageMismatch {
                        expr: s,
                        declared: q_n,
                        observed: obs_n,
                    });
                }
                if s_body_elab.usages.len() > depth {
                    s_body_elab.usages.truncate(depth);
                }
                // If `target` is dynamically zero or non-zero, base case `z` is used once at 0
                // and `q_ih^k` times at step k. Thus `q_ih == Zero` or `q_ih == Omega` (or `obs_ih != One`)
                // makes base case usage non-uniform across recursion depths, escalating to Omega.
                let base_scale = if q_ih == Quantity::One && obs_ih == Quantity::One {
                    Quantity::One
                } else {
                    Quantity::Omega
                };
                (s_body_elab.usages, base_scale)
            } else {
                return Err(Error::ExpectedFunction {
                    expr: s_body1,
                    found: format!("{:?}", s_body1_term),
                });
            }
        } else {
            return Err(Error::ExpectedFunction {
                expr: s,
                found: format!("{:?}", s_term),
            });
        };

        for u in z_elab.usages.iter_mut() {
            *u = u.times(q_ih_scale);
        }
        for u in s_usages.iter_mut() {
            *u = u.times(Quantity::Omega);
        }

        let mut usages = target_elab.usages;
        let max_len = usages.len().max(z_elab.usages.len()).max(s_usages.len());
        usages.resize(max_len, Quantity::Zero);
        for (i, u) in z_elab.usages.into_iter().enumerate() {
            usages[i] = usages[i].plus(u);
        }
        for (i, u) in s_usages.into_iter().enumerate() {
            usages[i] = usages[i].plus(u);
        }

        let ret_ty = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            mot_val,
            target_val,
            self.turbine,
        );
        Ok(Elaboration { ty: ret_ty, usages })
    }

    fn synth_j(
        &mut self,
        mot: ExprId,
        base: ExprId,
        target: ExprId,
        depth: usize,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        let target_elab = self.synth(target, depth, env, types)?;
        let (ty_a, lhs, rhs) = match target_elab.ty {
            Value::IdType(ty_a, lhs, rhs) => (*ty_a, *lhs, *rhs),
            _ => {
                return Err(Error::TypeMismatch {
                    expr: target,
                    expected: "IdType".into(),
                    found: format!("{:?}", target_elab.ty),
                });
            }
        };
        let target_val = eval(self.ast, target, env, self.turbine);
        let endpoint = Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
        let proof_ty = Value::IdType(
            Box::new(ty_a.clone()),
            Box::new(lhs.clone()),
            Box::new(endpoint),
        );
        self.check_motive(mot, &[ty_a, proof_ty], depth, env, types)?;
        let mot_val = eval(self.ast, mot, env, self.turbine);

        let refl_lhs = Value::Refl(Box::new(lhs.clone()));
        let step1 = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            mot_val.clone(),
            lhs,
            self.turbine,
        );
        let expected_base_ty = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            step1,
            refl_lhs,
            self.turbine,
        );
        let base_elab = self.check(base, expected_base_ty, depth, env, types)?;

        let step_rhs = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            mot_val,
            rhs,
            self.turbine,
        );
        let ret_ty = crate::eval::apply(
            self.ast,
            crate::ast::Plicity::Explicit,
            step_rhs,
            target_val,
            self.turbine,
        );

        Ok(Elaboration {
            ty: ret_ty,
            usages: base_elab.usages,
        })
    }
}
