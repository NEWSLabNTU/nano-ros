// Stand-in for the codegen'd `autoware_internal_msgs/msg/published_time.hpp` (GitHub #7083).
//
// The SHAPE is `packages/cli/rosidl-codegen/packs/cpp/message.hpp.jinja`'s:
// same namespace, member names and static metadata. The FFI bodies are inline
// stubs, because the runtime check never reads the bytes.

#ifndef NROS_AWU_AUTOWARE_INTERNAL_MSGS_MSG_PUBLISHED_TIME_HPP
#define NROS_AWU_AUTOWARE_INTERNAL_MSGS_MSG_PUBLISHED_TIME_HPP

#include <cstddef>
#include <cstdint>

#include "rclcpp/detail/serialization_format.hpp"
#include "rclcpp/detail/std_detect.hpp"
#include "rclcpp/fixed_string.hpp"
#include "std_msgs/msg/header.hpp"

namespace autoware_internal_msgs {
namespace msg {

struct PublishedTime {
#if defined(NROS_CPP_HAS_SHARED_PTR)
    using SharedPtr = ::std::shared_ptr<PublishedTime>;
    using ConstSharedPtr = ::std::shared_ptr<const PublishedTime>;
#endif
    ::std_msgs::msg::Header header = {};
    ::builtin_interfaces::msg::Time published_stamp = {};

    static constexpr const char* TYPE_NAME = "autoware_internal_msgs::msg::dds_::PublishedTime_";
    static constexpr const char* TYPE_HASH = "RIHS01_stub_autoware_internal_msgs_PublishedTime";
    static constexpr size_t SERIALIZED_SIZE_MAX = 64;

    static int ffi_publish(void*, const void*) { return 0; }
    static int ffi_serialize(const void*, uint8_t* buf, size_t cap, size_t* out_len) {
        // An empty CDR body: the encapsulation header only.
        if (cap < 4) return -1;
        buf[0] = 0x00;
        buf[1] = 0x01;
        buf[2] = 0x00;
        buf[3] = 0x00;
        if (out_len) *out_len = 4;
        return 0;
    }
    static int ffi_deserialize(const uint8_t*, size_t, void*) { return 0; }
};

} // namespace msg
} // namespace autoware_internal_msgs

namespace rclcpp {
template <> struct format_of<::autoware_internal_msgs::msg::PublishedTime> {
    static constexpr SerializationFormat value = SerializationFormat::Cdr;
};
} // namespace rclcpp

#endif // NROS_AWU_AUTOWARE_INTERNAL_MSGS_MSG_PUBLISHED_TIME_HPP
