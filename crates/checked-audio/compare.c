/* Compare a serial cursor dependency chain. Both implementations are linked
 * from separate translation units without LTO and share the same call site. */
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

uint64_t advance_block(uint64_t, bool);
uint64_t reference(uint64_t, bool);

enum { SIZE = 1 << 16, PASSES = 128, ROUNDS = 12 };
static bool flags[SIZE];

typedef uint64_t (*advance_fn)(uint64_t, bool);
static double elapsed(advance_fn fn, uint64_t expected) {
    uint64_t cursor = 0;
    clock_t start = clock();
    for (unsigned j = 0; j < PASSES; ++j) {
        for (unsigned i = 0; i < SIZE; ++i) {
            cursor = fn(cursor, flags[i]);
        }
    }
    clock_t end = clock();
    if (cursor != expected || start == (clock_t)-1 || end == (clock_t)-1 || end <= start)
        return -1.0;
    return 1e9 * (double)(end - start) / ((double)CLOCKS_PER_SEC * SIZE * PASSES);
}

int main(void) {
    uint32_t rng = 8963;
    uint64_t gaps = 0;
    for (unsigned i = 0; i < SIZE; ++i) {
        rng = rng * 1664525u + 1013904223u;
        flags[i] = (rng >> 28) == 0;
        gaps += flags[i];
        uint64_t cursor = ((uint64_t)rng << 32) | i;
        for (unsigned b = 0; b < 2; ++b) {
            if (advance_block(cursor, b) != reference(cursor, b)) return 1;
            uint64_t edge = UINT64_MAX - i;
            if (advance_block(edge, b) != reference(edge, b)) return 1;
        }
    }
    const uint64_t expected = (SIZE + gaps) * PASSES;
    printf("PASS %u native comparisons, %u calls per timed sample, final cursor %" PRIu64 "\n",
           4u * SIZE, (unsigned)(SIZE * PASSES), expected);
    puts("round,generated_ns,reference_ns");
    for (unsigned j = 0; j <= ROUNDS; ++j) {
        double g, r;
        if (j % 2 == 0) {
            g = elapsed(advance_block, expected);
            r = elapsed(reference, expected);
        } else {
            r = elapsed(reference, expected);
            g = elapsed(advance_block, expected);
        }
        if (g <= 0 || r <= 0) return 2;
        if (j) printf("%u,%.5f,%.5f\n", j, g, r);
    }
    return 0;
}
