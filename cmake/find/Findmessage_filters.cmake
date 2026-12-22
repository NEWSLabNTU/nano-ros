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
# BOARD images (an RTOS or bare-metal platform) get nano-ros's own headers at
# upstream's include paths (packages/api/nros-cpp/message-filters-board):
# `Subscriber`, `PassThrough`, `Synchronizer`, the `ApproximateTime` and
# `ExactTime` policies and `TimeSynchronizer`, with upstream's pairing rules. A
# callback takes each message as `const M&`. Nothing is allocated per message:
# each synchronizer holds its queued messages in a fixed block inside the
# object, `(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) * (sizeof(M0) + sizeof(M1) +
# ...)` bytes, so hold a synchronizer as a node member or through a setup-time
# make_shared, never as a local variable. The image states:
#
#   NROS_MESSAGE_FILTERS_QUEUE_SIZE      the largest queue_size it gives a
#                                        synchronizer (required; a larger one is
#                                        refused at setup, in the log)
#   NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES a cap on one synchronizer's block, a
#                                        compile error past it (optional)
#
# An input type with an unbounded string or sequence is a compile error: it has
# no size to hold. -DNROS_MESSAGE_FILTERS_BOARD_CONFIGURATION=ON builds the board
# headers on a host, to measure or test them there.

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
    set(_nmf_board OFF)
    if(_nmf_family MATCHES "^(freertos|threadx|nuttx|zephyr|baremetal|px4)$")
        set(_nmf_board ON)
        if(DEFINED NROS_MESSAGE_FILTERS_BOARD_CONFIGURATION AND NOT NROS_MESSAGE_FILTERS_BOARD_CONFIGURATION)
            set(message_filters_FOUND FALSE)
            _nros_message_filters_refuse("NROS_MESSAGE_FILTERS_BOARD_CONFIGURATION is OFF, but an RTOS or bare-metal image has no heap for upstream's queues; it takes the board configuration")
            return()
        endif()
    elseif(NROS_MESSAGE_FILTERS_BOARD_CONFIGURATION)
        set(_nmf_board ON)
    endif()

    if(_nmf_board)
        if(NOT DEFINED NROS_MESSAGE_FILTERS_QUEUE_SIZE OR NOT NROS_MESSAGE_FILTERS_QUEUE_SIZE MATCHES "^[0-9]+$"
           OR NROS_MESSAGE_FILTERS_QUEUE_SIZE LESS 1 OR NROS_MESSAGE_FILTERS_QUEUE_SIZE GREATER 1000)
            set(message_filters_FOUND FALSE)
            _nros_message_filters_refuse("a board image holds each synchronizer's queued messages in a block sized at build time, so it must state NROS_MESSAGE_FILTERS_QUEUE_SIZE: the largest queue_size it gives a synchronizer, 1 to 1000 (Autoware's usual is 10)")
            return()
        endif()
        set(_nmf_defs "NROS_MESSAGE_FILTERS_QUEUE_SIZE=${NROS_MESSAGE_FILTERS_QUEUE_SIZE}")
        if(DEFINED NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES AND NOT NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES STREQUAL "")
            if(NOT NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES MATCHES "^[0-9]+$")
                set(message_filters_FOUND FALSE)
                _nros_message_filters_refuse("NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES is '${NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES}', not a number of bytes")
                return()
            endif()
            list(APPEND _nmf_defs "NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES=${NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES}")
        endif()
        add_library(nros-message-filters INTERFACE)
        target_include_directories(nros-message-filters INTERFACE
            "${CMAKE_CURRENT_LIST_DIR}/../../packages/api/nros-cpp/message-filters-board/include")
        target_compile_definitions(nros-message-filters INTERFACE ${_nmf_defs})
        add_library(message_filters::message_filters ALIAS nros-message-filters)
        if(NOT message_filters_FIND_QUIETLY)
            message(STATUS "nano-ros: message_filters, board configuration: each synchronizer holds "
                "(${NROS_MESSAGE_FILTERS_QUEUE_SIZE} + 1) x the sum of its input types' sizeof, inside "
                "the object; nothing per message comes from the heap")
        endif()
    else()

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
