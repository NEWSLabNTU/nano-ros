// GitHub #7069 -- the values nano-ros's `angles` computes, against known
// answers (RFC-0156 D7). A RUN: exits non-zero naming the first wrong value.
//
// Parity: this file compiles unchanged against ROS Humble's own
// `angles/angles.h` (angles 1.15.0), and passes there too (measured), so a
// check here is a statement about upstream's behaviour, not only ours.
// Negative controls, measured: `nros_detail::max` returning the smaller value
// fails the at-left-limit and target-outside cases; dropping the
// `if (result <= 0.0)` branch of normalize_angle fails three of its cases.

#include <angles/angles.h>

#include <stdio.h>

namespace {

int failures = 0;

void near(const char* what, double got, double want, double tol = 1e-12) {
    const double d = got - want;
    if (!(d <= tol && -d <= tol)) {
        fprintf(stderr, "FAIL %s: got %.17g, want %.17g\n", what, got, want);
        ++failures;
    }
}

void truth(const char* what, bool got, bool want) {
    if (got != want) {
        fprintf(stderr, "FAIL %s: got %d, want %d\n", what, got, want);
        ++failures;
    }
}

} // namespace

int main() {
    using namespace angles;
    const double pi = M_PI;

    near("from_degrees(180)", from_degrees(180.0), pi);
    near("from_degrees(-90)", from_degrees(-90.0), -pi / 2);
    near("to_degrees(pi/2)", to_degrees(pi / 2), 90.0);
    near("to_degrees(from_degrees(37.5))", to_degrees(from_degrees(37.5)), 37.5);

    // normalize_angle_positive: [0, 2pi).
    near("normalize_angle_positive(0)", normalize_angle_positive(0.0), 0.0);
    near("normalize_angle_positive(-pi/2)", normalize_angle_positive(-pi / 2), 3 * pi / 2);
    near("normalize_angle_positive(5pi)", normalize_angle_positive(5 * pi), pi);
    near("normalize_angle_positive(-2pi)", normalize_angle_positive(-2 * pi), 0.0);

    // normalize_angle: (-pi, pi], and pi stays pi.
    near("normalize_angle(pi)", normalize_angle(pi), pi);
    near("normalize_angle(-pi)", normalize_angle(-pi), pi);
    near("normalize_angle(3pi/2)", normalize_angle(3 * pi / 2), -pi / 2);
    near("normalize_angle(-3pi/2)", normalize_angle(-3 * pi / 2), pi / 2);
    near("normalize_angle(7.0)", normalize_angle(7.0), 7.0 - 2 * pi);
    near("normalize_angle(0)", normalize_angle(0.0), 0.0);

    // shortest_angular_distance: the signed short way round.
    near("shortest(0, pi/2)", shortest_angular_distance(0.0, pi / 2), pi / 2);
    near("shortest(pi/2, 0)", shortest_angular_distance(pi / 2, 0.0), -pi / 2);
    near("shortest(-3pi/4, 3pi/4)", shortest_angular_distance(-3 * pi / 4, 3 * pi / 4), -pi / 2);
    near("shortest(0.1, 2pi)", shortest_angular_distance(0.1, 2 * pi), -0.1);

    // two_pi_complement.
    near("two_pi_complement(pi/2)", two_pi_complement(pi / 2), -3 * pi / 2);
    near("two_pi_complement(-pi/2)", two_pi_complement(-pi / 2), 3 * pi / 2);
    near("two_pi_complement(0)", two_pi_complement(0.0), 2 * pi);

    // find_min_max_delta: from 0 inside [-pi/2, pi/2].
    {
        double mn = 0, mx = 0;
        truth("find_min_max_delta inside", find_min_max_delta(0.0, -pi / 2, pi / 2, mn, mx), true);
        near("find_min_max_delta min", mn, -pi / 2);
        near("find_min_max_delta max", mx, pi / 2);
        truth("find_min_max_delta outside", find_min_max_delta(pi, -pi / 2, pi / 2, mn, mx), false);
        // On a limit: one delta is zero and the other end is the larger
        // (nros_detail::max) or smaller (nros_detail::min) of two candidates.
        truth("find_min_max_delta at left limit", find_min_max_delta(-pi / 2, -pi / 2, pi / 2, mn, mx), true);
        near("find_min_max_delta at left limit, min", mn, 0.0);
        near("find_min_max_delta at left limit, max", mx, pi);
        truth("find_min_max_delta at right limit", find_min_max_delta(pi / 2, -pi / 2, pi / 2, mn, mx), true);
        near("find_min_max_delta at right limit, min", mn, -pi);
        near("find_min_max_delta at right limit, max", mx, 0.0);
    }

    // shortest_angular_distance_with_limits: the short way is blocked, so it
    // goes the long way round.
    {
        double sa = 0;
        truth("with_limits free", shortest_angular_distance_with_limits(0.0, pi / 4, -pi / 2, pi / 2, sa), true);
        near("with_limits free angle", sa, pi / 4);
        truth("with_limits long way", shortest_angular_distance_with_limits(-0.5, 0.5, 0.25, -0.25, sa), true);
        near("with_limits long way angle", sa, -(2 * pi - 1.0));
        truth("with_limits target outside", shortest_angular_distance_with_limits(0.0, pi, -pi / 2, pi / 2, sa), false);
        // A target outside the limits: the nearer way to the limit it lies past.
        truth("with_limits to 2 outside", shortest_angular_distance_with_limits(0.0, 2.0, -pi / 2, pi / 2, sa), false);
        near("with_limits to 2 outside, angle", sa, 2.0);
        truth("with_limits from -2 outside", shortest_angular_distance_with_limits(-2.0, 0.0, -pi / 2, pi / 2, sa), false);
        near("with_limits from -2 outside, angle", sa, 2.0);
        truth("with_limits from 2 outside", shortest_angular_distance_with_limits(2.0, 0.0, -pi / 2, pi / 2, sa), false);
        near("with_limits from 2 outside, angle", sa, -2.0);
    }

    // shortest_angular_distance_with_large_limits.
    {
        double sa = 0;
        truth("large_limits short", shortest_angular_distance_with_large_limits(0.0, 0.5, -2 * pi, 2 * pi, sa), true);
        near("large_limits short angle", sa, 0.5);
        truth("large_limits long way", shortest_angular_distance_with_large_limits(0.0, -0.5, 0.0, 2 * pi, sa), true);
        near("large_limits long way angle", sa, 2 * pi - 0.5);
        truth("large_limits inverted", shortest_angular_distance_with_large_limits(0.0, 0.5, pi / 2, -pi / 2, sa), false);
    }

    if (failures != 0) {
        fprintf(stderr, "angles port: %d check(s) failed\n", failures);
        return 1;
    }
    printf("angles port: every value matches\n");
    return 0;
}
