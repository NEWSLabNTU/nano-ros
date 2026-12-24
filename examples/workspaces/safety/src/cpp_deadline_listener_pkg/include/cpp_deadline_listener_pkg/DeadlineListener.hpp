#pragma once

#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

namespace cpp_deadline_listener_pkg {

/// A listener on /chatter whose subscription keeps its requested deadline.
///
/// The subscription states rclcpp's `deadline_callback`, which calls
/// `on_chatter_lost` on this object; the image contract states the deadline
/// (1.5 s), so the executor keeps it and runs the callback once per silent
/// period, at the subscription's level.
class DeadlineListener {
    ::rclcpp::Subscription<std_msgs::msg::String>::SharedPtr sub_;
    int32_t received_ = 0;

    void on_chatter(const std_msgs::msg::String& msg);
    void on_chatter_lost(::rclcpp::QOSDeadlineRequestedInfo& info);

  public:
    ::rclcpp::Result configure(::rclcpp::Node& node);
};

} // namespace cpp_deadline_listener_pkg
