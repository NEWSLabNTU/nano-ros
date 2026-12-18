// GitHub #7067 -- nano-ros's tf2 port and the upstream Autoware call sites that
// use it, parsed for a freestanding target (RFC-0156 D5). `just check
// cpp-runtime` compiles this `-ffreestanding`, and `-nostdinc++` against each
// minimal libcpp shim (ThreadX's and Zephyr's), with -Werror. Nothing runs:
// `tf2_port_runtime.cpp` checks the values.
#include "tf2_upstream_call_sites.hpp"

int nros_tf2_freestanding_probe() {
    tf2_call_sites::PoseMsg pose;
    pose.orientation.w = 1.0;
    const tf2_call_sites::PoseMsg moved = tf2_call_sites::calcOffsetPose(pose, 1, 0, 0, 0.5);
    return tf2_call_sites::yawOf(moved) > 0.0 ? 0 : 1;
}
