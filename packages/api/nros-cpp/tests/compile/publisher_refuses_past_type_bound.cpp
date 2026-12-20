// GitHub #7303 -- `rclcpp::Publisher<M>::publish_serialized` refuses bytes past
// the bound `M` states, before the transport, and never refuses a type that
// states none.
//
// RUNTIME, with the runtime seam stubbed in this TU (the same arrangement as
// publisher_publish_guards_initialized.cpp, and for the same reason: a stub is
// what lets "the transport was NOT reached" be asserted, and a missing function
// cannot be ignored by the loader). The bound check comes first because it is
// a property of the bytes alone, so a default-constructed publisher exercises
// it: past the bound is `ExceedsBound`, within it falls through to
// `NotInitialized`, and in neither case is the runtime entered.
//
// `Limited` states a derived bound the way a generated header does (the
// `nros_derived_size_bounds` marker and `RX_MAX_SERIALIZED_SIZE`, which is the
// bound a type gets from an inline cap or, for a heap-storage type, from a
// stated `max_serialized`). `Legacy` states nothing, as a hand-written type.

#include <cstdio>
#include <cstdlib>

#include <rclcpp/rclcpp.hpp>
#include <rclcpp/publisher.hpp>

namespace {

bool g_runtime_entered = false;

struct Limited {
    using nros_derived_size_bounds = void;
    static constexpr size_t TX_MAX_SERIALIZED_SIZE = 64;
    static constexpr size_t RX_MAX_SERIALIZED_SIZE = 64;
    template <class = void> struct tx_size_bound {
        static constexpr size_t value = 64;
    };
    template <class = void> struct rx_size_bound {
        static constexpr size_t value = 64;
    };
    static nros_cpp_ret_t ffi_publish(void*, const Limited*) { return 0; }
};

struct Legacy {
    static constexpr size_t SERIALIZED_SIZE_MAX = 16;
    static nros_cpp_ret_t ffi_publish(void*, const Legacy*) { return 0; }
};

int failures = 0;

void check(bool cond, const char* what) {
    if (!cond) {
        ::std::fprintf(stderr, "FAIL: %s\n", what);
        ++failures;
    }
}

} // namespace

extern "C" {

nros_cpp_ret_t nros_cpp_publish_raw(void* storage, const uint8_t* data, size_t len) {
    (void)storage;
    (void)data;
    (void)len;
    g_runtime_entered = true;
    return 0;
}

nros_cpp_ret_t nros_cpp_publisher_loan(void* storage, size_t requested_len, uint8_t** out_buf,
                                       size_t* out_cap, void** out_token) {
    (void)storage;
    (void)requested_len;
    (void)out_buf;
    (void)out_cap;
    (void)out_token;
    g_runtime_entered = true;
    return 0;
}

nros_cpp_ret_t nros_cpp_publisher_discard(void* storage, void* token) {
    (void)storage;
    (void)token;
    g_runtime_entered = true;
    return 0;
}

nros_cpp_ret_t nros_cpp_publisher_destroy(void* storage) {
    (void)storage;
    g_runtime_entered = true;
    return 0;
}

nros_cpp_ret_t nros_cpp_publisher_assert_liveliness(void* storage) {
    (void)storage;
    g_runtime_entered = true;
    return 0;
}

} // extern "C"

int main() {
    static_assert(::rclcpp::detail::publish_limit<Limited>::value == 64,
                  "a type with a derived bound is limited by it");
    static_assert(::rclcpp::detail::publish_limit<Legacy>::value == 0,
                  "a type that states no bound has no limit");

    static uint8_t bytes[4096] = {};
    rclcpp::Publisher<Limited> limited;
    rclcpp::Publisher<Legacy> legacy;

    check(limited.publish_serialized(bytes, 65).raw() == NROS_CPP_RET_EXCEEDS_BOUND,
          "65 bytes past a 64-byte bound is refused with EXCEEDS_BOUND");
    check(limited.publish_serialized(bytes, 64).raw() == NROS_CPP_RET_NOT_INIT,
          "64 bytes within the bound is not refused by it");
    check(legacy.publish_serialized(bytes, sizeof bytes).raw() == NROS_CPP_RET_NOT_INIT,
          "a type that states no bound is never refused by one");
    check(static_cast<int32_t>(::rclcpp::ErrorCode::ExceedsBound) == NROS_CPP_RET_EXCEEDS_BOUND,
          "ErrorCode::ExceedsBound is the FFI's code");
    check(!g_runtime_entered, "no call reached the runtime");

    if (failures != 0) return EXIT_FAILURE;
    ::std::printf("publisher_refuses_past_type_bound: OK\n");
    return EXIT_SUCCESS;
}
