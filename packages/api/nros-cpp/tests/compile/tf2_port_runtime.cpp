// GitHub #7067 -- the values nano-ros's tf2 port computes, against known
// answers (RFC-0156 D7). A RUN: exits non-zero naming the first wrong value.
//
// Every check goes through `tf2_upstream_call_sites.hpp`, i.e. through the
// upstream Autoware code a port compiles, so what is checked is what a ported
// controller computes. Negative controls, measured: swapping `x` and `w` in
// `fromMsg(Quaternion)` fails the yaw cases; dropping `out.w` from
// `toMsg(Quaternion)` fails the round trip.
//
// `just check ported-upstream-parity` builds this same file, unchanged,
// against the ROS 2 install's own tf2 and tf2_geometry_msgs.

#include <cmath>
#include <cstdio>

#include "tf2_upstream_call_sites.hpp"

namespace {

int failures = 0;

void expect_near(const char* what, double got, double want, double tol = 1e-12) {
    if (!(std::fabs(got - want) <= tol)) {
        std::fprintf(stderr, "FAIL %s: got %.17g, want %.17g\n", what, got, want);
        ++failures;
    }
}

geometry_msgs::msg::Quaternion from_rpy(double r, double p, double y) {
    tf2::Quaternion q;
    q.setRPY(r, p, y);
    return tf2::toMsg(q);
}

} // namespace

int main() {
    using namespace tf2_call_sites;
    const double pi = 3.14159265358979323846;

    // tf2::getYaw, as `tf2::getYaw(pose.orientation)` calls it.
    const double yaws[] = {0.0, 0.5, -2.5, pi / 2, 3.0};
    for (double yaw : yaws) {
        PoseMsg pose;
        pose.orientation = from_rpy(0, 0, yaw);
        expect_near("getYaw(pose.orientation)", yawOf(pose), yaw);
    }
    // A pure yaw quaternion written out, with no tf2 on the way in: (0, 0,
    // sin(t/2), cos(t/2)) is a yaw of t.
    {
        QuaternionMsg q;
        q.z = std::sin(0.7 / 2);
        q.w = std::cos(0.7 / 2);
        expect_near("getYaw(z = sin, w = cos)", tf2::getYaw(q), 0.7);
        // Upstream normalises inside getYaw, so a scaled quaternion is the same yaw.
        q.z *= 3;
        q.w *= 3;
        expect_near("getYaw(scaled quaternion)", tf2::getYaw(q), 0.7);
    }
    // getEulerYPR and the Matrix3x3 call sites agree on roll, pitch, yaw.
    {
        const QuaternionMsg q = from_rpy(0.1, 0.2, 0.3);
        double yaw = 0, pitch = 0, roll = 0;
        tf2::getEulerYPR(q, yaw, pitch, roll);
        expect_near("getEulerYPR yaw", yaw, 0.3);
        expect_near("getEulerYPR pitch", pitch, 0.2);
        expect_near("getEulerYPR roll", roll, 0.1);
        const Vector3Msg rpy = getRPY(q);
        expect_near("getRPY x", rpy.x, 0.1);
        expect_near("getRPY y", rpy.y, 0.2);
        expect_near("getRPY z", rpy.z, 0.3);
        expect_near("getPitchByPose", getPitchByPose(q), 0.2);
    }

    // Round trips: msg -> tf2 -> msg is the identity, field by field.
    {
        QuaternionMsg m;
        m.x = 0.1;
        m.y = -0.2;
        m.z = 0.3;
        m.w = 0.9;
        tf2::Quaternion q;
        tf2::fromMsg(m, q);
        const QuaternionMsg back = tf2::toMsg(q);
        expect_near("quaternion round trip x", back.x, m.x, 0);
        expect_near("quaternion round trip y", back.y, m.y, 0);
        expect_near("quaternion round trip z", back.z, m.z, 0);
        expect_near("quaternion round trip w", back.w, m.w, 0);
        const QuaternionMsg conv = viaConvert(fromConvert(m));
        expect_near("convert round trip x", conv.x, m.x, 0);
        expect_near("convert round trip w", conv.w, m.w, 0);
    }
    {
        PoseMsg p;
        p.position.x = 1.5;
        p.position.y = -2.0;
        p.position.z = 0.25;
        p.orientation = from_rpy(0, 0, 1.0);
        tf2::Transform t;
        tf2::fromMsg(p, t);
        PoseMsg back;
        tf2::toMsg(t, back);
        expect_near("pose round trip x", back.position.x, 1.5, 0);
        expect_near("pose round trip y", back.position.y, -2.0, 0);
        expect_near("pose round trip z", back.position.z, 0.25, 0);
        // tf2::Transform holds the rotation as a Matrix3x3, so the quaternion
        // comes back through getRotation() to within rounding, as upstream's.
        expect_near("pose round trip qz", back.orientation.z, p.orientation.z, 1e-15);
        expect_near("pose round trip qw", back.orientation.w, p.orientation.w, 1e-15);

        geometry_msgs::msg::Point pt;
        tf2::toMsg(tf2::Vector3(4, 5, 6), pt);
        tf2::Vector3 v;
        tf2::fromMsg(pt, v);
        expect_near("point round trip", v.y(), 5, 0);
        const Vector3Msg vm = tf2::toMsg(tf2::Vector3(7, 8, 9));
        tf2::fromMsg(vm, v);
        expect_near("vector3 round trip", v.z(), 9, 0);
    }

    // Composition: a pose at (1, 0) facing +y, offset 1 m forward, is at (1, 1)
    // still facing +y; then turned a further pi/2 it faces -x.
    {
        PoseMsg p;
        p.position.x = 1;
        p.orientation = from_rpy(0, 0, pi / 2);
        const PoseMsg moved = calcOffsetPose(p, 1, 0, 0, 0);
        expect_near("offset x", moved.position.x, 1, 1e-12);
        expect_near("offset y", moved.position.y, 1, 1e-12);
        expect_near("offset yaw", yawOf(moved), pi / 2);
        const PoseMsg turned = calcOffsetPose(p, 0, 0, 0, pi / 2);
        expect_near("turned yaw", std::fabs(yawOf(turned)), pi);
    }

    // Interpolation: halfway between yaw 0 and yaw 1 is yaw 0.5, both spellings.
    {
        const QuaternionMsg a = from_rpy(0, 0, 0);
        const QuaternionMsg b = from_rpy(0, 0, 1.0);
        expect_near("tf2::slerp halfway", tf2::getYaw(slerp(a, b, 0.5)), 0.5);
        expect_near("Quaternion::slerp halfway", tf2::getYaw(lerpOrientation(a, b, 0.5)), 0.5);
    }

    // The quaternion operators geometry.cpp spells.
    {
        const QuaternionMsg a = from_rpy(0, 0, 0.4);
        const QuaternionMsg b = from_rpy(0, 0, 0.1);
        expect_near("a - b is the relative yaw", tf2::getYaw(minus(a, b)), 0.3);
        expect_near("-a negates w", negate(a).w, -a.w, 0);
        expect_near("a + a doubles z", plus(a, a).z, 2 * a.z, 0);
    }

    // getTransformIdentity, through tf2::convert.
    {
        const TransformMsg id = identity();
        expect_near("identity w", id.rotation.w, 1, 0);
        expect_near("identity x", id.translation.x, 0, 0);
    }

    if (failures != 0) {
        std::fprintf(stderr, "tf2 port: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("tf2 port: every value matches\n");
    return 0;
}
