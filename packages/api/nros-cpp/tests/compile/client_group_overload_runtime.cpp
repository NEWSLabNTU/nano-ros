// issue 3114 (W3a) -- `create_client<S>(name, qos, group)`, upstream's
// trailing callback group, spelled the way an Autoware node on Humble writes
// it:
//
//     client_ = create_client<S>("srv", rmw_qos_profile_services_default, group);
//
// with `group` from `create_callback_group(MutuallyExclusive)`. There was no
// such overload, so the line did not compile. The group is upstream's
// anonymous token, which reads as the node default, so the client is the
// two-argument one and works the same: on a hosted build it binds to
// `rclcpp::Client<S>::SharedPtr` and its per-request callback runs from the
// executor; on a freestanding build it is held as
// `rclcpp::Owned<rclcpp::PollClient<S>>` (the documented replacement, since a
// shared handle needs `std::promise`) and read with `is_ready` / `try_take`.
//
// RUNTIME on the stub backend (hosted), and syntax-checked freestanding by
// `just check cpp-runtime`.

#include "rclcpp/rclcpp.hpp"

extern "C" {
#include "stub_rmw_backend.h"
}

#include <chrono>
#include <cstdio>
#include <cstring>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

namespace {

struct AddTwoInts {
    struct Request {
        int64_t a = 0;
        int64_t b = 0;
        static constexpr const char* TYPE_NAME =
            "example_interfaces::srv::dds_::AddTwoInts_Request_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = sizeof(int64_t) * 2;
        static int ffi_serialize(const void* msg, uint8_t* buf, size_t cap, size_t* out) {
            if (cap < sizeof(Request)) return -1;
            ::std::memcpy(buf, msg, sizeof(Request));
            *out = sizeof(Request);
            return 0;
        }
        static int ffi_deserialize(const uint8_t* data, size_t len, void* out) {
            if (len != sizeof(Request)) return -1;
            ::std::memcpy(out, data, sizeof(Request));
            return 0;
        }
    };
    struct Response {
        int64_t sum = 0;
        static constexpr const char* TYPE_NAME =
            "example_interfaces::srv::dds_::AddTwoInts_Response_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = sizeof(int64_t);
        static int ffi_serialize(const void* msg, uint8_t* buf, size_t cap, size_t* out) {
            if (cap < sizeof(Response)) return -1;
            ::std::memcpy(buf, msg, sizeof(Response));
            *out = sizeof(Response);
            return 0;
        }
        static int ffi_deserialize(const uint8_t* data, size_t len, void* out) {
            if (len != sizeof(Response)) return -1;
            ::std::memcpy(out, data, sizeof(Response));
            return 0;
        }
    };
    static constexpr const char* TYPE_NAME = "example_interfaces::srv::dds_::AddTwoInts_";
};

int g_failures = 0;

void check(bool cond, const char* what) {
    if (!cond) {
        ++g_failures;
        std::fprintf(stderr, "FAIL: %s\n", what);
    }
}

void stage_sum_for(int64_t seq, int64_t sum) {
    AddTwoInts::Response resp;
    resp.sum = sum;
    check(nros_stub_rmw_stage_reply_for(seq, reinterpret_cast<const uint8_t*>(&resp), sizeof(resp)),
          "stage a reply for a request id on the stub");
}

void spin_for(const rclcpp::Node::SharedPtr& node, int ms) {
    const auto end = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
    while (std::chrono::steady_clock::now() < end) {
        rclcpp::spin_some(node);
    }
}

/// Every target, freestanding included: the future-style client, created
/// with a group and held by value.
rclcpp::Owned<rclcpp::PollClient<AddTwoInts>> make_poll_client(rclcpp::Node& node,
                                                               const rclcpp::CallbackGroup* group) {
    return node.create_client<AddTwoInts>("add_two_ints_poll", rmw_qos_profile_services_default,
                                          group);
}

} // namespace

#if defined(NROS_CPP_HAS_STD_PROMISE)
int main() {
    if (!rclcpp::init_with_rmw(NROS_STUB_RMW_NAME, nullptr, 0, "i3114").ok()) {
        std::fprintf(stderr, "client_group_overload_runtime: init on the stub failed\n");
        return 1;
    }
    nros_stub_rmw_set_accept_entities(true);
    auto node = rclcpp::Node::make_shared("i3114_client");
    check(node && node->initialized(), "a node comes up on the stub backend");
    auto group = node->create_callback_group(rclcpp::CallbackGroupType::MutuallyExclusive);

    // --- hosted: Client<S>::SharedPtr, per-request callback ----------------
    {
        rclcpp::Client<AddTwoInts>::SharedPtr client = node->create_client<AddTwoInts>(
            "add_two_ints", rmw_qos_profile_services_default, group);
        int64_t got = -1;
        auto req = std::make_shared<AddTwoInts::Request>();
        req->a = 3;
        req->b = 4;
        auto f = client->async_send_request(
            req, [&](rclcpp::Client<AddTwoInts>::SharedFuture fut) { got = fut.get()->sum; });
        stage_sum_for(f.request_id, 7);
        spin_for(node, 100);
        check(got == 7, "a client created with a group gets its reply in its callback");
    }

    // --- the future-style client, created with a group, held by value ------
    {
        rclcpp::Owned<rclcpp::PollClient<AddTwoInts>> client = make_poll_client(*node, group);
        AddTwoInts::Request req;
        req.a = 5;
        req.b = 6;
        auto f = client->send_request(req);
        stage_sum_for(nros_stub_rmw_last_request_seq(), 11);
        spin_for(node, 50);
        AddTwoInts::Response resp;
        check(f.is_ready() && f.try_take(resp).ok() && resp.sum == 11,
              "the future-style client created with a group reads its reply");
    }

    if (g_failures != 0) {
        std::fprintf(stderr, "client_group_overload_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("client_group_overload_runtime: OK\n");
    return 0;
}
#endif // NROS_CPP_HAS_STD_PROMISE
