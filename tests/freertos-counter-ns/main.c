/* GitHub #7851 -- the ARMv8-R platform clock's counter-to-nanoseconds
 * conversion (`nros-platform-freertos/src/counter_ns.h`), checked on the host
 * against a 128-bit reference. tests/freertos-counter-ns-tests.sh drives it.
 * Prints `ok`/`FAIL` lines and exits non-zero on any failure. */
#include "counter_ns.h"

#include <inttypes.h>
#include <stdio.h>

static int bad;

#define CHECK(name, cond)                                                                          \
    do {                                                                                           \
        if (cond) {                                                                                \
            printf("  ok   %s\n", name);                                                           \
        } else {                                                                                   \
            printf("  FAIL %s\n", name);                                                           \
            bad = 1;                                                                               \
        }                                                                                          \
    } while (0)

static uint64_t reference(uint64_t count, uint32_t freq) {
    return (uint64_t)((unsigned __int128)count * 1000000000U / freq);
}

/* Every count in [from, from + n) converts as the reference does, and each
 * step forward moves the result by at least 0 and at most one resolution. */
static int window_ok(uint64_t from, uint64_t n, uint32_t freq) {
    uint64_t prev = nros_counter_to_ns(from, freq);
    if (prev != reference(from, freq)) return 0;
    for (uint64_t c = from + 1; c < from + n; c++) {
        uint64_t ns = nros_counter_to_ns(c, freq);
        if (ns != reference(c, freq) || ns < prev || ns - prev > nros_counter_resolution_ns(freq)) {
            return 0;
        }
        prev = ns;
    }
    return 1;
}

int main(void) {
    /* Frequencies: S32Z2's 40 MHz and QEMU's 62.5 MHz divide 1e9 (the
     * multiply path); 24 MHz and 19.2 MHz, common generic-timer rates, do
     * not (the split path). */
    static const uint32_t freqs[] = {40000000U, 62500000U, 24000000U, 19200000U};
    /* Counts around zero, a second boundary, and late in the 584-year range,
     * where `count * 1e9` would have overflowed long before. */
    for (unsigned i = 0; i < sizeof freqs / sizeof freqs[0]; i++) {
        const uint32_t f = freqs[i];
        const uint64_t late = (UINT64_MAX / 1000000000U - 2U) * (uint64_t)f / 2U;
        char name[160];
        snprintf(name, sizeof name,
                 "%" PRIu32 " Hz: counts from 0 convert exactly and never step back", f);
        CHECK(name, window_ok(0, 100000, f));
        snprintf(name, sizeof name, "%" PRIu32 " Hz: across a whole-second boundary", f);
        CHECK(name, window_ok((uint64_t)f * 7U - 50000U, 100000, f));
        snprintf(name, sizeof name, "%" PRIu32 " Hz: after ~290 years of counting, no overflow", f);
        CHECK(name, window_ok(late, 100000, f));
    }
    CHECK("40 MHz: one count is 25 ns, one second of counts is 1e9 ns",
          nros_counter_to_ns(1, 40000000U) == 25U &&
              nros_counter_to_ns(40000000U, 40000000U) == 1000000000U);
    CHECK("24 MHz: one count rounds down to 41 ns, three to 125 ns",
          nros_counter_to_ns(1, 24000000U) == 41U && nros_counter_to_ns(3, 24000000U) == 125U);
    CHECK("resolution is one count rounded up: 25, 16, 42 ns, and never 0 above 1 GHz",
          nros_counter_resolution_ns(40000000U) == 25U &&
              nros_counter_resolution_ns(62500000U) == 16U &&
              nros_counter_resolution_ns(24000000U) == 42U &&
              nros_counter_resolution_ns(3000000000U) == 1U);
    return bad;
}
