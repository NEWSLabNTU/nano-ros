// #6589 — a C++ polling subscription tells the backend its receive-buffer
// size when it is created.
//
// `nros_cpp_subscription_create` took no size, so every C++ polling
// subscription reached the backend with `rx_buffer_hint = 0` and zenoh gave it
// the small receive class: any sample above about 1 KiB was dropped before a
// take could see it. `Node::create_subscription(PollSubscription<M>&, ...)` now
// calls `nros_cpp_subscription_create_with_options` with M's bound. Against the
// stub backend, which records the hint each subscription is created with, this
// probe checks:
//
//   1. a type with a derived bound asks for `RX_MAX_SERIALIZED_SIZE`;
//   2. a legacy type asks for its `SERIALIZED_SIZE_MAX` estimate;
//   3. an unbounded type asks for nothing (0, the backend's default) and is
//      still creatable;
//   4. the FFI directly: explicit options carry the caller's number, NULL
//      options and the old symbol carry 0.
//
// Negative control: before any subscription the stub reports UINT32_MAX, so a
// probe that never reached the backend cannot read as "0 = default".

#include "rclcpp/rclcpp.hpp"

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <cstring>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

namespace {

int g_failures = 0;

void check_u32(uint32_t got, uint32_t expect, const char* what) {
    if (got != expect) {
        ++g_failures;
        std::fprintf(stderr, "FAIL: %s — expected %u, got %u\n", what, (unsigned)expect,
                     (unsigned)got);
    }
}

void check_ok(long rc, const char* what) {
    if (rc != 0) {
        ++g_failures;
        std::fprintf(stderr, "FAIL: %s — returned %ld\n", what, rc);
    }
}

// The three shapes `size_bound.hpp` distinguishes, as codegen emits them.
struct Bounded {
    int32_t data{0};
    static constexpr const char* TYPE_NAME = "p::msg::dds_::Bounded_";
    static constexpr const char* TYPE_HASH = "RIHS01_bounded_stub";
    // Deliberately different from the derived bound: the hint must not read it.
    static const size_t SERIALIZED_SIZE_MAX = 1170;
    using nros_derived_size_bounds = void;
    static constexpr size_t TX_MAX_SERIALIZED_SIZE = 4093;
    static constexpr size_t RX_MAX_SERIALIZED_SIZE = 4097;
    template <class = void> struct tx_size_bound {
        static constexpr size_t value = 4093;
    };
    template <class = void> struct rx_size_bound {
        static constexpr size_t value = 4097;
    };
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
};

struct Legacy {
    int32_t data{0};
    static constexpr const char* TYPE_NAME = "p::msg::dds_::Legacy_";
    static constexpr const char* TYPE_HASH = "RIHS01_legacy_stub";
    static const size_t SERIALIZED_SIZE_MAX = 16;
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
};

struct Unbounded {
    int32_t data{0};
    static constexpr const char* TYPE_NAME = "p::msg::dds_::Unbounded_";
    static constexpr const char* TYPE_HASH = "RIHS01_unbounded_stub";
    static const size_t SERIALIZED_SIZE_MAX = 264;
    using nros_derived_size_bounds = void;
    template <class NROS_size_bound_required = void> struct tx_size_bound {
        static_assert(::rclcpp::detail::size_bound_dependent_false<NROS_size_bound_required>::value,
                      "p/Unbounded states no serialized-size bound");
        static constexpr size_t value = 0;
    };
    template <class NROS_size_bound_required = void> struct rx_size_bound {
        static_assert(::rclcpp::detail::size_bound_dependent_false<NROS_size_bound_required>::value,
                      "p/Unbounded states no serialized-size bound");
        static constexpr size_t value = 0;
    };
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
};

alignas(8) unsigned char g_raw_sub[NROS_SUBSCRIBER_SIZE];

} // namespace

int main() {
    // Negative control, before anything is created.
    check_u32(nros_stub_rmw_last_subscription_rx_hint(), UINT32_MAX,
              "negative control: no subscription has reached the stub yet");

    nros_stub_rmw_set_accept_entities(true);
    if (!rclcpp::init_with_rmw(NROS_STUB_RMW_NAME, nullptr, 0, "rx_hint").ok()) {
        std::fprintf(stderr, "poll_subscription_rx_hint_runtime: init on the stub failed\n");
        return 1;
    }
    rclcpp::Node node("rx_hint");

    // ---- 1-3. the template, one shape at a time ----
    {
        rclcpp::PollSubscription<Bounded> sub;
        check_ok(node.create_subscription(sub, "/bounded", rclcpp::QoS(1)).raw(),
                 "create PollSubscription<Bounded>");
        check_u32(nros_stub_rmw_last_subscription_rx_hint(), 4097,
                  "a bounded type asks for RX_MAX_SERIALIZED_SIZE");
    }
    {
        rclcpp::PollSubscription<Legacy> sub;
        check_ok(node.create_subscription(sub, "/legacy", rclcpp::QoS(1)).raw(),
                 "create PollSubscription<Legacy>");
        check_u32(nros_stub_rmw_last_subscription_rx_hint(), 16,
                  "a legacy type asks for its SERIALIZED_SIZE_MAX estimate");
    }
    {
        rclcpp::PollSubscription<Unbounded> sub;
        check_ok(node.create_subscription(sub, "/unbounded", rclcpp::QoS(1)).raw(),
                 "create PollSubscription<Unbounded>");
        check_u32(nros_stub_rmw_last_subscription_rx_hint(), 0,
                  "an unbounded type states no hint, so the backend default applies");
    }

    // ---- 4. the FFI directly ----
    nros_cpp_qos_t qos;
    std::memset(&qos, 0, sizeof(qos));
    qos.depth = 1;
    const nros_cpp_node_t* h = node.ffi_handle();
    nros_cpp_subscription_options_t opts = nros_cpp_subscription_default_options();
    opts.rx_buffer_hint = 8192;
    check_ok(nros_cpp_subscription_create_with_options(h, "/explicit", Legacy::TYPE_NAME,
                                                       Legacy::TYPE_HASH, qos, &opts, g_raw_sub),
             "create with explicit options");
    check_u32(nros_stub_rmw_last_subscription_rx_hint(), 8192,
              "explicit options carry the caller's hint");
    (void)nros_cpp_subscription_destroy(g_raw_sub);

    check_ok(nros_cpp_subscription_create_with_options(h, "/null_opts", Legacy::TYPE_NAME,
                                                       Legacy::TYPE_HASH, qos, nullptr, g_raw_sub),
             "create with NULL options");
    check_u32(nros_stub_rmw_last_subscription_rx_hint(), 0, "NULL options state no hint");
    (void)nros_cpp_subscription_destroy(g_raw_sub);

    opts.rx_buffer_hint = 8192;
    check_ok(nros_cpp_subscription_create_with_options(h, "/sentinel", Legacy::TYPE_NAME,
                                                       Legacy::TYPE_HASH, qos, &opts, g_raw_sub),
             "re-arm the stub with a non-zero hint");
    (void)nros_cpp_subscription_destroy(g_raw_sub);
    check_ok(nros_cpp_subscription_create(h, "/old_symbol", Legacy::TYPE_NAME, Legacy::TYPE_HASH,
                                          qos, g_raw_sub),
             "create through the old symbol");
    check_u32(nros_stub_rmw_last_subscription_rx_hint(), 0,
              "the old symbol forwards NULL options, so states no hint");
    (void)nros_cpp_subscription_destroy(g_raw_sub);

    if (g_failures != 0) {
        std::fprintf(stderr, "poll_subscription_rx_hint_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("poll_subscription_rx_hint_runtime: OK\n");
    return 0;
}
