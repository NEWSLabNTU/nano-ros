# Find module for autoware_cmake — part of nano-ros's CMake package.
#
# Every Autoware package opens with
#
#   find_package(autoware_cmake REQUIRED)
#   autoware_package()
#
# (`<buildtool_depend>autoware_cmake</buildtool_depend>` in its package.xml).
# Upstream's `autoware_package()` is a macro, run in the package's own
# directory, that sets the C++ standard and warning flags and finds the
# package's build dependencies. This one does the same on the nano-ros
# surface, so a released package configures with its CMakeLists unmodified
# (GitHub #6929).
#
# Differences from upstream, each deliberate:
# * Warnings are not errors. Upstream turns on CMAKE_COMPILE_WARNING_AS_ERROR
#   (or -Werror). The same source is compiled here against nano-ros's rclcpp
#   headers and, on a board, a cross compiler, whose warnings are not the
#   ones upstream's CI keeps clean; failing a port on those would refuse
#   unmodified code for something it does not control.
# * No test dependencies: nothing under `if(BUILD_TESTING)` is built for an
#   image, and nano-ros has no `ament_lint_auto`.
# * C++ extensions stay at CMake's default (gnu++17). Upstream turns them off;
#   on Linux that is harmless because g++ predefines _GNU_SOURCE and glibc
#   keeps M_PI and other non-ISO names visible. A bare-metal cross g++ does
#   not predefine _GNU_SOURCE, so under strict ISO mode newlib and picolibc
#   hide those names and unmodified upstream sources (e.g. M_PI in signal
#   processing) stop compiling.
#   GitHub #7085.
# * No ROS_DISTRO_* definition, no Eigen/lanelet2/TinyXML2 workarounds: they
#   concern packages nano-ros does not provide.

# `autoware_ament_auto_package()` is Autoware's replacement for
# `ament_auto_package()`. It differs in what it INSTALLS, and nano-ros has no
# install layout, so here the two are one: the same packages, libraries and
# include directory are recorded for the workspace's other packages.
# EXPORT_LIBRARY_TARGETS also exports what the package appended to
# `${PROJECT_NAME}_TARGETS`, as upstream does.

set(autoware_cmake_FOUND TRUE)

macro(autoware_ament_auto_package)
    cmake_parse_arguments(_NROS_AAAP
        "INSTALL_TO_PATH;USE_SCOPED_HEADER_INSTALL_DIR;EXPORT_LIBRARY_TARGETS" ""
        "INSTALL_TO_SHARE" ${ARGN})
    if(_NROS_AAAP_EXPORT_LIBRARY_TARGETS AND ${PROJECT_NAME}_TARGETS)
        ament_export_libraries(${${PROJECT_NAME}_TARGETS})
    endif()
    ament_auto_package(${_NROS_AAAP_UNPARSED_ARGUMENTS})
endmacro()

macro(autoware_package)
    if(NOT CMAKE_CXX_STANDARD)
        set(CMAKE_CXX_STANDARD 17)
        set(CMAKE_CXX_STANDARD_REQUIRED ON)
    endif()
    if(CMAKE_COMPILER_IS_GNUCXX OR CMAKE_CXX_COMPILER_ID MATCHES "Clang")
        add_compile_options(-Wall -Wextra -Wpedantic)
    endif()
    find_package(ament_cmake_auto REQUIRED)
    ament_auto_find_build_dependencies()
endmacro()
