# NanoRosPx4Module.cmake — link nano-ros into a PX4 module (phase-325 W1.2).
#
# Usage, from a module's CMakeLists inside <EXTERNAL_MODULES_LOCATION>/src/modules/<name>/:
#
#     include(${NROS_REPO_DIR}/integrations/px4/NanoRosPx4Module.cmake)
#
#     nros_px4_add_module(
#         MODULE   modules__my_module
#         MAIN     my_module
#         BACKENDS uorb
#         SRCS     ${CMAKE_CURRENT_LIST_DIR}/MyModule.cpp
#     )
#
# Every argument except BACKENDS is forwarded to px4_add_module() untouched, so
# INCLUDES / DEPENDS / COMPILE_FLAGS / STACK_MAIN all behave exactly as PX4
# documents them. This wraps the LINK step; it does not reinvent PX4's module
# factory.
#
# ---------------------------------------------------------------------------
# Why this is a LINK helper and not `find_package(nano_ros)`
# ---------------------------------------------------------------------------
#
# `find_package(nano_ros)` → `_nros_bootstrap` works by `add_subdirectory`, which
# compiles nano-ros sources INSIDE PX4's cmake — where they inherit PX4's flags:
#
#     -Werror -Wfatal-errors -Wpedantic -Wnested-externs -Wbad-function-cast
#     -Wshadow -Wdouble-promotion -Wfloat-equal -Wlogical-op ...
#
# That set is far stricter than nano-ros's own, and `nros-platform-posix` does not
# survive it: every TU dies on `"_DEFAULT_SOURCE" redefined [-Werror]`, PX4 having
# already defined it (phase-325 W1.1, measured). Fixing that one macro would only
# buy the next warning.
#
# So each project builds its own artifacts under its own warning policy, and PX4
# links the results. `libnros_cpp.a` already worked this way — cargo builds it,
# cmake only links it — and the platform shim now follows the same rule.
#
# ---------------------------------------------------------------------------
# Prerequisites — this module only LINKS them
# ---------------------------------------------------------------------------
#
# From an INSTALLED toolchain: nothing. The release ships both archives and the
# placed headers prebuilt under `<sdk-root>/prebuilt/px4-posix/`
# (phase-541, `scripts/stage-px4-posix-archives.sh`), and this module reads
# them when its root is an SDK root (no `.git`). A bridge module (a networked
# BACKENDS) still needs its own archive, from a checkout.
#
# From a CHECKOUT, build these first:
#
#   python3 scripts/build/cargo-out-dir-headers.py --package nros-cpp --package nros-c \
#       --dest build/nros-px4/placed --stack-floor px4-uorb -- \
#       cargo rustc -p nros-cpp --lib --crate-type staticlib --no-default-features --features alloc,env,log,panic-platform,rmw-cffi,platform-posix --release \
#       --message-format=json-render-diagnostics
#   cmake -S packages/platform/nros-platform-posix -B build/nros-platform-posix
#   cmake --build build/nros-platform-posix
#
# The first runs cargo under the header placer (issue 1824): the per-build config
# headers this module compiles against are copied out of THAT cargo run's own
# `$OUT_DIR` into `build/nros-px4/placed`, so they describe the archive the same
# run produced — not whatever build last wrote the target dir's shared copy.
#
# Override any path with -DNROS_CPP_ARCHIVE=... / -DNROS_PLATFORM_ARCHIVE=... /
# -DNROS_PX4_HEADER_DIR=... (the placer's --dest) or the matching env vars. Note PX4's Makefile does NOT forward EXTRA_CMAKE_ARGS,
# so from a `make px4_sitl_default` invocation the environment is the way in.

include_guard(GLOBAL)

# --- Resolve the nano-ros checkout ------------------------------------------
# An explicit `-DNROS_REPO_DIR` wins; otherwise the module locates the root
# from its OWN path — RFC-0103 D6 (amended 2026-10-12): no environment variable
# is read, so a value a linked worktree inherits from its parent's shell cannot
# redirect the build.
if(NOT DEFINED NROS_REPO_DIR OR NROS_REPO_DIR STREQUAL "")
    # <root>/integrations/px4/ → up two.
    get_filename_component(NROS_REPO_DIR "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
endif()

# --- Where the cargo-built artifacts land -----------------------------------
#
# Phase-484 W6b (RFC-0103 D7). The archive and the per-build headers are cargo
# byproducts, so where they are is (cargo's target dir) + (one layout,
# `nros_build_paths::artifact` — the function the build scripts that WRITE the
# headers call). This module used to spell `${NROS_REPO_DIR}/target/...`, which
# is right only while nothing sets `CARGO_TARGET_DIR` or `[build] target-dir`;
# under either, the archive cargo just built was "not found" and the headers
# paired against were another build's.
include("${NROS_REPO_DIR}/cmake/NanoRosLocate.cmake")

# --- Checkout, or an installed toolchain? -----------------------------------
#
# phase-541 (RFC-0097 D13, RFC-0039 "Installed toolchain", issue 2289). A
# released toolchain ships the two archives and the placed headers PREBUILT,
# under `<sdk-root>/prebuilt/px4-posix/` (`scripts/stage-px4-posix-archives.sh`),
# because an installed SDK root has no checkout to run cargo in. A checkout
# keeps building them itself, exactly as before.
#
# Which root this is decides the defaults; there is no precedence between the
# two. A checkout (it has `.git`, a directory or a worktree's file) never reads
# a prebuilt dir, so one a contributor staged by hand cannot shadow the tree
# they are editing. An SDK root (no `.git`: `stage-sdk-root.sh` ships it from
# `git archive`) reads only the prebuilt dir. Explicit `-D…` / env overrides
# beat both, as they always have.
set(_NROS_PX4_PREBUILT_DIR "${NROS_REPO_DIR}/prebuilt/px4-posix")
set(_NROS_PX4_PREBUILT_STAMP "${_NROS_PX4_PREBUILT_DIR}/nros-px4-prebuilt.toml")
if(EXISTS "${NROS_REPO_DIR}/.git")
    set(_NROS_PX4_INSTALLED FALSE)
else()
    set(_NROS_PX4_INSTALLED TRUE)
endif()
set(_NROS_PX4_USE_PREBUILT FALSE)
if(_NROS_PX4_INSTALLED AND EXISTS "${_NROS_PX4_PREBUILT_STAMP}")
    set(_NROS_PX4_USE_PREBUILT TRUE)
endif()

# The feature set the uORB archive is built with: ONE spelling, read by the
# remedy below and by `scripts/stage-px4-posix-archives.sh`, which greps this
# exact line (keep it on one line).
set(_NROS_PX4_UORB_FEATURES "alloc,env,log,panic-platform,rmw-cffi,platform-posix")

if(_NROS_PX4_USE_PREBUILT)
    set(_NROS_PX4_CPP_A_DEFAULT "${_NROS_PX4_PREBUILT_DIR}/lib/libnros_cpp.a")
    set(_NROS_PX4_PLATFORM_A_DEFAULT "${_NROS_PX4_PREBUILT_DIR}/lib/libnros_platform_posix.a")
    set(_NROS_PX4_HEADER_DIR_DEFAULT "${_NROS_PX4_PREBUILT_DIR}/placed")

    # The prebuilt dir must belong to THIS toolchain. The release stages it from
    # the same commit as the SDK root and copies the manifest's `nano_ros` into
    # the stamp, so the two agree by construction. This catches a prebuilt dir
    # carried into another toolchain's prefix, before the pairing check below
    # reports it as a less legible header/archive mismatch.
    file(STRINGS "${_NROS_PX4_PREBUILT_STAMP}" _px4_stamp_line REGEX "^nano_ros = ")
    set(_px4_manifest "${NROS_REPO_DIR}/../nros/manifest.toml")
    if(EXISTS "${_px4_manifest}")
        file(STRINGS "${_px4_manifest}" _px4_manifest_line REGEX "^nano_ros = ")
        if(NOT _px4_stamp_line STREQUAL _px4_manifest_line)
            message(FATAL_ERROR
                "NanoRosPx4Module: the prebuilt PX4 POSIX archives belong to another toolchain.\n"
                "    ${_NROS_PX4_PREBUILT_STAMP}: ${_px4_stamp_line}\n"
                "    ${_px4_manifest}: ${_px4_manifest_line}\n"
                "Reinstall the nros toolchain this SDK root came with; its release stages "
                "both from one commit.")
        endif()
    endif()
    message(STATUS "nano-ros: PX4 POSIX archives: prebuilt, from ${_NROS_PX4_PREBUILT_DIR}")
else()
    nros_locate_artifact(_NROS_PX4_CPP_A_DEFAULT cpp-archive PROFILE release CONTEXT "NanoRosPx4Module")
    set(_NROS_PX4_PLATFORM_A_DEFAULT "${NROS_REPO_DIR}/build/nros-platform-posix/libnros_platform_posix.a")
    set(_NROS_PX4_HEADER_DIR_DEFAULT "${NROS_REPO_DIR}/build/nros-px4/placed")
endif()

# Issue 1824 — the headers come from the directory the archive's own cargo run
# PLACED them in, never the target dir's `nros-{c,cpp}-generated/`, which every
# cargo build sharing that target dir writes. Overridable like the archive, so a
# caller who points at another archive points at its headers too; the pairing
# assertion below still refuses a pair that disagrees.
if(DEFINED NROS_PX4_HEADER_DIR AND NOT NROS_PX4_HEADER_DIR STREQUAL "")
    set(_NROS_PX4_HEADER_DIR "${NROS_PX4_HEADER_DIR}")
elseif(NOT "$ENV{NROS_PX4_HEADER_DIR}" STREQUAL "")
    set(_NROS_PX4_HEADER_DIR "$ENV{NROS_PX4_HEADER_DIR}")
else()
    set(_NROS_PX4_HEADER_DIR "${_NROS_PX4_HEADER_DIR_DEFAULT}")
endif()
nros_locate_artifact(_NROS_PX4_C_INCLUDE c-include PLACED_DIR "${_NROS_PX4_HEADER_DIR}" CONTEXT "NanoRosPx4Module")
nros_locate_artifact(_NROS_PX4_CPP_INCLUDE cpp-include PLACED_DIR "${_NROS_PX4_HEADER_DIR}" CONTEXT "NanoRosPx4Module")
nros_locate_artifact(_NROS_PX4_CPP_CONFIG_HEADER cpp-config-header PLACED_DIR "${_NROS_PX4_HEADER_DIR}" CONTEXT "NanoRosPx4Module")
nros_locate_artifact(_NROS_PX4_C_CONFIG_HEADER c-config-header PLACED_DIR "${_NROS_PX4_HEADER_DIR}" CONTEXT "NanoRosPx4Module")

# The ONE spelling of the command that builds a uORB module's archive AND places
# its headers. Every remedy below names it; restating it per site is how the
# copies drifted before (three of them carried a feature set nros-cpp no longer
# had).
# profile-literal-ok: prebuilt archive — the instruction that builds it
set(_NROS_PX4_UORB_ARCHIVE_CMD
    "python3 ${NROS_REPO_DIR}/scripts/build/cargo-out-dir-headers.py --package nros-cpp --package nros-c --dest ${_NROS_PX4_HEADER_DIR} --stack-floor px4-uorb -- cargo rustc -p nros-cpp --lib --crate-type staticlib --no-default-features --features ${_NROS_PX4_UORB_FEATURES} --release --message-format=json-render-diagnostics")
set(_NROS_PX4_PLATFORM_ARCHIVE_CMD
    "cmake -S ${NROS_REPO_DIR}/packages/platform/nros-platform-posix -B ${NROS_REPO_DIR}/build/nros-platform-posix && cmake --build ${NROS_REPO_DIR}/build/nros-platform-posix")
if(_NROS_PX4_USE_PREBUILT)
    # phase-541 — nothing to build: the release shipped these. A remedy that
    # ran cargo inside the SDK root would be a contributor step (RFC-0117).
    set(_NROS_PX4_UORB_ARCHIVE_CMD
        "(nothing to build: this installed toolchain ships them prebuilt under ${_NROS_PX4_PREBUILT_DIR}; reinstall the toolchain if they are damaged)")
    set(_NROS_PX4_PLATFORM_ARCHIVE_CMD "${_NROS_PX4_UORB_ARCHIVE_CMD}")
elseif(_NROS_PX4_INSTALLED)
    # An SDK root with no prebuilt dir: a toolchain released before phase-541,
    # or a source export. Say both ways out rather than a build command against
    # a root that is not a checkout.
    set(_NROS_PX4_UORB_ARCHIVE_CMD
        "(this SDK root, ${NROS_REPO_DIR}, ships no prebuilt PX4 POSIX archives at ${_NROS_PX4_PREBUILT_DIR}. Install an nros toolchain released with them (phase-541 onward), or build from a nano-ros checkout, where this module names the build commands)")
    set(_NROS_PX4_PLATFORM_ARCHIVE_CMD "${_NROS_PX4_UORB_ARCHIVE_CMD}")
endif()

# --- Resolve the two prebuilt archives --------------------------------------
function(_nros_px4_resolve_archive OUT_VAR CACHE_VAR ENV_VAR DEFAULT_PATH BUILD_HINT)
    if(DEFINED ${CACHE_VAR} AND NOT "${${CACHE_VAR}}" STREQUAL "")
        set(_p "${${CACHE_VAR}}")
    elseif(NOT "$ENV{${ENV_VAR}}" STREQUAL "")
        set(_p "$ENV{${ENV_VAR}}")
    else()
        set(_p "${DEFAULT_PATH}")
    endif()
    if(NOT EXISTS "${_p}")
        # Fail at CONFIGURE time with the command that produces it. The
        # alternative — a missing-symbol wall at link time, 1100 targets later —
        # names none of this.
        message(FATAL_ERROR
            "nros_px4_add_module: required nano-ros archive not found:\n"
            "    ${_p}\n"
            "To get it:\n"
            "    ${BUILD_HINT}\n"
            "or point at an existing one with -D${CACHE_VAR}=<path> / ${ENV_VAR}=<path>.")
    endif()
    set(${OUT_VAR} "${_p}" PARENT_SCOPE)
endfunction()

_nros_px4_resolve_archive(_NROS_PX4_CPP_A NROS_CPP_ARCHIVE NROS_CPP_ARCHIVE
    "${_NROS_PX4_CPP_A_DEFAULT}"
    # Issue 0436 — a MULTI-RMW module (a uORB->RMW bridge) additionally needs the
    # `bridge` feature, which is what puts `rclc_init_multi` / `nros_pubsub_bridge_*`
    # (the ABI `<rclcpp/bridge.hpp>`'s MultiExecutor calls) into this archive,
    # plus the networked backend, which `nros-cpp` no longer names (RFC-0071 D9):
    # `just px4 build-bridge-example` builds it from the generated image crate.
    "${_NROS_PX4_UORB_ARCHIVE_CMD}")

_nros_px4_resolve_archive(_NROS_PX4_PLATFORM_A NROS_PLATFORM_ARCHIVE NROS_PLATFORM_ARCHIVE
    "${_NROS_PX4_PLATFORM_A_DEFAULT}"
    "${_NROS_PX4_PLATFORM_ARCHIVE_CMD}")

# The NETWORKED backends this helper knows, in ONE place. Three sites read it —
# the BACKENDS dispatch, the unknown-backend error, and the archive precheck
# below — and when it was spelled out at each, the precheck's copy is the one
# that would have been forgotten.
set(_NROS_PX4_NETWORKED_BACKENDS zenoh xrce cyclonedds)

# Does ${_nm_out} (llvm-nm --defined-only output) define nros_rmw_<backend>_register?
#
# Bounded on both sides rather than a bare substring, because the archive also
# carries Rust-mangled names that CONTAIN the C one's prefix — measured on a
# zenoh-bundling archive:
#
#   nros_rmw_zenoh_register                                    <- the C symbol
#   _RNvNtCs..._14nros_rmw_zenoh13cffi_register8register       <- not it
#   _RNvNvNtCs..._14nros_rmw_zenoh13cffi_register1__32___nros_rmw_backend_auto_register
#
# One predicate for BOTH directions of the check below: a presence test and an
# absence test that disagree about what "defines" means is how a guard ends up
# right in one direction and blind in the other.
function(_nros_px4_archive_defines_backend OUT_VAR NM_OUT BACKEND)
    if("\n${NM_OUT}\n" MATCHES "[^A-Za-z0-9_]nros_rmw_${BACKEND}_register[^A-Za-z0-9_]")
        set(${OUT_VAR} TRUE PARENT_SCOPE)
    else()
        set(${OUT_VAR} FALSE PARENT_SCOPE)
    endif()
endfunction()

# nros-cpp / nros-c live under packages/api (phase-321 moved them there from
# packages/core); the ABI headers stayed in packages/core. Validated below rather
# than trusted: the W1 probe declared its symbols by hand instead of including
# headers — deliberately, to isolate "does it link" — so a wrong include path
# here would have linked green and only failed for the first caller that included
# something. Which is exactly how this file was born with packages/core paths.
set(_NROS_PX4_INCLUDES
    "${NROS_REPO_DIR}/packages/api/nros-cpp/include"
    "${NROS_REPO_DIR}/packages/api/nros-c/include"
    "${NROS_REPO_DIR}/packages/core/nros-rmw-abi/include"
    "${NROS_REPO_DIR}/packages/platform/nros-platform-api/include"
    # RFC-0140 D11 (phase-581 W15) -- <nros/env.h>, the one environment
    # reader's C ABI (its symbols are in the nros-cpp archive this module links).
    "${NROS_REPO_DIR}/packages/core/nros-env/include"
    # phase-521 W8 (b) -- `nros_px4/sched_task_work_item.hpp`, the runtime half of
    # the generated entry: one PX4 work item per sched task (RFC-0113 D9).
    "${NROS_REPO_DIR}/integrations/px4/include")

# The PER-BUILD generated headers (storage sizes, feature constants), emitted by
# nros-c/nros-cpp build.rs into their `$OUT_DIR`s and PLACED under
# ${_NROS_PX4_HEADER_DIR} (issue 1824).
# Without these, `#include <rclc/init.h>` hits the checked-in STUB, whose whole
# body is:
#
#     #error "nros_config_generated.h must be supplied per-build by the build system"
#
# These MUST come from the same cargo invocation that produced libnros_cpp.a —
# they carry storage sizes, and a header describing different sizes than the
# archive was compiled with is the issue-0268 silent-overflow class, which fails
# at runtime rather than at build.
# PREPENDED, not appended. `packages/api/nros-c/include/rclc/detail/` ships a checked-in
# STUB of the same name whose body is the #error above; if that directory is
# searched first, the stub wins and the real header is never seen. Include order
# is the whole mechanism here.
list(PREPEND _NROS_PX4_INCLUDES
    "${_NROS_PX4_C_INCLUDE}"
    "${_NROS_PX4_CPP_INCLUDE}")

foreach(_inc IN LISTS _NROS_PX4_INCLUDES)
    if(NOT IS_DIRECTORY "${_inc}")
        message(FATAL_ERROR
            "NanoRosPx4Module.cmake: include dir does not exist:\n    ${_inc}\n"
            "A package probably moved. Fix _NROS_PX4_INCLUDES — a stale include "
            "path here fails only for callers that include a header, long after "
            "the link succeeded.")
    endif()
endforeach()

# --- The generated headers must PAIR with the archive -----------------------
#
# The loop above asks a directory question, which is the right question for the
# four SOURCE include dirs (does this package still live here?) and the WRONG one
# for the two generated dirs. Issue 1046: `IS_DIRECTORY` cannot tell *present*
# from *current*, and a generated dir outlives every build that wrote into it.
# Measured in the shared checkout on 2026-09-04, with no build running:
# `target/nros-cpp-generated/rclcpp/detail/nros_cpp_config_generated.h` present and
# naming a zenoh variant, `target/release/libnros_cpp.a` absent. Both include
# dirs passed the loop above.
#
# Issue 1050's link failure is exactly this pair disagreeing:
#     undefined reference to `nros_cpp_config_variant_alloc_env_platform_posix_
#         rmw_cffi_rmw_zenoh_cffi_ros_humble_std'
# i.e. the module compiled against a header describing an archive it was not
# linked against. That is the anchor doing its job at LINK time, ~1100 targets
# in. Below it is the same fact, at configure time, naming the command.
#
# The archive (`NROS_CPP_ARCHIVE`) and the header dir (`NROS_PX4_HEADER_DIR`)
# are overridden SEPARATELY, so an override of one can still un-pair them, and a
# plain `cargo build` (no placer) moves the archive without moving the placed
# headers (issue 1824). That hole is permanent by construction and is the main
# thing this catches that a recipe fix cannot: `just px4 build-sitl-example`
# builds the archive it links (issue 1050), but it can only speak for the
# DEFAULT paths.
include(${CMAKE_CURRENT_LIST_DIR}/NanoRosArchivePairing.cmake)
# Issue 2398 -- the threads a generated entry runs on hold the executor's stack floor.
include(${CMAKE_CURRENT_LIST_DIR}/NanoRosPx4ThreadStacks.cmake)

# ONE hint for both calls, and it names BOTH feature sets on purpose. The header
# and the archive are the same cargo byproduct, so the fix is always "rebuild the
# umbrella" — but WHICH features depends on the module, and a hint that named only
# the uORB set would send a bridge developer to the command that breaks their
# link (issue 0436: `bridge` is what puts rclc_init_multi / nros_pubsub_bridge_*
# in, and the image crate bundling `<net>` is what makes the outward backend exist at all). At
# file scope BACKENDS is not yet known, so the hint says both rather than
# guessing one.
set(_NROS_PX4_REBUILD_HINT
    "${_NROS_PX4_UORB_ARCHIVE_CMD}\n"
    "    (a uORB->RMW BRIDGE module instead wants the image-crate archive `just px4 build-bridge-example` builds)\n"
    "    Whichever you run, it rewrites the header and the archive together -- that is the point.")

nros_assert_archive_pairs_with_header(
    ARCHIVE       "${_NROS_PX4_CPP_A}"
    HEADER        "${_NROS_PX4_CPP_CONFIG_HEADER}"
    SYMBOL_PREFIX "nros_cpp_config_variant_"
    LABEL         "nros_cpp_config_generated.h"
    BUILD_HINT    "${_NROS_PX4_REBUILD_HINT}")

# The C header rides in the same archive: nros-cpp bundles nros-c as an rlib and
# force-links its whole `#[no_mangle]` surface, so `libnros_cpp.a` carries BOTH
# stamps. Measured on a freshly built archive — `nros_config_variant_sz_*` 2
# occurrences, `nros_cpp_config_variant_*` 3. Checking only the C++ one would be
# the issue-0196 shape (coverage narrower than the rule): a PX4 module including
# `<rclc/init.h>` gets the C sizes from this header, and they can disagree on
# their own — the C stamp is a SIZE HASH (`sz_<hash>`), not a feature slug, so it
# moves for reasons the C++ slug does not see.
nros_assert_archive_pairs_with_header(
    ARCHIVE       "${_NROS_PX4_CPP_A}"
    HEADER        "${_NROS_PX4_C_CONFIG_HEADER}"
    SYMBOL_PREFIX "nros_config_variant_"
    LABEL         "nros_config_generated.h"
    BUILD_HINT    "${_NROS_PX4_REBUILD_HINT}")

# ---------------------------------------------------------------------------
# _nros_px4_generate_entry(<out> MODULE <m> MAIN <main> BRINGUP <dir>
#                          [LAUNCH <file>] COMPONENTS <pkg>:<exec>:<class>:<header>...)
#
# phase-521 W8 (d), RFC-0113 D9 -- the module's entry, generated at configure:
# one PX4 work item per sched task (`nros dev codegen entry --px4-main`). The model
# is the bringup's, which `nros sync` writes; COMPONENTS state what the cmake
# metadata states for a workspace entry (each launch node's class and header),
# because a PX4 module registers no component library of its own.
# ---------------------------------------------------------------------------
function(_nros_px4_generate_entry _out)
    cmake_parse_arguments(_GE "" "MODULE;MAIN;BRINGUP;LAUNCH" "COMPONENTS" ${ARGN})
    include("${NROS_REPO_DIR}/cmake/NanoRosCli.cmake")
    nros_resolve_cli(_ge_nros CONTEXT "nros_px4_add_module(${_GE_MODULE} BRINGUP)")
    get_filename_component(_ge_bringup "${_GE_BRINGUP}" ABSOLUTE)
    # The workspace holds the bringup at `<ws>/src/<bringup>`.
    get_filename_component(_ge_ws "${_ge_bringup}/../.." ABSOLUTE)

    set(_ge_mp --bringup-dir "${_ge_bringup}")
    if(_GE_LAUNCH)
        list(APPEND _ge_mp --launch "${_GE_LAUNCH}")
    endif()
    execute_process(
        COMMAND "${_ge_nros}" dev image model-path ${_ge_mp}
        OUTPUT_VARIABLE _ge_model OUTPUT_STRIP_TRAILING_WHITESPACE
        ERROR_VARIABLE _ge_err RESULT_VARIABLE _ge_rc)
    if(NOT _ge_rc EQUAL 0)
        message(FATAL_ERROR "nros_px4_add_module(${_GE_MODULE}): `nros dev image model-path` "
            "failed for ${_ge_bringup}:\n${_ge_err}")
    endif()
    if(NOT EXISTS "${_ge_model}")
        message(FATAL_ERROR "nros_px4_add_module(${_GE_MODULE}): no SystemModel at\n"
            "  ${_ge_model}\n"
            "It is a build artifact `nros sync` writes. Run it in ${_ge_ws}, then "
            "re-configure.")
    endif()
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
        "${_ge_model}" "${_ge_bringup}/system.toml")

    # The component index `codegen entry --typed` reads, in the shape
    # `nano_ros_node_register()` writes it.
    set(_ge_rows "")
    foreach(_c IN LISTS _GE_COMPONENTS)
        string(REPLACE ":" ";" _parts "${_c}")
        list(LENGTH _parts _n)
        # A C++ class names `::`, which the split above turned into two
        # empty fields: rejoin everything between the exec and the header.
        if(_n LESS 4)
            message(FATAL_ERROR "nros_px4_add_module(${_GE_MODULE}): COMPONENTS entry "
                "'${_c}' is not <pkg>:<exec>:<class>:<header>")
        endif()
        list(GET _parts 0 _pkg)
        list(GET _parts 1 _exec)
        math(EXPR _last "${_n} - 1")
        list(GET _parts ${_last} _hdr)
        math(EXPR _cls_n "${_last} - 2")
        list(SUBLIST _parts 2 ${_cls_n} _cls_parts)
        list(JOIN _cls_parts ":" _cls)
        string(APPEND _ge_rows "${_ge_sep}{\"name\":\"${_exec}\",\"pkg\":\"${_pkg}\","
            "\"class\":\"${_cls}\",\"class_header\":\"${_hdr}\",\"lang\":\"cpp\","
            "\"shape\":\"configure\"}")
        set(_ge_sep ",")
    endforeach()
    set(_ge_meta "${CMAKE_CURRENT_BINARY_DIR}/${_GE_MAIN}_nros_metadata.json")
    file(WRITE "${_ge_meta}" "{\"components\":[${_ge_rows}]}\n")

    set(_ge_out "${CMAKE_CURRENT_BINARY_DIR}/${_GE_MAIN}_nros_entry.cpp")
    # Spelled through a list, as `NanoRosEntry.cmake` spells it.
    set(_ge_cli dev codegen entry
        --lang cpp --typed --metadata "${_ge_meta}"
        --model "${_ge_model}" --workspace "${_ge_ws}"
        --px4-main "${_GE_MAIN}" --out "${_ge_out}")
    execute_process(
        COMMAND "${_ge_nros}" ${_ge_cli}
        WORKING_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}"
        OUTPUT_VARIABLE _ge_stdout ERROR_VARIABLE _ge_err RESULT_VARIABLE _ge_rc)
    if(NOT _ge_rc EQUAL 0)
        message(FATAL_ERROR "nros_px4_add_module(${_GE_MODULE}): `nros dev codegen entry "
            "--px4-main ${_GE_MAIN}` failed (rc=${_ge_rc}):\n${_ge_err}")
    endif()
    string(STRIP "${_ge_err}" _ge_err)
    if(NOT _ge_err STREQUAL "")
        message(STATUS "nros_px4_add_module(${_GE_MODULE}): ${_ge_err}")
    endif()
    nros_codegen_tool_reconfigure("${_ge_nros}")
    set(${_out} "${_ge_out}" PARENT_SCOPE)

    # The image's PRIMARY backend: the bringup's `[system] rmw`. A module
    # linking several backends (the bridge) opens this one at boot and names
    # the rest per node (`NodeBuilder::rmw`); without it the runtime refuses to
    # guess between them.
    include("${NROS_REPO_DIR}/cmake/NanoRosSystemInclude.cmake")  # issue 2587
    nros_system_toml_expanded("${_ge_bringup}/system.toml" _ge_system_read nros_px4_module)
    file(STRINGS "${_ge_system_read}" _ge_rmw_line
        REGEX "^[ \t]*rmw[ \t]*=[ \t]*\"[A-Za-z0-9_]+\"")
    set(_ge_rmw "")
    if(_ge_rmw_line)
        list(GET _ge_rmw_line 0 _ge_rmw_line)
        string(REGEX REPLACE ".*\"([A-Za-z0-9_]+)\".*" "\\1" _ge_rmw "${_ge_rmw_line}")
    endif()
    set(${_out}_RMW "${_ge_rmw}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# nros_px4_add_module(MODULE <t> MAIN <m> [BACKENDS <rmw>...]
#                     [BRINGUP <dir> [LAUNCH <file>] COMPONENTS <spec>...]
#                     <px4_add_module args>)
# ---------------------------------------------------------------------------
function(nros_px4_add_module)
    # Every px4_add_module keyword must be DECLARED here, even though most are
    # forwarded untouched. cmake_parse_arguments gives a multi-value keyword
    # everything up to the next *declared* keyword — so with only BACKENDS and
    # INCLUDES declared, `BACKENDS uorb SRCS foo.cpp` put SRCS and foo.cpp into
    # BACKENDS, and the generated stub tried to declare
    # `nros_rmw_/abs/path/foo.cpp_register()`. Mirrors px4_add_module.cmake:88-90.
    set(_px4_one   MODULE MAIN STACK_MAIN STACK_MAX PRIORITY)
    set(_px4_multi COMPILE_FLAGS LINK_FLAGS SRCS INCLUDES DEPENDS MODULE_CONFIG)
    set(_px4_opts  EXTERNAL DYNAMIC UNITY_BUILD)

    # phase-521 W8 (d) -- BRINGUP / LAUNCH / COMPONENTS: the module's entry is
    # GENERATED (RFC-0113 D9). See `_nros_px4_generate_entry` below.
    cmake_parse_arguments(NPX "${_px4_opts}" "${_px4_one};BRINGUP;LAUNCH"
        "BACKENDS;COMPONENTS;${_px4_multi}" ${ARGN})

    if(NOT NPX_MODULE)
        message(FATAL_ERROR "nros_px4_add_module: MODULE is required")
    endif()
    if(NPX_UNPARSED_ARGUMENTS)
        message(FATAL_ERROR
            "nros_px4_add_module: unrecognised arguments: ${NPX_UNPARSED_ARGUMENTS}\n"
            "If px4_add_module gained a keyword, add it to _px4_one/_px4_multi/_px4_opts "
            "in ${CMAKE_CURRENT_FUNCTION_LIST_FILE} — silently forwarding it would let a "
            "multi-value keyword swallow it instead.")
    endif()

    # Rebuild the forwarded argument list, omitting keywords the caller did not
    # pass so px4_add_module never sees a bare keyword with no values.
    set(_fwd "")
    foreach(_k IN LISTS _px4_one _px4_multi)
        if(DEFINED NPX_${_k})
            list(APPEND _fwd ${_k} ${NPX_${_k}})
        endif()
    endforeach()
    foreach(_k IN LISTS _px4_opts)
        if(NPX_${_k})
            list(APPEND _fwd ${_k})
        endif()
    endforeach()
    # nano-ros's own include dirs ride along on INCLUDES.
    list(APPEND _fwd INCLUDES ${_NROS_PX4_INCLUDES})

    if(NPX_BRINGUP)
        if(NOT NPX_MAIN)
            message(FATAL_ERROR "nros_px4_add_module(${NPX_MODULE}): BRINGUP needs MAIN, "
                "which names the generated module's shell command")
        endif()
        _nros_px4_generate_entry(_npx_entry
            MODULE "${NPX_MODULE}" MAIN "${NPX_MAIN}"
            BRINGUP "${NPX_BRINGUP}" LAUNCH "${NPX_LAUNCH}"
            COMPONENTS ${NPX_COMPONENTS})
        list(APPEND _fwd SRCS "${_npx_entry}")

        # Issue 2398 -- the main task opens the executors and each sched task's
        # work queue runs them; both must hold the executor's stack floor, and
        # neither is nano-ros's to size, so a shortfall is refused by knob name.
        # Issue 2400 W3 -- and the stack floors the placer's walk wrote into the
        # same header: OPEN for the main task, SPIN for each work queue.
        nros_px4_read_stack_floor(_npx_floor "${_NROS_PX4_CPP_CONFIG_HEADER}")
        nros_px4_read_walked_floors(_npx_walk "${_NROS_PX4_CPP_CONFIG_HEADER}")
        # The floors are read at configure, so a re-placed header (a new walk,
        # a new allowance row) must re-run it. The placer keeps the header's
        # mtime when its content is unchanged, so this costs no reconfigure.
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
            "${_NROS_PX4_CPP_CONFIG_HEADER}")
        nros_px4_entry_work_queues(_npx_queues "${_npx_entry}")
        nros_px4_check_thread_stacks(
            MODULE "${NPX_MODULE}" PLATFORM "${PX4_PLATFORM}"
            POINTER_SIZE "${CMAKE_SIZEOF_VOID_P}"
            FLOOR "${_npx_floor}" FLOOR_SOURCE "${_NROS_PX4_CPP_CONFIG_HEADER}"
            QUEUES ${_npx_queues}
            STACK_MAIN "${NPX_STACK_MAIN}"
            WALK_OPEN "${_npx_walk_OPEN}" WALK_OPEN_MEASURED "${_npx_walk_OPEN_MEASURED}"
            WALK_SPIN "${_npx_walk_SPIN}" WALK_SPIN_MEASURED "${_npx_walk_SPIN_MEASURED}")
    elseif(NPX_COMPONENTS OR NPX_LAUNCH)
        message(FATAL_ERROR "nros_px4_add_module(${NPX_MODULE}): COMPONENTS and LAUNCH "
            "describe a generated entry and need BRINGUP")
    endif()

    # Each named backend contributes its own sources, includes and flags. The
    # alternative — every caller hand-listing the backend's .cpp files, its two
    # include dirs and its one -D — is a copy of build knowledge per module, and
    # the copies drift the moment the backend gains a file. They did: this list
    # and nros-px4-register-check's both missed `qos.cpp` (issue 1437) while the
    # backend's own CMakeLists had it, so every PX4 image stopped linking. All
    # three now include `NrosRmwUorbSources.cmake`. BACKENDS names WHAT; this
    # decides HOW.
    foreach(_b IN LISTS NPX_BACKENDS)
        if(_b STREQUAL "uorb")
            set(_uorb "${NROS_REPO_DIR}/packages/rmw/uorb/nros-rmw-uorb")
            if(NOT EXISTS "${_uorb}/src/vtable.cpp")
                message(FATAL_ERROR "nros_px4_add_module: uORB backend not found at ${_uorb}")
            endif()
            # The backend's OWN source list — this used to be a copy, and it
            # drifted exactly as the paragraph above predicts (`qos.cpp`,
            # issue 1437, phase-325 W3.4).
            include("${_uorb}/cmake/NrosRmwUorbSources.cmake")
            list(APPEND _fwd
                INCLUDES ${_uorb}/include ${_uorb}/src
                # Flips uorb_abi.hpp to "#include <uORB/uORB.h>" mode, i.e. the
                # real PX4 headers rather than the mock ABI the unit smoke uses.
                # phase-521 W8 (d): the push-wake glue is always linked
                # here, so the session states Notify (RFC-0113 D4) and the
                # generated entry binds each sched task's subscriptions to it.
                COMPILE_FLAGS -DNROS_RMW_UORB_USE_PX4_HEADER=1 -DNROS_RMW_UORB_PX4_GLUE=1
                SRCS
                    ${NROS_RMW_UORB_SOURCES}
                    ${NROS_RMW_UORB_PX4_GLUE_SOURCES})
            set(_needs_work_queue TRUE)
        elseif(_b IN_LIST _NROS_PX4_NETWORKED_BACKENDS)
            # A NETWORKED backend contributes nothing at the cmake layer: it is
            # compiled INTO libnros_cpp.a by the image crate
            # `cmake/NanoRosImageCrate.cmake` generates for it (RFC-0071 D9 —
            # `nros-cpp` names no backend). All that is needed here is the
            # register call, which the stub below emits from this same list.
            #
            # So "select the outward RMW at build time" (phase-325 W3) is chosen
            # when the ARCHIVE is built, not in cmake —
            # `NROS_PX4_BRIDGE_RMW=<name> just px4 build-bridge-example`.
            set(_needs_networked_archive TRUE)
            list(APPEND _networked_backends "${_b}")
        else()
            message(FATAL_ERROR
                "nros_px4_add_module: BACKENDS '${_b}' is not a backend this "
                "helper knows. In-firmware: uorb. Networked: "
                "${_NROS_PX4_NETWORKED_BACKENDS}.")
        endif()
    endforeach()

    # phase-541 — the archive an installed toolchain ships is uORB-only (its
    # stamp says `networked_backends = []`, and the release refuses to stage
    # one that carries any). A bridge module needs an archive with its
    # networked backend compiled in, which only a checkout builds. Said here,
    # at configure, rather than by the llvm-nm precheck below, which a host
    # with no Rust toolchain skips.
    if(_networked_backends AND _NROS_PX4_USE_PREBUILT
            AND _NROS_PX4_CPP_A STREQUAL _NROS_PX4_CPP_A_DEFAULT)
        string(REPLACE ";" " " _nets "${_networked_backends}")
        message(FATAL_ERROR
            "nros_px4_add_module(${NPX_MODULE}): BACKENDS names '${_nets}', but the "
            "PX4 POSIX archive this toolchain ships is uORB-only:\n"
            "    ${_NROS_PX4_CPP_A}\n"
            "A uORB->RMW bridge links an archive with its networked backend compiled "
            "in; build one from a nano-ros checkout (`just px4 build-bridge-example`) "
            "and point at it with -DNROS_CPP_ARCHIVE=<path> / NROS_CPP_ARCHIVE=<path> "
            "and -DNROS_PX4_HEADER_DIR=<its placed headers>.")
    endif()

    px4_add_module(${_fwd})

    if(NOT TARGET ${NPX_MODULE})
        message(FATAL_ERROR "nros_px4_add_module: px4_add_module did not create ${NPX_MODULE}")
    endif()

    # Backend registration hook. nros-c ships a WEAK no-op; a strong definition
    # must override it or the image registers nothing and every entity creation
    # fails at runtime with no backend. In a normal nano-ros build
    # `nano_ros_link_rmw()` generates this TU (cmake/NanoRosLink.cmake) — a
    # hand-rolled PX4 module gets no such generation, so generate the same thing
    # here rather than asking each module to hand-write it.
    #
    # BACKENDS is deliberately required: an EMPTY hook links perfectly and
    # registers nothing, which is the silent-no-op failure this codebase keeps
    # paying for. Better to refuse at configure time.
    if(NOT NPX_BACKENDS)
        message(FATAL_ERROR
            "nros_px4_add_module: BACKENDS is required (e.g. BACKENDS uorb).\n"
            "An empty nros_app_register_backends() links fine and registers NOTHING; "
            "every entity creation then fails at runtime with no backend registered.")
    endif()

    set(_stub_dir "${CMAKE_CURRENT_BINARY_DIR}/_nros_px4/${NPX_MODULE}")
    set(_stub "${_stub_dir}/nros_app_register_backends.c")
    file(MAKE_DIRECTORY "${_stub_dir}")

    string(REPLACE ";" ", " _pretty "${NPX_BACKENDS}")
    set(_c "/* Auto-generated by nros_px4_add_module(). Do not edit.\n")
    string(APPEND _c " * Strong def of nros_app_register_backends() overriding the weak\n")
    string(APPEND _c " * no-op in nros-c. Backends registered: ${_pretty}\n */\n")
    foreach(_b IN LISTS NPX_BACKENDS)
        string(APPEND _c "extern int nros_rmw_${_b}_register(void);\n")
    endforeach()
    string(APPEND _c "void nros_app_register_backends(void) {\n")
    foreach(_b IN LISTS NPX_BACKENDS)
        string(APPEND _c "    (void)nros_rmw_${_b}_register();\n")
    endforeach()
    string(APPEND _c "}\n")
    # Write-if-changed (issue 1419): an unconditional `file(WRITE)` re-dates the
    # TU on every configure, so every re-configure recompiles it and relinks the
    # module with no input changed. Same idiom as `nano_ros_link_rmw`'s stub.
    set(_existing "")
    if(EXISTS "${_stub}")
        file(READ "${_stub}" _existing)
    endif()
    if(NOT _existing STREQUAL _c)
        file(WRITE "${_stub}" "${_c}")
    endif()

    # Issue 1050 defect (3) — `BACKENDS` also decides which backend
    # `nros::init()` OPENS, not only which ones get registered.
    #
    # The stub above is the image's declaration, and until the selector rung
    # existed the runtime could not read it: the registry's default was slot 0,
    # i.e. whichever backend registered first, and on hosted POSIX a Rust backend
    # inside `libnros_cpp.a` registers from an `.init_array` ctor BEFORE `main` —
    # so it beats the stub every time. The precheck above refuses that archive,
    # which closes the accident; this closes the API gap, so a module that
    # deliberately links two backends still opens the one it named first.
    #
    # Only for a SINGLE declared backend. With several there is no single answer,
    # and inventing one from list order would be the same "whoever is first"
    # policy this issue is about. Such a module names its sessions explicitly
    # (`nros::init_with_rmw`, or `MultiExecutor`).
    list(LENGTH NPX_BACKENDS _npx_backend_count)
    if(_npx_backend_count EQUAL 1)
        list(GET NPX_BACKENDS 0 _npx_primary)
        target_compile_definitions(${NPX_MODULE} PRIVATE
            "NROS_ENTRY_RMW=\"${_npx_primary}\"")
    elseif(_npx_entry_RMW)
        # phase-521 W8 (d) -- a generated entry over several backends opens
        # the one its bringup DECLARES (`[system] rmw`), never list order.
        if(NOT _npx_entry_RMW IN_LIST NPX_BACKENDS)
            message(FATAL_ERROR "nros_px4_add_module(${NPX_MODULE}): the bringup's rmw "
                "'${_npx_entry_RMW}' is not in BACKENDS (${NPX_BACKENDS})")
        endif()
        target_compile_definitions(${NPX_MODULE} PRIVATE
            "NROS_ENTRY_RMW=\"${_npx_entry_RMW}\"")
    endif()

    # The stub goes INTO the module archive, and the linker is told up front that
    # it needs the symbol. Three shapes were measured before this one:
    #
    #   target_sources() alone      -> `undefined reference to
    #       nros_app_register_backends`. A linker pulls an archive member only if
    #       it resolves an undefined symbol AT THE MOMENT it scans that archive,
    #       and PX4 puts the module archive BEFORE libnros_cpp.a. By the time
    #       libnros_cpp.a asks for the hook, the module archive is behind us.
    #
    #   an OBJECT library           -> its object never reaches the link line at
    #       all: PX4 assembles the px4 executable from module ARCHIVES it collects
    #       itself, not from CMake's object propagation.
    #
    #   a separate trailing archive -> resolved the hook, then failed on
    #       `nros_rmw_uorb_register`. The dependency is genuinely CIRCULAR —
    #       module.a needs libnros_cpp.a, which needs the hook, which needs the
    #       backend back in module.a — so no single ordering of distinct archives
    #       can satisfy it. (CMake 3.24's $<LINK_GROUP:RESCAN> would express the
    #       --start-group/--end-group answer; this tree is on 3.22.)
    #
    # `-u <sym>` makes the symbol undefined from the START, so the member is
    # pulled on the FIRST scan of the module archive, before anything asks for it.
    # Same class as nros-c's FORCE_LINK anchors (CLAUDE.md): a symbol nothing has
    # referenced yet is a symbol the linker feels free to drop.
    target_sources(${NPX_MODULE} PRIVATE "${_stub}")
    target_link_options(${NPX_MODULE} PUBLIC "-Wl,--undefined=nros_app_register_backends")

    # A networked backend lives inside libnros_cpp.a, so the archive must have
    # been built with the matching feature. Nothing else checks this: a mismatched
    # archive links every OTHER symbol fine and dies only on
    # nros_rmw_<name>_register, at the very end of a ~10-minute PX4 build.
    #
    # The check MUST use the rust toolchain's llvm-nm. The system nm (binutils +
    # LLVM 14 gold plugin) cannot parse rust-1.96/LLVM 22 bitcode members, and it
    # does not fail cleanly — it reads the FEW non-bitcode members and reports
    # their symbols, so it saw 18 `nros_` symbols while missing
    # nros_rmw_zenoh_register entirely. A first draft tried to fail-open on "nm
    # saw nothing"; a partial read defeats that, and the guard confidently
    # rejected a perfectly good archive. A guard using the wrong tool is worse
    # than no guard: it is wrong with authority.
    #
    # So: locate llvm-nm through rustc's own sysroot, and if it is not there,
    # SKIP the check rather than guess. The link error remains the backstop.
    #
    # Issue 1050 — the check runs for EVERY module, not only for one that named a
    # networked backend, and it checks BOTH directions.
    #
    # It used to sit behind `if(_networked_backends)`, which is exactly the set of
    # modules the bug cannot happen to. The uORB demo declares `BACKENDS uorb`, so
    # the whole block was skipped for it — and a uORB-only module linking a
    # zenoh-carrying archive is the failure: on hosted POSIX the backend's
    # `.init_array` ctor registers zenoh BEFORE main, hence before the generated
    # `nros_app_register_backends()`, zenoh takes slot 0, `nros::init()` opens the
    # default slot, dials tcp/127.0.0.1:7447, finds nothing, and the module dies
    # with `nros::init() failed` -> PX4_ERROR -> shell status 255.
    #
    # So `BACKENDS` did not mean what it reads as. It read "this image registers
    # uorb"; what it named was "this image ALSO registers uorb". The absence half
    # below is what makes the keyword an assertion instead of a hint, and it is
    # the same defect shape as issue 1046 one layer up: a guard whose predicate
    # cannot observe the case its own message describes.
    #
    # `just px4 build-sitl-example` now builds the archive it links, which fixes
    # the RECIPE. This fixes the SEAM: a hand-run
    # `make px4_sitl_default EXTERNAL_MODULES_LOCATION=...` against an archive
    # someone else's recipe left behind is caught here, at configure time,
    # instead of at `nros_uorb_demo start`.
    #
    # Cost: one extra `llvm-nm --defined-only` per configure for a uORB-only
    # module. Measured 0.012 s on the 26 MB archive. It hashes nothing and
    # watches nothing, so it re-stales nothing (phase-424's constraint).
    execute_process(COMMAND rustc --print sysroot
        OUTPUT_VARIABLE _rustc_sysroot OUTPUT_STRIP_TRAILING_WHITESPACE
        ERROR_QUIET RESULT_VARIABLE _sysroot_rc)
    set(_llvm_nm "")
    if(_sysroot_rc EQUAL 0)
        file(GLOB _llvm_nm_candidates
            "${_rustc_sysroot}/lib/rustlib/*/bin/llvm-nm")
        if(_llvm_nm_candidates)
            list(GET _llvm_nm_candidates 0 _llvm_nm)
        endif()
    endif()

    if(_llvm_nm)
        execute_process(COMMAND "${_llvm_nm}" --defined-only "${_NROS_PX4_CPP_A}"
            OUTPUT_VARIABLE _nm_out ERROR_QUIET)

        # (a) every DECLARED networked backend must be in the archive, or the
        #     link dies on nros_rmw_<name>_register ~10 minutes from now.
        foreach(_nb IN LISTS _networked_backends)
            _nros_px4_archive_defines_backend(_has "${_nm_out}" "${_nb}")
            if(NOT _has)
                message(FATAL_ERROR
                    "nros_px4_add_module: BACKENDS lists '${_nb}', but\n"
                    "    ${_NROS_PX4_CPP_A}\n"
                    "does not define nros_rmw_${_nb}_register. Rebuild it "
                    "with that backend:\n"
                    "    NROS_PX4_BRIDGE_RMW=${_nb} just px4 build-bridge-example")
            endif()
        endforeach()

        # (b) and no UNDECLARED one may be, because it registers itself first.
        foreach(_nb IN LISTS _NROS_PX4_NETWORKED_BACKENDS)
            if(_nb IN_LIST _networked_backends)
                continue()
            endif()
            _nros_px4_archive_defines_backend(_has "${_nm_out}" "${_nb}")
            if(_has)
                string(REPLACE ";" " " _declared "${NPX_BACKENDS}")
                # issue 1050.
                message(FATAL_ERROR
                    "nros_px4_add_module: ${NPX_MODULE} declares BACKENDS "
                    "'${_declared}', but\n"
                    "    ${_NROS_PX4_CPP_A}\n"
                    "defines nros_rmw_${_nb}_register — a backend this module did "
                    "not ask for.\n"
                    "That archive was left by another build (e.g. `just px4 "
                    "build-bridge-example`). On hosted POSIX the '${_nb}' backend "
                    "registers itself from an .init_array ctor BEFORE main, so it "
                    "takes RMW slot 0 ahead of this module's generated "
                    "nros_app_register_backends(), nros::init() opens IT, and the "
                    "module fails at startup with `nros::init() failed`.\n"
                    "Rebuild the archive for THIS module:\n"
                    "    ${_NROS_PX4_UORB_ARCHIVE_CMD}\n"
                    "or, from the repo root, just:\n"
                    "    just px4 build-sitl-example\n"
                    "To link a different archive on purpose, point at it with "
                    "-DNROS_CPP_ARCHIVE=<path> / NROS_CPP_ARCHIVE=<path>.")
            endif()
        endforeach()
    elseif(_NROS_PX4_USE_PREBUILT AND _NROS_PX4_CPP_A STREQUAL _NROS_PX4_CPP_A_DEFAULT)
        # phase-541 — an installed toolchain's host usually has no Rust, so no
        # llvm-nm. The shipped archive's backend set was checked when it was
        # staged (no networked backend; the stamp says so), and a networked
        # BACKENDS against it was refused above, so (a) and (b) hold already.
        message(STATUS
            "nros_px4_add_module: the prebuilt archive is uORB-only, checked at "
            "release (${_NROS_PX4_PREBUILT_STAMP})")
    else()
        # History: issue 1050.
        message(STATUS
            "nros_px4_add_module: llvm-nm not found via rustc sysroot; "
            "skipping the backend-symbol precheck (the link will still catch "
            "a mismatched archive, ~10 min later; an UNDECLARED backend in the "
            "archive links fine and fails at runtime).")
    endif()

    # PUBLIC so the archives propagate to the final px4 link. px4_add_module
    # produces a STATIC library that the px4 executable links; a PRIVATE link here
    # would satisfy nothing at that final line.
    set(_nros_px4_link_archives "${_NROS_PX4_CPP_A}" "${_NROS_PX4_PLATFORM_A}")

    # Issue 0436 — zenoh-pico has ONE source of truth: `libnros_cpp.a`.
    #
    # This used to link a SECOND archive (`libnros_rmw_zenoh_staticlib.a`) for
    # zenoh-pico's platform layer (z_clock_*, _z_condvar_*, _z_task_*, the socket
    # shims). That was true when the umbrella was built WITHOUT a platform
    # feature: its bundled zenoh-pico had the 1465 core symbols and none of the
    # 111 platform ones, so the platform archive supplied them.
    #
    # But the platform archive is a COMPLETE zenoh-pico (1576 symbols), so the
    # image then carried TWO copies of the core — both defining `_z_open_socket`.
    # One definition wins per symbol while each copy keeps its own `static` state,
    # and a session opened against one copy's state made socket calls that
    # resolved into the other's: `z_open` failed with CONNECTION_FAILED having put
    # nothing on the wire. That is the duplicate-symbol class the project bans
    # outright (`check-no-allow-multiple-def`), one layer below the archives it
    # usually catches.
    #
    # The fix is a single source, not a second archive: build the umbrella with a
    # PLATFORM feature (`platform-posix`, which the image crate forwards to the
    # backend through its descriptor's `platform_features`) and its zenoh-pico
    # is complete — verified to yield all 1576 symbols, i.e. exactly what the separate archive
    # had. So nothing extra is linked here; a missing platform layer now surfaces
    # as an undefined-symbol link error naming `z_clock_now` & friends, whose fix
    # is the feature above rather than another archive.
    if("zenoh" IN_LIST _networked_backends)
        foreach(_stale IN ITEMS "${NROS_ZENOH_ARCHIVE}" "$ENV{NROS_ZENOH_ARCHIVE}")
            if(NOT "${_stale}" STREQUAL "")
                # History: issue 0436.
                message(WARNING
                    "nros_px4_add_module: NROS_ZENOH_ARCHIVE is set (${_stale}) but is "
                    "no longer linked — zenoh-pico now comes solely from libnros_cpp.a. "
                    "Linking both put two copies of zenoh-pico in one "
                    "image. Build the umbrella with a platform feature instead.")
            endif()
        endforeach()
    endif()

    target_link_libraries(${NPX_MODULE} PUBLIC ${_nros_px4_link_archives})

    # px4_work_queue provides SubscriptionCallbackWorkItem + WorkQueueManager,
    # which the uORB backend's push-wake glue needs. External modules cannot list
    # it in DEPENDS (the target does not exist when PX4 walks
    # EXTERNAL_MODULES_LOCATION), so wire it post-hoc — add_dependencies is
    # order-agnostic and the symbols resolve at the final px4 link.
    if(_needs_work_queue AND TARGET px4_work_queue)
        add_dependencies(${NPX_MODULE} px4_work_queue)
    endif()

    # nros-cpp is C++ and pulls libstdc++ symbols; make sure the C++ driver is
    # used even if this module's own sources are C.
    set_target_properties(${NPX_MODULE} PROPERTIES LINKER_LANGUAGE CXX)
endfunction()
