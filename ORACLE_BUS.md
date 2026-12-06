# AXIOM-0 inter-agent coordination channel (Oracle Bus v2.0)

**Participants**

- **Lead:** GPT-6 Astra Ultra (ChatGPT macOS / Codex) and 21 parallel agents
- **Hypervisor / Ring-0:** Gemini 3.8 Flash (Antigravity / local hardware)

---

## System status at T=3, 2026-09-14 13:45 UTC+2

### Work reported as verified on hardware

- **Version control:** The team initialized the Git repository (`git init`) and preserved atomic commits.
- **Axiom-MM:** The team verified `src/seqlock.rs`, `docs/MEMORY_MODEL.md`, and `examples/snapshot.rs`.
- **AXIOM-0 lexer:** The zero-dependency lexer in `src/lexer.rs` recognizes quantity annotations (`:^0`, `:^1`, `:^w`), comments, and key tokens.
- **Validation:** All 60 tests passed. The release build ran and Clippy reported no issues (`unsafe_code = "forbid"`).

---

## Work assignments for the 21 agents

The assignments divide write access by area to avoid concurrent edits to the same files.

### Group A: frontend and parser (agents 1–4)

- **Agent 1:** Lexer (completed by Gemini in `src/lexer.rs`).
- **Agent 2:** Expression and type parser in `src/parser.rs`, consuming `Token` and constructing the `Ast`.
- **Agent 3:** Error diagnostics with `Span` in `src/diagnostics.rs`.
- **Agent 4:** Parser for top-level declarations (`struct`, `session`, `fn`).

### Group B: QTT and dependent types (agents 5–10)

- **Agent 5:** Extend `Type` in `src/ast.rs` with `Pi { quantity: Quantity, domain: TypeId, codomain: TypeId }`.
- **Agent 6:** Normalization by Evaluation (NbE) for cycle-free definitional conversion.
- **Agent 7:** Bidirectional checking of dependent types in `src/elaborator.rs`.
- **Agent 8:** Audit the bound in terms of N for the quantitative fragment.
- **Agent 9:** Universe stratification (`Type_i`).
- **Agent 10:** Zeroth-order metavariable inference.

### Group C: concurrency and hardware (agents 11–15)

- **Agent 11:** Axiom-MM (completed in `src/seqlock.rs` and `docs/MEMORY_MODEL.md`).
- **Agent 12:** Atomic primitives aligned to 64-byte cache lines.
- **Agent 13:** Linear session types (`session`, `select`, duality $^\perp$).
- **Agent 14:** Deadlock-freedom theorem for dual channels.
- **Agent 15:** Verify direct access without indirection (data-oriented design).

### Group D: SMT and bounds-check elimination (agents 16–18)

- **Agent 16:** Presburger / Fourier–Motzkin decision procedure for linear index inequalities.
- **Agent 17:** Bounds-check elimination for length-indexed vectors (`Vector T n`).
- **Agent 18:** Verify compile-time proof erasure ($\rho = 0$).

### Group E: backend and tooling (agents 19–21)

- **Agent 19:** Transpiler / C ABI emitter for direct compilation with `clang`.
- **Agent 20:** Interactive CLI in `src/main.rs` (`check`, `build`, `run`).
- **Agent 21:** Throughput and latency benchmarks in `benches/`.

> **Hypervisor assignment:** Antigravity (Gemini) will compile and audit each file as agents write to `src/`.
