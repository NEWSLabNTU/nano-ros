# cmake/NanoRosVerbs.cmake — RFC-0048 (phase-287 W3): the two role verbs.
#
# `find_package(nano_ros)` pulls this in. It defines the two verbs a nano-ros
# package uses in place of a bare `add_executable`, matching the two roles a
# ROS 2 developer already distinguishes:
#
#   * nano_ros_add_executable(<name> <sources…>) — a STANDALONE ENTRY (own
#     `main` / self-bringup). Emits `add_executable` on native/FreeRTOS/NuttX/
#     ThreadX and `add_library`-into-Zephyr's-`app` on Zephyr; the platform
#     choice is hidden inside `nano_ros_entry`, so the call is identical
#     everywhere.
#   * nano_ros_add_node(<name> <sources…> CLASS <ns::Class>) — a WORKSPACE
#     COMPONENT (no own `main`; registered into a carrier ELF). Always a
#     component library.
#
# Interface codegen is authoritative through `nros_find_interfaces`, which reads
# the package's `package.xml` `<depend>` closure and shells `nros dev codegen
# resolve-deps` (the proven path every example uses; it resolves well-known ROS
# packages the CLI knows, so no in-tree bundle or sourced ROS install is needed).
# A leaf's `find_package(<msg_pkg> REQUIRED)` line satisfies the ament shape (via
# the compat find-stubs) and validates the dependency; the generation itself is
# driven here from `package.xml`, so C and C++ leaves stay byte-identical.

# #6000 -- the Zephyr program selector (`nros_zephyr_program_selected`).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosZephyrPrograms.cmake")

include_guard(GLOBAL)

# issue 0326 — `_nros_is_zephyr()` lives here.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCodegenCore.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosArtifactLayout.cmake")  # issue 1852
# `nros_read_package_xml_body()` — see phase-348 W1.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPackageXml.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosDeviceLibraries.cmake")  # issue 3030
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosEntryAgreement.cmake")  # issue 1894

# `_nros_bootstrap` / `_nros_link` (root resolve + auto-link of the generated
# interface libs + platform — config internals since W8 retired the public
# spelling). Imported already by the config, but keep the include so the verbs
# are usable if a caller pulls this module directly.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosBootstrap.cmake")

# issue 1467 — `nros_link_runtime_umbrella()`: the ONE decision about which
# runtime umbrella a target links, and whether the consumer wants one.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRuntimeUmbrella.cmake")

# issue 1523 — `_nros_set_component_lang()`: the ONE place that writes
# `NROS_COMPONENT_LANG`, and the one that refuses a non-canonical spelling.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosComponentLang.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPortedCxx.cmake")  # phase-518 — nros_ported_cxx_hosted

# ---------------------------------------------------------------------------
# _nros_infer_lang(<out_var> <sources…>)                    (phase-469 S3)
#   Which language these sources are, ASKED — `nros_language_of_sources()` in
#   NanoRosCodegenCore.cmake, the one producer, shared with `nano_ros_entry()`
#   and `nano_ros_node_register()`.
#
#   This used to match `\\.(cpp|cxx|cc|C)$` here and fall through to `c`, one of
#   three copies of that inference in this tree. "Mirrors the inference
#   nano_ros_entry does" is what the old comment claimed, and it was a claim
#   nothing checked: the third copy, in `nano_ros_node_register()`, fell through
#   the OTHER way (anything not exactly `.c` became CPP), so an unmapped
#   spelling was C here and C++ there.
#
#   THE DEFAULT IS STATED, NOT INHERITED: an unresolved list — no sources, or
#   only files that carry no language — reads `c` here, which is what the old
#   fallthrough produced for exactly these inputs. Every verb in this file
#   creates a C-family target, so `c` is the conservative answer: it sets
#   LINKER_LANGUAGE C and skips the C++ umbrella rather than dragging a second
#   Rust staticlib in.
# ---------------------------------------------------------------------------
function(_nros_infer_lang out_var)
    nros_language_of_sources(_lang
        CONTEXT "${PROJECT_NAME}"
        SOURCES ${ARGN})
    if(NOT _lang)
        set(_lang c)
    endif()
    message(VERBOSE "nano-ros: ${PROJECT_NAME}: verb language ${_lang}")
    set(${out_var} "${_lang}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# _nros_generate_declared_interfaces(<lang>)
#   Run interface codegen for the invoking package's declared interface deps —
#   but only when its package.xml actually declares one. A no-dep leaf (a pure
#   `nros::init` demo, or an own-msg pkg that generates via
#   nano_ros_generate_interfaces) would otherwise trip a spurious
#   "no interface packages resolved" warning from nros_find_interfaces.
# ---------------------------------------------------------------------------
function(_nros_generate_declared_interfaces lang)
    set(_pkgxml "${CMAKE_CURRENT_SOURCE_DIR}/package.xml")
    if(NOT EXISTS "${_pkgxml}")
        return()
    endif()
    nros_read_package_xml_body("${_pkgxml}" _body)
    if(_body MATCHES "<(depend|build_depend|exec_depend|run_depend|build_export_depend)>")
        # phase-403 -- a leaf's own `nros-codegen.toml`, if it has one.
        #
        # A package that CONSUMES an interface cannot bound it any other way.
        # The .msg belongs to someone else, so there is no bound to add there,
        # and `CapacityResolver::discover` walks up from the codegen OUTPUT
        # directory under the CMake binary tree -- not from the consumer's
        # source -- so a config sitting beside package.xml is not found.
        #
        # Beside package.xml is the discoverable place: it is where a consumer
        # already declares WHICH interfaces it wants, so it is where it says
        # how big they may be.
        set(_leaf_cfg)
        if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/nros-codegen.toml")
            set(_leaf_cfg CODEGEN_CONFIG "${CMAKE_CURRENT_SOURCE_DIR}/nros-codegen.toml")
        endif()
        nros_find_interfaces(LANGUAGE ${lang} SKIP_INSTALL ${_leaf_cfg})
    endif()
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_add_executable(<name> <sources…> [DEPLOY <target>…] [BOARD <board>]
#     [BRINGUP <dir>] [LAUNCH <launch.xml>] [LAUNCH_ARGS <k=v>…] [LANG c|cpp]
#     [PANIC <policy>] [DOMAIN_ID <n>] [LOCATOR <loc>] [IMAGE_NET <text>] [TYPED])
#
# Standalone entry. DEPLOY/BOARD default to the package.xml `<export>` tuple in
# W4; until then DEPLOY defaults to `linux` and an embedded board is passed
# explicitly (or comes from a prior `nano_ros_use_board`).
#
# 287-W6 workspace slice 3 — LAUNCH/TYPED pass through to
# `nano_ros_entry` so a workspace Entry pkg (multi-node carrier generated from
# a bringup launch manifest) can use the ament verb instead of the raw
# `nano_ros_entry(...)` call.
# ---------------------------------------------------------------------------
function(nano_ros_add_executable name)
    # #6000 -- an image of a several-program Zephyr sysbuild build builds one
    # program; the package's others belong to other images.
    nros_zephyr_program_selected("${name}" _nre_selected)
    if(NOT _nre_selected)
        return()
    endif()
    # phase-405 W1 — LOCATOR and ARGS dropped in lockstep with
    # `nano_ros_entry`. A verb that still accepted them would forward keywords
    # the callee no longer parses, which lands them in SOURCES.
    #
    # PANIC and LAUNCH_ARGS are parsed HERE, not left to the accident (issue
    # 1136). Both used to reach `nano_ros_entry` only because this frame
    # dropped them into `_srcs`, which the callee re-tokenized back into
    # keywords — so they worked while `nano_ros_entry` happened to parse them,
    # and became positional sources the moment it stopped. phase-405 W1 named
    # that hazard ("add one positional source to any of them and it breaks")
    # and removed the callee's half of it; this is the other half. Parsing them
    # explicitly also makes the chain checkable: `check-generated-cmake-keywords`
    # compares what `cmake_root.rs` emits against BOTH frames' keyword sets.
    cmake_parse_arguments(_NRE "TYPED;ROS2_MAIN" "BOARD;BRINGUP;LAUNCH;MODEL;HOST;LANG;PANIC;DOMAIN_ID;IMAGE;LOCATOR;IMAGE_NET" "DEPLOY;SOURCES;LAUNCH_ARGS" ${ARGN})
    set(_srcs ${_NRE_SOURCES} ${_NRE_UNPARSED_ARGUMENTS})
    if(NOT _srcs AND NOT _NRE_LAUNCH AND NOT _NRE_BRINGUP AND NOT _NRE_MODEL)
        message(FATAL_ERROR
            "nano_ros_add_executable(${name}): no sources given "
            "(a BRINGUP/LAUNCH-generated entry may omit sources; anything "
            "else needs at least one).")
    endif()
    _nros_infer_lang(_lang ${_srcs})

    # DEPLOY/BOARD default to the leaf system.toml's `[image.<id>]`, which
    # find_package(nano_ros) read into NROS_DEPLOY / NROS_BOARD. An explicit
    # keyword is the only statement for a guest project with no system.toml;
    # beside one it must AGREE (issue 1894), checked here on what the caller
    # wrote — before the defaulting below, which would make every comparison
    # trivially true.
    nros_entry_keywords_agree("nano_ros_add_executable(${name})"
        DEPLOY ${_NRE_DEPLOY} BOARD ${_NRE_BOARD})
    # `nano_ros_entry` below receives the RESOLVED values, including a
    # `-DNROS_BOARD` front-end override, so it must not re-check them as if a
    # user had written them. Functions are dynamically scoped: the callee sees
    # this.
    set(_NROS_ENTRY_KEYWORDS_CHECKED TRUE)
    # Issue 2861 -- an OWNED west entry: the Zephyr application's own
    # CMakeLists, in a configure that states its image (`-DNROS_IMAGE_SYSTEM_DIR`
    # + `-DNROS_IMAGE`, which `nros build` passes, issue 2436), with no leaf
    # system.toml to name a deploy. It deploys where a GENERATED app's entry
    # does, `DEPLOY zephyr` (`west_app::render_cmakelists`), and
    # `nano_ros_entry` derives `BOARD zephyr` from that. Only the application's
    # own directory: a package it adds (a component, a library) keeps its own
    # reading, so a registered component stays a component.
    _nros_is_zephyr(_nre_in_zephyr)
    set(_nre_owned_west_entry FALSE)
    if(_nre_in_zephyr AND NOT NROS_DEPLOY
       AND CMAKE_CURRENT_SOURCE_DIR STREQUAL APPLICATION_SOURCE_DIR
       AND NOT "${NROS_IMAGE_SYSTEM_DIR}" STREQUAL ""
       AND NOT "${NROS_IMAGE}" STREQUAL "")
        set(_nre_owned_west_entry TRUE)
    endif()
    # The same configure, the call in a SUBDIRECTORY of the application: the
    # default above does not reach it, and the host deploy it would fall
    # through to builds an `int main(int, char**)` program that fails at link
    # in a Zephyr image. Refused here, naming both remedies.
    if(_nre_in_zephyr AND NOT _NRE_DEPLOY AND NOT NROS_DEPLOY AND NOT _nre_owned_west_entry
       AND NOT "${NROS_IMAGE_SYSTEM_DIR}" STREQUAL "" AND NOT "${NROS_IMAGE}" STREQUAL ""
       AND NOT "${APPLICATION_SOURCE_DIR}" STREQUAL "")
        file(RELATIVE_PATH _nre_rel "${APPLICATION_SOURCE_DIR}" "${CMAKE_CURRENT_SOURCE_DIR}")
        if(NOT _nre_rel MATCHES "^\\.\\.(/|$)" AND NOT IS_ABSOLUTE "${_nre_rel}")
            message(FATAL_ERROR
                "nano_ros_add_executable(${name}) in ${CMAKE_CURRENT_SOURCE_DIR}: this is a "
                "subdirectory of the Zephyr application ${APPLICATION_SOURCE_DIR}, and only "
                "the application's own CMakeLists.txt deploys to image `${NROS_IMAGE}` by "
                "default. Without DEPLOY this entry would build for the host and fail at "
                "link. Call nano_ros_add_executable() in "
                "${APPLICATION_SOURCE_DIR}/CMakeLists.txt, or state DEPLOY zephyr.")
        endif()
    endif()
    if(NOT _NRE_DEPLOY)
        if(NROS_DEPLOY)
            set(_NRE_DEPLOY "${NROS_DEPLOY}")
        elseif(_nre_owned_west_entry)
            set(_NRE_DEPLOY zephyr)
        else()
            set(_NRE_DEPLOY "${NROS_HOST_DEPLOY}")
        endif()
    endif()
    if(NOT _NRE_BOARD AND NROS_BOARD)
        set(_NRE_BOARD "${NROS_BOARD}")
    endif()

    # issue 0755 — the entry knows WHICH deploy this build is (explicit
    # `DEPLOY`, else the package.xml tuple). Board facts resolve further down
    # the call chain, and without this the resolver could only ask by BOARD —
    # which a `system.toml` carrying several deploys for one board answers with
    # an ambiguity refusal, and this lane's soft error handling turns that into
    # a silent skip. cmake functions are dynamically scoped, so setting it here
    # reaches the nested resolution without threading a parameter through every
    # frame between.
    set(NROS_DEPLOY "${_NRE_DEPLOY}")

    # Generate the package's declared interface closure in the leaf's language
    # (no-op when package.xml declares no interface deps).
    _nros_generate_declared_interfaces(${_lang})

    set(_board_arg "")
    if(_NRE_BOARD)
        set(_board_arg BOARD ${_NRE_BOARD})
    endif()
    # Entry-carrier knobs (LAUNCH-generated multi-node entries + typed
    # components + connection overrides) forward verbatim.
    set(_entry_extra "")
    # phase-330 W7 — BRINGUP is the INPUT-addressed spelling and the one a
    # human writes: it names the package the user authors (system.toml +
    # launch/ + the launch file's contract sidecar), and `nano_ros_entry`
    # resolves the SystemModel BUILD ARTIFACT from it via `nros dev image model-path`.
    # It was parsed by `nano_ros_entry` and NOT by this verb, so every caller
    # reaching the entry through the ament verb had no way to spell it and
    # was pushed back onto MODEL — which names a resolved artifact directly
    # and is exactly what phase-405 W4 retired for letting an entry build
    # from a stale model.
    if(_NRE_BRINGUP)
        list(APPEND _entry_extra BRINGUP ${_NRE_BRINGUP})
    endif()
    if(_NRE_LAUNCH)
        list(APPEND _entry_extra LAUNCH ${_NRE_LAUNCH})
    endif()
    # The arg-bound `[[model]]` variant selector — how an image picks ONE host
    # out of a multi-host system (issue 1136).
    if(_NRE_LAUNCH_ARGS)
        list(APPEND _entry_extra LAUNCH_ARGS ${_NRE_LAUNCH_ARGS})
    endif()
    if(_NRE_PANIC)
        list(APPEND _entry_extra PANIC ${_NRE_PANIC})
    endif()
    # RFC-0109 D6 (phase-514 W3b) — which image this entry is, for the facts
    # images of one configure may state differently (its RMW file).
    if(_NRE_IMAGE)
        list(APPEND _entry_extra IMAGE ${_NRE_IMAGE})
    endif()
    # Issue 1946 — the image's resolved domain, emitted per entry by the
    # generated root. `DEFINED`, not truthiness: domain 0 is a domain.
    if(DEFINED _NRE_DOMAIN_ID)
        list(APPEND _entry_extra DOMAIN_ID ${_NRE_DOMAIN_ID})
    endif()
    # Phase-535 W3 — the image's locator and network, per entry for the same
    # reason: the pair images of one bringup share this configure. The network
    # text holds no `;`, so it survives the list.
    if(_NRE_LOCATOR)
        list(APPEND _entry_extra LOCATOR "${_NRE_LOCATOR}")
    endif()
    if(_NRE_IMAGE_NET)
        list(APPEND _entry_extra IMAGE_NET "${_NRE_IMAGE_NET}")
    endif()
    if(_NRE_TYPED)
        list(APPEND _entry_extra TYPED)
    endif()
    # phase-326 (issue 0364) — HOST removed with `<node machine=>` (ROS 1
    # syntax); kept PARSED so an old caller fails loud with guidance instead
    # of the keyword silently joining SOURCES via UNPARSED_ARGUMENTS.
    #
    # The guidance used to name MODEL, which phase-405 W4 then retired — a
    # message pointing at a keyword nothing parses. LAUNCH_ARGS is the live
    # answer, and the one the generator emits.
    if(_NRE_HOST)
        # phase-326 / issue 0364.
        message(FATAL_ERROR
            "nano_ros_add_executable(${name}): HOST was removed — "
            "multi-host partitions at RESOLVE time now. Name the "
            "INPUT and the binding instead: `BRINGUP <dir> LAUNCH "
            "<multihost.launch.xml> LAUNCH_ARGS host=${_NRE_HOST}`, with a "
            "matching `[[model]]` declaration in the bringup's system.toml.")
    endif()
    # MODEL retired with phase-405 W4: `nano_ros_entry` stopped parsing it and
    # this frame kept forwarding it, so the keyword reached the callee's
    # UNPARSED_ARGUMENTS and was DROPPED — an entry silently built from the
    # bringup default instead of the model it named. Zero callers passed it,
    # which is why nobody saw it. Fail loudly rather than forward into a void.
    if(_NRE_MODEL)
        # phase-405 W4.
        message(FATAL_ERROR
            "nano_ros_add_executable(${name}): MODEL was removed — "
            "an entry names the INPUT that produces a model, not the "
            "resolved artifact. Use `BRINGUP <dir> LAUNCH <file>` (plus "
            "`LAUNCH_ARGS k=v` for a declared variant).")
    endif()
    # Language: explicit LANG wins (the only way a LAUNCH-only entry — no
    # sources to infer from — can select C; nano_ros_entry's sourceless
    # default is cpp). With sources, infer; without either, let nano_ros_entry
    # default.
    set(_lang_arg "")
    if(_NRE_LANG)
        set(_lang_arg LANG ${_NRE_LANG})
    elseif(_srcs)
        set(_lang_arg LANG ${_lang})
    endif()
    nano_ros_entry(
        NAME ${name}
        SOURCES ${_srcs}
        DEPLOY ${_NRE_DEPLOY}
        ${_lang_arg}
        ${_board_arg}
        ${_entry_extra})

    _nros_link(${name})

    # phase-482 W3 — ROS2_MAIN: the sources are an UNMODIFIED ROS 2 program,
    # one of which defines `int main(int argc, char** argv)`.
    # phase-499 W5 (RFC-0089 amendment 2026-10-13) — EVERY plain executable's
    # sources are a program that writes `main`, as an rclc or rclcpp program
    # does; ROS2_MAIN (phase-482 W3) made that true for ported C++ only. An
    # entry the build GENERATES (BRINGUP / LAUNCH / TYPED) has its own.
    if(_srcs AND NOT _NRE_BRINGUP AND NOT _NRE_LAUNCH AND NOT _NRE_TYPED)
        _nros_apply_app_main(${name} ${_srcs})
    endif()
    if(_NRE_ROS2_MAIN)
        # ROS2_MAIN now adds only what a HOSTED ported program needs beyond
        # that: the std-shaped surface, and C++ that is not freestanding.
        _nros_is_zephyr(_nre_zephyr)
        if(_nre_zephyr)
            target_compile_definitions(app PRIVATE NROS_CPP_STD=1)
        else()
            target_compile_definitions(${name} PRIVATE NROS_CPP_STD=1)
        endif()
        # A ported program's C++ is hosted: the caller's directory loses
        # `-ffreestanding` (NanoRosPortedCxx.cmake says why, and which other
        # road reaches the same macro).
        nros_ported_cxx_hosted()
        set(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS}" PARENT_SCOPE)
    endif()
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_add_plain_executable(<name> <add_executable arguments...>)
#
# Issue 2678 (GitHub #4016). An executable that is NOT an image: a test helper
# or a host tool that keeps its own `main` and links none of the nano-ros
# runtime. On a board the ament surface turns every `add_executable` into an
# image (NanoRosAmentSurface.cmake, phase-518), which is right for a stock
# package's program and wrong for such a helper. This verb is the builtin
# `add_executable`, with the same arguments, on every platform: no board entry,
# no renamed `main`, no app config, no platform link pass. What the caller
# links into `<name>` afterwards is its own business.
#
# The target carries `NROS_PLAIN_EXECUTABLE TRUE`, so a later pass (or a
# person reading the build) can tell it from an image.
#
# It replaces setting the private `_NROS_IN_IMAGE_ADD_EXECUTABLE` around a
# plain `add_executable`, which is the switch nano-ros's own image sites use
# and is not a public name.
# ---------------------------------------------------------------------------
function(nano_ros_add_plain_executable name)
    if(NOT ARGN)
        message(FATAL_ERROR
            "nano_ros_add_plain_executable(${name}) names no sources. It takes "
            "the arguments of add_executable: <name> [WIN32] [MACOSX_BUNDLE] "
            "[EXCLUDE_FROM_ALL] <sources...>.")
    endif()
    if("IMPORTED" IN_LIST ARGN OR "ALIAS" IN_LIST ARGN)
        message(FATAL_ERROR
            "nano_ros_add_plain_executable(${name}) is for an executable this "
            "project builds. An IMPORTED or ALIAS executable is never made an "
            "image: declare it with add_executable.")
    endif()
    # Function scope: the switch ends with this call, so the next
    # add_executable of the caller is an image again.
    set(_NROS_IN_IMAGE_ADD_EXECUTABLE TRUE)
    add_executable(${name} ${ARGN})
    set_property(TARGET ${name} PROPERTY NROS_PLAIN_EXECUTABLE TRUE)
endfunction()

# The compile definitions a board that rebuilds `target`'s sources OUTSIDE
# CMake (the NuttX boards hand them to a cargo cc-rs build) must pass on: the
# target's own COMPILE_DEFINITIONS plus every definition set on one of its
# SOURCES. The second half is where `_nros_apply_app_main` puts
# `main=nros_ported_main`. Ferrying the target's property alone dropped it, so
# every NuttX C/C++ image linked an `nros_app_main` calling an
# `nros_ported_main` that its own `main.c` had never been renamed to.
#
# The cargo build takes one definition list for all of a target's sources, so
# per-source definitions are unioned. That is exact for the rename: it is set
# on every program source, and a source with no `main` is unaffected by it.
function(nros_target_ferried_compile_definitions target out_var)
    get_target_property(_ntf_defs ${target} COMPILE_DEFINITIONS)
    if(NOT _ntf_defs)
        set(_ntf_defs "")
    endif()
    get_target_property(_ntf_srcs ${target} SOURCES)
    if(_ntf_srcs)
        foreach(_ntf_src IN LISTS _ntf_srcs)
            get_property(_ntf_sdefs SOURCE "${_ntf_src}" TARGET_DIRECTORY ${target}
                PROPERTY COMPILE_DEFINITIONS)
            if(_ntf_sdefs)
                list(APPEND _ntf_defs ${_ntf_sdefs})
            endif()
        endforeach()
    endif()
    if(_ntf_defs)
        list(REMOVE_DUPLICATES _ntf_defs)
    endif()
    set(${out_var} "${_ntf_defs}" PARENT_SCOPE)
endfunction()

# phase-482 W3 / phase-499 W5 — the program writes `main`, on every platform.
#
# Every platform already reaches the application through `nros_app_main`: a
# POSIX entry's `main`, Zephyr's `main(void)` and a FreeRTOS/ThreadX startup's
# `app_main` all call it (`<rclc/detail/app_main.h>`, `NROS_APP_MAIN_REGISTER()`). So
# the ported program's `main` is RENAMED to a private `nros_ported_main`, in the
# program's sources only — never on the target, whose board startup has a
# `main` of its own — and one generated file defines the C-linkage
# `nros_app_main` forwarding to it and registers it for this platform.
# phase-499 W5 made this the default for every plain executable, C and C++.
#
# Why a private name and not `main=nros_app_main` directly: Zephyr's
# `<zephyr/types.h>` declares `extern int main(void)`, which the rename would
# turn into a second, conflicting `nros_app_main` (measured on mps2/an385).
# Renamed to a name nothing else declares, the ported definition is an
# ordinary C++ function whatever the platform's headers say about `main`.
#
# `NROS_CPP_STD` asks for the std-shaped surface a ported file is written in.
function(_nros_apply_app_main target)
    # On Zephyr `nano_ros_entry` compiles the sources into the kernel's `app`
    # target and leaves `${target}` a placeholder static library, which is NOT
    # linked whole-archive: a `nros_app_main` placed there is silently dropped,
    # and with it the registered `main`. So the glue goes where the sources went.
    _nros_is_zephyr(_nram_zephyr)
    set(_nram_where "")
    if(_nram_zephyr)
        set(target app)
        # phase-518 — and the rename is a SOURCE property, which is per
        # directory: set from a package's own directory it never reaches
        # `app`, defined in the application's root (a ported workspace).
        set(_nram_where TARGET_DIRECTORY app)
    endif()
    # The rename is per SOURCE (board startup linked into the same target keeps
    # its own `main`). C and C++ both: a C `main` of any form links (C has no
    # mangling); a C++ one must be `int main(int argc, char** argv)`, because
    # the generated C++ declaration below gives `nros_ported_main` C++ linkage
    # with that signature, and another form fails at link naming it.
    set(_nram_cxx FALSE)
    foreach(_src IN LISTS ARGN)
        if(_src MATCHES "\\.(c|cc|cpp|cxx|C)$")
            set_property(SOURCE "${_src}" ${_nram_where} APPEND PROPERTY COMPILE_DEFINITIONS
                "main=nros_ported_main")
        endif()
        if(_src MATCHES "\\.(cc|cpp|cxx|C)$")
            set(_nram_cxx TRUE)
        endif()
    endforeach()
    if(_nram_cxx)
        set(_entry "${CMAKE_CURRENT_BINARY_DIR}/${target}_app_main.cpp")
        set(_linkage "extern \"C\" ")
    else()
        set(_entry "${CMAKE_CURRENT_BINARY_DIR}/${target}_app_main.c")
        set(_linkage "")
    endif()
    string(CONCAT _text
        "// Generated by nano_ros_add_executable (phase-499 W5; phase-482 W3's\n"
        "// ROS2_MAIN, generalised). The program's `main`, renamed by the build.\n"
        "#include <rclc/detail/app_main.h>\n"
        "int nros_ported_main(int argc, char** argv);\n"
        "${_linkage}int nros_app_main(int argc, char** argv) {\n"
        "    return nros_ported_main(argc, argv);\n"
        "}\n"
        "NROS_APP_MAIN_REGISTER()\n")
    # Write-if-changed (issue 1419): a fresh mtime on every configure would
    # recompile and relink an unchanged image.
    set(_old "")
    if(EXISTS "${_entry}")
        file(READ "${_entry}" _old)
    endif()
    if(NOT _old STREQUAL _text)
        file(WRITE "${_entry}" "${_text}")
    endif()
    target_sources(${target} PRIVATE "${_entry}")
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_add_node(<name> <sources…> CLASS <ns::Class> [LANGUAGE C|CPP]
#                   [DEPLOY <target>…] [PANIC platform|halt|own])
#
# Workspace component. Registers a component library via `nano_ros_node_register`;
# the carrier entry ELF is assembled by the workspace root / `nros plan`.
#
# LANGUAGE is optional and normally inferred from the source extensions. State
# it when SOURCES arrives through a variable or a generator expression: cmake
# expands those before inferring, `nros`'s static CMakeLists scanner cannot, and
# the two readers then disagree about which ABI seam the component has
# (issue 1062).
# ---------------------------------------------------------------------------
function(nano_ros_add_node name)
    # RFC-0057 (phase-305 W4.1): this fused spelling remains supported as the
    # compat verb; the reference shape is nano_ros_auto_add_library +
    # nros_components_register_node. Opt-in nudge only — no default noise.
    if(NROS_WARN_LEGACY_VERBS)
        message(DEPRECATION
            "nano_ros_add_node(${name}): consider the split shape "
            "(nano_ros_auto_add_library + nros_components_register_node).")
    endif()
    cmake_parse_arguments(_NRN "TYPED" "CLASS;HEADER;SHAPE;LANGUAGE;PANIC" "SOURCES;DEPLOY;CALLBACK_GROUPS" ${ARGN})
    set(_srcs ${_NRN_SOURCES} ${_NRN_UNPARSED_ARGUMENTS})
    if(NOT _srcs)
        message(FATAL_ERROR "nano_ros_add_node(${name}): no sources given.")
    endif()
    if(NOT _NRN_CLASS)
        message(FATAL_ERROR
            "nano_ros_add_node(${name}): CLASS <ns::Class> required "
            "(a workspace component registers a class; use "
            "nano_ros_add_executable for a standalone entry with its own main).")
    endif()
    # DEPLOY defaults to the package.xml tuple; with neither, the component is
    # registered CARRIER-LESS (no DEPLOY forwarded) — a workspace member's
    # carrier is assembled by its Entry pkg / the workspace root, exactly like
    # the pre-verb `nano_ros_node_register` calls that omitted DEPLOY. (287-W6
    # slice 3: the earlier implicit `native` default forced every member onto
    # the per-node carrier path — fatal on FreeRTOS, whose carrier requires
    # TYPED, and a spurious extra exe on posix.)
    if(NOT _NRN_DEPLOY AND NROS_DEPLOY)
        set(_NRN_DEPLOY "${NROS_DEPLOY}")
    endif()
    # Explicit LANGUAGE wins over inference. Inference reads EXPANDED sources,
    # which is exactly what the static CMakeLists scanner in `nros` cannot do —
    # so a component whose SOURCES hides behind `${var}` states the language
    # here and both readers agree (issue 1062).
    if(_NRN_LANGUAGE)
        string(TOLOWER "${_NRN_LANGUAGE}" _lang)
        if(_lang STREQUAL "cxx")
            set(_lang cpp)
        endif()
        if(NOT _lang STREQUAL "c" AND NOT _lang STREQUAL "cpp")
            message(FATAL_ERROR
                "nano_ros_add_node(${name}): LANGUAGE '${_NRN_LANGUAGE}' rejected "
                "— this verb compiles C/C++ SOURCES into a component library, so "
                "LANGUAGE is C, CPP, or CXX. A Rust component is registered from "
                "its bringup's [[component]] row, or by its own "
                "nano_ros_node_register(LANGUAGE RUST) call against its Cargo.toml.")
        endif()
    else()
        _nros_infer_lang(_lang ${_srcs})
    endif()

    # Generate the package's declared interface closure (no-op when package.xml
    # declares none — a TYPED component publishes raw topics with no bindings).
    _nros_generate_declared_interfaces(${_lang})

    # TYPED (RFC-0043): a typed component carries the type name as a string, no
    # generated bindings — forward the flag to the register.
    set(_typed_arg "")
    if(_NRN_TYPED)
        set(_typed_arg TYPED)
    endif()
    # 287-W6 workspace slice 2 — pass-through for the register's remaining
    # per-component knobs (rclcpp-shape components, custom class headers,
    # RFC-0047 callback-group declarations) so every node member can use the
    # ament verb, not just the plain TYPED ones.
    set(_extra_args "")
    if(_NRN_HEADER)
        list(APPEND _extra_args HEADER ${_NRN_HEADER})
    endif()
    if(_NRN_SHAPE)
        list(APPEND _extra_args SHAPE ${_NRN_SHAPE})
    endif()
    if(_NRN_CALLBACK_GROUPS)
        list(APPEND _extra_args CALLBACK_GROUPS ${_NRN_CALLBACK_GROUPS})
    endif()
    # issue 1742 — the ending of the image a typed-entry carrier creates for
    # this node; forwarded verbatim, defaulted (`platform`) by the register.
    if(_NRN_PANIC)
        list(APPEND _extra_args PANIC ${_NRN_PANIC})
    endif()
    set(_deploy_arg "")
    if(_NRN_DEPLOY)
        set(_deploy_arg DEPLOY ${_NRN_DEPLOY})
    endif()
    nano_ros_node_register(
        NAME ${name}
        CLASS ${_NRN_CLASS}
        LANGUAGE ${_lang}
        SOURCES ${_srcs}
        ${_deploy_arg}
        ${_typed_arg}
        ${_extra_args})
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_auto_add_library(<name> [STATIC] <sources…>)      (RFC-0057 D1/D3)
#
# The `ament_auto_add_library` analog: creates the component library AND
# wires everything a nano-ros component TU needs — the declared interface
# closure (from package.xml), the generated interface libs (per-package FFI
# crates since phase-306; consumers never hand-pick archives), the nros
# runtime lib, the per-build config-header ordering, and the Zephyr compile
# context. Registration is a separate step (`nros_components_register_node`),
# exactly like ament: sources belong to the library, identity to the register.
# ---------------------------------------------------------------------------
function(nano_ros_auto_add_library name)
    set(_srcs ${ARGN})
    list(REMOVE_ITEM _srcs STATIC SHARED) # STATIC accepted for ament parity; SHARED tolerated, built STATIC
    if(NOT _srcs)
        message(FATAL_ERROR "nano_ros_auto_add_library(${name}): no sources given.")
    endif()
    _nros_infer_lang(_lang ${_srcs})
    _nros_generate_declared_interfaces(${_lang})

    add_library(${name} STATIC ${_srcs})
    nros_package_symbol(_pkg_sym)
    # issue 1523 — lowercase `c`, the canonical `Language::as_str` spelling
    # `_nros_infer_lang()` answers in. `STREQUAL` is case-sensitive and this read
    # `"C"`, so the branch never fired and the comment above `_nros_infer_lang`
    # claiming `c` "sets LINKER_LANGUAGE C" described nothing.
    if(_lang STREQUAL "c")
        set_target_properties(${name} PROPERTIES LINKER_LANGUAGE C)
    endif()
    # Zephyr compile context (see the fused register path for rationale).
    if(TARGET zephyr_interface)
        target_link_libraries(${name} PRIVATE zephyr_interface)
    endif()
    _nros_node_register_config_header_deps(${name})
    # Runtime lib: a C++ component always links the umbrella here; a C
    # component's is added by `nros_components_register_node`, which is where
    # a C component's own facts are known. (That deferral was written when the
    # C pick turned on TYPED-ness; issue 0425 made it unconditional and the
    # deferral outlived its reason — it is now just where the C branch lives.)
    # issue 1467 — PUBLIC, so guarded on the consumer by the shared resolver.
    # issue 1523 — lowercase `c`. This read `"C"` against a value that is never
    # uppercase, so the branch was taken for EVERY component including the C
    # ones, and the register-time branch it defers to was dead code. It read as
    # correct because the umbrella it wrongly added is the one 0425 wants.
    if(NOT _lang STREQUAL "c")
        nros_link_runtime_umbrella(${name} PUBLIC CANDIDATES NanoRos::NanoRosCpp)
    endif()
    target_include_directories(${name} PUBLIC
        "${CMAKE_CURRENT_SOURCE_DIR}/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/src")
    target_compile_definitions(${name} PRIVATE NROS_PKG_NAME=${_pkg_sym})
    set_target_properties(${name} PROPERTIES
        NROS_COMPONENT_PKG_SYM "${_pkg_sym}")
    # issue 1523 — the ONE spelling of this write, which refuses a
    # non-canonical value rather than accepting it and leaving three
    # case-sensitive readers to disagree about it.
    _nros_set_component_lang(${name} "${_lang}")
    # Generated interface libs (220.G.2 mechanics; per-package FFI crates
    # since phase-306, so any subset links cleanly; zephyr gets headers via
    # the app include mirror instead — non-target lib names there).
    # issue 0326 — a SEVENTH instance of the class, not listed in that issue:
    # same inverted guard as NanoRosNodeRegister.cmake:418. With
    # NROS_PLATFORM unset this read TRUE on Zephyr and linked the
    # non-target `-l<pkg>__nano_ros_cpp` names the comment above says Zephyr
    # must NOT link. One helper call serves both sites in this function.
    _nros_is_zephyr(_nrv_is_zephyr)
    if(NOT _nrv_is_zephyr)
        get_directory_property(_nros_iface_libs NROS_GENERATED_INTERFACE_LIBS)
        if(_nros_iface_libs)
            list(REMOVE_DUPLICATES _nros_iface_libs)
            target_link_libraries(${name} PUBLIC ${_nros_iface_libs})
        endif()
    endif()
    # Zephyr detection: NROS_PLATFORM is NOT set in a `find_package(Zephyr)`
    # app build (issue 0282) — the previous `STREQUAL "zephyr"` guard silently
    # never fired there, so the per-build config headers got no ordering edge
    # and a component TU could compile before the nros-cpp cargo build emitted
    # `nros_cpp_config_generated.h` (reaching the in-tree `#error` stub). The
    # global `app` target + ZEPHYR_BASE is the reliable signal.
    # issue 0326 — this site carried the second idiom introduced by #282; it is
    # now the shared helper (resolved once above) so there is one spelling.
    if(_nrv_is_zephyr)
        target_include_directories(${name} PRIVATE
            $<TARGET_PROPERTY:app,INCLUDE_DIRECTORIES>)
        # APPEND, not set: the Zephyr interface-codegen module also stamps
        # OBJECT_DEPENDS on these same sources (the generated msg headers), and
        # a plain `set_source_files_properties` from either side silently
        # CLOBBERS the other — the surviving set decides which race is closed.
        # Losing the nros-cpp entry lets a C TU compile before
        # `nros_cpp_config_generated.h` exists and fall through to the in-tree
        # `#error` stub (issue 0088/0090 class).
        # Target-level ordering too: the file-level OBJECT_DEPENDS below closes
        # the compile race, this makes the dependency explicit for consumers
        # that only look at target edges.
        foreach(_cargo_tgt nros_cpp_cargo_build nros_c_cargo_build
                           nros_runtime_cargo_build cargo-build_nros_c)
            if(TARGET ${_cargo_tgt})
                add_dependencies(${name} ${_cargo_tgt})
            endif()
        endforeach()
        _nros_generated_header_dir(_nrv_gen_dir)
        nros_generated_header(_nrv_cpp_cfg "${_nrv_gen_dir}" cpp nros_cpp_config_generated.h)
        nros_generated_header(_nrv_c_cfg "${_nrv_gen_dir}" c nros_config_generated.h)
        set_property(SOURCE ${_srcs} APPEND PROPERTY OBJECT_DEPENDS
            "${_nrv_cpp_cfg}" "${_nrv_c_cfg}")
    endif()
endfunction()

# ---------------------------------------------------------------------------
# nros_components_register_node(<target>                     (RFC-0057 D1)
#     PLUGIN <ns::Class> EXECUTABLE <node_name>
#     [HEADER <hdr> | FACTORY] [SHAPE rclcpp|configure] [TYPED]
#     [DEPLOY <t>…] [PANIC platform|halt|own] [CALLBACK_GROUPS <g>…])
#
# Keyword-parity analog of `rclcpp_components_register_node`: PLUGIN is the
# component class (any qualified name — L.4 retired per RFC-0057), EXECUTABLE
# the node/exec identity. Operates on an EXISTING library target (created by
# `nano_ros_auto_add_library` or plain `add_library`). SHAPE defaults to
# `rclcpp` — the construct-with-handle IS-A-node shape upstream components
# have; the legacy `configure(Node&)` shape is the explicit opt-in.
# FACTORY (GitHub #6930): construct the class through the factory
# `RCLCPP_COMPONENTS_REGISTER_NODE` defines in its own translation unit, so
# no header is named; an image then holds one node of the class.
# ---------------------------------------------------------------------------
function(nros_components_register_node target)
    cmake_parse_arguments(_NCR "TYPED;FACTORY" "PLUGIN;EXECUTABLE;HEADER;SHAPE;PANIC" "DEPLOY;CALLBACK_GROUPS" ${ARGN})
    _nros_entities_retired("nros_components_register_node(${target})" ${ARGN})
    foreach(_req PLUGIN EXECUTABLE)
        if(NOT _NCR_${_req})
            message(FATAL_ERROR
                "nros_components_register_node(${target}): ${_req} required")
        endif()
    endforeach()
    if(NOT _NCR_SHAPE)
        set(_NCR_SHAPE rclcpp)
    endif()
    # Same DEPLOY defaulting as nano_ros_add_node: the workspace/platform
    # harness communicates the deploy tuple via NROS_DEPLOY when the call
    # omits it (287-W6 slice 3 semantics — absent both, the component is
    # carrier-less and the Entry pkg / workspace root selects).
    if(NOT _NCR_DEPLOY AND NROS_DEPLOY)
        set(_NCR_DEPLOY "${NROS_DEPLOY}")
    endif()
    # A C component's runtime umbrella is added HERE rather than in
    # `nano_ros_auto_add_library` — the register is where a C component's own
    # facts are known. (It no longer turns on TYPED-ness: issue 0425 made the
    # pick unconditional. The line that said it did outlived the change.)
    #
    # issue 1523 — lowercase `c`: `NROS_COMPONENT_LANG` carries the canonical
    # `Language::as_str` spelling from both its writers now, so this branch is
    # LIVE for `nano_ros_auto_add_library` targets, which it had never been. A
    # target created by plain `add_library()` carries no such property and still
    # reads `<target>_NROS_COMPONENT_LANG-NOTFOUND`, i.e. false, as before.
    get_target_property(_ncr_lang ${target} NROS_COMPONENT_LANG)
    if(_ncr_lang STREQUAL "c")
        # issue 0425 — prefer the C++ umbrella whenever it exists, TYPED or not:
        # it BUNDLES nros-c, so a C component's `nros_*` calls resolve from it
        # and the binary links ONE Rust staticlib. Keeping `NanoRos` for a
        # non-typed C node is what made a MIXED workspace link both archives and
        # die on ~96 duplicate C-ABI symbols.
        #
        # The default CANDIDATES ladder, deliberately: `NanoRos::NanoRosCpp`
        # first and `NanoRos::NanoRos` as the rung beneath it. The branch this
        # replaces (in `nano_ros_auto_add_library`) passed `CANDIDATES
        # NanoRos::NanoRosCpp` alone, which for a configure carrying only the C
        # umbrella resolves to NOTHING. Measured: every native workspace here
        # HAS `NanoRos::NanoRosCpp`, a pure-C one included — each leaf
        # `add_subdirectory()`s the nano-ros root, which is issue 1467's own
        # observation — so the two ladders pick the same target and the link
        # line is byte-identical. The comment that used to sit here said a
        # pure-C workspace "instantiates no `NanoRosCpp` target"; that is not
        # what `examples/workspaces/c` does.
        #
        # issue 1467 — PUBLIC, so guarded on the consumer by the shared resolver.
        nros_link_runtime_umbrella(${target} PUBLIC)
    endif()
    set(_extra "")
    if(_NCR_HEADER)
        list(APPEND _extra HEADER ${_NCR_HEADER})
    endif()
    if(_NCR_TYPED)
        list(APPEND _extra TYPED)
    endif()
    if(_NCR_FACTORY)
        list(APPEND _extra FACTORY LANGUAGE CPP)
    endif()
    if(_NCR_DEPLOY)
        list(APPEND _extra DEPLOY ${_NCR_DEPLOY})
    endif()
    if(_NCR_CALLBACK_GROUPS)
        list(APPEND _extra CALLBACK_GROUPS ${_NCR_CALLBACK_GROUPS})
    endif()
    # issue 1742 — PANIC rides beside DEPLOY: both are nano-ros extensions to
    # the rclcpp_components shape, and both only matter when DEPLOY makes the
    # register create a carrier image.
    if(_NCR_PANIC)
        list(APPEND _extra PANIC ${_NCR_PANIC})
    endif()
    nano_ros_node_register(
        NAME ${_NCR_EXECUTABLE}
        CLASS ${_NCR_PLUGIN}
        SHAPE ${_NCR_SHAPE}
        EXISTING_TARGET ${target}
        ${_extra})
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_generate_interfaces(<name> <files…> [DEPENDENCIES <pkgs…>])
#
# For a package that DEFINES its own .msg/.srv/.action — the `rosidl_generate_
# interfaces` analogue (RFC-0048 §5). Thin alias over the low-level generator so
# the ament shape reads uniformly; defaults to C++ bindings like rosidl does.
# ---------------------------------------------------------------------------
function(nano_ros_generate_interfaces name)
    cmake_parse_arguments(_NRG "" "LANGUAGE;ROS_EDITION" "DEPENDENCIES" ${ARGN})
    if(NOT _NRG_LANGUAGE)
        set(_NRG_LANGUAGE CPP)
    endif()
    # phase-304 W2b (RFC-0056) — forward an explicit ROS_EDITION; when omitted,
    # nros_generate_interfaces inherits the workspace `NROS_ROS_EDITION`.
    if(_NRG_ROS_EDITION)
        set(_nrg_edition ROS_EDITION ${_NRG_ROS_EDITION})
    endif()
    nros_generate_interfaces(${name}
        ${_NRG_UNPARSED_ARGUMENTS}
        DEPENDENCIES ${_NRG_DEPENDENCIES}
        LANGUAGE ${_NRG_LANGUAGE}
        ${_nrg_edition}
        SKIP_INSTALL)
endfunction()
