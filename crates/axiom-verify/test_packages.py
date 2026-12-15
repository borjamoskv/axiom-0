#!/usr/bin/env python3
"""Exercise the hosted compiler and the exported verifier as separate processes."""

from hashlib import sha256
import json
import os
import runpy
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
AUDIO = HERE.parent / "checked-audio"
COMPILER = ["cargo", "run", "--quiet", "--locked", "--bin", "micro-axiom-0", "--"]
SIGNATURE = "advance_block 1Nat Bool -> Nat"
DELTA = ["--delta", "0", "1", "2"]


def canonical(obj):
    return (json.dumps(obj, sort_keys=True, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def execute(cmd, cwd=HERE, *, data=None, reason=None, env=None):
    run = subprocess.run(cmd, cwd=cwd, input=data, capture_output=True, timeout=660, env=env)
    if reason is None:
        if run.returncode != 0:
            raise AssertionError((cmd, run.returncode, run.stdout, run.stderr))
    elif run.returncode == 0 or reason.encode() not in run.stderr:
        raise AssertionError((cmd, reason, run.returncode, run.stdout, run.stderr))
    return run.stdout


class Packages(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name) / "separate recipient"
        cls.root.mkdir()
        cls.verifier = cls.root / "axverify.py"
        cls.output = cls.root / "advance.axp"
        cls.ax = AUDIO / "advance.ax"
        execute([*COMPILER, "--export-verifier", cls.verifier])
        execute([*COMPILER, "--certify", "advance_block", cls.ax, cls.output, *DELTA])
        cls.package = cls.output.read_bytes()
        cls.obj = json.loads(cls.package)
        cls.verify = [sys.executable, "-I", "-B", cls.verifier]

    def test_recipient_checks_every_pin_and_releases_only_verified_bytes(self):
        received = self.root / "received.c"
        digest = sha256(self.package).hexdigest()
        options = ["--source", self.ax, "--expect", SIGNATURE, *DELTA, "--sha256", digest, "--json"]
        report = json.loads(execute([*self.verify, self.output, *options, "--emit-c", received], self.root))
        hosted = json.loads(execute([*COMPILER, "--verify", self.output, *options]))
        self.assertEqual(report, hosted)
        self.assertEqual(report["status"], "verified")
        self.assertEqual(report["package_sha256"], digest)
        self.assertEqual(report["matched"], ["package digest", "signature", "delta", "source"])
        self.assertEqual(report["delta"], [0, 1, 2])
        self.assertEqual(report["guarantees"], ["source_translation", "exact_linear_use",
                                               "c99_byte_equality", "saturating_delta"])
        self.assertEqual(sha256(received.read_bytes()).hexdigest(), report["c99_sha256"])
        self.assertEqual(received.read_text(), self.obj["c99"])
        self.assertEqual(self.obj["signature"], SIGNATURE)
        self.assertEqual(self.obj["source"].encode(), self.ax.read_bytes())
        self.assertEqual(canonical(self.obj), self.package)
        self.assertEqual(set(self.obj), {"format", "signature", "source", "c99", "delta"})
        self.assertEqual(set(p.name for p in self.root.glob("*.lean")), set())

    def test_deep_certificate_and_independent_depth_boundary(self):
        def source(n):
            return ("let deep : fn :^1 (x : Nat) -> Nat = fn :^1 x -> "
                    + "S(" * n + "x" + ")" * n + ";\n")

        src = self.root / "deep.ax"
        pkg = self.root / "deep.axp"
        dest = self.root / "deep.c"
        src.write_text(source(509))
        bound = ["--delta", "0", "509", "509"]
        expect = ["--expect", "deep 1Nat -> Nat"]
        execute([*COMPILER, "--certify", "deep", src, pkg, *bound])
        digest = sha256(pkg.read_bytes()).hexdigest()
        report = json.loads(execute([*self.verify, pkg, *expect, *bound, "--source", src,
                                     "--sha256", digest, "--emit-c", dest, "--json"], self.root))
        self.assertEqual(report["status"], "verified")
        self.assertEqual(report["c99_sha256"], sha256(dest.read_bytes()).hexdigest())
        obj = json.loads(pkg.read_bytes())
        self.assertEqual(dest.read_text(), obj["c99"])
        self.assertIn("axiom0_deep_part_1", obj["c99"])
        main = self.root / "main.c"
        main.write_text('#include "deep.c"\nint main(void) { return deep(0) != 509ULL || '
                        'deep(UINT64_MAX - 1ULL) != UINT64_MAX; }\n')
        exe = self.root / "deep"
        execute([os.environ.get("CC", "cc"), "-std=c99", "-Wall", "-Wextra", "-Werror",
                 main, "-o", exe], self.root)
        execute([exe], self.root)

        # The producer also counts the annotation and lambda. Extend the
        # innermost helper independently to reach exactly 512 witness levels.
        leaf = "//| v0\n"
        inner = "return axiom0_deep_succ(x_0);"
        extra = "return axiom0_deep_succ(axiom0_deep_succ(axiom0_deep_succ(x_0)));"
        c = obj["c99"].replace(leaf, leaf + "//| S\n" * 2, 1).replace(inner, extra, 1)
        exact = dict(obj, source=source(511), c99=c, delta=[0, 511, 511])
        pkg.write_bytes(canonical(exact))
        execute([*self.verify, pkg, *expect, "--delta", "0", "511", "511"], self.root)
        self.reject(canonical(dict(exact, source=source(512))), "source nesting limit exceeded")
        overflow = c.replace(leaf, leaf + "//| S\n", 1)
        self.reject(canonical(dict(exact, c99=overflow)), "witness too deep")
        tampered = c.replace(extra, inner, 1)
        self.reject(canonical(dict(exact, c99=tampered)), "source and residual program disagree")

    def test_deep_branch_captures_and_postfix_stack(self):
        # A right-nested conditional holds two operands per pending branch.
        code = ("let choose : fn :^1 (x : Nat) -> fn (b : Bool) -> Nat = "
                "fn :^1 x -> fn b -> " + "if b then x else " * 508 + "x;\n")
        pkg = self.root / "choose.axp"
        execute([*COMPILER, "--certify", "choose", "-", pkg], data=code.encode())
        obj = json.loads(pkg.read_bytes())
        call = "axiom0_choose_part_0(x_0, x_1)"
        self.assertIn(call, obj["c99"])
        changed = obj["c99"].replace(call, "axiom0_choose_part_0(x_1, x_0)", 1)
        self.reject(canonical(dict(obj, c99=changed)), "source and residual program disagree")
        overflow = "// AXIOM-0 usage-v1\n" + "//| v0\n" * 1024
        self.reject(canonical(dict(obj, c99=overflow)), "witness stack too large")

    def test_stdin_determinism(self):
        path = self.root / "again.axp"
        execute([*COMPILER, "--certify", "advance_block", "-", path, *DELTA], data=self.ax.read_bytes())
        self.assertEqual(path.read_bytes(), self.package)

    def test_wrong_bound_or_unsupported_source_never_published(self):
        rejected = self.root / "not-issued.axp"
        for text, args, reason in [
            (self.ax.read_bytes(), ["--delta", "0", "1", "1"], "cannot prove"),
            (self.ax.read_bytes(), ["--delta", "1", "0", "2"], "Nat input"),
            ((AUDIO / "project.ax").read_bytes(), [], "after erasure"),
            (b"Z", [], "linear input"),
            (b"let next : fn :^1 (n : Nat) -> Nat = fn :^1 n -> "
             b"((n, Z) : sigma :^1 (i : Nat) * Nat).1;", [], "unsupported source character"),
        ]:
            with self.subTest(reason=reason):
                execute([*COMPILER, "--certify", "advance_block", "-", rejected, *args],
                        data=text, reason=reason)
                self.assertFalse(rejected.exists())

    def test_modified_data_and_stronger_claim_rejected_by_lean(self):
        variants = [
            (dict(self.obj, source=self.obj["source"].replace("else S(cursor)", "else cursor")),
             "source and residual program disagree"),
            (dict(self.obj, c99=self.obj["c99"].replace("n + 1ULL", "n + 2ULL")),
             "source and residual program disagree"),
            (dict(self.obj, c99=self.obj["c99"].replace("//| v0", "//| v99", 1)),
             "source and residual program disagree"),
            (dict(self.obj, delta=[0, 2, 2]), "cannot prove"),
        ]
        for obj, reason in variants:
            self.reject(canonical(obj), reason)

    def reject(self, blob, reason, *pins, env=None):
        path = self.root / "variant.axp"
        path.write_bytes(blob)
        dest = self.root / "must-not-exist.c"
        execute([*self.verify, path, *pins, "--emit-c", dest], self.root, reason=reason, env=env)
        self.assertFalse(dest.exists())

    def test_strict_envelope_and_no_downgrade(self):
        self.reject(self.package + b" ", "noncanonical")
        self.reject(b'{"delta":null,' + self.package[1:], "duplicate")
        self.reject(canonical(dict(self.obj, status="verified")), "unknown package")
        self.reject(canonical(dict(self.obj, format="future")), "unknown package")
        self.reject(canonical(dict(self.obj, delta=[False, 1, 2])), "unsigned")
        self.reject(canonical(dict(self.obj, delta=[0, 2, 1])), "lower bound")
        self.reject(canonical(dict(self.obj, signature="main 1Nat Bool -> Nat")), "reserved C99")
        self.reject(canonical(dict(self.obj, delta=None)), "delta mismatch", *DELTA)
        self.reject(self.package, "source mismatch", "--source", AUDIO / "fold.ax")
        self.reject(self.package, "signature mismatch", "--expect", "other 1Nat Bool -> Nat")
        self.reject(self.package, "digest mismatch", "--sha256", "0" * 64)

    def test_no_overwrites(self):
        original = self.verifier.read_bytes()
        execute([*COMPILER, "--export-verifier", self.verifier], reason="exists")
        self.assertEqual(original, self.verifier.read_bytes())
        execute([*COMPILER, "--certify", "other", self.ax, self.output], reason="already exists")
        execute([*self.verify, self.output, "--emit-c", self.output], self.root, reason="exists")
        self.assertEqual(self.package, self.output.read_bytes())

    def test_incomplete_lean_report_is_not_success(self):
        fake = self.root / "lean"
        fake.write_text("#!/bin/sh\necho 'PASS translation usage bytes delta'\n")
        fake.chmod(0o700)
        self.reject(self.package, "unexpected proof transcript", env=dict(os.environ, PATH=str(self.root)))

    def test_recipient_only_needs_one_lean_installation(self):
        prefix = Path(execute(["lean", "--print-prefix"]).decode().strip())
        env = dict(os.environ, PATH=str(prefix / "bin"), ELAN_HOME=str(self.root / "no-elan"))
        env.pop("ELAN_TOOLCHAIN", None)
        report = json.loads(execute([*self.verify, self.output, "--json"], self.root, env=env))
        self.assertEqual(report["status"], "verified")

    def test_forbidden_axiom_report_never_releases_c(self):
        names = runpy.run_path(str(HERE / "driver.py"))["THEOREMS"]
        strict = "".join(f"'{name}' depends on axioms: [propext]\n" for name in names)
        with tempfile.TemporaryDirectory() as folder:
            fake = Path(folder) / "lean"
            for axiom in ["Classical.choice", "sorryAx"]:
                altered = strict.replace("[propext]", f"[propext, {axiom}]", 1)
                fake.write_text("#!/bin/sh\n/bin/cat <<'END'\n" + altered +
                                "PASS translation usage bytes delta\nEND\n")
                fake.chmod(0o700)
                self.reject(self.package, "unexpected axiom report", env=dict(os.environ, PATH=folder))

    def assert_replay_rejects(self, model, diagnostic):
        with tempfile.TemporaryDirectory() as folder:
            probe = Path(folder) / "Forbidden.lean"
            probe.write_bytes(model)
            run = subprocess.run(["lean", "-j1", "-DElab.async=false", probe.name],
                                 cwd=folder, capture_output=True, timeout=600)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn(diagnostic, run.stdout + run.stderr)

    def test_kernel_replay_rejects_hidden_choice(self):
        # The real Lean process must follow the opaque dependency.
        model = runpy.run_path(str(self.verifier))["MODEL"]
        self.assert_replay_rejects(model + b"""
opaque indirect : True := Classical.choice (Nonempty.intro True.intro)
theorem forbidden : True := indirect
run_cmd ProofReplay.check [``forbidden]
""", b"forbidden proof axiom Classical.choice")

    def test_kernel_rechecks_the_replacement_type(self):
        # The modified metaprogram elaborates, but the replayed body cannot
        # inhabit the original declaration type in the fresh environment.
        model = runpy.run_path(str(self.verifier))["MODEL"]
        body = b"mkConst ``ProofReplay.fixF (orig.levelParams.map Level.param)"
        self.assertEqual(model.count(body), 1)
        self.assert_replay_rejects(model.replace(body, b"mkConst ``True"),
                                   b"while replaying declaration 'WellFounded.fixF'")

    def test_fold_invariant_and_erased_parameter_numbering(self):
        repeat = self.root / "repeat.axp"
        execute([*COMPILER, "--certify", "repeat_step", AUDIO / "fold.ax", repeat,
                 "--delta", "0", "0", str(2**64 - 1)])
        report = json.loads(execute([*self.verify, repeat, "--json"], self.root))
        self.assertEqual(report["signature"], "repeat_step 1Nat Nat Bool -> Nat")
        plus = self.root / "plus.axp"
        text = (b"let step : fn :^0 (ignored : Nat) -> fn (b : Bool) -> fn :^1 (n : Nat) -> Nat = "
                b"fn :^0 ignored -> fn b -> fn :^1 n -> if b then n else S(n);")
        execute([*COMPILER, "--certify", "plus", "-", plus, "--delta", "1", "0", "1"], data=text)
        self.assertEqual(json.loads(plus.read_bytes())["signature"], "plus Bool 1Nat -> Nat")

    def test_no_delta_for_boolean_program(self):
        parity = self.root / "parity.axp"
        execute([*COMPILER, "--certify", "parity", AUDIO / "parity.ax", parity])
        report = json.loads(execute([*self.verify, parity, "--json"], self.root))
        self.assertIsNone(report["delta"])
        self.assertNotIn("saturating_delta", report["guarantees"])


if __name__ == "__main__":
    unittest.main(verbosity=2)
