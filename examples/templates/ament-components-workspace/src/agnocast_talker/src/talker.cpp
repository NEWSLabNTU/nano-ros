#include "talker.hpp"

#include "greeting.hpp"

#include <chrono>

namespace agnocast_talker {

Talker::Talker(const rclcpp::NodeOptions & options) : rclcpp::Node("agnocast_talker", options) {
  pub_ = create_publisher<std_msgs::msg::String>("/chatter", 1);
  timer_ = create_wall_timer(std::chrono::milliseconds(500), [this]() {
    std_msgs::msg::String msg;
    msg.data = greeting();
    pub_->publish(msg);
  });
}

}  // namespace agnocast_talker

#include <rclcpp_components/register_node_macro.hpp>
RCLCPP_COMPONENTS_REGISTER_NODE(agnocast_talker::Talker)
