cmake_minimum_required(VERSION 3.8)
project(nested_path_msgs)

find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)

# `defs/v1/msg/Pose2D.msg` is named by a nested relative path. `Path2D.msg`
# is named by an `<absolute base>:<relative>` pair, the file being
# `<base>/<relative>`: rosidl takes the type's kind and name from the
# relative half.
rosidl_generate_interfaces(${PROJECT_NAME}
  "defs/v1/msg/Pose2D.msg"
  "${CMAKE_CURRENT_SOURCE_DIR}/alt_root:msg/Path2D.msg"
)

ament_export_dependencies(rosidl_default_runtime)
ament_package()
