// Stand-in for the codegen'd `geometry_msgs/msg/pose.hpp` (GitHub #7067).
//
// The fields are upstream's and the generated struct's (`double` members,
// nested message members, a static `TYPE_NAME`), which is all the tf2 port
// reads. The rest of the generated struct (bounds, FFI, serialization) is
// left out, so the tf2 tests need no codegen and parse freestanding.

#ifndef NROS_TF2_TEST_GEOMETRY_MSGS_MSG_POSE_HPP
#define NROS_TF2_TEST_GEOMETRY_MSGS_MSG_POSE_HPP
#include "geometry_msgs/msg/point.hpp"
#include "geometry_msgs/msg/quaternion.hpp"

namespace geometry_msgs {
namespace msg {

struct Pose {
    ::geometry_msgs::msg::Point position = {};
    ::geometry_msgs::msg::Quaternion orientation = {};

    static constexpr const char* TYPE_NAME = "geometry_msgs::msg::dds_::Pose_";
};

} // namespace msg
} // namespace geometry_msgs

#endif
