/*
 * GitHub #7725 -- native C implementation of the canonical platform ABI
 * (`<nros/platform.h>`) for ChibiOS/RT 7.0.x, the kernel of the ChibiOS 21.11
 * stable line.
 *
 * Raw RT APIs only, so the port serves any ChibiOS application; the first one
 * is ArduPilot, whose stock kernel configuration
 * (`libraries/AP_HAL_ChibiOS/hwdef/common/chconf.h`) shapes three choices:
 *
 *   - Clock    -- `chVTGetTimeStampI()`, the kernel's 64-bit extension of its
 *                 32-bit system time, scaled by `CH_CFG_ST_FREQUENCY` (1 MHz
 *                 there, so 1000 ns a tick). Without CH_CFG_USE_TIMESTAMP the
 *                 port extends the system time itself
 *                 (`nros_chibios_extend_ticks`). Either way a virtual timer
 *                 reads the clock every half wrap, which is what keeps the
 *                 extension correct when nothing else does.
 *   - Condvar  -- ArduPilot builds with CH_CFG_USE_CONDVARS FALSE, so the
 *                 condition variable is a semaphore plus a waiter count
 *                 (the same construction as the ThreadX port).
 *   - Priority -- the normalised band maps onto [LOWPRIO, ceiling], the
 *                 ceiling `NROS_CHIBIOS_PRIORITY_CEILING`, so no nano-ros task
 *                 outranks the host's own threads.
 *
 * The rest:
 *
 *   - Alloc    -- the board's allocator (`nros_chibios_set_allocator`), or
 *                 `chHeapAlloc(NULL, ...)` when none is installed. Every block
 *                 carries its size, which `realloc` and the usage count need.
 *   - Sleep    -- `chThdSleep`, in slices no longer than TIME_MAX_INTERVAL.
 *   - Yield    -- `chThdYield`.
 *   - Random   -- xorshift64, seeded from the timestamp on first use.
 *   - Time     -- no wall clock; 0.
 *   - Tasks    -- `chThdCreateStatic` on a stack from the allocator, joined
 *                 with `chThdWait`, after which the stack is freed.
 *   - Mutexes  -- `mutex_t`, with priority inheritance, which RT always does.
 *   - Critical -- `chSysGetStatusAndLockX` / `chSysRestoreStatusX`, which
 *                 nest and work from a thread or an interrupt.
 *
 * Single core only: the timer drain and the zombie-stack check below rely on
 * the kernel lock excluding every other context, which CH_CFG_SMP_MODE ends.
 *
 * Interrupts: the ISR-safe entry points (`*_signal_from_isr`, the critical
 * section, the clock) are callable from an interrupt the kernel knows about,
 * one bracketed by CH_IRQ_PROLOGUE / CH_IRQ_EPILOGUE. A "fast" interrupt
 * above the kernel's priority mask may call none of them.
 */

#include <nros/platform.h>

#include <ch.h>

#include "chibios_context.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* ---- What this port needs from the kernel configuration ----
 *
 * Refused at compile time, by name, rather than failing to link or misbehaving
 * at run time. Each is TRUE in ArduPilot's chconf.h. */
#if CH_CFG_SMP_MODE != FALSE
#error "nros-platform-chibios supports a single core: CH_CFG_SMP_MODE must be FALSE"
#endif
#if CH_CFG_USE_MUTEXES != TRUE || CH_CFG_USE_MUTEXES_RECURSIVE != TRUE
#error "nros-platform-chibios needs CH_CFG_USE_MUTEXES and CH_CFG_USE_MUTEXES_RECURSIVE"
#endif
#if CH_CFG_USE_SEMAPHORES != TRUE
#error "nros-platform-chibios needs CH_CFG_USE_SEMAPHORES (condvar and wake are semaphores)"
#endif
#if CH_CFG_USE_WAITEXIT != TRUE
#error "nros-platform-chibios needs CH_CFG_USE_WAITEXIT (task_join is chThdWait)"
#endif
#if CH_PORT_SUPPORTS_RECURSIVE_LOCKS != TRUE
#error "nros-platform-chibios needs a port with recursive locks (chSysGetStatusAndLockX)"
#endif

/* The ceiling of the priority map (`nros_chibios_map_priority`): the most
 * urgent band value lands here. A board raises or lowers it with
 * -DNROS_CHIBIOS_PRIORITY_CEILING=<tprio_t>. NORMALPRIO by default, so nano-ros
 * tasks never preempt an application thread at NORMALPRIO or above. */
#ifndef NROS_CHIBIOS_PRIORITY_CEILING
#define NROS_CHIBIOS_PRIORITY_CEILING NORMALPRIO
#endif

/* ---- Clock ---- */

#define NROS_CHIBIOS_NS_PER_S 1000000000ULL

/* Ticks to nanoseconds. A multiply where the tick rate divides a second (1 MHz
 * does), otherwise split into whole seconds and a remainder so the product
 * cannot overflow. */
static uint64_t nros_chibios_ticks_to_ns(uint64_t ticks) {
#if (NROS_CHIBIOS_NS_PER_S % CH_CFG_ST_FREQUENCY) == 0
    return ticks * (NROS_CHIBIOS_NS_PER_S / CH_CFG_ST_FREQUENCY);
#else
    const uint64_t hz = (uint64_t)CH_CFG_ST_FREQUENCY;
    return (ticks / hz) * NROS_CHIBIOS_NS_PER_S + ((ticks % hz) * NROS_CHIBIOS_NS_PER_S) / hz;
#endif
}

/* Nanoseconds to a wait interval, rounded UP so a wait never ends before its
 * deadline, never 0 (TIME_IMMEDIATE is a poll), and clamped to
 * TIME_MAX_INTERVAL (one past it is TIME_INFINITE). A caller with a longer
 * wait loops; every timed wait in this port does. */
static sysinterval_t nros_chibios_ns_to_interval(uint64_t ns) {
    const uint64_t hz = (uint64_t)CH_CFG_ST_FREQUENCY;
    const uint64_t max = (uint64_t)TIME_MAX_INTERVAL;
    const uint64_t secs = ns / NROS_CHIBIOS_NS_PER_S;
    if (secs > max / hz) {
        return TIME_MAX_INTERVAL;
    }
    uint64_t ticks = secs * hz + ((ns % NROS_CHIBIOS_NS_PER_S) * hz + NROS_CHIBIOS_NS_PER_S - 1u) /
                                     NROS_CHIBIOS_NS_PER_S;
    if (ticks > max) {
        ticks = max;
    }
    if (ticks == 0u) {
        ticks = 1u;
    }
    return (sysinterval_t)ticks;
}

#if CH_CFG_USE_TIMESTAMP != TRUE
#if CH_CFG_ST_RESOLUTION != 32
/* `nros_chibios_extend_ticks` extends a 32-bit count. A 16-bit system time
 * would wrap every 65 ms at 1 MHz and needs the kernel's own timestamp. */
#error "nros-platform-chibios needs CH_CFG_USE_TIMESTAMP or a 32-bit CH_CFG_ST_RESOLUTION"
#endif
static uint32_t s_clock_last;
static uint64_t s_clock_high;
#endif

/* Reads the clock every half wrap of the system time, so the 64-bit extension
 * never misses a wrap: both `chVTGetTimeStampI` and the port's own extension
 * are correct only when consecutive reads are less than one wrap apart, and an
 * idle image may not read the clock for 71.6 minutes on its own. */
static virtual_timer_t s_clock_keepalive;
static bool s_clock_keepalive_armed;


static uint64_t nros_chibios_ticks_locked(void);

static void nros_chibios_clock_keepalive(virtual_timer_t* vtp, void* p) {
    (void)vtp;
    (void)p;
    /* Interrupt context with the kernel locked: an I-class call is allowed. */
    (void)nros_chibios_ticks_locked();
}

/* The 64-bit tick count. The caller holds the kernel lock. */
static uint64_t nros_chibios_ticks_locked(void) {
    if (!s_clock_keepalive_armed) {
        s_clock_keepalive_armed = true;
        chVTSetContinuousI(&s_clock_keepalive,
                           (sysinterval_t)((sysinterval_t)1u << (CH_CFG_ST_RESOLUTION - 1)),
                           nros_chibios_clock_keepalive, NULL);
    }
#if CH_CFG_USE_TIMESTAMP == TRUE
    return (uint64_t)chVTGetTimeStampI();
#else
    return nros_chibios_extend_ticks((uint32_t)chVTGetSystemTimeX(), &s_clock_last, &s_clock_high);
#endif
}

/* Callable from a thread or a kernel-aware interrupt, as the header asks:
 * `chVTGetTimeStamp()` itself takes `chSysLock`, which an interrupt may not,
 * so this takes whichever lock its context allows. */
uint64_t nros_platform_clock_ns(void) {
    syssts_t sts = chSysGetStatusAndLockX();
    uint64_t ticks = nros_chibios_ticks_locked();
    chSysRestoreStatusX(sts);
    return nros_chibios_ticks_to_ns(ticks);
}

/* One tick, the smallest step two reads can differ by: 1000 ns at 1 MHz. Where
 * the rate does not divide a second the steps alternate between this and one
 * more nanosecond, and the smaller is the honest floor. */
uint64_t nros_platform_clock_resolution_ns(void) {
    const uint64_t ns = NROS_CHIBIOS_NS_PER_S / (uint64_t)CH_CFG_ST_FREQUENCY;
    return ns > 0u ? ns : 1u;
}

/* No wall-clock source in the kernel: `0` means "no epoch here", per the ABI.
 * A board with an RTC or GPS time gains one by answering it. */
uint64_t nros_platform_epoch_us(void) {
    return 0;
}

/* ---- Allocation ----
 *
 * Every block is prefixed with its size, because neither a board's allocator
 * nor the ChibiOS heap tells a caller how large a block is in a way both
 * share: `realloc` needs it to copy `min(old, new)`, and the usage count to
 * subtract. The header is 8 bytes, so a block stays 8-aligned when the
 * allocator's is. */
typedef union {
    size_t size;
    uint64_t align_u64;
    void* align_ptr;
} nros_chibios_block_t;

static void* (*s_alloc_fn)(size_t) = NULL;
static void (*s_free_fn)(void*) = NULL;
static size_t s_heap_used;

void nros_chibios_set_allocator(void* (*alloc)(size_t), void (*free)(void*)) {
    s_alloc_fn = alloc;
    s_free_fn = free;
}

static void* nros_chibios_raw_alloc(size_t n) {
    void* (*fn)(size_t) = s_alloc_fn;
    if (fn != NULL) {
        return fn(n);
    }
#if CH_CFG_USE_HEAP == TRUE
    return chHeapAlloc(NULL, n);
#else
    /* No board allocator and no kernel heap: there is nothing to allocate
     * from, which is a shortage the caller sees as NULL. */
    return NULL;
#endif
}

static void nros_chibios_raw_free(void* p) {
    void (*fn)(void*) = s_free_fn;
    if (fn != NULL) {
        fn(p);
        return;
    }
#if CH_CFG_USE_HEAP == TRUE
    chHeapFree(p);
#endif
}

static void nros_chibios_heap_account(size_t add, size_t sub) {
    syssts_t sts = chSysGetStatusAndLockX();
    s_heap_used = s_heap_used + add - sub;
    chSysRestoreStatusX(sts);
}

void* nros_platform_alloc(size_t size) {
    if (size > SIZE_MAX - sizeof(nros_chibios_block_t)) {
        return NULL;
    }
    nros_chibios_block_t* b =
        (nros_chibios_block_t*)nros_chibios_raw_alloc(sizeof(nros_chibios_block_t) + size);
    if (b == NULL) {
        return NULL;
    }
    b->size = size;
    nros_chibios_heap_account(size, 0u);
    return (void*)(b + 1);
}

void nros_platform_dealloc(void* ptr) {
    if (ptr == NULL) {
        return;
    }
    nros_chibios_block_t* b = (nros_chibios_block_t*)ptr - 1;
    nros_chibios_heap_account(0u, b->size);
    nros_chibios_raw_free(b);
}

/* libc `realloc`: allocate, copy `min(old, new)`, release. A failed grow
 * leaves the old block untouched, as libc's does. */
void* nros_platform_realloc(void* ptr, size_t size) {
    if (size == 0u) {
        nros_platform_dealloc(ptr);
        return NULL;
    }
    if (ptr == NULL) {
        return nros_platform_alloc(size);
    }
    const size_t old_size = ((nros_chibios_block_t*)ptr - 1)->size;
    void* out = nros_platform_alloc(size);
    if (out == NULL) {
        return NULL;
    }
    memcpy(out, ptr, old_size < size ? old_size : size);
    nros_platform_dealloc(ptr);
    return out;
}

/* The bytes nano-ros holds through this port, which is the figure the ABI
 * asks for: the funnel every nano-ros allocation goes through. */
size_t nros_platform_heap_used_bytes(void) {
    syssts_t sts = chSysGetStatusAndLockX();
    size_t used = s_heap_used;
    chSysRestoreStatusX(sts);
    return used;
}

/* Unknown, so 0. The default ChibiOS heap grows from core memory on demand and
 * has no fixed size, and a board's allocator is opaque to the port. */
size_t nros_platform_heap_total_bytes(void) {
    return 0;
}

/* ---- Sleep and yield ---- */

static void nros_chibios_sleep_ns(uint64_t ns) {
    if (ns == 0u) {
        /* chThdSleep refuses TIME_IMMEDIATE. */
        return;
    }
    const uint64_t deadline = nros_platform_clock_ns() + ns;
    for (;;) {
        const uint64_t now = nros_platform_clock_ns();
        if (now >= deadline) {
            return;
        }
        chThdSleep(nros_chibios_ns_to_interval(deadline - now));
    }
}

void nros_platform_sleep_us(size_t us) {
    nros_chibios_sleep_ns((uint64_t)us * 1000u);
}

void nros_platform_sleep_ms(size_t ms) {
    nros_chibios_sleep_ns((uint64_t)ms * 1000000u);
}

void nros_platform_sleep_s(size_t s) {
    nros_chibios_sleep_ns((uint64_t)s * NROS_CHIBIOS_NS_PER_S);
}

void nros_platform_yield_now(void) {
    chThdYield();
}

/* ---- Random: xorshift64, seeded from the timestamp ---- */

static uint64_t s_rng_state;

static uint64_t nros_chibios_rng_next(void) {
    syssts_t sts = chSysGetStatusAndLockX();
    uint64_t x = s_rng_state;
    if (x == 0u) {
        /* First use: the tick count since boot, spread over 64 bits by the
         * golden-ratio constant and made odd so the state is never 0, the one
         * value xorshift cannot leave. */
        x = (nros_chibios_ticks_locked() * 0x9E3779B97F4A7C15ULL) | 1u;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    s_rng_state = x;
    chSysRestoreStatusX(sts);
    return x;
}

uint8_t nros_platform_random_u8(void) {
    return (uint8_t)nros_chibios_rng_next();
}
uint16_t nros_platform_random_u16(void) {
    return (uint16_t)nros_chibios_rng_next();
}
uint32_t nros_platform_random_u32(void) {
    return (uint32_t)nros_chibios_rng_next();
}
uint64_t nros_platform_random_u64(void) {
    return nros_chibios_rng_next();
}

void nros_platform_random_fill(void* buf, size_t len) {
    uint8_t* p = (uint8_t*)buf;
    while (len >= 8u) {
        uint64_t v = nros_chibios_rng_next();
        memcpy(p, &v, 8u);
        p += 8;
        len -= 8u;
    }
    if (len > 0u) {
        uint64_t v = nros_chibios_rng_next();
        memcpy(p, &v, len);
    }
}

/* ---- Wall clock: none ---- */

uint64_t nros_platform_time_now_ns(void) {
    return 0;
}

nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    nros_wall_clock_state_t st = {false, NROS_WALL_CLOCK_SOURCE_PLATFORM, 0u};
    return st;
}

/* ---- Tasks ----
 *
 * `chThdCreateStatic` lays the `thread_t` out at the top of the working area
 * it is given, so the thread's whole state lives in memory this port (or the
 * caller) owns. The port keeps a small header at the BASE of that memory, below
 * the working area: the entry point and argument the trampoline reads, and a
 * link for the zombie list. Keeping them there, not in the caller's task
 * storage, means a caller that frees its storage after `task_detach` cannot
 * pull the entry point out from under a thread that has not started yet.
 *
 * Stack ownership: with `attr->stack_mem` NULL the port allocates the memory,
 * and frees it once the thread has ended -- in `task_join`, or in `task_free`
 * after a detach. A thread that is still running when its storage is freed
 * cannot have its stack freed under it, so the stack goes on a zombie list and
 * is freed by the next `task_init` or `task_free` that finds it ended. */
typedef struct nros_chibios_stack nros_chibios_stack_t;
struct nros_chibios_stack {
    void* (*entry)(void*);
    void* arg;
    thread_t* tp;
    nros_chibios_stack_t* next_zombie;
};

typedef struct {
    thread_t* tp;
    /** The header at the base of the stack memory. */
    nros_chibios_stack_t* stack;
    /** Non-zero when the port allocated `stack` and must free it. */
    uint8_t owned;
    /** Non-zero while this storage holds the creation reference: cleared by
     *  join (which consumes it) and detach (which drops it). */
    uint8_t referenced;
} nros_chibios_task_t;

/** The stack a task gets when it states none: the zenoh-pico / executor call
 *  depth, the same default the other RTOS ports use. */
#ifndef NROS_CHIBIOS_DEFAULT_STACK_BYTES
#define NROS_CHIBIOS_DEFAULT_STACK_BYTES 16384u
#endif

static nros_chibios_stack_t* s_zombies;

/* Free every zombie stack whose thread has ended. A thread in CH_STATE_FINAL
 * has switched away for good -- on a single core the switch completes before
 * the lock this reads under is released -- so nothing runs on that stack. */
static void nros_chibios_reap_zombies(void) {
    for (;;) {
        nros_chibios_stack_t* done = NULL;
        chSysLock();
        for (nros_chibios_stack_t** pp = &s_zombies; *pp != NULL; pp = &(*pp)->next_zombie) {
            if ((*pp)->tp->state == CH_STATE_FINAL) {
                done = *pp;
                *pp = done->next_zombie;
                break;
            }
        }
        chSysUnlock();
        if (done == NULL) {
            return;
        }
        nros_platform_dealloc(done);
    }
}

static void nros_chibios_task_main(void* p) {
    nros_chibios_stack_t* hdr = (nros_chibios_stack_t*)p;
    (void)hdr->entry(hdr->arg);
    /* Returning from a thread function is chThdExit(MSG_OK) in ChibiOS. */
}

void nros_platform_task_attr_init(nros_platform_task_attr_t* attr) {
    if (attr == NULL) {
        return;
    }
    memset(attr, 0, sizeof(*attr));
    attr->priority = NROS_PLATFORM_PRIORITY_INHERIT;
    attr->core = -1;
}

/* The priority a new task runs at.
 *
 * - band value: `nros_chibios_map_priority`, onto [LOWPRIO, ceiling];
 * - INHERIT (and `attr == NULL`): the creator's own priority, not one boosted
 *   by a mutex it holds, lowered to the ceiling -- a task spawned from a
 *   flight thread must not inherit its way above it;
 * - RAW(n): `n` itself, the caller's deliberate bypass of the map and the
 *   ceiling. Outside [LOWPRIO, HIGHPRIO] it is no priority a thread may hold,
 *   so it is refused (-1 here, INVALID to the caller). */
static int nros_chibios_task_priority(const nros_platform_task_attr_t* a, tprio_t* out) {
    const tprio_t ceiling = nros_chibios_map_priority(NROS_PLATFORM_PRIORITY_MAX,
                                                      (tprio_t)NROS_CHIBIOS_PRIORITY_CEILING);
    if (a != NULL && NROS_PLATFORM_PRIORITY_IS_RAW(a->priority)) {
        const int32_t raw = NROS_PLATFORM_PRIORITY_RAW_VALUE(a->priority);
        if (raw < (int32_t)LOWPRIO || raw > (int32_t)HIGHPRIO) {
            return -1;
        }
        *out = (tprio_t)raw;
        return 0;
    }
    if (a == NULL || a->priority == NROS_PLATFORM_PRIORITY_INHERIT) {
        const tprio_t own = chThdGetSelfX()->realprio;
        *out = own < ceiling ? own : ceiling;
        if (*out < LOWPRIO) {
            *out = LOWPRIO;
        }
        return 0;
    }
    *out = nros_chibios_map_priority(a->priority, (tprio_t)NROS_CHIBIOS_PRIORITY_CEILING);
    return 0;
}

int8_t nros_platform_task_init(void* task, void* attr, void* (*entry)(void*), void* arg) {
    if (task == NULL || entry == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    nros_chibios_reap_zombies();

    const nros_platform_task_attr_t* a = (const nros_platform_task_attr_t*)attr;
    nros_chibios_task_t* t = (nros_chibios_task_t*)task;
    memset(t, 0, sizeof(*t));

    tprio_t prio;
    if (nros_chibios_task_priority(a, &prio) != 0) {
        return NROS_PLATFORM_RET_INVALID;
    }

    size_t stack_bytes =
        (a != NULL && a->stack_bytes > 0u) ? a->stack_bytes : NROS_CHIBIOS_DEFAULT_STACK_BYTES;
    /* THD_WORKING_AREA_SIZE adds the `thread_t` and the port's interrupt frame
     * on top of the stack asked for, so a small request is raised to a working
     * area the kernel accepts, never refused (`stack_bytes` is a floor). */
    const size_t wa_bytes = THD_WORKING_AREA_SIZE(stack_bytes);
    const size_t region_bytes =
        sizeof(nros_chibios_stack_t) + (size_t)PORT_WORKING_AREA_ALIGN + wa_bytes;

    uint8_t* region = (a != NULL) ? (uint8_t*)a->stack_mem : NULL;
    size_t region_len;
    if (region == NULL) {
        if (wa_bytes < stack_bytes) {
            return NROS_PLATFORM_RET_INVALID; /* the size wrapped */
        }
        region = (uint8_t*)nros_platform_alloc(region_bytes);
        if (region == NULL) {
            return NROS_PLATFORM_RET_NOMEM;
        }
        region_len = region_bytes;
        t->owned = 1u;
    } else {
        /* Caller memory: its `stack_bytes` is the region's length, and the
         * header and the alignment come out of it. */
        region_len = stack_bytes;
        region = (uint8_t*)MEM_ALIGN_NEXT((uintptr_t)region, sizeof(void*));
        if (region_len < (size_t)(region - (uint8_t*)a->stack_mem)) {
            return NROS_PLATFORM_RET_INVALID;
        }
        region_len -= (size_t)(region - (uint8_t*)a->stack_mem);
    }

    nros_chibios_stack_t* hdr = (nros_chibios_stack_t*)region;
    uint8_t* wa = (uint8_t*)MEM_ALIGN_NEXT((uintptr_t)(region + sizeof(*hdr)),
                                           (uintptr_t)PORT_WORKING_AREA_ALIGN);
    const size_t used = (size_t)(wa - region);
    size_t wa_len = region_len > used ? region_len - used : 0u;
    wa_len = (size_t)MEM_ALIGN_PREV(wa_len, PORT_STACK_ALIGN);
    if (wa_len < (size_t)THD_WORKING_AREA_SIZE(0)) {
        /* Only caller memory can be this short; ours is sized above. */
        return NROS_PLATFORM_RET_INVALID;
    }

    hdr->entry = entry;
    hdr->arg = arg;
    hdr->next_zombie = NULL;

    /* The thread may run before this returns; it reads only `hdr`, which is
     * complete. */
    thread_t* tp = chThdCreateStatic(wa, wa_len, prio, nros_chibios_task_main, hdr);
    hdr->tp = tp;
#if CH_CFG_USE_REGISTRY == TRUE
    if (a != NULL && a->name != NULL) {
        chSysLock();
        tp->name = a->name;
        chSysUnlock();
    }
#endif
    t->tp = tp;
    t->stack = hdr;
    t->referenced = 1u;
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_task_join(void* task) {
    nros_chibios_task_t* t = (nros_chibios_task_t*)task;
    if (t == NULL || t->tp == NULL || !t->referenced) {
        /* Never started, already joined, or detached: nothing to wait on. */
        return NROS_PLATFORM_RET_INVALID;
    }
    /* Waits for CH_STATE_FINAL and drops the creation reference, which
     * removes the thread from the registry. */
    (void)chThdWait(t->tp);
    t->referenced = 0u;
    t->tp = NULL;
    if (t->owned) {
        nros_platform_dealloc(t->stack);
    }
    t->stack = NULL;
    t->owned = 0u;
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_task_detach(void* task) {
    nros_chibios_task_t* t = (nros_chibios_task_t*)task;
    if (t == NULL || t->tp == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    if (t->referenced) {
#if CH_CFG_USE_REGISTRY == TRUE
        /* Without a reference, the kernel drops the thread from the registry
         * when it ends; the stack is still ours to free (`task_free`). */
        chThdRelease(t->tp);
#endif
        t->referenced = 0u;
    }
    return NROS_PLATFORM_RET_OK;
}

/* Cooperative, as the ABI says: ChibiOS raises the thread's terminate flag,
 * and a thread that never tests `chThdShouldTerminateX()` runs on. */
int8_t nros_platform_task_cancel(void* task) {
    nros_chibios_task_t* t = (nros_chibios_task_t*)task;
    if (t == NULL || t->tp == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    chThdTerminate(t->tp);
    return NROS_PLATFORM_RET_OK;
}

void nros_platform_task_exit(void) {
    chThdExit(MSG_OK);
}

void nros_platform_task_free(void** task) {
    if (task == NULL || *task == NULL) {
        return;
    }
    nros_chibios_task_t* t = (nros_chibios_task_t*)*task;
    if (t->tp != NULL && t->referenced) {
        /* Freed without a join or a detach: drop the reference the way a
         * detach would, so the kernel can let the thread go. */
        (void)nros_platform_task_detach(t);
    }
    if (t->owned && t->stack != NULL) {
        chSysLock();
        t->stack->next_zombie = s_zombies;
        s_zombies = t->stack;
        chSysUnlock();
    }
    t->tp = NULL;
    t->stack = NULL;
    t->owned = 0u;
    nros_chibios_reap_zombies();
}

size_t nros_platform_task_storage_size(void) {
    return sizeof(nros_chibios_task_t);
}

size_t nros_platform_task_storage_align(void) {
    return _Alignof(nros_chibios_task_t);
}

/* ---- Mutexes ----
 *
 * `mutex_t` inherits priority, which the ABI requires of every port. With
 * CH_CFG_USE_MUTEXES_RECURSIVE every RT mutex nests, so the recursive family
 * is the mutex itself; the plain family refuses a re-lock by its owner (-1)
 * instead of nesting, so a self-relock bug fails here as it would deadlock on
 * POSIX, rather than passing.
 *
 * ChibiOS requires mutexes to be unlocked in the reverse order of locking: the
 * kernel keeps each thread's owned mutexes as a stack and pops the top one,
 * whatever mutex it is handed. nano-ros and zenoh-pico do not promise that
 * order (a condvar wait releases a mutex that may not be the newest held), so
 * the unlock below first moves the mutex to the top of the owner's stack. That
 * is sound because the kernel reads the stack's ORDER nowhere else: the
 * priority it restores on unlock is recomputed over every mutex still held. */

static int8_t nros_chibios_mutex_unlock(mutex_t* mp) {
    thread_t* self = chThdGetSelfX();
    chSysLock();
    if (mp->owner != self) {
        chSysUnlock();
        return NROS_PLATFORM_RET_ERROR;
    }
    if (mp->cnt == (cnt_t)1 && self->mtxlist != mp) {
        mutex_t** pp = &self->mtxlist;
        while (*pp != mp) {
            pp = &(*pp)->next;
        }
        *pp = mp->next;
        mp->next = self->mtxlist;
        self->mtxlist = mp;
    }
    chMtxUnlockS(mp);
    chSchRescheduleS();
    chSysUnlock();
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_mutex_init(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    chMtxObjectInit((mutex_t*)m);
    return NROS_PLATFORM_RET_OK;
}

/* A held mutex is refused: dropping it would leave it on its owner's stack. */
int8_t nros_platform_mutex_drop(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    return ((mutex_t*)m)->owner == NULL ? NROS_PLATFORM_RET_OK : NROS_PLATFORM_RET_ERROR;
}

int8_t nros_platform_mutex_lock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    /* Racy read, exact answer: only this thread can make it equal itself. */
    if (((mutex_t*)m)->owner == chThdGetSelfX()) {
        return NROS_PLATFORM_RET_ERROR;
    }
    chMtxLock((mutex_t*)m);
    return NROS_PLATFORM_RET_OK;
}

/* 0 acquired, 1 held by another thread (the ThreadX port's codes), -1 when the
 * caller already holds it. */
int8_t nros_platform_mutex_try_lock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    if (((mutex_t*)m)->owner == chThdGetSelfX()) {
        return NROS_PLATFORM_RET_ERROR;
    }
    return chMtxTryLock((mutex_t*)m) ? 0 : 1;
}

int8_t nros_platform_mutex_unlock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    return nros_chibios_mutex_unlock((mutex_t*)m);
}

int8_t nros_platform_mutex_rec_init(void* m) {
    return nros_platform_mutex_init(m);
}

int8_t nros_platform_mutex_rec_drop(void* m) {
    return nros_platform_mutex_drop(m);
}

int8_t nros_platform_mutex_rec_lock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    chMtxLock((mutex_t*)m);
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_mutex_rec_try_lock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    return chMtxTryLock((mutex_t*)m) ? 0 : 1;
}

int8_t nros_platform_mutex_rec_unlock(void* m) {
    if (m == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    return nros_chibios_mutex_unlock((mutex_t*)m);
}

/* ---- Timed semaphore wait ----
 *
 * Wait on `sp` until it is signalled or the monotonic clock reaches
 * `deadline_ns`. Each slice is the remaining time rounded up to a tick and
 * clamped to TIME_MAX_INTERVAL, and the loop re-reads the clock, so a long
 * deadline is reached in several slices and none ends early. 0 signalled,
 * 1 deadline reached, -1 reset or error. */
static int8_t nros_chibios_sem_wait_until(semaphore_t* sp, uint64_t deadline_ns) {
    for (;;) {
        const uint64_t now = nros_platform_clock_ns();
        if (now >= deadline_ns) {
            /* One last poll: a signal that landed with the deadline counts. */
            return chSemWaitTimeout(sp, TIME_IMMEDIATE) == MSG_OK ? 0 : 1;
        }
        const msg_t msg = chSemWaitTimeout(sp, nros_chibios_ns_to_interval(deadline_ns - now));
        if (msg == MSG_OK) {
            return 0;
        }
        if (msg != MSG_TIMEOUT) {
            return -1;
        }
    }
}

/* `base_ns + add_ns`, saturating: a deadline past the clock's range is a wait
 * the image will not outlive, never one that wrapped into the past. */
static uint64_t nros_chibios_deadline(uint64_t base_ns, uint64_t add_ns) {
    return add_ns > UINT64_MAX - base_ns ? UINT64_MAX : base_ns + add_ns;
}

/* ---- Condition variable: a semaphore plus a waiter count ----
 *
 * ArduPilot builds with CH_CFG_USE_CONDVARS FALSE, so this does not use
 * `condition_variable_t`. It is the ThreadX port's construction:
 *
 * - wait: register (`waiters++`) while the caller still holds `m`, release
 *   `m`, then take the semaphore. A signal that lands between the release and
 *   the take is not lost, because the semaphore counts it.
 * - signal: if anyone is registered, deregister one and post one token.
 * - broadcast: deregister everyone and post one token each.
 * - timeout: deregister ourselves if a signaller has not already. If one has,
 *   its token stays and the next waiter takes it as a spurious wake, which a
 *   condvar allows and every caller's predicate loop absorbs.
 *
 * `waiters` changes only under the kernel lock, taken in whichever form the
 * context allows, so the signal is safe from a kernel-aware interrupt too. */
typedef struct {
    semaphore_t sem;
    uint32_t waiters;
} nros_chibios_condvar_t;

int8_t nros_platform_condvar_init(void* cv) {
    if (cv == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    nros_chibios_condvar_t* c = (nros_chibios_condvar_t*)cv;
    c->waiters = 0u;
    chSemObjectInit(&c->sem, (cnt_t)0);
    return NROS_PLATFORM_RET_OK;
}

/* A condvar with registered waiters is refused: they would sleep on freed
 * memory. */
int8_t nros_platform_condvar_drop(void* cv) {
    if (cv == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    nros_chibios_condvar_t* c = (nros_chibios_condvar_t*)cv;
    syssts_t sts = chSysGetStatusAndLockX();
    const uint32_t waiters = c->waiters;
    chSysRestoreStatusX(sts);
    return waiters == 0u ? NROS_PLATFORM_RET_OK : NROS_PLATFORM_RET_ERROR;
}

/* Deregister up to `max` waiters and post one token for each. */
static int8_t nros_chibios_condvar_release(void* cv, uint32_t max) {
    if (cv == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    nros_chibios_condvar_t* c = (nros_chibios_condvar_t*)cv;
    syssts_t sts = chSysGetStatusAndLockX();
    uint32_t n = c->waiters < max ? c->waiters : max;
    c->waiters -= n;
    while (n-- > 0u) {
        chSemSignalI(&c->sem);
    }
    /* In a thread this reschedules, so a woken waiter of higher priority runs
     * now; in an interrupt the kernel does it on the way out. */
    chSysRestoreStatusX(sts);
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_condvar_signal(void* cv) {
    return nros_chibios_condvar_release(cv, 1u);
}

int8_t nros_platform_condvar_signal_all(void* cv) {
    return nros_chibios_condvar_release(cv, UINT32_MAX);
}

int8_t nros_platform_condvar_signal_from_isr(void* cv) {
    return nros_chibios_condvar_release(cv, 1u);
}

int8_t nros_platform_condvar_wait_until(void* cv, void* m, uint64_t abstime_ms) {
    if (cv == NULL || m == NULL) {
        return NROS_PLATFORM_RET_ERROR;
    }
    nros_chibios_condvar_t* c = (nros_chibios_condvar_t*)cv;
    mutex_t* mp = (mutex_t*)m;
    /* Issue 1907 -- the caller holds `m` exactly once. Every RT mutex nests
     * and the unlock below releases one level, so a caller holding it twice
     * would keep it across the wait and block every signaller for good. That
     * is refused, so the caller gets an error instead of a deadlock. */
    if (mp->owner != chThdGetSelfX() || mp->cnt != (cnt_t)1) {
        return NROS_PLATFORM_RET_ERROR;
    }
    const uint64_t deadline_ns =
        abstime_ms > UINT64_MAX / 1000000u ? UINT64_MAX : abstime_ms * 1000000u;

    syssts_t sts = chSysGetStatusAndLockX();
    c->waiters++;
    chSysRestoreStatusX(sts);

    (void)nros_chibios_mutex_unlock(mp);
    const int8_t rc = nros_chibios_sem_wait_until(&c->sem, deadline_ns);
    if (rc != 0) {
        sts = chSysGetStatusAndLockX();
        if (c->waiters > 0u) {
            c->waiters--;
        }
        chSysRestoreStatusX(sts);
    }
    chMtxLock(mp);
    return rc;
}

/* ---- Wake primitive: a semaphore capped at one token ----
 *
 * `semaphore_t` counts, so the signal posts only when no token is pending:
 * repeated signals coalesce into one wake, the binary semantics the executor
 * expects. */
int8_t nros_platform_wake_init(void* w) {
    if (w == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    chSemObjectInit((semaphore_t*)w, (cnt_t)0);
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_wake_drop(void* w) {
    (void)w;
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_wake_wait_ms(void* w, uint32_t timeout_ms) {
    if (w == NULL) {
        return NROS_PLATFORM_RET_ERROR;
    }
    if (timeout_ms == 0u) {
        return chSemWaitTimeout((semaphore_t*)w, TIME_IMMEDIATE) == MSG_OK ? 0 : 1;
    }
    return nros_chibios_sem_wait_until(
        (semaphore_t*)w,
        nros_chibios_deadline(nros_platform_clock_ns(), (uint64_t)timeout_ms * 1000000u));
}

/* One body for a thread and a kernel-aware interrupt: the lock is taken in
 * whichever form the context allows, and `chSemSignalI` is I-class. */
int8_t nros_platform_wake_signal(void* w) {
    if (w == NULL) {
        return NROS_PLATFORM_RET_ERROR;
    }
    semaphore_t* sp = (semaphore_t*)w;
    syssts_t sts = chSysGetStatusAndLockX();
    if (chSemGetCounterI(sp) < (cnt_t)1) {
        chSemSignalI(sp);
    }
    chSysRestoreStatusX(sts);
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_wake_signal_from_isr(void* w) {
    return nros_platform_wake_signal(w);
}

size_t nros_platform_wake_storage_size(void) {
    return sizeof(semaphore_t);
}

size_t nros_platform_wake_storage_align(void) {
    return _Alignof(semaphore_t);
}

/* The optional microsecond park. `deadline_us` is RELATIVE, as on every other
 * port. With a 1 MHz tick this is a real microsecond wait, not the millisecond
 * `wake_wait_ms` floors to. 0 signalled, 1 expired, -1 cannot park. */
int8_t nros_platform_wake_park_until_us(void* w, uint64_t deadline_us) {
    if (w == NULL) {
        return -1;
    }
    if (deadline_us == 0u) {
        return chSemWaitTimeout((semaphore_t*)w, TIME_IMMEDIATE) == MSG_OK ? 0 : 1;
    }
    const uint64_t rel_ns = deadline_us > UINT64_MAX / 1000u ? UINT64_MAX : deadline_us * 1000u;
    return nros_chibios_sem_wait_until((semaphore_t*)w,
                                       nros_chibios_deadline(nros_platform_clock_ns(), rel_ns));
}

/* One tick, rounded up to whole microseconds: 1 us at 1 MHz. A tickless kernel
 * (CH_CFG_ST_TIMEDELTA > 0) may fire a very short wait a few ticks late, never
 * early, so this is the floor the park can express, not a latency promise. */
uint64_t nros_platform_wake_park_granularity_us(void) {
    const uint64_t hz = (uint64_t)CH_CFG_ST_FREQUENCY;
    return (1000000u + hz - 1u) / hz;
}

/* No OS handles to multiplex: an RMW session's readiness here is a Notify,
 * never a descriptor. -1 tells the executor to keep the park it has. */
int8_t nros_platform_wake_park_handles_us(void* w, const int32_t* handles, size_t n,
                                          uint64_t deadline_us) {
    (void)w;
    (void)handles;
    (void)n;
    (void)deadline_us;
    return -1;
}

/* ---- Opaque-storage sizes ----
 *
 * The runtime probes and the compile-time upper bounds `<nros/platform.h>`
 * gives a by-value consumer, checked against each other here. */
size_t nros_platform_mutex_storage_size(void) {
    return sizeof(mutex_t);
}
size_t nros_platform_mutex_storage_align(void) {
    return _Alignof(mutex_t);
}
size_t nros_platform_mutex_rec_storage_size(void) {
    return sizeof(mutex_t);
}
size_t nros_platform_mutex_rec_storage_align(void) {
    return _Alignof(mutex_t);
}
size_t nros_platform_condvar_storage_size(void) {
    return sizeof(nros_chibios_condvar_t);
}
size_t nros_platform_condvar_storage_align(void) {
    return _Alignof(nros_chibios_condvar_t);
}

_Static_assert(NROS_PLATFORM_MUTEX_STORAGE_SIZE >= sizeof(mutex_t),
               "NROS_PLATFORM_MUTEX_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE >= sizeof(mutex_t),
               "NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_CONDVAR_STORAGE_SIZE >= sizeof(nros_chibios_condvar_t),
               "NROS_PLATFORM_CONDVAR_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_TASK_STORAGE_SIZE >= sizeof(nros_chibios_task_t),
               "NROS_PLATFORM_TASK_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_STORAGE_ALIGN >= _Alignof(mutex_t) &&
                   NROS_PLATFORM_STORAGE_ALIGN >= _Alignof(nros_chibios_condvar_t) &&
                   NROS_PLATFORM_STORAGE_ALIGN >= _Alignof(nros_chibios_task_t),
               "NROS_PLATFORM_STORAGE_ALIGN too small for this port");

/* ---- Critical section ----
 *
 * The token is the status word `chSysGetStatusAndLockX` returns, which
 * records whether the kernel was already locked: a nested acquire leaves the
 * lock alone and its release restores nothing, so pairs nest as the ABI
 * requires, from a thread or a kernel-aware interrupt. */
_Static_assert(sizeof(syssts_t) <= sizeof(uint32_t), "syssts_t must fit the uint32_t token");

uint32_t nros_platform_critical_section_acquire(void) {
    return (uint32_t)chSysGetStatusAndLockX();
}

void nros_platform_critical_section_release(uint32_t token) {
    chSysRestoreStatusX((syssts_t)token);
}

/* ---- Logging ----
 *
 * ChibiOS has no text logger of its own. The board registers its writer (a
 * UART, a log backend) once at startup, the ThreadX and FreeRTOS pattern;
 * without one, logging is a no-op. */
static nros_platform_log_writer_fn_t s_log_writer = NULL;
static nros_platform_log_flush_fn_t s_log_flusher = NULL;

void nros_platform_register_log_writer(nros_platform_log_writer_fn_t writer,
                                       nros_platform_log_flush_fn_t flusher) {
    s_log_writer = writer;
    s_log_flusher = flusher;
}

void nros_platform_log_write(uint8_t severity, const uint8_t* name_ptr, uintptr_t name_len,
                             const uint8_t* msg_ptr, uintptr_t msg_len) {
    nros_platform_log_writer_fn_t writer = s_log_writer;
    if (writer != NULL) {
        writer(severity, name_ptr, name_len, msg_ptr, msg_len);
    }
}

void nros_platform_log_flush(void) {
    nros_platform_log_flush_fn_t flusher = s_log_flusher;
    if (flusher != NULL) {
        flusher();
    }
}

/* ---- Fatal error ----
 *
 * The message goes to the registered writer (severity 5, Fatal), then
 * `chSysHalt`: interrupts off, the kernel's halt hook (ArduPilot's flushes
 * the caches and records the fault), and a spin. It needs no scheduler, so
 * it works from any context. WEAK, so an image that wants a different ending
 * defines the symbol strongly. */
__attribute__((weak)) NROS_PLATFORM_NORETURN void nros_platform_panic(const char* msg, size_t len) {
    nros_platform_log_writer_fn_t writer = s_log_writer;
    if (writer != NULL) {
        static const uint8_t kName[] = "nros";
        writer(5, kName, sizeof(kName) - 1u, (const uint8_t*)msg,
               (uintptr_t)(msg != NULL ? len : 0u));
        nros_platform_log_flush_fn_t flusher = s_log_flusher;
        if (flusher != NULL) {
            flusher();
        }
    }
    chSysHalt("nros_platform_panic");
    for (;;) {
    }
}

/* ---- Stack headroom and task identity ----
 *
 * With CH_DBG_FILL_THREADS ChibiOS paints every working area with
 * CH_DBG_STACK_FILL_VALUE when it creates the thread, and the stack grows
 * down towards `wabase`, so the unused headroom is the run of paint starting
 * there. The scan stops at the first byte that is not paint, at `limit`, or
 * at the current frame, whichever comes first, and skips a guard page an MPU
 * build keeps at the base (reading it would fault). The main thread's stack
 * is painted by the startup code (crt0's default pattern is the same 0x55);
 * one whose startup does not paint it reads as 0, "not instrumented". */
static size_t nros_chibios_stack_unused_upto(size_t limit) {
#if (CH_DBG_FILL_THREADS == TRUE) &&                                                               \
    ((CH_DBG_ENABLE_STACK_CHECK == TRUE) || (CH_CFG_USE_DYNAMIC == TRUE))
    const thread_t* self = chThdGetSelfX();
    const uint8_t* p = (const uint8_t*)self->wabase;
    if (p == NULL) {
        return 0;
    }
#if defined(PORT_GUARD_PAGE_SIZE)
    p += PORT_GUARD_PAGE_SIZE;
#endif
    const uint8_t* end = (const uint8_t*)__builtin_frame_address(0);
    size_t n = 0;
    while (n < limit && p + n < end && p[n] == (uint8_t)CH_DBG_STACK_FILL_VALUE) {
        n++;
    }
    return n;
#else
    (void)limit;
    return 0;
#endif
}

size_t nros_platform_task_stack_unused_bytes(void) {
    return nros_chibios_stack_unused_upto(SIZE_MAX);
}

size_t nros_platform_task_stack_unused_bytes_upto(size_t limit) {
    return nros_chibios_stack_unused_upto(limit);
}

/* The running thread's `thread_t`. From an interrupt it is the interrupted
 * thread's, which the ABI allows. */
uintptr_t nros_platform_current_task_id(void) {
    return (uintptr_t)chThdGetSelfX();
}
