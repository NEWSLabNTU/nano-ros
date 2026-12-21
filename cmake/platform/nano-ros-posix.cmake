# cmake/platform/nano-ros-posix.cmake
#
# Phase 138.2 — POSIX platform module. Single source of truth for POSIX
# platform-shim wiring. Replaces the inline `if(NROS_PLATFORM STREQUAL
# "posix")` block previously in the root CMakeLists.txt.
#
# Contract (Phase 138 §A):
#   - Builds nros_platform_posix STATIC (via add_subdirectory)
#   - Exposes NanoRos::Platform ALIAS (→ nros_platform_posix_iface)
#   - Exposes nros_platform_posix_iface INTERFACE target (linked into
#     NanoRos::NanoRos by the root CMakeLists.txt)
#   - Provides nros_platform_link_app(target) — POSIX has nothing extra
#     to do; pthread/dl/m already flow through the umbrella target.
#   - Sets NROS_PLATFORM_LINK_FEATURES — defaults for this platform.
#
# Phase 140 deleted the dual-install shim — this module is consumed
# in-tree only.

if(DEFINED _NROS_PLATFORM_POSIX_INCLUDED)
    return()
endif()
set(_NROS_PLATFORM_POSIX_INCLUDED TRUE)

# Issue 2852 — a Linux CROSS board (`linux-aarch64-musl`) names a board module
# of its own, which says how this road builds for it. The host board names
# none, so OPTIONAL: no module found is the host build, unchanged.
if(NOT "${NROS_BOARD}" STREQUAL "")
    include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosBoardModule.cmake")
    nros_board_module_path(_nros_posix_board_module nano-ros-posix OPTIONAL)
    if(_nros_posix_board_module)
        include("${_nros_posix_board_module}")
    endif()
endif()

include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLink.cmake")

# Build the canonical libnros_platform_posix.a from its standalone
# project. Phase 137 used the same add_subdirectory call inline; Phase
# 138 hoists it into this module so the root CMakeLists.txt no longer
# knows which platform owns the C-port shim.
add_subdirectory(
    "${CMAKE_CURRENT_LIST_DIR}/../../packages/platform/nros-platform-posix"
    nros_platform_posix_build)

set(NROS_PLATFORM_LINK_FEATURES tcp udp_unicast udp_multicast
    CACHE STRING "Default link features for the POSIX platform")

# INTERFACE wrapper — what the root CMakeLists' NanoRos umbrella links.
add_library(nros_platform_posix_iface INTERFACE)
if(TARGET nros_platform_posix)
    target_link_libraries(nros_platform_posix_iface INTERFACE nros_platform_posix)
endif()
# POSIX host-system libs. Matches the legacy install-time NanoRos::NanoRos
# behaviour from NanoRosCTargets.cmake.
if(UNIX)
    target_link_libraries(nros_platform_posix_iface INTERFACE pthread dl m)
endif()

# Canonical platform-shim alias (Phase 138 §A contract).
if(NOT TARGET NanoRos::Platform)
    add_library(NanoRos::Platform ALIAS nros_platform_posix_iface)
endif()

# ---------------------------------------------------------------------------
# Phase 186 — CycloneDDS self-provision flags (native / POSIX).
#
# When the Cyclone backend self-provisions from source (nros_provide_cyclonedds()
# — a bare cmake build, or `-DCMAKE_DISABLE_FIND_PACKAGE_CycloneDDS=ON`), match
# the host flags the retired scripts/cyclonedds/build.sh used: disable the DDS
# Security plugin (needs OpenSSL) and the Iceoryx shared-memory transport. Build
# a STATIC ddsc so it links into the app — then there is no runtime libddsc.so,
# hence no rpath needed and, crucially, no risk of ld.so resolving the app's
# `libddsc.so.0` against a *different* system `/opt/ros` Cyclone (build-flag /
# ABI mismatched, and it pulls iceoryx). The backend whole-archives
# $<TARGET_FILE:CycloneDDS::ddsc>, so a static archive links cleanly — the same
# shape the embedded targets use. Gated on the cyclonedds RMW; inert for the
# find_package path and other RMWs. Phase 186.
# ---------------------------------------------------------------------------
if(NROS_RMW STREQUAL "cyclonedds" AND NOT DEFINED NROS_CYCLONE_POSIX_FLAGS_STAGED)
    set(NROS_CYCLONE_POSIX_FLAGS_STAGED TRUE)
    set(ENABLE_SECURITY OFF CACHE BOOL "Cyclone: no DDS Security (Phase 186)" FORCE)
    set(ENABLE_SSL OFF CACHE BOOL "Cyclone: no TLS (Phase 186)" FORCE)
    set(ENABLE_SHM OFF CACHE BOOL "Cyclone: no Iceoryx SHM (Phase 186)" FORCE)
    set(BUILD_SHARED_LIBS OFF CACHE BOOL "Cyclone: static ddsc for self-provision (Phase 186)" FORCE)
endif()

# Per-app fixup. POSIX has no linker script / startup files, but native
# app targets still need the generated strong RMW registration stub from
# NanoRosLink.cmake. Static archive constructor extraction is not reliable
# enough for the CycloneDDS C/C++ examples.
function(nros_platform_link_app target)
    if(NOT TARGET ${target})
        message(FATAL_ERROR
            "nros_platform_link_app: '${target}' is not a CMake target.")
    endif()

    # phase-287 W6 — make the portable `NROS_APP_MAIN_REGISTER()` shim
    # (app_main.h) expand to the POSIX `int main(argc, argv)` variant on the
    # host. Nothing defined `NROS_HOST_POSIX` before, which is why every native
    # example hardcoded `_POSIX()` — and a copy-out of that source to an
    # embedded board then died at link with an undefined `app_main`.
    target_compile_definitions(${target} PRIVATE NROS_HOST_POSIX)

    # Issue 0091 — GNU ld (binutils 2.38, fresh Ubuntu 22.04) hits an internal BFD
    # merge bug (`_bfd_merged_section_offset`, merge.c:939) linking the large Rust
    # staticlib `libnros_c.a` on the native link. `lld` does not hit it and is a
    # drop-in via the compiler driver. Prefer it for the native executable link
    # when `ld.lld` is on PATH. Opt out with `-DNROS_NATIVE_USE_LLD=OFF`; install
    # lld (`just doctor` recommends it) to enable on an affected host.
    if(NOT DEFINED NROS_NATIVE_USE_LLD)
        find_program(_NROS_LD_LLD NAMES ld.lld lld)
        if(_NROS_LD_LLD)
            set(NROS_NATIVE_USE_LLD ON)
        else()
            set(NROS_NATIVE_USE_LLD OFF)
        endif()
    endif()
    if(NROS_NATIVE_USE_LLD)
        target_link_options(${target} PRIVATE -fuse-ld=lld)
    endif()

    # #7441 -- drop what the image never calls, as every embedded board's link
    # does. Without it a C or C++ host image kept the whole Rust runtime, the
    # default executor backing (`nros_node::executor::backing::EXECUTOR_BACKING`,
    # ~90 KB of `.bss`) included, although it opens its executor over its own
    # storage and can never take that block.
    if(APPLE)
        target_link_options(${target} PRIVATE "LINKER:-dead_strip")
    else()
        target_link_options(${target} PRIVATE "LINKER:--gc-sections")
    endif()

    if(COMMAND nano_ros_link_platform)
        nano_ros_link_platform(${target})
    endif()
    if(COMMAND nano_ros_link_rmw)
        nano_ros_link_rmw(${target})
    endif()
endfunction()
