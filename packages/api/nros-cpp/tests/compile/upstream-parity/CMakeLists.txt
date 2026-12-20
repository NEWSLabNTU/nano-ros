# A ported library's runtime test built against the ROS 2 install's OWN
# package, the way an ament package reaches it (`find_package` +
# `ament_target_dependencies`). The test file is the one `just check
# cpp-runtime` builds against nano-ros's port, unchanged, so the two runs
# check one set of call sites and expected values against both
# implementations.
#
# Run by `just check ported-upstream-parity`, which passes PORT and the
# install's prefixes as CMAKE_PREFIX_PATH.
cmake_minimum_required(VERSION 3.16)
project(nros_ported_upstream_parity CXX)

set(PORT "" CACHE STRING "the ported library: tf2 or tf2_eigen")
set(_tests "${CMAKE_CURRENT_LIST_DIR}/..")

if(PORT STREQUAL "tf2")
    set(_deps tf2 tf2_geometry_msgs geometry_msgs)
elseif(PORT STREQUAL "tf2_eigen")
    set(_deps tf2_eigen geometry_msgs Eigen3)
else()
    message(FATAL_ERROR "PORT must be tf2 or tf2_eigen, not '${PORT}'")
endif()

find_package(ament_cmake REQUIRED)
foreach(_d IN LISTS _deps)
    find_package(${_d} REQUIRED)
endforeach()

add_executable(${PORT}_upstream_runtime "${_tests}/${PORT}_port_runtime.cpp")
target_compile_features(${PORT}_upstream_runtime PRIVATE cxx_std_17)
# Only for `tf2_upstream_call_sites.hpp`, which sits beside the tests. The
# message stand-ins are in `tf2-msgs/`, a subdirectory, so they stay off the
# path and the install's own geometry_msgs is what compiles.
target_include_directories(${PORT}_upstream_runtime PRIVATE "${_tests}")
ament_target_dependencies(${PORT}_upstream_runtime ${_deps})
