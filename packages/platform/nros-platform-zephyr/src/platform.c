/*
 * Phase 121.3.zephyr — native C implementation of the canonical
 * platform ABI for Zephyr RTOS.
 *
 * Behavioural parity with `nros-platform-zephyr`'s Rust impl. The
 * Rust port had to go through C shims for Zephyr's static-inline
 * macros (`k_uptime_get`, `k_msleep`, `k_yield`, …); the native C
 * port can call them directly.
 *
 *   - Clock    — k_uptime_get() returns int64_t milliseconds since
 *                boot; us from the 64-bit cycle counter where the board
 *                provides one, else from the tick clock (issue 0531).
 *   - Alloc    — k_malloc / k_realloc / k_free against the kernel heap.
 *   - Sleep    — k_msleep / k_usleep / k_sleep.
 *   - Yield    — k_yield().
 *   - Random   — sys_rand32_get() / sys_rand_get(). Default Zephyr
 *                build provides a PRNG; CONFIG_ENTROPY_GENERATOR
 *                upgrades to hardware entropy.
 *   - Time     — wall clock unsupported unless the user enables
 *                CONFIG_RTC; defaults return 0.
 *   - Tasks    — pthread_create via the module's stack-provisioning shim.
 *   - Mutexes  — pthread_mutex_t handles, matching zenoh-pico's Zephyr ABI.
 *   - Condvars — pthread_cond_t handles, matching zenoh-pico's Zephyr ABI.
 *
 * Build verification requires a Zephyr workspace; CMakeLists.txt
 * is designed to be consumed as a Zephyr module or as an external
 * project linked via the Zephyr interface library.
 */

#include <nros/platform.h>

#include <zephyr/kernel.h>
#include <zephyr/random/random.h>
#ifdef CONFIG_POSIX_API
#include <zephyr/posix/pthread.h>
#include <zephyr/posix/sched.h>
#endif

#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* ---- Clock ---- */

/* RFC-0073 — nanoseconds, from whichever source this board actually has.
 *
 * Issue 0531: `k_cycle_get_64()` returns 0 unless
 * CONFIG_TIMER_HAS_64BIT_CYCLE_COUNTER is set (its __ASSERT compiles out in
 * release), and the Cortex-M SysTick driver only selects that symbol
 * `default y if (SYS_CLOCK_HW_CYCLES_PER_SEC > 60000000)`. So the cycle
 * counter is used only where the board provides one; everywhere else the
 * tick clock, which every board has. `IS_ENABLED` rather than `#ifdef` so
 * both arms keep compiling everywhere. */
uint64_t nros_platform_clock_ns(void) {
    if (IS_ENABLED(CONFIG_TIMER_HAS_64BIT_CYCLE_COUNTER)) {
        return (uint64_t)k_cyc_to_ns_floor64(k_cycle_get_64());
    }
    return (uint64_t)k_ticks_to_ns_floor64(k_uptime_ticks());
}

uint64_t nros_platform_clock_resolution_ns(void) {
    if (IS_ENABLED(CONFIG_TIMER_HAS_64BIT_CYCLE_COUNTER)) {
        /* One cycle. `sys_clock_hw_cycles_per_sec()` rather than the
         * Kconfig constant because a driver may only know its frequency
         * at runtime (CONFIG_TIMER_READS_ITS_FREQUENCY_AT_RUNTIME). */
        const uint64_t hz = (uint64_t)sys_clock_hw_cycles_per_sec();
        if (hz != 0U) {
            const uint64_t ns = 1000000000ULL / hz;
            return ns == 0U ? 1U : ns;
        }
    }
    return (uint64_t)k_ticks_to_ns_floor64(1);
}

/* issue 0758 — the Zephyr wall-clock epoch, kept as an OFFSET from the
 * monotonic clock. Two sources may install it:
 *
 *   - SNTP (`clock.source` names `sntp`), one exchange at boot;
 *   - the timestamps on received zenoh samples (`clock.source` names
 *     `zenoh-hlc`, phase-478 D4), for a board whose only link to the host is
 *     the zenoh session itself — a UART, so no IP stack and no SNTP.
 *
 * Which of them the image uses, in what order, and what happens when none
 * answers is decided once at boot by `nros/clock_resolve.h` (RFC-0141 D1/D4),
 * called from `nros_clock_resolve_configured` (zephyr/nros_platform_zephyr_shims.c).
 *
 * WHY AN OFFSET AND NOT A QUERY PER CALL. `epoch_us` is on the message-stamp
 * path, so a network round trip per call is not an option. We take a reading,
 * subtract the monotonic clock at that instant to get an offset, and derive
 * every later answer from `nros_platform_clock_ns()`. Reads are cheap and
 * monotonic between installs.
 *
 * Before the first install callers get `0` (no wall clock) and stamp
 * boot-relative time knowingly; after it, absolute time. There is no window
 * where a wrong absolute value is published.
 *
 * Guarded, not two atomics: the zenoh source re-installs the offset for as
 * long as the image runs (issue 0758's re-acquisition requirement), and a
 * hi/lo pair read while a writer straddles a 2^32 us boundary would be off by
 * 71 minutes. The guard is the shared store's (`nros/clock_epoch.h`).
 *
 * With no source installed this answers `0`, which the header defines as "no
 * wall clock here" rather than an error. The store is header-only and its
 * reads are a critical section, so it is compiled into every image rather
 * than behind a switch: `clock.source` is a string, which no `#if` can
 * test. */
#ifdef CONFIG_SNTP
#include <zephyr/net/sntp.h>
#endif

/* The offset lives in the ONE shared store (RFC-0141 D3,
 * `nros/clock_epoch.h`): one setter, one reader, under the platform's
 * critical section. This port only feeds it. */
#include <nros/clock_epoch.h>
#include <nros/clock_resolve.h>

uint64_t nros_platform_epoch_us(void) {
    return nros_clock_epoch_us(); /* 0 before the first install: no wall clock */
}

/* Before boot resolution the state names the first source the image
 * declared; after it, the one resolution latched (the store answers that). */
nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    uint8_t sources[NROS_CLOCK_MAX_SOURCES];
    uint8_t n = nros_clock_parse_sources(CONFIG_NROS_CLOCK_SOURCE, sources);
    return nros_clock_epoch_state(n != 0u ? sources[0] : NROS_WALL_CLOCK_SOURCE_PLATFORM);
}

#ifdef CONFIG_SNTP
/* The first answers' timing, printed so a stale boot stamp can be told
 * apart from a slow guest clock: `call` is the whole sntp_simple() on the
 * guest's monotonic clock (resolver, retries and the one exchange that
 * answered), `server` and `guest` are the two clocks the offset is taken
 * from, and `step` is how far this answer moved the installed offset. If
 * the first re-sync steps the offset by about what boot stamps were behind
 * while boot's `call` was short, the boot answer was not delayed and the
 * guest clock ran slow; if boot's `call` was long, the delay is the cause.
 * Only the first NROS_SNTP_TRACE_ANSWERS answers, so a re-sync every few
 * seconds does not fill the console. */
#define NROS_SNTP_TRACE_ANSWERS 4u
static void nros_zephyr_sntp_trace(uint64_t call_us, uint64_t server_us, uint64_t guest_us,
                                   uint64_t before_us, uint64_t after_us) {
    static uint32_t answers;
    if (answers >= NROS_SNTP_TRACE_ANSWERS) {
        return;
    }
    answers++;
    /* Split into seconds + micros: printk may lack 64-bit integer support. */
    long long step_us = before_us == 0ULL ? 0LL : (long long)(after_us - before_us);
    long step_ms = (long)(step_us / 1000LL);
    printk("nros: SNTP answer %u: call %u us, server %u.%06u s, guest %u.%06u s, step %ld ms%s\n",
           (unsigned)answers, (unsigned)call_us, (unsigned)(server_us / 1000000ULL),
           (unsigned)(server_us % 1000000ULL), (unsigned)(guest_us / 1000000ULL),
           (unsigned)(guest_us % 1000000ULL), step_ms, before_us == 0ULL ? " (first install)" : "");
}

int nros_platform_epoch_acquire_sntp(const char* server, uint32_t timeout_ms);
int nros_platform_epoch_acquire_sntp(const char* server, uint32_t timeout_ms) {
    if (server == NULL || server[0] == '\0') {
        return -EINVAL;
    }
    struct sntp_time ts;
    uint64_t call_start_us = nros_platform_clock_ns() / 1000ULL;
    int rc = sntp_simple(server, timeout_ms, &ts);
    if (rc != 0) {
        /* Leave the offset unset: the caller keeps getting 0 and keeps
         * stamping boot-relative time, which is the honest degradation. */
        return rc;
    }
    /* `fraction` is a 32-bit binary fraction of a second. Scale to us via a
     * 64-bit intermediate; >> 32 rather than / 2^32 so no division is emitted
     * on targets without one. */
    uint64_t frac_us = ((uint64_t)ts.fraction * 1000000ULL) >> 32;
    uint64_t now_us = ts.seconds * 1000000ULL + frac_us;
    uint64_t mono_us = nros_platform_clock_ns() / 1000ULL;
    uint64_t before_us = nros_clock_epoch_offset_us();
    nros_clock_set_epoch_offset_us(now_us - mono_us, NROS_WALL_CLOCK_SOURCE_SNTP);
    nros_zephyr_sntp_trace(mono_us - call_start_us, now_us, mono_us, before_us,
                           nros_clock_epoch_offset_us());
    return 0;
}
#endif /* CONFIG_SNTP */

/* phase-478 D4 — the epoch from zenoh sample timestamps.
 *
 * zenoh-pico's sample handler hands every timestamped sample's time here
 * (`zpico.c`, `sample_handler`). A ROS 2 host's samples carry one: rmw_zenoh's
 * router config enables timestamping for router, peers and clients, so a
 * sample is stamped with the publishing host's HLC — its wall clock, NTP64
 * since the UNIX epoch — or with the router's when the publisher left it
 * unstamped. That is the clock every stamped-message peer on the host
 * compares against, which is the only clock this exists to agree with.
 *
 * A sample's stamp is taken BEFORE it reaches us, so `stamp - mono` is low by
 * the one-way latency. Within each CONFIG_NROS_CLOCK_HLC_INTERVAL_MS
 * window the LARGEST offset seen is the least-delayed sample, and it is
 * installed when the window closes; the first sample installs at once so the
 * image stops stamping boot-relative time as early as it can. Re-installing
 * every window is what issue 0758 measured a one-shot epoch could not do: on
 * a free-running simulator a one-shot offset drifted ~10x real time.
 *
 * Runs on zenoh-pico's read task, the one thread that calls it, so the window
 * state needs no lock; the installed offset does (readers are every thread).
 * Defined in every build so zpico.c — which sees no CONFIG_* (its build script
 * forwards none) — can call it unconditionally on Zephyr. */
void nros_zephyr_epoch_observe_ntp64(uint64_t ntp64);
void nros_zephyr_epoch_observe_ntp64(uint64_t ntp64) {
    /* Only an image whose `clock.source` names zenoh-hlc listens. Parsed
     * once: the read task is the only caller. */
    static int8_t listens = -1;
    if (listens < 0) {
        uint8_t sources[NROS_CLOCK_MAX_SOURCES];
        uint8_t n = nros_clock_parse_sources(CONFIG_NROS_CLOCK_SOURCE, sources);
        listens = nros_clock_sources_name(sources, n, NROS_WALL_CLOCK_SOURCE_ZENOH_HLC) ? 1 : 0;
    }
    if (listens == 0) {
        return;
    }
    static uint64_t window_start_us;
    static uint64_t window_max;
    /* NTP64: seconds in the upper 32 bits, a binary fraction in the lower. */
    uint64_t peer_us = (ntp64 >> 32) * 1000000ULL + (((ntp64 & 0xFFFFFFFFULL) * 1000000ULL) >> 32);
    uint64_t mono_us = nros_platform_clock_ns() / 1000ULL;
    if (peer_us <= mono_us) {
        return; /* not a wall-clock reading */
    }
    uint64_t offset = peer_us - mono_us;
    if (nros_clock_epoch_offset_us() == 0ULL) {
        /* The store may refuse it: while boot resolution tries another
         * source, or after it latched one and this is not allowed to take
         * over. Then the next sample asks again. */
        if (nros_clock_set_epoch_offset_us(offset, NROS_WALL_CLOCK_SOURCE_ZENOH_HLC)) {
            window_start_us = mono_us;
            window_max = 0;
            printk("nros: wall-clock epoch acquired from zenoh sample timestamps\n");
        }
        return;
    }
    if (offset > window_max) {
        window_max = offset;
    }
    if (mono_us - window_start_us >= (uint64_t)CONFIG_NROS_CLOCK_HLC_INTERVAL_MS * 1000ULL) {
        (void)nros_clock_set_epoch_offset_us(window_max, NROS_WALL_CLOCK_SOURCE_ZENOH_HLC);
        window_start_us = mono_us;
        window_max = 0;
    }
}

/* ---- Allocation ----
 *
 * phase-391 W3 — the funnel is backed by the rlsf arena in
 * `nros-platform/src/zephyr_heap.rs` (zpico-alloc's FreeListHeap, rlsf since
 * W2), not by `k_malloc`. Every image's Rust staticlib carries that module:
 * the C lane through nros-c's `platform-zephyr` feature, the Rust lane through
 * nros-platform directly. Once an image's conf also sets
 * `CONFIG_HEAP_MEM_POOL_SIZE=0`, `k_malloc`/`sys_heap_*` garbage-collect out
 * of the link — the wave's link test.
 *
 * The spinlock is load-bearing: FreeListHeap is single-threaded by contract
 * and Zephyr is not (zenoh-pico's read/lease tasks allocate concurrently with
 * the app). rlsf is O(1), so the critical section is short and bounded — which
 * is exactly why phase-391 chose it. The old `k_realloc` emulation also
 * memcpy'd the NEW size out of the old block (a documented best-effort
 * over-read); rlsf's own reallocate retires that too. */

extern void* nros_zephyr_heap_alloc(size_t size);
extern void* nros_zephyr_heap_realloc(void* ptr, size_t size);
extern void nros_zephyr_heap_free(void* ptr);

/* phase-460 W5 / issue 1424 -- the heap's high-water mark, into the one record
 * a console-less board can be asked for after the fact.
 *
 * WHY THE PLATFORM PUSHES AND THE CORE DOES NOT PULL. `nros_zephyr_heap_peak()`
 * is deliberately absent from `nros/platform.h` (see the comment on
 * `nros_zephyr_platform_heap_peak_bytes` below): the cross-port ABI would need
 * a stub in every port for a figure only this one can produce. So the record
 * cannot sample the heap from `boot_report::checkpoint`, and the side that owns
 * the number writes it instead.
 *
 * WHERE. The two functions below are the only places the peak can move, so
 * writing here keeps the record current at every stage transition without the
 * stage transitions having to know the heap exists -- and on the exhaustion path
 * it is written BEFORE the printk, because that is the path where the board is
 * about to stop and the printk goes to a UART this board class does not wire.
 *
 * WHY `#ifdef` AND NOT `IS_ENABLED`. This file's habit is the second, so that
 * both arms keep compiling everywhere. Not here: the symbol lives in the RUST
 * half of the image, and `tests/zephyr-c-smoke` builds this file with no Rust
 * half at all. A reference the optimiser may or may not delete is a link error
 * that depends on -O, so the reference must not exist unless the knob that
 * produces the symbol is set. `nros-node` defines an empty body for the
 * disabled Rust build, which covers the halves being built apart. */
#ifdef CONFIG_NROS_BOOT_REPORT
extern void nros_boot_report_note_heap(size_t peak, size_t capacity);
/* phase-460 W7 / issue 1425 -- the failed request, into the same record.
 *
 * `failed_alloc_size` and `failed_alloc_shortfall` were written for the
 * EXECUTOR ARENA (issue 0900) and the platform heap had no equivalent, so a
 * dump taken off a halted board could say how far the heap had peaked and not
 * what the allocation that killed it asked for. Same two words, and
 * first-writer-wins: the first failure is the one that explains the halt.
 *
 * A DIFFERENT writer from the arena's, and deliberately: the arena's stamps
 * `RegisteringEntities`, because the executor arena is claimed by entity
 * registration and by nothing else, while the platform heap is claimed by
 * anything at any time. See `boot_report::note_heap_alloc_failed`. */
extern void nros_boot_report_note_heap_alloc_failed(size_t size);
#endif

/* Sample the heap into the boot report. size_t in, saturated to the record's
 * u32 on the Rust side -- a cast here would truncate, and a truncated 4 GiB
 * reads as 0, which is the one wrong answer that looks like a normal one. */
static inline void nros_zephyr_note_heap_to_boot_report(void) {
#ifdef CONFIG_NROS_BOOT_REPORT
    extern size_t nros_zephyr_heap_capacity(void);
    extern size_t nros_zephyr_heap_peak(void);
    nros_boot_report_note_heap(nros_zephyr_heap_peak(), nros_zephyr_heap_capacity());
#endif
}

/* phase-460 W7 / issue 1425 -- what happens AFTER the printk.
 *
 * `nros_platform_panic` is the hook a console-less board can be read through:
 * it printk()s and then enters `k_panic()`, so the image's own
 * `k_sys_fatal_error_handler` runs (RFC-0077) and the board stops somewhere a
 * debugger can be attached to, with the boot report -- already written above --
 * still in RAM.
 *
 * WHY THE DEFAULT IS TO HALT rather than to return NULL. A NULL return is only
 * ever handled by code that was WRITTEN to handle it. On the island nothing
 * was, so an exhausted heap produced an image that kept running and quietly did
 * less: zenoh-pico's read task dropped a session, the executor spun on
 * subscriptions that never fired, and the only evidence was a UART nobody
 * wired. A halt is louder AND more informative, because the record survives it.
 *
 * `IS_ENABLED`, not `#ifdef`, so BOTH arms compile on every image and a typo in
 * the knob name is a compile error rather than a silently dead branch. The
 * message is a fixed string: `nros_platform_panic` takes a pointer and a
 * length, this path has just failed to allocate, and formatting into a stack
 * buffer here would be the one allocation-adjacent act left to get wrong. The
 * NUMBERS are already in the printk above and in the boot report.
 *
 * Not `_Noreturn`: with the knob off it returns, and the caller goes on to
 * return NULL exactly as it always did. */
static void nros_zephyr_heap_exhaustion_is_fatal(size_t size, size_t capacity) {
    (void)size;
    (void)capacity;
    if (IS_ENABLED(CONFIG_NROS_HEAP_EXHAUSTION_IS_FATAL)) {
        static const char msg[] = "platform heap exhausted (see the HEAP EXHAUSTED line above, and "
                                  "the boot report's failed_alloc_size)";
        nros_platform_panic(msg, sizeof(msg) - 1);
    }
}

static struct k_spinlock nros_heap_lock;

void* nros_platform_alloc(size_t size) {
    if (size == 0) return NULL;
    k_spinlock_key_t key = k_spin_lock(&nros_heap_lock);
    void* out = nros_zephyr_heap_alloc(size);
    k_spin_unlock(&nros_heap_lock, key);
    /* Both outcomes, and before the printk below: an allocation that succeeded
     * may have set a new peak, and one that failed is the reading that explains
     * the halt. Two relaxed atomic stores, outside the funnel's lock. */
    nros_zephyr_note_heap_to_boot_report();
    if (out == NULL) {
        /* phase-8 diagnosis — arena exhaustion was completely silent. The
         * caller gets NULL and whatever it does next (retry, block, ignore)
         * is the only evidence, which is how a 64 KiB default cost a 9-step
         * bisect to attribute.
         *
         * printk, not LOG_*: the logging subsystem may itself allocate, and
         * this is the path that just failed to allocate. Emitted AFTER the
         * spinlock is released for the same reason -- never call into
         * anything reentrant while holding the funnel's lock. */
        extern size_t nros_zephyr_heap_capacity(void);
        /* issue 0968 — and WHO asked. The size alone is not actionable: three
         * zephyr xrce-cpp cells died on a byte-identical 427968-byte request
         * and nothing in the image, the Kconfig or the generated sizes header
         * accounted for it, so the only move left was to raise the knob until
         * it booted -- which buries the question instead of answering it.
         *
         * The return address costs nothing at runtime and turns the message
         * into a lead:
         *     arm-none-eabi-addr2line -f -e build/zephyr/zephyr.elf <caller>
         *
         * `__builtin_return_address(0)` is the immediate caller, which on this
         * path is the allocator shim rather than the code that wanted the
         * memory. That is still one frame closer than nothing, and it names
         * the SHIM so the reader knows which allocator to look behind. */
        const size_t capacity = nros_zephyr_heap_capacity();
#ifdef CONFIG_NROS_BOOT_REPORT
        /* BEFORE the printk, for the reason the heap sample above is: this is
         * the path where the board is about to stop, and on the board class
         * this record exists for the printk reaches nobody.
         *
         * The shortfall is `size` itself, not `size - free`. The rlsf heap is
         * fragmented by the time it refuses, so the bytes that would have made
         * this request fit are not the bytes it is short of the largest free
         * block -- and a number that looks like a precise deficit and is not
         * would be sized from. `size` is the honest floor: adding at least this
         * much is necessary, and possibly not sufficient. */
        nros_boot_report_note_heap_alloc_failed(size);
#endif
        /* issue 1370 -- WHICH exhaustion this is. The line used to print the
         * request and the capacity, which cannot tell "the arena is too
         * small" from "the arena has the bytes in the wrong shape", and the
         * remedies differ: raising the heap fixes the first and only
         * postpones the second. The walk is O(free blocks), which is why it
         * runs here and nowhere else, and it is under the funnel's lock like
         * every other call into the arena. */
        extern int nros_zephyr_heap_free_shape(size_t size, size_t * largest, size_t * total);
        size_t largest_free = 0;
        size_t free_total = 0;
        k_spinlock_key_t shape_key = k_spin_lock(&nros_heap_lock);
        const int fragmented = nros_zephyr_heap_free_shape(size, &largest_free, &free_total);
        k_spin_unlock(&nros_heap_lock, shape_key);
        // issue 1370
        printk("nros: HEAP EXHAUSTED (%s): request %zu bytes, arena %zu bytes, "
               "free %zu bytes, largest free block %zu bytes, caller %p\n"
               "      (addr2line -f -e zephyr.elf %p to name it; %s)\n",
               fragmented ? "FRAGMENTED" : "TOO SMALL", size, capacity, free_total, largest_free,
               __builtin_return_address(0), __builtin_return_address(0),
               fragmented ? "the bytes are free and no hole the size-class search "
                            "reaches holds the request (the largest may still exceed it: "
                            "TLSF skips the request's own class) -- a larger "
                            "CONFIG_NROS_MEMORY_HEAP_BYTES only postpones this"
                          : "raise CONFIG_NROS_MEMORY_HEAP_BYTES / NROS_MEMORY_HEAP_BYTES "
                            "only once you know what asked");
        nros_zephyr_heap_exhaustion_is_fatal(size, capacity);
    }
    return out;
}

void* nros_platform_realloc(void* ptr, size_t size) {
    k_spinlock_key_t key = k_spin_lock(&nros_heap_lock);
    void* out = nros_zephyr_heap_realloc(ptr, size);
    k_spin_unlock(&nros_heap_lock, key);
    /* A grow-in-place or a copy-to-larger raises the outstanding bytes exactly
     * as an alloc does, so this is the second of the two places the peak can
     * move. `dealloc` is not: freeing can only lower `used`, and the record
     * keeps the maximum. */
    nros_zephyr_note_heap_to_boot_report();
    return out;
}

void nros_platform_dealloc(void* ptr) {
    k_spinlock_key_t key = k_spin_lock(&nros_heap_lock);
    nros_zephyr_heap_free(ptr);
    k_spin_unlock(&nros_heap_lock, key);
}

/* ---- Heap stats (phase-230 Z5 / RFC-0034 D7, corrected phase-412) ----
 *
 * These report the arena the application ACTUALLY allocates from: the rlsf
 * heap in nros-platform's `zephyr_heap`, which `nros_platform_alloc` above
 * calls into and which therefore backs both zenoh-pico's `z_malloc` and
 * `__rust_alloc`. Its size is CONFIG_NROS_MEMORY_HEAP_BYTES.
 *
 * They used to answer from Zephyr's kernel heap `_system_heap`, sized by
 * CONFIG_HEAP_MEM_POOL_SIZE. That was right when phase-230 wrote it and wrong
 * from phase-391 W3 onward, which moved the funnel off the kernel heap --
 * `zephyr/Kconfig` says so under NROS_MEMORY_HEAP_BYTES ("CONFIG_HEAP_MEM_POOL_SIZE
 * does NOT govern application allocation any more; this does"), while this file
 * kept measuring the heap that no longer governs anything.
 *
 * The cost of that was not a wrong number, it was NO number: the one figure
 * that could size NROS_MEMORY_HEAP_BYTES reported a different arena, so the knob
 * could only ever be guessed. The island carries 94,208 bytes chosen that way.
 *
 * `peak`, not `used`, is what the knob wants -- `used` sampled at an arbitrary
 * instant reports whatever happened to be live at the moment of the read.
 *
 * NO FEATURE GUARDS THESE, and this comment said one did. It named
 * nros-platform's `heap-stats`, which has never existed: the two real features
 * are `alloc-stats` (the Rust allocator's counter) and `zpico-alloc/stats`
 * (the arena's), and `platform-zephyr` has turned the second one on
 * unconditionally since phase-412
 * (`packages/platform/nros-platform/Cargo.toml`). So a 0 from any of the three
 * below means the arena was never asked, not that the image was built without
 * the counter -- which is the opposite conclusion, and the one a brief drew
 * from this comment before issue 1424 checked it against the source. */
extern size_t nros_zephyr_heap_capacity(void);
extern size_t nros_zephyr_heap_used(void);
extern size_t nros_zephyr_heap_peak(void);

size_t nros_platform_heap_used_bytes(void) {
    return nros_zephyr_heap_used();
}

size_t nros_platform_heap_total_bytes(void) {
    return nros_zephyr_heap_capacity();
}

/* High-water mark, for sizing CONFIG_NROS_MEMORY_HEAP_BYTES from a measurement
 * rather than from a round number.
 *
 * NOT added to `nros/platform.h`: that header is the cross-port ABI, and every
 * other port would need a stub plus a regenerated cffi binding to carry a
 * figure only this port can produce. `nros_zephyr_heap_peak()` is reachable
 * directly by anything Zephyr-side that wants it. */
size_t nros_zephyr_platform_heap_peak_bytes(void) {
    return nros_zephyr_heap_peak();
}

/* Issue 2780 -- every image PRINTS its own heap peak, as the FreeRTOS images
 * print `nros: heap peak` and the ThreadX ones `nros: byte pool peak`, so the
 * number a heap default is sized from is read off the image's own output
 * instead of off a debugger attached to it. A native_sim test image lives one
 * or two seconds, too short for an outside sampler to find, which is how the
 * per-node heap cost went unmeasured.
 *
 * The arena tracks its exact high-water mark (`nros_zephyr_heap_peak`, the rlsf
 * arena in nros-platform's zephyr_heap.rs), so nothing is sampled; the work item
 * only decides WHEN to print. It looks every HEAP_PEAK_PERIOD_MS on the system
 * work queue and prints once the peak has held HEAP_PEAK_STABLE_LOOKS looks
 * (the session up, the first traffic through), then again each time it rises
 * after that, so the LAST such line an image prints is its peak. After the
 * first line it looks once a second (HEAP_PEAK_SETTLED_MS) rather than ten
 * times, so a long-running realtime image carries one short work item a second,
 * not ten. A board that exhausts the heap says so on its own path, before this
 * ever fires. */
#include <zephyr/init.h>

extern size_t nros_zephyr_heap_capacity(void);

#define HEAP_PEAK_PERIOD_MS 100
#define HEAP_PEAK_STABLE_LOOKS 5
#define HEAP_PEAK_SETTLED_MS 1000

static struct k_work_delayable s_heap_peak_work;
static size_t s_heap_peak_seen;
static size_t s_heap_peak_printed;
static unsigned s_heap_peak_stable;

static void nros_zephyr_heap_peak_look(struct k_work* work) {
    (void)work;
    const size_t peak = nros_zephyr_heap_peak();
    if (peak != s_heap_peak_seen) {
        s_heap_peak_seen = peak;
        s_heap_peak_stable = 0;
    } else if (peak != s_heap_peak_printed && ++s_heap_peak_stable >= HEAP_PEAK_STABLE_LOOKS) {
        const size_t capacity = nros_zephyr_heap_capacity();
        /* On a rest-of-RAM image the arena is already all the RAM the link
         * left, so the remedy is fewer statics, not a larger size. */
#ifdef CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM
        const char* remedy = "the arena is the rest of RAM; free statics to grow it";
#else
        const char* remedy = "raise with [image.<id>.knobs.memory] heap_bytes";
#endif
        printk("nros: heap peak %zu of %zu bytes (%zu free at the peak) - %s\n", peak,
               capacity, capacity > peak ? capacity - peak : 0, remedy);
        s_heap_peak_printed = peak;
    }
    k_work_schedule(&s_heap_peak_work,
                    K_MSEC(s_heap_peak_printed == 0 ? HEAP_PEAK_PERIOD_MS : HEAP_PEAK_SETTLED_MS));
}

#ifdef CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM
/* phase-593 W1 (RFC-0034 D9) -- the arena is the RAM the link left free.
 *
 * It starts at the end of the highest allocated section in the SRAM region,
 * not at `_end`: on a board that runs from SRAM (s32z270) the linker's
 * `.last_section` marker is allocated AT `_end`, inside RAM (phase-593 W0).
 * The image's load region ends at `__rom_region_start + _flash_used`; when
 * that end lies inside SRAM and past `_end`, the arena starts there. This is
 * Zephyr libc's `COMMON_LIBC_MALLOC_ARENA_SIZE=-1` computation with that one
 * correction, and libc gets a fixed arena while this is on (zephyr/Kconfig).
 *
 * PRE_KERNEL_1, priority 0: before anything can allocate. A fixed-size arena
 * (a size was stated) refuses the region, and the Rust side says 0. */
extern char _end[];
extern char __rom_region_start[];
extern char _flash_used[];
extern size_t nros_zephyr_heap_use_rest_of_ram(uint8_t* base, size_t len);

/* The arena's FLOOR: what the image's capabilities were measured to need. The
 * link refuses an image whose free RAM is below it (nros_heap_floor.ld). The
 * configure generates its definition (nros_heap_floor.c, nros_cargo_build.cmake). */
extern const size_t nros_heap_floor_bytes;

#define NROS_SRAM_LO ((uintptr_t)CONFIG_SRAM_BASE_ADDRESS)
#define NROS_SRAM_HI (NROS_SRAM_LO + (uintptr_t)KB(CONFIG_SRAM_SIZE))
#define NROS_HEAP_REGION_ALIGN 16

static uintptr_t s_heap_region_base;
static size_t s_heap_region_len;

static int nros_zephyr_heap_rest_of_ram_init(void) {
    uintptr_t base = (uintptr_t)_end;
    const uintptr_t image_end = (uintptr_t)__rom_region_start + (uintptr_t)_flash_used;
    if (image_end > base && image_end > NROS_SRAM_LO && image_end <= NROS_SRAM_HI) {
        base = image_end;
    }
    base = ROUND_UP(base, NROS_HEAP_REGION_ALIGN);
    if (base >= NROS_SRAM_HI) {
        return 0;
    }
    const size_t len = ROUND_DOWN(NROS_SRAM_HI - base, NROS_HEAP_REGION_ALIGN);
    s_heap_region_len = nros_zephyr_heap_use_rest_of_ram((uint8_t*)base, len);
    s_heap_region_base = s_heap_region_len ? base : 0;
    return 0;
}

SYS_INIT(nros_zephyr_heap_rest_of_ram_init, PRE_KERNEL_1, 0);
#endif

static int nros_zephyr_heap_peak_reporter_init(void) {
#ifdef CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM
    /* W3 -- the span the arena got, beside the floor the link checked, so
     * "how much RAM does this image need" reads as statics plus floor. */
    if (s_heap_region_len != 0) {
        printk("nros: heap arena %zu bytes at 0x%lx (the rest of RAM; floor %zu)\n",
               s_heap_region_len, (unsigned long)s_heap_region_base, nros_heap_floor_bytes);
    }
#endif
    k_work_init_delayable(&s_heap_peak_work, nros_zephyr_heap_peak_look);
    k_work_schedule(&s_heap_peak_work, K_MSEC(HEAP_PEAK_PERIOD_MS));
    return 0;
}

SYS_INIT(nros_zephyr_heap_peak_reporter_init, APPLICATION, CONFIG_APPLICATION_INIT_PRIORITY);

/* ---- Sleep ---- */

void nros_platform_sleep_us(size_t us) {
    if (us == 0) return;
    k_usleep((int32_t)us);
}

void nros_platform_sleep_ms(size_t ms) {
    if (ms == 0) return;
    k_msleep((int32_t)ms);
}

void nros_platform_sleep_s(size_t s) {
    k_sleep(K_SECONDS((int32_t)s));
}

/* ---- Yield ---- */

void nros_platform_yield_now(void) {
    k_yield();
}

/* ---- Random ---- */

/* issue 0853 — a board with no hardware entropy produced the SAME zenoh id on
 * every boot.
 *
 * With `CONFIG_TEST_RANDOM_GENERATOR` (its own name says what it is) Zephyr
 * backs `sys_rand32_get` with a timer reading. The path from reset to the point
 * zenoh-pico draws its zid is deterministic, so that reading is the same number
 * every time, and the MR-CANHUBK344 came up as
 * `1322740661b45746fa29b1803f32f5eb` across resets, reflashes and power cycles.
 *
 * A zenoh id is the identity a router uses to hold a session's state for a
 * lease. A board that reboots into the same one is, to the router, the peer it
 * already has — so every reconnect-shaped measurement depends on router history
 * rather than on the firmware under test. That confounded a real A/B during
 * issue 0852.
 *
 * ONLY substituted when Zephyr's generator is the test stand-in. A board with
 * `CONFIG_ENTROPY_GENERATOR` has a real source and keeps using it — this must
 * not shadow good entropy with a PRNG.
 *
 * THIS IS NOT A CSPRNG AND MUST NOT BE USED AS ONE. It exists to make an
 * IDENTITY unique, not to make a secret unguessable. Anything needing
 * cryptographic randomness needs a real entropy source, which this part does
 * not have wired today. */
#if defined(CONFIG_TEST_RANDOM_GENERATOR) && !defined(CONFIG_ENTROPY_GENERATOR)

#include <zephyr/sys/util.h>

/* Survives a warm reset: Zephyr does not zero `.noinit`. That is the whole
 * trick for reset-to-reset uniqueness — the previous boot's state is still
 * here, and mixing it forward makes each boot differ from the last. At a COLD
 * start the same location holds whatever the SRAM powered up as, which differs
 * between parts and between power cycles. */
static uint32_t nros_rand_seed_carry __attribute__((section(".noinit")));
static uint32_t nros_rand_s[4];
static bool nros_rand_ready;

static uint32_t nros_rand_mix(uint32_t x) {
    /* splitmix32 — spreads a weak seed across all 32 bits before it becomes
     * PRNG state. Without this, two boots whose inputs differ in one low bit
     * produce visibly related streams. */
    x += 0x9e3779b9u;
    x = (x ^ (x >> 16)) * 0x21f0aaadu;
    x = (x ^ (x >> 15)) * 0x735a2d97u;
    return x ^ (x >> 15);
}

static void nros_rand_init(void) {
    /* Every independent thing this port can reach:
     *   - the carried `.noinit` word (previous boot, or cold-start SRAM noise)
     *   - a cycle counter, which is not constant across the reset paths
     *   - the uptime, for the case the cycle counter is coarse
     *   - the timer generator's own reading, which is at least not worse
     * None is a real entropy source and the comment above says so. Together
     * they satisfy what this issue asks: reset twice, get two ids. */
    uint32_t seed = nros_rand_seed_carry;
    seed = nros_rand_mix(seed ^ k_cycle_get_32());
    seed = nros_rand_mix(seed ^ (uint32_t)k_uptime_get_32());
    seed = nros_rand_mix(seed ^ sys_rand32_get());

    /* Carry a DIFFERENT value forward than the one seeding this boot, so a
     * reset that happens before any random is drawn still moves the state. */
    nros_rand_seed_carry = nros_rand_mix(seed ^ 0xa5a5a5a5u);

    for (int i = 0; i < 4; i++) {
        seed = nros_rand_mix(seed);
        nros_rand_s[i] = seed;
    }
    /* An all-zero xoshiro state is a fixed point and stays zero forever. */
    if ((nros_rand_s[0] | nros_rand_s[1] | nros_rand_s[2] | nros_rand_s[3]) == 0u) {
        nros_rand_s[0] = 0x9e3779b9u;
        nros_rand_s[1] = 0x243f6a88u;
        nros_rand_s[2] = 0xb7e15162u;
        nros_rand_s[3] = 0xdeadbeefu;
    }
    nros_rand_ready = true;
}

/* xoshiro128** — small, fast, and well distributed. Not cryptographic. */
static uint32_t nros_rand_u32(void) {
    if (!nros_rand_ready) {
        nros_rand_init();
    }
    const uint32_t r = nros_rand_s[1] * 5u;
    const uint32_t result = ((r << 7) | (r >> 25)) * 9u;
    const uint32_t t = nros_rand_s[1] << 9;
    nros_rand_s[2] ^= nros_rand_s[0];
    nros_rand_s[3] ^= nros_rand_s[1];
    nros_rand_s[1] ^= nros_rand_s[2];
    nros_rand_s[0] ^= nros_rand_s[3];
    nros_rand_s[2] ^= t;
    nros_rand_s[3] = (nros_rand_s[3] << 11) | (nros_rand_s[3] >> 21);
    return result;
}

#define NROS_RAND_U32() nros_rand_u32()

#else /* a real entropy source, or a generator this port should not second-guess */

#define NROS_RAND_U32() sys_rand32_get()

#endif

uint8_t nros_platform_random_u8(void) {
    return (uint8_t)NROS_RAND_U32();
}
uint16_t nros_platform_random_u16(void) {
    return (uint16_t)NROS_RAND_U32();
}
uint32_t nros_platform_random_u32(void) {
    return NROS_RAND_U32();
}

uint64_t nros_platform_random_u64(void) {
    uint64_t hi = NROS_RAND_U32();
    uint64_t lo = NROS_RAND_U32();
    return (hi << 32) | lo;
}

void nros_platform_random_fill(void* buf, size_t len) {
#if defined(CONFIG_TEST_RANDOM_GENERATOR) && !defined(CONFIG_ENTROPY_GENERATOR)
    /* Byte-wise from the same stream, so `fill` cannot disagree with the
     * scalar draws about which generator is in use. Filling from
     * `sys_rand_get` here while the scalars used the seeded PRNG is exactly
     * how a zid ends up deterministic while everything else looks fine. */
    uint8_t* p = (uint8_t*)buf;
    size_t i = 0;
    while (i < len) {
        uint32_t v = nros_rand_u32();
        size_t n = (len - i) < 4u ? (len - i) : 4u;
        for (size_t k = 0; k < n; k++) {
            p[i + k] = (uint8_t)(v >> (8u * k));
        }
        i += n;
    }
#else
    sys_rand_get(buf, len);
#endif
}

/* ---- Wall clock ---- */

/* The wall clock IS the SNTP epoch above (issue 0758), in the unit this
 * symbol speaks. It used to be a hard `return 0`, which left the epoch
 * reachable only through `nros_platform_epoch_us`: every reader of the wall
 * clock -- `rcl_clock_get_now(SYSTEM_TIME)`, `rclcpp::Clock().now()`,
 * `nros_core::Clock::system()`, the executor's `default_epoch_us` -- reads
 * THIS symbol, so an image that had acquired its epoch still read 0 (and fell
 * back to boot-relative time) everywhere a caller asked for the wall. The
 * consumer case: autoware-safety-island's Zephyr island stamped its
 * `/system/emergency/hazard_lights_cmd` boot-relative, and Autoware's
 * vehicle_cmd_gate kept its previous, later-stamped command, so the hazard
 * lights never came on during an MRM.
 *
 * Without an epoch (CONFIG_SNTP off, or the server did not answer) this is
 * still 0, which the ABI defines as "no wall clock here". */
uint64_t nros_platform_time_now_ns(void) {
    return nros_platform_epoch_us() * 1000ULL;
}

/* ---- Tasks ---- */

#ifdef CONFIG_POSIX_API

int nros_zephyr_task_create(pthread_t* thread, void* (*entry)(void*), void* arg);

void nros_platform_task_attr_init(nros_platform_task_attr_t* attr) {
    if (attr == NULL) {
        return;
    }
    memset(attr, 0, sizeof(*attr));
    attr->priority = INT32_MIN;
    attr->core = -1;
}

/* issue 0852 — the band -> native map for this port, and the ONLY place this
 * port decides a direction (per the `priority` contract in <nros/platform.h>).
 *
 * SCHED_RR, NOT SCHED_FIFO, and that is the load-bearing choice.
 *
 * Zephyr's POSIX layer splits the two policies across its two priority bands
 * (`lib/posix/options/pthread_sched.h`):
 *
 *     SCHED_FIFO           -> COOPERATIVE, max CONFIG_NUM_COOP_PRIORITIES - 1
 *     SCHED_RR/SCHED_OTHER -> PREEMPTIBLE, max CONFIG_NUM_PREEMPT_PRIORITIES - 1
 *
 * A cooperative thread is never preempted. The task this issue is about spent
 * its life in a `uart_poll_in` busy-poll (retired, phase-521 W6: the serial
 * read now waits on the RX interrupt's ring), so making it cooperative would hand
 * it the CPU until it blocks — `k_yield()` from a coop thread does not drop
 * below its own priority, so the executor (preemptible) would not run at all
 * between frames. Trading a 20 ms starvation of the reader for an unbounded
 * starvation of everything else is not a fix. The posix port picks SCHED_FIFO
 * because on Linux that is simply "the real-time policy"; on Zephyr the same
 * constant means something different, which is exactly the per-port direction
 * decision this function exists to make.
 *
 * Within SCHED_RR the direction matches the band: higher is more urgent, and
 * `posix_to_zephyr_priority` inverts it into Zephyr's lower-is-more-urgent
 * numbering. So the map is a plain linear scale onto what the policy reports.
 *
 * A RAW value is clamped rather than passed through to fail. Zephyr validates
 * `sched_priority` against the policy's range and rejects anything outside it,
 * so an out-of-range raw number does not arrive as a loud error — it arrives as
 * a silently inherited priority, which is the very failure mode issue 0852 was.
 * `zpico_posix_set_priority` already clamps for the same reason.
 *
 * Returns < 0 for "no priority requested", read by the caller as "leave it
 * inherited". */
static int nros_zephyr_native_priority(int32_t priority) {
    if (priority == NROS_PLATFORM_PRIORITY_INHERIT) {
        return -1;
    }
#if defined(CONFIG_POSIX_PRIORITY_SCHEDULING)
    int lo = sched_get_priority_min(SCHED_RR);
    int hi = sched_get_priority_max(SCHED_RR);
    if (lo < 0 || hi <= lo) {
        return -1;
    }
    int want;
    if (NROS_PLATFORM_PRIORITY_IS_RAW(priority)) {
        want = (int)NROS_PLATFORM_PRIORITY_RAW_VALUE(priority);
    } else if (priority >= 0) {
        int32_t band =
            priority > NROS_PLATFORM_PRIORITY_MAX ? NROS_PLATFORM_PRIORITY_MAX : priority;
        want = lo + (int)(((int64_t)band * (hi - lo)) / NROS_PLATFORM_PRIORITY_MAX);
    } else {
        return -1;
    }
    if (want < lo) want = lo;
    if (want > hi) want = hi;
    return want;
#else
    /* No POSIX scheduling option in this image: nothing can be asked for, and
     * pretending otherwise would put us back to a silently dropped attribute. */
    (void)priority;
    return -1;
#endif
}

int nros_zephyr_task_create_prio(pthread_t* thread, void* (*entry)(void*), void* arg,
                                 int native_priority, const char* name);

int8_t nros_platform_task_init(void* task, void* attr, void* (*entry)(void*), void* arg) {
    /* phase-364 W1 — see the posix port: INVALID for a caller-side
     * impossibility, NOMEM for a refused create (this port reaches Zephyr's
     * pthread layer, so it inherits EAGAIN-on-exhaustion semantics). */
    if (task == NULL || entry == NULL) return NROS_PLATFORM_RET_INVALID;

    /* phase-364 W3 — `attr` is accepted rather than ignored, but only the
     * fields this port can honour are read.
     *
     * Zephyr's native `k_thread_create` needs a `K_THREAD_STACK_DEFINE` region,
     * which carries MPU alignment requirements a caller cannot satisfy with a
     * plain allocation. This port therefore goes through Zephyr's POSIX layer,
     * where the stack comes from `CONFIG_PTHREAD_DYNAMIC_STACK` — so a
     * requested `stack_bytes` cannot be applied here and is deliberately not
     * silently pretended to be. A caller needing an exact Zephyr stack should
     * declare the thread in the image, which is the Zephyr-native answer. */
    const nros_platform_task_attr_t* a = (const nros_platform_task_attr_t*)attr;

    /* issue 0852 — `priority` IS honoured. It used to be discarded along with
     * `stack_bytes`, under the one comment above, but the reasoning that
     * justifies dropping the stack does not reach the priority: this port goes
     * through Zephyr's POSIX layer, `CONFIG_POSIX_PRIORITY_SCHEDULING` gives it
     * `pthread_attr_setschedparam`, and there is no alignment constraint in the
     * way. Accepting a priority and silently dropping it is the failure
     * RFC-0079 is about, and it cost issue 0852 six wrong hypotheses. */
    int native =
        nros_zephyr_native_priority(a != NULL ? a->priority : NROS_PLATFORM_PRIORITY_INHERIT);

    /* `name` IS honoured, for the same reason `priority` above is.
     *
     * This is issue 0852 one field over. The ABI defines `name` as "Task name
     * for the kernel's own tables and crash dumps", every caller already
     * supplies one -- `PlatformTask::spawn_with` fills `attr.name`, and the
     * C++ sched task spawn builds "nros-<sched task>" for it -- and the FreeRTOS port
     * passes it straight to `xTaskCreate`. Only this port dropped it, and
     * Zephyr is not a kernel with no name concept: CONFIG_THREAD_NAME and
     * `k_thread_name_set` have been there all along.
     *
     * The cost was paid in diagnosis, not in behaviour. In a CTF capture from
     * an FVP the nano-ros threads appear as `unknown (0x00281cc0)` and can
     * only be told apart by stack base -- one of them holding 13.7% of the
     * core with nothing to say what it was -- while the identical code on
     * FreeRTOS traces as `nros_app` and `nros_sched_task@1`. */
    const char* name = (a != NULL) ? a->name : NULL;

    return nros_zephyr_task_create_prio((pthread_t*)task, entry, arg, native, name) == 0
               ? NROS_PLATFORM_RET_OK
               : NROS_PLATFORM_RET_NOMEM;
}

int8_t nros_platform_task_join(void* task) {
    if (task == NULL) return -1;
    return pthread_join(*(pthread_t*)task, NULL) == 0 ? 0 : -1;
}

int8_t nros_platform_task_detach(void* task) {
    if (task == NULL) return -1;
    return pthread_detach(*(pthread_t*)task) == 0 ? 0 : -1;
}

int8_t nros_platform_task_cancel(void* task) {
    if (task == NULL) return -1;
    return pthread_cancel(*(pthread_t*)task) == 0 ? 0 : -1;
}

void nros_platform_task_exit(void) {
    pthread_exit(NULL);
}

void nros_platform_task_free(void** task) {
    (void)task; /* caller-owned pthread_t storage */
}

/* phase-360 W5 follow-up — the probe lives WITH the implementation that owns
 * the storage. It used to sit outside every arm and hardcode `pthread_t`, so
 * the non-POSIX builds (the default for these fixtures since issue 0566) could
 * not compile it at all: the type is not declared there. A size stated in one
 * place and allocated in another is issue 0570's trap in the mechanism built to
 * avoid it. */
size_t nros_platform_task_storage_size(void) {
    return sizeof(pthread_t);
}

size_t nros_platform_task_storage_align(void) {
    return _Alignof(pthread_t);
}
/* phase-364 W2 (RFC-0076 D1) — opaque-storage sizing for the lock family, the
 * siblings of the `wake` and `task` probes.
 *
 * Two forms because callers need two. A Rust or otherwise-dynamic caller asks
 * at RUNTIME and allocates; zenoh-pico embeds `_z_mutex_t` BY VALUE and needs
 * the number at COMPILE time, which a function call cannot provide. The
 * `_Static_assert`s below are what stop the two from drifting: the macro and
 * the type are checked against each other in the port that owns both, so a
 * wrong macro is a compile error here rather than a buffer overrun in a
 * consumer.
 *
 * This replaces a hand-computed table in `zpico-sys` that guessed OTHER
 * platforms' struct sizes with `≈` and a "2× safety margin". */
size_t nros_platform_mutex_storage_size(void) {
    return sizeof(pthread_mutex_t);
}
size_t nros_platform_mutex_storage_align(void) {
    return _Alignof(pthread_mutex_t);
}
size_t nros_platform_mutex_rec_storage_size(void) {
    return sizeof(pthread_mutex_t);
}
size_t nros_platform_mutex_rec_storage_align(void) {
    return _Alignof(pthread_mutex_t);
}
size_t nros_platform_condvar_storage_size(void) {
    return sizeof(pthread_cond_t);
}
size_t nros_platform_condvar_storage_align(void) {
    return _Alignof(pthread_cond_t);
}

_Static_assert(NROS_PLATFORM_MUTEX_STORAGE_SIZE >= sizeof(pthread_mutex_t),
               "NROS_PLATFORM_MUTEX_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE >= sizeof(pthread_mutex_t),
               "NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_CONDVAR_STORAGE_SIZE >= sizeof(pthread_cond_t),
               "NROS_PLATFORM_CONDVAR_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_TASK_STORAGE_SIZE >= sizeof(pthread_t),
               "NROS_PLATFORM_TASK_STORAGE_SIZE too small for this port");

/* ---- Mutex ---- */

int8_t nros_platform_mutex_init(void* m) {
    if (m == NULL) return -1;
    return pthread_mutex_init((pthread_mutex_t*)m, NULL) == 0 ? 0 : -1;
}

int8_t nros_platform_mutex_drop(void* m) {
    if (m == NULL) return 0;
    return pthread_mutex_destroy((pthread_mutex_t*)m) == 0 ? 0 : -1;
}

int8_t nros_platform_mutex_lock(void* m) {
    if (m == NULL) return -1;
    return pthread_mutex_lock((pthread_mutex_t*)m) == 0 ? 0 : -1;
}

int8_t nros_platform_mutex_try_lock(void* m) {
    if (m == NULL) return -1;
    int rc = pthread_mutex_trylock((pthread_mutex_t*)m);
    if (rc == 0) return 0;
    if (rc == EBUSY) return 1;
    return -1;
}

int8_t nros_platform_mutex_unlock(void* m) {
    if (m == NULL) return -1;
    return pthread_mutex_unlock((pthread_mutex_t*)m) == 0 ? 0 : -1;
}

int8_t nros_platform_mutex_rec_init(void* m) {
    if (m == NULL) return -1;
    pthread_mutexattr_t attr;
    if (pthread_mutexattr_init(&attr) != 0) return -1;
    if (pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE) != 0) {
        (void)pthread_mutexattr_destroy(&attr);
        return -1;
    }
    int rc = pthread_mutex_init((pthread_mutex_t*)m, &attr);
    (void)pthread_mutexattr_destroy(&attr);
    return rc == 0 ? 0 : -1;
}
int8_t nros_platform_mutex_rec_drop(void* m) {
    return nros_platform_mutex_drop(m);
}
int8_t nros_platform_mutex_rec_lock(void* m) {
    return nros_platform_mutex_lock(m);
}
int8_t nros_platform_mutex_rec_try_lock(void* m) {
    return nros_platform_mutex_try_lock(m);
}
int8_t nros_platform_mutex_rec_unlock(void* m) {
    return nros_platform_mutex_unlock(m);
}

/* ---- Condvars ---- */

int8_t nros_platform_condvar_init(void* cv) {
    if (cv == NULL) return -1;
    pthread_condattr_t attr;
    if (pthread_condattr_init(&attr) != 0) return -1;
    (void)pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    int rc = pthread_cond_init((pthread_cond_t*)cv, &attr);
    (void)pthread_condattr_destroy(&attr);
    return rc == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_drop(void* cv) {
    if (cv == NULL) return 0;
    return pthread_cond_destroy((pthread_cond_t*)cv) == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_signal(void* cv) {
    if (cv == NULL) return -1;
    return pthread_cond_signal((pthread_cond_t*)cv) == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_signal_all(void* cv) {
    if (cv == NULL) return -1;
    return pthread_cond_broadcast((pthread_cond_t*)cv) == 0 ? 0 : -1;
}

/* Phase 124.B.7.a — ISR-safe signal.
 *
 * Zephyr's k_condvar_signal documents that it MAY be called from
 * ISR context (the doc is split — newer kernels enforce thread
 * context). Use k_condvar_signal directly; if a backend exercises
 * the ISR path on a kernel build that rejects it, we'll need a
 * dedicated k_sem fallback. Track in the platform integration
 * tests. */
int8_t nros_platform_condvar_signal_from_isr(void* cv) {
    if (cv == NULL) return -1;
    return pthread_cond_signal((pthread_cond_t*)cv) == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_wait_until(void* cv, void* m, uint64_t abstime_ms) {
    if (cv == NULL || m == NULL) return -1;
    struct timespec ts = {
        .tv_sec = (time_t)(abstime_ms / 1000U),
        .tv_nsec = (long)((abstime_ms % 1000U) * 1000000U),
    };
    int rc = pthread_cond_timedwait((pthread_cond_t*)cv, (pthread_mutex_t*)m, &ts);
    if (rc == 0) return 0;
    if (rc == ETIMEDOUT) return 1;
    return -1;
}

#else

/* Issue 0566 — the non-POSIX arm used to stub ~20 functions to -1, on a
 * kernel that has all of these natively. A -1 nobody checks is worse than
 * no implementation at all: it hands the caller a mutex that does not
 * lock. These are now backed by `k_mutex` / `k_condvar` / `k_thread`.
 *
 * Storage: the ABI's objects are caller-provided and opaque, and the
 * smallest consumer on this platform sizes them from `pthread_mutex_t`
 * (a `uint32_t`), which cannot hold a `struct k_mutex` inline. So the
 * caller's storage holds a POINTER to a heap-allocated kernel object —
 * the same shape the FreeRTOS port uses for its `SemaphoreHandle_t`.
 * That needs storage of at least `sizeof(void *)`, which every caller
 * provides on this 32-bit ABI. */

#define NROS_Z_HANDLE(ptr) (*(void**)(ptr))

/* Issue 2032 — the opaque-storage probes, for this arm's shape: the caller's
 * storage holds one handle, so every lock object needs a pointer's worth.
 * This arm had none of them, and a caller that asked (the native level
 * runner, phase-509 P10) did not fail here: on `native_sim` the linker
 * found the POSIX port's `platform.o` inside the XRCE shim's archive, pulled
 * it for this one symbol, and collided on the other 56. */
size_t nros_platform_mutex_storage_size(void) {
    return sizeof(void*);
}
size_t nros_platform_mutex_storage_align(void) {
    return _Alignof(void*);
}
size_t nros_platform_mutex_rec_storage_size(void) {
    return sizeof(void*);
}
size_t nros_platform_mutex_rec_storage_align(void) {
    return _Alignof(void*);
}
size_t nros_platform_condvar_storage_size(void) {
    return sizeof(void*);
}
size_t nros_platform_condvar_storage_align(void) {
    return _Alignof(void*);
}

_Static_assert(NROS_PLATFORM_MUTEX_STORAGE_SIZE >= sizeof(void*),
               "NROS_PLATFORM_MUTEX_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE >= sizeof(void*),
               "NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_CONDVAR_STORAGE_SIZE >= sizeof(void*),
               "NROS_PLATFORM_CONDVAR_STORAGE_SIZE too small for this port");

/* Issue 2032 — the same defaults the POSIX arm fills: no priority, no core. */
void nros_platform_task_attr_init(nros_platform_task_attr_t* attr) {
    if (attr == NULL) {
        return;
    }
    memset(attr, 0, sizeof(*attr));
    attr->priority = INT32_MIN;
    attr->core = -1;
}

int8_t nros_platform_mutex_init(void* m) {
    if (m == NULL) return -1;
    /* RFC-0034 D6 -- allocations here go through `nros_platform_alloc`, NOT
     * `k_malloc` directly. On Zephyr both reach `_system_heap` today, so the
     * distinction looks cosmetic; it is not. The funnel is what lets the arena's
     * ALGORITHM be swapped (a constant-time allocator for the real-time sched task)
     * without hunting every allocation site in the tree. A direct `k_malloc` here
     * would keep allocating from the kernel heap after the funnel moved, silently
     * splitting the one arena D6 exists to keep whole. */
    struct k_mutex* mu = nros_platform_alloc(sizeof(struct k_mutex));
    if (mu == NULL) return -1;
    if (k_mutex_init(mu) != 0) {
        nros_platform_dealloc(mu);
        return -1;
    }
    NROS_Z_HANDLE(m) = mu;
    return 0;
}

int8_t nros_platform_mutex_drop(void* m) {
    if (m == NULL) return 0;
    struct k_mutex* mu = NROS_Z_HANDLE(m);
    if (mu == NULL) return 0;
    nros_platform_dealloc(mu);
    NROS_Z_HANDLE(m) = NULL;
    return 0;
}

int8_t nros_platform_mutex_lock(void* m) {
    if (m == NULL) return -1;
    struct k_mutex* mu = NROS_Z_HANDLE(m);
    if (mu == NULL) return -1;
    return k_mutex_lock(mu, K_FOREVER) == 0 ? 0 : -1;
}

int8_t nros_platform_mutex_try_lock(void* m) {
    if (m == NULL) return -1;
    struct k_mutex* mu = NROS_Z_HANDLE(m);
    if (mu == NULL) return -1;
    /* 0 = acquired, 1 = would block (ABI's `try` contract), -1 = error. */
    int rc = k_mutex_lock(mu, K_NO_WAIT);
    if (rc == 0) return 0;
    if (rc == -EBUSY) return 1;
    return -1;
}

int8_t nros_platform_mutex_unlock(void* m) {
    if (m == NULL) return -1;
    struct k_mutex* mu = NROS_Z_HANDLE(m);
    if (mu == NULL) return -1;
    return k_mutex_unlock(mu) == 0 ? 0 : -1;
}

/* `k_mutex` is recursive for the owning thread (`lock_count`, see
 * zephyr/kernel/mutex.c), which is exactly what the ABI requires of
 * `mutex_rec_*` — zenoh-pico deadlocks on a non-recursive one. */
int8_t nros_platform_mutex_rec_init(void* m) {
    return nros_platform_mutex_init(m);
}
int8_t nros_platform_mutex_rec_drop(void* m) {
    return nros_platform_mutex_drop(m);
}
int8_t nros_platform_mutex_rec_lock(void* m) {
    return nros_platform_mutex_lock(m);
}
int8_t nros_platform_mutex_rec_try_lock(void* m) {
    return nros_platform_mutex_try_lock(m);
}
int8_t nros_platform_mutex_rec_unlock(void* m) {
    return nros_platform_mutex_unlock(m);
}

int8_t nros_platform_condvar_init(void* cv) {
    if (cv == NULL) return -1;
    struct k_condvar* c = nros_platform_alloc(sizeof(struct k_condvar));
    if (c == NULL) return -1;
    if (k_condvar_init(c) != 0) {
        nros_platform_dealloc(c);
        return -1;
    }
    NROS_Z_HANDLE(cv) = c;
    return 0;
}

int8_t nros_platform_condvar_drop(void* cv) {
    if (cv == NULL) return 0;
    struct k_condvar* c = NROS_Z_HANDLE(cv);
    if (c == NULL) return 0;
    nros_platform_dealloc(c);
    NROS_Z_HANDLE(cv) = NULL;
    return 0;
}

int8_t nros_platform_condvar_signal(void* cv) {
    if (cv == NULL) return -1;
    struct k_condvar* c = NROS_Z_HANDLE(cv);
    if (c == NULL) return -1;
    return k_condvar_signal(c) == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_signal_all(void* cv) {
    if (cv == NULL) return -1;
    struct k_condvar* c = NROS_Z_HANDLE(cv);
    if (c == NULL) return -1;
    return k_condvar_broadcast(c) >= 0 ? 0 : -1;
}

/* Issue 2032 — the ISR-safe signal, as the POSIX arm gives it: Zephyr's
 * `k_condvar_signal` is the same call from either context. */
int8_t nros_platform_condvar_signal_from_isr(void* cv) {
    return nros_platform_condvar_signal(cv);
}

/* Issue 1907 -- a condvar wait requires the caller to hold `m` exactly once.
 * `k_mutex` is recursive and `k_condvar_wait` unlocks it ONCE
 * (kernel/condvar.c), so a caller holding it twice would keep it across the
 * wait, and every signaller would block on it for good. Refused instead, so
 * the caller gets an error rather than a deadlock. */
static bool nros_zephyr_held_once(const struct k_mutex* mu) {
    return mu->owner == k_current_get() && mu->lock_count == 1U;
}

int8_t nros_platform_condvar_wait_until(void* cv, void* m, uint64_t abstime_ms) {
    if (cv == NULL || m == NULL) return -1;
    struct k_condvar* c = NROS_Z_HANDLE(cv);
    struct k_mutex* mu = NROS_Z_HANDLE(m);
    if (c == NULL || mu == NULL) return -1;
    if (!nros_zephyr_held_once(mu)) return -1;
    /* `abstime_ms` is on the same monotonic epoch as the platform clock;
     * k_condvar_wait takes a RELATIVE timeout. */
    uint64_t now_ms = nros_platform_clock_ns() / 1000000ULL;
    k_timeout_t rel = (abstime_ms > now_ms) ? K_MSEC((uint32_t)(abstime_ms - now_ms)) : K_NO_WAIT;
    int rc = k_condvar_wait(c, mu, rel);
    if (rc == 0) return 0;
    if (rc == -EAGAIN) return 1; /* timed out — the ABI's `1` */
    return -1;
}

/* Tasks need a stack, and a dynamically-created thread needs
 * CONFIG_DYNAMIC_THREAD to allocate one. Where that is unavailable this
 * still cannot spawn — but it says so at the call rather than pretending,
 * and mutexes/condvars above no longer go down with it. */
#if defined(CONFIG_DYNAMIC_THREAD) && defined(CONFIG_THREAD_STACK_INFO)

/* phase-412 — this read `NROS_ZEPHYR_TASK_STACK_SIZE`, a spelling nothing
 * defined: CONFIG_NROS_ZEPHYR_TASK_STACK_BYTES reaches C as
 * NROS_ZEPHYR_STACK_SIZE (zephyr/CMakeLists.txt), which is what the shim's task
 * pool reads. So the Kconfig knob that documents itself as "the stack given to
 * every task nano-ros creates on Zephyr" never reached this path. Read the
 * delivered name; 4096 stays the default when the knob is 0 (unset). */
#ifdef NROS_ZEPHYR_STACK_SIZE
#define NROS_Z_TASK_STACK_SIZE NROS_ZEPHYR_STACK_SIZE
#else
#define NROS_Z_TASK_STACK_SIZE 4096
#endif

struct nros_z_task {
    struct k_thread thread;
    k_thread_stack_t* stack;
    void* (*entry)(void*);
    void* arg;
};

static void nros_z_task_trampoline(void* p1, void* p2, void* p3) {
    (void)p2;
    (void)p3;
    struct nros_z_task* t = (struct nros_z_task*)p1;
    (void)t->entry(t->arg);
}

int8_t nros_platform_task_init(void* task, void* attr, void* (*entry)(void*), void* arg) {
    /* Only `name` is read here. `priority` and `stack_bytes` remain unhandled
     * on this path -- it hardcodes K_PRIO_PREEMPT(5) and
     * NROS_Z_TASK_STACK_SIZE -- which is a separate gap and is left
     * alone rather than half-fixed. This path is the non-CONFIG_POSIX_API
     * build and is not the one CI exercises. */
    const nros_platform_task_attr_t* a = (const nros_platform_task_attr_t*)attr;
    if (task == NULL || entry == NULL) return -1;
    struct nros_z_task* t = nros_platform_alloc(sizeof(struct nros_z_task));
    if (t == NULL) return -1;
    t->stack = k_thread_stack_alloc(NROS_Z_TASK_STACK_SIZE, 0);
    if (t->stack == NULL) {
        nros_platform_dealloc(t);
        return -1;
    }
    t->entry = entry;
    t->arg = arg;
    k_thread_create(&t->thread, t->stack, NROS_Z_TASK_STACK_SIZE, nros_z_task_trampoline, t, NULL,
                    NULL, K_PRIO_PREEMPT(5), 0, K_NO_WAIT);
    /* Best-effort, as on the POSIX path: an unnamed thread is what this did
     * before, so a refusal must not fail the spawn. */
    if (a != NULL && a->name != NULL) {
        (void)k_thread_name_set(&t->thread, a->name);
    }
    NROS_Z_HANDLE(task) = t;
    return 0;
}

int8_t nros_platform_task_join(void* task) {
    if (task == NULL) return -1;
    struct nros_z_task* t = NROS_Z_HANDLE(task);
    if (t == NULL) return -1;
    return k_thread_join(&t->thread, K_FOREVER) == 0 ? 0 : -1;
}

int8_t nros_platform_task_detach(void* task) {
    (void)task; /* Zephyr threads need no detach; storage is freed by _free. */
    return 0;
}

int8_t nros_platform_task_cancel(void* task) {
    if (task == NULL) return -1;
    struct nros_z_task* t = NROS_Z_HANDLE(task);
    if (t == NULL) return -1;
    k_thread_abort(&t->thread);
    return 0;
}

void nros_platform_task_exit(void) {
    k_thread_abort(k_current_get());
}

void nros_platform_task_free(void** task) {
    if (task == NULL || *task == NULL) return;
    struct nros_z_task* t = (struct nros_z_task*)*task;
    if (t->stack != NULL) {
        (void)k_thread_stack_free(t->stack);
    }
    nros_platform_dealloc(t);
    *task = NULL;
}

/* The k_thread-backed storage this arm actually allocates. */
size_t nros_platform_task_storage_size(void) {
    return sizeof(struct nros_z_task);
}

size_t nros_platform_task_storage_align(void) {
    return _Alignof(struct nros_z_task);
}

#else /* no CONFIG_DYNAMIC_THREAD */

int8_t nros_platform_task_init(void* task, void* attr, void* (*entry)(void*), void* arg) {
    (void)task;
    (void)attr;
    (void)entry;
    (void)arg;
    /* Needs CONFIG_POSIX_API, or CONFIG_DYNAMIC_THREAD +
     * CONFIG_THREAD_STACK_INFO for a dynamically allocated stack. */
    return -1;
}
int8_t nros_platform_task_join(void* task) {
    (void)task;
    return -1;
}
int8_t nros_platform_task_detach(void* task) {
    (void)task;
    return -1;
}
int8_t nros_platform_task_cancel(void* task) {
    (void)task;
    return -1;
}
void nros_platform_task_exit(void) {}
void nros_platform_task_free(void** task) {
    (void)task;
}

/* This arm cannot start a task at all (`task_init` returns -1), so there is no
 * storage to size. Zero is the honest answer, not a guess that would let a
 * caller allocate for a task it can never create. */
size_t nros_platform_task_storage_size(void) {
    return 0;
}
size_t nros_platform_task_storage_align(void) {
    return 1;
}

#endif /* CONFIG_DYNAMIC_THREAD */

#endif

/* ============================================================
 *   Wake primitive (Phase 130)
 *
 *   Binary semaphore backed by `k_sem`. Bypasses libc pthread
 *   so the executor's spin_once wake is not subject to the
 *   Zephyr libc `pthread_cond_timedwait` deadline-hang
 *   (Phase 127.C.4). `k_sem_give` is ISR-safe per Zephyr spec.
 *   Available unconditionally — `k_sem` ships in every Zephyr
 *   kernel build, no Kconfig gate.
 * ============================================================ */

/* phase-521 W4 (RFC-0113 D4) — the handle park needs something `zsock_poll`
 * can wait on beside the sockets, and a `k_sem` is not a file descriptor. So
 * where the image has sockets and ZVFS eventfds, the wake object carries an
 * eventfd, made on the first handle park only (an executor that never parks
 * on a handle costs no eventfd: `CONFIG_ZVFS_EVENTFD_MAX` is small), and
 * `signal` bumps it after its give. A NON-BLOCKING eventfd write is a
 * spinlock and a `k_poll_signal_raise`, so it is ISR-safe, which keeps
 * `signal_from_isr` honest.
 *
 * `sem` stays the first member: every park that is not a handle park still
 * waits on it alone. */
#if defined(CONFIG_NET_SOCKETS) && defined(CONFIG_ZVFS_EVENTFD)
#define NROS_ZEPHYR_HANDLE_PARK 1
#include <zephyr/net/socket.h>
#include <zephyr/zvfs/eventfd.h>
#endif

typedef struct {
    struct k_sem sem;
#ifdef NROS_ZEPHYR_HANDLE_PARK
    /* -1 until made. Written once by the one waiter, read by `signal` from
     * any context, hence atomic. */
    atomic_t efd;
#endif
} nros_zephyr_wake_t;

int8_t nros_platform_wake_init(void* w) {
    if (w == NULL) return -1;
    nros_zephyr_wake_t* wp = (nros_zephyr_wake_t*)w;
    k_sem_init(&wp->sem, 0u, 1u);
#ifdef NROS_ZEPHYR_HANDLE_PARK
    atomic_set(&wp->efd, -1);
#endif
    return 0;
}

int8_t nros_platform_wake_drop(void* w) {
    /* k_sem has no destructor; reset to a known-empty state so any
     * stale waiter (impossible if the caller respects ownership)
     * sees -EAGAIN on the next take. */
    if (w == NULL) return 0;
    nros_zephyr_wake_t* wp = (nros_zephyr_wake_t*)w;
#ifdef NROS_ZEPHYR_HANDLE_PARK
    int efd = (int)atomic_set(&wp->efd, -1);
    if (efd >= 0) zsock_close(efd);
#endif
    k_sem_reset(&wp->sem);
    return 0;
}

/* phase-474 I11 -- the wait ends on the tick boundary `timeout_ms` after the
 * CURRENT tick, not one tick later. A relative `K_MSEC(n)` adds a tick so the
 * wait is never shorter than n ms from a point inside the current tick, which
 * makes every wait n+1 ticks from that tick's start: the executor's release
 * grid (anchored on the tick clock, `k_uptime_ticks`) was then released one
 * whole tick late on every period. The absolute form expires on tick
 * `now + n`, i.e. between n-1 and n ticks of wall time; a wait that ends
 * early is harmless to the executor, which re-parks for the rest. */
int8_t nros_platform_wake_wait_ms(void* w, uint32_t timeout_ms) {
    if (w == NULL) return -1;
    k_timeout_t to;
    if (timeout_ms == 0u) {
        to = K_NO_WAIT;
    } else {
#ifdef CONFIG_TIMEOUT_64BIT
        to = K_TIMEOUT_ABS_TICKS(k_uptime_ticks() + (int64_t)k_ms_to_ticks_ceil64(timeout_ms));
#else
        to = K_MSEC(timeout_ms);
#endif
    }
    int rc = k_sem_take(&((nros_zephyr_wake_t*)w)->sem, to);
    if (rc == 0) return 0;
    if (rc == -EAGAIN) return 1;
    return -1;
}

/* A give, then (once a handle park has made it) one eventfd bump. The order
 * matters: a handle park takes the semaphore before it polls, so a give that
 * lands after that take is always followed by a bump the poll sees. */
static void nros_zephyr_wake_give(nros_zephyr_wake_t* wp) {
    k_sem_give(&wp->sem);
#ifdef NROS_ZEPHYR_HANDLE_PARK
    int efd = (int)atomic_get(&wp->efd);
    if (efd >= 0) (void)zvfs_eventfd_write(efd, 1);
#endif
}

int8_t nros_platform_wake_signal(void* w) {
    if (w == NULL) return -1;
    nros_zephyr_wake_give((nros_zephyr_wake_t*)w);
    return 0;
}

/* Issue 2706 — the same give as the thread signal, and interrupt-safe by
 * what it calls:
 * - `k_sem_give` is ISR-callable.
 * - The eventfd (made with `ZVFS_EFD_NONBLOCK`) takes the non-blocking path of
 *   `zvfs_eventfd_write`: an atomic fd-table lookup, a spinlock and
 *   `k_poll_signal_raise`, with no mutex. Only its error paths write `errno`
 *   (a bad fd, or a counter at its maximum), which a live wake object never
 *   reaches.
 * Reached by `tests/isr_wake_rtos.rs` on native_sim: a `k_timer` expiry,
 * which runs in the system clock's interrupt handler, triggers a guard while
 * the executor parks. */
int8_t nros_platform_wake_signal_from_isr(void* w) {
    if (w == NULL) return -1;
    nros_zephyr_wake_give((nros_zephyr_wake_t*)w);
    return 0;
}

size_t nros_platform_wake_storage_size(void) {
    return sizeof(nros_zephyr_wake_t);
}

size_t nros_platform_wake_storage_align(void) {
    return __alignof__(nros_zephyr_wake_t);
}

/* phase-436 W7 — a `ParkUntilFn` for Zephyr, at MICROSECOND resolution.
 *
 * `nros_platform_wake_wait_ms` above already does this job, but its exported
 * signature is `uint32_t timeout_ms`, so the ABI — not the kernel — is what
 * floors every wait at a millisecond. `k_sem_take` takes a generic
 * `k_timeout_t` and `K_USEC` is as available as `K_MSEC`; this exists to stop
 * throwing that resolution away (issue 1242).
 *
 * `w` MUST be the executor's own wake object (`nros_cpp_executor_wake_handle`),
 * not a fresh semaphore. The backend's listener signals THAT one, so a park on
 * anything else cannot be broken by data arriving — and `spin_once` drops its
 * transport drain to non-blocking once a port has parked, which would turn an
 * unbreakable park into a full deadline slept with data already waiting.
 * That is worse than not parking at all.
 *
 * Contract, matching `ParkUntilFn`: 0 = signalled, 1 = deadline expired,
 * -1 = cannot park. */
int8_t nros_platform_wake_park_until_us(void* w, uint64_t deadline_us) {
    if (w == NULL) return -1;
    k_timeout_t to = (deadline_us == 0u) ? K_NO_WAIT : K_USEC((int64_t)deadline_us);
    int rc = k_sem_take(&((nros_zephyr_wake_t*)w)->sem, to);
    if (rc == 0) return 0;
    if (rc == -EAGAIN) return 1;
    return -1;
}

/* The finest park this port can actually express, in microseconds.
 *
 * The kernel rounds a `K_USEC` request up to whole ticks, so the tick period
 * is the real floor — NOT the millisecond the ABI signature suggests, and not
 * a constant the executor can assume (issue 1242: a hardcoded 1 ms was wrong
 * high on ThreadX and wrong low on POSIX). Rounded up, so a tick rate that
 * does not divide a second is never reported finer than it is. */
uint64_t nros_platform_wake_park_granularity_us(void) {
    uint64_t tick_us = (uint64_t)((1000000 + CONFIG_SYS_CLOCK_TICKS_PER_SEC - 1) /
                                  CONFIG_SYS_CLOCK_TICKS_PER_SEC);
#ifdef NROS_ZEPHYR_HANDLE_PARK
    /* Issue 2967 -- a handle park waits in `zsock_poll`, which takes whole
     * milliseconds, so on a tick finer than 1 ms the executor would size a
     * park (say 700 us) the poll cannot keep and wait 1 ms instead. Report
     * the coarser of the two whenever a handle park is possible. */
    if (tick_us < 1000) {
        return 1000;
    }
#endif
    return tick_us;
}

/* phase-521 W4 (RFC-0113 D3/D4) — the park over the wake object AND the RMW
 * sessions' sockets: what a sched task waits on when a session's readiness is a
 * zsock descriptor (XRCE over UDP). The same shape as the POSIX park, with an
 * eventfd where POSIX has a self-pipe.
 *
 * Chosen over Zephyr's socket service (`NET_SOCKET_SERVICE`, the Notify form):
 * that service is EXPERIMENTAL on the 3.7 line, its define macro changes
 * between 3.7 and 4.x, and its one dispatcher thread defaults to the LOWEST
 * preemptible priority, so a busy application sched task would delay every
 * session's wake behind it. Here the sched task waits on its own sockets at its own
 * priority, and nothing else runs on its behalf.
 *
 * `zsock_poll` takes milliseconds; the remainder is rounded UP, and the
 * kernel rounds to ticks anyway, which is the floor
 * `nros_platform_wake_park_granularity_us` reports. Without sockets or
 * eventfds this returns -1 and the executor keeps the semaphore park. */
#ifdef NROS_ZEPHYR_HANDLE_PARK
/* The most handles one park multiplexes: the executor's own cap, one per
 * session of a sched task, with room to spare. More is refused (-1), never
 * truncated, because a dropped handle is a missed wake. */
#define NROS_ZEPHYR_PARK_MAX_HANDLES 8

int8_t nros_platform_wake_park_handles_us(void *w, const int32_t *handles, size_t n,
                                          uint64_t deadline_us) {
    if (w == NULL || (n > 0 && handles == NULL) || n > NROS_ZEPHYR_PARK_MAX_HANDLES) {
        return -1;
    }
    nros_zephyr_wake_t *wp = (nros_zephyr_wake_t *)w;
    int efd = (int)atomic_get(&wp->efd);
    if (efd < 0) {
        efd = zvfs_eventfd(0, ZVFS_EFD_NONBLOCK);
        if (efd < 0) return -1;
        atomic_set(&wp->efd, efd);
    }
    /* A signal already given ends the park now. */
    if (k_sem_take(&wp->sem, K_NO_WAIT) == 0) return 0;

    struct zsock_pollfd pfds[1 + NROS_ZEPHYR_PARK_MAX_HANDLES];
    pfds[0].fd = efd;
    pfds[0].events = ZSOCK_POLLIN;
    for (size_t i = 0; i < n; ++i) {
        pfds[1 + i].fd = handles[i];
        pfds[1 + i].events = ZSOCK_POLLIN;
    }
    const int nfds = (int)(1 + n);
    const int64_t end_us = k_ticks_to_us_ceil64(k_uptime_ticks()) + (int64_t)deadline_us;

    for (;;) {
        const int64_t now_us = k_ticks_to_us_ceil64(k_uptime_ticks());
        const int64_t left_us = now_us >= end_us ? 0 : end_us - now_us;
        const int64_t left_ms = (left_us + 999) / 1000;
        for (int i = 0; i < nfds; ++i) pfds[i].revents = 0;
        int r = zsock_poll(pfds, nfds, left_ms > INT32_MAX ? INT32_MAX : (int)left_ms);
        if (r < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (r == 0) return 1;
        for (size_t i = 0; i < n; ++i) {
            if (pfds[1 + i].revents != 0) return 0;
        }
        if (pfds[0].revents != 0) {
            zvfs_eventfd_t v;
            (void)zvfs_eventfd_read(efd, &v);
            if (k_sem_take(&wp->sem, K_NO_WAIT) == 0) return 0;
            /* Stale: that give was already taken. Keep waiting. */
            if (left_us == 0) return 1;
        }
    }
}
#else
/* No sockets or no eventfds in this image: no OS handle for a park to
 * multiplex, and `nros_platform_udp_readiness_handle` answers -1 to match.
 * -1 tells the executor to keep the park it has. */
int8_t nros_platform_wake_park_handles_us(void *w, const int32_t *handles, size_t n,
                                          uint64_t deadline_us) {
    (void) w;
    (void) handles;
    (void) n;
    (void) deadline_us;
    return -1;
}
#endif

/* phase-359 W10 — opaque-storage sizing for `task`, the sibling of the wake
 * probes above. `task_init`'s contract says the implementor decides the size;
 * these let a caller ASK instead of hard-coding it (issue 0570's trap). */

/* ============================================================
 *   Critical section (Phase 121.9)
 * ============================================================ */
/* Zephyr's `irq_lock` returns the prior IRQ posture; `irq_unlock`
 * accepts the same value back. Reentrant: Zephyr's port layer stacks
 * the key word correctly across nested calls. */
uint32_t nros_platform_critical_section_acquire(void) {
    return (uint32_t)irq_lock();
}

void nros_platform_critical_section_release(uint32_t token) {
    irq_unlock((unsigned int)token);
}

/* ============================================================
 *   Logging (Phase 88)
 *
 *   When CONFIG_LOG=y, route through Zephyr's logging subsystem
 *   (`LOG_INF` / `LOG_WRN` etc., backed by `log_msg_runtime_create`).
 *   Falls back to `printk` when CONFIG_LOG is disabled so the
 *   message still reaches the system console.
 *
 *   Module name `nros` is registered with `LOG_MODULE_REGISTER` so
 *   Zephyr's shell `log enable warn nros` filters at the platform
 *   layer (in addition to the per-Logger threshold on the nros-log
 *   side). ISR-safe: Zephyr LOG queues for deferred processing.
 * ============================================================ */
#ifdef CONFIG_LOG
#include <zephyr/logging/log.h>
LOG_MODULE_REGISTER(nros, CONFIG_LOG_DEFAULT_LEVEL);
#endif

#include <stdio.h>

#define NROS_PLATFORM_LOG_BUFSZ 1280

/* Where a record is formatted (issue 2738).
 *
 * It used to be a `char buf[1280]` on the stack of whichever thread logged,
 * so every `nros_log` call cost the caller 1280 bytes plus `snprintf`. A
 * thread sized for its own work (1-2 KiB) overflowed the first time it
 * logged, inside `nros_log`'s dispatch, and died holding its guard: every
 * later record from every thread was lost, silently.
 *
 * Now the SINK owns the buffers: `CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS` of
 * them, claimed with one atomic bit each (no lock, so an ISR and every CPU
 * may claim one), held for one format and one `LOG_*` call, and released.
 * That is enough: in deferred mode Zephyr has COPIED the NUL-terminated
 * string by then (measured, Zephyr 3.7.2 and 4.4.0: it copies a `%s`
 * argument by strlen), and in immediate mode the backend has printed it.
 * Passing the slice itself as `%.*s` is NOT an option: the same copy ignores
 * the precision and would read past the slice, which has no NUL.
 *
 * When every buffer is claimed the record goes through a small stack
 * buffer, truncated and marked, and the sink says once that the pool ran
 * dry: a record is never dropped for want of a buffer. `0` buffers keeps the
 * old caller-stack buffer, for an image that sizes its stacks for it. */
#ifndef CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS
#define CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS 0
#endif
#define NROS_PLATFORM_LOG_FALLBACK_SZ 160

/* Returns the length the whole record needed, as snprintf does: `>= out_sz`
 * means it was cut. */
static int nros_platform_log_format(char* out, size_t out_sz, const uint8_t* name_ptr,
                                    uintptr_t name_len, const uint8_t* msg_ptr, uintptr_t msg_len) {
    if (name_ptr != NULL && name_len > 0) {
        return snprintf(out, out_sz, "%.*s: %.*s", (int)name_len, (const char*)name_ptr,
                        (int)msg_len, (const char*)msg_ptr);
    }
    return snprintf(out, out_sz, "%.*s", (int)msg_len, (const char*)msg_ptr);
}

/* One formatted, NUL-terminated record to the console. */
static void nros_platform_log_emit(uint8_t severity, const char* buf) {
#ifdef CONFIG_LOG
    switch (severity) {
    case 5: /* Fatal */
    case 4: /* Error */
        LOG_ERR("%s", buf);
        break;
    case 3: /* Warn  */
        LOG_WRN("%s", buf);
        break;
    case 2: /* Info  */
        LOG_INF("%s", buf);
        break;
    case 1: /* Debug */
    case 0: /* Trace */
        LOG_DBG("%s", buf);
        break;
    default:
        LOG_INF("%s", buf);
        break;
    }
#else
    static const char* labels[] = {
        "[TRACE]", "[DEBUG]", "[INFO]", "[WARN]", "[ERROR]", "[FATAL]",
    };
    const char* label = severity <= 5 ? labels[severity] : "[?]";
    printk("%s %s\n", label, buf);
#endif
}

#if CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS > 0
BUILD_ASSERT(CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS <= 32,
             "one atomic word holds the pool's claim bits");

static char nros_log_pool[CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS][NROS_PLATFORM_LOG_BUFSZ];
static atomic_t nros_log_pool_claimed;
static atomic_t nros_log_pool_fallbacks;
static atomic_t nros_log_pool_reported;


static int nros_log_pool_claim(void) {
    for (int i = 0; i < CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS; i++) {
        if (!atomic_test_and_set_bit(&nros_log_pool_claimed, i)) {
            return i;
        }
    }
    return -1;
}
#endif

/* How many records went through the truncating fallback since boot: what a
 * sizing run reads to choose the buffer count. 0 with the pool off. */
uint32_t nros_zephyr_log_sink_fallbacks(void);
uint32_t nros_zephyr_log_sink_fallbacks(void) {
#if CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS > 0
    return (uint32_t)atomic_get(&nros_log_pool_fallbacks);
#else
    return 0;
#endif
}

void nros_platform_log_write(uint8_t severity, const uint8_t* name_ptr, uintptr_t name_len,
                             const uint8_t* msg_ptr, uintptr_t msg_len) {
    if (msg_ptr == NULL && msg_len > 0) {
        return;
    }
#if CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS > 0
    /* Issue 2762: nros_log hands this sink every record in the context
     * that raised it (the sink is re-entrant, `reentrant-log-write`), so any
     * number of callers may be in here at once. More than the pool holds is
     * legal: those records take the truncating fallback below. */
    int slot = nros_log_pool_claim();
    if (slot >= 0) {
        (void)nros_platform_log_format(nros_log_pool[slot], NROS_PLATFORM_LOG_BUFSZ, name_ptr,
                                       name_len, msg_ptr, msg_len);
        nros_platform_log_emit(severity, nros_log_pool[slot]);
        atomic_clear_bit(&nros_log_pool_claimed, slot);
        return;
    }
    /* Every buffer is in use: format into a small one here, truncated and
     * marked, and say once that the pool ran dry. */
    atomic_inc(&nros_log_pool_fallbacks);
    if (atomic_cas(&nros_log_pool_reported, 0, 1)) {
        nros_platform_log_emit(3, "nros: every log sink buffer was in use, so records are "
                                  "being truncated; raise CONFIG_NROS_ZEPHYR_LOG_SINK_BUFFERS");
    }
    char small[NROS_PLATFORM_LOG_FALLBACK_SZ];
    int need = nros_platform_log_format(small, sizeof(small), name_ptr, name_len, msg_ptr, msg_len);
    if (need >= (int)sizeof(small)) {
        /* snprintf cut it: say so in the record itself. */
        memcpy(&small[sizeof(small) - 4], "...", 4);
    }
    nros_platform_log_emit(severity, small);
#else
    char buf[NROS_PLATFORM_LOG_BUFSZ];
    (void)nros_platform_log_format(buf, sizeof(buf), name_ptr, name_len, msg_ptr, msg_len);
    nros_platform_log_emit(severity, buf);
#endif
}

void nros_platform_log_flush(void) {
#ifdef CONFIG_LOG
    /* Best-effort: yield so the log thread drains its deferred queue. */
    k_yield();
#endif
}

/* A thread that dies holding nros_log's dispatcher (issue 2738).
 *
 * nros_log delivers one record at a time behind a process-wide guard, and a
 * record that meets the guard held is handed to the HOLDER to deliver. A
 * holder that faults inside a sink and is aborted therefore strands every
 * later record from every thread, and nros_log cannot see it happen. A fatal
 * error handler can: it knows the dying thread, and nros_log records its
 * holder as an address in the claiming frame, which is inside the holder's
 * stack (`stack_info`). If it is the dying thread's, this says so once on the
 * console and hands the guard back, so the next record is delivered and
 * delivers what was held meanwhile. A dead thread can never re-enter a sink,
 * so the guard's promise (one caller inside the sinks) still holds; what is
 * lost is the record it was delivering.
 *
 * Call it from `k_sys_fatal_error_handler`, before returning (the thread is
 * then aborted and the system runs on) or halting. `CONFIG_NROS_FAULT_LOG`'s
 * handler calls it; an application with its own handler calls it too.
 * Returns whether the dying thread held the dispatcher.
 *
 * Weak: an image whose Rust side does not link nros_log has no dispatcher to
 * hold. Without CONFIG_THREAD_STACK_INFO no holder can be attributed to a
 * thread, so this says nothing rather than guess. */
extern uintptr_t nros_log_dispatch_holder_frame(void) __attribute__((weak));
extern bool nros_log_release_dead_dispatch_holder(uintptr_t frame) __attribute__((weak));

bool nros_zephyr_log_dead_holder_check(struct k_thread* thread);
bool nros_zephyr_log_dead_holder_check(struct k_thread* thread) {
#if defined(CONFIG_THREAD_STACK_INFO)
    if (thread == NULL || nros_log_dispatch_holder_frame == NULL ||
        nros_log_release_dead_dispatch_holder == NULL) {
        return false;
    }
    const uintptr_t frame = nros_log_dispatch_holder_frame();
    const uintptr_t lo = (uintptr_t)thread->stack_info.start;
    const uintptr_t hi = lo + (uintptr_t)thread->stack_info.size;
    if (frame == 0 || frame < lo || frame >= hi) {
        return false;
    }
    const bool released = nros_log_release_dead_dispatch_holder(frame);
    const char* name = NULL;
#if defined(CONFIG_THREAD_NAME)
    name = k_thread_name_get(thread);
#endif
    if (name == NULL || name[0] == '\0') {
        name = "?";
    }
    /* printk, not the log sink: the sink is exactly what this thread broke. */
    printk("nros: thread %s (%p) died holding the nros_log dispatcher; %s\n", name, (void*)thread,
           released ? "released it, so later records are delivered (the record it was "
                      "delivering is lost)"
                    : "another context released it first");
    return released;
#else
    (void)thread;
    return false;
#endif
}

/* ============================================================
 * Runtime locator override — nano-ros #166 / phase-286 W1.
 *
 * native_sim test parallelism: the test harness starts a per-test zenohd on an
 * ephemeral port and launches the image with `-testargs --nros-locator=<loc>`.
 * Reading that here (preferred over the build-time-baked
 * `CONFIG_NROS_LOCATOR`) gives every test a distinct router port, so the
 * zenoh e2e lanes stop serializing on one shared baked port.
 *
 * Why `-testargs`: native_sim's own option parser ABORTS on an unregistered
 * option ("Incorrect option '--nros-locator=…'"). Everything after `-testargs`
 * is instead collected into the native-simulator "test args" argv, bypassing
 * that parser; the app reads it via the native-simulator public API
 * `nsi_get_test_cmd_line_args`. No NSI_TASK / option-struct registration needed.
 *
 * native_sim / native_posix only (`CONFIG_ARCH_POSIX`): on real embedded there
 * is no host argv channel, so the hook returns NULL and the baked locator
 * stands. The `loc` form matches the bake — `tcp/host:port` (zenoh) or bare
 * `host:port` (xrce), exactly as the example `build.rs` unifies `NROS_LOCATOR`.
 * ============================================================ */
#if defined(CONFIG_ARCH_POSIX)
/* Provided by the native-simulator runtime (linked into every native_sim
 * image). Prototype declared locally so this module does not couple to the
 * board-local `<nsi_cmdline.h>` include path. */
extern void nsi_get_test_cmd_line_args(int* argc, char*** argv);

const char* nros_runtime_locator_override(void) {
    static const char* cached;
    static int resolved;
    if (resolved) {
        return cached;
    }
    resolved = 1;
    cached = NULL;
    int argc = 0;
    char** argv = NULL;
    nsi_get_test_cmd_line_args(&argc, &argv);
    static const char prefix[] = "--nros-locator=";
    const size_t plen = sizeof(prefix) - 1;
    for (int i = 0; argv != NULL && i < argc; i++) {
        if (argv[i] != NULL && strncmp(argv[i], prefix, plen) == 0 && argv[i][plen] != '\0') {
            cached = argv[i] + plen;
        }
    }
    return cached;
}
#else
const char* nros_runtime_locator_override(void) {
    return NULL;
}
#endif

/* ---- Fatal error (phase-366 / RFC-0077) ----
 *
 * `printk` then `k_panic()`. Both halves are deliberate.
 *
 * `printk` rather than the `LOG_*` macros: the logging subsystem may be
 * deferred (`CONFIG_LOG_MODE_DEFERRED`), in which case a message logged here is
 * processed by a thread that will never run again. `printk` is synchronous and
 * works with the scheduler locked or from an ISR, which is the contract this
 * function has to honour.
 *
 * `k_panic()` rather than a spin: it routes into Zephyr's own fatal path, so an
 * image that installed `k_sys_fatal_error_handler` — the RTOS's own weak
 * override hook — still gets to run it. Spinning here would silently defeat
 * that.
 */
__attribute__((weak)) _Noreturn void nros_platform_panic(const char* msg, size_t len) {
    if (msg != NULL && len > 0) {
        printk("nros: PANIC %.*s\n", (int)len, msg);
    } else {
        printk("nros: PANIC\n");
    }
    k_panic();
    /* k_panic() is noreturn, but it is a macro on some lines and the compiler
     * cannot always see that; keep the contract explicit. */
    for (;;) {
    }
}

/* Headroom for the calling thread. `k_thread_stack_space_get` answers in
 * unused BYTES, which is the ABI's unit, so no conversion.
 *
 * GATED, and on BOTH Kconfigs (issue 1075). The original comment here said the
 * kernel "returns an error, which becomes the documented 0" without
 * CONFIG_INIT_STACKS, and that was wrong twice over:
 *
 *   1. it named only CONFIG_INIT_STACKS. `zephyr/kernel/thread.c` encloses
 *      `z_impl_k_thread_stack_space_get` in
 *      `#if defined(CONFIG_INIT_STACKS) && defined(CONFIG_THREAD_STACK_INFO)`,
 *      so a build with only the first still has no implementation;
 *   2. it reasoned about RUN time for a failure that happens at LINK time.
 *      Without both symbols the function is not compiled at all, so there is
 *      nothing to return an error — the reference is undefined and every
 *      native_sim image failed to link. Neither Kconfig is set anywhere in
 *      this repo.
 *
 * The other four ports already do this: freertos gates on
 * INCLUDE_uxTaskGetStackHighWaterMark, threadx on TX_ENABLE_STACK_CHECKING,
 * posix returns 0 outright. Zephyr was the one that needed it most — a syscall
 * is the only one of the four that can vanish from the link — and the one that
 * did not have it.
 *
 * `0` is the ABI's "not instrumented", which is exactly what a build without
 * the watermark is. Turning the Kconfigs ON is a separate decision about the
 * shipped image (stack painting costs boot time and per-thread bytes), not
 * about this bug. */
size_t nros_platform_task_stack_unused_bytes(void) {
#if defined(CONFIG_INIT_STACKS) && defined(CONFIG_THREAD_STACK_INFO)
    size_t unused = 0;
    if (k_thread_stack_space_get(k_current_get(), &unused) != 0) {
        return 0;
    }
    return unused;
#else
    return 0;
#endif
}

/* phase-436 E5: the capped query (`nros/platform.h`), and the reason it
 * exists. `k_thread_stack_space_get` walks EVERY unused byte from the deep end
 * of the stack, so its cost is the headroom itself: on the Autoware safety
 * island's FVP image (458,992 B unused) it was a 32.6 ms stall once a second,
 * and the island turned CONFIG_INIT_STACKS off to get rid of it. The
 * headroom rule only asks whether `limit` bytes are unused, which holds
 * exactly when the `limit` bytes at the deep end still hold the paint, so
 * this reads those and stops.
 *
 * The scan MIRRORS `z_stack_space_get` (kernel/thread.c, identical on 3.7 and
 * 4.4) rather than calling it: that function is declared only in the kernel's
 * private `kernel_internal.h`. Same start (`stack_info.start`), same 4-byte
 * skip under CONFIG_STACK_SENTINEL, same 0xAA paint, same direction.
 *
 * The configurations where Zephyr's own function does more than that scan
 * take the full query, capped, so they can never answer differently from it:
 * - CONFIG_USERSPACE: a user thread cannot read its `struct k_thread`; the
 *   syscall exists for that.
 * - CONFIG_THREAD_STACK_MEM_MAPPED: the stack may not be mapped.
 * - CONFIG_NO_UNUSED_STACK_INSPECTION: the hardware faults on a read of the
 *   unused part of the stack the caller is running on, and the kernel refuses
 *   (the full query answers 0, "not instrumented"). */
/* Issue 2762 -- the calling task's identity, for nros_log's per-task
 * recursion bound (`nros_platform_current_task_id`, nros/platform.h).
 * Zephyr: the running thread; from an interrupt, the interrupted thread. */
uintptr_t nros_platform_current_task_id(void) {
    return (uintptr_t)k_current_get();
}

size_t nros_platform_task_stack_unused_bytes_upto(size_t limit) {
#if defined(CONFIG_INIT_STACKS) && defined(CONFIG_THREAD_STACK_INFO) &&                            \
    !defined(CONFIG_USERSPACE) && !defined(CONFIG_THREAD_STACK_MEM_MAPPED) &&                      \
    !defined(CONFIG_NO_UNUSED_STACK_INSPECTION)
    const struct k_thread* self = k_current_get();
    const uint8_t* deep = (const uint8_t*)self->stack_info.start;
    size_t size = self->stack_info.size;
#if defined(CONFIG_STACK_SENTINEL)
    deep += 4;
    size -= 4;
#endif
    size_t bound = limit < size ? limit : size;
    size_t unused = 0;
    while (unused < bound && deep[unused] == 0xaaU) {
        unused++;
    }
    return unused;
#else
    size_t unused = nros_platform_task_stack_unused_bytes();
    return unused < limit ? unused : limit;
#endif
}
