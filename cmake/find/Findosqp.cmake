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
# Memory, on a hosted image: `osqp_setup` allocates the solver's workspace on the heap (measured
# at about 124 KB for a 50-step MPC horizon, 387 KB for 100), and
# `osqp_cleanup` frees it. `osqp_solve` and the `osqp_update_*` calls allocate
# nothing while polishing is off. With polishing on (`settings->polish = 1`,
# which autoware_osqp_interface defaults to) every solve allocates and frees
# again, about 40 KB at a 50-step horizon.
#
# A workspace that has its own `osqp_vendor` package (L4 vendors one) gets that
# package's `osqp::osqp`, not this module's: see `_NrosPortStepAside.cmake`.
#
# BOARD images (an RTOS or bare-metal platform) get the same sources in a board
# configuration: 32-bit indices (`c_int` is `int`, where Humble's and the hosted
# build's is `long long` -- code that follows `c_int` builds either way), no
# printing, no Ctrl-C handler and no Pardiso, and profiling ON so that
# `settings->time_limit` works, timed by nano-ros's platform clock
# (nros-osqp/src/nros_osqp_clock.h, forced into util.c only). OSQP's memory
# hooks point at one fixed arena in `.bss` (nros-osqp/src/nros_osqp_arena.c):
# nothing comes from the heap, at setup or at a polished solve.
#
# The arena is sized at configure time from the problem the image states, one
# entry per solver (each a list, all of one length; the arena is the sum):
#
#   NROS_OSQP_N      variables          NROS_OSQP_P_NNZ  nonzeros of P's upper triangle
#   NROS_OSQP_M      constraints        NROS_OSQP_A_NNZ  nonzeros of A
#
# The size is a bound that holds for EVERY problem of those dimensions: it
# counts each allocation OSQP 0.6.2 makes, at setup and at a polished solve,
# with the factor taken as dense and no memory reused, so the arena's first-fit
# allocator cannot fail whatever the sparsity pattern. That is generous: for a
# 50-step MPC horizon (n=50, m=100) it is about 545 KB, where the solver's real
# peak on a 32-bit board is 152 KB with every constraint active. NROS_OSQP_ARENA_BYTES overrides it with a measured number
# (`nros_osqp_arena_peak()` after a setup and a polished solve, on a host build
# with -DNROS_OSQP_BOARD_CONFIGURATION=ON), which holds only for the sparsity
# pattern it was measured on; the configure prints both numbers when the
# override is the smaller. An image that states neither is refused.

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

# _nros_osqp_arena_bound(<out> <n> <m> <p_nnz> <a_nnz>) -- the arena bytes one
# solver of these dimensions can need, whatever its sparsity pattern. A sum over
# every allocation OSQP 0.6.2 makes at setup and at a polished solve (polishing
# factors a reduced system no larger than the setup one), each rounded to the
# arena's block, with no memory reused -- so first fit cannot fail, since its
# high-water mark never exceeds what was requested -- and with:
#   kt = p_nnz + n + a_nnz + m        the KKT matrix's nonzeros (exact)
#   lz = (n+m)(n+m-1)/2               the LDL factor's nonzeros, taken as dense
#   sl = 2 kt + 2 kt / 5 + 7 (n+m)    AMD's workspace, in integers
# Struct sizes are a 64-bit host's, which a 32-bit board's do not exceed.
function(_nros_osqp_arena_bound out n m pz az)
    math(EXPR _N "${n} + ${m}")
    math(EXPR _kt "${pz} + ${n} + ${az} + ${m}")
    math(EXPR _lz "${_N} * (${_N} - 1) / 2")
    math(EXPR _sl "2 * ${_kt} + (2 * ${_kt}) / 5 + 7 * ${_N}")
    if(CMAKE_SIZEOF_VOID_P)
        math(EXPR _hdr "2 * ${CMAKE_SIZEOF_VOID_P}")
    else()
        set(_hdr 16)
    endif()
    if(_hdr LESS 8)
        set(_align 8)
    else()
        set(_align ${_hdr})
    endif()
    # 140 allocations: 96 at setup, 44 at a polished solve.
    math(EXPR _b "2076 + 132 * ${n} + 168 * ${m} + 234 * ${_N} + 16 * ${pz} + 28 * ${az} + 96 * ${_kt} + 24 * ${_lz} + 8 * ${_sl} + 140 * (${_hdr} + ${_align} - 1) + ${_align}")
    set(${out} ${_b} PARENT_SCOPE)
endfunction()

# _nros_osqp_arena_size(<ok>) -- NROS_OSQP_ARENA_SIZE and NROS_OSQP_ARENA_BOUND_SIZE
# for the board configuration, from the dimensions the image states and an
# optional NROS_OSQP_ARENA_BYTES; <ok> is FALSE after a refusal.
function(_nros_osqp_arena_size ok)
    set(${ok} FALSE PARENT_SCOPE)
    set(_bound 0)
    set(_have_dims FALSE)
    if(DEFINED NROS_OSQP_N OR DEFINED NROS_OSQP_M OR DEFINED NROS_OSQP_P_NNZ OR DEFINED NROS_OSQP_A_NNZ)
        foreach(_v NROS_OSQP_N NROS_OSQP_M NROS_OSQP_P_NNZ NROS_OSQP_A_NNZ)
            if(NOT DEFINED ${_v} OR "${${_v}}" STREQUAL "")
                _nros_osqp_refuse("the image states some of OSQP's problem dimensions but not ${_v}. State all four (NROS_OSQP_N, NROS_OSQP_M, NROS_OSQP_P_NNZ, NROS_OSQP_A_NNZ), one entry per solver")
                return()
            endif()
            foreach(_x IN LISTS ${_v})
                if(NOT _x MATCHES "^[0-9]+$")
                    _nros_osqp_refuse("${_v} holds `${_x}`, which is not a count")
                    return()
                endif()
            endforeach()
        endforeach()
        list(LENGTH NROS_OSQP_N _k)
        foreach(_v NROS_OSQP_M NROS_OSQP_P_NNZ NROS_OSQP_A_NNZ)
            list(LENGTH ${_v} _k2)
            if(NOT _k2 EQUAL _k)
                _nros_osqp_refuse("NROS_OSQP_N has ${_k} entries but ${_v} has ${_k2}: each lists one entry per solver")
                return()
            endif()
        endforeach()
        math(EXPR _last "${_k} - 1")
        foreach(_i RANGE ${_last})
            list(GET NROS_OSQP_N ${_i} _n)
            list(GET NROS_OSQP_M ${_i} _m)
            list(GET NROS_OSQP_P_NNZ ${_i} _pz)
            list(GET NROS_OSQP_A_NNZ ${_i} _az)
            _nros_osqp_arena_bound(_one ${_n} ${_m} ${_pz} ${_az})
            math(EXPR _bound "${_bound} + ${_one}")
        endforeach()
        set(_have_dims TRUE)
    endif()
    if(DEFINED NROS_OSQP_ARENA_BYTES AND NOT "${NROS_OSQP_ARENA_BYTES}" STREQUAL "")
        if(NOT NROS_OSQP_ARENA_BYTES MATCHES "^[0-9]+$" OR NROS_OSQP_ARENA_BYTES LESS 64)
            _nros_osqp_refuse("NROS_OSQP_ARENA_BYTES is `${NROS_OSQP_ARENA_BYTES}`; it is a byte count, at least 64")
            return()
        endif()
        set(_size ${NROS_OSQP_ARENA_BYTES})
        if(_have_dims AND _size LESS _bound)
            message(STATUS "nano-ros: OSQP's arena is ${_size} bytes (NROS_OSQP_ARENA_BYTES), below the ${_bound} bytes that hold for any problem of the stated dimensions. A measured size holds only for the sparsity pattern it was measured on; if the problem's pattern changes, measure again or leave NROS_OSQP_ARENA_BYTES unset")
        else()
            message(STATUS "nano-ros: OSQP's arena is ${_size} bytes (NROS_OSQP_ARENA_BYTES)")
        endif()
    elseif(_have_dims)
        set(_size ${_bound})
        message(STATUS "nano-ros: OSQP's arena is ${_size} bytes, sized for any problem of the stated dimensions (NROS_OSQP_ARENA_BYTES overrides it with a measured size)")
    else()
        _nros_osqp_refuse("a board image takes OSQP's memory from a fixed arena, sized at build time, and this image states no size for it. State the problem: NROS_OSQP_N (variables), NROS_OSQP_M (constraints), NROS_OSQP_P_NNZ (nonzeros of P's upper triangle) and NROS_OSQP_A_NNZ (nonzeros of A), one entry per solver -- or NROS_OSQP_ARENA_BYTES, a size measured on a host build of the board configuration")
        return()
    endif()
    set(NROS_OSQP_ARENA_SIZE ${_size} PARENT_SCOPE)
    set(NROS_OSQP_ARENA_BOUND_SIZE ${_bound} PARENT_SCOPE)
    set(${ok} TRUE PARENT_SCOPE)
endfunction()

# _nros_osqp_build(<osqp-dir> <qdldl-dir> <board>) -- the static libraries, with the
# configured headers staged under the build tree.
function(_nros_osqp_build _src _qsrc _board)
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
    set(_qint "long long")
    set(_qint_max "LLONG_MAX")
    if(_board)
        set(IS_LINUX OFF)
        set(IS_MAC OFF)
        set(PRINTING OFF)
        set(CTRLC OFF)
        set(DLONG OFF)
        set(ENABLE_MKL_PARDISO OFF)
        set(OSQP_CUSTOM_MEMORY "nros_osqp_memory.h")
        set(_qint "int")
        set(_qint_max "INT_MAX")
    endif()
    configure_file("${_src}/configure/osqp_configure.h.in" "${_inc}/osqp/osqp_configure.h" @ONLY NEWLINE_STYLE LF)
    set(QDLDL_INT_TYPE "${_qint}")
    set(QDLDL_INT_TYPE_MAX "${_qint_max}")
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
    set_target_properties(nros-qdldl PROPERTIES C_STANDARD 99)

    set(_srcs
        "${_src}/src/auxil.c" "${_src}/src/error.c" "${_src}/src/lin_alg.c"
        "${_src}/src/osqp.c" "${_src}/src/proj.c" "${_src}/src/scaling.c"
        "${_src}/src/util.c" "${_src}/src/kkt.c" "${_src}/src/cs.c"
        "${_src}/src/polish.c" "${_src}/src/lin_sys.c"
        "${_ld}/qdldl/qdldl_interface.c"
        "${_amd}/amd_1.c" "${_amd}/amd_2.c" "${_amd}/amd_aat.c" "${_amd}/amd_control.c"
        "${_amd}/amd_defaults.c" "${_amd}/amd_info.c" "${_amd}/amd_order.c"
        "${_amd}/amd_post_tree.c" "${_amd}/amd_postorder.c" "${_amd}/amd_preprocess.c"
        "${_amd}/amd_valid.c" "${_amd}/SuiteSparse_config.c")
    set(_nros_osqp_dir "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../packages/api/nros-osqp")
    if(_board)
        list(APPEND _srcs "${_nros_osqp_dir}/src/nros_osqp_arena.c"
            "${_nros_osqp_dir}/src/nros_osqp_txn.c")
    else()
        list(APPEND _srcs "${_src}/src/ctrlc.c" "${_src}/lin_sys/lib_handler.c"
            "${_ld}/pardiso/pardiso_interface.c" "${_ld}/pardiso/pardiso_loader.c")
    endif()
    add_library(nros-osqp STATIC ${_srcs})
    # The staged directory first, so the configured osqp_configure.h is the one
    # found, then upstream's private headers (kkt.h, lin_sys, AMD, Pardiso).
    target_include_directories(nros-osqp SYSTEM PUBLIC "${_inc}/osqp")
    target_include_directories(nros-osqp PRIVATE
        "${_src}/include" "${_src}/lin_sys" "${_ld}/qdldl" "${_ld}/qdldl/amd/include"
        "${_ld}/pardiso")
    target_link_libraries(nros-osqp PUBLIC nros-qdldl)
    if(_board)
        # osqp_configure.h includes nros_osqp_memory.h, so every consumer needs it.
        target_include_directories(nros-osqp SYSTEM PUBLIC "${_nros_osqp_dir}/include")
        set_source_files_properties("${_src}/src/util.c" PROPERTIES
            COMPILE_OPTIONS "-include;${_nros_osqp_dir}/src/nros_osqp_clock.h")
        # OSQP 0.6.2 dereferences the NULL a failed allocation returns, so its
        # two allocating entry points run inside an arena transaction:
        # nros_osqp_txn.c defines osqp_setup / osqp_solve over these.
        set_source_files_properties("${_src}/src/osqp.c" PROPERTIES COMPILE_DEFINITIONS
            "osqp_setup=nros_osqp_upstream_setup;osqp_solve=nros_osqp_upstream_solve")
        target_include_directories(nros-osqp PRIVATE "${_nros_osqp_dir}/src")
        set_source_files_properties("${_nros_osqp_dir}/src/nros_osqp_arena.c" PROPERTIES
            COMPILE_DEFINITIONS
            "NROS_OSQP_ARENA_BYTES=${NROS_OSQP_ARENA_SIZE};NROS_OSQP_ARENA_BOUND=${NROS_OSQP_ARENA_BOUND_SIZE}")
        # The arena logs through nano-ros's C logging, and the clock is the
        # platform's: both come from the image's runtime.
        include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../NanoRosRuntimeUmbrella.cmake")
        nros_link_runtime_umbrella(nros-osqp PRIVATE)
        if(UNIX)
            target_link_libraries(nros-osqp PUBLIC m)
        endif()
    elseif(UNIX)
        # Upstream's own link line: libm, and libdl for the Pardiso loader.
        target_link_libraries(nros-osqp PUBLIC m ${CMAKE_DL_LIBS})
    endif()
    if(_board AND NOT UNIX)
        set_target_properties(nros-osqp nros-qdldl PROPERTIES POSITION_INDEPENDENT_CODE OFF)
    else()
        set_target_properties(nros-osqp nros-qdldl PROPERTIES POSITION_INDEPENDENT_CODE ON)
    endif()
    set_target_properties(nros-osqp PROPERTIES C_STANDARD 99)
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
    set(_nosqp_board OFF)
    if(_nosqp_family MATCHES "^(freertos|threadx|nuttx|zephyr|baremetal|px4)$")
        set(_nosqp_board ON)
        if(DEFINED NROS_OSQP_BOARD_CONFIGURATION AND NOT NROS_OSQP_BOARD_CONFIGURATION)
            set(osqp_FOUND FALSE)
            _nros_osqp_refuse("NROS_OSQP_BOARD_CONFIGURATION is OFF, but an RTOS or bare-metal image always takes the board configuration: the hosted one allocates from the heap at setup and at every polished solve")
            return()
        endif()
    elseif(NROS_OSQP_BOARD_CONFIGURATION)
        # A hosted build of the board configuration, to measure an arena.
        set(_nosqp_board ON)
    endif()
    if(_nosqp_board AND NOT TARGET NanoRos::NanoRosCpp AND NOT TARGET NanoRos::NanoRos)
        set(osqp_FOUND FALSE)
        _nros_osqp_refuse("the board configuration's arena logs through nano-ros's runtime and reads its platform clock, and no nano-ros runtime target (NanoRos::NanoRosCpp or NanoRos::NanoRos) is defined when find_package(osqp) runs. Bring nano-ros into the build first")
        return()
    endif()
    if(_nosqp_board)
        _nros_osqp_arena_size(_nosqp_ok)
        if(NOT _nosqp_ok)
            set(osqp_FOUND FALSE)
            return()
        endif()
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
    _nros_osqp_build("${_nosqp_dir}" "${_nosqp_qdir}" ${_nosqp_board})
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
