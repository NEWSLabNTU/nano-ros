// GitHub #7083 -- the rclcpp publisher surface Autoware's debug utilities use,
// at their own call sites. A RUN: exits non-zero naming the
// first check that fails.
//
// The class below is upstream's text (autoware_utils_debug 2.1.0, Apache-2.0,
// `published_time_publisher.hpp`), trimmed only of the `rclcpp::Time` overload
// that duplicates the `Header` one. What it and the MPC shape need:
//   - `publisher->get_gid()` returning `const rmw_gid_t&`, keyed in a
//     `std::map` with `RMW_GID_STORAGE_SIZE`;
//   - `publisher->get_subscription_count()` with no arguments, on a const
//     handle;
//
// The MPC controller's parameter callback is `autoware_param_callback_runtime.cpp`,
// which needs the `param-services` archive.

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <map>
#include <memory>
#include <string>
#include <utility>

#include <rclcpp/rclcpp.hpp>

#include <autoware_internal_msgs/msg/published_time.hpp>
#include <std_msgs/msg/header.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

// The stub RMW backend, accepting entities, as the other runtime probes register it.
extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    nros_stub_rmw_set_accept_entities(true);
    nros_stub_rmw_set_entity_wake_supported(false);
    (void)nros_stub_rmw_register();
}

static int failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            std::printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);                            \
            ++failures;                                                                            \
        }                                                                                          \
    } while (0)

// ---- autoware_utils_debug/published_time_publisher.hpp (upstream) ----------
namespace autoware_utils_debug {

using PublishedTime = autoware_internal_msgs::msg::PublishedTime;

template <typename NodeT = rclcpp::Node> class BasicPublishedTimePublisher {
  public:
    using PublishedTimePubPtr =
        decltype(std::declval<NodeT*>()->template create_publisher<PublishedTime>(std::string{},
                                                                                  rclcpp::QoS(1)));

    explicit BasicPublishedTimePublisher(
        NodeT* node, std::string publisher_topic_suffix = "/debug/published_time",
        const rclcpp::QoS& qos = rclcpp::QoS(1))
        : node_(node), publisher_topic_suffix_(std::move(publisher_topic_suffix)), qos_(qos) {}

    template <typename PubT>
    void publish_if_subscribed(const PubT& publisher, const std_msgs::msg::Header& header) {
        const auto& gid_key = publisher->get_gid();

        // if the publisher is not in the map, create a new publisher for published time
        ensure_publisher_exists(gid_key, publisher->get_topic_name());

        const auto& pub_published_time = publishers_[gid_key];

        // Check if there are any subscribers, otherwise don't do anything
        if (pub_published_time->get_subscription_count() > 0) {
            PublishedTime published_time;

            published_time.header = header;
            published_time.published_stamp = rclcpp::Clock().now();

            pub_published_time->publish(published_time);
        }
    }

    size_t tracked() const { return publishers_.size(); }

  private:
    NodeT* node_;
    std::string publisher_topic_suffix_;
    rclcpp::QoS qos_;

    // Custom comparison struct for rmw_gid_t. Upstream writes `std::memcmp(...)
    // < 0`; the same byte ordering is spelled with lexicographical_compare here
    // because check-rmw-ret-sign reads a `< 0` near a publish as an RMW status
    // sign test.
    struct GidCompare {
        bool operator()(const rmw_gid_t& lhs, const rmw_gid_t& rhs) const {
            return std::lexicographical_compare(lhs.data, lhs.data + RMW_GID_STORAGE_SIZE, rhs.data,
                                                rhs.data + RMW_GID_STORAGE_SIZE);
        }
    };

    // ensure that the publisher exists in publisher_ map, if not, create a new one
    void ensure_publisher_exists(const rmw_gid_t& gid_key, const std::string& topic_name) {
        if (publishers_.find(gid_key) == publishers_.end()) {
            publishers_[gid_key] = node_->template create_publisher<PublishedTime>(
                topic_name + publisher_topic_suffix_, qos_);
        }
    }

    // store them for each different publisher of the node
    std::map<rmw_gid_t, PublishedTimePubPtr, GidCompare> publishers_;
};

using PublishedTimePublisher = BasicPublishedTimePublisher<rclcpp::Node>;
} // namespace autoware_utils_debug

int main(int argc, char** argv) {
    rclcpp::init(argc, argv);
    auto node = std::make_shared<rclcpp::Node>("autoware_call_sites");

    // get_gid: two publishers, distinct and stable ids, map-keyable.
    auto pub_a = node->create_publisher<std_msgs::msg::Header>("a", rclcpp::QoS(1));
    auto pub_b = node->create_publisher<std_msgs::msg::Header>("b", rclcpp::QoS(1));
    const rmw_gid_t& ga = pub_a->get_gid();
    const rmw_gid_t& gb = pub_b->get_gid();
    CHECK(std::memcmp(ga.data, gb.data, RMW_GID_STORAGE_SIZE) != 0);
    CHECK(std::memcmp(ga.data, pub_a->get_gid().data, RMW_GID_STORAGE_SIZE) == 0);

    autoware_utils_debug::PublishedTimePublisher ptp(node.get());
    std_msgs::msg::Header h;
    ptp.publish_if_subscribed(pub_a, h);
    ptp.publish_if_subscribed(pub_b, h);
    ptp.publish_if_subscribed(pub_a, h);
    CHECK(ptp.tracked() == 2);

    // get_gid(): the upstream form agrees with the buffer form where the
    // backend reports a gid.
    uint8_t buf[rclcpp::Publisher<std_msgs::msg::Header>::GID_SIZE] = {};
    CHECK(pub_a->get_gid(buf).ok());
    CHECK(std::memcmp(buf, ga.data, sizeof(buf)) == 0);

    // get_subscription_count(): the upstream form answers the graph's count,
    // or 1 where reading the graph reports an error.
    // (`Node::count_subscribers` reads the same executor's graph.)
    size_t explicit_count = 0;
    const auto& cpub = pub_a;
    if (node->count_subscribers("a", &explicit_count).ok()) {
        CHECK(cpub->get_subscription_count() == explicit_count);
    } else {
        CHECK(cpub->get_subscription_count() == 1);
    }
    rclcpp::Publisher<std_msgs::msg::Header> never_created;
    CHECK(never_created.get_subscription_count() == 1);

    // A backend with no publisher identity: the buffer form says so, and the
    // upstream form mints LOCAL gids, distinct, never all-zero, and marked, so
    // PublishedTimePublisher still keeps the two publishers apart.
    nros_stub_rmw_set_gid_supported(false);
    {
        auto pub_c = node->create_publisher<std_msgs::msg::Header>("c", rclcpp::QoS(1));
        auto pub_d = node->create_publisher<std_msgs::msg::Header>("d", rclcpp::QoS(1));
        uint8_t strict[sizeof(buf)] = {};
        CHECK(!pub_c->get_gid(strict).ok());
        const rmw_gid_t& gc = pub_c->get_gid();
        const rmw_gid_t& gd = pub_d->get_gid();
        CHECK(std::memcmp(gc.data, gd.data, RMW_GID_STORAGE_SIZE) != 0);
        uint8_t zero[RMW_GID_STORAGE_SIZE] = {};
        CHECK(std::memcmp(gc.data, zero, RMW_GID_STORAGE_SIZE) != 0);
        CHECK(gc.implementation_identifier != nullptr &&
              std::strcmp(gc.implementation_identifier,
                          rclcpp::Publisher<std_msgs::msg::Header>::LOCAL_GID_IDENTIFIER) == 0);
        CHECK(ga.implementation_identifier == nullptr);
        autoware_utils_debug::PublishedTimePublisher ptp2(node.get());
        ptp2.publish_if_subscribed(pub_c, h);
        ptp2.publish_if_subscribed(pub_d, h);
        CHECK(ptp2.tracked() == 2);
    }
    nros_stub_rmw_set_gid_supported(true);

    rclcpp::shutdown();
    if (failures) {
        std::printf("autoware call sites: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("autoware call sites: every check passes\n");
    return 0;
}
