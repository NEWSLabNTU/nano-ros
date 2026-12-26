/* A free-running 64-bit counter's count as nanoseconds, for the platform
 * clock on a core whose counter runs at a fixed, readable frequency (the
 * ARMv8-R generic timer: `CNTPCT` at `CNTFRQ`). Kept apart from platform.c,
 * with no FreeRTOS or architecture dependency, so a host test can check the
 * conversion (tests/freertos-counter-ns-tests.sh). */
#ifndef NROS_PLATFORM_FREERTOS_COUNTER_NS_H
#define NROS_PLATFORM_FREERTOS_COUNTER_NS_H

#include <stdint.h>

#define NROS_COUNTER_NS_PER_S 1000000000ULL

/* `count` ticks of a `freq_hz` counter, in nanoseconds, rounded down.
 * `freq_hz` must not be 0.
 *
 * Where the frequency divides 1e9 (40 MHz: 25 ns, 62.5 MHz: 16 ns) it is one
 * multiply, exact. Otherwise whole seconds and the remainder are converted
 * apart, so `count * 1e9` is never formed (the remainder is below `freq_hz`,
 * which fits 32 bits). Either way the result never decreases as `count` grows
 * and stays in range until the nanoseconds pass 2^64, about 584 years of
 * counting. */
static inline uint64_t nros_counter_to_ns(uint64_t count, uint32_t freq_hz) {
    /* 1e9 fits 32 bits, so the divisibility test is a 32-bit division, which
     * ARMv8-R does in hardware; only the general path needs 64-bit ones. */
    if (1000000000U % freq_hz == 0U) {
        return count * (uint64_t)(1000000000U / freq_hz);
    }
    const uint64_t f = (uint64_t)freq_hz;
    return (count / f) * NROS_COUNTER_NS_PER_S + (count % f) * NROS_COUNTER_NS_PER_S / f;
}

/* The smallest non-zero difference two readings can show: one count, rounded
 * up to whole nanoseconds, so never 0 even above 1 GHz. */
static inline uint64_t nros_counter_resolution_ns(uint32_t freq_hz) {
    const uint64_t f = (uint64_t)freq_hz;
    return (NROS_COUNTER_NS_PER_S + f - 1U) / f;
}

#endif /* NROS_PLATFORM_FREERTOS_COUNTER_NS_H */
