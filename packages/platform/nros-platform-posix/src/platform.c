/*
 * Phase 121.3.posix — native C implementation of the canonical platform ABI.
 *
 * Header source of truth: `<nros/platform.h>` (`nros-platform-cffi`).
 *
 * Each `nros_platform_*` symbol below maps to the closest POSIX
 * primitive. This file is the whole POSIX port: it began as the C twin
 * of a Rust impl, ~~`PosixPlatform`~~, which is gone.
 *
 * Build standalone via the sibling `CMakeLists.txt`, or let
 * `nros-platform-cffi`'s `posix-c-port` feature compile this file
 * through the `cc` build dep.
 */

#define _POSIX_C_SOURCE 200809L
#define _DEFAULT_SOURCE

#include <nros/platform.h>

#include <errno.h>
#include <fcntl.h>
/* issue 2844 — PTHREAD_STACK_MIN. POSIX puts it in <limits.h>; glibc also
 * exposes it through <pthread.h>, musl does not. */
#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <stdatomic.h>
#include <stdint.h>
/* issue 0636 — `printf` for the priority read-back below. STDOUT, not stderr:
 * the NuttX guest's stderr does not reach the serial console, which is where
 * every other boot diagnostic this repo relies on lands. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
/* issue 2018 -- sched_setattr(2) has no glibc wrapper before 2.41. */
#include <sys/syscall.h>
#endif

/* ---- Clock (monotonic) ---- */

/* RFC-0073 — the source is already nanoseconds, so this is the one port
 * that never had to truncate and now does not. */
uint64_t nros_platform_clock_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (uint64_t) ts.tv_sec * 1000000000ULL + (uint64_t) ts.tv_nsec;
}

uint64_t nros_platform_clock_resolution_ns(void) {
    struct timespec res;
    if (clock_getres(CLOCK_MONOTONIC, &res) != 0) {
        return 1; /* unknown: claim the finest, never zero */
    }
    uint64_t ns = (uint64_t) res.tv_sec * 1000000000ULL + (uint64_t) res.tv_nsec;
    return ns == 0 ? 1 : ns;
}

/* issue 0758 — the one port where a wall clock is free. CLOCK_REALTIME is
 * the host's (or NuttX's) notion of absolute time; no acquisition step, no
 * SNTP, nothing to configure.
 *
 * NOTE this file is ALSO the NuttX port: `nros-platform-nuttx/CMakeLists.txt`
 * compiles `../nros-platform-posix/src/platform.c` verbatim rather than
 * carrying a copy. NuttX implements CLOCK_REALTIME, so both get a real epoch
 * from this one definition — and a change here is a change to two platforms.
 *
 * Returns 0 on failure, per the header's rule, which also covers a NuttX
 * build whose clock has never been set. */
uint64_t nros_platform_epoch_us(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return 0;
    }
    return (uint64_t) ts.tv_sec * 1000000ULL + (uint64_t) ts.tv_nsec / 1000ULL;
}

/* ---- Allocation ---- */

void *nros_platform_alloc(size_t size) {
    if (size == 0) {
        return NULL;
    }
    return malloc(size);
}

void *nros_platform_realloc(void *ptr, size_t size) {
    if (size == 0) {
        free(ptr);
        return NULL;
    }
    return realloc(ptr, size);
}

void nros_platform_dealloc(void *ptr) {
    free(ptr);
}

/* ---- Heap stats (phase-230 1b / RFC-0034 D7) ----
 * Host best-effort via glibc mallinfo2 (uordblks = in-use bytes). Not all
 * libcs provide it; return 0 ("unknown") elsewhere. POSIX is a Mode-A
 * platform (nano-ros owns the allocator: malloc), so this reflects the
 * process's nano-ros + zenoh-pico heap use. */
#if defined(__GLIBC__)
#include <malloc.h>
size_t nros_platform_heap_used_bytes(void) {
    struct mallinfo2 mi = mallinfo2();
    return (size_t) mi.uordblks;
}
size_t nros_platform_heap_total_bytes(void) {
    struct mallinfo2 mi = mallinfo2();
    return (size_t) (mi.arena + mi.hblkhd);
}
#else
size_t nros_platform_heap_used_bytes(void) { return 0u; }
size_t nros_platform_heap_total_bytes(void) { return 0u; }
#endif

/* ---- Sleep ---- */

void nros_platform_sleep_us(size_t us) {
    struct timespec ts = {
        .tv_sec  = (time_t) (us / 1000000),
        .tv_nsec = (long)   ((us % 1000000) * 1000),
    };
    while (nanosleep(&ts, &ts) == -1 && errno == EINTR) {
        /* continue with remaining time */
    }
}

void nros_platform_sleep_ms(size_t ms) {
    struct timespec ts = {
        .tv_sec  = (time_t) (ms / 1000),
        .tv_nsec = (long)   ((ms % 1000) * 1000000),
    };
    while (nanosleep(&ts, &ts) == -1 && errno == EINTR) {
    }
}

void nros_platform_sleep_s(size_t s) {
    struct timespec ts = { .tv_sec = (time_t) s, .tv_nsec = 0 };
    while (nanosleep(&ts, &ts) == -1 && errno == EINTR) {
    }
}

/* ---- Cooperative yield ---- */

void nros_platform_yield_now(void) {
    sched_yield();
}

/* ---- Random ---- */
/*
 * A deterministic xorshift seeded from a fixed constant, for
 * reproducibility. It matched the retired Rust ~~`PosixPlatform`~~
 * exactly, so the two ports stayed observable-equivalent for tests.
 */

static uint64_t s_rng_state = 0x9E3779B97F4A7C15ULL;

static uint64_t rng_next(void) {
    uint64_t x = s_rng_state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    s_rng_state = x;
    return x;
}

uint8_t  nros_platform_random_u8(void)   { return (uint8_t)  rng_next(); }
uint16_t nros_platform_random_u16(void)  { return (uint16_t) rng_next(); }
uint32_t nros_platform_random_u32(void)  { return (uint32_t) rng_next(); }
uint64_t nros_platform_random_u64(void)  { return rng_next(); }

void nros_platform_random_fill(void *buf, size_t len) {
    uint8_t *p = (uint8_t *) buf;
    while (len >= 8) {
        uint64_t v = rng_next();
        memcpy(p, &v, 8);
        p += 8;
        len -= 8;
    }
    if (len > 0) {
        uint64_t v = rng_next();
        memcpy(p, &v, len);
    }
}

/* ---- Wall clock ---- */

#ifndef NROS_CLOCK_SOURCE_CSV
/* The default `[knobs.clock] source = "platform"`: the port's own clock,
 * with no resolution step. The build defines NROS_CLOCK_SOURCE_CSV only for
 * an image that states another list (`nros_zephyr_build::clock_selection`). */

uint64_t nros_platform_time_now_ns(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return 0;
    }
    /* Issue 0532 item 5 — ONE sample. This port used to issue a separate
     * `clock_gettime` per symbol, which is exactly what let the seconds and
     * the sub-second remainder come from different instants. */
    return (uint64_t) ts.tv_sec * 1000000000ULL + (uint64_t) ts.tv_nsec;
}

/* The port's clock is `CLOCK_REALTIME`, which the host keeps; it answers
 * whenever `clock_gettime` does, so the state is the same probe. */
nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    struct timespec ts;
    nros_wall_clock_state_t st = {false, NROS_WALL_CLOCK_SOURCE_PLATFORM, 0u};
    st.synced = clock_gettime(CLOCK_REALTIME, &ts) == 0;
    return st;
}

#else /* NROS_CLOCK_SOURCE_CSV */
/* RFC-0141 D1/D2 (phase-582 W1d) — the image states a source list. This port
 * has no boot resolution point, so the list is resolved LAZILY, once, on the
 * first call of either wall-clock function, and no entry (C, C++ or Rust) has
 * to call anything. `platform` is the host's CLOCK_REALTIME and answers at
 * once; `board` behaves like `sntp`: it gets `clock.fallback_settle_ms` to
 * answer (`nros_clock_board__set_by__knobs_clock_source.c`, polling every
 * 10 ms). So while the board is unanswered, that FIRST read blocks for up to
 * the window (and every other thread's first read waits on the same
 * pthread_once), exactly as Zephyr's boot resolution blocks boot. After it,
 * no read calls the hook again. The policy is `nros/clock_resolve.h`'s, the
 * same as on every port.
 *
 * Lazy is right HERE and not on FreeRTOS: a host process has its network
 * before `main`, so even a first read from a static constructor finds a board
 * clock able to answer. A FreeRTOS image brings its network up from the app
 * task, after the constructors run, so that port resolves at an explicit boot
 * point the entries call (`nros/platform_freertos.h`). */
#include <nros/clock_epoch.h>
#include <nros/clock_resolve.h>

static pthread_once_t s_wall_clock_once = PTHREAD_ONCE_INIT;
static uint8_t s_wall_clock_latched = NROS_CLOCK_SOURCE_NONE;
static uint8_t s_wall_clock_first = NROS_WALL_CLOCK_SOURCE_PLATFORM;

static bool nros_posix_clock_try(uint8_t source, uint32_t settle_ms, void *ctx) {
    (void) settle_ms;
    (void) ctx;
    switch (source) {
    case NROS_WALL_CLOCK_SOURCE_PLATFORM: {
        struct timespec ts;
        return clock_gettime(CLOCK_REALTIME, &ts) == 0;
    }
#ifdef NROS_CLOCK_HAS_BOARD
    case NROS_WALL_CLOCK_SOURCE_BOARD:
        return nros_clock_board_try__set_by__knobs_clock_source(settle_ms);
#endif
    default:
        return false;
    }
}

static void nros_posix_clock_report(const char *msg, size_t len, void *ctx) {
    (void) ctx;
    fprintf(stderr, "%.*s\n", (int) len, msg);
}

static void nros_posix_clock_resolve_once(void) {
    uint8_t sources[NROS_CLOCK_MAX_SOURCES];
    nros_clock_policy_t policy;
    nros_clock_policy_from_build(&policy, sources);
    s_wall_clock_first = nros_clock_first_source_from_build();
    s_wall_clock_latched =
        nros_clock_resolve(&policy, nros_posix_clock_try, nros_posix_clock_report, NULL);
#ifdef NROS_CLOCK_HAS_BOARD
    /* `clock.board_resync_interval_ms`: re-ask the board on its own task
     * (nothing when the interval is 0). Installs go through the one setter,
     * so `clock.upgrade` decides whether a re-answer applies. */
    nros_clock_board_resync_start__set_by__knobs_clock_source();
#endif
}

uint64_t nros_platform_time_now_ns(void) {
    pthread_once(&s_wall_clock_once, nros_posix_clock_resolve_once);
    if (s_wall_clock_latched == NROS_WALL_CLOCK_SOURCE_PLATFORM) {
        struct timespec ts;
        if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
            return 0;
        }
        return (uint64_t) ts.tv_sec * 1000000000ULL + (uint64_t) ts.tv_nsec;
    }
    /* A store source (`board`), or nothing answered: the store reads 0
     * ("no wall clock") until an offset is installed. */
    return nros_clock_epoch_us() * 1000ULL;
}

nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    pthread_once(&s_wall_clock_once, nros_posix_clock_resolve_once);
    if (s_wall_clock_latched == NROS_WALL_CLOCK_SOURCE_PLATFORM) {
        struct timespec ts;
        nros_wall_clock_state_t st = {false, NROS_WALL_CLOCK_SOURCE_PLATFORM, 0u};
        st.synced = clock_gettime(CLOCK_REALTIME, &ts) == 0;
        return st;
    }
    return nros_clock_epoch_state(s_wall_clock_first);
}
#endif /* NROS_CLOCK_SOURCE_CSV */

/* ---- Tasks ----
 *
 * Task storage is `pthread_t`. Caller allocates `sizeof(pthread_t)`
 * bytes; we trust the caller-supplied buffer.
 */

#if defined(__GLIBC__) && (__GLIBC__ > 2 || (__GLIBC__ == 2 && __GLIBC_MINOR__ >= 12))
#if !defined(__USE_GNU)
extern int pthread_setname_np(pthread_t thread, const char *name);
#endif
/* See the naming note in `nros_platform_task_init`. */
static void nros_posix_name_thread(pthread_t t, const char *name) {
    if (name == NULL || name[0] == '\0') {
        return;
    }
    char comm[16];
    size_t n = strlen(name);
    if (n > sizeof(comm) - 1) {
        n = sizeof(comm) - 1;
    }
    memcpy(comm, name, n);
    comm[n] = '\0';
    (void) pthread_setname_np(t, comm);
}
#else
static void nros_posix_name_thread(pthread_t t, const char *name) {
    (void) t;
    (void) name; /* no portable way to name a thread */
}
#endif

void nros_platform_task_attr_init(nros_platform_task_attr_t *attr) {
    if (attr == NULL) {
        return;
    }
    memset(attr, 0, sizeof(*attr));
    attr->priority = INT32_MIN; /* inherit */
    attr->core = -1;            /* unpinned */
}

/* issue 0636 — one spelling of "what native priority does this attribute ask
 * for", shared by the pthread_attr path (before create) and the running-thread
 * path (after). Returns < 0 for "no priority requested", which both callers
 * read as "leave it inherited".
 *
 * POSIX runs the same direction as the band (higher = more urgent) but only
 * under a real-time policy: under the default SCHED_OTHER the value is ignored,
 * and selecting SCHED_FIFO needs privilege the process may not have. */
static int nros_posix_native_priority(int32_t priority) {
    if (priority == NROS_PLATFORM_PRIORITY_INHERIT) {
        return -1;
    }
    if (NROS_PLATFORM_PRIORITY_IS_RAW(priority)) {
        return (int) NROS_PLATFORM_PRIORITY_RAW_VALUE(priority);
    }
    int lo = sched_get_priority_min(SCHED_FIFO);
    int hi = sched_get_priority_max(SCHED_FIFO);
    if (priority >= 0 && hi > lo) {
        int32_t band =
            priority > NROS_PLATFORM_PRIORITY_MAX ? NROS_PLATFORM_PRIORITY_MAX : priority;
        return lo + (int) (((int64_t) band * (hi - lo)) / NROS_PLATFORM_PRIORITY_MAX);
    }
    return -1;
}

/* Issue 3024 -- applied by the TASK to itself, at the top of its start
 * routine, never by the creator to a thread id it does not own. The creator
 * used to call this on `*t` after `pthread_create` returned; a detached task
 * that had already finished was an exited thread by then, Linux answered
 * ESRCH (and the call is undefined on such an id), and the once-per-process
 * report was spent on "refused (rc=3)" instead of the EPERM that names the
 * remedy. The posix-task-priority gate failed that way inside a loaded
 * `check fast`. The history of the block follows. */
/* phase-364 W5 — priority.
 *
 * POSIX runs the same direction as the band (higher = more urgent) but only
 * under a real-time policy: under the default SCHED_OTHER the value is
 * ignored, and setting SCHED_FIFO needs privilege the process may not have.
 * So this is applied AFTER create, best-effort, and a refusal is not a
 * spawn failure — the task runs at the inherited priority, which is what it
 * did before this field existed.
 *
 * NuttX runs this port, and phase-296/issue 0263 already established that a
 * sched task self-applies its priority at entry through
 * `nros_nuttx_apply_current_priority`; this covers the create-time case the
 * ABI can express portably. */
static void nros_posix_apply_priority_self(int native, const char *name) {
    /* Belt and braces: the attribute above is what makes the task BORN
     * with this priority (issue 0636). This repeats it on the running
     * thread for the case the attribute did not take — a kernel that
     * declines `PTHREAD_EXPLICIT_SCHED`, or a host without the
     * privilege to select SCHED_FIFO. Still best-effort: a refusal is
     * not a spawn failure, because the task runs at the inherited
     * priority, which is what it did before this field existed. */
    struct sched_param sp;
    memset(&sp, 0, sizeof(sp));
    sp.sched_priority = native;
    int prio_rc = pthread_setschedparam(pthread_self(), SCHED_FIFO, &sp);
    /* issue 0803 — report what the task GOT, not what it asked for.
     *
     * Everything above reports the request. That is how the transport
     * band could announce "SCHED_FIFO 90" at boot while the kernel ran
     * those threads at 1 for four weeks: the attribute was read back
     * through the same lens that wrote it, so every check agreed with
     * itself and none of them asked the kernel. A mismatch here is
     * exactly the shape that hid — policy applied, value wrong — so it
     * is read back from the thread and reported when it differs. */
    if (prio_rc == 0) {
        int got_policy = -1;
        struct sched_param got;
        memset(&got, 0, sizeof(got));
        if (pthread_getschedparam(pthread_self(), &got_policy, &got) == 0
            && (got_policy != SCHED_FIFO || got.sched_priority != native)) {
            // issue 0803
            fprintf(stderr,
                    "[warn] nros: task `%s` asked for SCHED_FIFO %d and the kernel "
                    "gave it policy=%d priority=%d. A transport or sched task that lands "
                    "BELOW what it declared inverts the ordering it exists to "
                    "state.\n",
                    (name != NULL && name[0] != '\0') ? name : "?", native, got_policy,
                    got.sched_priority);
        }
    }
    /* RFC-0079 / issue 0765 — a REFUSAL is reported, once.
     *
     * This used to be `(void) pthread_setschedparam(...)`. On a Linux
     * host without `CAP_SYS_NICE` (or an `RLIMIT_RTPRIO` allowance)
     * every one of those calls returns EPERM, so a sched task that declared
     * `priority = 80` ran at the default policy and NOTHING said so —
     * eleven such pins exist in the tree. Silently honouring a
     * scheduling declaration that was not applied is the same
     * silent-drop shape RFC-0052 makes fail-loud everywhere else.
     *
     * Once per process, not per task: an image with six sched tasks would
     * otherwise print six identical lines saying one thing about the
     * process. `pthread_setschedparam` is called under the spawn path,
     * which is already serialised by the caller, so a plain static is
     * enough here and avoids dragging <stdatomic.h> into a file that
     * compiles for several hosted targets.
     *
     * Not a spawn failure: the task runs at the inherited priority, and
     * turning a missing capability into a boot failure would make
     * every unprivileged `just ci` run stop dead. The point is that the
     * operator learns the declaration did not take. */
    if (prio_rc != 0) {
        static atomic_int reported;
        if (atomic_exchange(&reported, 1) == 0) {
            if (prio_rc == EPERM) {
                fprintf(stderr,
                        "[warn] nros: SCHED_FIFO priority %d was REFUSED (EPERM) — this "
                        "process may not request real-time scheduling, so every sched task's "
                        "declared priority is INERT and the kernel runs them all at the "
                        "default policy.\n"
                        "       Grant the capability to the binary that runs the sched tasks:\n"
                        "           sudo setcap cap_sys_nice+ep <the executable>\n"
                        "       (re-run it after EVERY rebuild — a file capability is "
                        "bound to the file's CONTENTS and cannot survive a replaced "
                        "binary), or raise RLIMIT_RTPRIO for the user.\n",
                        native);
            } else {
                fprintf(stderr,
                        "[warn] nros: SCHED_FIFO priority %d was refused (rc=%d) — the "
                        "sched task runs at its inherited priority.\n",
                        native, prio_rc);
            }
        }
    }
    /* issue 0636 — a read-back diagnostic stood here and was REMOVED as
     * unverified. It reported `high` at prio=1 policy=1 on a run where
     * that task demonstrably ran at 110 (it self-applied, printed its
     * marker and set its sporadic budget), so either
     * `pthread_getschedparam` does not reflect the attribute on this
     * NuttX config or SCHED_FIFO's numeric value there is not what the
     * comparison assumed. A diagnostic that cries wolf costs more than
     * the silence it replaces; the evidence that mattered came from the
     * cell's own assertion naming which sched task lost its marker. */
}

/* What a task needs to start itself (issue 3024). Heap-allocated by
 * `nros_platform_task_init` and freed by the task before its entry runs; the
 * name is COPIED because the caller's attribute need not outlive
 * `pthread_create`. `native < 0` means "no priority asked for". */
typedef struct {
    void *(*entry)(void *);
    void *arg;
    int native;
    char name[16];
} nros_posix_task_start_t;

static void *nros_posix_task_trampoline(void *raw) {
    nros_posix_task_start_t start = *(nros_posix_task_start_t *) raw;
    free(raw);
    nros_posix_name_thread(pthread_self(), start.name);
    if (start.native >= 0) {
        nros_posix_apply_priority_self(start.native, start.name);
    }
    return start.entry(start.arg);
}

/* Issue 3120 -- ONE report for a POSIX call this port turns into -1.
 *
 * The port's contract returns -1 and nothing else, so the caller cannot say
 * WHY a lock or a wait failed, and the failure surfaced as whatever the caller
 * was doing: under QEMU user mode before 7.2 the first mutex lock of a zenoh
 * open fails with ENOSYS (no FUTEX_LOCK_PI), and the image reported
 * "zenoh open: ... ConnectionFailed" with no socket ever opened, which aims
 * the reader at the network. The error is now said once per call site, with
 * its code, at the place that has it.
 *
 * Once per SITE (the static the macro declares), not per call: these are hot
 * paths, and a lock that fails once fails on every spin. Not from a signal
 * handler (`fprintf` is not async-signal-safe), so the ISR variants keep
 * their bare -1. `err` is the call's own code: a pthread function's return
 * value, or `errno` for the `sem_*` calls. */
static void nros_posix_report_failure(atomic_int *once, const char *call, int err,
                                      bool priority_inheriting) {
    if (atomic_exchange(once, 1) != 0) {
        return;
    }
    if (err == ENOSYS && priority_inheriting) {
        fprintf(stderr,
                "[error] nros: %s failed: the kernel does not implement it (ENOSYS).\n"
                "       Every nano-ros mutex inherits priority, which needs the kernel's\n"
                "       priority-inheriting futexes (FUTEX_LOCK_PI). QEMU user mode before\n"
                "       7.2 does not implement them: run the image under QEMU 7.2 or newer.\n",
                call);
        return;
    }
    fprintf(stderr, "[error] nros: %s failed: %s (error %d).\n", call, strerror(err), err);
}

#define NROS_POSIX_REPORT(call, err, pi)                                       \
    do {                                                                       \
        static atomic_int nros_posix_reported_;                                \
        nros_posix_report_failure(&nros_posix_reported_, (call), (err), (pi)); \
    } while (0)

int8_t nros_platform_task_init(void *task, void *attr,
                               void *(*entry)(void *), void *arg) {
    /* phase-364 W1 — INVALID: the caller passed a NULL where storage or an
     * entry point is required, which retrying cannot fix. */
    if (task == NULL || entry == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }

    /* phase-364 W3 — `attr` is read now rather than ignored. This port used to
     * do `(void) attr;`, which is why a caller could not ask for a stack size
     * and why phase-359 W7 wrote ~~`nros_nuttx_spawn_sched_task`~~ in C to get one: NuttX
     * runs this very port, so the shim existed to reach `pthread_attr_t` from a
     * caller the ABI gave no way to express it. */
    const nros_platform_task_attr_t *a = (const nros_platform_task_attr_t *) attr;

    pthread_attr_t pattr;
    pthread_attr_t *pattr_p = NULL;
    bool explicit_sched = false;
    if (a != NULL && (a->stack_bytes > 0u || (a->flags & NROS_PLATFORM_TASK_DETACHED) != 0u)) {
        if (pthread_attr_init(&pattr) != 0) {
            return NROS_PLATFORM_RET_NOMEM;
        }
        pattr_p = &pattr;
        if (a->stack_bytes > 0u) {
            /* issue 0612 — `stack_bytes` is a FLOOR the caller needs, not an
             * exact size, so a request under this port's own minimum is raised
             * to it rather than refused.
             *
             * Refusing was a live bug, not a theoretical one: the signalfd
             * worker asks for 8192 ("the smallest stack any port will honour"),
             * glibc's PTHREAD_STACK_MIN on x86_64 is 16384, so
             * `pthread_attr_setstacksize` failed, `task_init` returned INVALID,
             * and `Executor::signal_fd()` returned `NotInitialized` on EVERY
             * Linux host. The capability was dead from the day it moved to a
             * platform task, and the one test that would have said so could not
             * run (issue 0612's other half).
             *
             * The floor is not a constant across POSIX either — it is 16384 on
             * glibc/x86_64 and 131072 on glibc/aarch64 — so no caller can pick a
             * portable number by hand. Only the port knows, which is why the
             * port is where the clamp belongs. Same "ask, do not assume"
             * reasoning as the storage-size probes (issue 0570). */
            size_t want = a->stack_bytes;
            if (want < (size_t) PTHREAD_STACK_MIN) {
                want = (size_t) PTHREAD_STACK_MIN;
            }
            if (pthread_attr_setstacksize(&pattr, want) != 0) {
                (void) pthread_attr_destroy(&pattr);
                return NROS_PLATFORM_RET_INVALID;
            }
        }
        if ((a->flags & NROS_PLATFORM_TASK_DETACHED) != 0u) {
            (void) pthread_attr_setdetachstate(&pattr, PTHREAD_CREATE_DETACHED);
        }
        /* issue 0636 — set the priority ON THE ATTRIBUTE, so the task is BORN
         * with it. The block after `pthread_create` below applied it to a
         * running thread instead, which leaves a window where the child holds
         * the SPAWNER's priority — and under SCHED_FIFO on a uniprocessor an
         * equal-priority peer never preempts, so a child that should have
         * outranked the owner ran only when the owner happened to block.
         *
         * That window is what `sched_dims_applied`'s NuttX cell kept losing:
         * measured 4 of 8 runs with the owner at the child's own priority (the
         * two are equal exactly when the attribute did not take), against 8 of
         * 8 once the attribute carries it.
         *
         * `PTHREAD_EXPLICIT_SCHED` is the half that makes the other two
         * settings mean anything: without it POSIX says the child INHERITS the
         * creator's policy and priority and the attribute is ignored, which is
         * a silent no-op rather than an error. */
        int want_native = nros_posix_native_priority(a->priority);
        if (want_native >= 0) {
            struct sched_param sp;
            memset(&sp, 0, sizeof(sp));
            sp.sched_priority = want_native;
            if (pthread_attr_setinheritsched(&pattr, PTHREAD_EXPLICIT_SCHED) == 0
                && pthread_attr_setschedpolicy(&pattr, SCHED_FIFO) == 0) {
                (void) pthread_attr_setschedparam(&pattr, &sp);
                explicit_sched = true;
            }
        }
    }

    /* The task starts itself through `nros_posix_task_trampoline`, which names
     * it and applies its priority from inside (issue 3024). */
    nros_posix_task_start_t *start = (nros_posix_task_start_t *) malloc(sizeof(*start));
    if (start == NULL) {
        if (pattr_p != NULL) {
            (void) pthread_attr_destroy(pattr_p);
        }
        return NROS_PLATFORM_RET_NOMEM;
    }
    start->entry = entry;
    start->arg = arg;
    start->native = (a != NULL) ? nros_posix_native_priority(a->priority) : -1;
    start->name[0] = '\0';
    if (a != NULL && a->name != NULL) {
        size_t n = strlen(a->name);
        if (n > sizeof(start->name) - 1) {
            n = sizeof(start->name) - 1;
        }
        memcpy(start->name, a->name, n);
        start->name[n] = '\0';
    }

    pthread_t *t = (pthread_t *) task;
    int rc = pthread_create(t, pattr_p, nros_posix_task_trampoline, start);
    if (rc == EPERM && explicit_sched) {
        /* issue 2934 — an unprivileged host refuses an EXPLICIT SCHED_FIFO at
         * CREATE time (no CAP_SYS_NICE, no RLIMIT_RTPRIO), so the attribute path
         * issue 0636 added turned "this process may not request real-time
         * scheduling" into "this task never starts". That is the opposite of the
         * rule the task's own start-up states: a refused priority is reported
         * and the task runs at the inherited one. So retry with the creator's
         * scheduling (stack size and detach state kept) and let the trampoline,
         * which asks for SCHED_FIFO again from inside the running thread, report
         * the refusal once. */
        (void) pthread_attr_setinheritsched(&pattr, PTHREAD_INHERIT_SCHED);
        rc = pthread_create(t, pattr_p, nros_posix_task_trampoline, start);
    }
    if (pattr_p != NULL) {
        (void) pthread_attr_destroy(pattr_p);
    }
    if (rc != 0) {
        free(start); /* no thread was created, so nothing else will */
        /* Issue 3120 -- EAGAIN is the transient shortage below, which the
         * caller retries; anything else (EINVAL from an attribute the
         * libc refuses) is said once. */
        if (rc != EAGAIN) {
            NROS_POSIX_REPORT("pthread_create", rc, false);
        }
        /* phase-364 W1 — NOMEM, not ERROR. `pthread_create` fails with EAGAIN
         * when the system is out of thread resources, and issue 0246 is exactly
         * that: a TRANSIENT failure on NuttX under load, which the sched task spawn
         * retries. A caller that reads this as permanent turns a momentary
         * shortage into a dead feature. */
        return NROS_PLATFORM_RET_NOMEM;
    }

    /* Priority, name and the rest of the start-up happen inside the task, in
     * `nros_posix_task_trampoline` (issue 3024). The naming note:
     *
     * Naming is best-effort: it reaches crash dumps, `ps -L`, `top -H`, gdb's
     * `info threads` and the boot thread census, and a kernel that declines
     * must not fail the spawn.
     *
     * glibc only, and keyed on the C LIBRARY, not the OS, as `sem_clockwait`
     * below is: `pthread_setname_np` is a glibc extension (since 2.12) that its
     * header declares only under `_GNU_SOURCE`, which this file deliberately
     * does not define, so the prototype is supplied when the header withheld
     * it. Gating on `_GNU_SOURCE` itself, as this did before, compiled the call
     * out of every build in the tree, because none defines it. musl, NuttX and
     * the BSDs keep their own spellings or none, and spawn unnamed, as before.
     *
     * The kernel keeps 15 bytes of name plus the NUL (`TASK_COMM_LEN`), and
     * glibc REFUSES a longer one with ERANGE rather than cutting it, so a long
     * name would leave the thread unnamed. It is cut when the start record
     * copies it: callers should put what tells two threads apart first. */
    return NROS_PLATFORM_RET_OK;
}

int8_t nros_platform_task_join(void *task) {
    if (task == NULL) {
        return -1;
    }
    int rc = pthread_join(*(pthread_t *) task, NULL);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_join", rc, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_task_detach(void *task) {
    if (task == NULL) {
        return -1;
    }
    int rc = pthread_detach(*(pthread_t *) task);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_detach", rc, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_task_cancel(void *task) {
    if (task == NULL) {
        return -1;
    }
    int rc = pthread_cancel(*(pthread_t *) task);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_cancel", rc, false);
        return -1;
    }
    return 0;
}

void nros_platform_task_exit(void) {
    pthread_exit(NULL);
}

void nros_platform_task_free(void **task) {
    (void) task;
    /* Storage is caller-owned; nothing to free here. */
}

/* ---- Non-recursive mutex ---- */

/* Issue 1907 -- every mutex here inherits priority.
 *
 * The POSIX default protocol is PTHREAD_PRIO_NONE, on glibc and NuttX alike,
 * so a low-priority thread holding one of these mutexes could be preempted
 * indefinitely by a middle-priority one while a high-priority thread waited
 * on it: an unbounded priority inversion. Issue 1196 exempts mutex waits
 * from its "no unbounded wait" rule on the grounds that every port's mutex
 * inherits priority, and on this port that was not true.
 *
 * NuttX supports the protocol only when its kernel is built with
 * CONFIG_PRIORITY_INHERITANCE; without it `pthread_mutexattr_setprotocol`
 * returns ENOTSUP at runtime. NuttX does not define
 * `_POSIX_THREAD_PRIO_INHERIT`, so the kernel option is the only thing to
 * test, and a kernel without it is refused here at compile time rather than
 * at the first mutex. The in-tree NuttX defconfigs set it. */
#if defined(__NuttX__) && !defined(CONFIG_PRIORITY_INHERITANCE)
// issue 1907.
#  error "nros-platform-posix on NuttX needs CONFIG_PRIORITY_INHERITANCE=y: set it in the board defconfig"
#endif


/* GitHub #6456 (RFC-0151 D18, fact 4) -- the lock hold-time probe.
 *
 * Off unless the build defines NROS_LOCK_HOLD_PROBE (for a measurement run,
 * `CFLAGS=-DNROS_LOCK_HOLD_PROBE=1`: cc-rs adds it to every C unit it
 * compiles, this port's and the zenoh shim's alike). It times every hold of
 * every mutex taken through this port, from the lock that acquired it to the
 * unlock that released it. A condvar wait ends a hold and its wake-up starts
 * the next one, because the wait releases the mutex. A recursive mutex is
 * timed from its outermost lock to its outermost unlock.
 *
 * The accounting is written only by the thread that holds the mutex, so the
 * mutex itself serialises it; only claiming a slot for a new mutex is atomic.
 * A caller may name a mutex (`nros_lock_probe_name`); an unnamed one is
 * reported by address. At exit it prints one `LOCK_HOLD` line per mutex
 * that was held: count, mean, p50, p99 and max in microseconds. The
 * percentiles come from 1 µs buckets up to NROS_LP_BUCKETS µs; a longer hold
 * lands in the last bucket, and the max is always exact. */
#if defined(NROS_LOCK_HOLD_PROBE)
#define NROS_LP_SLOTS 256
#define NROS_LP_BUCKETS 8192

typedef struct {
    _Atomic(uintptr_t) key;
    const char* name;
    uint32_t depth;
    uint64_t start_ns;
    uint64_t count;
    uint64_t sum_ns;
    uint64_t max_ns;
    uint32_t hist[NROS_LP_BUCKETS];
} nros_lp_slot_t;

static nros_lp_slot_t nros_lp_tab[NROS_LP_SLOTS];
static pthread_once_t nros_lp_once = PTHREAD_ONCE_INIT;

static uint64_t nros_lp_now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000u + (uint64_t)ts.tv_nsec;
}

static uint64_t nros_lp_percentile_us(const nros_lp_slot_t* e, uint64_t rank) {
    uint64_t seen = 0;
    for (uint32_t b = 0; b < NROS_LP_BUCKETS; b++) {
        seen += e->hist[b];
        if (seen >= rank) {
            return b;
        }
    }
    return NROS_LP_BUCKETS - 1;
}

static void nros_lp_report(void) {
    for (uint32_t i = 0; i < NROS_LP_SLOTS; i++) {
        const nros_lp_slot_t* e = &nros_lp_tab[i];
        uintptr_t key = atomic_load(&e->key);
        if (key == 0 || e->count == 0) {
            continue;
        }
        uint64_t p50 = nros_lp_percentile_us(e, (e->count + 1) / 2);
        uint64_t p99 = nros_lp_percentile_us(e, e->count - e->count / 100);
        if (e->name != NULL) {
            fprintf(stderr, "LOCK_HOLD name=%s", e->name);
        } else {
            fprintf(stderr, "LOCK_HOLD name=%#lx", (unsigned long)key);
        }
        fprintf(stderr, " count=%llu mean_us=%.2f p50_us=%llu p99_us=%llu max_us=%.2f\n",
                (unsigned long long)e->count, (double)e->sum_ns / (double)e->count / 1000.0,
                (unsigned long long)p50, (unsigned long long)p99, (double)e->max_ns / 1000.0);
    }
}

static void nros_lp_register_report(void) {
    atexit(nros_lp_report);
}

/* The slot of `m`, claimed on first sight; NULL when the table is full. */
static nros_lp_slot_t* nros_lp_slot(const void* m) {
    pthread_once(&nros_lp_once, nros_lp_register_report);
    uintptr_t key = (uintptr_t)m;
    uint32_t h = (uint32_t)((key >> 3) * 2654435761u) % NROS_LP_SLOTS;
    for (uint32_t n = 0; n < NROS_LP_SLOTS; n++) {
        nros_lp_slot_t* e = &nros_lp_tab[(h + n) % NROS_LP_SLOTS];
        uintptr_t cur = atomic_load(&e->key);
        if (cur == key) {
            return e;
        }
        if (cur == 0) {
            uintptr_t expected = 0;
            if (atomic_compare_exchange_strong(&e->key, &expected, key) || expected == key) {
                return e;
            }
        }
    }
    return NULL;
}

/* Called by the thread that now holds `m`. */
static void nros_lp_acquired(const void* m) {
    nros_lp_slot_t* e = nros_lp_slot(m);
    if (e != NULL && e->depth++ == 0) {
        e->start_ns = nros_lp_now_ns();
    }
}

#if defined(__GLIBC__)
#include <execinfo.h>
/* NROS_LOCK_HOLD_BT_US=<n> (run time): a hold of a NAMED lock longer than
 * n µs prints the releasing thread's call stack as raw addresses, beside the
 * executable's load base, so `addr2line -f -e <bin> <addr - base>` names the
 * path that held it. At most NROS_LP_BT_MAX stacks per run. glibc only. */
#define NROS_LP_BT_MAX 32
static _Atomic(int) nros_lp_bt_left = NROS_LP_BT_MAX;

static void nros_lp_backtrace(const nros_lp_slot_t* e, uint64_t held) {
    static long long threshold_us = -2;
    if (threshold_us == -2) {
        const char* v = getenv("NROS_LOCK_HOLD_BT_US");
        threshold_us = v != NULL ? atoll(v) : -1;
    }
    if (threshold_us < 0 || e->name == NULL || held / 1000u <= (uint64_t)threshold_us ||
        atomic_fetch_sub(&nros_lp_bt_left, 1) <= 0) {
        return;
    }
    void* frames[24];
    int n = backtrace(frames, 24);
    unsigned long base = 0;
    FILE* maps = fopen("/proc/self/maps", "r");
    if (maps != NULL) {
        if (fscanf(maps, "%lx", &base) != 1) {
            base = 0;
        }
        fclose(maps);
    }
    fprintf(stderr, "LOCK_HOLD_BT name=%s held_us=%llu base=%#lx frames=", e->name,
            (unsigned long long)(held / 1000u), base);
    for (int i = 0; i < n; i++) {
        fprintf(stderr, "%s%#lx", i ? "," : "", (unsigned long)frames[i]);
    }
    fputc('\n', stderr);
}
#else
#define nros_lp_backtrace(e, held) ((void)0)
#endif

static void nros_lp_record(nros_lp_slot_t* e) {
    uint64_t held = nros_lp_now_ns() - e->start_ns;
    nros_lp_backtrace(e, held);
    uint64_t b = held / 1000u;
    e->hist[b < NROS_LP_BUCKETS ? b : NROS_LP_BUCKETS - 1]++;
    e->count++;
    e->sum_ns += held;
    if (held > e->max_ns) {
        e->max_ns = held;
    }
}

/* Called by the thread that holds `m`, before it releases it. */
static void nros_lp_releasing(const void* m) {
    nros_lp_slot_t* e = nros_lp_slot(m);
    if (e != NULL && e->depth > 0 && --e->depth == 0) {
        nros_lp_record(e);
    }
}

/* A condvar wait releases `m` whatever its depth: end the hold, and return
 * the depth to restore once the wait has re-acquired it. */
static uint32_t nros_lp_wait_begins(const void* m) {
    nros_lp_slot_t* e = nros_lp_slot(m);
    if (e == NULL || e->depth == 0) {
        return 0;
    }
    uint32_t depth = e->depth;
    nros_lp_record(e);
    e->depth = 0;
    return depth;
}

static void nros_lp_wait_ends(const void* m, uint32_t depth) {
    nros_lp_slot_t* e = nros_lp_slot(m);
    if (e != NULL && depth > 0) {
        e->depth = depth;
        e->start_ns = nros_lp_now_ns();
    }
}

void nros_lock_probe_name(void* m, const char* name);
void nros_lock_probe_name(void* m, const char* name) {
    nros_lp_slot_t* e = nros_lp_slot(m);
    if (e != NULL) {
        e->name = name;
    }
}
#define NROS_LP_ACQUIRED(m) nros_lp_acquired(m)
#define NROS_LP_RELEASING(m) nros_lp_releasing(m)
#else
#define NROS_LP_ACQUIRED(m) ((void)0)
#define NROS_LP_RELEASING(m) ((void)0)
#endif

/* Initialise `m` as a priority-inheriting mutex of `type`. */
static int8_t nros_posix_pi_mutex_init(pthread_mutex_t *m, int type) {
    pthread_mutexattr_t attr;
    int err = pthread_mutexattr_init(&attr);
    if (err != 0) {
        NROS_POSIX_REPORT("pthread_mutexattr_init", err, false);
        return -1;
    }
    const char *call = "pthread_mutexattr_settype";
    err = pthread_mutexattr_settype(&attr, type);
    if (err == 0) {
        call = "pthread_mutexattr_setprotocol(PTHREAD_PRIO_INHERIT)";
        err = pthread_mutexattr_setprotocol(&attr, PTHREAD_PRIO_INHERIT);
    }
    if (err == 0) {
        call = "pthread_mutex_init";
        err = pthread_mutex_init(m, &attr);
    }
    pthread_mutexattr_destroy(&attr);
    if (err != 0) {
        NROS_POSIX_REPORT(call, err, true);
        return -1;
    }
    return 0;
}

int8_t nros_platform_mutex_init(void *m) {
    if (m == NULL) {
        return -1;
    }
    return nros_posix_pi_mutex_init((pthread_mutex_t *) m, PTHREAD_MUTEX_DEFAULT);
}

int8_t nros_platform_mutex_drop(void *m) {
    if (m == NULL) {
        return -1;
    }
    int rc = pthread_mutex_destroy((pthread_mutex_t *) m);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_mutex_destroy", rc, true);
        return -1;
    }
    return 0;
}

int8_t nros_platform_mutex_lock(void *m) {
    if (m == NULL) {
        return -1;
    }
    int rc = pthread_mutex_lock((pthread_mutex_t *) m);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_mutex_lock", rc, true);
        return -1;
    }
    NROS_LP_ACQUIRED(m);
    return 0;
}

int8_t nros_platform_mutex_try_lock(void *m) {
    if (m == NULL) {
        return -1;
    }
    int r = pthread_mutex_trylock((pthread_mutex_t *) m);
    if (r == 0) {
        NROS_LP_ACQUIRED(m);
        return 0;
    }
    if (r == EBUSY)    return 1;
    NROS_POSIX_REPORT("pthread_mutex_trylock", r, true);
    return -1;
}

int8_t nros_platform_mutex_unlock(void *m) {
    if (m == NULL) {
        return -1;
    }
    NROS_LP_RELEASING(m);
    int rc = pthread_mutex_unlock((pthread_mutex_t *) m);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_mutex_unlock", rc, true);
        return -1;
    }
    return 0;
}

/* ---- Recursive mutex ---- */

int8_t nros_platform_mutex_rec_init(void *m) {
    if (m == NULL) {
        return -1;
    }
    return nros_posix_pi_mutex_init((pthread_mutex_t *) m, PTHREAD_MUTEX_RECURSIVE);
}

int8_t nros_platform_mutex_rec_drop(void *m) {
    return nros_platform_mutex_drop(m);
}

int8_t nros_platform_mutex_rec_lock(void *m) {
    return nros_platform_mutex_lock(m);
}

int8_t nros_platform_mutex_rec_try_lock(void *m) {
    return nros_platform_mutex_try_lock(m);
}

int8_t nros_platform_mutex_rec_unlock(void *m) {
    return nros_platform_mutex_unlock(m);
}

/* ---- Condition variables ---- */

/* Issue 1906 -- the condvar keeps time on CLOCK_MONOTONIC, the clock
 * `nros_platform_clock_ns` reads, so `wait_until` can hand its deadline to
 * `pthread_cond_timedwait` unchanged. The default clock is CLOCK_REALTIME,
 * and the deadline used to be re-anchored on it: a wall-clock step during
 * the wait (NTP, a manual `date`) then moved the deadline with it, longer
 * when the clock stepped back and early when it stepped forward. Upstream
 * zenoh-pico's unix layer sets the same attribute. NuttX honours it too
 * (`pthread_condattr_setclock`, `cond->clockid`). */
int8_t nros_platform_condvar_init(void *cv) {
    if (cv == NULL) {
        return -1;
    }
    pthread_condattr_t attr;
    int rc = pthread_condattr_init(&attr);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_condattr_init", rc, false);
        return -1;
    }
    const char *call = "pthread_condattr_setclock(CLOCK_MONOTONIC)";
    rc = pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    if (rc == 0) {
        call = "pthread_cond_init";
        rc = pthread_cond_init((pthread_cond_t *) cv, &attr);
    }
    pthread_condattr_destroy(&attr);
    if (rc != 0) {
        NROS_POSIX_REPORT(call, rc, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_condvar_drop(void *cv) {
    if (cv == NULL) {
        return -1;
    }
    int rc = pthread_cond_destroy((pthread_cond_t *) cv);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_cond_destroy", rc, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_condvar_signal(void *cv) {
    if (cv == NULL) {
        return -1;
    }
    int rc = pthread_cond_signal((pthread_cond_t *) cv);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_cond_signal", rc, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_condvar_signal_all(void *cv) {
    if (cv == NULL) {
        return -1;
    }
    int rc = pthread_cond_broadcast((pthread_cond_t *) cv);
    if (rc != 0) {
        NROS_POSIX_REPORT("pthread_cond_broadcast", rc, false);
        return -1;
    }
    return 0;
}

/* Phase 124.B.7.a — ISR-safe signal.
 *
 * pthread_cond_signal is NOT async-signal-safe per POSIX (and glibc
 * gives no stronger guarantee), so callers from a POSIX signal
 * handler MUST NOT use this directly. The intended impl is a
 * `signalfd`/`eventfd` write forwarded by a runtime-owned worker
 * thread (Phase 124.B.7.c). For now, callers from thread context
 * (Rust panic handler, executor halt path) keep working through the
 * regular cond_signal — the signal-handler case returns -1 so the
 * caller can route through a self-pipe.
 *
 * Detecting "are we in a signal handler" portably is not possible;
 * caller discipline is the contract. Documented in the header. */
int8_t nros_platform_condvar_signal_from_isr(void *cv) {
    if (cv == NULL) {
        return -1;
    }
    /* TODO(124.B.7.c): forward via signalfd/eventfd self-pipe to a
     * worker thread that calls pthread_cond_signal under the wake
     * mutex. Today: same as condvar_signal — safe from any non-
     * signal-handler thread, undefined behaviour from a signal
     * handler. */
    return pthread_cond_signal((pthread_cond_t *) cv) == 0 ? 0 : -1;
}

int8_t nros_platform_condvar_wait_until(void *cv, void *m, uint64_t abstime_ms) {
    if (cv == NULL || m == NULL) {
        return -1;
    }
    /* `abstime_ms` is on the `nros_platform_clock_ns` epoch, which is
     * CLOCK_MONOTONIC, and so is this condvar's clock (`condvar_init`). The
     * deadline therefore passes straight through, with no re-anchoring that
     * a wall-clock step could move. */
    struct timespec deadline;
    deadline.tv_sec  = (time_t) (abstime_ms / 1000);
    deadline.tv_nsec = (long)   ((abstime_ms % 1000) * 1000000);
#if defined(NROS_LOCK_HOLD_PROBE)
    uint32_t lp_depth = nros_lp_wait_begins(m);
#endif
    int r = pthread_cond_timedwait((pthread_cond_t *) cv,
                                   (pthread_mutex_t *) m,
                                   &deadline);
#if defined(NROS_LOCK_HOLD_PROBE)
    nros_lp_wait_ends(m, lp_depth);
#endif
    if (r == 0)         return 0;
    if (r == ETIMEDOUT) return 1;
    NROS_POSIX_REPORT("pthread_cond_timedwait", r, true);
    return -1;
}

/* ============================================================
 *   Wake primitive (Phase 130)
 *
 *   Binary semaphore backed by `sem_t`. `signal_from_isr` is the
 *   async-signal-safe signal (issue 2696): what a POSIX signal handler, or
 *   a NuttX interrupt handler, may call. (phase-500 W1 deleted a darwin
 *   `pthread_cond_t` fallback: AGENTS.md bans `__APPLE__`
 *   branches, and macOS cannot build this port anyway — it has
 *   no `timer_create` — nor the Linux-only host board.)
 * ============================================================ */

/* Issue 2706 -- a NuttX interrupt handler may post a semaphore but not
 * `write`, so an interrupt's signal reaches a handle park's pipe through the
 * low-priority work queue (`work_queue` may be called from an interrupt). */
#if defined(__NuttX__) && defined(CONFIG_SCHED_LPWORK)
#include <nuttx/fs/fs.h>
#include <nuttx/wqueue.h>
#define NROS_POSIX_ISR_PIPE_WORK 1
#endif

typedef struct {
    sem_t sem;
    /* phase-521 W3 — a self-pipe, made on the first handle park only, so an
     * executor that never parks on a handle costs no descriptors (NuttX caps
     * them per task). `pipe_w` is read by `signal` from any thread, hence
     * atomic; `pipe_r` only by the one waiter. -1 until made. */
    int pipe_r;
    atomic_int pipe_w;
#ifdef NROS_POSIX_ISR_PIPE_WORK
    /* Issue 2706 -- the pipe byte an interrupt's signal queues. One item per
     * wake object: queued again while pending, it is re-queued, and one byte
     * is all a park needs. */
    struct work_s isr_pipe_work;
    /* The pipe's write end as a `struct file`, referenced while the pipe
     * exists. A descriptor names a file only in its own task's table, and the
     * work queue's thread is another task, so the worker writes through this
     * instead of `pipe_w`. NULL until the pipe is made. */
    FAR struct file *_Atomic isr_pipe_filep;
#endif
} nros_wake_t;

/* Write the self-pipe's byte, if a handle park made the pipe. Non-blocking:
 * a full pipe already holds a wake. `write` is async-signal-safe, as
 * `sem_post` is. */
static void nros_posix_wake_pipe_byte(nros_wake_t *wp) {
    int pw = atomic_load(&wp->pipe_w);
    if (pw >= 0) {
        const uint8_t one = 1;
        ssize_t r = write(pw, &one, 1);
        (void) r;
    }
}

/* phase-436 C2 — which clock a wake wait measures its deadline on.
 *
 * `sem_timedwait` reads its absolute deadline on CLOCK_REALTIME, so a wall-
 * clock step (NTP, `date -s`, a NuttX RTC set) moves every pending wait by
 * the step. The executor's own clock is CLOCK_MONOTONIC
 * (`nros_platform_clock_ns` above), so a REALTIME deadline is also a second
 * clock the executor's arithmetic never sees. `sem_clockwait` takes the clock
 * explicitly; it is POSIX.1-2024, NuttX has it, and glibc has had it since
 * 2.30 — but glibc declares it only under `_GNU_SOURCE`, which this file
 * deliberately does not define (the `pthread_setname_np` note in
 * `nros_platform_task_init` is the same case), so
 * the prototype is supplied here when the header withheld it.
 *
 * Anything else (musl today) keeps `sem_timedwait` on a REALTIME deadline
 * re-anchored from the monotonic one: still microsecond-resolution, but
 * exposed to wall-clock steps, as `wake_wait_ms` always was. */
#if defined(__NuttX__) || \
    (defined(__GLIBC__) && (__GLIBC__ > 2 || (__GLIBC__ == 2 && __GLIBC_MINOR__ >= 30)))
#define NROS_POSIX_HAVE_SEM_CLOCKWAIT 1
#if defined(__GLIBC__) && !defined(__USE_GNU)
extern int sem_clockwait(sem_t *sem, clockid_t clockid, const struct timespec *abstime);
#endif
#endif

/* Block on `wp` until signalled or until `rel_ns` from now has elapsed on
 * CLOCK_MONOTONIC. Returns 0 = signalled, 1 = timed out, -1 = error.
 *
 * One wait for both entry points below, so the millisecond ABI and the
 * microsecond park cannot disagree about the clock or the timeout mapping. */
static int8_t nros_posix_wake_wait_rel_ns(nros_wake_t *wp, uint64_t rel_ns) {
    struct timespec ts;
#ifdef NROS_POSIX_HAVE_SEM_CLOCKWAIT
    const clockid_t clk = CLOCK_MONOTONIC;
#else
    const clockid_t clk = CLOCK_REALTIME;
#endif
    if (clock_gettime(clk, &ts) != 0) {
        NROS_POSIX_REPORT("clock_gettime", errno, false);
        return -1;
    }
    ts.tv_sec  += (time_t) (rel_ns / 1000000000ULL);
    ts.tv_nsec += (long)   (rel_ns % 1000000000ULL);
    if (ts.tv_nsec >= 1000000000L) {
        ts.tv_sec  += 1;
        ts.tv_nsec -= 1000000000L;
    }
    for (;;) {
#ifdef NROS_POSIX_HAVE_SEM_CLOCKWAIT
        int r = sem_clockwait(&wp->sem, clk, &ts);
#else
        int r = sem_timedwait(&wp->sem, &ts);
#endif
        if (r == 0) {
            /* Issue 2696 — `signal_from_isr` posts without the coalescing
             * `sem_getvalue` guard (that call is not async-signal-safe), so
             * the count may be above one: drain it, so the next wait parks
             * instead of returning at once for a wake already served. */
            while (sem_trywait(&wp->sem) == 0) {
            }
            return 0;
        }
        if (errno == ETIMEDOUT) return 1;
        if (errno == EINTR)     continue;
        NROS_POSIX_REPORT("sem_timedwait", errno, false);
        return -1;
    }
}

#ifndef __NuttX__
int  nros_posix_termination_wake_add(int8_t (*post)(void *w), void *w);
void nros_posix_termination_wake_remove(void *w);
#endif

int8_t nros_platform_wake_init(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    wp->pipe_r = -1;
    atomic_init(&wp->pipe_w, -1);
#ifdef NROS_POSIX_ISR_PIPE_WORK
    memset(&wp->isr_pipe_work, 0, sizeof(wp->isr_pipe_work));
    atomic_init(&wp->isr_pipe_filep, NULL);
#endif
    if (sem_init(&wp->sem, 0, 0) != 0) {
        NROS_POSIX_REPORT("sem_init", errno, false);
        return -1;
    }
#ifndef __NuttX__
    /* phase-521 W6 — a termination signal posts this object, so a parked
     * executor sees the guard's flag at once (termination.c). NuttX compiles
     * this file without termination.c and has no guard. Issue 2696 — the
     * post runs in the signal handler, so it is the async-signal-safe one:
     * the thread signal's `sem_getvalue` is not. */
    (void) nros_posix_termination_wake_add(nros_platform_wake_signal_from_isr, w);
#endif
    return 0;
}

int8_t nros_platform_wake_drop(void *w) {
    if (w == NULL) return 0;
#ifndef __NuttX__
    nros_posix_termination_wake_remove(w);
#endif
    nros_wake_t *wp = (nros_wake_t *) w;
#ifdef NROS_POSIX_ISR_PIPE_WORK
    /* Issue 2706 -- a queued pipe byte must not run on freed storage. */
    (void) work_cancel_sync(LPWORK, &wp->isr_pipe_work);
    {
        FAR struct file *filep = atomic_exchange(&wp->isr_pipe_filep, NULL);
        if (filep != NULL) (void) file_put(filep);
    }
#endif
    int pw = atomic_exchange(&wp->pipe_w, -1);
    if (pw >= 0) close(pw);
    if (wp->pipe_r >= 0) close(wp->pipe_r);
    wp->pipe_r = -1;
    if (sem_destroy(&wp->sem) != 0) {
        NROS_POSIX_REPORT("sem_destroy", errno, false);
        return -1;
    }
    return 0;
}

int8_t nros_platform_wake_wait_ms(void *w, uint32_t timeout_ms) {
    if (w == NULL) return -1;
    return nros_posix_wake_wait_rel_ns((nros_wake_t *) w, (uint64_t) timeout_ms * 1000000ULL);
}

/* phase-436 C2 — the optional microsecond park, for POSIX and therefore for
 * NuttX, which compiles this file.
 *
 * `nros_platform_wake_wait_ms` floors every wait at a millisecond through its
 * `uint32_t timeout_ms` signature; the semaphore wait underneath takes a
 * timespec and has no such floor. This is the same wait without it, so a
 * sub-millisecond park is a sub-millisecond park instead of either a whole
 * millisecond or (truncated) a non-blocking poll.
 *
 * `deadline_us` is what the executor's `ParkUntilFn` passes: microseconds
 * from now, already rounded up to `nros_platform_wake_park_granularity_us`.
 * It is turned into an ABSOLUTE deadline on CLOCK_MONOTONIC — the clock
 * `nros_platform_clock_ns` reads, so the park and the executor that sized it
 * measure time the same way — and an EINTR resumes against that same absolute
 * deadline rather than restarting the interval.
 *
 * `w` MUST be the executor's own wake object (`wake_raw_ptr` /
 * `nros_cpp_executor_wake_handle`): the backend's listener signals that one,
 * and a park on anything else cannot be broken by data arriving.
 *
 * Contract: 0 = signalled, 1 = deadline expired, -1 = cannot park. */
int8_t nros_platform_wake_park_until_us(void *w, uint64_t deadline_us) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (deadline_us == 0u) {
        /* Non-blocking take, matching Zephyr's K_NO_WAIT and ThreadX's
         * TX_NO_WAIT for a zero request. */
        for (;;) {
            if (sem_trywait(&wp->sem) == 0) return 0;
            if (errno == EAGAIN) return 1;
            if (errno == EINTR)  continue;
            return -1;
        }
    }
    /* Clamp to the longest wait the millisecond ABI can already express
     * (UINT32_MAX ms, ~49.7 days). A longer request would only risk wrapping
     * a 32-bit `time_t` into a deadline in the PAST — an immediate timeout —
     * and the executor re-parks after a timeout anyway. */
    const uint64_t max_us = (uint64_t) UINT32_MAX * 1000ULL;
    uint64_t rel_us = deadline_us > max_us ? max_us : deadline_us;
    return nros_posix_wake_wait_rel_ns(wp, rel_us * 1000ULL);
}

/* The finest park the function above can express, in microseconds — the
 * resolution of the clock its deadline is measured on, rounded UP to whole
 * microseconds and never reported as zero (issue 1242's rule: the port states
 * what it can do; it does not claim the ABI's millisecond, nor finer than its
 * clock).
 *
 * One spelling answers both kernels this file builds for, because each one's
 * `clock_getres` already says the true thing:
 *  * Linux hrtimers: 1 ns, so 1 us. Wake-up LATENESS (scheduling, the
 *    per-thread timer slack, 50 us by default for SCHED_OTHER) is not
 *    granularity — the request is expressed exactly and the jitter monitor
 *    measures how late it actually lands.
 *  * NuttX: `NSEC_PER_TICK`, i.e. CONFIG_USEC_PER_TICK (10 ms by default),
 *    which IS the floor of its watchdog-timed `sem_clockwait`. */
uint64_t nros_platform_wake_park_granularity_us(void) {
#ifdef NROS_POSIX_HAVE_SEM_CLOCKWAIT
    const clockid_t clk = CLOCK_MONOTONIC;
#else
    const clockid_t clk = CLOCK_REALTIME;
#endif
    struct timespec res;
    if (clock_getres(clk, &res) != 0) {
        /* Unknown: report the millisecond the required ABI already promises
         * rather than claim a resolution nobody measured. */
        return 1000u;
    }
    uint64_t ns = (uint64_t) res.tv_sec * 1000000000ULL + (uint64_t) res.tv_nsec;
    uint64_t us = (ns + 999ULL) / 1000ULL;
    return us == 0u ? 1u : us;
}

int8_t nros_platform_wake_signal(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    /* Coalesce signals: only post if not already pending so the
     * binary semaphore stays at value <= 1. EAGAIN means already
     * signaled (POSIX SEM_VALUE_MAX overflow not relevant here
     * because we never exceed 1 with the getvalue guard).
     *
     * phase-521 W3 — a pending post needs no pipe byte either: a handle park
     * takes the semaphore before it polls, and a post that lands after that
     * take finds the pipe already made (it is made before the take), so it
     * writes the byte below. */
    int val = 0;
    if (sem_getvalue(&wp->sem, &val) != 0) {
        NROS_POSIX_REPORT("sem_getvalue", errno, false);
        return -1;
    }
    if (val > 0) return 0;
    if (sem_post(&wp->sem) != 0) {
        NROS_POSIX_REPORT("sem_post", errno, false);
        return -1;
    }
    nros_posix_wake_pipe_byte(wp);
    return 0;
}

/* Issue 2696 — the signal a POSIX signal handler may call. Only
 * async-signal-safe calls: `sem_post` and a pipe `write`, no `sem_getvalue`
 * (not on that list), so the count may pass one; the waiter drains it.
 * `errno` is the interrupted code's, so it is restored.
 *
 * Issue 2706 -- on NuttX, what an INTERRUPT handler may call. `sem_post` is
 * interrupt-safe there; `write` is not, so when a handle park has made the
 * pipe, its byte is written by the low-priority work queue instead, after
 * the post (the park drains the pipe and then takes the post). The worker
 * writes through the pipe's `struct file`, since its thread is another task
 * and the descriptor means nothing in that task's table. A NuttX
 * configuration without `CONFIG_SCHED_LPWORK` has no such queue: the post
 * still wakes a semaphore wait, but a handle park would sleep to its
 * deadline, so it returns -1 then and `trigger_from_isr` says the wake did
 * not reach the waiter. */
#ifdef NROS_POSIX_ISR_PIPE_WORK
static void nros_posix_wake_isr_pipe_worker(FAR void *arg) {
    nros_wake_t *wp = (nros_wake_t *) arg;
    FAR struct file *filep = atomic_load(&wp->isr_pipe_filep);
    if (filep != NULL) {
        const uint8_t one = 1;
        (void) file_write(filep, &one, 1);
    }
}
#endif

int8_t nros_platform_wake_signal_from_isr(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
#if defined(__NuttX__)
    if (sem_post(&wp->sem) != 0) return -1;
    if (atomic_load(&wp->pipe_w) < 0) return 0;
#  ifdef NROS_POSIX_ISR_PIPE_WORK
    return work_queue(LPWORK, &wp->isr_pipe_work, nros_posix_wake_isr_pipe_worker, wp, 0) == 0
               ? 0
               : -1;
#  else
    return -1;
#  endif
#else
    int saved = errno;
    int8_t rc = sem_post(&wp->sem) == 0 ? 0 : -1;
    nros_posix_wake_pipe_byte(wp);
    errno = saved;
    return rc;
#endif
}

/* phase-521 W3 (RFC-0113 D3) — the park over the wake object AND the RMW
 * sessions' OS handles: what a sched task waits on when a session's readiness is a
 * file descriptor (XRCE's UDP socket) rather than a wake callback.
 *
 * The semaphore cannot be polled, so the wake object gains a self-pipe the
 * first time it parks here, and `signal` writes a byte to it after its post.
 * The park takes the semaphore before polling (a post that is already there
 * ends the park at once), and when the pipe fires it drains it and takes the
 * matching post. A byte whose post was already taken by a plain
 * `wake_wait_ms` is stale and the park goes on waiting.
 *
 * The deadline is microseconds from now on CLOCK_MONOTONIC, the executor's
 * clock, and an EINTR resumes against the same absolute deadline. `ppoll`
 * takes a timespec, so a sub-millisecond park stays sub-millisecond; where it
 * is not declared, `poll`'s millisecond is rounded UP, never down. */
/* Issue 2854: every Linux libc has `ppoll` (the kernel has had the syscall
 * since 2.6.16), not glibc alone. Keyed on glibc, a musl image fell back to
 * `poll` and rounded every sub-millisecond park UP to a whole millisecond,
 * while `nros_platform_wake_park_granularity_us` (clock_getres) still claimed
 * 1 us: a 1 kHz timer overslept each period and fired at ~845 Hz on a musl
 * board. musl and glibc both declare it only under _GNU_SOURCE, which this TU
 * does not define, so the prototype is stated; it matches both. */
#if defined(__NuttX__) || defined(__linux__)
#define NROS_POSIX_HAVE_PPOLL 1
#if defined(__linux__) && !defined(__USE_GNU) && !defined(_GNU_SOURCE)
#include <signal.h>
extern int ppoll(struct pollfd *fds, nfds_t nfds, const struct timespec *tmo_p,
                 const sigset_t *sigmask);
#endif
#endif

/* The most handles one park multiplexes: the executor's own cap, one per
 * session of a sched task, with room to spare. More is refused (-1), never
 * truncated, because a dropped handle is a missed wake. */
#define NROS_POSIX_PARK_MAX_HANDLES 8

static int nros_posix_wake_make_pipe(nros_wake_t *wp) {
    int fds[2];
    if (pipe(fds) != 0) {
        NROS_POSIX_REPORT("pipe", errno, false);
        return -1;
    }
    for (int i = 0; i < 2; ++i) {
        int fl = fcntl(fds[i], F_GETFL);
        if (fl < 0 || fcntl(fds[i], F_SETFL, fl | O_NONBLOCK) != 0 ||
            fcntl(fds[i], F_SETFD, FD_CLOEXEC) != 0) {
            close(fds[0]);
            close(fds[1]);
            return -1;
        }
    }
#ifdef NROS_POSIX_ISR_PIPE_WORK
    /* Issue 2706 -- the reference the work-queue writer holds (see the
     * struct). Taken before the pipe is published, so an interrupt that sees
     * `pipe_w` finds it. */
    {
        FAR struct file *filep = NULL;
        if (file_get(fds[1], &filep) != 0) {
            close(fds[0]);
            close(fds[1]);
            return -1;
        }
        atomic_store(&wp->isr_pipe_filep, filep);
    }
#endif
    wp->pipe_r = fds[0];
    atomic_store(&wp->pipe_w, fds[1]);
#if defined(__NuttX__) && !defined(NROS_POSIX_ISR_PIPE_WORK)
    /* Issue 2706 -- named once, in thread context, where the refusal is
     * decided: an interrupt can post this object's semaphore but cannot
     * reach this pipe, so `trigger_from_isr` returns false for every wake
     * object that parks on handles. */
    static atomic_int warned;
    if (atomic_exchange(&warned, 1) == 0) {
        fprintf(stderr,
                "nros: an interrupt cannot wake a handle park on this NuttX build: "
                "CONFIG_SCHED_LPWORK required for handle park (the interrupt-safe "
                "wake queues the pipe byte on the low-priority work queue); "
                "trigger_from_isr returns false until it is set\n");
    }
#endif
    return 0;
}

static uint64_t nros_posix_monotonic_us(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (uint64_t) ts.tv_sec * 1000000ULL + (uint64_t) ts.tv_nsec / 1000ULL;
}

int8_t nros_platform_wake_park_handles_us(void *w, const int32_t *handles, size_t n,
                                          uint64_t deadline_us) {
    if (w == NULL || (n > 0 && handles == NULL) || n > NROS_POSIX_PARK_MAX_HANDLES) {
        return -1;
    }
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->pipe_r < 0 && nros_posix_wake_make_pipe(wp) != 0) {
        return -1;
    }
    /* A signal already posted ends the park now. */
    if (sem_trywait(&wp->sem) == 0) return 0;

    struct pollfd pfds[1 + NROS_POSIX_PARK_MAX_HANDLES];
    pfds[0].fd = wp->pipe_r;
    pfds[0].events = POLLIN;
    for (size_t i = 0; i < n; ++i) {
        pfds[1 + i].fd = handles[i];
        pfds[1 + i].events = POLLIN;
    }
    const nfds_t nfds = (nfds_t) (1 + n);
    const uint64_t max_us = (uint64_t) UINT32_MAX * 1000ULL;
    const uint64_t rel_us = deadline_us > max_us ? max_us : deadline_us;
    const uint64_t end_us = nros_posix_monotonic_us() + rel_us;

    for (;;) {
        const uint64_t now_us = nros_posix_monotonic_us();
        const uint64_t left_us = now_us >= end_us ? 0 : end_us - now_us;
        for (nfds_t i = 0; i < nfds; ++i) pfds[i].revents = 0;
#ifdef NROS_POSIX_HAVE_PPOLL
        struct timespec tmo;
        tmo.tv_sec = (time_t) (left_us / 1000000ULL);
        tmo.tv_nsec = (long) ((left_us % 1000000ULL) * 1000ULL);
        int r = ppoll(pfds, nfds, &tmo, NULL);
#else
        int r = poll(pfds, nfds, (int) ((left_us + 999ULL) / 1000ULL));
#endif
        if (r < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (r == 0) return 1;
        for (size_t i = 0; i < n; ++i) {
            if (pfds[1 + i].revents != 0) return 0;
        }
        if (pfds[0].revents != 0) {
            uint8_t buf[16];
            while (read(wp->pipe_r, buf, sizeof buf) > 0) {
            }
            if (sem_trywait(&wp->sem) == 0) return 0;
            /* Stale: that post was already taken. Keep waiting. */
            if (left_us == 0) return 1;
        }
    }
}

size_t nros_platform_wake_storage_size(void) {
    return sizeof(nros_wake_t);
}

size_t nros_platform_wake_storage_align(void) {
    return _Alignof(nros_wake_t);
}

/* phase-359 W10 — opaque-storage sizing for `task`, the sibling of the wake
 * probes above. `task_init`'s contract says the implementor decides the size;
 * these let a caller ASK instead of hard-coding it (issue 0570's trap). */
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
size_t nros_platform_mutex_storage_size(void) { return sizeof(pthread_mutex_t); }
size_t nros_platform_mutex_storage_align(void) { return _Alignof(pthread_mutex_t); }
size_t nros_platform_mutex_rec_storage_size(void) { return sizeof(pthread_mutex_t); }
size_t nros_platform_mutex_rec_storage_align(void) { return _Alignof(pthread_mutex_t); }
size_t nros_platform_condvar_storage_size(void) { return sizeof(pthread_cond_t); }
size_t nros_platform_condvar_storage_align(void) { return _Alignof(pthread_cond_t); }

_Static_assert(NROS_PLATFORM_MUTEX_STORAGE_SIZE >= sizeof(pthread_mutex_t),
               "NROS_PLATFORM_MUTEX_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE >= sizeof(pthread_mutex_t),
               "NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_CONDVAR_STORAGE_SIZE >= sizeof(pthread_cond_t),
               "NROS_PLATFORM_CONDVAR_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_TASK_STORAGE_SIZE >= sizeof(pthread_t),
               "NROS_PLATFORM_TASK_STORAGE_SIZE too small for this port");


/* ============================================================
 *   Critical section (Phase 121.9)
 * ============================================================ */
/* Process-wide recursive mutex. Lazy-initialised on first use via
 * pthread_once. Token is unused (returns 0) because the recursive
 * mutex already tracks nesting. */
static pthread_mutex_t s_cs_mutex;
static pthread_once_t  s_cs_once = PTHREAD_ONCE_INIT;

static void cs_init(void) {
    pthread_mutexattr_t attr;
    pthread_mutexattr_init(&attr);
    pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(&s_cs_mutex, &attr);
    pthread_mutexattr_destroy(&attr);
}

uint32_t nros_platform_critical_section_acquire(void) {
    pthread_once(&s_cs_once, cs_init);
    pthread_mutex_lock(&s_cs_mutex);
    return 0;
}

void nros_platform_critical_section_release(uint32_t token) {
    (void) token;
    pthread_mutex_unlock(&s_cs_mutex);
}

/* ============================================================
 *   Logging (Phase 88)
 *
 *   Render as `[<LEVEL>] <name>: <message>\n`. Body is pre-formatted
 *   by `nros-log`; we only prepend severity + name and append the
 *   newline. Mutex guards the sink so multi-thread writes land one line
 *   at a time. Not ISR-safe (POSIX has no ISR).
 * ============================================================ */
#include <stdio.h>
#ifdef __NuttX__
#include <syslog.h>
#endif

static const char *severity_label_log(uint8_t s) {
    switch (s) {
    case 0: return "TRACE";
    case 1: return "DEBUG";
    case 2: return "INFO";
    case 3: return "WARN";
    case 4: return "ERROR";
    case 5: return "FATAL";
    default: return "?";
    }
}

static pthread_mutex_t s_log_mutex = PTHREAD_MUTEX_INITIALIZER;

/* RFC-0079 / issue 0765 — adopt a sched task's declared priority on the CALLING
 * thread, and SAY what happened.
 *
 * The sibling of `nros_nuttx_apply_current_priority` and
 * `freertos_apply_sched_task_priority`: one implementation per port, one marker, and
 * a refusal that is reported rather than absorbed. It exists because the Linux
 * board spawns its sched tasks with `std::thread::scope`, which never reaches this
 * file's `task_init` — so the attribute path that gives NuttX its priorities
 * cannot reach a native sched task, and eleven `[tasks.*.posix] priority` pins in the
 * tree were inert with nothing saying so.
 *
 * `priority` is the RAW SCHED_FIFO value, the vocabulary issue 0623 settled on
 * after a normalised scale silently inverted a sched task against the transport band.
 * 0 means "undeclared" — keep what was inherited, as on NuttX.
 *
 * Returns 1 when applied, 0 otherwise. Never fatal: an unprivileged host is the
 * common case for `just ci`, and refusing to boot there would trade a silent
 * degradation for a stopped test suite. The operator gets a line instead. */
int nros_posix_apply_current_priority(const char *name, uint32_t priority);
int nros_posix_apply_current_priority(const char *name, uint32_t priority) {
    const char *tname = (name != NULL) ? name : "?";
    if (priority == 0u) {
        return 0;
    }
    int lo = sched_get_priority_min(SCHED_FIFO);
    int hi = sched_get_priority_max(SCHED_FIFO);
    int want = (int) priority;
    if (want < lo) {
        want = lo;
    }
    if (want > hi) {
        want = hi;
    }
    struct sched_param sp;
    memset(&sp, 0, sizeof(sp));
    sp.sched_priority = want;
    int rc = pthread_setschedparam(pthread_self(), SCHED_FIFO, &sp);
    if (rc == 0) {
        printf("nros: sched task priority set sched_task=`%s` prio=%d\n", tname, want);
        /* A sched task's spin loop never returns, and stdout to a PIPE is
         * block-buffered — so without this the marker sits in a buffer that is
         * flushed at exit, i.e. never, and every piped reader (every e2e
         * harness) sees nothing. Measured: invisible under a plain pipe,
         * visible under `stdbuf -o0`. A diagnostic nobody can read is not a
         * diagnostic, which is the whole failure this line exists to fix. */
        fflush(stdout);
        return 1;
    }
    if (rc == EPERM) {
        static int reported;
        if (!reported) {
            reported = 1;
            fprintf(stderr,
                    "[warn] nros: SCHED_FIFO is REFUSED for this process (EPERM), so every "
                    "sched task's declared priority is INERT and the kernel runs them all at the "
                    "default policy. Sched task ordering is then whatever SCHED_OTHER decides.\n"
                    "       Grant the capability to the binary that runs the sched tasks:\n"
                    "           sudo setcap cap_sys_nice+ep <executable>\n"
                    "       Re-run it after EVERY rebuild: a file capability is bound to the "
                    "file's CONTENTS, so replacing the binary drops it. Or raise "
                    "RLIMIT_RTPRIO for the user.\n");
        }
    }
    printf("nros: sched task priority FAILED sched_task=`%s` prio=%d rc=%d — sched task runs at inherited "
           "priority\n",
           tname, want, rc);
    fflush(stdout); /* see the note above */
    return 0;
}

/* Issue 2018 (RFC-0108 As-built) -- a level's budget as a Linux
 * SCHED_DEADLINE reservation: `runtime` = the budget, `period` = the
 * replenishment period, `deadline` = the declared relative deadline when it
 * lies within [budget, period], else the period. All in nanoseconds, as
 * sched_setattr(2) takes them. Returns 1 and writes the three when the level
 * declares a reservation the kernel can be asked for (`real_time` with a
 * budget and a period, budget <= period, budget >= 1024 ns, the kernel's
 * floor), 0 otherwise. Pure: the arithmetic the runner applies, testable
 * without the privilege the call needs. */
int nros_posix_deadline_attr(const char *sched_task_class, uint64_t budget_us, uint64_t period_us,
                             uint64_t deadline_us, uint64_t *runtime_ns, uint64_t *deadline_ns,
                             uint64_t *period_ns);
int nros_posix_deadline_attr(const char *sched_task_class, uint64_t budget_us, uint64_t period_us,
                             uint64_t deadline_us, uint64_t *runtime_ns, uint64_t *deadline_ns,
                             uint64_t *period_ns) {
    if (sched_task_class == NULL || strcmp(sched_task_class, "real_time") != 0 || budget_us == 0u ||
        period_us == 0u || budget_us > period_us) {
        return 0;
    }
    /* Past this the nanosecond products overflow; no level declares it. */
    if (period_us > UINT64_MAX / 1000u) {
        return 0;
    }
    uint64_t rt = budget_us * 1000u;
    uint64_t pd = period_us * 1000u;
    uint64_t dl = pd;
    if (deadline_us != 0u && deadline_us >= budget_us && deadline_us <= period_us) {
        dl = deadline_us * 1000u;
    }
    if (rt < 1024u) {
        return 0;
    }
    if (runtime_ns != NULL) {
        *runtime_ns = rt;
    }
    if (deadline_ns != NULL) {
        *deadline_ns = dl;
    }
    if (period_ns != NULL) {
        *period_ns = pd;
    }
    return 1;
}

/* Issue 2018 -- put the CALLING thread (a level's) under SCHED_DEADLINE
 * with its sched task's budget (`nros_posix_deadline_attr`). The kernel then
 * enforces the budget: a level that runs past it is throttled until its next
 * period. Returns 1 when the kernel accepted it, 0 otherwise -- the level then
 * keeps its SCHED_FIFO priority (or the default policy) and the executor's
 * cooperative budget is the enforcement. Never fatal, like the priority
 * above: an unprivileged host (no CAP_SYS_NICE) is the common case, and the
 * operator gets one line naming the fix, plus a per-level line. Marker:
 * `nros: deadline budget set sched_task=...`. Linux only; elsewhere it says so. */
int nros_posix_apply_current_deadline(const char *name, const char *sched_task_class,
                                      uint64_t budget_us, uint64_t period_us,
                                      uint64_t deadline_us);
int nros_posix_apply_current_deadline(const char *name, const char *sched_task_class,
                                      uint64_t budget_us, uint64_t period_us,
                                      uint64_t deadline_us) {
    const char *tname = (name != NULL) ? name : "?";
    uint64_t rt = 0;
    uint64_t dl = 0;
    uint64_t pd = 0;
    if (!nros_posix_deadline_attr(sched_task_class, budget_us, period_us, deadline_us, &rt, &dl,
                                  &pd)) {
        return 0;
    }
#if defined(__linux__) && defined(SYS_sched_setattr)
    /* The kernel's `struct sched_attr` (include/uapi/linux/sched/types.h),
     * SCHED_ATTR_SIZE_VER0: 48 bytes. */
    struct {
        uint32_t size;
        uint32_t sched_policy;
        uint64_t sched_flags;
        int32_t sched_nice;
        uint32_t sched_priority;
        uint64_t sched_runtime;
        uint64_t sched_deadline;
        uint64_t sched_period;
    } attr;
    memset(&attr, 0, sizeof(attr));
    attr.size = (uint32_t) sizeof(attr);
    attr.sched_policy = 6u; /* SCHED_DEADLINE */
    attr.sched_runtime = rt;
    attr.sched_deadline = dl;
    attr.sched_period = pd;
    if (syscall(SYS_sched_setattr, 0, &attr, 0u) == 0) {
        printf("nros: deadline budget set sched_task=`%s` %lluus/%lluus (deadline %lluus)\n", tname,
               (unsigned long long) budget_us, (unsigned long long) period_us,
               (unsigned long long) (dl / 1000u));
        fflush(stdout);
        return 1;
    }
    int err = errno;
    if (err == EPERM) {
        static int reported;
        if (!reported) {
            reported = 1;
            fprintf(stderr,
                    "[warn] nros: SCHED_DEADLINE is REFUSED for this process (EPERM), so "
                    "every level's declared budget is enforced by the executor only, at "
                    "callback boundaries, and not by the kernel.\n"
                    "       Grant the capability to the binary that runs the levels:\n"
                    "           sudo setcap cap_sys_nice+ep <executable>\n"
                    "       (EPERM also means a level pinned to fewer CPUs than its root "
                    "domain: SCHED_DEADLINE needs the whole domain.)\n");
        }
    }
    printf("nros: deadline budget FAILED sched_task=`%s` errno=%d%s -- the executor enforces the "
           "budget\n",
           tname, err, (err == EBUSY) ? " (admission: the CPU bandwidth is taken)" : "");
    fflush(stdout);
    return 0;
#else
    (void) rt;
    (void) dl;
    (void) pd;
    printf("nros: deadline budget declared for sched_task=`%s` but this platform has no "
           "kernel deadline reservation -- the executor enforces the budget\n",
           tname);
    fflush(stdout);
    return 0;
#endif
}

void nros_platform_log_write(uint8_t severity,
                             const uint8_t *name_ptr, uintptr_t name_len,
                             const uint8_t *msg_ptr,  uintptr_t msg_len) {
    if (msg_ptr == NULL && msg_len > 0) {
        return;
    }
    const char *label = severity_label_log(severity);
    pthread_mutex_lock(&s_log_mutex);
#ifdef __NuttX__
    if (name_ptr != NULL && name_len > 0) {
        syslog(LOG_INFO, "[%s] %.*s: %.*s",
               label,
               (int) name_len, (const char *) name_ptr,
               (int) msg_len,  (const char *) msg_ptr);
    } else {
        syslog(LOG_INFO, "[%s] %.*s",
               label,
               (int) msg_len, (const char *) msg_ptr);
    }
#else
    if (name_ptr != NULL && name_len > 0) {
        fprintf(stderr, "[%s] %.*s: %.*s\n",
                label,
                (int) name_len, (const char *) name_ptr,
                (int) msg_len,  (const char *) msg_ptr);
    } else {
        fprintf(stderr, "[%s] %.*s\n",
                label,
                (int) msg_len, (const char *) msg_ptr);
    }
#endif
    pthread_mutex_unlock(&s_log_mutex);
}

/* RFC-0140 Decision 5 (phase-581 W14) -- one console line the caller has
 * already rendered (`nros-platform-cffi`'s sink, when rcutils'
 * RCUTILS_CONSOLE_OUTPUT_FORMAT or RCUTILS_COLORIZED_OUTPUT is in effect),
 * written as it is, under the same lock as `nros_platform_log_write` so the
 * two never interleave. Not part of <nros/platform.h>: only this port's sink
 * calls it. */
void nros_posix_console_write(const uint8_t *line, uintptr_t len);
void nros_posix_console_write(const uint8_t *line, uintptr_t len) {
    if (line == NULL) {
        return;
    }
    pthread_mutex_lock(&s_log_mutex);
#ifdef __NuttX__
    syslog(LOG_INFO, "%.*s", (int) len, (const char *) line);
#else
    fprintf(stderr, "%.*s\n", (int) len, (const char *) line);
#endif
    pthread_mutex_unlock(&s_log_mutex);
}

void nros_platform_log_flush(void) {
#ifndef __NuttX__
    fflush(stderr);
#endif
}

/* ---- Fatal error (phase-366 / RFC-0077) ----
 *
 * Hosted, so the honest ending is the libc one: say what happened on stderr,
 * then `abort()` — which raises SIGABRT, so a debugger stops here and a shell
 * sees the signal rather than a plain non-zero status.
 *
 * `__attribute__((weak))` so a C/C++ image can define this symbol strongly and
 * take the decision back; that is the whole point of the API. A Rust image
 * declares its own `#[panic_handler]` in the entry package instead.
 *
 * `fwrite` rather than the log ABI: this must work from any context, including
 * one where the log mutex is already held by the thread that is dying.
 */
__attribute__((weak))
_Noreturn void nros_platform_panic(const char *msg, size_t len) {
    fputs("nros: PANIC ", stderr);
    if (msg != NULL && len > 0) {
        (void) fwrite(msg, 1, len, stderr);
    }
    fputc('\n', stderr);
    fflush(stderr);
    abort();
}

/* POSIX has no per-thread stack watermark. `pthread_attr_getstack` gives the
 * REGION, not the deepest excursion into it, and deriving usage from the
 * current frame address measures where the probe was called rather than the
 * worst case -- a number that looks like headroom and is not. Reporting 0
 * says "not instrumented", which is true and useful; a plausible wrong number
 * would be neither. A pattern-fill scheme could answer honestly, but it
 * belongs to whoever owns the stacks, and on this port the kernel does. */
size_t nros_platform_task_stack_unused_bytes(void) {
    return 0;
}

/* phase-436 E5: the capped query (`nros/platform.h`). This port does not instrument stacks,
 * so it answers 0, like the full query. */
/* Issue 2762 -- the calling task's identity, for nros_log's per-task
 * recursion bound (`nros_platform_current_task_id`, nros/platform.h).
 * POSIX: a `pthread_t` is an integer or a pointer on every libc we build for. */
uintptr_t nros_platform_current_task_id(void) {
    return (uintptr_t)pthread_self();
}

size_t nros_platform_task_stack_unused_bytes_upto(size_t limit) {
    size_t unused = nros_platform_task_stack_unused_bytes();
    return unused < limit ? unused : limit;
}

/* Issue 1732's termination guard lives in `termination.c` (issue 1776). */
