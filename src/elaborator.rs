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
mod scale_tests;
#[cfg(test)]
mod tests;
#[cfg(feature = "std")]
mod unify;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    SharedExpression(ExprId),
    NestingLimitExceeded {
        expr: ExprId,
        limit: usize,
    },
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
    validate_depth(ast, root)?;
    let mut checker = Checker::new(ast);
    checker.traverse(root, None, env, types)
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
    validate_depth(ast, root)?;
    let mut checker = Checker::new(ast);
    checker.traverse(root, Some(expected), env, types)
}

fn validate_depth(ast: &Ast, expr: ExprId) -> Result<(), Error> {
    let limit = crate::ast::MAX_TERM_DEPTH;
    if ast.height(expr)? > limit {
        return Err(Error::NestingLimitExceeded { expr, limit });
    }
    Ok(())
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
    validate_depth(ast, root)?;
    let mut checker = Checker::with_turbine(ast, turbine);
    let mut elaboration = checker.traverse(root, None, &env, types)?;
    checker.require_solved_metas(types.len(), &mut elaboration.usages)?;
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
    validate_depth(ast, root)?;
    let mut checker = Checker::with_turbine(ast, turbine);
    let mut elaboration = checker.traverse(root, Some(expected), &env, types)?;
    checker.require_solved_metas(types.len(), &mut elaboration.usages)?;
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
fn occurs(
    ast: &Ast,
    turbine: &crate::turbine::TurbineEngine,
    target: crate::ast::MetaId,
    value: &Value,
    depth: usize,
) -> bool {
    use crate::ast::MetaId;
    use crate::eval::Neutral;
    use std::collections::HashSet;
    enum Task {
        Scan(Value, usize),
        Enter(MetaId, usize),
        Leave(MetaId),
    }
    let mut pending = vec![Task::Scan(value.clone(), depth)];
    let mut active = HashSet::new();
    let mut clean = HashSet::new();
    while let Some(task) = pending.pop() {
        match task {
            Task::Scan(value, d) => {
                let found = crate::turbine::Mentions::of(&value);
                if found.metas.contains(&target) {
                    value.discard();
                    return true;
                }
                for closure in found.closures {
                    let var = Value::Neutral(Neutral::Var(Level(d)));
                    let body = closure.clone().instantiate(ast, var, Some(turbine));
                    pending.push(Task::Scan(body, d + 1));
                }
                pending.extend(found.metas.into_iter().map(|m| Task::Enter(m, d)));
                value.discard();
            }
            Task::Enter(m, d) => {
                if clean.contains(&m) {
                    continue;
                }
                let Some(solution) = turbine.solution_value(m) else {
                    continue;
                };
                if !active.insert(m) {
                    return true;
                }
                pending.push(Task::Leave(m));
                pending.push(Task::Scan(
                    solution,
                    d.max(turbine.meta_context_len(m).unwrap_or(0)),
                ));
            }
            Task::Leave(m) => {
                active.remove(&m);
                clean.insert(m);
            }
        }
    }
    false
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
    // A solution has no syntactic usage vector. While leaving each binder,
    // record the levels it must not capture. None denotes an erased position.
    restrictions: Option<Vec<(usize, Quantity)>>,
}

// AST children always precede their parent. Number bits backwards from
// the checked root so a small query in a large arena stays small. Keep
// the first word inline and allocate additional words only on demand.
#[derive(Default)]
struct Visited {
    root: Option<usize>,
    first: usize,
    extra: Vec<usize>,
}

impl Visited {
    fn insert(&mut self, index: usize) -> bool {
        let root = *self.root.get_or_insert(index);
        let Some(offset) = root.checked_sub(index) else {
            return false;
        };
        let bits = usize::BITS as usize;
        let word = offset / bits;
        let mask = 1usize << (offset % bits);
        let slot = if word == 0 {
            &mut self.first
        } else {
            if self.extra.len() < word {
                self.extra.resize(word, 0);
            }
            &mut self.extra[word - 1]
        };
        let fresh = *slot & mask == 0;
        *slot |= mask;
        fresh
    }
}

pub struct Checker<'a> {
    ast: &'a Ast,
    seen: Visited,
    turbine: Option<&'a crate::turbine::TurbineEngine>,
    /// Holes and inserted implicit arguments this elaboration relies on.
    #[cfg(feature = "std")]
    metas: Vec<MetaRecord>,
}

impl<'a> Checker<'a> {
    pub fn new(ast: &'a Ast) -> Self {
        Self {
            ast,
            seen: Visited::default(),
            turbine: None,
            #[cfg(feature = "std")]
            metas: Vec::new(),
        }
    }

    pub fn with_turbine(ast: &'a Ast, turbine: &'a crate::turbine::TurbineEngine) -> Self {
        Self {
            ast,
            seen: Visited::default(),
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
    fn require_solved_metas(
        &self,
        outer_depth: usize,
        usages: &mut Vec<Quantity>,
    ) -> Result<(), Error> {
        #[cfg(not(feature = "std"))]
        let _ = (outer_depth, usages);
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
                let (solution, levels) =
                    turbine
                        .solution_with_levels(record.meta)
                        .ok_or(Error::UnsolvedMeta {
                            expr: record.expr,
                            meta: record.meta,
                        })?;
                let expected = crate::eval::renormalise(self.ast, record.expected.clone(), turbine);
                if let Some(restrictions) = &record.restrictions {
                    if !matches!(expected, Value::Universe(_) | Value::IdType(..)) {
                        // Free levels are an upper bound, not a usage count. A
                        // hidden use cannot be certified linear or erased.
                        for &(level, declared) in restrictions {
                            if levels.binary_search(&level).is_ok() {
                                return Err(Error::UsageMismatch {
                                    expr: record.expr,
                                    declared,
                                    observed: Quantity::Omega,
                                });
                            }
                        }
                        for level in levels.into_iter().take_while(|&level| level < outer_depth) {
                            if usages.len() <= level {
                                usages.resize(level + 1, Quantity::Zero);
                            }
                            usages[level] = Quantity::Omega;
                        }
                    }
                }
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
        fn stuck_on_variable(mut neutral: &Neutral) -> bool {
            loop {
                neutral = match neutral {
                    Neutral::Var(_) => return true,
                    Neutral::Meta(..) => return false,
                    Neutral::App(_, head, _)
                    | Neutral::Fst(head)
                    | Neutral::Snd(head)
                    | Neutral::If(head, _, _)
                    | Neutral::Ind(_, _, _, head)
                    | Neutral::J(_, _, head) => head,
                };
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
        enum Task {
            Classify(Value),
            Carrier,
            Codomain(Value, crate::eval::Closure),
            Branch(Value),
            Join(Sort, bool),
        }
        let mut context = context.to_vec();
        let mut work = vec![Task::Classify(value.clone())];
        let mut result = Sort::Unknown;
        while let Some(task) = work.pop() {
            let value = match task {
                Task::Classify(v) => turbine.force(self.ast, v),
                Task::Carrier => {
                    if !matches!(result, Sort::Type(_)) {
                        return Sort::Unknown;
                    }
                    continue;
                }
                Task::Codomain(domain, codomain) => {
                    if !matches!(result, Sort::Type(_)) {
                        return Sort::Unknown;
                    }
                    let var = Value::Neutral(Neutral::Var(Level(context.len())));
                    context.push(domain);
                    work.push(Task::Join(result, true));
                    work.push(Task::Classify(codomain.instantiate(
                        self.ast,
                        var,
                        Some(turbine),
                    )));
                    result = Sort::Unknown;
                    continue;
                }
                Task::Branch(alt) => {
                    work.push(Task::Join(result, false));
                    work.push(Task::Classify(alt));
                    result = Sort::Unknown;
                    continue;
                }
                Task::Join(first, binder) => {
                    if binder {
                        context.pop();
                    }
                    result = match (first, result) {
                        (Sort::Type(a), Sort::Type(b)) => Sort::Type(a.max(b)),
                        (Sort::Term, Sort::Term) if !binder => Sort::Term,
                        _ => return Sort::Unknown,
                    };
                    continue;
                }
            };
            result = match value {
                Value::Universe(level) => level.checked_add(1).map_or(Sort::Unknown, Sort::Type),
                Value::NatType | Value::Bool | Value::UnitType => Sort::Type(0),
                Value::IdType(carrier, _, _) => {
                    work.push(Task::Carrier);
                    work.push(Task::Classify(*carrier));
                    continue;
                }
                Value::Pi(_, _, domain, codomain) | Value::Sigma(_, domain, codomain) => {
                    work.push(Task::Codomain((*domain).clone(), codomain));
                    work.push(Task::Classify(*domain));
                    continue;
                }
                Value::Unit
                | Value::Zero
                | Value::Succ(_)
                | Value::SuccRun(..)
                | Value::True
                | Value::False
                | Value::Lam(..)
                | Value::Pair(..)
                | Value::Refl(_) => Sort::Term,
                Value::Neutral(Neutral::If(_, yes, no)) => {
                    work.push(Task::Branch(*no));
                    work.push(Task::Classify(*yes));
                    continue;
                }
                Value::Neutral(n) => match self.neutral_type(&n, &context, turbine) {
                    Some(ty) => self.sort_of_inhabitant(ty, turbine),
                    None => Sort::Unknown,
                },
                Value::Meta(meta, spine) => {
                    // A blocked substitution can only retain a closed universe bound.
                    let Some(record) = self.metas.iter().find(|r| r.meta == meta) else {
                        return Sort::Unknown;
                    };
                    if spine.len() != record.context.len() {
                        return Sort::Unknown;
                    }
                    match turbine.force(self.ast, record.expected.clone()) {
                        Value::Universe(level) => Sort::Type(level),
                        _ => Sort::Unknown,
                    }
                }
            };
        }
        result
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
        enum Step<'a> {
            Read(&'a Neutral),
            Resume(&'a Neutral),
            Fallback(&'a Neutral),
        }
        let mut work = vec![Step::Read(neutral)];
        let mut result = None;
        while let Some(step) = work.pop() {
            result = match step {
                Step::Read(head) => match head {
                    Neutral::Var(l) => context.get(l.0).cloned(),
                    Neutral::Meta(..) => None,
                    Neutral::Ind(mot, _, _, target) => Some(crate::eval::apply(
                        self.ast,
                        explicit,
                        (**mot).clone(),
                        Value::Neutral((**target).clone()),
                        Some(turbine),
                    )),
                    Neutral::If(_, yes, no) => {
                        if let Value::Neutral(n) = &**no {
                            work.push(Step::Fallback(n));
                        }
                        if let Value::Neutral(n) = &**yes {
                            work.push(Step::Read(n));
                        }
                        None
                    }
                    Neutral::App(_, inner, _)
                    | Neutral::Fst(inner)
                    | Neutral::Snd(inner)
                    | Neutral::J(_, _, inner) => {
                        work.push(Step::Resume(head));
                        work.push(Step::Read(inner));
                        None
                    }
                },
                Step::Fallback(n) => {
                    if result.is_none() {
                        work.push(Step::Read(n));
                    }
                    result
                }
                Step::Resume(head) => match (head, result.map(|ty| turbine.force(self.ast, ty))) {
                    (Neutral::App(_, _, arg), Some(Value::Pi(_, _, _, c))) => {
                        Some(c.instantiate(self.ast, (**arg).clone(), Some(turbine)))
                    }
                    (Neutral::Fst(_), Some(Value::Sigma(_, dom, _))) => Some(*dom),
                    (Neutral::Snd(pair), Some(Value::Sigma(_, _, c))) => Some(c.instantiate(
                        self.ast,
                        Value::Neutral(Neutral::Fst(pair.clone())),
                        Some(turbine),
                    )),
                    (Neutral::J(mot, _, target), Some(Value::IdType(_, _, rhs))) => {
                        let at = crate::eval::apply(
                            self.ast,
                            explicit,
                            (**mot).clone(),
                            *rhs,
                            Some(turbine),
                        );
                        Some(crate::eval::apply(
                            self.ast,
                            explicit,
                            at,
                            Value::Neutral((**target).clone()),
                            Some(turbine),
                        ))
                    }
                    _ => None,
                },
            };
        }
        result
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
        unify::compare(ast, a, b, depth, turbine)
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
            && !occurs(ast, turbine, m, val, depth)
            && turbine.solve_meta_in_transaction(m, val.clone(), true)
    }

    /// Explicit conversion is available without the hosted metavariable solver.
    fn convert(&self, a: &Value, b: &Value, depth: usize) -> bool {
        #[cfg(feature = "std")]
        if let Some(turbine) = self.turbine {
            return Self::unify(self.ast, a, b, depth, turbine);
        }
        equiv(self.ast, a, b, depth)
    }

    #[cfg(feature = "std")]
    fn restrict_captures(&mut self, start: usize, level: usize, quantity: Quantity) {
        if quantity != Quantity::Omega {
            for record in &mut self.metas[start..] {
                if let Some(restrictions) = &mut record.restrictions {
                    restrictions.push((level, quantity));
                }
            }
        }
    }

    #[cfg(feature = "std")]
    fn erase_captures(&mut self, start: usize) {
        for record in &mut self.metas[start..] {
            record.restrictions = None;
        }
    }

    // A previous constraint can expose a constructor needed by the next rule.
    // Only reduce the head, keeping blocked and out-of-scope solutions opaque.
    fn type_head(&self, ty: Value) -> Value {
        #[cfg(feature = "std")]
        if let Some(turbine) = self.turbine {
            return turbine.force(self.ast, ty);
        }
        ty
    }

    fn prepare_application(
        &mut self,
        expr: ExprId,
        plicity: crate::ast::Plicity,
        function: ExprId,
        f_elab: Elaboration,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        #[cfg(feature = "std")]
        let mut f_elab = f_elab;
        #[cfg(feature = "std")]
        let mut implicits_to_insert = Vec::new();
        #[cfg(feature = "std")]
        if plicity == crate::ast::Plicity::Explicit {
            while let Value::Pi(crate::ast::Plicity::Implicit, implicit_q, dom, cod) = f_elab.ty {
                if let Some(turbine) = self.turbine {
                    let meta_val_id = turbine.new_meta_in_context(env.len());
                    let meta_val = Value::Meta(meta_val_id, env.to_vec());
                    f_elab.ty = self.type_head(cod.instantiate(self.ast, meta_val, self.turbine));
                    implicits_to_insert.push(meta_val_id);
                    self.metas.push(MetaRecord {
                        expr,
                        meta: meta_val_id,
                        context: types.to_vec(),
                        expected: *dom,
                        restrictions: (implicit_q != Quantity::Zero).then(Vec::new),
                    });
                    continue;
                }
                return Err(Error::TypeMismatch {
                    expr: function,
                    expected: "explicit arguments".to_string(),
                    found: "implicit inference requires std and a turbine".to_string(),
                });
            }
        }

        #[cfg(not(feature = "std"))]
        let _ = (expr, env, types);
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

        Ok(f_elab)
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
}

mod traversal;
