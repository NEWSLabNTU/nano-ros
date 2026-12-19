# The same component as Autoware registers it, through its agnocast wrapper.
# nano-ros has no agnocast, so the wrapper registers the rclcpp variant; the
# executor keywords are accepted and change nothing.
cmake_minimum_required(VERSION 3.8)
project(agnocast_talker)

find_package(autoware_cmake REQUIRED)
autoware_package()

ament_auto_add_library(${PROJECT_NAME} SHARED src/talker.cpp)
target_include_directories(${PROJECT_NAME} PRIVATE "src")

autoware_agnocast_wrapper_register_node(${PROJECT_NAME}
  PLUGIN "agnocast_talker::Talker"
  EXECUTABLE "agnocast_talker_node"
  AGNOCAST_EXECUTOR CallbackIsolatedAgnocastExecutor
  ROS2_EXECUTOR MultiThreadedExecutor
)

ament_auto_package()
