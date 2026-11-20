/**
 * @file main.h
 * @ingroup grp_node
 * @brief `<rclc/detail/main.h>` Entry-pkg header (C variant).
 *
 * Symmetric to `<rclcpp/detail/main.hpp>`: the cmake fn `nano_ros_entry(LAUNCH
 * "<bringup>:<file>.launch.xml")` drives per-Entry-pkg codegen via
 * `nros dev codegen entry --lang c`, then appends the generated TU to the
 * executable target's sources.
 *
 * This header provides:
 *
 *   1. `NROS_MAIN_C(<board_id>, "<bringup>:<file>.launch.xml")` —
 *      empty-expansion macro the user's TU may carry as a doc / IDE
 *      hint. Declarative only; cmake fn drives codegen.
 *
 *   2. the typed C Entry lifecycle the generated TU calls —
 *      `nros_board_rtos_run_components` and the per-RTOS
 *      `nros_board_<rtos>_run_sched_tasks` (an earlier change retired the
 *      ~~`nros_board_native_run(nros_node_register_fn entry)`~~ adapter).
 *
 * Entry pkgs stay `native`-only at the cmake surface
 * for v1.
 */

#ifndef NROS_MAIN_H
#define NROS_MAIN_H

#include "rclc/detail/node_pkg.h"
#include "rclc/visibility_control.h"

/* The compile-time connect configuration, one ladder, in the
 * header that DECLARES the entry points whose contract names it.
 *
 * `nros_board_rtos_run_components` and every `nros_board_<rtos>_run_sched_tasks`
 * below take a locator and a domain id, and a generated C entry passes
 * `NROS_ENTRY_LOCATOR` / `NROS_ENTRY_DOMAIN_ID`. Those come from
 * `<rclc/detail/entry_config.h>`, which `main.hpp` and `app_main.h` both include —
 * and this header, the one a C entry always includes, did not.
 *
 * That gap was invisible until a C entry existed for a KERNEL boot shape.
 * FreeRTOS and NuttX are the `app` shape, so their entries include
 * `<rclc/detail/app_main.h>` for `NROS_APP_MAIN_REGISTER_VOID()` and got the ladder
 * along the way; Zephyr's entry is a bare `int main(void)` that includes no
 * such header, so every Zephyr C entry failed to compile:
 *
 *     error: 'NROS_ENTRY_LOCATOR' undeclared (first use in this function)
 *
 * Including it HERE rather than from the entry template is what keeps it a
 * property of the DECLARATION instead of something each pack must remember:
 * the macros are part of how these functions are called. Preprocessor-only and
 * guarded, so the other two includers are unaffected. */
#include "rclc/detail/entry_config.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Typed C Entry lifecycle. The C-ABI sibling of
 * the C++ `LinuxBoard::run_components`; the generated typed C TU (emitted by
 * `nros dev codegen entry --lang c --typed`) calls this from `main`. `setup` is
 * invoked once after `init`, with the executor handle, to create each node and
 * `configure` its component on the real executor; then this pumps the executor
 * (init → setup → spin → shutdown). Returns 0 on graceful exit, else the first
 * non-zero `setup` / spin code. Defined in nros-cpp (the typed runtime). */
typedef int32_t (*nros_c_entry_setup_fn)(void* executor);
NROS_PUBLIC int32_t nros_board_native_run_components(nros_c_entry_setup_fn setup);

/* Named variant: `session_name` sets the primary session /
 * node name visible via `ros2 node list` (the #98 fix for C entries). NULL or
 * empty → falls back to `"node"`. The generated typed C entry (emitted by
 * `nros dev codegen entry --lang c --typed`) calls this from `main`, passing
 * `nros_boot_config_node_name(&NROS_BOOT_CONFIG)`. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named(const char* session_name,
                                                           nros_c_entry_setup_fn setup);

/* The same runner, plus the primary session's NAMESPACE.
 *
 * `node_namespace` is the launch-declared namespace the generated entry reads
 * out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or empty
 * means the image declares none, which resolves to the ROOT — never to the
 * empty namespace, which would read as "configured to nothing" to every rung
 * above it. Both identity fields are the BAKED rung of the boot-config precedence
 * ladder; this runner is HOSTED, so `$NROS_NODE_NAME` and
 * `$NROS_NODE_NAMESPACE` still outrank them.
 *
 * Additive rather than a third parameter above, for the reason
 * `nros_cpp_init_rmw` is additive over `nros_cpp_init`: an entry
 * TU generated before this existed still calls the two-parameter spelling.
 * Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named_ns(const char* session_name,
                                                              const char* node_namespace,
                                                              nros_c_entry_setup_fn setup);

/* The same runner over CALLER-SUPPLIED executor storage: the host
 * twin of `nros_board_rtos_run_components_in` below, and the one a
 * generated native C entry calls. `executor_storage` is `storage_bytes` bytes,
 * 8-byte aligned — the entry's `__nros_executor_storage` static, sized from the
 * per-build NROS_CPP_EXECUTOR_STORAGE_SIZE. A block the linked library says is
 * too small is refused (`nros_cpp_executor_storage_check`). The `_ns` spelling
 * above stays for an older entry TU and takes one heap block at the library's
 * own size.
 * `locator` / `domain_id` are the image's stated connect facts
 * (`NROS_ENTRY_LOCATOR`, `NROS_ENTRY_DOMAIN_ID`; `""` / 0 = not stated), the
 * BAKED rung below `$NROS_LOCATOR` / `$ROS_DOMAIN_ID`, the same
 * leading pair every RTOS runner takes. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_named_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    nros_c_entry_setup_fn setup, void* executor_storage, size_t storage_bytes);

/* The same runner with the image's STATED backend (`rmw`, NULL or "" = not
 * stated) beside its other statements, so `$NROS_RMW` overriding it warns
 * once, as `$ROS_DOMAIN_ID` overriding the stated domain does. The backend the
 * session opens with is unchanged: `rmw` is compared, never selected. Defined
 * in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_components_stated_in(
    const char* locator, uint8_t domain_id, const char* rmw, const char* session_name,
    const char* node_namespace, nros_c_entry_setup_fn setup, void* executor_storage,
    size_t storage_bytes);

/* A C entry built with `NROS_ENTRY_RMW` (every `nano_ros_entry()` target names
 * its backend) states it to the runner through the call it already makes: the
 * generated entry calls `_named_in`, and the stated backend is a macro in ITS
 * translation unit, which the Rust runner cannot see. The same shape as
 * `<rclc/detail/baked_rmw.h>`'s `rclc_support_init`. C only: the C++ runner
 * states the backend itself (`rclcpp/detail/main.hpp`). `nros_cpp_ffi.h`
 * declares the runner again, so it is included FIRST: a later include is a
 * no-op behind its guard, where after the macro its declaration would be
 * rewritten (the generated entry includes it, after this header). */
#if defined(NROS_ENTRY_RMW) && !defined(__cplusplus)
#include "rclcpp/detail/nros_cpp_ffi.h"
#define nros_board_native_run_components_named_in(locator, domain_id, session_name,                \
                                                  node_namespace, setup, storage, storage_bytes)   \
    nros_board_native_run_components_stated_in((locator), (domain_id), NROS_ENTRY_RMW,             \
                                               (session_name), (node_namespace), (setup),          \
                                               (storage), (storage_bytes))
#endif

/* Per-sched-task spec for
 * `nros_board_native_run_sched_tasks`.
 *
 * `name`           — sched task name (null-terminated), informational.
 * `groups`         — FLAT `(node name, node namespace, group)` triples: 3 ×
 *                    `n_groups` null-terminated strings. NULL / 0 means
 *                    wildcard (accept all groups).
 * `n_groups`       — number of TRIPLES, so the array holds three times this
 *                    many strings.
 *
 *                    The key used to be the group NAME alone, so
 *                    two nodes' `ctrl` were one key and a sched task naming either
 *                    admitted both. It is flat rather than an array of structs
 *                    so this struct stays byte-identical across its eight
 *                    hand-written mirrors and the three C sched task runners, which
 *                    pass the array through without reading it.
 * `priority`       — raw POSIX nice level (advisory).
 * `stack_bytes`    — informational on native (std::thread manages the stack).
 * `spin_period_us` — sleep between spin_once calls; 0 uses a 1 ms floor.
 * `setup`          — called once on the sched task thread (after set_active_groups)
 *                    with the sched task executor handle; returns 0 on success or
 *                    NULL to skip setup (sched task receives no nodes of its own).
 * `core_plus1`     — CPU pin + 1; 0 = unpinned. Consumed where
 *                    the kernel offers affinity (SMP builds); ignored with a
 *                    note on uniprocessor targets.
 * `preempt_threshold` — ThreadX preemption threshold; -1 = unset. Bake-time
 *                    validated ThreadX-only (other targets never see it).
 * `sched_task_class`     — appended field: RTOS-agnostic scheduling class
 *                    ("best_effort" | "real_time" | "time_triggered");
 *                    NULL = unset. Static string from codegen.
 * `period_us` / `budget_us` / `deadline_us` — generic real-time policy
 *                    (sporadic period/budget, relative deadline); 0 = unset.
 * `deadline_policy` — on-miss action ("ignore"|"warn"|"skip"|"fault");
 *                    NULL = unset.
 *                    Kernel-native consumers read these where the RTOS offers
 *                    the feature (Zephyr EDF: sched_task_class=="real_time" +
 *                    deadline_us → k_thread_deadline_set); the cooperative
 *                    executor lowering stays codegen-emitted per sched task. */
typedef struct {
    const char* name;
    const char* const* groups;
    size_t n_groups;
    int64_t priority;
    size_t stack_bytes;
    uint64_t spin_period_us;
    nros_c_entry_setup_fn setup;
    uint32_t core_plus1;
    int64_t preempt_threshold;
    /* appended. THIS DECLARATION IS CANONICAL. The struct is
     * mirrored by hand in five more places — main.hpp `NativeSchedTaskSpec`,
     * nros-cpp `NativeSchedTaskSpecC`, and the THREE board `nros_sched_task_spec_t`
     * mirrors (zephyr / nuttx-qemu / freertos) — and initialised by the two
     * entry templates. ABI append-only: a field inserted anywhere but the end
     * shifts every field after it in whichever mirror missed the edit.
     * Gated by `check-ffi-struct-mirrors` (push lane), which compares all
     * eight sites against this one; the templates use DESIGNATED
     * initialisers so a rename is a compile error at the generated TU too.
     * */
    const char* sched_task_class;
    uint64_t period_us;
    uint64_t budget_us;
    uint64_t deadline_us;
    const char* deadline_policy;
} nros_native_sched_task_spec_t;

/* Run a multi-sched-task native entry over one
 * shared RMW session. Opens ONE session on the boot thread; spawns one
 * std::thread per non-boot sched task, each with a borrowed executor (no second
 * RMW session, no double-close). Each sched task: open borrowed executor →
 * set_active_groups → setup(executor) → spin at spin_period_us. Boot thread
 * runs sched_task[0] on the owning executor and respects $NROS_ENTRY_SPIN_MS.
 * Returns after boot spin exits (NROS_ENTRY_SPIN_MS or spin error) after
 * joining all sched task threads and closing the session. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_sched_tasks(
    const char* session_name, const nros_native_sched_task_spec_t* sched_tasks,
    size_t n_sched_tasks);

/* The same runner, plus the primary session's NAMESPACE.
 *
 * An earlier change threaded the launch-declared namespace to the single-executor
 * runners and carved the sched-task ones out; this is that carve-out closed. The
 * parameter means exactly what it means one runner over
 * (`nros_board_native_run_components_named_ns`): NULL or empty is "this image
 * declares none", which resolves to the ROOT, never to the empty namespace.
 * It is the BAKED rung of the boot-config precedence ladder, and this runner is
 * HOSTED, so `$NROS_NODE_NAME` and `$NROS_NODE_NAMESPACE` still outrank it.
 *
 * The SESSION is what this names. A sched task's own nodes carry their own
 * `(name, namespace, group)` triples in `nros_native_sched_task_spec_t::groups`
 * and are unaffected.
 *
 * Additive rather than a fourth parameter above, for the reason
 * `nros_cpp_init_rmw` is additive over `nros_cpp_init`: an entry
 * TU generated before this existed still calls the three-parameter spelling.
 * Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_sched_tasks_ns(
    const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner over CALLER-SUPPLIED executor storage, the RTOS
 * runners' shape (`nros_board_zephyr_run_sched_tasks_in` below is the model).
 * `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes; block `i`
 * is sched task `i`'s executor. The generated entry passes a file-scope static sized
 * from the per-build NROS_CPP_EXECUTOR_STORAGE_SIZE and its own sched task count, so
 * every sched task's executor is `.bss` the linker places and `mem-report` names. A
 * stride below this build's executor size is refused before any session opens.
 * The `_ns` spelling above stays for an older entry TU and takes one heap block
 * at the library's own size.
 * `locator` / `domain_id` are the image's stated connect facts
 * (`NROS_ENTRY_LOCATOR`, `NROS_ENTRY_DOMAIN_ID`; `""` / 0 = not stated), the
 * BAKED rung below `$NROS_LOCATOR` / `$ROS_DOMAIN_ID`, the same
 * leading pair every RTOS runner takes. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_sched_tasks_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride);

/* Weak network-readiness hook for embedded board runners.
 *
 * Default: no-op. The canonical in-tree Zephyr path auto-brings-up networking
 * at boot (`CONFIG_NET_CONFIG_AUTO_INIT` — static IP / DHCP), and NuttX brings
 * eth0 up before `app_main`, so neither needs an explicit wait. A board crate
 * or Entry app that must block until the link / DHCP lease is ready (e.g.
 * ASI's ~~`configure_network()`~~ prologue) provides a STRONG definition of this
 * symbol, which the linker prefers over the weak default. Mirrors the
 * weak-default discipline already used for `nros_app_register_backends`.
 *
 * WHY THE DEFINITION LIVES IN THIS C HEADER.
 * It used to sit in `<rclcpp/detail/main.hpp>`, the C++ sibling, while the three RTOS
 * `run_sched_tasks.c` files below call it `extern`. That linked only because every
 * generated embedded entry is a `.cpp` including `main.hpp`, so the weak body
 * arrived through the C++ TU. A pure C entry — the whole point of W3.1 —
 * compiles fine and then fails at LINK with `undefined reference to
 * nros_board_network_wait`, because nothing else in the image defines it.
 *
 * `main.hpp` includes this header, so there is still exactly ONE definition
 * and the C++ path is byte-for-byte what it was; the C path now reaches the
 * same one. A separate C stub TU would have been a SECOND spelling of one
 * symbol — the defect class this header exists to remove — and would also have
 * depended on archive extraction pulling a member nothing else references.
 * A header-emitted weak definition has no link-graph dependency at all: the
 * entry TU that includes this header emits it, exactly as the C++ TU did.
 *
 * Nothing in this tree overrides it today (measured: zero strong definitions
 * across `packages/`, `examples/`, `third-party/`) — the override is an
 * out-of-tree board affordance, and it keeps working because a strong
 * definition in any TU still beats a weak one. */
void nros_board_network_wait(void);
#if defined(__GNUC__) || defined(__clang__)
/* The prototype above is not redundant: without it every C TU that includes
 * this header trips `-Wmissing-prototypes`, which the RTOS builds turn on. */
__attribute__((weak)) void nros_board_network_wait(void) {}
#endif

/* Run a multi-sched-task embedded C/C++ entry on
 * FreeRTOS: open ONE RMW session, spawn one FreeRTOS task per non-boot sched task
 * (each with a borrowed executor sharing the session), run the boot sched task on the
 * caller's task (the startup.c app task). `locator` is the connect endpoint;
 * `domain_id` is the ROS domain id; `session_name` names the primary session.
 * Defined in nros-board-freertos (compiled by board's build.rs glue). */
NROS_PUBLIC int32_t nros_board_freertos_run_sched_tasks(
    const char* locator, uint8_t domain_id, const char* session_name,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner, plus the primary session's NAMESPACE.
 *
 * `node_namespace` is the launch-declared namespace the generated entry reads
 * out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or
 * empty means the image declares none, which resolves to the ROOT — never to
 * the empty namespace. There is no environment rung on an RTOS, so on these
 * boards the bake IS the answer; the locator and the domain stay the board's,
 * baked by cmake through `<rclc/detail/entry_config.h>`.
 *
 * Additive rather than a fifth parameter above: an entry TU generated before
 * this existed still calls the four-parameter spelling.
 * Same file, same lane. */
NROS_PUBLIC int32_t nros_board_freertos_run_sched_tasks_ns(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner over CALLER-SUPPLIED executor storage, and the
 * one a generated sched-task FreeRTOS entry calls. Zephyr's
 * `nros_board_zephyr_run_sched_tasks_in` below is the model, and the contract is
 * the same: `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes,
 * 8-byte aligned, block 0 the boot sched task's; the entry passes a `.bss` static
 * sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE`; the linked library
 * (`nros_cpp_executor_storage_check`) refuses a block smaller than this
 * build's executor or misaligned. The executor blocks leave heap_4 — each
 * sched task's TASK STACK still comes from it (`xTaskCreate`).
 *
 * `_ns` above stays for an entry TU generated before this existed; it takes
 * the same storage in one heap block at the library's own size. */
NROS_PUBLIC int32_t nros_board_freertos_run_sched_tasks_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride);

/* One sched task's memory, owned by the generated entry:
 * the task's stack and its control block, as statics the linker places, prices
 * and `mem-report` names. THIS DECLARATION IS CANONICAL; the RTOS sched task runners
 * (compiled where no nros header is in reach) mirror it, and each asserts the
 * three-pointer layout.
 *
 * `stack`       — the stack (FreeRTOS `StackType_t[]`, Zephyr
 *                 `k_thread_stack_t[]`); NULL means "this sched task has none" —
 *                 the boot sched task, which runs on the caller's own task.
 * `stack_bytes` — the size the kernel is handed, in bytes. The entry's macro
 *                 has already applied the port's floor (the floor
 *                 belongs to the port, so the declared size is raised, never
 *                 refused) and, on Zephyr, the kernel's reserved area.
 * `tcb`         — FreeRTOS `StaticTask_t*` / Zephyr `struct k_thread*`.
 *
 * Spelled per RTOS by `<nros/sched_task_memory_<rtos>.h>`, which the generated
 * entry includes; the array it passes is indexed by SCHED TASK. */
typedef struct {
    void* stack;
    size_t stack_bytes;
    void* tcb;
} nros_sched_task_memory_t;

/* The same runner, plus each sched task's memory from the entry,
 * and the one a generated sched-task FreeRTOS entry calls. `task_memory[i]` is
 * `sched_tasks[i]`'s: every SPAWNED sched task is `xTaskCreateStatic`d over its stack and
 * TCB (no heap_4 block; stacks that do not fit RAM fail at LINK), and the boot
 * sched task's entry must be empty. A spawned sched task without memory, or a boot sched task
 * with some, is refused before the session opens. NULL `task_memory` is the
 * `_in` behaviour (`xTaskCreate`), which `_in` above now delegates to. */
NROS_PUBLIC int32_t nros_board_freertos_run_sched_tasks_memory_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_memory_t* task_memory);

/* Run a SINGLE-executor embedded C entry on ANY RTOS board:
 * the C-ABI twin of `rclcpp::board::<Rtos>Board::run_components`, so a C-only
 * consumer (certified C compiler, MISRA-style, no C++ runtime) can boot an
 * image without a C++ toolchain in the build.
 *
 * ONE symbol for every RTOS, where `run_sched_tasks` above is one per board. That
 * asymmetry is real rather than an inconsistency: `run_sched_tasks` spawns a task
 * per sched task and a FreeRTOS task, a Zephyr `k_thread` and a NuttX pthread are
 * three different things, while the single-executor path differs only in a
 * per-tick yield that one `#ifdef` covers. `native` keeps its own spelling
 * below because its SIGNATURE differs — a host process resolves its locator
 * and domain at run time, so it takes neither.
 *
 * This is the DOMINANT embedded path — `run_sched_tasks` above is reached only when
 * a plan declares sched tasks — and it is new code rather than a re-declaration: the
 * sched tasks path is C beneath a four-line C++ veneer, while `run_components` was
 * fully implemented in `<rclcpp/detail/main.hpp>` with no C function under it.
 *
 * Sequence: `nros_board_network_wait()`, init, `setup(executor)`, spin until
 * the context stops being live (or for `$NROS_ENTRY_SPIN_MS` where there is an
 * environment to read), shutdown. `setup` receives the opaque executor handle
 * and must not be NULL. Returns 0 on a graceful exit, else the first non-zero
 * `setup` or spin code. Argument order matches `run_sched_tasks` above.
 *
 * The benefit is RMW-CONDITIONAL: it drops the C++ toolchain requirement for
 * zenoh and XRCE, and NOT for cyclonedds or uORB, whose RMW libraries are
 * themselves C++. Defined in
 * `packages/boards/nros-board-common/c/nros_rtos_run_components.c`, compiled
 * by each RTOS board lane. */
NROS_PUBLIC int32_t nros_board_rtos_run_components(const char* locator, uint8_t domain_id,
                                                   const char* session_name,
                                                   nros_c_entry_setup_fn setup);

/* The same runner, plus the primary session's NAMESPACE.
 *
 * `node_namespace` is the launch-declared namespace the generated entry reads
 * out of `.nros_boot_config` with `nros_boot_config_namespace()`. NULL or empty
 * means the image declares none, which resolves to the ROOT — never to the
 * empty namespace. There is no environment rung on an RTOS, so on these boards
 * the bake IS the answer.
 *
 * Additive rather than a fifth parameter above: an entry TU generated before
 * this existed still calls the four-parameter spelling. Same file, same
 * lane. */
NROS_PUBLIC int32_t nros_board_rtos_run_components_ns(const char* locator, uint8_t domain_id,
                                                      const char* session_name,
                                                      const char* node_namespace,
                                                      nros_c_entry_setup_fn setup);

/* The same runner over CALLER-SUPPLIED executor storage, and the
 * one a generated C entry calls: the sched-task runners' method with one block.
 * `executor_storage` is `storage_bytes` bytes, 8-byte aligned; the entry
 * passes a `.bss` static sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE` — the C
 * twin of the C++ entry's `Node::GlobalStorageHolder<0>::storage` — and the
 * linked library refuses a block smaller than this build's executor. `_ns`
 * above stays for an older entry TU and takes one heap block at the library's
 * own size. */
NROS_PUBLIC int32_t nros_board_rtos_run_components_in(const char* locator, uint8_t domain_id,
                                                      const char* session_name,
                                                      const char* node_namespace,
                                                      nros_c_entry_setup_fn setup,
                                                      void* executor_storage, size_t storage_bytes);

/* Run a multi-sched-task embedded C/C++ entry on
 * Zephyr: open ONE RMW session on the caller's thread (the Zephyr `main()`
 * thread), spawn one `k_thread` per non-boot sched task via the
 * `nros_zephyr_sched_task_create` shim (each with a borrowed executor sharing
 * the session), and run the boot sched task on the caller. Zephyr owns boot +
 * networking (CONFIG_NET_CONFIG_AUTO_INIT), so there is no lwIP bring-up.
 * `locator` is the connect endpoint; `domain_id` is the ROS domain id;
 * `session_name` names the primary session. Defined in nros-board-zephyr
 * (compiled into the Zephyr `app` library by zephyr/CMakeLists.txt). */
NROS_PUBLIC int32_t nros_board_zephyr_run_sched_tasks(
    const char* locator, uint8_t domain_id, const char* session_name,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner, plus the primary session's NAMESPACE. Same
 * contract as `nros_board_freertos_run_sched_tasks_ns` above: NULL or empty resolves
 * to the ROOT, the bake is the only rung on an RTOS, locator and domain stay
 * the board's. Additive, so an older generated entry still compiles. */
NROS_PUBLIC int32_t nros_board_zephyr_run_sched_tasks_ns(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner over CALLER-SUPPLIED executor storage, and the
 * one a generated sched-task Zephyr entry calls.
 *
 * `executor_storage` is `n_sched_tasks` consecutive blocks of `storage_stride`
 * bytes, 8-byte aligned; block `i` is sched task `i`'s executor. The generated entry
 * passes a file-scope static sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE` and
 * the sched task count it emits, so the storage is `.bss` the linker places and
 * `mem-report` names, instead of `n_sched_tasks` heap blocks out of the
 * `CONFIG_NROS_MEMORY_HEAP_BYTES` arena that nothing priced (the issue: four
 * sched tasks of storage alone exceeded the 64 KiB default, and the image died in
 * tier 1 of 4). A `storage_stride` below this build's executor size is refused
 * with a message rather than overrun.
 *
 * `_ns` above stays for an entry TU generated before this existed: it takes
 * the same storage from the heap in ONE block, so it fails before any sched task
 * opens rather than part-way through the chain. */
NROS_PUBLIC int32_t nros_board_zephyr_run_sched_tasks_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride);

/* The same runner, plus each sched task's memory from the entry,
 * and the one a generated sched-task Zephyr entry calls. `task_memory[i]` is
 * `sched_tasks[i]`'s thread object + `K_THREAD_STACK_DEFINE` stack, sized from the
 * sched task's declared `stack_bytes` (`<rclc/detail/sched_task_memory_zephyr.h>`), so the
 * declared size is the size the thread gets — the shim's fixed pool slot
 * ignored it. The boot sched task (`sched_tasks[0]`, on `main()`) must have none and every
 * spawned sched task must have one, else refused before the session opens. NULL is
 * the `_in` behaviour (the pool), which `_in` above now delegates to. */
NROS_PUBLIC int32_t nros_board_zephyr_run_sched_tasks_memory_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_memory_t* task_memory);

/* One sched task's own executor backing, owned by the generated entry:
 * `bytes` from the per-build header's NROS_CPP_SCHED_TASK_BACKING_SIZE_<i>, 8-aligned.
 * The array a runner takes is indexed by SCHED TASK. */
typedef struct {
    void* backing;
    size_t bytes;
} nros_sched_task_backing_t;

/* `_tasks_in` for an image whose per-build header publishes
 * NROS_CPP_SCHED_TASK_BACKING_SIZE_<i>: each sched task's executor is carved from
 * `backings[i]`, sized for what that sched task hosts, and the `storage_stride`
 * blocks hold the sched tasks' contexts only (they carry no inline backing on such an
 * image). A backing short of its sched task's layout, or a sched task the library sizes
 * nothing for, is refused before that sched task opens. */
NROS_PUBLIC int32_t nros_board_zephyr_run_sched_tasks_backed_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_backing_t* backings,
    const nros_sched_task_memory_t* task_memory);

/* The bytes a core's level scheduler takes for `n`
 * levels: an 8-byte head, the session and the core's one executor, then one
 * seat per level, rounded up to 8. A seat is the level's WORKER
 * (its record, its wake object's waiter, the executor it works on, its stack
 * bytes, its name), at most 8 pointers + 40 bytes on every target; this
 * reserves that bound, and `nros_cpp_scheduler_backing_size(n)` (the exact
 * need, never more) refuses a shorter backing at open. A generated entry sizes
 * `NROS_CPP_SCHEDULER_BACKING_SIZE_0` with it. */
#define NROS_CPP_SCHEDULER_BACKING_SIZE(n)                                                         \
    (((8u + 2u * sizeof(void*) + (size_t)(n) * (8u * sizeof(void*) + 40u)) + 7u) & ~(size_t)7u)

/* The runner a
 * generated Zephyr entry calls: each row of `sched_tasks` is one LEVEL (a derived
 * level, or an authored sched task, which is one band). The boot level owns the
 * session; the core's scheduler, held in `scheduler_backing`
 * (`NROS_CPP_SCHEDULER_BACKING_SIZE_0` bytes, the entry's static), seats every
 * level. The boot level opens the
 * core's ONE executor -- block 0 of `executor_storage`, carved from
 * `backings[0]` (the entry's NROS_CPP_LEVELS_BACKING_SIZE static) when the
 * build sizes its levels, else inline -- and every spawned level is a WORKER
 * over it, on a stack derived from its members (`NROS_LEVEL_STACK_BYTES`,
 * <rclc/detail/sched_task_memory_zephyr.h>). The executor carries the port's
 * recursive priority-inheriting mutex, released around each callback, so the
 * levels preempt each other on one executor. */
NROS_PUBLIC int32_t nros_board_zephyr_run_levels_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_backing_t* backings,
    const nros_sched_task_memory_t* task_memory, void* scheduler_backing, size_t scheduler_bytes);

/* The HOSTED level
 * runner (`LinuxBoard::run_levels`): each row of `sched_tasks` is one level, placed
 * by its urgency (POSIX SCHED_FIFO, bigger is more urgent). The core's ONE
 * executor is block 0 of `executor_storage`, carved from `backings[0]` when
 * the build sizes its levels (else inline), locked by the POSIX port's
 * recursive PTHREAD_PRIO_INHERIT mutex; the least urgent level is adopted on
 * the calling thread and every other level is a worker thread over it. A
 * level whose setup fails fails the boot: logged, every started level
 * stopped, the code returned. `task_memory` must be NULL (the process maps a
 * host thread's stack).
 * `locator` / `domain_id` are the image's stated connect facts
 * (`NROS_ENTRY_LOCATOR`, `NROS_ENTRY_DOMAIN_ID`; `""` / 0 = not stated), the
 * BAKED rung below `$NROS_LOCATOR` / `$ROS_DOMAIN_ID`, the same
 * leading pair every RTOS runner takes. Defined in nros-cpp. */
NROS_PUBLIC int32_t nros_board_native_run_levels_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_backing_t* backings,
    const nros_sched_task_memory_t* task_memory, void* scheduler_backing, size_t scheduler_bytes);

/* The FreeRTOS level runner
 * (`FreertosBoard::run_levels`): each row of `sched_tasks` is one level, placed by
 * its urgency (FreeRTOS, bigger is more urgent). The core's ONE executor is
 * block 0 of `executor_storage`, carved from `backings[0]` when the build
 * sizes its levels (else inline), locked by the port's recursive mutex
 * (a FreeRTOS mutex, priority-inheriting) with the running task's handle as
 * its thread id. The least urgent level (the last row) is adopted on the
 * calling task; every other level is a worker task over the executor,
 * created on `task_memory[i]` (its derived stack, `NROS_LEVEL_STACK_BYTES`,
 * <rclc/detail/sched_task_memory_freertos.h>). A level that does not open,
 * whose setup fails, or that cannot be spawned fails the boot. Defined in
 * nros-board-freertos (`freertos_run_sched_tasks.c`). */
NROS_PUBLIC int32_t nros_board_freertos_run_levels_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_backing_t* backings,
    const nros_sched_task_memory_t* task_memory, void* scheduler_backing, size_t scheduler_bytes);

/* Run a multi-sched-task embedded C/C++
 * entry on NuttX: open ONE RMW session on the caller's thread (the NuttX
 * `app_main` thread), spawn one `pthread` per non-boot sched task (NuttX is POSIX —
 * SCHED_FIFO at the sched task's raw priority, per-sched-task stack; each with a borrowed
 * executor sharing the session), and run the boot sched task on the caller. NuttX
 * owns boot + networking (the board FFI main brings up eth0 before app_main),
 * so there is no network bring-up. `locator` is the connect
 * endpoint; `domain_id` is the ROS domain id; `session_name` names the primary
 * session. Defined in nros-board-nuttx-qemu (compiled by the board's
 * build.rs via `nuttx_platform_build::compile_entry_seams`). */
NROS_PUBLIC int32_t nros_board_nuttx_run_sched_tasks(
    const char* locator, uint8_t domain_id, const char* session_name,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner, plus the primary session's NAMESPACE. Same
 * contract as `nros_board_freertos_run_sched_tasks_ns` above: NULL or empty resolves
 * to the ROOT, the bake is the only rung on an RTOS, locator and domain stay
 * the board's. Additive, so an older generated entry still compiles. */
NROS_PUBLIC int32_t nros_board_nuttx_run_sched_tasks_ns(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks);

/* The same runner over CALLER-SUPPLIED executor storage, and the
 * one a generated sched-task NuttX entry calls; the contract is
 * `nros_board_freertos_run_sched_tasks_in`'s. This is also what retires a real
 * shortfall: the seam is compiled by `build.rs` with no nros header in reach,
 * so `_ns` took an 81,920-byte fallback per sched task for an executor the same
 * build measured at 88,560. The size is now the linked library's.
 *
 * On NuttX the entry's static is sized from the per-build header like every
 * other board's (it used to be a committed upper-bound snapshot
 * that over-reserved), so it equals what the library checks. */
NROS_PUBLIC int32_t nros_board_nuttx_run_sched_tasks_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride);

/* The NuttX level runner
 * (`NuttxBoard::run_levels`): each row of `sched_tasks` is one level, placed by its
 * urgency (SCHED_FIFO, bigger is more urgent). The core's ONE executor is block
 * 0 of `executor_storage`, carved from `backings[0]` when the build sizes its
 * levels (else inline), locked by the port's recursive PTHREAD_PRIO_INHERIT
 * mutex with `pthread_self()` as its thread id. The least urgent level (the
 * last row) is adopted on the calling thread; every other level is a
 * SCHED_FIFO pthread over the executor on `task_memory[i]`'s static stack (its
 * derived `NROS_LEVEL_STACK_BYTES`, <rclc/detail/sched_task_memory_nuttx.h>). A
 * level that does not open, whose setup fails, or that cannot be spawned fails
 * the boot. Defined in nros-board-nuttx-qemu (`nuttx_run_sched_tasks.c`). */
NROS_PUBLIC int32_t nros_board_nuttx_run_levels_in(
    const char* locator, uint8_t domain_id, const char* session_name, const char* node_namespace,
    const nros_native_sched_task_spec_t* sched_tasks, size_t n_sched_tasks, void* executor_storage,
    size_t storage_stride, const nros_sched_task_backing_t* backings,
    const nros_sched_task_memory_t* task_memory, void* scheduler_backing, size_t scheduler_bytes);

#ifdef __cplusplus
} /* extern "C" */
#endif

/* The old "tier" names, kept one release.
 * A scheduling tier is a sched task now: each old name below still compiles,
 * with a warning naming the new one. Define
 * `NROS_NO_DEPRECATED_TIER_NAMES` to drop them early. The struct field
 * ~~`tier_class`~~ has no alias (C99 has no anonymous union to carry one); it is
 * `sched_task_class`. A function's old name is a function-like macro, so its
 * address cannot be taken under the old name. */
#ifndef NROS_NO_DEPRECATED_TIER_NAMES
/* clang-format off: `_Pragma` takes ONE string literal, which a reflow would split. */
// clang-format off
#if defined(__GNUC__) || defined(__clang__)
#define NROS_TIER_RENAMED_(msg) _Pragma(msg)
#define NROS_TIER_DEPRECATED_TYPE_(msg) __attribute__((deprecated(msg)))
#else
#define NROS_TIER_RENAMED_(msg)
#define NROS_TIER_DEPRECATED_TYPE_(msg)
#endif
typedef nros_native_sched_task_spec_t nros_native_tier_spec_t NROS_TIER_DEPRECATED_TYPE_("renamed nros_native_sched_task_spec_t");
typedef nros_sched_task_memory_t nros_tier_task_memory_t NROS_TIER_DEPRECATED_TYPE_("renamed nros_sched_task_memory_t");
typedef nros_sched_task_backing_t nros_tier_backing_t NROS_TIER_DEPRECATED_TYPE_("renamed nros_sched_task_backing_t");
#define nros_board_native_run_tiers(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_native_run_sched_tasks\"") nros_board_native_run_sched_tasks(__VA_ARGS__)
#define nros_board_native_run_tiers_ns(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_native_run_sched_tasks_ns\"") nros_board_native_run_sched_tasks_ns(__VA_ARGS__)
#define nros_board_native_run_tiers_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_native_run_sched_tasks_in\"") nros_board_native_run_sched_tasks_in(__VA_ARGS__)
#define nros_board_freertos_run_tiers(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_freertos_run_sched_tasks\"") nros_board_freertos_run_sched_tasks(__VA_ARGS__)
#define nros_board_freertos_run_tiers_ns(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_freertos_run_sched_tasks_ns\"") nros_board_freertos_run_sched_tasks_ns(__VA_ARGS__)
#define nros_board_freertos_run_tiers_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_freertos_run_sched_tasks_in\"") nros_board_freertos_run_sched_tasks_in(__VA_ARGS__)
#define nros_board_zephyr_run_tiers(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_zephyr_run_sched_tasks\"") nros_board_zephyr_run_sched_tasks(__VA_ARGS__)
#define nros_board_zephyr_run_tiers_ns(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_zephyr_run_sched_tasks_ns\"") nros_board_zephyr_run_sched_tasks_ns(__VA_ARGS__)
#define nros_board_zephyr_run_tiers_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_zephyr_run_sched_tasks_in\"") nros_board_zephyr_run_sched_tasks_in(__VA_ARGS__)
#define nros_board_nuttx_run_tiers(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_nuttx_run_sched_tasks\"") nros_board_nuttx_run_sched_tasks(__VA_ARGS__)
#define nros_board_nuttx_run_tiers_ns(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_nuttx_run_sched_tasks_ns\"") nros_board_nuttx_run_sched_tasks_ns(__VA_ARGS__)
#define nros_board_nuttx_run_tiers_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_nuttx_run_sched_tasks_in\"") nros_board_nuttx_run_sched_tasks_in(__VA_ARGS__)
#define nros_board_freertos_run_tiers_tasks_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_freertos_run_sched_tasks_memory_in\"") nros_board_freertos_run_sched_tasks_memory_in(__VA_ARGS__)
#define nros_board_zephyr_run_tiers_tasks_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_zephyr_run_sched_tasks_memory_in\"") nros_board_zephyr_run_sched_tasks_memory_in(__VA_ARGS__)
#define nros_board_zephyr_run_tiers_backed_in(...) \
    NROS_TIER_RENAMED_("GCC warning \"renamed nros_board_zephyr_run_sched_tasks_backed_in\"") nros_board_zephyr_run_sched_tasks_backed_in(__VA_ARGS__)
// clang-format on
#endif /* NROS_NO_DEPRECATED_TIER_NAMES */

/* `NROS_MAIN_C(<board_id>, "<launch_spec>")` declarative
 * marker. Expands to a sentinel TU-local symbol; the cmake fn detects
 * presence via `target_compile_definitions` to avoid double-emit when
 * the user wrote it. The generated TU (emitted by
 * `nano_ros_entry(LAUNCH …)`) carries the canonical `int main()` body
 * either way.
 *
 * Usage:
 *
 *   #include <rclc/detail/main.h>
 *   NROS_MAIN_C(nros_board_native, "demo_bringup:system.launch.xml")
 */
#define NROS_MAIN_C(BoardId, LaunchSpec)                                                           \
    NROS_PUBLIC const unsigned char __nros_entry_macro_present = 1;                                \
    _Static_assert(sizeof(LaunchSpec) > 1, "NROS_MAIN_C: launch spec must be a non-empty literal")

#endif /* NROS_MAIN_H */
