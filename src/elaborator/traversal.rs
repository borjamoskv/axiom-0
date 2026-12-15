//! Bidirectional checking with an explicit continuation stack. Each child
//! leaves its result in a single register. A frame retains only the operands
//! still needed after the child returns. Scope exits restore both contexts.
use super::*;
use crate::{
    ast::Plicity,
    eval::{Closure, Neutral, apply},
    stack::Stack,
};

type Usage = Vec<Quantity>;

enum Frame {
    Visit(ExprId, Option<Value>),
    Publish(ExprId),
    PublishLambda(ExprId, crate::turbine::AtomicElabSnapshot),
    Convert(ExprId, Value),
    Normalize(usize),
    Lambda(ExprId, Quantity, Option<Value>, usize),
    Pair(ExprId, ExprId, Value, usize),
    PairEnd(Value, Usage),
    CheckRefl(ExprId, ExprId, Value, usize),
    Refl(ExprId),
    Successors(ExprId, ExprId),
    Domain(ExprId, ExprId),
    Codomain(ExprId, u32),
    Condition(ExprId, ExprId),
    Consequent(Usage, ExprId),
    Alternative(Usage, Elaboration),
    Project(ExprId, ExprId, bool),
    Function(ExprId, Plicity, ExprId, ExprId),
    Argument(ExprId, Quantity, Closure, Usage, usize),
    Annotation(ExprId, ExprId),
    Identity(ExprId, ExprId, ExprId),
    Universe(u32),
    Motive(ExprId, alloc::vec::IntoIter<Value>),
    MotiveType(ExprId, alloc::vec::IntoIter<Value>),
    Leave(ExprId, Quantity),
    IndTarget(ExprId, ExprId, ExprId, ExprId),
    IndMotive(ExprId, ExprId, ExprId, ExprId, Usage),
    IndBase(ExprId, ExprId, Value, Usage),
    IndStep(
        ExprId,
        Value,
        Usage,
        usize,
        Quantity,
        Quantity,
        ExprId,
        ExprId,
    ),
    JTarget(ExprId, ExprId, ExprId),
    JMotive(ExprId, ExprId, ExprId, Value, Value),
    JBase(ExprId, Value, Value),
}

fn pure(ty: Value) -> Elaboration {
    Elaboration { ty, usages: vec![] }
}
fn variable(depth: usize) -> Value {
    Value::Neutral(Neutral::Var(Level(depth)))
}
fn mismatch(expr: ExprId, expected: &str, found: &Value) -> Error {
    Error::TypeMismatch {
        expr,
        expected: expected.into(),
        found: format!("{found:?}"),
    }
}
fn universe(expr: ExprId, ty: &Value) -> Result<u32, Error> {
    match ty {
        Value::Universe(i) => Ok(*i),
        other => Err(mismatch(expr, "Universe", other)),
    }
}
fn merge(mut left: Usage, right: Usage, scale: Quantity) -> Usage {
    left.resize(left.len().max(right.len()), Quantity::Zero);
    for (x, y) in left.iter_mut().zip(right) {
        *x = x.plus(y.times(scale));
    }
    left
}
fn permit(
    expr: ExprId,
    declared: Quantity,
    usages: &[Quantity],
    level: usize,
) -> Result<(), Error> {
    let observed = usages.get(level).copied().unwrap_or(Quantity::Zero);
    if declared.permits(observed) {
        Ok(())
    } else {
        Err(Error::UsageMismatch {
            expr,
            declared,
            observed,
        })
    }
}

impl Checker<'_> {
    fn mark(&self) -> usize {
        #[cfg(feature = "std")]
        {
            self.metas.len()
        }
        #[cfg(not(feature = "std"))]
        {
            0
        }
    }

    fn erased_since(&mut self, mark: usize) {
        #[cfg(feature = "std")]
        self.erase_captures(mark);
        #[cfg(not(feature = "std"))]
        let _ = mark;
    }

    fn visit_once(&mut self, id: ExprId) -> Result<Expr, Error> {
        let node = self.ast.expr(id)?;
        if !self.seen.insert(id.index) {
            return Err(Error::SharedExpression(id));
        }
        Ok(node)
    }

    fn step_lambda(&self, id: ExprId) -> Result<(Quantity, ExprId), Error> {
        match self.ast.expr(id)? {
            Expr::Lambda {
                plicity,
                quantity,
                body,
            } => {
                Self::require_explicit(id, plicity)?;
                Ok((quantity, body))
            }
            other => Err(Error::ExpectedFunction {
                expr: id,
                found: format!("{other:?}"),
            }),
        }
    }

    pub(super) fn traverse(
        &mut self,
        root: ExprId,
        expected: Option<Value>,
        env: &[Value],
        types: &[Value],
    ) -> Result<Elaboration, Error> {
        use Frame::*;
        let ast = self.ast;
        let turbine = self.turbine;
        let call = |fun, arg| apply(ast, Plicity::Explicit, fun, arg, turbine);
        let mut env = env.to_vec();
        let mut types = types.to_vec();
        let mut work = Stack::<Frame, 6>::new();
        work.push(Visit(root, expected));
        let mut result = pure(Value::Unit);
        while let Some(frame) = work.pop() {
            let depth = env.len();
            let value = |id| eval(ast, id, &env, turbine);
            match frame {
                Visit(expr, expected) => {
                    let term = self.visit_once(expr)?;
                    if turbine.is_some() && !matches!(term, Expr::Lambda { .. }) {
                        work.push(Publish(expr));
                    }
                    if let Some(expected) = expected {
                        let expected = self.type_head(expected);
                        match term {
                            Expr::Lambda {
                                plicity,
                                quantity,
                                body,
                            } => {
                                let nested = matches!(work.last(), Some(Lambda(..)));
                                if turbine.is_some() {
                                    let snapshot = crate::turbine::AtomicElabSnapshot::from_value(
                                        &expected,
                                        Quantity::Zero,
                                    );
                                    work.push(PublishLambda(expr, snapshot));
                                }
                                let Value::Pi(p, q, dom, c) = expected else {
                                    return Err(Error::ExpectedFunction {
                                        expr,
                                        found: format!("{expected:?}"),
                                    });
                                };
                                if plicity != p {
                                    return Err(Error::PlicityMismatch {
                                        expr,
                                        expected: p,
                                        found: plicity,
                                    });
                                }
                                if quantity != q {
                                    return Err(Error::QuantityMismatch {
                                        expr,
                                        expected: q,
                                        found: quantity,
                                    });
                                }
                                // An enclosing lambda consumes only the usage vector.
                                // Move the inner Pi into its body instead of retaining
                                // every prefix of the environment. Only publish the
                                // compact snapshot after the usage check succeeds.
                                let (domain, closure, saved) = if nested {
                                    (*dom, c, None)
                                } else {
                                    ((*dom).clone(), c.clone(), Some(Value::Pi(p, q, dom, c)))
                                };
                                let var = variable(depth);
                                let body_ty = closure.instantiate(ast, var.clone(), turbine);
                                env.push(var);
                                types.push(domain);
                                work.extend([
                                    Lambda(expr, quantity, saved, self.mark()),
                                    Visit(body, Some(body_ty)),
                                ]);
                                continue;
                            }
                            Expr::Pair { first, second } => {
                                let Value::Sigma(_, dom, _) = &expected else {
                                    return Err(mismatch(expr, "Sigma", &expected));
                                };
                                let ty = (**dom).clone();
                                work.extend([
                                    Pair(first, second, expected, self.mark()),
                                    Visit(first, Some(ty)),
                                ]);
                                continue;
                            }
                            Expr::Refl(x) if matches!(expected, Value::IdType(..)) => {
                                if let Value::IdType(dom, _, _) = &expected {
                                    let ty = (**dom).clone();
                                    work.extend([
                                        CheckRefl(expr, x, expected, self.mark()),
                                        Visit(x, Some(ty)),
                                    ]);
                                    continue;
                                }
                            }
                            #[cfg(feature = "std")]
                            Expr::Hole if turbine.is_some() => {
                                let meta = turbine
                                    .and_then(|t| t.bind_hole(expr, depth))
                                    .ok_or(Error::SharedExpression(expr))?;
                                self.metas.push(MetaRecord {
                                    expr,
                                    meta,
                                    context: types.clone(),
                                    expected: expected.clone(),
                                    restrictions: Some(Vec::new()),
                                });
                                result = pure(expected);
                                continue;
                            }
                            _ => {}
                        }
                        work.push(Convert(expr, expected));
                    }
                    if turbine.is_some() {
                        work.push(Normalize(self.mark()));
                    }
                    match term {
                        Expr::Var(level) => {
                            let ty = types
                                .get(level.0)
                                .ok_or(Error::UnboundVariable { expr, level })?;
                            let mut usages = vec![Quantity::Zero; depth];
                            usages[level.0] = Quantity::One;
                            result = Elaboration {
                                ty: ty.clone(),
                                usages,
                            };
                        }
                        Expr::Universe(level) => {
                            result = pure(Value::Universe(
                                level
                                    .checked_add(1)
                                    .ok_or(Error::UniverseOverflow { expr, level })?,
                            ))
                        }
                        Expr::UnitType | Expr::Bool | Expr::NatType => {
                            result = pure(Value::Universe(0))
                        }
                        Expr::Unit => result = pure(Value::UnitType),
                        Expr::True | Expr::False => result = pure(Value::Bool),
                        Expr::Zero => result = pure(Value::NatType),
                        Expr::Hole => {
                            #[cfg(feature = "std")]
                            if turbine.is_some() {
                                return Err(Error::CannotInferHole(expr));
                            }
                            return Err(Error::TypeMismatch {
                                expr,
                                expected: "hole inference requires std and a turbine".into(),
                                found: "?".into(),
                            });
                        }
                        Expr::Meta(id) => {
                            return Err(Error::TypeMismatch {
                                expr,
                                expected: "resolved term".into(),
                                found: format!("Meta({id:?})"),
                            });
                        }
                        Expr::Lambda { .. } | Expr::Pair { .. } => {
                            return Err(Error::CannotInferLambda(expr));
                        }
                        Expr::Succ(first) => {
                            let mut tail = first;
                            while let Expr::Succ(next) = ast.expr(tail)? {
                                self.visit_once(tail)?;
                                tail = next;
                            }
                            if turbine.is_some() {
                                work.push(Successors(first, tail));
                            }
                            work.push(Visit(tail, Some(Value::NatType)));
                        }
                        Expr::Pi {
                            domain, codomain, ..
                        }
                        | Expr::Sigma {
                            domain, codomain, ..
                        } => work.extend([Domain(domain, codomain), Visit(domain, None)]),
                        Expr::If { cond, conseq, alt } => {
                            work.extend([Condition(conseq, alt), Visit(cond, Some(Value::Bool))])
                        }
                        Expr::Fst(body) | Expr::Snd(body) => work.extend([
                            Project(expr, body, matches!(term, Expr::Fst(_))),
                            Visit(body, None),
                        ]),
                        Expr::Ann { term, ty } => {
                            work.extend([Annotation(term, ty), Visit(ty, None)])
                        }
                        Expr::App {
                            plicity,
                            function,
                            argument,
                        } => work.extend([
                            Function(expr, plicity, function, argument),
                            Visit(function, None),
                        ]),
                        Expr::IdType { ty, lhs, rhs } => {
                            work.extend([Identity(ty, lhs, rhs), Visit(ty, None)])
                        }
                        Expr::Refl(x) => work.extend([Refl(x), Visit(x, None)]),
                        Expr::Ind { mot, z, s, target } => {
                            work.extend([IndTarget(mot, z, s, target), Visit(target, None)])
                        }
                        Expr::J { mot, base, target } => {
                            work.extend([JTarget(mot, base, target), Visit(target, None)])
                        }
                    }
                }
                PublishLambda(expr, snapshot) => {
                    if let Some(engine) = turbine {
                        let _ = engine.publish(expr, snapshot);
                    }
                }
                Publish(expr) => {
                    if let Some(engine) = turbine {
                        let snap = crate::turbine::AtomicElabSnapshot::from_value(
                            &result.ty,
                            Quantity::Zero,
                        );
                        let _ = engine.publish(expr, snap);
                    }
                }
                Normalize(start) => {
                    result.ty = self.type_head(result.ty);
                    if matches!(result.ty, Value::Universe(_) | Value::IdType(..)) {
                        self.erased_since(start);
                    }
                }
                Convert(expr, expected) => {
                    if !self.convert(&result.ty, &expected, depth)
                        && !matches!((&result.ty,&expected),(Value::Universe(a),Value::Universe(b)) if a<=b)
                    {
                        return Err(mismatch(expr, &format!("{expected:?}"), &result.ty));
                    }
                    result.ty = expected;
                }
                Lambda(expr, q, ty, start) => {
                    env.pop();
                    types.pop();
                    #[cfg(feature = "std")]
                    self.restrict_captures(start, env.len(), q);
                    #[cfg(not(feature = "std"))]
                    let _ = start;
                    permit(expr, q, &result.usages, env.len())?;
                    result.usages.truncate(env.len());
                    if let Some(ty) = ty {
                        result.ty = ty;
                    }
                }
                Pair(first, second, ty, start) => {
                    let Value::Sigma(q, _, cod) = &ty else {
                        return Err(mismatch(first, "Sigma", &ty));
                    };
                    if *q == Quantity::Zero {
                        self.erased_since(start);
                    }
                    for usage in &mut result.usages {
                        *usage = usage.times(*q);
                    }
                    let expected = cod.clone().instantiate(ast, value(first), turbine);
                    work.extend([
                        PairEnd(ty, core::mem::take(&mut result.usages)),
                        Visit(second, Some(expected)),
                    ]);
                }
                PairEnd(ty, left) => {
                    result = Elaboration {
                        ty,
                        usages: merge(left, result.usages, Quantity::One),
                    }
                }
                CheckRefl(expr, x, ty, start) => {
                    self.erased_since(start);
                    let v = value(x);
                    if let Value::IdType(t, l, r) = &ty {
                        let lhs = self.convert(&v, l, depth);
                        let rhs = self.convert(&v, r, depth);
                        if !lhs || !rhs {
                            return Err(Error::TypeMismatch {
                                expr,
                                expected: format!("Id({t:?}, {l:?}, {r:?})"),
                                found: format!("refl({v:?})"),
                            });
                        }
                    }
                    result = pure(ty);
                }
                Refl(x) => {
                    let v = value(x);
                    result = pure(Value::IdType(
                        Box::new(result.ty),
                        Box::new(v.clone()),
                        Box::new(v),
                    ));
                }
                Successors(mut id, tail) => {
                    if let Some(engine) = turbine {
                        let snap = crate::turbine::AtomicElabSnapshot::from_value(
                            &Value::NatType,
                            Quantity::Zero,
                        );
                        while id != tail {
                            let Expr::Succ(n) = ast.expr(id)? else {
                                break;
                            };
                            let _ = engine.publish(id, snap);
                            id = n;
                        }
                    }
                }
                Domain(dom, cod) => {
                    let u = universe(dom, &result.ty)?;
                    types.push(value(dom));
                    env.push(variable(depth));
                    work.extend([Codomain(cod, u), Visit(cod, None)]);
                }
                Codomain(cod, u) => {
                    env.pop();
                    types.pop();
                    result = pure(Value::Universe(u.max(universe(cod, &result.ty)?)));
                }
                Condition(yes, no) => work.extend([
                    Consequent(core::mem::take(&mut result.usages), no),
                    Visit(yes, None),
                ]),
                Consequent(cond, no) => {
                    let expected = result.ty.clone();
                    work.extend([
                        Alternative(cond, core::mem::replace(&mut result, pure(Value::Unit))),
                        Visit(no, Some(expected)),
                    ]);
                }
                Alternative(cond, mut yes) => {
                    yes.usages
                        .resize(yes.usages.len().max(result.usages.len()), Quantity::Zero);
                    for (i, u) in yes.usages.iter_mut().enumerate() {
                        *u = u.branch(result.usages.get(i).copied().unwrap_or(Quantity::Zero));
                    }
                    result = Elaboration {
                        ty: yes.ty,
                        usages: merge(cond, yes.usages, Quantity::One),
                    };
                }
                Project(expr, body, first) => {
                    let Value::Sigma(q, dom, cod) = result.ty else {
                        return Err(mismatch(body, "Sigma", &result.ty));
                    };
                    result.ty = if first {
                        if q == Quantity::Zero {
                            return Err(Error::UsageMismatch {
                                expr,
                                declared: q,
                                observed: Quantity::One,
                            });
                        }
                        *dom
                    } else {
                        cod.instantiate(
                            ast,
                            crate::eval::first_projection(ast, value(body), turbine),
                            turbine,
                        )
                    };
                }
                Function(expr, p, function, arg) => {
                    let f = self.prepare_application(
                        expr,
                        p,
                        function,
                        core::mem::replace(&mut result, pure(Value::Unit)),
                        &env,
                        &types,
                    )?;
                    let Value::Pi(plic, q, dom, cod) = f.ty else {
                        return Err(Error::ExpectedFunction {
                            expr: function,
                            found: format!("{:?}", f.ty),
                        });
                    };
                    if p != plic {
                        return Err(Error::PlicityMismatch {
                            expr,
                            expected: plic,
                            found: p,
                        });
                    }
                    work.extend([
                        Argument(arg, q, cod, f.usages, self.mark()),
                        Visit(arg, Some(*dom)),
                    ]);
                }
                Argument(arg, q, cod, usages, start) => {
                    if q == Quantity::Zero {
                        self.erased_since(start);
                    }
                    result = Elaboration {
                        ty: cod.instantiate(ast, value(arg), turbine),
                        usages: merge(usages, result.usages, q),
                    };
                }
                Annotation(term, ty) => {
                    universe(ty, &result.ty)?;
                    work.push(Visit(term, Some(value(ty))));
                }
                Identity(ty, lhs, rhs) => {
                    let u = universe(ty, &result.ty)?;
                    let dom = value(ty);
                    work.extend([
                        Universe(u),
                        Visit(rhs, Some(dom.clone())),
                        Visit(lhs, Some(dom)),
                    ]);
                }
                Universe(u) => result = pure(Value::Universe(u)),
                Motive(id, mut domains) => {
                    if let (
                        Some(dom),
                        Expr::Lambda {
                            plicity,
                            quantity,
                            body,
                        },
                    ) = (domains.as_slice().first(), ast.expr(id)?)
                    {
                        self.visit_once(id)?;
                        Self::require_explicit(id, plicity)?;
                        env.push(variable(depth));
                        types.push(dom.clone());
                        domains.next();
                        work.extend([Leave(id, quantity), Motive(body, domains)]);
                    } else {
                        work.extend([MotiveType(id, domains), Visit(id, None)]);
                    }
                }
                MotiveType(expr, domains) => {
                    for (offset, expected) in domains.enumerate() {
                        let Value::Pi(p, _, dom, cod) = result.ty else {
                            return Err(Error::ExpectedFunction {
                                expr,
                                found: format!("{:?}", result.ty),
                            });
                        };
                        Self::require_explicit(expr, p)?;
                        if !self.convert(&dom, &expected, depth + offset) {
                            return Err(mismatch(expr, &format!("{expected:?}"), &dom));
                        }
                        result.ty =
                            self.type_head(cod.instantiate(ast, variable(depth + offset), turbine));
                    }
                    universe(expr, &result.ty)?;
                }
                Leave(expr, q) => {
                    env.pop();
                    types.pop();
                    permit(expr, q, &result.usages, env.len())?;
                    result.usages.truncate(env.len());
                }
                IndTarget(m, z, s, target) => {
                    if !self.convert(&result.ty, &Value::NatType, depth) {
                        return Err(mismatch(target, "Nat", &result.ty));
                    }
                    work.extend([
                        IndMotive(m, z, s, target, core::mem::take(&mut result.usages)),
                        Motive(m, vec![Value::NatType].into_iter()),
                    ]);
                }
                IndMotive(m, z, s, target, usages) => {
                    let mot = value(m);
                    let base = call(mot.clone(), Value::Zero);
                    work.extend([IndBase(s, target, mot, usages), Visit(z, Some(base))]);
                }
                IndBase(s, target, mot, usages) => {
                    let (qn, inner) = self.step_lambda(s)?;
                    let (qi, body) = self.step_lambda(inner)?;
                    let n = variable(depth);
                    let ih = call(mot.clone(), n.clone());
                    let expected = call(mot.clone(), Value::Succ(Box::new(n.clone())));
                    types.extend([Value::NatType, ih]);
                    env.extend([n, variable(depth + 1)]);
                    // Only a linear induction hypothesis preserves one use of
                    // the base independently of the number of iterations.
                    let scale = if qi == Quantity::One {
                        Quantity::One
                    } else {
                        Quantity::Omega
                    };
                    let usages = merge(usages, core::mem::take(&mut result.usages), scale);
                    work.extend([
                        IndStep(target, mot, usages, self.mark(), qn, qi, s, inner),
                        Visit(body, Some(expected)),
                    ]);
                }
                IndStep(target, mot, usages, start, qn, qi, s, inner) => {
                    let outer = depth - 2;
                    #[cfg(feature = "std")]
                    {
                        self.restrict_captures(start, outer, qn);
                        self.restrict_captures(start, outer + 1, qi);
                    }
                    #[cfg(not(feature = "std"))]
                    let _ = start;
                    permit(inner, qi, &result.usages, outer + 1)?;
                    permit(s, qn, &result.usages, outer)?;
                    types.truncate(outer);
                    env.truncate(outer);
                    result.usages.truncate(outer);
                    result.usages = merge(usages, result.usages, Quantity::Omega);
                    result.ty = call(mot, eval(ast, target, &env, turbine));
                }
                JTarget(m, base, target) => {
                    let actual = core::mem::replace(&mut result.ty, Value::Unit);
                    let Value::IdType(ty, l, r) = actual else {
                        return Err(mismatch(target, "IdType", &actual));
                    };
                    let proof = Value::IdType(ty.clone(), l.clone(), Box::new(variable(depth)));
                    work.extend([
                        JMotive(m, base, target, *l, *r),
                        Motive(m, vec![*ty, proof].into_iter()),
                    ]);
                }
                JMotive(m, base, target, l, r) => {
                    let mot = value(m);
                    let expected = call(call(mot.clone(), l.clone()), Value::Refl(Box::new(l)));
                    work.extend([JBase(target, mot, r), Visit(base, Some(expected))]);
                }
                JBase(target, mot, r) => result.ty = call(call(mot, r), value(target)),
            }
        }
        Ok(result)
    }
}
