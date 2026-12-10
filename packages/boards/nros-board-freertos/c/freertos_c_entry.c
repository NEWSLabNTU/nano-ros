/*
 * freertos_c_entry.c — boot path for the C/C++ application lane.
 *
 * phase-337 W5.b. Until this file existed, the CMake (C/C++) lane compiled a
 * per-board `startup.c` of 727 lines, ~575 of which were a LIVE DUPLICATE of
 * `network_glue.c` + `freertos_hooks.c` + the board's own `board_mps2.c`. The
 * duplicate survived only because the two lanes compiled different files —
 * CMake took `startup.c`, cargo took the others — so the copies could drift
 * without either lane noticing, and they HAD: the shadow copy seeded the
 * platform PRNG where the shared glue seeds `srand()`, and its
 * malloc-failed hook printed heap numbers the shared hook does not.
 *
 * Both lanes now compile ONE set of sources. What is left here is the part
 * that was never duplicated: the C-lane equivalent of the Rust lane's
 * `nros_board_freertos::run_entry` — semihosting stdio for `printf`, the
 * nros-log writer, the app/poll task creation, and `main`.
 *
 * Compiled by the CMake lane only (`FREERTOS_STARTUP_SOURCE`), because the
 * Rust lane's `main` is the firmware's Rust entry point. The board's
 * `Reset_Handler` calls `main()` either way.
 */

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
/* `__NEWLIB__` comes from the stdio.h above. The time and sleep shims below
 * complete NEWLIB (libnosys leaves them failing or undefined); an image linked
 * against another C library, TI Arm Clang's for one, has neither these headers
 * nor the gap, so it gets none of this (phase-575 W3). */
#if defined(__NEWLIB__)
#include <sys/time.h>
#include <unistd.h>
#endif

#include "FreeRTOS.h"
#include "task.h"

#include <nros/platform.h>
#include <rclc/detail/app_config.h>

/* ---- Semihosting trap instruction ----
 *
 * The instruction that enters the debugger is INSTRUCTION-SET dependent, and
 * this family is no longer Thumb-only: `bkpt #0xAB` is the T32 encoding, while
 * an A/R-profile board running in ARM state (Cortex-R52 — phase-385) must use
 * `svc #0x123456`. Compiled for ARM state, a `bkpt #0xAB` is not recognised as
 * a semihosting call at all: QEMU takes a real prefetch/data abort and the
 * image ends up spinning in the abort vector with no output — which reads as a
 * dead image rather than a wrong console.
 *
 * `__thumb__` is defined by the compiler for the TU's own instruction set, so
 * this selects correctly per board without a board-specific #define.
 */
#if defined(__thumb__)
#define NROS_SEMIHOST_TRAP "bkpt #0xAB\n"
#else
#define NROS_SEMIHOST_TRAP "svc #0x123456\n"
#endif

/* ---- Provided elsewhere ---- */
/* freertos_hooks.c */
extern void semihosting_write0(const char* s);
extern void nros_board_freertos_run_init_array(void);
/* network_glue.c */
extern int nros_freertos_init_network(const uint8_t mac[6], const uint8_t ip[4],
                                      const uint8_t netmask[4], const uint8_t gw[4]);
extern void nros_freertos_net_drain_loop(uint32_t poll_ms);
extern void nros_freertos_start_scheduler(void);
extern int nros_freertos_create_task(void (*entry)(void*), const char* name, uint32_t stack_words,
                                     void* arg, uint32_t priority);
/* nros-platform-freertos */
extern void nros_platform_freertos_seed_rng(uint32_t value);
/* nros/platform_freertos.h */
extern void nros_platform_freertos_clock_resolve_point(void);
extern void nros_platform_register_log_writer(void (*writer)(uint8_t, const uint8_t*, uintptr_t,
                                                             const uint8_t*, uintptr_t),
                                              void (*flusher)(void));
/* the user application (nros-c's NROS_APP_MAIN macro emits it) */
extern void app_main(void);

/* Issue 1770 — the strong recorder for `<rclc/detail/app_main.h>`'s VOID shim, which
 * hands it `nros_app_main`'s status (as an exit code, 0 iff success) just
 * before its `app_main` returns. It must live in THIS object, beside the call
 * to `app_main` below: the shim carries a weak no-op of its own, and a linker
 * never pulls an archive member merely to replace a weak definition (issue
 * 1752 — the same pair `threadx_hooks.c` defines). Declared here rather than by
 * including the header, matching the `app_main` declaration above. */
void nros_app_main_returned(int exit_code);
static volatile int s_app_exit_code = 0;

void nros_app_main_returned(int exit_code) {
    s_app_exit_code = exit_code;
}

/* ---- Semihosting stdio ----
 * Newlib's printf calls _write(fd, buf, len). With -nostartfiles, the
 * semihosting file handles for stdin/stdout/stderr aren't opened by crt0.
 * Open them via SYS_OPEN at startup and map fd 0/1/2 to the returned
 * semihosting handles. */
static int sh_stdout_handle = -1;

static int semihosting_open(const char* path, int mode) {
    uint32_t args[3] = {(uint32_t)path, (uint32_t)mode, (uint32_t)__builtin_strlen(path)};
    int result;
    __asm__ volatile("mov r0, #0x01\n" /* SYS_OPEN */
                     "mov r1, %1\n" NROS_SEMIHOST_TRAP "mov %0, r0\n"
                     : "=r"(result)
                     : "r"(args)
                     : "r0", "r1", "memory");
    return result;
}

/* ---- The board's stdio and exit (issue #6042) ----
 *
 * Three WEAK hooks whose defaults are semihosting, as this file always did, so
 * QEMU and every board that keeps them are unchanged. A board on silicon
 * defines them over its own console: with no debugger attached, the first
 * semihosting call stops the core before `app_main` runs.
 *
 *   nros_board_freertos_stdio_init()          before app_main: open stdout
 *   nros_board_freertos_stdout_write(b, n)    what `_write` (printf) sends
 *   nros_board_freertos_exit(code)            after app_main returns
 *
 * The family's own messages go through `nros_board_freertos_console_write`
 * (freertos_hooks.c, weak too), so a board that defines all four makes no
 * semihosting call from reset to app_main and back. */
void nros_board_freertos_console_write(const char* s);

/* Called from app_task_entry before app_main. Default: open ":tt" in write
 * mode (mode=4) for stdout. */
__attribute__((weak)) void nros_board_freertos_stdio_init(void) {
    sh_stdout_handle = semihosting_open(":tt", 4);
}

/* Provides printf() output on QEMU via ARM semihosting SYS_WRITE (0x05).
 * This overrides the stub in libnosys (which returns -1). */
int _write(int fd, const char* buf, int count) {
    (void)fd;
    extern int nros_board_freertos_stdout_write(const char* buf, int count);
    return nros_board_freertos_stdout_write(buf, count);
}

/* Default: SYS_WRITE to the handle `nros_board_freertos_stdio_init` opened,
 * SYS_WRITE0 before it. Returns the bytes written. */
__attribute__((weak)) int nros_board_freertos_stdout_write(const char* buf, int count) {
    int sh_fd = sh_stdout_handle;
    if (sh_fd < 0) {
        /* Fallback before init: use SYS_WRITE0 (goes to stderr/debug) */
        char tmp[256];
        int rem = count;
        const char* p = buf;
        while (rem > 0) {
            int chunk = rem < (int)(sizeof(tmp) - 1) ? rem : (int)(sizeof(tmp) - 1);
            for (int i = 0; i < chunk; i++)
                tmp[i] = p[i];
            tmp[chunk] = '\0';
            semihosting_write0(tmp);
            p += chunk;
            rem -= chunk;
        }
        return count;
    }
    uint32_t args[3] = {(uint32_t)sh_fd, (uint32_t)buf, (uint32_t)count};
    uint32_t result;
    __asm__ volatile("mov r0, #0x05\n"
                     "mov r1, %1\n" NROS_SEMIHOST_TRAP "mov %0, r0\n"
                     : "=r"(result)
                     : "r"(args)
                     : "r0", "r1", "memory");
    return count - (int)result;
}

/* Called once app_main has returned, with its status. A board that cannot
 * report an exit may simply return: the app task then parks.
 *
 * Default: semihosting, carrying the app's status (issue 1770).
 *
 * `SYS_EXIT_EXTENDED` (0x20), whose argument is a block
 * `{ reason, subcode }` on every architecture. This was `SYS_EXIT` (0x18)
 * with that same block — the A64 calling convention. On A32/T32 `SYS_EXIT`
 * takes the REASON itself in `r1`, so QEMU read the block's ADDRESS as the
 * reason, found it was not `ADP_Stopped_ApplicationExit`, and exited 1
 * whatever the app did (QEMU `arm-compat-semi.c`; measured: a C
 * service-client that completed and printed `Goodbye!` exited QEMU with 1).
 * With the extended call QEMU exits with the subcode: 0 iff the app
 * succeeded. */
__attribute__((weak)) void nros_board_freertos_exit(int code) {
    uint32_t exit_args[2] = {0x20026, /* ADP_Stopped_ApplicationExit */
                             (uint32_t)code};
    __asm__ volatile("mov r0, #0x20\nmov r1, %0\n" NROS_SEMIHOST_TRAP
                     :
                     : "r"(exit_args)
                     : "r0", "r1", "memory");
}

/* ---- Time and sleep for the hosted C++ library ----
 * phase-482 W3. A ported ROS 2 program (`nano_ros_add_executable(... ROS2_MAIN)`)
 * is compiled against the toolchain's full libstdc++, and the two calls every
 * rclcpp-idiom spin loop makes reach newlib through it:
 *
 *   - `std::chrono::steady_clock::now()`. This libstdc++ has no monotonic
 *     clock (`_GLIBCXX_USE_CLOCK_MONOTONIC` is unset), so its steady_clock IS
 *     system_clock, which calls `gettimeofday`.
 *   - `std::this_thread::sleep_for`, which libstdc++ implements with `sleep`
 *     and `usleep`. Newlib declares both and defines neither, so the image
 *     did not link.
 *
 * phase-582 W2 (RFC-0141 D6, issue 2691): `gettimeofday` is a WALL clock, so
 * it answers from `nros_platform_time_now_ns`, the one wall-clock symbol. With
 * no source synced that is 0, and `gettimeofday` reads 0 s since the epoch,
 * which is true; it used to answer ticks since the scheduler started, posing
 * as the time of day. newlib's `time()` reaches the same function.
 *
 * That takes the tick count away from `steady_clock`, which a liveness
 * monitor's `now - last_seen` needs to advance and never to step. So the two
 * libstdc++ clocks are defined here, each from its own symbol:
 * `steady_clock::now()` from `nros_platform_clock_ns` (the port's monotonic
 * clock) and `system_clock::now()` from `nros_platform_time_now_ns`. Both are
 * defined because they share one archive member (`chrono.o`): defining one
 * and leaving the other to libstdc++ would extract that member and collide.
 * A toolchain whose libstdc++ references either symbol from elsewhere fails to
 * LINK with a duplicate definition, never silently.
 *
 * The names are the Itanium-mangled `std::chrono::_V2::{steady,system}_clock
 * ::now()`, and the return type is `time_point<..., nanoseconds>`: one
 * `long long` in a class, returned through memory under the AAPCS exactly as
 * this one-member struct is. Unreferenced (a C image, no libstdc++), they are
 * dropped by --gc-sections.
 *
 * `_gettimeofday`, `usleep` and `sleep` stay weak, so a board with an RTC (or
 * an SDK newlib that already provides these) wins without a duplicate-symbol
 * error. */
#if defined(__NEWLIB__)
__attribute__((weak)) int _gettimeofday(struct timeval* tv, void* tz) {
    (void)tz;
    if (tv != NULL) {
        const uint64_t ns = nros_platform_time_now_ns();
        tv->tv_sec = (time_t)(ns / 1000000000u);
        tv->tv_usec = (suseconds_t)((ns % 1000000000u) / 1000u);
    }
    return 0;
}

typedef struct {
    long long ns;
} nros_cxx_chrono_time_point_t;

nros_cxx_chrono_time_point_t _ZNSt6chrono3_V212steady_clock3nowEv(void);
nros_cxx_chrono_time_point_t _ZNSt6chrono3_V212system_clock3nowEv(void);

nros_cxx_chrono_time_point_t _ZNSt6chrono3_V212steady_clock3nowEv(void) {
    nros_cxx_chrono_time_point_t tp = {(long long)nros_platform_clock_ns()};
    return tp;
}

nros_cxx_chrono_time_point_t _ZNSt6chrono3_V212system_clock3nowEv(void) {
    nros_cxx_chrono_time_point_t tp = {(long long)nros_platform_time_now_ns()};
    return tp;
}

__attribute__((weak)) int usleep(useconds_t usec) {
    /* Round UP to whole ticks: a requested sleep must never be shorter than
     * asked, and a non-zero request must yield at least one tick so a
     * `sleep_for` loop cannot starve lower-priority tasks. */
    const uint64_t us_per_tick = (uint64_t)portTICK_PERIOD_MS * 1000u;
    TickType_t ticks = (TickType_t)(((uint64_t)usec + us_per_tick - 1u) / us_per_tick);
    if (usec != 0 && ticks == 0) {
        ticks = 1;
    }
    vTaskDelay(ticks);
    return 0;
}

__attribute__((weak)) unsigned int sleep(unsigned int seconds) {
    vTaskDelay(pdMS_TO_TICKS((uint64_t)seconds * 1000u));
    return 0;
}
#endif /* __NEWLIB__ */

/* ---- nros-log writer ----
 * Phase 88.16.H — printf-backed writer registered with the platform fn-ptr
 * slot before app_main. Same shape as the Rust `run()` path's hstderr writer,
 * expressed in C so the C/C++ path that bypasses Rust's `run()` still logs. */
static void board_log_writer(uint8_t severity, const uint8_t* name_ptr, uintptr_t name_len,
                             const uint8_t* msg_ptr, uintptr_t msg_len) {
    const char* label;
    switch (severity) {
    case 0:
        label = "TRACE";
        break;
    case 1:
        label = "DEBUG";
        break;
    case 2:
        label = "INFO";
        break;
    case 3:
        label = "WARN";
        break;
    case 4:
        label = "ERROR";
        break;
    case 5:
        label = "FATAL";
        break;
    default:
        label = "?";
        break;
    }
    if (name_len == 0 || name_ptr == NULL) {
        printf("[%s] %.*s\n", label, (int)msg_len, (const char*)msg_ptr);
    } else {
        printf("[%s] %.*s: %.*s\n", label, (int)name_len, (const char*)name_ptr, (int)msg_len,
               (const char*)msg_ptr);
    }
}

/* zenoh-pico's executor (read) task tuning. Weak so a DDS-only image links
 * without the zenoh backend; the real definition comes from `zpico.c`. */
__attribute__((weak, used)) void zpico_set_task_config(uint32_t read_priority,
                                                       uint32_t read_stack_bytes) {
    (void)read_priority;
    (void)read_stack_bytes;
}

/* NROS_APP_CONFIG's scheduling priorities are RAW FreeRTOS values as of issue
 * 0623 — `nros_board_common::freertos_build` converts the normalized 0–31 band
 * ONCE, when it emits this TU. This is now only a bounds guard.
 *
 * It used to be the C half of the conversion, and it disagreed with the Rust
 * half: this clamp SATURATES while `to_freertos_priority` scales
 * proportionally, so normalized 16 became 7 here and 4 there. Every default was
 * >= configMAX_PRIORITIES (app 12, zenoh read/lease 16, poll 16), so on this
 * path all four saturated to 7 — one priority for the app, the transport tasks
 * and the net poll, with the ordering they were written to express gone.
 *
 * Kept, rather than deleted, because an out-of-tree board that still writes a
 * normalized value into the struct would otherwise trip
 * `configASSERT(uxPriority < configMAX_PRIORITIES)` inside `xTaskCreate`, which
 * names neither the field nor the file. A clamp that never fires for in-tree
 * configs is cheap; the assert it replaces is not. */
static inline UBaseType_t clamp_prio(uint32_t p) {
    if (p >= (uint32_t)configMAX_PRIORITIES) {
        return (UBaseType_t)(configMAX_PRIORITIES - 1);
    }
    return (UBaseType_t)p;
}

static void poll_task_entry(void* arg) {
    (void)arg;
    /* Drain first, wait second, with poll_interval_ms as a CEILING: an RX
     * interrupt or a backlogged drain wakes the task early. The loop lives in
     * network_glue.c so the Rust lane runs the same one. Issue 0917. */
    nros_freertos_net_drain_loop(NROS_APP_CONFIG.scheduling.poll_interval_ms);
}

/* Seed the platform PRNG with a value unique to this node.
 *
 * zenoh-pico's z_random_* delegate to nros-platform-freertos's xorshift PRNG,
 * whose static state defaults to a fixed value. Unseeded, two QEMU instances
 * produce identical 16-byte zenoh session IDs → zenohd treats them as the same
 * peer (max_links=1) and rejects the second connection. `srand()` (which
 * network_glue.c does, for lwIP's LWIP_RAND) does NOT cover this: the platform
 * PRNG never reads libc's rand state. The Rust lane seeds the same way in
 * `nros_board_freertos::entry::freertos_boot_bringup`.
 *
 * Use IP octets directly — each node has a unique IP. Multiply to spread bits
 * and avoid XOR cancellation between MAC and IP. */
static void seed_platform_rng(const uint8_t ip[4], const uint8_t mac[6]) {
    uint32_t seed = ((uint32_t)ip[0] << 24) | ((uint32_t)ip[1] << 16) | ((uint32_t)ip[2] << 8) |
                    (uint32_t)ip[3];
    seed = seed * 2654435761u; /* Knuth multiplicative hash */
    seed ^= ((uint32_t)mac[4] << 8) | (uint32_t)mac[5];
    if (seed == 0) seed = 1;
    nros_platform_freertos_seed_rng(seed);
}

/* ---- App-task stack peak reporter (issue 1146 part 2) ----
 *
 * The Rust lane has said how deep its app task ever got since issue 1146 part 1
 * (`report_stack_peak` in `nros-board-freertos/src/entry.rs`), and that print is
 * what made `app_stack_bytes` derivable there instead of bisected. This carrier
 * — which serves BOTH the C and the C++ typed images — said nothing, so its
 * `.app_stack_bytes` stayed at a number nobody had measured for either
 * language.
 *
 * Why a WATCHER task and not a call where the Rust lane makes its one: on this
 * lane the register pass happens inside the user's `nros_app_main`, which then
 * spins for the firmware's lifetime. There is no point in this file that runs
 * after registration for the images that matter. So the observer has to be
 * somebody else, and `uxTaskGetStackHighWaterMark` takes a handle, which makes
 * that legal.
 *
 * It has TWO call sites, because "the app spins forever" is not true of every
 * image and each site alone under-reports the other's shape:
 *
 *   - the watcher task, for an app that never returns (talker, listener, both
 *     servers) — which is the case the Rust lane's single call site cannot
 *     serve here;
 *   - `app_task_entry` right after `nros_app_main` returns, for an app that
 *     finishes (`cpp/service-client` does its one round-trip and exits). That
 *     image exits through the semihosting trap BEFORE the watcher's first
 *     sample, so with the watcher alone it printed nothing at all. This is the
 *     site that corresponds exactly to the Rust lane's "closure returned Ok".
 *
 * `report_app_stack_peak` is one-shot, so whichever gets there first prints and
 * the other is a no-op.
 *
 * Priority 0 — strictly below the app (3), the transport band (4) and the net
 * poll (4) — so the watcher never takes the CPU from work that is running. It
 * samples until the number STOPS MOVING for a while rather than after a fixed
 * delay: the watermark is monotone (it is the minimum free ever seen), so a
 * later sample can only be a better answer, and a fixed delay is a guess that a
 * slow router turns into an under-report. Then it prints ONCE and DELETES
 * ITSELF, because the scan is O(unused bytes) — on a 64 KiB stack that is
 * ~57 K byte compares a sample, affordable a few dozen times at boot and not
 * affordable forever. Same reason the Rust lane calls it once.
 *
 * The priority is worth one note, because the obvious worry turned out not to
 * be the explanation. FreeRTOS runs a priority-0 task only when every higher
 * one is BLOCKED, so an app that spins would starve this watcher — and
 * `examples/workspaces/c` does print nothing. It is NOT this: that image stops
 * producing output of any kind at t=3 s, identically with the watcher removed
 * and identically at a 512 KiB and a 64 KiB app stack (three controls, issue
 * 1146 part 2). Every image whose app task is alive at 14 s prints. So priority
 * 0 stays, and the silence belongs to whatever stops that entry.
 */
static TaskHandle_t s_app_task = NULL;
static bool s_stack_peak_reported = false;

/* Sampling shape. The first sample lands after the 2 s netif wait plus room for
 * the session handshake; the value must then hold for STABLE_SAMPLES seconds
 * before it is believed, which is a stability CLAIM rather than a hope; the cap
 * stops a wedged image sampling forever. */
#define NROS_STACK_PEAK_FIRST_MS 4000u
#define NROS_STACK_PEAK_PERIOD_MS 1000u
#define NROS_STACK_PEAK_STABLE_SAMPLES 10u
#define NROS_STACK_PEAK_MAX_SAMPLES 45u

/* Print the app task's high-water peak, at most once per boot. Safe to call
 * from the app task itself or from the watcher below. */
static void report_app_stack_peak(void) {
    if (s_stack_peak_reported || s_app_task == NULL) {
        return;
    }
    const uint32_t total = NROS_APP_CONFIG.scheduling.app_stack_bytes;
    const uint32_t unused =
        (uint32_t)uxTaskGetStackHighWaterMark(s_app_task) * (uint32_t)sizeof(StackType_t);
    /* 0 means "this port does not instrument stacks", not "no headroom" — say
     * nothing rather than print a zero that reads as an overflow. Same guard as
     * the Rust lane's. */
    if (unused == 0 || total <= unused) {
        return;
    }
    s_stack_peak_reported = true;
    /* One `printf` of a prebuilt line: the console is shared with the app task
     * and the log writer, and a single `_write` cannot interleave. */
    /* NROS_MEMORY_APP_STACK_BYTES is the knob on both roads (the cmake one
     * since issue 2070), as the Rust lane's message says. */
    char line[192];
    snprintf(line, sizeof(line),
             "nros: app task stack peak %lu of %lu bytes (%lu free) "
             "- raise with NROS_MEMORY_APP_STACK_BYTES / `[node.rt] app_stack_bytes`\n",
             (unsigned long)(total - unused), (unsigned long)total, (unsigned long)unused);
    printf("%s", line);
}

/* ---- FreeRTOS heap peak reporter (issue 1197) ----
 *
 * The heap and the app stack are ONE budget on this port: heap_4 hands out the
 * task stacks, so `configTOTAL_HEAP_SIZE` pays for `.app_stack_bytes` once per
 * task before lwIP or zenoh-pico allocate a byte. Issue 1146 lowers the stack
 * and issue 1197 takes the executor backing out of the heap's demand list
 * (phase-392 W6 moved it to `.bss`), and BOTH reductions land on this one
 * number — which is why they are re-derived together rather than one per PR.
 *
 * `xPortGetMinimumEverFreeHeapSize()` is heap_4's own high-water: the least
 * free the heap has ever been. `total - that` is therefore this image's PEAK
 * demand, which is the number a default has to cover. Printed beside the stack
 * peak and from the same one-shot sites, so one run answers both halves.
 *
 * No guard on the value: unlike `uxTaskGetStackHighWaterMark`, heap_4 always
 * maintains `xMinimumEverFreeBytesRemaining`, and a peak EQUAL to the total is
 * a real and interesting answer (the heap was exhausted) rather than an
 * "uninstrumented" sentinel.
 *
 * The TOTAL comes from `nros_platform_heap_total_bytes()` and NOT from
 * `configTOTAL_HEAP_SIZE` here, although that macro is in scope. The macro is
 * `NROS_FREERTOS_HEAP_KB * 1024` and that define is the build-env knob the BOARD
 * CRATE's `build.rs` passes to the TUs it compiles; this file is compiled by the
 * cmake overlay instead (`FREERTOS_STARTUP_SOURCE`), which never forwards it. So
 * reading the macro here would give heap_4's number on one lane and the
 * FreeRTOSConfig.h default on the other, with nothing to say which — the same
 * split issue 1197 found between heap_4 and `platform.c`. One TU owns the
 * answer, and every other asks it.
 */
static bool s_heap_peak_reported = false;

/* nros-platform-freertos/src/platform.c — `configTOTAL_HEAP_SIZE` as the
 * platform ABI reports it. */
extern size_t nros_platform_heap_total_bytes(void);

static void report_heap_peak(void) {
    if (s_heap_peak_reported) {
        return;
    }
    s_heap_peak_reported = true;
    const uint32_t total = (uint32_t)nros_platform_heap_total_bytes();
    const uint32_t min_free = (uint32_t)xPortGetMinimumEverFreeHeapSize();
    char line[160];
    snprintf(line, sizeof(line),
             "nros: heap peak %lu of %lu bytes (%lu free) "
             "- raise with NROS_MEMORY_HEAP_BYTES\n",
             (unsigned long)(total - min_free), (unsigned long)total, (unsigned long)min_free);
    printf("%s", line);
}

static void stack_peak_task_entry(void* arg) {
    (void)arg;

    vTaskDelay(pdMS_TO_TICKS(NROS_STACK_PEAK_FIRST_MS));

    uint32_t prev_unused = 0xffffffffu;
    uint32_t stable = 0;

    for (uint32_t i = 0; i < NROS_STACK_PEAK_MAX_SAMPLES; i++) {
        const uint32_t unused =
            (uint32_t)uxTaskGetStackHighWaterMark(s_app_task) * (uint32_t)sizeof(StackType_t);
        if (unused == prev_unused) {
            if (++stable >= NROS_STACK_PEAK_STABLE_SAMPLES) break;
        } else {
            stable = 0;
            prev_unused = unused;
        }
        vTaskDelay(pdMS_TO_TICKS(NROS_STACK_PEAK_PERIOD_MS));
    }

    report_app_stack_peak();
    report_heap_peak();
    vTaskDelete(NULL);
}

static void app_task_entry(void* arg) {
    (void)arg;

    /* Issue 1146 part 2 — record our own handle so the reporter above can ask
     * about THIS task. `nros_freertos_create_task` discards the handle
     * `xTaskCreate` returns, and widening that shared wrapper's signature to
     * carry it out would touch every caller on every FreeRTOS board for one
     * consumer. A task can always name itself. */
    s_app_task = xTaskGetCurrentTaskHandle();

    /* phase-370 W4 (issue 0733) — run the static constructors FIRST. This flat
     * bare-metal image has no crt0, so nothing else walks `.init_array`, and
     * the Cyclone message-descriptor registration TUs are constructors. Before
     * `app_main`, before any session: a descriptor looked up before this runs
     * is a miss, and the miss surfaces as a bare `-1` from publisher/subscriber
     * create. Same placement as the threadx board's #195 walk. */
    nros_board_freertos_run_init_array();

    seed_platform_rng(NROS_APP_CONFIG.network.ip, NROS_APP_CONFIG.network.mac);

    if (nros_freertos_init_network(NROS_APP_CONFIG.network.mac, NROS_APP_CONFIG.network.ip,
                                   NROS_APP_CONFIG.network.netmask,
                                   NROS_APP_CONFIG.network.gateway) != 0) {
        nros_board_freertos_console_write("Network init failed\n");
        for (;;) {
        }
    }

    /* Wait for tcpip_thread to run and netif to come up */
    vTaskDelay(pdMS_TO_TICKS(2000));

    nros_board_freertos_console_write("Network ready\n");

    /* Create poll task. 256 words = 1 KB stack is enough for the
     * `nros_freertos_poll_network` busy loop. */
    nros_freertos_create_task(poll_task_entry, "poll", 256, 0,
                              clamp_prio(NROS_APP_CONFIG.scheduling.poll_priority));

    /* Issue 1146 part 2 / issue 1197 — the one-shot app-task stack + heap peak
     * reporter. It deletes itself after its two lines, so both costs are paid
     * once at boot.
     *
     * Priority 1: one above the idle task, still below the app (3) and the
     * transport band (4). At priority 0 it shares time slices with IDLE, whose
     * hook is a WFI, and under QEMU `-icount shift=auto` that left it so few
     * instructions per tick that one `uxTaskGetStackHighWaterMark` scan took
     * ~29 s of guest time on the mps3-an536 Cyclone entry; the lines never
     * arrived within the test's 120 s (issue 2111). The POSIX entry already
     * runs its reporter at `tskIDLE_PRIORITY + 1`.
     *
     * 1024 words, not 512. `snprintf` with `%lu` conversions on newlib is not
     * cheap and the margin at 512 was thin enough that ADDING the second line
     * crossed it: `examples/workspaces/cpp` died with
     * `*** STACK OVERFLOW: stkpeak ***` right after printing both, and the
     * role examples at the same 512 did not. A reporter that faults the image
     * it is measuring is worse than no reporter, and this one is charged once
     * against a heap with megabytes spare. */
    nros_freertos_create_task(stack_peak_task_entry, "stkpeak", 1024, 0, 1);

    /* Initialise semihosting stdio so printf() routes to QEMU stdout.
     * Disable buffering so output is visible immediately (important for
     * test harnesses that capture stdout from QEMU processes). */
    nros_board_freertos_stdio_init();
    setvbuf(stdout, NULL, _IONBF, 0);

    nros_platform_register_log_writer(board_log_writer, NULL);

    /* The wall clock's boot point: after the network is up (a board clock
     * backed by an SNTP exchange needs the poll task and the netif) and after
     * the log writer is registered (the verdict line goes through it). Earlier
     * reads, such as the Cyclone constructors in the `.init_array` walk above,
     * read 0 and resolve nothing. */
    nros_platform_freertos_clock_resolve_point();

    /* Configure zenoh-pico's executor (read) task BEFORE app_main (which
     * calls zpico_init -> zp_start_read_task). Without this, the task spawns at
     * priority 0 (idle) and never delivers subscription messages on a system
     * with higher-priority tasks. It also runs the lease and keep-alive
     * (RFC-0110 D2), so there is no second task to configure. */
    zpico_set_task_config(clamp_prio(NROS_APP_CONFIG.scheduling.rx_priority),
                          NROS_APP_CONFIG.scheduling.rx_stack_bytes);

    /* Run user application */
    app_main();

    /* Issue 1146 part 2 — the Rust lane's exact call site: the register pass
     * is over and the deepest frame has been and gone. Reached only by an app
     * that RETURNS, which on this board means one that finished its work
     * (cpp/service-client) rather than one that spins; the watcher above covers
     * the rest, and whichever arrives first is the one that prints. */
    report_app_stack_peak();
    report_heap_peak();

    nros_board_freertos_exit(s_app_exit_code);
    for (;;) {
    }
}

/* #6047 -- the board's hook before the first task is created and the scheduler
 * starts. A vendor SDK's drivers often need their own bring-up there (TI's
 * `Board_init()` for pin mux, module clocks and the UART console, then
 * `OS_init()`, as TI's FreeRTOS examples do). A board defines this strongly;
 * the default does nothing. The scheduler is not running yet: the hook may
 * create kernel objects, and must not block or delay. */
__attribute__((weak)) void nros_board_freertos_early_init(void) {
}

/* The board's `Reset_Handler` jumps here (the Rust lane's `main` is the Rust
 * entry point instead — same symbol, one board file). */
int main(void) {
    nros_board_freertos_early_init();
    /* App stack is in WORDS (4 bytes on Cortex-M). The byte count comes from
     * NROS_APP_CONFIG, tuned per use case. */
    const uint32_t app_stack_words = NROS_APP_CONFIG.scheduling.app_stack_bytes / 4;
    nros_freertos_create_task(app_task_entry, "app", app_stack_words, 0,
                              clamp_prio(NROS_APP_CONFIG.scheduling.app_priority));
    nros_freertos_start_scheduler();
    for (;;) {
    }
}
