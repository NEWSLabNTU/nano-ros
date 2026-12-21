// GitHub #7083 -- a publisher's `SharedPtr` copies, as upstream's does.
//
// Autoware's `autoware_utils_debug::TimeKeeper` takes a
// `rclcpp::Publisher<M>::SharedPtr` by value and keeps the copy, publishing
// through it while the node keeps its own. That needs a handle that copies and
// a count that is safe when copies are made and dropped from several threads.
//
// A RUN against the stub RMW, which counts live entities and publishes:
//   1. the TimeKeeper shape: a copy shares the SAME publisher, use_count()
//      follows the copies, and the publisher survives until the LAST handle
//      goes, then is destroyed exactly once;
//   2. copy-assignment, self-assignment, move, and the nullptr spellings;
//   3. four threads copying and dropping one handle 100,000 times each leave
//      the count where it started, and the publisher is still destroyed once.
//
// The static pool's exhaustion and reuse are Rust unit tests in
// `nros-cpp/src/publisher_block.rs`; this host build allocates blocks from the
// heap.

#include <rclcpp/rclcpp.hpp>

#include <diagnostic_msgs/msg/key_value.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <thread>
#include <utility>
#include <vector>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    nros_stub_rmw_set_accept_entities(true);
    nros_stub_rmw_set_entity_wake_supported(false);
    (void)nros_stub_rmw_register();
}

namespace {

int failures = 0;

void check(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++failures;
    }
}

using Msg = diagnostic_msgs::msg::KeyValue;

// The shape of autoware_utils_debug::TimeKeeper: the publisher handle is taken
// by value and kept.
class TimeKeeper {
  public:
    explicit TimeKeeper(rclcpp::Publisher<Msg>::SharedPtr publisher)
        : publisher_(std::move(publisher)) {}
    bool report() {
        Msg m;
        return publisher_->publish(m).ok();
    }
    const rclcpp::Publisher<Msg>* publisher() const { return publisher_.get(); }

  private:
    rclcpp::Publisher<Msg>::SharedPtr publisher_;
};

} // namespace

int main(int argc, char** argv) {
    rclcpp::init(argc, argv);
    auto node = std::make_shared<rclcpp::Node>("shared_publisher");
    const int32_t live_with_node = nros_stub_rmw_live_entities();

    // (1) the TimeKeeper shape.
    {
        auto pub = node->create_publisher<Msg>("processing_time", rclcpp::QoS(1));
        check(static_cast<bool>(pub), "create_publisher returns a live handle");
        check(pub.use_count() == 1, "one handle after creation");
        check(nros_stub_rmw_live_entities() == live_with_node + 1, "one publisher exists");
        {
            TimeKeeper keeper(pub);
            check(pub.use_count() == 2, "the keeper's copy is counted");
            // The message stand-in's publish never reaches the stub RMW, so
            // "the same publisher" is checked by identity.
            check(keeper.publisher() == pub.get(), "the copy refers to the same publisher");
            check(keeper.report(), "the copy publishes");
            pub.reset();
            check(!pub && pub.use_count() == 0, "reset() empties this handle");
            check(nros_stub_rmw_live_entities() == live_with_node + 1,
                  "the publisher outlives a dropped handle while a copy holds it");
            check(keeper.report(), "the last copy still publishes");
        }
        check(nros_stub_rmw_live_entities() == live_with_node,
              "the last handle destroys the publisher");
    }

    // (2) assignment, move, nullptr.
    {
        auto a = node->create_publisher<Msg>("a", rclcpp::QoS(1));
        auto b = node->create_publisher<Msg>("b", rclcpp::QoS(1));
        check(a != b, "two publishers are two handles");
        rclcpp::Publisher<Msg>::SharedPtr c = a;
        check(c == a && a.use_count() == 2, "a copy compares equal and is counted");
        c = b;
        check(c == b && a.use_count() == 1 && b.use_count() == 2,
              "copy-assignment moves the count from one publisher to the other");
        auto& self = c;
        c = self;
        check(c == b && b.use_count() == 2, "self-assignment changes nothing");
        rclcpp::Publisher<Msg>::SharedPtr d = std::move(c);
        check(!c && c == nullptr && d == b && b.use_count() == 2,
              "a move transfers the handle and leaves the source empty");
        d = nullptr;
        check(d == nullptr && b.use_count() == 1, "assigning nullptr drops the handle");
        b = a;
        check(nros_stub_rmw_live_entities() == live_with_node + 1,
              "overwriting the last handle to b destroys b");
    }
    check(nros_stub_rmw_live_entities() == live_with_node, "every publisher is gone");

    // (3) copies made and dropped from four threads at once.
    {
        auto pub = node->create_publisher<Msg>("threads", rclcpp::QoS(1));
        std::vector<std::thread> threads;
        for (int t = 0; t < 4; ++t) {
            threads.emplace_back([&pub] {
                for (int i = 0; i < 100000; ++i) {
                    rclcpp::Publisher<Msg>::SharedPtr copy = pub;
                    rclcpp::Publisher<Msg>::SharedPtr moved = std::move(copy);
                    (void)moved;
                }
            });
        }
        for (auto& th : threads)
            th.join();
        check(pub.use_count() == 1, "400,000 copies dropped from 4 threads leave one handle");
        check(nros_stub_rmw_live_entities() == live_with_node + 1,
              "no copy destroyed the publisher early");
    }
    check(nros_stub_rmw_live_entities() == live_with_node,
          "the publisher is destroyed exactly once, by the last handle");

    rclcpp::shutdown();
    if (failures != 0) {
        std::fprintf(stderr, "shared publisher: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("shared publisher: every check passes\n");
    return 0;
}
