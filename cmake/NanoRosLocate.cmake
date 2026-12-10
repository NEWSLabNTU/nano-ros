# NanoRosLocate.cmake — where a vendored source tree is, on the cmake road
# (RFC-0103 D4, phase-484 W2c). SPDX-License-Identifier: MIT OR Apache-2.0
#
# The ladder is `nros_build_paths::locate` — ONE implementation; this module
# asks it through `nros locate --all --format cmake`, once per configure, and
# keeps the answers in GLOBAL properties (a function-scope `include()` would
# drop them when the frame pops).
#
#   nros_locate_var(<VAR>)  — <VAR> is a source row's override NAME
#       (`FREERTOS_DIR`, `NUTTX_DIR`, …). An explicit `-D<VAR>` or a variable
#       the caller already set wins; otherwise the located tree. The row's
#       environment override is INSIDE the ladder (re-rooted, issue 1280), so
#       nothing here reads `$ENV{<VAR>}` while the CLI answers.
#
#   nros_locate_source(<out> <name>) — the located tree of `[source.<name>]`
#       by ROW NAME, for a row with no override variable (zenoh-pico) or a
#       caller whose variable means something else. Unset <out> when the CLI
#       located nothing; the caller keeps its own fallback.
#
#   nros_locate_artifact(<out> <name> …) — where a cargo-built artifact lands
#       (`nros locate artifact`, phase-484 W6b); see its definition below.
#
# Locations are normal variables, never CACHE, so unsetting an override takes
# effect on the next configure. With no CLI (a bare checkout before
# `just setup-cli`) the module answers nothing and callers keep their own
# fallback.
include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCli.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue 2200

# Issue 3088 -- normalized: it becomes a CMAKE_CONFIGURE_DEPENDS entry, and a
# `cmake/../` spelling beside a normalized one is one file to ninja, which then
# refuses to load ("defined as an output multiple times").
cmake_path(SET _nros_locate_index NORMALIZE "${CMAKE_CURRENT_LIST_DIR}/../nros-sdk-index.toml")
set(_NROS_LOCATE_INDEX "${_nros_locate_index}"
    CACHE INTERNAL "the index nros_locate_var() asks about")

function(_nros_locate_load)
    get_property(_done GLOBAL PROPERTY _NROS_LOCATE_LOADED)
    if(_done)
        return()
    endif()
    set_property(GLOBAL PROPERTY _NROS_LOCATE_LOADED TRUE)
    if(NOT EXISTS "${_NROS_LOCATE_INDEX}")
        return()
    endif()
    set_property(DIRECTORY "${CMAKE_SOURCE_DIR}" APPEND PROPERTY
        CMAKE_CONFIGURE_DEPENDS "${_NROS_LOCATE_INDEX}")
    nros_resolve_cli(_nros OPTIONAL CONTEXT "nros_locate_var")
    if(NOT _nros OR NOT EXISTS "${_nros}")
        return()
    endif()
    # The ladder is the CLI's code, so a rebuilt `nros` can change an answer:
    # register it as a configure input (issue 1018), like every configure-time
    # call of the tool.
    nros_codegen_tool_reconfigure("${_nros}")
    # GitHub #6100 -- the project whose `[sources]` is rung 3. The west road
    # names it (`-DNROS_WORKSPACE_ROOT`); otherwise the walk up starts at the
    # project's own source dir, never wherever cmake happened to be run from,
    # so a `[sources] zenoh-pico` row holds on every road rather than by luck
    # of the working directory.
    if(DEFINED NROS_WORKSPACE_ROOT AND NOT NROS_WORKSPACE_ROOT STREQUAL "")
        set(_nros_locate_project --project "${NROS_WORKSPACE_ROOT}")
    else()
        set(_nros_locate_project "")
    endif()
    execute_process(
        COMMAND "${_nros}" locate --all --format cmake --index "${_NROS_LOCATE_INDEX}"
                ${_nros_locate_project}
        WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc)
    if(NOT _rc EQUAL 0)
        message(STATUS "nano-ros: `nros locate` failed (${_rc}); sources fall back: ${_err}")
        return()
    endif()
    nros_cli_rows(_row "${_out}")  # issue 2200: never through a cmake list
    foreach(_i IN LISTS _row_INDICES)
        set(_line "${_row_${_i}}")
        if(_line MATCHES "^set\\(([A-Za-z0-9_]+) \"(.*)\"\\)$")
            set_property(GLOBAL PROPERTY "${CMAKE_MATCH_1}" "${CMAKE_MATCH_2}")
        endif()
    endforeach()
    _nros_locate_register_inputs("${_nros}" "${_out}")
endfunction()

# Issue 3019 -- the answers above hold only while what the ladder read holds.
# The index is registered above. Every other input the CLI states for a row
# (`NROS_LOCATE_WATCH_<ROW>`: the project's system.toml, the row's store
# directory, its submodule checkout and that checkout's git HEAD) is registered
# by `_nros_locate_watch_row` when a caller ASKS for that row, through
# nros_locate_var or nros_locate_source. Without it a store copy appearing or a
# submodule checkout moving off its pin changed the answer and the build kept
# compiling the tree it had located first.
#
# Issue 3029 -- per row, not all of them. The CLI answers every `[source.*]`
# row at once, and registering the union put every submodule root in the index
# on every configure's rerun edge: a Zephyr image re-configured on a PX4 or
# ThreadX pin bump, and an uninitialised (empty) submodule directory sat on it
# too. Only the rows this configure uses are inputs of it.
#
# What no file states (a row's environment variable, a checkout's uncommitted
# edits) is checked by `nros build`, which re-asks the ladder and compares with
# the answers stamped here (`nros-locate.stamp`) before it lets a configure be
# skipped.
function(_nros_locate_watch_row _key)
    get_property(_done GLOBAL PROPERTY "_NROS_LOCATE_WATCHED_${_key}")
    if(_done)
        return()
    endif()
    set_property(GLOBAL PROPERTY "_NROS_LOCATE_WATCHED_${_key}" TRUE)
    get_property(_inputs GLOBAL PROPERTY "NROS_LOCATE_WATCH_${_key}")
    foreach(_p IN LISTS _inputs)
        if(EXISTS "${_p}")
            set_property(DIRECTORY "${CMAKE_SOURCE_DIR}" APPEND PROPERTY
                CMAKE_CONFIGURE_DEPENDS "${_p}")
        endif()
    endforeach()
endfunction()

function(_nros_locate_register_inputs _nros _out)
    get_property(_project GLOBAL PROPERTY NROS_LOCATE_PROJECT)
    file(WRITE "${CMAKE_BINARY_DIR}/nros-locate.stamp"
        "nros=${_nros}\nindex=${_NROS_LOCATE_INDEX}\nproject=${_project}\n---\n${_out}")
endfunction()

# Issue 2533 -- a tree pinned for INTEROP (`interop = "<why>"` on its row, e.g.
# the Cyclone DDS ROS ships) replaced by an override says so, once per
# configure: the tree, the rung that answered with its path, and the pin it
# displaced. Issue 0500's rule: what a build used is read off a printed line,
# never inferred. The ladder's own answer arrives judged
# (`NROS_LOCATE_INTEROP_NOTE_<ROW>`, `nros_build_paths::locate::interop_override`);
# an override the ladder never saw (`-D<VAR>`, or a variable the caller set)
# is judged here against the trees that ARE the pin
# (`NROS_LOCATE_INTEROP_PINNED_<ROW>`), so `-D` naming the pinned checkout
# copy displaces nothing and prints nothing.
#
#   _nros_locate_interop_announce(<ROW> [<override path>])
function(_nros_locate_interop_announce _key)
    get_property(_why GLOBAL PROPERTY "NROS_LOCATE_INTEROP_${_key}")
    if("${_why}" STREQUAL "")
        return()
    endif()
    get_property(_said GLOBAL PROPERTY "_NROS_LOCATE_INTEROP_SAID_${_key}")
    if(_said)
        return()
    endif()
    if(ARGC GREATER 1)
        get_filename_component(_at "${ARGV1}" REALPATH)
        get_property(_pinned GLOBAL PROPERTY "NROS_LOCATE_INTEROP_PINNED_${_key}")
        foreach(_p IN LISTS _pinned)
            get_filename_component(_p "${_p}" REALPATH)
            if(_p STREQUAL _at)
                return()
            endif()
        endforeach()
        get_property(_name GLOBAL PROPERTY "NROS_LOCATE_INTEROP_NAME_${_key}")
        get_property(_pin GLOBAL PROPERTY "NROS_LOCATE_INTEROP_PIN_${_key}")
        set(_note "${_name} source ${_at} via arg (overrides the interop pin ${_pin}: ${_why})")
    else()
        get_property(_note GLOBAL PROPERTY "NROS_LOCATE_INTEROP_NOTE_${_key}")
        if("${_note}" STREQUAL "")
            return()
        endif()
    endif()
    set_property(GLOBAL PROPERTY "_NROS_LOCATE_INTEROP_SAID_${_key}" TRUE)
    message(STATUS "nano-ros: ${_note}")
endfunction()

# nros_locate_source(<out> <name>) — see the header.
function(nros_locate_source _out _name)
    _nros_locate_load()
    string(TOUPPER "${_name}" _key)
    string(REGEX REPLACE "[-.]" "_" _key "${_key}")
    get_property(_hit GLOBAL PROPERTY "NROS_LOCATE_${_key}" SET)
    if(_hit)
        _nros_locate_watch_row("${_key}")
        _nros_locate_interop_announce("${_key}")
        get_property(_path GLOBAL PROPERTY "NROS_LOCATE_${_key}")
        set(${_out} "${_path}" PARENT_SCOPE)
    else()
        unset(${_out} PARENT_SCOPE)
    endif()
endfunction()

# nros_locate_var(<VAR>) — see the header.
function(nros_locate_var _var)
    # A CACHE entry counts as an explicit choice only when the USER made it
    # (`-D<VAR>`, whose help string is CMake's own). One an older board module
    # wrote — from `$ENV{}`, possibly another checkout's (issue 1280) — is
    # dropped, or it would outrank the ladder forever across reconfigures.
    # CMake's own help for a `-D` entry is not one string (issue 3151): 4.4
    # gives a `-D<X>_SOURCE_DIR` / `-D<X>_BINARY_DIR` the documentation of
    # project()'s variable of that shape, so both of CMake's spellings count.
    if(DEFINED CACHE{${_var}})
        get_property(_help CACHE ${_var} PROPERTY HELPSTRING)
        if(NOT _help MATCHES "specified on the command line|^Top-level (source|binary) directory for the named project")
            unset(${_var} CACHE)
        endif()
    endif()
    if(DEFINED ${_var} AND NOT "${${_var}}" STREQUAL "")
        # Issue 2533 -- the caller's tree wins; an interop pin it displaces
        # is announced.
        _nros_locate_load()
        get_property(_row GLOBAL PROPERTY "NROS_LOCATE_INTEROP_ENV_${_var}")
        if(_row)
            _nros_locate_interop_announce("${_row}" "${${_var}}")
        endif()
        return()
    endif()
    _nros_locate_load()
    get_property(_hit GLOBAL PROPERTY "NROS_LOCATE_ENV_${_var}" SET)
    if(_hit)
        get_property(_row GLOBAL PROPERTY "NROS_LOCATE_ENV_ROW_${_var}")
        if(_row)
            _nros_locate_watch_row("${_row}")
            _nros_locate_interop_announce("${_row}")
        endif()
        get_property(_path GLOBAL PROPERTY "NROS_LOCATE_ENV_${_var}")
        set(${_var} "${_path}" PARENT_SCOPE)
    endif()
endfunction()

# nros_locate_artifact(<out> <name> [TARGET <triple>] [PROFILE <profile>]
#                      [PLACED_DIR <dir>] [CONTEXT <label>])
#   — where a cargo-built nano-ros artifact lands (phase-484 W6b, RFC-0103 D7):
#   `c-archive`, `cpp-archive`, `c-include`, `cpp-include`, `c-config-header`,
#   `cpp-config-header`. The layout under the target dir is
#   `nros_build_paths::artifact` (the function the build scripts that WRITE the
#   headers call) and the target dir is cargo's own answer, so nothing here
#   spells `<root>/target/…`. PROFILE defaults to `release`; TARGET is omitted
#   for a host build cargo ran without `--target`. PLACED_DIR resolves a header
#   artifact under the directory `scripts/build/cargo-out-dir-headers.py --dest`
#   placed it in (`--placed-dir`, issue 1824) — the header from THAT cargo run,
#   not the target dir's shared copy; an archive is refused there.
#
#   REQUIRED, unlike `nros_locate_source`: a source row has a checkout copy a
#   caller can fall back to, an artifact has no second answer — a guessed path
#   is exactly what this replaces. A missing CLI is fatal, naming the remedy.
function(nros_locate_artifact _out _name)
    cmake_parse_arguments(_LA "" "TARGET;PROFILE;PLACED_DIR;CONTEXT" "" ${ARGN})
    if(NOT _LA_PROFILE)
        set(_LA_PROFILE release)
    endif()
    if(NOT _LA_CONTEXT)
        set(_LA_CONTEXT "nros_locate_artifact")
    endif()
    nros_resolve_cli(_nros CONTEXT "${_LA_CONTEXT}")
    nros_codegen_tool_reconfigure("${_nros}")
    set(_args locate artifact "${_name}" --profile "${_LA_PROFILE}"
        --index "${_NROS_LOCATE_INDEX}")
    if(_LA_TARGET)
        list(APPEND _args --target "${_LA_TARGET}")
    endif()
    if(_LA_PLACED_DIR)
        list(APPEND _args --placed-dir "${_LA_PLACED_DIR}")
    endif()
    execute_process(
        COMMAND "${_nros}" ${_args}
        OUTPUT_VARIABLE _path
        ERROR_VARIABLE _err
        RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0 OR "${_path}" STREQUAL "")
        message(FATAL_ERROR
            "${_LA_CONTEXT}: `nros locate artifact ${_name}` failed (${_rc}):\n${_err}")
    endif()
    set(${_out} "${_path}" PARENT_SCOPE)
endfunction()
