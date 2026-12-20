# nros-tf2-eigen — RFC-0156 (ported ROS libraries), GitHub #7070.
#
# Header-only `tf2_eigen`: upstream's conversions between Eigen's geometry types
# and `geometry_msgs`, authored against nano-ros's generated messages
# (UPSTREAM.toml). `cmake/find/Findtf2_eigen.cmake` adds this directory, after
# `tf2` and Eigen (RFC-0156 D9, which also decides where Eigen builds), and
# links the `geometry_msgs` package.

cmake_minimum_required(VERSION 3.20)
project(nros-tf2-eigen LANGUAGES CXX)

add_library(nros-tf2-eigen INTERFACE)
target_include_directories(nros-tf2-eigen INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)
target_compile_features(nros-tf2-eigen INTERFACE cxx_std_17)
target_link_libraries(nros-tf2-eigen INTERFACE tf2::tf2 Eigen3::Eigen)

if(NOT TARGET tf2_eigen::tf2_eigen)
    add_library(tf2_eigen::tf2_eigen ALIAS nros-tf2-eigen)
endif()
