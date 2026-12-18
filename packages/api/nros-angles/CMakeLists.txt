# nros-angles — RFC-0156 (ported ROS libraries), GitHub #7069.
#
# Header-only `angles`: upstream angles 1.15.0's `angles/angles.h`, mirrored
# without <algorithm>/<cmath> so it builds freestanding (UPSTREAM.toml).
# `cmake/find/Findangles.cmake` adds this directory.

cmake_minimum_required(VERSION 3.20)
project(nros-angles LANGUAGES CXX)

add_library(nros-angles INTERFACE)
target_include_directories(nros-angles INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)
target_compile_features(nros-angles INTERFACE cxx_std_17)

if(NOT TARGET angles::angles)
    add_library(angles::angles ALIAS nros-angles)
endif()
