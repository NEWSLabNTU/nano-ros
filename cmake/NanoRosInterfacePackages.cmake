# NanoRosInterfacePackages.cmake -- where an interface package is, asked of the
# `nros` CLI once per configure (RFC-0152 D2, #6333).
#
# The CLI owns the one search list: the workspace's roots and the exported
# NROS_INTERFACE_SEARCH_PATH, then AMENT_PREFIX_PATH, then the bundled
# packages, the first entry that has a package deciding. An entry is searched
# at any depth, the ignore markers are honoured, and a package is known by the
# <name> in its package.xml. `nros ws interface-paths --packages` prints the
# same answer. No CMake file walks those places itself
# (`check-interface-lookup-sites`).
#
# Functions only, and the answer is kept in global properties: this file is
# also included inside a `find_package()` frame, where a normal variable would
# be lost.
include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCli.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosKnobEnv.cmake")  # issue 2869

# nros_codegen_search_path(<out_var>)
#
# Issue 3146 -- THE interface search path a codegen call runs with, `:`-joined
# for the CLI's environment: the cmake variable's entries, then each entry of
# the exported value it does not already hold. The variable already carries the
# workspace's roots ahead of `$ENV{NROS_INTERFACE_SEARCH_PATH}` when a
# generated root or a `-D` set it (`cmake_root::interface_search_path_cmake`),
# so the exported value is appended at most once. The same answer, in the same
# order, as the CLI's `configure::interface_search_path_for`.
#
# With only one of the two set, the value is that one, spelled as before:
# the variable with `;` turned into `:`, or the exported value verbatim. Both
# set used to resolve to the exported value ALONE, so a workspace's own
# message packages were missing from codegen whenever a user exported the
# variable for something else.
function(nros_codegen_search_path _out)
    nros_configure_env_watch(NROS_INTERFACE_SEARCH_PATH)  # issue 2869
    set(_var "")
    if(DEFINED NROS_INTERFACE_SEARCH_PATH)
        set(_var "${NROS_INTERFACE_SEARCH_PATH}")
    endif()
    set(_env "")
    if(DEFINED ENV{NROS_INTERFACE_SEARCH_PATH})
        set(_env "$ENV{NROS_INTERFACE_SEARCH_PATH}")
    endif()
    if(_var STREQUAL "")
        set(${_out} "${_env}" PARENT_SCOPE)
        return()
    endif()
    string(REPLACE ":" ";" _entries "${_var}")
    if(NOT _env STREQUAL "")
        string(REPLACE ":" ";" _env_entries "${_env}")
        list(APPEND _entries ${_env_entries})
        list(REMOVE_ITEM _entries "")
        list(REMOVE_DUPLICATES _entries)
    endif()
    string(REPLACE ";" ":" _search "${_entries}")
    set(${_out} "${_search}" PARENT_SCOPE)
endfunction()

# _nros_interface_packages_tool(<out>)
#
# The CLI that answers for interface packages. Each generator keeps the tool
# under its own name; the Zephyr one first, as `nros_find_interfaces` reads
# them.
function(_nros_interface_packages_tool _out)
    set(_tool "${_NROS_ZEPHYR_CODEGEN_TOOL}")
    if(NOT _tool)
        set(_tool "${_NANO_ROS_CODEGEN_TOOL}")
    endif()
    if(NOT _tool)
        nros_resolve_cli(_tool)
    endif()
    set(${_out} "${_tool}" PARENT_SCOPE)
endfunction()

# nros_refuse_unreadable_interface_package(<pkg> [WANTED_BY <package.xml>]
#                                          [NO_INTERFACES_AT <dir>])
#
# Stop the configure with the CLI's diagnostic for an interface package that
# cannot be read (`NROS-0044`), over the search list the configure uses: on no
# entry of the list, or (NO_INTERFACES_AT) found there with no interface
# files. The
# text is the one the cargo road prints: CMake and Zephyr compose none of
# their own (RFC-0152 D6, GitHub #6336).
function(nros_refuse_unreadable_interface_package pkg)
    cmake_parse_arguments(_A "" "WANTED_BY;NO_INTERFACES_AT" "" ${ARGN})
    nros_codegen_search_path(_search)
    _nros_interface_packages_tool(_tool)
    set(_args --package "${pkg}")
    if(_A_WANTED_BY)
        list(APPEND _args --wanted-by "${_A_WANTED_BY}")
    endif()
    if(_A_NO_INTERFACES_AT)
        list(APPEND _args --no-interfaces-at "${_A_NO_INTERFACES_AT}")
    endif()
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -E env "NROS_INTERFACE_SEARCH_PATH=${_search}"
                "${_tool}" dev codegen interface-unreadable ${_args}
        RESULT_VARIABLE _rc
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _err
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0 OR _out STREQUAL "")
        message(FATAL_ERROR
            "nano-ros: interface package `${pkg}` is not on the search list, and "
            "`${_tool} dev codegen interface-unreadable` could not say more "
            "(exit ${_rc}):\n${_err}")
    endif()
    message(FATAL_ERROR "${_out}")
endfunction()

# _nros_interface_packages_load(<key_out>)
#
# Run the CLI for the search path as it stands now, and return the key its
# answer is stored under. A directory that widened the path
# (`nros_workspace_interfaces(PATHS ...)`) gets its own answer; asking twice
# with the same path runs the CLI once.
function(_nros_interface_packages_load _key_out)
    nros_codegen_search_path(_search)
    string(SHA256 _key "${_search}|$ENV{AMENT_PREFIX_PATH}")
    string(SUBSTRING "${_key}" 0 16 _key)
    set(${_key_out} "${_key}" PARENT_SCOPE)
    get_property(_have GLOBAL PROPERTY _NROS_IFACE_MAP_${_key} SET)
    if(_have)
        return()
    endif()

    _nros_interface_packages_tool(_tool)

    set(_file "${CMAKE_BINARY_DIR}/nros/interface-packages-${_key}.cmake")
    execute_process(
        COMMAND "${CMAKE_COMMAND}" -E env "NROS_INTERFACE_SEARCH_PATH=${_search}"
                "${_tool}" dev codegen interface-packages --output-cmake "${_file}"
        RESULT_VARIABLE _rc
        OUTPUT_VARIABLE _out
        ERROR_VARIABLE _out)
    if(NOT _rc EQUAL 0 OR NOT EXISTS "${_file}")
        message(FATAL_ERROR
            "nano-ros: `${_tool} dev codegen interface-packages` did not list the "
            "interface packages (exit ${_rc}):\n${_out}")
    endif()
    include("${_file}")

    set_property(GLOBAL PROPERTY _NROS_IFACE_MAP_${_key} "${_NROS_INTERFACE_PACKAGES}")
    foreach(_p IN LISTS _NROS_INTERFACE_PACKAGES)
        set_property(GLOBAL PROPERTY _NROS_IFACE_DIR_${_key}_${_p}
            "${_NROS_INTERFACE_PACKAGE_DIR_${_p}}")
        set_property(GLOBAL PROPERTY _NROS_IFACE_ORIGIN_${_key}_${_p}
            "${_NROS_INTERFACE_PACKAGE_ORIGIN_${_p}}")
        if(DEFINED _NROS_INTERFACE_PACKAGE_REFUSED_${_p})
            set_property(GLOBAL PROPERTY _NROS_IFACE_REFUSED_${_key}_${_p}
                "${_NROS_INTERFACE_PACKAGE_REFUSED_${_p}}")
        endif()
    endforeach()

    # A package added, removed or renamed under a searched root is an input to
    # this answer, and so is the tool that gave it.
    if(NOT CMAKE_SCRIPT_MODE_FILE)
        set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${_NROS_INTERFACE_WATCH})
        nros_codegen_tool_reconfigure("${_tool}")
    endif()
endfunction()

# nros_interface_package(<pkg> <dir_out> [<origin_out>] [LISTING])
#
# A name the deciding place holds twice stops the configure, naming both
# copies: the order of a walk must not pick one. LISTING is for a reader that
# goes over every package and uses none of them yet.
#
# The directory <pkg> resolves to, or NOTFOUND, and which layer it came from:
# `workspace`, `ament` or `bundled`. A bundled answer is for the caller to
# refuse unless the build opted in (`_nros_refuse_bundled_interfaces`).
function(nros_interface_package pkg dir_out)
    _nros_interface_packages_load(_key)
    get_property(_dir GLOBAL PROPERTY _NROS_IFACE_DIR_${_key}_${pkg})
    get_property(_origin GLOBAL PROPERTY _NROS_IFACE_ORIGIN_${_key}_${pkg})
    get_property(_refused GLOBAL PROPERTY _NROS_IFACE_REFUSED_${_key}_${pkg})
    if(_refused AND NOT "LISTING" IN_LIST ARGN)
        message(FATAL_ERROR "nano-ros: ${_refused}")
    endif()
    if(NOT _dir)
        set(_dir "NOTFOUND")
    endif()
    set(${dir_out} "${_dir}" PARENT_SCOPE)
    if(ARGC GREATER 2 AND NOT "${ARGV2}" STREQUAL "LISTING")
        set(${ARGV2} "${_origin}" PARENT_SCOPE)
    endif()
endfunction()

# nros_interface_packages(<names_out> <origin>)
#
# The names of every package the list resolves to <origin>, sorted.
function(nros_interface_packages names_out origin)
    _nros_interface_packages_load(_key)
    get_property(_all GLOBAL PROPERTY _NROS_IFACE_MAP_${_key})
    set(_names "")
    foreach(_p IN LISTS _all)
        get_property(_o GLOBAL PROPERTY _NROS_IFACE_ORIGIN_${_key}_${_p})
        if(_o STREQUAL origin)
            list(APPEND _names "${_p}")
        endif()
    endforeach()
    set(${names_out} "${_names}" PARENT_SCOPE)
endfunction()

# nros_workspace_package_dir(<workspace> <pkg> <out>)
#
# The directory of a workspace's own package, at any depth under its `src/` or
# a root on the search path, or NOTFOUND. Never spell it
# `<workspace>/src/<pkg>`: the package may sit in a group folder, and then a
# reader guarded by `if(EXISTS ...)` skips it without a word.
function(nros_workspace_package_dir workspace pkg out)
    set(NROS_INTERFACE_SEARCH_PATH "${workspace}/src;${NROS_INTERFACE_SEARCH_PATH}")
    nros_interface_package(${pkg} _dir _origin)
    if(_origin STREQUAL "workspace")
        set(${out} "${_dir}" PARENT_SCOPE)
        return()
    endif()
    # A directory named for the package whose package.xml says another name, or
    # a package at the workspace root.
    foreach(_c "${workspace}/src/${pkg}" "${workspace}/${pkg}")
        if(EXISTS "${_c}/package.xml" OR EXISTS "${_c}/system.toml")
            set(${out} "${_c}" PARENT_SCOPE)
            return()
        endif()
    endforeach()
    set(${out} "NOTFOUND" PARENT_SCOPE)
endfunction()

# nros_workspace_bringup_dir(<who> <workspace> <system> <out>)
#
# [`nros_workspace_package_dir`] for the bringup a root names as SYSTEM. One
# that is not there, or has no system.toml, stops the configure naming where it
# looked: going on would build without the settings it declares.
function(nros_workspace_bringup_dir who workspace system out)
    nros_workspace_package_dir("${workspace}" "${system}" _dir)
    if(NOT _dir)
        message(FATAL_ERROR
            "${who}: SYSTEM `${system}` is not a package of this workspace. Looked at any "
            "depth under ${workspace}/src and the directories in NROS_INTERFACE_SEARCH_PATH, "
            "and at ${workspace}/${system}. `nros ws interface-paths --packages` lists the "
            "packages found.")
    endif()
    if(NOT EXISTS "${_dir}/system.toml")
        message(FATAL_ERROR
            "${who}: SYSTEM `${system}` has no ${_dir}/system.toml, so the settings it would "
            "declare cannot reach the build. Name the bringup package that holds the "
            "system.toml.")
    endif()
    set(${out} "${_dir}" PARENT_SCOPE)
endfunction()

# nros_workspace_of(<dir> <out>)
#
# The workspace the package at <dir> is in, at any depth under its `src/`, by
# the CLI's one rule, or "" when it is in none.
function(nros_workspace_of dir out)
    get_filename_component(_abs "${dir}" ABSOLUTE)
    get_property(_have GLOBAL PROPERTY "_NROS_WORKSPACE_OF_${_abs}" SET)
    if(NOT _have)
        nros_resolve_cli(_cli CONTEXT "nros_workspace_of")
        execute_process(
            COMMAND "${_cli}" dev codegen workspace-root "${_abs}"
            RESULT_VARIABLE _rc
            OUTPUT_VARIABLE _root
            ERROR_VARIABLE _err
            OUTPUT_STRIP_TRAILING_WHITESPACE)
        if(NOT _rc EQUAL 0)
            message(FATAL_ERROR
                "nano-ros: `${_cli} dev codegen workspace-root ${_abs}` failed (exit ${_rc}):\n${_err}")
        endif()
        set_property(GLOBAL PROPERTY "_NROS_WORKSPACE_OF_${_abs}" "${_root}")
    endif()
    get_property(_root GLOBAL PROPERTY "_NROS_WORKSPACE_OF_${_abs}")
    set(${out} "${_root}" PARENT_SCOPE)
endfunction()
