# Find module for tf2 — RFC-0156 (ported ROS libraries).
#
# nano-ros's port of tf2, the `tf2/` package of the `geometry2` port repository
# (in-tree copy `packages/api/nros-tf2/` until it is provisioned): upstream's header-only
# `tf2/LinearMath` and `tf2/utils.h`, carried unchanged, plus authored
# `tf2/convert.hpp` and `tf2/impl/utils.hpp`. No buffer, no listener, and no
# library to link: `tf2::tf2` is an INTERFACE target. Module mode is searched
# before config mode, so a host with ROS installed still gets this port and
# never `/opt/ros`'s `tf2Config.cmake`.
#
# `tf2/impl/utils.hpp` includes `geometry_msgs/msg/quaternion.hpp`, as
# upstream's does, so the target carries `geometry_msgs`.
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-tf2 nros-tf2 REPO geometry2 PACKAGE tf2 MSGS geometry_msgs)

if(TARGET tf2::tf2)
    set(tf2_FOUND TRUE)
else()
    set(tf2_FOUND FALSE)
endif()
