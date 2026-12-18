# _NrosPortedLibrary.cmake — the one body every ported ROS library's find module
# runs (RFC-0156 D6).
#
# A ported library is a header-only INTERFACE target in
# `packages/api/nros-<pkg>/` whose `CMakeLists.txt` defines `<target>` and the
# alias `<pkg>::<pkg>`. Its headers include generated messages, so the target
# carries those message packages, as upstream's `<pkg>Config.cmake` carries its
# dependencies: a stock package that names only `<pkg>` must build.
include_guard(GLOBAL)

# _nros_ported_library(<dir> <target> [MSGS <msg_pkg>...])
#
#   <dir>     the package directory under `packages/api/` (`nros-tf2`)
#   <target>  the INTERFACE target its CMakeLists defines (`nros-tf2`)
#   MSGS      message packages its headers include, linked once however often
#             the module is found
function(_nros_ported_library dir target)
    cmake_parse_arguments(_pl "" "" "MSGS" ${ARGN})
    if(NOT TARGET ${target})
        # This module lives at <repo>/cmake/find/.
        get_filename_component(_pl_root "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../.." ABSOLUTE)
        set(_pl_dir "${_pl_root}/packages/api/${dir}")
        if(NOT EXISTS "${_pl_dir}/CMakeLists.txt")
            message(FATAL_ERROR
                "nano-ros: ${_pl_dir}/CMakeLists.txt is missing — the find module and the "
                "package it loads move together. Restore the package from the nano-ros source tree.")
        endif()
        add_subdirectory("${_pl_dir}" ${dir} EXCLUDE_FROM_ALL)
    endif()
    get_target_property(_pl_linked ${target} NROS_PORTED_MSGS_LINKED)
    if(_pl_linked)
        return()
    endif()
    foreach(_pl_msg IN LISTS _pl_MSGS)
        if(NOT TARGET ${_pl_msg}__nano_ros_cpp)
            find_package(${_pl_msg} MODULE REQUIRED)
        endif()
        # phase-518 W4 — under validate-only (the RTOS roads) the line above
        # only validated, and the headers include the messages, so they are
        # generated here: every consumer of a ported library is C++.
        if(NOT TARGET ${_pl_msg}__nano_ros_cpp AND COMMAND _nros_require_cpp_msg_package)
            _nros_require_cpp_msg_package(${_pl_msg})
        endif()
        target_link_libraries(${target} INTERFACE ${_pl_msg}__nano_ros_cpp)
    endforeach()
    set_target_properties(${target} PROPERTIES NROS_PORTED_MSGS_LINKED TRUE)
endfunction()
