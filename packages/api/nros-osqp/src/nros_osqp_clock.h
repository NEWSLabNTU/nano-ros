/* nros_osqp_clock.h -- OSQP's timer on a board image.
 *
 * Force-included into OSQP's util.c only (`-include`), and nowhere else. With
 * PROFILING on, which `settings->time_limit` needs, OSQP times a solve with
 * POSIX `clock_gettime(CLOCK_MONOTONIC, ...)`, which an RTOS or bare-metal C
 * library may not provide. Here that call reads nano-ros's platform clock,
 * which every port backs with a hardware counter or the OS tick.
 *
 * The C library's <time.h> is included first, so its own declaration of
 * `clock_gettime`, if it has one, is read before the name is redirected, and
 * util.c's later include of it is a no-op.
 */
#ifndef NROS_OSQP_CLOCK_H
#define NROS_OSQP_CLOCK_H

#include <stdint.h>
#include <time.h>
#if defined(__has_include)
#if __has_include(<sys/time.h>)
#include <sys/time.h>
#endif
#endif

uint64_t nros_platform_clock_ns(void);

#ifndef CLOCK_MONOTONIC
#define CLOCK_MONOTONIC 1
#endif

static inline int nros_osqp_clock_gettime(int clock_id, struct timespec* ts) {
    uint64_t ns = nros_platform_clock_ns();
    (void)clock_id;
    ts->tv_sec = (time_t)(ns / 1000000000u);
    ts->tv_nsec = (long)(ns % 1000000000u);
    return 0;
}

#define clock_gettime(clock_id, ts) nros_osqp_clock_gettime((int)(clock_id), (ts))

#endif /* NROS_OSQP_CLOCK_H */
