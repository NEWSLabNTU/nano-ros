#include "weakly_hard_pkg/WeaklyHard.hpp"

#include <chrono>
#include <cstdio>

namespace weakly_hard_pkg {

namespace {
// Twice the 10 ms deadline, as CPU work inside the callback: what the miss
// window judges is the job's response.
constexpr int OVERRUN_MS = 20;

bool overruns(int job) {
    return job % 8 == 3 || job % 8 == 5;
}

void busy_ms(int ms) {
    auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
    while (std::chrono::steady_clock::now() < until) {
    }
}
} // namespace

void WeaklyHard::on_step() {
    const int job = jobs_++;
    if (overruns(job)) {
        std::printf("WH_OVERRUN %d\n", job);
        busy_ms(OVERRUN_MS);
    }
    std_msgs::msg::Int32 msg;
    msg.data = job;
    (void)step_.publish(msg);
}

WeaklyHard::WeaklyHard(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "wh") {
    ::setvbuf(stdout, nullptr, _IOLBF, 0);
    step_ = create_publisher_in<std_msgs::msg::Int32>("/step");
    create_wall_timer_in<WeaklyHard, &WeaklyHard::on_step>(50);
}

} // namespace weakly_hard_pkg
