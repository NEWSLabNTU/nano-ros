// nros-cpp: entity named-options structs
// Freestanding C++ — no exceptions, no STL required

/**
 * @file options.hpp
 * @ingroup grp_node
 * @brief rclcpp-style named-options structs for entity creation.
 *
 * Mirrors `rclcpp::SubscriptionOptions` / `rclcpp::PublisherOptions`:
 * the options struct sits **alongside** the `QoS` argument (rclcpp
 * convention — QoS is its own positional parameter) and carries the
 * non-QoS creation axes. The `QoS` value class lives in `qos.hpp`.
 *
 * `SubscriptionOptions` carries the scheduling context, the message-info
 * flag and the safety path's latency bound and E2E Data ID.
 * `PublisherOptions` carries the publisher's E2E Data ID: a publisher has
 * no callback, so it has neither a scheduling context nor a message-info
 * axis.
 */

#ifndef NROS_RCLCPP_OPTIONS_HPP
#define NROS_RCLCPP_OPTIONS_HPP

#include <cstdint>
// `rclcpp::detail::refuse` and
// `NROS_RCLCPP_REFUSE_NODE_OPTIONS`, used by `rclcpp::NodeOptions` below.
#include "rclcpp/logging.hpp"
#include "rclcpp/callback_group.hpp" // `SubscriptionOptions::callback_group`
#include "rclcpp/event_handler.hpp"  // `SubscriptionOptions::event_callbacks`

namespace rclcpp {

/// Sentinel meaning "no scheduling context selected" — the entity
/// inherits the executor / Node default `Fifo` context. Matches the
/// `int sched_context = -1` unset convention; valid SchedContext ids are
/// `0..=255` (the FFI `nros_cpp_bind_handle_to_sched_context` takes a
/// `uint8_t`). `0` is the auto-created default `Fifo` SC
/// (`nros_cpp_default_sched_context_id()`), so the sentinel is `-1`, not
/// `0`, to keep "bind to the default explicitly" expressible.
static constexpr int SCHED_CONTEXT_UNSET = -1;

/// rclcpp-style named options for `Node::create_subscription<M>()`.
///
/// Sits alongside the positional `QoS` argument:
/// ```cpp
/// rclcpp::SubscriptionOptions opts;
/// opts.sched_context = my_sc_id;
/// RCLCPP_TRY(node.create_subscription<Msg>(sub, "/topic",
///                                         rclcpp::QoS::default_profile(),
///                                         opts));
/// ```
///
/// Every existing 2-/3-arg `create_subscription` call keeps compiling —
/// the options parameter defaults to `{}` (all fields at their unset /
/// reserved defaults), which is observably identical to the pre-M3
/// behaviour.
struct SubscriptionOptions {
    /// Scheduling-context id to bind this subscription's dispatch onto.
    ///
    /// `SCHED_CONTEXT_UNSET` (the default) leaves the entity on the
    /// executor / Node default `Fifo` context — no bind call is made.
    /// A value in `0..=255` lowers to
    /// `nros_cpp_bind_handle_to_sched_context(executor, handle, sc)`
    /// after the subscription is created (create-then-bind); a failing
    /// bind surfaces as the create call's `Result`.
    ///
    /// NOTE: the C++ subscription is a *thin wrapper*
    /// over a bare `RmwSubscriber` polled via `take_serialized` — it does
    /// **not** register a callback entry in the executor, so today's
    /// `nros_cpp_subscription_create` exposes no bindable executor
    /// `HandleId`. The lowering therefore only fires when a handle id is
    /// available (see `Subscription<M>::sched_handle_id_`); for the
    /// poll-style thin wrapper it is a documented no-op until a
    /// handle-returning create FFI lands (tracked alongside M3.4). The
    /// option field + overload are wired now so the rclcpp-shaped call
    /// site is stable and the bind path activates transparently once the
    /// FFI grows a handle id.
    int sched_context = SCHED_CONTEXT_UNSET;

    /// `options.callback_group = group_;` — upstream's anonymous group token.
    /// A group added to the executor (the default) is read as the node
    /// default, the same as every other group-taking verb's null group; see
    /// `rclcpp::CallbackGroupToken`. A group created with
    /// `automatically_add_to_executor_with_node = false` means nothing
    /// dispatches the subscription: the `SharedPtr`-returning
    /// `create_subscription` then holds one its owner reads with
    /// `sub_->take(msg, info)` (hosted builds), and every other create refuses
    /// it rather than dispatch a callback the caller asked not to run.
    ::rclcpp::CallbackGroup::SharedPtr callback_group;

    /// Upstream has no such field: rclcpp delivers metadata to a
    /// callback that TAKES it, `(msg, const rclcpp::MessageInfo&)`, and so
    /// does `create_subscription` here. Kept for source compatibility and
    /// READ: `true` with a callback that takes no `rclcpp::MessageInfo` is
    /// refused at create (the create aborts naming
    /// `options.message_info`, as a failed create does), because it would
    /// otherwise configure nothing.
    /// With a `MessageInfo` callback it changes nothing.
    bool message_info = false;

    /// The latency bound, publish to take, a safety subscription
    /// (`create_subscription_with_safety`) accepts, in milliseconds. A
    /// later sample, or one whose age is unknown, reaches the handler with
    /// `late` set and `is_valid()` false. `0` (the default) states no
    /// bound of its own: the topic's contract `max_latency` applies when it
    /// has one, and otherwise nothing is late. Latencies assume the
    /// publisher's and this host's wall clocks are synced. Read only by the
    /// safety path.
    uint32_t max_latency_ms = 0;

    /// The E2E Data ID a safety subscription
    /// (`create_subscription_with_safety`) expects its publishers to state.
    /// Each frame's CRC is checked against it, so a frame from a publisher
    /// stating another Data ID reaches the handler with `crc_valid` invalid
    /// and `is_valid()` false. `0` (the default) is also the Data ID of a
    /// publisher that states none: two such ends match, and the check gives
    /// no protection against a frame from the wrong source. Read only by the
    /// safety path.
    uint16_t data_id = 0;

    /// rclcpp's `SubscriptionOptionsBase::event_callbacks`: the
    /// subscription's event handlers. `deadline_callback` is kept by the
    /// executor (see `rclcpp::SubscriptionEventCallbacks`).
    ::rclcpp::SubscriptionEventCallbacks event_callbacks;
};

/// rclcpp-style named options for `Node::create_publisher<M>()`.
///
/// A publisher has no callback, so it carries neither a scheduling context
/// nor a message-info axis; its one field is the E2E Data ID. Passing `{}`
/// is identical to the `qos`-only create.
struct PublisherOptions {
    /// The E2E Data ID this publisher states (with the `safety-e2e`
    /// capability): each frame's CRC is seeded with it, so a safety
    /// subscription stating another Data ID reports the frame invalid. `0`
    /// (the default) is also the Data ID of a subscription that states
    /// none, so two such ends match and the check gives no protection
    /// against a frame from the wrong source.
    uint16_t data_id = 0;
};

/// rclcpp-style named options for `Node::create_action_server<A>()`.
///
/// `sched_context` is **functional** here (unlike the
/// poll-style `SubscriptionOptions` no-op): the C++ action server is
/// arena-registered (`nros_cpp_action_server_register` →
/// `Executor::register_action_server_raw`), so it owns a real executor
/// `HandleId` and its goal/cancel callbacks are executor-dispatched during
/// `spin_once`. A value in `0..=255` lowers to a bind of that goal-service
/// handle to the scheduling context, governing the priority/policy its
/// callback dispatch runs on. `SCHED_CONTEXT_UNSET` (default) leaves it on
/// the executor / Node default `Fifo` context. A failing bind surfaces as
/// the create call's `Result`.
///
/// NOTE: there is intentionally no `ServiceOptions` / `ClientOptions` with a
/// `sched_context`. C++ services and clients are *poll-style* (a bare
/// `RmwServiceServer` / `RmwServiceClient` the user drives via `take`),
/// so they have no executor-dispatched callback to schedule — a sched
/// context is N/A by design, not merely unwired. Converting them to a
/// callback-style (arena-registered) form is a separate feature.
struct ActionServerOptions {
    /// Scheduling-context id to bind this action server's goal-service
    /// dispatch onto. `SCHED_CONTEXT_UNSET` = executor / Node default.
    int sched_context = SCHED_CONTEXT_UNSET;
};

/// rclcpp-style named options for the **callback-style**
/// `Node::create_service<S>(out, name, callback, qos, options)` overload.
///
/// `sched_context` is **functional** for callback-style services: that path
/// arena-registers the service (`nros_cpp_service_server_register`), so it owns
/// a real executor `HandleId` whose request dispatch runs during `spin_once` and
/// can be bound to a scheduling context. (It is N/A for the *poll-style*
/// `create_service(out, name, qos)` overload — that has no dispatched callback;
/// see `ActionServerOptions` for the poll-vs-callback rationale.)
struct ServiceOptions {
    /// Scheduling-context id to bind this service's request dispatch onto.
    /// `SCHED_CONTEXT_UNSET` = executor / Node default.
    int sched_context = SCHED_CONTEXT_UNSET;
};

/// rclcpp-style named options for the **callback-style**
/// `Node::create_client<S>(out, name, callback, qos, options)` overload.
/// `sched_context` is functional for callback-style clients
/// (arena-registered → real executor handle whose response dispatch runs during
/// `spin_once`); N/A for the future-style `create_client(out, name, qos)`.
struct ClientOptions {
    /// Scheduling-context id to bind this client's response dispatch onto.
    /// `SCHED_CONTEXT_UNSET` = executor / Node default.
    int sched_context = SCHED_CONTEXT_UNSET;
};

namespace detail {
/// Whether a subscription created with `options` is DISPATCHED: no group, or a
/// group added to the executor. One question every create asks the same way.
inline bool options_dispatch(const SubscriptionOptions& options) {
    return !options.callback_group ||
           options.callback_group.automatically_add_to_executor_with_node();
}
} // namespace detail

} // namespace rclcpp

// ============================================================================
// rclcpp::NodeOptions
// ============================================================================
//
// Moved here from `nros/rclcpp_compat.hpp`. This header is where the
// rclcpp-shaped named-options structs live, so it is where the node's own
// options object belongs.
//
// The TYPE survives; every OPTION on it is REFUSE-LOUD --
// except `clock_type()`, the one option with something behind it:
// the node's clock is a real member, so the option is a real field the node
// constructor reads, not one more inert setter.
//
// What was here: ten setters that stored their argument in a private field
// nothing read, and returned `*this` so the idiomatic chain compiled and
// configured nothing. The header called them "intentionally inert today". That
// is the second of the two live inversions, and it is the one a rename
// would inherit most quietly — `NodeOptions().use_intra_process_comms(true)`
// correlates `same` against upstream by name AND shape, so the parity
// instrument cannot see the defect it is measuring.
//
// It is not fixable by implementing them, either: nano-ros has no runtime
// ComponentManager, no intra-process transport and no topic-statistics
// collector. `/rosout` is automatic: the executor creates one writer per
// node when the image declares the `rosout` capability. It is switched per
// IMAGE at build time, not per node here, so `enable_rosout` still refuses
// rather than pretend; a per-node switch is a follow-up.
// Their parameters and remaps are resolved from the
// LAUNCH FILE at BUILD time — `nros configure` projects them into the generated
// entry as `nros_cpp_declare_remap` / `nros_cpp_declare_param` calls, not into
// the process environment. There is nothing behind these
// knobs to switch. So they refuse, with one message.
//
// The DEFAULT CONSTRUCTOR stays, because `rclcpp::NodeOptions{}` and
// `Node(name, options)` are the load-bearing shapes for a composable node and
// neither claims anything. `get_node_options()` on the node stays for the same
// reason: handing back the (empty) options object states nothing false.
//
// The getters refuse alongside the setters. A getter that reports `false` for
// a policy nothing implements reads as "intra-process is off", which is a
// claim about a switch that does not exist — the same silent difference one
// step further from the call site.
//
// `NodeOptions` EXISTS ON EVERY TARGET.
//
// It used to sit inside `#if defined(NROS_CPP_HAS_STD_STRING) &&
// defined(NROS_CPP_HAS_STD_VECTOR)`, on the argument that upstream's
// `arguments()` is spelled in `std::vector<std::string>`. Measured, that gate
// was paying for ONE member out of 23: every other accessor is
// `static_assert`-only and mentions no `std` type whatsoever. A whole type
// disappearing on a toolchain, to keep one decorative parameter type, is the
// shape the freestanding-API design exists to remove — a node written against `rclcpp::NodeOptions`
// compiled on a host and vanished on ThreadX.
//
// And the parameter type WAS decorative. `arguments()` is REFUSE-LOUD: the
// `static_assert` fires before anything looks at the argument, so the spelling
// never reached a conversion. It is a deduced template parameter now, which is
// strictly better for a porting user as well as freestanding-clean: ANY argument
// binds, including the `std::vector<std::string>` upstream code passes, and the
// diagnostic is still the migration message rather than "no matching function".
//
// The getter returns `const char* const*` — argv's own shape, null here — for
// the same reason its predecessor returned a reference to a static empty
// vector: so the refusal is ONE diagnostic rather than two. Deliberately NOT
// `rclcpp::Span<StringView>`, which was once suggested: `span.hpp` is reached
// by nothing else in these headers, and `graph.hpp:105` already ruled that
// pulling it in would newly expose `Span` / `StringView` / `LeSpan` on the
// public C++ surface as a side effect of an unrelated change. Measured: doing
// it costs 16 unledgered API-parity items. That classification is a decision
// for whoever makes it, not a consequence of un-gating this class.
#include "rclcpp/detail/std_detect.hpp"
// `clock_type()` is spelled in rcl's `rcl_clock_type_t`, the
// vocabulary `rclcpp::Clock` already takes (`clock.hpp`).
#include "rclc/types.h"

namespace rclcpp {

class NodeOptions {
  public:
    NodeOptions() = default;

    // --- LIVE: the options with something behind them -----------------------

    /// `rclcpp::NodeOptions::clock_type()` (Jazzy) -- which clock the node's
    /// own clock (`Node::get_clock()`, `Node::now()`) is.
    ///
    /// Defaults to `RCL_ROS_TIME`, upstream's default and what a node's clock
    /// was before this option existed, so `NodeOptions{}` changes nothing.
    /// Unlike every refused option below this one is READ: the
    /// `Node(name, options)` constructors build the node clock from it and
    /// `Node::get_node_options()` hands back the options the node was given.
    const rcl_clock_type_t& clock_type() const { return clock_type_; }

    /// Choose the node's clock -- the setter upstream pairs with the getter.
    /// A type that is not a clock (`RCL_CLOCK_UNINITIALIZED`) is not refused
    /// here, where upstream also accepts it; the NODE refuses it at
    /// construction, latching `ok() == false` where upstream's constructor
    /// throws.
    NodeOptions& clock_type(const rcl_clock_type_t& clock_type) {
        clock_type_ = clock_type;
        return *this;
    }

    /// `rclcpp::NodeOptions::start_parameter_event_publisher()`.
    /// Whether the node publishes `/parameter_events` once its parameters are
    /// served. Defaults to `true`, upstream's default (every
    /// served node publishes).
    bool start_parameter_event_publisher() const { return start_parameter_event_publisher_; }

    /// Turn one node's `/parameter_events` off (or back on) -- the
    /// setter upstream pairs with the getter. READ by the `Node(name, options)`
    /// constructors: `false` opts the node out in the executor
    /// (`Executor::disable_parameter_events_on`, the switch C's
    /// `notify_changed_over_dds = false` reaches), so serving its parameters
    /// later publishes nothing for it. A build without parameter services
    /// publishes the topic for no node, so there the option changes nothing.
    NodeOptions& start_parameter_event_publisher(bool start) {
        start_parameter_event_publisher_ = start;
        return *this;
    }

    // --- REFUSED: see NROS_RCLCPP_REFUSE_NODE_OPTIONS -----------------------
    //
    // Each pair is `template <typename T = void>` purely so the
    // `static_assert` is dependent and therefore fires on USE rather than on
    // include. Callers write them exactly as upstream does; deduction picks
    // `T = void` and the assertion reports the migration.

    /// Upstream takes `const std::vector<std::string>&`. Deduced here, so the
    /// same call site binds without this header naming a `std` type — and a
    /// caller passing anything else still gets the migration message rather
    /// than an overload-resolution failure.
    template <typename T> NodeOptions& arguments(const T&) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> const char* const* arguments() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return no_arguments_();
    }

    template <typename T = void> NodeOptions& use_global_arguments(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool use_global_arguments() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& enable_rosout(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool enable_rosout() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& start_parameter_services(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool start_parameter_services() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& allow_undeclared_parameters(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool allow_undeclared_parameters() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void>
    NodeOptions& automatically_declare_parameters_from_overrides(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool automatically_declare_parameters_from_overrides() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& use_intra_process_comms(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool use_intra_process_comms() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& enable_topic_statistics(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool enable_topic_statistics() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

    template <typename T = void> NodeOptions& enable_logger_service(bool) {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return *this;
    }
    template <typename T = void> bool enable_logger_service() const {
        static_assert(detail::refuse<T>::value, NROS_RCLCPP_REFUSE_NODE_OPTIONS);
        return false;
    }

  private:
    /// Never reached — the `static_assert` above fires first. It exists only so
    /// the refused `arguments()` has a return expression of the right type,
    /// keeping the diagnostic to ONE error instead of two.
    static const char* const* no_arguments_() { return nullptr; }

    rcl_clock_type_t clock_type_ = RCL_ROS_TIME;
    // Unconditional, so `sizeof(NodeOptions)` (a `Node` member)
    // stays probe-independent.
    bool start_parameter_event_publisher_ = true;
};

} // namespace rclcpp

#endif // NROS_RCLCPP_OPTIONS_HPP
