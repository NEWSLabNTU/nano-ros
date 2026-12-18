// Stand-in for the codegen'd `geometry_msgs/msg/transform.hpp` (GitHub #7067).
//
// The fields are upstream's and the generated struct's (`double` members,
// nested message members, a static `TYPE_NAME`), which is all the tf2 port
// reads. The rest of the generated struct (bounds, FFI, serialization) is
// left out, so the tf2 tests need no codegen and parse freestanding.

#ifndef NROS_TF2_TEST_GEOMETRY_MSGS_MSG_TRANSFORM_HPP
#define NROS_TF2_TEST_GEOMETRY_MSGS_MSG_TRANSFORM_HPP
#include "geometry_msgs/msg/quaternion.hpp"
#include "geometry_msgs/msg/vector3.hpp"

namespace geometry_msgs {
namespace msg {

struct Transform {
    ::geometry_msgs::msg::Vector3 translation = {};
    ::geometry_msgs::msg::Quaternion rotation = {};

    static constexpr const char* TYPE_NAME = "geometry_msgs::msg::dds_::Transform_";
};

} // namespace msg
} // namespace geometry_msgs

#endif
