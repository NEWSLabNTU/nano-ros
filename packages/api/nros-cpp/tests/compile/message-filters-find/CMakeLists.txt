# GitHub #7477 (RFC-0159 D3) -- message_filters reached the way a ported package
# reaches it: `find_package(message_filters)` and
# `message_filters::message_filters`, through nano-ros's find module
# (CMAKE_MODULE_PATH = <nano-ros>/cmake/find). Run by `just check
# message-filters`, which builds nano-ros's C and C++ libraries first and passes
# them in (NROS_TEST_INCLUDE_DIRS, NROS_TEST_LIBRARIES), and also configures this
# project as a FreeRTOS image and requires the board configuration.
cmake_minimum_required(VERSION 3.16)
project(nros_message_filters_find CXX)

find_package(message_filters 4.3 REQUIRED)

add_executable(message_filters_port_runtime
    "${CMAKE_CURRENT_LIST_DIR}/../message_filters_port_runtime.cpp")
target_compile_features(message_filters_port_runtime PRIVATE cxx_std_17)
target_compile_definitions(message_filters_port_runtime PRIVATE NROS_CPP_STD=1)
target_include_directories(message_filters_port_runtime PRIVATE ${NROS_TEST_INCLUDE_DIRS})
target_link_libraries(message_filters_port_runtime PRIVATE
    message_filters::message_filters ${NROS_TEST_LIBRARIES})

# The upstream half of the board parity check (../message-filters-board).
add_executable(message_filters_upstream_parity "${CMAKE_CURRENT_LIST_DIR}/../message_filters_parity.cpp")
target_compile_features(message_filters_upstream_parity PRIVATE cxx_std_17)
target_compile_definitions(message_filters_upstream_parity PRIVATE NROS_CPP_STD=1 NROS_MF_UPSTREAM=1)
target_include_directories(message_filters_upstream_parity PRIVATE ${NROS_TEST_INCLUDE_DIRS})
target_link_libraries(message_filters_upstream_parity PRIVATE
    message_filters::message_filters ${NROS_TEST_LIBRARIES})
