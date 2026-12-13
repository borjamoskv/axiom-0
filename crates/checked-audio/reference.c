/* Handwritten reference, in its own translation unit like the generated code. */
#include <stdbool.h>
#include <stdint.h>

uint64_t reference(uint64_t cursor, bool gap) {
    const uint64_t delta = 1u + (uint64_t)gap;
    return cursor > UINT64_MAX - delta ? UINT64_MAX : cursor + delta;
}
