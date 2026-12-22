# GitHub #7472 -- OSQP's board configuration, built on the host: 32-bit
# indices, the fixed arena for its memory and the platform clock for its timer,
# reached the way a board image reaches it (`find_package(osqp)` with the
# problem's dimensions stated). Run by `just check osqp`, which builds nano-ros's
# C and C++ libraries first and passes them in (NROS_TEST_INCLUDE_DIRS,
# NROS_TEST_LIBRARIES) as a stand-in for the image's runtime target, and
# configures this project with and without an arena size override.
cmake_minimum_required(VERSION 3.16)
project(nros_osqp_board C CXX)

add_library(nros_runtime_stand_in INTERFACE)
target_include_directories(nros_runtime_stand_in INTERFACE ${NROS_TEST_INCLUDE_DIRS})
target_link_libraries(nros_runtime_stand_in INTERFACE ${NROS_TEST_LIBRARIES})
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)

set(NROS_OSQP_BOARD_CONFIGURATION ON)
find_package(osqp 0.6 REQUIRED)

add_executable(osqp_board_runtime "${CMAKE_CURRENT_LIST_DIR}/../osqp_board_runtime.cpp")
target_compile_features(osqp_board_runtime PRIVATE cxx_std_17)
target_compile_definitions(osqp_board_runtime PRIVATE NROS_CPP_STD=1
    NROS_TEST_OSQP_N=${NROS_OSQP_N} NROS_TEST_OSQP_M=${NROS_OSQP_M})
target_link_libraries(osqp_board_runtime PRIVATE osqp::osqp nros_runtime_stand_in)
# Counts every heap call, and every read of the platform clock, OSQP makes.
target_link_options(osqp_board_runtime PRIVATE
    "LINKER:--wrap=malloc,--wrap=calloc,--wrap=realloc,--wrap=free,--wrap=nros_platform_clock_ns")
