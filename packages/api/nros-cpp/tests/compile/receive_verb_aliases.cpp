// Phase 379 W6 decision 1 — the C++ non-blocking receive verb under its rclcpp
// name. The old `try_recv*` spellings were `[[deprecated]]` forwarders until
// phase-482 W6 deleted them.
//
// `PollSubscription<M>::try_recv` and `rclcpp::Subscription::take` are THE SAME
// OPERATION — non-blocking, consuming, reporting emptiness without failing —
// so the ledger's `c:take` / `cpp:Subscription::take` /
// `cpp:Subscription::take_serialized` / `cpp:Service::take_request` rows are a
// naming defect, not a platform divergence. `_raw` becomes `_serialized`
// because that is ROS 2's word for the pre-CDR byte form
// (`rcl_take_serialized_message`).
//
// The header `-fsyntax-only` loop in `just check cpp` only PARSES the
// templates; it does not instantiate them. This TU instantiates both classes
// against a message / service type matching the generated shape, so the method
// BODIES are type-checked.

#include <rclcpp/rclcpp.hpp>

#include <type_traits>
#include <cstddef>

// The validated subscription's own bound is appended to the FFI options, so
// the fields before it keep their offsets.
static_assert(offsetof(nros_cpp_subscription_options_t, max_latency_ms) >
                  offsetof(nros_cpp_subscription_options_t, callback_group),
              "max_latency_ms is appended after callback_group");
// The Data ID is appended after the latency bound.
static_assert(offsetof(nros_cpp_subscription_options_t, data_id) >
                  offsetof(nros_cpp_subscription_options_t, max_latency_ms),
              "data_id is appended after max_latency_ms");
static_assert(offsetof(nros_cpp_publisher_options_t, data_id) == 0,
              "data_id is the publisher options' first field");

namespace nros_cpp_receive_verb_alias_test {

// Mirror of a codegen'd message (cf. std_msgs/msg/Int32).
struct Int32 {
    int32_t data{0};
    static const size_t SERIALIZED_SIZE_MAX = 16;
    static constexpr const char* TYPE_NAME = "std_msgs::msg::dds_::Int32_";
    static constexpr const char* TYPE_HASH = "RIHS01_int32_stub";
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
};

// Mirror of a codegen'd service (cf. example_interfaces/srv/AddTwoInts).
struct AddTwoInts {
    using Request = Int32;
    using Response = Int32;
    static constexpr const char* TYPE_NAME = "example_interfaces::srv::dds_::AddTwoInts_";
    static constexpr const char* TYPE_HASH = "RIHS01_addtwoints_stub";
};

// 1. The renamed methods exist and their bodies type-check.
inline ::rclcpp::Result instantiate_new(::rclcpp::PollSubscription<Int32>& sub,
                                        ::rclcpp::PollService<AddTwoInts>& srv) {
    Int32 msg{};
    uint8_t buf[64];
    uint8_t att[16];
    size_t len = 0;
    size_t att_len = 0;
    size_t lens[4];
    size_t count = 0;
    int64_t seq = 0;
    nros_cpp_integrity_status_t status{};

    ::rclcpp::Result r = sub.take(msg);
    (void)sub.take_serialized(buf, sizeof(buf), len);
    (void)sub.take_serialized_with_attachment(buf, sizeof(buf), len, att, sizeof(att), att_len);
    (void)sub.take_sequence(buf, 16, 4, lens, count);
    (void)sub.take_validated(msg, status);
    (void)status.publisher_changed;
    (void)status.age_ms;
    (void)status.late;
    rclcpp::SubscriptionOptions bounded;
    bounded.max_latency_ms = 100u;
    bounded.data_id = 0x0101u;
    (void)bounded;
    rclcpp::PublisherOptions stated;
    stated.data_id = 0x0101u;
    (void)stated;
    (void)srv.take_request(msg, seq);
    return r;
}

static_assert(std::is_same<decltype(std::declval<::rclcpp::PollSubscription<Int32>&>().take(
                               std::declval<Int32&>())),
                           ::rclcpp::Result>::value,
              "PollSubscription<M>::take must return rclcpp::Result");

} // namespace nros_cpp_receive_verb_alias_test
