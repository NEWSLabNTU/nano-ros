// GitHub #6969 -- a subscription in a callback group created with
// `automatically_add_to_executor_with_node = false` is upstream's subscription
// NOTHING dispatches: its owner reads it with `sub_->take(msg, info)`.
// Autoware's `autoware_utils_rclcpp::InterProcessPollingSubscriber` is built
// on exactly that, and its header compiles unmodified in `cpp-headers`.
//
// What this RUNS, on the real `libnros_cpp.a` + the stub backend:
//
//   1. `create_callback_group(type, false)` records the flag (it was
//      discarded); the default stays `true`;
//   2. the four-argument `create_subscription<M>(topic, qos, cb, options)`
//      with such a group creates a subscription the backend sees (so it is an
//      entity: the census and the sizing inventory count it, as they count
//      every `nros_cpp_subscription_create`), registers NO callback (spinning
//      never runs it), and `sub->take(msg, info)` returns the staged sample
//      once, then `false`;
//   3. copies of that handle share the subscription and compare equal; two
//      such handles do not; `reset()` on one leaves the other working;
//   4. `take()` on a handle whose samples go to a callback answers `false`
//      and says why ONCE, at error level, through nros_log, however often it
//      is called;
//   5. the caller-storage `create_subscription(Subscription<M>&, ..., options)`
//      registers a callback, so it refuses such a group (`Unsupported`)
//      rather than dispatch what the caller asked not to run.
//
// Hosted only: a freestanding build has no shared handle to hold the
// subscription in, and its create aborts naming why.

#include <rclcpp/rclcpp.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <cstring>
#include <ctime>
#include <memory>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    nros_stub_rmw_set_accept_entities(true);
    nros_stub_rmw_set_entity_wake_supported(false);
    (void)nros_stub_rmw_register();
}

namespace {

int write_i32(int32_t v, uint8_t* buf, size_t cap, size_t* out) {
    if (cap < 8) return -1;
    const uint8_t hdr[4] = {0x00, 0x01, 0x00, 0x00};
    std::memcpy(buf, hdr, 4);
    std::memcpy(buf + 4, &v, 4);
    *out = 8;
    return 0;
}

struct Count {
    using SharedPtr = ::std::shared_ptr<Count>;
    using ConstSharedPtr = ::std::shared_ptr<const Count>;
    int32_t data = 0;
    static constexpr const char* TYPE_NAME = "demo_msgs::msg::dds_::Count_";
    static constexpr const char* TYPE_HASH = "RIHS01_stub_count";
    static constexpr size_t SERIALIZED_SIZE_MAX = 8;
    static int ffi_serialize(const void* m, uint8_t* buf, size_t cap, size_t* out) {
        return write_i32(static_cast<const Count*>(m)->data, buf, cap, out);
    }
    static int ffi_deserialize(const uint8_t* d, size_t len, void* m) {
        if (len != 8) return -1;
        std::memcpy(&static_cast<Count*>(m)->data, d + 4, 4);
        return 0;
    }
};

int failures = 0;
void check(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++failures;
    }
}

size_t g_refusals = 0;
rcl_log_severity_t g_refusal_severity = RCLC_LOG_SEVERITY_TRACE;
extern "C" void capture_sink(void*, rcl_log_severity_t severity, const char*, size_t,
                             const char* message, size_t message_len, const char*, size_t, uint32_t,
                             uint64_t) {
    static const char needle[] = "take() on a subscription with a callback";
    const size_t n = sizeof(needle) - 1;
    for (size_t i = 0; i + n <= message_len; ++i) {
        if (std::memcmp(message + i, needle, n) == 0) {
            ++g_refusals;
            g_refusal_severity = severity;
            return;
        }
    }
}

int g_callbacks = 0;
void on_count(const Count&) {
    ++g_callbacks;
}

void spin_a_while(const std::shared_ptr<rclcpp::Node>& node) {
    for (int i = 0; i < 20; ++i) {
        rclcpp::spin_some(node);
        struct timespec ts = {0, 2 * 1000 * 1000};
        nanosleep(&ts, nullptr);
    }
}

bool stage(const char* topic, int32_t v) {
    uint8_t sample[8];
    size_t len = 0;
    (void)write_i32(v, sample, sizeof(sample), &len);
    return nros_stub_rmw_stage_sample(topic, sample, len);
}

} // namespace

int main(int argc, char** argv) {
    if (!rclc_log_add_sink(&capture_sink, nullptr)) {
        std::fprintf(stderr, "FAIL: rclc_log_add_sink refused the sink\n");
        return 1;
    }
    rclcpp::init(argc, argv);
    {
        auto node = std::make_shared<rclcpp::Node>("taker");

        // 1
        auto unadded =
            node->create_callback_group(rclcpp::CallbackGroupType::MutuallyExclusive, false);
        auto added = node->create_callback_group(rclcpp::CallbackGroupType::MutuallyExclusive);
        check(static_cast<bool>(unadded) && !unadded->automatically_add_to_executor_with_node(),
              "create_callback_group(type, false) records the flag");
        check(added->automatically_add_to_executor_with_node(), "the default group is added");

        // 2
        rclcpp::SubscriptionOptions options;
        options.callback_group = unadded;
        nros_stub_rmw_clear_last_entity_name();
        rclcpp::Subscription<Count>::SharedPtr sub =
            node->create_subscription<Count>("/input/count", rclcpp::QoS(1), &on_count, options);
        check(static_cast<bool>(sub) && sub.poll_subscription() != nullptr,
              "a group not added to the executor gives a subscription nothing dispatches");
        const char* seen = nros_stub_rmw_last_entity_name();
        check(seen != nullptr && std::strstr(seen, "/input/count") != nullptr,
              "the backend created the subscription: it is an entity like any other");
        check(stage("/input/count", 42), "stage a sample");
        spin_a_while(node);
        check(g_callbacks == 0, "spinning never runs the callback of an undispatched subscription");
        Count msg;
        rclcpp::MessageInfo info;
        check(sub->take(msg, info) && msg.data == 42, "take() returns the staged sample");
        check(!sub->take(msg, info), "a second take() finds nothing waiting");

        // 3
        rclcpp::Subscription<Count>::SharedPtr copy = sub;
        check(copy == sub && copy.poll_subscription() == sub.poll_subscription(),
              "a copy shares the subscription");
        rclcpp::Subscription<Count>::SharedPtr other =
            node->create_subscription<Count>("/input/other", rclcpp::QoS(1), &on_count, options);
        check(!(other == sub), "two undispatched subscriptions are different handles");
        sub.reset();
        check(!sub && static_cast<bool>(copy), "reset() empties one copy, not the others");
        check(stage("/input/count", 7), "stage another sample");
        check(copy->take(msg, info) && msg.data == 7, "the remaining copy still takes");

        // 4
        rclcpp::Subscription<Count>::SharedPtr dispatched =
            node->create_subscription<Count>("/input/dispatched", rclcpp::QoS(1), &on_count);
        check(dispatched.poll_subscription() == nullptr, "a default subscription is dispatched");
        const size_t before = g_refusals;
        for (int i = 0; i < 3; ++i) {
            check(!dispatched->take(msg, info), "take() on a dispatched subscription is false");
        }
        check(g_refusals == before + 1, "the misuse is said once, not once per call");
        check(g_refusal_severity == RCLC_LOG_SEVERITY_ERROR, "...at error level");

        // 5
        rclcpp::Subscription<Count> storage;
        rclcpp::Result r = node->create_subscription<Count>(storage, "/input/storage",
                                                            rclcpp::QoS(1), &on_count, options);
        check(r.code() == rclcpp::ErrorCode::Unsupported,
              "a caller-storage callback create refuses a group not added to the executor");
    }
    rclcpp::shutdown();
    if (failures != 0) {
        std::fprintf(stderr, "subscription_take_unadded_group_runtime: %d failure(s)\n", failures);
        return 1;
    }
    std::printf("subscription_take_unadded_group_runtime: OK\n");
    return 0;
}
