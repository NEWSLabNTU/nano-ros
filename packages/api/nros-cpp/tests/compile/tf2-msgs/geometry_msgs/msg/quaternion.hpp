// Stand-in for the codegen'd `geometry_msgs/msg/quaternion.hpp` (GitHub #7067).
//
// The fields are upstream's and the generated struct's (`double` members,
// nested message members, a static `TYPE_NAME`), which is all the tf2 port
// reads. The rest of the generated struct (bounds, FFI, serialization) is
// left out, so the tf2 tests need no codegen and parse freestanding.

#ifndef NROS_TF2_TEST_GEOMETRY_MSGS_MSG_QUATERNION_HPP
#define NROS_TF2_TEST_GEOMETRY_MSGS_MSG_QUATERNION_HPP

namespace geometry_msgs {
namespace msg {

struct Quaternion {
    double x = {};
    double y = {};
    double z = {};
    double w = {};

    static constexpr const char* TYPE_NAME = "geometry_msgs::msg::dds_::Quaternion_";
};

} // namespace msg
} // namespace geometry_msgs

#endif
