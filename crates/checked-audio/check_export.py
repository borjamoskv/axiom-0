#!/usr/bin/env python3
"""Compatibility entry point for the original audio demo."""

from pathlib import Path
import runpy
import sys

CHECKER = Path(__file__).resolve().parents[1] / "axiom-verify"
api = runpy.run_path(str(CHECKER / "check_export.py"))
MODEL = api["MODEL"]
run_checker = api["run_checker"]
check = api["check"]
check_batch = api["check_batch"]

if __name__ == "__main__":
    sys.exit(api["main"](sys.argv[1:]))
