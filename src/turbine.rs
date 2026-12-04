//! Turbine: parallel elaboration with bounded-attempt atomic telemetry.
//!
//! The snapshot plane is available with `core` and `alloc`; construction allocates
//! its slots, while snapshot reads and publications do not allocate or lock.
//! Snapshots omit the typing context and are neither a memoization cache nor a
//! typing certificate. Snapshot operations can fail under contention.
//!
//! Metavariable inference and parallel batches require the `std` feature. Their
//! Mutex/RwLock operations and worker joins can block; the elaboration engine is
//! not wait-free. Atomic snapshot bounds do not extend to allocation, inference
//! or a maximum time to obtain a successful read or publication.

use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::ast::{Ast, ExprId, Quantity};
#[cfg(feature = "std")]
use crate::elaborator::{Elaboration, Error, check_with_turbine, synthesize_with_turbine};
use crate::eval::Value;
use crate::seqlock::{ReadError, SeqlockCell, Snapshot, WriteError};

/// Status of an elaboration node within the turbine matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum ElabStatus {
    Unelaborated = 0,
    InProgress = 1,
    CertifiedValid = 2,
    CertifiedError = 3,
}

/// Discriminant of a value or type summarized by telemetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum TypeTag {
    Unit = 0,
    UnitType = 1,
    Universe = 2,
    Pi = 3,
    Neutral = 4,
    Other = 5,
}

/// Four words of telemetry summarizing the state of an AST node.
///
/// Slot storage also includes sequence metadata. Neither this type nor its
/// storage guarantees cache-line alignment or a particular cache-line size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtomicElabSnapshot {
    pub status: ElabStatus,
    pub type_tag: TypeTag,
    pub level: usize,
    pub quantity: Quantity,
}

impl AtomicElabSnapshot {
    pub const EMPTY: Self = Self {
        status: ElabStatus::Unelaborated,
        type_tag: TypeTag::Unit,
        level: 0,
        quantity: Quantity::Zero,
    };

    pub fn to_words(self) -> [usize; 4] {
        [
            self.status as usize,
            self.type_tag as usize,
            self.level,
            match self.quantity {
                Quantity::Zero => 0,
                Quantity::One => 1,
                Quantity::Omega => 2,
            },
        ]
    }

    pub fn from_words(words: [usize; 4]) -> Self {
        let status = match words[0] {
            1 => ElabStatus::InProgress,
            2 => ElabStatus::CertifiedValid,
            3 => ElabStatus::CertifiedError,
            _ => ElabStatus::Unelaborated,
        };
        let type_tag = match words[1] {
            0 => TypeTag::Unit,
            1 => TypeTag::UnitType,
            2 => TypeTag::Universe,
            3 => TypeTag::Pi,
            4 => TypeTag::Neutral,
            _ => TypeTag::Other,
        };
        let level = words[2];
        let quantity = match words[3] {
            1 => Quantity::One,
            2 => Quantity::Omega,
            _ => Quantity::Zero,
        };
        Self {
            status,
            type_tag,
            level,
            quantity,
        }
    }

    pub fn from_value(val: &Value, quantity: Quantity) -> Self {
        match val {
            Value::Unit => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::Unit,
                level: 0,
                quantity,
            },
            Value::UnitType => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::UnitType,
                level: 0,
                quantity,
            },
            Value::Universe(u) => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::Universe,
                level: *u as usize,
                quantity,
            },
            Value::Neutral(crate::eval::Neutral::Var(l)) => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::Neutral,
                level: l.0,
                quantity,
            },
            Value::Pi(_, q, _, _) => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::Pi,
                level: 0,
                quantity: *q,
            },
            _ => Self {
                status: ElabStatus::CertifiedValid,
                type_tag: TypeTag::Other,
                level: 0,
                quantity,
            },
        }
    }

    /// Reconstructs the simple value summary of a successful elaboration.
    ///
    /// The result is telemetry, not evidence that the value is well typed in a
    /// caller's context. Compound values cannot be reconstructed from these words.
    pub fn to_value(&self) -> Option<Value> {
        if self.status != ElabStatus::CertifiedValid {
            return None;
        }
        match self.type_tag {
            TypeTag::Unit => Some(Value::Unit),
            TypeTag::UnitType => Some(Value::UnitType),
            TypeTag::Universe => u32::try_from(self.level).ok().map(Value::Universe),
            TypeTag::Neutral => Some(Value::Neutral(crate::eval::Neutral::Var(
                crate::ast::Level(self.level),
            ))),
            _ => None,
        }
    }
}

/// Failure to read elaboration telemetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurbineReadError {
    /// A capacity-only engine has not yet received an in-range publication.
    Unbound,
    /// The expression belongs to a different AST arena.
    ForeignArena,
    /// The expression has no slot in this engine.
    OutOfBounds { index: usize, capacity: usize },
    /// No coherent snapshot was obtained within the requested attempt budget.
    Read(ReadError),
}

impl fmt::Display for TurbineReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unbound => f.write_str("turbine is not yet bound to an AST arena"),
            Self::ForeignArena => f.write_str("expression belongs to a different turbine arena"),
            Self::OutOfBounds { index, capacity } => {
                write!(
                    f,
                    "expression index {index} exceeds turbine capacity {capacity}"
                )
            }
            Self::Read(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for TurbineReadError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            _ => None,
        }
    }
}

/// Failure to publish elaboration telemetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurbineWriteError {
    /// The expression belongs to a different AST arena.
    ForeignArena,
    /// The expression has no slot in this engine.
    OutOfBounds { index: usize, capacity: usize },
    /// The slot was contended or its sequence counter was exhausted.
    Write(WriteError),
}

impl fmt::Display for TurbineWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ForeignArena => f.write_str("expression belongs to a different turbine arena"),
            Self::OutOfBounds { index, capacity } => {
                write!(
                    f,
                    "expression index {index} exceeds turbine capacity {capacity}"
                )
            }
            Self::Write(error) => error.fmt(f),
        }
    }
}

impl core::error::Error for TurbineWriteError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Write(error) => Some(error),
            _ => None,
        }
    }
}

// Arena allocation stops before issuing usize::MAX, so it cannot be a valid ID.
const UNBOUND_ARENA: usize = usize::MAX;

#[cfg(feature = "std")]
use crate::ast::{Level, MetaId, Plicity};
#[cfg(feature = "std")]
use crate::eval::Neutral;
#[cfg(feature = "std")]
use std::collections::{HashMap, HashSet, hash_map::Entry};
#[cfg(feature = "std")]
use std::sync::{Mutex, RwLock};

/// Hosted state of one metavariable.
#[cfg(feature = "std")]
struct MetaEntry {
    /// Length of the local context the metavariable was created under. The first
    /// `ctx_len` spine entries of an occurrence instantiate that context.
    ctx_len: usize,
    solution: Option<MetaSolution>,
}

/// A committed solution, expressed in the context its metavariable was created under.
#[cfg(feature = "std")]
#[derive(Clone)]
struct MetaSolution {
    value: Value,
    /// Context levels the value mentions, ascending. Empty for a closed value.
    free_levels: Vec<usize>,
}

/// Variable levels and metavariables a value mentions structurally: through
/// constructors, spines and closure environments.
///
/// A closure body reaches free variables only through its environment, so no
/// level is missed. A closure captures its whole environment, used or not, so
/// the levels may over-approximate; callers only reject on them.
///
/// Metavariables are different: a hole or an inserted implicit argument inside
/// a closure body becomes a metavariable only when that body is evaluated, so
/// `metas` is complete only for a value in which no closure was crossed.
#[cfg(feature = "std")]
#[derive(Default)]
struct Mentions {
    levels: Vec<usize>,
    metas: Vec<MetaId>,
    /// A closure was crossed; its body is opaque to this walk.
    closures: bool,
}

#[cfg(feature = "std")]
impl Mentions {
    fn of(value: &Value) -> Self {
        let mut mentions = Self::default();
        mentions.value(value);
        mentions.levels.sort_unstable();
        mentions.levels.dedup();
        mentions
    }

    fn values(&mut self, values: &[Value]) {
        for value in values {
            self.value(value);
        }
    }

    fn value(&mut self, value: &Value) {
        match value {
            Value::Unit
            | Value::UnitType
            | Value::NatType
            | Value::Zero
            | Value::Universe(_)
            | Value::Bool
            | Value::True
            | Value::False => {}
            Value::Succ(inner) | Value::Refl(inner) => self.value(inner),
            Value::Pair(first, second) => {
                self.value(first);
                self.value(second);
            }
            Value::IdType(ty, lhs, rhs) => {
                self.value(ty);
                self.value(lhs);
                self.value(rhs);
            }
            Value::Pi(_, _, domain, closure) | Value::Sigma(_, domain, closure) => {
                self.value(domain);
                self.values(&closure.env);
                self.closures = true;
            }
            Value::Lam(_, _, closure) => {
                self.values(&closure.env);
                self.closures = true;
            }
            Value::Meta(meta, spine) => {
                self.metas.push(*meta);
                self.values(spine);
            }
            Value::Neutral(neutral) => self.neutral(neutral),
        }
    }

    fn neutral(&mut self, neutral: &Neutral) {
        match neutral {
            Neutral::Var(level) => self.levels.push(level.0),
            Neutral::Meta(meta, spine) => {
                self.metas.push(*meta);
                self.values(spine);
            }
            Neutral::If(cond, conseq, alt) => {
                self.neutral(cond);
                self.value(conseq);
                self.value(alt);
            }
            Neutral::Ind(mot, z, s, target) => {
                self.value(mot);
                self.value(z);
                self.value(s);
                self.neutral(target);
            }
            Neutral::J(mot, base, target) => {
                self.value(mot);
                self.value(base);
                self.neutral(target);
            }
            Neutral::App(_, function, argument) => {
                self.neutral(function);
                self.value(argument);
            }
            Neutral::Fst(inner) | Neutral::Snd(inner) => self.neutral(inner),
        }
    }
}

/// Parallel elaboration and atomic telemetry for exactly one AST arena.
///
/// Houses a fixed-size vector of [`SeqlockCell<usize, 4>`]. Slot indices are valid
/// only for the arena to which this engine is bound. Publications are best effort;
/// inference always uses the AST and its typing context, not these summaries.
/// Without `std`, this engine contains only the snapshot plane. Metavariable
/// state, its solver and the two parallel batch methods are hosted facilities.
pub struct TurbineEngine {
    arena: AtomicUsize,
    slots: Vec<SeqlockCell<usize, 4>>,
    #[cfg(feature = "std")]
    meta_ctx: RwLock<Vec<MetaEntry>>,
    /// Serializes occurs checks and commits across a complete unification.
    #[cfg(feature = "std")]
    pub(crate) unification: Mutex<()>,
    /// The metavariable each elaborated hole stands for. The checker binds a
    /// hole at most once per engine, so every evaluation sees the same one.
    #[cfg(feature = "std")]
    pub expr_to_meta: RwLock<HashMap<ExprId, MetaId>>,
    /// The implicit arguments inserted at each application, recorded once. An
    /// empty entry marks an application elaborated without any.
    #[cfg(feature = "std")]
    pub inserted_implicits: RwLock<HashMap<ExprId, Vec<MetaId>>>,
}

impl TurbineEngine {
    /// Creates a new turbine with the specified slot capacity.
    ///
    /// The first in-range publication atomically binds the engine to its arena.
    /// Reads cannot bind the engine and return [`TurbineReadError::Unbound`] until
    /// this happens. Simultaneous publishers from other arenas are rejected.
    pub fn new(capacity: usize) -> Self {
        let mut slots = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            slots.push(SeqlockCell::new(AtomicElabSnapshot::EMPTY.to_words()));
        }
        Self {
            arena: AtomicUsize::new(UNBOUND_ARENA),
            slots,
            #[cfg(feature = "std")]
            meta_ctx: RwLock::new(Vec::new()),
            #[cfg(feature = "std")]
            unification: Mutex::new(()),
            #[cfg(feature = "std")]
            expr_to_meta: RwLock::new(HashMap::new()),
            #[cfg(feature = "std")]
            inserted_implicits: RwLock::new(HashMap::new()),
        }
    }

    /// Creates a turbine bound to this arena and its current node count.
    ///
    /// Later additions to the AST have no slot in this engine.
    pub fn for_ast(ast: &Ast) -> Self {
        let mut engine = Self::new(ast.expression_count());
        *engine.arena.get_mut() = ast.arena_id().raw();
        engine
    }

    /// Instantiates a new metavariable of the empty context.
    #[cfg(feature = "std")]
    pub fn new_meta(&self) -> MetaId {
        self.new_meta_in_context(0)
    }

    /// Instantiates a new metavariable under a local context of `ctx_len` variables.
    ///
    /// An occurrence is written `Value::Meta(id, spine)`; its first `ctx_len`
    /// spine entries are the values of that context where the occurrence is
    /// evaluated, and any further entries are arguments it was applied to.
    #[cfg(feature = "std")]
    pub fn new_meta_in_context(&self, ctx_len: usize) -> MetaId {
        let mut ctx = self.meta_ctx.write().unwrap_or_else(|e| e.into_inner());
        let id = ctx.len();
        ctx.push(MetaEntry {
            ctx_len,
            solution: None,
        });
        MetaId(id)
    }

    /// Resolves a metavariable with a value if it is currently unsolved.
    ///
    /// Returns `true` if `meta` was unbound and is now bound to `value`. Returns
    /// `false` if the ID is unknown, if another caller already bound `meta`, if
    /// `value` mentions a variable outside the context `meta` was created under,
    /// or if `value` could lead back to `meta`.
    ///
    /// This entry point has no AST, so it cannot evaluate a closure body to see
    /// which metavariables it introduces. It therefore refuses any value that
    /// contains a function, Pi or Sigma, directly or through the solution of a
    /// metavariable it mentions. `Checker::unify` assigns those after a check
    /// that does evaluate them.
    #[cfg(feature = "std")]
    pub fn solve_meta(&self, meta: MetaId, value: Value) -> bool {
        let _transaction = self.unification.lock().unwrap_or_else(|e| e.into_inner());
        !self.may_reach_meta(&value, meta) && self.solve_meta_in_transaction(meta, value)
    }

    /// Whether `meta` exists and has been assigned a solution.
    #[cfg(feature = "std")]
    pub fn is_solved(&self, meta: MetaId) -> bool {
        self.meta_ctx
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(meta.0)
            .is_some_and(|entry| entry.solution.is_some())
    }

    /// Length of the local context `meta` was created under.
    #[cfg(feature = "std")]
    pub(crate) fn meta_context_len(&self, meta: MetaId) -> Option<usize> {
        self.meta_ctx
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(meta.0)
            .map(|entry| entry.ctx_len)
    }

    /// The solution committed for `meta`, in the context `meta` was created under.
    #[cfg(feature = "std")]
    pub(crate) fn solution_value(&self, meta: MetaId) -> Option<Value> {
        self.meta_ctx
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(meta.0)
            .and_then(|entry| Some(entry.solution.as_ref()?.value.clone()))
    }

    /// Whether `value` could lead back to `target`, judged without an AST.
    ///
    /// Follows spines, closure environments and the solutions of mentioned
    /// metavariables. A closure body cannot be inspected from here, so crossing
    /// one counts as reaching `target`.
    #[cfg(feature = "std")]
    fn may_reach_meta(&self, value: &Value, target: MetaId) -> bool {
        let mut pending = vec![value.clone()];
        let mut visited = HashSet::new();
        while let Some(value) = pending.pop() {
            let mentions = Mentions::of(&value);
            if mentions.closures || mentions.metas.contains(&target) {
                return true;
            }
            for meta in mentions.metas {
                if visited.insert(meta) {
                    pending.extend(self.solution_value(meta));
                }
            }
        }
        false
    }

    /// The caller holds `unification` until checking and committing have finished.
    ///
    /// Commits only a value that lives in the context `meta` was created under:
    /// a variable bound anywhere else would be a different variable, or none,
    /// wherever the solution is read back.
    #[cfg(feature = "std")]
    pub(crate) fn solve_meta_in_transaction(&self, meta: MetaId, value: Value) -> bool {
        let free_levels = Mentions::of(&value).levels;
        let mut ctx = self.meta_ctx.write().unwrap_or_else(|e| e.into_inner());
        match ctx.get_mut(meta.0) {
            Some(entry)
                if entry.solution.is_none()
                    && free_levels.iter().all(|&level| level < entry.ctx_len) =>
            {
                entry.solution = Some(MetaSolution { value, free_levels });
                true
            }
            _ => false,
        }
    }

    /// Binds a hole to a fresh metavariable of its local context.
    ///
    /// Returns `None` if the hole is already bound. The binding is shared by
    /// every evaluation through this engine, so a second elaboration rebinding
    /// it would split one hole across two metavariables.
    #[cfg(feature = "std")]
    pub(crate) fn bind_hole(&self, hole: ExprId, ctx_len: usize) -> Option<MetaId> {
        let mut holes = self.expr_to_meta.write().unwrap_or_else(|e| e.into_inner());
        match holes.entry(hole) {
            Entry::Occupied(_) => None,
            Entry::Vacant(slot) => Some(*slot.insert(self.new_meta_in_context(ctx_len))),
        }
    }

    /// Records how an application node is read through this engine: with the
    /// implicit arguments inserted before its explicit one, or with none.
    ///
    /// `eval` re-applies the recorded arguments at every evaluation of the node,
    /// whichever elaboration asks for it. Elaborations that insert nothing may
    /// share a node. One that inserts must own it, so this returns `false` when
    /// the node is already recorded, with or without arguments, and also when
    /// nothing is to be inserted but another elaboration's arguments are there.
    #[cfg(feature = "std")]
    pub(crate) fn bind_application(&self, application: ExprId, metas: Vec<MetaId>) -> bool {
        if metas.is_empty() {
            let inserted = self
                .inserted_implicits
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(recorded) = inserted.get(&application) {
                return recorded.is_empty();
            }
        }
        let mut inserted = self
            .inserted_implicits
            .write()
            .unwrap_or_else(|e| e.into_inner());
        match inserted.entry(application) {
            Entry::Occupied(recorded) => metas.is_empty() && recorded.get().is_empty(),
            Entry::Vacant(slot) => {
                slot.insert(metas);
                true
            }
        }
    }

    /// Forces a value, substituting solved metavariables recursively at the head.
    ///
    /// A solution is expressed in the context its metavariable was created
    /// under, and is read back only where the occurrence binds each context
    /// level the solution mentions to that same level. A closed solution is
    /// therefore usable anywhere. Any other occurrence stays a metavariable:
    /// instantiating it would need a substitution this kernel does not perform.
    #[cfg(feature = "std")]
    pub fn force(&self, ast: &Ast, val: Value) -> Value {
        let mut val = val;
        loop {
            let Value::Meta(id, spine) = val else {
                return val;
            };
            // Copy the solution out: applying it below re-enters the evaluator.
            let solved = self
                .meta_ctx
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(id.0)
                .and_then(|entry| Some((entry.ctx_len, entry.solution.clone()?)));
            let Some((ctx_len, solution)) = solved else {
                return Value::Meta(id, spine);
            };
            let readable = solution.free_levels.iter().all(|&level| {
                spine.get(level).is_some_and(|entry| {
                    matches!(
                        self.force(ast, entry.clone()),
                        Value::Neutral(Neutral::Var(Level(bound))) if bound == level
                    )
                })
            });
            if !readable {
                return Value::Meta(id, spine);
            }
            let mut forced = solution.value;
            for argument in spine.into_iter().skip(ctx_len) {
                forced = crate::eval::apply(ast, Plicity::Explicit, forced, argument, Some(self));
            }
            val = forced;
        }
    }

    /// Number of atomic slots in the turbine.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Attempts to read coherent telemetry for `expr` in this engine's arena.
    ///
    /// Performs one arena load and at most six atomic loads per read attempt.
    /// The budget bounds attempts, not the time until a successful snapshot.
    pub fn try_snapshot(
        &self,
        expr: ExprId,
        attempts: usize,
    ) -> Result<Snapshot<usize, 4>, TurbineReadError> {
        let idx = expr.index();
        let cell = self.slots.get(idx).ok_or(TurbineReadError::OutOfBounds {
            index: idx,
            capacity: self.slots.len(),
        })?;
        let arena = self.arena.load(Ordering::Acquire);
        if arena == UNBOUND_ARENA {
            return Err(TurbineReadError::Unbound);
        }
        if arena != expr.arena.raw() {
            return Err(TurbineReadError::ForeignArena);
        }
        cell.try_read(attempts).map_err(TurbineReadError::Read)
    }

    /// Compatibility alias for [`Self::try_snapshot`].
    ///
    /// Despite this historical name, snapshots are telemetry, not cached
    /// elaborations, and must not be used to skip inference or checking.
    pub fn try_get_cached(
        &self,
        expr: ExprId,
        attempts: usize,
    ) -> Result<Snapshot<usize, 4>, TurbineReadError> {
        self.try_snapshot(expr, attempts)
    }

    /// Publishes telemetry for `expr`, validating its arena and slot first.
    pub fn publish(
        &self,
        expr: ExprId,
        snapshot: AtomicElabSnapshot,
    ) -> Result<usize, TurbineWriteError> {
        let idx = expr.index();
        let cell = self.slots.get(idx).ok_or(TurbineWriteError::OutOfBounds {
            index: idx,
            capacity: self.slots.len(),
        })?;
        let requested_arena = expr.arena.raw();
        let arena = self.arena.load(Ordering::Acquire);
        if arena == UNBOUND_ARENA {
            match self.arena.compare_exchange(
                UNBOUND_ARENA,
                requested_arena,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {}
                Err(bound_arena) if bound_arena == requested_arena => {}
                Err(_) => return Err(TurbineWriteError::ForeignArena),
            }
        } else if arena != requested_arena {
            return Err(TurbineWriteError::ForeignArena);
        }
        cell.try_write(snapshot.to_words())
            .map_err(TurbineWriteError::Write)
    }

    /// Parallel multi-threaded batch elaboration.
    ///
    /// Distributes `roots` across available hardware threads using `std::thread::scope`.
    /// Zero external dependencies, pure standard library concurrency.
    #[cfg(feature = "std")]
    pub fn elaborate_batch_parallel(
        &self,
        ast: &Ast,
        roots: &[ExprId],
        types: &[Value],
    ) -> Vec<Result<Elaboration, Error>> {
        if roots.is_empty() {
            return Vec::new();
        }

        let num_threads = std::thread::available_parallelism()
            .map(|p| p.get())
            .unwrap_or(4)
            .min(roots.len());

        let chunk_size = roots.len().div_ceil(num_threads);
        let mut results = Vec::with_capacity(roots.len());
        // Initialize placeholder
        for _ in 0..roots.len() {
            results.push(Err(Error::UnknownExpr(crate::ast::AstError::ForeignExpr(
                roots[0],
            ))));
        }

        std::thread::scope(|s| {
            let chunks: Vec<_> = roots.chunks(chunk_size).enumerate().collect();
            let mut handles = Vec::with_capacity(chunks.len());

            for (chunk_idx, chunk) in chunks {
                let start_idx = chunk_idx * chunk_size;
                let handle = s.spawn(move || {
                    let mut chunk_res = Vec::with_capacity(chunk.len());
                    for &root in chunk {
                        let res = synthesize_with_turbine(ast, root, types, self);
                        chunk_res.push((start_idx, res));
                    }
                    chunk_res
                });
                handles.push(handle);
            }

            for handle in handles {
                if let Ok(chunk_res) = handle.join() {
                    for (offset, (base, res)) in chunk_res.into_iter().enumerate() {
                        results[base + offset] = res;
                    }
                }
            }
        });

        results
    }

    /// Parallel multi-threaded batch type-checking against an expected value.
    #[cfg(feature = "std")]
    pub fn check_batch_parallel(
        &self,
        ast: &Ast,
        roots: &[ExprId],
        expected: Value,
        types: &[Value],
    ) -> Vec<Result<Elaboration, Error>> {
        if roots.is_empty() {
            return Vec::new();
        }

        let num_threads = std::thread::available_parallelism()
            .map(|p| p.get())
            .unwrap_or(4)
            .min(roots.len());

        let chunk_size = roots.len().div_ceil(num_threads);
        let mut results = Vec::with_capacity(roots.len());
        for _ in 0..roots.len() {
            results.push(Err(Error::UnknownExpr(crate::ast::AstError::ForeignExpr(
                roots[0],
            ))));
        }

        std::thread::scope(|s| {
            let chunks: Vec<_> = roots.chunks(chunk_size).enumerate().collect();
            let mut handles = Vec::with_capacity(chunks.len());

            for (chunk_idx, chunk) in chunks {
                let exp = expected.clone();
                let handle = s.spawn(move || {
                    let mut chunk_res = Vec::with_capacity(chunk.len());
                    for &root in chunk {
                        let res = check_with_turbine(ast, root, exp.clone(), types, self);
                        chunk_res.push(res);
                    }
                    (chunk_idx * chunk_size, chunk_res)
                });
                handles.push(handle);
            }

            for handle in handles {
                if let Ok((start_idx, chunk_res)) = handle.join() {
                    for (offset, res) in chunk_res.into_iter().enumerate() {
                        results[start_idx + offset] = res;
                    }
                }
            }
        });

        results
    }
}
