// Stand-in for the codegen'd `geometry_msgs/msg/transform_stamped.hpp` (GitHub #7070).
//
// The fields are upstream's and the generated struct's (`double` members,
// nested message members, a static `TYPE_NAME`), which is all the tf2 ports
// read. The rest of the generated struct (bounds, FFI, serialization) is
// left out, so the tf2 tests need no codegen and parse freestanding.
//
// For tf2_eigen (GitHub #7070) only `transform` is modelled.

#ifndef NROS_TF2_TEST_GEOMETRY_MSGS_MSG_TRANSFORM_STAMPED_HPP
#define NROS_TF2_TEST_GEOMETRY_MSGS_MSG_TRANSFORM_STAMPED_HPP
#include "geometry_msgs/msg/transform.hpp"

namespace geometry_msgs {
namespace msg {

struct TransformStamped {
    // The generated struct's `std_msgs::msg::Header header` and
    // `child_frame_id` string are left out: no tf2_eigen function the port
    // keeps reads or writes them (upstream's only readers are the stamped
    // conversions the port leaves out).
    ::geometry_msgs::msg::Transform transform = {};

    static constexpr const char* TYPE_NAME = "geometry_msgs::msg::dds_::TransformStamped_";
};

} // namespace msg
} // namespace geometry_msgs

#endif
