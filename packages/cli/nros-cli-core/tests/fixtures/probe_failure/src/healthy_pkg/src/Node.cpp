#include "healthy_pkg/Node.hpp"

namespace healthy_pkg {

Node::Node(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "healthy") {
    pub_ = create_publisher_in<std_msgs::msg::Int32>("/healthy/state");
}

} // namespace healthy_pkg
