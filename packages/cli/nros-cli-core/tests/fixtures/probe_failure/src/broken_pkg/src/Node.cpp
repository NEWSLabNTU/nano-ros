#include "broken_pkg/Node.hpp"

namespace broken_pkg {

Node::Node(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "broken") {
    pub_ = create_publisher_in<std_msgs::msg::Int32>("/broken/state");
}

} // namespace broken_pkg
