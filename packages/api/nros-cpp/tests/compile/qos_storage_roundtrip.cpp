// GitHub #6969 -- `rclcpp::QoS` stores upstream's `rmw_qos_profile_t`, so
// `get_rmw_qos_profile()` hands back a reference that writes through, as
// upstream's does (`qos.get_rmw_qos_profile().depth = 1;`, Autoware's
// `single_depth_sensor_qos`). What changing the storage must not change, each
// held at compile time where the language allows:
//
//   1. every profile survives the C ABI: `qos_from_ffi(qos_to_ffi(q)) == q`,
//      for every preset class, every `qos_table` row, and a custom profile
//      with every field set off its default;
//   2. the presets are still constant expressions (static_asserts below);
//   3. a write through the reference is what the accessors and the C ABI
//      then read, and a const QoS hands back a const reference;
//   4. the windows are still the C ABI's whole milliseconds: a sub-
//      millisecond window written through the reference reaches the ABI
//      rounded UP, never as 0 (which the ABI reads as infinite).
//
// Compiled by `just check cpp-headers` with and without `NROS_CPP_STD`.

#include <rclcpp/rclcpp.hpp>

namespace {

constexpr bool round_trips(const rclcpp::QoS& q) {
    return rclcpp::detail::qos_from_ffi(rclcpp::detail::qos_to_ffi(q)) == q;
}

constexpr rclcpp::QoS custom() {
    return rclcpp::QoS(3)
        .best_effort()
        .transient_local()
        .keep_last(7)
        .deadline(rclcpp::Duration::from_nanoseconds(1500000))
        .lifespan(rclcpp::Duration::from_seconds(2.0))
        .liveliness(rclcpp::LivelinessPolicy::ManualByTopic)
        .liveliness_lease_duration(rclcpp::Duration::from_nanoseconds(250000000))
        .avoid_ros_namespace_conventions(true)
        .tx_express(true);
}

// 1 + 2: constant expressions, and round-trips, at compile time.
static_assert(round_trips(rclcpp::QoS()), "default QoS round-trips");
static_assert(round_trips(rclcpp::SensorDataQoS()), "SensorDataQoS round-trips");
static_assert(round_trips(rclcpp::ServicesQoS()), "ServicesQoS round-trips");
static_assert(round_trips(rclcpp::ParametersQoS()), "ParametersQoS round-trips");
static_assert(round_trips(rclcpp::ParameterEventsQoS()), "ParameterEventsQoS round-trips");
static_assert(round_trips(rclcpp::RosoutQoS()), "RosoutQoS round-trips");
static_assert(round_trips(rclcpp::ClockQoS()), "ClockQoS round-trips");
static_assert(round_trips(rclcpp::BestAvailableQoS()), "BestAvailableQoS round-trips");
static_assert(round_trips(rclcpp::detail::qos_table::default_profile()), "table: default");
static_assert(round_trips(rclcpp::detail::qos_table::sensor_data()), "table: sensor_data");
static_assert(round_trips(rclcpp::detail::qos_table::services_default()), "table: services");
static_assert(round_trips(rclcpp::detail::qos_table::parameters()), "table: parameters");
static_assert(round_trips(rclcpp::detail::qos_table::parameter_events()), "table: events");
static_assert(round_trips(rclcpp::detail::qos_table::rosout()), "table: rosout");
static_assert(round_trips(rclcpp::detail::qos_table::clock()), "table: clock");
static_assert(round_trips(custom()), "a custom profile with every field set round-trips");
static_assert(custom().depth() == 7 && custom().tx_express(), "the custom profile is what it says");
static_assert(rclcpp::detail::qos_to_ffi(custom()).deadline_ms == 2,
              "1.5 ms reaches the ABI as 2 ms");
static_assert(rmw_qos_profile_sensor_data.depth == 5 &&
                  rmw_qos_profile_sensor_data.reliability == RMW_QOS_POLICY_RELIABILITY_BEST_EFFORT,
              "the rmw presets are still constant expressions");
static_assert(rclcpp::SensorDataQoS().get_rmw_qos_profile().depth == 5,
              "get_rmw_qos_profile() is a constant expression on a constant QoS");

// 3: the reference writes through. Upstream's own spelling.
inline rclcpp::SensorDataQoS single_depth_sensor_qos() {
    rclcpp::SensorDataQoS qos;
    qos.get_rmw_qos_profile().depth = 1;
    return qos;
}

constexpr int written_depth() {
    rclcpp::QoS q;
    q.get_rmw_qos_profile().depth = 4;
    q.get_rmw_qos_profile().reliability = RMW_QOS_POLICY_RELIABILITY_BEST_EFFORT;
    return q.depth() * 10 + (q.reliability() == rclcpp::ReliabilityPolicy::BestEffort ? 1 : 0);
}
static_assert(written_depth() == 41, "a write through the reference is what the accessors read");

// 4: sub-millisecond through the reference reaches the ABI rounded up.
constexpr uint32_t written_deadline_ms() {
    rclcpp::QoS q;
    q.get_rmw_qos_profile().deadline = rmw_time_t{0u, 500000u};
    return rclcpp::detail::qos_to_ffi(q).deadline_ms;
}
static_assert(written_deadline_ms() == 1,
              "500 us written through the reference is 1 ms, not infinite");

template <typename T> struct is_const_ref {
    static constexpr bool value = false;
};
template <typename T> struct is_const_ref<const T&> {
    static constexpr bool value = true;
};
static_assert(is_const_ref<decltype(static_cast<const rclcpp::QoS&>(rclcpp::QoS())
                                        .get_rmw_qos_profile())>::value,
              "a const QoS hands back a const reference");

} // namespace

int main() {
    const rclcpp::SensorDataQoS q = single_depth_sensor_qos();
    return (q.depth() == 1 && rclcpp::detail::qos_to_ffi(q).depth == 1 &&
            q.reliability() == rclcpp::ReliabilityPolicy::BestEffort)
               ? 0
               : 1;
}
