//! Postorder encoding of the specialized term. Never include source strings,
//! user names or producer-supplied policy in the witness.
use super::{CodegenError, RuntimeTerm as T};
use crate::stack::Stack;
use alloc::string::String;
use core::fmt::Write;

pub(super) fn attach(body: &T, c: &str) -> Result<String, CodegenError> {
    let mut out = String::from("// AXIOM-0 usage-v1\n");
    encode(body, &mut out)?;
    out.reserve_exact(c.len());
    out.push_str(c);
    Ok(out)
}

fn encode(term: &T, out: &mut String) -> Result<(), CodegenError> {
    enum Frame<'a> {
        Visit(&'a T),
        Tag(char),
    }
    use Frame::*;
    let mut work = Stack::<_, 16>::new();
    work.push(Visit(term));
    while let Some(frame) = work.pop() {
        let token = match frame {
            Tag(token) => token,
            Visit(t) => match t {
                T::Nat(n) => {
                    writeln!(out, "//| n{n}")
                        .map_err(|_| CodegenError::UnsupportedTerm("witness formatting failed"))?;
                    continue;
                }
                T::Var(i) => {
                    writeln!(out, "//| v{i}")
                        .map_err(|_| CodegenError::UnsupportedTerm("witness formatting failed"))?;
                    continue;
                }
                T::Bool(true) => 'T',
                T::Bool(false) => 'F',
                T::Unit => 'U',
                T::Erased => 'E',
                T::Succ(x) => {
                    work.extend([Tag('S'), Visit(x)]);
                    continue;
                }
                T::If { cond, conseq, alt } => {
                    work.extend([Tag('I'), Visit(alt), Visit(conseq), Visit(cond)]);
                    continue;
                }
                T::App(function, argument) => {
                    let T::Lam(body) = function.as_ref() else {
                        return Err(CodegenError::UnsupportedTerm("witness needs a direct call"));
                    };
                    work.extend([Tag('A'), Visit(body), Visit(argument)]);
                    continue;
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
                    work.extend([Tag('R'), Visit(body), Visit(target), Visit(base)]);
                    continue;
                }
                _ => return Err(CodegenError::UnsupportedTerm("non-scalar witness")),
            },
        };
        out.push_str("//| ");
        out.push(token);
        out.push('\n');
    }
    Ok(())
}
