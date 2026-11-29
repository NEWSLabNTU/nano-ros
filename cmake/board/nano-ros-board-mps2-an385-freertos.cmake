# cmake/board/nano-ros-board-mps2-an385-freertos.cmake
#
# Phase 138.3 / 144.5 — board overlay for QEMU Cortex-M3 MPS2-AN385
# under FreeRTOS. Mirrors the legacy
# `packages/api/nros-c/cmake/freertos-support.cmake` shape, with paths
# pointed at the in-tree source layout rather than the install prefix.
#
# Loaded by `cmake/platform/nano-ros-freertos.cmake` when
# NROS_BOARD=mps2-an385-freertos. The platform module is what
# `add_subdirectory(<nano-ros-root>)` reaches first; this overlay only
# runs once we know we are targeting FreeRTOS-on-MPS2-AN385.
#
# Required cmake variables (env or -D):
#   FREERTOS_DIR   — FreeRTOS-Kernel source root
#   LWIP_DIR       — lwIP source root
#   FREERTOS_PORT  — set by this board (GCC_ARM_CM3, upstream's enum); a
#                    different -D is refused
#
# What this overlay declares:
#
#   freertos_kernel  STATIC  — built from FreeRTOS-Kernel sources +
#                              FreeRTOSConfig.h shipped under
#                              packages/boards/nros-board-mps2-an385-freertos/config/
#   lwip             STATIC  — lwIP core + IPv4 + API + FreeRTOS sys_arch
#   lan9118_lwip     STATIC  — LAN9118 → lwIP netif driver
#   freertos_platform INTERFACE — umbrella target the application links;
#                                 composed via nros_freertos_compose_platform
#                                 (auto-links netifs + lwip + kernel) plus
#                                 the linker script / -nostartfiles /
#                                 --specs=nosys.specs link options.
#
# What this overlay exports (CACHE INTERNAL):
#
#   FREERTOS_STARTUP_SOURCE     — list of .c files to add to the app target.
#                                 phase-337 W5.b: these are the SAME sources
#                                 the cargo lane compiles (family glue +
#                                 board_mps2.c), plus the C-lane-only
#                                 `freertos_c_entry.c`. The per-board
#                                 `startup.c` that used to sit here was a
#                                 727-line shadow copy of them.
#   FREERTOS_STARTUP_INCLUDES   — include dirs the startup files need
#   FREERTOS_LINKER_SCRIPT      — full path to mps2_an385.ld (which INCLUDEs
#                                 the shared nros-freertos-cortex-m.ld)
#
#   nros_board_link_app(<target>) — applied to every app target by
#   nros_platform_link_app() after it has appended the startup sources
#   and freertos_platform. No-op for now — freertos_platform's INTERFACE
#   carries the linker flags via target_link_options.

if(DEFINED _NROS_BOARD_MPS2_AN385_FREERTOS_INCLUDED)
    return()
endif()
set(_NROS_BOARD_MPS2_AN385_FREERTOS_INCLUDED TRUE)

# ---------------------------------------------------------------------------
# Resolve in-tree asset paths. The platform module already include()d
# nros-freertos.cmake (layer-2 helpers); this overlay invokes them.
# ---------------------------------------------------------------------------
set(_NROS_BOARD_ROOT  "${CMAKE_CURRENT_LIST_DIR}/../..")
set(_NROS_BOARD_DIR   "${_NROS_BOARD_ROOT}/packages/boards/nros-board-mps2-an385-freertos")
set(_NROS_BOARD_CONFIG_DIR "${_NROS_BOARD_DIR}/config")

set(_NROS_LAN9118_DIR "${_NROS_BOARD_ROOT}/packages/drivers/net/lan9118-lwip")
set(_NROS_FREERTOS_PLAT_DIR
    "${_NROS_BOARD_ROOT}/packages/platform/nros-platform-freertos")
set(_NROS_FREERTOS_FAMILY_DIR
    "${_NROS_BOARD_ROOT}/packages/boards/nros-board-freertos")
# phase-432 W3.1 — the C glue shared across board FAMILIES, not just across
# boards in one family. `nros_board_rtos_run_components` lives here because
# every RTOS uses the same single-executor entry.
set(_NROS_BOARDS_COMMON_C_DIR
    "${_NROS_BOARD_ROOT}/packages/boards/nros-board-common/c")
set(_NROS_FREERTOS_SHARED_CONFIG_DIR "${_NROS_FREERTOS_FAMILY_DIR}/config")
set(_NROS_FREERTOS_NET_C
    "${_NROS_FREERTOS_PLAT_DIR}/src/net.c")

# phase-337 W5.b — the C/C++ lane compiles THE SAME C the cargo lane does.
# Until W5.b it compiled a per-board `startup.c` whose 727 lines re-implemented
# `freertos_hooks.c` + `network_glue.c` + `board_mps2.c`; the split between the
# lanes is precisely what let that copy drift unnoticed. The only lane-specific
# file is `freertos_c_entry.c`, which is the C equivalent of the Rust lane's
# `run_entry` (it defines `main`, which on the Rust lane is the Rust entry).
#
# `freertos_run_sched_tasks.c` (Phase 274.W3) defines `nros_board_freertos_run_sched_tasks`,
# called by FreertosBoard::run_sched_tasks for embedded C/C++ multi-sched-task entries; the
# unused function is dropped by --gc-sections for single-sched-task apps.
set(_NROS_FREERTOS_SHARED_C
    "${_NROS_FREERTOS_FAMILY_DIR}/c/freertos_hooks.c"
    "${_NROS_FREERTOS_FAMILY_DIR}/c/network_glue.c"
    "${_NROS_FREERTOS_FAMILY_DIR}/c/freertos_task_glue.c"
    "${_NROS_FREERTOS_FAMILY_DIR}/c/freertos_run_sched_tasks.c"
    # phase-432 W3.1 — the C-ABI single-executor runner, beside the sched tasks one.
    # SHARED by every RTOS board (`nros_board_rtos_run_components`), which is
    # why it comes from the common dir rather than the family one. The CMake
    # lane compiles this glue itself (the cargo lane gets it via `build.rs`),
    # so a runner listed in only one lane links in only one.
    "${_NROS_BOARDS_COMMON_C_DIR}/nros_rtos_run_components.c"
    "${_NROS_BOARDS_COMMON_C_DIR}/cxx_static_abi.c"  # issue 1753
    "${_NROS_FREERTOS_FAMILY_DIR}/c/freertos_c_entry.c"
    "${_NROS_BOARD_DIR}/c/board_mps2.c")

# ---------------------------------------------------------------------------
# Validate vendored asset presence (mirrors freertos-support.cmake's
# fail-fast checks).
# ---------------------------------------------------------------------------
if(NOT EXISTS "${_NROS_BOARD_CONFIG_DIR}/FreeRTOSConfig.h")
    message(FATAL_ERROR
        "nano-ros-board-mps2-an385-freertos: FreeRTOSConfig.h not found at "
        "${_NROS_BOARD_CONFIG_DIR}/FreeRTOSConfig.h.")
endif()
if(NOT EXISTS "${_NROS_BOARD_CONFIG_DIR}/mps2_an385.ld")
    message(FATAL_ERROR
        "nano-ros-board-mps2-an385-freertos: linker script not found at "
        "${_NROS_BOARD_CONFIG_DIR}/mps2_an385.ld.")
endif()
foreach(_src IN LISTS _NROS_FREERTOS_SHARED_C)
    if(NOT EXISTS "${_src}")
        message(FATAL_ERROR
            "nano-ros-board-mps2-an385-freertos: startup source not found at "
            "${_src}.")
    endif()
endforeach()
if(NOT EXISTS "${_NROS_FREERTOS_SHARED_CONFIG_DIR}/nros-freertos-cortex-m.ld")
    # phase-337 W5.e.
    message(FATAL_ERROR
        "nano-ros-board-mps2-an385-freertos: shared section layout not found at "
        "${_NROS_FREERTOS_SHARED_CONFIG_DIR}/nros-freertos-cortex-m.ld — "
        "mps2_an385.ld INCLUDEs it. Restore it from the nano-ros source tree.")
endif()
if(NOT EXISTS "${_NROS_FREERTOS_NET_C}")
    message(FATAL_ERROR
        "nano-ros-board-mps2-an385-freertos: net.c not found at "
        "${_NROS_FREERTOS_NET_C}.")
endif()

# FreeRTOSConfig.h sits next to the linker script. The layer-2
# `nros_freertos_validate` checks FREERTOS_CONFIG_DIR — set it
# unconditionally so callers don't need to pass it on the command line.
set(FREERTOS_CONFIG_DIR "${_NROS_BOARD_CONFIG_DIR}" CACHE PATH
    "Directory containing FreeRTOSConfig.h for mps2-an385-freertos" FORCE)

# phase-484 W2 — a board fact, set by the board; one port (Cortex-M3), named
# in upstream FreeRTOS-Kernel's enum (phase-349 W3).
nros_freertos_board_port(nano-ros-board-mps2-an385-freertos "GCC_ARM_CM3")

# ---------------------------------------------------------------------------
# Build kernel + lwIP + netif via the layer-2 helpers.
# ---------------------------------------------------------------------------
nros_freertos_validate(REQUIRE LWIP_DIR FREERTOS_PORT)

if(NOT TARGET freertos_kernel)
    nros_freertos_build_kernel(PORT "${FREERTOS_PORT}")
endif()
# configUSE_TRACE_FACILITY (CycloneDDS's ddsrt_gettid() needs vTaskGetInfo())
# is stated in FreeRTOSConfig.h, never as a compile definition here: it changes
# the layout of every kernel object, and a `-D` on this target never reached the
# cargo-built C that embeds those objects (issue 1657).
if(NOT TARGET lwip)
    nros_freertos_build_lwip()
endif()
if(NOT TARGET lan9118_lwip)
    nros_freertos_build_netif(
        NAME     lan9118_lwip
        SOURCES  "${_NROS_LAN9118_DIR}/src/lan9118_lwip.c"
        INCLUDES "${_NROS_LAN9118_DIR}/include")
endif()

# ---------------------------------------------------------------------------
# Linker setup + freertos_platform composition. We pass the linker
# script + bare-metal flags on the INTERFACE so every app target
# linking freertos_platform inherits them.
# ---------------------------------------------------------------------------
set(FREERTOS_LINKER_SCRIPT "${_NROS_BOARD_CONFIG_DIR}/mps2_an385.ld"
    CACHE INTERNAL "Cortex-M3 / FreeRTOS linker script for mps2-an385")

# phase-349 W4 — the board composes `freertos_platform` through the FreeRTOS
# integration shell, the same call a host project makes after building these
# targets itself: the board is the shell's first user, so both share one
# consumption path and the shell's configure checks (missing target, missing
# capability, missing include dir) run on every in-tree FreeRTOS image.
include("${CMAKE_CURRENT_LIST_DIR}/../../integrations/freertos/NanoRosFreertos.cmake")
if(NOT TARGET freertos_platform)
    nros_freertos_integrate(
        NETSTACK lwip
        NETIFS   lan9118_lwip
        LINK_OPTIONS
            "-T${FREERTOS_LINKER_SCRIPT}"
            # phase-337 W5.e — `mps2_an385.ld` carries the memory map and
            # `INCLUDE`s the shared section layout; `INCLUDE` resolves against
            # the linker search path, so put the shared config dir on it.
            "-L${_NROS_FREERTOS_SHARED_CONFIG_DIR}"
            "-Wl,--gc-sections"
            # RFC-0145 D5 — the build-id note a compact log record names its
            # ELF by; the board's `compact_log_section` capability promises it.
            "-Wl,--build-id=md5"
            "-nostartfiles"
            "--specs=nosys.specs")
endif()

# ---------------------------------------------------------------------------
# Startup sources + include dirs. Compiled IN the app target so the
# example's per-build `rclc/detail/app_config.h` (APP_IP / APP_MAC, etc.) is
# visible to net.c.
# ---------------------------------------------------------------------------
set(FREERTOS_STARTUP_SOURCE
    ${_NROS_FREERTOS_SHARED_C}
    "${_NROS_FREERTOS_NET_C}"
    CACHE INTERNAL "FreeRTOS / mps2-an385 startup + net translation units")

set(FREERTOS_STARTUP_INCLUDES
    ${NROS_FREERTOS_INCLUDES}
    ${NROS_FREERTOS_LWIP_INCLUDES}
    "${_NROS_LAN9118_DIR}/include"
    # issue 0434 — the SOURCE `packages/api/nros-c/include` is deliberately NOT
    # listed here.
    #
    # phase-337 W5.b added it so `freertos_c_entry.c` could read `NROS_APP_CONFIG`
    # from <rclc/detail/app_config.h>, on the assumption that "the per-app generated
    # header shadows this one on the include path when the carrier emits it".
    # It does not: this entry landed at position 9 of the consumer's include
    # list while the generated headers are at 10 and 13, so the SOURCE tree won
    # and every C++ example TU resolved <rclc/detail/nros_config_generated.h> to the
    # in-tree `#error` stub. Deterministic, not a race — two consecutive builds
    # with the headers already present failed identically.
    #
    # The dir is still reachable: nros-c exports it as an INTERFACE include, so
    # it appears later in the same list (position 14) and `app_config.h` still
    # resolves. Adding it EARLY was redundant as well as harmful.
    CACHE INTERNAL "Include dirs for FREERTOS_STARTUP_SOURCE TUs")

# ---------------------------------------------------------------------------
# nros_board_link_app(<target>)
#
# nros_platform_link_app() calls this after wiring startup sources +
# freertos_platform. Linker script + bare-metal flags are already
# carried by freertos_platform's INTERFACE link options — no per-app
# fixup is required today, but the hook stays defined so future board
# overlays (custom .init_array sections, vendor-specific link flags)
# have a place to land without touching the platform module.
# ---------------------------------------------------------------------------
function(nros_board_link_app target)
    if(NOT TARGET ${target})
        message(FATAL_ERROR
            "nros_board_link_app: '${target}' is not a CMake target.")
    endif()
endfunction()
