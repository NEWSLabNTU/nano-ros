#pragma once

#include "std_msgs.hpp"
#include <rclcpp/rclcpp.hpp>

namespace typed_listener {

class Listener {
public:
  ::rclcpp::Result configure(::rclcpp::Node & node);

private:
  void on_message(const ::std_msgs::msg::String & msg);
};

}  // namespace typed_listener
