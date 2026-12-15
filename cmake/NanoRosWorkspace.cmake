# cmake/NanoRosWorkspace.cmake — Phase 219.I
#
# Workspace-root + per-pkg cmake-fn pair that gives a pure-C/C++
# multi-pkg workspace the same `[workspace]` discipline cargo gives a
# Rust workspace:
#
# Workspace-root CMakeLists.txt:
#
#     cmake_minimum_required(VERSION 3.22)
#     project(my_ws LANGUAGES C CXX)
#     nano_ros_workspace(
#         NROS_REPO_DIR /path/to/nano-ros     # or set
#                                             # -DNROS_REPO_DIR=… or
#                                             # let the auto-walk find
#                                             # `nros-sdk-index.toml`
#         BACKEND       zenoh                 # zenoh | xrce | cyclonedds
#         PLATFORM      posix                 # posix | … (default posix)
#         SUBDIRS       src/talker_pkg
#                       src/listener_pkg
#                       src/cpp_entry
#     )
#
# Per-pkg subdir CMakeLists.txt (Node + Entry pkgs):
#
#     cmake_minimum_required(VERSION 3.22)
#     project(talker_pkg LANGUAGES C CXX)
#     nano_ros_workspace_pkg_guard()
#     nros_find_interfaces(LANGUAGE CPP SKIP_INSTALL)
#     nano_ros_node_register(NAME talker
#                            CLASS talker_pkg::Talker
#                            SOURCES src/Talker.cpp
#                            DEPLOY linux)
#
# `nano_ros_workspace_pkg_guard()` is the dual:
#
#   * Inside a workspace — returns immediately (the workspace root
#     already imported nano-ros + included the cmake-fn helpers).
#   * Standalone — replicates the workspace-root body so the same
#     subdir CMakeLists builds solo (preserves the single-pkg
#     copy-out path).
#
# Net effect: every Node/Entry pkg CMakeLists is one canonical shape;
# users decide between "workspace" and "standalone" at the root, not
# in every leaf.
#
# Phase 219 workflow review Gaps 1 + 2 closed.

if(DEFINED _NROS_WORKSPACE_INCLUDED)
    return()
endif()
set(_NROS_WORKSPACE_INCLUDED TRUE)

# CACHE INTERNAL, not a normal var: this file's functions `include()` sibling
# modules, and inside a function body `CMAKE_CURRENT_LIST_DIR` names the
# CALLER's file. A plain `set(_X ${CMAKE_CURRENT_LIST_DIR})` at file scope is
# also dropped when an including frame pops — the `_NROS_ENTRY_DIR` pattern,
# which broke every freertos workspace member in 287-W6.
set(_NROS_WORKSPACE_DIR "${CMAKE_CURRENT_LIST_DIR}"
    CACHE INTERNAL "dir of NanoRosWorkspace.cmake")

# `_nros_find_root` — the checkout-marker walk — lives in its own module so the
# shared-cargo-dir key (issue 1904) can ask it without this file's side effects.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCheckoutRoot.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosFeatureImage.cmake")  # issue 2702
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue 2200
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRosEdition.cmake")
# phase-530 W5 -- `nros_configure_hook`, the one `nros configure` call every
# hooked host makes (RFC-0120 D5).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosConfigureHook.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosInterfacePackages.cmake")  # #6333
# phase-484 W8 — refuse a retired `NANO_ROS_*` name the workspace set.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRetiredNames.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSystemInclude.cmake")  # issue 2587
nros_refuse_retired_names()


# ---------------------------------------------------------------------------
# Resolve the nano-ros root from (in priority order — RFC-0103 D3/D6, the
# order `nros`'s `nano_ros_root::resolve` uses):
#   1. explicit `<NROS_REPO_DIR>` arg (workspace-root call),
#   2. `-DNROS_REPO_DIR=…` cache var (an explicit argument too),
#   3. the checkout that ENCLOSES <start_dir>,
#   4. the SDK root THIS MODULE lives in — the cmake twin of the `nros`
#      binary's own root (RFC-0103 D6, amended 2026-10-12): a module reached
#      from a checkout or an installed `share/nano-ros` sits inside the root it
#      belongs to, so nobody needs to export one.
# No environment variable is read. `$NROS_REPO_DIR` was rung 4 until the D6
# amendment — an inherited value names whichever checkout last ran
# `activate.sh`, not the one being built (issue 1280).
# `$NANO_ROS_ROOT` in the ENVIRONMENT is retired and refused. Writes the
# resolved path to <out_var>
# (PARENT_SCOPE) or errors via FATAL_ERROR with a hint when nothing resolves.
# ---------------------------------------------------------------------------
function(_nros_resolve_root explicit start_dir out_var)
    if(DEFINED ENV{NANO_ROS_ROOT})
        # RFC-0103 D6.
        message(FATAL_ERROR
            "nano-ros: the ENVIRONMENT variable NANO_ROS_ROOT is retired — pass "
            "-DNROS_REPO_DIR=<path> instead.")
    endif()
    if(explicit AND NOT explicit STREQUAL "")
        set(${out_var} "${explicit}" PARENT_SCOPE)
        return()
    endif()
    if(DEFINED NROS_REPO_DIR AND NOT NROS_REPO_DIR STREQUAL "")
        set(${out_var} "${NROS_REPO_DIR}" PARENT_SCOPE)
        return()
    endif()
    _nros_find_root("${start_dir}" _walked)
    if(NOT _walked STREQUAL "_NROS_ROOT-NOTFOUND")
        set(${out_var} "${_walked}" PARENT_SCOPE)
        return()
    endif()
    # `_NROS_WORKSPACE_DIR` is `<root>/cmake`, captured CACHE INTERNAL at file
    # scope (inside a function `CMAKE_CURRENT_LIST_DIR` names the CALLER).
    _nros_find_root("${_NROS_WORKSPACE_DIR}" _own)
    if(NOT _own STREQUAL "_NROS_ROOT-NOTFOUND")
        set(${out_var} "${_own}" PARENT_SCOPE)
        return()
    endif()
    message(FATAL_ERROR
        "nano-ros: cannot locate nano-ros root from '${start_dir}' nor from this\n"
        "  module's own location '${_NROS_WORKSPACE_DIR}'.\n"
        "  Pass NROS_REPO_DIR to `nano_ros_workspace()`, set the\n"
        "  -DNROS_REPO_DIR=<path> cache var, or run from inside a nano-ros\n"
        "  checkout.")
endfunction()

# ---------------------------------------------------------------------------
# Internal one-shot import: `add_subdirectory(<nano-ros>)` + include the
# cmake-fn helpers. Idempotent — second call is a no-op.
# ---------------------------------------------------------------------------
function(_nros_import_once nano_ros_root)
    if(TARGET NanoRos::NanoRosCpp OR TARGET NanoRos::NanoRos)
        return()
    endif()
    # The cmake-fn modules need NROS_PLATFORM / NROS_RMW visible
    # to the `add_subdirectory()` body; callers must have set them on
    # PARENT_SCOPE before calling _nros_import_once (workspace-root does
    # this in nano_ros_workspace(); standalone does this in the guard).
    # We rely on directory-scope visibility — both call sites set them
    # at top of their function bodies, so child directories inherit.
    add_subdirectory("${nano_ros_root}" "${CMAKE_BINARY_DIR}/nano_ros")
    include("${nano_ros_root}/cmake/NanoRosNodeRegister.cmake")
    include("${nano_ros_root}/cmake/NanoRosEntry.cmake")
endfunction()

# ---------------------------------------------------------------------------
# _nano_ros_order_subdirs(<ws_root> <subdirs> <out_var>) — phase-348 W4
#
# Reorder `subdirs` so each package follows the workspace packages it depends
# on, via `nros dev ws order --subdir …`. Asks the CLI rather than parsing
# package.xml here: the dependency scan already exists in one place, and cmake
# growing a second `<depend>` reader is the two-derivations defect.
#
# The CLI filters the requested set out of the FULL workspace order, so a
# package that sits between two requested ones still orders them correctly even
# though it is not itself in the list (a bringup package, typically — it is
# passed as SYSTEM rather than as a subdir).
# ---------------------------------------------------------------------------
function(_nano_ros_order_subdirs ws_root subdirs out_var)
    if(NOT _NANO_ROS_CODEGEN_TOOL)
        include("${_NROS_WORKSPACE_DIR}/NanoRosBootstrapCodegen.cmake")
        nros_bootstrap_codegen()
    endif()
    if(NOT _NANO_ROS_CODEGEN_TOOL)
        message(FATAL_ERROR
            "nano_ros_workspace(ORDER_FROM_DEPENDS): no `nros` binary — the "
            "order is derived by the CLI, not parsed here. Run "
            "`./scripts/bootstrap.sh` (contributors: `just setup-cli`) and "
            "`source ./activate.sh`.")
    endif()

    set(_args "")
    foreach(_s IN LISTS subdirs)
        list(APPEND _args --subdir "${_s}")
    endforeach()

    execute_process(
        COMMAND "${_NANO_ROS_CODEGEN_TOOL}" dev ws order
                --workspace "${ws_root}" ${_args}
        OUTPUT_VARIABLE _ordered
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)

    # A cycle, or a subdir naming no package, is FATAL rather than a fallback
    # to the authored order: silently building in the order someone happened to
    # type is how the constraint stops being checked at all.
    if(NOT _rc EQUAL 0)
        message(FATAL_ERROR
            "nano_ros_workspace(ORDER_FROM_DEPENDS): `nros dev ws order` failed "
            "(${_rc}).\n${_err}")
    endif()

    # Issue 2200 -- split line by line, never through a cmake list; a dir that
    # a list cannot hold then fails the count check below instead of merging.
    nros_cli_rows(_row "${_ordered}")
    set(_out "")
    foreach(_i IN LISTS _row_INDICES)
        list(APPEND _out "${_row_${_i}}")
    endforeach()

    list(LENGTH subdirs _want)
    list(LENGTH _out _got)
    if(NOT _want EQUAL _got)
        message(FATAL_ERROR
            "nano_ros_workspace(ORDER_FROM_DEPENDS): asked to order ${_want} "
            "subdir(s), got ${_got} back. Refusing to build a set that is not "
            "the one requested.")
    endif()

    set(${out_var} "${_out}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# Public — `nano_ros_workspace(SYSTEM … BACKEND … PLATFORM … SUBDIRS …
#                              [ORDER_FROM_DEPENDS] [NO_PLAN])`
#
# `NO_PLAN` (RFC-0071 D19): every image this root builds is an OWNED entry and
# the bringup has no launch file, so there is no model to plan. SYSTEM still
# names the bringup, because its `[system] features` are the capability axes
# the runtime is imported with; NO_PLAN skips only the configure hook and the
# metadata step, which plan a model.
# ---------------------------------------------------------------------------
function(nano_ros_workspace)
    cmake_parse_arguments(_NRW
        "ORDER_FROM_DEPENDS;NO_PLAN"
        "SYSTEM;BACKEND;PLATFORM;EDITION;NROS_REPO_DIR;NANO_ROS_ROOT;WORKSPACE_ROOT"
        "SUBDIRS;IMAGES;CARGO_NODES"
        ${ARGN})

    # phase-484 W8 — `NROS_REPO_DIR` is the keyword; the retired `NANO_ROS_ROOT`
    # keyword is still parsed only so that passing it is an error naming it.
    nros_refuse_retired_root_keyword(_NRW nano_ros_workspace)

    # Where the WORKSPACE is, as opposed to where this root happens to sit.
    #
    # phase-383 W10.a. Every hand-written root lives AT the workspace root, so
    # `CMAKE_SOURCE_DIR` was both, and the code below used it for both. A
    # GENERATED root does not: RFC-0065 D3/D8 put it under `build/<coord>/`,
    # which made the bringup lookup search the build directory —
    #
    #   nano_ros_workspace: could not resolve the capability axes of SYSTEM
    #   'demo_bringup': no bringup pkg named 'demo_bringup' in
    #   .../examples/workspaces/c/build/posix-zenoh
    #
    # — the first configure of the first cmake workspace `nros build` tried.
    #
    # Defaulting to `CMAKE_SOURCE_DIR` keeps every hand-written root building
    # exactly as before, so this is additive during the migration D13 sequences.
    # SUBDIRS stay relative to THIS file (the generator writes them that way),
    # so they deliberately keep using `CMAKE_SOURCE_DIR`.
    if(NOT _NRW_WORKSPACE_ROOT)
        set(_NRW_WORKSPACE_ROOT "${CMAKE_SOURCE_DIR}")
    endif()
    # The generator writes it RELATIVE, so the generated file stays
    # byte-identical across machines (W3.c). Resolve it here, against the
    # calling list file, because everything downstream hands it to a tool that
    # would otherwise resolve it against its OWN working directory: `nros config
    # show --workspace ../..` reported `no bringup pkg named 'demo_bringup' in
    # ../..`, the same failure one layer along. Absolute input is a no-op, so
    # the hand-written default is unaffected.
    get_filename_component(_NRW_WORKSPACE_ROOT "${_NRW_WORKSPACE_ROOT}"
        ABSOLUTE BASE_DIR "${CMAKE_CURRENT_SOURCE_DIR}")

    # issue 0949 — PUBLISH it. `nros_resolve_board_facts` looks for the
    # workspace in this order:
    #
    #     NROS_WORKSPACE_DIR -> APPLICATION_SOURCE_DIR -> CMAKE_SOURCE_DIR
    #
    # and NOTHING SET THE FIRST ONE. So a GENERATED root fell through to
    # `CMAKE_SOURCE_DIR`, which for RFC-0065 D8 is `build/<coord>/` — a
    # directory with no `system.toml`. Board facts were therefore never
    # delivered for a migrated workspace: no NROS_BOARD, no NROS_BOARD_TOML, no
    # NROS_NETSTACK, for embedded images too. The resolution above already knew
    # the right answer; it just kept it to itself.
    #
    # CACHE INTERNAL because board-facts resolves in a different scope, and a
    # plain `set()` here dies with this function's frame — the `_NROS_ENTRY_DIR`
    # pitfall.
    #
    # NB the near-homonym above: `_NROS_WORKSPACE_DIR` (underscore) is the cmake
    # MODULE directory, unrelated to this. Pre-existing, and worth reading twice.
    set(NROS_WORKSPACE_DIR "${_NRW_WORKSPACE_ROOT}"
        CACHE INTERNAL "issue 0949: the workspace root board-facts resolves from")

    # Where the bringup is, once, for every reader below (#6333): it may sit in
    # a group folder. Refused when it is missing, never skipped.
    set(_nrw_system_dir "")
    if(_NRW_SYSTEM)
        nros_workspace_bringup_dir(nano_ros_workspace "${_NRW_WORKSPACE_ROOT}" "${_NRW_SYSTEM}"
            _nrw_system_dir)
    endif()

    # phase-530 W5 (RFC-0120 D5) -- `nros configure` for the image this
    # configure builds, BEFORE the import below and every reader in it, so a
    # plain `cmake -S build/<coord>` takes one pass. The project is this
    # workspace (the caller said so: WORKSPACE_ROOT), the system.toml its
    # bringup's. The image: the identity `nros build` passes
    # (`-DNROS_CONFIGURED_IMAGE`), else `-DNROS_IMAGE`, else the images the
    # generated root states it was written for (`IMAGES`): one is configured
    # and located; several (a coordinate shared by images, before phase-530
    # W3's union) are each configured and none is located; a root that names
    # none (hand-written) configures every image and locates none.
    # Under `nros build` it finds the stamp current and returns at once.
    if(_NRW_SYSTEM AND NOT _NRW_NO_PLAN)
        nros_configure_hook_image(_nrw_image)
        if(NOT "${_nrw_image}" STREQUAL "")
            set(_nrw_image_arg IMAGE "${_nrw_image}")
        elseif(NOT "${_NRW_IMAGES}" STREQUAL "")
            set(_nrw_image_arg IMAGES ${_NRW_IMAGES})
        else()
            set(_nrw_image_arg ALL_IMAGES)
        endif()
        nros_configure_hook(DIR "${_nrw_system_dir}"
            PROJECT "${_NRW_WORKSPACE_ROOT}" ${_nrw_image_arg}
            ROAD "nano_ros_workspace()")
    endif()

    # GitHub #3866 (issue 2582). A hand-written root that names its image
    # (`-DNROS_IMAGE=<id>`) builds that image, so the image's own rows
    # (`[image.<id>.knobs.*]`, `[image.<id>] env`, its `transport`) reach every
    # cargo command this configure spawns, as they do for a standalone leaf and
    # for the root `nros build` generates. Read through the one reader, BEFORE
    # the import below, because the import is where the carrier attaches. A
    # generated root (`NROS_CONFIGURED_IMAGE`) already set the carrier, so it is
    # not read twice. A hand-written root that names no image is refused when
    # its bringup states such rows, rather than building with the defaults.
    if(_NRW_SYSTEM AND NOT DEFINED NROS_CONFIGURED_IMAGE)
        nros_configure_hook_image(_nrw_image)
        if(NOT "${_nrw_image}" STREQUAL "")
            nano_ros_read_leaf_system(DIR "${_nrw_system_dir}"
                IMAGE "${_nrw_image}" CLAIM)
        else()
            nros_system_toml_expanded(
                "${_nrw_system_dir}/system.toml" _nrw_system_read
                nano_ros_workspace)
            file(STRINGS "${_nrw_system_read}"
                _nrw_image_rows REGEX "^[ \t]*\\[image\\.[^]]+\\.(knobs|env)[].]")
            if(_nrw_image_rows)
                # GitHub #5405. The rows can only be lost if this native
                # configure could be building one of the bringup's images, which
                # needs a HOST image. A board-only bringup (every image on a
                # cross board) is built here as a host build of its components,
                # which is no declared image, so its per-image rows are not this
                # build's to apply: say so, and go on.
                nros_resolve_cli(_nrw_nros CONTEXT
                    "nano_ros_workspace (${_nrw_system_dir}/system.toml)")
                execute_process(
                    COMMAND "${_nrw_nros}" dev image leaf-system
                            "${_nrw_system_dir}"
                            --nano-ros-path "${_NROS_CONFIGURE_HOOK_ROOT}" --host-images
                    OUTPUT_VARIABLE _nrw_hi_out ERROR_VARIABLE _nrw_hi_err
                    RESULT_VARIABLE _nrw_hi_rc OUTPUT_STRIP_TRAILING_WHITESPACE)
                if(COMMAND nros_codegen_tool_reconfigure)
                    nros_codegen_tool_reconfigure("${_nrw_nros}")
                endif()
                if(NOT _nrw_hi_rc EQUAL 0)
                    nros_cli_failure(_nrw_hi_why "${_nrw_hi_rc}" "${_nrw_hi_err}")
                    message(FATAL_ERROR "nano_ros_workspace: ${_nrw_system_dir}/system.toml: "
                        "${_nrw_hi_why}")
                endif()
                set(_nrw_all_images "")
                set(_nrw_host_images "")
                if(_nrw_hi_out MATCHES "(^|\n)NROS_LEAF_IMAGES=([^\n]*)")
                    set(_nrw_all_images "${CMAKE_MATCH_2}")
                endif()
                if(_nrw_hi_out MATCHES "(^|\n)NROS_LEAF_HOST_IMAGES=([^\n]*)")
                    set(_nrw_host_images "${CMAKE_MATCH_2}")
                endif()
                if("${_nrw_host_images}" STREQUAL "")
                    string(REPLACE ";" ", " _nrw_all_text "${_nrw_all_images}")
                    message(STATUS
                        "nano_ros_workspace: ${_nrw_system_dir} declares only board images "
                        "(${_nrw_all_text}), so this native configure builds none of them: "
                        "it is a host build of the bringup's components, and the images' "
                        "per-image knob and env rows do not apply to it. Build an image with "
                        "`nros build <id>` or its board's own build (west, -DNROS_IMAGE=<id>).")
                    # GitHub #5419 -- and its board facts are the host board's,
                    # not one of the images' (two on different boards are
                    # otherwise an ambiguity every facts consumer stops on).
                    set_property(GLOBAL PROPERTY NROS_BOARD_FACTS_HOST_BUILD ON)
                else()
                    string(REPLACE ";" ", " _nrw_host_text "${_nrw_host_images}")
                    message(FATAL_ERROR
                        "nano_ros_workspace: ${_nrw_system_dir}/system.toml states per-image "
                        "knob or env rows, but this configure names no image, so they would "
                        "not reach the build. Configure with -DNROS_IMAGE=<id> to build one "
                        "of its host images (${_nrw_host_text}), or build it with "
                        "`nros build <id>`.")
                endif()
            endif()
        endif()
    endif()

    # Defaults: backend = zenoh, platform = posix, ROS edition = humble.
    if(NOT _NRW_BACKEND)
        set(_NRW_BACKEND zenoh)
    endif()
    # phase-368 — a `-DNROS_RMW=<x>` on the configure line used to be
    # SILENTLY overridden by the BACKEND argument: this function stamps the
    # workspace-wide RMW from BACKEND, and the cache variable simply lost.
    # Measured cost: a configure that said cyclonedds linked zenoh with no
    # hint. The BACKEND argument stays authoritative (the workspace root is
    # the one place that declares the system), but losing has to be LOUD.
    # Roots that WANT the flag respected forward it explicitly:
    #     if(NOT DEFINED NROS_RMW)
    #         set(NROS_RMW cyclonedds)
    #     endif()
    #     nano_ros_workspace(BACKEND ${NROS_RMW} …)
    # (the shape the scaffolded template ships).
    if(DEFINED CACHE{NROS_RMW} AND NOT "$CACHE{NROS_RMW}" STREQUAL "${_NRW_BACKEND}")
        message(WARNING
            "nano_ros_workspace: -DNROS_RMW=$CACHE{NROS_RMW} is OVERRIDDEN by this "
            "workspace's `BACKEND ${_NRW_BACKEND}` — the build links ${_NRW_BACKEND}. "
            "To switch the RMW, edit the BACKEND argument in the root CMakeLists.txt "
            "(or make the root forward the flag: `nano_ros_workspace(BACKEND "
            "\${NROS_RMW} …)` guarded by `if(NOT DEFINED NROS_RMW)`).")
    endif()
    if(NOT _NRW_PLATFORM)
        set(_NRW_PLATFORM posix)
    endif()
    # phase-304 W2b (RFC-0056) — the ROS edition axis. Drives BOTH the codegen
    # type-hash AND the runtime `ros-<edition>` keyexpr feature from one value,
    # so they can never disagree. Absent → humble (byte-identical to pre-W2b).
    _nros_resolve_ros_edition("${_NRW_EDITION}" _NRW_EDITION)

    # Resolve the nano-ros root (priority chain in _nros_resolve_root).
    _nros_resolve_root("${_NRW_NROS_REPO_DIR}"
                       "${CMAKE_CURRENT_SOURCE_DIR}"
                       _nros_root)

    # Stamp the resolution so subdirs + the per-pkg guard reuse it
    # without re-walking. PARENT_SCOPE here = the workspace-root scope.
    set(NROS_REPO_DIR        "${_nros_root}"      PARENT_SCOPE)
    set(NROS_PLATFORM    "${_NRW_PLATFORM}"   PARENT_SCOPE)
    set(NROS_RMW         "${_NRW_BACKEND}"    PARENT_SCOPE)
    set(NROS_ROS_EDITION "${_NRW_EDITION}"    PARENT_SCOPE)

    # Also set them in the local fn scope so _nros_import_once's
    # add_subdirectory body sees them directly (PARENT_SCOPE writes
    # don't reach the current fn frame).
    set(NROS_REPO_DIR        "${_nros_root}")
    set(NROS_PLATFORM    "${_NRW_PLATFORM}")
    set(NROS_RMW         "${_NRW_BACKEND}")
    set(NROS_ROS_EDITION "${_NRW_EDITION}")

    # phase-323 W1 — the capability axes, BEFORE the import.
    #
    # `SYSTEM` already names the bringup; it was simply read too late. The
    # metadata call below runs AFTER `_nros_import_once`, but `nros-c` /
    # `nros-cpp` read `NROS_FEATURES` during the `add_subdirectory` body
    # (`set(_caps ${NROS_FEATURES})`), so a value set afterwards is a value
    # nobody sees. The workspace cache read `NROS_FEATURES:STRING=` and NO
    # declared capability reached the C/C++ build — issue 0353.
    #
    # This is the same treatment `BACKEND` already gets a few lines up, and for
    # the same reason: the axis has to be resolved before the import that
    # consumes it.
    #
    # The list comes from the CLI rather than from parsing `system.toml` here,
    # because `SystemToml::capability_enabled` is the SSoT accessor — it honours
    # the generic `[system].features` list AND the deprecated typed blocks, and
    # a cmake-side regex would be exactly the second source phase-314 spent its
    # length removing.
    if(_NRW_SYSTEM)
        if(NOT NROS_BIN)
            include("${_nros_root}/cmake/NanoRosCodegenCore.cmake")
            nros_resolve_cli(NROS_BIN CONTEXT "nano_ros_workspace")
        endif()
        set(_caps_cmake "${CMAKE_BINARY_DIR}/nros_capabilities.cmake")
        # Issue 2700 -- the image this configure builds, when it names one.
        _nros_feature_image_arg(_caps_image)
        execute_process(
            COMMAND "${NROS_BIN}" config show
                    --workspace "${_NRW_WORKSPACE_ROOT}"
                    --system "${_NRW_SYSTEM}"
                    --format cmake
                    ${_caps_image}
            OUTPUT_FILE "${_caps_cmake}"
            RESULT_VARIABLE _caps_rc
            ERROR_VARIABLE  _caps_err)
        if(NOT _caps_rc EQUAL 0)
            # Fail loudly. A capability that silently fails to resolve is the
            # defect this wave closes, and a warning here would recreate it.
            nros_cli_failure(_caps_why "${_caps_rc}" "${_caps_err}")
            message(FATAL_ERROR
                "nano_ros_workspace: could not resolve the capability axes of "
                "SYSTEM '${_NRW_SYSTEM}', ${_caps_why}")
        endif()
        include("${_caps_cmake}")
        # Issue 0745 — LOWER the axes too: `nros_lower_system_features` was
        # defined (phase-261 W5) but called from no path, so the C/C++
        # lowering (e.g. NROS_SYSTEM_PARAM_SERVICES for ComponentNode's
        # launch-seed adoption) never reached component TUs.
        include("${_nros_root}/cmake/NanoRosCapabilities.cmake")
        nros_lower_system_features("${NROS_FEATURES}")
        # Re-configure when the declaration changes.
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
            "${_nrw_system_dir}/system.toml")
        set(NROS_FEATURES "${NROS_FEATURES}" PARENT_SCOPE)
        # Issue 2557: which bringup this configure's libraries are built for,
        # so `nano_ros_entry(BRINGUP <other>)` can compare (nros_entry_axes_agree).
        set_property(GLOBAL PROPERTY NROS_WORKSPACE_SYSTEM "${_NRW_SYSTEM}")
        set_property(GLOBAL PROPERTY NROS_WORKSPACE_SYSTEM_DIR "${_nrw_system_dir}")
        set_property(GLOBAL PROPERTY NROS_WORKSPACE_ROOT_DIR "${_NRW_WORKSPACE_ROOT}")
    else()
        # Issue 1261 — no SYSTEM, so no capability axes reach the library
        # build. That is correct for a workspace with no bringup ("workspaces
        # without a Bringup pkg are valid"), and wrong for one whose bringup
        # declares a capability: codegen reads that declaration through
        # `nros configure`, so the generated entry calls e.g.
        # `nros_cpp_register_parameter_services` while nros-cpp was built
        # without `param-services`, and the disagreement surfaced only at LINK
        # as an undefined symbol. Ask the same SSoT accessor with no `--system`
        # (it answers for the default or only bringup and fails when there is
        # none) and refuse here, naming the argument, if it declares anything.
        # OPTIONAL: a bringup-less workspace never needed the CLI here, and
        # with no CLI there is no codegen to disagree with.
        set(_nrw_cli "${NROS_BIN}")
        if(NOT _nrw_cli)
            include("${_nros_root}/cmake/NanoRosCodegenCore.cmake")
            nros_resolve_cli(_nrw_cli OPTIONAL CONTEXT "nano_ros_workspace")
        endif()
        set(_caps_rc 1)
        if(_nrw_cli)
            execute_process(
                COMMAND "${_nrw_cli}" config show
                        --workspace "${_NRW_WORKSPACE_ROOT}"
                        --format cmake
                OUTPUT_VARIABLE _caps_out
                RESULT_VARIABLE _caps_rc
                ERROR_QUIET)
        endif()
        if(_caps_rc EQUAL 0 AND _caps_out MATCHES "set\\(NROS_FEATURES \"([^\"]+)\"")
            set(_declared "${CMAKE_MATCH_1}")
            set(_bringup "<bringup pkg>")
            if(_caps_out MATCHES "\\(([^()\n]*)/system\\.toml\\)")
                get_filename_component(_bringup "${CMAKE_MATCH_1}" NAME)
            endif()
            string(REPLACE ";" ", " _declared "${_declared}")
            # issue 1261.
            message(FATAL_ERROR
                "nano_ros_workspace: no SYSTEM argument, but the workspace's "
                "bringup `${_bringup}` declares capabilities (${_declared}).\n"
                "Without SYSTEM the C/C++ libraries are built without them while "
                "the generated code calls them, which fails at link with an "
                "undefined symbol. Pass `SYSTEM ${_bringup}` to "
                "nano_ros_workspace().")
        endif()
    endif()

    _nros_import_once("${_nros_root}")

    # phase-445 W5 — the ament / rclcpp surface, at WORKSPACE scope, before any
    # SUBDIRS package is added.
    #
    # A plain `find_package(nano_ros)` in a package includes this module, which
    # is how a nano-ros package (the features workspace's `find_package(nano_ros)`
    # then `find_package(custom_msgs)`) resolves a workspace interface package.
    # A STOCK ROS 2 package never calls it: `local-msg-package/src/consumer` and
    # `workspace-shadowing/src/consumer` go straight to `find_package(rclcpp)` /
    # `find_package(<msg pkg>)`, and relied on their hand-written umbrella to
    # have included this first — the umbrella RFC-0098 D9 deleted. Without it,
    # `find_package(local_msgs)` finds no config and the workspace's shadowing
    # `std_msgs` loses to the ambient one, because the workspace Find-stubs
    # (`_nros_emit_workspace_find_stubs`, run at include time against
    # `NROS_INTERFACE_SEARCH_PATH`) are never emitted.
    #
    # AFTER the import (the module asserts nros-cpp is loaded) and inside this
    # function, so the SUBDIRS added below inherit its `CMAKE_MODULE_PATH`. Its
    # include guard is inherited too, so a package's own `find_package(nano_ros)`
    # re-include is the no-op it already was on a second include.
    include("${_nros_root}/cmake/NanoRosAmentSurface.cmake")

    # Optional: workspace metadata for `nros plan` consumption. SYSTEM
    # arg threads through; if absent we skip — workspaces without a
    # Bringup pkg are valid (single-Entry self-bringup mode).
    if(_NRW_SYSTEM AND NOT _NRW_NO_PLAN)
        include("${_nros_root}/cmake/nano_ros_workspace_metadata.cmake")
        nano_ros_workspace_metadata(SYSTEM "${_NRW_SYSTEM}"
                                    WORKSPACE_ROOT "${_NRW_WORKSPACE_ROOT}")
    endif()

    # phase-348 W4 — ORDER_FROM_DEPENDS derives the add_subdirectory() order
    # from each package's `<depend>` tags instead of trusting the order the
    # SUBDIRS list happens to be written in.
    #
    # The SET stays authored and the ORDER becomes derived, deliberately. A
    # workspace's SUBDIRS list is filtered by PLATFORM (`if(NROS_BOARD
    # STREQUAL …) list(APPEND …)`), and which board is active is a SELECTION,
    # not a dependency — no `<depend>` can express it. So discovery replaces
    # the half it can prove and leaves the half it cannot.
    #
    # What this removes is the standing comment in every workspace CMakeLists,
    # "Node pkgs BEFORE entries so the entry codegen sees their
    # nano_ros_node_register metadata" — a real constraint that the entry
    # packages ALREADY state as `<exec_depend>talker_pkg</exec_depend>`, and
    # that a hand-maintained list can silently get wrong.
    if(_NRW_ORDER_FROM_DEPENDS AND _NRW_SUBDIRS)
        _nano_ros_order_subdirs("${_NRW_WORKSPACE_ROOT}" "${_NRW_SUBDIRS}" _NRW_SUBDIRS)
    endif()

    # Issue 1304 — every member opens with `find_package(nano_ros REQUIRED)`,
    # and nano_rosConfig.cmake was located through `nano_ros_ROOT`, which only
    # `activate.sh` exported (and since RFC-0103 D6's 2026-10-12 amendment,
    # nothing does). So a workspace configured anywhere else — an
    # installed toolchain's (whose root came from `nros dev sdk root`), or the
    # book's `-DNROS_REPO_DIR=<checkout>` from an un-activated shell — resolved
    # the root, imported it, and then failed in its first member with "Could not
    # find a package configuration file provided by nano_ros". It passed only in
    # a sourced shell, which is every shell anyone who could notice had.
    #
    # The workspace has ALREADY resolved and imported one root; its members must
    # find that one, not whatever the environment names (a second root would be
    # a second import of a different tree). `nano_ros_DIR` is where find_package
    # looks first, and nano_rosConfig.cmake sits at the root itself. Function
    # scope, so it reaches exactly the add_subdirectory() calls below.
    set(nano_ros_DIR "${_nros_root}")

    # A source dir OUTSIDE this build tree needs an explicit BINARY dir.
    #
    # phase-383 W10.a — the generated root sits in `build/<coord>/` and its
    # SUBDIRS point back OUT (`../../src/talker_pkg`), which `add_subdirectory`
    # rejects without a second argument. A hand-written root's subdirs are all
    # below it, so this never came up. Derive the binary dir from the package
    # NAME rather than the path, so `../../src/talker_pkg` does not become a
    # binary tree with `..` components in it.
    # CARGO_NODES — `<pkg> <dir> <name> <class>` per Rust node package that
    # ships no CMakeLists.txt, derived by the CLI from the bringup's
    # `[[component]]` rows. Registered BEFORE the SUBDIRS, so a package added
    # below that plans a typed entry already sees their metadata rows, and
    # before the runtime umbrella below, which bundles every registered Rust
    # node. <dir> is relative to the workspace, like SUBDIRS.
    list(LENGTH _NRW_CARGO_NODES _nrw_cn_len)
    math(EXPR _nrw_cn_rem "${_nrw_cn_len} % 4")
    if(NOT _nrw_cn_rem EQUAL 0)
        message(FATAL_ERROR
            "nano_ros_workspace(CARGO_NODES): expected <pkg> <dir> <name> <class> "
            "tuples, got ${_nrw_cn_len} word(s): ${_NRW_CARGO_NODES}")
    endif()
    while(_NRW_CARGO_NODES)
        list(POP_FRONT _NRW_CARGO_NODES _nrw_cn_pkg _nrw_cn_dir _nrw_cn_name _nrw_cn_class)
        if(NOT IS_ABSOLUTE "${_nrw_cn_dir}")
            set(_nrw_cn_dir "${_NRW_WORKSPACE_ROOT}/${_nrw_cn_dir}")
        endif()
        nros_register_cargo_node("${_nrw_cn_pkg}" "${_nrw_cn_dir}"
                                 "${_nrw_cn_name}" "${_nrw_cn_class}")
    endwhile()

    foreach(_sub IN LISTS _NRW_SUBDIRS)
        if(IS_ABSOLUTE "${_sub}")
            set(_nrw_src "${_sub}")
        else()
            set(_nrw_src "${_NRW_WORKSPACE_ROOT}/${_sub}")
        endif()
        get_filename_component(_nrw_src "${_nrw_src}" ABSOLUTE)
        string(FIND "${_nrw_src}" "${CMAKE_SOURCE_DIR}/" _nrw_below)
        if(_nrw_below EQUAL 0)
            add_subdirectory("${_nrw_src}")
        else()
            get_filename_component(_nrw_name "${_nrw_src}" NAME)
            add_subdirectory("${_nrw_src}" "${CMAKE_BINARY_DIR}/pkg/${_nrw_name}")
        endif()
    endforeach()

    # Phase 241 W11 (Option D) — if this configure contains a Rust Node pkg, synthesise the
    # per-configure runtime umbrella (nros-cpp + all workspace Rust nodes, one staticlib)
    # and re-point NanoRos::NanoRosCpp at it. No-op for pure-C / pure-C++ workspaces. Runs
    # AFTER the SUBDIRS loop so nros-metadata.json lists every registered node; the umbrella
    # archive swap is an INTERFACE property edit, evaluated at generate time.
    include("${_nros_root}/cmake/NanoRosRuntimeCrate.cmake")
    nros_synth_runtime_umbrella(BACKEND "${_NRW_BACKEND}" PLATFORM "${_NRW_PLATFORM}" EDITION "${_NRW_EDITION}")
endfunction()

# ---------------------------------------------------------------------------
# Public — `nano_ros_workspace_pkg_guard([NROS_REPO_DIR <path>])`
#
# Top-of-CMakeLists call in every Node + Entry pkg subdir. Inside a
# workspace it is a no-op; standalone it bootstraps the same way the
# workspace root would.
# ---------------------------------------------------------------------------
function(nano_ros_workspace_pkg_guard)
    if(TARGET NanoRos::NanoRosCpp OR TARGET NanoRos::NanoRos)
        return()
    endif()

    cmake_parse_arguments(_NRG
        ""
        "NROS_REPO_DIR;NANO_ROS_ROOT;BACKEND;PLATFORM"
        ""
        ${ARGN})

    # phase-484 W8 — `NROS_REPO_DIR` is the keyword; the retired `NANO_ROS_ROOT`
    # keyword is still parsed only so that passing it is an error naming it.
    nros_refuse_retired_root_keyword(_NRG nano_ros_workspace_pkg_guard)

    if(NOT _NRG_BACKEND)
        if(NROS_RMW)
            set(_NRG_BACKEND "${NROS_RMW}")
        else()
            set(_NRG_BACKEND zenoh)
        endif()
    endif()
    if(NOT _NRG_PLATFORM)
        if(NROS_PLATFORM)
            set(_NRG_PLATFORM "${NROS_PLATFORM}")
        else()
            set(_NRG_PLATFORM posix)
        endif()
    endif()

    _nros_resolve_root("${_NRG_NROS_REPO_DIR}"
                       "${CMAKE_CURRENT_SOURCE_DIR}"
                       _nros_root)

    # Direct-scope sets so the cmake-fn helpers + add_subdirectory body
    # see them. PARENT_SCOPE keeps them visible to the rest of the
    # pkg's CMakeLists too.
    set(NROS_REPO_DIR     "${_nros_root}"     PARENT_SCOPE)
    set(NROS_PLATFORM "${_NRG_PLATFORM}"  PARENT_SCOPE)
    set(NROS_RMW      "${_NRG_BACKEND}"   PARENT_SCOPE)
    set(NROS_REPO_DIR     "${_nros_root}")
    set(NROS_PLATFORM "${_NRG_PLATFORM}")
    set(NROS_RMW      "${_NRG_BACKEND}")

    _nros_import_once("${_nros_root}")
endfunction()
