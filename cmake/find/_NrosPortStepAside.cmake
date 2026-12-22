# _NrosPortStepAside.cmake -- a library nano-ros provides steps aside for the
# workspace's own copy of it.
#
# A workspace may carry its own package for a library nano-ros also provides (L4
# vendors OSQP as a package named `osqp_vendor`). ROS overlay semantics say the
# workspace's copy wins, and nano-ros's find modules must agree.
#
# Where the find name IS the package name (`angles`, `tf2`, `magic_enum`,
# `message_filters`), that already holds: the workspace writes a `Find<pkg>`
# stub for each of its own packages and puts it ahead of nano-ros's modules on
# CMAKE_MODULE_PATH, and the stub refuses a package found before it is
# configured. This helper is for the case the stub cannot see: a find name
# that differs from the package that provides it (`find_package(osqp)`, provided
# by a workspace package `osqp_vendor`). Without it, a `find_package(osqp)` that
# ran before `osqp_vendor` was configured built nano-ros's OSQP and claimed
# `osqp::osqp`; the workspace package then saw the target already defined and
# skipped its own, so every consumer silently got nano-ros's copy.
include_guard(GLOBAL)

# _nros_port_step_aside(<find-name> <out-var> PACKAGES <pkg>...)
#
# Sets <out-var> to the first of <pkg>... that this workspace has as one of its
# own packages, or to "" when it has none (or when this is not a workspace
# build). A package that the workspace has but has not configured yet stops the
# configure, naming the `<depend>` that orders it first. The first answer for a
# find name prints one STATUS line naming the package that wins.
function(_nros_port_step_aside find_name out)
    cmake_parse_arguments(_sa "" "" "PACKAGES" ${ARGN})
    set(${out} "" PARENT_SCOPE)
    if(NOT COMMAND nros_interface_packages)
        return()
    endif()
    nros_interface_packages(_sa_ws workspace)
    foreach(_sa_pkg IN LISTS _sa_PACKAGES)
        if(NOT _sa_pkg IN_LIST _sa_ws)
            continue()
        endif()
        get_property(_sa_configured GLOBAL PROPERTY NROS_WS_PACKAGE_${_sa_pkg} SET)
        if(NOT _sa_configured)
            message(FATAL_ERROR
                "nano-ros: find_package(${find_name}) in ${PROJECT_NAME} ran before this "
                "workspace's own `${_sa_pkg}` package was configured. nano-ros also provides "
                "${find_name}, and taking nano-ros's copy here would leave `${_sa_pkg}` finding "
                "its targets already defined, so every package would get nano-ros's copy instead "
                "of yours. Add <depend>${_sa_pkg}</depend> to ${PROJECT_NAME}'s package.xml so "
                "`${_sa_pkg}` configures first.")
        endif()
        get_property(_sa_said GLOBAL PROPERTY NROS_PORT_STEP_ASIDE_SAID_${find_name} SET)
        if(NOT _sa_said)
            set_property(GLOBAL PROPERTY NROS_PORT_STEP_ASIDE_SAID_${find_name} TRUE)
            message(STATUS
                "nano-ros: find_package(${find_name}) uses this workspace's own `${_sa_pkg}` "
                "package, not nano-ros's copy")
        endif()
        set(${out} "${_sa_pkg}" PARENT_SCOPE)
        return()
    endforeach()
endfunction()
