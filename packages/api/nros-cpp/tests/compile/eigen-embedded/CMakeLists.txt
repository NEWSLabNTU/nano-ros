# GitHub #7074 -- Eigen through `find_package(Eigen3)` on a cross build, the way
# a ported package reaches it. `just check eigen-embedded` configures this for
# Cortex-M3/M4F/R5 with the pinned arm-none-eabi-gcc and reads the links:
#   probe_default   takes nano-ros's embedded defaults;
#   probe_own_def   defines EIGEN_NO_DEBUG=7 itself: its value reaches Eigen
#                   untouched (a static_assert in the probe) and nothing is
#                   redefined under -Werror;
#   probe_override  `nros_eigen_defaults(probe_override OFF)`: stock Eigen, so
#                   its assertions are back (`__assert_func` linked).
cmake_minimum_required(VERSION 3.22)
project(nros_eigen_embedded CXX)

get_filename_component(_root "${CMAKE_CURRENT_LIST_DIR}/../../../../../.." ABSOLUTE)
list(PREPEND CMAKE_MODULE_PATH "${_root}/cmake/find")
find_package(eigen3_cmake_module REQUIRED)
find_package(Eigen3 REQUIRED)

set(_probe "${CMAKE_CURRENT_LIST_DIR}/../eigen_port_runtime.cpp")
foreach(_t probe_default probe_override probe_own_def)
    add_executable(${_t} "${_probe}")
    target_link_libraries(${_t} PRIVATE Eigen3::Eigen)
    target_compile_definitions(${_t} PRIVATE NROS_EIGEN_PROBE_NO_MAIN)
    target_compile_options(${_t} PRIVATE -Os -fno-exceptions -fno-rtti -ffunction-sections
                                         -fdata-sections -Wall -Wextra -Werror)
    target_link_options(${_t} PRIVATE -specs=nano.specs -specs=nosys.specs -nostartfiles
                                      -Wl,--gc-sections -Wl,-e,nros_eigen_probe)
    target_link_libraries(${_t} PRIVATE m)
    set_target_properties(${_t} PROPERTIES SUFFIX ".elf")
endforeach()
nros_eigen_defaults(probe_override OFF)
target_compile_definitions(probe_own_def PRIVATE EIGEN_NO_DEBUG=7 NROS_EIGEN_PROBE_EXPECT_NO_DEBUG=7)
