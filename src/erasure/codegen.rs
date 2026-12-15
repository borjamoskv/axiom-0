use super::RuntimeTerm;
use crate::stack::Stack;
use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::fmt::{self, Write};

pub(super) const MAX_C_DEPTH: usize = crate::ast::MAX_TERM_DEPTH;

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
    const HEADER: &str = "// Generated by AXIOM-0's scalar C99 backend.\n#include <stdint.h>\n#include <stdbool.h>\n\n";
    // Reuse the helper buffer instead of duplicating every definition.
    let mut code = emitter.helpers;
    code.reserve_exact(
        HEADER.len()
            + successor.len()
            + result_type.len()
            + fn_name.len()
            + declarations.len()
            + unused.len()
            + body.len()
            + " () {\n    return ;\n}\n".len(),
    );
    code.insert_str(0, &successor);
    code.insert_str(0, HEADER);
    write!(
        code,
        "{result_type} {fn_name}({declarations}) {{\n{unused}    return {body};\n}}\n"
    )
    .map_err(|_| FORMAT_ERROR)?;
    Ok(code)
}

#[derive(Default)]
struct Emitter {
    prefix: String,
    helpers: String,
    next_helper: usize,
    needs_successor: bool,
}

const FORMAT_ERROR: CodegenError = CodegenError::UnsupportedTerm("C formatting failed");
// Reserve two parentheses for the next conditional. Limit the generated
// expression too, so a default Clang invocation can parse the full tree.
const MAX_PARENS: u16 = 254;

#[derive(Clone, Copy)]
enum Kind {
    Apply(usize),
    Fold(usize),
    Chunk,
}

struct Call {
    kind: Kind,
    start: usize,
}

struct Body {
    start: usize,
    outer: Vec<bool>,
}

// Every projection consumes one bit. Only a branch needs to duplicate a
// path, and the structural depth check bounds it before emission starts.
#[derive(Clone, Copy, Default)]
struct Path {
    first: [u64; MAX_C_DEPTH.div_ceil(64)],
    len: usize,
}

impl Path {
    fn push(&mut self, first: bool) -> Result<(), CodegenError> {
        let word = self
            .first
            .get_mut(self.len / 64)
            .ok_or(CodegenError::UnsupportedTerm("C emission depth exceeded"))?;
        let mask = 1 << (self.len % 64);
        if first {
            *word |= mask;
        } else {
            *word &= !mask;
        }
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<bool> {
        self.len = self.len.checked_sub(1)?;
        Some(self.first[self.len / 64] & (1 << (self.len % 64)) != 0)
    }
}

enum Frame<'a> {
    Visit(&'a RuntimeTerm, u16),
    Then(&'a RuntimeTerm, u16),
    Else(&'a RuntimeTerm, u16),
    Close(u16),
    ResumePath,
    Comma,
    Enter,
    Finish,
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

    fn fresh(&mut self) -> usize {
        let id = self.next_helper;
        self.next_helper += 1;
        id
    }

    // Arguments and body share the expression buffer. Once the body has
    // been copied to its definition, prefix the arguments with the call.
    fn finish(
        &mut self,
        call: Call,
        scope: Body,
        used: &mut Vec<bool>,
        out: &mut String,
    ) -> Result<(), CodegenError> {
        let inner = core::mem::replace(used, scope.outer);
        let depth = used.len();
        let (mut params, mut args) = Self::captures(used, &inner);
        let body = &out[scope.start..];
        let name = match call.kind {
            Kind::Fold(id) => {
                let name = format!("{}_natrec_{id}", self.prefix);
                let acc = depth + 1;
                params.push_str("uint64_t _base, uint64_t _target");
                writeln!(self.helpers, "static inline uint64_t {name}({params}) {{")
                    .map_err(|_| FORMAT_ERROR)?;
                writeln!(self.helpers, "    uint64_t x_{acc} = _base;")
                    .map_err(|_| FORMAT_ERROR)?;
                writeln!(
                    self.helpers,
                    "    for (uint64_t x_{depth} = 0ULL; x_{depth} < _target; ++x_{depth}) {{"
                )
                .map_err(|_| FORMAT_ERROR)?;
                write!(
                    self.helpers,
                    "        x_{acc} = {body};\n    }}\n    return x_{acc};\n}}\n\n"
                )
                .map_err(|_| FORMAT_ERROR)?;
                name
            }
            Kind::Apply(_) | Kind::Chunk => {
                let id = self.fresh();
                let name = if matches!(call.kind, Kind::Chunk) {
                    if params.is_empty() {
                        params.push_str("void")
                    } else {
                        params.truncate(params.len() - 2);
                        args.truncate(args.len() - 2);
                    }
                    format!("{}_part_{id}", self.prefix)
                } else {
                    for level in depth..inner.len() {
                        if level != depth {
                            params.push_str(", ");
                        }
                        write!(params, "uint64_t x_{level}").map_err(|_| FORMAT_ERROR)?;
                    }
                    format!("{}_apply_{id}", self.prefix)
                };
                let unused = Self::unused(&inner, depth);
                let fixed = "static inline uint64_t () {\n    return ;\n}\n\n";
                self.helpers
                    .reserve(fixed.len() + name.len() + params.len() + unused.len() + body.len());
                write!(
                    self.helpers,
                    "static inline uint64_t {name}({params}) {{\n{unused}    return {body};\n}}\n\n"
                )
                .map_err(|_| FORMAT_ERROR)?;
                name
            }
        };
        out.truncate(scope.start);
        let mut prefix = name;
        prefix.push('(');
        prefix.push_str(&args);
        out.reserve(prefix.len() + 1);
        out.insert_str(call.start, &prefix);
        out.push(')');
        Ok(())
    }

    fn expression(
        &mut self,
        term: &RuntimeTerm,
        used: &mut Vec<bool>,
    ) -> Result<String, CodegenError> {
        use Frame::*;
        use RuntimeTerm as T;
        let mut out = String::new();
        let mut work = Stack::<_, 8>::new();
        let mut calls = Stack::<_, 4>::new();
        let mut bodies = Stack::<_, 2>::new();
        let mut path = Path::default();
        let mut selection = Stack::<_, 2>::new();
        work.push(Visit(term, 0));
        while let Some(frame) = work.pop() {
            match frame {
                Visit(t, nest) => {
                    if nest >= MAX_PARENS
                        && matches!(t, T::If { .. } | T::App(..) | T::NatRec { .. } | T::Succ(_))
                    {
                        calls.push(Call {
                            kind: Kind::Chunk,
                            start: out.len(),
                        });
                        work.extend([Finish, Visit(t, 0), Enter]);
                        continue;
                    }
                    match t {
                        T::Fst(p) | T::Snd(p) => {
                            path.push(matches!(t, T::Fst(_)))?;
                            work.push(Visit(p, nest));
                        }
                        T::Pair(a, b) => {
                            let first = path
                                .pop()
                                .ok_or(CodegenError::UnsupportedTerm("pair-valued result"))?;
                            work.push(Visit(if first { a } else { b }, nest));
                        }
                        T::If { cond, .. } => {
                            out.push_str("((");
                            work.push(Then(t, nest + 2));
                            if path.len != 0 {
                                selection.push(core::mem::take(&mut path));
                                work.push(ResumePath);
                            }
                            work.push(Visit(cond, nest + 2));
                        }
                        T::App(..) => {
                            let mut function = t;
                            let mut arity = 0;
                            while let T::App(f, _) = function {
                                arity += 1;
                                function = f;
                            }
                            for _ in 0..arity {
                                let T::Lam(body) = function else {
                                    return Err(CodegenError::UnsupportedTerm("application"));
                                };
                                function = body;
                            }
                            calls.push(Call {
                                kind: Kind::Apply(arity),
                                start: out.len(),
                            });
                            work.extend([Finish, Visit(function, 0), Enter]);
                            if path.len != 0 {
                                selection.push(core::mem::take(&mut path));
                                work.push(ResumePath);
                            }
                            let mut spine = t;
                            let mut comma = false;
                            while let T::App(next, arg) = spine {
                                if comma {
                                    work.push(Comma)
                                }
                                work.push(Visit(arg, nest + 1));
                                comma = true;
                                spine = next;
                            }
                        }
                        _ if path.len != 0 => {
                            return Err(CodegenError::UnsupportedTerm("dynamic pair projection"));
                        }
                        T::NatRec { base, step, target } => {
                            let T::Lam(outer) = step.as_ref() else {
                                return Err(CodegenError::UnsupportedTerm(
                                    "non-lambda recursion step",
                                ));
                            };
                            let T::Lam(body) = outer.as_ref() else {
                                return Err(CodegenError::UnsupportedTerm("recursion step arity"));
                            };
                            calls.push(Call {
                                kind: Kind::Fold(self.fresh()),
                                start: out.len(),
                            });
                            work.extend([
                                Finish,
                                Visit(body, 0),
                                Enter,
                                Visit(target, nest + 1),
                                Comma,
                                Visit(base, nest + 1),
                            ]);
                        }
                        T::Succ(_) => {
                            self.needs_successor = true;
                            let mut child = t;
                            let mut count = 0;
                            while let T::Succ(arg) = child {
                                if nest + count >= MAX_PARENS {
                                    break;
                                }
                                out.push_str(&self.prefix);
                                out.push_str("_succ(");
                                child = arg;
                                count += 1;
                            }
                            work.extend([Close(count), Visit(child, nest + count)]);
                        }
                        T::Var(i) => {
                            *used.get_mut(*i).ok_or(CodegenError::UnboundVariable(*i))? = true;
                            write!(out, "x_{i}").map_err(|_| FORMAT_ERROR)?;
                        }
                        T::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                        T::Nat(n) => write!(out, "{n}ULL").map_err(|_| FORMAT_ERROR)?,
                        T::Unit | T::Erased => out.push_str("0ULL"),
                        T::Lam(..) => return Err(CodegenError::UnsupportedTerm("lambda")),
                        T::Closure(..) => return Err(CodegenError::UnsupportedTerm("closure")),
                    }
                }
                Then(T::If { conseq, alt, .. }, nest) => {
                    out.push_str(") ? (");
                    work.push(Else(alt, nest));
                    if path.len != 0 {
                        selection.push(path);
                        work.push(ResumePath);
                    }
                    work.push(Visit(conseq, nest));
                }
                Then(..) => return Err(FORMAT_ERROR),
                Else(alt, nest) => {
                    out.push_str(") : (");
                    work.extend([Close(2), Visit(alt, nest)]);
                }
                Close(n) => {
                    for _ in 0..n {
                        out.push(')')
                    }
                }
                Comma => out.push_str(", "),
                ResumePath => path = selection.pop().ok_or(FORMAT_ERROR)?,
                Enter => {
                    let call = calls.last().ok_or(FORMAT_ERROR)?;
                    let arity = match call.kind {
                        Kind::Apply(n) => n,
                        Kind::Fold(_) => 2,
                        Kind::Chunk => 0,
                    };
                    bodies.push(Body {
                        start: out.len(),
                        outer: core::mem::replace(used, vec![false; used.len() + arity]),
                    });
                }
                Finish => self.finish(
                    calls.pop().ok_or(FORMAT_ERROR)?,
                    bodies.pop().ok_or(FORMAT_ERROR)?,
                    used,
                    &mut out,
                )?,
            }
        }
        Ok(out)
    }
}
