#include "talker.hpp"

#include <chrono>

namespace stock_talker {

Talker::Talker(const rclcpp::NodeOptions & options) : rclcpp::Node("stock_talker", options) {
  pub_ = create_publisher<std_msgs::msg::String>("/chatter", 1);
  timer_ = create_wall_timer(std::chrono::milliseconds(500), [this]() {
    std_msgs::msg::String msg;
    msg.data = "hello from stock_talker";
    pub_->publish(msg);
  });
}

}  // namespace stock_talker

#include <rclcpp_components/register_node_macro.hpp>
RCLCPP_COMPONENTS_REGISTER_NODE(stock_talker::Talker)
