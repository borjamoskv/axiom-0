use super::RuntimeTerm;
use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::fmt;

// Shared by the recursive scalar specializer and the C emitter.
pub(super) const MAX_C_DEPTH: usize = 128;

/// A runtime term cannot be represented by the scalar C99 backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodegenError {
    InvalidFunctionName,
    UnboundVariable(usize),
    UnsupportedTerm(&'static str),
}

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFunctionName => f.write_str("invalid C function name"),
            Self::UnboundVariable(level) => write!(f, "unbound runtime variable {level}"),
            Self::UnsupportedTerm(kind) => write!(f, "unsupported runtime term: {kind}"),
        }
    }
}

impl core::error::Error for CodegenError {}

/// Emits standalone scalar C99 code, or a compile-time diagnostic for unsupported terms.
/// Use [`try_emit_c_code`] to handle unsupported terms without invoking a C compiler.
pub fn emit_c_code(term: &RuntimeTerm, fn_name: &str) -> String {
    try_emit_c_code(term, fn_name)
        .unwrap_or_else(|error| format!("#error AXIOM-0 code generation failed: {error}\n"))
}

/// Emits scalars, direct calls with scalar arguments, branches, nested projections
/// of literal and conditional pairs, and natural-number recursion.
/// Higher-order terms and pair-valued results are rejected instead of replaced by zero.
pub fn try_emit_c_code(term: &RuntimeTerm, fn_name: &str) -> Result<String, CodegenError> {
    let result_type = if matches!(term, RuntimeTerm::Bool(_)) {
        "bool"
    } else {
        "uint64_t"
    };
    emit_function(term, fn_name, None, result_type)
}

// Reject C99 keywords, the hosted entry point and identifiers supplied by
// the two headers used in every generated translation unit.
fn reserved_name(name: &str) -> bool {
    const WORDS: &str = "auto break case char const continue default do double else enum extern
        float for goto if inline int long register restrict return short signed sizeof static
        struct switch typedef union unsigned void volatile while _Bool _Complex _Imaginary
        main bool true false SIZE_MAX PTRDIFF_MIN PTRDIFF_MAX SIG_ATOMIC_MIN SIG_ATOMIC_MAX
        WCHAR_MIN WCHAR_MAX WINT_MIN WINT_MAX";
    if WORDS.split_ascii_whitespace().any(|word| name == word) || name.starts_with("__") {
        return true;
    }
    let integer = name.strip_prefix('u').unwrap_or(name);
    if let Some(width) = integer
        .strip_prefix("int")
        .and_then(|s| s.strip_suffix("_t"))
    {
        let bits = width
            .strip_prefix("_least")
            .or_else(|| width.strip_prefix("_fast"))
            .unwrap_or(width);
        return matches!(bits, "8" | "16" | "32" | "64" | "max" | "ptr");
    }
    let symbol = name.strip_prefix('U').unwrap_or(name);
    ["INT", "INT_LEAST", "INT_FAST"].iter().any(|prefix| {
        symbol
            .strip_prefix(prefix)
            .and_then(|s| s.split_once('_'))
            .is_some_and(|(width, suffix)| {
                matches!(width, "8" | "16" | "32" | "64" | "MAX" | "PTR")
                    && matches!(suffix, "MAX" | "MIN" | "C")
            })
    })
}

pub(super) fn emit_function(
    term: &RuntimeTerm,
    fn_name: &str,
    signature: Option<&[&str]>,
    result_type: &str,
) -> Result<String, CodegenError> {
    let mut name = fn_name.bytes();
    if !name
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !name.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || reserved_name(fn_name)
        || (signature.is_some() && fn_name.starts_with('_'))
    {
        return Err(CodegenError::InvalidFunctionName);
    }
    if term.count_with_depth_limit(MAX_C_DEPTH).is_none() {
        return Err(CodegenError::UnsupportedTerm("C emission depth exceeded"));
    }
    // The raw runtime API historically emits name(). Checked exports have
    // a known parameter list and use the explicit C99 name(void) prototype.
    let params = signature.unwrap_or_default();
    let mut declarations = String::new();
    for (i, ty) in params.iter().enumerate() {
        if i != 0 {
            declarations.push_str(", ");
        }
        declarations.push_str(&format!("{ty} x_{i}"));
    }
    if signature.is_some() && params.is_empty() {
        declarations.push_str("void");
    }
    let mut emitter = Emitter {
        prefix: if signature.is_some() {
            format!("axiom0_{fn_name}")
        } else {
            "__axiom0".to_owned()
        },
        ..Emitter::default()
    };
    let mut used = vec![false; params.len()];
    let body = emitter.expression(term, &mut used)?;
    let unused = Emitter::unused(&used, 0);
    let successor = if emitter.needs_successor {
        format!(
            "static inline uint64_t {}_succ(uint64_t n) {{\n    return n == UINT64_MAX ? n : n + 1ULL;\n}}\n\n",
            emitter.prefix
        )
    } else {
        String::new()
    };
    Ok(format!(
        "// Generated by AXIOM-0's scalar C99 backend.\n#include <stdint.h>\n#include <stdbool.h>\n\n{successor}{}{result_type} {fn_name}({declarations}) {{\n{unused}    return {body};\n}}\n",
        emitter.helpers
    ))
}

#[derive(Default)]
struct Emitter {
    prefix: String,
    helpers: String,
    next_helper: usize,
    needs_successor: bool,
}

// Walking inward through p.2.1 builds Second(First(Scalar)). Each branch
// borrows the same path and consumes one step per pair, without copying terms.
#[derive(Clone, Copy)]
enum Selection<'a> {
    Scalar,
    First(&'a Self),
    Second(&'a Self),
}

impl Emitter {
    // Propagate only the outer levels actually referenced by a helper. Local
    // binders never escape their scope, even when helpers are nested.
    fn captures(outer: &mut [bool], inner: &[bool]) -> (String, String) {
        let mut params = String::new();
        let mut args = String::new();
        for (level, slot) in outer.iter_mut().enumerate() {
            if !inner[level] {
                continue;
            }
            *slot = true;
            params.push_str(&format!("uint64_t x_{level}, "));
            args.push_str(&format!("x_{level}, "));
        }
        (params, args)
    }

    fn unused(used: &[bool], start: usize) -> String {
        let mut unused = String::new();
        for (level, &live) in used.iter().enumerate().skip(start) {
            if !live {
                unused.push_str(&format!("    (void)x_{level};\n"));
            }
        }
        unused
    }

    // Peel the application spine, then bind arguments in source order. Each
    // argument runs once in the caller's scope, even when the body reuses it.
    fn application(
        &mut self,
        mut term: &RuntimeTerm,
        used: &mut [bool],
        selection: Selection<'_>,
    ) -> Result<String, CodegenError> {
        let depth = used.len();
        let mut arguments = Vec::new();
        while let RuntimeTerm::App(function, argument) = term {
            arguments.push(argument.as_ref());
            term = function;
        }
        let arity = arguments.len();
        let mut values = Vec::with_capacity(arity);
        for argument in arguments.into_iter().rev() {
            let RuntimeTerm::Lam(body) = term else {
                return Err(CodegenError::UnsupportedTerm("application"));
            };
            term = body;
            values.push(self.expression(argument, used)?);
        }
        let mut inner = vec![false; depth + arity];
        let body = self.select(term, &mut inner, selection)?;
        let (mut params, mut args) = Self::captures(used, &inner);
        let unused = Self::unused(&inner, depth);
        for (i, value) in values.iter().enumerate() {
            let level = depth + i;
            if i != 0 {
                params.push_str(", ");
                args.push_str(", ");
            }
            params.push_str(&format!("uint64_t x_{level}"));
            args.push_str(value);
        }
        let helper = format!("{}_apply_{}", self.prefix, self.next_helper);
        self.next_helper += 1;
        self.helpers.push_str(&format!(
            "static inline uint64_t {helper}({params}) {{\n{unused}    return {body};\n}}\n\n"
        ));
        Ok(format!("{helper}({args})"))
    }

    fn expression(
        &mut self,
        term: &RuntimeTerm,
        used: &mut [bool],
    ) -> Result<String, CodegenError> {
        self.select(term, used, Selection::Scalar)
    }

    fn select(
        &mut self,
        term: &RuntimeTerm,
        used: &mut [bool],
        selection: Selection<'_>,
    ) -> Result<String, CodegenError> {
        Ok(match term {
            RuntimeTerm::App(..) => self.application(term, used, selection)?,
            RuntimeTerm::Fst(pair) => self.select(pair, used, Selection::First(&selection))?,
            RuntimeTerm::Snd(pair) => self.select(pair, used, Selection::Second(&selection))?,
            RuntimeTerm::If { cond, conseq, alt } => format!(
                "(({}) ? ({}) : ({}))",
                self.expression(cond, used)?,
                self.select(conseq, used, selection)?,
                self.select(alt, used, selection)?
            ),
            RuntimeTerm::Pair(a, b) => match selection {
                Selection::First(rest) => self.select(a, used, *rest)?,
                Selection::Second(rest) => self.select(b, used, *rest)?,
                Selection::Scalar => {
                    return Err(CodegenError::UnsupportedTerm("pair-valued result"));
                }
            },
            _ if !matches!(selection, Selection::Scalar) => {
                return Err(CodegenError::UnsupportedTerm("dynamic pair projection"));
            }
            RuntimeTerm::Unit | RuntimeTerm::Erased => "0ULL".to_owned(),
            RuntimeTerm::Bool(b) => (if *b { "true" } else { "false" }).to_owned(),
            RuntimeTerm::Nat(n) => format!("{n}ULL"),
            RuntimeTerm::Succ(inner) => {
                self.needs_successor = true;
                let arg = self.expression(inner, used)?;
                format!("{}_succ({arg})", self.prefix)
            }
            RuntimeTerm::Var(level) => {
                *used
                    .get_mut(*level)
                    .ok_or(CodegenError::UnboundVariable(*level))? = true;
                format!("x_{level}")
            }
            RuntimeTerm::NatRec { base, step, target } => {
                let RuntimeTerm::Lam(outer) = step.as_ref() else {
                    return Err(CodegenError::UnsupportedTerm("non-lambda recursion step"));
                };
                let RuntimeTerm::Lam(body) = outer.as_ref() else {
                    return Err(CodegenError::UnsupportedTerm("recursion step arity"));
                };
                let helper = format!("{}_natrec_{}", self.prefix, self.next_helper);
                self.next_helper += 1;
                let depth = used.len();
                let base_c = self.expression(base, used)?;
                let target_c = self.expression(target, used)?;
                let mut inner = vec![false; depth + 2];
                let body_c = self.expression(body, &mut inner)?;
                let (mut params, mut args) = Self::captures(used, &inner);
                params.push_str("uint64_t _base, uint64_t _target");
                args.push_str(&format!("{base_c}, {target_c}"));
                let acc = depth + 1;
                self.helpers.push_str(&format!(
                    "static inline uint64_t {helper}({params}) {{\n    uint64_t x_{acc} = _base;\n    for (uint64_t x_{depth} = 0ULL; x_{depth} < _target; ++x_{depth}) {{\n        x_{acc} = {body_c};\n    }}\n    return x_{acc};\n}}\n\n"
                ));
                format!("{helper}({args})")
            }
            RuntimeTerm::Lam(..) => return Err(CodegenError::UnsupportedTerm("lambda")),
            RuntimeTerm::Closure(..) => return Err(CodegenError::UnsupportedTerm("closure")),
        })
    }
}
