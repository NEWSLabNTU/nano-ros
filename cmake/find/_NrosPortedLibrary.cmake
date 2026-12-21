# _NrosPortedLibrary.cmake — the one body every ported ROS library's find module
# runs (RFC-0156 D6, RFC-0157 D4).
#
# A ported library is a header-only package of a port repository (`geometry2`,
# `angles`, `cpp_polyfills`): a fork of its upstream repository whose package
# directory holds the port's headers under `<pkg>/include/`. The repository is
# a `[source.<repo>]` row of `nros-sdk-index.toml`, provisioned into the store
# by `nros setup --source <repo>` and located through `nros_locate_source()`.
# While nano-ros still carries the in-tree copy (`packages/api/nros-<pkg>/`),
# a host with no located repository builds from that copy.
#
# For such a library this module defines the INTERFACE target itself — the
# include directory, C++17, the libraries it builds on and the alias
# `<pkg>::<pkg>` — so neither tree's own CMakeLists is loaded: the repository's
# is an ament package (`find_package(ament_cmake)`, `ament_package()`). A
# package nano-ros keeps in-tree with no port repository (Eigen's wrapper,
# `diagnostic_updater`) names no REPO, and its `packages/api/<dir>/CMakeLists.txt`
# is added instead, which defines `<target>` and its alias.
#
# Its headers include generated messages, so the target carries those message
# packages, as upstream's `<pkg>Config.cmake` carries its dependencies: a stock
# package that names only `<pkg>` must build.
include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")

# _nros_ported_library(<dir> <target> [REPO <repo> PACKAGE <pkg> [LINKS <t>...]]
#                      [MSGS <msg_pkg>...])
#
#   <dir>     the package directory under `packages/api/` (`nros-tf2`): the
#             fallback copy of a REPO package, else the package itself
#   <target>  the INTERFACE target (`nros-tf2`)
#   REPO      the port repository's `[source.*]` row (`geometry2`)
#   PACKAGE   the package directory inside it, and the alias namespace (`tf2`)
#   LINKS     targets a REPO package builds on (`tf2::tf2`, `Eigen3::Eigen`);
#             the find module finds them first
#   MSGS      message packages its headers include, linked once however often
#             the module is found
function(_nros_ported_library dir target)
    cmake_parse_arguments(_pl "" "REPO;PACKAGE" "LINKS;MSGS" ${ARGN})
    if((_pl_REPO AND NOT _pl_PACKAGE) OR (_pl_PACKAGE AND NOT _pl_REPO))
        message(FATAL_ERROR "nano-ros: _nros_ported_library(${dir} ${target}) names REPO and PACKAGE together")
    endif()
    # This module lives at <repo>/cmake/find/.
    get_filename_component(_pl_root "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../.." ABSOLUTE)
    if(NOT TARGET ${target} AND NOT _pl_REPO)
        set(_pl_dir "${_pl_root}/packages/api/${dir}")
        if(NOT EXISTS "${_pl_dir}/CMakeLists.txt")
            message(FATAL_ERROR
                "nano-ros: ${_pl_dir}/CMakeLists.txt is missing — the find module and the "
                "package it loads move together. Restore the package from the nano-ros source tree.")
        endif()
        add_subdirectory("${_pl_dir}" ${dir} EXCLUDE_FROM_ALL)
    elseif(NOT TARGET ${target})
        nros_locate_source(_pl_tree ${_pl_REPO})
        set(_pl_intree "${_pl_root}/packages/api/${dir}/include")
        if(DEFINED _pl_tree AND IS_DIRECTORY "${_pl_tree}/${_pl_PACKAGE}/include")
            set(_pl_inc "${_pl_tree}/${_pl_PACKAGE}/include")
            set(_pl_via "the ${_pl_REPO} repository")
        elseif(IS_DIRECTORY "${_pl_intree}")
            set(_pl_inc "${_pl_intree}")
            set(_pl_via "the in-tree copy")
        elseif(DEFINED _pl_tree)
            message(FATAL_ERROR
                "nano-ros: ${_pl_tree} (the ${_pl_REPO} repository) has no `${_pl_PACKAGE}/include` "
                "directory, and there is no in-tree copy at ${_pl_intree}. "
                "Re-provision it: nros setup --source ${_pl_REPO}")
        else()
            message(FATAL_ERROR
                "nano-ros: `${_pl_PACKAGE}` comes from the ${_pl_REPO} port repository, which is "
                "not provisioned, and there is no in-tree copy at ${_pl_intree}. "
                "Provision it: nros setup --source ${_pl_REPO}")
        endif()
        add_library(${target} INTERFACE)
        target_include_directories(${target} INTERFACE "${_pl_inc}")
        target_compile_features(${target} INTERFACE cxx_std_17)
        if(_pl_LINKS)
            target_link_libraries(${target} INTERFACE ${_pl_LINKS})
        endif()
        if(NOT TARGET ${_pl_PACKAGE}::${_pl_PACKAGE})
            add_library(${_pl_PACKAGE}::${_pl_PACKAGE} ALIAS ${target})
        endif()
        message(STATUS "nano-ros: ${_pl_PACKAGE} from ${_pl_via} (${_pl_inc})")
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
