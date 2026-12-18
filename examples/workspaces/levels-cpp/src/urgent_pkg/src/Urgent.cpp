// Urgent.cpp - ws-levels-cpp urgent (50 Hz), the most urgent level.
//
// Its callback only prints. The test reads WHERE its ticks land: inside a less
// urgent level's `begin=`/`end=` pair means this level's worker preempted that
// callback mid-run (phase-509 P9, RFC-0108 D3).

#include "urgent_pkg/Urgent.hpp"

#include <cstdint>
#include <cstdio>

#include <nros/platform.h>

namespace {

// GitHub #7064 -- the release time in microseconds, on the clock the level's
// scheduler runs on.
unsigned long long now_us() {
    return static_cast<unsigned long long>(nros_platform_clock_ns() / 1000u);
}

} // namespace

namespace urgent_pkg {

void Urgent::on_timer() {
    std_msgs::msg::Int32 msg;
    msg.data = count_;
    (void)pub_.publish(msg);
    // GitHub #7064 -- the release time, so a test can REPORT the period this
    // level kept (min/mean/max) without asserting a bound on it.
    std::printf("[urgent] tick=%d t_us=%llu\n", count_, now_us());
    count_++;
}

Urgent::Urgent(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "urgent") {
    ::setvbuf(stdout, nullptr, _IOLBF, 0);
    // phase-509 P9b -- the launch parameter seeded on this node by its
    // level's setup (system.launch.xml); the test reads it back here.
    const int64_t tag = declare_parameter<int64_t>("level_tag", -1);
    std::printf("[urgent] level_tag=%lld\n", static_cast<long long>(tag));
    pub_ = create_publisher_in<std_msgs::msg::Int32>("/levels/urgent");
    create_wall_timer_in<Urgent, &Urgent::on_timer>(20);
}

} // namespace urgent_pkg
