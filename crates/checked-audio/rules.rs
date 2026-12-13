//! Emit Lean obligations from the actual Rust operations, including acceptance.
extern crate alloc;
#[allow(dead_code)]
#[path = "../../src/ast.rs"]
mod ast;
use ast::Quantity::{self, *};

fn q(v: Quantity) -> &'static str {
    match v {
        Zero => "zero",
        One => "one",
        Omega => "many",
    }
}

fn main() {
    println!("open Usage");
    for a in [Zero, One, Omega] {
        for b in [Zero, One, Omega] {
            for (op, result) in [
                ("plus", a.plus(b)),
                ("times", a.times(b)),
                ("branch", a.branch(b)),
            ] {
                println!(
                    "example : Q.{op} .{} .{} = .{} := by decide",
                    q(a),
                    q(b),
                    q(result)
                );
            }
            println!(
                "example : Q.permits .{} .{} = {} := by decide",
                q(a),
                q(b),
                a.permits(b)
            );
            for c in [Zero, One, Omega] {
                println!(
                    "example : loopQ .{} .{} .{} = .{} := by decide",
                    q(a),
                    q(b),
                    q(c),
                    q(a.fold_usage(b, c))
                );
            }
        }
    }
}
