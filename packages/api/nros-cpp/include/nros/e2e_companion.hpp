// Receive E2E companion frames from stock ROS 2 publishers, in a C++ node.
// Include <nros/e2e_companion.hpp>; it is not part of <rclcpp/rclcpp.hpp>.
//
// The C++ face of <rclc/e2e_companion.h>. A stock ROS 2 publisher protected
// by the companion library sends each message of a protected topic again as a
// frame on `/si/e2e` plus the topic name. List those topics with
// `set_table()` before creating any subscription: a callback subscription on
// a listed topic then receives the frames, checks each one and calls the
// unchanged callback with the original message. A frame that cannot be
// delivered is passed to the function set with `set_fault_callback()`, on the
// executor's thread, in arrival order.
//
// Needs the `safety-e2e` capability (`NROS_SAFETY_E2E=ON`); without it both
// calls return `ErrorCode::Unsupported`. A polling subscription on a listed
// topic is refused: its buffer has no room for the frame. The header uses no
// standard library.
#ifndef NROS_E2E_COMPANION_HPP
#define NROS_E2E_COMPANION_HPP

#include <stddef.h>
#include <stdint.h>

#include "rclcpp/result.hpp"

#include "rclc/e2e_companion.h"

namespace nros_e2e {
namespace companion {

/// One topic received as companion frames: a fully resolved topic and the
/// Data ID its frames carry.
using Topic = rclc_e2e_companion_topic_t;
/// A frame that could not be delivered; valid only during the callback.
using Fault = rclc_e2e_companion_fault_t;
/// Why: `RCLC_E2E_COMPANION_SHORT_HEADER`, `RCLC_E2E_COMPANION_LENGTH_MISMATCH`,
/// `RCLC_E2E_COMPANION_CRC_MISMATCH` or `RCLC_E2E_COMPANION_WRONG_DATA_ID`.
using FaultKind = rclc_e2e_companion_fault_kind_t;
/// Told about every refused frame, with the context it was set with.
using FaultCallback = void (*)(const Fault* fault, void* context);

/// Set the topics received as companion frames. The array and its strings are
/// not copied: keep them for the life of the process (a `static` array of
/// string literals). `count == 0` clears the table.
///
/// ```cpp
/// static const nros_e2e::companion::Topic topics[] = {
///     {"/planning/scenario_planning/trajectory", 0x0101},
/// };
/// nros_e2e::companion::set_table(topics, 1);
/// ```
inline ::rclcpp::Result set_table(const Topic* topics, size_t count) {
    return ::rclcpp::Result(static_cast<int32_t>(rclc_e2e_companion_set_table(topics, count)));
}

/// The same, for a static array whose length the compiler knows.
template <size_t N> inline ::rclcpp::Result set_table(const Topic (&topics)[N]) {
    return set_table(topics, N);
}

/// Set (or, with `nullptr`, clear) the function told about every refused
/// frame. It runs inside the subscription's take, between the messages
/// delivered around the refused frame.
inline ::rclcpp::Result set_fault_callback(FaultCallback callback, void* context = nullptr) {
    return ::rclcpp::Result(
        static_cast<int32_t>(rclc_e2e_companion_set_fault_callback(callback, context)));
}

} // namespace companion

/// Mark this image's time base valid or invalid, for every E2E age check.
/// While it is invalid, every message age is unknown, so a subscription with
/// a latency bound reads each message as late: reported, never passed. Valid
/// by default; call it with `true` once the time base is trusted.
inline ::rclcpp::Result set_time_base_valid(bool valid) {
    return ::rclcpp::Result(static_cast<int32_t>(rclc_e2e_set_time_base_valid(valid)));
}

} // namespace nros_e2e

#endif // NROS_E2E_COMPANION_HPP
