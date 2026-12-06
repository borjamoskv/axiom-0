# Path A: atomic snapshots with bounded attempts

The implementation in `src/seqlock.rs` is an experimental Axiom-MM component.
Its contract covers the snapshot cell. The full language memory model has a broader scope.

## Contract

```rust
SeqlockCell<T, const N: usize>::new(value: [T; N])
cell.try_read(attempts: usize) -> Result<Snapshot<T, N>, ReadError>
cell.try_write(value: [T; N]) -> Result<usize, WriteError>
```

A sealed trait restricts `T` to scalars with native atomics on the target:
`bool`, 8-, 16-, 32-, and 64-bit integers, and `isize/usize`. The payload
`[T; N]` contains `N` words. Callers must explicitly convert other structures
to words outside the cell. The protocol uses no memory reinterpretation,
pointers reconstructed from integers, or callbacks.

A successful snapshot contains the entire payload of the reported version.
It may be stale. The contract imposes no maximum age or version lag.
`attempts` bounds the number of read attempts, independently of memory ordering.
A failed write leaves the payload untouched by that call. Other writers can
still modify it concurrently.

The payload uses atomic words because volatile reads do not synchronize threads.
[Rust documentation for `read_volatile`](https://doc.rust-lang.org/std/ptr/fn.read_volatile.html).

## Protocol

The counter starts at `0`. All words are initialized before the cell is shared
through Rust's usual safe publication mechanisms.

| Operation | Ordering |
|---|---|
| Initial and final counter loads | Acquire |
| Writer acquisition: strong CAS `2k → 2k+1` | AcqRel on success, Acquire on failure |
| Store to each payload word | Release |
| Load from each payload word | Acquire |
| Publish the new version `2k+2` | Release |

The reader discards an attempt if the initial counter is odd. Otherwise it copies
the words and reads the counter again. It accepts only if both counter values
match. The writer checks `checked_add(2)` before acquisition. At
`usize::MAX - 1`, the last version remains readable and further writes fail.

The writer's critical section contains only primitive atomic operations and
iteration over a fixed-size array. It runs no user code, allocates no memory,
and contains no fallible operations. Private fields enforce the protocol. A
writer suspended after acquisition can leave the counter odd. The cell provides
neither automatic recovery nor a blocking wait for release.

## Coherence argument

The following argument derives coherence from the protocol. It has not been
checked by a proof assistant. Rust specifies its atomics using the C++20 rules.
[Rust atomic memory model](https://doc.rust-lang.org/std/sync/atomic/index.html#memory-model-for-atomic-accesses).

Let `sb` denote sequenced-before within a thread, `sw` the synchronizes-with
relation between Release and Acquire, and `hb` their transitive closure. Let:

- `B_j` be the CAS that acquires the cell for writing version `j`.
- `D_j[i]` be the store to word `i` of that version.
- `C_j` be the publication of its even counter `2j`.
- `A`, `L_i`, and `Z` be the reader's initial counter load, load of word `i`,
  and final counter load, respectively.

Suppose `A` observes `C_k` and the reader accepts the attempt (`Z = A`).

**No word can come from a version earlier than `k`.** For each word:

```text
D_k[i] --sb--> C_k --sw--> A --sb--> L_i
```

Thus `D_k[i] hb L_i`. Write-read coherence requires the load to observe that
store or a later one. For `k = 0`, safe initialization establishes the lower bound.
[Write-read coherence](https://eel.is/c++draft/intro.races#14).

**No word can come from a version later than `k`.** If `L_i` reads from
`D_j[i]` for `j > k`, then:

```text
B_j --sb--> D_j[i] --sw--> L_i --sb--> Z
```

Hence `B_j hb Z`. The same coherence rule prevents `Z` from reading `C_k`,
which precedes `B_j` in the counter's modification order. This contradicts
acceptance. Every word in an accepted snapshot therefore belongs to `k`. The
second chain requires Release/Acquire on the payload. Relaxed ordering would
invalidate the argument. These orderings require no additional fence.
[Release/Acquire synchronization](https://eel.is/c++draft/atomics.order#2).

A successful CAS is a read-modify-write operation that reads the counter's
immediately preceding modification. Two writers cannot acquire the same even
value. Versions are never reused, so counter equality is immune to ABA.
[Read-modify-write rule](https://eel.is/c++draft/atomics.order#11).

## Cost and progress

For an attempt budget of `B` and a payload of `N` words:

- A read uses at most `B × (N + 2)` atomic loads and O(N) temporary storage.
- A write uses one load, at most one CAS, `N` stores and one publication, taking O(N) operations.
- Cell construction and storage cost O(N) and require no external dependencies.
- A zero budget returns an error immediately, without atomic loads.
- `N = 0` is a valid empty payload with the same version and attempt bounds.

These bounds count program operations. They guarantee neither maximum elapsed
time, success under contention, nor wait-free progress. Atomics available in
Rust are lock-free, but the implementation may retry an individual operation.
[Rust atomic portability guarantees](https://doc.rust-lang.org/std/sync/atomic/index.html#portability).

The elaborator's bound remains that of the simply typed fragment. This module
introduces neither dependent conversion nor normalization.

## Test evidence and scope

- Unit tests pause a writer during publication and exercise the last even
  counter. They check bounded failure, an unchanged payload after rejection,
  and the absence of overflow.
- API tests cover extreme values, each supported scalar, empty arrays, a zero
  attempt budget, and successive versions.
- The concurrent test runs four writers and four readers. It compares each
  accepted snapshot with the recorded payload for its version and checks the
  final version against the number of successful writes.
- The finite model in `tests/seqlock_model.rs` explores observations by one
  reader with two serialized writers and two words. It includes stale reads and
  a negative control where Relaxed payload ordering permits mixed versions.

The model runs independently of the executable. It neither instruments the
implementation's atomics nor explores all Rust/C++20 behaviors. Concurrent
tests exercise actual executions on the local target. Other processors may
exhibit additional behaviors. The argument and the tests provide complementary
evidence within these limits.

```sh
cargo test --offline
cargo test --offline --release --test seqlock --test seqlock_model
cargo run --offline --release --example snapshot
```
