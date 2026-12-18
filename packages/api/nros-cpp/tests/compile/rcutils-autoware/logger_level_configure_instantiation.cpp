// GitHub #7080 -- instantiates autoware_utils_logging 1.11.0's
// `LoggerLevelConfigure` (carried unchanged beside this file) against nano-ros's
// rclcpp and rcutils, so its body, with the rcutils calls, is type-checked.
#include "autoware_utils_logging/logger_level_configure.hpp"

void nros_rcutils_autoware_instantiate(rclcpp::Node* node) {
    autoware_utils_logging::LoggerLevelConfigure configure(node);
    (void)configure;
}
