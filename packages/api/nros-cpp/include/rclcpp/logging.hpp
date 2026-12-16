// nros-cpp: lightweight logging macros
// Freestanding C++ — no STL, opt-in to stdio via NROS_CPP_STD or
// hosted-build detection.

/**
 * @file log.hpp
 * @ingroup grp_misc
 * @brief `NROS_INFO` / `NROS_WARN` / `NROS_ERROR` /
 *        `NROS_DEBUG` printf-style log macros.
 *
 * Routes through a single configurable sink. By default, on hosted
 * builds (`__STDC_HOSTED__` or `NROS_CPP_STD` defined) the sink
 * writes to `stderr` with a `[level] file:line — fmt…` prefix.
 * Freestanding builds route through `nros_log`'s C ABI
 * (`rclc_log_emit_fmt_at` on the default logger), which reaches
 * `LOG_ERR`/`printk` on Zephyr and the per-platform sink on every other
 * `no_std` target. They used to compile to a no-op, so a
 * freestanding image's `report_component_failure` line — the only thing
 * naming the node and call that failed — never appeared.
 *
 * Override the sink with `#define NROS_LOG_SINK(level, file, line, fmt, ...)`
 * before including this header (or via `-DNROS_LOG_SINK=…`) to
 * route through `defmt`, semihosting, Zephyr's `LOG_INF`, etc. A TU that
 * links no nros library at all (so `nros_log_*` would not resolve) defines
 * `NROS_LOG_SINK_DISCARD` to get the old compile-away no-op.
 *
 * The macros take a `printf`-style format string + variadic
 * arguments. They evaluate `fmt` and the variadics exactly once.
 */

#ifndef NROS_RCLCPP_LOGGING_HPP
#define NROS_RCLCPP_LOGGING_HPP

#ifndef NROS_LOG_SINK
#if defined(NROS_CPP_STD) || (__STDC_HOSTED__ + 0) // hosted-family: hosted-console
#include <cstdio>
// <stdio.h> + unqualified `::fprintf`: `<cstdio>` need not put
// the C names in `std` on a freestanding libstdc++, and `std::fprintf` then fails.
#include <stdio.h>
#define NROS_LOG_SINK(level, file, line, ...)                                                      \
    do {                                                                                           \
        ::fprintf(stderr, "[" level "] %s:%d ", (file), (line));                                   \
        ::fprintf(stderr, __VA_ARGS__);                                                            \
        ::fputc('\n', stderr);                                                                     \
    } while (0)
#elif defined(NROS_LOG_SINK_DISCARD)
#define NROS_LOG_SINK(level, file, line, ...) ((void)(level), (void)(file), (void)(line))
#else
// Freestanding default: the `nros_log` C ABI, which every nros-cpp image
// links (the staticlib bundles nros-c) and which `ensure_default_sinks()`
// wires to the platform console. `level` is the literal the
// family passes ("ERROR", …); `sink_severity` maps it without string
// compares beyond the first byte.
#include <rclc/log.h>
namespace rclcpp {
namespace detail {
constexpr rcl_log_severity_t sink_severity(const char* level) {
    return level[0] == 'E'   ? RCLC_LOG_SEVERITY_ERROR
           : level[0] == 'W' ? RCLC_LOG_SEVERITY_WARN
           : level[0] == 'I' ? RCLC_LOG_SEVERITY_INFO
           : level[0] == 'D' ? RCLC_LOG_SEVERITY_DEBUG
                             : RCLC_LOG_SEVERITY_ERROR;
}
} // namespace detail
} // namespace rclcpp
#if NROS_LOG_COMPACT
// The compact call site places its own `__FILE__` / `__LINE__`, which every
// caller passes here anyway.
#define NROS_LOG_SINK(level, file, line, ...)                                                      \
    RCLC_LOG_AT_(::rclc_log_default_logger(), ::rclcpp::detail::sink_severity(level), __VA_ARGS__)
#else
#define NROS_LOG_SINK(level, file, line, ...)                                                      \
    ::rclc_log_emit_fmt_at(::rclc_log_default_logger(), ::rclcpp::detail::sink_severity(level),    \
                           (file), static_cast<uint32_t>(line), __VA_ARGS__)
#endif
#endif
#endif

/// Print an INFO-level log line.
#define NROS_INFO(...) NROS_LOG_SINK("INFO", __FILE__, __LINE__, __VA_ARGS__)
/// Print a WARN-level log line.
#define NROS_WARN(...) NROS_LOG_SINK("WARN", __FILE__, __LINE__, __VA_ARGS__)
/// Print an ERROR-level log line.
#define NROS_ERROR(...) NROS_LOG_SINK("ERROR", __FILE__, __LINE__, __VA_ARGS__)
/// Print a DEBUG-level log line. Compiled out when `NDEBUG` is set.
#ifdef NDEBUG
#define NROS_DEBUG(...) ((void)0)
#else
#define NROS_DEBUG(...) NROS_LOG_SINK("DEBUG", __FILE__, __LINE__, __VA_ARGS__)
#endif

/* ---- node-/logger-keyed surface ----
 *
 * The macros above are legacy — file:line-prefixed
 * stderr printf with no per-logger routing. The macros below carry
 * a Logger handle through to the dispatcher
 * (`rclc_log_emit_fmt` → per-platform sinks, see
 * `<nros/platform.h>` for the ABI).
 *
 * Obtain the handle from a Node via `node.get_logger()`:
 *
 * ```cpp
 * rclcpp::Node node;
 * RCLCPP_TRY(rclcpp::create_node(node, "my_node"));
 * auto logger = node.get_logger();
 * RCLC_LOG_INFO(logger, "started; domain=%u", 42);
 * ```
 *
 * Below-threshold filtering happens runtime-side via the
 * `nros_log::Logger`'s `set_level`, under the image's compile-time ceiling,
 * the `NROS_LOG_MAX_LEVEL` knob (it replaced the
 * `nros-log/max-level-*` Cargo features). Both are applied in the Rust facade
 * this header's macros reach, so a C++ record below the ceiling is refused
 * there rather than compiled out. */

/* `<rclc/log.h>` already defines the six level macros
 * (`RCLC_LOG_TRACE` … `RCLC_LOG_FATAL`) — include it here so C++
 * call sites pick up the same definitions without re-emitting
 * them (would trigger -Wmacro-redefined on identical-but-redeclared
 * macros). */
#include <rclc/log.h>

// ============================================================================
// rclcpp:: — the ROS 2 spelling
// ============================================================================
//
// These names used to live in `nros/rclcpp_compat.hpp`, a separate source-compat
// shim a ported file had to be force-included with. The adoption rule
// (replace, with an alias as the migration step) makes the ROS 2 spelling a FIRST-CLASS name
// declared by the API headers themselves, at which point the shim has nothing
// left to bridge and dissolves by construction. The `nros::`
// spelling is retired.
//
// This header carries the REFUSAL VOCABULARY as well as the logging surface,
// and the two belong together for a reason the adoption rule states: a REFUSE-LOUD name
// EMITS NO CODE — it is a diagnostic, and this is nano-ros's diagnostic header.
// It is also the only header the umbrella pulls before everything else while
// including nothing of ours, so `qos.hpp`, `options.hpp`, `service.hpp` and the
// umbrella can all reach one definition of `refuse` without a cycle and without
// a second spelling of "dependent false".

// `<string>` for `rclcpp::get_logger(const std::string&)` and `<sstream>` for
// the `_STREAM` family. Gated: this header is reachable from a `no_std` C++
// build with a minimal libcpp, where neither exists — and from a
// `-ffreestanding` build against a FULL libstdc++, which has both files and
// refuses to be included from either. When they are absent the names below
// simply do not exist, which is what a freestanding target should see; the
// un-gated half (the refusal vocabulary, `Logger`, the printf-style macros)
// still reaches it.
//
// Worth knowing where this sits: `qos.hpp` includes this header and every
// entity header includes `qos.hpp`, so the `_STREAM` family's `<sstream>` is on
// the transitive include path of every freestanding TU in the API.
#include "rclcpp/detail/std_detect.hpp"

// `Logger::set_level` reports through the house channel.
// Acyclic by inspection: `result.hpp` includes `<cstdint>`, `rclcpp/detail/traits.hpp`
// (which includes nothing) and a `NROS_CPP_STD`-gated `<cstdio>`, and neither
// reaches back here.
#include "rclcpp/result.hpp"
#include "rclcpp/fixed_string.hpp"
// `LogStream::format` below renders one value with `snprintf`. It used to get
// <stdio.h> through <rclc/log.h>, which is freestanding now (the C
// API's public headers need no libc); the C++ binding's freestanding surface
// still has the target C library's <stdio.h> (every probe in `check cpp`
// supplies one), so name it here rather than inherit it.
#include <stdio.h>

namespace rclcpp {

// --- REFUSE-LOUD infrastructure ---------------------------
//
// The adoption rule:
//
//   An upstream name may be adopted only if its observable contract is the
//   same, or strictly weaker in a documented, non-inverting way. A contract
//   that inverts, or silently drops data or configuration, must fail to
//   COMPILE. Never compile and differ.
//
// A refusal is per-CONCEPT, not per-symbol — the ten inert `NodeOptions`
// accessors share ONE message. The name EXISTS rather than being absent,
// because `no member named 'use_intra_process_comms'` is honest and teaches
// nothing, while a diagnostic that names the constraint AND the nano-ros
// alternative is the migration, delivered at the point of failure.
//
// Why a dependent `static_assert` and not `= delete`: these headers are parsed
// as C++14 (`just check cpp` compiles them and their probes with `-std=c++14`),
// where a deleted function carries NO message — `= delete("reason")` is C++26.
// A `static_assert` inside a template body fires on INSTANTIATION, so the name
// stays declarable and only USING it fails, with the full text attached.
namespace detail {

/// Dependent `false`. `static_assert(refuse<T>::value, …)` in a template body
/// is ill-formed only once that template is instantiated — which is exactly
/// "the name exists, calling it fails".
///
/// ONE definition, reached by every refusal in the C++ API: `qos.hpp`'s
/// `SystemDefaultsQoS`, `options.hpp`'s `NodeOptions` accessors, and the
/// shared_ptr service/client callback overloads on `rclcpp::Node` in `nros.hpp`.
template <typename T> struct refuse {
    static const bool value = false;
};

} // namespace detail

} // namespace rclcpp

// The diagnostics are macros so one literal backs every site that shares a
// concept (C++14 `static_assert` takes a string LITERAL, not a constexpr
// variable, so a `constexpr const char*` cannot be used here). They live
// together because they are one vocabulary; each is USED in the header that
// declares the name it refuses.
//
// Every one of them contains the marker `REFUSED by nano-ros`, which is what
// `just check cpp`'s expected-failure lane greps for: an expected-failure
// compile cannot tell "the refusal fired" from "the file is not there", so the
// exit code alone proves nothing.

// Parameters and remaps come from the launch file.
#define NROS_RCLCPP_REFUSE_NODE_OPTIONS                                                            \
    "rclcpp::NodeOptions' option setters and getters are REFUSED by nano-ros. "                    \
    "Each one used to store its argument in a private field that "                                 \
    "NOTHING read and return *this, so the idiomatic chained call compiled and configured "        \
    "nothing -- a silent drop of configuration, which the compile-or-conform rule requires to "    \
    "fail to compile instead. nano-ros resolves parameters and remaps from the LAUNCH FILE "       \
    "at BUILD time -- `nros configure` projects them into the generated entry as "                 \
    "nros_cpp_declare_remap / nros_cpp_declare_param calls, not into the process "                 \
    "environment; it has no runtime ComponentManager, no intra-process transport and "             \
    "no topic statistics collector, and its /rosout bridge is explicit, not automatic "            \
    "(rclcpp::rosout::Publisher in <rclcpp/rosout.hpp>), so there is nothing for these knobs to "  \
    "switch. "                                                                                     \
    "Use: node->declare_parameter<T>(name, default) for parameter overrides; the launch file "     \
    "for remaps; and drop the option chain. `rclcpp::NodeOptions{}` itself still constructs, so "  \
    "the `::rclcpp::Node(name, options)` constructor shape a composable node needs keeps "         \
    "compiling."

// The RUNTIME refusal for a `--ros-args` token nano-ros cannot honour. Issue
// 1303: SHORT, because it is said through `rclcpp::detail::say_refused`, which
// refuses at compile time to emit anything longer than
// `rclcpp::detail::RUNTIME_REFUSAL_MAX` (a longer body is DROPPED by
// `nros_log`, not truncated). The refused token itself is printed on the line
// before it. The full honoured and refused sets live where a reader looks
// them up: the `cpp:init` ledger row, and the Rust twin
// `REFUSE_INIT_ARGS` in `packages/api/nros/src/init.rs`.
#define NROS_RCLCPP_REFUSE_INIT_ARGV                                                               \
    "--ros-args carries an argument nano-ros cannot honour. Honoured: -r/--remap; "                \
    "-p/--params-file with a parameter store. A configured image bakes both."

// Runtime, like `NROS_RCLCPP_REFUSE_INIT_ARGV` above
// and for the same reason: only the VALUE carries the defect, so the earliest
// point loudness is available is the call. Prose tail only — the verb, the
// name and the code are printed on the line before it by
// `rclcpp::detail::abort_failed_create`. Short for the same reason as the
// text above; why aborting is the loudest honest answer is
// argued on `require_created` in `rclcpp/rclcpp.hpp`. No exceptions.
// user-surface: table
#define NROS_RCLCPP_ABORT_FAILED_CREATE                                                            \
    "Upstream throws here; nano-ros has no exceptions, so it aborts. To handle it, "               \
    "use the Result form: node.create_publisher(pub, topic, qos)."

// `rclcpp::SyncParametersClient`: another node's parameters, over services.
#define NROS_RCLCPP_REFUSE_PARAMETERS_CLIENT                                                       \
    "rclcpp::SyncParametersClient is REFUSED by nano-ros: there is no parameter-services CLIENT. " \
    "A nano-ros node serves its own parameters and is set from baked config or a launch "          \
    "file, and a client that blocks on its own spin cannot run on a single-threaded executor. "    \
    "Read the value where it is declared (Node::get_parameter), or pass it in the launch file."

#define NROS_RCLCPP_REFUSE_SYSTEM_DEFAULTS_QOS                                                     \
    "rclcpp::SystemDefaultsQoS is REFUSED by nano-ros. Upstream's "                                \
    "rmw_qos_profile_system_default names NO concrete policy: every field is a sentinel meaning "  \
    "'let the RMW decide', and the two reference RMWs resolve the depth sentinel differently "     \
    "(rmw_cyclonedds_cpp -> KEEP_LAST 1, rmw_zenoh_cpp -> 42). rclcpp::QoS has no sentinel, "      \
    "deliberately: the backend is linked at build time, so there is no middleware to defer to. "   \
    "Any value this could return would be a concrete profile wearing the name of an absent one, "  \
    "and it used to return QoS(10) -- which is rmw_qos_profile_DEFAULT, a different upstream "     \
    "profile. Name the policy you want: rclcpp::QoS(10) for the ROS default, "                     \
    "rclcpp::SensorDataQoS(), rclcpp::ServicesQoS(), or rclcpp::QoS().best_effort().keep_last(1)."

// The one clock `RCLCPP_*_THROTTLE` cannot measure a window on: an INVALID
// one (built with `RCL_CLOCK_UNINITIALIZED`), whose `now()` reads zero forever.
// Upstream logs an error and then lets every record through. This does not:
// on an embedded target a throttled site is usually a hot loop, and letting
// it through floods the console and the transport. The site is measured on
// the platform's monotonic clock instead, and says so once.
// Kept under `RUNTIME_REFUSAL_MAX`.
#define NROS_RCLCPP_REFUSE_THROTTLE_CLOCK_RUNTIME                                                  \
    "RCLCPP_*_THROTTLE: the clock is invalid, so this site is throttled on the platform's "        \
    "monotonic clock. Pass a valid clock, e.g. *get_clock()."

// ONE concept: "spin until work arrives, with no
// budget". It backs BOTH halves of `Executor::spin_once`'s loudness, because
// both are the same request written two ways — the no-argument form (upstream's
// default IS -1) and an explicit negative timeout. The first is knowable from
// the SIGNATURE, so it is a `static_assert`; the second only from the VALUE, so
// it is a loud return at the call. The
// busy loop is thin-wrapper violation class 2; the ready set is computed once per cycle.
#define NROS_RCLCPP_REFUSE_UNBOUNDED_SPIN                                                          \
    "an UNBOUNDED rclcpp::Executor::spin_once is REFUSED by nano-ros. "                            \
    "Upstream's spin_once(timeout = -1) BLOCKS INDEFINITELY and executes ONE "                     \
    "ready item. nano-ros takes a millisecond budget and returns when it expires. Nothing here "   \
    "can block forever: building that out of this call would be a polling loop inside the "        \
    "wrapper, a busy loop no budget bounds -- the loop belongs Rust-side, where `spin()` "         \
    "already is. Two silent differences used to live here: the no-argument form substituted a "    \
    "10 ms budget nobody chose, and a -1 was clamped to 0, so the call POLLED where upstream "     \
    "blocks. NAME YOUR BUDGET: spin_once(10) sleeps up to 10 ms and then returns; spin_once(0) "   \
    "is upstream's spin_some -- drain what is ready, never wait; spin() blocks until cancel(). "   \
    "ENVELOPE, unchanged by this refusal: our spin_once DRAINS every ready arena entry "           \
    "(it computes the ready set once) where upstream executes the next one; "                      \
    "that is `cpp:Executor::spin_some`'s open question, not this one."

// The RUNTIME form of the same refusal, for `spin_once(-1)`. SHORT because it
// has to be: `nros_log`'s format buffer drops a body that does not fit rather
// than truncating it (see `rclcpp::detail::RUNTIME_REFUSAL_MAX`, which enforces
// the bound). It still names the constraint and the alternative; the long text
// above is what the compiler prints for the no-argument form.
#define NROS_RCLCPP_REFUSE_UNBOUNDED_SPIN_RUNTIME                                                  \
    "spin_once(negative) REFUSED by nano-ros: no unbounded spin. Use "                             \
    "spin_once(0) to drain, spin_once(ms) to wait, spin() until cancel()."

// ONE concept, TWO call sites: `Client::wait_for_service`
// and `rclcpp_action::Client::wait_for_action_server` had the identical defect
// (a 5000 ms default standing in for upstream's -1), so they share the message.
// No unbounded wait.
#define NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT                                                          \
    "an UNBOUNDED wait_for_service / wait_for_action_server is REFUSED by nano-ros. "              \
    "Upstream's default timeout is -1, which means WAIT FOREVER. "                                 \
    "These helpers drive the executor cooperatively while they probe, and that is why it "         \
    "cannot be unbounded: a wait that never returns starves every other entity on a "              \
    "single-threaded transport. The budget is an unsigned millisecond count, so there is no "      \
    "value to port -1 to either. The no-argument form used to substitute 5000 ms -- a budget "     \
    "the caller did not choose, silently, which is exactly what the compile-or-conform rule "      \
    "forbids. NAME YOUR BUDGET: wait_for_service(10000) / wait_for_action_server(10000). To "      \
    "keep doing other work while you wait, poll PollClient::service_is_ready() from your own "     \
    "spin loop, or call the action form with a short budget inside a loop you control."

// `rclcpp::executors::MultiThreadedExecutor`.
#define NROS_RCLCPP_REFUSE_MULTI_THREADED_EXECUTOR                                                 \
    "rclcpp::executors::MultiThreadedExecutor is REFUSED by nano-ros. An "                         \
    "executor dispatches on ONE task with run-to-completion callbacks, and nano-ros starts no "    \
    "threads behind your back, so a worker pool is not a shape it has; callback groups are "       \
    "therefore all mutually exclusive. Use rclcpp::executors::SingleThreadedExecutor (or "         \
    "rclcpp::spin(node)). For parallelism, give the work its own SCHED TASK -- one executor per "  \
    "RTOS "                                                                                        \
    "task, declared in system.toml -- rather than its own callback group."

// `Executor::remove_node` / `SingleThreadedExecutor::remove_node`
// (arena registration is one-way).
#define NROS_RCLCPP_REFUSE_REMOVE_NODE                                                             \
    "remove_node REFUSED by nano-ros: a node's entities live in the arena of the executor that "   \
    "created it, and arena registration is one-way, so a node cannot leave it. Keep "              \
    "the node on its executor, or stop spinning that executor."

// rclcpp's name-only `create_generic_publisher` /
// `create_generic_subscription`.
#define NROS_RCLCPP_REFUSE_GENERIC_BY_NAME                                                         \
    "create_generic_publisher / create_generic_subscription by type NAME is REFUSED by nano-ros. " \
    "rclcpp resolves the name to a typesupport library at runtime; nano-ros "                      \
    "links "                                                                                       \
    "its types at build time, and the wire key needs the type's RIHS01 HASH, which nothing can "   \
    "derive from a name here. Pass the hash yourself: "                                            \
    "create_generic_publisher(topic, type, type_hash, qos) / "                                     \
    "create_generic_subscription(topic, type, type_hash, qos, callback), where a generated type "  \
    "states both as M::TYPE_NAME and M::TYPE_HASH. Or use create_publisher<M>() with the type."

// `Executor::add_node` on a node another executor created.
#define NROS_RCLCPP_REFUSE_FOREIGN_NODE                                                            \
    "add_node REFUSED: this node was created on another executor, and its entities live in "       \
    "that executor's arena. Spin that executor instead."

// `SingleThreadedExecutor::add_node` on a node from another executor.
#define NROS_RCLCPP_REFUSE_FOREIGN_EXECUTOR_NODE                                                   \
    "add_node REFUSED: this node was created on an explicit rclcpp::Executor, not the process "    \
    "executor; spin that Executor instead."

// The runtime form, for the `std::chrono` overloads of the same two
// helpers: a NEGATIVE duration is upstream's "wait forever", and a duration's
// sign is only known at run time.
#define NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT_RUNTIME                                                  \
    "wait_for_service/wait_for_action_server(negative) REFUSED by nano-ros: no unbounded wait. "   \
    "Name a budget: wait_for_service(10s)."

// `rclcpp::Future::get()`. Upstream returns an OWNING
// `std::shared_ptr<Response>` and BLOCKS until the reply arrives. A hosted
// build (`NROS_CPP_STD`) has the first half — one heap copy of the reply — and
// not the second, because a wait that does not drive the executor is what
// the blocking-API rule forbids; so `get()` there answers a reply that HAS arrived and says
// the runtime refusal below otherwise. A freestanding build has neither
// `<memory>` nor an allocator, so the name is refused at compile time.
#define NROS_RCLCPP_REFUSE_FUTURE_GET                                                              \
    "rclcpp::Future::get() is REFUSED by nano-ros on a freestanding build. Upstream returns an "   \
    "owning std::shared_ptr<Response>, which needs <memory> and a "                                \
    "heap allocation per reply; this build has neither. On a hosted build (-DNROS_CPP_STD) get() " \
    "exists and returns that shared_ptr once the reply has arrived. Here, take the reply into "    \
    "storage you own: `S::Response resp; if (fut.try_take(resp).ok()) { ... resp.sum ... }` "      \
    "after rclcpp::spin_until_future_complete(node, fut) returned SUCCESS, or block with "         \
    "fut.wait(executor_handle, timeout_ms, resp), which drives the executor while it waits."

// The RUNTIME half: `get()` on a hosted build before the reply arrived (or on a
// consumed future). Short, because `say_refused` enforces nros_log's buffer.
#define NROS_RCLCPP_REFUSE_FUTURE_GET_NOT_READY_RUNTIME                                            \
    "Future::get() before the reply: nano-ros never blocks without spinning. "                     \
    "Call spin_until_future_complete first. Returning nullptr."

// A bounded wait (`Future::wait_for`, `DrivenSharedFuture::wait_for`) inside a
// callback of the executor it would drive, that ran out without its reply.
// The wait polled without driving the executor, so only a server off this
// level could have answered.
#define NROS_RCLCPP_REFUSE_WAIT_FOR_IN_CALLBACK_RUNTIME                                            \
    "wait_for() inside a callback timed out: its executor is not driven there, so a same-level "   \
    "server cannot answer. Send now, take the reply on a later callback."

// An unbounded `DrivenSharedFuture::get()` inside a callback: it polls until the
// reply, as upstream blocks, without driving the executor.
#define NROS_RCLCPP_REFUSE_GET_IN_CALLBACK_RUNTIME                                                 \
    "get() inside a callback waits without driving its executor: only a server on a more urgent "  \
    "level or in another image can answer it."

// `spin_until_future_complete` called from inside a callback of the executor
// it would spin. That executor is already dispatching, so the
// spin cannot run and, unbounded, the loop never ended. Upstream throws here.
#define NROS_RCLCPP_REFUSE_SPIN_UNTIL_IN_CALLBACK_RUNTIME                                          \
    "spin_until_future_complete() inside a callback: its executor is already dispatching. "        \
    "Take the reply on a later callback. Returning INTERRUPTED."

// `FutureAndRequestId::share()`. The shared future a request shares into
// lives in a `std::shared_ptr` every copy holds, which a freestanding build
// (no `NROS_CPP_STD`) does not have.
#define NROS_RCLCPP_REFUSE_SHARED_FUTURE                                                           \
    "FutureAndRequestId::share() is REFUSED by nano-ros on a freestanding build: a "               \
    "SharedFutureAndRequestId is shared state behind a std::shared_ptr, and a build without "      \
    "NROS_CPP_STD has neither std::shared_ptr nor a heap for it. Keep the one "                    \
    "FutureAndRequestId: its .request_id is there, and .future.try_take(resp) / "                  \
    ".future.wait(executor_handle, timeout_ms, resp) read the reply into storage you own."

// `rclcpp::ParameterEventHandler` hands its callbacks
// `std::function`s, `std::string` names and an owning `shared_ptr` per
// registration, and decodes each event into heap-backed `rclcpp::Parameter`s.
#define NROS_RCLCPP_REFUSE_PARAMETER_EVENT_HANDLER                                                 \
    "rclcpp::ParameterEventHandler is REFUSED by nano-ros on a freestanding build: its callbacks " \
    "are std::function, its handles std::shared_ptr and the "                                      \
    "rclcpp::Parameter it decodes each event into holds std::string / std::vector values. A "      \
    "hosted build (-DNROS_CPP_STD) takes it as written. Freestanding, subscribe to "               \
    "/parameter_events (rcl_interfaces/msg/ParameterEvent) with Node::create_subscription and "    \
    "read the generated message."

// No allocator on the delivery path.
#define NROS_RCLCPP_REFUSE_SHARED_PTR_SERVICE_CALLBACK                                             \
    "the shared_ptr service-callback shape is REFUSED by nano-ros. "                               \
    "rclcpp's create_service/create_client callback takes std::shared_ptr<Request> and "           \
    "std::shared_ptr<Response> (plus a request header), which needs a per-request heap "           \
    "allocation on the delivery path. nano-ros has no allocator there and hands the "              \
    "request and response BY REFERENCE into caller-owned storage instead, so adopting that "       \
    "signature would mean a second delivery path. Change the handler to "                          \
    "void(const S::Request&, S::Response&) for a service, or void(const S::Response&) for a "      \
    "client -- a plain function pointer or a capture-less lambda -- or take the poll-style "       \
    "overload create_service<S>(name, qos) / create_client<S>(name, qos) and drain it from your "  \
    "spin loop."

// What is still refused on the SERVICE side once the shared_ptr
// handler shape is taken (hosted, function pointer or capture-less lambda).
#define NROS_RCLCPP_REFUSE_SERVICE_CALLBACK_SHAPE                                                  \
    "this service-callback shape is REFUSED by nano-ros. A service handler "                       \
    "must be invocable as void(const S::Request&, S::Response&) or as upstream's "                 \
    "void([std::shared_ptr<rmw_request_id_t>,] std::shared_ptr<S::Request>, "                      \
    "std::shared_ptr<S::Response>) (hosted builds). A plain function, a lambda with or without "   \
    "captures and std::bind(&C::method, this, _1, _2) all qualify; its return value is ignored."

// A shared_ptr service handler kept a request/response past its call.
#define NROS_RCLCPP_REFUSE_RETAINED_SERVICE_PTR                                                    \
    "service handler kept its request/response shared_ptr past the call: nano-ros lends them "     \
    "from the dispatch frame (no heap). Copy the message instead."

// A subscription callback the executor cannot call. The arena
// delivers `const M&`; a HOSTED build (`NROS_CPP_STD`) also takes upstream's
// pointer shapes by copying the message into a heap object per delivery, so a
// freestanding build — no allocator on the delivery path — refuses them here,
// instead of `InplaceFn` failing to convert the callable.
#define NROS_RCLCPP_REFUSE_SUBSCRIPTION_CALLBACK_SHAPE                                             \
    "this subscription-callback shape is REFUSED by nano-ros. The "                                \
    "executor delivers the message as const M& from its dispatch frame, so the callback must be "  \
    "callable as void(const M&). On a hosted build (-DNROS_CPP_STD) upstream's pointer shapes "    \
    "are ALSO taken -- M::UniquePtr, M::SharedPtr, M::ConstSharedPtr, std::shared_ptr<const M> "   \
    "-- at the price of one heap copy of the message per delivery, which the callback may keep. "  \
    "A freestanding build has no allocator on the delivery path: write `const M& msg` and "        \
    "`msg.` for `msg->`, and copy the message out if you need it after the call."

// Upstream rclcpp_action's goal-handle shapes. `ClientGoalHandle`
// / `ServerGoalHandle` are owned through `std::shared_ptr`, and the callbacks
// that take them (`create_server`'s three, `SendGoalOptions`' three,
// `async_send_goal`) are `std::function`s: a hosted build (`NROS_CPP_STD`)
// takes all of them as drop-ins, at the price of a heap goal handle per goal.
// A freestanding build has no allocator for either, so each is refused here.
#define NROS_RCLCPP_REFUSE_ACTION_GOAL_HANDLE                                                      \
    "rclcpp_action's goal-handle shapes are REFUSED by nano-ros on a freestanding build: "         \
    "ClientGoalHandle / ServerGoalHandle ::SharedPtr, the std::function callbacks "                \
    "of "                                                                                          \
    "rclcpp_action::create_server and Client::SendGoalOptions (goal_response_callback, "           \
    "feedback_callback, result_callback) and Client::async_send_goal. They need std::shared_ptr "  \
    "and an allocator; a hosted build (-DNROS_CPP_STD) takes them as written. Freestanding, key "  \
    "the goal by its id: Node::create_action_server + Server::set_goal_callback_with_ctx / "       \
    "set_accepted_callback_with_ctx and Server::succeed(goal_id, result); on the client "          \
    "set_callbacks(SendGoalOptions{goal_response, feedback, result, context}) + send_goal_async."

/// Bytes of name an `rclcpp::Logger` keeps. 128 is
/// `nros_node::names::MAX_RESOLVED_NAME_LEN`, the longest name the stack
/// resolves; override with `-DNROS_CPP_LOGGER_NAME_CAPACITY=<n>`.
#ifndef NROS_CPP_LOGGER_NAME_CAPACITY
#define NROS_CPP_LOGGER_NAME_CAPACITY 128
#endif

namespace rclcpp {

// --- Logger surface ----------------------------------------------------------
//
// `rclcpp::Logger` upstream is a pull-through to the rcl logger, holding a
// `std::string` name it copies into every macro call. Here it is an OWNED
// fixed-capacity copy of the name PLUS the opaque `nros_log::Logger` handle the
// `NROS_LOG_*` macros dispatch through, so a record carries the name of the
// logger it was emitted on and a THRESHOLD can be moved per logger.
//
// This banner used to read "the logger NAME is lost (nros has no per-logger
// dispatch yet)". That stopped being true in two steps -- first the
// `RCLCPP_*` family was routed through the handle, then a change gave
// `<rclc/log.h>` a named lookup and the three threshold accessors -- and the
// correction is recorded rather than merely made, because a stale "we cannot
// do this" comment is how a capability stays unused for two phases after it
// ships. `get_child` arrived with the logger hierarchy and states its own bounds.

/// `rclcpp::Logger` — the name plus the `nros_log` handle records dispatch on.
///
/// ADOPT-BOUNDED against upstream's value type, which owns a `std::string`:
/// - The name is OWNED, as upstream's is, so `get_name()` stays valid however
///   short-lived the string it was built from (this used to borrow,
///   and `rclcpp::get_logger(node_name + ".planner").get_name()` read freed
///   memory). It is a `FixedString`, not a `std::string`, so it needs no heap
///   and exists on freestanding targets too: a name longer than
///   `NROS_CPP_LOGGER_NAME_CAPACITY` bytes (default 128, the longest resolved
///   name the stack produces) is truncated in `get_name()`. Records dispatch on
///   the interned `nros_log` handle, which is unaffected.
/// - `get_child` exists with two bounds of its own, stated on it: a
///   child over 48 bytes, or past the runtime-logger arena, emits through its
///   parent and refuses `set_level`.
/// `get_name()`, `set_level()` and passing it to an `RCLCPP_*` macro behave as
/// upstream's do.
class Logger {
  public:
    explicit Logger(const char* name = "") : handle_(nullptr), owns_level_(true) { name_ = name; }

    /// The name PLUS the opaque `nros_log::Logger` handle the
    /// `NROS_LOG_*` macros dispatch through. `rclcpp::Node::get_logger()` builds
    /// one of these; `rclcpp::get_logger("free")` leaves the handle null,
    /// because a free-standing name has no node behind it.
    Logger(const char* name, const void* handle) : handle_(handle), owns_level_(true) {
        name_ = name;
    }

    const char* get_name() const { return name_.c_str(); }

    /// `rclcpp::Logger::Level` -- upstream's nested severity enum.
    ///
    /// The values ARE `rcl_log_severity_t`'s, which are rcutils's
    /// (`UNSET=0, DEBUG=10 ... FATAL=50`, `<rclc/log.h>`), so the casts below
    /// are identities and there is no second number line to drift. That
    /// numbering is not this row's doing: an earlier fix moved the C enum
    /// onto it, and naming the constants here rather than
    /// restating `0/10/20/...` is what keeps the two from parting.
    ///
    /// `Trace` is ours and has no rclcpp counterpart -- `nros_log` has the
    /// level, and a `Level` that could not name it would make `set_level`
    /// unable to reach a threshold the C and Rust surfaces both reach.
    ///
    /// `Unset` is NOT a level: it means INHERIT (ledger row
    /// `c:log_severity_t`). `set_level(Level::Unset)` takes this logger's own
    /// level away, after which it filters on the process default
    /// (`rclc_log_get_default_level()`, `<rclc/log.h>`). It reached that
    /// meaning without a line changing here, because the cast is an identity
    /// and the C entry point is where the decision lives -- which is the
    /// thin-wrapper discipline working.
    enum class Level : int {
        Unset = RCLC_LOG_SEVERITY_UNSET,
        Trace = RCLC_LOG_SEVERITY_TRACE,
        Debug = RCLC_LOG_SEVERITY_DEBUG,
        Info = RCLC_LOG_SEVERITY_INFO,
        Warn = RCLC_LOG_SEVERITY_WARN,
        Error = RCLC_LOG_SEVERITY_ERROR,
        Fatal = RCLC_LOG_SEVERITY_FATAL,
    };

    /// `rclcpp::Logger::set_level(Level)` -- raise or lower THIS logger's
    /// runtime threshold.
    ///
    /// A forwarder onto `rclc_logger_set_level` (`<rclc/log.h>`), which
    /// forwards to `nros_log::Logger::set_level`. No level table, and no
    /// comparison against one, lives on this side: the Rust API is
    /// the implementation and C++ a shim, and a second threshold store is the
    /// defect this campaign has removed three times.
    ///
    /// ADOPT-BOUNDED. Upstream returns `void` and throws on a level
    /// it cannot set; the C++ API has no exceptions, so a call that can fail says
    /// so in its return type -- the same widening as `Executor::cancel`, and
    /// loud for the same reason, because `Result` is `NROS_NODISCARD`.
    ///
    /// A NULL handle is an ERROR here and is deliberately NOT redirected to the
    /// catch-all logger. `detail::log_handle` does redirect, and is right to:
    /// a RECORD with no owner belongs in the catch-all. A THRESHOLD WRITE with
    /// no owner does not -- redirecting it would quietly move the level of
    /// every unnamed logger in the image instead of the one the caller named,
    /// which is a known defect pointing the other way. A `Logger`
    /// carries a null handle when it was built from a name alone
    /// (`Logger("planner")`, the one-argument constructor) or from an
    /// uninitialised node; `rclcpp::get_logger("planner")` resolves the name
    /// and does not.
    ///
    /// Also refused on a child `get_child` could not create:
    /// that child emits through its parent's handle, and writing a threshold
    /// through it would move the PARENT's level.
    ::rclcpp::Result set_level(Level level) {
        if (handle_ == nullptr || !owns_level_) {
            return ::rclcpp::Result(::rclcpp::ErrorCode::InvalidArgument);
        }
        return rclc_logger_set_level(handle_, static_cast<rcl_log_severity_t>(level))
                   ? ::rclcpp::Result::success()
                   : ::rclcpp::Result(::rclcpp::ErrorCode::InvalidArgument);
    }

    /// This logger's EFFECTIVE runtime threshold -- its own level if it has
    /// one, else its nearest ancestor's, else the process default,
    /// so it is never `Level::Unset`.
    /// OURS-ONLY.
    ///
    /// rclcpp has no getter. C (`rclc_logger_get_level`) and Rust
    /// (`nros_log::Logger::level`) both do, and W4.d is about our own three
    /// languages agreeing rather than about upstream's surface, so the one
    /// language missing it was the thing to fix.
    ///
    /// A null handle answers `Fatal` -- the quiet end, so a dropped handle
    /// cannot read as "trace everything". That rule is the C entry point's and
    /// is reached rather than restated: `rclc_logger_get_level(NULL)` already
    /// answers `RCLC_LOG_SEVERITY_FATAL`.
    Level get_level() const { return static_cast<Level>(rclc_logger_get_level(handle_)); }

    /// `rclcpp::Logger::get_effective_level()` (Jazzy) -- the threshold this
    /// logger actually filters on: its own level if set, else its nearest
    /// ancestor's, else the process default.
    ///
    /// The same answer as `get_level()`, which already reported the EFFECTIVE
    /// level before upstream named one; this is upstream's spelling of it, and
    /// it forwards rather than re-deriving so the two cannot part. Never
    /// `Level::Unset`. A null handle answers `Fatal`, the C entry point's rule
    /// (see `get_level`) -- where upstream throws on a logger it cannot
    /// resolve, and the C++ API has no exceptions.
    Level get_effective_level() const { return get_level(); }

    /// Would a record at `level` pass this logger's threshold? -- OURS-ONLY.
    ///
    /// Spelled `is_enabled` to agree with C's `rclc_logger_is_enabled` and
    /// Rust's `Logger::is_enabled` rather than with rcutils's
    /// `rcutils_logging_logger_is_enabled_for`, for the same reason as
    /// `get_level`: this trio exists so our three languages stop disagreeing,
    /// and a third spelling would be the disagreement in a new place. Null
    /// handle answers false, from the C entry point.
    bool is_enabled(Level level) const {
        return rclc_logger_is_enabled(handle_, static_cast<rcl_log_severity_t>(level));
    }

    /// Implicit conversion to `rclc_logger_t` (`const void*`, `<rclc/log.h>`).
    ///
    /// This is what let `get_logger()` become ONE accessor with upstream's
    /// return type without breaking the native call sites. Before the merge
    /// there were two: `rclcpp::Node::get_logger() -> const void*` for
    /// `RCLC_LOG_INFO(logger, …)`, and the shim's `-> rclcpp::Logger` for
    /// `RCLCPP_INFO(get_logger(), …)`. Two overloads differing only in return
    /// type are ill-formed, so the ported channel won and
    /// the native one is reached by conversion — including `logger == nullptr`,
    /// which `examples/linux/cpp/logging` writes.
    ///
    /// Null when this logger was built from a name alone, or from an
    /// uninitialized node.
    operator const void*() const { return handle_; }

    /// `rclcpp::Logger::get_child` -- ADOPT-BOUNDED.
    ///
    /// A logger named `<this>.<suffix>` whose level, while it has none of its
    /// own, is its nearest ancestor's -- so `parent.set_level(Debug)` reaches
    /// it, as upstream. The catch-all's children are top-level names
    /// (`suffix`), as rclrs does for its empty-named default logger. Upstream
    /// Humble's child is naming plus that inheritance; Iron and later also
    /// register it for `/rosout`, which nano-ros decides per ROS release in
    /// its `/rosout` sink rather than here.
    ///
    /// Bounded where upstream is not: a child whose full name is over 48 bytes,
    /// or made when the runtime-logger arena is full, is not created. It then
    /// EMITS THROUGH ITS PARENT (records carry the parent's name and filter at
    /// the parent's level) and REFUSES `set_level`, which would otherwise move
    /// the parent's threshold; `get_name()` still answers the requested name.
    /// One warning per process says which name did not fit.
    Logger get_child(const char* suffix) const {
        const void* parent = handle_ != nullptr ? handle_ : rclc_log_get_logger(name_.c_str());
        const bool top = parent == rclc_log_default_logger();
        char full[NROS_CPP_LOGGER_NAME_CAPACITY + 1];
        ::size_t at = 0;
        if (!top) {
            for (const char* c = name_.c_str(); *c != '\0' && at < NROS_CPP_LOGGER_NAME_CAPACITY;
                 ++c) {
                full[at++] = *c;
            }
            if (at < NROS_CPP_LOGGER_NAME_CAPACITY) {
                full[at++] = '.';
            }
        }
        for (const char* c = suffix != nullptr ? suffix : "";
             *c != '\0' && at < NROS_CPP_LOGGER_NAME_CAPACITY; ++c) {
            full[at++] = *c;
        }
        full[at] = '\0';
        const void* child = rclc_logger_get_child(parent, suffix);
        if (child != nullptr) {
            return Logger(full, child);
        }
        Logger fallback(full, parent);
        fallback.owns_level_ = false;
        return fallback;
    }

#ifdef NROS_CPP_HAS_STD_STRING // hosted-family: string-interop
    /// `get_child` with upstream's exact parameter type.
    Logger get_child(const std::string& suffix) const { return get_child(suffix.c_str()); }
#endif

  private:
    ::rclcpp::FixedString<NROS_CPP_LOGGER_NAME_CAPACITY + 1> name_;
    const void* handle_;
    /// False only for a child `get_child` could not create: `handle_` is then
    /// the PARENT's, good for emitting and reading, not for `set_level`.
    bool owns_level_;
};

/// `rclcpp::get_logger(name)`.
///
/// RESOLVES the name now. It used to build a name-only sentinel with a null
/// handle, so `rclcpp::get_logger("planner")` selected nothing and every
/// `RCLCPP_*` call through it shared one threshold with every other logger in
/// the image. `rclc_log_get_logger`
/// (`<rclc/log.h>`) is the C surface that made this possible; it is
/// TOTAL, so this is too, and a NULL or over-long name answers the catch-all
/// logger rather than a null handle.
inline Logger get_logger(const char* name) {
    return Logger(name, name != nullptr ? rclc_log_get_logger(name) : rclc_log_default_logger());
}

#ifdef NROS_CPP_HAS_STD_STRING // hosted-family: string-interop
/// `std::string`-keyed overload. Present only where `<string>` is — a
/// freestanding target has no `std::string` to take.
inline Logger get_logger(const std::string& name) {
    return get_logger(name.c_str());
}
#endif

namespace detail {

/// The handle the `NROS_LOG_*` dispatcher takes, from whatever a `RCLCPP_*`
/// call site was handed.
///
/// Two overloads rather than one, and the fallback is the point.
/// `rclc_log_emit_fmt_at` RETURNS EARLY on a null handle, so routing the
/// `RCLCPP_*` family at it without this would have swapped one silent drop for
/// another: a `Logger` built from a name alone, or from an uninitialised node,
/// carries a null handle. Those records go to the catch-all `nros` logger
/// instead, which is where a record with no owner belongs.
///
/// The `const void*` overload exists because `rclc_logger_t` IS `const void*`
/// and a native call site may hand one straight in; `Logger` binds the
/// reference overload by identity, so the two never compete.
inline rclc_logger_t log_handle(const void* handle) {
    return handle != nullptr ? handle : rclc_log_default_logger();
}

inline rclc_logger_t log_handle(const Logger& logger) {
    return log_handle(static_cast<const void*>(logger));
}

/// The longest a RUNTIME refusal may be — MEASURED.
///
/// `nros_log`'s formatting buffer is 256 bytes by default
/// (`nros_log::format_buffer_capacity`; `NROS_LOG_BUFFER_BYTES` can make it 128),
/// and `heapless::String::push_str` is ALL-OR-NOTHING: a body that does not fit
/// is not truncated, it is DROPPED, and the console shows the header plus a
/// lone `…`. So a long runtime refusal is not a shortened refusal, it is an
/// INVISIBLE one — measured on this host at 1050 bytes, which printed
/// `[ERROR] nros: [ts] …` and nothing else.
///
/// 160 leaves room for the `[LEVEL] logger: [timestamp] ` prefix inside the
/// same buffer, with margin for the 128-byte build.
///
/// The long form of each message stays where it works: the `static_assert`
/// text, which the compiler prints in full.
const size_t RUNTIME_REFUSAL_MAX = 160;

/// Say a `NROS_RCLCPP_REFUSE_*_RUNTIME` message at runtime.
///
/// Takes the literal BY REFERENCE so its length is a compile-time constant, and
/// then refuses at compile time to emit one that would vanish. A runtime
/// refusal nobody can read is the defect this whole stage exists to remove, so
/// it must not be possible to add one by accident.
///
/// `rclc_log_emit_at`, not the `NROS_LOG_*` printf path: that one renders
/// through its own 256-byte stack buffer as well, and there is no reason to pay
/// two truncation risks for a message that needs no formatting.
///
/// ERROR rather than FATAL: the call REFUSES and returns, so the process is
/// still alive and still able to do the right thing.
template <size_t N>
inline void say_refused(const char (&message)[N], const char* file, uint32_t line,
                        rcl_log_severity_t severity = RCLC_LOG_SEVERITY_ERROR) {
    static_assert(N - 1 <= RUNTIME_REFUSAL_MAX,
                  "a RUNTIME refusal must fit nros_log's format buffer. Longer than that it is "
                  "not truncated, it is DROPPED, and the reader sees a lone ellipsis. Keep the "
                  "long text on the static_assert, which the compiler prints in full, and give "
                  "the runtime site a short form that still names the alternative.");
    rclc_log_emit_at(log_handle(nullptr), severity, message, N - 1, file, line);
}

#if defined(NROS_CPP_HAS_STD_CHRONO) // hosted-family: chrono-interop
/// A `std::chrono` wait budget as the millisecond count the
/// `wait_for_service` / `wait_for_action_server` helpers take: rounded UP (a
/// 1500 us budget must not become a 1 ms one), clamped to `UINT32_MAX`, and
/// `-1` for a NEGATIVE duration — upstream's "wait forever", which the caller
/// refuses with `NROS_RCLCPP_REFUSE_UNBOUNDED_WAIT_RUNTIME`.
template <typename Rep, typename Period>
inline int64_t chrono_wait_budget_ms(::std::chrono::duration<Rep, Period> timeout) {
    if (timeout < ::std::chrono::duration<Rep, Period>::zero()) return -1;
    // `std::chrono::ceil` is C++17; these headers are C++14.
    auto truncated = ::std::chrono::duration_cast<::std::chrono::milliseconds>(timeout);
    if (truncated < timeout) truncated += ::std::chrono::milliseconds(1);
    const auto ms = truncated.count();
    return ms > static_cast<int64_t>(0xFFFFFFFFu) ? static_cast<int64_t>(0xFFFFFFFFu)
                                                  : static_cast<int64_t>(ms);
}
#endif // NROS_CPP_HAS_STD_CHRONO

/// Claim a per-call-site flag: true for exactly the first caller to see it
/// clear.
///
/// An atomic load and store, not a read-modify-write: `__atomic_exchange` on a
/// `bool` is a libatomic call on a core without a byte-wide RMW, and the
/// load/store pair is what `Node`'s error flag uses on every target. Two
/// threads racing the very FIRST entry may both claim it; upstream's
/// `RCUTILS_LOG_ONCE` uses a plain `int` and has the same window.
inline bool claim_once(bool* flag) {
    if (__atomic_load_n(flag, __ATOMIC_ACQUIRE)) {
        return false;
    }
    __atomic_store_n(flag, true, __ATOMIC_RELEASE);
    return true;
}

/// A `RCLCPP_*_THROTTLE` window in whole milliseconds. Upstream multiplies its
/// `duration` into nanoseconds, so a negative or zero window throttles nothing;
/// so does this.
template <typename Period> inline uint64_t throttle_period_ms(Period period_ms) {
    return period_ms > 0 ? static_cast<uint64_t>(period_ms) : static_cast<uint64_t>(0);
}

/// Whether a `RCLCPP_*_THROTTLE` site may emit now, measured on the `clock`
/// ARGUMENT — `clock.now()`, which is what upstream reads. A steady clock, a
/// system clock and a ROS-time clock (on system time, or driven by `/clock`)
/// are each honoured on their own reading; the rule and the per-site word are
/// `RCLC_LOG_*_THROTTLE`'s (`rclc_log_throttle_admit_at`), so the first record
/// at a site always emits and then at most one per `period_ms`.
///
/// A template so it reads any clock-shaped value — `rclcpp::Clock` or the
/// `*timer->get_clock()` handle — without this header including `clock.hpp`.
///
/// An invalid clock cannot be read. Rather than let every record through, as
/// upstream does when its time read fails, the site is measured on the
/// platform's monotonic clock (`rclc_log_throttle_admit`), so a hot loop stays
/// throttled; it says `NROS_RCLCPP_REFUSE_THROTTLE_CLOCK_RUNTIME` once, at WARN.
template <typename ClockT>
inline bool throttle_admit(const ClockT& clock, uint64_t* last_ns, bool* refused,
                           uint64_t period_ms, const char* file, uint32_t line) {
    if (!clock.is_valid()) {
        if (claim_once(refused)) {
            say_refused(NROS_RCLCPP_REFUSE_THROTTLE_CLOCK_RUNTIME, file, line,
                        RCLC_LOG_SEVERITY_WARN);
        }
        return rclc_log_throttle_admit(last_ns, period_ms);
    }
    return rclc_log_throttle_admit_at(last_ns, period_ms,
                                      static_cast<uint64_t>(clock.now().nanoseconds()));
}

} // namespace detail

} // namespace rclcpp

// --- Log macros --------------------------------------------------------------
//
// Same call shape as rclcpp.
//
// THE LOGGER IS CARRIED, NOT DISCARDED. The family
// used to expand to `(void)(logger); NROS_<LEVEL>(__VA_ARGS__)`, and that one
// line was three defects at once:
//
//   1. `NROS_INFO` is the legacy printf family, whose sink is `fprintf(stderr)`
//      on a hosted build and a NO-OP on a freestanding one — so on Zephyr,
//      FreeRTOS, NuttX and ThreadX, the targets nano-ros exists for, a ported
//      node's entire log output was compiled away with no diagnostic. It worked
//      on the host, which is where anyone would test the port.
//   2. the logger was cast to `void`, so per-logger levels applied to none of
//      the family and `rclcpp::get_logger("planner")` selected nothing.
//   3. `RCLCPP_FATAL` lowered to `NROS_ERROR`, because the legacy family has no
//      fatal level at all — a fatal line survived an ERROR-threshold filter
//      upstream would have treated as a different severity.
//
// All three are one fix: route at `NROS_LOG_*` (`<rclc/log.h>`), which
// dispatches through `nros_log` and therefore reaches `LOG_ERR`/`printk` on
// exactly the targets where the legacy sink is a no-op, honours the per-logger
// threshold, and has a distinct `RCLC_LOG_SEVERITY_FATAL`.
//
// `NROS_INFO` and friends stay the unkeyed, file:line family. (Since issue
// 1576 their FREESTANDING default is no longer a no-op either — it emits on
// `nros_log`'s default logger — but it still carries no per-logger routing.)
// What was wrong was routing `RCLCPP_*` through it — a ported node calling
// `RCLCPP_INFO` is asking for the ROS logger, not for an unkeyed console line.
//
// One consequence worth naming: `RCLCPP_DEBUG` no longer compiles out under
// `NDEBUG`. It is runtime-filtered by the logger's threshold now, which is what
// upstream does. What compiles a level out is upstream's knob for it, the
// floor below.
//
// `_STREAM` no longer discards its message. It used to expand to
// `RCLCPP_INFO(logger, "%s", "")` with `args` NEVER REFERENCED, which is the
// worst outcome available: the call compiled, the level was right, the file and
// line were right, and the text was gone. It now formats through
// `std::ostringstream` and hands the result to the same sink — a string
// conversion that copies and calls through, which the adoption rule
// allows in the wrapper. Since the move into this header
// `<sstream>` is GATED rather than unconditional, so the `_STREAM` family is
// declared only where the standard library that backs it exists.
//
// `_THROTTLE` measures its window on the `clock` argument, as upstream does —
// see `rclcpp::detail::throttle_admit`.

// NROS_INFO is a do-while(0) block; the comma-operator wrapper around it was
// invalid C++. Use a do-while wrapper so RCLCPP_INFO is a single statement.
//
// The whole family sits behind `#ifndef RCLCPP_INFO` so a translation unit that
// somehow also has real rclcpp keeps rclcpp's own definitions.
#ifndef RCLCPP_INFO

// THE COMPILE-TIME FLOOR, upstream's `RCLCPP_LOG_MIN_SEVERITY`
// with upstream's six values. Define it (`-D` or before the first include) and
// every `RCLCPP_*` macro of a level BELOW it -- plain, `_ONCE`, `_SKIPFIRST`,
// `_THROTTLE`, `_SKIPFIRST_THROTTLE`, `_STREAM` -- expands to an empty
// statement: its arguments, logger, clock and stream operands are not
// evaluated, and nothing of the call is in the image. Unset, it is `_DEBUG`
// and nothing is compiled out.
//
// That is the difference from the run-time filters: the logger's level and
// the image's `log.max_level` ceiling refuse a record inside `nros_log`, after
// the call site has computed every argument -- on a control loop that logs at
// debug level each cycle, the work the floor removes.
//
// The C floor, `RCLC_LOG_MIN_SEVERITY` (`<rclc/log.h>`, rcutils'
// `RCUTILS_LOG_MIN_SEVERITY` there), applies here too, as rcutils' does to
// upstream's macros: a level survives only if it is at or above both.
#define RCLCPP_LOG_MIN_SEVERITY_DEBUG 0
#define RCLCPP_LOG_MIN_SEVERITY_INFO 1
#define RCLCPP_LOG_MIN_SEVERITY_WARN 2
#define RCLCPP_LOG_MIN_SEVERITY_ERROR 3
#define RCLCPP_LOG_MIN_SEVERITY_FATAL 4
#define RCLCPP_LOG_MIN_SEVERITY_NONE 5
#ifndef RCLCPP_LOG_MIN_SEVERITY
#define RCLCPP_LOG_MIN_SEVERITY RCLCPP_LOG_MIN_SEVERITY_DEBUG
#endif
#if RCLCPP_LOG_MIN_SEVERITY < RCLCPP_LOG_MIN_SEVERITY_DEBUG ||                                     \
    RCLCPP_LOG_MIN_SEVERITY > RCLCPP_LOG_MIN_SEVERITY_NONE
#error                                                                                             \
    "RCLCPP_LOG_MIN_SEVERITY must be one of RCLCPP_LOG_MIN_SEVERITY_{DEBUG,INFO,WARN,ERROR,FATAL,NONE}"
#endif

// One gate per level: `NROS_RCLCPP_AT_<LEVEL>_(m)` is `m` when the level is
// compiled in and the empty statement when it is not, so each macro below is
// written once and the floor decides which body it gets.
#define NROS_RCLCPP_COMPILED_OUT_(...)                                                             \
    do {                                                                                           \
    } while (0)
#if RCLCPP_LOG_MIN_SEVERITY <= RCLCPP_LOG_MIN_SEVERITY_DEBUG &&                                    \
    RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_DEBUG
#define NROS_RCLCPP_AT_DEBUG_(m) m
#else
#define NROS_RCLCPP_AT_DEBUG_(m) NROS_RCLCPP_COMPILED_OUT_
#endif
#if RCLCPP_LOG_MIN_SEVERITY <= RCLCPP_LOG_MIN_SEVERITY_INFO &&                                     \
    RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_INFO
#define NROS_RCLCPP_AT_INFO_(m) m
#else
#define NROS_RCLCPP_AT_INFO_(m) NROS_RCLCPP_COMPILED_OUT_
#endif
#if RCLCPP_LOG_MIN_SEVERITY <= RCLCPP_LOG_MIN_SEVERITY_WARN &&                                     \
    RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_WARN
#define NROS_RCLCPP_AT_WARN_(m) m
#else
#define NROS_RCLCPP_AT_WARN_(m) NROS_RCLCPP_COMPILED_OUT_
#endif
#if RCLCPP_LOG_MIN_SEVERITY <= RCLCPP_LOG_MIN_SEVERITY_ERROR &&                                    \
    RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_ERROR
#define NROS_RCLCPP_AT_ERROR_(m) m
#else
#define NROS_RCLCPP_AT_ERROR_(m) NROS_RCLCPP_COMPILED_OUT_
#endif
#if RCLCPP_LOG_MIN_SEVERITY <= RCLCPP_LOG_MIN_SEVERITY_FATAL &&                                    \
    RCLC_LOG_MIN_SEVERITY <= RCLC_LOG_MIN_SEVERITY_FATAL
#define NROS_RCLCPP_AT_FATAL_(m) m
#else
#define NROS_RCLCPP_AT_FATAL_(m) NROS_RCLCPP_COMPILED_OUT_
#endif

#define NROS_RCLCPP_LOG_(severity, logger, ...)                                                    \
    do {                                                                                           \
        RCLC_LOG_AT_(::rclcpp::detail::log_handle(logger), (severity), __VA_ARGS__);               \
    } while (0)
#define RCLCPP_DEBUG(logger, ...)                                                                  \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_)(RCLC_LOG_SEVERITY_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_INFO(logger, ...)                                                                   \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_)(RCLC_LOG_SEVERITY_INFO, logger, __VA_ARGS__)
#define RCLCPP_WARN(logger, ...)                                                                   \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_)(RCLC_LOG_SEVERITY_WARN, logger, __VA_ARGS__)
#define RCLCPP_ERROR(logger, ...)                                                                  \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_)(RCLC_LOG_SEVERITY_ERROR, logger, __VA_ARGS__)
#define RCLCPP_FATAL(logger, ...)                                                                  \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_)(RCLC_LOG_SEVERITY_FATAL, logger, __VA_ARGS__)

// The conditional families — `_ONCE`, `_SKIPFIRST`, `_THROTTLE`,
// `_SKIPFIRST_THROTTLE` — upstream's set, at every level. Each declares its
// per-site state as a function-local `static` (no heap, no table, no lock),
// so the state is per CALL SITE as upstream's is. The logger's level is tested
// FIRST, as rcutils does: a record the level filters consumes no `_ONCE` and
// no throttle window.
#define NROS_RCLCPP_LOG_ONCE_(emit, severity, logger, ...)                                         \
    do {                                                                                           \
        static bool nros_rclcpp_once_ = false;                                                     \
        const rclc_logger_t nros_rclcpp_handle_ = ::rclcpp::detail::log_handle(logger);            \
        if (rclc_logger_is_enabled(nros_rclcpp_handle_, (severity)) &&                             \
            ::rclcpp::detail::claim_once(&nros_rclcpp_once_)) {                                    \
            emit(nros_rclcpp_handle_, (severity), __VA_ARGS__);                                    \
        }                                                                                          \
    } while (0)
#define NROS_RCLCPP_LOG_SKIPFIRST_(emit, severity, logger, ...)                                    \
    do {                                                                                           \
        static bool nros_rclcpp_seen_ = false;                                                     \
        const rclc_logger_t nros_rclcpp_handle_ = ::rclcpp::detail::log_handle(logger);            \
        if (rclc_logger_is_enabled(nros_rclcpp_handle_, (severity)) &&                             \
            !::rclcpp::detail::claim_once(&nros_rclcpp_seen_)) {                                   \
            emit(nros_rclcpp_handle_, (severity), __VA_ARGS__);                                    \
        }                                                                                          \
    } while (0)
// `skipfirst` is a literal 0 or 1. With it, the first record the throttle
// admits arms the window and is dropped, which is upstream's
// `_SKIPFIRST_THROTTLE` order (throttle, then skip-first).
#define NROS_RCLCPP_LOG_THROTTLE_(emit, severity, skipfirst, logger, clock, period_ms, ...)        \
    do {                                                                                           \
        static uint64_t nros_rclcpp_throttle_last_ = 0;                                            \
        static bool nros_rclcpp_throttle_refused_ = false;                                         \
        static bool nros_rclcpp_throttle_seen_ = false;                                            \
        const rclc_logger_t nros_rclcpp_handle_ = ::rclcpp::detail::log_handle(logger);            \
        if (rclc_logger_is_enabled(nros_rclcpp_handle_, (severity)) &&                             \
            ::rclcpp::detail::throttle_admit(                                                      \
                (clock), &nros_rclcpp_throttle_last_, &nros_rclcpp_throttle_refused_,              \
                ::rclcpp::detail::throttle_period_ms(period_ms), __FILE__, (uint32_t)__LINE__) &&  \
            (!(skipfirst) || !::rclcpp::detail::claim_once(&nros_rclcpp_throttle_seen_))) {        \
            emit(nros_rclcpp_handle_, (severity), __VA_ARGS__);                                    \
        }                                                                                          \
    } while (0)
#define RCLCPP_DEBUG_ONCE(logger, ...)                                                             \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_DEBUG_SKIPFIRST(logger, ...)                                                        \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_DEBUG_THROTTLE(logger, clock, period_ms, ...)                                       \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_DEBUG, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_DEBUG_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                             \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_DEBUG, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_INFO_ONCE(logger, ...)                                                              \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_ONCE_)                                                    \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_INFO, logger, __VA_ARGS__)
#define RCLCPP_INFO_SKIPFIRST(logger, ...)                                                         \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_SKIPFIRST_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_INFO, logger, __VA_ARGS__)
#define RCLCPP_INFO_THROTTLE(logger, clock, period_ms, ...)                                        \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_INFO, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_INFO_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                              \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_INFO, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_WARN_ONCE(logger, ...)                                                              \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_ONCE_)                                                    \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_WARN, logger, __VA_ARGS__)
#define RCLCPP_WARN_SKIPFIRST(logger, ...)                                                         \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_SKIPFIRST_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_WARN, logger, __VA_ARGS__)
#define RCLCPP_WARN_THROTTLE(logger, clock, period_ms, ...)                                        \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_WARN, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_WARN_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                              \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_WARN, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_ERROR_ONCE(logger, ...)                                                             \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_ERROR, logger, __VA_ARGS__)
#define RCLCPP_ERROR_SKIPFIRST(logger, ...)                                                        \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_ERROR, logger, __VA_ARGS__)
#define RCLCPP_ERROR_THROTTLE(logger, clock, period_ms, ...)                                       \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_ERROR, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_ERROR_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                             \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_ERROR, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_FATAL_ONCE(logger, ...)                                                             \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_FATAL, logger, __VA_ARGS__)
#define RCLCPP_FATAL_SKIPFIRST(logger, ...)                                                        \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_FATAL, logger, __VA_ARGS__)
#define RCLCPP_FATAL_THROTTLE(logger, clock, period_ms, ...)                                       \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_FATAL, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_FATAL_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                             \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (RCLC_LOG_AT_, RCLC_LOG_SEVERITY_FATAL, 1, logger, clock, period_ms, __VA_ARGS__)
#endif // RCLCPP_INFO

/// Emit a refusal message, with the call site.
///
/// The RUNTIME half of REFUSE-LOUD, for the cases where only the VALUE carries
/// the defect and a `static_assert` therefore cannot reach it. The argument must be a string
/// LITERAL, which
/// every `NROS_RCLCPP_REFUSE_*_RUNTIME` is, and must fit
/// `rclcpp::detail::RUNTIME_REFUSAL_MAX` — enforced there, not here.
#define NROS_RCLCPP_SAY_REFUSED(msg)                                                               \
    ::rclcpp::detail::say_refused((msg), __FILE__, (uint32_t)__LINE__)

// The stream family, carrying its message — on EVERY target. `NROS_RCLCPP_STREAM_` builds
// the text once in a fixed-size
// `rclcpp::detail::LogStream` and forwards it as a single `%s` argument, so a `%`
// inside the user's text can never be read as a conversion.
//
// THE DECISION (2026-10-06): a minimal freestanding formatter,
// ONE implementation, rather than declaring the family hosted-only. It was
// `std::ostringstream` behind `NROS_CPP_HAS_STD_SSTREAM`, so on a
// freestanding target `RCLCPP_INFO_STREAM` did not exist and every ported line
// using it had to be rewritten.
//
// What it formats, and how, is chosen so a BUILTIN renders the same on every
// target, and the same as `std::ostream`'s defaults: integers in decimal,
// `bool` as `1`/`0` (no `boolalpha`), `double`/`float` as `%g` (six
// significant digits, `std::ostream`'s default precision), a pointer as `%p`,
// and `const char*` / `FixedString<N>` verbatim. `snprintf` is no new
// dependency: `<rclc/log.h>`, which this header already includes on every
// target, formats with `vsnprintf` in a `static inline`.
//
// Two bounds, stated: the text is capped at `NROS_LOG_FMT_BUFFER_SIZE` (256)
// bytes and a longer one ends in `...`, the convention `rclc_log_emit_fmt_at`
// uses; and stream MANIPULATORS (`std::hex`, `std::setprecision`, `std::endl`)
// are not supported. A type with its own `operator<<(std::ostream&, T)` (a
// user struct, `std::string`) is formatted through `std::ostringstream` where
// `<sstream>` exists, which is the one hosted-only piece and is INTEROP: it
// only converts into the same buffer.
namespace rclcpp {
namespace detail {

class LogStream {
  public:
    LogStream() : len_(0), truncated_(false) { buf_[0] = '\0'; }

    LogStream& operator<<(const char* s) {
        append(s != nullptr ? s : "(null)");
        return *this;
    }
    LogStream& operator<<(char c) {
        const char one[2] = {c, '\0'};
        append(one);
        return *this;
    }
    LogStream& operator<<(bool b) { return format("%d", b ? 1 : 0); }
    LogStream& operator<<(signed char v) { return format("%d", static_cast<int>(v)); }
    LogStream& operator<<(unsigned char v) { return format("%u", static_cast<unsigned>(v)); }
    LogStream& operator<<(short v) { return format("%d", static_cast<int>(v)); }
    LogStream& operator<<(unsigned short v) { return format("%u", static_cast<unsigned>(v)); }
    LogStream& operator<<(int v) { return format("%d", v); }
    LogStream& operator<<(unsigned v) { return format("%u", v); }
    LogStream& operator<<(long v) { return format("%ld", v); }
    LogStream& operator<<(unsigned long v) { return format("%lu", v); }
    LogStream& operator<<(long long v) { return format("%lld", v); }
    LogStream& operator<<(unsigned long long v) { return format("%llu", v); }
    LogStream& operator<<(float v) { return format("%g", static_cast<double>(v)); }
    LogStream& operator<<(double v) { return format("%g", v); }
    LogStream& operator<<(long double v) { return format("%Lg", v); }
    LogStream& operator<<(const void* p) { return format("%p", p); }
    LogStream& operator<<(decltype(nullptr)) {
        append("nullptr");
        return *this;
    }
    template <size_t N> LogStream& operator<<(const ::rclcpp::FixedString<N>& s) {
        append(s.c_str());
        return *this;
    }

    /// The text so far, NUL-terminated, ending in `...` if it was cut.
    const char* c_str() const { return buf_; }

    /// Append already-formatted text. Public for the hosted interop overload.
    void append(const char* s) {
        while (*s != '\0') {
            if (len_ + 1 >= kCapacity) {
                mark_truncated();
                return;
            }
            buf_[len_++] = *s++;
        }
        buf_[len_] = '\0';
    }

  private:
    static const size_t kCapacity = NROS_LOG_FMT_BUFFER_SIZE;

    template <typename V> LogStream& format(const char* fmt, V v) {
        char tmp[64];
        const int n = ::snprintf(tmp, sizeof(tmp), fmt, v);
        if (n > 0) {
            append(tmp);
        }
        return *this;
    }

    void mark_truncated() {
        if (truncated_) {
            return;
        }
        truncated_ = true;
        len_ = kCapacity - 1;
        buf_[len_ - 3] = '.';
        buf_[len_ - 2] = '.';
        buf_[len_ - 1] = '.';
        buf_[len_] = '\0';
    }

    char buf_[kCapacity];
    size_t len_;
    bool truncated_;
};

#if defined(NROS_CPP_HAS_STD_SSTREAM) // hosted-family: stream-interop
/// Hosted INTEROP: a type the builtin overloads do not cover (a user struct
/// with its own `operator<<(std::ostream&, T)`, a `std::string`) is formatted
/// by `std::ostringstream` and appended. A builtin never reaches this — a
/// non-template overload above is preferred whenever one matches as well.
template <typename T> inline LogStream& operator<<(LogStream& out, const T& value) {
    ::std::ostringstream text;
    text << value;
    out.append(text.str().c_str());
    return out;
}
#endif // NROS_CPP_HAS_STD_SSTREAM

} // namespace detail
} // namespace rclcpp

#if !defined(RCLCPP_INFO_STREAM)
#define NROS_RCLCPP_STREAM_(macro, logger, ...)                                                    \
    do {                                                                                           \
        ::rclcpp::detail::LogStream nros_rclcpp_stream_;                                           \
        nros_rclcpp_stream_ << __VA_ARGS__;                                                        \
        macro(logger, "%s", nros_rclcpp_stream_.c_str());                                          \
    } while (0)

#define RCLCPP_DEBUG_STREAM(logger, ...)                                                           \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_STREAM_)(RCLCPP_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_INFO_STREAM(logger, ...)                                                            \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_STREAM_)(RCLCPP_INFO, logger, __VA_ARGS__)
#define RCLCPP_WARN_STREAM(logger, ...)                                                            \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_STREAM_)(RCLCPP_WARN, logger, __VA_ARGS__)
#define RCLCPP_ERROR_STREAM(logger, ...)                                                           \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_STREAM_)(RCLCPP_ERROR, logger, __VA_ARGS__)
#define RCLCPP_FATAL_STREAM(logger, ...)                                                           \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_STREAM_)(RCLCPP_FATAL, logger, __VA_ARGS__)

// The conditional stream families, upstream's set at every
// level: `_STREAM_ONCE`, `_STREAM_SKIPFIRST`, `_STREAM_THROTTLE` and
// `_STREAM_SKIPFIRST_THROTTLE`. Each is its non-stream twin with a different
// `emit`: the condition is decided first, and only a record it admits builds
// its `LogStream` (as upstream builds its `std::stringstream` inside the
// condition), so a throttled-away record costs no formatting.
#define NROS_RCLCPP_STREAM_AT_(handle, severity, ...)                                              \
    do {                                                                                           \
        ::rclcpp::detail::LogStream nros_rclcpp_stream_;                                           \
        nros_rclcpp_stream_ << __VA_ARGS__;                                                        \
        RCLC_LOG_AT_(handle, severity, "%s", nros_rclcpp_stream_.c_str());                         \
    } while (0)
#define RCLCPP_DEBUG_STREAM_ONCE(logger, ...)                                                      \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_DEBUG_STREAM_SKIPFIRST(logger, ...)                                                 \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_DEBUG, logger, __VA_ARGS__)
#define RCLCPP_DEBUG_STREAM_THROTTLE(logger, clock, period_ms, ...)                                \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_DEBUG, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_DEBUG_STREAM_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                      \
    NROS_RCLCPP_AT_DEBUG_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_DEBUG, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_INFO_STREAM_ONCE(logger, ...)                                                       \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_ONCE_)                                                    \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_INFO, logger, __VA_ARGS__)
#define RCLCPP_INFO_STREAM_SKIPFIRST(logger, ...)                                                  \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_SKIPFIRST_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_INFO, logger, __VA_ARGS__)
#define RCLCPP_INFO_STREAM_THROTTLE(logger, clock, period_ms, ...)                                 \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_INFO, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_INFO_STREAM_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                       \
    NROS_RCLCPP_AT_INFO_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_INFO, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_WARN_STREAM_ONCE(logger, ...)                                                       \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_ONCE_)                                                    \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_WARN, logger, __VA_ARGS__)
#define RCLCPP_WARN_STREAM_SKIPFIRST(logger, ...)                                                  \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_SKIPFIRST_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_WARN, logger, __VA_ARGS__)
#define RCLCPP_WARN_STREAM_THROTTLE(logger, clock, period_ms, ...)                                 \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_WARN, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_WARN_STREAM_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                       \
    NROS_RCLCPP_AT_WARN_(NROS_RCLCPP_LOG_THROTTLE_)                                                \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_WARN, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_ERROR_STREAM_ONCE(logger, ...)                                                      \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_ERROR, logger, __VA_ARGS__)
#define RCLCPP_ERROR_STREAM_SKIPFIRST(logger, ...)                                                 \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_ERROR, logger, __VA_ARGS__)
#define RCLCPP_ERROR_STREAM_THROTTLE(logger, clock, period_ms, ...)                                \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_ERROR, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_ERROR_STREAM_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                      \
    NROS_RCLCPP_AT_ERROR_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_ERROR, 1, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_FATAL_STREAM_ONCE(logger, ...)                                                      \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_ONCE_)                                                   \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_FATAL, logger, __VA_ARGS__)
#define RCLCPP_FATAL_STREAM_SKIPFIRST(logger, ...)                                                 \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_SKIPFIRST_)                                              \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_FATAL, logger, __VA_ARGS__)
#define RCLCPP_FATAL_STREAM_THROTTLE(logger, clock, period_ms, ...)                                \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_FATAL, 0, logger, clock, period_ms, __VA_ARGS__)
#define RCLCPP_FATAL_STREAM_SKIPFIRST_THROTTLE(logger, clock, period_ms, ...)                      \
    NROS_RCLCPP_AT_FATAL_(NROS_RCLCPP_LOG_THROTTLE_)                                               \
    (NROS_RCLCPP_STREAM_AT_, RCLC_LOG_SEVERITY_FATAL, 1, logger, clock, period_ms, __VA_ARGS__)
#endif // !RCLCPP_INFO_STREAM

#endif // NROS_RCLCPP_LOGGING_HPP
