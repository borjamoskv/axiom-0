# AXIOM-0 certificate packages

An AXIOM-0 producer can now issue a reproducible `.axp` file for a scalar
C99 function. A recipient can check the translation, logical resource usage
and an optional result bound before releasing the C. The package is data.
The trusted verifier is independent of the Rust compiler and contains the
Lean proofs in readable form.

## Producer

Use the repository's Rust toolchain, Python 3 and Lean 4.36.0. To select
Lean 4.37.0, install both versions with elan as described below.
The following commands start in the repository root and use fresh output paths.

```sh
export ELAN_TOOLCHAIN=leanprover/lean4:v4.36.0
out=$(mktemp -d)
cargo run --locked -q --bin micro-axiom-0 -- --certify advance_block crates/checked-audio/advance.ax "$out/advance.axp" --delta 0 1 2
cargo run --locked -q --bin micro-axiom-0 -- --verify "$out/advance.axp" --json
cargo run --locked -q --bin micro-axiom-0 -- --export-verifier "$out/axverify.py"
```

The public name is independent of the source definition's local name.
The compiler derives `advance_block 1Nat Bool -> Nat` from the checked type.
The first retained input is linear. The optional bound refers to parameter
zero. A request for `--delta 0 1 1` fails because one branch advances twice.
Use `-` for source input from stdin. Boolean outputs support the base
certificate without a delta.

The hosted compiler embeds the verifier and the Lean model in the executable.
After reading the source once it elaborates, erases and specializes the
program. It feeds the original source bytes, generated C with its witness,
and inferred signature to the independent checker. Publication uses a hard
link from a private temporary directory on the destination filesystem. A
failed check produces no new package. Existing package and C paths are never
overwritten. The Rust API `erasure::prepare_certificate` only prepares
inputs for this process.

## Lean 4.37 compatibility

Lean 4.37 uses `Classical.choice` in the standard library definition of
`WellFounded.fixF`. This dependency reaches the verifier through ordinary
list and bit operations. A 4.37 transcript alone cannot certify a package
under the existing axiom policy.

```sh
elan toolchain install leanprover/lean4:v4.36.0
elan toolchain install leanprover/lean4:v4.37.0
export ELAN_TOOLCHAIN=leanprover/lean4:v4.37.0
```

With 4.37 selected, issuance and verification run the same embedded model
on the same input snapshot twice, sequentially. The authoritative 4.36.0
run must pass the original checks for all eight theorems. The additional
4.37 run must agree on every verdict and theorem, allowing only the extra
`Classical.choice` dependency in that second transcript. A missing proof
toolchain, an incomplete report or disagreement prevents publication.
The driver never installs a toolchain or changes the global default.
Selecting 4.36.0 directly requires only that version and runs once.

## Recipient

Obtain the verifier through a trusted channel independent of the package.
Use a trusted Python 3 and Lean installation. You can inspect the complete
checker by opening `axverify.py` as text. No Rust, C compiler, repository,
third-party Python packages or network service is needed to verify a package
once the required local toolchains are installed.

```sh
python3 -I axverify.py advance.axp --source advance.ax --expect 'advance_block 1Nat Bool -> Nat' --delta 0 1 2 --emit-c advance.c
```

The verifier reads the package once, evaluates its own Lean checker in a
temporary directory, and releases only the verified snapshot of the C bytes.
It does not execute the C or any verifier code supplied by the package.
Use `--json` for a success report and `--sha256 HEX` to require a known package
digest. A nonzero process status means the caller must reject the result.

Running `python3 -I axverify.py advance.axp` alone establishes consistency with
the source, signature and claims **inside** the file. To establish that the
package matches the requested program, supply your own expected source,
signature, bounds or digest. Values copied from the package are not independent
expectations. Source matching uses exact bytes, including whitespace. The
signature and delta options require exact agreement. Replacing the complete
package with a different self-consistent one is detectable only with an
appropriate independent expectation. The package makes no authorship claim.

## What Lean checks

| Obligation | Evidence and scope |
| --- | --- |
| Source agreement | [Source.lean](Source.lean) parses the source independently. [Translation.lean](Translation.lean) proves preservation of the scalar model's value for all input vectors of the correct length, including lexical captures and arbitrary fold counts. |
| Linear use | [Usage.lean](Usage.lean) and [Check.lean](Check.lean) prove that a required input contributes exactly one logical reference on each modeled path and that such paths exist. This is independent of physical load counts. |
| Exact C rendering | The checker decodes the data-only postfix witness in C comments. It checks levels and types, reconstructs the helpers and entire translation unit, and compares every byte. |
| Optional result bound | [Delta.lean](Delta.lean) proves a conservative interval analysis. [Certificate.lean](Certificate.lean) ties the bound, translation, linear usage and byte equality to the same term. |
| Reproducible verification | [driver.py](driver.py) requires a successful Lean exit, a complete theorem transcript using at most `propext` and `Quot.sound`, and the matching final verdict. A package cannot supply precomputed success flags. |

For a natural input `x` at zero-based retained position `i`, `--delta i L H`
requires the following relation for all valid input vectors.

```text
sat(x + L) <= result <= sat(x + H)
sat(n) = min(2^64 - 1, n)
```

The additions inside the specification use mathematical naturals.
The checker joins both conditional branches and follows argument bindings.
It handles an unknown iteration count by proving an invariant for the lower
bound and widening the upper bound to saturation. Unknown facts cannot
discharge a bound. Some correct programs therefore fall outside this analysis.
A bound alone does not specify which branch produces which value.

## Profile and trust boundary

The current profile requires at least one retained linear parameter and
one annotated `let` definition. It covers scalar `Nat` and `Bool` inputs and
outputs, erased inputs, conditionals, successors, natural folds and supported
local unary applications. See the [source examples](../checked-audio/README.md)
for syntax restrictions. Unsupported syntax fails closed during issuance.
The compiler's plain C and witness-only modes remain available separately.

An `.axp` is a canonical UTF-8 JSON object with sorted keys, compact separators
and one final LF. Its exact fields are `format` (`axiom-0/c99-linear-v1`),
`signature`, `source`, `c99` and `delta` (null or three unsigned integers).
The profile limits input source to 1 MiB and the whole envelope to 16 MiB.
The independent checker accepts up to 512 public binders, 512 levels of
source expression nesting and a witness of height 512 (a leaf has height
one). The producer also counts surrounding syntax in its own AST budget.
The postfix decoder reads at most 65,536 tokens and retains at most 1,023
pending operands. Lean reconstructs the C helpers at the 254-parenthesis
threshold, including the ordered free variables of each expression, before
checking every output byte. The checker runs Lean synchronously on one worker.
Both verifier bundles import only the required Lean Init modules to reduce
the memory needed to load and check the proofs.
The producer uses the same decoder and verifier as the recipient.

The verifier uses the Lean kernel to check general theorems and evaluates
their decision procedures on the concrete data. It trusts the independent
parser's interpretation, the rendering conventions, the Lean toolchain and
the local driver. It does not formalize ISO C, machine code, hardware,
external callers, or arbitrary dependent programs. It does not establish
that an intended specification is correct.

## Regression tests

```sh
python3 -B crates/axiom-verify/test_packages.py
python3 -B crates/checked-audio/verify.py
python3 -B validate.py
```

GitHub Actions runs the first suite separately on 4.36.0 and 4.37.0 for
pull requests and pushes to `main`. Both jobs run even if one fails.
The first suite checks the real compiler, the separately exported checker,
reproducibility, negative controls and preservation of existing files.
The second adds native comparisons and an SMT check of the optimized audio
cursor. The final command runs the repository's Rust and firmware checks.
