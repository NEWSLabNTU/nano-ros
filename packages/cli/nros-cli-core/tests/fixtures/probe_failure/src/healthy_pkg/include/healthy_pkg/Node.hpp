#pragma once

#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

namespace healthy_pkg {

class Node : public ::rclcpp::NodeWithTimers<1> {
    ::rclcpp::Publisher<std_msgs::msg::Int32> pub_;

  public:
    explicit Node(::rclcpp::NodeHandle h);
};

} // namespace healthy_pkg
