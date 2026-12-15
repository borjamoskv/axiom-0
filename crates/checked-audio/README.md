# A checked cursor for audio blocks

A receiver has saved PCM blocks back to back. If a packet was lost, playing the
file as received shifts every later block earlier. Given a gap map,
`align.py` inserts one silent block for each indicated loss and preserves the
received samples. It cannot infer missing flags or reconstruct lost sound.

The AXIOM-0 part is [advance.ax](advance.ax). A linear cursor advances once
for the current block and once more if the preceding block was lost. This
example separates two questions. Does every path use the cursor exactly once?
Does the arithmetic put each block in its intended slot? A function can pass
the first check and still add the wrong amount.

## Deliver a proof-carrying C99 program

The [compiler certification guide](../axiom-verify/README.md) describes the
general package format. Here the producer can require a saturating advance
of one or two steps and export the independently reusable checker.

```sh
out=$(mktemp -d)
cargo run --locked -q --bin micro-axiom-0 -- --certify advance_block advance.ax "$out/advance.axp" --delta 0 1 2
cargo run --locked -q --bin micro-axiom-0 -- --export-verifier "$out/axverify.py"
python3 -I "$out/axverify.py" "$out/advance.axp" --source advance.ax --expect 'advance_block 1Nat Bool -> Nat' --delta 0 1 2 --emit-c "$out/advance.c"
```

## Run it

From this directory, with Python 3, a C99 compiler and the repository's Rust
toolchain installed, run the following commands. Set `CC` to a compiler
executable if needed.

```sh
cargo run --locked -q --bin micro-axiom-0 -- --emit-c advance_block < advance.ax
python3 -B align.py received.wav gaps.txt aligned.wav --frames 480
```

Use a new output path on a filesystem that supports hard links. Input must be
nonempty mono or stereo PCM16 WAV. The example uses 480 sample frames per
block, or 10 ms at 48 kHz. Only the last received block can be short. Provide
one ASCII flag per received block, ignoring whitespace. A `0` means continuous
audio. A `1` means exactly one complete block is missing immediately before
that block. For example, `010` yields block A, silence, block B, block C.
Consecutive missing blocks and a loss after the final block cannot be described.

The script uses the exported function through [timeline.c](timeline.c).
Inside a standalone demo it compiles the bundled `advance_block.c` if present.
In this checkout it normally generates fresh C. The verification and comparison
commands below always regenerate the export from source.

## Check a delivered C file independently

The optional `--emit-c-with-witness` mode prepends a data-only description
of the specialized expression as C comments. The consumer supplies their
own function name, ABI and linear inputs. Only the producer needs Rust.
Run these commands from this directory using a new temporary directory.

```sh
out=$(mktemp -d)
cargo run --locked -q --bin micro-axiom-0 -- --emit-c-with-witness advance_block < advance.ax > "$out/advance.c"
cargo run --locked -q --bin micro-axiom-0 -- --emit-c-with-witness repeat_step < fold.ax > "$out/fold.c"
ELAN_TOOLCHAIN=leanprover/lean4:v4.37.0 python3 -B check_export.py --source \
  advance.ax "$out/advance.c" 'advance_block 1Nat Bool -> Nat' \
  fold.ax "$out/fold.c" 'repeat_step 1Nat Nat Bool -> Nat'
```

In the signature, `1Nat` and `1Bool` require exactly one logical use.
Unprefixed arguments are unrestricted. Specify at least one linear input.
Positions refer to retained C parameters, excluding erased source binders.
The checker prints one numbered outcome per input and exits nonzero on any
failure. Keep the checker and contract under the consumer's control.
Use a trusted copy of the original source for each comparison. The checker
does not execute the C or insert any of its inputs into Lean code.

### What the source check adds

The signature alone allows an implementation to advance three slots on a
gap. It uses the cursor once. With `--source`, the checker independently parses
the requested AXIOM-0 definition and requires the same residual expression to
pass both the translation and C checks. Changing two steps to three now fails,
even if the producer regenerates the entire file and its usage witness.

For consumers who only have the C file, the original usage check remains
available. Omit `--source` and the source path from each triple. This checks
the usage policy and rendered bytes alone. A failed source check never falls
back to this mode.

### Supported AXIOM-0 source

The source checker accepts a conservative subset of the Rust compiler's
language. See [advance.ax](advance.ax), [fold.ax](fold.ax) and
[parity.ax](parity.ax) for higher-order, numeric and Boolean examples.

- Use one annotated `let` ending in a semicolon. The export name comes from
  the consumer contract. Public lambda names must be distinct. Renaming a
  binder consistently or changing whitespace and line comments is allowed.
- Use `Nat` and `Bool` parameters and results, `Z`, `S(...)`, `True`, `False`,
  variables, conditionals and `ind` with a constant scalar motive. An erased
  input occupies no C parameter and cannot be read. Quantities in the source
  header must agree with the supplied signature.
- Local annotated unary applications can take scalars or a known unary
  function. Nested calls in argument position require parentheses. The
  validator resolves captured variables at the definition site and binds
  parameters at the call site. Unknown syntax and unsupported types fail.
- Tokens are ASCII. Line comments may contain UTF-8. Identifiers start with
  a letter. The front end accepts up to 1 MiB of input, 65,536 tokens, 128
  top-level binders and 128 expression levels. It checks structure without
  executing a loop for the supplied iteration count.

The validation is semantic for the named scalar model. It does not establish
source authorship or check whether the intended business rule was correct.
Two textually different programs may have the same residual representation.

The checker decodes the postfix witness, validates levels and scalar types,
recomputes use counts and independently reconstructs the complete C file.
Changing a helper, loop bound, witness, header or even line ending breaks
the byte comparison. A new witness and C file can still implement the wrong
arithmetic while satisfying the usage contract. The two audio exports have
additional functional specifications in [Audio.lean](Audio.lean).

The first line is `// AXIOM-0 usage-v1`. Each subsequent `//| ` line contains
one token. The leaves are `vN` for runtime level N, `nN` for an unsigned
literal, `T`, `F`, `U` and `E` for true, false, unit and erased values.
The operators are `S` (successor), `I` (test, then, else), `A` (argument,
body) and `R` (base, target, step). A step introduces index and accumulator
levels in that order. The Rust API is `erasure::compile_c99_with_witness`.

## Reproduce the checks

These optional checks are separate from the repository's standard validation.
The tested setup used Rust 1.97.1, Python 3.14, Lean 4.36.0, Apple Clang 21
on arm64 and Z3 4.16.0. No Python packages are needed.

```sh
ELAN_TOOLCHAIN=leanprover/lean4:v4.37.0 python3 -B verify.py
python3 -B compare.py
```

| Check | What it establishes |
| --- | --- |
| [Usage.lean](../axiom-verify/Usage.lean) | For every trace admitted by the model, an accepted linear input contributes exactly one reference and an erased input contributes zero. The induction includes substitution, branching and arbitrarily many fold steps. |
| [rules.rs](rules.rs) | Lean checks the actual Rust results for every input to four binary operations and the three-argument fold rule, covering 63 entries. |
| [Timeline.lean](Timeline.lean) | For any flag list, the reference cursor equals the initial cursor plus received blocks and indicated losses, clamped to the limit. The result holds for every prefix, including the empty one. |
| [Check.lean](../axiom-verify/Check.lean) | Acceptance implies byte equality with the independent rendering. For each required input, at least one modeled trace exists and every such trace has exactly one logical reference. |
| [Source.lean](../axiom-verify/Source.lean) and [Translation.lean](../axiom-verify/Translation.lean) | An independently parsed named expression is checked against the delivered residual term. Lean proves equality of their modeled values for every argument vector of the right length, including lexical captures and arbitrarily many fold iterations. |
| [Audio.lean](Audio.lean) | In the scalar model, one step matches the timeline rule. Repeating the same gap flag a given number of times yields the clamped sum for any count. The check compares both proof terms' rendered bytes to fresh Rust exports. |
| [Parity.lean](Parity.lean) | Flipping a Boolean an even number of times yields the initial value. An odd count yields its negation. |
| [sequence.c](sequence.c) | Compares the compiled fold, repeated compiled calls and a handwritten formula in 16,640 cases including saturation and zero iterations. Also tests 8,192 Boolean results. |
| [verify.py](verify.py) | Clang optimizes the export at `-O2`. A small translator asks Z3 for a disagreement with a 65-bit sum clamped to 64 bits or a violation of the supported range annotations. The expected answer is `unsat` over all cursor and flag values. The mutation that advances three positions on a gap must yield `sat`. |
| Negative examples | Discarding state, reusing it, and losing it through a projection must fail with a diagnostic and empty C output. |
| PCM checks | Whole sample payloads, slot order, partial final blocks, bad maps and existing destinations are checked in mono and stereo. |

The Lean proofs concern the trace and scalar models. The checks bind the
rendered files to those models. The source check is per translation. It
assumes the independent parser expresses the intended source semantics and
trusts Lean execution and the C rendering conventions. General dependent
types, general C semantics, compiler optimizations and external callers
remain outside the proof. The SMT check
covers only this optimized function's straight-line arithmetic. It trusts the
translator and solver, assumes valid ABI values and does not model arbitrary
LLVM metadata, machine code or WAV I/O. Other compiler versions may emit
unsupported instructions or signatures, which the translator rejects.

The native comparison uses a handwritten saturating reference in a separate
translation unit. It checks 262,144 cases, then measures process CPU time per
call including the loop. Each sample chains 8,388,608 calls with fixed flags.
A warm-up pair precedes 12 alternating pairs. Results cover the local cursor
operation only. Audio throughput and real-time scheduling are unmeasured.

## Compiler boundary

The public Rust entry point is `micro_axiom_0::erasure::compile_c99`. One
closed definition can expose `Nat` as saturating `uint64_t` and `Bool` as
`bool`. Known functions and pairs can be specialized internally. A second
usage check runs on the specialized term for retained export parameters.
It counts logical references along a path. Compiler optimizations and
external callers remain outside that guarantee. Higher-order values cannot
cross this C interface. Specialization rejects work beyond 65,536 visits or
128 levels of traversal.
