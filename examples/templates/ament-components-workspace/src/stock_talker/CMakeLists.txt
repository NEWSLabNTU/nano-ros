# A ROS 2 component package as upstream writes it: nothing here names
# nano-ros. `rclcpp_components_register_node` builds the executable and, under
# nano-ros, registers the class so the bringup's launch file can place it.
cmake_minimum_required(VERSION 3.8)
project(stock_talker)

find_package(ament_cmake_auto REQUIRED)
ament_auto_find_build_dependencies()

ament_auto_add_library(${PROJECT_NAME} SHARED src/talker.cpp)
target_include_directories(${PROJECT_NAME} PUBLIC src)

rclcpp_components_register_node(${PROJECT_NAME}
  PLUGIN "stock_talker::Talker"
  EXECUTABLE stock_talker_node
)

ament_auto_package()
