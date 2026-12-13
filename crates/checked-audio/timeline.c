/* Translate a stream of ASCII gap flags into one-based destination slots. */
#include <stdbool.h>
#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>

uint64_t advance_block(uint64_t cursor, bool gap);

int main(void) {
    uint64_t cursor = 0;
    int flag;
    while ((flag = getchar()) != EOF) {
        if (flag != '0' && flag != '1') return 2;
        cursor = advance_block(cursor, flag == '1');
        if (printf("%" PRIu64 "\n", cursor) < 0) return 3;
    }
    return ferror(stdin) || fflush(stdout) == EOF;
}
