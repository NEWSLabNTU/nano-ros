# cmake/NanoRosPackageXml.cmake — the consumer's package.xml and system.toml.
#
# The per-package platform delta keeps the `CMakeLists.txt` byte-identical
# across platforms. It used to be one `package.xml` line (RFC-0048 §4,
# phase-287 W4):
#
#   <nano_ros deploy="freertos" board="mps2-an385-freertos" rmw="zenoh"/>
#
# and is now the leaf's `system.toml` (RFC-0098 D3/D5, phase-445 W3b):
#
#   [system]                    [image.mps2-an385-freertos]
#   rmw = "zenoh"               board = "mps2-an385-freertos"
#
# `find_package(nano_ros)` calls `nano_ros_read_package_export()` (build type,
# `<nano_ros_uses>` selections) and then `nano_ros_read_leaf_system()` on the
# consumer BEFORE it imports nano-ros, so the deploy/rmw values reach
# `NROS_PLATFORM` / `NROS_RMW` in time for the `add_subdirectory` body;
# the verbs read the same variables for their DEPLOY/BOARD defaults. A leftover
# `<nano_ros deploy= …/>` element is REFUSED, naming the file to write — a
# silently ignored tuple would configure a freertos leaf as a host build.

include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosHostBoard.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue 2200
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosRosEdition.cmake")  # issue 2087
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSystemInclude.cmake")  # issue 2587

# `deploy` attribute → the `NROS_PLATFORM` module axis. `linux` is the host
# board (it maps to the `posix` platform axis value); the RTOS names map 1:1.
# `native` (phase-500 W1) and `posix` (W5 — the platform, which reached the
# host axis through the identity arm below) are refused naming `linux`.
function(_nros_deploy_to_platform deploy out_var)
    nros_refuse_retired_deploy("nano-ros deploy" "${deploy}")
    if(deploy STREQUAL "${NROS_HOST_DEPLOY}" OR deploy STREQUAL "")
        set(${out_var} "posix" PARENT_SCOPE)
    else()
        set(${out_var} "${deploy}" PARENT_SCOPE)
    endif()
endfunction()

# ---------------------------------------------------------------------------
# nros_read_package_xml_body(<path> <out_var>)
#
# Read a package.xml into <out_var> with XML COMMENTS STRIPPED.
#
# Every package.xml reader in this tree matches regexes against raw file text
# (cmake has no XML parser), and a regex cannot tell an element from an element
# quoted inside a comment. So a package.xml that DOCUMENTS a tag —
#
#   <!-- Provision, not consumption. `<nano_ros rmw="zenoh"/>` in a leaf … -->
#
# — silently declares that tag. Found in phase-348 W1: the first provider
# package.xml written explained the difference between the provision and
# consumption exports in a comment, and `nano_ros_read_package_export()` then
# reported the file as consuming `rmw=zenoh`. The file was correct; the reader
# was.
#
# This is ONE helper rather than a strip at each call site because the tree has
# seven such readers, and a fix applied only where the symptom appeared is how
# this repo's recurring classes got that way. Use it for any regex read of a
# package.xml.
#
# The pattern relies on XML comments being unable to contain `--`, so
# `([^-]|-[^-])*` is an exact match for their body. A naive `<!--.*-->` would be
# greedy and eat every element BETWEEN two comments.
# ---------------------------------------------------------------------------
function(nros_read_package_xml_body path out_var)
    file(READ "${path}" _raw)
    string(REGEX REPLACE "<!--([^-]|-[^-])*-->" "" _raw "${_raw}")
    set(${out_var} "${_raw}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# nros_package_symbol(<out_var>) — the C symbol of the package being
# configured: `PROJECT_NAME` with every character outside `[A-Za-z0-9_]` made
# `_`. It names the component's generated entry points
# (`__nros_c_component_<sym>_create` and the rest).
#
# REFUSES a `project()` that differs from the sibling `package.xml`'s
# `<name>`. That is ament's own convention, and two readers depend on it: this
# build names the symbols from `PROJECT_NAME`, while the metadata probe and
# the entry codegen name the package from `package.xml`. When the two
# differed (dd4fa2c103 renamed two typed-carrier packages and left their
# `project(c_typed_carrier)`), the images still built, but the probe could
# not link, `undefined reference to `__nros_c_component_<package>_create'`,
# and once a failed probe became fatal it stopped every linux fixture build.
# One name, refused at configure, rather than a second derivation that reads
# `package.xml` here too. Gate: `check-project-name-matches-package`.
# ---------------------------------------------------------------------------
function(nros_package_symbol out_var)
    set(_px "${CMAKE_CURRENT_SOURCE_DIR}/package.xml")
    if(EXISTS "${_px}")
        nros_read_package_xml_body("${_px}" _body)
        if(_body MATCHES "<name>[ \t\r\n]*([^< \t\r\n]+)[ \t\r\n]*</name>")
            set(_pkg "${CMAKE_MATCH_1}")
            if(NOT _pkg STREQUAL PROJECT_NAME)
                message(FATAL_ERROR
                    "nano-ros: project(${PROJECT_NAME}) in ${CMAKE_CURRENT_SOURCE_DIR}/CMakeLists.txt "
                    "does not match the package name `${_pkg}` in ${_px}. They must be the same "
                    "name (ament's convention): the build names this package's symbols from "
                    "project(), and the metadata probe and entry codegen name it from package.xml. "
                    "Rename one to match, e.g. project(${_pkg} ...).")
            endif()
        endif()
    endif()
    string(REGEX REPLACE "[^A-Za-z0-9_]" "_" _sym "${PROJECT_NAME}")
    set(${out_var} "${_sym}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# RFC-0087 D2 / phase-420 W2 — the `<build_type>` vocabulary.
#
# A nano-ros-owned package declares `nros_cargo` / `nros_cmake` rather than
# borrowing ament's spelling, so a stock `colcon build` refuses firmware
# instead of trying to install it. The tree is not rewritten until W3, so this
# reader must understand BOTH spellings and resolve them to one build path —
# a reader that learned the new spelling by forgetting the old one would break
# 282 packages on the day it landed.
#
# `_NROS_BUILD_TYPE_MAP` is `<raw>=<canonical>`; `_NROS_BUILD_TYPE_RETIRED`
# lists the spellings with no legitimate use in ANY class. The identical rows
# live in `packages/cli/nros-cli-core/src/build_type.rs`, and
# `scripts/check-build-type-spelling.py` parses both and refuses a
# disagreement. Two readers of one rule, implemented separately, is what put
# the reader bugs in this file's header there; two readers of one TABLE, with a
# gate comparing them, is the shape that does not rot.
#
# CACHE INTERNAL, not a plain `set()`: a module `include()`d from inside a
# function loses its normal variables when the frame pops (the `_NROS_ENTRY_DIR`
# pattern; 287-W6 broke every freertos workspace member exactly this way).
# ---------------------------------------------------------------------------
set(_NROS_BUILD_TYPE_MAP
    "nros_cargo=nros_cargo"
    "nros_cmake=nros_cmake"
    "ament_cargo=nros_cargo"
    "ament_cmake=nros_cmake"
    "cargo=nros_cargo"
    "cmake=nros_cmake"
    "ament_nros=nros_cmake"
    "nros_entry=nros_cargo"
    "nros_bringup=nros_cmake"
    CACHE INTERNAL "RFC-0087 D2: raw <build_type> spelling -> canonical spelling")
set(_NROS_BUILD_TYPE_RETIRED
    "ament_nros"
    "nros_entry"
    "nros_bringup"
    CACHE INTERNAL "RFC-0087 D2: <build_type> spellings that no class may keep")

# ---------------------------------------------------------------------------
# nros_canonical_build_type(<raw> <package_xml> <out_var>)
#
# Resolve a `<build_type>` body to its RFC-0087 D2 spelling, warning when the
# authored spelling is retired.
#
# An UNKNOWN value leaves <out_var> empty and is NOT an error: `ament_python`
# and friends are valid ROS 2 build types that simply are not ours, and a
# reader that hard-errors on one cannot be run over a mixed workspace.
# Refusing an unknown value INSIDE this repository is
# `check-build-type-spelling`'s job, where the rule can also see the package's
# class — which a string cannot.
#
# The warning is DEPRECATION (shown by default, unlike AUTHOR_WARNING) and it
# names the file, because all three retired spellings live in test fixtures:
# "some package uses ament_nros" sends the reader grepping 406 package.xml.
# ---------------------------------------------------------------------------
function(nros_canonical_build_type raw package_xml out_var)
    string(STRIP "${raw}" _raw)
    set(${out_var} "" PARENT_SCOPE)
    if(_raw STREQUAL "")
        return()
    endif()
    foreach(_row IN LISTS _NROS_BUILD_TYPE_MAP)
        if(_row MATCHES "^([^=]+)=(.+)$" AND CMAKE_MATCH_1 STREQUAL _raw)
            set(${out_var} "${CMAKE_MATCH_2}" PARENT_SCOPE)
            # `list(FIND)` rather than `if(… IN_LIST …)`: IN_LIST needs CMP0057,
            # which is unset under `cmake -P` (no cmake_minimum_required), and
            # the buildless gates drive this reader in exactly that mode.
            list(FIND _NROS_BUILD_TYPE_RETIRED "${_raw}" _retired_at)
            if(NOT _retired_at EQUAL -1)
                # History: RFC-0087 D2; phase-420 W3.
                message(DEPRECATION
                    "${package_xml}: <build_type>${_raw}</build_type> is retired "
                    " — write <build_type>${CMAKE_MATCH_2}</build_type>. "
                    "It is read as `${CMAKE_MATCH_2}` meanwhile, so nothing breaks "
                    "today; a later release removes the spelling.")
            endif()
            return()
        endif()
    endforeach()
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_read_package_export([PACKAGE_XML <path>])
#
# Parse a package.xml's consumption exports (default
# `${CMAKE_CURRENT_SOURCE_DIR}/package.xml`). Sets, in the caller's scope:
#   NROS_EXPORT_DEPLOY   — "" (set by nano_ros_read_leaf_system())
#   NROS_EXPORT_BOARD    — "" (set by nano_ros_read_leaf_system())
#   NROS_EXPORT_RMW      — "" (set by nano_ros_read_leaf_system())
#   NROS_EXPORT_FOUND    — FALSE (TRUE once a leaf system.toml was read)
#   NROS_EXPORT_SYSTEM_TOML — "" (the system.toml that was read)
#   NROS_EXPORT_USES_KINDS      — every selected family, declaration order
#   NROS_EXPORT_USES_<KIND>     — the name selected for that family
#   NROS_EXPORT_BUILD_TYPE      — <build_type> in RFC-0087 D2 spelling, or ""
#   NROS_EXPORT_BUILD_TYPE_RAW  — <build_type> exactly as authored, or ""
#
# Both build-type variables, because they answer different questions: the
# canonical one is what a consumer branches on, the raw one is what a
# diagnostic has to quote back for the user to find the line. An unrecognised
# value leaves the canonical empty while the raw still reports it.
#
# RFC-0087 D3 / phase-420 W1 — the general selection form:
#
#   <nano_ros_uses kind="serdes" name="flatbuf"/>
#
# The point of the general form is that **a new provider family costs this
# reader nothing** — selecting a serializer needs no new attribute here and
# no new special case in `cargo-nano-ros`'s parser.
#
# The `<nano_ros deploy= board= rmw=/>` sugar this reader used to desugar into
# the same variables is RETIRED (phase-445 W3b): the board and RMW are the
# leaf's `system.toml`, and `nano_ros_read_leaf_system()` fills the
# DEPLOY/BOARD/RMW/FOUND/USES_{BOARD,RMW} variables from it. A leftover element
# is a FATAL_ERROR naming the file to write.
#
# A package with no system.toml (or no package.xml) leaves FOUND FALSE and the
# strings empty — callers fall back to their prior defaults.
# ---------------------------------------------------------------------------
function(nano_ros_read_package_export)
    cmake_parse_arguments(_NRP "" "PACKAGE_XML" "" ${ARGN})
    if(NOT _NRP_PACKAGE_XML)
        set(_NRP_PACKAGE_XML "${CMAKE_CURRENT_SOURCE_DIR}/package.xml")
    endif()

    set(NROS_EXPORT_DEPLOY "" PARENT_SCOPE)
    set(NROS_EXPORT_IMAGE  "" PARENT_SCOPE)
    set(NROS_EXPORT_BOARD  "" PARENT_SCOPE)
    set(NROS_EXPORT_RMW    "" PARENT_SCOPE)
    set(NROS_EXPORT_FOUND  FALSE PARENT_SCOPE)
    set(NROS_EXPORT_SYSTEM_TOML "" PARENT_SCOPE)
    set(NROS_EXPORT_USES_KINDS "" PARENT_SCOPE)
    set(NROS_EXPORT_BUILD_TYPE "" PARENT_SCOPE)
    set(NROS_EXPORT_BUILD_TYPE_RAW "" PARENT_SCOPE)

    if(NOT EXISTS "${_NRP_PACKAGE_XML}")
        return()
    endif()
    nros_read_package_xml_body("${_NRP_PACKAGE_XML}" _body)

    # RFC-0087 D2 / phase-420 W2. MATCHALL rather than MATCH: catkin_pkg's
    # `Package.get_build_type()` raises `InvalidPackage` on a second
    # <build_type>, so a file with two of them is already unbuildable by every
    # ROS reader — picking the first here would be this reader inventing a
    # meaning for a file nothing else accepts.
    string(REGEX MATCHALL "<build_type>[^<]*</build_type>" _bts "${_body}")
    list(LENGTH _bts _bt_count)
    if(_bt_count GREATER 1)
        message(FATAL_ERROR
            "${_NRP_PACKAGE_XML}: ${_bt_count} <build_type> elements — only one is "
            "permitted (catkin_pkg raises InvalidPackage on the second)")
    elseif(_bt_count EQUAL 1)
        list(GET _bts 0 _bt)
        string(REGEX REPLACE "^<build_type>(.*)</build_type>$" "\\1" _bt "${_bt}")
        string(STRIP "${_bt}" _bt)
        set(NROS_EXPORT_BUILD_TYPE_RAW "${_bt}" PARENT_SCOPE)
        nros_canonical_build_type("${_bt}" "${_NRP_PACKAGE_XML}" _bt_canon)
        set(NROS_EXPORT_BUILD_TYPE "${_bt_canon}" PARENT_SCOPE)
    endif()

    set(_kinds "")

    # The general form first, in declaration order. MATCHALL because a package
    # may select several families; `<nano_ros_uses` cannot be confused with
    # `<nano_ros ` (no whitespace follows the shared prefix) or with
    # `<nano_ros_provides`, which is the opposite direction and read elsewhere.
    string(REGEX MATCHALL "<nano_ros_uses[ \t\r\n]+[^>]*/?>" _uses "${_body}")
    foreach(_use IN LISTS _uses)
        set(_kind "")
        set(_name "")
        if(_use MATCHES "kind[ \t]*=[ \t]*\"([^\"]*)\"")
            set(_kind "${CMAKE_MATCH_1}")
        endif()
        if(_use MATCHES "name[ \t]*=[ \t]*\"([^\"]*)\"")
            set(_name "${CMAKE_MATCH_1}")
        endif()
        if(_kind STREQUAL "" OR _name STREQUAL "")
            message(FATAL_ERROR
                "${_NRP_PACKAGE_XML}: <nano_ros_uses> needs non-empty kind= and name= "
                "(got kind=\"${_kind}\", name=\"${_name}\")")
        endif()
        string(TOUPPER "${_kind}" _KIND)
        set(NROS_EXPORT_USES_${_KIND} "${_name}" PARENT_SCOPE)
        list(APPEND _kinds "${_kind}")
    endforeach()

    # phase-445 W3b (RFC-0098 D3/D5) — the `<nano_ros deploy= board= rmw=/>`
    # sugar is RETIRED: the leaf's `system.toml` states its deployment, read by
    # `nano_ros_read_leaf_system()`. Refused rather than ignored — ignoring it
    # would configure a freertos leaf as a host build with no diagnostic.
    if(_body MATCHES "<nano_ros[ \t\r\n]+([^>]*)/?>")
        message(FATAL_ERROR
            "${_NRP_PACKAGE_XML}: the <nano_ros ${CMAKE_MATCH_1}/> element is retired. "
            "State the deployment in a system.toml "
            "beside the package's CMakeLists.txt — `[system] rmw/domain_id`, "
            "`[image.<id>] board = \"<board>\"`, one `[[component]]` — and delete "
            "the element.")
    endif()

    list(REMOVE_DUPLICATES _kinds)
    set(NROS_EXPORT_USES_KINDS "${_kinds}" PARENT_SCOPE)
endfunction()

# ---------------------------------------------------------------------------
# nros_image_domain_id(<out_var> DIR <system-dir> IMAGE <id> [CONTEXT <text>])
#
# The domain image <id> of <system-dir>/system.toml states
# (`[image.<id>] domain_id`, its defaults, then `[system] domain_id`), or "".
# Asked of the one reader (`nros dev image leaf-system`), with no other effect,
# for a hand-written entry that names its BRINGUP and IMAGE: the image's
# domain is known there, and baking 0 instead put the image on a bus nobody
# wrote down. Re-configures when the file changes.
# ---------------------------------------------------------------------------
function(nros_image_domain_id out_var)
    cmake_parse_arguments(_D "" "DIR;IMAGE;CONTEXT" "" ${ARGN})
    set(${out_var} "" PARENT_SCOPE)
    if("${_D_IMAGE}" STREQUAL "" OR NOT EXISTS "${_D_DIR}/system.toml")
        return()
    endif()
    if("${_D_CONTEXT}" STREQUAL "")
        set(_D_CONTEXT "the domain of image `${_D_IMAGE}` (${_D_DIR}/system.toml)")
    endif()
    nros_resolve_cli(_nros CONTEXT "${_D_CONTEXT}")
    execute_process(
        COMMAND "${_nros}" dev image leaf-system "${_D_DIR}" --nano-ros-path "${NROS_REPO_DIR}"
                --image "${_D_IMAGE}"
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_err}")
        message(FATAL_ERROR "nano-ros: ${_D_CONTEXT}: ${_why}")
    endif()
    nros_system_toml_watch("${_D_DIR}/system.toml" "${_D_CONTEXT}")
    nros_cli_rows(_row "${_out}" REQUIRE "^NROS_LEAF_[A-Z0-9_]+=" CONTEXT "${_D_CONTEXT}")
    foreach(_i IN LISTS _row_INDICES)
        if("${_row_${_i}}" MATCHES "^NROS_LEAF_DOMAIN_ID=(.*)$")
            set(${out_var} "${CMAKE_MATCH_1}" PARENT_SCOPE)
        endif()
    endforeach()
endfunction()

# ---------------------------------------------------------------------------
# nano_ros_read_leaf_system([DIR <dir>])
#
# phase-445 W3 (RFC-0098 D3/D5) — a single-package C/C++ leaf states its board,
# RMW, domain and locator in a `system.toml` beside its CMakeLists.txt, the SAME
# schema a workspace bringup uses (`[system] rmw/domain_id/locator`,
# `[image.<id>] board`). That file replaces the `package.xml`
# `<nano_ros deploy= board= rmw=/>` tuple above, which stays readable as the
# deprecated fallback while the remaining leaves are converted.
#
# The file is read by `nros dev image leaf-system` — the CLI front of
# `nros_orchestration_ir::leaf_system`, the ONE reader `nros::main!` and
# `nros configure` also use — never by a regex here: a second parser of one file is
# how a Rust and a C leaf would read it two ways. The DEPLOY token (the
# NROS_PLATFORM axis) is derived from the board through the board catalog.
#
# Call AFTER nano_ros_read_package_export(): on a leaf with a system.toml this
# OVERRIDES the tuple variables that call set, so every consumer downstream
# (the platform/RMW cache writes, the verbs' DEPLOY/BOARD defaults) reads the
# system.toml values through the variables it already reads. Needs
# nros_resolve_cli (NanoRosCodegenCore.cmake).
#
# A leaf carrying BOTH a system.toml and a `<nano_ros …/>` tuple is refused:
# one source per fact.
#
# Sets in the caller's scope:
#   NROS_LEAF_SYSTEM      — TRUE iff the leaf's system.toml was read
#   NROS_LEAF_DOMAIN_ID   — `[image] domain_id` > `[system] domain_id`, or ""
#   NROS_LEAF_LOCATOR     — `[image] locator` > `[system] locator`, or ""
#   NROS_EXPORT_{DEPLOY,BOARD,RMW,FOUND,USES_*} — overridden, as above
#   NROS_EXPORT_CMAKE_BOARD — the board's cmake module (`cmake_module`)
# and the GLOBAL property NROS_IMAGE_ENV_CONFIG — the image's `[image.<id>] env`
#   as a cargo config, for the top-level leaf of a non-Zephyr configure (issue
#   1712, NanoRosImageEnv.cmake), or "". On Zephyr the module's
#   `module_ext_root` hook sets it instead (phase-481 W1).
#
# `IMAGE <id> CLAIM` reads one image of a system.toml that is NOT the top-level
# project, as the image this configure builds: a hand-written
# `nano_ros_workspace(SYSTEM <bringup>)` root that names its image. The read
# then speaks for the configure exactly as a top-level leaf's does (image env,
# domain, edition, network). Without CLAIM, a member's read stays a member's.
# ---------------------------------------------------------------------------
function(nano_ros_read_leaf_system)
    cmake_parse_arguments(_NRL "CLAIM" "DIR;IMAGE" "" ${ARGN})
    if(NOT _NRL_DIR)
        set(_NRL_DIR "${CMAKE_CURRENT_SOURCE_DIR}")
    endif()
    # Does this read speak for the configure? The top-level project's own
    # system.toml does; so does one the caller CLAIMs for its named image.
    set(_nrl_is_top FALSE)
    if(_NRL_DIR STREQUAL CMAKE_SOURCE_DIR OR (_NRL_CLAIM AND NOT "${_NRL_IMAGE}" STREQUAL ""))
        set(_nrl_is_top TRUE)
    endif()
    set(NROS_LEAF_SYSTEM FALSE PARENT_SCOPE)
    set(NROS_LEAF_DOMAIN_ID "" PARENT_SCOPE)
    set(NROS_LEAF_LOCATOR "" PARENT_SCOPE)
    # Issue 1712 — cleared by the top-level leaf's read, so a configure cannot
    # inherit an image env nobody stated this time.
    # On Zephyr the module's `module_ext_root` hook owns the property (phase-481
    # W1): it ran inside find_package(Zephyr), before this.
    if(_nrl_is_top AND NOT DEFINED ZEPHYR_BASE)
        set_property(GLOBAL PROPERTY NROS_IMAGE_ENV_CONFIG "")
    endif()
    if(NOT EXISTS "${_NRL_DIR}/system.toml")
        return()
    endif()
    # (A leftover `<nano_ros …/>` tuple never reaches here:
    # nano_ros_read_package_export() refuses it — phase-445 W3b.)
    nros_resolve_cli(_nros CONTEXT "nano_ros_read_leaf_system (${_NRL_DIR}/system.toml)")
    # Issue 1556 item 4 -- `-DNROS_LEAF_BOARD=<board>` answers for that
    # board instead of the image's: the host census configure of a standalone
    # leaf (`nros dev image entity-census take --leaf`) builds the leaf's own `src/`
    # for `native`. Unset, nothing changes.
    set(_nrl_board_arg "")
    if(DEFINED NROS_LEAF_BOARD AND NOT NROS_LEAF_BOARD STREQUAL "")
        set(_nrl_board_arg --board "${NROS_LEAF_BOARD}")
    endif()
    # Issue 1712 — and the image's OWN layers (`transport` implications, then
    # `[image.<id>] env`, RFC-0049's APP rung), written as a cargo config that
    # every cargo command this configure spawns passes as `--config`
    # (NanoRosImageEnv.cmake). Per build dir: two configures of one leaf for
    # two RMWs must not share it.
    #
    # Not on Zephyr (phase-481 W1, RFC-0098 D11): there the nano-ros module's
    # `module_ext_root` hook rendered the image inside find_package(Zephyr) —
    # Kconfig rows into `.config`, the rest into the `--config` file every
    # Zephyr cargo command passes — and it honours `-DNROS_IMAGE=<id>`, which
    # this read must honour too, so the RMW this leaf's cmake reads and the one
    # the fragment states are the same image's.
    #
    # Issue 1946 — `-DNROS_IMAGE=<id>` selects the image on EVERY road, not
    # only Zephyr's: a leaf built once per RMW states each build's domain in
    # that build's own image, which is what lets a fixture lane stop passing
    # `-DNROS_DOMAIN_ID` over a leaf that states another. Only the top-level
    # leaf's read honours it — a member of a larger configure is not the
    # image the -D names.
    set(_nrl_image_env_arg --image-env-out "${CMAKE_CURRENT_BINARY_DIR}/nros/nros-image-env.toml")
    set(_nrl_image_arg "")
    set(_nrl_top "${CMAKE_SOURCE_DIR}")
    if(DEFINED ZEPHYR_BASE)
        set(_nrl_image_env_arg "")
        set(_nrl_top "${APPLICATION_SOURCE_DIR}")
    endif()
    if(_NRL_DIR STREQUAL _nrl_top)
        set(_nrl_is_top TRUE)
    endif()
    if(NOT "${_NRL_IMAGE}" STREQUAL "")
        set(_nrl_image_arg --image "${_NRL_IMAGE}")
    elseif(DEFINED NROS_IMAGE AND NOT NROS_IMAGE STREQUAL ""
       AND _NRL_DIR STREQUAL _nrl_top)
        set(_nrl_image_arg --image "${NROS_IMAGE}")
    endif()
    execute_process(
        COMMAND "${_nros}" dev image leaf-system "${_NRL_DIR}" --nano-ros-path "${NROS_REPO_DIR}"
                ${_nrl_board_arg} ${_nrl_image_arg} ${_nrl_image_env_arg}
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    # Issue 1018 — the answer (the leaf's board, RMW and deployment identity) is
    # baked into build.ninja, so a rebuilt `nros` must re-run the configure that
    # asked. Guarded: this module is read before NanoRosCodegenCore on a leaf
    # with no system.toml, and that path returned above (phase-472 W7).
    if(COMMAND nros_codegen_tool_reconfigure)
        nros_codegen_tool_reconfigure("${_nros}")
    endif()
    if(NOT _rc EQUAL 0)
        nros_cli_failure(_why "${_rc}" "${_err}")
        message(FATAL_ERROR "nano-ros: ${_NRL_DIR}/system.toml: ${_why}")
    endif()
    # A configure re-runs when the file changes, like package.xml does.
    nros_system_toml_watch("${_NRL_DIR}/system.toml" nano_ros_read_leaf_system)

    # Issue 2200 -- line by line, never through a cmake list: a `;`-joined row
    # (NROS_LEAF_CONF, NROS_LEAF_SNIPPET) was cut at its first `;`, and a line
    # with an unbalanced `[` swallowed the rows after it.
    nros_cli_rows(_row "${_out}" REQUIRE "^NROS_LEAF_[A-Z0-9_]+="
        CONTEXT "`nros dev image leaf-system` for ${_NRL_DIR}/system.toml")
    foreach(_i IN LISTS _row_INDICES)
        set(_l "${_row_${_i}}")
        if(_l MATCHES "^NROS_LEAF_ROS_ARGS_INPUT=(.*)$")
            # Issue 2073 -- a parameter file the image bakes (its text rides
            # the image env as `NROS_CPP_BAKED_ROS_ARGS`): re-configure when it
            # changes. One row per file, since a path list would split here.
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_MATCH_1}")
        elseif(_l MATCHES "^(NROS_LEAF_[A-Z_]+)=(.*)$")
            set(_${CMAKE_MATCH_1} "${CMAKE_MATCH_2}")
        endif()
    endforeach()
    if(NOT "${_NROS_LEAF_IMAGE_ENV}" STREQUAL "")
        if(NOT _nrl_is_top)
            # A package inside a larger configure (a workspace member): the
            # cargo builds this configure drives serve every image it holds,
            # so one member's image cannot claim them.
            # History: issue 1721.
            message(WARNING
                "nano-ros: ${_NRL_DIR}/system.toml states `[image.<id>.knobs]` / `env` rows, but this "
                "package is not the top-level project of its configure, whose cargo "
                "builds it cannot claim for one image.")
        else()
            set_property(GLOBAL PROPERTY NROS_IMAGE_ENV_CONFIG "${_NROS_LEAF_IMAGE_ENV}")
            # History: issue 1712.
            message(STATUS
                "nano-ros: image env from ${_NRL_DIR}/system.toml — every cargo "
                "command gets --config ${_NROS_LEAF_IMAGE_ENV}")
        endif()
    endif()
    if("${_NROS_LEAF_DEPLOY}" STREQUAL "")
        message(FATAL_ERROR
            "nano-ros: `nros dev image leaf-system ${_NRL_DIR}` printed no deploy token:\n${_out}")
    endif()
    # RFC-0103 D10f (phase-497 W2) — the top-level leaf's resolved network,
    # for `nros_board_net_c` (NanoRosBoardNet.cmake). A GLOBAL property because
    # this function also runs from nano-ros's own subdirectory scope (the
    # add_subdirectory road), which the leaf's scope cannot see.
    if(_nrl_is_top)
        set_property(GLOBAL PROPERTY NROS_LEAF_IMAGE_NET "${_NROS_LEAF_IMAGE_NET}")
    endif()

    # Issue 1946 — the top-level leaf's domain, and the one rule about it. On a
    # DDS image the domain is the bus, so a `-DNROS_DOMAIN_ID` that silently
    # outranked the leaf's stated `domain_id` put the image on a bus nobody
    # wrote down. Either alone is used; both must agree — the rule
    # `nano_ros_add_executable` applies to a generated entry's `DOMAIN_ID`. A
    # leaf built once per RMW states each build's domain in that build's
    # `[image.<id>]`, selected with `-DNROS_IMAGE=<id>`.
    #
    # Asked HERE because this is the one reader both roads reach: a
    # `find_package(nano_ros)` leaf from its own scope, an
    # `add_subdirectory(<nano-ros>)` leaf from nano-ros's, which the leaf's
    # scope cannot see — hence the GLOBAL property, which the session's
    # bakes (NanoRosEntry.cmake, a board's Rust app) read where no
    # `NROS_DOMAIN_ID` is in scope. Not on Zephyr, whose carrier is Kconfig's
    # `CONFIG_NROS_DOMAIN_ID` with its own agreement check (issue 1550).
    if(_nrl_is_top AND NOT DEFINED ZEPHYR_BASE)
        if(NOT "${_NROS_LEAF_DOMAIN_ID}" STREQUAL ""
           AND DEFINED NROS_DOMAIN_ID AND NOT NROS_DOMAIN_ID STREQUAL ""
           AND NOT NROS_DOMAIN_ID STREQUAL _NROS_LEAF_DOMAIN_ID)
            # issue 1946.
            message(FATAL_ERROR
                "nano-ros: ${_NRL_DIR}/system.toml states domain "
                "${_NROS_LEAF_DOMAIN_ID} for image `${_NROS_LEAF_IMAGE}` but "
                "-DNROS_DOMAIN_ID=${NROS_DOMAIN_ID} names another. State the domain "
                "in the image this build is (`[image.<id>] domain_id`, selected with "
                "-DNROS_IMAGE=<id>) and drop the -D (`cmake -U NROS_DOMAIN_ID "
                "<build-dir>` clears a cached one).")
        endif()
        set_property(GLOBAL PROPERTY NROS_TOP_LEAF_DOMAIN_ID "${_NROS_LEAF_DOMAIN_ID}")
        # Issue 2087 — the edition, by the same rule. A standalone leaf's
        # `ros_edition` used to reach nothing on this road: codegen and the
        # runtime crate resolved `NROS_ROS_EDITION`, which only a workspace set,
        # so a leaf declaring jazzy baked humble type hashes with no error. On
        # Zephyr the module hook applies it by the same function (Ruling R34).
        nros_ros_edition_agree("${_NROS_LEAF_ROS_EDITION}" "${NROS_ROS_EDITION}"
            "${_NRL_DIR}/system.toml" "${_NROS_LEAF_IMAGE}")
        set(NROS_LEAF_ROS_EDITION "${_NROS_LEAF_ROS_EDITION}" PARENT_SCOPE)
    endif()

    # A board that IS its platform (`linux`, `zephyr`) names no separate
    # provider — exactly the tuple shape `<nano_ros deploy="native"/>` had.
    # `nros dev image leaf-system` decides that from the board CATALOG and says so by
    # printing an empty NROS_LEAF_CMAKE_BOARD (phase-517 W2). This used to be a
    # LEXICAL test here (board word == deploy token), which also emptied every
    # board whose alias happens to spell its platform — `freertos`, `nuttx`,
    # `baremetal`, the words `nros new --platform <p>` wrote — and the configure
    # then looked for `cmake/board/nano-ros-board-.cmake`.
    set(_board "${_NROS_LEAF_BOARD}")
    if("${_NROS_LEAF_CMAKE_BOARD}" STREQUAL "")
        set(_board "")
    endif()

    set(_kinds "${NROS_EXPORT_USES_KINDS}")
    set(NROS_EXPORT_FOUND TRUE PARENT_SCOPE)
    # Where the image was read, so a disagreeing entry keyword can name the
    # file (issue 1894, `NanoRosEntryAgreement.cmake`).
    set(NROS_EXPORT_SYSTEM_TOML "${_NRL_DIR}/system.toml" PARENT_SCOPE)
    set(NROS_EXPORT_DEPLOY "${_NROS_LEAF_DEPLOY}" PARENT_SCOPE)
    # The `[image.<id>]` this leaf resolved to. NOT the deploy token above,
    # which is the PLATFORM (`threadx`), while every lookup keyed by the
    # leaf's own tables needs the id (`threadx-linux`) — see
    # `nros_resolve_board_facts` (phase-484 W2b).
    set(NROS_EXPORT_IMAGE "${_NROS_LEAF_IMAGE}" PARENT_SCOPE)
    set(NROS_EXPORT_BOARD "${_board}" PARENT_SCOPE)
    # phase-484 W4f — the board's own cmake MODULE (its descriptor's
    # `cmake_module`), which is what `cmake/board/nano-ros-board-<x>.cmake`
    # is keyed on; the leaf may name its board by any alias. Empty for a board
    # that IS its platform, like NROS_EXPORT_BOARD above.
    set(_cmake_board "${_NROS_LEAF_CMAKE_BOARD}")
    set(NROS_EXPORT_CMAKE_BOARD "${_cmake_board}" PARENT_SCOPE)
    set(NROS_EXPORT_RMW "${_NROS_LEAF_RMW}" PARENT_SCOPE)
    # board= and rmw= are provider selections (RFC-0087 D3) — desugar them the
    # way the tuple reader does, so the two spellings stay indistinguishable.
    if(NOT _board STREQUAL "")
        set(NROS_EXPORT_USES_BOARD "${_board}" PARENT_SCOPE)
        list(APPEND _kinds board)
    endif()
    if(NOT "${_NROS_LEAF_RMW}" STREQUAL "")
        set(NROS_EXPORT_USES_RMW "${_NROS_LEAF_RMW}" PARENT_SCOPE)
        list(APPEND _kinds rmw)
    endif()
    list(REMOVE_DUPLICATES _kinds)
    set(NROS_EXPORT_USES_KINDS "${_kinds}" PARENT_SCOPE)

    set(NROS_LEAF_SYSTEM TRUE PARENT_SCOPE)
    set(NROS_LEAF_DOMAIN_ID "${_NROS_LEAF_DOMAIN_ID}" PARENT_SCOPE)
    set(NROS_LEAF_LOCATOR "${_NROS_LEAF_LOCATOR}" PARENT_SCOPE)
    message(STATUS
        "nano-ros: deployment from ${_NRL_DIR}/system.toml — board=${_NROS_LEAF_BOARD} "
        "deploy=${_NROS_LEAF_DEPLOY} rmw=${_NROS_LEAF_RMW} "
        "domain_id=${_NROS_LEAF_DOMAIN_ID} locator=${_NROS_LEAF_LOCATOR}")
endfunction()

# ---------------------------------------------------------------------------
# nros_apply_leaf_identity() — the deployment identity a leaf's system.toml
# states, applied to the scope that builds its images (RFC-0098 D5).
#
# A MACRO over what `nano_ros_read_leaf_system()` just read: the leaf's
# locator becomes `NROS_ENTRY_LOCATOR` unless a `-D` already spoke (every RTOS
# fixture row passes one, and it wins exactly as it wins over the per-platform
# defaults in NanoRosEntryLocator.cmake), and its domain becomes
# `NROS_DOMAIN_ID` (issue 1946; a disagreeing `-DNROS_DOMAIN_ID` was refused by
# the read). Directory scope, never the cache. Both roads that read a leaf call
# it: `find_package(nano_ros)` in the leaf's own scope, and the nano-ros root
# when a project pulls it in with `add_subdirectory()` (phase-518), which then
# forwards the two values to the project.
# ---------------------------------------------------------------------------
macro(nros_apply_leaf_identity)
    if(NOT NROS_LEAF_LOCATOR STREQUAL "" AND NOT DEFINED NROS_ENTRY_LOCATOR)
        set(NROS_ENTRY_LOCATOR "${NROS_LEAF_LOCATOR}")
    endif()
    if(NOT NROS_LEAF_DOMAIN_ID STREQUAL "")
        set(NROS_DOMAIN_ID "${NROS_LEAF_DOMAIN_ID}")
    endif()
    # Issue 2087 — the declared edition becomes the one every generator and
    # the runtime crate resolve (`_nros_resolve_ros_edition`). A disagreeing
    # -D was refused by the read.
    if(DEFINED NROS_LEAF_ROS_EDITION AND NOT NROS_LEAF_ROS_EDITION STREQUAL "")
        set(NROS_ROS_EDITION "${NROS_LEAF_ROS_EDITION}")
    endif()
endmacro()

