# Find module for Eigen3 — RFC-0156 (ported ROS libraries), GitHub #7074.
#
# Eigen 3.4.0 from the submodule at `third-party/eigen/eigen`, as
# `packages/api/nros-eigen3/`. Module mode is searched before config mode, so
# a host with Ubuntu's libeigen3-dev installed still gets the pinned copy.
#
# Sets what upstream's `Eigen3Config.cmake` and ament's
# `eigen3_cmake_module` set: the `Eigen3::Eigen` target, `Eigen3_FOUND` /
# `EIGEN3_FOUND`, `EIGEN3_INCLUDE_DIR(S)` / `Eigen3_INCLUDE_DIRS`, and
# `EIGEN3_VERSION_STRING` / `Eigen3_VERSION`, so a version request
# (`find_package(Eigen3 3.3 REQUIRED)`) is checked.
#
# Eigen needs a C++ standard library (<cmath>, <complex>, <limits>,
# <algorithm>, ...). Two nano-ros targets have none: Zephyr built against its
# minimal libcpp, and the rv-virt ThreadX board, whose `cxx-compat/` shim is
# its only C++ library. There this module REFUSES at configure time, naming the
# target and the remedy, instead of handing the compiler 400 errors. Elsewhere
# the compiler is ASKED: `<Eigen/Core>` is compiled with this build's flags.

get_filename_component(_ne3_root "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
set(_ne3_dir "${_ne3_root}/third-party/eigen/eigen")

if(NOT DEFINED NROS_EIGEN3_USABLE)
    if(DEFINED CONFIG_CPP AND CONFIG_CPP AND NOT CONFIG_GLIBCXX_LIBCPP)
        # Zephyr: its C++ flags live on the kernel's interface, which a
        # try_compile does not see, so the Kconfig answers.
        set(_ne3_why "this Zephyr image builds C++ against Zephyr's minimal libcpp, which has no <cmath>, <complex> or <limits>. Select the full libstdc++: CONFIG_GLIBCXX_LIBCPP=y in prj.conf")
        set(NROS_EIGEN3_USABLE FALSE CACHE INTERNAL "Eigen 3.4.0 compiles for this toolchain")
        set(NROS_EIGEN3_WHY "${_ne3_why}" CACHE INTERNAL "why Eigen 3.4.0 is refused")
    elseif(NOT EXISTS "${_ne3_dir}/Eigen/Core")
        # Not cached: checking the submodule out must be enough to retry.
        set(NROS_EIGEN3_USABLE FALSE)
        set(NROS_EIGEN3_WHY "the Eigen submodule is not checked out. Run: git submodule update --init third-party/eigen/eigen")
    else()
        include(CheckCXXSourceCompiles)
        include(CMakePushCheckState)
        cmake_push_check_state(RESET)
        set(CMAKE_REQUIRED_INCLUDES "${_ne3_dir}")
        set(CMAKE_REQUIRED_DEFINITIONS -DEIGEN_NO_DEBUG)
        set(CMAKE_REQUIRED_QUIET TRUE)
        set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
        check_cxx_source_compiles("
#include <Eigen/Core>
#include <Eigen/Geometry>
double nros_eigen3_probe() {
    const Eigen::Quaterniond q(Eigen::AngleAxisd(0.5, Eigen::Vector3d::UnitZ()));
    return (q * Eigen::Vector3d::UnitX()).y();
}
int main() { return nros_eigen3_probe() > 0.0 ? 0 : 1; }" _ne3_compiles)
        cmake_pop_check_state()
        if(_ne3_compiles)
            set(NROS_EIGEN3_USABLE TRUE CACHE INTERNAL "Eigen 3.4.0 compiles for this toolchain")
        else()
            set(_ne3_why "<Eigen/Core> does not compile with this toolchain (${CMAKE_CXX_COMPILER}, flags `${CMAKE_CXX_FLAGS}`). Eigen needs a C++ standard library; a target whose only C++ library is a nano-ros cxx-compat shim (the rv-virt ThreadX board) cannot build it")
            set(NROS_EIGEN3_USABLE FALSE CACHE INTERNAL "Eigen 3.4.0 compiles for this toolchain")
            set(NROS_EIGEN3_WHY "${_ne3_why}" CACHE INTERNAL "why Eigen 3.4.0 is refused")
        endif()
        unset(_ne3_compiles CACHE)
    endif()
endif()

if(NOT NROS_EIGEN3_USABLE)
    set(_ne3_why "${NROS_EIGEN3_WHY}")
    set(Eigen3_FOUND FALSE)
    set(EIGEN3_FOUND FALSE)
    set(_ne3_target "${CMAKE_SYSTEM_NAME}")
    if(DEFINED BOARD)
        string(APPEND _ne3_target " board ${BOARD}")
    endif()
    if(DEFINED NROS_PLATFORM)
        string(APPEND _ne3_target " (nano-ros platform ${NROS_PLATFORM})")
    endif()
    if(Eigen3_FIND_REQUIRED)
        message(FATAL_ERROR "nano-ros: Eigen3 is not available for ${_ne3_target}: ${_ne3_why}")
    elseif(NOT Eigen3_FIND_QUIETLY)
        message(STATUS "nano-ros: Eigen3 not available for ${_ne3_target}: ${_ne3_why}")
    endif()
    return()
endif()

include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-eigen3 nros-eigen3)

set(Eigen3_VERSION 3.4.0)
set(EIGEN3_VERSION_STRING 3.4.0)
set(EIGEN3_INCLUDE_DIR "${_ne3_dir}")
set(EIGEN3_INCLUDE_DIRS "${_ne3_dir}")
set(Eigen3_INCLUDE_DIRS "${_ne3_dir}")
include(FindPackageHandleStandardArgs)
find_package_handle_standard_args(Eigen3
    REQUIRED_VARS EIGEN3_INCLUDE_DIR
    VERSION_VAR Eigen3_VERSION)
set(EIGEN3_FOUND ${Eigen3_FOUND})
