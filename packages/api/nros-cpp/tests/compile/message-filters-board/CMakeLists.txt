# GitHub #7477 (RFC-0159 D4) -- message_filters on a board image, measured on
# the host: `find_package(message_filters)` in the board configuration
# (-DNROS_MESSAGE_FILTERS_BOARD_CONFIGURATION=ON), so the same nano-ros headers
# an RTOS image gets, against nano-ros's C and C++ libraries. Run by `just check
# message-filters`, which builds the upstream half of the parity check in
# ../message-filters-find and compares the two outputs.
#
# `message_filters_board_parity` wraps malloc/calloc/realloc/free to count heap
# calls while it pairs. The EXCLUDE_FROM_ALL targets must FAIL to compile; the
# lane builds each and reads the error.
cmake_minimum_required(VERSION 3.16)
project(nros_message_filters_board CXX)

find_package(message_filters 4.3 REQUIRED)

set(_src "${CMAKE_CURRENT_LIST_DIR}/../message_filters_parity.cpp")

function(_mf_board_target name)
    add_executable(${name} ${ARGN})
    target_compile_features(${name} PRIVATE cxx_std_17)
    target_include_directories(${name} PRIVATE ${NROS_TEST_INCLUDE_DIRS})
    target_link_libraries(${name} PRIVATE message_filters::message_filters ${NROS_TEST_LIBRARIES})
endfunction()

_mf_board_target(message_filters_board_parity "${_src}")
target_link_options(message_filters_board_parity PRIVATE
    -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc -Wl,--wrap=free)

# An input type with an unbounded string or sequence has no size to hold.
_mf_board_target(message_filters_board_unbounded EXCLUDE_FROM_ALL "${_src}")
target_compile_definitions(message_filters_board_unbounded PRIVATE NROS_MF_TEST_UNBOUNDED=1)
target_link_options(message_filters_board_unbounded PRIVATE
    -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc -Wl,--wrap=free)

# A callback that asks for shared_ptrs: no message is on the heap to share.
_mf_board_target(message_filters_board_shared_ptr_callback EXCLUDE_FROM_ALL "${_src}")
target_compile_definitions(message_filters_board_shared_ptr_callback PRIVATE
    NROS_MF_TEST_SHARED_PTR_CALLBACK=1 NROS_CPP_STD=1)
target_link_options(message_filters_board_shared_ptr_callback PRIVATE
    -Wl,--wrap=malloc -Wl,--wrap=calloc -Wl,--wrap=realloc -Wl,--wrap=free)
