# cmake/NanoRosInterfaceFiles.cmake — where a package keeps its interface
# files: ONE rule for every CMake road (#6218).
#
# rosidl accepts any relative path in `rosidl_generate_interfaces(...)`, and the
# generated type takes its KIND from the file's IMMEDIATE parent folder:
# `system/msg/MrmState.msg` is `<pkg>/msg/MrmState`, the `system/` group folder
# dropped. Every glob here used to read only `<pkg>/{msg,srv,action}/`, so a
# package that groups its files (the Autoware AD API packages do) generated
# nothing, and a C++ consumer failed on a header that was never written. An
# INSTALLED share dir is already flat, so only source packages were affected;
# the rule below finds both shapes. The Rust twin is
# `rosidl_codegen::interface_files` — the two must agree.
#
# The rule: a file `X.<kind>` whose immediate parent folder is named `<kind>`
# (`msg`, `srv`, `action`), at any depth under the package dir. Never through a
# hidden folder, build output (`build`, `install`, `log`, `target`, or any
# folder holding a `CMakeCache.txt`), a folder carrying
# `COLCON_IGNORE`/`AMENT_IGNORE`, or a subfolder that is a package of
# its own (has a `package.xml`). One name found twice for one kind stops the
# configure, naming both files: rosidl would generate one type from two
# definitions.

include_guard(GLOBAL)

# _nros_interface_files(<pkg_dir> <kind> <out_var>)
#   Every `<kind>` definition under <pkg_dir>, sorted by path. CONFIGURE_DEPENDS:
#   adding a definition is an input to what gets generated.
function(_nros_interface_files pkg_dir kind out_var)
    set(_found "")
    if(NOT IS_DIRECTORY "${pkg_dir}")
        set(${out_var} "" PARENT_SCOPE)
        return()
    endif()
    if(EXISTS "${pkg_dir}/package.xml")
        file(GLOB_RECURSE _cands CONFIGURE_DEPENDS FOLLOW_SYMLINKS "${pkg_dir}/*.${kind}")
    else()
        # Not a package: the flat layout only, never a walk of an arbitrary
        # tree (#6218 — the Rust helper's rule, measured at 25,000 dirs).
        file(GLOB _cands CONFIGURE_DEPENDS "${pkg_dir}/${kind}/*.${kind}")
    endif()
    list(SORT _cands)
    set(_names "")
    foreach(_f IN LISTS _cands)
        file(RELATIVE_PATH _rel "${pkg_dir}" "${_f}")
        get_filename_component(_parent "${_rel}" DIRECTORY)
        get_filename_component(_pname "${_parent}" NAME)
        if(NOT _pname STREQUAL "${kind}" OR _rel MATCHES "^\\.\\./")
            continue()
        endif()
        # Every folder between the package and the file must be one the walk
        # enters.
        string(REPLACE "/" ";" _parts "${_parent}")
        set(_dir "${pkg_dir}")
        set(_ok TRUE)
        foreach(_c IN LISTS _parts)
            if(_c MATCHES "^\\." OR _c STREQUAL "build" OR _c STREQUAL "install"
               OR _c STREQUAL "log" OR _c STREQUAL "target")
                set(_ok FALSE)
                break()
            endif()
            string(APPEND _dir "/${_c}")
            if(EXISTS "${_dir}/package.xml" OR EXISTS "${_dir}/COLCON_IGNORE"
               OR EXISTS "${_dir}/AMENT_IGNORE" OR EXISTS "${_dir}/CMakeCache.txt")
                set(_ok FALSE)
                break()
            endif()
        endforeach()
        if(NOT _ok)
            continue()
        endif()
        get_filename_component(_stem "${_f}" NAME_WE)
        list(FIND _names "${_stem}" _seen)
        if(NOT _seen EQUAL -1)
            list(GET _found ${_seen} _first)
            message(FATAL_ERROR
                "nano-ros: interface `${kind}/${_stem}` is defined twice in "
                "${pkg_dir}: ${_first} and ${_f} (rosidl names a type by its "
                "folder kind and file stem, so a group folder does not make the "
                "names distinct).")
        endif()
        list(APPEND _names "${_stem}")
        list(APPEND _found "${_f}")
    endforeach()
    set(${out_var} "${_found}" PARENT_SCOPE)
endfunction()

# _nros_package_interface_files(<pkg_dir> <out_var>)
#   Every definition of every kind, msg then srv then action.
function(_nros_package_interface_files pkg_dir out_var)
    set(_all "")
    foreach(_kind msg srv action)
        _nros_interface_files("${pkg_dir}" ${_kind} _k)
        list(APPEND _all ${_k})
    endforeach()
    set(${out_var} "${_all}" PARENT_SCOPE)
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

# --- which packages a search-path entry holds --------------------------------
#
# The marker files that take a directory's subtree out of package discovery,
# as colcon and ament spell them plus nano-ros's own. A hand mirror of
# `nros_pkg_index::IGNORE_MARKERS`, the one list every Rust walk reads; a unit
# test there reads this `set()` and fails when the two differ, so edit both.
set(_NROS_IGNORE_MARKERS
    COLCON_IGNORE
    AMENT_IGNORE
    NROS_IGNORE
    .nros-ignore
)

# _nros_is_ignored_dir(<dir> <out_var>)
#   TRUE iff <dir> carries an ignore marker. The caller decides whether a ROOT
#   may opt itself out: a search-path entry somebody named is never asked.
function(_nros_is_ignored_dir dir out_var)
    foreach(_m IN LISTS _NROS_IGNORE_MARKERS)
        if(EXISTS "${dir}/${_m}")
            set(${out_var} TRUE PARENT_SCOPE)
            return()
        endif()
    endforeach()
    set(${out_var} FALSE PARENT_SCOPE)
endfunction()

# _nros_search_root_package_xmls(<root> <out_var>)
#   `<child>/package.xml` (relative to <root>) for every immediate child of a
#   search-path entry that is a package and carries no ignore marker: the
#   packages `nros configure` and `nros interface list` see there. CONFIGURE_DEPENDS:
#   a package appearing under a scanned root is an input. Adding or removing a
#   marker in an existing package is not seen until the next configure.
function(_nros_search_root_package_xmls root out_var)
    file(GLOB _pxs CONFIGURE_DEPENDS RELATIVE "${root}" "${root}/*/package.xml")
    set(_kept "")
    foreach(_pxrel IN LISTS _pxs)
        get_filename_component(_pxdir "${root}/${_pxrel}" DIRECTORY)
        _nros_is_ignored_dir("${_pxdir}" _ign)
        if(NOT _ign)
            list(APPEND _kept "${_pxrel}")
        endif()
    endforeach()
    set(${out_var} "${_kept}" PARENT_SCOPE)
endfunction()
