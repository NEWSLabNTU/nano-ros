# nros Zephyr Module
# Copyright (c) 2024 nros contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# This module compiles backend-specific C sources centrally and bridges
# Kconfig values to Cargo environment variables, so individual examples
# don't need to manually include them.

# Issue 1699 -- the module-Kconfig stamp (a `*.conf` naming the digest of this
# module's `zephyr/Kconfig`, so a changed default regenerates `.config` in an
# existing build dir) moved to the pre-Kconfig hook in phase-530 W4 (RFC-0120
# D6 case 4): written here, AFTER Kconfig, the pass that noticed a change had
# already used the stale `.config` and cost one more configure. See
# `_nros_image_kconfig_stamp` in `cmake/nros_image_kconfig.cmake`.

# Issue 2374 -- record what Zephyr's configuration_files.cmake discovered, so
# the next configure re-runs that discovery (`modules/modules.cmake` drops the
# cached copy), and make the searched directories configure inputs so adding or
# deleting a `boards/<board>.conf` re-runs cmake on a plain build.
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_discovered_config.cmake)
nros_discovered_config_post()

# #6107 -- the board package's conf files reached CONF_FILE ahead of the
# application's (`modules/modules.cmake` installed the step), or stop here.
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_board_conf_first.cmake)
nros_board_conf_first_check()

# phase-484 W8 — refuse a retired `NANO_ROS_*` name the application set.
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosRetiredNames.cmake)
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosArtifactLayout.cmake)  # issue 1852
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosRtRecord.cmake)  # GitHub #6662
nros_refuse_retired_names()

if(CONFIG_NROS)

include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_cargo_build.cmake)

# What Kconfig decided for the knobs it cannot check itself: a retired option
# that is set, a choice knob's string, and its derived member options
# (`_nros_check_kconfig_knob_values`, cmake/NanoRosKnobEnv.cmake).
_nros_check_kconfig_knob_values()

# Issue 2077 -- RFC-0045's `.nros_boot_config` blob is placed in rodata here,
# not left an orphan section: as one it landed in the S32K344's 0x100-byte
# IVT_HEADER region. See nros_boot_config.ld.
zephyr_linker_sources(RODATA ${CMAKE_CURRENT_LIST_DIR}/nros_boot_config.ld)

# Issue 2664 -- a native-simulator board (native_sim, native_sim/native/64,
# nrf_bsim: CONFIG_NATIVE_LIBRARY) links `zephyr.elf` as a RELOCATABLE (`-r`)
# and lets `scripts/native_simulator/Makefile` link the executable. Zephyr's
# `toolchain_ld_base` adds `--gc-sections` to every link, the `-r` one
# included, and garbage collection in a relocatable link leaves the FDEs of
# the discarded sections behind with R_X86_64_NONE relocations. Host ld 2.38
# then cannot parse that `.eh_frame` ("no .eh_frame_hdr table will be
# created"), so the executable has an EMPTY unwind search table, and the
# forced unwind native_sim runs when a thread exits (`pthread_exit`) walks
# `.eh_frame` linearly and aborts on the bad entry, or not, by layout. Every
# XRCE C native_sim image carried it, and which ones died at boot moved with
# unrelated code. The executable's link does no garbage collection, so the
# relocatable one does none either: measured +5 % on the XRCE C listener,
# and its table back (0x2784 bytes). Later in the link line than the base
# option, so it wins. `scripts/build/check-unwind-table.py` refuses an image
# that still lacks a table.
if(CONFIG_NATIVE_LIBRARY)
  zephyr_ld_options(-Wl,--no-gc-sections)
endif()

# RFC-0071 D9 (phase-506 W4b) — the backend reaches `nros-c` / `nros-cpp`'s
# staticlib through a generated IMAGE crate (cmake/NanoRosImageCrate.cmake),
# exactly as on the cmake road: the API crate is built without its backend
# feature and the backend crate the descriptor names is a dependency of the
# image. Since W4d the API crates have no backend feature at all, so the
# strings below name none. The backend's NAME is the `CONFIG_NROS_RMW_*`
# choice this image made, read over the provider scan rather than a list.
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosRmwDispatch.cmake)
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosImageCrate.cmake)
set(_NROS_ZEPHYR_RMW "")
nros_rmw_known(_nros_zephyr_known_rmw)
foreach(_n IN LISTS _nros_zephyr_known_rmw)
    string(TOUPPER "${_n}" _n_up)
    if(CONFIG_NROS_RMW_${_n_up})
        set(_NROS_ZEPHYR_RMW "${_n}")
    endif()
endforeach()
function(_nros_zephyr_api_cargo_build pkg features)
    string(REPLACE "," ";" _list "${features}")
    list(REMOVE_ITEM _list "")
    if(pkg STREQUAL "nros-c")
        set(_flavor c)
    else()
        set(_flavor cpp)
    endif()
    nros_image_crate(_zi
        FLAVOR       ${_flavor}
        RMW          "${_NROS_ZEPHYR_RMW}"
        OUT_DIR      "${CMAKE_BINARY_DIR}/nros/image/${pkg}"
        WORKSPACE_DIR "${CMAKE_BINARY_DIR}/nros/image"
        API_FEATURES ${_list})
    if(_zi_CRATE STREQUAL pkg)
        nros_cargo_build(PACKAGE ${pkg} FEATURES "${features}")
    else()
        string(REPLACE ";" "," _zi_flat "${_zi_FEATURES}")
        nros_cargo_build(
            PACKAGE       ${_zi_CRATE}
            LIB           ${pkg}
            MANIFEST_PATH "${_zi_MANIFEST}"
            FEATURES      "${_zi_flat}")
    endif()
endfunction()

# phase-351 W5 / issue 0605 — resolve the board facts ONCE per Zephyr configure,
# at MODULE scope.
#
# Two consumers need them and neither can resolve them itself: this module's own
# `nros_cargo_build()` (the C/C++ core crates), and zephyr-lang-rust's
# `rust_cargo_application()`, which builds the RUST entry's cargo command inside
# the module tree — reached only by the `${NROS_BOARD_FACTS_ENV}` the
# cargo-features patch injects there. Resolving here means the cache entry
# exists before either runs; the app's `APPLICATION_SOURCE_DIR` (an entry leaf,
# whose board is its own `system.toml` image or the bringup image that claims
# it — phase-445 W5) is what it resolves FROM.
nros_resolve_board_facts()
# Issue 2204 — the board's stated Rust triple against the one zephyr-lang-rust
# picks; at the END of the configure, when both are known.
cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL nros_check_zephyr_rust_target)
# Issue 2185 -- and the patch that carries those facts to a Rust image's cargo.
nros_check_zephyr_rust_cargo_patch()
# #6486 -- and an image that selects the Rust API but builds no Rust app.
cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL nros_check_zephyr_api_linked)
# Phase 212.H.1 — nros_system_generate(<bringup-pkg>) shells the
# `nros dev codegen system` host-time bake at zephyr cmake configure
# time. Consumes <bringup>/system.toml + launch/*.xml; emits a baked
# tree under ${CMAKE_BINARY_DIR}/nros-system/ wired into `app`. See
# cmake/nros_system_generate.cmake (≤200 LoC adapter shim).
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_system_generate.cmake)
# Phase 215.B.2 — nano_ros_use_board(<name>). Layers a board crate's
# board.cmake sidecar manifest (EXTRA_CONF_FILE / DTC_OVERLAY_FILE /
# BOARD / NROS_RMW / NROS_BOARD_RUNNER) into the downstream app
# build. The canonical call site is the consumer app's CMakeLists.txt
# BEFORE find_package(Zephyr); this include just makes the fn
# available wherever nano-ros is on ZEPHYR_EXTRA_MODULES (re-include
# is benign — cmake allows fn redefinition).
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nano_ros_use_board.cmake)

# The nros repo root (parent of this zephyr/ directory).
# Phase 210.E.3.c — promoted to CACHE so consumer application's
# CMakeLists.txt can reference it (e.g.
# `include("${NROS_REPO_DIR}/cmake/NanoRosAmentSurface.cmake")`
# for the Phase 210 find_package shape). Without CACHE the var only
# lives in this directory's scope and the consumer sees an empty value.
#
# issue 1379 — FORCE, and that is the second half of the fix rather than
# tidiness. A `set(... CACHE ...)` without FORCE does not overwrite an entry
# the cache already holds (measured: a two-configure toy where the literal
# changed between them reports the FIRST value both times). So a build
# directory that was ever configured against a foreign module keeps compiling
# that tree's `packages/platform/...`, `packages/api/...` and `cmake/...`
# through every `${NROS_REPO_DIR}` below, even once the module binding itself
# is correct — the same contamination, surviving the fix that was supposed to
# end it. This value is DERIVED from where the module was found, never a knob:
# nothing in the tree passes `-DNROS_REPO_DIR` (consumers read the ENV
# variable of that name, which this does not touch), so there is no operator
# choice for FORCE to overrule.
set(NROS_REPO_DIR ${CMAKE_CURRENT_LIST_DIR}/.. CACHE PATH
    "nano-ros repo root (parent of zephyr/ module dir)" FORCE)

# phase-517 — and the root the application's `find_package(nano_ros)` reads
# (`nano_rosConfig.cmake` sits at it). The module IS that root, so a plain
# `west build … -- -DZEPHYR_EXTRA_MODULES="$(nros dev sdk root)"` — the book's
# primary Zephyr flow — must not also need `-Dnano_ros_ROOT`: without this it
# died with "Could not find a package configuration file provided by nano_ros"
# for every app, the in-tree examples included. The cmake roads (issue 1304)
# and `nros build`'s west handoff (issue 1998) each passed the root on their
# own line; this answers it where the root is known. `nano_ros_DIR` is where
# find_package looks first, so it is the module's tree and never a second one
# (FORCE, for issue 1379's reason: derived, not a knob).
get_filename_component(_nros_module_root "${CMAKE_CURRENT_LIST_DIR}/.." ABSOLUTE)
set(nano_ros_DIR "${_nros_module_root}" CACHE PATH
    "nano_rosConfig.cmake's dir: the nano-ros Zephyr module's own root" FORCE)

# issue 1379 — and this is the FIRST thing done with it. `NROS_REPO_DIR` is
# derived from where the MODULE was found, so on a west workspace bound to
# another checkout (issue 1258) every line below silently reaches into that
# tree while the application comes from this one. Refuse the mix here, at the
# one point every route to this module passes through.
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_checkout_guard.cmake)
nros_assert_single_checkout("${NROS_REPO_DIR}" "${APPLICATION_SOURCE_DIR}")
# phase-478 I2 — the same question of the toolchain: a shared workspace's
# `env.sh` written before issue 1254 names an SDK inside whichever checkout
# provisioned it.
nros_assert_sdk_not_foreign("${NROS_REPO_DIR}" "${ZEPHYR_SDK_INSTALL_DIR}")

# issue 1324 — ONE heap. `nros-platform[platform-zephyr]` installs the image's
# `#[global_allocator]` over `nros_platform_alloc` (the rlsf arena sized by
# CONFIG_NROS_MEMORY_HEAP_BYTES), which is the heap the boot record measures and
# the native_sim heap gate scores. zephyr-lang-rust's CONFIG_RUST_ALLOC installs a
# second one over libc `malloc` -- picolibc's arena, or the HOST heap on an
# EXTERNAL_LIBC (XRCE) native_sim image -- and two `#[global_allocator]`s do not
# link. Refused here, at configure, rather than as a duplicate-lang-item error
# from rustc with no Kconfig name in it.
if(CONFIG_RUST_ALLOC)
    message(FATAL_ERROR
        "nros: CONFIG_RUST_ALLOC=y installs zephyr-lang-rust's libc-malloc allocator, "
        "a second heap beside nano-ros's.\n"
        "A Zephyr image's Rust `alloc` already goes through nros_platform_alloc, sized by "
        "CONFIG_NROS_MEMORY_HEAP_BYTES (issue 1324). Remove CONFIG_RUST_ALLOC=y from the "
        "application's .conf; the `log` facade is bridged by the nros entry macros, so "
        "nothing else needs it.")
endif()

# `zephyr_library()` would create a default library named after this
# directory's path (e.g. `..__..__nano-ros__zephyr`). All sources below
# are added via `zephyr_library_sources(...)` which targets the most
# recently declared library — the named one — so the unnamed one was
# always empty and Zephyr printed "No SOURCES given to Zephyr library:
# ..__..__nano-ros__zephyr". Use only the named form.
zephyr_library_named(nros)

# =============================================================================
# Platform shims (all RMW backends)
# =============================================================================

# Real-symbol wrappers around Zephyr kernel inlines (k_msleep, k_uptime_get,
# sys_rand_get, getaddrinfo) that nros-platform-zephyr needs to call via FFI.
zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_platform_zephyr_shims.c)

# #5701 -- on the rest-of-RAM heap libc keeps a fixed 4 KiB arena
# (COMMON_LIBC_MALLOC_ARENA_SIZE, zephyr/Kconfig), which application C++
# (`new`, every standard container) runs dry at boot. The global allocation
# operators go to the nros heap instead. Not on Cyclone DDS: it keeps its own
# 256 KiB libc arena and nothrow operators. `check-zephyr-cxx-heap` keeps this
# condition beside the Kconfig default it answers.
#
# Under Zephyr's minimal C++ library the operators are already in
# `libzephyr.a`, linked whole, so ours cannot be second definitions: the
# linker redirects every reference to them to `__wrap_<name>` instead, which
# `nros_cxx_heap.cpp` defines. The list is `nros_cxx_heap.wrap`; both `size_t`
# manglings are wrapped, and the one the target does not use matches nothing.
if(CONFIG_CPP AND CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM AND NOT CONFIG_NROS_RMW_CYCLONEDDS)
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_cxx_heap.cpp)
    if(CONFIG_MINIMAL_LIBCPP)
        file(STRINGS ${CMAKE_CURRENT_LIST_DIR}/nros_cxx_heap.wrap _nros_cxx_wrap REGEX "^_Z")
        foreach(_nros_sz j m)
            foreach(_nros_op ${_nros_cxx_wrap})
                string(REPLACE "SZ" "${_nros_sz}" _nros_op "${_nros_op}")
                zephyr_ld_options(-Wl,--wrap=${_nros_op})
            endforeach()
        endforeach()
    endif()
endif()

# Issue 2206 -- ARMv6-M (Cortex-M0/M0+) has no LDREX/STREX, so GCC lowers C11
# atomic read-modify-write to `__atomic_*_4` libcalls nothing in the SDK
# provides. The file answers them over Zephyr's own `atomic_*` API (which
# Zephyr implements in C on exactly this architecture). ARMv8-M Baseline has
# the exclusives, hence the second condition -- the same one Zephyr's
# `ARMV6_M_ARMV8_M_BASELINE` uses to select `ATOMIC_OPERATIONS_C`.
if(CONFIG_ARMV6_M_ARMV8_M_BASELINE AND NOT CONFIG_ARMV8_M_BASELINE)
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_armv6m_atomic.c)
endif()

# Phase 536 W2 renamed three Kconfig symbols (tier -> sched task) and kept the
# old ones one release; phase-581 W6 and W16 retired them (`kconfig:` spellings
# on the rows that replaced them), so the module hook refuses a conf that sets
# one, naming the new symbol, before Kconfig runs.

# Task stacks for `nros_zephyr_task_create`. Both tokens are #ifndef-guarded in
# the shim. The task stack is its own knob with its own default (issue 2365);
# it never derives from CONFIG_MAIN_STACK_SIZE, which coupled main's budget to
# every task nano-ros creates and made main's stack unraisable on a tight image
# (and CONFIG_HW_STACK_PROTECTION with it, issue 0821).
if(DEFINED CONFIG_NROS_ZEPHYR_TASK_STACK_BYTES)
    zephyr_compile_definitions(NROS_ZEPHYR_STACK_SIZE=${CONFIG_NROS_ZEPHYR_TASK_STACK_BYTES})
endif()
if(CONFIG_NROS_ZEPHYR_TASK_SLOTS)
    zephyr_compile_definitions(NROS_ZEPHYR_MAX_THREADS=${CONFIG_NROS_ZEPHYR_TASK_SLOTS})
endif()
# The RT-sched-task pool (`nros_zephyr_sched_task_create`). Both tokens are
# #ifndef-guarded in the shim and, until phase-412, had no producer: the
# spawn-failure and oversize-stack diagnostics named knobs nothing could set.
if(CONFIG_NROS_ZEPHYR_MAX_SCHED_TASKS)
    zephyr_compile_definitions(NROS_ZEPHYR_MAX_SCHED_TASKS=${CONFIG_NROS_ZEPHYR_MAX_SCHED_TASKS})
endif()
if(CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES)
    zephyr_compile_definitions(NROS_ZEPHYR_SCHED_TASK_STACK_SIZE=${CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES})
endif()
# GitHub #6753 -- the Rust floor of the pool slot; the shim takes the larger.
if(CONFIG_NROS_ZEPHYR_RUST_LEVEL_STACK_BYTES)
    zephyr_compile_definitions(NROS_ZEPHYR_RUST_LEVEL_STACK_SIZE=${CONFIG_NROS_ZEPHYR_RUST_LEVEL_STACK_BYTES})
endif()
if(CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM)
    zephyr_compile_definitions(NROS_ZEPHYR_STACKS_IN_DTCM=1)
endif()
# Issue 2084 -- the sched task/level stacks (the shim's `nros_sched_task_stacks` pool and a
# generated C entry's per-level `K_THREAD_STACK_DEFINE`), on their own knob.
if(CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM)
    zephyr_compile_definitions(NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM=1)
endif()
# Issue 2793 -- both knobs place their stacks in `.nros_dtcm_stacks.<array>`,
# which this snippet collects into an output section in the "DTCM" region with
# no KEEP, so --gc-sections drops an unused pool there as it does in sram0.
# Zephyr's generated DTCM section KEEPs everything it collects.
if(CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM OR CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM)
    zephyr_linker_sources(SECTIONS ${CMAKE_CURRENT_LIST_DIR}/nros_dtcm_stacks.ld)
endif()
if(CONFIG_NROS_FAULT_LOG)
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_fault_log.c)
endif()
# Issue 2384 -- one console writer: C stdout lines go to printk whole.
if(CONFIG_NROS_CONSOLE_WHOLE_LINES)
    zephyr_library_sources(
        ${NROS_REPO_DIR}/packages/boards/nros-board-zephyr/c/zephyr_console_lines.c)
endif()
# Issue 2387 -- eDMA v3 channels a warm reset left running (the file says why).
if(CONFIG_NROS_ZEPHYR_EDMA_WARM_RESET_QUIESCE)
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_edma_warm_reset.c)
endif()
# Issue #6199 -- the RAM trace ring (`zephyr.trace_ring_bytes`) and the periodic
# thread-statistics report (`zephyr.thread_stats_period_ms`). Each needs Zephyr
# settings a knob cannot select (a choice member, a subsystem), so an image that
# sets the knob without them is refused here, naming the line to add, rather
# than built with the feature silently missing.
if(CONFIG_NROS_ZEPHYR_TRACE_RING_BYTES GREATER 0)
    if(NOT CONFIG_TRACING OR NOT CONFIG_TRACING_BACKEND_CUSTOM
       OR NOT CONFIG_TRACING_BACKEND_CUSTOM_NAME STREQUAL "nros_trace_ring")
        message(FATAL_ERROR
            "nano-ros: zephyr.trace_ring_bytes = ${CONFIG_NROS_ZEPHYR_TRACE_RING_BYTES} "
            "needs the ring selected as Zephyr's tracing backend. Add to the "
            "image's os_config: CONFIG_TRACING=y, CONFIG_TRACING_BACKEND_UART=n, "
            "CONFIG_TRACING_BACKEND_CUSTOM=y, "
            "CONFIG_TRACING_BACKEND_CUSTOM_NAME=\"nros_trace_ring\" "
            "(Kconfig cannot select a choice member).")
    endif()
    if(CONFIG_NROS_ZEPHYR_TRACE_RING_DUMP_ON_FATAL AND CONFIG_NROS_FAULT_LOG)
        message(FATAL_ERROR
            "nano-ros: zephyr.trace_ring_dump_on_fatal and CONFIG_NROS_FAULT_LOG "
            "both define k_sys_fatal_error_handler; turn one off.")
    endif()
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_trace_ring.c)
    # TRACING_BACKEND_DEFINE() lives in Zephyr's private tracing include
    # directory; there is no public header for an out-of-tree backend.
    zephyr_library_include_directories(${ZEPHYR_BASE}/subsys/tracing/include)
endif()
if(CONFIG_NROS_ZEPHYR_THREAD_STATS_PERIOD_MS GREATER 0)
    if(NOT CONFIG_THREAD_ANALYZER OR CONFIG_THREAD_ANALYZER_AUTO)
        message(FATAL_ERROR
            "nano-ros: zephyr.thread_stats_period_ms needs CONFIG_THREAD_ANALYZER=y "
            "and CONFIG_THREAD_ANALYZER_AUTO=n in the image's os_config (the "
            "report is thread_analyzer_print(); AUTO prints during boot, which "
            "this reporter exists to avoid).")
    endif()
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/nros_thread_stats.c)
endif()
zephyr_include_directories(${NROS_REPO_DIR}/packages/platform/nros-platform-api/include)
# RFC-0140 D11 (phase-581 W15) — <nros/env.h>, which the C/C++ backends'
# environment reads go through. On Zephyr every function in it is an inline
# that answers "unset" (no process environment, native_sim included), so the
# image references nothing from it.
zephyr_include_directories(${NROS_REPO_DIR}/packages/core/nros-env/include)
zephyr_library_sources(
    ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/platform.c
    ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/timer.c
)

# net.c and net_wait.c are IP-stack code: net.c uses SOL_SOCKET, net_wait.c
# reads net_if_config.ip. They were compiled unconditionally, so an image whose
# only transport is a UART still had to enable NET_SOCKETS and carry the whole
# stack -- on a 320 KiB S32K344 that pushed a one-publisher serial talker to 94%
# of SRAM for code it never calls. Compile them only when there is a stack to
# talk to; the socket wrappers in nros_platform_zephyr_shims.c are gated on the
# same symbol.
if(CONFIG_NET_SOCKETS)
    # Issue 2785 -- the socket service thread's stack must hold its poll array;
    # issue 6729 -- so must the SNTP re-sync thread's, which polls the same way.
    include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_socket_service_stack.cmake)
    nros_check_socket_service_stack()
    nros_check_sntp_resync_stack()
    # GitHub #6737 -- and a level's derived stack, which parks on its
    # sessions' handles with the same poll (sched_task_memory_zephyr.h).
    nros_zsock_poll_array_definition(_nros_poll_array)
    if(NOT _nros_poll_array STREQUAL "")
        zephyr_compile_definitions(NROS_ZSOCK_POLL_ARRAY_BYTES=${_nros_poll_array})
    endif()
    zephyr_library_sources(
        ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/net.c
        # Phase 200.1 — RMW-independent network-wait (compiled for every RMW; was
        # mis-filed as zpico_zephyr_wait_network in the zenoh-only zpico_zephyr.c).
        ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/net_wait.c
    )
    # A board network file's `vlan` tag (CONFIG_NROS_NET_VLAN_TAG, rendered by
    # `nros build`): the VLAN interface's boot-time bring-up.
    if(CONFIG_NROS_NET_VLAN_TAG GREATER 0)
        zephyr_library_sources(
            ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/net_vlan.c)
    endif()
else()
    # Issue 2078 -- `nros_platform_zephyr_wait_network` is still DEFINED without
    # a stack: the Rust entry (`nros::main!`) calls it unconditionally, and a
    # serial-only Rust image did not link. With no IP stack there is nothing to
    # wait for, so this one returns 0 at once.
    zephyr_library_sources(
        ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/net_wait_none.c
    )
endif()

# RFC-0109 D10 (phase-514 W5) — the board starts its `zephyr,canbus` controller
# (and, RFC-0132, the `nros,can` one, in FD mode when devicetree states a data
# bitrate) before any session opens; the zenoh-pico CAN and ISO-TP links no
# longer do. RFC-0132 D3 — `can.c` is the CAN frame driver's `zephyr` backend
# (`<nros/platform_can.h>`); an image that sends no frames links none of it.
# RFC-0132, phase-478 I53 amendment (A6) -- `[image.<id>.can] driver = "udp"`,
# rendered as CONFIG_NROS_CAN_UDP: the `udp` backend replaces both `can.c` and
# the weak defaults, while `can_start.c` still follows CONFIG_CAN (bring-up is
# layer 1's), so the five calls keep one strong definition. A resolved udp row
# whose NROS_CAN_UDP a dependency (NET_SOCKETS, NET_UDP, NET_IPV4) turned off
# would link no backend at all: refused here, naming the row.
set(_nros_can_udp_row FALSE)
get_filename_component(_nros_kgen "${KCONFIG_BINARY_DIR}/../nros/Kconfig.from-system-toml"
    ABSOLUTE)
if(EXISTS "${_nros_kgen}")
    file(STRINGS "${_nros_kgen}" _nros_can_udp_lines REGEX "^config NROS_CAN_UDP$")
    if(_nros_can_udp_lines)
        set(_nros_can_udp_row TRUE)
    endif()
endif()
if(_nros_can_udp_row AND NOT CONFIG_NROS_CAN_UDP)
    message(FATAL_ERROR
        "nano-ros: this image states [image.<id>.can] driver = \"udp\" in system.toml, "
        "but CONFIG_NROS_CAN_UDP is off: it needs CONFIG_NET_SOCKETS=y, CONFIG_NET_UDP=y "
        "and CONFIG_NET_IPV4=y in the image's os_config. Without them the image would "
        "link no CAN backend.")
endif()
if(CONFIG_NROS_CAN_UDP)
    if(CONFIG_CAN)
        zephyr_library_sources(
            ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/can_start.c)
    endif()
    zephyr_library_sources(${NROS_REPO_DIR}/packages/boards/nros-board-common/c/can_udp.c)
elseif(CONFIG_CAN)
    zephyr_library_sources(
        ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/can_start.c
        ${NROS_REPO_DIR}/packages/platform/nros-platform-zephyr/src/can.c
    )
else()
    # Issue #6201 — an image without CONFIG_CAN still links the five calls: the
    # board backend's WEAK fail-loud defaults, as on a `"board"`-stack board
    # (RFC-0132 D3). `open` returns NROS_PLATFORM_CAN_ENOTSUP and prints one
    # line, so C++'s `rclcpp::can::Bus` (and any C caller) links on every Zephyr
    # image and reports "no CAN backend" at run time instead of at link. An
    # application's own STRONG definitions (a UDP tunnel standing in for a
    # controller) win over these.
    set(_nros_can_unsupported
        ${NROS_REPO_DIR}/packages/boards/nros-board-common/c/nros_board_can_unsupported.c)
    zephyr_library_sources(${_nros_can_unsupported})
    set_source_files_properties(${_nros_can_unsupported} PROPERTIES
        COMPILE_DEFINITIONS "NROS_BOARD_CAN_BOARD_NAME=\"${BOARD} (CONFIG_CAN off)\"")
endif()

# phase-281 W3a — C/C++ multi-sched-task Zephyr entry seam
# (`nros_board_zephyr_run_sched_tasks`, packages/boards/nros-board-zephyr/c/). A
# generated Zephyr C/C++ sched tasks entry emits `ZephyrBoard::run_sched_tasks(...)` which
# calls this C seam; it opens ONE RMW session and spawns one `k_thread` per
# non-boot sched task via the `nros_zephyr_sched_task_create` shim above (RFC-0015
# Model 1). It references nros_cpp_* (the typed runtime in nros-c / nros-cpp),
# so compile it only when the C or C++ API is present; it is inert (its symbol
# unreferenced) for single-sched-task / run_components entries. Added once here — the
# C++ API path always co-builds nros-c, so a single gate avoids adding the same
# source twice.
if(CONFIG_NROS_C_API OR CONFIG_NROS_CPP_API)
    zephyr_library_sources(
        ${NROS_REPO_DIR}/packages/boards/nros-board-zephyr/c/zephyr_run_sched_tasks.c
        # phase-432 W3.1 — the C-ABI single-executor entry, shared by every
        # RTOS board (`nros_board_rtos_run_components`). Zephyr is the one
        # kernel whose per-tick `k_yield()` that loop must do, and it does it
        # behind the same `__ZEPHYR__` guard `detail::entry_tick_yield` uses.
        ${NROS_REPO_DIR}/packages/boards/nros-board-common/c/nros_rtos_run_components.c)
endif()

# =============================================================================
# Backend-specific C sources
# =============================================================================

set(NROS_ZEPHYR_DIR ${CMAKE_CURRENT_LIST_DIR})

# Resolve every pool knob (environment over Kconfig) BEFORE the backend modules
# run — nros_zephyr_configure_rmw_zenoh() emits compile definitions from the
# resolved values, and the cargo builds later export the same ones. One
# resolution, both consumers (issue 0316).
nros_resolve_knobs()

# Issue 2810 -- the knobs above read their environment rung once, here, and the
# build keeps that answer. This always-run step refuses a build whose live
# environment has moved since, naming the knob and the re-configure command.
nros_knob_env_check_target(_nros_knob_env_check)

# Issue 1662 -- the RUST lane's carrier, published where that lane can READ it.
#
# zephyr-lang-rust's `rust_cargo_application()` runs in the APPLICATION's
# scope, and this file is a module added beneath it: the normal variable
# `nros_resolve_board_facts()` sets above dies with this directory scope, so
# the `${NROS_BOARD_FACTS_ENV}` the cargo-features patch injects there expanded
# to NOTHING -- measured on `examples/zephyr/rust/listener`: "3 value(s)
# delivered to cargo" at configure, zero `NROS_BOARD=` in its `build.ninja`.
# A CACHE entry is what an unset name falls back to in every scope, so the
# composition is published as one, rebuilt on every configure: the board facts,
# plus -- for a standalone Rust leaf -- the descriptor `_nros_west_leaf_sizing()`
# wrote, which every descriptor-first build script in the image's crates reads.
# Same values the C lane carries (the facts on its command, the descriptor as a
# resolved knob), so the two lanes size from one derivation.
set(_nros_rust_lane_env ${NROS_BOARD_FACTS_ENV})
if(NOT NROS_WEST_LEAF_DESCRIPTOR STREQUAL "" AND EXISTS "${NROS_WEST_LEAF_DESCRIPTOR}")
    list(APPEND _nros_rust_lane_env "NROS_SIZING_DESCRIPTOR=${NROS_WEST_LEAF_DESCRIPTOR}")
endif()
# Issue 2051 -- and the session properties lowered from the bringup's RMW file
# (RFC-0109 D8). The C lane gets the file through `nano_ros_entry()`; this lane
# had no carrier, so a Rust image whose bringup ships the file was refused.
# `nros build` renders the table into its resolve directory, always (empty for
# none), and the `nros` crate's build copies it in for
# `zephyr_component_main!`. Its PATH rides here, never its text: this command
# is an unquoted shell line in a CMake list, which would strip the JSON's `"`
# and split an ISO-TP endpoint's `;`. Names:
# `nros_orchestration_ir::session_properties::{WEST_FILE, WEST_FILE_ENV}`.
include(${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosResolved.cmake)
nros_resolved_dir(_nros_resolved_dir)
if(NOT _nros_resolved_dir STREQUAL "" AND EXISTS "${_nros_resolved_dir}/session-properties.rs")
    list(APPEND _nros_rust_lane_env
        "NROS_SESSION_PROPERTIES_RS=${_nros_resolved_dir}/session-properties.rs")
endif()
# Issue 1796 -- and every DERIVED knob, which had no road to this lane at all:
# its crates read `$DOTCONFIG`, where a derived knob is still the `-1` sentinel.
nros_derived_knob_env(_nros_derived_env)
list(APPEND _nros_rust_lane_env ${_nros_derived_env})
# Issue 2314 -- and the workspace `nros::main!` indexes for the bringup. The
# cargo roads hand it in their settings file; this lane runs zephyr-lang-rust's
# cargo command, so `nros build`'s west handoff passes `-DNROS_WORKSPACE_ROOT`
# and it rides here. Without it the walk up from a generated entry stopped at
# the entry's own `[workspace]` table in a workspace with no
# `.colcon_workspace`. Unset (a bare `west build` of a fresh dir): the walk.
if(DEFINED NROS_WORKSPACE_ROOT AND NOT NROS_WORKSPACE_ROOT STREQUAL "")
    list(APPEND _nros_rust_lane_env "NROS_WORKSPACE_ROOT=${NROS_WORKSPACE_ROOT}")
endif()
# phase-581 W3 (RFC-0140 D5) -- and the merged configuration catalog, so the
# knob ladder in a package's build script answers an out-of-tree knob's row
# (its retired spellings). The value itself reaches the lane through
# `$DOTCONFIG` (`Kconfig.packages`), like every module knob.
if(DEFINED NROS_KNOB_CATALOG AND NOT NROS_KNOB_CATALOG STREQUAL "")
    list(APPEND _nros_rust_lane_env "NROS_KNOB_CATALOG=${NROS_KNOB_CATALOG}")
endif()
# Issue 2177 -- and the C cross compiler, which the Rust lane's `cc` builds
# (zpico-sys's zenoh-pico) needed and never got: on mps2-an385 cc fell back to
# a PATH `arm-none-eabi-gcc` an installed host does not have. The triple is
# the one zephyr-lang-rust maps the board to; `nros_detect_rust_target()`
# answers the same for every cross board (native_sim's host compiler needs
# none, and gets the host triple, which the Rust lane does not build for).
nros_detect_rust_target()
nros_cross_cc_env(_nros_cross_cc "${NROS_RUST_TARGET}")
list(APPEND _nros_rust_lane_env ${_nros_cross_cc})
# Issue 2400 W4 -- and the stack-floor measurement: every crate keeps its
# post-opt bitcode, with no sccache in the way. Empty on native_sim or with
# NROS_STACK_FLOOR=OFF. The C lane's command carries the same rows.
include("${CMAKE_CURRENT_LIST_DIR}/../cmake/NanoRosStackFloor.cmake")
nros_stack_floor_zephyr_cargo_env(_nros_stack_floor_env)
list(APPEND _nros_rust_lane_env ${_nros_stack_floor_env})
# Phase-557 W9a -- and `.su` frames for the C that cc-rs builds, joined into
# the `CFLAGS_<triple>` row `nros_cross_cc_env` wrote above.
nros_stack_floor_zephyr_cc_env(_nros_rust_lane_env)
# Issue 2546 -- and the PINNED Rust toolchain, when nothing chose one for this
# app. A project `nros new` writes lives outside this checkout, with no
# `rust-toolchain.toml` above it, so this lane's rustup answered with the
# host's DEFAULT toolchain: measured, a fresh nucleo talker linked `stable`'s
# (1.98.1) `compiler_builtins`, not the pinned 1.99.0's, so two users built
# different code from one template. The C lane has followed this rule since
# issue 2370 (`nros_cargo_build()`); same predicate, same carrier helper.
# Unlike the C lane, there is no build-std arm here: that lane builds
# `core`/`alloc` on the pinned NIGHTLY for every `thumbv*` triple
# (`nros_rust_target_builds_std`), while zephyr-lang-rust passes no
# `-Z build-std` and links the prebuilt `rust-std` `nros setup` installs on the
# pinned STABLE toolchain. So this lane gets that pin for every triple.
nros_pin_default_rust_toolchain()
nros_rust_toolchain_env(_nros_rust_lane_toolchain)
list(APPEND _nros_rust_lane_env ${_nros_rust_lane_toolchain})
set(NROS_BOARD_FACTS_ENV "${_nros_rust_lane_env}" CACHE INTERNAL
    "issue 1662: the Zephyr Rust lane's cargo env (board facts, a leaf's descriptor, derived knobs -- issue 1796)")

# phase-400 W5.a — and resolve the cargo target dir on the same terms, for the
# same reason: `nros_cargo_build()` writes the per-build config headers under it
# and seven consumers include from it, so it must have ONE value per configure
# no matter which of them runs first.
nros_resolve_cargo_dirs()

include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_rmw_zenoh.cmake)
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_rmw_xrce.cmake)
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_rmw_cyclonedds.cmake)
# phase-531 W6 -- the per-message descriptor functions, for EVERY image: a Rust
# application on Cyclone needs them too, and it never includes
# `nros_generate_interfaces.cmake` (the C/C++ binding generator).
include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_cyclonedds_typesupport.cmake)

if(CONFIG_NROS_RMW_ZENOH)
    nros_zephyr_configure_rmw_zenoh()
    set(_nros_kconfig_rmw "zenoh")
elseif(CONFIG_NROS_RMW_XRCE)
    nros_zephyr_configure_rmw_xrce()
    set(_nros_kconfig_rmw "xrce")
elseif(CONFIG_NROS_RMW_CYCLONEDDS)
    nros_zephyr_configure_rmw_cyclonedds()
    set(_nros_kconfig_rmw "cyclonedds")
else()
    set(_nros_kconfig_rmw "")
endif() # RMW backend

# =============================================================================
# native_sim allocator glue (C and C++ API) — issue 1636
#
# A host-triple Rust staticlib calls `posix_memalign`, which Zephyr's
# COMMON_LIBC_MALLOC does not define; picolibc's members for it also define
# `malloc`/`free`/`aligned_alloc`. `heap_stub_native.c` supplies the two missing
# entry points on Zephyr's allocator, so picolibc's allocator is never linked.
# This replaced a `--allow-multiple-definition` that settled the three
# duplicates by link order — and also hid 33 zenoh-pico system symbols defined
# twice (zpico's `platform_aliases.c` + `nros_zenoh_zephyr_system.c`), now
# skipped at the source (`NROS_PLATFORM_ALIASES_SKIP_SYSTEM`).
# =============================================================================

if((CONFIG_NROS_C_API OR CONFIG_NROS_CPP_API) AND
   (CONFIG_BOARD_NATIVE_SIM OR CONFIG_BOARD_NATIVE_POSIX))
    zephyr_library_sources(${CMAKE_CURRENT_LIST_DIR}/heap_stub_native.c)
endif()

# No `--allow-multiple-definition` here (issue 1636). The one remaining use is
# in `cmake/nros_generate_interfaces.cmake`, scoped to the images that link a
# generated C++ message-FFI staticlib — the only second Rust staticlib left.
# An image without one (`examples/zephyr/c/talker`, measured) links with the
# flag absent, so a duplicate there is a link error.

# =============================================================================
# phase-366 / RFC-0077 — the image's ENDING, resolved ONCE for every API path
# =============================================================================
#
# `nano_ros_entry(... PANIC ...)` cannot reach this lane the way it reaches the
# cmake/Corrosion one. There, PANIC is applied with `corrosion_set_features()`
# on an imported crate target; here the Rust side is `nros_cargo_build()`, which
# builds its own `add_custom_target` plus an IMPORTED library named
# `nros_c_cargo` — not a Corrosion target, and not named `nros_c`. So
# `NanoRosEntry.cmake`'s scan finds nothing and `PANIC platform` died on "no
# nros-c/nros-cpp Rust target exists at this point in the configure".
#
# Ordering makes it structural rather than a slip: a Zephyr app calls
# `find_package(Zephyr)` — which runs THIS file, including every
# `nros_cargo_build()` below — before its `nano_ros_add_executable()`. The
# feature set is fixed before the entry speaks, which is exactly what phase-366
# W7.b says must not be true ("the staticlib's feature set has to be computable
# after entries are declared").
#
# The seam Zephyr already has for entry->module facts is a variable set BEFORE
# `find_package(Zephyr)`, as `NROS_WS_RUST_NODE_DIRS` is; PANIC uses the same
# one. Unset means `platform`, matching phase-366 M5's default, so entries that
# say `PANIC platform` need no change.
#
# Computed HERE, above both branches, and not inside the C-API one: a C++-only
# image sets `CONFIG_NROS_CPP_API` with `CONFIG_NROS_C_API` unset, so a
# computation nested in the C branch silently does not happen — which is how the
# first attempt at this fix still failed on `workspaces/{c,realtime-c,realtime-cpp}`.
include("${NROS_REPO_DIR}/cmake/NanoRosFeatureSet.cmake")
if(NOT DEFINED NROS_ENTRY_PANIC)
    set(NROS_ENTRY_PANIC platform)
endif()
nros_panic_policy_feature(_nros_panic_feature
    "${NROS_ENTRY_PANIC}" "zephyr NROS_ENTRY_PANIC")
# Tell `nano_ros_entry()` the ending was applied HERE, and with what, so it
# verifies agreement instead of scanning for a target this lane never creates.
set_property(GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED "${NROS_ENTRY_PANIC}")
set_property(GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED_BY "Zephyr")
set_property(GLOBAL PROPERTY NROS_ENTRY_PANIC_APPLIED_HOW
    "On Zephyr the policy reaches the staticlib through `NROS_ENTRY_PANIC`, \
which must be set BEFORE `find_package(Zephyr)` — the feature list is fixed \
there, and the entry call runs after it. Set that variable, or make the \
keyword match.")
# Appended to every `nros_cargo_build` FEATURES string below. Empty for
# `PANIC own`, where the image supplies its own `#[panic_handler]` and selecting
# either feature would be the second provider.
set(_nros_panic_suffix "")
if(_nros_panic_feature)
    set(_nros_panic_suffix ",${_nros_panic_feature}")
endif()

# phase-8 W4 — callback tracing. This is the ONE read of
# `CONFIG_NROS_TRACE_CALLBACKS`; every feature string below appends the result,
# so the knob cannot reach one cargo build and miss another.
#
# It is spelled as a suffix rather than as a per-site `if()` (the shape
# `param-services` uses) because the C/C++ lane compiles nros-c AND nros-cpp
# from the same nros-node dep graph, in two separate cargo invocations, and
# BOTH are linked into a C++-only image (see the `NOT CONFIG_NROS_C_API` block
# below, whose own comment requires "the SAME RMW + platform feature set").
# Two cargo units of nros-node differing in a feature is the 0135 ABI-split
# class, not a missing optimisation — so the sites must move together, and one
# variable is how they are kept in step.
#
# Appended to the feature STRINGS, not to the `nros_cargo_build` FEATURES
# argument like `_nros_panic_suffix`, because the mixed-workspace umbrella
# re-splits `_nros_cpp_features` (`string(REPLACE "," ";" ...)` below) and
# would otherwise build the one archive that actually gets linked without the
# feature.
set(_nros_trace_suffix "")
if(CONFIG_NROS_TRACE_CALLBACKS)
    set(_nros_trace_suffix ",trace-callbacks")
endif()

# issue 1529 -- the C++ parameter STORE, split from the six SERVICES.
#
# The C++ node facades (`rclcpp::Node::declare_parameter`,
# `nros::ComponentNode`) and the entry's launch seeds
# (`nros_cpp_declare_param`) are unconditional in every C++ image, and before
# this their store came only with `param-services`. A bringup with
# `features = []` therefore did not LINK when its launch file carried a
# `<param>` (the seed's symbol was compiled out), and did not BOOT when it did
# not (every `declare_parameter` answered -16 and `ComponentNode` halts on it).
# So a C++ image always carries the store (`param-store`); the services join
# only when the bringup declares `param_services`, which is also the only case
# the entity inventory counts their six queryables per node for.
#
# Issue 1897 -- nros-cpp forwards each feature to the same-named nros-c one,
# and nros-node splits the two, so the nros-c strings below name the SAME
# feature as nros-cpp's: the two cargo units must agree (issue 1100), and a
# store-only image now compiles none of the service code. One variable per
# crate, set once, for the reason `_nros_trace_suffix` above is one variable.
#
# `alloc` rides with it: the store allocates (nros-node `compile_error!`,
# issue 1260: a capability names its requirement where it is added).
# Issue 1261 -- the capability axes come from the IMAGE when the application
# did not state them, and a statement that omits a declared axis is refused
# here, before the first reader below. `NanoRosCodegenCore.cmake` supplies the
# CLI resolver the query uses.
include("${NROS_REPO_DIR}/cmake/NanoRosCodegenCore.cmake")
include("${NROS_REPO_DIR}/cmake/NanoRosImageAgreement.cmake")
nros_resolve_image_features()
# phase-518 W4 — a single-package application (a hand-written Zephyr app over
# a ported workspace) is in no workspace image, so the query above leaves
# NROS_FEATURES unset. Its `[system] features` still reached Kconfig, as the
# capability symbols the leaf renderer states (`nros dev image leaf-system
# --kconfig-out`), so those are the axes. Without this the Nav2 port declared
# `lifecycle`, Kconfig said y, and nros-cpp was built without
# `lifecycle-services`: `undefined reference to nros_cpp_lifecycle_change_state`.
if(NOT DEFINED NROS_FEATURES)
    set(_nros_kconfig_axes "")
    if(CONFIG_NROS_CAPABILITY_PARAM_SERVICES)
        list(APPEND _nros_kconfig_axes param_services)
    endif()
    if(CONFIG_NROS_CAPABILITY_LIFECYCLE)
        list(APPEND _nros_kconfig_axes lifecycle)
    endif()
    # phase-556 W13 -- `/rosout`, a stock node interface.
    if(CONFIG_NROS_CAPABILITY_ROSOUT)
        list(APPEND _nros_kconfig_axes rosout)
    endif()
    # phase-556 W11 -- `use_sim_time` and its `/clock` subscription.
    if(CONFIG_NROS_CAPABILITY_SIM_TIME)
        list(APPEND _nros_kconfig_axes sim_time)
    endif()
    if(_nros_kconfig_axes)
        set(NROS_FEATURES "${_nros_kconfig_axes}")
        string(REPLACE ";" ", " _nros_kconfig_axes_shown "${_nros_kconfig_axes}")
        message(STATUS "nano-ros: capability axes from Kconfig: ${_nros_kconfig_axes_shown}")
    endif()
endif()

set(_nros_cpp_param_suffix "")
set(_nros_c_param_suffix "")
if(CONFIG_NROS_CPP_API)
    if("param_services" IN_LIST NROS_FEATURES)
        set(_nros_cpp_param_suffix ",alloc,param-services")
    else()
        set(_nros_cpp_param_suffix ",alloc,param-store")
    endif()
    set(_nros_c_param_suffix "${_nros_cpp_param_suffix}")
endif()

# Issue 2704 -- the types the runtime creates entities for on its own (the
# parameter services, `/rosout`, `/parameter_events`, the lifecycle services),
# through the ONE helper the top-level cmake road uses (issue 2304). A backend
# that resolves types through a descriptor table (Cyclone) can create an entity
# only for a type some linked archive registered, and an application's
# `find_package(<pkg>)` calls generate only ITS packages. Without this a Zephyr
# image on Cyclone with `param_services` booted without its parameter services
# (`Transport(Unsupported)` from `service_create`), on every API: C, C++ and a
# generated Rust application all link the C++ Cyclone backend here.
#
# Called here, NOT deferred. Zephyr adds its base directory (and so this
# module) from a DEFER of its own at the end of the application's directory,
# so the application's `find_package(<pkg>)` calls have already run, and a
# package it shares with the runtime (`builtin_interfaces`) keeps the one
# typesupport library its first caller made (a later call only attaches). The
# Cyclone descriptor-table cap (`NrosRmwCycloneddsDescriptorCap.cmake`) is a
# DEFER the application's first generation scheduled, so it runs AFTER this and
# counts these types. A second DEFER here ran after the cap instead: measured
# on a Zephyr C++ image, the cap was sized without them and the registry
# dropped 23 `rcl_interfaces` registrations ("descriptor registry OVERFLOWED"),
# with the same `Transport(Unsupported)` at boot. A backend with no
# per-message hook (zenoh, xrce) pays nothing.
include("${NROS_REPO_DIR}/cmake/NanoRosRuntimeInterfaceTypes.cmake")
# Plus the axes the entity inventory DERIVES (a contract with monitor rows
# arms a `/diagnostics` reporter, typed `DiagnosticArray`). By this point the
# application's `nano_ros_entry()` has composed the fragment, or the resolve
# phase seeded it. An image whose only runtime-owned types are the reporter's
# declares no feature at all, so the guard asks for either.
nros_entity_inventory_knobs_file(_nros_rit_inventory)
nros_runtime_interface_axes(_nros_rit_axes
    FEATURES ${NROS_FEATURES} INVENTORY "${_nros_rit_inventory}")
if(_nros_kconfig_rmw AND _nros_rit_axes)
    nros_runtime_interface_types("${_nros_rit_axes}"
        RMW "${_nros_kconfig_rmw}"
        HOOK _nros_zephyr_runtime_typesupport_hook)
endif()

# Issue 1681 -- the OTHER two capability axes, by the same rule.
#
# The generated entry calls what each declared axis registers --
# `nros_cpp_lifecycle_register_node` for a managed node, the integrity path for
# `safety` -- and each symbol exists only in an nros-cpp built with the axis's
# cargo feature. The cmake road maps every axis through `nros_feature_set`
# (`cmake/NanoRosFeatureSet.cmake`); this road mapped `param_services` alone, so
# a Zephyr C/C++ image declaring `lifecycle` failed to link
# (`undefined reference to nros_cpp_lifecycle_autostart`, the call it had then,
# measured on
# `features`'s `[image.zephyr_cpp_params]`, whose bringup declares both).
#
# One suffix, appended to the nros-cpp string AND to both nros-c strings:
# nros-cpp forwards `nros-c/lifecycle-services` / `nros-c/safety-e2e`, and a
# feature that reached one nros-c unit and not the other is issue 1100's split.
# `safety` follows the cmake road's condition: the umbrella feature is only
# meaningful when the backend carries the CRC path, which on this road is zenoh.
set(_nros_cap_suffix "")
# Issue 2423 — `link-tls` is a Rust-only capability: no C/C++ crate has a TLS
# link, so a C/C++ image declaring it is refused here, as the cmake road's
# `nros_feature_set` refuses it, rather than built without the link.
if("link-tls" IN_LIST NROS_FEATURES AND (CONFIG_NROS_C_API OR CONFIG_NROS_CPP_API))
    message(FATAL_ERROR
        "nano-ros: capability 'link-tls' is Rust-only: the C/C++ road has no zenoh "
        "TLS link. Build this image from a Rust entry, or drop 'link-tls' from its "
        "features.")
endif()
if(CONFIG_NROS_CPP_API)
    if("lifecycle" IN_LIST NROS_FEATURES)
        string(APPEND _nros_cap_suffix ",lifecycle-services")
    endif()
    # issue 1589 — the `/rosout` bridge; nros-cpp forwards `nros-c/rosout`.
    if("rosout" IN_LIST NROS_FEATURES)
        string(APPEND _nros_cap_suffix ",rosout")
    endif()
    # phase-556 W11 -- the `/clock` time source; nros-cpp forwards `nros-c/sim-time`.
    if("sim_time" IN_LIST NROS_FEATURES)
        string(APPEND _nros_cap_suffix ",sim-time")
    endif()
    if("safety" IN_LIST NROS_FEATURES AND CONFIG_NROS_RMW_ZENOH)
        string(APPEND _nros_cap_suffix ",safety-e2e")
    endif()
    # GitHub #7351 — companion frames verified by the runtime, on any RMW.
    if("e2e-companion" IN_LIST NROS_FEATURES
       AND NOT ("safety" IN_LIST NROS_FEATURES AND CONFIG_NROS_RMW_ZENOH))
        string(APPEND _nros_cap_suffix ",safety-e2e")
    endif()
endif()
# Issue 2487 — `safety` on a backend with no CRC carrier is REFUSED, for every
# API, not only C++. This warned and built on, so the image had no integrity
# check while its declaration said it did. The message carries no tracker id.
if("safety" IN_LIST NROS_FEATURES AND NOT CONFIG_NROS_RMW_ZENOH)
    message(FATAL_ERROR
        "nano-ros: capability 'safety' is declared, but this image's RMW does not "
        "carry it on the Zephyr road (only zenoh does), so the image would be built "
        "without end-to-end integrity checks. Select the zenoh RMW, or drop 'safety' "
        "from the features.")
endif()

# Issue 1547 — the ROS edition cargo feature, resolved ONCE through the one
# edition resolver (`cmake/NanoRosRosEdition.cmake`, pulled in by
# NanoRosFeatureSet above). Every feature string below spelled the default
# edition literally, so a `-DNROS_ROS_EDITION=jazzy` Zephyr image built
# nros-c and nros-cpp for the default while its interface codegen resolved
# jazzy — the RFC-0056 keyexpr/type_hash disagreement that builds cleanly and
# fails on the wire. Precedence is the resolver's: `NROS_ROS_EDITION` (the
# image's `system.toml` `ros_edition`, which the module hook sets -- phase-530
# Ruling R34 -- or a `-D` on the west command line, which must agree with it,
# or one set before `find_package(Zephyr)` like `NROS_ENTRY_PANIC`), else
# `NROS_DEFAULT_ROS_EDITION` — so a default image is unchanged.
#
# ONE variable for all nine strings, for the same reason as
# `_nros_trace_suffix`: nros-c and nros-cpp are built in two cargo invocations
# from one nros-node dep graph, and an edition that reached one and not the
# other would be the 0135 unit split on top of the wire mismatch.
_nros_resolve_ros_edition("" _nros_ros_edition)
set(_nros_edition_feature "ros-${_nros_ros_edition}")

# =============================================================================
# C API path: build nros-c via Cargo and link it
# =============================================================================

if(CONFIG_NROS_C_API)
    # Phase 119.3: prepend `<header root>/nros-c-generated` to the include
    # path. The cargo build's placer copies nros-c's per-build header there from
    # its `$OUT_DIR` (issue 1824) for this Zephyr build's exact storage sizes. The source-tree header is a stub that
    # `#error`s if reached.
    # phase-400 W5.a — the directory is `nros_resolve_cargo_dirs()`'s answer, not
    # a literal repeated from nros_cargo_build.cmake. Same path today.
    nros_generated_dir(_nros_c_gen_dir c)
    # phase-518 — the directory exists from the configure on, though cargo fills
    # it at build time: an IMPORTED target that propagates it (`rclcpp::rclcpp`,
    # which a ported package links) is refused at generate time while it is
    # missing ("includes non-existent path").
    file(MAKE_DIRECTORY "${NROS_GENERATED_HEADER_DIR}/${_nros_c_gen_dir}")
    zephyr_include_directories(${NROS_GENERATED_HEADER_DIR}/${_nros_c_gen_dir})
    # Add nros-c include directories for user code
    zephyr_include_directories(${NROS_REPO_DIR}/packages/api/nros-c/include)

    # Define platform macro so nros/platform.h selects the Zephyr backend
    zephyr_compile_definitions(NROS_PLATFORM_ZEPHYR)

    # Make nros_generate_interfaces() + nros_find_interfaces() available
    # for C examples. nros_find_interfaces() is the package.xml SSoT entry
    # point (issue 0011) — it resolves the transitive interface closure and
    # delegates to the Zephyr emit-into-`app` nros_generate_interfaces.
    include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_generate_interfaces.cmake)
    # nros_find_interfaces() comes from the shared core (Phase 246), pulled in by
    # the generator's include above — no separate zephyr copy.

    # RFC-0071 D9 (phase-506 W4d) — `nros-c` names no backend, so every RMW
    # takes the same API features: the generic cffi runtime + the Zephyr
    # platform. The backend is the image crate's DEPENDENCY
    # (`_nros_zephyr_api_cargo_build` above): zenoh's and xrce's rlib is
    # bundled there, its `platform-zephyr` forwarded through the descriptor
    # (for xrce that drops every POSIX TU and emits `UCLIENT_PLATFORM_ZEPHYR`).
    # cyclonedds has no rlib — its `nros_rmw_cyclonedds_register` (C linkage,
    # `nros_rmw_cyclonedds.h`) comes from the standalone C++ library the RMW
    # backend block above compiles, and the Phase 160.A strong stub below
    # resolves it.
    set(_nros_features "rmw-cffi,platform-zephyr,${_nros_edition_feature}")

    # native_sim targets run inside a Linux process: the hosted capabilities
    # (the environment, the `log` bridge). phase-359 W10 stage C — this was
    # `std`, which also put libstd's panic handler in place of the image's
    # ending; the staticlib is `#![no_std]` now and ends in `nros_platform_panic`.
    if(CONFIG_BOARD_NATIVE_SIM OR CONFIG_BOARD_NATIVE_POSIX)
        string(APPEND _nros_features ",alloc,env,log")
    endif()

    # phase-8 W4 — callback tracing (see `_nros_trace_suffix` above).
    string(APPEND _nros_features "${_nros_trace_suffix}")

    # Issue 1100 — the nros-c features nros-cpp FORWARDS must be on this string
    # too, or the image carries TWO nros-c units.
    #
    # `nros-cpp`'s manifest forwards `alloc -> nros-c/alloc` and
    # `param-services -> nros-c/param-services`, and `_nros_cpp_features` below
    # sets both (`,alloc` unconditionally, `,param-services` under
    # `param_services IN_LIST NROS_FEATURES`). This string set neither. In a
    # mixed C + C++ image cargo therefore built nros-c twice, with different
    # `EXECUTOR_SIZE`, and both build scripts write the SAME shared
    # `nros-c-generated/rclc/detail/nros_config_generated.h`. The first build wins; the
    # second aborts with "written by another crate with DIFFERENT probed sizes"
    # — so a mixed image builds exactly once and every rebuild fails, including
    # the one `west build --target run` performs.
    #
    # This is the rule the `_nros_c_for_cpp_features` block below already states
    # for the inverse case: "a feature that reaches only one of them splits the
    # unit". It was stated for `trace-callbacks` and not applied to `alloc` or
    # `param-services`.
    #
    # Conditional on the C++ API being on, deliberately: a C-ONLY image has no
    # second unit to agree with, and adding `alloc` there would change what it
    # links for nothing. Where both are on, the image already contains the
    # alloc-enabled nros-node through nros-cpp — unifying removes a duplicate
    # rather than adding a capability.
    #
    # issue 1529 -- and the parameter store whether or not the bringup
    # declared an axis: the C++ half always carries it, and the services only
    # when `param_services` is declared (see `_nros_c_param_suffix`).
    string(APPEND _nros_features "${_nros_c_param_suffix}")
    # issue 1681 -- and the lifecycle / safety axes, for the same reason.
    string(APPEND _nros_features "${_nros_cap_suffix}")

    # Build nros-c static library via Cargo
    _nros_zephyr_api_cargo_build(nros-c "${_nros_features}${_nros_panic_suffix}")
    add_dependencies(app nros_c_cargo_build)

    # Link the built library
    zephyr_library_link_libraries(nros_c_cargo)

    # issue 1636 — no standalone `nros-rmw-zenoh-staticlib` here. The image
    # crate depends on `nros-rmw-zenoh` (RFC-0071 D9), so `libnros_c.a` already
    # holds the backend and `nros_rmw_zenoh_register`;
    # a second staticlib was a second backend closure and REGISTRY, linked only
    # because `--allow-multiple-definition` let the first copy win.
    # Phase 169.4 retired dust-dds; the Rust DDS path (and its
    # `nros-rmw-dds-staticlib`) is gone. Future Cyclone DDS Rust
    # support comes via Phase 169.5's `nros-rmw-cyclonedds-sys`
    # shim — wire it in here when it lands.

    # Phase 160.A — emit the `nros_app_register_backends` strong stub
    # that calls the active backend's `nros_rmw_<x>_register` entry.
    # `rclc_support_init` invokes this hook explicitly (Phase 155.B.4)
    # because `linkme`'s distributed-slice ctor doesn't fire on Zephyr.
    # Without the strong def, the weak no-op (shipped by
    # nros-c/c-stubs/weak_register_backends.c) wins → zero backends
    # register → `default_vtable() -> InvalidArgument` → C-API caller
    # sees `rclc_support_init_named(...) -> -3`. The `nano_ros_link_rmw()`
    # cmake helper emits the equivalent stub for `add_subdirectory`
    # consumers; Zephyr needs its own emission point since
    # `add_subdirectory(<repo>)` isn't on the Zephyr consumption
    # shape.
    if(CONFIG_NROS_RMW_XRCE)
        set(_nros_rmw_name "xrce")
    elseif(CONFIG_NROS_RMW_ZENOH)
        set(_nros_rmw_name "zenoh")
    elseif(CONFIG_NROS_RMW_CYCLONEDDS)
        set(_nros_rmw_name "cyclonedds")
    endif()
    if(_nros_rmw_name)
        set(_nros_app_register_stub "${CMAKE_BINARY_DIR}/nros_app_register_backends.c")
        file(WRITE "${_nros_app_register_stub}"
"/* Phase 160.A auto-generated by zephyr/CMakeLists.txt — strong def\n\
 * of nros_app_register_backends() overrides the weak no-op in\n\
 * libnros_c_weak_stubs (Phase 104.B.6). Calls the active RMW backend's\n\
 * register entry inside `rclc_support_init` (Phase 155.B.4 explicit\n\
 * hook for RTOS targets where linkme distributed-slice ctor doesn't\n\
 * fire). Backend registered: ${_nros_rmw_name}\n\
 */\n\
extern int nros_rmw_${_nros_rmw_name}_register(void);\n\
void nros_app_register_backends(void) {\n\
    (void)nros_rmw_${_nros_rmw_name}_register();\n\
}\n")
        zephyr_library_sources("${_nros_app_register_stub}")
    endif()
endif()

# =============================================================================
# C++ API path: build nros-cpp via Cargo and link it
# =============================================================================

if(CONFIG_NROS_CPP_API)
    # Phase 119.3: prepend per-build variant header dirs (cpp + c) to
    # include path before source-tree dirs. C++ user code transitively
    # pulls `<rclc/detail/nros_config_generated.h>` (C-side) via parameter.hpp,
    # so both variants must resolve to the per-build versions.
    nros_generated_dir(_nros_cpp_gen_dir cpp)
    nros_generated_dir(_nros_c_gen_dir c)
    # phase-518 — made at configure, as the C directory above is.
    file(MAKE_DIRECTORY "${NROS_GENERATED_HEADER_DIR}/${_nros_cpp_gen_dir}"
                        "${NROS_GENERATED_HEADER_DIR}/${_nros_c_gen_dir}")
    zephyr_include_directories(${NROS_GENERATED_HEADER_DIR}/${_nros_cpp_gen_dir})
    zephyr_include_directories(${NROS_GENERATED_HEADER_DIR}/${_nros_c_gen_dir})
    # `cxx-compat/` ships a stripped-down `<cstdlib>` / `<cstdio>` /
    # `<cstring>` / etc. for Zephyr targets whose C++ stdlib layer is
    # minimal. `zephyr/lib/cpp/minimal/include` only carries
    # `<cstddef>`, `<cstdint>`, `<new>` — `<cstdio>` is missing on
    # `native_sim` too (Phase 160.A surfaced this for the XRCE C++
    # examples that `#include <rclcpp/logging.hpp>` → `<cstdio>`). The
    # original PICOLIBC gate was over-conservative: every Zephyr cpp
    # path needs these shims when the SDK's libstdc++ headers aren't
    # in the include set. Newlib targets that DO ship full libstdc++
    # would prefer their `<cstdio>` over the shim, but the shim's
    # `using ::fprintf;` re-export pattern is benign on top of a real
    # `<cstdio>`.
    zephyr_include_directories(${NROS_REPO_DIR}/zephyr/cxx-compat)
    # phase-518 W4 — the SDK's libstdc++ has no thread support, so `<mutex>`
    # has no `std::mutex`; this directory's `<mutex>` adds one over the
    # platform mutex, and only where the toolchain lacks it.
    zephyr_include_directories(${NROS_REPO_DIR}/packages/api/nros-cpp/compat/gthreadless)
    # Force-included libc gap shim. Zephyr's MINIMAL libc has no `setvbuf` and
    # no `_IO*BF`, and every C and C++ example calls
    # `setvbuf(stdout, NULL, _IONBF, 0)` so its prints appear promptly -- so on
    # minimal libc they all fail to build. Force-included rather than shipped as
    # a `<stdio.h>` override so it cannot disturb the include_next chain, and
    # keyed on `_IONBF` inside so it is inert on picolibc and newlib.
    # C and C++ ONLY. zephyr_compile_options() reaches EVERY target including
    # assembly, and `-include <C header>` on a .S file feeds the assembler C
    # declarations: Zephyr's own arch/arm64/core/early_mem_funcs.S then dies
    # with "unknown mnemonic `typedef'". Found by the ASI consumer on
    # fvp_baser_aemv8r_smp, where it broke the image build outright.
    #
    # issue 0845 — `SHELL:`, not two separate list elements.
    #
    # The two-element form was written because a space inside one generator
    # expression makes the flag and its path a SINGLE argument, which gcc
    # rejects. True, but splitting them creates a worse failure: CMake
    # DE-DUPLICATES compile options, Zephyr already passes
    # `-include .../undef_system_defines.h`, and the second bare `-include`
    # is dropped as a duplicate — leaving its path behind as an orphan input.
    # gcc then sees two input files and dies with
    #
    #     cannot specify `-o' with `-c', `-S' or `-E' with multiple files
    #
    # on every picolibc TU. Reproduced minimally: two `target_compile_options`
    # calls, the first a plain `-include first.h`, the second the split-genex
    # pair, yields `FLAGS = -include …/first.h …/second.h` — one flag, two
    # paths.
    #
    # SECOND WITNESS, cortex-m/picolibc (issue 0840 session, recorded before the
    # cause was known): the same defect killed every Zephyr fixture at
    # arch/arm/core/nmi_on_reset.S with 218 x "Error: bad instruction `typedef
    # signed char __int8_t'". Two arch families, one root cause — which is the
    # argument for fixing the pairing rather than either symptom.
    #
    # `SHELL:` is the CMake feature for exactly this: it splits on spaces into
    # separate arguments AND exempts the group from de-duplication, so the pair
    # stays together however many other `-include`s exist. Verified in the same
    # reproducer: `-include …/first.h -include …/second.h`, and it compiles.
    # issue 0918 — `SHELL:` must be the LITERAL PREFIX of the option, outside the
    # generator expression. CMake looks for `SHELL:` before it evaluates genexes,
    # so `$<$<COMPILE_LANGUAGE:C,CXX>:SHELL:...>` presents an option starting with
    # `$<` and the SHELL handling never engages — the group is not exempted from
    # de-duplication, and on Zephyr's `modules/picolibc` target the `-include`
    # token was dropped as a duplicate of an earlier one, stranding the path as a
    # bare input file. 932 of the 1258 occurrences in one `build.ninja` were
    # orphaned that way, all in that single target, and every C/C++ Zephyr fixture
    # died on the first picolibc TU with
    #     gcc: fatal error: cannot specify '-o' with '-c' … with multiple files
    #
    # Zephyr's own force-include has always had it in the right place
    # (`arch/posix/CMakeLists.txt`: `"SHELL:-include …/undef_system_defines.h"`),
    # which is why THAT one survived on the same command line while ours did not.
    #
    # The language guard stays, just inside: when the genex is empty (an .S file)
    # the option degrades to a bare `SHELL:` and contributes nothing, which is the
    # behaviour the ASM exclusion above needs.
    # issue 0918 — SCOPED to the targets that need it, not global.
    #
    # `zephyr_compile_options()` reaches EVERY target, including Zephyr's own
    # `modules/picolibc`. `SHELL:` splits the option into two arguments so gcc
    # gets a flag and a path; it is also supposed to exempt the group from
    # de-duplication, and it does for most targets. It does not survive whatever
    # picolibc's module does to its option list: measured in one `build.ninja`,
    # 932 of 1258 occurrences had the `-include` token dropped — ALL of them in
    # `modules/picolibc`, the other 326 correct — which strands the path as a bare
    # input file and kills the first picolibc TU with
    #     gcc: fatal error: cannot specify '-o' with '-c' … with multiple files
    # Moving `SHELL:` outside the genex (Zephyr's own spelling in
    # arch/posix/CMakeLists.txt) was tried and changed nothing: still 932.
    #
    # The shim is for USER code — the examples call `setvbuf(stdout, NULL,
    # _IONBF, 0)` and Zephyr's MINIMAL libc has neither `setvbuf` nor `_IO*BF`.
    # Zephyr's libc implementation never needed it, so sending it there was the
    # mistake; the de-duplication was only how that mistake surfaced.
    #
    # `app` is verified to exist at module time (probed on a real configure), and
    # `nros` is this file's own `zephyr_library_named`. The `if(TARGET)` guard is
    # a fail-loud, not a fallback: a silent skip would put us back to examples
    # that do not build, so it warns.
    set(_nros_libc_shim
        "SHELL:$<$<COMPILE_LANGUAGE:C,CXX>:-include ${NROS_REPO_DIR}/zephyr/libc-compat/nros_libc_compat.h>")
    if(TARGET app)
        target_compile_options(app PRIVATE "${_nros_libc_shim}")
    else()
        # History: issue 0918.
        message(WARNING
            "nano-ros: no `app` target when the libc-compat shim was applied. "
            "Example sources calling setvbuf() will fail to build "
            "on a minimal-libc Zephyr.")
    endif()
    zephyr_library_compile_options("${_nros_libc_shim}")
    # Add nros-cpp include directories for user code
    zephyr_include_directories(${NROS_REPO_DIR}/packages/api/nros-cpp/include)
    # Phase 112.C — nros-c also exposes `<rclc/detail/app_main.h>` (the
    # unified user-entry contract used by both C and C++ examples).
    # Cpp Zephyr builds need the nros-c include dir for that header. The
    # Zephyr Kconfig synthesis variant of `<rclc/detail/app_config.h>` is
    # included by its full path, `<rclc/detail/zephyr/app_config.h>`, so it
    # needs no directory of its own (phase-518: the `nros/zephyr/` one this
    # named had not existed since phase-501 W2, and an IMPORTED target that
    # propagates it, `rclcpp::rclcpp`, is refused for it at generate time).
    zephyr_include_directories(${NROS_REPO_DIR}/packages/api/nros-c/include)

    # Make nros_generate_interfaces() + nros_find_interfaces() available
    # for C++ examples (see the C-API path above for the rationale).
    include(${CMAKE_CURRENT_LIST_DIR}/cmake/nros_generate_interfaces.cmake)
    # nros_find_interfaces() comes from the shared core (Phase 246), pulled in by
    # the generator's include above — no separate zephyr copy.

    # RFC-0071 D9 (phase-506 W4d) — `nros-cpp` names no backend either: the
    # image crate bundles it. What still differs per RMW is `alloc`, which is a
    # CAPABILITY this module composes (phase-361 W8.d): `nros-cpp`'s error
    # mapper references the alloc-gated `TransportError::BackendDynamic`
    # un-gated (issue 0586 keeps mappers exhaustive), and on embedded Zephyr the
    # platform provides a global allocator WITHOUT the `alloc` feature, so a
    # composition that lacks it links and only the variant is missing (E0599 —
    # issue 0730). Zenoh gets it transitively (`nros-rmw-zenoh` pins
    # `nros-rmw-cffi/alloc`, and the image crate depends on it); xrce's
    # `nros-rmw-xrce-cffi` does NOT carry it and cyclonedds has no rlib at all,
    # so both spell it — measured on `aarch64-unknown-none` when these strings
    # still named the backend (`rmw-cffi` and `rmw-cffi,rmw-xrce-cffi` E0599,
    # `rmw-zenoh-cffi` built).
    if(CONFIG_NROS_RMW_ZENOH)
        zephyr_compile_definitions(NROS_RMW_ZENOH_CFFI=1)
        set(_nros_cpp_features "rmw-cffi,platform-zephyr,${_nros_edition_feature}")
    elseif(CONFIG_NROS_RMW_XRCE)
        zephyr_compile_definitions(NROS_RMW_XRCE=1)
        set(_nros_cpp_features "rmw-cffi,alloc,platform-zephyr,${_nros_edition_feature}")
    elseif(CONFIG_NROS_RMW_CYCLONEDDS)
        set(_nros_cpp_features "rmw-cffi,alloc,platform-zephyr,${_nros_edition_feature}")
    endif()


    # native_sim targets run inside a Linux process: the hosted capabilities,
    # as on the C path above. phase-359 W10 stage C — this was `std`, kept for
    # Rust's panic personality; `nros-c` supplies `rust_eh_personality` with
    # the image's panic runtime now.
    if(CONFIG_BOARD_NATIVE_SIM OR CONFIG_BOARD_NATIVE_POSIX)
        string(APPEND _nros_cpp_features ",env,log")
    endif()

    # Issue 0745 — this mirrors the workspace lowering: the param-services
    # cargo feature (so the entry's launch-param seeds link) + the
    # directory-wide define ComponentNode's seed-adoption gates on.
    # `NROS_FEATURES` is the image's declared axes unless the application
    # stated them (`nros_resolve_image_features` above, issue 1261); a plain
    # application in no workspace still passes -DNROS_FEATURES=<axes>.
    #
    # Issue 1260 -- and `alloc` WITH it. `param-services` REQUIRES alloc
    # (nros-c/src/lib.rs `compile_error!`; nros-node's own guard went with
    # issue 1812, which carves the services), phase-361 W8.e: a capability names
    # its requirement, it never switches it on), and the zenoh string above
    # carries alloc only TRANSITIVELY, through nros-rmw-zenoh -- the shape the
    # xrce/cyclonedds notes above warn about. It broke here: the C-for-C++
    # nros-c string copies `alloc` only when THIS string spells it, so nros-c's
    # size probe built `nros` with param-services and no alloc. Spell it where
    # the capability is added.
    #
    # issue 1529 -- the store is on for every C++ image and the services only
    # when declared; `_nros_cpp_param_suffix` (above) carries which. The define
    # still names only the declared capability.
    string(APPEND _nros_cpp_features "${_nros_cpp_param_suffix}")
    # issue 1681 -- the lifecycle / safety axes (see `_nros_cap_suffix`).
    string(APPEND _nros_cpp_features "${_nros_cap_suffix}")
    if("param_services" IN_LIST NROS_FEATURES)
        add_compile_definitions(NROS_SYSTEM_PARAM_SERVICES)
    endif()
    # phase-461 W6 -- the `params` axis: the store this road already builds
    # (`param-store`), declared. No services, so nothing else changes here.
    if("params" IN_LIST NROS_FEATURES)
        add_compile_definitions(NROS_SYSTEM_PARAM_STORE)
    endif()

    # phase-8 W4 — callback tracing (see `_nros_trace_suffix` above). Appended
    # BEFORE the umbrella's `string(REPLACE "," ";" _umb_feats ...)` below, so
    # a mixed workspace's single linked archive carries it too.
    string(APPEND _nros_cpp_features "${_nros_trace_suffix}")

    # Phase 168.X gap 1 — `rclc_log_emit` + `rclc_log_emit_fmt`
    # symbols (the C-side log glue every `NROS_LOG_*` macro from
    # `<rclc/log.h>` expands to) ship only with `libnros_c.a`.
    # `libnros_cpp.a` doesn't carry them, so C++-only Zephyr builds
    # (`CONFIG_NROS_C_API=n + CONFIG_NROS_CPP_API=y`) fail to link
    # the moment a cpp example uses `RCLC_LOG_INFO`. Build nros-c
    # alongside nros-cpp (with the SAME RMW + platform feature set
    # the C-API path uses) so the log glue lands in the link line.
    # No code duplication: the C / C++ rlibs share their nros-node /
    # nros / nros-platform dep graph; the second cargo build wraps
    # them in nros-c's exported C symbols (init / log / executor /
    # …) — which is what nros-cpp's C++ classes call into anyway.
    #
    # Must run BEFORE the nros-cpp build below so the
    # nros-c-generated header byproducts are declared on the
    # nros_c_cargo_build target (nros-cpp's target then defers to it
    # via `TARGET nros_c_cargo_build` in nros_cargo_build.cmake).
    if(NOT CONFIG_NROS_C_API)
        # The same API features the C path takes (RFC-0071 D9: no backend
        # feature on either crate; the image crate bundles it).
        set(_nros_c_for_cpp_features "rmw-cffi,platform-zephyr,${_nros_edition_feature}")
        if(CONFIG_BOARD_NATIVE_SIM OR CONFIG_BOARD_NATIVE_POSIX)
            string(APPEND _nros_c_for_cpp_features ",alloc,env,log")
        endif()
        # phase-8 W4 — callback tracing. MUST match the nros-cpp string above:
        # both archives are linked into this image from one nros-node dep
        # graph, and a feature that reaches only one of them splits the unit.
        string(APPEND _nros_c_for_cpp_features "${_nros_trace_suffix}")
        # Issue 1156 — and so do `alloc` and `param-services`, by that same
        # rule. Issue 1100 applied it to `_nros_features`, the C-API-ON string;
        # this is the string a C++-ONLY image builds nros-c from, and it kept
        # the split: `nros_c_cargo_build` took
        # `rmw-cffi,platform-zephyr,ros-humble` while `nros_cpp_cargo_build`
        # took `rmw-cffi,alloc,platform-zephyr,ros-humble,param-services`, so
        # the image still carried two nros-c units with different
        # EXECUTOR_SIZE and the second build script still aborted.
        #
        # ASK the C++ string rather than assuming what it holds. #1156 appended
        # `alloc` unconditionally, reasoning that this branch is inside
        # `if(CONFIG_NROS_CPP_API)` "so the C++ half has it by construction".
        # That is true of the xrce (585) and cyclonedds (604) strings and FALSE
        # of the zenoh one (567), which is the only backend string that does not
        # name `alloc` — and a Zephyr zenoh image is the configuration #1100 and
        # #1156 were both reported from. So the append did not close the split
        # there, it INVERTED it: `nros_c_cargo_build` took `alloc`,
        # `nros_cpp_cargo_build` did not, and the image carried two nros-c units
        # again with EXECUTOR_SIZE 63632 against 63512.
        #
        # A condition that restates what another string holds is a second copy
        # of it, and this is the third time that copy has drifted. Read the
        # string.
        if(_nros_cpp_features MATCHES "(^|,)alloc(,|$)")
            string(APPEND _nros_c_for_cpp_features ",alloc")
        endif()
        # issue 1897 -- each forwards the same-named nros-c feature.
        if(_nros_cpp_features MATCHES "(^|,)param-services(,|$)")
            string(APPEND _nros_c_for_cpp_features ",param-services")
        elseif(_nros_cpp_features MATCHES "(^|,)param-store(,|$)")
            string(APPEND _nros_c_for_cpp_features ",param-store")
        endif()
        # issue 1681 -- nros-cpp forwards both of these to nros-c too.
        string(APPEND _nros_c_for_cpp_features "${_nros_cap_suffix}")
        _nros_zephyr_api_cargo_build(nros-c "${_nros_c_for_cpp_features}${_nros_panic_suffix}")
        add_dependencies(app nros_c_cargo_build)
    endif()

    # Build nros-cpp static library via Cargo
    _nros_zephyr_api_cargo_build(nros-cpp "${_nros_cpp_features}${_nros_panic_suffix}")
    add_dependencies(app nros_cpp_cargo_build)

    # phase-263 C2c-zephyr — a MIXED workspace (C + C++ + Rust node) bundles nros-cpp + every
    # workspace Rust node into the synthesised `nros_ws_runtime` umbrella staticlib (the
    # single-runtime invariant: ONE Rust staticlib, one nros-rmw-cffi REGISTRY — a node in its
    # own staticlib would split it). The entry CMakeLists sets NROS_WS_RUST_NODE_DIRS (a list of
    # node pkg dirs) BEFORE find_package(Zephyr). nros-c / nros-cpp above are still BUILT (their
    # build.rs writes the per-build headers the C/C++ TUs include) but NOT linked — the umbrella
    # (which deps nros-cpp, hence nros-c) is the single linked archive, so the node libs' nros
    # refs resolve from it without double-defining nros-rmw-cffi's REGISTRY. Mirrors the
    # cmake/Corrosion lane's archive swap (NanoRosRuntimeCrate.cmake).
    set(_nros_link_umbrella FALSE)
    if(NROS_WS_RUST_NODE_DIRS)
        set(_nros_link_umbrella TRUE)
    endif()

    if(_nros_link_umbrella)
        include("${NROS_REPO_DIR}/cmake/NanoRosRuntimeCrate.cmake")
        set(NROS_REPO_DIR "${NROS_REPO_DIR}")
        # Backend key for the umbrella's force-link anchor (zenoh/xrce bundle a Rust rlib).
        if(CONFIG_NROS_RMW_XRCE)
            set(_umb_backend "xrce")
        elseif(CONFIG_NROS_RMW_CYCLONEDDS)
            set(_umb_backend "cyclone")
        else()
            set(_umb_backend "zenoh")
        endif()
        # Issue 2010 -- and the image's panic ending. `_nros_panic_suffix` is
        # passed beside the feature STRINGS, not in them (above), and the
        # umbrella's nros-cpp dep is `default-features = false`, so without it
        # the one archive this image links had no handler at all once
        # phase-359 W10 stage C took `std` (and libstd's handler) away. The
        # cmake lane's umbrella appends the same feature
        # (`NanoRosRuntimeCrate.cmake`, `nros_panic_policy_feature`).
        string(REPLACE "," ";" _umb_feats "${_nros_cpp_features}${_nros_panic_suffix}")
        nros_write_runtime_umbrella_crate(
            OUT_DIR      "${CMAKE_BINARY_DIR}/nros_ws_runtime"
            BACKEND      "${_umb_backend}"
            NODE_DIRS    ${NROS_WS_RUST_NODE_DIRS}
            CPP_FEATURES ${_umb_feats})
        nros_cargo_build(
            PACKAGE       nros_ws_runtime
            MANIFEST_PATH "${CMAKE_BINARY_DIR}/nros_ws_runtime/Cargo.toml"
        )
        # Headers (nros-c / nros-cpp build.rs byproducts) must be ready before the umbrella
        # build's TUs / the entry TU compile.
        add_dependencies(nros_ws_runtime_cargo_build nros_cpp_cargo_build)
        if(TARGET nros_c_cargo_build)
            add_dependencies(nros_ws_runtime_cargo_build nros_c_cargo_build)
        endif()
        add_dependencies(app nros_ws_runtime_cargo_build)
        zephyr_library_link_libraries(nros_ws_runtime_cargo)
    else()
        # issue 0734 — link nros-cpp ONLY. `libnros_cpp.a` is a `staticlib`
        # whose crate DEPENDS on nros-c (`nros-cpp/Cargo.toml:227`), and a
        # staticlib bundles its ENTIRE dependency closure — so it already
        # carries every C-ABI symbol `libnros_c.a` exports, `rclc_log_emit`
        # included. Linking both therefore links the shared closure TWICE.
        #
        # That is not free: the two archives are separate cargo builds with
        # different `-C metadata`, so `nros-rmw-zenoh`'s statics do not even
        # collide — the linker allocates both copies. Measured on
        # mr_canhubk3/s32k344 (320 KiB SRAM):
        #
        #   0x20474cf1 0x20000 libnros_c.a  (…Cs*ewqHElJteY4*…SUBSCRIBER_BUFFERS)
        #   0x2049ccfb 0x20000 libnros_cpp.a(…Cs*hvwoP2UscId*…SUBSCRIBER_BUFFERS)
        #
        # ~195 KiB of duplicated `.bss`, and the subscriber ring state
        # (SUBSCRIBER_BUFFERS / NEXT_BUFFER_INDEX / OVERFLOW_DROPS) present in
        # two divergent copies.
        #
        # The Phase 168.X comment above still explains why nros-c is BUILT here
        # — nros-cpp compiles against its generated headers — and that stays.
        # Its further claim, that the log glue "ships only with libnros_c.a" and
        # so the archive must also be LINKED, is no longer true: verified with
        # `nm` on both archives, `rclc_log_emit` is defined in each, and of the
        # 427 symbols present in libnros_c.a but not libnros_cpp.a, ZERO are
        # non-mangled C ABI — they are Rust internals whose names differ only by
        # `-C metadata`.
        zephyr_library_link_libraries(nros_cpp_cargo)
    endif()

    # issue 1636 — no standalone `nros-rmw-zenoh-staticlib` here either:
    # `nros-cpp`'s `rmw-zenoh-cffi` feature carries `dep:nros-rmw-zenoh`, so
    # `libnros_cpp.a` holds the backend (see the C-API branch above).

    # Phase 160.A — same register-stub emission as the C-API branch
    # above. C++ apps call `nros_cpp_init` which internally invokes
    # `nros_app_register_backends`; without the strong def the weak
    # no-op fires and `default_vtable() -> InvalidArgument` surfaces
    # as `rclc_support_init_named(...) -> -3`.
    if(CONFIG_NROS_RMW_XRCE)
        set(_nros_cpp_rmw_name "xrce")
    elseif(CONFIG_NROS_RMW_ZENOH)
        set(_nros_cpp_rmw_name "zenoh")
    elseif(CONFIG_NROS_RMW_CYCLONEDDS)
        set(_nros_cpp_rmw_name "cyclonedds")
    endif()
    if(_nros_cpp_rmw_name)
        set(_nros_cpp_app_register_stub "${CMAKE_BINARY_DIR}/nros_app_register_backends.c")
        file(WRITE "${_nros_cpp_app_register_stub}"
"/* Phase 160.A auto-generated by zephyr/CMakeLists.txt (CPP API). */\n\
extern int nros_rmw_${_nros_cpp_rmw_name}_register(void);\n\
void nros_app_register_backends(void) {\n\
    (void)nros_rmw_${_nros_cpp_rmw_name}_register();\n\
}\n")
        zephyr_library_sources("${_nros_cpp_app_register_stub}")
    endif()
endif()

# =============================================================================
# Rust API path: bridge Kconfig → Cargo env vars
# =============================================================================

if(CONFIG_NROS_RUST_API)
    nros_set_cargo_env_from_kconfig()

    # Issue 2359: a Rust entry registers its nodes on Zephyr's MAIN thread,
    # the Rust API's registration frames are deep, and an overflow halts the
    # image with nothing on the console. A REFUSAL at configure, against the
    # board's measured floor (phase-557 W10, cmake/NanoRosStackFloor.cmake).
    set(_nros_rm_board "")
    foreach(_fact IN LISTS NROS_BOARD_FACTS_ENV)
        if(_fact MATCHES "^NROS_BOARD=(.+)$")
            set(_nros_rm_board "${CMAKE_MATCH_1}")
        endif()
    endforeach()
    nros_stack_floor_zephyr_rust_main(BOARD "${_nros_rm_board}"
        BRINGUP "${NROS_IMAGE_SYSTEM_DIR}")

    # Issue 0155 (Phase 160.A sibling) — pure-Rust images need the same
    # strong `nros_app_register_backends` stub the C/C++ branches emit:
    # `nros::zephyr_component_main!` calls the hook before `Executor::open`
    # (Rust `.init_array` ctors don't run on Zephyr, and only the C/C++
    # `nros_cpp_init` path used to call it — a Rust-only image reached
    # open with no backend registered → Transport(ConnectionFailed)).
    # Skip when a C/C++ branch already emitted the stub (same file path).
    if(NOT CONFIG_NROS_C_API AND NOT CONFIG_NROS_CPP_API)
        set(_nros_rust_rmw_name "")
        if(CONFIG_NROS_RMW_XRCE)
            set(_nros_rust_rmw_name "xrce")
        elseif(CONFIG_NROS_RMW_ZENOH)
            set(_nros_rust_rmw_name "zenoh")
        elseif(CONFIG_NROS_RMW_CYCLONEDDS)
            set(_nros_rust_rmw_name "cyclonedds")
        endif()
        if(_nros_rust_rmw_name)
            set(_nros_rust_app_register_stub
                "${CMAKE_BINARY_DIR}/nros_app_register_backends.c")
            # WEAK reference (unlike the C/C++ branch): a pure-Rust app crate
            # does not link libnros_c.a, and its `rmw-<x>` cargo features are
            # inert markers (#60 T5) — for zenoh no TU in the image defines
            # `nros_rmw_zenoh_register` (cyclonedds gets it from the module's
            # C++ lib). A strong extern made every pure-Rust zenoh image a
            # LINK error (issue 0163). With the weak guard the image links and
            # `Executor::open` fails loudly at runtime until the backend-dep
            # decision in 0163 lands.
            #
            # Issue 2354 -- EXCEPT Cyclone. Its register entry is defined in this
            # module's own library whenever CONFIG_NROS_RMW_CYCLONEDDS is set
            # (`nros_zephyr_configure_rmw_cyclonedds` compiles `vtable.cpp`), and
            # that library is an ARCHIVE: a weak undefined reference never pulls
            # a member out of one, so the guard was always false and the
            # registry stayed empty (measured: `libnros.a` defined the symbol,
            # `zephyr.exe` did not). A strong reference is what extracts it.
            if(_nros_rust_rmw_name STREQUAL "cyclonedds")
                file(WRITE "${_nros_rust_app_register_stub}"
"/* Issue 0155 auto-generated by zephyr/CMakeLists.txt (RUST API).
 * Strong: the definition is in this module's library (issue 2354). */
extern int nros_rmw_cyclonedds_register(void);
void nros_app_register_backends(void) {
    (void)nros_rmw_cyclonedds_register();
}
")
            else()
                file(WRITE "${_nros_rust_app_register_stub}"
"/* Issue 0155 auto-generated by zephyr/CMakeLists.txt (RUST API). */
extern int nros_rmw_${_nros_rust_rmw_name}_register(void) __attribute__((weak));
void nros_app_register_backends(void) {
    if (nros_rmw_${_nros_rust_rmw_name}_register) {
        (void)nros_rmw_${_nros_rust_rmw_name}_register();
    }
}
")
            endif()
            zephyr_library_sources("${_nros_rust_app_register_stub}")
        endif()
    endif()
endif()

# RFC-0085 D14 — Kconfig above is the MECHANISM; when this application belongs
# to a nano-ros workspace its `[image.*]` is a second answer to the same
# question, and the two must not disagree silently. A plain Zephyr app is in no
# workspace, and this is a no-op for it.
#
# LAST, not beside the RMW block it checks: the nros CLI is resolved by
# `nros_generate_interfaces.cmake`, included further down, so a call up there
# found no CLI and returned having checked nothing — silently, because a
# missing CLI must never fail a build that was not asking it anything.
# `_nros_kconfig_rmw` is captured where the choice is made and read here.
# `NanoRosCodegenCore.cmake` supplies `nros_resolve_cli`, which the check uses
# when no lane has already populated a tool cache var.
include("${NROS_REPO_DIR}/cmake/NanoRosCodegenCore.cmake")
include("${NROS_REPO_DIR}/cmake/NanoRosImageAgreement.cmake")
nros_check_image_agreement(KCONFIG_RMW "${_nros_kconfig_rmw}")
# Issue 1707 -- the query above plans the whole workspace and so rewrites a
# generated application whose declaration moved, AFTER this configure read it.
# Refuse such a configure at the end of the top-level directory (the module is
# processed inside `find_package(Zephyr)`, so the top level is still open).
nros_defer_generated_app_check()

# Issue 1653 (west half) -- the Cyclone facts the image's sizing descriptor
# states (`[target] heap_budget_bytes`, `[types]`) reach the C++ TUs this
# module compiles into `nros`, as they reach `nros_rmw_cyclonedds` on the cmake
# road. The descriptor is the one this configure names to CARGO, which the
# entry copies to `west-cargo.toml` LATER in this configure -- so the read is
# deferred to the end of the top-level directory, after that copy (phase-530
# W7: it was read here, from the previous configure's copy, and issue 0991's
# fixed point paid a pass to catch up). The C++ and Rust halves of one image
# read one file.
if(CONFIG_NROS_RMW_CYCLONEDDS)
    nros_sizing_descriptor_west_apply_cyclonedds_deferred(nros)
endif()

# Issue 2400 W4 -- the main stack against the floor this image's own frames
# need (cmake/NanoRosStackFloor.cmake): checked after `zephyr_final` links,
# failing only an image with a measured [[allowance]] row.
set(_nros_sf_board "")
foreach(_fact IN LISTS NROS_BOARD_FACTS_ENV)
    if(_fact MATCHES "^NROS_BOARD=(.+)$")
        set(_nros_sf_board "${CMAKE_MATCH_1}")
    endif()
endforeach()
set(_nros_sf_rmw "")
if(CONFIG_NROS_RMW_XRCE)
    set(_nros_sf_rmw "xrce")
elseif(CONFIG_NROS_RMW_ZENOH)
    set(_nros_sf_rmw "zenoh")
elseif(CONFIG_NROS_RMW_CYCLONEDDS)
    set(_nros_sf_rmw "cyclonedds")
endif()
# A Rust entry's main thread enters at `rust_main`; a C/C++ one at `main`.
if(CONFIG_NROS_RUST_API AND NOT CONFIG_NROS_C_API AND NOT CONFIG_NROS_CPP_API)
    set(_nros_sf_root rust_main)
else()
    set(_nros_sf_root main)
endif()
nros_stack_floor_zephyr_check(BOARD "${_nros_sf_board}" RMW "${_nros_sf_rmw}"
    ROOT "${_nros_sf_root}" BRINGUP "${NROS_IMAGE_SYSTEM_DIR}")

endif() # CONFIG_NROS
