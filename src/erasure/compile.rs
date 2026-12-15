//! Checked entry point for the scalar C99 backend.

mod lower;
mod witness;

use super::{CodegenError, RuntimeTerm, codegen, erase_expression, is_type_or_proof_value};
use crate::ast::{Ast, AstError, Command, Expr, Level, Quantity};
use crate::elaborator::{self, synthesize};
use crate::eval::{Neutral, Value};
use crate::lexer::{Lexer, LexerError};
use crate::parser::{ParseError, Parser};
use alloc::{string::String, vec::Vec};
use core::fmt;

/// The first failure while compiling a single closed definition.
#[derive(Debug)]
pub enum CompileError {
    Lex(LexerError),
    Parse(ParseError),
    Ast(AstError),
    Check {
        error: elaborator::Error,
        location: Option<(usize, usize)>,
    },
    Backend(CodegenError),
    /// The current certificate profile requires at least one retained linear input.
    NoLinearInput,
    /// A retained parameter lost its exact usage during specialization.
    RuntimeUsage {
        parameter: usize,
        observed: Quantity,
    },
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lex(e) => e.fmt(f),
            Self::Parse(e) => write!(f, "syntax error: {e}"),
            Self::Ast(e) => e.fmt(f),
            Self::Backend(e) => write!(f, "C99 export: {e}"),
            Self::NoLinearInput => f.write_str("certification requires a retained linear input"),
            Self::RuntimeUsage {
                parameter,
                observed,
            } => write!(
                f,
                "runtime parameter {} must be used exactly once after erasure (observed {observed})",
                parameter + 1
            ),
            Self::Check { error, location } => {
                if let Some((line, col)) = location {
                    write!(f, "{line}:{col}: ")?;
                }
                match error {
                    elaborator::Error::UsageMismatch {
                        declared: Quantity::One,
                        observed,
                        ..
                    } => {
                        let reason = if *observed == Quantity::Zero {
                            "the parameter is unused"
                        } else {
                            "usage is repeated, unrestricted or differs between branches"
                        };
                        write!(
                            f,
                            "linear parameter must be used exactly once on every path ({reason})"
                        )
                    }
                    elaborator::Error::CannotInferLambda(_) => {
                        f.write_str("missing type annotation for a function or pair")
                    }
                    _ => write!(f, "type error: {error}"),
                }
            }
        }
    }
}

impl core::error::Error for CompileError {}

fn check_error(source: &str, ast: &Ast, error: elaborator::Error) -> CompileError {
    use elaborator::Error::*;
    let id = match &error {
        UsageMismatch { expr, .. }
        | TypeMismatch { expr, .. }
        | QuantityMismatch { expr, .. }
        | PlicityMismatch { expr, .. }
        | CannotInferLambda(expr) => Some(*expr),
        _ => None,
    };
    let location = id
        .and_then(|id| ast.span(id).ok().flatten())
        .and_then(|span| {
            let before = source.get(..span.start)?;
            let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
            let col = before.rsplit('\n').next()?.chars().count() + 1;
            Some((line, col))
        });
    CompileError::Check { error, location }
}

fn scalar_type(ty: &Value) -> Result<&'static str, CompileError> {
    match ty {
        Value::NatType => Ok("uint64_t"),
        Value::Bool => Ok("bool"),
        _ => Err(CompileError::Backend(CodegenError::UnsupportedTerm(
            "exported parameters and results must be Nat or Bool",
        ))),
    }
}

/// Check a closed expression or a single let definition and export it as C99.
///
/// The exported name is supplied separately. Retained arguments are passed in
/// source order. Nat uses saturating uint64_t arithmetic and Bool uses bool.
/// Statically known function arguments and partial applications are specialized.
/// Erased inputs are absent from the C signature. Retained linear arguments are
/// checked again after specialization. This does not constrain external C callers.
///
/// ```
/// use micro_axiom_0::erasure::compile_c99;
/// let src = "let step : fn :^1 (n : Nat) -> Nat = fn :^1 n -> S(n);";
/// let c = compile_c99(src, "advance").unwrap();
/// assert!(c.contains("uint64_t advance(uint64_t x_0)"));
/// ```
pub fn compile_c99(source: &str, fn_name: &str) -> Result<String, CompileError> {
    export(source, fn_name, false, None)
}

/// Export C99 with a data-only witness for independent usage checking.
///
/// The comment records the specialized expression, without asserting a usage
/// policy. The consumer supplies the expected signature and linear parameters
/// separately to the Lean checker in `crates/axiom-verify/check_export.py`. The
/// hosted CLI also provides `--certify` for issuing a complete package.
/// Generating the witness does not run that checker. The independent
/// usage-v1 checker accepts witness trees up to 512 levels, counting
/// each leaf as one level. The source AST has a separate depth budget.
pub fn compile_c99_with_witness(source: &str, fn_name: &str) -> Result<String, CompileError> {
    export(source, fn_name, true, None)
}

/// Candidate for independent verification. Construction alone proves no claim.
#[derive(Debug)]
pub struct CertificateInput {
    /// Contract derived from the elaborated type in retained ABI order.
    pub signature: String,
    /// C99 including a postfix usage witness.
    pub c99: String,
}

/// Prepare the two outputs in one elaboration pass, without invoking external tools.
/// The hosted CLI additionally runs Lean before issuing a package.
pub fn prepare_certificate(source: &str, fn_name: &str) -> Result<CertificateInput, CompileError> {
    let mut signature = String::from(fn_name);
    let c99 = export(source, fn_name, true, Some(&mut signature))?;
    Ok(CertificateInput { signature, c99 })
}

fn export(
    source: &str,
    fn_name: &str,
    with_witness: bool,
    contract: Option<&mut String>,
) -> Result<String, CompileError> {
    let tokens = Lexer::new(source)
        .tokenize_all()
        .map_err(CompileError::Lex)?;
    let mut ast = Ast::new();
    let command = Parser::new(&tokens, &mut ast, &[])
        .parse_command()
        .map_err(CompileError::Parse)?;
    drop(tokens);
    let root = match command {
        Command::Eval(expr)
        | Command::Let {
            term: expr,
            ty: None,
            ..
        } => expr,
        Command::Let {
            term, ty: Some(ty), ..
        } => ast
            .push(Expr::Ann { term, ty })
            .map_err(CompileError::Ast)?,
    };
    let mut ty = synthesize(&ast, root, &[])
        .map_err(|e| check_error(source, &ast, e))?
        .ty;
    let runtime = erase_expression(&ast, root).map_err(CompileError::Ast)?;
    let mut quantities = Vec::new();
    let mut params = Vec::new();
    let mut level = 0;
    while let Value::Pi(_, quantity, domain, codomain) = ty {
        if quantity != Quantity::Zero && !is_type_or_proof_value(&domain) {
            params.push(scalar_type(&domain)?);
            quantities.push(quantity);
        }
        // Source levels include erased binders. Runtime levels do not.
        ty = codomain.instantiate(&ast, Value::Neutral(Neutral::Var(Level(level))), None);
        level += 1;
    }
    let result_type = scalar_type(&ty)?;
    // The remaining passes only need the extracted tree and scalar ABI.
    drop(ty);
    drop(ast);
    let body = lower::specialize(&runtime, &quantities)?;
    drop(runtime);
    if let Some(signature) = contract {
        if !quantities.contains(&Quantity::One) {
            return Err(CompileError::NoLinearInput);
        }
        let label = |ty: &str| if ty == "bool" { "Bool" } else { "Nat" };
        for (&q, ty) in quantities.iter().zip(&params) {
            signature.push(' ');
            if q == Quantity::One {
                signature.push('1');
            }
            signature.push_str(label(ty));
        }
        signature.push_str(" -> ");
        signature.push_str(label(result_type));
    }
    let c = codegen::emit_function(&body, fn_name, Some(&params), result_type)
        .map_err(CompileError::Backend)?;
    if with_witness {
        return witness::attach(&body, &c).map_err(CompileError::Backend);
    }
    Ok(c)
}
