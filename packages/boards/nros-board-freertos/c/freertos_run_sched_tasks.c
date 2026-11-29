/*
 * freertos_run_sched_tasks.c — Phase 274.W3: C++ embedded multi-sched-task entry for FreeRTOS.
 *
 * Implements `nros_board_freertos_run_sched_tasks`, the FreeRTOS analog of the native
 * `nros_board_native_run_sched_tasks`: opens ONE RMW session on the calling task (the
 * startup.c `app_task_entry`), runs the boot sched task's setup, then CHAIN-spawns the
 * remaining sched tasks (each with a borrowed executor sharing the session) so their
 * setups serialize (issue #144), and runs the boot sched task on the caller.
 *
 * Called from `FreertosBoard::run_sched_tasks` (main.hpp) via the generated
 * `nros_app_main` (RFC-0015 Model 1 embedded, RFC-0043 typed path).
 *
 * Phase 274.W3 / RFC-0015 §5.
 */

#include <stdint.h>
#include <stddef.h>
#include <string.h>

#include "FreeRTOS.h"
#include "task.h"

#include "nros_freertos_task_create.h" /* issue 2632 */

#include "../../nros-board-common/c/nros_board_optional_hook.h" /* issue 2761 */

/* Issue 2017 (RFC-0108 D6) -- the build said this is a level image; a board
 * FreeRTOSConfig.h that ignores the input would still slice. */
#if defined(NROS_FREERTOS_LEVEL_IMAGE) && NROS_FREERTOS_LEVEL_IMAGE && \
    (configUSE_TIME_SLICING != 0)
// issue 2017 -- a level image must not time-slice.
#error "nros: NROS_FREERTOS_LEVEL_IMAGE is set but this FreeRTOSConfig.h keeps configUSE_TIME_SLICING: set configUSE_TIME_SLICING to 0"
#endif

/* Issue 2017 -- the kernel's time-slicing setting, for the level runners'
 * boot line (the Rust runner reads it through this). */
int nros_freertos_kernel_time_slicing(void);
int nros_freertos_kernel_time_slicing(void) {
    return configUSE_TIME_SLICING;
}

/* --- nros-cpp C FFI forward declarations ---
 *
 * These symbols are defined in nros-cpp (Rust) and linked into the final binary.
 * No need to include nros_cpp_ffi.h here — the linker resolves by name. Signatures
 * must match nros_cpp_ffi.h exactly. */

extern int nros_cpp_init(const char* locator, uint8_t domain_id, const char* node_name,
                         const char* namespace_, void* storage);

extern int nros_cpp_fini(void* storage);

extern void* nros_cpp_executor_session_handle(void* executor);

extern int nros_cpp_executor_open_over_session(void* session_handle, const char* node_name,
                                               uint32_t domain_id, void* out_storage);

extern int nros_cpp_executor_set_active_groups(void* executor, const char* const* groups, size_t n);
extern int nros_cpp_executor_derive_min_stack_headroom(void* executor, size_t stack_bytes);

extern int nros_cpp_spin_once(void* handle, int32_t timeout_ms);
/* Issue 2967 -- the entry budget, and the wait-paced cadence in microseconds. */
extern int32_t nros_cpp_entry_spin_budget_ms(void* handle);
extern int nros_cpp_executor_set_spin_nominal_wait_paced_us(void* handle, uint64_t us);

/* phase-436 C1 — the wake-source seam's C-ABI surface (W7.a) and this port's
 * park. Same wiring as `zephyr_run_sched_tasks.c`. */
extern void* nros_cpp_executor_wake_handle(void* executor);
extern int nros_cpp_executor_set_park_primitive(void* executor, int8_t (*park)(void*, uint64_t),
                                                void* ctx, uint64_t granularity_us);
extern int8_t nros_platform_wake_park_until_us(void* w, uint64_t deadline_us);
extern uint64_t nros_platform_wake_park_granularity_us(void);

/* issue 0636 option 3 — the sched task spin loop's scheduled gap.
 *
 * ONE implementation, shared with the Rust sched task runners
 * (`nros_platform::board::sched_task`): a second spelling per language is how the
 * sched-task-priority marker drifted, which is most of what this issue was. Pass 0
 * on the first call and keep the returned value; the sleep, when the rule
 * calls for one, happens inside. State is an opaque u64 rather than a struct
 * so there is no hand-mirrored FFI layout to drift (three prior incidents). */
extern uint64_t nros_sched_task_spin_gap_step(uint64_t state, uint64_t iter_start_ns, uint64_t now_ns,
                                        uint32_t spin_period_us);
extern uint64_t nros_platform_clock_ns(void);

/* phase-575 W5 -- the port's sporadic server (freertos_task_glue.c): enforces a
 * `real_time` row's budget on the CALLING task by priority. 1 when the port
 * holds the budget, 0 otherwise (said on the console when one was declared).
 * `level` is the task's level, which its budget events and overrun reports
 * carry; NROS_FREERTOS_BUDGET_NO_LEVEL for a runner without levels. */
#define NROS_FREERTOS_BUDGET_NO_LEVEL 0xFFu
extern int nros_freertos_apply_current_budget(const char* name, const char* sched_task_class,
                                              uint64_t budget_us, uint64_t period_us,
                                              uint32_t level);

/* nros_board_network_wait: weak no-op in <rclc/detail/main.h> (phase-432 W3.1 moved
 * it there from the C++ sibling main.hpp so a pure C entry links); strong
 * override on boards that need an extra poll-wait after network bring-up. On
 * MPS2-AN385 the startup.c already waits 2 s and polls lwIP, so this is
 * usually a no-op. */
/* Declared in nros_board_optional_hook.h as a WEAK reference, and called
 * through NROS_BOARD_CALL_OPTIONAL_HOOK: a plain `extern` here failed the link of
 * any image with no TU including <rclc/detail/main.h> (issue 2761). */

/* RFC-0034 — the sole sanctioned allocation seam (wraps the FreeRTOS heap); a
 * single counter sees all traffic. Direct pvPortMalloc/vPortFree are forbidden
 * (check-no-direct-kernel-alloc). */
extern void* nros_platform_alloc(size_t size);
extern void nros_platform_dealloc(void* ptr);

/* --- Executor storage sizing ---
 *
 * nros_cpp_init / nros_cpp_executor_open_over_session build a `CppContext` in
 * storage the caller supplies, with no size argument. Issue 1568 — the size
 * comes from the LINKED library (`nros_cpp_executor_storage_size`), and the
 * refusal for a caller's block is the library's too
 * (`nros_cpp_executor_storage_check`), because this file is compiled where no
 * nros header is in reach (the cargo lane's `build.rs` glue).
 * It used to `__has_include` the per-build header and fall back to 81,920
 * bytes — "80 KiB of headroom" over a 79,304-byte executor. The executor grew
 * past it: the CMake lane saw the header and was exact (88,480 on mps2-an385), the cargo lane did
 * not and would have been short. One number, from the object that is built in the storage, cannot
 * drift. */
extern size_t nros_cpp_executor_storage_size(void);
extern int nros_cpp_executor_storage_check(const void* storage, size_t bytes);

/* The board's console, used for the loud placement-dim note below. Declared
 * here (no shared header).
 *
 * phase-370 — this was `semihosting_write0` (the ARM helper in
 * `freertos_hooks.c`), which made a file that is otherwise pure FreeRTOS + the
 * nros-cpp FFI depend on one board family's DEBUG TRANSPORT. It linked only
 * because every FreeRTOS board was a Cortex-M under QEMU; the POSIX simulator
 * board is not, and the failure was an undefined reference from this TU naming
 * a symbol nothing in this file is about.
 *
 * Every FreeRTOS board compiles exactly one board TU, so each supplies one
 * STRONG definition — no weak fallback, and no board `#ifdef` here. */
extern void nros_board_freertos_console_write(const char* s);
/* Every task with its priority, once the image is up (freertos_task_glue.c). */
extern void nros_board_freertos_report_task_census(void);

/* phase-436 C1 — install FreeRTOS's park on `executor`, if this build has a
 * wake object to park on.
 *
 * FreeRTOS cannot wait finer than a tick, so this gains no resolution at the
 * usual 1000 Hz. What it changes is what the executor CLAIMS: with no park
 * installed it assumes the millisecond of the `wake_wait_ms` ABI, which is
 * wrong at any coarser `configTICK_RATE_HZ` (issue 1242), and the park rounds
 * a sub-tick request UP to a tick where `wake_wait_ms`'s `pdMS_TO_TICKS` used
 * to truncate it to a non-blocking poll.
 *
 * The ctx is the executor's OWN wake object, deliberately: the backend's
 * listener signals that one. A park on a fresh semaphore would sleep its whole
 * deadline with data already waiting, because `spin_once` drops the transport
 * drain to non-blocking once a port has parked.
 *
 * Silent no-op when no wake object exists; that build keeps the millisecond
 * `wake_wait_ms` path it already had. */
static void freertos_install_park(void* executor, const char* sched_task_name) {
    void* wake = nros_cpp_executor_wake_handle(executor);
    if (wake == NULL) {
        return;
    }
    if (nros_cpp_executor_set_park_primitive(executor, nros_platform_wake_park_until_us, wake,
                                             nros_platform_wake_park_granularity_us()) != 0) {
        nros_board_freertos_console_write("nros: park primitive NOT installed sched_task=`");
        nros_board_freertos_console_write((sched_task_name != NULL) ? sched_task_name : "?");
        nros_board_freertos_console_write("` — falling back to the millisecond wake path\n");
    }
}

/* --- Local sched-task-spec type ---
 *
 * Mirror of nros_native_sched_task_spec_t (rclc/detail/main.h). Layout MUST match: same
 * field order, same types, same ABI (verified by the C++ caller casting
 * NativeSchedTaskSpec* → nros_native_sched_task_spec_t* → this type). Gated by
 * `check-ffi-struct-mirrors`, which compares this declaration to main.h's
 * field by field (the `nros_sched_task_setup_fn_t` typedef being the one legitimate
 * spelling difference). On 32-bit ARM:
 *   offset 0:  name (ptr, 4 B)
 *   offset 4:  groups (ptr, 4 B)
 *   offset 8:  n_groups (size_t, 4 B)
 *   offset 12: [pad 4 B]
 *   offset 16: priority (int64_t, 8 B)
 *   offset 24: stack_bytes (size_t, 4 B)
 *   offset 28: [pad 4 B]
 *   offset 32: spin_period_us (uint64_t, 8 B)
 *   offset 40: setup (fn ptr, 4 B)
 *   offset 44: core_plus1 (uint32_t, 4 B)
 *   offset 48: preempt_threshold (int64_t, 8 B)
 *   offset 56: sched_task_class (ptr, 4 B)
 *   offset 60: [pad 4 B]
 *   offset 64: period_us (uint64_t, 8 B)
 *   offset 72: budget_us (uint64_t, 8 B)
 *   offset 80: deadline_us (uint64_t, 8 B)
 *   offset 88: deadline_policy (ptr, 4 B)
 *   offset 92: [tail pad 4 B]
 *   total: 96 B */
typedef int32_t (*nros_sched_task_setup_fn_t)(void* executor);

typedef struct {
    const char* name;
    const char* const* groups;
    size_t n_groups;
    int64_t priority;
    size_t stack_bytes;
    uint64_t spin_period_us;
    nros_sched_task_setup_fn_t setup;
    /* RFC-0052 W2 — appended (ABI append-only): CPU pin + 1 (0 = unpinned)
     * and the ThreadX preemption threshold (-1 = unset; bake-validated
     * ThreadX-only, so this mirror never consumes it). Keep the offset
     * comment above in sync when appending further. */
    uint32_t core_plus1;
    int64_t preempt_threshold;
    /* phase-296 W5.7 — appended: RTOS-agnostic real-time policy (NULL/0 =
     * unset). Not consumed by this mirror yet (FreeRTOS has no kernel
     * EDF); rides for layout parity. */
    const char* sched_task_class;
    uint64_t period_us;
    uint64_t budget_us;
    uint64_t deadline_us;
    const char* deadline_policy;
} nros_sched_task_spec_t;

/* Issue 1598 — one sched task's memory, owned by the generated entry. Mirror of
 * `nros_sched_task_memory_t` in <rclc/detail/main.h> (this TU is compiled where no
 * nros header is in reach — the cargo lane's `build.rs` glue). Three pointer-
 * sized fields, so the layout cannot drift by padding; the assert pins it.
 *
 *   stack       — the task's stack (`StackType_t[]`), NULL for "none".
 *   stack_bytes — its size in bytes, as the entry declared it (already raised
 *                 to the port's floor by the entry's macro, issue 0667).
 *   tcb         — the task's `StaticTask_t`. */
typedef struct {
    void* stack;
    size_t stack_bytes;
    void* tcb;
} nros_sched_task_memory_t;
_Static_assert(sizeof(nros_sched_task_memory_t) == 3u * sizeof(void*),
               "nros_sched_task_memory_t mirrors <rclc/detail/main.h>: three pointer-sized fields");

/* --- Per-sched task context ---
 *
 * Heap-allocated by the boot task before xTaskCreate; lives for the firmware
 * lifetime (the spawned task never returns). executor_storage is this sched task's
 * block of the CALLER's storage (issue 1568 — a file-scope static in the
 * generated entry, not a heap block), passed to
 * nros_cpp_executor_open_over_session. */
typedef struct {
    void* session_handle;
    uint32_t domain_id;
    const char* const* groups;
    size_t n_groups;
    uint64_t spin_period_us;
    nros_sched_task_setup_fn_t setup;
    void* executor_storage;
    /* issue #144 — chained spawn tail: the sched tasks still to bring up AFTER this
     * one. This task spawns rest[0] (carrying rest[1..]) only after its own
     * setup returns, so no two setups overlap on the shared session. */
    const nros_sched_task_spec_t* rest;
    size_t n_rest;
    /* issue 1568 — the storage for rest[0] (rest[k] is at k * storage_stride),
     * carried down the chain beside the specs it belongs to (Zephyr's shape,
     * issue 1551). */
    unsigned char* rest_storage;
    size_t storage_stride;
    /* issue 1598 — the task memory for rest[0] (rest[k] at rest_task_memory[k]),
     * carried down the chain beside the specs it belongs to; NULL when the
     * caller supplied none (an `_in` / `_ns` entry), which keeps those sched tasks on
     * `xTaskCreate`. */
    const nros_sched_task_memory_t* rest_task_memory;
    /* phase-575 W5 -- the row itself, for its budget. */
    const nros_sched_task_spec_t* spec;
    /* issue 0636 — the sched task's identity and declared priority, so the task can
     * ANNOUNCE what it got (#579). The task already holds the priority from
     * `xTaskCreate`; what was missing was any way to say so. */
    const char* name;
    uint32_t priority;
    /* issue 1250 — the EFFECTIVE stack this task was created with, in bytes
     * (`stack_words * 4`), NOT the sched task spec's declared `stack_bytes`: an
     * unset spec still gets the 256 KiB default below, and a headroom bound
     * derived from `0` would leave the rule off on exactly the sched tasks that
     * declared nothing. `freertos_spawn_next_sched_task` assigns it and
     * `freertos_sched_task` reads it; both arrived in a6aa0f721 and the field
     * itself did not, so every FreeRTOS image — C and C++ alike — failed to
     * compile. */
    size_t stack_bytes;
} nros_freertos_sched_task_ctx_t;

/* RFC-0052 W2/W5.11 — apply and ANNOUNCE the placement dim for one task.
 *
 * `core_plus1` 0 means unpinned and says nothing. Otherwise the outcome is
 * announced LOUDLY either way — a declared `core` is NEVER silently dropped
 * (before W5.11 the uniprocessor branch was a silent `(void)task`). The
 * literals match `nros_tests::output::FREERTOS_CORE_PIN_MARKER` /
 * `_FALLBACK_MARKER` — keep in lockstep.
 *
 * issue 0636 — a FUNCTION, called by the spawn path AND the boot path, because
 * the boot sched task is no longer `sched_tasks[0]`. It is now the LEAST urgent sched task, and
 * in `realtime-cpp`'s bringup that is `low` — the one sched task that declares
 * `core = 0`. With the announcement living only in the spawn path, moving that
 * sched task onto the boot task made the dim vanish from the console, and the
 * `CorePin/freertos/cpp` cell reported it as silently dropped. It was: by this
 * file, not by the kernel.
 *
 * `task` may be NULL for the boot path, which pins the CALLING task — the
 * FreeRTOS affinity API takes NULL to mean exactly that. */
static void freertos_apply_core_pin(TaskHandle_t task, const char* name, uint32_t core_plus1) {
    if (core_plus1 == 0u) {
        return;
    }
    const char* tname = (name != NULL) ? name : "?";
#if defined(configUSE_CORE_AFFINITY) && (configUSE_CORE_AFFINITY == 1)
    vTaskCoreAffinitySet(task, (UBaseType_t)1u << (core_plus1 - 1u));
    nros_board_freertos_console_write("nros: core pin sched_task=`");
    nros_board_freertos_console_write(tname);
    nros_board_freertos_console_write("`\n");
#else
    nros_board_freertos_console_write("nros: core pin FAILED sched_task=`");
    nros_board_freertos_console_write(tname);
    nros_board_freertos_console_write("` — FreeRTOS build lacks configUSE_CORE_AFFINITY "
                                      "(uniprocessor), sched task runs unpinned\n");
    (void)task;
#endif
}

/* Render an unsigned decimal into `buf` and return a pointer to the first
 * digit. This TU has no stdio ON PURPOSE — the console is a semihosting string
 * writer, not a printf — so the sched-task-priority marker below formats its own
 * number instead of pulling newlib's formatting into every FreeRTOS image.
 * `buf` must hold at least 11 bytes (10 digits + NUL). */
static const char* freertos_u32_dec(uint32_t v, char* buf, size_t len) {
    size_t i = len - 1u;
    buf[i] = '\0';
    do {
        buf[--i] = (char)('0' + (char)(v % 10u));
        v /= 10u;
    } while (v != 0u && i > 0u);
    return &buf[i];
}

/* issue 0636 / #579 — adopt the sched task's declared priority on the CALLING task
 * and ANNOUNCE the outcome, for the SPAWN path and the BOOT path alike.
 *
 * Until this existed, FreeRTOS printed no sched-task-priority marker in either
 * language, so #579's rule ("every DECLARING sched task adopts its priority or says
 * why") was enforced on NuttX only and this kernel was silently exempt. That is
 * how the boot task came to adopt no priority at all: spawned sched tasks get theirs
 * from `xTaskCreate`, the boot sched task got nothing, and with nothing printing
 * there was no cell that could notice. The literals match
 * `nros_tests::output::FREERTOS_SCHED_TASK_PRIORITY_MARKER` / `_FAILED_MARKER` and
 * are the same strings the NuttX seam prints — keep all three in lockstep.
 *
 * Re-applying on a spawned task is deliberate and mirrors the NuttX arm: the
 * task already holds this priority from `xTaskCreate`, and the point is that
 * ONE helper both applies and reports, so the two paths cannot drift.
 *
 * A caller passing 0 is treated as "undeclared, keep what was inherited", the
 * same convention the NuttX helper uses. NOTE that unlike SCHED_FIFO, 0 is a
 * LEGAL FreeRTOS priority (the idle band), so a sched task that genuinely declares
 * `priority = 0` is indistinguishable from one that declared nothing. Both
 * arms share the hole; it is recorded rather than given a second convention
 * here, because a per-kernel spelling of "declared" is how these two seams
 * drifted in the first place. */
static int freertos_apply_sched_task_priority(const char* name, uint32_t priority) {
    const char* tname = (name != NULL) ? name : "?";
    if (priority == 0u) {
        return 0; /* undeclared — keep inherited priority */
    }
    char numbuf[12];
    const char* pstr = freertos_u32_dec(priority, numbuf, sizeof(numbuf));
    if (priority >= (uint32_t)configMAX_PRIORITIES) {
        /* Fail-loud (RFC-0052): the sched task DECLARED a priority this build cannot
         * express. vTaskPrioritySet would clamp it silently, which makes a
         * mis-authored table look honored. */
        nros_board_freertos_console_write("nros: sched task priority FAILED sched_task=`");
        nros_board_freertos_console_write(tname);
        nros_board_freertos_console_write("` prio=");
        nros_board_freertos_console_write(pstr);
        nros_board_freertos_console_write(" — exceeds configMAX_PRIORITIES, sched task does NOT "
                                          "hold its declared priority\n");
        return 0;
    }
    vTaskPrioritySet(NULL, (UBaseType_t)priority);
    nros_board_freertos_console_write("nros: sched task priority set sched_task=`");
    nros_board_freertos_console_write(tname);
    nros_board_freertos_console_write("` prio=");
    nros_board_freertos_console_write(pstr);
    nros_board_freertos_console_write("\n");
    return 1;
}

/* issue 0636 — a sched task that never STARTS is the same silent drop as a sched task that
 * never adopts its priority, and the chain hid it: `freertos_sched_task` ignores
 * the downstream spawn's return on purpose (a failed child must not stop this
 * sched task spinning its own work), so an out-of-heap `xTaskCreate` lost a whole
 * sched task without a word. Continuing to spin stays correct; being quiet about it
 * does not. Announced through the same fail-loud channel as the dims. */
static void freertos_announce_spawn_failure(const char* name, const char* why) {
    nros_board_freertos_console_write("nros: sched task spawn FAILED sched_task=`");
    nros_board_freertos_console_write((name != NULL) ? name : "?");
    nros_board_freertos_console_write("` — ");
    nros_board_freertos_console_write(why);
    nros_board_freertos_console_write(", sched task does NOT start\n");
}

/* Forward decl — freertos_sched_task and freertos_spawn_next_sched_task are mutually
 * recursive (each sched task's RTOS task spawns the next sched task via this helper). */
static int freertos_spawn_next_sched_task(void* session_handle, uint8_t domain_id,
                                    const nros_sched_task_spec_t* remaining, size_t n_remaining,
                                    unsigned char* storage, size_t storage_stride,
                                    const nros_sched_task_memory_t* task_memory);

/* freertos_sched_task — body of each non-boot sched task.
 *
 * Opens a borrowed executor over the shared session, gates it to the sched task's
 * callback groups, calls the sched task's setup function, then spins forever at
 * the sched task's declared period. On failure: idles (never deletes itself — the
 * boot task is the session owner and must outlive all borrowed executors). */
static void freertos_sched_task(void* arg) {
    nros_freertos_sched_task_ctx_t* ctx = (nros_freertos_sched_task_ctx_t*)arg;

    /* issue 0636 / #579 — this sched task already holds its declared priority from
     * `xTaskCreate`; re-applying through the shared helper is what makes it
     * SAY so, on the same line the boot sched task uses. */
    (void)freertos_apply_sched_task_priority(ctx->name, ctx->priority);
    /* phase-575 W5 -- the port's server, after the priority it restores. This
     * runner's executor keeps its own cooperative copy too: it carries no
     * per-task context id to hand over. */
    (void)nros_freertos_apply_current_budget(ctx->name, ctx->spec->sched_task_class,
                                             ctx->spec->budget_us, ctx->spec->period_us,
                                             NROS_FREERTOS_BUDGET_NO_LEVEL);

    /* Open a borrowed executor that shares the primary session. The primary
     * executor (boot task) must outlive this task — the startup sequence
     * enforces this (the boot task spins forever). */
    int rc = nros_cpp_executor_open_over_session(ctx->session_handle, "sched_task_node", ctx->domain_id,
                                                 ctx->executor_storage);
    if (rc != 0) {
        /* Cannot open the borrowed executor; idle forever (boot task continues).
         * NOTE (issue #144): the spawn of the next sched task sits AFTER this sched task's
         * setup, so failing here HALTS the chain — ctx->rest (this sched task's
         * downstream sched tasks) will not start. Intentional (a sched task that can't open
         * its executor means a degraded deploy), but it is a fault-isolation
         * change from the pre-#144 loop-spawn where sched tasks came up independently. */
        for (;;) {
            vTaskDelay(pdMS_TO_TICKS(1000u));
        }
    }

    /* Gate this executor to its sched task's callback groups. */
    if (ctx->n_groups > 0 && ctx->groups != NULL) {
        nros_cpp_executor_set_active_groups(ctx->executor_storage, ctx->groups, ctx->n_groups);
    }

    /* phase-436 follow-up — declare a default stack-headroom bound from the
     * stack this sched task's RTOS task was actually created with. The executor cannot
     * derive one itself (`check_stack_headroom`: it never sees `stack_bytes`),
     * but this layer can, because it just spawned the task with that size.
     *
     * BEFORE `setup()` deliberately: an explicit
     * `nros_cpp_executor_set_min_stack_headroom` inside the sched task's setup then
     * overwrites this, so declared beats derived by ordering alone.
     *
     * Spawned sched tasks only. The boot sched task runs on the caller (`app_task_entry`, a
     * 512 KiB stack this layer never sized), so a bound derived from its spec
     * would be measured against the wrong stack. */
    if (nros_cpp_executor_derive_min_stack_headroom(ctx->executor_storage, ctx->stack_bytes) != 0) {
        /* Same fail-loud rule as a spawn failure above: a bound that was never
         * set leaves `stack-headroom-runtime` off, and a monitor that silently
         * fails to arm is indistinguishable from a healthy system. */
        nros_board_freertos_console_write("nros: stack-headroom bound NOT set sched_task=`");
        nros_board_freertos_console_write((ctx->name != NULL) ? ctx->name : "?");
        nros_board_freertos_console_write("` — the rule stays off\n");
    }
    freertos_install_park(ctx->executor_storage, ctx->name);

    /* Run the sched task's node-setup function. */
    if (ctx->setup != NULL) {
        rc = ctx->setup(ctx->executor_storage);
        if (rc != 0) {
            /* Setup failed; close the borrowed executor and idle. As with the
             * open failure above, this HALTS the chain (issue #144): ctx->rest
             * will not start. Intentional — degraded deploy — but a
             * fault-isolation change from the pre-#144 independent loop-spawn. */
            nros_cpp_fini(ctx->executor_storage);
            for (;;) {
                vTaskDelay(pdMS_TO_TICKS(1000u));
            }
        }
    }

    /* issue #144 — this sched task's setup is done, so bringing up the next sched task can
     * no longer race our declares: spawn rest[0] (carrying rest[1..]). A failed
     * DOWNSTREAM spawn must NOT stop this sched task spinning its own work, so ignore
     * the return (freertos_spawn_next_sched_task frees what it allocated on failure). */
    (void)freertos_spawn_next_sched_task(ctx->session_handle, (uint8_t)ctx->domain_id, ctx->rest,
                                   ctx->n_rest, ctx->rest_storage, ctx->storage_stride,
                                   ctx->rest_task_memory);

    /* Spin loop. Pass the sched task period as the spin_once timeout — a BLOCKING
     * read (issue #126 defect B): timeout 0 returns immediately and never drives
     * the zenoh-pico session's TX/handshake from the spin path, so the shared
     * session never connects. `run_components` (`component_spin_loop`) and the
     * Rust `run_sched_tasks_entry` both spin with a real timeout; mirror that. */
    /* Issue 2967 -- the period is the release grid's cadence, declared in
     * microseconds; each park is bounded by the entry budget and ends at the
     * next deadline or an arrival. Passing the period truncated to whole
     * milliseconds made a 33,333 us cadence a 33,000 us grid. */
    (void)nros_cpp_executor_set_spin_nominal_wait_paced_us(ctx->executor_storage,
                                                           ctx->spin_period_us);
    int32_t budget_ms = nros_cpp_entry_spin_budget_ms(ctx->executor_storage);
    /* issue 0636 option 3 — every iteration reaches a scheduling point. The
     * executor's own wait is skipped whenever a wake already fired, so under
     * sustained traffic this loop would otherwise never block, and a task that
     * never blocks never lets a lower-priority sched task run.
     *
     * This REPLACES an unconditional `vTaskDelay(1)`, which was the same
     * guarantee hand-rolled for one kernel: it paid a tick on EVERY iteration,
     * including the ones whose spin already blocked, and the three other
     * kernels running the identical loop had nothing. Same rule, one
     * implementation, and cost only on the path that needs it. */
    uint64_t gap_state = 0;
    for (;;) {
        uint64_t iter_start_ns = nros_platform_clock_ns();
        nros_cpp_spin_once(ctx->executor_storage, budget_ms);
        gap_state = nros_sched_task_spin_gap_step(gap_state, iter_start_ns, nros_platform_clock_ns(),
                                            (uint32_t)ctx->spin_period_us);
    }
}

/* freertos_spawn_next_sched_task — issue #144 chained sched task spawn.
 *
 * Spawns exactly ONE FreeRTOS task for remaining[0], handing it remaining[1..]
 * as its own `rest` so the chain continues once its setup completes. Empty
 * `remaining` (n_remaining == 0) → nothing left, return 0. Serializing spawns
 * behind each setup guarantees no two setup() (entity declare) calls run
 * concurrently on the shared zenoh-pico session — the interest-handshake race
 * that silently closes a losing publisher's write filter.
 *
 * On any alloc/xTaskCreate failure, frees what IT allocated and returns -1. It
 * does NOT touch boot_storage — the caller (boot) owns that. */
static int freertos_spawn_next_sched_task(void* session_handle, uint8_t domain_id,
                                    const nros_sched_task_spec_t* remaining, size_t n_remaining,
                                    unsigned char* storage, size_t storage_stride,
                                    const nros_sched_task_memory_t* task_memory) {
    if (n_remaining == 0u) {
        return 0;
    }
    const nros_sched_task_spec_t* t = &remaining[0];

    /* Issue 1568 — this sched task's executor is the caller's block, never a heap
     * block: the storage is the generated entry's `.bss` static, sized by the
     * build and placed by the linker. */
    void* sched_task_exec = storage;
    memset(sched_task_exec, 0, storage_stride);

    /* Allocate the sched task context (lives for firmware lifetime). */
    nros_freertos_sched_task_ctx_t* ctx =
        (nros_freertos_sched_task_ctx_t*)nros_platform_alloc(sizeof(nros_freertos_sched_task_ctx_t));
    if (ctx == NULL) {
        freertos_announce_spawn_failure(t->name, "sched task context allocation failed");
        return -1;
    }

    ctx->session_handle = session_handle;
    ctx->domain_id = (uint32_t)domain_id;
    ctx->groups = t->groups;
    ctx->n_groups = t->n_groups;
    ctx->spin_period_us = t->spin_period_us;
    ctx->setup = t->setup;
    ctx->executor_storage = sched_task_exec;
    /* Chain tail: this task will spawn remaining[1] after its own setup. */
    ctx->rest = remaining + 1;
    ctx->n_rest = n_remaining - 1u;
    ctx->rest_storage = storage + storage_stride;
    ctx->storage_stride = storage_stride;
    ctx->rest_task_memory = (task_memory != NULL) ? task_memory + 1 : NULL;
    ctx->name = t->name;
    ctx->priority = (uint32_t)((t->priority < 0) ? 0 : t->priority);
    ctx->spec = t;

    /* Stack size: use the sched task spec's stack_bytes if set; else 256 KiB
     * (issue #126 defect A — VERIFIED). A spawned sched task opens a borrowed
     * executor and runs its spin/dispatch; that overflows 64 KiB (HardFault:
     * Prefetch Abort at tskSTACK_FILL_BYTE right after a context switch). At
     * 256 KiB the firmware runs the full run_sched_tasks path with no fault under
     * QEMU mps2-an385. The boot sched task keeps the 512 KiB app_task stack.
     * RFC-0052 W2: `[tasks.*.freertos].stack_bytes` now propagates through
     * emit_cpp (the pre-W2 literal hardcoded 0), so a configured stack is
     * honored; this default covers unset specs. */
    uint32_t stack_words = (t->stack_bytes > 0u) ? (uint32_t)(t->stack_bytes / 4u) : (262144u / 4u);
    /* Issue 1598 — the entry owns this sched task's stack: its size is what the
     * entry DECLARED (the 256 KiB default above moved to the emitter, which
     * states it where it is reserved, and the port's floor was applied there
     * too — issue 0667). The fallback above is only the `_in`/`_ns` road. */
    if (task_memory != NULL) {
        stack_words = (uint32_t)(task_memory->stack_bytes / sizeof(StackType_t));
    }

    /* The EFFECTIVE stack, not the declared one: an unset `stack_bytes` still
     * gets 256 KiB above, and a bound derived from `0` would leave the
     * stack-headroom rule off on exactly the sched tasks that declared nothing and
     * therefore most need a default. The field is otherwise unread — nothing
     * assigned it before this. */
    ctx->stack_bytes = (size_t)stack_words * 4u;

    /* Raw FreeRTOS priority from the sched task spec (the system.toml [tasks.*.freertos]
     * priority is the numeric FreeRTOS value; clamp to configMAX_PRIORITIES-1). */
    UBaseType_t prio = (t->priority > 0)
                           ? (UBaseType_t)(t->priority < (int64_t)(configMAX_PRIORITIES)
                                               ? t->priority
                                               : (int64_t)(configMAX_PRIORITIES - 1u))
                           : (UBaseType_t)1u;

    TaskHandle_t task = NULL;
    if (task_memory != NULL) {
        /* Issue 1598 — the stack and TCB are the entry's statics: no heap_4
         * block, and an image whose stacks do not fit fails at LINK. */
        task = NROS_FREERTOS_TASK_CREATE_STATIC(freertos_sched_task, (t->name != NULL) ? t->name : "nros_sched_task",
                                 stack_words, ctx, prio, (StackType_t*)task_memory->stack,
                                 (StaticTask_t*)task_memory->tcb);
        if (task == NULL) {
            freertos_announce_spawn_failure(t->name, "xTaskCreateStatic refused the entry's "
                                                     "task memory");
            nros_platform_dealloc(ctx);
            return -1;
        }
    } else {
        BaseType_t ret = NROS_FREERTOS_TASK_CREATE(freertos_sched_task, (t->name != NULL) ? t->name : "nros_sched_task",
                                     stack_words, ctx, prio, &task);
        if (ret != pdPASS) {
            freertos_announce_spawn_failure(t->name, "xTaskCreate failed (FreeRTOS heap)");
            nros_platform_dealloc(ctx);
            return -1;
        }
    }
    /* RFC-0052 W2/W5.11 — core pin (core_plus1: 0 = unpinned) is the placement
     * dim. Only SMP builds (configUSE_CORE_AFFINITY) expose the affinity API;
     * a uniprocessor config CANNOT honor a declared pin. Either way the outcome
     * is announced LOUDLY — a declared `core` is NEVER silently dropped
     * (RFC-0052 fail-loud; before W5.11 the uniprocessor branch was a silent
     * `(void)task`). The literals match nros_tests::output::FREERTOS_CORE_PIN_
     * MARKER / _FALLBACK_MARKER — keep in lockstep. */
    freertos_apply_core_pin(task, t->name, t->core_plus1);
    return 0;
}

/* nros_board_freertos_run_sched_tasks — Phase 274.W3 (RFC-0015 Model 1 embedded).
 *
 * Called from FreertosBoard::run_sched_tasks (main.hpp) which is called from the
 * generated nros_app_main. By this point: the FreeRTOS kernel is running, the
 * network is up (startup.c app_task_entry brought up LAN9118 + lwIP + zenoh
 * read task), and we are executing inside the app task.
 *
 * The `sched_tasks` array is laid out identically to nros_native_sched_task_spec_t (the
 * caller casts NativeSchedTaskSpec* → nros_native_sched_task_spec_t* → nros_sched_task_spec_t*;
 * all three structs have the same ABI on 32-bit ARM).
 *
 * `locator`      — zenoh connect endpoint (baked by cmake, e.g. tcp/10.0.2.2:PORT)
 * `domain_id`    — ROS domain ID (compile-time NROS_ENTRY_DOMAIN_ID)
 * `session_name` — primary session / node name; NULL or empty → "node"
 * `sched_tasks`        — sched-task-spec array, highest-priority-first (codegen order)
 * `n_sched_tasks`      — number of sched tasks (>= 1)
 *
 * Returns: this function normally never returns (the boot sched task spins forever).
 * Returns a non-zero error code only if the primary session open or a task
 * creation fails. */
int32_t nros_board_freertos_run_sched_tasks(const char* locator, uint8_t domain_id,
                                      const char* session_name, const nros_sched_task_spec_t* sched_tasks,
                                      size_t n_sched_tasks);
int32_t nros_board_freertos_run_sched_tasks_ns(const char* locator, uint8_t domain_id,
                                         const char* session_name, const char* node_namespace,
                                         const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);
int32_t nros_board_freertos_run_sched_tasks_in(const char* locator, uint8_t domain_id,
                                         const char* session_name, const char* node_namespace,
                                         const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                         void* executor_storage, size_t storage_stride);
int32_t nros_board_freertos_run_sched_tasks_memory_in(const char* locator, uint8_t domain_id,
                                               const char* session_name, const char* node_namespace,
                                               const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                               void* executor_storage, size_t storage_stride,
                                               const nros_sched_task_memory_t* task_memory);

int32_t nros_board_freertos_run_sched_tasks(const char* locator, uint8_t domain_id,
                                      const char* session_name, const nros_sched_task_spec_t* sched_tasks,
                                      size_t n_sched_tasks) {
    /* Issue 1442 — delegates with a NULL namespace, which is "this image
     * declares none" and resolves to the root. Kept as its own symbol because
     * it is the one a pre-1442 generated entry TU calls, and an entry TU
     * outlives the library it was generated against (issue 1050's rule). */
    return nros_board_freertos_run_sched_tasks_ns(locator, domain_id, session_name, NULL, sched_tasks, n_sched_tasks);
}

/*
 * Issue 1442 - the same runner, with the primary session's NAMESPACE.
 *
 * `node_namespace` is the launch-declared namespace the generated entry reads
 * out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or empty
 * means the image declares none, which resolves to the ROOT - never to the
 * empty namespace, which would read as "configured to nothing" to every rung
 * above. `nros_boot_config_namespace()` already returns NULL when
 * `NROS_BOOT_SET_NAMESPACE` is clear, so the empty case only arises from a bake
 * that did not resolve.
 *
 * There is no environment rung on FreeRTOS, so the bake IS the answer here; the
 * locator and the domain stay the board's, baked by cmake. Issue 1434 drew the
 * same line one runner over (`nros_board_rtos_run_components_ns`); this is that
 * change on the sched-task path.
 *
 * What it names is the SESSION. Each sched task's own nodes carry their own
 * `(name, namespace, group)` triples in the spec array (issue 1172) and are
 * untouched.
 */
int32_t nros_board_freertos_run_sched_tasks_ns(const char* locator, uint8_t domain_id,
                                         const char* session_name, const char* node_namespace,
                                         const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks) {
    if (sched_tasks == NULL || n_sched_tasks == 0) {
        return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
    }
    /* Issue 1568 — kept for an entry TU generated before
     * `nros_board_freertos_run_sched_tasks_in` existed. It takes every sched task's storage
     * in ONE heap block up front, at the library's own size, and hands it to
     * the runner — so it fails before any session opens rather than part-way
     * down the spawn chain (issue 1551's lesson), and it can no longer be
     * short. */
    const size_t stride = nros_cpp_executor_storage_size();
    void* storage = nros_platform_alloc(n_sched_tasks * stride);
    if (storage == NULL) {
        nros_board_freertos_console_write(
            "nros: freertos run_sched_tasks: the sched tasks' executor storage does not fit heap_4; "
            "regenerate the entry (nros_board_freertos_run_sched_tasks_in takes it as a static) "
            "or raise NROS_MEMORY_HEAP_BYTES\n");
        return -1; /* NROS_CPP_RET_ERROR */
    }
    int32_t rc = nros_board_freertos_run_sched_tasks_in(locator, domain_id, session_name, node_namespace,
                                                  sched_tasks, n_sched_tasks, storage, stride);
    nros_platform_dealloc(storage);
    return rc;
}

/*
 * Issue 1568 — the runner, over caller-supplied executor storage, and the one a
 * generated sched-task freertos entry calls (`CAbiRunners::takes_executor_storage`).
 * Zephyr's shape (issue 1551), so the three RTOS runners take storage one way.
 *
 * `executor_storage` holds `n_sched_tasks` blocks of `storage_stride` bytes; block 0
 * is the boot sched task's executor and blocks 1.. are the spawned sched tasks', in chain
 * order. The generated entry passes a file-scope static sized from the
 * per-build `NROS_CPP_EXECUTOR_STORAGE_SIZE` and its own sched task count, so the
 * bytes are `.bss` the linker places and `mem-report` names instead of
 * `n_sched_tasks` heap blocks nothing priced. A block the linked library says is too
 * small or misaligned is REFUSED before a byte is written.
 *
 * Ownership stays with the caller: nothing here frees the storage.
 */
int32_t nros_board_freertos_run_sched_tasks_in(const char* locator, uint8_t domain_id,
                                         const char* session_name, const char* node_namespace,
                                         const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                         void* executor_storage, size_t storage_stride) {
    /* Issue 1598 — kept for an entry TU generated before
     * `nros_board_freertos_run_sched_tasks_memory_in` existed: no task memory, so its
     * sched tasks' stacks stay `xTaskCreate` blocks of heap_4. */
    return nros_board_freertos_run_sched_tasks_memory_in(locator, domain_id, session_name, node_namespace,
                                                  sched_tasks, n_sched_tasks, executor_storage, storage_stride,
                                                  NULL);
}

/* The boot sched task's index: the LEAST urgent sched task, i.e. the last of a table the
 * emitter sorts highest-priority-first (issue 0636 — see the long note at the
 * call site). An unsorted table falls back to index 0 and says so. */
static size_t freertos_boot_sched_task_index(const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks) {
    for (size_t i = 1u; i < n_sched_tasks; ++i) {
        if (sched_tasks[i].priority > sched_tasks[i - 1u].priority) {
            /* issue 0636 */
            nros_board_freertos_console_write(
                "nros: sched task table is not sorted highest-priority-first — "
                "boot sched task falls back to index 0\n");
            return 0u;
        }
    }
    return n_sched_tasks - 1u;
}

/*
 * Issue 1598 — the runner, over caller-supplied executor storage AND
 * caller-supplied task memory, and the one a generated sched-task FreeRTOS entry
 * calls (`CAbiRunners::sched_task_memory`).
 *
 * `task_memory` is indexed by SCHED TASK (`task_memory[i]` is `sched_tasks[i]`'s), NULL
 * for "none" — then every sched task is `xTaskCreate`d as before. When given,
 * every SPAWNED sched task must have a stack and a TCB, and the boot sched task (which runs
 * on the caller's task) must have none: the entry and this runner agree on
 * which sched task boots, and a disagreement is REFUSED before the session opens
 * rather than discovered as a sched task with no stack. Each spawned sched task is then
 * `xTaskCreateStatic` over the entry's statics: no heap_4 block, and an image
 * whose stacks do not fit RAM fails at link.
 */
int32_t nros_board_freertos_run_sched_tasks_memory_in(const char* locator, uint8_t domain_id,
                                               const char* session_name, const char* node_namespace,
                                               const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                               void* executor_storage, size_t storage_stride,
                                               const nros_sched_task_memory_t* task_memory) {
    if (sched_tasks == NULL || n_sched_tasks == 0 || executor_storage == NULL) {
        return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
    }
    if (nros_cpp_executor_storage_check(executor_storage, storage_stride) != 0) {
        nros_board_freertos_console_write(
            "nros: freertos run_sched_tasks: executor storage refused — the caller sized it from a "
            "different NROS_CPP_EXECUTOR_STORAGE_SIZE than the linked library\n");
        return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
    }
    unsigned char* storage = (unsigned char*)executor_storage;

    /* --- Choose the boot sched task: the LEAST urgent one (issue 0636) --- */
    /*
     * This was `&sched_tasks[0]`, which the emitter documents as the MOST urgent
     * sched task ("sorted highest-priority-first", rclcpp/detail/main.hpp), and FreeRTOS is a
     * bigger-number-wins kernel. The boot task owns the session and spins
     * forever, so making it outrank the sched tasks it spawned starves them: FreeRTOS
     * runs the highest-priority READY task and a spin loop does not reliably
     * stop being ready. `17666723d` removed this arrangement from the Rust
     * NuttX/Linux arms and left `freertos` on `sched_tasks[0]`; that is this half.
     *
     * The least urgent sched task is the LAST element of a descending table, which
     * also leaves the remaining sched tasks CONTIGUOUS — required here, because the
     * chain-spawn hands each sched task a `rest` SLICE and skipping an interior index
     * would change that protocol. That is why this does not call
     * `nros_platform::boot_sched_task_index` (the Rust NuttX/Linux arms do): same
     * rule, different mechanics forced by the chain.
     *
     * The ordering is CHECKED rather than assumed. A table that is not
     * non-increasing means the emitter's contract changed, and the failure that
     * would otherwise follow is silent starvation on one platform seconds after
     * boot — the thing issue 0636 spent its history chasing. Fall back to
     * index 0, the behaviour before this change, and say so.
     *
     * Issue 1598 — chosen BEFORE the session opens now, because the entry's
     * task memory is checked against it.
     */
    const size_t boot_idx = freertos_boot_sched_task_index(sched_tasks, n_sched_tasks);
    if (task_memory != NULL) {
        for (size_t i = 0u; i < n_sched_tasks; ++i) {
            const nros_sched_task_memory_t* m = &task_memory[i];
            const int has = (m->stack != NULL) && (m->tcb != NULL);
            if (i == boot_idx) {
                if (m->stack != NULL || m->tcb != NULL) {
                    nros_board_freertos_console_write(
                        "nros: freertos run_sched_tasks: the entry gave the BOOT sched task a task stack "
                        "(it runs on the caller's task) — the entry and this runner disagree "
                        "about which sched task boots; refused\n");
                    return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
                }
                continue;
            }
            if (!has || m->stack_bytes < (size_t)configMINIMAL_STACK_SIZE * sizeof(StackType_t)) {
                freertos_announce_spawn_failure(
                    sched_tasks[i].name, "the entry's task memory is missing or below "
                                   "configMINIMAL_STACK_SIZE; refused before the session opens");
                return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
            }
        }
    }

    /* Belt-and-suspenders network wait (startup.c already brought the network
     * up; this calls the weak no-op on MPS2-AN385 or a board's strong override). */
    NROS_BOARD_CALL_OPTIONAL_HOOK(nros_board_network_wait);

    /* --- Open the primary (owning) executor on the boot task --- */
    const char* sn = (session_name != NULL && session_name[0] != '\0') ? session_name : "node";
    /* Issue 1442 — NULL and empty are one case: the image declares no
     * namespace, so the next rung down answers (the root). Same test the
     * session name gets one line up. */
    const char* ns = (node_namespace != NULL && node_namespace[0] != '\0') ? node_namespace : NULL;

    /* Block 0 of the caller's storage is the boot sched task's executor. */
    void* boot_storage = storage;
    memset(boot_storage, 0, storage_stride);

    int rc = nros_cpp_init(locator, domain_id, sn, ns, boot_storage);
    if (rc != 0) {
        return (int32_t)rc;
    }

    /* Retrieve the session handle so non-boot sched tasks can borrow it. The handle
     * remains valid as long as boot_storage lives (it lives forever — the boot
     * spin loop never returns). */
    void* session_handle = nros_cpp_executor_session_handle(boot_storage);

    /* --- Run boot sched task (sched_tasks[0]) setup on THIS task FIRST --- */
    /* issue #144 — boot setup runs BEFORE any sched task spawn (previously this
     * spawned ALL of sched_tasks[1..] BEFORE boot setup, so it had the boot↔sched task
     * race too). Entity declares carry an interest handshake; concurrent
     * declares from two threads race it, and the losing publisher's write
     * filter stays closed (every put silently dropped). Running boot's
     * declares first, then CHAINING the remaining spawns (boot spawns sched_tasks[1]
     * only; each sched task spawns the next after its own setup returns), makes setup
     * order total (boot, t1, t2, …) so no two declares overlap. Spins still
     * overlap the next sched task's setup, which is SAFE — a spin exchanges
     * keepalives/data, not declares. */

    /* The boot sched task was chosen above, before the session opened (issue 1598). */
    const nros_sched_task_spec_t* boot = &sched_tasks[boot_idx];
    /* Everything except `boot`; both arrangements leave a contiguous run. */
    const nros_sched_task_spec_t* rest_first = (boot_idx == 0u) ? &sched_tasks[1] : &sched_tasks[0];
    const size_t n_rest = n_sched_tasks - 1u;

    /* issue 0636 — announce the boot sched task's placement dim too.
     *
     * The boot sched task is now the LEAST urgent sched task rather than `sched_tasks[0]`, and in
     * `realtime-cpp`'s bringup that is `low`, the one sched task declaring `core = 0`.
     * The spawn path announces the dim for the sched tasks it creates; the boot sched task
     * is created by nobody, so without this the declared pin disappears from
     * the console and RFC-0052's fail-loud rule is broken by this file. NULL
     * task = pin the CALLING task, which is what the boot sched task runs on. */
    freertos_apply_core_pin(NULL, boot->name, boot->core_plus1);

    /* No derived stack-headroom bound for the boot sched task here, unlike Zephyr.
     * It runs on the caller (`app_task_entry`), and FreeRTOS offers no way to ask a
     * task how large its stack IS — `uxTaskGetStackHighWaterMark` reports what
     * is left, not what it was taken against, which is the same asymmetry
     * `check_stack_headroom` cites for why the bound must be declared. Zephyr
     * can answer (CONFIG_MAIN_STACK_SIZE) and so derives there; hardcoding
     * startup.c's 512 KiB here would be a second copy of a number that file
     * owns. A boot sched task that wants the rule declares it in `setup()`. */

    /* Gate the boot executor to its sched task's callback groups. */
    if (boot->n_groups > 0 && boot->groups != NULL) {
        nros_cpp_executor_set_active_groups(boot_storage, boot->groups, boot->n_groups);
    }
    freertos_install_park(boot_storage, boot->name);

    /* Boot sched task node setup. */
    if (boot->setup != NULL) {
        rc = boot->setup(boot_storage);
        if (rc != 0) {
            nros_cpp_fini(boot_storage);
            return (int32_t)rc;
        }
    }

    /* issue 0636 — the boot sched task adopts its OWN declared priority, and does it
     * BEFORE the spawn below. Two separate defects meet here:
     *
     *   1. It adopted nothing at all. `nros_freertos_set_current_task_priority`
     *      was called only from the Rust arm, so a C or C++ boot sched task kept
     *      whatever priority `app_task_entry` was created at and its declared
     *      `[tasks.*.freertos] priority` did not hold for the sched task the boot
     *      task actually runs.
     *   2. The ORDER. `boot` is the LEAST urgent sched task, so every sched task spawned
     *      below outranks it; FreeRTOS is preemptive, so the first
     *      `xTaskCreate` takes the CPU away at once and anything sitting after
     *      it runs only once that task first blocks. That is exactly how the
     *      NuttX arm lost this marker (8 pass / 4 fail over 12 runs) — the sched task
     *      was configured correctly and could not say so.
     *
     * Nothing here needs the children to exist and no other sched task exists
     * yet to be starved by a self-demotion, so this runs while the boot task
     * still owns the CPU. #144 is untouched: boot's DECLARES already ran. */
    (void)freertos_apply_sched_task_priority(boot->name,
                                       (uint32_t)((boot->priority < 0) ? 0 : boot->priority));

    /* --- Kick off the chained spawn (sched_tasks[1] carrying sched_tasks[2..]) --- */
    /* A boot-side spawn failure is fatal: tear down boot_storage (which the
     * helper never touches) and return error. Downstream sched tasks handle
     * their own spawn failures by logging + continuing to spin. */
    /* The task memory runs parallel to `sched_tasks`, so `rest_first`'s is at the
     * same offset (issue 1598). */
    const nros_sched_task_memory_t* rest_mem =
        (task_memory != NULL) ? task_memory + (size_t)(rest_first - sched_tasks) : NULL;
    int src = freertos_spawn_next_sched_task(session_handle, domain_id, rest_first, n_rest,
                                       storage + storage_stride, storage_stride, rest_mem);
    if (src != 0) {
        nros_cpp_fini(boot_storage);
        return -1;
    }

    /* Boot sched task spin loop — runs forever on embedded firmware. Blocking-read
     * spin_once (period as timeout) so the boot session's zenoh handshake is
     * driven from the spin path (issue #126 defect B); timeout 0 did not
     * connect. Mirrors run_components / the Rust run_sched_tasks_entry. */
    /* Issue 2967 -- the period is the release grid's cadence, declared in
     * microseconds; each park is bounded by the entry budget and ends at the
     * next deadline or an arrival. Passing the period truncated to whole
     * milliseconds made a 33,333 us cadence a 33,000 us grid. */
    (void)nros_cpp_executor_set_spin_nominal_wait_paced_us(boot_storage, boot->spin_period_us);
    int32_t budget_ms = nros_cpp_entry_spin_budget_ms(boot_storage);
    /* issue 0636 option 3 — every iteration reaches a scheduling point. The
     * executor's own wait is skipped whenever a wake already fired, so under
     * sustained traffic this loop would otherwise never block, and a task that
     * never blocks never lets a lower-priority sched task run.
     *
     * This REPLACES an unconditional `vTaskDelay(1)`, which was the same
     * guarantee hand-rolled for one kernel: it paid a tick on EVERY iteration,
     * including the ones whose spin already blocked, and the three other
     * kernels running the identical loop had nothing. Same rule, one
     * implementation, and cost only on the path that needs it. */
    uint64_t gap_state = 0;
    for (;;) {
        uint64_t iter_start_ns = nros_platform_clock_ns();
        nros_cpp_spin_once(boot_storage, budget_ms);
        gap_state = nros_sched_task_spin_gap_step(gap_state, iter_start_ns, nros_platform_clock_ns(),
                                            (uint32_t)boot->spin_period_us);
    }

    /* Unreachable — satisfies the compiler. */
    nros_cpp_fini(boot_storage);
    return 0;
}

/* ------------------------------------------------------------------------- */
/* phase-509 P10 (RFC-0108 "As built in P9b") -- the LEVELS runner.          */
/* ------------------------------------------------------------------------- */

/* One sched task's executor backing, owned by the generated entry. Mirror of
 * `nros_sched_task_backing_t` in <rclc/detail/main.h>. */
typedef struct {
    void* backing;
    size_t bytes;
} nros_sched_task_backing_t;
_Static_assert(sizeof(nros_sched_task_backing_t) == 2u * sizeof(void*),
               "nros_sched_task_backing_t mirrors <rclc/detail/main.h>: two pointer-sized fields");

/* The level scheduler and the executor's lock seam (nros-cpp). */
extern int32_t nros_cpp_sched_task_level(const int64_t* first_priority, size_t stride, size_t n,
                                   size_t index, _Bool smaller_is_urgent);
extern size_t nros_cpp_scheduler_backing_size(uint8_t n_levels);
extern void* nros_cpp_scheduler_open(uint8_t core, uint8_t n_levels, void* owner, void* backing,
                                     size_t bytes);
extern int nros_cpp_level_adopt(void* scheduler, uint8_t level, void* executor, size_t stack_bytes,
                                const char* name);
extern int nros_cpp_level_open(void* scheduler, uint8_t level, const char* name,
                               size_t stack_bytes);
extern int nros_cpp_level_spin_once(void* scheduler, uint8_t level, int32_t timeout_ms);
extern void* nros_cpp_scheduler_owner(void* scheduler);
extern int nros_cpp_init_levels(const char* locator, uint8_t domain_id, const char* node_name,
                                const char* namespace_, void* storage, void* backing,
                                size_t backing_bytes);
extern int nros_cpp_executor_set_lock(void* executor, int8_t (*lock)(void*),
                                      int8_t (*unlock)(void*), void* ctx);
extern int nros_cpp_executor_set_thread_id(void* executor, uintptr_t (*thread_id)(void));
/* The port's recursive mutex: a FreeRTOS recursive mutex
 * (`xSemaphoreCreateRecursiveMutex`), which inherits priority. One pointer. */
extern int8_t nros_platform_mutex_rec_init(void* m);
extern int8_t nros_platform_mutex_rec_lock(void* m);
extern int8_t nros_platform_mutex_rec_unlock(void* m);

/* The core's executor lock, one per image (the port's handle is one pointer). */
static void* freertos_exec_mutex[1];

/* The executor's thread identity: the running task's handle. */
static uintptr_t freertos_thread_id(void) {
    return (uintptr_t)xTaskGetCurrentTaskHandle();
}

/* The runner's table, which the levels are counted over. */
static const nros_sched_task_spec_t* freertos_level_sched_tasks;
static size_t freertos_level_n_sched_tasks;

/* The level of sched task `t`: its urgency order among the rows, FreeRTOS's
 * bigger-is-urgent (the rule `NROS_ENTRY_LEVEL_OF_<node>` is generated by). */
static uint8_t freertos_sched_task_level(const nros_sched_task_spec_t* t) {
    if (freertos_level_sched_tasks == NULL || t < freertos_level_sched_tasks ||
        t >= freertos_level_sched_tasks + freertos_level_n_sched_tasks) {
        return 0u;
    }
    int32_t l =
        nros_cpp_sched_task_level(&freertos_level_sched_tasks[0].priority, sizeof(nros_sched_task_spec_t),
                            freertos_level_n_sched_tasks, (size_t)(t - freertos_level_sched_tasks), 0);
    return (l < 0) ? 0u : (uint8_t)l;
}

/* Fail the boot: a level that did not open or whose setup failed stops the
 * image, as on Zephyr (k_panic). Parking instead halted the spawn chain and
 * left the image half up with nothing to say so. The caller has printed the
 * level and its code. Never returns. */
static void freertos_fail_boot(const char* name, const char* what, int rc) {
    char numbuf[12];
    nros_board_freertos_console_write("nros: level `");
    nros_board_freertos_console_write((name != NULL) ? name : "?");
    nros_board_freertos_console_write("` ");
    nros_board_freertos_console_write(what);
    nros_board_freertos_console_write(" (rc=");
    if (rc < 0) {
        nros_board_freertos_console_write("-");
        rc = -rc;
    }
    nros_board_freertos_console_write(freertos_u32_dec((uint32_t)rc, numbuf, sizeof(numbuf)));
    nros_board_freertos_console_write("): failing the boot\n");
    taskDISABLE_INTERRUPTS();
    for (;;) {
    }
}

/* One spawned level's worker. Lives for the firmware lifetime. */
typedef struct {
    void* scheduler;
    uint8_t level;
    const char* name;
    uint32_t priority;
    size_t stack_bytes;
    uint64_t spin_period_us;
    const char* const* groups;
    size_t n_groups;
    nros_sched_task_setup_fn_t setup;
    const nros_sched_task_spec_t* rest;
    size_t n_rest;
    const nros_sched_task_memory_t* rest_task_memory;
    /* phase-575 W5 -- the row itself, for the level's scheduling policy. */
    const nros_sched_task_spec_t* spec;
} nros_freertos_level_ctx_t;

extern int nros_cpp_level_set_sched_policy(void* scheduler, const char* class_, uint64_t period_us,
                                           uint64_t budget_us, uint64_t deadline_us,
                                           const char* deadline_policy,
                                           uint8_t kernel_enforces_budget, uint8_t* out_sc_id);

/* phase-575 W5 -- lower a level's row onto its own scheduling context, the
 * NuttX runner's `nuttx_level_sched_policy`: its budget (handed to the port
 * when `port` says the port holds it, so the executor does not enforce a
 * second copy) and its deadline with the policy a miss runs. Before the
 * level's setup, so what the setup registers binds to the level's context. */
static uint8_t freertos_level_sched_policy(void* scheduler, const nros_sched_task_spec_t* t,
                                           int port) {
    uint8_t sc = 0;
    int rc = nros_cpp_level_set_sched_policy(scheduler, t->sched_task_class, t->period_us,
                                             t->budget_us, t->deadline_us, t->deadline_policy,
                                             (uint8_t)(port ? 1 : 0), &sc);
    if (rc != 0) {
        char nb[12];
        nros_board_freertos_console_write("nros: level `");
        nros_board_freertos_console_write((t->name != NULL) ? t->name : "?");
        nros_board_freertos_console_write("` sched context not created (rc=-");
        nros_board_freertos_console_write(freertos_u32_dec((uint32_t)(-rc), nb, sizeof(nb)));
        nros_board_freertos_console_write("): it runs on the default\n");
        return 0;
    }
    if (sc != 0u && t->budget_us != 0u && t->period_us != 0u) {
        /* One write: the port's budget poll runs above this task and prints
         * its own lines, which a line written in pieces would get spliced
         * into. */
        char line[128];
        size_t n = 0;
        char nb[12];
        const char* parts[] = {"nros: level budget sched_task=`",
                               (t->name != NULL) ? t->name : "?",
                               "` ",
                               freertos_u32_dec((uint32_t)t->budget_us, nb, sizeof(nb)),
                               NULL,
                               NULL,
                               NULL};
        char pb[12];
        parts[4] = "us/";
        parts[5] = freertos_u32_dec((uint32_t)t->period_us, pb, sizeof(pb));
        parts[6] = port ? "us enforced by the PORT\n" : "us enforced by the EXECUTOR\n";
        for (size_t k = 0; k < sizeof(parts) / sizeof(parts[0]); ++k) {
            for (const char* c = parts[k]; *c != '\0' && n + 1u < sizeof(line); ++c) {
                line[n++] = *c;
            }
        }
        line[n] = '\0';
        nros_board_freertos_console_write(line);
    }
    return sc;
}

static int freertos_spawn_next_level(void* scheduler, const nros_sched_task_spec_t* remaining,
                                     size_t n_remaining,
                                     const nros_sched_task_memory_t* task_memory);

/* freertos_level_task -- a WORKER over the core's one executor (the boot
 * level's): open the level, run its setup on the owner, spawn the next level
 * (issue #144: setups never overlap), then loop on `nros_cpp_level_spin_once`. */
static void freertos_level_task(void* arg) {
    nros_freertos_level_ctx_t* ctx = (nros_freertos_level_ctx_t*)arg;
    (void)freertos_apply_sched_task_priority(ctx->name, ctx->priority);
    /* phase-575 W5 -- after the priority, which the server restores on refill. */
    int port_budget = nros_freertos_apply_current_budget(
        ctx->name, ctx->spec->sched_task_class, ctx->spec->budget_us, ctx->spec->period_us,
        (uint32_t)ctx->level);

    int rc = nros_cpp_level_open(ctx->scheduler, ctx->level, ctx->name, ctx->stack_bytes);
    void* owner = nros_cpp_scheduler_owner(ctx->scheduler);
    if (rc != 0 || owner == NULL) {
        freertos_fail_boot(ctx->name, "did not open", rc);
    }
    (void)freertos_level_sched_policy(ctx->scheduler, ctx->spec, port_budget);
    /* Gate this level's registrations to its sched task's callback groups (the
     * gate applies at registration, so each level sets it before its setup). */
    if (ctx->n_groups > 0 && ctx->groups != NULL) {
        nros_cpp_executor_set_active_groups(owner, ctx->groups, ctx->n_groups);
    }
    if (ctx->setup != NULL) {
        rc = ctx->setup(owner);
        if (rc != 0) {
            freertos_fail_boot(ctx->name, "setup failed", rc);
        }
    }
    (void)freertos_spawn_next_level(ctx->scheduler, ctx->rest, ctx->n_rest, ctx->rest_task_memory);

    /* Issue 2967 -- a level's pass keeps no release grid: its park ends at
     * its band's next deadline or an arrival, bounded by the entry budget
     * (Linux's shape), not by the period truncated to milliseconds. */
    int32_t budget_ms = nros_cpp_entry_spin_budget_ms(owner);
    uint64_t gap_state = 0;
    for (;;) {
        uint64_t iter_start_ns = nros_platform_clock_ns();
        nros_cpp_level_spin_once(ctx->scheduler, ctx->level, budget_ms);
        gap_state = nros_sched_task_spin_gap_step(gap_state, iter_start_ns, nros_platform_clock_ns(),
                                            (uint32_t)ctx->spin_period_us);
    }
}

/* Spawn ONE level task for remaining[0], carrying remaining[1..]. A failure
 * to spawn fails the boot: a level that never starts is a half-up image. */
static int freertos_spawn_next_level(void* scheduler, const nros_sched_task_spec_t* remaining,
                                     size_t n_remaining,
                                     const nros_sched_task_memory_t* task_memory) {
    if (n_remaining == 0u) {
        /* The chain's end: every level is up, so the image's task set is
         * complete. Print it for the priority plan (`task census`). */
        nros_board_freertos_report_task_census();
        return 0;
    }
    const nros_sched_task_spec_t* t = &remaining[0];
    nros_freertos_level_ctx_t* ctx =
        (nros_freertos_level_ctx_t*)nros_platform_alloc(sizeof(nros_freertos_level_ctx_t));
    if (ctx == NULL) {
        freertos_fail_boot(t->name, "has no context (heap_4)", -1);
    }
    uint32_t stack_words = (t->stack_bytes > 0u) ? (uint32_t)(t->stack_bytes / 4u) : (262144u / 4u);
    if (task_memory != NULL) {
        stack_words = (uint32_t)(task_memory->stack_bytes / sizeof(StackType_t));
    }
    ctx->scheduler = scheduler;
    ctx->level = freertos_sched_task_level(t);
    ctx->name = t->name;
    ctx->priority = (uint32_t)((t->priority < 0) ? 0 : t->priority);
    ctx->stack_bytes = (size_t)stack_words * sizeof(StackType_t);
    ctx->spin_period_us = t->spin_period_us;
    ctx->groups = t->groups;
    ctx->n_groups = t->n_groups;
    ctx->setup = t->setup;
    ctx->rest = remaining + 1;
    ctx->n_rest = n_remaining - 1u;
    ctx->rest_task_memory = (task_memory != NULL) ? task_memory + 1 : NULL;
    ctx->spec = t;

    UBaseType_t prio = (t->priority > 0)
                           ? (UBaseType_t)(t->priority < (int64_t)(configMAX_PRIORITIES)
                                               ? t->priority
                                               : (int64_t)(configMAX_PRIORITIES - 1u))
                           : (UBaseType_t)1u;
    TaskHandle_t task = NULL;
    if (task_memory != NULL) {
        task = NROS_FREERTOS_TASK_CREATE_STATIC(freertos_level_task, (t->name != NULL) ? t->name : "nros_level",
                                 stack_words, ctx, prio, (StackType_t*)task_memory->stack,
                                 (StaticTask_t*)task_memory->tcb);
    } else if (NROS_FREERTOS_TASK_CREATE(freertos_level_task, (t->name != NULL) ? t->name : "nros_level",
                           stack_words, ctx, prio, &task) != pdPASS) {
        task = NULL;
    }
    if (task == NULL) {
        freertos_fail_boot(t->name, "was not spawned", -1);
    }
    freertos_apply_core_pin(task, t->name, t->core_plus1);
    return 0;
}

int32_t nros_board_freertos_run_levels_in(const char* locator, uint8_t domain_id,
                                          const char* session_name, const char* node_namespace,
                                          const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                          void* executor_storage, size_t storage_stride,
                                          const nros_sched_task_backing_t* backings,
                                          const nros_sched_task_memory_t* task_memory,
                                          void* scheduler_backing, size_t scheduler_bytes);

/*
 * phase-509 P10 (RFC-0108) -- the runner a generated sched-task FreeRTOS entry
 * calls (`CAbiRunners::run_levels`): each row of `sched_tasks` is one LEVEL (a
 * derived level, or an authored sched task, which is one band), over ONE executor
 * (block 0 of `executor_storage`, the boot level's) and one scheduler in the
 * entry's `scheduler_backing`. The boot level is the LEAST urgent (the last
 * row, issue 0636) and runs on the caller's task; every other level is a
 * worker task over the same executor, created on `task_memory[i]` (its derived
 * stack, `NROS_LEVEL_STACK_BYTES`). The executor carries the port's recursive
 * priority-inheriting mutex and the running task's handle as its thread id, so
 * each pass releases it around its callbacks and its park: the levels preempt
 * each other on one executor. A level that does not open, whose setup fails,
 * or that cannot be spawned fails the boot.
 */
int32_t nros_board_freertos_run_levels_in(const char* locator, uint8_t domain_id,
                                          const char* session_name, const char* node_namespace,
                                          const nros_sched_task_spec_t* sched_tasks, size_t n_sched_tasks,
                                          void* executor_storage, size_t storage_stride,
                                          const nros_sched_task_backing_t* backings,
                                          const nros_sched_task_memory_t* task_memory,
                                          void* scheduler_backing, size_t scheduler_bytes) {
    if (sched_tasks == NULL || n_sched_tasks == 0 || n_sched_tasks > 32u || executor_storage == NULL ||
        scheduler_backing == NULL) {
        return -3; /* NROS_CPP_RET_INVALID_ARGUMENT */
    }
    if (nros_cpp_executor_storage_check(executor_storage, storage_stride) != 0) {
        nros_board_freertos_console_write(
            "nros: freertos run_levels: executor storage refused — the caller sized it from a "
            "different NROS_CPP_EXECUTOR_STORAGE_SIZE than the linked library\n");
        return -3;
    }
    const size_t boot_idx = freertos_boot_sched_task_index(sched_tasks, n_sched_tasks);
    if (boot_idx != n_sched_tasks - 1u) {
        /* The chain below hands each level a contiguous `rest` slice ending
         * before the boot row; an unsorted table cannot be placed. */
        nros_board_freertos_console_write(
            "nros: freertos run_levels: the level table is not sorted; refused\n");
        return -3;
    }
    if (task_memory != NULL) {
        for (size_t i = 0u; i < n_sched_tasks; ++i) {
            const nros_sched_task_memory_t* m = &task_memory[i];
            if (i == boot_idx) {
                if (m->stack != NULL || m->tcb != NULL) {
                    nros_board_freertos_console_write(
                        "nros: freertos run_levels: the entry gave the BOOT level a task stack "
                        "(it runs on the caller's task); refused\n");
                    return -3;
                }
                continue;
            }
            if (m->stack == NULL || m->tcb == NULL ||
                m->stack_bytes < (size_t)configMINIMAL_STACK_SIZE * sizeof(StackType_t)) {
                freertos_announce_spawn_failure(
                    sched_tasks[i].name, "the entry's task memory is missing or below "
                                   "configMINIMAL_STACK_SIZE; refused before the session opens");
                return -3;
            }
        }
    }

    NROS_BOARD_CALL_OPTIONAL_HOOK(nros_board_network_wait);

    const char* sn = (session_name != NULL && session_name[0] != '\0') ? session_name : "node";
    const char* ns = (node_namespace != NULL && node_namespace[0] != '\0') ? node_namespace : NULL;
    void* boot_storage = executor_storage;
    memset(boot_storage, 0, storage_stride);

    /* The core's ONE executor: carved from the entry's levels backing when the
     * build sizes its levels, else the context's inline whole-image backing. */
    int rc = (backings != NULL)
                 ? nros_cpp_init_levels(locator, domain_id, sn, ns, boot_storage,
                                        backings[0].backing, backings[0].bytes)
                 : nros_cpp_init(locator, domain_id, sn, ns, boot_storage);
    if (rc != 0) {
        return (int32_t)rc;
    }
    /* The executor's lock, before any second task can reach it. One level
     * needs none. */
    if (n_sched_tasks > 1u) {
        if (nros_platform_mutex_rec_init(freertos_exec_mutex) != 0 ||
            nros_cpp_executor_set_lock(boot_storage, nros_platform_mutex_rec_lock,
                                       nros_platform_mutex_rec_unlock, freertos_exec_mutex) != 0 ||
            nros_cpp_executor_set_thread_id(boot_storage, freertos_thread_id) != 0) {
            nros_board_freertos_console_write(
                "nros: freertos run_levels: the executor lock was not installed; refused\n");
            nros_cpp_fini(boot_storage);
            return -1;
        }
    }
    freertos_level_sched_tasks = sched_tasks;
    freertos_level_n_sched_tasks = n_sched_tasks;
    void* scheduler = nros_cpp_scheduler_open(0u, (uint8_t)n_sched_tasks, boot_storage,
                                              scheduler_backing, scheduler_bytes);
    if (scheduler == NULL) {
        nros_board_freertos_console_write(
            "nros: freertos run_levels: the scheduler did not open; refused\n");
        nros_cpp_fini(boot_storage);
        return -3;
    }
    {
        char nb[12];
        char bb[12];
        nros_board_freertos_console_write("nros: scheduler core=0 levels=");
        nros_board_freertos_console_write(freertos_u32_dec((uint32_t)n_sched_tasks, nb, sizeof(nb)));
        nros_board_freertos_console_write(" backing=");
        nros_board_freertos_console_write(
            freertos_u32_dec((uint32_t)scheduler_bytes, bb, sizeof(bb)));
        nros_board_freertos_console_write("\n");
    }

    const nros_sched_task_spec_t* boot = &sched_tasks[boot_idx];
    freertos_apply_core_pin(NULL, boot->name, boot->core_plus1);
    if (boot->n_groups > 0 && boot->groups != NULL) {
        nros_cpp_executor_set_active_groups(boot_storage, boot->groups, boot->n_groups);
    }
    /* The boot level runs on the caller's task (`app_task_entry`), whose size this
     * layer never set: seated with no stack, as on the host. */
    if (nros_cpp_level_adopt(scheduler, freertos_sched_task_level(boot), boot_storage, 0u, boot->name) !=
        0) {
        freertos_fail_boot(boot->name, "was not seated", -1);
    }
    freertos_install_park(boot_storage, boot->name);
    /* phase-575 W5 -- the boot level's context before its setup. Issue 2018:
     * the boot level owns the session and drives the transport, so the port's
     * server never throttles it (a throttled owner stalls every level's I/O);
     * its budget, if any, is the executor's, gating its callbacks only. That
     * is the Linux runner's rule. */
    (void)freertos_level_sched_policy(scheduler, boot, 0);
    if (boot->setup != NULL) {
        rc = boot->setup(boot_storage);
        if (rc != 0) {
            freertos_fail_boot(boot->name, "setup failed", rc);
        }
    }
    /* issue 0636 -- the boot level adopts its own priority BEFORE the spawn,
     * while it still owns the CPU. */
    (void)freertos_apply_sched_task_priority(boot->name,
                                       (uint32_t)((boot->priority < 0) ? 0 : boot->priority));

    (void)freertos_spawn_next_level(scheduler, &sched_tasks[0], n_sched_tasks - 1u, task_memory);
    {
        char nb[12];
        nros_board_freertos_console_write("nros: multi-level run — ");
        nros_board_freertos_console_write(freertos_u32_dec((uint32_t)n_sched_tasks, nb, sizeof(nb)));
        nros_board_freertos_console_write(" level(s) over one executor\n");
        /* issue 2017: a level image wants slicing OFF. */
        nros_board_freertos_console_write(nros_freertos_kernel_time_slicing()
                                              ? "nros: kernel time slicing ON\n"
                                              : "nros: kernel time slicing OFF\n");
    }

    /* Issue 2967 -- the period is the release grid's cadence, declared in
     * microseconds; each park is bounded by the entry budget and ends at the
     * next deadline or an arrival. Passing the period truncated to whole
     * milliseconds made a 33,333 us cadence a 33,000 us grid. */
    (void)nros_cpp_executor_set_spin_nominal_wait_paced_us(boot_storage, boot->spin_period_us);
    int32_t budget_ms = nros_cpp_entry_spin_budget_ms(boot_storage);
    uint64_t gap_state = 0;
    for (;;) {
        uint64_t iter_start_ns = nros_platform_clock_ns();
        nros_cpp_spin_once(boot_storage, budget_ms);
        gap_state = nros_sched_task_spin_gap_step(gap_state, iter_start_ns, nros_platform_clock_ns(),
                                            (uint32_t)boot->spin_period_us);
    }

    nros_cpp_fini(boot_storage);
    return 0;
}
