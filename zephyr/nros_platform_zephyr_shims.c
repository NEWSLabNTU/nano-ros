/**
 * @file nros_platform_zephyr_shims.c
 * @brief Real-symbol wrappers around Zephyr kernel inlines.
 *
 * Several Zephyr APIs are declared `static inline` in headers
 * (`k_msleep`, `k_uptime_get`, `sys_rand_get`, etc.) and have no exported
 * symbol. Rust FFI can only call real symbols, so we wrap them here —
 * this TU is compiled by the Zephyr module build and exports the real
 * functions that `nros-platform-zephyr` declares as `extern "C"`.
 *
 * Real-function Zephyr APIs (`k_malloc`, `k_free`, `k_usleep`,
 * `sys_rand32_get`, `pthread_*`) are called directly from Rust and do
 * not need wrappers.
 */

#include <stddef.h>
#include <stdint.h>

#include <zephyr/kernel.h>
#include <zephyr/random/random.h>
#include <zephyr/sys/printk.h>

/* ── Clock / sleep / random (no POSIX dependency) ───────────────────── */

int64_t nros_zephyr_uptime_ms(void) {
    return k_uptime_get();
}

int32_t nros_zephyr_msleep(int32_t ms) {
    return k_msleep(ms);
}

/* phase-509 P9b (RFC-0108 "As built in P9b") -- a level runner's setup
 * failure FAILS THE BOOT: the kernel's fatal-error path (K_ERR_KERNEL_PANIC),
 * so `k_sys_fatal_error_handler` decides (halt by default; an application
 * that overrides it may reset), and a hardware watchdog the application arms
 * is never fed again. A level that parked instead left the image half up:
 * the levels after it never spawned, the rest ran on, and nothing but a
 * missing topic said so. The caller has printed the level and its code. */
void nros_zephyr_fail_boot(void) {
    k_panic();
}

void nros_zephyr_rand_fill(void* dst, size_t len) {
    sys_rand_get(dst, len);
}

/* Phase 77.22: cooperative yield. k_yield is declared `static inline`
 * in <zephyr/kernel.h>, so wrap it here to get a real callable symbol.
 */
void nros_zephyr_yield(void) {
    k_yield();
}

/* Phase 110.D — per-thread scheduling controls. `k_thread_priority_set`
 * and `k_current_get` are static inlines, so wrap each as a real
 * symbol that Rust FFI can link.
 */
void nros_zephyr_thread_priority_set(int prio) {
    k_thread_priority_set(k_current_get(), prio);
}

/* issue 0655 — the gate is `CONFIG_SCHED_CPU_MASK`, NOT
 * `CONFIG_SCHED_CPU_MASK_PIN_ONLY`.
 *
 * `k_thread_cpu_pin` is declared under `#ifdef CONFIG_SCHED_CPU_MASK`
 * (kernel.h) and implemented in `kernel/cpu_mask.c`; PIN_ONLY is a NARROWER
 * variant that additionally requires SMP and makes the mask immutable after
 * start. Gating on PIN_ONLY therefore compiled this call out of every image
 * nano-ros builds — including any that enabled the API correctly — and no
 * build could catch a mistake inside a branch the preprocessor deleted.
 *
 * Pin an ALREADY-STARTED thread by tid. `cpu_mask_mod` requires
 * `z_is_thread_prevented_from_running`, so this succeeds only for a thread
 * created with `K_FOREVER` and not yet started — which is exactly how
 * `nros_zephyr_sched_task_create` uses it. Kept separate from the CALLING-thread
 * variant below because the two have genuinely different preconditions, and
 * collapsing them is what hid issue 0655. */
int nros_zephyr_thread_cpu_pin_tid(void* tid, int cpu) {
#ifdef CONFIG_SCHED_CPU_MASK
    return k_thread_cpu_pin((k_tid_t)tid, cpu);
#else
    (void)tid;
    (void)cpu;
    return -ENOSYS;
#endif
}

/* Pin the CALLING thread. issue 0655: this CANNOT succeed — `k_current_get()`
 * is by definition running, so `cpu_mask_mod` returns -EINVAL every time. It
 * survives only for the BOOT sched task, which Zephyr has already started before
 * `run_sched_tasks` ever sees it and which therefore has no create/start window to
 * use. Callers must report the failure honestly rather than retry; spawned
 * sched tasks go through `nros_zephyr_sched_task_create`'s pinned path instead. */
int nros_zephyr_thread_cpu_pin(int cpu) {
#ifdef CONFIG_SCHED_CPU_MASK
    return k_thread_cpu_pin(k_current_get(), cpu);
#else
    (void)cpu;
    return -ENOSYS;
#endif
}

/* The "this image cannot answer" value. Deliberately not 0: a uniprocessor
 * image reporting cpu 0 is indistinguishable from a correct pin to cpu 0, which
 * is the exact confusion this marker exists to end. Mirrored in
 * `entry_sched_tasks.rs` and `nros_tests::output`. */
#define NROS_ZEPHYR_CPU_UNKNOWN 0xFFFFFFFFu

/* issue 0260 / phase-356 — which CPU is the CALLING thread actually on?
 *
 * The pin markers report the kernel's verdict on `k_thread_cpu_pin`, i.e. that
 * the call was ACCEPTED. That is not the same claim as "the sched task ran where it
 * was asked to", and the difference is invisible on a uniprocessor image, where
 * a pin to cpu 0 is accepted and cpu 0 is the only place it could have run.
 * #260's SMP fixture only earns its cost if the sched task reports the CPU it was
 * OBSERVED on; otherwise it asserts exactly what the uniprocessor image already
 * asserts.
 *
 * `arch_curr_cpu()->id` is the API for it — and it is declared INSIDE
 * `#ifdef CONFIG_SMP` in `arch_interface.h`. The posix arch (native_sim) does
 * not provide it at all: its `arch_inlines.h` defines only `arch_num_cpus`. So
 * this is SMP-only by construction, not by choice, and a uniprocessor image
 * gets the sentinel rather than a fabricated 0 — reporting "cpu 0" on an image
 * that cannot answer the question is precisely the false evidence this exists
 * to remove.
 *
 * NOT `arch_proc_id()`, which this used first and which is wrong here: on
 * arm64 it returns the raw MPIDR_EL1, whose bit 31 is RES1, so a sched task pinned to
 * core 1 reported `running_on=2147483649` (0x80000001) on the first SMP image
 * that ran. The number a `core` dim is written in is the LOGICAL cpu index, and
 * `arch_curr_cpu()->id` is that. Measured on qemu_cortex_a53 SMP, not reasoned
 * about — the raw-MPIDR value is plausible enough to survive review.
 *
 * Returns the CPU id, or NROS_ZEPHYR_CPU_UNKNOWN when the image cannot say. */
uint32_t nros_zephyr_current_cpu(void) {
#ifdef CONFIG_SMP
    return (uint32_t)arch_curr_cpu()->id;
#else
    return NROS_ZEPHYR_CPU_UNKNOWN;
#endif
}

/* phase-509 P9b (RFC-0108 "As built in P9b") — the calling thread's identity
 * for the executor's lock: equal on one thread, distinct across live threads.
 * With it, a level's pass releases the lock around each user callback, so a
 * more urgent level's worker preempts a running callback of a less urgent
 * one on the core's one executor. */
uintptr_t nros_zephyr_thread_id(void) {
    return (uintptr_t)k_current_get();
}

/* phase-509 P10 -- the executor's lock as a bare `k_mutex`: recursive (it
 * counts its owner's re-entries) and priority-inheriting, which is every
 * property the lock needs (RFC-0108 "Locking"). The runner used the port's
 * `nros_platform_mutex_rec_*` before, which on a CONFIG_POSIX_API image is a
 * `pthread_mutex_t` looked up in the POSIX layer's object pool on every call:
 * 8.63 us per lock+unlock pair on the S32K344 against 1.74 us for the bare
 * pair (island lock probe). The storage is the caller's, at least
 * `nros_zephyr_exec_lock_size()` bytes, pointer-aligned. */
size_t nros_zephyr_exec_lock_size(void) {
    return sizeof(struct k_mutex);
}

int8_t nros_zephyr_exec_lock_init(void* m) {
    if (m == NULL) {
        return -1;
    }
    return k_mutex_init((struct k_mutex*)m) == 0 ? 0 : -1;
}

int8_t nros_zephyr_exec_lock(void* m) {
    return k_mutex_lock((struct k_mutex*)m, K_FOREVER) == 0 ? 0 : -1;
}

int8_t nros_zephyr_exec_unlock(void* m) {
    return k_mutex_unlock((struct k_mutex*)m) == 0 ? 0 : -1;
}

/* issue 0758 W4, RFC-0141 D1/D4 — resolve the image's wall-clock source.
 *
 * WHY THE DECISION LIVES IN C. Zephyr has TWO sched task arms — `zephyr_run_sched_tasks.c`
 * for C/C++ and `entry_sched_tasks.rs` for Rust — and they must not drift. The
 * Rust one cannot read Kconfig (issue 0460), so both arms call this
 * unconditionally and the C side decides.
 *
 * What it decides is `[knobs.clock]`: `source` (one, or an ordered fallback),
 * `fallback_settle_ms`, `upgrade`, `epoch_failure`, and SNTP's server,
 * timeout and attempts. `nros/clock_resolve.h` holds the policy, the same on
 * every port; this function supplies how each source is tried on Zephyr:
 *   - `platform`: Zephyr has no wall clock of its own, so it does NOT
 *     answer (issue 2839). It used to answer true with nothing behind it,
 *     latching "wall clock from platform" while stamps read 0, so a list
 *     ending in it could never reach `epoch_failure = halt`. Now such a list
 *     reaches the policy: `unstamped` runs on with stamps unset, `halt` halts;
 *   - `sntp`: up to `sntp_attempts` exchanges with the server;
 *   - `zenoh-hlc`: wait up to the settle time for the first timestamped
 *     sample (`nros_zephyr_epoch_observe_ntp64`, on the session's read task);
 *   - `board`: not before the board hook lands, so never answers here.
 *
 * With the default (`source = platform`, `epoch_failure = unstamped`) this
 * latches "none", says no source answered, and boot continues, every stamp
 * reading 0, which is what an image with no source has always done. */
#include <nros/clock_resolve.h>

#ifdef CONFIG_SNTP
extern int nros_platform_epoch_acquire_sntp(const char *server, uint32_t timeout_ms);
#endif

/* zenoh-hlc: wait up to `settle_ms` for the first timestamped sample to
 * install the offset. The session's read thread delivers it: no level spins
 * yet, and every Zephyr zenoh image has that thread, because a single-thread
 * zenoh build is refused at configure time (`zephyr/cmake/nros_rmw_zenoh.cmake`):
 * its session could state no readiness form, so no executor could open over it. */
static bool nros_zephyr_clock_wait_hlc(uint32_t settle_ms) {
    const uint64_t start_ns = nros_platform_clock_ns();
    const uint64_t budget_ns = (uint64_t)settle_ms * 1000000ULL;
    for (;;) {
        if (nros_clock_epoch_offset_us() != 0ULL) {
            return true;
        }
        if (nros_platform_clock_ns() - start_ns >= budget_ns) {
            return false;
        }
        nros_platform_sleep_ms(10);
    }
}

static bool nros_zephyr_clock_try(uint8_t source, uint32_t settle_ms, void *ctx) {
    (void)ctx;
    switch (source) {
    case NROS_WALL_CLOCK_SOURCE_PLATFORM:
        return false; /* no wall clock on this port (issue 2839) */
    case NROS_WALL_CLOCK_SOURCE_SNTP:
#ifdef CONFIG_SNTP
        for (uint32_t i = 0; i < (uint32_t)CONFIG_NROS_CLOCK_SNTP_ATTEMPTS; i++) {
            int rc = nros_platform_epoch_acquire_sntp(CONFIG_NROS_SNTP_SERVER,
                                                      CONFIG_NROS_SNTP_TIMEOUT_MS);
            if (rc == 0) {
                return true;
            }
            printk("nros: SNTP attempt %u of %u to %s failed (rc=%d)\n", (unsigned)(i + 1u),
                   (unsigned)CONFIG_NROS_CLOCK_SNTP_ATTEMPTS, CONFIG_NROS_SNTP_SERVER, rc);
        }
#endif
        return false;
    case NROS_WALL_CLOCK_SOURCE_ZENOH_HLC:
        return nros_zephyr_clock_wait_hlc(settle_ms);
    default:
        return false;
    }
}

/* RFC-0141 D5 (phase-582 W3) — SNTP re-acquires.
 *
 * With `clock.sntp_resync_interval_ms` above 0 and `sntp` among the image's
 * sources, one low-priority thread queries the server again every interval
 * and re-installs the offset through the store's one setter, as the zenoh
 * HLC re-installs per window. The setter applies the image's policy, so the
 * thread need not: an install is refused when the latched source is another
 * one and `upgrade` does not let sntp take over, and a re-install by the
 * latched sntp is not counted as a step. A failed query keeps the installed
 * offset. 0, the default, is the one exchange at boot and starts no thread.
 *
 * Its own thread because `sntp_simple` blocks for up to `sntp.timeout_ms`
 * on a socket: on the system work queue it would hold every other item.
 *
 * Its stack is the `clock.sntp_resync_stack_bytes` knob. `sntp_simple` runs
 * Zephyr's resolver, socket and exchange on it, so the depth is Zephyr's: a
 * 7,024 B peak was measured on a 64-bit Arm Zephyr 3.7 image, where 4,096 B
 * overflowed (the fixed 2,048 B this replaced was below both). The build's
 * stack-floor walk takes this function as the SNTP_RESYNC role and checks
 * the knob against it (cmake/NanoRosStackFloor.cmake), so the entry's name
 * is part of that contract.
 *
 * The interval is the SERVER's time (issue 2884, ruled 2026-11-24): on an
 * FVP that races an idle guest 10x to 100x, a guest-time interval re-queried
 * several times a real second. `nros_sntp_pace_due` (clock_resolve.h) scales
 * the monotonic time since the last attempt by the rate the last two answers
 * measured, checked on a short monotonic tick. Before two answers, for a
 * gap whose rate is out of range, and for one whose rate jumped from the
 * rate that paced it (a server step, issue 3012), it paces on monotonic
 * time, and says so when that changes. */
#if defined(CONFIG_SNTP) && CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS > 0
/* The tick a due check runs on: a sixteenth of the interval, 10 ms to 1 s. */
#define NROS_SNTP_RESYNC_TICK_MS                                                                   \
    (CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS / 16 > 1000                                         \
         ? 1000                                                                                    \
         : (CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS / 16 < 10                                    \
                ? 10                                                                               \
                : CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS / 16))

static void nros_zephyr_sntp_resync_loop(void *a, void *b, void *c) {
    (void)a;
    (void)b;
    (void)c;
    bool failing = false;
    nros_sntp_pace_t pace = {0};
    nros_sntp_pace_rate_t said = NROS_SNTP_PACE_RATE_UNKNOWN;
    /* The boot exchange's answer, when sntp is the latched source: one
     * answer, so the first gap is still monotonic-paced. */
    nros_wall_clock_state_t st = nros_platform_wall_clock_state();
    uint64_t attempt_ms = nros_platform_clock_ns() / 1000000ULL;
    if (st.synced && st.source == NROS_WALL_CLOCK_SOURCE_SNTP) {
        nros_sntp_pace_answer(&pace, attempt_ms, nros_platform_time_now_ns() / 1000000ULL);
    }
    for (;;) {
        k_msleep(NROS_SNTP_RESYNC_TICK_MS);
        uint64_t now_ms = nros_platform_clock_ns() / 1000000ULL;
        if (!nros_sntp_pace_due(&pace, now_ms - attempt_ms,
                                CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS)) {
            continue;
        }
        attempt_ms = now_ms;
        int rc =
            nros_platform_epoch_acquire_sntp(CONFIG_NROS_SNTP_SERVER, CONFIG_NROS_SNTP_TIMEOUT_MS);
        if (rc == 0) {
            nros_sntp_pace_answer(&pace, nros_platform_clock_ns() / 1000000ULL,
                                  nros_platform_time_now_ns() / 1000000ULL);
        }
        /* Report a change of state, not every interval: an unreachable
         * server must not fill the console. */
        if (rc != 0 && !failing) {
            printk("nros: SNTP re-sync to %s failed (rc=%d); keeping the installed offset\n",
                   CONFIG_NROS_SNTP_SERVER, rc);
        } else if (rc == 0 && failing) {
            printk("nros: SNTP re-sync to %s answering again\n", CONFIG_NROS_SNTP_SERVER);
        }
        failing = rc != 0;
        uint64_t rate_ppm = 0;
        nros_sntp_pace_rate_t now = nros_sntp_pace_rate(&pace, &rate_ppm);
        if (now != said) {
            if (now == NROS_SNTP_PACE_RATE_OK) {
                printk("nros: SNTP re-sync paced on the server's clock (%u.%06u server s per "
                       "image s)\n",
                       (unsigned)(rate_ppm / 1000000ULL), (unsigned)(rate_ppm % 1000000ULL));
            } else if (now == NROS_SNTP_PACE_RATE_OUT_OF_RANGE) {
                printk("nros: SNTP re-sync: the server's rate between its last two answers is "
                       "out of range (a step?); pacing this gap on the image's own time\n");
            } else if (now == NROS_SNTP_PACE_RATE_STEP) {
                printk("nros: SNTP re-sync: the server's clock jumped between its last two "
                       "answers (a step); pacing this gap on the image's own time\n");
            }
            said = now;
        }
    }
}
K_THREAD_DEFINE(nros_sntp_resync_tid, CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES,
                nros_zephyr_sntp_resync_loop, NULL, NULL, NULL, K_LOWEST_APPLICATION_THREAD_PRIO, 0,
                SYS_FOREVER_MS);

static void nros_zephyr_sntp_resync_start(const uint8_t *sources, uint8_t n) {
    if (!nros_clock_sources_name(sources, n, NROS_WALL_CLOCK_SOURCE_SNTP)) {
        return;
    }
    printk("nros: SNTP re-sync every %u ms\n", (unsigned)CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS);
    k_thread_start(nros_sntp_resync_tid);
}
#else
static void nros_zephyr_sntp_resync_start(const uint8_t *sources, uint8_t n) {
    (void)sources;
    (void)n;
}
#endif

static void nros_zephyr_clock_report(const char *msg, size_t len, void *ctx) {
    (void)ctx;
    printk("%.*s\n", (int)len, msg);
}

void nros_clock_resolve_configured(void) {
    uint8_t sources[NROS_CLOCK_MAX_SOURCES];
    nros_clock_policy_t policy;
    policy.sources = sources;
    policy.n_sources = nros_clock_parse_sources(CONFIG_NROS_CLOCK_SOURCE, sources);
    policy.settle_ms = (uint32_t)CONFIG_NROS_CLOCK_FALLBACK_SETTLE_MS;
    policy.upgrade = nros_clock_parse_upgrade(CONFIG_NROS_CLOCK_UPGRADE);
    policy.epoch_failure = nros_clock_parse_epoch_failure(CONFIG_NROS_CLOCK_EPOCH_FAILURE);
    const uint64_t start_ns = nros_platform_clock_ns();
    (void)nros_clock_resolve(&policy, nros_zephyr_clock_try, nros_zephyr_clock_report, NULL);
    /* What the boot paid for it, on the image's own clock: the whole of a
     * source's settle time when it never answered, so an operator sizing
     * clock.fallback_settle_ms reads the cost rather than guessing it. */
    printk("nros: clock resolution took %u ms\n",
           (unsigned)((nros_platform_clock_ns() - start_ns) / 1000000ULL));
    nros_zephyr_sntp_resync_start(sources, policy.n_sources);
}

/* RFC-0141 D1 — the clock gate: nothing stamps before the wall clock resolves.
 *
 * A sched-task image sets up in a CHAIN (issue 0144): boot sets up, spawns the
 * next level, which sets up, spawns the next, and so on. Without a gate every
 * level began spinning, and so stamping, as soon as its own setup finished,
 * while later levels were still registering and before anything had resolved
 * the clock. The gate holds every level at its first spin:
 *
 *   boot:        arm(n) .. setup .. spawn next .. setup_done(level)
 *                .. resolve(budget): waits for all n setups, resolves the
 *                clock (its own duration is the sources' settle times; its
 *                outcome follows `epoch_failure`) .. restart the executor's
 *                timing, so the wait is not owed to any timer .. open .. spin
 *   other level: setup .. spawn next .. setup_done(level) .. wait_open .. spin
 *
 * Resolving after EVERY setup means each level's subscriptions exist, so a
 * zenoh-hlc source can see a sample on any of them.
 *
 * ONE implementation, called by both runners (`zephyr_run_sched_tasks.c` and
 * `entry_sched_tasks.rs`). Compiler atomics and the platform's sleep and
 * clock, so it needs nothing Zephyr-specific beyond what the port defines. */
static uint32_t nros_clock_gate_n;
static uint32_t nros_clock_gate_done_mask;
static uint32_t nros_clock_gate_open;

/* Before any setup: the image has `n_levels` levels. */
void nros_clock_gate_arm(uint32_t n_levels) {
    __atomic_store_n(&nros_clock_gate_n, n_levels, __ATOMIC_SEQ_CST);
    __atomic_store_n(&nros_clock_gate_done_mask, 0u, __ATOMIC_SEQ_CST);
    __atomic_store_n(&nros_clock_gate_open, 0u, __ATOMIC_SEQ_CST);
}

/* A level finished its setup (and spawned the next). */
void nros_clock_gate_setup_done(uint32_t level) {
    if (level < 32u) {
        __atomic_fetch_or(&nros_clock_gate_done_mask, 1u << level, __ATOMIC_SEQ_CST);
    }
}

/* Boot: wait for every level's setup (up to `setup_budget_ms` per level), then
 * resolve the clock. Returns -1 once resolved; the caller restarts its
 * executor's timing and then calls `nros_clock_gate_open_all`, so no level spins
 * against timers that still owe the wait. When a level never
 * finished registering it returns that level instead, and does NOT resolve or
 * open: the caller fails the boot naming it. That is the SETUP bound; the
 * resolution's own outcome never fails the boot (`epoch_failure` decides). */
int32_t nros_clock_gate_resolve(uint32_t setup_budget_ms) {
    uint32_t n = __atomic_load_n(&nros_clock_gate_n, __ATOMIC_SEQ_CST);
    uint32_t want = (n >= 32u) ? 0xFFFFFFFFu : ((1u << n) - 1u);
    uint64_t budget_ns = (uint64_t)setup_budget_ms * 1000000ULL * (uint64_t)(n ? n : 1u);
    uint64_t start = nros_platform_clock_ns();
    while ((__atomic_load_n(&nros_clock_gate_done_mask, __ATOMIC_SEQ_CST) & want) != want) {
        if (nros_platform_clock_ns() - start >= budget_ns) {
            uint32_t missing =
                want & ~__atomic_load_n(&nros_clock_gate_done_mask, __ATOMIC_SEQ_CST);
            for (int32_t l = 0; l < 32; l++) {
                if (missing & (1u << l)) {
                    return l;
                }
            }
            return 0;
        }
        nros_platform_sleep_ms(1);
    }
    nros_clock_resolve_configured();
    return -1;
}

/* Boot, after the timing restart: release every level to its first spin. */
void nros_clock_gate_open_all(void) {
    __atomic_store_n(&nros_clock_gate_open, 1u, __ATOMIC_SEQ_CST);
}

/* A spawned level, after its setup_done: hold until boot opens the gate. */
void nros_clock_gate_wait_open(void) {
    while (__atomic_load_n(&nros_clock_gate_open, __ATOMIC_SEQ_CST) == 0u) {
        nros_platform_sleep_ms(1);
    }
}

/* phase-8 W4 — callback-tracing sink for the Zephyr CTF backend.
 *
 * This is the C ABI the core's `set_trace_sink` takes:
 * `unsafe extern "C" fn(u32, u32)`, chosen to BE this signature. The core
 * calls whatever pointer is installed and knows nothing about Zephyr; the
 * entry path installs this function; the dependency stays one-directional.
 *
 * WHY THE DECISION LIVES IN C, same reason as
 * `nros_clock_resolve_configured` above. Two facts force it:
 *
 *  1. `sys_trace_app_marker` is not stock Zephyr. nano-ros's patch set adds
 *     it (`scripts/zephyr/ctf-app-marker-patch.sh`, run by
 *     `scripts/zephyr/patches/<line>.sh`, issue 2766), but a workspace that
 *     never ran the set, or lost it to a `west update`, does not have it. If
 *     any nano-ros crate or TU named the symbol unconditionally, such an image
 *     would fail to link. Naming it only inside this `#ifdef`, in a TU the
 *     module already compiles, keeps an unpatched image linking against an
 *     empty function.
 *  2. The symbol exists only under `CONFIG_TRACING_CTF`, and Kconfig knobs
 *     reach the Zephyr C lane and NOT the cargo one (issue 0460) — so no Rust
 *     arm can hold this `#ifdef` without a build-script knob read.
 *
 * Declared `extern` at the call site rather than by including
 * <zephyr/tracing/tracing.h>: the header's `sys_trace_*` set is macro-driven
 * and an out-of-tree event is not in it, so the declaration has to be local
 * either way, and keeping it inside the guard means the name appears in the
 * TU only when the patch that defines it is present.
 *
 * `marker_id` / `arg` are the `app_marker` event's two fields, read back by
 * the in-tree CTF reader (`nros_tests::ctf`, which the CTF marker cell
 * decodes a stream with); this shim is a pure forwarder and imposes no
 * meaning on either field. */
void nros_zephyr_trace_marker(uint32_t marker_id, uint32_t arg) {
#ifdef CONFIG_TRACING_CTF
    /* WEAK: an image with CTF tracing but without the out-of-tree patch (one
     * that records its own events, as the safety island's RAM backend does)
     * links, and the forward is skipped. A strong reference failed that
     * image's link the first time it took the sched task runner, which is the only
     * caller that installs this shim. */
    extern void sys_trace_app_marker(uint32_t, uint32_t) __attribute__((weak));
    if (sys_trace_app_marker != NULL) {
        sys_trace_app_marker(marker_id, arg);
    }
#else
    (void)marker_id;
    (void)arg;
#endif
}

/* Phase 110.E.b — periodic timer for Sporadic-server budget refill.
 * Wraps `k_timer_*` (static inlines) plus a per-timer bridge struct
 * holding (callback, user_data) so the Rust side can pass an
 * `extern "C" fn(*mut c_void)` despite Zephyr's
 * `void(*)(struct k_timer *)` expiration signature.
 */
typedef struct {
    void (*cb)(void*);
    void* user_data;
} nros_zephyr_timer_bridge_t;

static void nros_zephyr_timer_expiry(struct k_timer* t) {
    nros_zephyr_timer_bridge_t* b = (nros_zephyr_timer_bridge_t*)k_timer_user_data_get(t);
    if (b && b->cb) {
        b->cb(b->user_data);
    }
}

void* nros_zephyr_timer_create_periodic(unsigned int period_us, void (*cb)(void*),
                                        void* user_data) {
    struct k_timer* t = k_malloc(sizeof(*t));
    if (!t) return NULL;
    nros_zephyr_timer_bridge_t* b = k_malloc(sizeof(*b));
    if (!b) {
        k_free(t);
        return NULL;
    }
    b->cb = cb;
    b->user_data = user_data;
    k_timer_init(t, nros_zephyr_timer_expiry, NULL);
    k_timer_user_data_set(t, b);
    k_timer_start(t, K_USEC(period_us), K_USEC(period_us));
    return t;
}

void nros_zephyr_timer_destroy(void* timer) {
    if (!timer) return;
    struct k_timer* t = (struct k_timer*)timer;
    nros_zephyr_timer_bridge_t* b = (nros_zephyr_timer_bridge_t*)k_timer_user_data_get(t);
    k_timer_stop(t);
    if (b) k_free(b);
    k_free(t);
}

/* Phase 110.E.b follow-up — oneshot variant (period = K_NO_WAIT
 * means fire once and stop).
 */
void* nros_zephyr_timer_create_oneshot(unsigned int timeout_us, void (*cb)(void*),
                                       void* user_data) {
    struct k_timer* t = k_malloc(sizeof(*t));
    if (!t) return NULL;
    nros_zephyr_timer_bridge_t* b = k_malloc(sizeof(*b));
    if (!b) {
        k_free(t);
        return NULL;
    }
    b->cb = cb;
    b->user_data = user_data;
    k_timer_init(t, nros_zephyr_timer_expiry, NULL);
    k_timer_user_data_set(t, b);
    /* Second arg = period; K_NO_WAIT (0) makes this a oneshot. */
    k_timer_start(t, K_USEC(timeout_us), K_NO_WAIT);
    return t;
}

/* Stop the timer without freeing. Returns 1 if the timer was running
 * and got stopped, 0 if it had already expired or was never started.
 */
int nros_zephyr_timer_cancel(void* timer) {
    if (!timer) return 0;
    struct k_timer* t = (struct k_timer*)timer;
    /* k_timer_status_get reports remaining time; 0 means already
     * fired. We use k_timer_remaining_get which returns 0 on fired. */
    unsigned int remaining = k_timer_remaining_get(t);
    k_timer_stop(t);
    return remaining > 0 ? 1 : 0;
}

/* ── BSD socket wrappers ────────────────────────────────────────────
 *
 * On native_sim, glibc's getaddrinfo/freeaddrinfo symbols override
 * Zephyr's POSIX wrappers. The glibc versions return POSIX addrinfo
 * layout (ai_flags first), but Zephyr's zsock_addrinfo has ai_next
 * first. Use Zephyr's zsock_* API directly to avoid the collision.
 *
 * Gated on CONFIG_NET_SOCKETS. These wrappers use socklen_t and struct
 * sockaddr unconditionally, so without the gate this TU cannot compile
 * without the IP stack -- and an image that only ever talks over UART is
 * then forced to carry one. On an S32K344 that is the difference between
 * fitting in 320 KiB and not: the serial talker sat at 94% of SRAM purely
 * because NET_SOCKETS dragged in the stack it never uses.
 */

#if defined(CONFIG_NET_SOCKETS)

#include <zephyr/net/socket.h>

int nros_zephyr_getaddrinfo(const char* node, const char* service,
                            const struct zsock_addrinfo* hints, struct zsock_addrinfo** res) {
    return zsock_getaddrinfo(node, service, hints, res);
}

void nros_zephyr_freeaddrinfo(struct zsock_addrinfo* res) {
    zsock_freeaddrinfo(res);
}

int nros_zephyr_socket(int family, int type, int proto) {
    return zsock_socket(family, type, proto);
}

int nros_zephyr_close(int fd) {
    return zsock_close(fd);
}

int nros_zephyr_connect(int fd, const struct sockaddr* addr, socklen_t addrlen) {
    return zsock_connect(fd, addr, addrlen);
}

int nros_zephyr_bind(int fd, const struct sockaddr* addr, socklen_t addrlen) {
    return zsock_bind(fd, addr, addrlen);
}

int nros_zephyr_listen(int fd, int backlog) {
    return zsock_listen(fd, backlog);
}

int nros_zephyr_accept(int fd, struct sockaddr* addr, socklen_t* addrlen) {
    return zsock_accept(fd, addr, addrlen);
}

int nros_zephyr_shutdown(int fd, int how) {
    return zsock_shutdown(fd, how);
}

int nros_zephyr_setsockopt(int fd, int level, int optname, const void* optval, socklen_t optlen) {
    return zsock_setsockopt(fd, level, optname, optval, optlen);
}

int nros_zephyr_fcntl(int fd, int cmd, int arg) {
    return zsock_fcntl(fd, cmd, arg);
}

ssize_t nros_zephyr_recv(int fd, void* buf, size_t len, int flags) {
    return zsock_recv(fd, buf, len, flags);
}

ssize_t nros_zephyr_recvfrom(int fd, void* buf, size_t len, int flags, struct sockaddr* src_addr,
                             socklen_t* addrlen) {
    return zsock_recvfrom(fd, buf, len, flags, src_addr, addrlen);
}

ssize_t nros_zephyr_send(int fd, const void* buf, size_t len, int flags) {
    return zsock_send(fd, buf, len, flags);
}

ssize_t nros_zephyr_sendto(int fd, const void* buf, size_t len, int flags,
                           const struct sockaddr* dest_addr, socklen_t addrlen) {
    return zsock_sendto(fd, buf, len, flags, dest_addr, addrlen);
}

#endif /* CONFIG_NET_SOCKETS */

/* ── issue 1537 — boot report: sched tasks that meet the transport band ──────
 *
 * The Zephyr twin of FreeRTOS's `report_sched_tasks_above_transport` (issue 0623).
 * A sched task more urgent than the transport that feeds it starves the RX drain;
 * FreeRTOS says so at boot, Zephyr said nothing, so an inversion baked by any
 * road (a derived table from the Kconfig DEFAULTS projection, an authored pin
 * against the wrong image) was silent on the one artifact that runs.
 *
 * FreeRTOS compares against its CONFIG values. Here the transport side is
 * READ BACK from the kernel instead: every task the platform creates at an
 * explicit priority goes through `nros_zephyr_task_create_prio` below (the
 * zenoh executor thread — the band RFC-0079 calls `reserved.transport`),
 * which records the priority the thread ACTUALLY got via
 * `pthread_getschedparam`. So a refused policy, a clamp, or a mapping this
 * file and `priority_plan.rs` both got wrong is reported as what the image
 * runs, not as what Kconfig asked for. The one formula left is POSIX's own
 * `POSIX_TO_ZEPHYR_PRIORITY` (Zephyr `lib/posix/options/pthread.c`), which
 * the kernel applies to the value it returns.
 *
 * ONE implementation serving both sched task arms — `entry_sched_tasks.rs` (Rust) and
 * `zephyr_run_sched_tasks.c` (C/C++) call it per sched task after their session is open
 * and before any sched task spawns — for the reason `nros_zephyr_epoch_acquire_
 * configured` gives: two copies drift.
 *
 * A REPORT, not an error, as on FreeRTOS: a sched task that must preempt transport
 * is a legitimate design; choosing it by accident is not. And it says what it
 * could NOT examine: an image whose transport runs at no explicit priority
 * (CONFIG_POSIX_PRIORITY_SCHEDULING / CONFIG_PREEMPT_ENABLED off, or a
 * transport that creates no task) has no band to compare against, and prints
 * that instead of passing silently (issue 0196's rule). */
#define NROS_ZEPHYR_RESERVED_TASK_RECORDS 8
static struct {
    const char* name;
    int kprio;
} nros_reserved_tasks[NROS_ZEPHYR_RESERVED_TASK_RECORDS];
static int nros_reserved_task_count;
static int nros_reserved_tasks_dropped;
static int nros_sched_task_report_header_done;
static int nros_sched_task_report_unchecked_done;

static void nros_zephyr_record_reserved_task(const char* name, int kprio) {
    if (nros_reserved_task_count >= NROS_ZEPHYR_RESERVED_TASK_RECORDS) {
        nros_reserved_tasks_dropped++;
        return;
    }
    nros_reserved_tasks[nros_reserved_task_count].name = name;
    nros_reserved_tasks[nros_reserved_task_count].kprio = kprio;
    nros_reserved_task_count++;
}

/* Judge ONE sched task (`prio` is its RAW k_thread priority, smaller = more urgent,
 * negative = cooperative) against the least urgent task of the reserved band.
 * Returns 1 when the sched task meets or outranks it, 0 when it is strictly less
 * urgent, -1 when this image has no band to judge against. `sched_task` need not be
 * NUL-terminated (a Rust `&str`); `sched_task_len` bounds it. */
int nros_zephyr_report_sched_task_vs_transport(const char* sched_task, size_t sched_task_len, int32_t prio) {
    if (nros_reserved_task_count == 0) {
        if (!nros_sched_task_report_unchecked_done) {
            nros_sched_task_report_unchecked_done = 1;
            printk("nros: sched task priorities NOT checked against the transport: no task "
                   "in this image was created at an explicit priority (transport "
                   "priority unapplied - CONFIG_POSIX_PRIORITY_SCHEDULING / "
                   "CONFIG_PREEMPT_ENABLED off - or a transport with no task)\n");
        }
        return -1;
    }
    /* The band's FLOOR: the least urgent transport task is the first to be
     * starved, so it decides whether transport makes progress at all. */
    int floor = nros_reserved_tasks[0].kprio;
    for (int i = 1; i < nros_reserved_task_count; i++) {
        if (nros_reserved_tasks[i].kprio > floor) {
            floor = nros_reserved_tasks[i].kprio;
        }
    }
    if (prio > floor) {
        return 0;
    }
    if (!nros_sched_task_report_header_done) {
        nros_sched_task_report_header_done = 1;
        printk("nros: sched task priority meets the transport band (RAW Zephyr k_thread "
               "units, smaller is more urgent):\n");
        printk("  transport:");
        for (int i = 0; i < nros_reserved_task_count; i++) {
            printk(" %s %d%s",
                   nros_reserved_tasks[i].name != NULL ? nros_reserved_tasks[i].name : "task",
                   nros_reserved_tasks[i].kprio, i + 1 < nros_reserved_task_count ? "," : "");
        }
        printk(" (floor %d)%s\n", floor,
               nros_reserved_tasks_dropped > 0 ? " - more tasks not recorded" : "");
        printk("  Intended? then nothing to do. Both numbers are RAW Zephyr k_thread "
               "priorities, the units a `[tasks.<name>.zephyr] priority` is written "
               "in. If NOT intended: a sched task at or above the transport starves the RX "
               "drain (issues 0506, 0623); a derived sched task is allocated below it out of "
               "the image's own .config (issues 1508, 1537).\n");
    }
    printk("  sched task `%.*s` at %d <= %d - this sched task ties or PREEMPTS transport I/O\n", (int)sched_task_len,
           sched_task != NULL ? sched_task : "?", (int)prio, floor);
    return 1;
}

/* ── Thread creation with Zephyr-managed stacks ─────────────────────
 *
 * Requires CONFIG_POSIX_API (or equivalent CONFIG_PTHREAD).
 * Only compiled when POSIX threads are available.
 */

#if defined(CONFIG_POSIX_API) || defined(CONFIG_PTHREAD)

#include <zephyr/posix/pthread.h>
#include <zephyr/posix/sched.h>
#include <string.h>
#include <zephyr/sys/printk.h>

#ifndef NROS_ZEPHYR_MAX_THREADS
#define NROS_ZEPHYR_MAX_THREADS 8
#endif
/* Issue 1131 — this is the platform's ENTIRE task pool: `nros_claim_thread_slot`
 * is the only path to a thread here, so at 0 the image can create no task at
 * all, zenoh-pico's read task included. That is issue 0839's failure with the
 * wall at zero instead of four — the image comes up, declares, transmits, and
 * never receives. The producer cannot reach 0 either
 * (`zephyr/CMakeLists.txt` emits the define under `if(CONFIG_...)`, which CMake
 * reads as false at 0, so the C default applies); this is the backstop for a
 * bare `-D`. Below the `#ifndef`, never above: an undefined identifier reads as
 * 0 in `#if`, so a guard above its own default fires on every build (1167). */
#if NROS_ZEPHYR_MAX_THREADS < 1
// issue 1015 -- a zero here sizes a C array to nothing.
#error "NROS_ZEPHYR_MAX_THREADS must be >= 1: it sizes a C array"
#endif

/* Issue 2365 -- the task stack is its own budget, never main's: the module
 * forwards CONFIG_NROS_ZEPHYR_TASK_STACK_BYTES (default 16 KiB), and this
 * fallback only serves a build with no Kconfig (the host shim tests). */
#ifndef NROS_ZEPHYR_STACK_SIZE
#define NROS_ZEPHYR_STACK_SIZE 16384
#endif

/* Transport/task stacks live in DTCM, not SRAM.
 *
 * The MR-CANHUBK344 has 128 KiB of DTCM and 64 KiB of ITCM that this image was
 * not using at all -- both reported 0 %% while SRAM sat at 98.7 %% and the
 * action image could no longer be instrumented for want of a few KiB. Stacks
 * are the ideal tenant: CPU-private, never a DMA target, and TCM access does
 * not contend with the system bus, so putting them here is a latency
 * improvement as well as an SRAM saving.
 *
 * `NROS_ZEPHYR_STACKS_IN_DTCM` gates it because the region is a property of
 * the SoC, not of Zephyr: a part without a DTCM (or one whose DTCM another
 * component already claims) must keep the default placement. The region comes
 * from the devicetree `zephyr,memory-region = "DTCM"`.
 *
 * Issue 2793 -- each array is its own input section,
 * `.nros_dtcm_stacks.<array>`, which `zephyr/nros_dtcm_stacks.ld` collects into
 * a NOLOAD output section in that region with no KEEP. The output section
 * Zephyr generates for the region (`section("DTCM")`, which these arrays used)
 * KEEPs all it collects, so an unused pool there was never dropped.
 *
 * NOLOAD is correct for stacks: they are uninitialised. */
/* Issue 2084 -- whether the devicetree really generates a "DTCM" region.
 * Without one, the module's `> DTCM` output section names a region the
 * linker does not have, and the link fails far from the cause (before issue
 * 2793, the input section was an ORPHAN the linker placed wherever it liked).
 * So a knob that asks for DTCM on such a board is refused here, at compile
 * time, by name. One `+ 1` per okay node
 * whose `zephyr,memory-region` is exactly "DTCM" (the token is pasted onto a
 * prefix only that spelling defines). */
#define NROS_ZEPHYR_DT_REGION_IS_DTCM_DTCM 1
#define NROS_ZEPHYR_DT_COUNT_DTCM_(node)                                                           \
    +IS_ENABLED(UTIL_CAT(NROS_ZEPHYR_DT_REGION_IS_DTCM_, DT_STRING_TOKEN(node, zephyr_memory_region)))
#define NROS_ZEPHYR_DT_HAS_DTCM_REGION                                                             \
    ((0 DT_FOREACH_STATUS_OKAY(zephyr_memory_region, NROS_ZEPHYR_DT_COUNT_DTCM_)) > 0)

#if (defined(NROS_ZEPHYR_STACKS_IN_DTCM) && NROS_ZEPHYR_STACKS_IN_DTCM) ||                         \
    (defined(NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM) && NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM)
#include <zephyr/devicetree.h>
#include <zephyr/sys/util.h>
BUILD_ASSERT(NROS_ZEPHYR_DT_HAS_DTCM_REGION,
             "CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM / CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM: the "
             "devicetree has no okay node with zephyr,memory-region = \"DTCM\", so the stacks "
             "would be an orphan section the linker places anywhere (issue 2084)");
/* A user-mode-capable stack must live where the kernel's object tracking finds
 * it (`__stackmem`); the kernel-stack form below is only identical to a thread
 * stack without CONFIG_USERSPACE. */
BUILD_ASSERT(!IS_ENABLED(CONFIG_USERSPACE),
             "nano-ros stacks in DTCM are kernel stacks; not supported with CONFIG_USERSPACE");
#endif

#if defined(NROS_ZEPHYR_STACKS_IN_DTCM) && NROS_ZEPHYR_STACKS_IN_DTCM
Z_KERNEL_STACK_ARRAY_DEFINE_IN(nros_thread_stacks, NROS_ZEPHYR_MAX_THREADS,
                               NROS_ZEPHYR_STACK_SIZE,
                               __attribute__((section(".nros_dtcm_stacks.nros_thread_stacks"))));
#else
K_THREAD_STACK_ARRAY_DEFINE(nros_thread_stacks, NROS_ZEPHYR_MAX_THREADS, NROS_ZEPHYR_STACK_SIZE);
#endif

/* Stack slots are CLAIMED and RELEASED. The counter this replaces
 * (`static int nros_thread_index`, used as `nros_thread_stacks[idx++]`) only
 * ever ROSE, so a slot was spent for the life of the image even after its task
 * had exited. A steady session never noticed -- it creates its tasks once. A
 * RECONNECT is what spends them, and zenoh-pico reconnects on every lease
 * expiry, so the image walked out of slots and then could not reopen at all:
 *
 *     OUT OF THREAD SLOTS (NROS_ZEPHYR_MAX_THREADS=8) -- task not created
 *     ERROR ::_zp_unicast_failed] Reopen failed: -79
 *
 * observed on the action-server image at the third and fourth reconnect
 * (issue 0839). Raising the count only moves that wall further out.
 *
 * RELEASE IS ON JOIN, NOT ON CREATE-FAILURE-OR-EXIT, and that is deliberate:
 * `pthread_join` returning is proof the thread is gone, so its stack cannot
 * still be in use. A teardown that DETACHES instead of joining does not
 * release -- handing a live thread's stack to the next task would be a worse
 * bug than the leak. Same rule, and same reasoning, as the zenoh-pico fix in
 * issue 0822. */
static struct {
    pthread_t owner;
    bool in_use;
} nros_thread_slots[NROS_ZEPHYR_MAX_THREADS];
static K_MUTEX_DEFINE(nros_thread_slots_lock);

static int nros_claim_thread_slot(void) {
    int slot = -1;
    (void) k_mutex_lock(&nros_thread_slots_lock, K_FOREVER);
    for (int i = 0; i < NROS_ZEPHYR_MAX_THREADS; i++) {
        if (!nros_thread_slots[i].in_use) {
            nros_thread_slots[i].in_use = true;
            /* Clear the previous occupant before dropping the lock: the
             * matcher keys on owner, and a claimed-but-not-yet-owned slot
             * carrying a dead tid could be matched by a concurrent join. */
            (void) memset(&nros_thread_slots[i].owner, 0,
                          sizeof(nros_thread_slots[i].owner));
            slot = i;
            break;
        }
    }
    (void) k_mutex_unlock(&nros_thread_slots_lock);
    return slot;
}

static void nros_set_thread_slot_owner(int slot, pthread_t owner) {
    (void) k_mutex_lock(&nros_thread_slots_lock, K_FOREVER);
    nros_thread_slots[slot].owner = owner;
    (void) k_mutex_unlock(&nros_thread_slots_lock);
}

static void nros_free_thread_slot(int slot) {
    (void) k_mutex_lock(&nros_thread_slots_lock, K_FOREVER);
    nros_thread_slots[slot].in_use = false;
    (void) k_mutex_unlock(&nros_thread_slots_lock);
}

/* Called from `_z_task_join` once the join has RETURNED. */
void nros_zephyr_task_slot_release(pthread_t owner) {
    pthread_t none;
    (void) memset(&none, 0, sizeof(none));
    (void) k_mutex_lock(&nros_thread_slots_lock, K_FOREVER);
    for (int i = 0; i < NROS_ZEPHYR_MAX_THREADS; i++) {
        if (nros_thread_slots[i].in_use &&
            pthread_equal(nros_thread_slots[i].owner, none) == 0 &&
            pthread_equal(nros_thread_slots[i].owner, owner) != 0) {
            nros_thread_slots[i].in_use = false;
            break;
        }
    }
    (void) k_mutex_unlock(&nros_thread_slots_lock);
}

/* issue 0852 — the native SCHED_FIFO priority to be born with, or < 0 for
 * "inherit the creator's", which is what every caller got before this issue.
 *
 * `PTHREAD_EXPLICIT_SCHED` is the load-bearing half. Zephyr's
 * `pthread_attr_init` sets `PTHREAD_INHERIT_SCHED`
 * (zephyr/lib/posix/options/pthread.c), under which the policy and param set
 * here are IGNORED and the child silently takes the creator's priority. That
 * silent inheritance is the whole of issue 0852: the zenoh READ task was born
 * at `CONFIG_MAIN_STACK_PRIORITY` because the executor started it, landing it
 * at the executor's own priority, where `k_yield()` in the polled serial read
 * loop costs a full `CONFIG_TIMESLICE_SIZE` (20 ms, ~230 bytes at 115200)
 * instead of returning promptly. The UART overran and the frames it dropped
 * were the router's keepalives.
 *
 * Issue 0626 fixed the same drop one layer up, in `zpico_set_task_config`, and
 * its comment says a quietly-dropped scheduling attribute "must not be
 * reintroduced one layer down". It was, here. */
int nros_zephyr_task_create_prio(pthread_t* thread, void* (*entry)(void*), void* arg,
                                 int native_priority, const char* name) {
    int slot = nros_claim_thread_slot();
    if (slot < 0) {
        /* Say so. This used to return -1 silently, and the caller that loses
         * is usually zenoh-pico's READ task -- so the image comes up, declares
         * every entity, transmits happily, and then simply never receives
         * anything. The first visible symptom is the session expiring one
         * lease later, which points the reader at keepalives and the link
         * rather than at a task that was never created (issue 0839, where an
         * action image needed more tasks than the default four slots and the
         * only clue was 26 transmits against 4 receives).
         *
         * printk, not LOG_ERR: this runs before any log backend is guaranteed
         * up, and a silent failure here costs hours. */
        printk("nros: OUT OF THREAD SLOTS (NROS_ZEPHYR_MAX_THREADS=%d) -- task not created.\n"
               "nros: raise CONFIG_NROS_ZEPHYR_TASK_SLOTS; expect missing rx and session expiry.\n",
               (int) NROS_ZEPHYR_MAX_THREADS);
        return -1;
    }

    pthread_attr_t attr;
    (void)pthread_attr_init(&attr);
    (void)pthread_attr_setstack(&attr, &nros_thread_stacks[slot], NROS_ZEPHYR_STACK_SIZE);

    /* Best-effort, and deliberately so: a kernel that declines the policy
     * leaves the task at the inherited priority, which is exactly what it did
     * before this existed. A refusal must not turn into a spawn failure. */
    if (native_priority >= 0) {
        struct sched_param sp;
        (void)memset(&sp, 0, sizeof(sp));
        sp.sched_priority = native_priority;
        /* SCHED_RR, not SCHED_FIFO: on Zephyr SCHED_FIFO selects the
         * COOPERATIVE band, and a cooperative busy-poller starves every
         * preemptible thread. See `nros_zephyr_native_priority` in
         * nros-platform-zephyr/src/platform.c, which computes the value
         * passed in here against this same policy. */
        if (pthread_attr_setinheritsched(&attr, PTHREAD_EXPLICIT_SCHED) == 0 &&
            pthread_attr_setschedpolicy(&attr, SCHED_RR) == 0) {
            (void)pthread_attr_setschedparam(&attr, &sp);
        }
    }

    int ret = pthread_create(thread, &attr, entry, arg);
    (void)pthread_attr_destroy(&attr);
    if (ret != 0) {
        nros_free_thread_slot(slot);
        return ret;
    }

    /* The name the caller asked for, applied to the kernel's own thread table.
     *
     * Best-effort for the same reason the priority above is: a kernel that
     * declines the name leaves the thread anonymous, which is exactly what it
     * was before this existed. A refusal must not turn into a spawn failure.
     *
     * `pthread_setname_np` self-gates on CONFIG_THREAD_NAME and returns 0 when
     * it is off, so there is no caller-side #ifdef to keep in step. */
    if (name != NULL) {
        (void)pthread_setname_np(*thread, name);
    }

    /* issue 1537 — record the priority this task ACTUALLY runs at, for the
     * boot report above. Asked of the kernel, not taken from the request: a
     * refused policy leaves the thread inherited, and that is what must be
     * reported. `pthread_getschedparam` answers in POSIX units for the policy
     * it returns; this is Zephyr's `POSIX_TO_ZEPHYR_PRIORITY` inverse. */
    if (native_priority >= 0) {
        int policy = 0;
        struct sched_param got;
        (void)memset(&got, 0, sizeof(got));
        if (pthread_getschedparam(*thread, &policy, &got) == 0) {
            int kprio = (policy == SCHED_FIFO)
                            ? -(got.sched_priority + 1)
                            : (CONFIG_NUM_PREEMPT_PRIORITIES - got.sched_priority - 1);
            nros_zephyr_record_reserved_task(name, kprio);
        }
    }

    nros_set_thread_slot_owner(slot, *thread);
    return 0;
}

/* The pre-issue-0852 spelling. Kept so callers that have no priority to state
 * do not have to invent one; "inherit" is what they always got. */
int nros_zephyr_task_create(pthread_t* thread, void* (*entry)(void*), void* arg) {
    return nros_zephyr_task_create_prio(thread, entry, arg, -1, NULL);
}

#endif /* CONFIG_POSIX_API || CONFIG_PTHREAD */

/* ── errno read helper (Phase 92.5 diagnostic) ──────────────────────
 *
 * Zephyr's `errno` is thread-local and lives behind a per-thread
 * pointer that's only accessible through the `errno` macro. Rust
 * callers can't expand the macro, so wrap it here.
 */
#include <errno.h>
int nros_zephyr_errno(void) {
    return errno;
}

/* ── critical-section wrappers (Phase 71.6) ────────────────────────
 *
 * Zephyr's `irq_lock()` / `irq_unlock()` are static inline macros with
 * no exported symbols. nros-c / nros-cpp's Rust-side critical-section
 * impl needs real linkable symbols to call, so wrap them here.
 *
 * Used by the C/C++ API path on platform-zephyr to satisfy
 * `_critical_section_1_0_acquire` / `_critical_section_1_0_release`
 * referenced from dust-dds + portable-atomic when the
 * zephyr-lang-rust crate (which provides its own impl) isn't linked.
 */
unsigned int nros_zephyr_irq_lock(void) {
    return irq_lock();
}

void nros_zephyr_irq_unlock(unsigned int key) {
    irq_unlock(key);
}

/* phase-243 — the nros_platform_time_ns / sleep_ns exported wrappers are retired.
 * nros-c's no_std path (platform-zephyr) now uses the canonical
 * (nros_platform_clock_ns() / 1000ULL) / sleep_us() (nros-platform-zephyr provides them), so
 * no Rust caller needs the ns symbols here anymore. */

/* ── Phase 97.4.zephyr-native_sim debug printk shims ─────────────────
 *
 * Rust extern "C" can't directly call variadic `printk`. Provide
 * non-variadic wrappers per shape. Always exported; Rust call sites
 * are cfg-gated behind feature flags.
 */
void nros_zephyr_log(const char* msg) {
    printk("[nros] %s\n", msg);
}

void nros_zephyr_log_int(const char* tag, int64_t v) {
    printk("[nros] %s=%lld\n", tag, (long long)v);
}

void nros_zephyr_log_2int(const char* tag, int64_t a, int64_t b) {
    printk("[nros] %s=%lld,%lld\n", tag, (long long)a, (long long)b);
}

/* ── RT-sched task spawn (issue 0128 / RFC-0015 Model 1) ─────────────
 *
 * One `k_thread` per priority sched task, RAW Zephyr priority (negatives =
 * cooperative — the `[tasks.<name>.zephyr].priority` value verbatim,
 * which the POSIX pthread shim above cannot express). Static pool:
 * sched task count is a compile-time property of the baked system, so a
 * small fixed pool avoids CONFIG_DYNAMIC_THREAD. C-ABI-shaped so the
 * phase-274 W3 C/C++ zephyr `run_sched_tasks` can reuse it.
 */

#ifndef NROS_ZEPHYR_MAX_SCHED_TASKS
#define NROS_ZEPHYR_MAX_SCHED_TASKS 4
#endif

/* Floor of 1, and the reason zero is NOT the answer here is MEASURED, not
 * assumed -- issue 1131 left this knob unruled precisely because a plausible
 * argument said 0 (64 KiB of .noinit reclaimed by a single-executor image, the shape
 * issue 1033 ruled zero-legal for XRCE_MAX_SUBSCRIBERS). That argument rested
 * on a premise that is false: the stacks are NOT present in every Zephyr image.
 *
 * `nros_sched_task_stacks` is the only referent of this array, and the sole path that
 * reaches it is `nros_zephyr_sched_task_create`. In an image that declares no
 * sched task nothing calls that function, so --gc-sections (on in every Zephyr link)
 * drops the section -- in sram0, and in DTCM since issue 2793 (Zephyr's own DTCM
 * output section is KEEP; the module's `.nros_dtcm_stacks` is not). Measured over the 91 built images in this tree: 4 carry
 * `nros_sched_task_stacks`, 87 do not, and the 4 are EXACTLY the four realtime-entry
 * images that declare sched tasks -- the correspondence is total, with no image
 * paying for a pool it does not use. On mps2_an385 the section is listed in the
 * map's "Discarded input sections" at 0x10100 (65,792 bytes); on native_sim the
 * sched-task image carries 0x10000 and the single-executor one has no such symbol.
 *
 * So 0 buys nothing the linker does not already give, and in the one class of
 * image that would define it -- a sched-task one -- it makes `nros_sched_task_index >=
 * NROS_ZEPHYR_MAX_SCHED_TASKS` true for the FIRST sched task, so every spawn fails and the
 * system runs with no sched task at all. The saving a sched-task image can actually want
 * is a SMALLER pool (2 or 3 slots, 16 KiB each), which this floor permits: it
 * forecloses nothing, which is the trap issue 1015's first fix fell into. */
#if NROS_ZEPHYR_MAX_SCHED_TASKS < 1
// issue 1015 -- a zero here sizes a C array to nothing.
#error "NROS_ZEPHYR_MAX_SCHED_TASKS must be >= 1: it sizes a C array"
#endif

#ifndef NROS_ZEPHYR_SCHED_TASK_STACK_SIZE
#define NROS_ZEPHYR_SCHED_TASK_STACK_SIZE 16384
#endif

/* GitHub #6753 -- a Rust (`nros::main!`) level whose members state no stack
 * runs on a slot of this pool: an image with an MPU stack guard accepts only
 * kernel stack objects, so it cannot run on a stack the Rust entry defines.
 * The Rust runner's frame is 56 KiB (32-bit) to 79 KiB (64-bit), measured, so
 * a slot sized for the C runner (16 KiB) overflowed during setup. The slot is
 * the larger of the two knobs; 0 here means no Rust floor. */
#ifndef NROS_ZEPHYR_RUST_LEVEL_STACK_SIZE
#define NROS_ZEPHYR_RUST_LEVEL_STACK_SIZE 0
#endif
#if NROS_ZEPHYR_RUST_LEVEL_STACK_SIZE > NROS_ZEPHYR_SCHED_TASK_STACK_SIZE
#define NROS_ZEPHYR_SCHED_TASK_POOL_SLOT NROS_ZEPHYR_RUST_LEVEL_STACK_SIZE
#else
#define NROS_ZEPHYR_SCHED_TASK_POOL_SLOT NROS_ZEPHYR_SCHED_TASK_STACK_SIZE
#endif

/* Issue 2084 -- the sched task pool follows its own knob,
 * CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM, which defaults to
 * CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM. Before, only `nros_thread_stacks` moved:
 * a Rust level image on the MR-CANHUBK344 with one 64 KiB level slot kept the
 * slot in SRAM and overflowed RAM by 30,028 B, while 40 KiB of DTCM sat free
 * beside it. A level stack is the same tenant as a task stack (CPU-private,
 * never a DMA target), so it moves with the task stacks unless an image whose
 * DTCM is already claimed turns the sched task knob off. Same output section
 * (its own input section, so an image with no sched task drops it: issue
 * 2793), same NOLOAD placement, same devicetree check (above). */
#if defined(NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM) && NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM
Z_KERNEL_STACK_ARRAY_DEFINE_IN(nros_sched_task_stacks, NROS_ZEPHYR_MAX_SCHED_TASKS, NROS_ZEPHYR_SCHED_TASK_POOL_SLOT,
                               __attribute__((section(".nros_dtcm_stacks.nros_sched_task_stacks"))));
#else
K_THREAD_STACK_ARRAY_DEFINE(nros_sched_task_stacks, NROS_ZEPHYR_MAX_SCHED_TASKS, NROS_ZEPHYR_SCHED_TASK_POOL_SLOT);
#endif

/* The stack a spawned sched task thread ACTUALLY gets.
 *
 * `k_thread_create` below is passed NROS_ZEPHYR_SCHED_TASK_POOL_SLOT, not the
 * sched task's declared `stack_bytes` — the pool slots are fixed at compile time, so
 * a declared size can only be checked against the slot (and warned about),
 * never honoured. That gap is issue 1232. Anything deriving a bound FROM the stack has to ask for this
 * number rather than the declared one, or it measures against a stack that
 * does not exist. */
size_t nros_zephyr_sched_task_stack_size(void) {
    return (size_t)NROS_ZEPHYR_SCHED_TASK_POOL_SLOT;
}

/* The stack the BOOT sched task runs on.
 *
 * The boot sched task is not spawned — it runs on the Zephyr `main()` thread, which
 * the kernel created with CONFIG_MAIN_STACK_SIZE before any nano-ros code ran.
 * The sched task spec's `stack_bytes` describes a thread that was never created, so
 * this is the only honest answer for that sched task. */
size_t nros_zephyr_main_stack_size(void) {
    return (size_t)CONFIG_MAIN_STACK_SIZE;
}

/* Issue 1232 — the stack the CALLING thread was created with, as the KERNEL
 * records it (`stack_info.size`), or 0 when this image keeps no stack info
 * (CONFIG_THREAD_STACK_INFO off). Asked by a sched task thread to say what it really
 * got, so "the declared size reached the thread" is a printed fact rather than
 * an inference from the code that created it. */
size_t nros_zephyr_current_stack_size(void) {
#ifdef CONFIG_THREAD_STACK_INFO
    return (size_t)k_current_get()->stack_info.size;
#else
    return 0u;
#endif
}
static struct k_thread nros_sched_task_threads[NROS_ZEPHYR_MAX_SCHED_TASKS];
static int nros_sched_task_index;

static void nros_zephyr_sched_task_trampoline(void* entry, void* arg, void* unused) {
    (void)unused;
    printk("[nros] sched task entered\n");
    void* (*fn)(void*) = (void* (*)(void*))entry;
    (void)fn(arg);
    printk("[nros] sched task RETURNED (unexpected)\n");
}

/**
 * Spawn one sched task. `entry(arg)` runs on a pool thread at the RAW
 * Zephyr `priority` (cooperative if negative). `name` is the thread's
 * debug name (may be NULL). `stack_bytes` is the sched task's DECLARED stack
 * (0 = undeclared): the pool slots are compile-time sized
 * (K_THREAD_STACK_ARRAY_DEFINE), so the request cannot resize them — a
 * request past the slot prints LOUD and the sched task runs on the slot
 * anyway (phase-302 W2 / issue 0262: previously the knob was silently
 * ignored). Raise CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES to honor bigger sched tasks.
 * Returns 0 on success, -1 when the pool is exhausted (more than
 * CONFIG_NROS_ZEPHYR_MAX_SCHED_TASKS spawns).
 */
static int nros_zephyr_sched_task_thread_start(struct k_thread* thread, k_thread_stack_t* stack,
                                         size_t stack_size, void* (*entry)(void*), void* arg,
                                         int32_t priority, const char* name, uint32_t core_plus1,
                                         int* pin_rc);

int nros_zephyr_sched_task_create(void* (*entry)(void*), void* arg, int32_t priority,
                                 const char* name, size_t stack_bytes, uint32_t core_plus1,
                                 int* pin_rc) {
    if (entry == NULL || nros_sched_task_index >= NROS_ZEPHYR_MAX_SCHED_TASKS) {
        return -1;
    }
    if (stack_bytes > (size_t)NROS_ZEPHYR_SCHED_TASK_POOL_SLOT) {
        printk("nros: sched task stack request %u > fixed slot %u sched_task=`%s` — running with the "
               "slot; raise CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES\n",
               (unsigned)stack_bytes, (unsigned)NROS_ZEPHYR_SCHED_TASK_POOL_SLOT,
               (name != NULL) ? name : "?");
    }
    int idx = nros_sched_task_index++;
    return nros_zephyr_sched_task_thread_start(&nros_sched_task_threads[idx], nros_sched_task_stacks[idx],
                                         NROS_ZEPHYR_SCHED_TASK_POOL_SLOT, entry, arg, priority, name,
                                         core_plus1, pin_rc);
}

/**
 * Issue 1232 — spawn one sched task over the CALLER's thread object and stack:
 * the generated entry's `K_THREAD_STACK_DEFINE` sized from the sched task's declared
 * `stack_bytes` (`<rclc/detail/sched_task_memory_zephyr.h>`), so the declared size is
 * the size the thread GETS, rather than the fixed pool slot above whatever the
 * sched task declared. `stack_size` is the usable size (`K_THREAD_STACK_SIZEOF`).
 * Same priority / name / pin behaviour as the pool path.
 */
int nros_zephyr_sched_task_create_static(void* (*entry)(void*), void* arg, int32_t priority,
                                        const char* name, void* stack, size_t stack_size,
                                        void* thread, uint32_t core_plus1, int* pin_rc) {
    if (entry == NULL || stack == NULL || thread == NULL || stack_size == 0u) {
        return -1;
    }
    return nros_zephyr_sched_task_thread_start((struct k_thread*)thread, (k_thread_stack_t*)stack,
                                         stack_size, entry, arg, priority, name, core_plus1,
                                         pin_rc);
}

/**
 * Issue 1232 — the Rust `nros::main!` road's spawn: the STACK is the entry's
 * (a 64-byte-aligned `SchedTaskMemory` static sized from the sched task's declared
 * `stack_bytes`), the thread object comes from the pool (a Rust entry cannot
 * size `struct k_thread`). `stack_bytes` is the raw buffer; the kernel's
 * reserved area is taken out of it here, where K_THREAD_STACK_RESERVED is
 * known. Refused (-1) when the buffer is misaligned for a thread stack or too
 * small to hold the reserved area, or when the image enforces stack objects
 * (userspace / MPU guard), where only K_THREAD_STACK_DEFINE storage is valid.
 */
int nros_zephyr_sched_task_create_stack(void* (*entry)(void*), void* arg, int32_t priority,
                                       const char* name, void* stack, size_t stack_bytes,
                                       uint32_t core_plus1, int* pin_rc) {
#if defined(CONFIG_USERSPACE) || defined(CONFIG_MPU_STACK_GUARD) || defined(CONFIG_HW_STACK_PROTECTION)
    printk("nros: sched task `%s` — this image enforces kernel stack objects; a Rust-entry stack "
           "cannot be used, refused (issue 1232)\n",
           (name != NULL) ? name : "?");
    return -1;
#else
    if (entry == NULL || stack == NULL || nros_sched_task_index >= NROS_ZEPHYR_MAX_SCHED_TASKS ||
        ((uintptr_t)stack % ARCH_STACK_PTR_ALIGN) != 0u ||
        stack_bytes <= (size_t)K_THREAD_STACK_RESERVED) {
        return -1;
    }
    size_t usable = (stack_bytes - (size_t)K_THREAD_STACK_RESERVED) &
                    ~((size_t)ARCH_STACK_PTR_ALIGN - 1u);
    int idx = nros_sched_task_index++;
    return nros_zephyr_sched_task_thread_start(&nros_sched_task_threads[idx], (k_thread_stack_t*)stack,
                                         usable, entry, arg, priority, name, core_plus1, pin_rc);
#endif
}

/* The one place a sched task thread is created, for both stack sources above. */
static int nros_zephyr_sched_task_thread_start(struct k_thread* thread, k_thread_stack_t* stack,
                                         size_t stack_size, void* (*entry)(void*), void* arg,
                                         int32_t priority, const char* name, uint32_t core_plus1,
                                         int* pin_rc) {

    /* issue 0655 — a sched task that declares a `core` is created SUSPENDED
     * (`K_FOREVER`), pinned, then started.
     *
     * Zephyr's cpu mask is settable only on a thread that is "prevented from
     * running": `cpu_mask_mod` returns -EINVAL otherwise, and under
     * CONFIG_SCHED_CPU_MASK_PIN_ONLY it additionally asserts
     * "Running threads cannot change CPU pin". The previous code created every
     * sched task with K_NO_WAIT and then had the sched task pin ITSELF from its own entry
     * — i.e. always from a running thread — so the accept arm could not be
     * reached on any image, SMP or not. Creating suspended is the whole fix:
     * the window between create and start is the only place this API works.
     *
     * An undeclared core keeps K_NO_WAIT, so the common path is unchanged and
     * no sched task pays a start-up round trip for a knob it does not use. */
    k_timeout_t start_delay = (core_plus1 != 0u) ? K_FOREVER : K_NO_WAIT;
    k_tid_t tid = k_thread_create(thread, stack, stack_size, nros_zephyr_sched_task_trampoline,
                                  (void*)entry, arg, NULL, (int)priority, 0, start_delay);
    if (tid == NULL) {
        return -1;
    }
    if (name != NULL) {
        (void)k_thread_name_set(tid, name);
    }
    if (core_plus1 != 0u) {
        /* Report the kernel's own return code to the caller, which owns the
         * accept/fallback marker text (it must stay in lockstep with
         * `nros_tests::output::ZEPHYR_CORE_PIN_*`). The pin is attempted
         * whether or not it succeeds, and the thread starts either way — a
         * sched task that cannot be pinned still runs, unpinned and loudly, which
         * is the RFC-0052 fail-loud contract. */
        int rc = nros_zephyr_thread_cpu_pin_tid(tid, (int)(core_plus1 - 1u));
        if (pin_rc != NULL) {
            *pin_rc = rc;
        }
        k_thread_start(tid);
    }
    return 0;
}

/**
 * Set the CALLING thread's priority to a raw Zephyr priority. The sched task
 * boot thread (`rust_main`) runs `sched_tasks[0]` itself, so it must adopt that
 * sched task's declared priority instead of keeping the main-thread default.
 *
 * Returns the priority the kernel reports for the thread AFTERWARDS
 * (`k_thread_priority_get`), so both callers can print what the boot sched task
 * actually runs at. Zephyr 3.7 has no tracing hook in
 * `z_impl_k_thread_priority_set`, so a CTF capture cannot show the change, and
 * without the read-back a boot sched task that kept the main-thread default
 * was silent: the spawned sched tasks get theirs at `k_thread_create`, and the
 * transport report (`nros_zephyr_report_sched_task_vs_transport`) judges the
 * DECLARED value.
 */
int32_t nros_zephyr_set_current_priority(int32_t priority) {
    k_tid_t self = k_current_get();
    k_thread_priority_set(self, (int)priority);
    return (int32_t)k_thread_priority_get(self);
}

/**
 * phase-296 W5.5 — apply a per-thread earliest-deadline (µs) on the CALLING
 * thread. `k_thread_deadline_set` takes CYCLES; convert from µs. Compiled to a
 * no-op when the kernel lacks EDF (`CONFIG_SCHED_DEADLINE`) so the image still
 * links; the Rust caller (`entry_sched_tasks::apply_sched_task_deadline`) additionally gates
 * the CALL behind the `zephyr-edf` feature, so a no-op here means an honest
 * fall-through to the executor's cooperative deadline monitor.
 *
 * NOTE: this lives here (the Zephyr-module C shims, linked by BOTH the pure-Rust
 * `ZephyrBoard::run_sched_tasks` image and the C/C++ `nros_board_zephyr_run_sched_tasks`
 * path) rather than in `c/zephyr_run_sched_tasks.c` — that file is compiled only into
 * the C/C++ entry image, so a definition there is invisible to the Rust link.
 *
 * Returns 1 when the kernel actually applied the deadline (EDF present) and 0
 * when it was a no-op (`CONFIG_SCHED_DEADLINE` unset) — the Rust caller logs
 * its "EDF deadline set" marker ONLY on a 1, so the marker can never fire
 * from an image where the kernel never applied anything.
 */
int nros_zephyr_set_current_deadline(unsigned int deadline_us) {
#ifdef CONFIG_SCHED_DEADLINE
    k_thread_deadline_set(k_current_get(), (int)k_us_to_cyc_near32(deadline_us));
    return 1; /* applied — kernel EDF present */
#else
    (void)deadline_us;
    return 0; /* not applied — no kernel EDF; executor monitor is sole enforcement */
#endif
}
