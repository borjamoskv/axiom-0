#!/usr/bin/env python3
"""Validate witnessed C against a consumer signature and optional AXIOM-0 source."""

from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
run_lean = runpy.run_path(str(HERE / "driver.py"))["run_lean"]
MODEL = ("Usage.lean", "Check.lean", "Scalar.lean", "Translation.lean", "Source.lean", "Replay.lean")
HELP = """Usage:
  python3 check_export.py --source PROGRAM.ax FILE.c 'NAME 1Nat Bool -> Nat'
  python3 check_export.py FILE.c 'NAME 1Nat Bool -> Nat'

With --source, repeat triples of source, C file and expected signature.
Without it, repeat pairs of C file and signature for usage checking only.
Prefix at least one Nat or Bool input with 1 to require exactly one use.
The checker reads both programs as data and never executes the C file.
"""


def check(pairs):
    """Keep the original usage-only interface for consumers without source."""
    return check_batch([(None, path, spec) for path, spec in pairs])


def run_checker(checker, items):
    """Run a trusted checker with a batch of (source or None, C file, signature)."""
    if not items:
        raise ValueError("provide at least one C file and signature")
    args = ["lean", "-j1", "-DElab.async=false", "-DwarningAsError=true", "--run", str(checker)]
    for source, path, spec in items:
        original = "" if source is None else str(Path(source).resolve())
        args.extend((original, str(Path(path).resolve()), spec))
    return run_lean(args, checker.parent)


def check_batch(items):
    """Compile the trusted model. Program text and file contents remain data."""
    with tempfile.TemporaryDirectory() as folder:
        checker = Path(folder) / "CheckExport.lean"
        checker.write_text("\n".join((HERE / name).read_text(encoding="utf-8")
                                     for name in (*MODEL, "Main.lean")), encoding="utf-8")
        return run_checker(checker, items)


def main(args):
    if args in (["-h"], ["--help"]):
        print(HELP, end="")
        return 0
    with_source = args[:1] == ["--source"]
    width = 3 if with_source else 2
    if with_source:
        args = args[1:]
    if not args or len(args) % width:
        print(HELP, end="", file=sys.stderr)
        return 2
    try:
        if with_source:
            result = check_batch(list(zip(args[::3], args[1::3], args[2::3])))
        else:
            result = check(zip(args[::2], args[1::2]))
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"Could not run Lean checker: {error}", file=sys.stderr)
        return 2
    sys.stdout.write(result.stdout)
    sys.stderr.write(result.stderr)
    if result.returncode == 0:
        expected = [f"PASS {i+1}" for i in range(len(args) // width)]
        if result.stdout.splitlines()[-len(expected):] != expected:
            print("Incomplete checker output", file=sys.stderr)
            return 2
    return result.returncode


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
