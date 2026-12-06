#pragma once

#include <rclcpp/rclcpp.hpp>

namespace dl_npu_pkg {

/// Issue 3030 -- opens the vendor's media channel while it is constructed,
/// so the host metadata probe cannot construct it: recorded un-probeable.
class Npu : public ::rclcpp::NodeWithTimers<1> {
    void on_timer() {}
    int channel_ = -1;

  public:
    explicit Npu(::rclcpp::NodeHandle h);
};

} // namespace dl_npu_pkg
