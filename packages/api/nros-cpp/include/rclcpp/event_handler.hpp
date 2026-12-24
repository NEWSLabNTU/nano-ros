// nros-cpp: rclcpp's subscription event callbacks
// Freestanding C++ — no exceptions, no STL required

/**
 * @file event_handler.hpp
 * @ingroup grp_node
 * @brief `rclcpp::SubscriptionEventCallbacks` and its deadline payload.
 *
 * Mirrors upstream `rclcpp/event_handler.hpp`: a subscription states its
 * event handlers in `SubscriptionOptions::event_callbacks`, set at
 * `create_subscription`.
 */

#ifndef NROS_RCLCPP_EVENT_HANDLER_HPP
#define NROS_RCLCPP_EVENT_HANDLER_HPP

#include <cstdint>

#include "rclcpp/inplace_fn.hpp"

namespace rclcpp {

/// rclcpp's `QOSDeadlineRequestedInfo` (upstream
/// `rmw_requested_deadline_missed_status_t`): `total_count` is every deadline
/// period the subscription has missed, `total_count_change` those missed since
/// the handler last ran (above 1 when several passed before it could run).
struct QOSDeadlineRequestedInfo {
    int32_t total_count;
    int32_t total_count_change;
};

/// rclcpp's `QOSDeadlineRequestedCallbackType`.
///
/// DIVERGENCE: upstream's is `std::function<void(QOSDeadlineRequestedInfo&)>`;
/// ours is `rclcpp::TrivialFn`, which allocates nothing and compiles the same
/// on a hosted and a freestanding image. A lambda converts to either, so
/// `opts.event_callbacks.deadline_callback = [this](QOSDeadlineRequestedInfo& i)
/// {...};` compiles unchanged. The capture must be trivially copyable
/// (pointers and plain values, e.g. `[this]`): the registration copies it into
/// the executor byte for byte. A capture larger than
/// `NROS_CPP_CALLBACK_CAPACITY` is a `static_assert`.
using QOSDeadlineRequestedCallbackType = TrivialFn<void(QOSDeadlineRequestedInfo&)>;

/// rclcpp's `SubscriptionEventCallbacks`.
///
/// `deadline_callback` is kept by the executor, not the RMW backend: it runs
/// when the subscription has taken no message for its requested deadline, and
/// again for each further period it stays silent, as a job at the
/// subscription's own level (never inside the readiness poll). The deadline is
/// the QoS's (`rclcpp::QoS::deadline`) or, when the QoS states none, the
/// image contract's; when both state one they must agree, and the create is
/// refused otherwise, as it is for a `deadline_callback` with no deadline
/// anywhere.
///
/// DIVERGENCE: upstream's other members (`liveliness_callback`,
/// `message_lost_callback`, `incompatible_qos_callback`, ...) are not here;
/// a polling subscription registers those (`on_liveliness_changed`, ...).
struct SubscriptionEventCallbacks {
    QOSDeadlineRequestedCallbackType deadline_callback;
};

} // namespace rclcpp

#endif // NROS_RCLCPP_EVENT_HANDLER_HPP
