// GitHub #7067 -- Autoware universe's tf2 call sites, as upstream writes them,
// against nano-ros's tf2 port (RFC-0156).
//
// Each function body below is upstream Autoware's (Apache-2.0, Tier IV): the
// tf2 lines a port to nano-ros had to comment out and replace with Eigen,
// because nano-ros had no tf2. Function names and files:
//
//   autoware_interpolation/src/spherical_linear_interpolation.cpp
//     slerp, lerpOrientation
//   autoware_pid_longitudinal_controller/src/longitudinal_controller_utils.cpp
//     getPitchByPose
//   autoware_universe_utils/src/geometry/geometry.cpp
//     getRPY, calcOffsetPose, operator+, operator- (both)
//   autoware_mpc_lateral_controller, pose_deviation.cpp
//     tf2::getYaw(pose.orientation)
//
// Two lines are not upstream's: `calcOffsetPose` fills its transform with two
// autoware_universe_utils helpers outside tf2 (a translation and a quaternion
// from a yaw), spelled out here as the fields and `setRPY` they set.
// Upstream's operators are `operator+` / `operator-` on the message type; here
// they are named functions, so this header does not define operators on
// `geometry_msgs` types for every TU that includes it.
//
// Headers are included as upstream spells them. Nothing here may need more
// than `-ffreestanding -nostdinc++` with the minimal libcpp shim provides:
// `just check cpp-runtime` parses this header that way, and also builds and
// runs `tf2_port_runtime.cpp`, which checks the values these functions return.

#ifndef NROS_TEST_TF2_UPSTREAM_CALL_SITES_HPP
#define NROS_TEST_TF2_UPSTREAM_CALL_SITES_HPP

#include <tf2/LinearMath/Matrix3x3.h>
#include <tf2/LinearMath/Quaternion.h>
#include <tf2/LinearMath/Transform.h>
#include <tf2/utils.h>
#include <tf2_geometry_msgs/tf2_geometry_msgs.hpp>

namespace tf2_call_sites {

using QuaternionMsg = geometry_msgs::msg::Quaternion;
using Vector3Msg = geometry_msgs::msg::Vector3;
using PoseMsg = geometry_msgs::msg::Pose;
using TransformMsg = geometry_msgs::msg::Transform;

// spherical_linear_interpolation.cpp
inline QuaternionMsg slerp(const QuaternionMsg & src_quat, const QuaternionMsg & dst_quat,
                           const double ratio) {
  tf2::Quaternion src_tf;
  tf2::Quaternion dst_tf;
  tf2::fromMsg(src_quat, src_tf);
  tf2::fromMsg(dst_quat, dst_tf);
  const auto interpolated_quat = tf2::slerp(src_tf, dst_tf, ratio);
  return tf2::toMsg(interpolated_quat);
}

inline QuaternionMsg lerpOrientation(const QuaternionMsg & o_from, const QuaternionMsg & o_to,
                                     const double ratio) {
  tf2::Quaternion q_from, q_to;
  tf2::fromMsg(o_from, q_from);
  tf2::fromMsg(o_to, q_to);
  const auto q_interpolated = q_from.slerp(q_to, ratio);
  return tf2::toMsg(q_interpolated);
}

// longitudinal_controller_utils.cpp
inline double getPitchByPose(const QuaternionMsg & quaternion_msg) {
  double roll, pitch, yaw;
  tf2::Quaternion quaternion;
  tf2::fromMsg(quaternion_msg, quaternion);
  tf2::Matrix3x3{quaternion}.getRPY(roll, pitch, yaw);
  return pitch;
}

// geometry.cpp
inline Vector3Msg getRPY(const QuaternionMsg & quat) {
  Vector3Msg rpy;
  tf2::Quaternion q(quat.x, quat.y, quat.z, quat.w);
  tf2::Matrix3x3(q).getRPY(rpy.x, rpy.y, rpy.z);
  return rpy;
}

inline PoseMsg calcOffsetPose(const PoseMsg & p, const double x, const double y, const double z,
                              const double yaw) {
  PoseMsg pose;
  TransformMsg transform;
  transform.translation.x = x;
  transform.translation.y = y;
  transform.translation.z = z;
  tf2::Quaternion q;
  q.setRPY(0, 0, yaw);
  transform.rotation = tf2::toMsg(q);
  tf2::Transform tf_pose;
  tf2::Transform tf_offset;
  tf2::fromMsg(transform, tf_offset);
  tf2::fromMsg(p, tf_pose);
  tf2::toMsg(tf_pose * tf_offset, pose);
  return pose;
}

inline QuaternionMsg plus(QuaternionMsg a, QuaternionMsg b) noexcept {
  tf2::Quaternion quat_a;
  tf2::Quaternion quat_b;
  tf2::fromMsg(a, quat_a);
  tf2::fromMsg(b, quat_b);
  return tf2::toMsg(quat_a + quat_b);
}

inline QuaternionMsg negate(QuaternionMsg a) noexcept {
  tf2::Quaternion quat_a;
  tf2::fromMsg(a, quat_a);
  return tf2::toMsg(quat_a * -1.0);
}

inline QuaternionMsg minus(QuaternionMsg a, QuaternionMsg b) noexcept {
  tf2::Quaternion quat_a;
  tf2::Quaternion quat_b;
  tf2::fromMsg(a, quat_a);
  tf2::fromMsg(b, quat_b);
  return tf2::toMsg(quat_a * quat_b.inverse());
}

// The controllers' and pose_deviation.cpp's spelling.
inline double yawOf(const PoseMsg & pose) { return tf2::getYaw(pose.orientation); }

// tf2/utils.h and tf2/convert.h, as a port reaches them.
inline TransformMsg identity() { return tf2::getTransformIdentity<TransformMsg>(); }

inline QuaternionMsg viaConvert(const tf2::Quaternion & q) {
  QuaternionMsg out;
  tf2::convert(q, out);
  return out;
}

inline tf2::Quaternion fromConvert(const QuaternionMsg & m) {
  tf2::Quaternion out;
  tf2::convert(m, out);
  return out;
}

} // namespace tf2_call_sites

#endif
