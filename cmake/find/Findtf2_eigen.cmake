# Find module for tf2_eigen — RFC-0156 (ported ROS libraries).
#
# nano-ros's port, the `tf2_eigen/` package of the `geometry2` port repository
# (in-tree copy `packages/api/nros-tf2-eigen/`): upstream's conversions
# between Eigen's geometry types and `geometry_msgs` (transformToEigen,
# eigenToTransform, Point, Vector3, Quaternion, Pose, Twist, Accel), authored
# against nano-ros's generated messages. No `tf2_ros` and no stamped types.
# The target carries `tf2::tf2`, `Eigen3::Eigen` and `geometry_msgs`, as
# upstream's `tf2_eigenConfig.cmake` carries its dependencies. Eigen's own
# find module refuses where Eigen cannot build (RFC-0156 D9), and that refusal
# is this package's too.
if(NOT TARGET tf2::tf2)
    find_package(tf2 MODULE REQUIRED)
endif()
if(NOT TARGET Eigen3::Eigen)
    find_package(Eigen3 MODULE REQUIRED)
endif()
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-tf2-eigen nros-tf2-eigen
    REPO geometry2 PACKAGE tf2_eigen LINKS tf2::tf2 Eigen3::Eigen MSGS geometry_msgs)

if(TARGET tf2_eigen::tf2_eigen)
    set(tf2_eigen_FOUND TRUE)
else()
    set(tf2_eigen_FOUND FALSE)
endif()
