# Find module for osqp -- GitHub #7472, for ported C++ packages (Autoware's MPC
# controller, through autoware_osqp_interface).
#
# Upstream OSQP v0.6.2 with qdldl, the versions ROS Humble's osqp_vendor 0.2.0
# builds, unchanged and never copied into nano-ros: the store trees of
# `[source.osqp]` and `[source.qdldl]` (`nros setup --source osqp --source
# qdldl`), located through `nros_locate_source`. Module mode is searched before
# config mode, so a host with ros-humble-osqp-vendor installed still gets the
# pinned copy.
#
# Unlike a header-only library OSQP is COMPILED: this module builds it as a
# static library (position-independent, since Autoware links it into a shared
# library) from the store sources, with nano-ros's own source list rather than
# upstream's CMake, which writes its configured headers into the source tree.
# The options are Humble's (/opt/ros/humble/include/osqp/osqp_configure.h):
# 64-bit indices (`c_int` is `long long`), printing, profiling, Ctrl-C and the
# run-time-loaded MKL Pardiso solver.
#
# Defines what Humble's osqp-config.cmake defines -- `osqp::osqp` and
# `osqp::osqpstatic`, whose include directory is `<include>/osqp`, so both
# `#include "osqp.h"` and Autoware's `#include "osqp/osqp.h"` (it adds the
# parent directory) resolve -- plus `qdldl::qdldl` / `qdldl::qdldlstatic`.
#
# Memory: `osqp_setup` allocates the solver's workspace on the heap (measured
# at about 124 KB for a 50-step MPC horizon, 387 KB for 100), and
# `osqp_cleanup` frees it. `osqp_solve` and the `osqp_update_*` calls allocate
# nothing while polishing is off. With polishing on (`settings->polish = 1`,
# which autoware_osqp_interface defaults to) every solve allocates and frees
# again, about 40 KB at a 50-step horizon.
#
# A workspace that has its own `osqp_vendor` package (L4 vendors one) gets that
# package's `osqp::osqp`, not this module's: see `_NrosPortStepAside.cmake`.
#
# HOSTED images only, for now. On an RTOS or bare-metal image this module
# refuses at configure time: how a board image provides the solver's memory is
# not decided yet.

include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosPlatformFamily.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortStepAside.cmake")

set(osqp_VERSION "0.6.2")

function(_nros_osqp_refuse why)
    set(_target "${CMAKE_SYSTEM_NAME}")
    if(DEFINED BOARD)
        string(APPEND _target " board ${BOARD}")
    endif()
    if(DEFINED NROS_PLATFORM AND NOT NROS_PLATFORM STREQUAL "")
        string(APPEND _target " (nano-ros platform ${NROS_PLATFORM})")
    endif()
    if(osqp_FIND_REQUIRED)
        message(FATAL_ERROR "nano-ros: OSQP is not available for ${_target}: ${why}")
    elseif(NOT osqp_FIND_QUIETLY)
        message(STATUS "nano-ros: OSQP not available for ${_target}: ${why}")
    endif()
endfunction()

# _nros_osqp_build(<osqp-dir> <qdldl-dir>) -- the static libraries, with the
# configured headers staged under the build tree.
function(_nros_osqp_build _src _qsrc)
    set(_stage "${CMAKE_BINARY_DIR}/nros-osqp")
    set(_inc "${_stage}/include")

    # Humble's options. Locals of this function, so a consumer's own DEBUG or
    # DLONG never reaches the template.
    set(DEBUG OFF)
    unset(EMBEDDED)
    set(IS_LINUX OFF)
    set(IS_MAC OFF)
    set(IS_WINDOWS OFF)
    if(CMAKE_SYSTEM_NAME STREQUAL "Linux")
        set(IS_LINUX ON)
    elseif(APPLE)
        set(IS_MAC ON)
    endif()
    set(PRINTING ON)
    set(PROFILING ON)
    set(CTRLC ON)
    set(DFLOAT OFF)
    set(DLONG ON)
    set(ENABLE_MKL_PARDISO ON)
    set(OSQP_CUSTOM_MEMORY OFF)
    configure_file("${_src}/configure/osqp_configure.h.in" "${_inc}/osqp/osqp_configure.h" @ONLY NEWLINE_STYLE LF)
    set(QDLDL_INT_TYPE "long long")
    set(QDLDL_INT_TYPE_MAX "LLONG_MAX")
    set(QDLDL_FLOAT_TYPE "double")
    set(QDLDL_BOOL_TYPE "unsigned char")
    configure_file("${_qsrc}/configure/qdldl_types.h.in" "${_inc}/qdldl/qdldl_types.h" @ONLY NEWLINE_STYLE LF)

    # The headers Humble installs: upstream's include/ but kkt.h (internal).
    file(GLOB _hdrs "${_src}/include/*.h")
    list(FILTER _hdrs EXCLUDE REGEX "/kkt\\.h$")
    file(COPY ${_hdrs} DESTINATION "${_inc}/osqp")
    file(COPY "${_qsrc}/include/qdldl.h" DESTINATION "${_inc}/qdldl")

    set(_ld "${_src}/lin_sys/direct")
    set(_amd "${_ld}/qdldl/amd/src")
    add_library(nros-qdldl STATIC "${_qsrc}/src/qdldl.c")
    target_include_directories(nros-qdldl SYSTEM PUBLIC "${_inc}/qdldl")
    set_target_properties(nros-qdldl PROPERTIES POSITION_INDEPENDENT_CODE ON C_STANDARD 99)

    add_library(nros-osqp STATIC
        "${_src}/src/auxil.c" "${_src}/src/error.c" "${_src}/src/lin_alg.c"
        "${_src}/src/osqp.c" "${_src}/src/proj.c" "${_src}/src/scaling.c"
        "${_src}/src/util.c" "${_src}/src/kkt.c" "${_src}/src/cs.c"
        "${_src}/src/polish.c" "${_src}/src/lin_sys.c" "${_src}/src/ctrlc.c"
        "${_src}/lin_sys/lib_handler.c"
        "${_ld}/qdldl/qdldl_interface.c"
        "${_amd}/amd_1.c" "${_amd}/amd_2.c" "${_amd}/amd_aat.c" "${_amd}/amd_control.c"
        "${_amd}/amd_defaults.c" "${_amd}/amd_info.c" "${_amd}/amd_order.c"
        "${_amd}/amd_post_tree.c" "${_amd}/amd_postorder.c" "${_amd}/amd_preprocess.c"
        "${_amd}/amd_valid.c" "${_amd}/SuiteSparse_config.c"
        "${_ld}/pardiso/pardiso_interface.c" "${_ld}/pardiso/pardiso_loader.c")
    # The staged directory first, so the configured osqp_configure.h is the one
    # found, then upstream's private headers (kkt.h, lin_sys, AMD, Pardiso).
    target_include_directories(nros-osqp SYSTEM PUBLIC "${_inc}/osqp")
    target_include_directories(nros-osqp PRIVATE
        "${_src}/include" "${_src}/lin_sys" "${_ld}/qdldl" "${_ld}/qdldl/amd/include"
        "${_ld}/pardiso")
    target_link_libraries(nros-osqp PUBLIC nros-qdldl)
    if(UNIX)
        # Upstream's own link line: libm, and libdl for the Pardiso loader.
        target_link_libraries(nros-osqp PUBLIC m ${CMAKE_DL_LIBS})
    endif()
    set_target_properties(nros-osqp PROPERTIES POSITION_INDEPENDENT_CODE ON C_STANDARD 99)
    # Upstream's C is not ours to lint: no consumer's -Werror reaches it. And
    # upstream optimises OSQP with -O3 whatever the build type (Debug aside),
    # so a solver in an unoptimised consumer build is not slower than Humble's.
    target_compile_options(nros-osqp PRIVATE -w $<$<NOT:$<CONFIG:Debug>>:-O3>)
    target_compile_options(nros-qdldl PRIVATE -w $<$<NOT:$<CONFIG:Debug>>:-O3>)
endfunction()

_nros_port_step_aside(osqp _nosqp_ws_pkg PACKAGES osqp_vendor)
if(_nosqp_ws_pkg)
    if(NOT TARGET osqp::osqp)
        message(FATAL_ERROR
            "nano-ros: this workspace's own `${_nosqp_ws_pkg}` package is configured but defines "
            "no `osqp::osqp` target, which find_package(osqp) hands to its callers. Define it in "
            "`${_nosqp_ws_pkg}` (Humble's osqp_vendor exports `osqp::osqp`), or remove the package "
            "to use nano-ros's OSQP.")
    endif()
    # The version above is nano-ros's OSQP; the workspace's package is its own,
    # and a package version is not an OSQP version (Humble's osqp_vendor 0.2.0
    # carries OSQP 0.6.2), so none is claimed and none is checked.
    unset(osqp_VERSION)
    set(osqp_FOUND TRUE)
    return()
endif()

if(NOT TARGET osqp::osqp)
    if(DEFINED NROS_PLATFORM AND NOT NROS_PLATFORM STREQUAL "")
        nros_platform_family(_nosqp_family "${NROS_PLATFORM}")
    elseif(DEFINED ZEPHYR_BASE)
        set(_nosqp_family zephyr)
    elseif(CMAKE_SYSTEM_NAME STREQUAL "Generic")
        set(_nosqp_family baremetal)
    else()
        set(_nosqp_family "${CMAKE_SYSTEM_NAME}")
    endif()
    if(_nosqp_family MATCHES "^(freertos|threadx|nuttx|zephyr|baremetal|px4)$")
        set(osqp_FOUND FALSE)
        _nros_osqp_refuse("OSQP is available on hosted (Linux) images only for now. On an RTOS or bare-metal image the solver takes its memory from the heap when a problem is set up (about 90 KB for a 50-step MPC horizon, 290 KB for 100) and again on every solve when polishing is on, and how a board image should provide that memory has not been decided yet")
        return()
    endif()

    nros_locate_source(_nosqp_dir osqp)
    nros_locate_source(_nosqp_qdir qdldl)
    if(NOT _nosqp_dir OR NOT EXISTS "${_nosqp_dir}/include/osqp.h"
       OR NOT _nosqp_qdir OR NOT EXISTS "${_nosqp_qdir}/include/qdldl.h")
        set(osqp_FOUND FALSE)
        _nros_osqp_refuse("its source is not provisioned. Run: nros setup --source osqp --source qdldl")
        return()
    endif()
    enable_language(C)
    _nros_osqp_build("${_nosqp_dir}" "${_nosqp_qdir}")
    add_library(osqp::osqp ALIAS nros-osqp)
    add_library(osqp::osqpstatic ALIAS nros-osqp)
    add_library(qdldl::qdldl ALIAS nros-qdldl)
    add_library(qdldl::qdldlstatic ALIAS nros-qdldl)
endif()

if(osqp_FIND_VERSION AND osqp_VERSION VERSION_LESS osqp_FIND_VERSION)
    set(osqp_FOUND FALSE)
    set(_nosqp_msg "nano-ros: OSQP ${osqp_VERSION} is older than the ${osqp_FIND_VERSION} this package asks for")
    if(osqp_FIND_REQUIRED)
        message(FATAL_ERROR "${_nosqp_msg}")
    elseif(NOT osqp_FIND_QUIETLY)
        message(STATUS "${_nosqp_msg}")
    endif()
    return()
endif()
set(osqp_FOUND TRUE)
