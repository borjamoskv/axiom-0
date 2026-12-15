"""Independent AXIOM-0 scalar certificate checker. Use a trusted copy with python3 -I."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


FORMAT = "axiom-0/c99-linear-v1"
LIMIT = 2**64 - 1
MAX_BYTES = 16 * 1024 * 1024
FIELDS = {"format", "signature", "source", "c99", "delta"}
THEOREMS = (
    "Usage.linear_exact", "Usage.erased_absent", "ExportCheck.accepted_linear",
    "Translation.preserves", "Translation.validated_translation", "Source.source_checked",
    "Delta.guaranteed", "Certificate.bounded",
)
RESERVED = frozenset("""
    auto break case char const continue default do double else enum extern
    float for goto if inline int long register restrict return short signed sizeof static
    struct switch typedef union unsigned void volatile while main bool true false
    SIZE_MAX PTRDIFF_MIN PTRDIFF_MAX SIG_ATOMIC_MIN SIG_ATOMIC_MAX
    WCHAR_MIN WCHAR_MAX WINT_MIN WINT_MAX
""".split())


def sha(data):
    return hashlib.sha256(data).hexdigest()


def encode(record):
    text = json.dumps(record, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return (text + "\n").encode("utf-8")


def load_record(blob):
    if len(blob) > MAX_BYTES:
        raise ValueError("package exceeds 16 MiB")
    obj = json.loads(blob.decode("utf-8"))
    if type(obj) is not dict or set(obj) != FIELDS or obj["format"] != FORMAT:
        raise ValueError("unknown package format or fields")
    if any(type(obj[key]) is not str for key in ("source", "c99", "signature")):
        raise ValueError("expected UTF-8 source, C and signature")
    if "\0" in obj["source"] or len(obj["source"].encode()) > 1048576:
        raise ValueError("invalid or oversized source")
    sig = obj["signature"]
    if len(sig) > 4096 or not re.fullmatch(
            r"[A-Za-z][A-Za-z_0-9]*(?: 1?(?:Nat|Bool)){1,512} -> (?:Nat|Bool)", sig):
        raise ValueError("invalid scalar contract")
    name = sig.split()[0]
    if (name in RESERVED or re.fullmatch(r"u?int(?:_least|_fast)?(?:8|16|32|64|max|ptr)_t", name)
            or re.fullmatch(r"U?INT(?:_LEAST|_FAST)?(?:8|16|32|64|MAX|PTR)_(?:MAX|MIN|C)", name)):
        raise ValueError("reserved C99 export name")
    delta = obj["delta"]
    if delta is not None:
        if (type(delta) is not list or len(delta) != 3 or
                not all(type(n) is int and 0 <= n <= LIMIT for n in delta)):
            raise ValueError("expected three unsigned 64-bit delta fields")
        idx, lo, hi = delta
        params = sig.split()[1:-2]
        if idx >= len(params) or params[idx] not in ("Nat", "1Nat") or not sig.endswith(" -> Nat"):
            raise ValueError("delta needs a retained Nat input and Nat result")
        if lo > hi:
            raise ValueError("delta lower bound exceeds upper bound")
    # Reject duplicate fields, alternate encodings and trailing data.
    if encode(obj) != blob:
        raise ValueError("noncanonical or duplicate package data")
    return obj


def read_limited(path, limit=MAX_BYTES):
    with Path(path).open("rb") as stream:
        return stream.read(limit + 1)


def publish(path, data):
    """Publish complete bytes once, including in the presence of racing writers."""
    path = Path(path)
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / "complete"
        staged.write_bytes(data)
        os.link(staged, path)


PROOF_TOOLCHAIN = "leanprover/lean4:v4.36.0"


def run_lean(cmd, cwd):
    """Keep the original proof transcript authoritative on both toolchains."""
    env = os.environ.copy()
    env.pop("LEAN_PATH", None)
    env.pop("LEAN_SRC_PATH", None)

    def invoke(args):
        return subprocess.run(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=600)

    version = invoke(["lean", "--version"])
    if version.returncode or version.stderr:
        raise ValueError("could not identify the selected Lean toolchain")
    if not version.stdout.startswith("Lean (version 4.37."):
        return invoke(cmd)

    # Lean 4.37 implements WellFounded.fixF via choice, including in Init.
    # Require an independent proof on the same files before the extra run.
    # 'elan run' without --install uses an already installed toolchain.
    try:
        proof = invoke(["elan", "run", PROOF_TOOLCHAIN, *cmd])
    except FileNotFoundError as error:
        raise ValueError("Lean 4.37 requires elan and " + PROOF_TOOLCHAIN) from error
    if proof.stderr or proof.returncode not in (0, 1):
        raise ValueError(f"strict Lean check failed with {PROOF_TOOLCHAIN}: {proof.stderr.strip()}")

    selected = invoke(cmd)
    if selected.returncode != proof.returncode or selected.stderr:
        raise ValueError("Lean 4.37 execution failed or disagreed with the strict check: "
                         + selected.stderr.strip())
    # Compare every result, including batch rejections. Only the additional
    # run may report the known Init dependency. Never rewrite the proof.
    strict = proof.stdout.splitlines()
    extra = selected.stdout.splitlines()
    if len(strict) != len(extra):
        raise ValueError("incomplete Lean 4.37 transcript")
    for line, other in zip(strict, extra):
        if line == other:
            continue
        if not (line.startswith("'") and "' depends on axioms: [propext" in line and
                other == line.replace("[propext", "[propext, Classical.choice", 1)):
            raise ValueError("Lean 4.37 transcript disagrees with the strict check")
    return proof


def verify_lean(model, obj):
    # Only the verifier's own Lean code is compiled. Snapshot data in a fresh
    # directory so a source change cannot affect the bytes released later.
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "Trusted.lean").write_bytes(model)
        (root / "program.ax").write_bytes(obj["source"].encode())
        (root / "program.c").write_bytes(obj["c99"].encode())
        policy = obj["delta"]
        spec = ["-", "-", "-"] if policy is None else list(map(str, policy))
        cmd = ["lean", "-j1", "-DElab.async=false", "-DwarningAsError=true", "--run", "Trusted.lean",
               obj["signature"], *spec]
        run = run_lean(cmd, root)
    expected = "PASS translation usage bytes" + ("" if policy is None else " delta")
    lines = run.stdout.splitlines()
    if run.returncode or run.stderr or not lines or lines[-1] != expected:
        reason = run.stderr.strip() or run.stdout[-1200:].strip() or "missing Lean verdict"
        raise ValueError(f"Lean verification failed ({run.returncode})\n{reason}")
    if len(lines) != len(THEOREMS) + 1:
        raise ValueError("unexpected proof transcript")
    for theorem, line in zip(THEOREMS, lines):
        if line not in (f"'{theorem}' depends on axioms: [propext]",
                        f"'{theorem}' depends on axioms: [propext, Quot.sound]",
                        f"'{theorem}' does not depend on any axioms"):
            raise ValueError(f"unexpected axiom report for {theorem}")


def checked(model, blob, obj, pins):
    verify_lean(model, obj)
    claims = ["source_translation", "exact_linear_use", "c99_byte_equality"]
    if obj["delta"] is not None:
        claims.append("saturating_delta")
    return {"status": "verified", "format": FORMAT, "signature": obj["signature"],
            "guarantees": claims, "delta": obj["delta"], "matched": pins,
            "package_sha256": sha(blob), "source_sha256": sha(obj["source"].encode()),
            "c99_sha256": sha(obj["c99"].encode()), "model_sha256": sha(model)}


def show(report, as_json):
    if as_json:
        print(json.dumps(report, sort_keys=True))
        return
    print("VERIFIED", report["signature"])
    print("  The named source and the specialized term agree in the scalar model.")
    print("  Each required linear input contributes exactly once on every modeled path.")
    print("  The complete C file matches the independent rendering byte for byte.")
    if report["delta"] is not None:
        i, lo, hi = report["delta"]
        print(f"  For all inputs, sat(x{i} + {lo}) <= result <= sat(x{i} + {hi}).")
    print("  Matched independent expectations:", ", ".join(report["matched"]) or "none supplied")
    print("  Package SHA-256", report["package_sha256"])
    print("  C99 SHA-256   ", report["c99_sha256"])


def verify(model):
    parser = argparse.ArgumentParser(
        prog="axverify", allow_abbrev=False,
        description="Check an AXIOM-0 package with Lean. No C code is executed.",
        epilog="Without external expectations this checks internal consistency only. "
               "The proof covers the scalar model and byte rendering. Machine code is outside its scope.")
    parser.add_argument("package", type=Path)
    parser.add_argument("--source", type=Path, help="match a separately trusted .ax file byte for byte")
    parser.add_argument("--expect", help="require this exact exported signature")
    parser.add_argument("--delta", nargs=3, type=int, metavar=("INDEX", "MIN", "MAX"),
                        help="require these exact saturating bounds, zero-based retained input")
    parser.add_argument("--sha256", help="require this independently supplied package digest")
    parser.add_argument("--emit-c", type=Path, help="write the verified C to a new path only on success")
    parser.add_argument("--json", action="store_true", help="print a machine-readable verdict")
    args = parser.parse_args()
    blob = read_limited(args.package)
    obj = load_record(blob)
    pins = []
    for field, expected, actual in (
            ("package digest", args.sha256, sha(blob)),
            ("signature", args.expect, obj["signature"]),
            ("delta", args.delta, obj["delta"]),
            ("source", read_limited(args.source, 1048576) if args.source else None, obj["source"].encode())):
        if expected is not None:
            if expected != actual:
                raise ValueError(f"independent {field} mismatch")
            pins.append(field)
    report = checked(model, blob, obj, pins)
    if args.emit_c:
        publish(args.emit_c, obj["c99"].encode())
    show(report, args.json)


def entry(action):
    try:
        action()
    except (OSError, ValueError, RecursionError, subprocess.SubprocessError) as error:
        print(f"REJECTED {error}", file=sys.stderr)
        return 1
    return 0
