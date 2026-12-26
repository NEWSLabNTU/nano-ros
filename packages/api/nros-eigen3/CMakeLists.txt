# nros-eigen3 — RFC-0156 (ported ROS libraries), GitHub #7074.
#
# Eigen 3.4.0, the version ROS Humble builds with (upstream libeigen/eigen,
# tag 3.4.0, untouched; see UPSTREAM.toml), from the tree the find module
# located (`[source.eigen]`: the store, else the checkout submodule; #7863). Header-only: an INTERFACE target, aliased
# `Eigen3::Eigen` as upstream's `Eigen3Config.cmake` names it.
# `cmake/find/FindEigen3.cmake` decides whether this target can build for
# the selected toolchain before it adds this directory.

cmake_minimum_required(VERSION 3.20)
project(nros-eigen3 LANGUAGES CXX)

if(NOT DEFINED NROS_EIGEN3_SOURCE_DIR)
    include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosLocate.cmake")
    nros_locate_source(NROS_EIGEN3_SOURCE_DIR eigen)
endif()
set(NROS_EIGEN3_DIR "${NROS_EIGEN3_SOURCE_DIR}")
if(NOT NROS_EIGEN3_DIR OR NOT EXISTS "${NROS_EIGEN3_DIR}/Eigen/Core")
    message(FATAL_ERROR
        "nros-eigen3: no Eigen source tree (found `${NROS_EIGEN3_DIR}`). "
        "Run: nros setup --source eigen")
endif()

add_library(nros-eigen3 INTERFACE)
# SYSTEM, as an imported `Eigen3::Eigen` is: a consumer built -Wall -Werror
# does not inherit warnings from Eigen's own headers.
target_include_directories(nros-eigen3 SYSTEM INTERFACE
    $<BUILD_INTERFACE:${NROS_EIGEN3_DIR}>
    $<INSTALL_INTERFACE:include/eigen3>
)
# Embedded defaults (RFC-0156 D9): EIGEN_NO_MALLOC, EIGEN_DONT_VECTORIZE,
# EIGEN_NO_IO and EIGEN_NO_DEBUG, through a header force-included ahead of the
# consumer's C++ sources (config/nros_eigen_embedded_defaults.h), not as -D
# flags: the header runs after every -D and defines a default only where the
# package has not, so the package's own definition wins with no redefinition.
#
# Keyed on the nano-ros PLATFORM, not on cross-compiling: an RTOS or bare-metal
# platform gets them; a hosted one (posix, and a cross build to Linux such as
# an aarch64 image) is stock Eigen. Turned off for the build by
# -DNROS_EIGEN_EMBEDDED_DEFAULTS=OFF, for one target by
# `nros_eigen_defaults(<target> OFF)`.
include("${CMAKE_CURRENT_LIST_DIR}/../../../cmake/NanoRosPlatformFamily.cmake")
set(_ne3_embedded_families freertos threadx nuttx zephyr baremetal px4)
if(DEFINED NROS_PLATFORM AND NOT NROS_PLATFORM STREQUAL "")
    nros_platform_family(_ne3_family "${NROS_PLATFORM}")
elseif(DEFINED ZEPHYR_BASE)
    set(_ne3_family zephyr)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Generic")
    set(_ne3_family baremetal)
else()
    set(_ne3_family "${CMAKE_SYSTEM_NAME}")
endif()
if(_ne3_family IN_LIST _ne3_embedded_families)
    set(_ne3_default ON)
else()
    set(_ne3_default OFF)
endif()
option(NROS_EIGEN_EMBEDDED_DEFAULTS
    "Eigen's embedded defaults (no heap, no SIMD, no I/O, no internal asserts) for every target that links Eigen3::Eigen; default ON on an RTOS or bare-metal platform"
    ${_ne3_default})
message(STATUS "nano-ros: Eigen embedded defaults ${NROS_EIGEN_EMBEDDED_DEFAULTS} (platform family `${_ne3_family}`)")
if(NROS_EIGEN_EMBEDDED_DEFAULTS)
    # A consumer with NROS_EIGEN_EMBEDDED_DEFAULTS=OFF on itself is skipped.
    target_compile_options(nros-eigen3 INTERFACE
        "$<$<AND:$<COMPILE_LANGUAGE:CXX>,$<NOT:$<STREQUAL:$<TARGET_PROPERTY:NROS_EIGEN_EMBEDDED_DEFAULTS>,OFF>>>:SHELL:-include ${CMAKE_CURRENT_LIST_DIR}/config/nros_eigen_embedded_defaults.h>")
endif()

# nros_eigen_defaults(<target> ON|OFF) -- whether <target> takes the embedded
# defaults when the build has them on. OFF leaves that target stock Eigen.
function(nros_eigen_defaults target state)
    if(NOT state MATCHES "^(ON|OFF)$")
        message(FATAL_ERROR "nros_eigen_defaults(${target} ${state}): the state is ON or OFF")
    endif()
    set_target_properties(${target} PROPERTIES NROS_EIGEN_EMBEDDED_DEFAULTS ${state})
endfunction()

set(NROS_EIGEN3_INCLUDE_DIR "${NROS_EIGEN3_DIR}" CACHE INTERNAL "Eigen 3.4.0 include dir")

if(NOT TARGET Eigen3::Eigen)
    add_library(Eigen3::Eigen ALIAS nros-eigen3)
endif()
# `ament_target_dependencies(<t> Eigen3)` links `<dep>::<dep>`; upstream's
# reaches Eigen through `Eigen3_INCLUDE_DIRS` instead. Same target.
if(NOT TARGET Eigen3::Eigen3)
    add_library(Eigen3::Eigen3 ALIAS nros-eigen3)
endif()
