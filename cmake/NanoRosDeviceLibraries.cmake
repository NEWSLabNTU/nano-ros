# NanoRosDeviceLibraries.cmake -- a node's device-only vendor libraries
# (RFC-0144, issue 3030). SPDX-License-Identifier: MIT OR Apache-2.0
#
#   nano_ros_device_link_libraries(<target> <lib>... [INCLUDE_DIRS <dir>...])
#
# Links <target> against libraries that exist only in the device's sysroot
# (a SoC vendor's `libvendor_media.so`), by bare name. Use it instead of
# `target_link_libraries` for such a library: the same line serves both
# builds a node goes through.
#
# - The DEVICE build links <lib>... (the cross toolchain already searches the
#   located sysroot), and adds each INCLUDE_DIRS entry after the system
#   headers (`-idirafter`). A relative INCLUDE_DIRS entry is under the
#   sysroot.
# - The host SOURCE-METADATA PROBE never links the device library. It reads
#   the sysroot's headers (`-idirafter`, never ahead of the host's C library)
#   and links a host stub generated from the library's dynamic symbols
#   (`nros ws device-stub`): every function traps, every data object is
#   zeroed. A node whose constructor calls the vendor is then recorded
#   un-probeable, naming the function, and one that does not is probed and
#   reported "probed without its device libraries".
#
# The probe states itself with `NROS_METADATA_PROBE`, and the sysroots its
# workspace's images locate with `NROS_PROBE_SYSROOTS` (both written by the
# probe project). A probe that cannot stub a library (no sysroot located, the
# library in none, an IFUNC or TLS export) records the node un-probeable with
# the reason; the runner reads it with the libraries the probe stubbed
# (`_nros_device_libs_report`).

include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosLinkAppDependency.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSysroot.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCliRows.cmake")  # issue #6364

function(nano_ros_device_link_libraries target)
    cmake_parse_arguments(_A "" "" "INCLUDE_DIRS" ${ARGN})
    set(_libs ${_A_UNPARSED_ARGUMENTS})
    if(NOT TARGET ${target})
        message(FATAL_ERROR
            "nano_ros_device_link_libraries: `${target}` is not a target; call it after "
            "the add_library or add_executable that defines it")
    endif()
    if(NOT _libs)
        message(FATAL_ERROR
            "nano_ros_device_link_libraries(${target}): names no library")
    endif()
    if(NOT NROS_METADATA_PROBE)
        # Both link properties, no signature claimed: <target> is the user's.
        nros_link_public_dependency(${target} ${_libs})
        foreach(_d IN LISTS _A_INCLUDE_DIRS)
            if(NOT IS_ABSOLUTE "${_d}" AND NROS_SYSROOT)
                set(_d "${NROS_SYSROOT}/${_d}")
            endif()
            target_compile_options(${target} PUBLIC "SHELL:-idirafter ${_d}")
        endforeach()
        return()
    endif()
    _nros_device_libs_probe(${target} "${_libs}" "${_A_INCLUDE_DIRS}")
endfunction()

# The probe's road: headers from the sysroot, a stub per library.
function(_nros_device_libs_probe target libs include_dirs)
    set_property(TARGET ${target} APPEND PROPERTY NROS_DEVICE_LIBS ${libs})
    if(NOT NROS_PROBE_SYSROOTS)
        set_property(TARGET ${target} APPEND PROPERTY NROS_DEVICE_UNPROBEABLE
            "it links the device libraries ${libs} and no image of the workspace locates a device sysroot to read them from")
        return()
    endif()
    foreach(_lib IN LISTS libs)
        set(_so "")
        set(_root "")
        foreach(_sysroot IN LISTS NROS_PROBE_SYSROOTS)
            foreach(_dir usr/lib lib)
                if(NOT _so AND EXISTS "${_sysroot}/${_dir}/lib${_lib}.so")
                    set(_so "${_sysroot}/${_dir}/lib${_lib}.so")
                    set(_root "${_sysroot}")
                endif()
            endforeach()
        endforeach()
        if(NOT _so)
            string(REPLACE ";" ", " _where "${NROS_PROBE_SYSROOTS}")
            set_property(TARGET ${target} APPEND PROPERTY NROS_DEVICE_UNPROBEABLE
                "its device library lib${_lib}.so is in none of the located sysroots (${_where})")
            continue()
        endif()
        if(include_dirs)
            foreach(_d IN LISTS include_dirs)
                if(NOT IS_ABSOLUTE "${_d}")
                    set(_d "${_root}/${_d}")
                endif()
                target_compile_options(${target} PUBLIC "SHELL:-idirafter ${_d}")
            endforeach()
        else()
            nros_sysroot_header_flags(_flags "${_root}")
            target_compile_options(${target} PUBLIC "SHELL:${_flags}")
        endif()
        _nros_device_stub(${target} ${_lib} "${_so}")
    endforeach()
endfunction()

# One host stub library per device library, generated once per configure.
function(_nros_device_stub target lib so)
    set(_stub nros_device_stub_${lib})
    string(MAKE_C_IDENTIFIER "${_stub}" _stub)
    if(NOT TARGET ${_stub})
        if(NOT _NANO_ROS_CODEGEN_TOOL)
            message(FATAL_ERROR
                "nano_ros_device_link_libraries: the metadata probe has no nros CLI "
                "(_NANO_ROS_CODEGEN_TOOL) to generate the host stub for lib${lib}.so")
        endif()
        get_property(_langs GLOBAL PROPERTY ENABLED_LANGUAGES)
        if(NOT "C" IN_LIST _langs)
            enable_language(C)
        endif()
        set(_out "${CMAKE_BINARY_DIR}/nros-device-stubs/${lib}")
        execute_process(
            COMMAND "${_NANO_ROS_CODEGEN_TOOL}" ws device-stub "${so}" --out-dir "${_out}"
            RESULT_VARIABLE _rc ERROR_VARIABLE _err OUTPUT_QUIET)
        if(NOT _rc EQUAL 0)
            nros_cli_failure(_why "${_rc}" "${_err}")
            message(FATAL_ERROR
                "nano_ros_device_link_libraries: generating the host stub for ${so} "
                "failed, ${_why}")
        endif()
        set_property(DIRECTORY "${CMAKE_SOURCE_DIR}" APPEND PROPERTY
            CMAKE_CONFIGURE_DEPENDS "${so}")
        # A configure-time emitter: a rebuilt CLI must re-run it (issue 1018).
        if(COMMAND nros_codegen_tool_reconfigure)
            nros_codegen_tool_reconfigure("${_NANO_ROS_CODEGEN_TOOL}")
        endif()
        add_library(${_stub} SHARED "${_out}/stub.c")
        target_link_options(${_stub} PRIVATE "-Wl,--version-script=${_out}/stub.map")
        set_target_properties(${_stub} PROPERTIES
            OUTPUT_NAME "${lib}"
            LIBRARY_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/nros-device-stubs/lib"
            LINK_DEPENDS "${_out}/stub.map")
        file(STRINGS "${_out}/unstubbable.txt" _unstub)
        set_property(TARGET ${_stub} PROPERTY NROS_DEVICE_UNSTUBBABLE "${_unstub}")
    endif()
    get_property(_unstub TARGET ${_stub} PROPERTY NROS_DEVICE_UNSTUBBABLE)
    if(_unstub)
        string(REPLACE ";" ", " _list "${_unstub}")
        set_property(TARGET ${target} APPEND PROPERTY NROS_DEVICE_UNPROBEABLE
            "its device library lib${lib}.so exports ${_list}, which no host stub stands in for")
    endif()
    nros_link_public_dependency(${target} ${_stub})
endfunction()

# Called by the probe project for each probe executable, after every package
# is added: the device libraries the executable reaches through its link
# closure, and why it cannot be probed, if it cannot. One file per probe,
# `<build>/nros-device-libs/<probe>.txt`: `without <lib>` and
# `unprobeable <reason>` lines. No file when it reaches none.
function(_nros_device_libs_report probe)
    set(_seen "")
    set(_queue ${probe})
    set(_libs "")
    set(_why "")
    while(_queue)
        list(POP_FRONT _queue _t)
        if(NOT TARGET "${_t}" OR "${_t}" IN_LIST _seen)
            continue()
        endif()
        list(APPEND _seen "${_t}")
        get_target_property(_real "${_t}" ALIASED_TARGET)
        if(_real)
            list(APPEND _queue "${_real}")
            continue()
        endif()
        get_property(_l TARGET "${_t}" PROPERTY NROS_DEVICE_LIBS)
        get_property(_w TARGET "${_t}" PROPERTY NROS_DEVICE_UNPROBEABLE)
        list(APPEND _libs ${_l})
        list(APPEND _why ${_w})
        get_target_property(_type "${_t}" TYPE)
        set(_deps "")
        if(NOT _type STREQUAL "INTERFACE_LIBRARY")
            get_property(_deps TARGET "${_t}" PROPERTY LINK_LIBRARIES)
        endif()
        get_property(_ideps TARGET "${_t}" PROPERTY INTERFACE_LINK_LIBRARIES)
        foreach(_d IN LISTS _deps _ideps)
            # A generator expression or a plain file names no target here.
            if(NOT _d MATCHES "^\\$<" AND TARGET "${_d}")
                list(APPEND _queue "${_d}")
            endif()
        endforeach()
    endwhile()
    set(_file "${CMAKE_BINARY_DIR}/nros-device-libs/${probe}.txt")
    if(NOT _libs AND NOT _why)
        file(REMOVE "${_file}")
        return()
    endif()
    list(REMOVE_DUPLICATES _libs)
    list(REMOVE_DUPLICATES _why)
    set(_text "")
    foreach(_l IN LISTS _libs)
        string(APPEND _text "without ${_l}\n")
    endforeach()
    foreach(_w IN LISTS _why)
        string(APPEND _text "unprobeable ${_w}\n")
    endforeach()
    file(WRITE "${_file}" "${_text}")
endfunction()
