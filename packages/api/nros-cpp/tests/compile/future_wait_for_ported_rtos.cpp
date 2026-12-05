// issue 3114 (W3b) -- upstream's reply wait, spelled as a ported node writes
// it, compiles on an RTOS toolchain:
//
//     auto f = client->async_send_request(request);
//     if (f.wait_for(10ms) == std::future_status::ready) { ... }
//
// The question was whether `wait_for` needs `std::future`. It needs one name
// from `<future>`, `std::future_status`, and `<chrono>` for the budget, and
// both exist on arm-none-eabi's libstdc++ even though it has no threads: what
// it lacks is `std::promise`, which only `share()` needs (refused there). So
// the ported surface, which a package gets by `find_package(rclcpp)` (or
// `ROS2_MAIN`), has `wait_for` on every target. A package on the freestanding
// surface (no `NROS_CPP_STD`) has no `<chrono>` at all, so `10ms` cannot be
// written there either; its wait is `future.wait(executor, timeout_ms, out)`.
//
// Compile-only, by `just check cpp-headers`: hosted, and on arm-none-eabi
// with `-DNROS_CPP_STD=1` (the gthreadless libstdc++ the RTOS images link).

#include <rclcpp/rclcpp.hpp>

#include <chrono>
#include <cstdint>
#include <memory>

#if !defined(NROS_CPP_HAS_STD_FUTURE) || !defined(NROS_CPP_HAS_STD_CHRONO)
#error "compile this probe with -DNROS_CPP_STD=1: it is the ported surface's"
#endif

namespace {

struct Svc {
    struct Request {
        int64_t a = 0;
        static constexpr const char* TYPE_NAME = "demo::srv::dds_::Svc_Request_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = 8;
        static int ffi_serialize(const void*, uint8_t*, size_t, size_t*) { return -1; }
        static int ffi_deserialize(const uint8_t*, size_t, void*) { return -1; }
    };
    struct Response {
        int64_t sum = 0;
        static constexpr const char* TYPE_NAME = "demo::srv::dds_::Svc_Response_";
        static constexpr const char* TYPE_HASH = "RIHS01_stub";
        static const size_t SERIALIZED_SIZE_MAX = 8;
        static int ffi_serialize(const void*, uint8_t*, size_t, size_t*) { return -1; }
        static int ffi_deserialize(const uint8_t*, size_t, void*) { return -1; }
    };
    static constexpr const char* TYPE_NAME = "demo::srv::dds_::Svc_";
};

using namespace std::chrono_literals;

} // namespace

// The client held the way an RTOS port holds it (no `std::promise`, so no
// `Client<S>::SharedPtr` from the future-style client), and waited on as
// upstream waits.
bool ported_wait_for(rclcpp::Node& node) {
    rclcpp::Owned<rclcpp::PollClient<Svc>> client = node.create_client<Svc>("svc");
    auto request = std::make_shared<Svc::Request>();
    auto f = client->async_send_request(request);
    return f.wait_for(10ms) == std::future_status::ready;
}
