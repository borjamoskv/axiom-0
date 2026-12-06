# AXIOM-0 QTT kernel handoff

## Objective

Implement, debug, and validate a Quantitative Type Theory (QTT) kernel with Normalization by Evaluation (NbE), simplified higher-order pattern unification (HOPU), and implicit arguments. The core supports `no_std` and has no external Cargo dependencies.

## Work completed at handoff

- **QTT evaluation:** The NbE engine supports static and runtime evaluation, dependent function and pair types (Pi and Sigma), and bounded universe levels (`Type`).
- **Quantities:** The checker tracks variable usage with the semiring $0$, $1$, $\omega$ for erased, linear, and unrestricted variables.
- **Concurrency:** `TurbineEngine` publishes elaboration snapshots through a custom seqlock. Readers can inspect them without taking a type-checker lock. See the [progress guarantees](docs/NO_STD.md#progress-and-wait-free-scope).
- **Unification and implicit arguments:** Implicit function applications introduce metavariables (`Expr::Hole` / `Value::Meta`).
- **Parser:** Changing `if { }` to `if ... then ... else ...` removed the ambiguity with implicit application.

## State recorded at handoff

- **Build:** `cargo check` and `cargo build` completed without warnings.
- **Tests:** The handoff recorded 83/83 tests passing with `cargo test`. It also cited the stress workloads (`stress_10k_rigorous.rs`, `stress_popperian_10k.rs`) and parametric uniqueness checks (`implicits.rs`).
- **Repository:** The handoff reported that the working tree was synchronized with GitHub's `origin/main` and recorded no outstanding technical debt.

## Implementation notes

1. **Preserve plicity.** The explicit/implicit distinction must survive in both syntax (`Expr::Pi`, `Expr::Lambda`, `Expr::App`) and semantic values (`Value::Pi`, `Value::Lam`, `Neutral::App`). Losing it in the elaborator breaks hole instantiation.
2. **Elaborate implicit applications.** In `Expr::App`, when the elaborated function type exposes a `Value::Pi(Implicit)`, insert as many holes as its signature requires before processing the explicit argument (`while let Value::Pi(Implicit...) = f_elab.ty`).
3. **Disambiguate the grammar.** Using braces for both implicit arguments and conditional branches makes the choice ambiguous for a recursive-descent parser. The `if cond then conseq else alt` syntax allows the parser to distinguish them in constant time.
4. **Edit the AST structurally.** Past regex-based changes to the AST accidentally removed code. Use AST-to-AST transformations or validate complete replacements.

## Suggested next steps at handoff

```bash
cd /Users/borjafernandezangulo/Downloads/AXIOM-0
cargo test
# Suggested next task: inductive types (W-types)
# In src/ast.rs, add Expr::Data and Expr::Constructor.
```
