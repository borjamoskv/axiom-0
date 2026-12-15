#!/usr/bin/env python3
"""Check resource proofs, witnessed C exports, native behavior and optimized arithmetic."""

from pathlib import Path
import re
import subprocess
import tempfile
import wave

from align import build, place
from check_export import CHECKER, MODEL, run_checker

HERE = Path(__file__).resolve().parent
CARGO = ["cargo", "run", "--locked", "--quiet", "--bin", "micro-axiom-0", "--", "--emit-c", "advance_block"]


def run(cmd, data=None, cwd=HERE):
    return subprocess.run(cmd, text=True, input=data, stdout=subprocess.PIPE,
                          check=True, cwd=cwd, timeout=180).stdout


def prove_usage(tmp, items, expected):
    rules = tmp / "rules"
    run(["rustc", "--edition", "2024", "-D", "warnings", "rules.rs", "-o", rules])
    obligations = run([rules])
    entries = [line.partition(" = ")[0] for line in obligations.splitlines()
               if line.startswith("example :")]
    if len(set(entries)) != 63 or len(entries) != 63:
        raise ValueError("incomplete Rust table")
    proof = tmp / "Checked.lean"
    parts = [(CHECKER / name).read_text() for name in MODEL]
    parts += [(HERE / name).read_text() for name in ("Timeline.lean", "Audio.lean", "Parity.lean")]
    parts.append((CHECKER / "Main.lean").read_text())
    proof.write_text("\n".join([parts[0], obligations, *parts[1:]]))
    result = run_checker(proof, items)
    report = result.stdout
    outcomes = [s for s in report.splitlines() if re.match(r"^(?:PASS|REJECT) \d+(?: |$)", s)]
    if (result.returncode != 1 or outcomes != expected or "error:" in report or result.stderr):
        raise ValueError(f"expected {expected}, got {report} {result.stderr}")
    for name in ("Usage.linear_exact", "Usage.erased_absent", "Timeline.total", "Timeline.exact_slots",
                 "ExportCheck.accepted_linear", "Translation.preserves",
                 "Translation.validated_translation", "Source.source_checked",
                 "Audio.advance_correct", "Audio.repeat_correct",
                 "Parity.correct"):
        lines = [line for line in report.splitlines() if f"'{name}'" in line]
        allowed = ("axioms: [propext]", "axioms: [propext, Quot.sound]", "depend on any axioms")
        if len(lines) != 1 or not lines[0].endswith(allowed):
            raise ValueError(f"unexpected axiom report for {name}: {report}")
    for path in ("advance.c", "fold.c", "parity.c"):
        if f"PASS proof term matches {path}" not in report.splitlines():
            raise ValueError(f"missing proof term comparison for {path}")
    print("\n".join(s for s in report.splitlines() if s not in outcomes))
    print("PASS 63 Rust/Lean table entries including 27 fold rules")


def bitvector(token):
    value = int(token)
    if not -(1 << 63) <= value < (1 << 64):
        raise ValueError("invalid i64")
    return f"(_ bv{value % (1 << 64)} 64)"


def query(ir):
    """Translate only this straight-line slice. Reject every unknown instruction."""
    functions = re.findall(r"^define [^\n]*\{\n(.*?)^\}", ir, re.S | re.M)
    header = re.search(
        r"^define (?:dso_local )?(?P<nonzero>range\(i64 1, 0\) )?i64 @advance_block\("
        r"i64 (?:noundef )?%0, i1 (?:noundef )?(?:zeroext )?%1\)"
        r"(?: local_unnamed_addr)?(?: #\d+)? \{$", ir, re.M)
    if len(functions) != 1 or not header:
        raise ValueError("expected exactly one advance_block(i64, i1) definition")
    definitions = [
        "(set-logic QF_BV)",
        "(declare-const x (_ BitVec 64))",
        "(declare-const gap Bool)",
    ]
    names = {"%0": "x"}
    # The only supported LLVM range is [1, 0) modulo 2^64. Prove that
    # each annotated result really is nonzero, even in an unselected arm.
    violations = []

    def val(token):
        return names[token] if token.startswith("%") else bitvector(token)

    operand = r"(%[0-9]+|-?[0-9]+)"
    result = None
    for raw in functions[0].strip().splitlines():
        line = raw.strip()
        if result is not None:
            raise ValueError("unexpected code after return")
        ret = re.fullmatch(r"ret i64 " + operand, line)
        if ret:
            result = val(ret[1])
            continue
        dest, sep, expr = line.partition(" = ")
        if not sep or not re.fullmatch(r"%[0-9]+", dest) or dest in names or dest == "%1":
            raise ValueError(f"unsupported instruction: {line}")
        sat = re.fullmatch(
            r"(?:tail )?call (?:range\(i64 1, 0\) )?i64 @llvm\.uadd\.sat\.i64\(i64 "
            + operand + r", i64 " + operand + r"\)", expr)
        choose = re.fullmatch(r"select i1 %1, i64 " + operand + ", i64 " + operand, expr)
        if sat:
            a, b = map(val, sat.groups())
            total = f"(bvadd {a} {b})"
            value = f"(ite (bvult {total} {a}) #xffffffffffffffff {total})"
        elif choose:
            yes, no = map(val, choose.groups())
            value = f"(ite gap {yes} {no})"
        else:
            raise ValueError(f"unsupported instruction: {line}")
        local = "v" + dest[1:]
        names[dest] = local
        definitions.append(f"(define-fun {local} () (_ BitVec 64) {value})")
        if sat and "range(" in expr:
            violations.append(f"(= {local} (_ bv0 64))")
    if result is None:
        raise ValueError("no return")
    if header["nonzero"]:
        violations.append(f"(= {result} (_ bv0 64))")
    violations.append(f"(distinct {result} expected)")
    # Independent reference: compute without overflow in 65 bits, then clamp.
    definitions.extend([
        "(define-fun wide () (_ BitVec 65) (bvadd ((_ zero_extend 1) x) (ite gap (_ bv2 65) (_ bv1 65))))",
        "(define-fun expected () (_ BitVec 64) (ite (= ((_ extract 64 64) wide) #b1) #xffffffffffffffff ((_ extract 63 0) wide)))",
        f"(assert (or {' '.join(violations)}))",
        "(check-sat)",
    ])
    return "\n".join(definitions) + "\n"


def optimized(c):
    return run(["clang", "-x", "c", "-std=c99", "-O2", "-Wall", "-Wextra",
                "-Werror", "-pedantic-errors", "-S", "-emit-llvm", "-o", "-", "-"], c)


def export(name, source):
    return run([*CARGO[:-2], "--emit-c-with-witness", name], source)


def verify_exports(tmp, source, wrong):
    """Supply the consumer's policy explicitly, including for unrestricted programs."""
    entries = []

    def case(name, code, spec, reason=None, original=None):
        path = tmp / f"{name}.c"
        path.write_bytes(code.encode())
        ax = None
        if original is not None:
            ax = tmp / f"{name}.ax"
            ax.write_text(original)
        entries.append((ax, path, spec, reason))

    generated = export("advance_block", source)
    if not generated.endswith(run(CARGO, source)):
        raise ValueError("the witness changed the ordinary C translation")
    spec = "advance_block 1Nat Bool -> Nat"
    case("advance", generated, spec, original=source)
    # A wrong increment is still linear. The arithmetic check must catch it.
    case("wrong", wrong, spec)
    fold_source = (HERE / "fold.ax").read_text()
    fold = export("repeat_step", fold_source)
    fold_spec = "repeat_step 1Nat Nat Bool -> Nat"
    case("fold", fold, fold_spec, original=fold_source)
    parity_source = (HERE / "parity.ax").read_text()
    parity = export("parity", parity_source)
    parity_spec = "parity 1Bool Nat -> Bool"
    case("parity", parity, parity_spec, original=parity_source)
    mismatch = "source and residual program disagree"
    case("changed_implementation", wrong, spec, mismatch, source)
    case("changed_source", generated, spec, mismatch, source.replace("else S(cursor)", "else cursor"))
    case("wrong_loop_target", fold, fold_spec, mismatch,
         fold_source.replace("count);", "S(count));"))
    case("reversed_branch", parity, parity_spec, mismatch,
         parity_source.replace("False else True", "True else False"))
    case("alpha", generated, spec, original="-- α-renamed binder\n" + source.replace("cursor", "position"))
    case("changed_quantity", generated, spec, "source signature mismatch",
         source.replace("fn :^1 (cursor", "fn (cursor", 1))
    case("changed_lambda", generated, spec, "source quantity mismatch",
         source.replace("fn :^1 cursor", "fn cursor"))
    case("trailing_definition", generated, spec, "trailing source tokens", source + " Z;")
    case("unknown_variable", generated, spec, "unknown or erased variable",
         source.replace("else S(cursor)", "else S(missing)"))
    case("erased_index", fold, fold_spec, "unknown or erased variable",
         fold_source.replace("else S(x)", "else S(i)"))
    case("source_type", generated, spec, "expected Boolean condition",
         source.replace("if gap", "if cursor"))
    case("unsupported", generated, spec, "expected scalar type",
         source.replace("(cursor : Nat)", "(cursor : UnitType)"))
    erased = """let shift : fn :^0 (ghost : Nat) -> fn :^1 (x : Nat) -> Nat =
        fn :^0 ghost -> fn :^1 x -> S(x);"""
    shift = export("shift", erased)
    case("erased_ok", shift, "shift 1Nat -> Nat", original=erased)
    case("ghost_use", shift, "shift 1Nat -> Nat", "unknown or erased variable",
         erased.replace("S(x)", "S(ghost)"))
    capture = """let progress : fn :^1 (offset : Nat) -> fn (ok : Bool) -> Nat =
      fn :^1 offset -> fn ok ->
        ((fn f -> ((fn ok -> if ok then S(f offset) else f offset) : fn (b : Bool) -> Nat) False)
          : fn (f : fn :^1 (n : Nat) -> Nat) -> Nat)
        (fn :^1 v -> if ok then S(v) else v);"""
    progress = export("progress", capture)
    case("lexical", progress, "progress 1Nat Bool -> Nat", original=capture)
    case("escaped", progress, "progress 1Nat Bool -> Nat", mismatch,
         capture.replace("if ok then S(v)", "if False then S(v)"))
    case("bool", export("choose", """
        let choose : fn :^1 (a : Bool) -> fn :^0 (p : Id(Nat, Z, Z)) -> fn (b : Bool) -> Bool =
        fn :^1 a -> fn :^0 p -> fn b -> if a then b else True;
        """), "choose 1Bool Bool -> Bool")
    case("two", export("two", """
        let two : fn :^1 (b : Bool) -> fn :^1 (n : Nat) -> Nat =
        fn :^1 b -> fn :^1 n -> if b then n else S(n);
        """), "two 1Bool 1Nat -> Nat")
    case("unused", export("skip", """
        let skip : fn (b : Bool) -> fn :^1 (n : Nat) -> Nat =
        fn b -> fn :^1 n -> ((fn x -> n) : fn (x : Nat) -> Nat) Z;
        """), "skip Bool 1Nat -> Nat")

    # The C and witness can agree yet fail a stricter external policy.
    usage = "linear input is not used exactly once on every path"
    for label, body in [
        ("drop", "if gap then Z else cursor"),
        ("twice", "ind(fn i -> Nat, cursor, fn i -> fn acc -> S(acc), cursor)"),
        ("lost_base", "ind(fn i -> Nat, cursor, fn i -> fn acc -> Z, S(Z))"),
        ("unused_argument", "((fn x -> Z) : fn (x : Nat) -> Nat) cursor"),
    ]:
        unrestricted = ("let trial : fn (cursor : Nat) -> fn (gap : Bool) -> Nat = "
                        f"fn cursor -> fn gap -> {body};")
        case(label, export("advance_block", unrestricted), spec, usage)
    different = "C file does not match reconstructed bytes"
    case("change_body", generated.replace("n + 1ULL", "n + 2ULL"), spec, different)
    case("change_witness", generated.replace("//| v0", "//| n0", 1), spec, different)
    case("change_loop", fold.replace(" < _target", " <= _target"), fold_spec, different)
    case("unbound", generated.replace("//| v0", "//| v99", 1), spec, "unbound level")
    case("append", generated + "\n", spec, different)
    case("no_header", run(CARGO, source), spec, "missing usage-v1 witness")
    case("empty_policy", generated, "advance_block Nat Bool -> Nat",
         "specify at least one linear input")
    case("wrong_name", generated, "another 1Nat Bool -> Nat", different)
    case("wrong_result", generated, "advance_block 1Nat Bool -> Bool", "result type mismatch")
    case("bad_opcode", generated.replace("//| I", "//| ?", 1), spec, "unknown operand")
    case("deep", generated.replace("//| I\n", "//| I\n" + "//| S\n" * 512),
         spec, "witness too deep")
    expected = [f"REJECT {i} {reason}" if reason else f"PASS {i}"
                for i, (_, _, _, reason) in enumerate(entries, 1)]
    prove_usage(tmp, [(ax, path, spec) for ax, path, spec, _ in entries], expected)
    for ax, path, _, reason in entries:
        status = "rejected as expected: " + reason if reason else (
            "source and usage accepted" if ax else "usage accepted")
        print(f"PASS {path.stem}: {status}")
    exe = tmp / "sequence"
    run(["clang", "-O2", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic-errors",
         tmp / "advance.c", tmp / "fold.c", tmp / "parity.c", "sequence.c", "-o", exe])
    print(run([exe]).strip())
    return generated


def prove_audio(tmp):
    source = (HERE / "advance.ax").read_text()
    wrong = export("advance_block", source.replace("f (f cursor)", "f (f (f cursor))"))
    generated = verify_exports(tmp, source, wrong)
    ir = optimized(generated)
    if run(["z3", "-in"], query(ir)).strip() != "unsat":
        raise ValueError("could not rule out a counterexample")
    print("PASS optimized advance_block vs 65-bit specification: unsat (2^65 inputs)")
    for change in ("add i64 %0, 1", "freeze i64 poison",
                   "call range(i64 2, 0) i64 @llvm.uadd.sat.i64(i64 %0, i64 1)"):
        malformed = ir.replace("ret i64", f"%99 = {change}\n  ret i64", 1)
        try:
            query(malformed)
        except ValueError:
            continue
        raise ValueError(f"unrecognized LLVM accepted: {change}")
    print("PASS unsupported instructions and ranges rejected")
    # A linear implementation can still add the wrong amount.
    bad = query(optimized(wrong))
    if run(["z3", "-in"], bad).strip() != "sat":
        raise ValueError("wrong-increment mutation went undetected")
    print("PASS wrong increment detected: sat")
    for filename, reason in [
        ("discard.ax", "linear parameter must be used exactly once"),
        ("duplicate.ax", "linear parameter must be used exactly once"),
        ("project.ax", "after erasure"),
    ]:
        proc = subprocess.run(CARGO, input=(HERE / filename).read_text(), cwd=HERE,
                              capture_output=True, text=True, timeout=180)
        if proc.returncode != 1 or proc.stdout or reason not in proc.stderr:
            raise ValueError(f"{filename}: unexpected compilation result {proc}")
        print(f"PASS {filename}: rejected before emitting C")
    return generated


def verify_pcm(tmp, generated):
    exe = tmp / "timeline"
    build(exe, generated.encode())
    # Compare complete PCM payloads against independently constructed slots.
    # The last block is intentionally short. The first can follow a loss.
    block = 64
    flags = "1011001"
    for channels in (1, 2):
        size = 2 * channels * block
        parts = [bytes([index + 1]) * size for index in range(len(flags))]
        parts[-1] = parts[-1][:6 * channels]
        source = tmp / f"source-{channels}.wav"
        output = tmp / f"aligned-{channels}.wav"
        with wave.open(str(source), "wb") as w:
            w.setparams((channels, 2, 48000, 0, "NONE", "not compressed"))
            w.writeframes(b"".join(parts))
        expected = b"".join(bytes(size) if i is None else parts[i]
                            for i in [None, 0, 1, None, 2, None, 3, 4, 5, None, 6])
        place(exe, source, flags, output, block)
        with wave.open(str(output), "rb") as w:
            if w.getparams()[:3] != (channels, 2, 48000) or w.readframes(w.getnframes()) != expected:
                raise ValueError("PCM mismatch")
        previous = output.read_bytes()
        try:
            place(exe, source, flags, output, block)
        except FileExistsError:
            if previous != output.read_bytes():
                raise ValueError("existing file changed")
        else:
            raise ValueError("existing destination accepted")
        for bad in [flags[:-1], flags + "0", "x" + flags[1:]]:
            try:
                place(exe, source, bad, tmp / "invalid.wav", block)
            except ValueError:
                if (tmp / "invalid.wav").exists():
                    raise ValueError("partial output")
            else:
                raise ValueError("invalid map accepted")
        # A short read after the header check must leave no published file.
        source.write_bytes(source.read_bytes()[:-1])
        broken = tmp / "truncated.wav"
        try:
            place(exe, source, flags, broken, block)
        except ValueError as exc:
            if str(exc) != "truncated WAV" or broken.exists():
                raise
        else:
            raise ValueError("truncated WAV accepted")
    print("PASS mono and stereo PCM16, partial last block, gaps, truncation and output preservation")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        verify_pcm(Path(folder), prove_audio(Path(folder)))
