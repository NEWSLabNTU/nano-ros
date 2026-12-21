# Find module for angles — RFC-0156 (ported ROS libraries).
#
# nano-ros's port, the `angles/` package of the `angles` port repository
# (in-tree copy `packages/api/nros-angles/`): upstream angles 1.15.0's
# `angles/angles.h`, mirrored without <algorithm>/<cmath> so it builds
# freestanding. Module mode is searched before config mode, so a host with ROS
# installed still gets this port.
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-angles nros-angles REPO angles PACKAGE angles)

if(TARGET angles::angles)
    set(angles_FOUND TRUE)
else()
    set(angles_FOUND FALSE)
endif()
