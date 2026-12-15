use alloc::{string::String, vec::Vec};
use core::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quantity {
    Zero,
    One,
    Omega,
}

impl Quantity {
    /// Both possible continuations must agree to preserve an exact count.
    pub(crate) fn branch(self, alternative: Self) -> Self {
        if self == alternative {
            self
        } else {
            Self::Omega
        }
    }

    /// Usage of one outer variable in a fold with an unknown iteration count.
    /// An exact base usage survives only if every step preserves its accumulator.
    pub(crate) fn fold_usage(self, step: Self, accumulator: Self) -> Self {
        self.times(Self::One.branch(accumulator))
            .plus(step.times(Self::Omega))
    }

    pub const fn plus(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Zero, q) | (q, Self::Zero) => q,
            _ => Self::Omega,
        }
    }
    pub const fn times(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Zero, _) | (_, Self::Zero) => Self::Zero,
            (Self::One, q) | (q, Self::One) => q,
            _ => Self::Omega,
        }
    }
    pub const fn permits(self, observed: Self) -> bool {
        matches!(
            (self, observed),
            (Self::Zero, Self::Zero) | (Self::One, Self::One) | (Self::Omega, _)
        )
    }
}

impl fmt::Display for Quantity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Zero => "0",
            Self::One => "1",
            Self::Omega => "ω",
        })
    }
}

static NEXT_ARENA: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ArenaId(usize);

impl ArenaId {
    pub(crate) const fn raw(self) -> usize {
        self.0
    }

    fn fresh() -> Self {
        let mut current = NEXT_ARENA.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_add(1);
            match NEXT_ARENA.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Self(current),
                Err(actual) => current = actual,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId {
    pub(crate) arena: ArenaId,
    pub(crate) index: usize,
}

impl ExprId {
    pub const fn index(self) -> usize {
        self.index
    }
}

impl fmt::Display for ExprId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "e{}:{}", self.arena.0, self.index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Option<Self> {
        if start <= end {
            Some(Self { start, end })
        } else {
            None
        }
    }
    pub const fn start(self) -> usize {
        self.start
    }
    pub const fn end(self) -> usize {
        self.end
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MetaId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Plicity {
    Explicit,
    Implicit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Var(Level),
    Universe(u32),
    UnitType,
    Unit,
    Bool,
    True,
    False,
    Hole,
    NatType,
    Zero,
    Succ(ExprId),
    Ind {
        mot: ExprId,
        z: ExprId,
        s: ExprId,
        target: ExprId,
    },
    IdType {
        ty: ExprId,
        lhs: ExprId,
        rhs: ExprId,
    },
    Refl(ExprId),
    J {
        mot: ExprId,
        base: ExprId,
        target: ExprId,
    },
    Meta(MetaId),
    If {
        cond: ExprId,
        conseq: ExprId,
        alt: ExprId,
    },
    Sigma {
        quantity: Quantity,
        domain: ExprId,
        codomain: ExprId,
    },
    Pair {
        first: ExprId,
        second: ExprId,
    },
    Fst(ExprId),
    Snd(ExprId),
    Pi {
        plicity: Plicity,
        quantity: Quantity,
        domain: ExprId,
        codomain: ExprId,
    },
    Lambda {
        plicity: Plicity,
        quantity: Quantity,
        body: ExprId,
    },
    App {
        plicity: Plicity,
        function: ExprId,
        argument: ExprId,
    },
    Ann {
        term: ExprId,
        ty: ExprId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Eval(ExprId),
    Let {
        name: String,
        ty: Option<ExprId>,
        term: ExprId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AstError {
    ForeignExpr(ExprId),
    UnknownExpr(ExprId),
    InvalidSpan(Span),
    ErasureDepthExceeded { root: ExprId, limit: usize },
}

impl fmt::Display for AstError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignExpr(id) => write!(f, "expr {id} foreign"),
            Self::UnknownExpr(id) => write!(f, "expr {id} unknown"),
            Self::ErasureDepthExceeded { root, limit } => {
                write!(f, "expr {root} exceeds erasure depth {limit}")
            }
            Self::InvalidSpan(span) => {
                write!(f, "invalid span {}..{}", span.start, span.end)
            }
        }
    }
}
impl core::error::Error for AstError {}

pub struct Ast {
    arena: ArenaId,
    expressions: Vec<Node>,
}

/// Resource bound for syntax, checking and extracted trees. Iterative walks
/// still consume heap space, and owned trees retain recursive destructors.
/// The C backend applies this budget to both specialization and emission.
pub const MAX_TERM_DEPTH: usize = 512;

// Public spans are validated before storage, so this inverted interval
// represents absence without a separate Option discriminant per node.
const NO_SPAN: Span = Span { start: 1, end: 0 };

struct Node {
    // Structural height, saturated beyond the supported limit.
    height: u16,
    // Zero denotes a literal Peano numeral, erased to one native integer.
    // Open successors remain unary runtime nodes and count towards depth.
    erasure_height: u16,
    expression: Expr,
    span: Span,
}

impl Default for Ast {
    fn default() -> Self {
        Self {
            arena: ArenaId::fresh(),
            expressions: Vec::new(),
        }
    }
}

impl Ast {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn arena_id(&self) -> ArenaId {
        self.arena
    }

    pub fn push(&mut self, expression: Expr) -> Result<ExprId, AstError> {
        self.push_spanned(expression, None)
    }

    pub fn push_spanned_exact(&mut self, expression: Expr, span: Span) -> Result<ExprId, AstError> {
        self.push_spanned(expression, Some(span))
    }

    fn push_spanned(&mut self, expression: Expr, span: Option<Span>) -> Result<ExprId, AstError> {
        let mut height = 1;
        let mut erasure_height = 1;
        let mut child = |id| -> Result<(), AstError> {
            let node = self.node(id)?;
            height = height.max(node.height.saturating_add(1));
            erasure_height = erasure_height.max(node.erasure_height.max(1).saturating_add(1));
            Ok(())
        };
        match expression {
            Expr::Pi {
                domain, codomain, ..
            }
            | Expr::Sigma {
                domain, codomain, ..
            } => {
                child(domain)?;
                child(codomain)?;
            }
            Expr::Lambda { body, .. } | Expr::Fst(body) | Expr::Snd(body) => {
                child(body)?;
            }
            Expr::App {
                plicity: _,
                function,
                argument,
            }
            | Expr::Pair {
                first: function,
                second: argument,
            } => {
                child(function)?;
                child(argument)?;
            }
            Expr::If { cond, conseq, alt } => {
                child(cond)?;
                child(conseq)?;
                child(alt)?;
            }
            Expr::Ann { term, ty } => {
                child(term)?;
                child(ty)?;
            }
            Expr::Succ(n) => {
                // Both checking and evaluation peel a whole run iteratively.
                let node = self.node(n)?;
                erasure_height = if node.erasure_height == 0 {
                    0
                } else {
                    node.erasure_height.saturating_add(1)
                };
                height = node
                    .height
                    .saturating_add(u16::from(!matches!(node.expression, Expr::Succ(_))));
            }
            Expr::Ind { mot, z, s, target } => {
                child(mot)?;
                child(z)?;
                child(s)?;
                child(target)?;
            }
            Expr::IdType { ty, lhs, rhs } => {
                child(ty)?;
                child(lhs)?;
                child(rhs)?;
            }
            Expr::Refl(x) => {
                child(x)?;
            }
            Expr::J { mot, base, target } => {
                child(mot)?;
                child(base)?;
                child(target)?;
            }
            Expr::Var(_)
            | Expr::Universe(_)
            | Expr::UnitType
            | Expr::Unit
            | Expr::Bool
            | Expr::True
            | Expr::False
            | Expr::Hole
            | Expr::Meta(_)
            | Expr::NatType
            | Expr::Zero => {}
        }
        if let Some(span) = span {
            if span.start > span.end {
                return Err(AstError::InvalidSpan(span));
            }
        }
        let id = ExprId {
            arena: self.arena,
            index: self.expressions.len(),
        };
        if matches!(expression, Expr::Zero) {
            erasure_height = 0;
        }
        self.expressions.push(Node {
            erasure_height,
            expression,
            span: span.unwrap_or(NO_SPAN),
            height,
        });
        Ok(id)
    }

    pub(crate) fn validate_erasure_depth(&self, root: ExprId) -> Result<(), AstError> {
        if usize::from(self.node(root)?.erasure_height) > MAX_TERM_DEPTH {
            return Err(AstError::ErasureDepthExceeded {
                root,
                limit: MAX_TERM_DEPTH,
            });
        }
        Ok(())
    }

    pub(crate) fn height(&self, id: ExprId) -> Result<usize, AstError> {
        self.node(id).map(|node| usize::from(node.height))
    }

    pub fn expr(&self, id: ExprId) -> Result<Expr, AstError> {
        self.node(id).map(|node| node.expression.clone())
    }

    pub fn span(&self, id: ExprId) -> Result<Option<Span>, AstError> {
        let span = self.node(id)?.span;
        Ok((span != NO_SPAN).then_some(span))
    }

    fn node(&self, id: ExprId) -> Result<&Node, AstError> {
        if id.arena != self.arena {
            return Err(AstError::ForeignExpr(id));
        }
        self.expressions
            .get(id.index)
            .ok_or(AstError::UnknownExpr(id))
    }

    pub fn expression_count(&self) -> usize {
        self.expressions.len()
    }
}
