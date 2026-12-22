# Find module for message_filters -- GitHub #7477 (RFC-0159 D1), for ported C++
# packages (Autoware's perception and sensing synchronizers).
#
# Upstream message_filters 4.3.20, the version ROS 2 Humble ships, unchanged and
# never copied into nano-ros: the store tree of `[source.message-filters]`
# (`nros setup --source message-filters`), located through `nros_locate_source`.
# Module mode is searched before config mode, so a host with
# ros-humble-message-filters installed still gets the pinned copy.
#
# message_filters is header-only but for one source file, `src/connection.cpp`,
# which this module compiles into a static, position-independent library (a
# ported package may link it into a shared one). It defines what Humble's
# `message_filtersConfig.cmake` defines: the `message_filters::message_filters`
# target, and `message_filters_INCLUDE_DIRS`, `message_filters_LIBRARIES` and
# `message_filters_TARGETS`. The headers include `<rclcpp/rclcpp.hpp>` and
# rcutils' logging and assertion headers, which the consumer's nano-ros C++
# target already provides; this module adds no second copy of either.
#
# Memory: every message a `Subscriber` delivers is a fresh heap copy, and each
# synchronizer policy keeps those in a `std::deque` per input, behind a
# `std::mutex`, until it pairs or drops them. A synchronizer can never hold more
# than a topic's receive ring delivers between two spins.
#
# HOSTED images only, for now. On an RTOS or bare-metal image this module refuses
# at configure time: how a board image stores the queued messages is not decided
# yet.

include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosLocate.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosPlatformFamily.cmake")

set(message_filters_VERSION "4.3.20")

function(_nros_message_filters_refuse why)
    set(_target "${CMAKE_SYSTEM_NAME}")
    if(DEFINED BOARD)
        string(APPEND _target " board ${BOARD}")
    endif()
    if(DEFINED NROS_PLATFORM AND NOT NROS_PLATFORM STREQUAL "")
        string(APPEND _target " (nano-ros platform ${NROS_PLATFORM})")
    endif()
    if(message_filters_FIND_REQUIRED)
        message(FATAL_ERROR "nano-ros: message_filters is not available for ${_target}: ${why}")
    elseif(NOT message_filters_FIND_QUIETLY)
        message(STATUS "nano-ros: message_filters not available for ${_target}: ${why}")
    endif()
endfunction()

if(NOT TARGET message_filters::message_filters)
    if(DEFINED NROS_PLATFORM AND NOT NROS_PLATFORM STREQUAL "")
        nros_platform_family(_nmf_family "${NROS_PLATFORM}")
    elseif(DEFINED ZEPHYR_BASE)
        set(_nmf_family zephyr)
    elseif(CMAKE_SYSTEM_NAME STREQUAL "Generic")
        set(_nmf_family baremetal)
    else()
        set(_nmf_family "${CMAKE_SYSTEM_NAME}")
    endif()
    if(_nmf_family MATCHES "^(freertos|threadx|nuttx|zephyr|baremetal|px4)$")
        set(message_filters_FOUND FALSE)
        _nros_message_filters_refuse("message_filters is available on hosted (Linux) images only for now. It keeps every queued message in a heap-allocated queue behind a mutex, and how a board image should store those messages has not been decided yet")
        return()
    endif()

    nros_locate_source(_nmf_dir message-filters)
    if(NOT _nmf_dir OR NOT EXISTS "${_nmf_dir}/include/message_filters/synchronizer.h"
       OR NOT EXISTS "${_nmf_dir}/src/connection.cpp")
        set(message_filters_FOUND FALSE)
        _nros_message_filters_refuse("its source is not provisioned. Run: nros setup --source message-filters")
        return()
    endif()
    enable_language(CXX)
    add_library(nros-message-filters STATIC "${_nmf_dir}/src/connection.cpp")
    target_include_directories(nros-message-filters SYSTEM PUBLIC "${_nmf_dir}/include")
    target_compile_features(nros-message-filters PUBLIC cxx_std_17)
    set_target_properties(nros-message-filters PROPERTIES POSITION_INDEPENDENT_CODE ON)
    # Upstream's C++ is not ours to lint: no consumer's -Werror reaches it.
    target_compile_options(nros-message-filters PRIVATE -w)
    add_library(message_filters::message_filters ALIAS nros-message-filters)
endif()

if(message_filters_FIND_VERSION AND message_filters_VERSION VERSION_LESS message_filters_FIND_VERSION)
    set(message_filters_FOUND FALSE)
    set(_nmf_msg "nano-ros: message_filters ${message_filters_VERSION} is older than the ${message_filters_FIND_VERSION} this package asks for")
    if(message_filters_FIND_REQUIRED)
        message(FATAL_ERROR "${_nmf_msg}")
    elseif(NOT message_filters_FIND_QUIETLY)
        message(STATUS "${_nmf_msg}")
    endif()
    return()
endif()
get_target_property(message_filters_INCLUDE_DIRS message_filters::message_filters INTERFACE_INCLUDE_DIRECTORIES)
set(message_filters_LIBRARIES message_filters::message_filters)
set(message_filters_TARGETS message_filters::message_filters)
set(message_filters_FOUND TRUE)
