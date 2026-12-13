//! Postorder encoding of the specialized term. Never include source strings,
//! user names or producer-supplied policy in the witness.
use super::{CodegenError, RuntimeTerm as T};
use alloc::{format, string::String};

pub(super) fn attach(body: &T, c: &str) -> Result<String, CodegenError> {
    let mut out = String::from("// AXIOM-0 usage-v1\n");
    encode(body, &mut out)?;
    out.push_str(c);
    Ok(out)
}

fn encode(term: &T, out: &mut String) -> Result<(), CodegenError> {
    let token = match term {
        T::Nat(n) => &format!("n{n}"),
        T::Var(i) => &format!("v{i}"),
        T::Bool(true) => "T",
        T::Bool(false) => "F",
        T::Unit => "U",
        T::Erased => "E",
        T::Succ(x) => {
            encode(x, out)?;
            "S"
        }
        T::If { cond, conseq, alt } => {
            encode(cond, out)?;
            encode(conseq, out)?;
            encode(alt, out)?;
            "I"
        }
        T::App(function, argument) => {
            let T::Lam(body) = function.as_ref() else {
                return Err(CodegenError::UnsupportedTerm("witness needs a direct call"));
            };
            encode(argument, out)?;
            encode(body, out)?;
            "A"
        }
        T::NatRec { base, step, target } => {
            let T::Lam(index) = step.as_ref() else {
                return Err(CodegenError::UnsupportedTerm("witness needs a fold index"));
            };
            let T::Lam(body) = index.as_ref() else {
                return Err(CodegenError::UnsupportedTerm(
                    "witness needs an accumulator",
                ));
            };
            encode(base, out)?;
            encode(target, out)?;
            encode(body, out)?;
            "R"
        }
        _ => return Err(CodegenError::UnsupportedTerm("non-scalar witness")),
    };
    out.push_str("//| ");
    out.push_str(token);
    out.push('\n');
    Ok(())
}
