// GitHub #6969 -- Autoware's `autoware_utils_rclcpp` headers, UNMODIFIED
// (`autoware-utils-upstream/`), built and run against nano-ros's rclcpp:
//
//   1. `InterProcessPollingSubscriber<M>` (policy `Latest`, the default): its
//      constructor makes a callback group with
//      `automatically_add_to_executor_with_node = false` and a subscription in
//      it whose callback is `assert(false)`. Spinning must never run that
//      callback, and `take_data()` returns the newest sample, then keeps
//      returning it when nothing new arrived;
//   2. policy `Newest`: the sample, then null;
//   3. policy `All`: every waiting sample, in order, then none;
//   4. `single_depth_sensor_qos()`, which writes `depth = 1` through
//      `get_rmw_qos_profile()`, gives a depth-1 sensor profile;
//   5. `parameter.hpp` is included and compiles: it names
//      `rclcpp::SyncParametersClient` in `wait_for_param`, which nobody calls
//      here, so the name's refusal never fires.
//
// Built with exceptions on, as an ament package is: the header `throw`s on a
// depth above 1.

#include <autoware_utils_rclcpp/parameter.hpp>
#include <autoware_utils_rclcpp/polling_subscriber.hpp>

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

bool stage(const char* topic, int32_t v) {
    uint8_t sample[8];
    size_t len = 0;
    (void)write_i32(v, sample, sizeof(sample), &len);
    return nros_stub_rmw_stage_sample(topic, sample, len);
}

void spin_a_while(const std::shared_ptr<rclcpp::Node>& node) {
    for (int i = 0; i < 20; ++i) {
        rclcpp::spin_some(node);
        struct timespec ts = {0, 2 * 1000 * 1000};
        nanosleep(&ts, nullptr);
    }
}

} // namespace

int main(int argc, char** argv) {
    rclcpp::init(argc, argv);
    {
        auto node = std::make_shared<rclcpp::Node>("poller");
        using autoware_utils_rclcpp::InterProcessPollingSubscriber;
        namespace policy = autoware_utils_rclcpp::polling_policy;

        // 1 -- Latest. The callback is `assert(false)`: a spin that ran it aborts.
        InterProcessPollingSubscriber<Count> latest(node.get(), "/poll/latest");
        check(latest.take_data() == nullptr, "Latest: nothing yet");
        check(stage("/poll/latest", 5), "stage");
        spin_a_while(node);
        auto got = latest.take_data();
        check(got != nullptr && got->data == 5, "Latest: the sample");
        got = latest.take_data();
        check(got != nullptr && got->data == 5, "Latest: still the last sample");

        // 2 -- Newest
        auto newest = InterProcessPollingSubscriber<Count, policy::Newest>::create_subscription(
            node.get(), "/poll/new");
        check(stage("/poll/new", 9), "stage");
        got = newest->take_data();
        check(got != nullptr && got->data == 9, "Newest: the sample");
        check(newest->take_data() == nullptr, "Newest: then null");

        // 3 -- All
        InterProcessPollingSubscriber<Count, policy::All> all(node.get(), "/poll/all",
                                                              rclcpp::QoS(10));
        check(stage("/poll/all", 1) && stage("/poll/all", 2), "stage two");
        auto every = all.take_data();
        check(every.size() == 2 && every[0]->data == 1 && every[1]->data == 2,
              "All: both samples, in order");
        check(all.take_data().empty(), "All: then none");

        // 4
        const rclcpp::QoS qos = autoware_utils_rclcpp::single_depth_sensor_qos();
        check(qos.depth() == 1 && qos.reliability() == rclcpp::ReliabilityPolicy::BestEffort,
              "single_depth_sensor_qos(): a depth-1 sensor profile");
    }
    rclcpp::shutdown();
    if (failures != 0) {
        std::fprintf(stderr, "autoware_utils_polling_runtime: %d failure(s)\n", failures);
        return 1;
    }
    std::printf("autoware_utils_polling_runtime: OK\n");
    return 0;
}
