# cmake/recording/NanoRosRecordInterfaces.cmake -- RFC-0152 D1 (#6332)
#
# The RECORDING CONFIGURE: CMake runs a source package's own CMakeLists.txt,
# unchanged, and this file records what its `rosidl_generate_interfaces(...)`
# call declares. Nothing reads CMakeLists.txt as text (ruling Q1).
#
# Injected with `-DCMAKE_PROJECT_INCLUDE_BEFORE=<this file>` (CMake 3.15+;
# 3.22 is the floor here, so CMAKE_PROJECT_TOP_LEVEL_INCLUDES is not
# available). It is included before every `project()` call, so it guards
# itself.
#
# Inside the recording configure ONLY (ruling Q1, option (c)):
#   - rosidl_default_generators and every rosidl_* package are stand-ins:
#     `rosidl_generate_interfaces` writes its resolved arguments to
#     NROS_RECORD_OUT and builds nothing;
#   - nano_ros is a stand-in the same way: `nros_generate_interfaces` and
#     `nano_ros_generate_interfaces` record their positional files (none:
#     UNDECLARED, so the reader walks the package). The real ones would run
#     codegen, which asks the CLI for this package's list, which would start
#     this same recording again;
#   - every other find_package resolves as it normally would when the package
#     is found; when it is NOT found, the call succeeds without defining
#     anything, so a dependency of the package's C++ code (rclcpp, a vendor
#     library) does not stop the list being read;
#   - ament_cmake, when not installed, gets no-op stand-ins for the commands
#     an interface package calls.
#
# Record format, one line each:
#   NROS-RECORD v1
#   PACKAGE <target>
#   SOURCE_DIR <CMAKE_CURRENT_SOURCE_DIR of the call>
#   UNDECLARED            (the call named no files: walk the package)
#   FILE <absolute path>|<path relative to the package, as rosidl names it>
#   DEPENDENCY <name>
#   END
# The reader trusts the record only when END is present: whatever happens in
# the configure after the call (a missing imported target at generate time)
# does not matter.

include_guard(GLOBAL)

if(NOT DEFINED NROS_RECORD_OUT)
    message(FATAL_ERROR "NanoRosRecordInterfaces.cmake: NROS_RECORD_OUT is not set")
endif()

set(_NROS_RECORD_STANDIN_AMENT_COMMANDS
    ament_package ament_export_dependencies ament_export_include_directories
    ament_export_libraries ament_export_targets ament_export_interfaces
    ament_target_dependencies ament_lint_auto_find_test_dependencies
    ament_add_gtest ament_add_pytest_test ament_index_register_resource
    ament_python_install_package)

function(_nros_record_define_ament_standins)
    foreach(_c IN LISTS _NROS_RECORD_STANDIN_AMENT_COMMANDS)
        if(NOT COMMAND ${_c})
            # A no-op with the same name: an interface package calls these
            # after its rosidl call, and none of them changes the list.
            cmake_language(EVAL CODE "function(${_c})\nendfunction()")
        endif()
    endforeach()
endfunction()

# Write the record for one declaring call. `files` are the call's positional
# interface arguments as written; an empty list writes UNDECLARED: the call
# names no files, so the package has no declaration and the reader walks it.
function(_nros_record_write target files deps)
    set(_lines "")
    foreach(_a IN LISTS files)
        # `<absolute base>:<relative>` tuple, as rosidl_adapter passes them:
        # the file is `<base>/<relative>`, as rosidl_generate_interfaces
        # resolves it (GitHub #6337: the corpus's nested_path_msgs).
        # (CMAKE_MATCH_n is read in a SEPARATE if: `${...}` in the same
        # condition expands before MATCHES runs, so it would be stale.)
        set(_is_tuple FALSE)
        if(_a MATCHES "^(.*[^:]):([^:]+)$")
            set(_m1 "${CMAKE_MATCH_1}")
            set(_m2 "${CMAKE_MATCH_2}")
            if(IS_ABSOLUTE "${_m1}")
                set(_is_tuple TRUE)
            endif()
        endif()
        if(_is_tuple)
            set(_abs "${_m1}/${_m2}")
            set(_rel "${_m2}")
        elseif(IS_ABSOLUTE "${_a}")
            set(_abs "${_a}")
            file(RELATIVE_PATH _rel "${CMAKE_CURRENT_SOURCE_DIR}" "${_a}")
        else()
            set(_abs "${CMAKE_CURRENT_SOURCE_DIR}/${_a}")
            set(_rel "${_a}")
        endif()
        list(APPEND _lines "FILE ${_abs}|${_rel}")
    endforeach()
    set(_body "NROS-RECORD v1\nPACKAGE ${target}\nSOURCE_DIR ${CMAKE_CURRENT_SOURCE_DIR}\n")
    if(NOT files)
        string(APPEND _body "UNDECLARED\n")
    endif()
    foreach(_f IN LISTS _lines)
        string(APPEND _body "${_f}\n")
    endforeach()
    foreach(_d IN LISTS deps)
        string(APPEND _body "DEPENDENCY ${_d}\n")
    endforeach()
    string(APPEND _body "END\n")
    file(WRITE "${NROS_RECORD_OUT}" "${_body}")
endfunction()

function(rosidl_generate_interfaces target)
    set(_files "")
    set(_deps "")
    set(_mode files)
    foreach(_a IN LISTS ARGN)
        if(_a STREQUAL "DEPENDENCIES")
            set(_mode deps)
            continue()
        elseif(_a STREQUAL "LIBRARY_NAME")
            set(_mode skip_one)
            continue()
        elseif(_a STREQUAL "ADD_LINTER_TESTS" OR _a STREQUAL "SKIP_INSTALL"
               OR _a STREQUAL "SKIP_GROUP_MEMBERSHIP_CHECK")
            set(_mode files)
            continue()
        endif()
        if(_mode STREQUAL "skip_one")
            set(_mode files)
            continue()
        endif()
        if(_mode STREQUAL "deps")
            list(APPEND _deps "${_a}")
            continue()
        endif()
        list(APPEND _files "${_a}")
    endforeach()
    _nros_record_write("${target}" "${_files}" "${_deps}")
endfunction()

# nano-ros's own spelling of the same declaration. The real functions run
# codegen, which asks the CLI for this package's interface list, which would
# start a recording of this same package: so nano_ros is a stand-in here too,
# and these record their positional files exactly as rosidl's does. With no
# files they name nothing, and the record says UNDECLARED.
function(nros_generate_interfaces target)
    cmake_parse_arguments(_ARG "SKIP_INSTALL;NO_FFI_CRATE"
        "ROS_EDITION;LANGUAGE;CODEGEN_CONFIG" "DEPENDENCIES" ${ARGN})
    _nros_record_write("${target}" "${_ARG_UNPARSED_ARGUMENTS}" "${_ARG_DEPENDENCIES}")
endfunction()
function(nano_ros_generate_interfaces name)
    cmake_parse_arguments(_NRG "" "LANGUAGE;ROS_EDITION" "DEPENDENCIES" ${ARGN})
    _nros_record_write("${name}" "${_NRG_UNPARSED_ARGUMENTS}" "${_NRG_DEPENDENCIES}")
endfunction()

# Stand-ins the rosidl call's neighbours use.
function(rosidl_get_typesupport_target out)
    set(${out} "" PARENT_SCOPE)
endfunction()
function(rosidl_target_interfaces)
endfunction()

macro(find_package _nros_fp_name)
    if("${_nros_fp_name}" MATCHES "^(rosidl_.*|nano_ros|NanoRos)$")
        # Stand-in: the recording functions above are the whole package.
        set(${_nros_fp_name}_FOUND TRUE)
    else()
        set(_nros_fp_args ${ARGN})
        list(REMOVE_ITEM _nros_fp_args REQUIRED)
        _find_package(${_nros_fp_name} ${_nros_fp_args} QUIET)
        if(NOT ${_nros_fp_name}_FOUND)
            # Option (c): a dependency that is not installed succeeds here,
            # defining nothing. Inside the recording configure only.
            set(${_nros_fp_name}_FOUND TRUE)
        endif()
        if("${_nros_fp_name}" MATCHES "^ament_cmake")
            _nros_record_define_ament_standins()
        endif()
    endif()
endmacro()
