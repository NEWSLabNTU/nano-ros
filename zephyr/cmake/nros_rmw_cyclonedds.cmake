# FILE scope: an include() inside the function below would resolve
# CMAKE_CURRENT_LIST_DIR against its caller.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosLocate.cmake")

function(nros_zephyr_configure_rmw_cyclonedds)
# RFC-0071 D10 (phase-506 W3) — Cyclone's own domain knob, mapped onto the
# `NROS_ENTRY_DOMAIN_ID` role `entry_config.h` reads. It defaults to
# `NROS_DOMAIN_ID`, so this is the same value unless an image sets it apart on
# purpose (issue 0161's split-brain rule stays in `NanoRosDomainAgreement`).
if(DEFINED CONFIG_NROS_CYCLONEDDS_DOMAIN_ID)
    zephyr_compile_definitions("NROS_ENTRY_DOMAIN_ID=${CONFIG_NROS_CYCLONEDDS_DOMAIN_ID}")
endif()

# -------------------------------------------------------------------------
# Cyclone DDS RMW backend — Phase 117 + ASI Phase 1D
# -------------------------------------------------------------------------
# Compiles the pinned Cyclone DDS submodule (tag 0.10.5) plus the
# standalone nros-rmw-cyclonedds C++ register glue directly into the
# Zephyr app library. No nros-rmw-cyclonedds CMake subproject step —
# the standalone project at packages/rmw/cyclonedds/nros-rmw-cyclonedds/ is a
# POSIX-host build path; we replicate the relevant compile here.
#
# Foundation only. Iteration items deferred to first real build:
#   - platform-shim audit (getifaddrs, pthread_setname_np, IGMP) in
#     nros_platform_zephyr_shims.c
#   - L4 wait_for_network hookup (zpico_zephyr helper, like dust-dds)
#   - link-time symbol gap fixes
#   - ROM/RAM trimming for S32Z

# The Cyclone tree through the one ladder (RFC-0103 D4, issue 1767 item 3) —
# the `[source.cyclonedds-src]` row the cargo lane's cyclonedds-sys and the
# cmake road's nros-rmw-provision.cmake also ask, so `$CYCLONEDDS_SOURCE_DIR`
# (re-rooted, issue 1280) reaches this road too instead of being ignored here.
# A CHECKOUT source (Zephyr patches it in place), so the ladder still answers
# the submodule by default — and an override tree must carry the
# `scripts/zephyr/cyclonedds-zephyr-*-patch.sh` edits itself, since those patch
# the checkout copy. With no CLI the module answers nothing and this falls to
# the checkout's submodule.
nros_locate_source(CYCLONEDDS_DIR cyclonedds-src)
if(NOT CYCLONEDDS_DIR)
    set(CYCLONEDDS_DIR ${NROS_REPO_DIR}/third-party/dds/cyclonedds)
endif()
set(NROS_RMW_CDDS_DIR ${NROS_REPO_DIR}/packages/rmw/cyclonedds/nros-rmw-cyclonedds)

# Issue 3110 -- the installed-SDK remedy first: an installed SDK has no
# submodule to update, and `nros setup` is what fetches the source there.
if(NOT EXISTS ${CYCLONEDDS_DIR}/src/ddsrt/include/dds/config.h.in)
    message(FATAL_ERROR
        "Cyclone DDS source not found at ${CYCLONEDDS_DIR}. "
        "Run: nros setup --source cyclonedds-src "
        "(or `nros setup --workspace <ws>` for every source a workspace needs; "
        "in a nano-ros checkout, git submodule update --init third-party/dds/cyclonedds; "
        "or point CYCLONEDDS_SOURCE_DIR at a Cyclone tree. "
        "`nros locate cyclonedds-src --why` says which rung answered)")
endif()

# ---- dds/config.h shim --------------------------------------------------
# Cyclone's CMake normally generates dds/config.h via configure_file()
# after probing the host toolchain. Zephyr cross-builds can't run those
# probes, so a hand-rolled shim ships under zephyr/cyclonedds-config/.
# It is included by Cyclone source files via the standard "dds/config.h"
# path, so prepend our shim dir to the include search path.
zephyr_include_directories(${NROS_ZEPHYR_DIR}/cyclonedds-config)

# Force-include a Zephyr IPv4 compat header (NOT .S assembly — `-include`
# of a C header into asm breaks). Provides `struct ip_mreq` where Cyclone
# references it directly. Actual multicast joins go through the IGMP API
# in nros-platform-zephyr/src/net.c.
#
# Phase 180.A / phase-292 W2 (ASI wall #1) — scope the force-include to the
# nros library (where the cyclonedds TUs live) on EVERY Zephyr version, never
# globally:
#   * 4.x: a global zephyr_compile_options force-include also lands on
#     Zephyr's own heap_constants.c bootstrap TU, whose kernel.h pulls the
#     not-yet-generated <zephyr/heap_constants.h> (chicken-and-egg).
#   * 3.7: the global form poisons the GLOBAL interface with a genex whose
#     `$<OR:...,...>` carries a top-level COMMA — Zephyr 3.7's
#     llext-edk.cmake `$<JOIN:list,glue>` over the interface compile options
#     then fails to find its glue argument ("requires 2 comma separated
#     parameters, but got 1"), killing the GENERATE step for any consumer
#     app (ASI phase-3 W2 pin bump was the first to hit it; the llext-edk
#     custom command is evaluated even with CONFIG_LLEXT unset).
# Only the cyclonedds TUs need the header, and they all live in `nros`.
set(_nros_cdds_ipv4_compat
    "$<$<OR:$<COMPILE_LANGUAGE:C>,$<COMPILE_LANGUAGE:CXX>>:SHELL:-include ${NROS_ZEPHYR_DIR}/cyclonedds-config/zephyr_ipv4_compat.h>")
target_compile_options(nros PRIVATE ${_nros_cdds_ipv4_compat})

# Phase 11W.1 — Cyclone DDS atomics use unprefixed `asm
# volatile` in `ddsrt/atomics/gcc.h`. Zephyr's default -std=c11
# rejects the unprefixed keyword on strict toolchains
# (host-gcc on native_sim). `-fgnu-keywords` is C++-only;
# for C, the equivalent is a macro substitution to the
# always-accepted `__asm__` form.
zephyr_compile_options($<$<COMPILE_LANGUAGE:C>:-Dasm=__asm__>)

# Phase 11W.2 — `packages/rmw/cyclonedds/nros-rmw-cyclonedds/src/*.cpp`
# include `<cstdlib>` / `<cstring>` etc. Zephyr's
# `lib/cpp/minimal/include` only ships `<cstddef>` / `<cstdint>`
# / `<new>`. Project ships compat shims at `zephyr/cxx-compat/`
# — same shims `nros-cpp` uses. Prepend so cyclonedds C++ TUs
# find them.
zephyr_include_directories(${NROS_ZEPHYR_DIR}/cxx-compat)

# ---- Cyclone DDS sources -----------------------------------------------
# ddsrt: platform-abstraction layer. Top-level .c files plus per-feature
# POSIX backends (sockets / threads / sync / time / heap / etc.).
file(GLOB _cdds_ddsrt_top   ${CYCLONEDDS_DIR}/src/ddsrt/src/*.c)
file(GLOB _cdds_ddsrt_posix ${CYCLONEDDS_DIR}/src/ddsrt/src/*/posix/*.c)

# Drop POSIX TUs that reference symbols Zephyr does NOT provide. The
# `DDSRT_HAVE_*` undef'd in cyclonedds-config/dds/config.h only gate
# *call sites* in headers + top-level TUs; the per-feature posix/*.c
# bodies are still unconditional and would fail to link.
#   - ifaddrs/posix/ifaddrs.c    → getifaddrs / struct ifaddrs (absent)
#   - dynlib/posix/dynlib.c      → dlopen / dlsym / dlerror (no libdl)
#   - random/posix/random.c      → fopen("/dev/urandom") — replaced by
#     the Zephyr-specific ddsrt_prng_makeseed override under
#     zephyr/cyclonedds-zephyr/random_zephyr.c.
#   - process/posix/process.c    → fopen("/proc/self/cmdline") in
#     ddsrt_getprocessname(), which aborts through Zephyr fs_open()
#     when no filesystem is mounted.
#   - sockets/posix/gethostname.c → empty under DDSRT_HAVE_GETHOSTNAME=0
#     but drop for clarity.
#   - filesystem/posix/filesystem.c → DDSRT_HAVE_FILESYSTEM=0 in config.h
#     but the body references DDSRT_FILESEPCHAR / ddsrt_dir_handle_t
#     unconditionally; drop to avoid build errors.
#   - environ/posix/environ.c → setenv / unsetenv, which Zephyr's libc declares
#     only behind CONFIG_POSIX_API; implicit decls are an ERROR on the gcc 14
#     the SDK ships, so this TU could not compile at all (issue 0590). Replaced
#     rather than fixed by enabling the POSIX surface: that surface is pooled
#     (issues 0371/0496) and is what the native sync backend below exists to
#     stop depending on.
#   - sync/posix/sync.c → replaced by the Zephyr-native backend, which is the
#     whole point of issue 0496: Zephyr's pthread mutexes and condvars come from
#     fixed static pools, so cyclone's per-entity locks turned graph size into a
#     compile-time RAM constant. The replacement embeds k_mutex / k_condvar in
#     the entity instead. DDSRT_WITH_ZEPHYR in cyclonedds-config/dds/config.h
#     picks the matching TYPES from ddsrt/sync/zephyr.h; both halves must move
#     together or the struct layouts disagree.
list(REMOVE_ITEM _cdds_ddsrt_posix
    ${CYCLONEDDS_DIR}/src/ddsrt/src/ifaddrs/posix/ifaddrs.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/dynlib/posix/dynlib.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/process/posix/process.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/random/posix/random.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/sockets/posix/gethostname.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/filesystem/posix/filesystem.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/sync/posix/sync.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/environ/posix/environ.c
)

# Zephyr replacement TUs for the dropped POSIX bodies above.
set(_cdds_zephyr_overrides
    # issue 0496 — k_mutex / k_condvar in place of the pooled pthread objects.
    # Lives in the cyclonedds fork rather than here, alongside its sibling ports
    # (posix / freertos / threadx / windows), because it implements a ddsrt
    # backend rather than patching around one.
    ${CYCLONEDDS_DIR}/src/ddsrt/src/sync/zephyr/sync.c
    # issue 0590 — no process environment exists on a Zephyr image (nros bakes
    # locator/domain/node at build time), so this reports NOT_FOUND and accepts
    # writes without storing. See the TU for why OK beats an error here.
    ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/environ_zephyr.c
    ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/random_zephyr.c
    ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/process_zephyr.c
    # SHM stub fns — original ddsi_shm_transport.c dropped under
    # DDS_HAS_SHM=0 but downstream headers still publicly DDS_EXPORT
    # iox_sub_context_*() / shm_{lock,unlock}_iox_sub(). Stub bodies
    # satisfy the linker; never called at runtime.
    ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/shm_stubs.c
    # (nothrow_tag.cpp is appended below, conditionally.)
    # Phase 11W.4 — link-time stubs for the residual unreferenced
    # symbols (ddsi_vnet_init / ddsrt_getifaddrs / IN_MULTICAST
    # macro define). Most of the original 88 undef-references
    # disappeared once `DDS_HAS_*` was switched from `=0` to
    # leave-undefined; only these three needed explicit stubs.
    ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/link_stubs.c
)
# Phase 171.0.c — Zephyr's MINIMAL C++ runtime defines the nothrow
# new/delete overloads itself but leaves the `std::nothrow` tag object
# unresolved on AArch64 FVP, so a tag-only TU supplies it (not the old Phase
# 11W.3 operator override, which collides with Zephyr's cpp_new.cpp).
#
# Only when the C++ library does not already define it. An image that selects
# the FULL libstdc++ (`CONFIG_GLIBCXX_LIBCPP=y`) gets the tag from
# `libstdc++.a(new_handler.o)`, and supplying a second one fails the link with
# `multiple definition of 'std::nothrow'` — which is what the realtime-cpp FVP
# image (`fvp_entry`) did, unseen, because the FVP lanes skipped (phase-477).
if(NOT CONFIG_GLIBCXX_LIBCPP)
    list(APPEND _cdds_zephyr_overrides
        ${NROS_ZEPHYR_DIR}/cyclonedds-zephyr/nothrow_tag.cpp)
endif()

# ddsi: protocol engine. ddsc: public C API. `.part.c` files
# are partials meant to be #include'd from sibling TUs, not
# compiled directly — drop them from the source list.
file(GLOB _cdds_ddsi ${CYCLONEDDS_DIR}/src/core/ddsi/src/*.c)
file(GLOB _cdds_ddsc ${CYCLONEDDS_DIR}/src/core/ddsc/src/*.c)
list(FILTER _cdds_ddsi EXCLUDE REGEX "\\.part\\.c$")
list(FILTER _cdds_ddsc EXCLUDE REGEX "\\.part\\.c$")
# Security TUs depend on dds/security/core/* headers that come from
# the security plugin tree we don't compile (DDS_HAS_SECURITY=0).
# Drop matching ddsi sources.
list(FILTER _cdds_ddsi EXCLUDE REGEX "ddsi_(security|handshake|omg_security)[^/]*\\.c$")
# ddsi_vnet.c (virtual-network locator transport) uses POSIX
# `struct sockaddr::sa_data` which Zephyr's `struct sockaddr`
# renames to `data`. We don't use vnet transport on the embedded
# path; drop the TU.
list(FILTER _cdds_ddsi EXCLUDE REGEX "ddsi_vnet\\.c$")
# ddsi_shm_transport.c is the SHM (iceoryx) data-plane impl —
# uses real `iox_chunk_header_t`, `AllocationResult_*`,
# `Iceoryx_LogLevel_*` types our stubs don't define. Drop entirely
# under DDS_HAS_SHM=0; call sites guarded internally.
list(FILTER _cdds_ddsi EXCLUDE REGEX "ddsi_shm_transport\\.c$")
# ddsc/src/shm_monitor.c — SHM data-plane monitor; uses real
# iceoryx storage / event / result types. Drop under DDS_HAS_SHM=0.
list(FILTER _cdds_ddsc EXCLUDE REGEX "shm_monitor\\.c$")

# Issue 1633 — the ddsrt heap is the nano-ros platform FUNNEL here too, as it
# is on the cmake road (`ProvideCycloneDDS.cmake`, issue 0832). The glob above
# picks up `heap/posix/heap.c` (libc malloc); without the switch that file was
# live and every ddsrt allocation went to picolibc's arena
# (`CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE`) while Rust and zenoh-pico in the
# same image used the nros heap (`CONFIG_NROS_MEMORY_HEAP_BYTES`): two heaps,
# two budgets, only one in the boot record. With the switch the posix TU
# compiles out and `heap/nros/heap.c` routes ddsrt_{malloc,calloc,realloc,
# free} onto `nros_platform_{alloc,realloc,dealloc}` (`platform.c`'s
# funnel — its exhaustion report, boot record and fatal hook included).
# The define is read by the heap TUs only, so it is scoped to them rather
# than put on the whole `nros` library. Both producers of the switch are
# held to it by `check-ddsrt-funnel-producers`.
set(_cdds_ddsrt_heap_funnel
    ${CYCLONEDDS_DIR}/src/ddsrt/src/heap/nros/heap.c
    ${CYCLONEDDS_DIR}/src/ddsrt/src/heap/posix/heap.c
)
set_source_files_properties(${_cdds_ddsrt_heap_funnel}
    PROPERTIES COMPILE_DEFINITIONS NROS_DDSRT_PLATFORM_FUNNEL)

zephyr_library_sources(
    ${_cdds_ddsrt_top}
    ${_cdds_ddsrt_posix}
    ${CYCLONEDDS_DIR}/src/ddsrt/src/heap/nros/heap.c
    ${_cdds_zephyr_overrides}
    ${_cdds_ddsi}
    ${_cdds_ddsc}
)

zephyr_include_directories(
    ${CYCLONEDDS_DIR}/src/ddsrt/include
    ${CYCLONEDDS_DIR}/src/core/include
    ${CYCLONEDDS_DIR}/src/core/ddsc/include
    ${CYCLONEDDS_DIR}/src/core/ddsi/include
    # Private headers (sockets_priv.h, threads_priv.h) live alongside
    # their corresponding .c files in ddsrt's src/ tree and are
    # included via `"name.h"` from sibling TUs. Expose the dir.
    ${CYCLONEDDS_DIR}/src/ddsrt/src
    # Private headers in ddsc src tree (dds__alloc.h, dds__entity.h, ...)
    ${CYCLONEDDS_DIR}/src/core/ddsc/src
)

# Trim Cyclone optional features that drag in host-toolchain deps.
# IMPORTANT: Cyclone checks these with a mix of `#ifdef
# DDS_HAS_*` (defined-check) AND `#if DDS_HAS_*` (value-check).
# Per-symbol policy:
#   - SECURITY / SHM / TYPE_DISCOVERY / TOPIC_DISCOVERY:
#     UNDEFINED. `#ifdef`-gated; falls through to inline
#     no-op / error-returning stubs. Avoids 80+ link-time
#     undefined references from security_check_* /
#     iox_pub_* / etc. (Phase 11W.4).
#   - NETWORK_PARTITIONS: DEFINED (no value).
#     `free_config_networkpartition_addresses` is compiled
#     UNCONDITIONALLY in q_init.c, but its body references
#     `struct ddsi_config_networkpartition_listelem` which
#     is itself `#ifdef`-gated. Mismatch in upstream Cyclone;
#     defining the macro keeps the struct visible.
zephyr_compile_definitions(
    DDS_HAS_NETWORK_PARTITIONS
    DDS_HAS_TYPE_DISCOVERY
    DDS_HAS_TOPIC_DISCOVERY
)

# Phase 11W.4 — IN_MULTICAST macro provided via the
# `zephyr_ipv4_compat.h` force-include header instead of
# cmake `-D` (cmake refuses function-style macro defines).

# Zephyr POSIX doesn't expose `INADDR_LOOPBACK`. Cyclone's
# `ddsrt/src/sockets.c` uses it unconditionally for IPv4
# loopback compare. Provide the canonical value via -D so
# the TU compiles without patching upstream.
zephyr_compile_definitions(INADDR_LOOPBACK=0x7f000001UL)

# More Zephyr POSIX gaps Cyclone hits unconditionally:
#   - MAXTHREADNAMESIZE: pthread_setname_np max bytes (Linux=16, BSD=64).
#   - SIG_BLOCK / SIG_SETMASK: pthread_sigmask flags. Zephyr's
#     POSIX_SIGNAL_GROUP defines them; if not built in, fall back
#     to canonical Linux values (no-op at runtime since
#     pthread_sigmask is a no-op stub under Zephyr without signals).
#   - IFF_UP / IFF_LOOPBACK / IFF_MULTICAST: net iface flags from
#     <net/if.h>. Cyclone's ddsi_ownip.c references them; provide
#     canonical Linux values.
zephyr_compile_definitions(
    MAXTHREADNAMESIZE=64
    IFF_UP=0x1
    IFF_LOOPBACK=0x8
    IFF_POINTOPOINT=0x10
    IFF_MULTICAST=0x1000
    # POSIX signal flags absent from Zephyr's minimal POSIX.
    # pthread_sigmask is a no-op stub under Zephyr without signals,
    # so the value doesn't matter at runtime; just need to compile.
    SIG_BLOCK=0
    SIG_UNBLOCK=1
    SIG_SETMASK=2
    # Multicast socket-option constants. Zephyr's zsock layer ≤3.5
    # doesn't expose these via <zephyr/posix/sys/socket.h>; values
    # match Linux. ddsi_udp.c's setsockopt calls will fail at
    # runtime (Zephyr returns -ENOPROTOOPT) — Cyclone treats those
    # failures as non-fatal warnings on most paths. For actual SPDP
    # multicast joins, use the Cyclone XML's <General><MulticastRecvNetworkInterfaceAddresses>
    # or fall back to the nros-platform-zephyr IGMP path.
    IP_MULTICAST_IF=32
    IP_MULTICAST_TTL=33
    IP_MULTICAST_LOOP=34
    IP_ADD_MEMBERSHIP=35
    IP_DROP_MEMBERSHIP=36
)

# ---- nros-rmw-cyclonedds C++ register glue ------------------------------
# Phase 172.K — generate the rmw_dds_common ParticipantEntitiesInfo
# descriptor + register TU that src/graph.cpp (177.36 ros_discovery_info)
# needs. The standalone CMakeLists does this via the TypeSupport helper;
# the Zephyr direct-compile path GLOBs src/*.cpp (now including graph.cpp),
# so it must run the same idlc codegen and add the generated header dir to
# the include path — else graph.cpp fails on
# `#include "rmw_dds_common_graph.h"`. The helper has no imported
# CycloneDDS::ddsc target on embedded, so pre-set IDLC_EXECUTABLE (the host
# idlc built by `just cyclonedds setup`).
# Resolve a host idlc (priority): explicit IDLC_EXECUTABLE env override,
# the `nros setup` SDK store ($NROS_HOME/sdk or ~/.nros/sdk →
# cyclonedds/<ver>/bin), host PATH (e.g. a ROS 2 install), then the
# legacy in-tree build dirs. The retired Phase 140 `build/install`
# prefix is only a last-resort hint.
if(DEFINED ENV{IDLC_EXECUTABLE} AND EXISTS "$ENV{IDLC_EXECUTABLE}")
    set(NROS_HOST_IDLC "$ENV{IDLC_EXECUTABLE}" CACHE FILEPATH "host Cyclone idlc")
else()
    # phase-365 W3b — the PINNED cyclonedds, not whatever versions are installed.
    #
    # This globbed `<store>/cyclonedds/*/bin` and handed every match to HINTS,
    # so a second installed version could supply `idlc` — a search over a store
    # SHARED between checkouts answering a pin that is PER-PROJECT. Same shape
    # that resolved Corrosion wrongly 155 times in one configure (issue 0625),
    # and here it selects the IDL compiler that emits type-support, which is
    # exactly the museum-compiler failure the comment below already describes.
    set(_nros_idlc_store_hints "")
    # Issue 0754 — reuse the CLI the build already resolved, in the same
    # rung order the codegen tool itself uses (west `-D` pre-set → Kconfig
    # → cached resolution), and only then fall back to a PATH search. The
    # old unconditional `find_program(nros)` was a SECOND, independent
    # discovery: a consumer that handed the build an explicit CLI still
    # needed `nros` on PATH for this rung, and a DIFFERENT `nros` on PATH
    # (stale ~/.nros/bin copy — the 0663/0625 shadowing class) could give
    # the store lookup an answer that disagrees with the tool the build
    # was told to use. One resolution, one answer.
    #
    # Note the rungs are consulted directly rather than calling
    # `_nros_resolve_codegen_tool()`: this function runs BEFORE the
    # interface generator is included (zephyr/CMakeLists.txt:132 vs 231),
    # and the resolver FATALs when it finds nothing — the store rung must
    # instead degrade to its host-idlc fallback.
    set(_NROS_CLI_IDLC "")
    foreach(_cand
        "${_NROS_ZEPHYR_CODEGEN_TOOL}"
        "${_NANO_ROS_CODEGEN_TOOL}"
        "${CONFIG_NROS_CODEGEN_TOOL}")
        if(NOT _cand STREQUAL "" AND EXISTS "${_cand}")
            set(_NROS_CLI_IDLC "${_cand}")
            break()
        endif()
    endforeach()
    if(_NROS_CLI_IDLC STREQUAL "")
        # Issue 0726 — a distinct CACHE name, because `find_program` is a NO-OP
        # when a variable of that name is already defined and `_NROS_CLI_IDLC`
        # was set to "" ten lines up. Spelled `find_program(_NROS_CLI_IDLC nros)`
        # this rung never ran, so a build whose CLI was only on PATH fell
        # through to the host-idlc search — reaching exactly the FATAL_ERROR the
        # comment above describes, "advising three remedies that were all
        # already satisfied".
        # Issue 1880 — through the shared resolver, whose checkout rung answers
        # before PATH (a linked worktree's PATH names the parent's `nros`).
        include("${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../cmake/NanoRosCli.cmake")
        nros_resolve_cli(_NROS_CLI_IDLC_FOUND CONTEXT "cyclonedds idlc" OPTIONAL)
        if(_NROS_CLI_IDLC_FOUND)
            set(_NROS_CLI_IDLC "${_NROS_CLI_IDLC_FOUND}")
        endif()
    endif()
    if(_NROS_CLI_IDLC)
        # WORKING_DIRECTORY, and it is load-bearing: `nros dev sdk path` reads
        # `nros-sdk-index.toml` relative to the CURRENT DIRECTORY, and cmake
        # runs this from the BUILD dir, where there is no index. The command
        # then exits 1 with `failed to read SDK index nros-sdk-index.toml`,
        # `ERROR_QUIET` swallowed the sentence, the store hints stayed empty,
        # and the search fell through to a host PATH that has no idlc either —
        # ending in a FATAL_ERROR advising three remedies that were all already
        # satisfied. `NanoRosCorrosion.cmake` has always passed one; this site
        # and the riscv64-threadx toolchain did not.
        execute_process(
            COMMAND "${_NROS_CLI_IDLC}" dev sdk path cyclonedds
            WORKING_DIRECTORY "${NROS_REPO_DIR}"
            OUTPUT_VARIABLE _nros_cyclone_dir OUTPUT_STRIP_TRAILING_WHITESPACE
            ERROR_VARIABLE _nros_cyclone_err RESULT_VARIABLE _nros_cyclone_rc)
        if(_nros_cyclone_rc EQUAL 0 AND IS_DIRECTORY "${_nros_cyclone_dir}/bin")
            set(_nros_idlc_store_hints "${_nros_cyclone_dir}/bin")
        else()
            # Say so. A store lookup that fails silently is indistinguishable
            # from a store that has nothing, and only one of those is worth
            # acting on (issues 0500, 0625).
            # rc=0 with no `bin/` is the store naming where cyclonedds WOULD
            # live, not having it — the live-peer lane printed `(rc=0: )` for
            # exactly that and named no path. Say which path was empty.
            string(STRIP "${_nros_cyclone_err}" _nros_cyclone_err)
            message(STATUS
                "nano-ros: SDK store has no usable cyclonedds "
                "(rc=${_nros_cyclone_rc}: ${_nros_cyclone_err}; "
                "no bin/ under '${_nros_cyclone_dir}'); "
                "falling back to PATH for idlc")
        endif()
    endif()
    # issue 0325 — HINTS are searched BEFORE the host PATH, PATHS after. The
    # comment above documents "SDK store, host PATH …, then the legacy in-tree
    # build dirs … only a last-resort hint", but all four were in HINTS, so a
    # stale Phase-140-era in-tree idlc shadowed a fresh ROS 2 / SDK one and
    # emitted type-support from a museum compiler (the
    # `find_descriptor() -> nullptr` class). Store stays in HINTS; the retired
    # build dirs move to PATHS so they really are last resort.
    find_program(NROS_HOST_IDLC
        NAMES idlc
        HINTS
            ${_nros_idlc_store_hints}
        PATHS
            "${NROS_REPO_DIR}/build/cyclonedds/bin"
            "${NROS_REPO_DIR}/build/install/bin"
        DOC "host Cyclone idlc (graph-types codegen)")
endif()
if(NOT NROS_HOST_IDLC)
    message(FATAL_ERROR
        "host Cyclone idlc not found.\n"
        "  searched: SDK store hints [${_nros_idlc_store_hints}], host PATH, "
        "then ${NROS_REPO_DIR}/build/{cyclonedds,install}/bin\n"
        "  An EMPTY store-hints list above means the store was never "
        "consulted, not that it is empty — `nros dev sdk path cyclonedds` reads "
        "the index from the CURRENT directory, so it fails when run from a "
        "build dir.\n"
        "  Remedies: install ROS 2 (idlc on PATH), run "
        "`nros setup <board> --rmw cyclonedds`, or set IDLC_EXECUTABLE.")
endif()
set(IDLC_EXECUTABLE "${NROS_HOST_IDLC}"
    CACHE FILEPATH "host Cyclone idlc (graph-types codegen)" FORCE)
list(APPEND CMAKE_MODULE_PATH "${NROS_RMW_CDDS_DIR}/cmake")
include(NrosRmwCycloneddsTypeSupport)
set(_nros_graph_types_dir "${CMAKE_CURRENT_BINARY_DIR}/nros-graph-types")
nros_rmw_cyclonedds_idlc_compile(_nros_graph_desc_srcs
    IDL_FILE   "${NROS_RMW_CDDS_DIR}/src/idl/rmw_dds_common_graph.idl"
    OUTPUT_DIR "${_nros_graph_types_dir}"
    TYPE_NAME  "rmw_dds_common::msg::dds_::ParticipantEntitiesInfo_")
# GitHub #7351 -- the E2E companion message type, the backend's own copy,
# under its own symbol (see the IDL's header).
nros_rmw_cyclonedds_idlc_compile(_nros_companion_desc_srcs
    IDL_FILE   "${NROS_RMW_CDDS_DIR}/src/idl/std_msgs_uint8_multi_array.idl"
    OUTPUT_DIR "${_nros_graph_types_dir}"
    TYPE_NAME  "std_msgs::msg::dds_::UInt8MultiArray_")
set_source_files_properties(${_nros_companion_desc_srcs} PROPERTIES COMPILE_DEFINITIONS
    "std_msgs_msg_dds__UInt8MultiArray__desc=nros_rmw_cyclonedds_companion_desc")

file(GLOB _nros_cdds_cpp ${NROS_RMW_CDDS_DIR}/src/*.cpp)
zephyr_library_sources(${_nros_cdds_cpp} ${_nros_graph_desc_srcs} ${_nros_companion_desc_srcs})
zephyr_include_directories(
    ${NROS_RMW_CDDS_DIR}/include
    ${NROS_RMW_CDDS_DIR}/src
    ${NROS_REPO_DIR}/packages/core/nros-rmw-abi/include
    ${_nros_graph_types_dir}
)

# Flips the auto-register hook in packages/api/nros-cpp/include/rclcpp/node.hpp
# which calls nros_rmw_cyclonedds_register() inside nros::init().
#
# phase-484 W4 — no `NROS_CYCLONEDDS_DOMAIN_ID=` define: nothing compiled reads it
# (the domain reaches C through `NROS_ENTRY_DOMAIN_ID`, entry_config.h), and a
# define nobody reads is a second statement of the domain waiting to disagree.
zephyr_compile_definitions(
    NROS_RMW_CYCLONEDDS=1
)

# L4-readiness helper (same backend-agnostic helper dust-dds uses).
zephyr_library_sources(${NROS_REPO_DIR}/packages/rmw/zenoh/zpico-zephyr/src/zpico_zephyr.c)
zephyr_include_directories(
    ${NROS_REPO_DIR}/packages/rmw/zenoh/zpico-zephyr/include
    ${NROS_REPO_DIR}/packages/rmw/zenoh/zpico-sys/c/include
)

# ---- Phase 180.B — module exports for copy-out-clean examples ----------
# Examples must never walk the repo tree (`../../../..`) to find the
# Cyclone descriptor-codegen tooling. Export the host idlc, the
# descriptor-gen scripts dir, and the descriptor cmake helper dir as
# cache vars. An example then references only these names (no repo
# path): it `list(APPEND CMAKE_MODULE_PATH "${NROS_CYCLONE_CMAKE_DIR}")`
# and `include(NrosRmwCycloneddsTypeSupport)` by bare name. (A cache
# re-export of CMAKE_MODULE_PATH itself does NOT work — Zephyr's
# find_package sets a *normal* CMAKE_MODULE_PATH in the app scope that
# shadows the INTERNAL cache value, so the append must happen in the
# app scope.) NROS_REPO_DIR is the repo root here (set above).
set(NROS_CYCLONE_IDLC "${NROS_HOST_IDLC}"
    CACHE FILEPATH "host Cyclone idlc" FORCE)
set(NROS_CYCLONE_SCRIPTS_DIR "${NROS_REPO_DIR}/scripts/cyclonedds"
    CACHE PATH "cyclone descriptor-gen scripts")
set(NROS_CYCLONE_CMAKE_DIR "${NROS_RMW_CDDS_DIR}/cmake"
    CACHE PATH "nros-rmw-cyclonedds cmake helper dir")
list(APPEND CMAKE_MODULE_PATH "${NROS_CYCLONE_CMAKE_DIR}")

    set(CMAKE_MODULE_PATH "${CMAKE_MODULE_PATH}" PARENT_SCOPE)
endfunction()
