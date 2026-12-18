// Stand-in for the codegen'd `logging_demo/srv/config_logger.hpp`
// (GitHub #7080's compile test).
//
// The shape is what `nros interface generate cpp` emits for ROS Humble's
// logging_demo/srv/ConfigLogger (codegen version 23): `FixedString<256>`
// fields, the rosidl pointer aliases on a hosted build, `TYPE_NAME`,
// `TYPE_HASH`, `SERIALIZED_SIZE_MAX`, and the
// `ffi_*` entry points. The entry points return 0 here instead of calling the
// generated FFI, so the test needs no codegen and links nothing generated.

#ifndef NROS_RCUTILS_TEST_LOGGING_DEMO_SRV_CONFIG_LOGGER_HPP
#define NROS_RCUTILS_TEST_LOGGING_DEMO_SRV_CONFIG_LOGGER_HPP

#include <cstddef>
#include <cstdint>
#include <memory>

#include "rclcpp/fixed_string.hpp"

namespace logging_demo {
namespace srv {

struct ConfigLogger {
    struct Request {
        rclcpp::FixedString<256> logger_name = {};
        rclcpp::FixedString<256> level = {};
        using SharedPtr = ::std::shared_ptr<Request>;
        using ConstSharedPtr = ::std::shared_ptr<const Request>;
        static constexpr const char* TYPE_NAME = "logging_demo::srv::dds_::ConfigLogger_Request_";
        static constexpr const char* TYPE_HASH = "TypeHashNotSupported";
        static constexpr size_t SERIALIZED_SIZE_MAX = 532;
        static int ffi_publish(void*, const void*) { return 0; }
        static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out_len) {
            if (out_len) *out_len = 0;
            return 0;
        }
        static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    };
    struct Response {
        bool success = {};
        using SharedPtr = ::std::shared_ptr<Response>;
        using ConstSharedPtr = ::std::shared_ptr<const Response>;
        static constexpr const char* TYPE_NAME = "logging_demo::srv::dds_::ConfigLogger_Response_";
        static constexpr const char* TYPE_HASH = "TypeHashNotSupported";
        static constexpr size_t SERIALIZED_SIZE_MAX = 12;
        static int ffi_publish(void*, const void*) { return 0; }
        static int ffi_serialize(const void*, uint8_t*, size_t, size_t* out_len) {
            if (out_len) *out_len = 0;
            return 0;
        }
        static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
    };
    static constexpr const char* TYPE_NAME = "logging_demo::srv::dds_::ConfigLogger_";
};

} // namespace srv
} // namespace logging_demo

#endif
