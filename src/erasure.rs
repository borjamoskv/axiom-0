//! Proof Erasure and Runtime Transduction for Quantitative Type Theory (QTT).
//!
//! Implements strict computational extraction from verified AXIOM-0 terms:
//! 1. All quantities with $\mathcal{Q} = 0$ (types, equality proofs, erased arguments) are eradicated.
//! 2. Martin-Löf identity eliminators $J(P, d, a, p)$ collapse definitionally to $d$ ($O(0)$ overhead).
//! 3. $\Sigma$-types with erased second components (subsets/refinements) unbox directly into raw scalars.
//! 4. Peano natural numbers unbox into native 64-bit unsigned integers (`u64`).
//! 5. Emits pure C99 code for zero-cost foreign function interfacing (C-ABI).

use crate::ast::{Ast, AstError, Expr, ExprId, Level, Quantity};
use alloc::{boxed::Box, vec::Vec};

/// An untyped, erased runtime term stripped of all logical proofs and type annotations.
#[derive(Debug, PartialEq, Eq)]
pub enum RuntimeTerm {
    /// Erased proof, type, or zero-quantity computational marker.
    Erased,
    /// Computational unit value `()`.
    Unit,
    /// Boolean primitive.
    Bool(bool),
    /// Unboxed 64-bit unsigned machine integer.
    Nat(u64),
    /// Successor constructor for non-constant natural terms.
    Succ(Box<RuntimeTerm>),
    /// Runtime De Bruijn variable level.
    Var(usize),
    /// Runtime function abstraction (only retained for $\mathcal{Q} \neq 0$ parameters).
    Lam(Box<RuntimeTerm>),
    /// Runtime closure pairing an abstraction body with captured environment.
    Closure(Box<RuntimeTerm>, Vec<RuntimeTerm>),
    /// Runtime function application.
    App(Box<RuntimeTerm>, Box<RuntimeTerm>),
    /// Primitive branch instruction.
    If {
        cond: Box<RuntimeTerm>,
        conseq: Box<RuntimeTerm>,
        alt: Box<RuntimeTerm>,
    },
    /// Runtime pair (only retained if both components are computational).
    Pair(Box<RuntimeTerm>, Box<RuntimeTerm>),
    /// First projection $\pi_1$.
    Fst(Box<RuntimeTerm>),
    /// Second projection $\pi_2$.
    Snd(Box<RuntimeTerm>),
    /// Primitive recursion on Peano naturals.
    NatRec {
        base: Box<RuntimeTerm>,
        step: Box<RuntimeTerm>,
        target: Box<RuntimeTerm>,
    },
}

impl RuntimeTerm {
    /// Returns true if this term is an erased proof or type marker.
    pub fn is_erased(&self) -> bool {
        matches!(self, Self::Erased | Self::Unit)
    }

    /// Returns true if this term is strictly a non-computational erased proof/type (`RuntimeTerm::Erased`).
    pub fn is_proof_erased(&self) -> bool {
        matches!(self, Self::Erased)
    }

    /// Whether evaluation is waiting for a variable or a blocked computation.
    fn is_stuck(&self) -> bool {
        match self {
            Self::Var(_)
            | Self::Succ(_)
            | Self::App(..)
            | Self::If { .. }
            | Self::Fst(_)
            | Self::Snd(_)
            | Self::NatRec { .. } => true,
            Self::Erased
            | Self::Unit
            | Self::Bool(_)
            | Self::Nat(_)
            | Self::Lam(_)
            | Self::Closure(..)
            | Self::Pair(..) => false,
        }
    }

    /// Size in AST nodes of the erased runtime term.
    pub fn node_count(&self) -> usize {
        self.count_with_depth_limit(usize::MAX)
            .unwrap_or(usize::MAX)
    }

    // The raw C emitter also accepts hand-built trees. Check these iteratively
    // before rendering, including unselected fields of literal pairs.
    fn count_with_depth_limit(&self, limit: usize) -> Option<usize> {
        let mut work = crate::stack::Stack::<_, 8>::new();
        work.push((self, limit));
        let mut count = 0;
        while let Some((node, remaining)) = work.pop() {
            let next = remaining.checked_sub(1)?;
            count += 1;
            match node {
                Self::Succ(b)
                | Self::Lam(b)
                | Self::Closure(b, _)
                | Self::Fst(b)
                | Self::Snd(b) => work.push((b, next)),
                Self::App(a, b) | Self::Pair(a, b) => {
                    work.extend([(a.as_ref(), next), (b.as_ref(), next)])
                }
                Self::If { cond, conseq, alt }
                | Self::NatRec {
                    base: cond,
                    step: conseq,
                    target: alt,
                } => work.extend([
                    (cond.as_ref(), next),
                    (conseq.as_ref(), next),
                    (alt.as_ref(), next),
                ]),
                _ => {}
            }
        }
        Some(count)
    }
}

mod traversal;

/// Erases proofs, types, and zero-quantity parameters from an elaborated AST.
pub fn erase_expression(ast: &Ast, root: ExprId) -> Result<RuntimeTerm, AstError> {
    ast.validate_erasure_depth(root)?;
    traversal::erase(ast, root).map(normalize_erased_root)
}

fn normalize_erased_root(term: RuntimeTerm) -> RuntimeTerm {
    match term {
        RuntimeTerm::Erased => RuntimeTerm::Unit,
        other => other,
    }
}

/// Whether inhabitants of this type are erased (types themselves or equality proofs).
/// Values of Nat, Bool, Unit, Pi and Sigma types remain computational.
fn is_type_or_proof_value(val: &crate::eval::Value) -> bool {
    use crate::eval::Value;
    matches!(val, Value::Universe(_) | Value::IdType(..))
}

/// Extracts the domain type (`Value`) of a lambda binder if known from an enclosing `Pi` type.
fn extract_pi_domain_and_codomain(
    ast: &Ast,
    expected_ty: Option<crate::eval::Value>,
    depth: usize,
) -> (Option<crate::eval::Value>, Option<crate::eval::Value>) {
    if let Some(crate::eval::Value::Pi(_plic, _q, dom, cod)) = expected_ty {
        let var = crate::eval::Value::Neutral(crate::eval::Neutral::Var(Level(depth)));
        let cod_val = cod.instantiate(ast, var, None);
        (Some(*dom), Some(cod_val))
    } else {
        (None, None)
    }
}

mod runtime;
pub use runtime::eval_runtime;

mod codegen;
mod compile;
pub use codegen::{CodegenError, emit_c_code, try_emit_c_code};
pub use compile::{
    CertificateInput, CompileError, compile_c99, compile_c99_with_witness, prepare_certificate,
};

#[cfg(test)]
mod tests;
