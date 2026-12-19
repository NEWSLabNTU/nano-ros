#include "typed_listener/listener.hpp"

#include <cstdio>

namespace typed_listener {

void Listener::on_message(const ::std_msgs::msg::String & msg) {
  std::printf("Received: %s\n", msg.data.c_str());
}

::rclcpp::Result Listener::configure(::rclcpp::Node & node) {
  return ::rclcpp::bind_subscription<::std_msgs::msg::String, Listener, &Listener::on_message>(
      node, "/chatter", this);
}

}  // namespace typed_listener
