#![forbid(unsafe_code)]
mod certificate;
use micro_axiom_0::{
    erasure::{compile_c99, compile_c99_with_witness},
    repl::start_repl,
};
use std::io::{self, Read, Write};
use std::process::ExitCode;

const HELP: &str = "Usage: micro-axiom-0 [command]

With no options, start the interactive REPL.
--certify NAME SOURCE.ax OUTPUT.axp [--delta INDEX MIN MAX]
               Compile and prove a scalar export with at least one linear input.
               SOURCE may be - for stdin. INDEX counts retained arguments from zero.
               Publish a data-only package only after Lean accepts the translation.
--verify PACKAGE.axp [--source SOURCE.ax] [--expect SIGNATURE] [--delta INDEX MIN MAX]
               Recheck the supplied package. Use --emit-c FILE to save verified C.
               Use --json for machine-readable results or --help for all options.
--export-verifier FILE.py
               Write a standalone checker for Python 3 and Lean 4.
               Distribute through a trusted channel separate from the package.

--emit-c NAME  Read one closed expression or let definition from stdin.
               Check types and resource usage, then write C99 to stdout.
               Retained inputs and the result must be Nat or Bool.
               Nat uses saturating uint64_t arithmetic.
--emit-c-with-witness NAME
               Include a data-only usage witness in C comments.
               Verify separately with crates/axiom-verify/check_export.py.

Example:
  echo 'let step : fn :^1 (n : Nat) -> Nat = fn :^1 n -> S(n);' | micro-axiom-0 --emit-c step
";

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some("--certify".as_ref()) {
        return certificate::issue(&args.collect::<Vec<_>>());
    }
    if first.as_deref() == Some("--verify".as_ref()) {
        return certificate::verify(&args.collect::<Vec<_>>());
    }
    match (first, args.next(), args.next()) {
        (None, None, None) => start_repl()?,
        (Some(flag), Some(path), None) if flag == "--export-verifier" => {
            certificate::export(&path)?;
        }
        (Some(flag), None, None) if flag == "--help" || flag == "-h" => {
            io::stdout().lock().write_all(HELP.as_bytes())?;
        }
        (Some(flag), Some(name), None) if flag == "--emit-c" || flag == "--emit-c-with-witness" => {
            let name = name.to_str().ok_or("expected an ASCII C function name")?;
            let mut source = String::new();
            io::stdin().read_to_string(&mut source)?;
            let code = if flag == "--emit-c-with-witness" {
                compile_c99_with_witness(&source, name)?
            } else {
                compile_c99(&source, name)?
            };
            io::stdout().lock().write_all(code.as_bytes())?;
        }
        _ => return Err(HELP.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "{error}");
            ExitCode::FAILURE
        }
    }
}
