/*
 * GitHub #7725 -- the ChibiOS RT port's pure helpers and its board hook.
 *
 * Two decisions of this port do not need the kernel to run, and a wrong
 * answer in either hides well: the clock would jump back 71.6 minutes after
 * boot, or a nano-ros task would outrank the flight code. So both live here as
 * pure functions of their inputs, and `nros-platform-cffi`'s
 * `tests/c_port_chibios_helpers.rs` runs them on the host against a stand-in
 * for `<ch.h>`. Nothing in this header calls ChibiOS.
 */
#ifndef NROS_PLATFORM_CHIBIOS_CONTEXT_H
#define NROS_PLATFORM_CHIBIOS_CONTEXT_H

#include <ch.h>

#include <stddef.h>
#include <stdint.h>

/* Extend a free-running 32-bit tick count to 64 bits.
 *
 * `*last` is the count the previous call saw and `*high` the ticks the
 * earlier wraps added; both start at 0 and belong to the caller, who
 * serialises the calls (the port holds the kernel lock). A count below the
 * previous one means the counter wrapped once, so 2^32 is added.
 *
 * Correct as long as calls are less than one wrap apart, which is the same
 * condition `chVTGetTimeStampI()` documents for itself; the port keeps a
 * virtual timer firing every half wrap so that it always holds. */
static inline uint64_t nros_chibios_extend_ticks(uint32_t now, uint32_t* last, uint64_t* high) {
    if (now < *last) {
        *high += (uint64_t)1u << 32;
    }
    *last = now;
    return *high + (uint64_t)now;
}

/* Map a normalised nano-ros priority onto ChibiOS's range, below a ceiling.
 *
 * ChibiOS runs larger-is-more-urgent like the band, so there is no inversion:
 * band 0 lands on `LOWPRIO` and band `NROS_PLATFORM_PRIORITY_MAX` (255) on
 * `host_ceiling`, linearly between. The ceiling is the host's decision: on
 * ArduPilot the flight threads sit well above `NORMALPRIO`, and no nano-ros
 * task may preempt them, whatever priority its `system.toml` asked for.
 *
 * Out-of-band input is clamped, never trusted: below 0 is band 0 and above 255
 * is 255. (`NROS_PLATFORM_PRIORITY_INHERIT` and `_RAW` are negative; the port
 * handles both before it calls this.) A ceiling below `LOWPRIO` is raised to
 * it, and one above `HIGHPRIO` lowered to it, so the result is always a
 * priority a thread may hold. */
static inline tprio_t nros_chibios_map_priority(int32_t nros_prio, tprio_t host_ceiling) {
    int32_t band = nros_prio;
    if (band < 0) {
        band = 0;
    } else if (band > 255) {
        band = 255;
    }
    tprio_t ceiling = host_ceiling;
    if (ceiling < LOWPRIO) {
        ceiling = LOWPRIO;
    } else if (ceiling > HIGHPRIO) {
        ceiling = HIGHPRIO;
    }
    uint32_t span = (uint32_t)(ceiling - LOWPRIO);
    return (tprio_t)(LOWPRIO + (tprio_t)(((uint32_t)band * span) / 255u));
}

/* The allocator every heap request of this port goes through: the canonical
 * `nros_platform_alloc` family, task stacks and timer handles.
 *
 * A board that owns a heap of its own (ArduPilot has several memory regions
 * and its own allocator over them) installs it here before the first nano-ros
 * call. Unset, or set back to NULL, the port uses ChibiOS's default heap,
 * `chHeapAlloc(NULL, ...)` and `chHeapFree`. `alloc` must return memory
 * aligned for any object (8 bytes on Cortex-M) and be callable from any
 * thread; neither is called from an interrupt. Installing while a block from
 * the previous allocator is still live is a bug in the caller: that block
 * would be released through the new one. */
void nros_chibios_set_allocator(void* (*alloc)(size_t), void (*free)(void*));

#endif /* NROS_PLATFORM_CHIBIOS_CONTEXT_H */
