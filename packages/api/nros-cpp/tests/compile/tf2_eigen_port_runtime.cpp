// GitHub #7070 (RFC-0156) -- nano-ros's tf2_eigen port computes upstream's
// values at Autoware's call sites, and every kept conversion round-trips.
//
// Built two ways by `just check cpp-runtime`: stock Eigen, and with the
// embedded defaults header force-included (EIGEN_NO_MALLOC and friends), so a
// conversion that allocated would abort. With NROS_TF2_EIGEN_UPSTREAM defined
// it builds against ROS Humble's own tf2_eigen and messages instead, which is
// how parity with upstream was measured (it needs /opt/ros/humble, so the
// lane does not run that mode).

#include <cmath>
#include <cstdio>

#include <Eigen/Geometry>

#include "tf2_eigen/tf2_eigen.hpp"

static int failures = 0;

#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            std::printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);                            \
            ++failures;                                                                            \
        }                                                                                          \
    } while (0)

// Not M_PI: POSIX, not ISO C++, and absent under arm-none-eabi's strict mode.
static const double kPi = 3.14159265358979323846;

static bool near(double a, double b) { return std::fabs(a - b) < 1e-9; }
static bool nearf(float a, float b) { return std::fabs(a - b) < 1e-5f; }

// A transform: translation (1, 2, 3), a 90 degree rotation about z.
static geometry_msgs::msg::Transform make_transform() {
    geometry_msgs::msg::Transform t;
    t.translation.x = 1.0;
    t.translation.y = 2.0;
    t.translation.z = 3.0;
    const double h = std::sqrt(0.5);
    t.rotation.x = 0.0;
    t.rotation.y = 0.0;
    t.rotation.z = h;
    t.rotation.w = h;
    return t;
}

static geometry_msgs::msg::Pose make_pose() {
    geometry_msgs::msg::Pose p;
    p.position.x = -4.0;
    p.position.y = 0.5;
    p.position.z = 7.25;
    // 60 degrees about x.
    p.orientation.x = std::sin(kPi / 6.0);
    p.orientation.y = 0.0;
    p.orientation.z = 0.0;
    p.orientation.w = std::cos(kPi / 6.0);
    return p;
}

// Autoware's spellings, verbatim in shape (costmap_generator, obstacle_cruise_
// planner, collision_detector, pointcloud_densification, ...).
static void autoware_call_sites() {
    const geometry_msgs::msg::Transform transform = make_transform();

    // `tf2::transformToEigen(transform).matrix().cast<float>()`
    const Eigen::Matrix4f transform_matrix = tf2::transformToEigen(transform).matrix().cast<float>();
    // Rotation by 90 degrees about z maps x to y.
    CHECK(nearf(transform_matrix(0, 0), 0.0f));
    CHECK(nearf(transform_matrix(1, 0), 1.0f));
    CHECK(nearf(transform_matrix(0, 1), -1.0f));
    CHECK(nearf(transform_matrix(2, 2), 1.0f));
    CHECK(nearf(transform_matrix(0, 3), 1.0f));
    CHECK(nearf(transform_matrix(1, 3), 2.0f));
    CHECK(nearf(transform_matrix(2, 3), 3.0f));
    CHECK(nearf(transform_matrix(3, 3), 1.0f));

    // `Eigen::Affine3f affine = tf2::transformToEigen(transform.transform).cast<float>();`
    geometry_msgs::msg::TransformStamped stamped;
    stamped.transform = transform;
    const Eigen::Affine3f affine = tf2::transformToEigen(stamped.transform).cast<float>();
    const Eigen::Vector3f moved = affine * Eigen::Vector3f(1.0f, 0.0f, 0.0f);
    CHECK(nearf(moved.x(), 1.0f));
    CHECK(nearf(moved.y(), 3.0f));
    CHECK(nearf(moved.z(), 3.0f));
    // The TransformStamped overload reads the same transform.
    CHECK(tf2::transformToEigen(stamped).isApprox(tf2::transformToEigen(transform)));

    // `a.matrix() = tf2::transformToEigen(t).matrix().cast<float>();`
    Eigen::Affine3f a;
    a.matrix() = tf2::transformToEigen(transform).matrix().cast<float>();
    CHECK(a.isApprox(affine));

    // `tf2::fromMsg(pose, base2obj_transform);` then `tf2::toMsg(...)`
    const geometry_msgs::msg::Pose pose = make_pose();
    Eigen::Affine3d base2obj_transform;
    tf2::fromMsg(pose, base2obj_transform);
    CHECK(near(base2obj_transform.translation().z(), 7.25));
    const Eigen::Vector3d y_axis = base2obj_transform.linear() * Eigen::Vector3d::UnitY();
    CHECK(near(y_axis.y(), 0.5));
    CHECK(near(y_axis.z(), std::sqrt(3.0) / 2.0));

    // `tf2::toMsg(tf_src2target.inverse() * tf_src2object, transformed_object_pose)` is
    // tf2_geometry_msgs'; the Eigen spelling of the same composition:
    Eigen::Isometry3d src2target = tf2::transformToEigen(transform);
    Eigen::Isometry3d src2object;
    tf2::fromMsg(pose, src2object);
    const geometry_msgs::msg::Pose rel = tf2::toMsg(src2target.inverse() * src2object);
    Eigen::Isometry3d back;
    tf2::fromMsg(rel, back);
    CHECK((src2target * back).isApprox(src2object));
}

static void round_trips() {
    // Point <-> Vector3d
    const Eigen::Vector3d v(1.5, -2.5, 3.5);
    const geometry_msgs::msg::Point pt = tf2::toMsg(v);
    CHECK(near(pt.x, 1.5) && near(pt.y, -2.5) && near(pt.z, 3.5));
    Eigen::Vector3d v2;
    tf2::fromMsg(pt, v2);
    CHECK(v2 == v);

    // Vector3 <-> Vector3d, both spellings
    geometry_msgs::msg::Vector3 gv;
    geometry_msgs::msg::Vector3& ret = tf2::toMsg(v, gv);
    CHECK(&ret == &gv);
    CHECK(near(gv.x, 1.5) && near(gv.y, -2.5) && near(gv.z, 3.5));
    const geometry_msgs::msg::Vector3 gv2 = tf2::toMsg2(v);
    CHECK(near(gv2.x, gv.x) && near(gv2.y, gv.y) && near(gv2.z, gv.z));
    Eigen::Vector3d v3;
    tf2::fromMsg(gv, v3);
    CHECK(v3 == v);

    // Quaternion <-> Quaterniond (component order: msg x,y,z,w; Eigen ctor w,x,y,z)
    const Eigen::Quaterniond q(0.5, 0.5, -0.5, 0.5);
    const geometry_msgs::msg::Quaternion gq = tf2::toMsg(q);
    CHECK(near(gq.w, 0.5) && near(gq.x, 0.5) && near(gq.y, -0.5) && near(gq.z, 0.5));
    Eigen::Quaterniond q2;
    tf2::fromMsg(gq, q2);
    CHECK(q2.coeffs() == q.coeffs());

    // Pose <-> Affine3d and Isometry3d
    const geometry_msgs::msg::Pose pose = make_pose();
    Eigen::Affine3d aff;
    tf2::fromMsg(pose, aff);
    const geometry_msgs::msg::Pose pa = tf2::toMsg(aff);
    Eigen::Isometry3d iso;
    tf2::fromMsg(pose, iso);
    const geometry_msgs::msg::Pose pi = tf2::toMsg(iso);
    for (const geometry_msgs::msg::Pose* p : {&pa, &pi}) {
        CHECK(near(p->position.x, pose.position.x));
        CHECK(near(p->position.y, pose.position.y));
        CHECK(near(p->position.z, pose.position.z));
        // q and -q are the same rotation; compare up to sign.
        const double dot = p->orientation.x * pose.orientation.x + p->orientation.y * pose.orientation.y +
                           p->orientation.z * pose.orientation.z + p->orientation.w * pose.orientation.w;
        CHECK(near(std::fabs(dot), 1.0));
    }

    // eigenToTransform -> transformToEigen
    const geometry_msgs::msg::TransformStamped ts_iso = tf2::eigenToTransform(iso);
    CHECK(tf2::transformToEigen(ts_iso).isApprox(iso));
    const geometry_msgs::msg::TransformStamped ts_aff = tf2::eigenToTransform(aff);
    CHECK(tf2::transformToEigen(ts_aff.transform).isApprox(Eigen::Isometry3d(aff.matrix())));

    // Twist and Accel <-> Matrix<double, 6, 1>
    Eigen::Matrix<double, 6, 1> six;
    six << 1, 2, 3, 4, 5, 6;
    const geometry_msgs::msg::Twist tw = tf2::toMsg(six);
    CHECK(near(tw.linear.x, 1) && near(tw.linear.z, 3) && near(tw.angular.x, 4) && near(tw.angular.z, 6));
    Eigen::Matrix<double, 6, 1> six2;
    tf2::fromMsg(tw, six2);
    CHECK(six2 == six);
    geometry_msgs::msg::Accel ac;
    geometry_msgs::msg::Accel& acr = tf2::toMsg(six, ac);
    CHECK(&acr == &ac);
    CHECK(near(ac.linear.y, 2) && near(ac.angular.y, 5));
    Eigen::Matrix<double, 6, 1> six3;
    tf2::fromMsg(ac, six3);
    CHECK(six3 == six);

    // tf2::convert through the `namespace Eigen` forwarders upstream adds.
    Eigen::Isometry3d via_convert;
    tf2::convert(pose, via_convert);
    CHECK(via_convert.isApprox(iso));
}

int main() {
    autoware_call_sites();
    round_trips();
    if (failures != 0) {
        std::printf("tf2_eigen probe: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("tf2_eigen probe: every value matches\n");
    return 0;
}
