# Find module for autoware_agnocast_wrapper — part of nano-ros's CMake package.
#
# Autoware registers a component through the wrapper so that one source can
# build for agnocast (shared-memory IPC) or for plain rclcpp:
#
#   autoware_agnocast_wrapper_register_node(${PROJECT_NAME}
#     PLUGIN "<ns>::<Class>" EXECUTABLE "<exe>"
#     AGNOCAST_EXECUTOR <executor> ROS2_EXECUTOR <executor>)
#
# nano-ros has no agnocast, so this is the wrapper with agnocast off: the
# registration is `rclcpp_components_register_node(<target> PLUGIN …
# EXECUTABLE …)`, and both executor arguments are checked the way upstream
# checks them and otherwise ignored, because the executor an image runs is
# decided by its plan, not by the registration (GitHub #6941).

set(autoware_agnocast_wrapper_FOUND TRUE)

# Agnocast was asked for, and nano-ros cannot provide it.
function(_nros_agnocast_refuse_enabled what)
    if(DEFINED ENV{ENABLE_AGNOCAST} AND "$ENV{ENABLE_AGNOCAST}" STREQUAL "1")
        message(FATAL_ERROR
            "${what}: ENABLE_AGNOCAST=1, but nano-ros has no agnocast; "
            "unset it to build the rclcpp variant.")
    endif()
endfunction()

# Upstream defines USE_AGNOCAST_ENABLED on the target when agnocast is on, and
# nothing otherwise.
function(autoware_agnocast_wrapper_setup target)
    _nros_agnocast_refuse_enabled("autoware_agnocast_wrapper_setup(${target})")
endfunction()

function(autoware_agnocast_wrapper_register_node target)
    if(NOT TARGET ${target})
        message(FATAL_ERROR
            "autoware_agnocast_wrapper_register_node: target '${target}' does not exist")
    endif()
    cmake_parse_arguments(_AWR "" "PLUGIN;EXECUTABLE;ROS2_EXECUTOR;AGNOCAST_EXECUTOR" "" ${ARGN})
    if(_AWR_UNPARSED_ARGUMENTS)
        message(FATAL_ERROR
            "autoware_agnocast_wrapper_register_node() called with unused "
            "arguments: ${_AWR_UNPARSED_ARGUMENTS}")
    endif()
    foreach(_arg PLUGIN EXECUTABLE)
        if("${_AWR_${_arg}}" STREQUAL "")
            message(FATAL_ERROR
                "autoware_agnocast_wrapper_register_node macro requires a ${_arg} "
                "argument for target ${target}")
        endif()
    endforeach()
    if(NOT "${_AWR_ROS2_EXECUTOR}" STREQUAL ""
            AND NOT _AWR_ROS2_EXECUTOR MATCHES "^(SingleThreadedExecutor|MultiThreadedExecutor)$")
        message(FATAL_ERROR
            "autoware_agnocast_wrapper_register_node: invalid ROS2_EXECUTOR "
            "'${_AWR_ROS2_EXECUTOR}'. Valid values: SingleThreadedExecutor, "
            "MultiThreadedExecutor")
    endif()
    _nros_agnocast_refuse_enabled("autoware_agnocast_wrapper_register_node(${target})")
    rclcpp_components_register_node(${target}
        PLUGIN "${_AWR_PLUGIN}" EXECUTABLE "${_AWR_EXECUTABLE}")
endfunction()
