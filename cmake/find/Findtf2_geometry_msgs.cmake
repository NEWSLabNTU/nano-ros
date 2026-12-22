# Find module for tf2_geometry_msgs — RFC-0156 (ported ROS libraries).
#
# nano-ros's port, the `tf2_geometry_msgs/` package of the `geometry2` port
# repository (in-tree copy `packages/api/nros-tf2-geometry-msgs/`): upstream's
# conversions between tf2's math types and `geometry_msgs` (Vector3, Point,
# Quaternion, Transform, Pose), authored against nano-ros's generated messages.
# No KDL and no `tf2_ros`. The target carries `tf2::tf2` and `geometry_msgs`,
# as upstream's `tf2_geometry_msgsConfig.cmake` carries its dependencies.
if(NOT TARGET tf2::tf2)
    find_package(tf2 MODULE REQUIRED)
endif()
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-tf2-geometry-msgs nros-tf2-geometry-msgs
    REPO geometry2 PACKAGE tf2_geometry_msgs LINKS tf2::tf2 MSGS geometry_msgs)

if(TARGET tf2_geometry_msgs::tf2_geometry_msgs)
    set(tf2_geometry_msgs_FOUND TRUE)
else()
    set(tf2_geometry_msgs_FOUND FALSE)
endif()
