# cmake/platform/nano-ros-freertos.cmake
#
# Phase 138.2 / 144.5 — FreeRTOS platform module. Single source of
# truth for FreeRTOS platform-shim wiring under the Phase 137
# `add_subdirectory(<nano-ros-root>)` consumption shape.
#
# What this module composes:
#
#   * Re-exports the layer-2 helper functions
#     (`nros_freertos_validate`, `nros_freertos_build_kernel`,
#     `nros_freertos_build_lwip`, `nros_freertos_build_netif`,
#     `nros_freertos_compose_platform`) — the implementation lives
#     under `packages/api/nros-c/cmake/nros-freertos.cmake` and stays
#     the single source of truth.
#
#   * Pulls in the per-board overlay (`cmake/board/nano-ros-board-${NROS_BOARD}.cmake`)
#     EAGERLY — board overlays for FreeRTOS need to declare
#     `freertos_kernel`, `lwip`, and any netif targets BEFORE
#     `add_subdirectory(packages/platform/nros-platform-freertos)` runs, and
#     the per-board overlay is also responsible for composing
#     `freertos_platform` (the INTERFACE umbrella the apps link).
#
#   * Builds the native-C platform shim
#     `packages/platform/nros-platform-freertos/` once the kernel + lwIP
#     targets exist. The shim implements the canonical
#     `nros_platform_*` ABI for FreeRTOS and is what
#     `NanoRos::Platform` resolves to.
#
#     without an install step (Phase 140 removed the legacy install path).
#
#   * Defines `nros_platform_link_app(target)` — adds the board
#     overlay's startup sources / include dirs / linker script to
#     the app target, then links `freertos_platform` (which carries
#     kernel + lwip + netif + nros_platform_freertos shim).
#
# Contract (Phase 138 §A):
#   NanoRos::Platform                  — INTERFACE alias for the shim
#   nros_platform_freertos_iface       — concrete INTERFACE behind it
#   nros_platform_link_app(<target>)   — per-app fixup
#   NROS_PLATFORM_LINK_FEATURES        — default link feature set

if(DEFINED _NROS_PLATFORM_FREERTOS_INCLUDED)
    return()
endif()
set(_NROS_PLATFORM_FREERTOS_INCLUDED TRUE)

set(NROS_PLATFORM_LINK_FEATURES tcp udp_unicast udp_multicast
    CACHE STRING "Default link features for the FreeRTOS platform")

# ---------------------------------------------------------------------------
# Layer-2 helpers (kernel / lwip / netif / compose). Implementation
# lives under packages/api/nros-c/cmake/; re-include here so
# per-board overlays + per-example CMakeLists.txt see the same
# function names regardless of consumption shape.
# ---------------------------------------------------------------------------
include("${CMAKE_CURRENT_LIST_DIR}/../../packages/api/nros-c/cmake/nros-freertos.cmake")

# ---------------------------------------------------------------------------
# User-facing nano-ros helpers (config + link).
# ---------------------------------------------------------------------------
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLink.cmake")

# ---------------------------------------------------------------------------
# Codegen — provide `nros_generate_interfaces()` / `nros_find_interfaces()`.
# The root CMakeLists.txt only includes the codegen module on the POSIX
# branch (it builds the codegen Rust tool via Corrosion in that branch).
# For cross-compile branches (FreeRTOS, etc.) the codegen Rust tool can't
# be built with the cross toolchain — consumers must point
# `_NANO_ROS_CODEGEN_TOOL` at an already-built host binary. The
# canonical way is to invoke a host-side configure first
# (`cmake -B build-host -S <nano-ros> -DNROS_PLATFORM=posix`
# + `cmake --build build-host --target nros-codegen`) and pass
# `-D_NANO_ROS_CODEGEN_TOOL=<repo>/build-host/.../nros-codegen` to the
# cross build. The module's own `find_program(nros-codegen)` walks
# PATH + the cmake prefix path when nothing is pre-set.
# ---------------------------------------------------------------------------
# Phase 195 audit (a) — was including the retired
# `packages/codegen/.../nros-codegen-c` submodule copy (a source-tree
# walk-up into the submodule Phase 195.D deletes). Switched to the canonical
# in-tree module (Phase 137.2 — identical `nros_generate_interfaces()` /
# `nros_find_interfaces()` surface, used by the POSIX branch + examples).
# `nros_bootstrap_codegen()` still resolves the host codegen binary.
set(_NANO_ROS_PREFIX "${CMAKE_CURRENT_LIST_DIR}/../.." CACHE INTERNAL "")
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosBootstrapCodegen.cmake")
nros_bootstrap_codegen()
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosGenerateInterfaces.cmake")

# ---------------------------------------------------------------------------
# Per-board overlay — required UNLESS an integration shell already supplied
# the platform.
#
# Bare FreeRTOS ships a kernel and nothing else, so a board normally has to
# supply the linker script, startup file, FreeRTOSConfig.h, lwIP config and
# netif driver, and compose `freertos_platform` from them. That is what the
# `cmake/board/nano-ros-board-<board>.cmake` overlays do.
#
# RFC-0062 — but a HOST ECOSYSTEM that owns its own build (a vendor SDK build
# such as S32DS/RTD, PlatformIO) has already produced every one of those
# artefacts. Its integration shell binds them to the target names this module
# expects, and consequently needs no NROS_BOARD at all. (`integrations/`
# holds those shells; the ESP-IDF one was retired in phase-468 W2.)
# In that case there is no board to name and no overlay to include, and
# demanding one would force a per-board file into this tree for a board
# nano-ros never builds.
#
# Board-less mode is entered when the shell created `freertos_platform` (the
# INTERFACE umbrella apps link) BEFORE `add_subdirectory(<nano-ros>)` reached
# this module. Targets created in the caller's scope are visible here, so a
# shell can either build them or declare them IMPORTED against artefacts its
# own build system produced.
#
# Nothing else in this file needs to change: every later use of the overlay's
# outputs is already guarded on `if(DEFINED ...)` (FREERTOS_STARTUP_SOURCE /
# _INCLUDES), `if(TARGET ...)` (freertos_platform) or `if(COMMAND ...)`
# (nros_board_link_app), and the Phase 186 Cyclone block already falls back
# for FREERTOS_DIR / LWIP_DIR.
# ---------------------------------------------------------------------------
set(_nros_freertos_boardless FALSE)
if(NOT DEFINED NROS_BOARD)
    if(TARGET freertos_platform)
        set(_nros_freertos_boardless TRUE)
        message(STATUS
            "nano-ros-freertos: board-less mode — an integration shell "
            "already composed `freertos_platform`; skipping the per-board "
            "overlay.")
    else()
        message(FATAL_ERROR
            "nano-ros-freertos: NROS_BOARD is required for the FreeRTOS "
            "platform (e.g. -DNROS_BOARD=mps2-an385-freertos). Boards "
            "supply the linker script, startup file, FreeRTOSConfig.h, "
            "lwIP config, and netif driver.\n"
            "If you are instead integrating nano-ros into a host build that "
            "already provides those (ESP-IDF, a vendor SDK such as S32DS, "
            "PlatformIO), create the `freertos_platform` INTERFACE target — "
            "plus `freertos_kernel` and `lwip` — BEFORE "
            "add_subdirectory(<nano-ros>), and this module runs board-less. "
            "See docs/design/0064-board-support-organization.md.")
    endif()
endif()

if(NOT _nros_freertos_boardless)
    include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosBoardModule.cmake")
    nros_board_module_path(_nros_freertos_board_module nano-ros-freertos)
    include("${_nros_freertos_board_module}")
endif()

# ---------------------------------------------------------------------------
# Phase 186 — CycloneDDS self-provision flags (FreeRTOS + lwIP).
#
# When the Cyclone backend self-provisions Cyclone from source (no prebuilt
# install on CMAKE_PREFIX_PATH — see nros_provide_cyclonedds()), the Cyclone
# add_subdirectory needs the same WITH_*/feature knobs + ddsrt FreeRTOS/lwIP
# include paths the retired scripts/cyclonedds/cross-build-ddsc.sh used to pass.
# Stage them here, after the board overlay resolved FREERTOS_DIR / LWIP_DIR /
# FREERTOS_CONFIG_DIR, and before the cyclonedds branch's add_subdirectory.
# Guarded on the cyclonedds RMW; inert for other RMWs and for the prebuilt path
# (find_package wins → the WITH_* cache vars go unused).
# ---------------------------------------------------------------------------
#
# phase-370 W2 — this block is for boards whose network stack is lwIP, which is
# every FreeRTOS board except the POSIX simulator. There the host kernel owns
# the stack, so ddsrt must build its POSIX port exactly as the `posix` platform
# branch does: `WITH_FREERTOS`/`WITH_LWIP` would select a ddsrt whose sockets
# are lwIP's, against a build that has no lwIP to link. The overlay states which
# it is; the default is TRUE so every pre-existing board and the board-less
# ESP-IDF shell keep the behaviour they had.
if(NOT DEFINED NROS_FREERTOS_BOARD_HAS_LWIP)
    set(NROS_FREERTOS_BOARD_HAS_LWIP TRUE)
endif()

if(NROS_RMW STREQUAL "cyclonedds" AND NROS_FREERTOS_BOARD_HAS_LWIP
        AND NOT DEFINED NROS_CYCLONE_FREERTOS_FLAGS_STAGED)
    set(NROS_CYCLONE_FREERTOS_FLAGS_STAGED TRUE)
    foreach(_off BUILD_SHARED_LIBS BUILD_IDLC BUILD_TESTING BUILD_IDLC_TESTING
                 BUILD_EXAMPLES BUILD_DDSPERF BUILD_DOCS ENABLE_SECURITY ENABLE_SSL
                 ENABLE_SHM ENABLE_IPV6 DDSRT_HAVE_RUSAGE)
        set(${_off} OFF CACHE BOOL "Cyclone cross trim (Phase 186)" FORCE)
    endforeach()
    set(WITH_FREERTOS ON CACHE BOOL "Cyclone ddsrt FreeRTOS port (Phase 186)" FORCE)
    set(WITH_LWIP ON CACHE BOOL "Cyclone lwIP transport (Phase 186)" FORCE)
    set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
    # phase-484 W2c — the trees through `nros locate` (RFC-0103 D4), the
    # checkout's copy only when no CLI answers.
    include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")
    nros_locate_var(FREERTOS_DIR)
    nros_locate_var(LWIP_DIR)
    if(NOT FREERTOS_DIR)
        set(FREERTOS_DIR "${CMAKE_CURRENT_LIST_DIR}/../../third-party/freertos/kernel")
    endif()
    if(NOT LWIP_DIR)
        set(LWIP_DIR "${CMAKE_CURRENT_LIST_DIR}/../../third-party/freertos/lwip")
    endif()
    # phase-484 W2b — the BOARD's port, never a literal. This read
    # `portable/GCC/ARM_CM3` for every FreeRTOS board, so the Cortex-R52
    # s32z270 Cyclone image compiled ddsrt against the Cortex-M3
    # `portmacro.h` — one board's answer for all, the class W2b removes.
    if(NOT FREERTOS_PORT)
        message(FATAL_ERROR
            "nano-ros: the FreeRTOS Cyclone build needs FREERTOS_PORT — the board "
            "module sets it (cmake/board/nano-ros-board-<board>.cmake).")
    endif()
    # phase-349 W3 — the port's DIRECTORY: FREERTOS_PORT is upstream's enum,
    # which is not a path. As the kernel builder resolved it, else through the
    # same resolver (a host that built the kernel itself).
    if(NROS_FREERTOS_PORT_DIR)
        set(_cyc_port_dir "${NROS_FREERTOS_PORT_DIR}")
    else()
        nros_freertos_port_dir(_cyc_port_dir PORT "${FREERTOS_PORT}")
    endif()
    nros_freertos_family_config_dir(_cyc_family_config_dir)
    set(_cyc_freertos_inc
        "-I${FREERTOS_CONFIG_DIR}"
        "-I${FREERTOS_CONFIG_DIR}/arch"
        "-I${_cyc_family_config_dir}"
        "-I${FREERTOS_DIR}/include"
        "-I${_cyc_port_dir}"
        "-I${LWIP_DIR}/src/include"
        "-I${LWIP_DIR}/contrib/ports/freertos/include")
    string(JOIN " " _cyc_freertos_inc_str ${_cyc_freertos_inc})
    # phase-484 W2c — REPLACE what an earlier configure staged rather than
    # append again. `CACHE … FORCE` on `${CMAKE_C_FLAGS} …` grew the flags by one
    # copy per reconfigure, and kept a stale port include alive after the board
    # changed (measured: ARM_CM3 and ARM_CRx_No_GIC both on the s32z270 line).
    set(_cyc_staged "${_cyc_freertos_inc_str} -D__int64_t_defined=1")
    set(_cyc_base "${CMAKE_C_FLAGS}")
    if(DEFINED CACHE{_NROS_CYC_FREERTOS_STAGED})
        string(REPLACE " ${_NROS_CYC_FREERTOS_STAGED}" "" _cyc_base "${_cyc_base}")
    endif()
    set(CMAKE_C_FLAGS "${_cyc_base} ${_cyc_staged}" CACHE STRING "" FORCE)
    set(_NROS_CYC_FREERTOS_STAGED "${_cyc_staged}" CACHE INTERNAL
        "what nano-ros-freertos.cmake last appended to CMAKE_C_FLAGS")
endif()

# ---------------------------------------------------------------------------
# Issue 1624 — the heap DEFAULT is per RMW, and this is where the RMW is known.
#
# On this (cmake) road the kernel is `freertos_kernel`, which never runs the
# board build.rs, so `FreeRTOSConfig.h`'s default is the whole answer whatever
# the RMW. A Cyclone / XRCE image takes the MEASURED DDS derivation
# (`NROS_FREERTOS_DDS_HEAP_KB`, held to `default_dds_heap_bytes` by a unit test
# in nros-board-common); a zenoh image takes `NROS_FREERTOS_ZENOH_HEAP_KB`, the
# cargo road's `default_heap_bytes` at the carrier's app stack, held to it the
# same way (issue 2623: the 3 MiB fallback it replaced was 2.5 MiB of RAM no
# image used). A selector rather than a number, so the number has one home:
# the header.
# On `freertos_config`, because every TU that reads `configTOTAL_HEAP_SIZE`
# must agree on it (issue 1197). An explicit `NROS_MEMORY_HEAP_BYTES` still wins over both.
# ---------------------------------------------------------------------------
string(TOLOWER "${NROS_RMW}" _nros_freertos_rmw)
# Keyed on `freertos_config`, the target that carries FreeRTOSConfig.h to every
# kernel TU: nano-ros's boards create it (phase-349 W3), and so does a host that
# builds FreeRTOS with upstream's CMake. A host that compiles the kernel itself
# with no such target (the S32DS shell) owns its heap size, and this has nowhere
# to say it.
if(TARGET freertos_config AND _nros_freertos_rmw MATCHES "^(cyclonedds|xrce)$")
    nros_freertos_config_define(NROS_FREERTOS_HEAP_DEFAULT_DDS=1)
elseif(TARGET freertos_config AND _nros_freertos_rmw STREQUAL "zenoh")
    nros_freertos_config_define(NROS_FREERTOS_HEAP_DEFAULT_ZENOH=1)
endif()

# Issue 2507 -- NROS_FREERTOS_TASK_STACK_GUARD=0 builds the kernel without the
# board's task stack guard (on MPS2-AN385, an MPU region over each task
# stack's lowest 256 bytes, moved on every switch). Unset or 1 keeps the
# board's default, which is on. A `-D` wins; otherwise the environment, then
# the image's `[image.<id>.knobs]` (`nros_image_env_value`), so the image's
# value reaches the kernel this road compiles. On `freertos_config`, so the
# kernel and the board's C agree (the cargo road's reader is
# nros-board-freertos/build.rs).
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosImageEnv.cmake")
if(DEFINED NROS_FREERTOS_TASK_STACK_GUARD AND NOT "${NROS_FREERTOS_TASK_STACK_GUARD}" STREQUAL "")
    set(_nros_task_stack_guard "${NROS_FREERTOS_TASK_STACK_GUARD}")
else()
    nros_image_env_value(_nros_task_stack_guard NROS_FREERTOS_TASK_STACK_GUARD)
endif()
if(NOT "${_nros_task_stack_guard}" STREQUAL "")
    if(NOT _nros_task_stack_guard MATCHES "^[01]$")
        message(FATAL_ERROR
            "nano-ros: NROS_FREERTOS_TASK_STACK_GUARD='${_nros_task_stack_guard}': "
            "expected 0 (no task stack guard) or 1 (the board's default)")
    endif()
    if(_nros_task_stack_guard EQUAL 0 AND TARGET freertos_config)
        nros_freertos_config_define(NROS_BOARD_TASK_STACK_GUARD=0)
    endif()
endif()

# The image's explicit heap (`[image.<id>.knobs.memory] heap_bytes`,
# `NROS_MEMORY_HEAP_BYTES`, in bytes) as the KiB `FreeRTOSConfig.h` takes
# (`NROS_FREERTOS_HEAP_KB`). The cargo road converts in
# nros-board-freertos/build.rs (`kib_of_heap_bytes`); this road had no
# carrier, so the row reached nros-image-env.toml and stopped there and the
# kernel kept the board's default heap. Same precedence as the stack guard
# above: a `-D` wins, then the environment, then the image row. A size that is
# not whole KiB is refused, as the cargo road refuses it: the header cannot
# hold it, and rounding would build a heap nobody stated. It wins over the
# per-RMW default selector above and is never adjusted (FreeRTOSConfig.h).
# On `freertos_config`, so every TU agrees on `configTOTAL_HEAP_SIZE`
# (issue 1197).
# GitHub #7028.
if(DEFINED NROS_MEMORY_HEAP_BYTES AND NOT "${NROS_MEMORY_HEAP_BYTES}" STREQUAL "")
    set(_nros_heap_bytes "${NROS_MEMORY_HEAP_BYTES}")
else()
    nros_image_env_value(_nros_heap_bytes NROS_MEMORY_HEAP_BYTES)
endif()
string(STRIP "${_nros_heap_bytes}" _nros_heap_bytes)
if(NOT "${_nros_heap_bytes}" STREQUAL "")
    if(NOT _nros_heap_bytes MATCHES "^[0-9]+$")
        message(FATAL_ERROR
            "nano-ros: NROS_MEMORY_HEAP_BYTES='${_nros_heap_bytes}': expected a byte count "
            "([image.<id>.knobs.memory] heap_bytes)")
    endif()
    math(EXPR _nros_heap_rem "${_nros_heap_bytes} % 1024")
    if(NOT _nros_heap_rem EQUAL 0)
        math(EXPR _nros_heap_below "${_nros_heap_bytes} - ${_nros_heap_rem}")
        math(EXPR _nros_heap_above "${_nros_heap_below} + 1024")
        message(FATAL_ERROR
            "nano-ros: NROS_MEMORY_HEAP_BYTES=${_nros_heap_bytes} is not a whole number of KiB: "
            "the FreeRTOS heap is configured in KiB, so state a multiple of 1024 (the nearest "
            "are ${_nros_heap_below} or ${_nros_heap_above})")
    endif()
    if(TARGET freertos_config)
        math(EXPR _nros_heap_kb "${_nros_heap_bytes} / 1024")
        nros_freertos_config_define("NROS_FREERTOS_HEAP_KB=${_nros_heap_kb}")
    endif()
endif()

# ---------------------------------------------------------------------------
# Native-C platform shim (`packages/platform/nros-platform-freertos`). The
# board overlay must have declared `freertos_kernel` + `lwip` (the shim
# CMakeLists picks them up via FREERTOS_KERNEL_TARGET / FREERTOS_LWIP_TARGET
# cache vars). Disable the shim's own install rules — the top-level
# `cmake --install` flow is owned by the umbrella project, not by the
# shim sub-build.
# ---------------------------------------------------------------------------
set(FREERTOS_KERNEL_TARGET freertos_kernel CACHE STRING "" FORCE)
if(NROS_FREERTOS_BOARD_HAS_LWIP)
    set(FREERTOS_LWIP_TARGET   lwip        CACHE STRING "" FORCE)
endif()
set(NROS_PLATFORM_FREERTOS_INSTALL OFF CACHE BOOL
    "Skip nros-platform-freertos install rules (umbrella owns install)" FORCE)
add_subdirectory(
    "${CMAKE_CURRENT_LIST_DIR}/../../packages/platform/nros-platform-freertos"
    nros_platform_freertos)

# #6046 -- the board's `[board.c]` include dirs and defines reach every C
# compile that reads the kernel's headers: through the `freertos_config`
# interface the kernel and everything linking it carry, or the kernel target
# itself when a board's own kernel build declares no `freertos_config`.
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosBoardFacts.cmake")
if(TARGET freertos_config)
    nros_board_c_flags_deferred(freertos_config INTERFACE)
elseif(TARGET ${FREERTOS_KERNEL_TARGET})
    get_target_property(_nros_kernel_type ${FREERTOS_KERNEL_TARGET} TYPE)
    get_target_property(_nros_kernel_imported ${FREERTOS_KERNEL_TARGET} IMPORTED)
    if(_nros_kernel_type STREQUAL "INTERFACE_LIBRARY" OR _nros_kernel_imported)
        nros_board_c_flags_deferred(${FREERTOS_KERNEL_TARGET} INTERFACE)
    else()
        nros_board_c_flags_deferred(${FREERTOS_KERNEL_TARGET} PUBLIC)
    endif()
endif()

# Issue 3034 -- the kernel states its static object sizes, for the link-time
# check zenoh-pico's TUs reference. Every cmake FreeRTOS road (the boards, a
# host project's own kernel, S32DS's IDE-built one) passes through here.
nros_freertos_kernel_layout(${FREERTOS_KERNEL_TARGET} nros_platform_freertos)

# ---------------------------------------------------------------------------
# NanoRos::Platform alias. `freertos_platform` is the INTERFACE
# umbrella the board overlay composed (kernel + lwip + netif). The
# `nros_platform_freertos` shim provides the canonical `nros_platform_*`
# ABI on top; link it INTO the umbrella so any consumer of
# NanoRos::Platform gets both.
# ---------------------------------------------------------------------------
if(TARGET freertos_platform AND TARGET nros_platform_freertos)
    target_link_libraries(freertos_platform INTERFACE nros_platform_freertos)
endif()

# GitHub #7706 -- the kernel's heap (`heap_tlsf.c`) and the platform shim call
# BACK into the runtime archive: the TLSF arena (`nros_freertos_heap_*`) is
# Rust, in `nros-platform`, linked into `libnros_cpp.a`. Nothing stated that
# edge, so cmake put the runtime archive FIRST and the shim and kernel after
# it, and a single-pass ld left the arena undefined. The edge goes on the two
# static archives that make the calls (an edge on an INTERFACE target is not
# one cmake orders by). Guarded, so an image whose app is itself a Rust
# staticlib (it carries the arena) gets no second runtime archive (issue 1467).
#
# The edge names the runtime ARCHIVE, never the umbrella (GitHub #7870). The
# umbrella also carries the RMW backend: a `cmake`-strategy backend
# (cyclonedds) rides it as a whole-archive flag plus an `add_dependencies`
# build-order edge, and CMake propagates an INTERFACE library's utility
# dependencies to every target linking it as STRONG edges. Through the shim,
# the backend archive, `ddsc` and every type-support library link the umbrella,
# so each gained a strong edge to `nros_rmw_cyclonedds` -- the backend one to
# itself -- and the configure stopped on a cycle. `nros_runtime_archive` is an
# INTERFACE target holding only the archive the umbrella links (the C++ one
# when the C++ umbrella is real, else the C one); a workspace with Rust nodes
# re-points it with the umbrella (NanoRosRuntimeCrate.cmake).
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosRuntimeUmbrella.cmake")
if(NOT TARGET nros_runtime_archive)
    add_library(nros_runtime_archive INTERFACE)
    set(_nros_rt_archive "")
    if(TARGET nros-cpp-headers AND TARGET nros_cpp-static)
        set(_nros_rt_archive nros_cpp-static)
    elseif(TARGET nros_c-static)
        set(_nros_rt_archive nros_c-static)
    endif()
    if(_nros_rt_archive)
        set_property(TARGET nros_runtime_archive PROPERTY
            INTERFACE_LINK_LIBRARIES ${_nros_rt_archive})
    endif()
endif()
foreach(_nros_heap_caller IN ITEMS nros_platform_freertos ${FREERTOS_KERNEL_TARGET})
    if(NOT TARGET ${_nros_heap_caller})
        continue()
    endif()
    get_target_property(_nros_hc_type ${_nros_heap_caller} TYPE)
    get_target_property(_nros_hc_imported ${_nros_heap_caller} IMPORTED)
    if(_nros_hc_type STREQUAL "STATIC_LIBRARY" AND NOT _nros_hc_imported)
        nros_link_runtime_umbrella(${_nros_heap_caller} INTERFACE
            CANDIDATES nros_runtime_archive)
    endif()
endforeach()
# ...and the forward edge, which was only implied: the runtime archive calls
# the shim (`nros_platform_*`) and the kernel (zenoh-pico's FreeRTOS system
# layer). With both edges stated the three archives are one cycle, and cmake
# repeats the cycle on the link line, so every reference meets its definition.
# Stating only the back edge moved the runtime archive behind the kernel and
# broke the forward references instead.
# The edge is published as a global property as well, because the umbrella's
# archive is not always `nros_cpp-static`: a workspace with Rust nodes swaps in
# `nros_ws_runtime-static` (NanoRosRuntimeCrate.cmake), which applies the same
# list when it takes the archive's place.
if(TARGET nros_platform_freertos)
    set_property(GLOBAL APPEND PROPERTY NROS_RUNTIME_ARCHIVE_PLATFORM_LINKS
        nros_platform_freertos)
    if(TARGET nros_cpp-static)
        set_property(TARGET nros_cpp-static APPEND PROPERTY
            INTERFACE_LINK_LIBRARIES nros_platform_freertos)
    endif()
endif()

add_library(nros_platform_freertos_iface INTERFACE)
if(TARGET freertos_platform)
    target_link_libraries(nros_platform_freertos_iface INTERFACE freertos_platform)
endif()
if(NOT TARGET NanoRos::Platform)
    add_library(NanoRos::Platform ALIAS nros_platform_freertos_iface)
endif()

# ---------------------------------------------------------------------------
# nros_platform_link_app(<target>)
#
# Per-app FreeRTOS fixups. The board overlay populates the
# FREERTOS_STARTUP_SOURCE / FREERTOS_STARTUP_INCLUDES /
# FREERTOS_LINKER_SCRIPT cache vars; we apply them to <target> here.
# Compiling startup.c + net.c IN the app target (rather than baking
# them into a library) keeps APP_IP / APP_MAC + other per-example
# defines reachable from the startup translation unit — matching the
# shape the pre-140 layer-3 `freertos-support.cmake` used.
# ---------------------------------------------------------------------------
function(nros_platform_link_app target)
    if(NOT TARGET ${target})
        message(FATAL_ERROR
            "nros_platform_link_app: '${target}' is not a CMake target.")
    endif()

    if(DEFINED FREERTOS_STARTUP_SOURCE)
        target_sources(${target} PRIVATE ${FREERTOS_STARTUP_SOURCE})
    endif()
    if(DEFINED FREERTOS_STARTUP_INCLUDES)
        target_include_directories(${target} PRIVATE ${FREERTOS_STARTUP_INCLUDES})
    endif()
    if(TARGET freertos_platform)
        nros_link_app_dependency(${target} freertos_platform)
    endif()

    # Phase 249 P2b — generated STRONG `nros_app_register_backends` for every
    # C/C++ app (manifest-driven), replacing the weak no-op fallback FreeRTOS
    # C/C++ relied on via `.init_array` ctors. Idempotent.
    if(COMMAND nano_ros_link_rmw)
        nano_ros_link_rmw(${target})
    endif()

    # Delegate any further board-specific fixup (linker script,
    # `-nostartfiles`, `--specs=nosys.specs`, etc.) to the overlay.
    if(COMMAND nros_board_link_app)
        nros_board_link_app(${target})
    endif()
endfunction()
