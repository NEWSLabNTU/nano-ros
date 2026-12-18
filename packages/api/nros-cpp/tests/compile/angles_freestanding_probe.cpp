// GitHub #7069 -- nano-ros's `angles`, parsed for a freestanding target
// (RFC-0156 D5): `just check cpp-runtime` compiles this `-ffreestanding`, and
// `-nostdinc++` against each minimal libcpp shim, with -Werror. Upstream's
// header fails there on <algorithm>. `angles_port_runtime.cpp` checks values.
#include <angles/angles.h>

int nros_angles_freestanding_probe() {
    double shortest = 0;
    const bool ok = angles::shortest_angular_distance_with_limits(0.0, 1.0, -2.0, 2.0, shortest);
    return ok && angles::normalize_angle(angles::from_degrees(270.0)) < 0.0 ? 0 : 1;
}
