//! Hosted certification flow. The installed binary contains all checker sources.
//! Package data is framed separately and never interpolated into Python or Lean.
use micro_axiom_0::erasure::prepare_certificate;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const DRIVER: &str = include_str!("../crates/axiom-verify/driver.py");
const ISSUER: &str = include_str!("../crates/axiom-verify/issuer.py");
const MODEL: &str = concat!(
    include_str!("../crates/axiom-verify/Usage.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Check.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Scalar.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Translation.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Source.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Replay.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Delta.lean"),
    "\n",
    include_str!("../crates/axiom-verify/Certificate.lean"),
);

fn verifier() -> Result<String> {
    if MODEL.contains("\"\"\"") || !MODEL.ends_with('\n') {
        return Err("invalid embedded Lean source delimiter".into());
    }
    Ok(format!(
        "#!/usr/bin/env python3\n{DRIVER}\nMODEL = r\"\"\"{MODEL}\"\"\".encode('utf-8')\n\
         if __name__ == '__main__':\n    sys.exit(entry(lambda: verify(MODEL)))\n"
    ))
}

fn python(args: &[OsString], input: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> Result<()> {
    let mut child = Command::new("python3")
        .args(["-I", "-B"])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start python3 for certificate checking: {e}"))?;
    let write = match child.stdin.take() {
        Some(mut pipe) => input(&mut pipe),
        None => Err(io::Error::other("missing verifier input pipe")),
    };
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("certificate checker exited with {status}").into());
    }
    write?;
    Ok(())
}

pub fn issue(args: &[OsString]) -> Result<()> {
    let [name, source, output, options @ ..] = args else {
        return Err(super::HELP.into());
    };
    if !options.is_empty() && !matches!(options, [flag, _, _, _] if flag == "--delta") {
        return Err(super::HELP.into());
    }
    let name = name.to_str().ok_or("expected an ASCII C function name")?;
    let mut original = String::new();
    let reader: Box<dyn Read> = if source == "-" {
        Box::new(io::stdin())
    } else {
        Box::new(File::open(source)?)
    };
    reader.take(1_048_577).read_to_string(&mut original)?;
    if original.len() > 1_048_576 {
        return Err("certification source limit is 1 MiB".into());
    }
    let candidate = prepare_certificate(&original, name)?;
    let mut cmd = vec![
        OsString::from("-c"),
        OsString::from(format!("{DRIVER}\n{ISSUER}")),
        std::path::absolute(output)?.into_os_string(),
    ];
    cmd.extend_from_slice(options);
    python(&cmd, |pipe| {
        for part in [MODEL, &original, &candidate.signature, &candidate.c99] {
            pipe.write_all(&(part.len() as u64).to_be_bytes())?;
            pipe.write_all(part.as_bytes())?;
        }
        Ok(())
    })
}

pub fn verify(args: &[OsString]) -> Result<()> {
    let program = verifier()?;
    let mut cmd = vec![OsString::from("-")];
    cmd.extend_from_slice(args);
    python(&cmd, |pipe| pipe.write_all(program.as_bytes()))
}

pub fn export(path: &OsStr) -> Result<()> {
    let program = verifier()?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(program.as_bytes())?;
    file.sync_all()?;
    Ok(())
}
