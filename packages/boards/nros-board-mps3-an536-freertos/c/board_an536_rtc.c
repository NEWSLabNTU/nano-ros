/*
 * board_an536_rtc.c -- the board's wall clock, from the MPS3 PL031 RTC.
 *
 * GitHub #7062. Bare-metal FreeRTOS has no platform wall clock, so an image
 * that selects `[knobs.clock] source = "board"` takes it from here. The
 * PL031 at 0xe020a000 (`info mtree` on QEMU's mps3-an536, and the AN536
 * peripheral map) counts whole seconds since the Unix epoch; QEMU seeds it
 * from the host's UTC clock.
 *
 * Whole seconds are too coarse to stamp with, so each call waits for the
 * count to change, polling about every millisecond, and answers that edge:
 * the instant is good to about one poll. A call therefore takes up to a
 * second. It is made at boot, inside the resolver's settle window
 * (`clock.fallback_settle_ms`), and then only from the board re-ask task
 * (`clock.board_resync_interval_ms`), which is how the image follows the RTC
 * when its own clock runs at another rate (QEMU's `-icount` runs the guest's
 * clock slower than the host's).
 *
 * WEAK, and alone in its translation unit: an image that defines its own
 * `nros_board_wall_clock_ns` (an SNTP client, say) replaces it, and an image
 * that never selects `board` never pulls this object from the archive.
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* The platform ABI (nros/platform.h). */
uint64_t nros_platform_clock_ns(void);
void nros_platform_sleep_ms(size_t ms);

#define AN536_PL031_BASE 0xe020a000u
/* PL031 data register: the current count, seconds. */
#define AN536_PL031_DR (*(volatile const uint32_t*)(AN536_PL031_BASE + 0x000u))

/* Longer than one second, so a running RTC always shows an edge. */
#define AN536_RTC_EDGE_WAIT_NS 1500000000ULL

__attribute__((weak)) bool nros_board_wall_clock_ns(uint64_t* out_ns) {
    const uint32_t first = AN536_PL031_DR;
    if (first == 0u) {
        /* An RTC nobody set: no wall clock to give. */
        return false;
    }
    const uint64_t start_ns = nros_platform_clock_ns();
    for (;;) {
        const uint32_t sec = AN536_PL031_DR;
        if (sec != first) {
            *out_ns = (uint64_t)sec * 1000000000ULL;
            return true;
        }
        if (nros_platform_clock_ns() - start_ns >= AN536_RTC_EDGE_WAIT_NS) {
            /* A stopped RTC. */
            return false;
        }
        nros_platform_sleep_ms(1);
    }
}
