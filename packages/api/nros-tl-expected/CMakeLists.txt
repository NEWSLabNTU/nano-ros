# nros-tl-expected — RFC-0156 (ported ROS libraries), GitHub #7075.
#
# Header-only `tl_expected`: upstream tl_expected 1.3.2's
# `tl_expected/expected.hpp`, mirrored without <functional>/<cassert> so it
# builds freestanding, and `<tl/expected.hpp>` forwarding to it (UPSTREAM.toml).
# `cmake/find/Findtl_expected.cmake` adds this directory.

cmake_minimum_required(VERSION 3.20)
project(nros-tl-expected LANGUAGES CXX)

add_library(nros-tl-expected INTERFACE)
target_include_directories(nros-tl-expected INTERFACE
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:include>
)
target_compile_features(nros-tl-expected INTERFACE cxx_std_17)

if(NOT TARGET tl_expected::tl_expected)
    add_library(tl_expected::tl_expected ALIAS nros-tl-expected)
endif()
