#pragma once

#include <rclcpp/rclcpp.hpp>
#include <std_msgs/msg/string.hpp>

namespace agnocast_talker {

// An upstream rclcpp component: constructed from NodeOptions, publishing from
// a wall timer. Its source registers it with RCLCPP_COMPONENTS_REGISTER_NODE.
class Talker : public rclcpp::Node {
public:
  explicit Talker(const rclcpp::NodeOptions & options);

private:
  rclcpp::Publisher<std_msgs::msg::String>::SharedPtr pub_;
  rclcpp::TimerBase::SharedPtr timer_;
};

}  // namespace agnocast_talker
