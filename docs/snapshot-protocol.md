# Snapshot protocol coherence

On a successful read, [`SeqlockCell`](../src/seqlock.rs) returns the `N` words
of one published version. The initial version is `0`. This note explains the
coherence argument and the scope of the executable model. The [general
contract](MEMORY_MODEL.md) covers the API and the other tests.

The cell uses native atomics of a single scalar type supported by the sealed
`AtomicValue` trait. Each write replaces the entire array. Initialization must
precede safe publication to other threads. Private fields prevent callers from
changing words or versions outside the protocol.

## Sequence of operations

| Step | Operation and ordering |
|---|---|
| Reader starts | Load `before` with Acquire. Discard the attempt if it is odd. |
| Reader copies payload | Load each word with Acquire. |
| Reader validates | Load `after` with Acquire. Accept only if `before == after`. |
| Writer acquires | Load an even `v`, check `v + 2` for overflow, then issue a strong CAS `v → v + 1` with AcqRel on success and Acquire on failure. |
| Writer replaces payload | Store each word with Release. |
| Writer publishes | Store `v + 2` with Release. |

A successful CAS reads the counter's immediately preceding modification. Two
writers therefore cannot acquire the same even value. The next writer acquires
the previous publication, which also orders the writers' payload stores.
[C++20 N4861, `atomics.order` §10](https://timsong-cpp.github.io/cppwp/n4861/atomics.order#10).

The writer checks the addition **before** the CAS. At `usize::MAX - 1`, it
returns `VersionExhausted` without acquiring the cell or changing its payload.
The counter never reuses a value, so two equal counter reads identify the same
publication without ambiguity from wraparound. A failed CAS returns `Contended`
without any payload stores by that call.

## Why an accepted read is coherent

This is an argument about the implementation. It has not been mechanized. Rust
documents its atomics using the C++20 rules with the adaptations described in
the [Rust atomic memory model](https://doc.rust-lang.org/std/sync/atomic/index.html#memory-model-for-atomic-accesses).

Let `C_k` publish the even counter `2k`, `B_k` be the CAS that starts that
write, and `D_k[i]` its store to word `i`. The reader executes `A` (initial
counter load), `L_i` (word loads), and `Z` (final counter load). Suppose it
accepts with `A = Z = 2k`.

A Release store synchronizes with an Acquire load that reads from it.
[C++20 N4861, `atomics.order` §2](https://timsong-cpp.github.io/cppwp/n4861/atomics.order#2).
Write-read coherence prevents a load from reading a modification earlier in
modification order than a store that *happens-before* the load.
[C++20 N4861, `intro.races` §18](https://timsong-cpp.github.io/cppwp/n4861/intro.races#18).
Together these rules establish two bounds:

1. **No word predates version `k`.** `D_k[i]` precedes `C_k`. The reader's
   `A` acquires `C_k` and precedes `L_i`. Thus `D_k[i]` happens-before
   `L_i`, which reads that store or a later one. For `k = 0`, safe
   initialization establishes the bound.
2. **No word comes from a version later than `k`.** If `L_i` read from
   `D_j[i]` with `j > k`, it would acquire that Release store. Since `B_j`
   precedes `D_j[i]` and `L_i` precedes `Z`, `B_j` would happen-before
   `Z`. Then `Z` could not read `C_k`, which precedes `B_j` in the
   counter's modification order. The attempt could not be accepted.

All accepted words therefore belong to `k`. The upper bound requires
Release/Acquire **on each word**. Applying these orderings only to the counter
would invalidate the argument. Distinct versions may contain equal numeric values.

## Budget, progress, and freshness

`try_read(B)` performs at most `B × (N + 2)` atomic loads and uses O(N)
temporary storage. `B = 0` returns an error without any loads. `N = 0` permits
an empty payload. `Snapshot.attempts` records the number of attempts used. A
write performs one load and at most one CAS, `N` payload stores, and one publication.

These bounds count program operations. A writer suspended while the counter is
odd can exhaust every reader attempt and cause contention for other writers.
Success, fairness, and maximum latency are not guaranteed. Available Rust
atomics are *lock-free*. Their operations have no general *wait-free* guarantee.
[Rust atomic portability](https://doc.rust-lang.org/std/sync/atomic/index.html#portability).

An accepted read can be stale. `N` counts words and `B` counts attempts.
Neither bounds the age of the snapshot or its distance from the latest version.
The API provides no real-time freshness guarantee.

## What the finite model checks

[`tests/seqlock_model.rs`](../tests/seqlock_model.rs) fixes two successful,
serialized writers, two words written in the same order, and one reader with a
single attempt that starts at an even counter. It enumerates
`3 × 3 × 3 × 5 = 135` combinations of read sources, including old modifications.
Generation tags in the words make mixed versions observable.

The model constructs *happens-before*, rejects cycles and reads from writes
that follow the load in that relation, checks four per-object coherence rules,
and checks the immediate predecessor of the CAS. Its assertions require every
permitted, accepted observation to match its version. They also allow coherent
stale versions and rejected mixed reads. As a negative control, Relaxed payload
ordering permits `before = after = 0` with word generations `[0, 1]`.

The model neither imports nor executes the implementation. Changing the
implementation's atomic orderings could leave these tests passing. The model
does not explore arbitrary histories, all Rust/C++20 behaviors, scheduling,
progress, freshness, overflow, or instruction generation. The finite check and
the argument give bounded evidence for this protocol. Formal validation of
Axiom-MM or of the full language semantics is outside their scope.
