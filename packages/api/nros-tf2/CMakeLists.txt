# nros-tf2 — RFC-0156 (ported ROS libraries), GitHub #7067.
#
# Header-only tf2: upstream's `tf2/LinearMath` and `tf2/utils.h`, carried
# unchanged from geometry2 0.25.24 (UPSTREAM.toml), and the authored
# `tf2/convert.hpp` / `tf2/impl/utils.hpp`. `cmake/find/Findtf2.cmake` adds this
# directory and links the `geometry_msgs` package its headers include.

cmake_minimum_required(VERSION 3.20)
project(nros-tf2 LANGUAGES CXX)

add_library(nros-tf2 INTERFACE)
target_include_directories(nros-tf2 INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)
target_compile_features(nros-tf2 INTERFACE cxx_std_17)

if(NOT TARGET tf2::tf2)
    add_library(tf2::tf2 ALIAS nros-tf2)
endif()
