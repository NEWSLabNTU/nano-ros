# cmake/NanoRosInterfaceFiles.cmake — the interface files a package generates
# from: asked of the `nros` CLI, ONE list for every road (RFC-0152 D1, #6332).
#
# The list is what the package DECLARES: a source package's own
# `rosidl_generate_interfaces(...)` call (read by the CLI running the
# package's CMake in a recording configure, never by parsing its text), or an
# installed package's ament `rosidl_interfaces` resource. Only a package with
# neither is walked, and the configure says the list was inferred. A file in
# the package's folders that it does not list is not generated, as with
# colcon. A hand-written `.idl` is on the list like a native file (#6335).
#
# The Rust road reads the same list (`rosidl_codegen::interface_files::
# generation_files`); no CMake file globs `msg/`, `srv/` or `action/`
# (`check-interface-file-lists`).

include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosInterfacePackages.cmake")

# _nros_package_interface_files(<pkg_dir> <out_var>)
#   Every file the package at <pkg_dir> generates from, msg then srv then
#   action, as the CLI lists it. Asked once per package per configure (kept in
#   a global property: this runs inside `find_package()` frames too), and
#   whatever can change the answer is a configure dependency.
function(_nros_package_interface_files pkg_dir out_var)
    if(NOT IS_DIRECTORY "${pkg_dir}")
        set(${out_var} "" PARENT_SCOPE)
        return()
    endif()
    get_filename_component(_dir "${pkg_dir}" ABSOLUTE)
    string(SHA256 _key "${_dir}")
    string(SUBSTRING "${_key}" 0 16 _key)
    get_property(_have GLOBAL PROPERTY _NROS_IFACE_FILES_${_key} SET)
    if(NOT _have)
        _nros_interface_packages_tool(_tool)
        nros_codegen_search_path(_search)
        set(_file "${CMAKE_BINARY_DIR}/nros/interface-files/${_key}.cmake")
        execute_process(
            COMMAND "${CMAKE_COMMAND}" -E env "NROS_INTERFACE_SEARCH_PATH=${_search}"
                    "${_tool}" dev codegen interface-files
                    --package-dir "${_dir}" --output-cmake "${_file}"
            RESULT_VARIABLE _rc
            OUTPUT_VARIABLE _out
            ERROR_VARIABLE _err
            OUTPUT_STRIP_TRAILING_WHITESPACE
            ERROR_STRIP_TRAILING_WHITESPACE)
        if(NOT _rc EQUAL 0 OR NOT EXISTS "${_file}")
            # The CLI's own text: NROS-0044 for a list it cannot read.
            message(FATAL_ERROR "${_err}${_out}")
        endif()
        set(_NROS_INTERFACE_FILES "")
        set(_NROS_INTERFACE_FILES_SOURCE "")
        set(_NROS_INTERFACE_FILES_WATCH "")
        include("${_file}")
        set_property(GLOBAL PROPERTY _NROS_IFACE_FILES_${_key} "${_NROS_INTERFACE_FILES}")
        # What can change the list is an input to this configure, and so is
        # the tool that gave it (a rebuilt CLI can list differently).
        if(NOT CMAKE_SCRIPT_MODE_FILE)
            set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
                ${_NROS_INTERFACE_FILES_WATCH})
            nros_codegen_tool_reconfigure("${_tool}")
        endif()
        if(_NROS_INTERFACE_FILES_SOURCE STREQUAL "inferred" AND _NROS_INTERFACE_FILES)
            message(STATUS
                "nano-ros: ${_dir} declares no interface list "
                "(no rosidl_generate_interfaces call, no rosidl_interfaces resource); "
                "its files were found by a walk of its folders")
        endif()
    endif()
    get_property(_files GLOBAL PROPERTY _NROS_IFACE_FILES_${_key})
    set(${out_var} "${_files}" PARENT_SCOPE)
endfunction()

# _nros_interface_kind(<interface_file> <out_var>)
#   `msg`, `srv` or `action`: a native file's extension, or for an `.idl` the
#   folder it sits in (rosidl's rule, `rosidl_parser::interface_kind`). ""
#   for a file that is no interface.
function(_nros_interface_kind interface_file out_var)
    get_filename_component(_ext "${interface_file}" LAST_EXT)
    set(_kind "")
    if(_ext STREQUAL ".msg" OR _ext STREQUAL ".srv" OR _ext STREQUAL ".action")
        string(SUBSTRING "${_ext}" 1 -1 _kind)
    elseif(_ext STREQUAL ".idl")
        get_filename_component(_parent "${interface_file}" DIRECTORY)
        get_filename_component(_parent "${_parent}" NAME)
        if(_parent STREQUAL "msg" OR _parent STREQUAL "srv" OR _parent STREQUAL "action")
            set(_kind "${_parent}")
        endif()
    endif()
    set(${out_var} "${_kind}" PARENT_SCOPE)
endfunction()

# _nros_interface_package_dir(<interface_file> <out_var>)
#   The package <interface_file> belongs to: the nearest folder above it that
#   holds a `package.xml`, the inverse of the package walk.
#   `<pkg>/msg/X.msg` and a grouped `<pkg>/common/msg/X.msg` both answer
#   `<pkg>`, as does an installed `<prefix>/share/<pkg>/msg/X.msg`. Never "the
#   parent of the kind folder": that is the group folder for a grouped package
#   (GitHub #7115, the Cyclone typesupport). "" when no folder above the file
#   holds a `package.xml`; the caller says what that means for it.
function(_nros_interface_package_dir interface_file out_var)
    get_filename_component(_dir "${interface_file}" ABSOLUTE)
    get_filename_component(_dir "${_dir}" DIRECTORY)
    while(TRUE)
        if(EXISTS "${_dir}/package.xml")
            set(${out_var} "${_dir}" PARENT_SCOPE)
            return()
        endif()
        get_filename_component(_up "${_dir}" DIRECTORY)
        if(_up STREQUAL _dir OR _up STREQUAL "")
            set(${out_var} "" PARENT_SCOPE)
            return()
        endif()
        set(_dir "${_up}")
    endwhile()
endfunction()

# _nros_interface_files_package_dir(<pkg_name> <out_var> <interface_file>...)
#   The package root for a target's interface files: the first file's
#   `_nros_interface_package_dir` whose `package.xml` names <pkg_name>, else
#   the first one found at all. The name matters because an explicit file list
#   may carry a consumer's patched copy of one message, whose nearest
#   `package.xml` is the consumer's. "" when no file has a package above it.
function(_nros_interface_files_package_dir pkg_name out_var)
    set(_fallback "")
    foreach(_f IN LISTS ARGN)
        _nros_interface_package_dir("${_f}" _dir)
        if(NOT _dir)
            continue()
        endif()
        file(READ "${_dir}/package.xml" _text)
        if(_text MATCHES "<name>[ \t\r\n]*([^< \t\r\n]+)"
           AND CMAKE_MATCH_1 STREQUAL pkg_name)
            set(${out_var} "${_dir}" PARENT_SCOPE)
            return()
        endif()
        if(NOT _fallback)
            set(_fallback "${_dir}")
        endif()
    endforeach()
    set(${out_var} "${_fallback}" PARENT_SCOPE)
endfunction()

# _nros_dir_has_interfaces(<dir> <out_var>)
#   TRUE iff the package at <dir> holds at least one definition — the one
#   "is this an interface package by its files" probe.
function(_nros_dir_has_interfaces dir out_var)
    _nros_package_interface_files("${dir}" _all)
    if(_all)
        set(${out_var} TRUE PARENT_SCOPE)
    else()
        set(${out_var} FALSE PARENT_SCOPE)
    endif()
endfunction()
