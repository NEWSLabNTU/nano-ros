#pragma once

#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

namespace weakly_hard_pkg {

/// A weakly-hard control step: a 20 Hz timer whose contract tolerates one
/// missed 10 ms deadline in any four jobs (`miss_window.contract.yaml`).
/// Jobs 3 and 5 of every eight spin for 20 ms, so two of the four jobs 2 to
/// 5 miss and the executor's miss window reports `miss-window-runtime` on
/// job 5. Each overrun prints `WH_OVERRUN <job>`.
class WeaklyHard : public ::rclcpp::NodeWithTimers<1> {
    ::rclcpp::Publisher<std_msgs::msg::Int32> step_;
    int jobs_ = 0;

    void on_step();

  public:
    explicit WeaklyHard(::rclcpp::NodeHandle h);
};

} // namespace weakly_hard_pkg
