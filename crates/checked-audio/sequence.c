/* Compare an actual compiled fold with repeated calls and a direct formula. */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

uint64_t advance_block(uint64_t cursor, bool gap);
uint64_t repeat_step(uint64_t cursor, uint64_t count, bool gap);
bool parity(bool initial, uint64_t count);

int main(void) {
    unsigned checks = 0;
    for (unsigned i = 0; i < 128; ++i) {
        const uint64_t start = i < 64 ? i : UINT64_MAX - (i - 64);
        for (unsigned gap = 0; gap < 2; ++gap) {
            uint64_t by_step = start;
            for (unsigned n = 0; n <= 64; ++n) {
                const uint64_t delta = n * (gap + 1u);
                const uint64_t expected = start > UINT64_MAX - delta ? UINT64_MAX : start + delta;
                if (by_step != expected || repeat_step(start, n, gap) != expected) return 1;
                by_step = advance_block(by_step, gap);
                ++checks;
            }
        }
    }
    printf("PASS %u native comparisons including saturation and zero iterations\n", checks);
    for (unsigned n = 0; n < 4096; ++n) {
        if (parity(false, n) != (n % 2 == 1) || parity(true, n) != (n % 2 == 0)) return 2;
    }
    puts("PASS 8192 native parity comparisons");
    return 0;
}
