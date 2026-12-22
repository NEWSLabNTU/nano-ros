# GitHub #7472 -- OSQP reached the way autoware_osqp_interface reaches it:
# `find_package(osqp_vendor)` (what its package.xml names), then
# `find_package(osqp)`, Autoware's include-directory step, and a SHARED library
# linking `osqp::osqp` (as Autoware builds it, so the static OSQP must be
# position-independent), through nano-ros's find modules
# (CMAKE_MODULE_PATH = <nano-ros>/cmake/find). Run by `just check osqp`, which
# also configures it as a board image and requires the refusal.
cmake_minimum_required(VERSION 3.16)
project(nros_osqp_find C CXX)

find_package(osqp_vendor REQUIRED)
find_package(osqp 0.6 REQUIRED)
# autoware_osqp_interface's own lines.
get_target_property(OSQP_INCLUDE_SUB_DIR osqp::osqp INTERFACE_INCLUDE_DIRECTORIES)
get_filename_component(OSQP_INCLUDE_DIR ${OSQP_INCLUDE_SUB_DIR} PATH)

add_library(osqp_port_shared SHARED "${CMAKE_CURRENT_LIST_DIR}/../osqp_port_setup.cpp")
target_include_directories(osqp_port_shared SYSTEM PUBLIC "${OSQP_INCLUDE_DIR}")
target_link_libraries(osqp_port_shared PUBLIC osqp::osqp)

# The runtime test links OSQP itself, so the linker's --wrap counts every
# allocation OSQP makes (it cannot see into a shared library).
add_executable(osqp_port_runtime
    "${CMAKE_CURRENT_LIST_DIR}/../osqp_port_runtime.cpp"
    "${CMAKE_CURRENT_LIST_DIR}/../osqp_port_setup.cpp")
target_compile_features(osqp_port_runtime PRIVATE cxx_std_17)
target_include_directories(osqp_port_runtime SYSTEM PRIVATE "${OSQP_INCLUDE_DIR}")
target_link_libraries(osqp_port_runtime PRIVATE osqp_vendor::osqp_vendor)
target_link_options(osqp_port_runtime PRIVATE
    "LINKER:--wrap=malloc,--wrap=calloc,--wrap=realloc,--wrap=free")
