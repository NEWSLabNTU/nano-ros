# GitHub #7467 -- magic_enum reached the way a ported package reaches it:
# `find_package(magic_enum)` and `magic_enum::magic_enum`, through nano-ros's
# find module (CMAKE_MODULE_PATH = <nano-ros>/cmake/find). Run by
# `just check magic-enum`, which also configures it for a minimal C++ library
# and requires the refusal.
cmake_minimum_required(VERSION 3.16)
project(nros_magic_enum_find CXX)

find_package(magic_enum 0.9 REQUIRED)

add_executable(magic_enum_port_runtime "${CMAKE_CURRENT_LIST_DIR}/../magic_enum_port_runtime.cpp")
target_compile_features(magic_enum_port_runtime PRIVATE cxx_std_17)
target_link_libraries(magic_enum_port_runtime PRIVATE magic_enum::magic_enum)
