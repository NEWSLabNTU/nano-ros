// GitHub #7074 -- Eigen 3.4.0 as Autoware uses it (RFC-0156): fixed-size
// Matrix3d / Vector3d, Quaterniond, Isometry3d, and a small fixed-size solve
// by LU and by Cholesky. A RUN: exits non-zero counting the wrong values.
//
// `just check cpp-runtime` runs it on the host twice: with upstream's
// defaults, and with the embedded configuration (EIGEN_NO_MALLOC,
// EIGEN_DONT_VECTORIZE, EIGEN_NO_IO) with assertions still on, where any heap
// allocation Eigen attempted would fail an assertion -- so a pass also says
// this use never allocates. `just check eigen-embedded` builds it for
// Cortex-M/R and runs it on QEMU. NROS_EIGEN_PROBE_NO_MAIN builds the
// function alone, for a link that measures its size.

#include <Eigen/Core>

// A package's own definition reaches Eigen untouched by nano-ros's embedded
// defaults (`just check eigen-embedded`, its probe_own_def target).
#ifdef NROS_EIGEN_PROBE_EXPECT_NO_DEBUG
static_assert(EIGEN_NO_DEBUG == NROS_EIGEN_PROBE_EXPECT_NO_DEBUG,
              "the package's own EIGEN_NO_DEBUG did not reach Eigen untouched");
#endif
#include <Eigen/Dense>
#include <Eigen/Geometry>

namespace {

int failures = 0;

bool near(double a, double b, double tol = 1e-12) {
    const double d = a - b;
    return d <= tol && -d <= tol;
}

void check(bool ok) {
    if (!ok) ++failures;
}

} // namespace

extern "C" int nros_eigen_probe() {
    const double pi = 3.14159265358979323846;

    // Fixed-size matrices and vectors.
    Eigen::Matrix3d m;
    m << 2, 0, 0, 0, 3, 0, 0, 0, 4;
    const Eigen::Vector3d v(1, 2, 3);
    const Eigen::Vector3d mv = m * v;
    check(near(mv.x(), 2) && near(mv.y(), 6) && near(mv.z(), 12));
    check(near(m.determinant(), 24));
    check(near(v.dot(Eigen::Vector3d(1, 1, 1)), 6));
    check(near(v.cross(Eigen::Vector3d::UnitX()).z(), -2));
    check(near(v.norm() * v.norm(), 14));

    // Quaternion: a yaw of pi/2 turns x into y.
    const Eigen::Quaterniond q(Eigen::AngleAxisd(pi / 2, Eigen::Vector3d::UnitZ()));
    const Eigen::Vector3d turned = q * Eigen::Vector3d::UnitX();
    check(near(turned.x(), 0) && near(turned.y(), 1) && near(turned.z(), 0));
    const Eigen::Vector3d euler = q.toRotationMatrix().eulerAngles(2, 1, 0);
    check(near(euler[0], pi / 2));
    const Eigen::Quaterniond half = Eigen::Quaterniond::Identity().slerp(0.5, q);
    check(near(2 * std::atan2(half.z(), half.w()), pi / 4));

    // Isometry: rotate then translate, and back.
    Eigen::Isometry3d iso = Eigen::Isometry3d::Identity();
    iso.rotate(q);
    iso.pretranslate(Eigen::Vector3d(1, 0, 0));
    const Eigen::Vector3d p = iso * Eigen::Vector3d(1, 0, 0);
    check(near(p.x(), 1) && near(p.y(), 1));
    const Eigen::Vector3d back = iso.inverse() * p;
    check(near(back.x(), 1) && near(back.y(), 0));

    // A small fixed-size solve, two ways.
    Eigen::Matrix<double, 4, 4> a;
    a << 4, 1, 0, 0, 1, 4, 1, 0, 0, 1, 4, 1, 0, 0, 1, 4;
    const Eigen::Matrix<double, 4, 1> x_true(1, -2, 3, -4);
    const Eigen::Matrix<double, 4, 1> b = a * x_true;
    const Eigen::Matrix<double, 4, 1> x_lu = a.partialPivLu().solve(b);
    const Eigen::Matrix<double, 4, 1> x_llt = a.llt().solve(b);
    for (int i = 0; i < 4; ++i) {
        check(near(x_lu[i], x_true[i], 1e-10));
        check(near(x_llt[i], x_true[i], 1e-10));
    }
    return failures;
}

#ifndef NROS_EIGEN_PROBE_NO_MAIN
#include <cstdio>
int main() {
    const int f = nros_eigen_probe();
    if (f != 0) {
        std::fprintf(stderr, "eigen probe: %d check(s) failed\n", f);
        return 1;
    }
    std::printf("eigen probe: every value matches\n");
    return 0;
}
#endif
