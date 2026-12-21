cmake_minimum_required(VERSION 3.8)
project(grouped_layout_msgs)

find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
find_package(builtin_interfaces REQUIRED)
find_package(action_msgs REQUIRED)

# Each kind in a group folder. `unlisted/msg/NotDeclared.msg` is not listed,
# so ROS generates no type for it, and neither may nano-ros.
rosidl_generate_interfaces(${PROJECT_NAME}
  "system/msg/SystemState.msg"
  "operation/srv/ChangeOperation.srv"
  "routing/action/FollowRoute.action"
  DEPENDENCIES builtin_interfaces action_msgs
)

ament_export_dependencies(rosidl_default_runtime)
ament_package()
