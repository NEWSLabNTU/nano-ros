# nros-tf2-geometry-msgs — RFC-0156 (ported ROS libraries), GitHub #7067.
#
# Header-only `tf2_geometry_msgs`: upstream's conversions between tf2's math
# types and `geometry_msgs`, authored against nano-ros's generated messages
# (UPSTREAM.toml). `cmake/find/Findtf2_geometry_msgs.cmake` adds this
# directory, after `tf2`, and links the `geometry_msgs` package.

cmake_minimum_required(VERSION 3.20)
project(nros-tf2-geometry-msgs LANGUAGES CXX)

add_library(nros-tf2-geometry-msgs INTERFACE)
target_include_directories(nros-tf2-geometry-msgs INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)
target_compile_features(nros-tf2-geometry-msgs INTERFACE cxx_std_17)
target_link_libraries(nros-tf2-geometry-msgs INTERFACE tf2::tf2)

if(NOT TARGET tf2_geometry_msgs::tf2_geometry_msgs)
    add_library(tf2_geometry_msgs::tf2_geometry_msgs ALIAS nros-tf2-geometry-msgs)
endif()
