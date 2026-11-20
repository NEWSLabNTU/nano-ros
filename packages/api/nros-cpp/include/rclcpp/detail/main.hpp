// `<rclcpp/detail/main.hpp>` Entry-pkg header.
//
// The cmake fn `nano_ros_entry(LAUNCH "<bringup>:<file>.launch.xml")`
// drives the per-Entry-pkg codegen via `nros dev codegen entry --lang cpp`,
// then appends the generated TU to the executable target's sources.
// The generated TU has the canonical body — `int main()` + the
// `rclcpp::board::LinuxBoard::run(lambda)` boot stub + the per-Node
// register-call sequence.
//
// This header provides two ingredients the generated TU needs:
//
//   1. `NROS_MAIN(<Board>, "<bringup>:<file>.launch.xml")` — empty-
//      expansion macro the user's own TU may carry as a doc/IDE hint
//      (parallels Rust's `nros::main!(launch = "…")`). It expands to
//      a sentinel symbol the cmake fn can detect with
//      `target_compile_definitions` to avoid double-emit when the
//      user wrote it. The actual code generation happens via the CLI;
//      the macro itself is declarative.
//
//   2. `rclcpp::board::<Board>::run(register_fn)` — the Board adapter shim
//      the generated TU calls. Owns the
//      `rclcpp::init() → register_fn(context) → spin → rclcpp::shutdown()`
//      lifecycle so the generated TU stays one declarative lambda.
//
// Two Board adapters ship:
//   * `rclcpp::board::LinuxBoard` — host/POSIX; runtime domain + locator.
//   * `rclcpp::board::ZephyrBoard` — embedded Zephyr; compile-time domain
//     id, network-wait hook, cooperative spin. Selected through the
//     `nano_ros_use_board(<name>)` import (board.cmake feeds
//     the default RMW + `west` runner). cf.
//
// Both adapters run the SAME real-executor loop (`detail::component_spin_loop`)
// — only the boot lifecycle differs (init / network-wait / cooperative
// yield). They used to share the synthesizing
// ~~`detail::EntryNodeRuntime`~~ instead, its op set factored into
// ~~`detail::entry_register`~~ + ~~`detail::entry_node_context_ops`~~.

#ifndef NROS_RCLCPP_DETAIL_MAIN_HPP
#define NROS_RCLCPP_DETAIL_MAIN_HPP

#include "rclcpp/rclcpp.hpp"
/* nros_native_sched_task_spec_t + nros_board_native_run_sched_tasks
 * (C ABI board runner for multi-sched-task native entries). */
#include "rclc/detail/main.h"

#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
#include <cstdio>  // printf — listener readiness / received-sample lines
#include <cstdlib> // getenv — bounded-spin ($NROS_ENTRY_SPIN_MS)
#endif

// The embedded (Zephyr) Board adapter is cooperatively
// scheduled, so the shared Entry spin loop yields each tick (`k_yield()`)
// to let the network stack + peer threads run. Pull the kernel header
// only on Zephyr; the native path keeps the loop dependency-free.
#ifdef __ZEPHYR__
#include <zephyr/kernel.h>
#endif

// Fixed-capacity arena dimensions for the native
// NodeContext runtime. The runtime is `no_std` / heap-free (mirrors the
// nros-cpp inline-storage discipline), so it pre-sizes its node + entity
// tables at compile time. Override before including this header if an
// Entry pkg declares more than the defaults.
#ifndef NROS_ENTRY_MAX_NODES
#define NROS_ENTRY_MAX_NODES 8
#endif
#ifndef NROS_ENTRY_MAX_ENTITIES
#define NROS_ENTRY_MAX_ENTITIES 24
#endif

namespace rclcpp {
namespace board {
namespace detail {

// ----- parse helper (no STL) ----------------------------------------

inline uint32_t entry_parse_u32(const char* s) {
    uint32_t v = 0;
    if (s == nullptr) return 0;
    for (; *s >= '0' && *s <= '9'; ++s) {
        v = v * 10 + static_cast<uint32_t>(*s - '0');
    }
    return v;
}

// Per-tick cooperative yield in the shared component spin loop.
// Native relies on `spin_once`'s blocking I/O wait for pacing (no-op here);
// Zephyr is cooperatively scheduled, so each tick must `k_yield()` to release
// the CPU to the network stack + peer threads. Shared by every Board's
// `run_components` via `detail::component_spin_loop`.
inline void entry_tick_yield() {
#ifdef __ZEPHYR__
    k_yield();
#endif
}

} // namespace detail
} // namespace board
} // namespace rclcpp

// The port's park symbols are OPTIONAL in
// `platform.h`: Zephyr, ThreadX, FreeRTOS and POSIX (so Linux and NuttX)
// define them, bare metal does not. This header is compiled beside any port,
// so they are WEAK references, resolved when the port defines them. Both sit
// in the port's `platform.c` beside the required `nros_platform_wake_init`, so
// the reference never depends on archive extraction.
#if defined(__GNUC__) || defined(__clang__)
extern "C" {
int8_t nros_platform_wake_park_until_us(void* w, uint64_t deadline_us) __attribute__((weak));
uint64_t nros_platform_wake_park_granularity_us(void) __attribute__((weak));
}
#endif

namespace rclcpp {
namespace board {
namespace detail {

/// Install the port's microsecond park on the
/// single-executor entry, as every sched task runner installs it on its sched tasks.
/// Before this the C++ `run_components` parked on the millisecond
/// `wake_wait_ms` floor and claimed that floor as its jitter granularity,
/// whatever the port's tick was.
///
/// Installs nothing, and keeps the millisecond path, when the port lacks the
/// symbols, when its granularity is 0 (the trait default a Rust-implemented
/// port exports with them, whose park answers "cannot park"), or when the
/// executor has no wake object. The ctx is the executor's OWN wake object: the
/// backend signals that one, and a park on any other cannot be ended by data.
/// The C runner, `nros_rtos_run_components.c`, carries the same
/// lines for the C entry.
inline void install_platform_park(void* executor) {
#if defined(__GNUC__) || defined(__clang__)
    if (executor == nullptr || !nros_platform_wake_park_until_us ||
        !nros_platform_wake_park_granularity_us) {
        return;
    }
    const uint64_t granularity_us = nros_platform_wake_park_granularity_us();
    void* wake = nros_cpp_executor_wake_handle(executor);
    if (granularity_us == 0 || wake == nullptr) {
        return;
    }
    (void)nros_cpp_executor_set_park_primitive(executor, nros_platform_wake_park_until_us, wake,
                                               granularity_us);
#else
    (void)executor;
#endif
}

/// The **real-executor** spin loop, shared by every
/// Board's `run_components`. Unlike the retired ~~`EntryNodeRuntime::spin`~~, it runs NO
/// synthesizing interpreter: the user's components already registered their real
/// callbacks on the executor during their `configure`, so this just pumps
/// `spin_once` (which dispatches them) until `rclcpp::ok()` flips false, or for
/// `$NROS_ENTRY_SPIN_MS` ms when set (the bounded external-observer test path).
/// Returns the first non-zero `spin_once` code, else 0.
inline int32_t component_spin_loop() {
    install_platform_park(::rclcpp::global_handle());
    uint32_t bound_ms = 0;
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
    const char* env = ::std::getenv("NROS_ENTRY_SPIN_MS");
    if (env != nullptr && env[0] != '\0') {
        bound_ms = entry_parse_u32(env);
    }
#endif
    // The bounded (`NROS_ENTRY_SPIN_MS`) external-observer path is
    // exactly the shared wall-clock budgeted spin; reuse `rclcpp::spin()` (which
    // forwards to the single `nros_cpp_spin_for` CFFI) instead of a fourth
    // hand-rolled budget loop.
    if (bound_ms != 0) {
        return static_cast<int32_t>(::rclcpp::spin_in(bound_ms).raw());
    }
    // Unbounded (production): run until `rclcpp::shutdown()` flips `ok()` false,
    // yielding to the network stack / peer threads per tick. This loop stays in
    // the header because the per-tick yield (`k_yield()` on Zephyr) and the
    // `rclcpp::ok()` check are platform / C++-global coupled — there is no
    // Rust-side yield or shutdown primitive to move it behind the CFFI.
    for (;;) {
        if (!::rclcpp::ok()) break;
        // The executor's entry budget: until the next deadline
        // when every source of work can end the park, else 10 ms.
        ::rclcpp::Result last =
            ::rclcpp::spin_once(nros_cpp_entry_spin_budget_ms(::rclcpp::global_handle()));
        if (!last.ok()) return static_cast<int32_t>(last.raw());
        entry_tick_yield();
    }
    return 0;
}

/// A component's setup failed, and the image is about to exit
/// with its code. Said once here, whatever refused, because a component's
/// `configure` may pass up a code its own callee never reported: the C
/// parameter server's `max_params` check did exactly that, and the image ended
/// with exit 250 and nothing on the console.
inline void report_setup_failed(int32_t rc) {
    RCLCPP_ERROR(::rclcpp::get_logger("nros"),
                 "component setup failed with code %d; the image stops before spinning. The "
                 "error lines above, if any, name the cause.",
                 static_cast<int>(rc));
}

} // namespace detail

// The weak `nros_board_network_wait()` network-readiness hook
// used below is DEFINED in `<rclc/detail/main.h>`, included above. It moved there
// so one header serves both entry languages: the three RTOS `run_sched_tasks.c` files call
// it `extern` and linked only because the generated entry is a `.cpp` that
// includes THIS header, so a pure C entry failed at link. One definition, in
// the C header both entry languages reach. See `<rclc/detail/main.h>` for the
// override contract.

/// Per-sched-task spec for
/// `LinuxBoard::run_sched_tasks`. Layout mirrors `nros_native_sched_task_spec_t` in
/// `<rclcpp/detail/nros_cpp_ffi.h>` (included transitively via `<rclcpp/rclcpp.hpp>`);
/// the `run_sched_tasks` static method casts between the two.
///
/// `name`           — sched task name (null-terminated), informational.
/// `groups`         — FLAT `(node name, node namespace, group)` triples: 3 ×
///                    `n_groups` null-terminated strings. NULL / 0 means
///                    wildcard (accept all groups).
/// `n_groups`       — number of TRIPLES, so the array holds three times this
///                    many strings. The key used to be the group
///                    NAME alone, so two nodes' `ctrl` were one key; flat
///                    rather than a struct array so this mirror stays
///                    byte-identical to `nros_native_sched_task_spec_t`.
/// `priority`       — raw POSIX nice level adjustment (advisory on Linux).
/// `stack_bytes`    — informational on native (`std::thread` manages the stack).
/// `spin_period_us` — a level's park bound (the level runner); the sched task runner
///                    parks until the next deadline or arrival and ignores it.
/// `setup`          — called once on the sched task thread (after `set_active_groups`)
///                    with the sched task executor handle; returns 0 on success.
/// `core_plus1` — CPU pin + 1; 0 = unpinned.
/// `preempt_threshold` — ThreadX-only (bake-validated); -1 = unset.
/// `sched_task_class`/`period_us`/`budget_us`/`deadline_us`/`deadline_policy` —
/// appended fields: the RTOS-agnostic real-time policy (NULL/0 =
/// unset), consumed kernel-natively where the RTOS offers the feature
/// (Zephyr EDF); the cooperative executor lowering stays codegen-emitted.
struct NativeSchedTaskSpec {
    const char* name;
    const char** groups;
    size_t n_groups;
    int64_t priority;
    size_t stack_bytes;
    uint64_t spin_period_us;
    int32_t (*setup)(void* executor);
    uint32_t core_plus1;
    int64_t preempt_threshold;
    /* ABI append-only. One of six hand mirrors of main.h's
     * canonical `nros_native_sched_task_spec_t` (the others: NativeSchedTaskSpecC and the
     * three board `nros_sched_task_spec_t`), plus two entry templates that initialise
     * it. Gated by `check-ffi-struct-mirrors`; never insert, only append. */
    const char* sched_task_class;
    uint64_t period_us;
    uint64_t budget_us;
    uint64_t deadline_us;
    const char* deadline_policy;
};

#ifndef NROS_NO_DEPRECATED_TIER_NAMES
/// The old name of `NativeSchedTaskSpec`, kept one release.
using NativeTierSpec
    NROS_CPP_DEPRECATED_MSG("renamed NativeSchedTaskSpec; use that name") = NativeSchedTaskSpec;
#endif

/// The Linux host board adapter.
///
/// Renamed from `NativeBoard`: the board layer
/// names what we actually claim to support, and only Linux is exercised by
/// `just ci`. The PLATFORM is still `posix` — `nros_board_native_run_*` below
/// are C ABI symbols and keep their names, because the C ABI is a compatibility
/// surface, not a promise about which OS we test.
class LinuxBoard {
  public:
    /// Named-and-namespaced variant: `session_name` sets the
    /// primary session / node name visible via `ros2 node list` (the #98 fix
    /// for C++ entries) and `node_namespace` sets the namespace it appears
    /// under. Either NULL or empty → the compiled default (`"node"`, and the
    /// root). The generated typed C++ entry (emitted by `nros dev codegen entry
    /// --lang cpp --typed`) calls THIS overload, passing
    /// `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` and
    /// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
    ///
    /// Both are the BAKED rung of the boot-config precedence ladder, and this is
    /// the HOSTED board, so `$NROS_NODE_NAME` and `$NROS_NODE_NAMESPACE` still
    /// outrank them — `nros_cpp_init` resolves through `try_resolve_hosted`,
    /// which reads `env.namespace.or(baked.namespace)`. Passing a baked
    /// namespace costs the environment nothing; before this argument there was
    /// simply nothing for it to outrank.
    template <typename Setup>
    static int32_t run_components(const char* session_name, const char* node_namespace,
                                  Setup&& setup) {
        const char* sn =
            (session_name != nullptr && session_name[0] != '\0') ? session_name : "node";
        // The census switch (`$NROS_CENSUS_OUT`).
        // Asked BEFORE init because it decides which backend init opens: the
        // recorder's, so a census run needs no router. This runner is the one
        // every typed single-executor C++ native entry calls, and it used to
        // skip the switch entirely — a census run booted normally instead.
        const bool census = ::nros_cpp_census_begin() != 0;
        // A SIGTERM / SIGINT makes `rclcpp::ok()` false, so the
        // spin below returns and `rclcpp::shutdown()` closes the session instead
        // of the process dying with it open. Before init: a signal during
        // `setup` is not lost.
        (void)::nros_cpp_termination_guard_install();
        // The image's stated locator and domain (`NROS_ENTRY_*`,
        // baked into this entry's TU by cmake; `""` / 0 = not stated) are the
        // BAKED rung. `$NROS_LOCATOR` / `$ROS_DOMAIN_ID` still outrank them in
        // the one resolver init reaches; this used to pass null / 0, which
        // dropped what system.toml stated on this board alone.
        // And the stated identity beside them: the backend
        // (`NROS_ENTRY_RMW`) and the launch-declared node name and namespace,
        // which `$NROS_RMW` / `$NROS_NODE_NAME` / `$NROS_NODE_NAMESPACE`
        // override with a warning, as the connect facts do.
#ifdef NROS_ENTRY_RMW
        const char* stated_rmw = NROS_ENTRY_RMW;
#else
        const char* stated_rmw = nullptr;
#endif
        ::nros_cpp_warn_env_overrides_stated_identity(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), stated_rmw,
            session_name, node_namespace);
        rclcpp::Result r =
            rclcpp::init_in((NROS_ENTRY_LOCATOR)[0] != '\0' ? (NROS_ENTRY_LOCATOR) : nullptr,
                            static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), sn, node_namespace);
        if (!r.ok()) return static_cast<int32_t>(r.raw());
        int32_t rc = setup();
        // "Write what the recorder saw and exit" exactly where the spin is:
        // every component has been constructed and configured by now. Written
        // EVEN WHEN setup failed, and the failure is still the exit code. The
        // census executor is not sized from the contract it checks (issue
        // 1419: `nros_cpp_census_begin` resizes it), so what still stops setup
        // here is code that boots at no sizing -- a constructor's own error,
        // more than 64 callbacks. Discarding the file left the cross configure
        // reading "census missing" (a warning); kept, the CLI marks it
        // incomplete and every check against it refuses.
        if (census) {
            if (rc != 0) detail::report_setup_failed(rc);
            int32_t cr = ::nros_cpp_census_finish(sn);
            (void)rclcpp::shutdown();
            return rc != 0 ? rc : cr;
        }
        if (rc != 0) {
            detail::report_setup_failed(rc);
            (void)rclcpp::shutdown();
            return rc;
        }
        int32_t sc = detail::component_spin_loop();
        (void)rclcpp::shutdown();
        return sc;
    }

    /// Named variant, no namespace. Delegates to the
    /// namespaced overload with `nullptr`, which is the root —
    /// what this overload has always resolved to.
    template <typename Setup>
    static int32_t run_components(const char* session_name, Setup&& setup) {
        return run_components(session_name, nullptr, static_cast<Setup&&>(setup));
    }

    /// Real-executor entry. `setup` (invoked once after
    /// init, before the spin loop) constructs + `configure`s the user's
    /// component objects, which bind their real callbacks on the executor.
    /// `setup` returns 0 on success. No synthesis (the retired ~~`EntryNodeRuntime`~~).
    /// Delegates to the named overload with "node" (the unified default).
    template <typename Setup> static int32_t run_components(Setup&& setup) {
        return run_components("node", nullptr, static_cast<Setup&&>(setup));
    }

    /// Multi-sched-task native entry.
    ///
    /// Delegates to the C-ABI seam `nros_board_native_run_sched_tasks` which opens
    /// ONE RMW session on the boot thread, spawns one `std::thread` per
    /// non-boot sched task (each with a **borrowed** executor sharing the one session),
    /// and runs per-sched-task `setup` + `spin_once` loops at their declared periods.
    ///
    /// `session_name` sets the primary session / node name; NULL or empty →
    /// `"node"` (the unified default). `tiers` must be a non-null array of
    /// `n_sched_tasks` `NativeSchedTaskSpec` entries sorted highest-priority-first (the
    /// codegen emitter produces them in that order). Returns 0 on clean exit
    /// (NROS_ENTRY_SPIN_MS elapsed) or the first non-zero setup / spin code.
    static int32_t run_sched_tasks(const char* session_name, const NativeSchedTaskSpec* sched_tasks,
                                   size_t n_sched_tasks) {
        // Delegates to the namespaced overload with `nullptr`,
        // which is the root: what this arity has always resolved to.
        return run_sched_tasks(session_name, nullptr, sched_tasks, n_sched_tasks);
    }

    /// [`run_sched_tasks`] with the primary session's NAMESPACE.
    ///
    /// `run_components` gained this argument first and the sched-task
    /// path was left out; this closes it. `node_namespace` is what the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`;
    /// NULL or empty means the image declares none, which resolves to the ROOT.
    /// It is the BAKED rung of the boot-config precedence ladder, and this board is
    /// HOSTED, so `$NROS_NODE_NAMESPACE` still outranks it.
    ///
    /// What it names is the SESSION. Each sched task's own nodes carry their own
    /// `(name, namespace, group)` triples in `NativeSchedTaskSpec::groups` (issue
    /// 1172) and are untouched.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks) {
        // NativeSchedTaskSpec and nros_native_sched_task_spec_t have identical layout by
        // construction (same field order, same types, same ABI). The cast is
        // safe; both structs are plain C-compatible aggregates.
        return ::nros_board_native_run_sched_tasks_ns(
            session_name, node_namespace,
            reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks), n_sched_tasks);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage, the
    /// method every RTOS board's `run_sched_tasks` takes.
    ///
    /// `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes; the
    /// generated entry passes a file-scope static sized from the per-build
    /// `NROS_CPP_EXECUTOR_STORAGE_SIZE` and its own sched task count, so every
    /// sched task's executor is linker-placed `.bss` rather than a stack object. A
    /// short stride is refused. See `nros_board_native_run_sched_tasks_in` in
    /// `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride) {
        return ::nros_board_native_run_sched_tasks_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride);
    }

    /// The levels runner a generated hosted entry
    /// calls: each row of `sched_tasks` is one level, a worker thread over the
    /// core's ONE executor (block 0 of `executor_storage`, carved from
    /// `backings` when the build sizes its levels). `task_memory` is NULL on
    /// the host. See `nros_board_native_run_levels_in` in
    /// `<rclc/detail/main.h>`.
    static int32_t run_levels(const char* session_name, const char* node_namespace,
                              const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                              void* executor_storage, size_t storage_stride,
                              const ::nros_sched_task_backing_t* backings,
                              const ::nros_sched_task_memory_t* task_memory,
                              void* scheduler_backing, size_t scheduler_bytes) {
        return ::nros_board_native_run_levels_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, backings, task_memory,
            scheduler_backing, scheduler_bytes);
    }
#ifndef NROS_NO_DEPRECATED_TIER_NAMES
    /// The old name of `run_sched_tasks`, kept one release.
    template <typename... Args>
    NROS_CPP_DEPRECATED_MSG("renamed run_sched_tasks; call that instead")
    static int32_t run_tiers(Args... args) {
        return run_sched_tasks(args...);
    }
#endif
};

/// Embedded (Zephyr) board adapter, the `Board::run()`
/// sibling to `LinuxBoard`.
///
/// **Board granularity decision.** ONE
/// metadata-driven `ZephyrBoard`, not per-board types (one for the FVP
/// AEMv8-R, …). Everything that varies per board — the Zephyr `BOARD` id, the DTS
/// overlay, the default RMW, the `west` runner — is already supplied by
/// the `nano_ros_use_board(<name>)` cmake import + Kconfig at
/// *build* time, so the C++ adapter has nothing board-specific left to
/// specialize at the source level. A per-board C++ type would only
/// duplicate this lifecycle with no behavioural difference. (The design
/// already leaned this way: "single + metadata-driven".)
///
/// Lifecycle (mirrors ASI `actuation_module/src/main.cpp`):
///   `rclcpp::init(domain) → network-wait → register_fn → spin → shutdown`.
///
/// It runs the **same** real-executor loop (`detail::component_spin_loop`)
/// `LinuxBoard` uses — only the lifecycle differs:
///   * domain id is **compile-time** (Kconfig `CONFIG_NROS_*_DOMAIN_ID`),
///     never a runtime env (CLAUDE.md embedded domain-id rule);
///   * a `nros_board_network_wait()` hook runs before init so a board /
///     app can block for DHCP / link-up (default no-op — Zephyr
///     auto-brings-up networking);
///   * the spin loop yields cooperatively each tick (`entry_tick_yield`
///     → `k_yield()`).
// `NROS_ENTRY_LOCATOR` and
// `NROS_ENTRY_DOMAIN_ID` are derived in ONE place, `<rclc/detail/entry_config.h>`,
// which is a C header so the C entry sees the same ladder. This used to be
// two: the ladder below, and `<rclc/detail/app_main.h>` defining both as `""` and `0`
// with no derivation — so a pure-C entry would have compiled, linked, booted
// and dialled nothing. The `#ifndef` guards inside still let a typed carrier
// bake a literal by defining either macro BEFORE this header.
#include "rclc/detail/entry_config.h"

// Runtime locator override (see nros/platform.h). Declared
// here (not via a platform-header include) to keep main.hpp's include surface
// minimal; the symbol is a C-ABI export of the linked platform impl. Returns a
// per-test locator on native_sim (from `-testargs --nros-locator`), else NULL.
extern "C" const char* nros_runtime_locator_override(void);

#ifdef __ZEPHYR__
// Resolve the wall-clock source (`[knobs.clock]`) after the components have
// registered and before the first spin. Defined in the Zephyr module's
// `nros_platform_zephyr_shims.c`, which decides what the image asked for;
// unconditional here for the reason it is unconditional in the sched-task
// entries (`zephyr_run_sched_tasks.c`, `entry_sched_tasks.rs`).
extern "C" void nros_clock_resolve_configured(void);
#endif

class ZephyrBoard {
  public:
    /// Compile-time domain id (CLAUDE.md embedded rule — NOT a runtime env).
    /// Derived in `<rclc/detail/entry_config.h>`, included above; override by
    /// defining `NROS_ENTRY_DOMAIN_ID` before this header.

    /// 4-arg overload: the primary session's NAMESPACE too.
    ///
    /// `node_namespace` is the launch-declared namespace the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`.
    /// `nullptr` or empty means the image declares none, which resolves to the
    /// root — NOT to the empty namespace. It is the BAKED rung of the boot-config
    /// precedence ladder, so a hosted `$NROS_NODE_NAMESPACE` still outranks
    /// it; on this board there is no environment, so it is the answer.
    ///
    /// Before this overload existed, every board here called the 3-arg
    /// `rclcpp::init` and the namespace reached nothing at all: the
    /// blob carried it, `nros_boot_config_namespace` could read it, and no
    /// call site did.
    ///
    /// The generated C++ entry calls THIS overload, with `NROS_ENTRY_LOCATOR`,
    /// `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` and
    /// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name,
                                  const char* node_namespace, Setup&& setup) {
        nros_board_network_wait();
        const char* sn =
            (session_name != nullptr && session_name[0] != '\0') ? session_name : "node";
        // native_sim test parallelism: a per-test
        // `-testargs --nros-locator=<loc>` overrides the build-time-baked locator
        // so each test dials its own ephemeral router. `nros_runtime_locator_override`
        // is non-NULL only on native_sim (nros-platform-zephyr, which every
        // ZephyrBoard image links); real embedded returns NULL and `locator` stands.
        const char* override_loc = nros_runtime_locator_override();
        const char* effective_loc =
            (override_loc != nullptr && override_loc[0] != '\0') ? override_loc : locator;
        rclcpp::Result r = rclcpp::init_in(
            effective_loc, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID), sn, node_namespace);
        if (!r.ok()) return static_cast<int32_t>(r.raw());
        int32_t rc = setup();
        if (rc != 0) {
            detail::report_setup_failed(rc);
            (void)rclcpp::shutdown();
            return rc;
        }
#ifdef __ZEPHYR__
        // Every component has registered and nothing has spun, so nothing is
        // stamped yet and a zenoh-hlc source has every subscription to hear
        // on. The executor's timing then restarts, so the time the resolution
        // took is owed to no timer.
        nros_clock_resolve_configured();
        (void)nros_cpp_executor_restart_timing(::rclcpp::global_handle());
#endif
        int32_t sc = detail::component_spin_loop();
        (void)rclcpp::shutdown();
        return sc;
    }

    /// 3-arg named overload: explicit locator + session name,
    /// no namespace. Delegates to the 4-arg overload with `nullptr` (issue
    /// 1434), which is the root — what this overload has always resolved to.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name, Setup&& setup) {
        return run_components(locator, session_name, nullptr, static_cast<Setup&&>(setup));
    }

    /// Real-executor entry (Zephyr lifecycle), explicit
    /// connect locator. `setup` constructs + `configure`s nodes.
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(const char* locator, Setup&& setup) {
        return run_components(locator, "node", static_cast<Setup&&>(setup));
    }

    /// Locator-less overload — uses the compile-time `NROS_ENTRY_LOCATOR`.
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(Setup&& setup) {
        return run_components(NROS_ENTRY_LOCATOR, "node", static_cast<Setup&&>(setup));
    }

    /// Multi-sched-task Zephyr embedded entry.
    ///
    /// Delegates to `nros_board_zephyr_run_sched_tasks` (defined in nros-board-zephyr,
    /// compiled into the Zephyr `app` library) which opens ONE RMW session on
    /// the caller's thread, spawns one `k_thread` per non-boot sched task (each with a
    /// **borrowed** executor sharing the session), and runs per-sched-task `setup` +
    /// `spin_once` loops at their declared periods. Zephyr owns boot +
    /// networking, so there is no explicit network bring-up.
    ///
    /// `session_name` sets the primary session / node name; NULL or empty →
    /// `"node"`. `sched_tasks` must be a non-null array of `n_sched_tasks` `NativeSchedTaskSpec`
    /// entries sorted highest-priority-first (the codegen emitter produces them
    /// in that order). `locator` and `domain_id` come from `NROS_ENTRY_LOCATOR`
    /// / `NROS_ENTRY_DOMAIN_ID` (compile-time baked by cmake). Never returns on
    /// success (the boot-sched-task spin loop runs forever on embedded firmware).
    static int32_t run_sched_tasks(const char* session_name, const NativeSchedTaskSpec* sched_tasks,
                                   size_t n_sched_tasks) {
        // Delegates to the namespaced overload with `nullptr`,
        // which is the root: what this arity has always resolved to.
        return run_sched_tasks(session_name, nullptr, sched_tasks, n_sched_tasks);
    }

    /// [`run_sched_tasks`] with the primary session's NAMESPACE.
    ///
    /// `run_components` gained this argument first and the sched-task
    /// path was left out; this closes it. `node_namespace` is what the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`;
    /// NULL or empty means the image declares none, which resolves to the ROOT.
    /// There is no environment rung on an RTOS, so the bake IS the answer; the
    /// locator and the domain stay `NROS_ENTRY_LOCATOR` /
    /// `NROS_ENTRY_DOMAIN_ID`, baked by cmake.
    ///
    /// What it names is the SESSION. Each sched task's own nodes carry their own
    /// `(name, namespace, group)` triples in `NativeSchedTaskSpec::groups` (issue
    /// 1172) and are untouched.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks) {
        // NativeSchedTaskSpec and nros_native_sched_task_spec_t have identical layout by
        // construction (same field order, same types, same ABI). The cast is safe.
        return ::nros_board_zephyr_run_sched_tasks_ns(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage.
    ///
    /// `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes,
    /// 8-byte aligned; block `i` is sched task `i`'s executor. The generated entry
    /// passes a file-scope static sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE`
    /// and its own sched task count, so the storage is linker-placed `.bss` rather
    /// than `n_sched_tasks` heap blocks out of `CONFIG_NROS_MEMORY_HEAP_BYTES`. See
    /// `nros_board_zephyr_run_sched_tasks_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride) {
        return ::nros_board_zephyr_run_sched_tasks_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage AND
    /// each sched task's memory (`task_memory[i]` is `sched_tasks[i]`'s thread +
    /// stack, sized from its declared `stack_bytes`; the boot sched task's is
    /// empty). See `nros_board_zephyr_run_sched_tasks_memory_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride,
                                   const ::nros_sched_task_memory_t* task_memory) {
        return ::nros_board_zephyr_run_sched_tasks_memory_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, task_memory);
    }

    /// [`run_sched_tasks`] for a per-sched-task-sized image: `backings[i]` is
    /// sched task `i`'s own executor backing (`NROS_CPP_SCHED_TASK_BACKING_SIZE_<i>` bytes),
    /// and the `storage_stride` blocks hold the contexts. See
    /// `nros_board_zephyr_run_sched_tasks_backed_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride,
                                   const ::nros_sched_task_backing_t* backings,
                                   const ::nros_sched_task_memory_t* task_memory) {
        return ::nros_board_zephyr_run_sched_tasks_backed_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, backings, task_memory);
    }

    /// The levels runner a generated entry calls:
    /// each row of `sched_tasks` is one level, `scheduler_backing` is the entry's
    /// `NROS_CPP_SCHEDULER_BACKING_SIZE_0` static the core's scheduler lives
    /// in, and `backings` is the core executor's levels backing (P9b: one
    /// executor per core, a level is a worker over it), or NULL when the
    /// build sizes none. See `nros_board_zephyr_run_levels_in` in
    /// `<rclc/detail/main.h>`.
    static int32_t run_levels(const char* session_name, const char* node_namespace,
                              const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                              void* executor_storage, size_t storage_stride,
                              const ::nros_sched_task_backing_t* backings,
                              const ::nros_sched_task_memory_t* task_memory,
                              void* scheduler_backing, size_t scheduler_bytes) {
        return ::nros_board_zephyr_run_levels_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, backings, task_memory,
            scheduler_backing, scheduler_bytes);
    }
#ifndef NROS_NO_DEPRECATED_TIER_NAMES
    /// The old name of `run_sched_tasks`, kept one release.
    template <typename... Args>
    NROS_CPP_DEPRECATED_MSG("renamed run_sched_tasks; call that instead")
    static int32_t run_tiers(Args... args) {
        return run_sched_tasks(args...);
    }
#endif
};

/// Embedded NuttX board adapter, sibling to `ZephyrBoard`.
///
/// NuttX brings up `eth0` (virtio-net) during kernel boot **before** the
/// app entry runs (see `nros-board-nuttx-qemu::entry_212n` —
/// "NuttX brings up eth0 during kernel boot before main"), so — like the
/// Zephyr `CONFIG_NET_CONFIG_AUTO_INIT` path — no explicit network wait is
/// needed; the weak `nros_board_network_wait()` default no-op is correct.
///
/// It runs the **same** real-executor loop (`detail::component_spin_loop`)
/// `LinuxBoard` / `ZephyrBoard` use — only the lifecycle differs:
///   * domain id is **compile-time** (`NROS_ENTRY_DOMAIN_ID`, fed from the
///     example's `nano_ros_deploy(DOMAIN_ID …)` → `CONFIG_NROS_DOMAIN_ID`),
///     never a runtime env (CLAUDE.md embedded domain-id rule);
///   * the cooperative `entry_tick_yield()` is a no-op on NuttX (the
///     preemptive scheduler + `spin_once`'s `z_sleep_ms` pacing release the
///     CPU to the zenoh-pico read/lease tasks — see CLAUDE.md
///     `zpico_spin_once` note).
///
/// The bootable ELF *is* the NuttX kernel: the generated entry TU is
/// compiled as `APP_MAIN_CPP` and linked into the kernel by the cargo
/// `nros-nuttx-ffi` build (`nuttx_ffi_build.rs`), driven from the carrier
/// cmake (`nano_ros_node_register` NuttX branch → `nros_platform_link_app`).
// There used to be a THIRD `#ifndef NROS_ENTRY_LOCATOR` here, defining `""` for
// the locator-less `NuttxBoard::run(lambda)` overload, with a comment saying
// "this default only applies if a hand-written entry uses the 1-arg form".
// It could never fire: the ladder above this point in the same header has
// always already defined the macro, so a locator-less NuttX entry inherited
// the Zephyr/XRCE derivation rather than the `""` the comment promised.
// Deleted rather than kept as a belt: an unreachable define that claims a
// value it does not produce is worse than no define at all.

class NuttxBoard {
  public:
    /// 4-arg overload: the primary session's NAMESPACE too.
    ///
    /// `node_namespace` is the launch-declared namespace the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`.
    /// `nullptr` or empty means the image declares none, which resolves to the
    /// root — NOT to the empty namespace. It is the BAKED rung of the boot-config
    /// precedence ladder, so a hosted `$NROS_NODE_NAMESPACE` still outranks
    /// it; on this board there is no environment, so it is the answer.
    ///
    /// Before this overload existed, every board here called the 3-arg
    /// `rclcpp::init` and the namespace reached nothing at all: the
    /// blob carried it, `nros_boot_config_namespace` could read it, and no
    /// call site did.
    ///
    /// The generated C++ entry calls THIS overload, with `NROS_ENTRY_LOCATOR`,
    /// `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` and
    /// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name,
                                  const char* node_namespace, Setup&& setup) {
        nros_board_network_wait();
        const char* sn =
            (session_name != nullptr && session_name[0] != '\0') ? session_name : "node";
        rclcpp::Result r = rclcpp::init_in(locator, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID), sn,
                                           node_namespace);
        if (!r.ok()) return static_cast<int32_t>(r.raw());
        int32_t rc = setup();
        if (rc != 0) {
            detail::report_setup_failed(rc);
            (void)rclcpp::shutdown();
            return rc;
        }
        int32_t sc = detail::component_spin_loop();
        (void)rclcpp::shutdown();
        return sc;
    }

    /// 3-arg named overload: explicit locator + session name,
    /// no namespace. Delegates to the 4-arg overload with `nullptr` (issue
    /// 1434), which is the root — what this overload has always resolved to.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name, Setup&& setup) {
        return run_components(locator, session_name, nullptr, static_cast<Setup&&>(setup));
    }

    /// Run the Entry-pkg lifecycle on a NuttX board with an explicit
    /// connect `locator`. The bootable-ELF carrier
    /// (`nano_ros_node_register` NuttX branch) bakes the locator as a compile
    /// definition on the carrier target, which this macro's `#ifndef` default
    /// below then yields to (the entry TU comes from the
    /// shared pack and reads the MACRO; it used to be a `configure_file`
    /// substitution into a per-family template) because — unlike Zephyr's
    /// `CONFIG_NET_CONFIG_AUTO_INIT` peer discovery — the QEMU slirp guest
    /// must dial the host zenoh router explicitly (`tcp/10.0.2.2:<port>`),
    /// mirroring the Rust `*_entry` pkg's `[…entry] locator = …` bake.
    /// `locator == ""` falls back to backend discovery.
    /// Real-executor entry (NuttX lifecycle, explicit
    /// connect locator). Delegates to 3-arg overload with "node" default.
    template <typename Setup> static int32_t run_components(const char* locator, Setup&& setup) {
        return run_components(locator, "node", static_cast<Setup&&>(setup));
    }

    /// Locator-less overload — uses the compile-time `NROS_ENTRY_LOCATOR`.
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(Setup&& setup) {
        return run_components(NROS_ENTRY_LOCATOR, "node", static_cast<Setup&&>(setup));
    }

    /// Multi-sched-task NuttX embedded entry.
    ///
    /// Delegates to `nros_board_nuttx_run_sched_tasks` (defined in
    /// nros-board-nuttx-qemu, compiled into the NuttX kernel image by the
    /// board's build.rs seam) which opens ONE RMW session on the caller's
    /// thread, spawns one `pthread` per non-boot sched task (each with a **borrowed**
    /// executor sharing the session), and runs per-sched-task `setup` + `spin_once`
    /// loops at their declared periods. NuttX owns boot + networking (eth0 is
    /// up before `app_main`), so there is no explicit network bring-up.
    ///
    /// `session_name` sets the primary session / node name; NULL or empty →
    /// `"node"`. `sched_tasks` must be a non-null array of `n_sched_tasks` `NativeSchedTaskSpec`
    /// entries sorted highest-priority-first (the codegen emitter produces them
    /// in that order). `locator` and `domain_id` come from `NROS_ENTRY_LOCATOR`
    /// / `NROS_ENTRY_DOMAIN_ID` (compile-time baked by cmake). Never returns on
    /// success (the boot-sched-task spin loop runs forever on embedded firmware).
    static int32_t run_sched_tasks(const char* session_name, const NativeSchedTaskSpec* sched_tasks,
                                   size_t n_sched_tasks) {
        // Delegates to the namespaced overload with `nullptr`,
        // which is the root: what this arity has always resolved to.
        return run_sched_tasks(session_name, nullptr, sched_tasks, n_sched_tasks);
    }

    /// [`run_sched_tasks`] with the primary session's NAMESPACE.
    ///
    /// `run_components` gained this argument first and the sched-task
    /// path was left out; this closes it. `node_namespace` is what the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`;
    /// NULL or empty means the image declares none, which resolves to the ROOT.
    /// There is no environment rung on an RTOS, so the bake IS the answer; the
    /// locator and the domain stay `NROS_ENTRY_LOCATOR` /
    /// `NROS_ENTRY_DOMAIN_ID`, baked by cmake.
    ///
    /// What it names is the SESSION. Each sched task's own nodes carry their own
    /// `(name, namespace, group)` triples in `NativeSchedTaskSpec::groups` (issue
    /// 1172) and are untouched.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks) {
        // NativeSchedTaskSpec and nros_native_sched_task_spec_t have identical layout by
        // construction (same field order, same types, same ABI). The cast is safe.
        return ::nros_board_nuttx_run_sched_tasks_ns(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage, the
    /// method `ZephyrBoard::run_sched_tasks` took first.
    ///
    /// `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes,
    /// 8-byte aligned; block 0 is the boot sched task's executor. The generated entry
    /// passes a file-scope static sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE`
    /// and its own sched task count, so the storage is linker-placed `.bss` rather
    /// than `n_sched_tasks` blocks out of the NuttX heap. The linked library refuses a block
    /// smaller than this build's executor. See
    /// `nros_board_nuttx_run_sched_tasks_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride) {
        return ::nros_board_nuttx_run_sched_tasks_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride);
    }

    /// The levels runner a generated entry calls:
    /// each row of `sched_tasks` is one level over the core's ONE executor, the
    /// least urgent adopted on the calling thread and every other a SCHED_FIFO
    /// pthread on `task_memory[i]`'s stack. See
    /// `nros_board_nuttx_run_levels_in` in `<rclc/detail/main.h>`.
    static int32_t run_levels(const char* session_name, const char* node_namespace,
                              const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                              void* executor_storage, size_t storage_stride,
                              const ::nros_sched_task_backing_t* backings,
                              const ::nros_sched_task_memory_t* task_memory,
                              void* scheduler_backing, size_t scheduler_bytes) {
        return ::nros_board_nuttx_run_levels_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, backings, task_memory,
            scheduler_backing, scheduler_bytes);
    }
#ifndef NROS_NO_DEPRECATED_TIER_NAMES
    /// The old name of `run_sched_tasks`, kept one release.
    template <typename... Args>
    NROS_CPP_DEPRECATED_MSG("renamed run_sched_tasks; call that instead")
    static int32_t run_tiers(Args... args) {
        return run_sched_tasks(args...);
    }
#endif
};

/// Azure RTOS ThreadX board adapter (C/C++ declarative components
/// on threadx-linux + bare-metal riscv64), routing the typed entry to
/// the real executor.
///
/// Lifecycle-identical to [`NuttxBoard`]: by the time this runs we are
/// **already inside the ThreadX application thread** (the board's C
/// `startup.c::main` called `tx_kernel_enter()` and the app thread dispatches
/// to the typed entry's `app_main`), and NetX Duo is already up — so
/// `run_components` MUST NOT enter the kernel. It brings the nros runtime online
/// and spins the real executor: `nros_board_network_wait()` (weak no-op — NetX is up at
/// boot) → `rclcpp::init` → `setup` (constructs the component + `configure(node)`
/// binds real callbacks) → `detail::component_spin_loop` → `shutdown`.
///
/// Domain id is `NROS_ENTRY_DOMAIN_ID` (embedded: compile-time, never env —
/// CLAUDE.md). (The retired synthesizing-interpreter `run(register_fn)` overload
/// is dropped.)
class ThreadxBoard {
  public:
    /// 4-arg overload: the primary session's NAMESPACE too.
    ///
    /// `node_namespace` is the launch-declared namespace the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`.
    /// `nullptr` or empty means the image declares none, which resolves to the
    /// root — NOT to the empty namespace. It is the BAKED rung of the boot-config
    /// precedence ladder, so a hosted `$NROS_NODE_NAMESPACE` still outranks
    /// it; on this board there is no environment, so it is the answer.
    ///
    /// Before this overload existed, every board here called the 3-arg
    /// `rclcpp::init` and the namespace reached nothing at all: the
    /// blob carried it, `nros_boot_config_namespace` could read it, and no
    /// call site did.
    ///
    /// The generated C++ entry calls THIS overload, with `NROS_ENTRY_LOCATOR`,
    /// `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` and
    /// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name,
                                  const char* node_namespace, Setup&& setup) {
        nros_board_network_wait();
        const char* sn =
            (session_name != nullptr && session_name[0] != '\0') ? session_name : "node";
        rclcpp::Result r = rclcpp::init_in(locator, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID), sn,
                                           node_namespace);
        if (!r.ok()) return static_cast<int32_t>(r.raw());
        int32_t rc = setup();
        if (rc != 0) {
            detail::report_setup_failed(rc);
            (void)rclcpp::shutdown();
            return rc;
        }
        int32_t sc = detail::component_spin_loop();
        (void)rclcpp::shutdown();
        return sc;
    }

    /// 3-arg named overload: explicit locator + session name,
    /// no namespace. Delegates to the 4-arg overload with `nullptr` (issue
    /// 1434), which is the root — what this overload has always resolved to.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name, Setup&& setup) {
        return run_components(locator, session_name, nullptr, static_cast<Setup&&>(setup));
    }

    /// Real-executor entry (ThreadX lifecycle, explicit locator).
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(const char* locator, Setup&& setup) {
        return run_components(locator, "node", static_cast<Setup&&>(setup));
    }

    /// Locator-less overload — uses the compile-time `NROS_ENTRY_LOCATOR`.
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(Setup&& setup) {
        return run_components(NROS_ENTRY_LOCATOR, "node", static_cast<Setup&&>(setup));
    }
};

/// Bare-metal board adapter (C/C++ component
/// packages on a board with no RTOS, e.g. mps2-an385).
///
/// The board crate's Rust startup owns reset; its C-ABI start
/// (`nros_board_<board>_start`, called from the board overlay's `main`) brings
/// the network up and then calls the typed entry's `app_main`. So, as on
/// ThreadX, `run_components` runs inside an environment that is already up and
/// enters no kernel: the lifecycle is [`ThreadxBoard`]'s line for line, and
/// nothing in it names a kernel.
using BaremetalBoard = ThreadxBoard;

/// FreeRTOS board adapter (C/C++ declarative
/// components on the QEMU MPS2-AN385 + lwIP stack), routing the typed entry to
/// the real executor.
///
/// Lifecycle-identical to [`NuttxBoard`]: by the time this runs we are
/// **already inside the FreeRTOS application task** (the board's C `startup.c`
/// `_start` spawned the `app` task + called `vTaskStartScheduler()`, and that
/// task's `app_task_entry` brought up LAN9118 + lwIP, the network poll task, the
/// log writer, and the zenoh-pico read/lease task config BEFORE dispatching to
/// the typed entry's `app_main`). So the network is up and the kernel is
/// running — `run_components` MUST NOT enter the kernel. It brings the nros
/// runtime online and spins the real executor: `nros_board_network_wait()` (weak no-op — the
/// startup task already waited on the netif) → `rclcpp::init` → `setup` (constructs
/// the component + `configure(node)` binds real callbacks) →
/// `detail::component_spin_loop` → `shutdown`.
///
/// Domain id is `NROS_ENTRY_DOMAIN_ID` (embedded: compile-time, never env —
/// CLAUDE.md). The connect locator is baked into the generated entry TU by the
/// carrier (QEMU slirp guest dials the host zenoh router at `tcp/10.0.2.2:<port>`).
/// TYPED-only: the retired synthesizing-interpreter `run(register_fn)` overload
/// is not provided, matching [`ThreadxBoard`].
class FreertosBoard {
  public:
    /// 4-arg overload: the primary session's NAMESPACE too.
    ///
    /// `node_namespace` is the launch-declared namespace the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`.
    /// `nullptr` or empty means the image declares none, which resolves to the
    /// root — NOT to the empty namespace. It is the BAKED rung of the boot-config
    /// precedence ladder, so a hosted `$NROS_NODE_NAMESPACE` still outranks
    /// it; on this board there is no environment, so it is the answer.
    ///
    /// Before this overload existed, every board here called the 3-arg
    /// `rclcpp::init` and the namespace reached nothing at all: the
    /// blob carried it, `nros_boot_config_namespace` could read it, and no
    /// call site did.
    ///
    /// The generated C++ entry calls THIS overload, with `NROS_ENTRY_LOCATOR`,
    /// `nros_boot_config_node_name(&NROS_BOOT_CONFIG)` and
    /// `nros_boot_config_namespace(&NROS_BOOT_CONFIG)`.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name,
                                  const char* node_namespace, Setup&& setup) {
        nros_board_network_wait();
        const char* sn =
            (session_name != nullptr && session_name[0] != '\0') ? session_name : "node";
        rclcpp::Result r = rclcpp::init_in(locator, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID), sn,
                                           node_namespace);
        if (!r.ok()) return static_cast<int32_t>(r.raw());
        int32_t rc = setup();
        if (rc != 0) {
            detail::report_setup_failed(rc);
            (void)rclcpp::shutdown();
            return rc;
        }
        int32_t sc = detail::component_spin_loop();
        (void)rclcpp::shutdown();
        return sc;
    }

    /// 3-arg named overload: explicit locator + session name,
    /// no namespace. Delegates to the 4-arg overload with `nullptr` (issue
    /// 1434), which is the root — what this overload has always resolved to.
    template <typename Setup>
    static int32_t run_components(const char* locator, const char* session_name, Setup&& setup) {
        return run_components(locator, session_name, nullptr, static_cast<Setup&&>(setup));
    }

    /// Real-executor entry (FreeRTOS lifecycle, explicit locator).
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(const char* locator, Setup&& setup) {
        return run_components(locator, "node", static_cast<Setup&&>(setup));
    }

    /// Locator-less overload — uses the compile-time `NROS_ENTRY_LOCATOR`.
    /// Delegates to 3-arg overload with "node" default session name.
    template <typename Setup> static int32_t run_components(Setup&& setup) {
        return run_components(NROS_ENTRY_LOCATOR, "node", static_cast<Setup&&>(setup));
    }

    /// Multi-sched-task FreeRTOS embedded entry.
    ///
    /// Delegates to `nros_board_freertos_run_sched_tasks` (defined in nros-board-freertos)
    /// which opens ONE RMW session on the caller's task, spawns one FreeRTOS task
    /// per non-boot sched task (each with a **borrowed** executor sharing the session),
    /// and runs per-sched-task `setup` + `spin_once` loops at their declared periods.
    ///
    /// `session_name` sets the primary session / node name; NULL or empty → `"node"`.
    /// `sched_tasks` must be a non-null array of `n_sched_tasks` `NativeSchedTaskSpec` entries
    /// sorted highest-priority-first (the codegen emitter produces them in that order). `locator`
    /// and `domain_id` come from `NROS_ENTRY_LOCATOR` / `NROS_ENTRY_DOMAIN_ID` (compile-time baked
    /// by cmake). Never returns on success (the boot-sched-task spin loop runs forever on embedded
    /// firmware).
    static int32_t run_sched_tasks(const char* session_name, const NativeSchedTaskSpec* sched_tasks,
                                   size_t n_sched_tasks) {
        // Delegates to the namespaced overload with `nullptr`,
        // which is the root: what this arity has always resolved to.
        return run_sched_tasks(session_name, nullptr, sched_tasks, n_sched_tasks);
    }

    /// [`run_sched_tasks`] with the primary session's NAMESPACE.
    ///
    /// `run_components` gained this argument first and the sched-task
    /// path was left out; this closes it. `node_namespace` is what the generated entry
    /// reads out of `.nros_boot_config` with `nros_boot_config_namespace()`;
    /// NULL or empty means the image declares none, which resolves to the ROOT.
    /// There is no environment rung on an RTOS, so the bake IS the answer; the
    /// locator and the domain stay `NROS_ENTRY_LOCATOR` /
    /// `NROS_ENTRY_DOMAIN_ID`, baked by cmake.
    ///
    /// What it names is the SESSION. Each sched task's own nodes carry their own
    /// `(name, namespace, group)` triples in `NativeSchedTaskSpec::groups` (issue
    /// 1172) and are untouched.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks) {
        // NativeSchedTaskSpec and nros_native_sched_task_spec_t have identical layout by
        // construction (same field order, same types, same ABI). The cast is safe.
        return ::nros_board_freertos_run_sched_tasks_ns(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage, the
    /// method `ZephyrBoard::run_sched_tasks` took first.
    ///
    /// `executor_storage` is `n_sched_tasks` blocks of `storage_stride` bytes,
    /// 8-byte aligned; block 0 is the boot sched task's executor. The generated entry
    /// passes a file-scope static sized from `NROS_CPP_EXECUTOR_STORAGE_SIZE`
    /// and its own sched task count, so the storage is linker-placed `.bss` rather
    /// than `n_sched_tasks` blocks out of heap_4. The linked library refuses a block
    /// smaller than this build's executor. See
    /// `nros_board_freertos_run_sched_tasks_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride) {
        return ::nros_board_freertos_run_sched_tasks_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride);
    }

    /// [`run_sched_tasks`] over CALLER-SUPPLIED executor storage AND
    /// each sched task's memory (`task_memory[i]` is `sched_tasks[i]`'s stack + TCB;
    /// the boot sched task's is empty). Every spawned sched task is `xTaskCreateStatic`d
    /// over the entry's statics, so no sched task stack comes out of heap_4. See
    /// `nros_board_freertos_run_sched_tasks_memory_in` in `<rclc/detail/main.h>`.
    static int32_t run_sched_tasks(const char* session_name, const char* node_namespace,
                                   const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                                   void* executor_storage, size_t storage_stride,
                                   const ::nros_sched_task_memory_t* task_memory) {
        return ::nros_board_freertos_run_sched_tasks_memory_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, task_memory);
    }

    /// The levels runner a generated entry calls:
    /// each row of `sched_tasks` is one level over the core's ONE executor, the
    /// least urgent adopted on the calling task and every other a worker
    /// task on `task_memory[i]`. See `nros_board_freertos_run_levels_in` in
    /// `<rclc/detail/main.h>`.
    static int32_t run_levels(const char* session_name, const char* node_namespace,
                              const NativeSchedTaskSpec* sched_tasks, size_t n_sched_tasks,
                              void* executor_storage, size_t storage_stride,
                              const ::nros_sched_task_backing_t* backings,
                              const ::nros_sched_task_memory_t* task_memory,
                              void* scheduler_backing, size_t scheduler_bytes) {
        return ::nros_board_freertos_run_levels_in(
            NROS_ENTRY_LOCATOR, static_cast<uint8_t>(NROS_ENTRY_DOMAIN_ID_C_ABI), session_name,
            node_namespace, reinterpret_cast<const ::nros_native_sched_task_spec_t*>(sched_tasks),
            n_sched_tasks, executor_storage, storage_stride, backings, task_memory,
            scheduler_backing, scheduler_bytes);
    }
#ifndef NROS_NO_DEPRECATED_TIER_NAMES
    /// The old name of `run_sched_tasks`, kept one release.
    template <typename... Args>
    NROS_CPP_DEPRECATED_MSG("renamed run_sched_tasks; call that instead")
    static int32_t run_tiers(Args... args) {
        return run_sched_tasks(args...);
    }
#endif
};

/// Back-compat spelling. C++ users write the board type BY HAND
/// in `NROS_MAIN(::rclcpp::board::NativeBoard, …)`, so unlike the Rust-side
/// rename (which the codegen emitter follows automatically) this one is a
/// source-breaking change for hand-written entries. The alias keeps them
/// compiling; `LinuxBoard` is the spelling to write.
using NativeBoard = LinuxBoard;

} // namespace board
} // namespace rclcpp

// `NROS_MAIN(<Board>, "<launch_spec>")` declarative
// marker. Expands to a sentinel TU-local symbol so the cmake fn can
// detect macro presence (via `target_compile_definitions` or the
// compiled-out-but-still-elf-visible `__nros_entry_macro_present`
// symbol). The cmake fn body owns the actual codegen —
// the macro is doc/IDE shape only.
//
// Usage:
//
//   #include <rclcpp/detail/main.hpp>
//   NROS_MAIN(::rclcpp::board::LinuxBoard, "demo_bringup:system.launch.xml")
//
// Putting it in a user TU is OPTIONAL. The generated TU (emitted by
// `nano_ros_entry(LAUNCH …)`) carries the canonical `int main()` body
// regardless; the macro is purely a hint for tooling and IDEs that
// parse the source.
#define NROS_MAIN(BoardType, LaunchSpec)                                                           \
    extern "C" const unsigned char __nros_entry_macro_present = 1;                                 \
    static_assert(sizeof(LaunchSpec) > 1, "NROS_MAIN: launch spec must be a non-empty literal")

#endif // NROS_RCLCPP_DETAIL_MAIN_HPP
