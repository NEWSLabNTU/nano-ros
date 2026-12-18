# Find module for eigen3_cmake_module — RFC-0156 (ported ROS libraries),
# GitHub #7074.
#
# Upstream's package exists only to put its `FindEigen3.cmake` on the module
# path, so that `find_package(eigen3_cmake_module)` followed by
# `find_package(Eigen3)` works. nano-ros's `FindEigen3.cmake` is already
# there, beside this file, so this package has nothing else to do.
set(eigen3_cmake_module_FOUND TRUE)
