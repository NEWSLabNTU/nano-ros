# The same component as Autoware packages write it: built from a source
# directory, linked with the plain `target_link_libraries` signature, registered
# through Autoware's agnocast wrapper and exported with Autoware's own package
# verb. nano-ros has no agnocast, so the wrapper registers the rclcpp variant;
# the executor keywords are accepted and change nothing.
cmake_minimum_required(VERSION 3.8)
project(agnocast_talker)

find_package(autoware_cmake REQUIRED)
autoware_package()

add_library(greeting STATIC greeting/greeting.cpp)
target_include_directories(greeting PUBLIC greeting)

ament_auto_add_library(${PROJECT_NAME} SHARED DIRECTORY src)
target_include_directories(${PROJECT_NAME} PRIVATE "src")
target_link_libraries(${PROJECT_NAME} greeting)

autoware_agnocast_wrapper_register_node(${PROJECT_NAME}
  PLUGIN "agnocast_talker::Talker"
  EXECUTABLE ${PROJECT_NAME}_node
  AGNOCAST_EXECUTOR CallbackIsolatedAgnocastExecutor
  ROS2_EXECUTOR MultiThreadedExecutor
)

autoware_ament_auto_package()
