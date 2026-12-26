# Find module for Eigen3 — RFC-0156 (ported ROS libraries), GitHub #7074.
#
# Eigen 3.4.0, unchanged upstream, from the store tree of `[source.eigen]`
# (`nros setup --source eigen`), located through `nros_locate_source`, whose
# last rung is the checkout submodule `third-party/eigen/eigen`; built as
# `packages/api/nros-eigen3/`. GitHub #7863: an installed SDK has no
# `third-party/`, so a path joined onto this module's directory found nothing
# there and the remedy named a submodule the SDK cannot have. Module mode is searched before config mode, so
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

# GitHub #7863 -- the workspace's own Eigen wins, as ROS overlay semantics say.
#
# Checked before anything of nano-ros's is loaded, so they hold where nano-ros's
# Eigen would be refused:
# - a workspace package that provides Eigen under another name (`eigen`, or a
#   `*_vendor`) is found by `_nros_port_step_aside`, as `find_package(osqp)`
#   finds `osqp_vendor`. Not configured yet, the configure stops naming the
#   <depend> to add. Configured, it must have defined `Eigen3::Eigen`;
# - when that package is present and `Eigen3_DIR` names an
#   `Eigen3Config.cmake` (such a package sets it, as upstream's install does),
#   the config is deferred to: config mode runs with this find's version and
#   flags, and sets what that config sets. Before, this module answered first
#   and the config was never read. Without the workspace package an
#   `Eigen3_DIR` is not followed: the pinned copy still answers;
# - otherwise an `Eigen3::Eigen` the workspace package, or anyone, defined
#   before this find is handed out, with the include dirs it carries (its own
#   and those of the targets it links). Before, this module loaded nano-ros's
#   Eigen beside it: the caller got the other target but this module's include
#   dirs and version. No version is claimed for it.
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortStepAside.cmake")
_nros_port_step_aside(Eigen3 _ne3_ws_pkg PACKAGES eigen eigen3_vendor eigen_vendor)
# The config is deferred to ONLY for the workspace's package: an Eigen3_DIR
# cached by anything else (a host libeigen3-dev config some third-party
# package found in config mode, a stray -D) must not turn every later find
# into the host's Eigen, which is what module mode exists to prevent.
if(_ne3_ws_pkg AND Eigen3_DIR AND (EXISTS "${Eigen3_DIR}/Eigen3Config.cmake"
                                   OR EXISTS "${Eigen3_DIR}/eigen3-config.cmake"))
    set(_ne3_args "")
    if(Eigen3_FIND_VERSION)
        list(APPEND _ne3_args ${Eigen3_FIND_VERSION})
        if(Eigen3_FIND_VERSION_EXACT)
            list(APPEND _ne3_args EXACT)
        endif()
    endif()
    if(Eigen3_FIND_REQUIRED)
        list(APPEND _ne3_args REQUIRED)
    endif()
    if(Eigen3_FIND_QUIETLY)
        list(APPEND _ne3_args QUIET)
    endif()
    get_property(_ne3_said GLOBAL PROPERTY NROS_EIGEN3_CONFIG_SAID SET)
    if(NOT _ne3_said)
        set_property(GLOBAL PROPERTY NROS_EIGEN3_CONFIG_SAID TRUE)
        message(STATUS "nano-ros: find_package(Eigen3) uses the Eigen3 config at ${Eigen3_DIR}, "
                       "not nano-ros's copy")
    endif()
    find_package(Eigen3 ${_ne3_args} CONFIG PATHS "${Eigen3_DIR}" NO_DEFAULT_PATH)
    return()
endif()
if(_ne3_ws_pkg AND NOT TARGET Eigen3::Eigen)
    message(FATAL_ERROR
        "nano-ros: this workspace's own `${_ne3_ws_pkg}` package is configured but defines "
        "neither an `Eigen3::Eigen` target nor an `Eigen3_DIR` holding an Eigen3Config.cmake, "
        "one of which find_package(Eigen3) hands to its callers. Define one in "
        "`${_ne3_ws_pkg}` (upstream's Eigen3Config.cmake exports `Eigen3::Eigen`), or remove "
        "the package to use nano-ros's Eigen.")
endif()
set(_ne3_foreign "")
if(_ne3_ws_pkg)
    set(_ne3_foreign "this workspace's `${_ne3_ws_pkg}` package")
elseif(TARGET Eigen3::Eigen)
    get_target_property(_ne3_aliased Eigen3::Eigen ALIASED_TARGET)
    if(NOT _ne3_aliased STREQUAL "nros-eigen3")
        set(_ne3_foreign "an `Eigen3::Eigen` target defined before this find")
    endif()
endif()
if(_ne3_foreign)
    set(_ne3_inc "")
    get_target_property(_ne3_links Eigen3::Eigen INTERFACE_LINK_LIBRARIES)
    if(NOT _ne3_links)
        set(_ne3_links "")
    endif()
    foreach(_ne3_t IN ITEMS Eigen3::Eigen ${_ne3_links})
        if(TARGET ${_ne3_t})
            get_target_property(_ne3_d ${_ne3_t} INTERFACE_INCLUDE_DIRECTORIES)
            if(_ne3_d)
                # A real upstream target carries generator expressions; a
                # variable cannot, so take the build side and drop the
                # install side.
                string(REGEX REPLACE "\\$<BUILD_INTERFACE:([^>]*)>" "\\1" _ne3_d "${_ne3_d}")
                string(REGEX REPLACE "\\$<INSTALL_INTERFACE:[^>]*>" "" _ne3_d "${_ne3_d}")
                list(APPEND _ne3_inc ${_ne3_d})
            endif()
        endif()
    endforeach()
    set(EIGEN3_INCLUDE_DIR "${_ne3_inc}")
    set(EIGEN3_INCLUDE_DIRS "${_ne3_inc}")
    set(Eigen3_INCLUDE_DIRS "${_ne3_inc}")
    unset(Eigen3_VERSION)
    unset(EIGEN3_VERSION_STRING)
    set(Eigen3_FOUND TRUE)
    set(EIGEN3_FOUND TRUE)
    get_property(_ne3_said GLOBAL PROPERTY NROS_EIGEN3_FOREIGN_SAID SET)
    if(NOT _ne3_said AND NOT _ne3_ws_pkg)
        set_property(GLOBAL PROPERTY NROS_EIGEN3_FOREIGN_SAID TRUE)
        message(STATUS "nano-ros: find_package(Eigen3) uses ${_ne3_foreign}, not nano-ros's copy")
    endif()
    return()
endif()

include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")
nros_locate_source(_ne3_dir eigen)
if(NOT _ne3_dir)
    set(_ne3_dir "")
endif()
# The tree `nros-eigen3` builds from: one answer for the find module and the
# package it loads.
set(NROS_EIGEN3_SOURCE_DIR "${_ne3_dir}")

if(NOT DEFINED NROS_EIGEN3_USABLE)
    if(DEFINED CONFIG_CPP AND CONFIG_CPP AND NOT CONFIG_GLIBCXX_LIBCPP)
        # Zephyr: its C++ flags live on the kernel's interface, which a
        # try_compile does not see, so the Kconfig answers.
        set(_ne3_why "this Zephyr image builds C++ against Zephyr's minimal libcpp, which has no <cmath>, <complex> or <limits>. Select the full libstdc++: CONFIG_GLIBCXX_LIBCPP=y in prj.conf")
        set(NROS_EIGEN3_USABLE FALSE CACHE INTERNAL "Eigen 3.4.0 compiles for this toolchain")
        set(NROS_EIGEN3_WHY "${_ne3_why}" CACHE INTERNAL "why Eigen 3.4.0 is refused")
    elseif(NOT _ne3_dir OR NOT EXISTS "${_ne3_dir}/Eigen/Core")
        # Not cached: provisioning the source must be enough to retry.
        set(NROS_EIGEN3_USABLE FALSE)
        set(NROS_EIGEN3_WHY "its source is not provisioned. Run: nros setup --source eigen")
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
