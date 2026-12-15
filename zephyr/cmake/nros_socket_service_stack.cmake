# nros_socket_service_stack.cmake -- issue 2785.
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Zephyr's socket service thread (`net_socket_service`, CONFIG_NET_SOCKETS_SERVICE,
# which DHCPv4 and other net services select) polls every registered socket
# with `zsock_poll`, and Zephyr puts the whole poll array on the CALLER's
# stack: `struct k_poll_event poll_events[CONFIG_NET_SOCKETS_POLL_MAX]`
# (subsys/net/lib/sockets/sockets.c, `zsock_poll_internal`; ZVFS_POLL_MAX on
# 4.x). That array is 40 bytes per entry on a 64-bit target and 20 on a
# 32-bit one, and it scales with a knob nano-ros images raise for Cyclone
# (issue 1674), while CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE stays where it
# was. No board here guards that stack in hardware, so the overflow is silent.
#
# MEASURED (issue 2785): a Zephyr Cyclone image on fvp_baser_aemv8r with
# NET_SOCKETS_POLL_MAX=256 and a 4096-byte service stack. The thread's saved
# stack pointer sat 12,816 bytes below its stack top, 8.7 KB under the stack's
# base, in .bss: 10,240 bytes of poll array plus 2,576 of everything else (the
# DHCP callback and the log record it prints run synchronously on this
# thread). Its frame records landed on nano-ros's log dispatch guard, which
# then read as held forever, so every nano-ros log record was queued and none
# printed: the image ran, and looked hung. Which variable the overflow hits
# moves with the link, so an image with one interface fewer booted.
#
# So the build refuses a stack that cannot hold the array plus that margin:
# 3,072 bytes of other frames on a 64-bit target (the measurement above,
# rounded up) and 1,024 on a 32-bit one. Not on native_sim
# (CONFIG_ARCH_POSIX): a Zephyr thread there runs on a host pthread's stack.

# The bytes Zephyr's `zsock_poll` puts on its CALLER's stack, the poll array
# alone, or "" when the image has no poll maximum (or runs on native_sim, where
# a Zephyr thread runs on a host pthread's stack). Every thread that polls a
# socket pays it, whatever it polls: the socket service thread, and the SNTP
# re-sync thread, whose `sntp_simple` polls its one socket through the same
# array (issue 6729). Reads the CONFIG_* variables Zephyr set from .config.
function(nros_zsock_poll_array_bytes out)
    set(${out} "" PARENT_SCOPE)
    if(CONFIG_ARCH_POSIX)
        return()
    endif()
    # The array is sized by ZVFS_POLL_MAX on 4.x (`zvfs_poll.c`) and by
    # NET_SOCKETS_POLL_MAX on 3.7 (`sockets.c`). Ask ZVFS first: 4.x still
    # defines NET_SOCKETS_POLL_MAX, deprecated with a default of 0, so asking
    # it first sized a 4.x poll array as empty (issue 2875).
    if(DEFINED CONFIG_ZVFS_POLL_MAX)
        set(_max "${CONFIG_ZVFS_POLL_MAX}")
    elseif(DEFINED CONFIG_NET_SOCKETS_POLL_MAX)
        set(_max "${CONFIG_NET_SOCKETS_POLL_MAX}")
    else()
        return()
    endif()
    if(CONFIG_64BIT)
        set(_entry 40)
    else()
        set(_entry 20)
    endif()
    math(EXPR _bytes "${_max} * ${_entry}")
    set(${out} "${_bytes}" PARENT_SCOPE)
endfunction()

# GitHub #6737 -- the poll array as the C definition NROS_ZSOCK_POLL_ARRAY_BYTES,
# which <rclc/detail/sched_task_memory_zephyr.h> adds to every level stack it
# derives, because a level that parks on its sessions' handles runs
# `zsock_poll` on that stack. Unlike nros_zsock_poll_array_bytes, native_sim is
# a number here, 0 (a host pthread's stack, nothing to add), so "" keeps one
# meaning: the poll maximum is unknown. The caller then defines nothing, and
# the header refuses an image that compiles the handle park in.
function(nros_zsock_poll_array_definition out)
    if(CONFIG_ARCH_POSIX)
        set(${out} 0 PARENT_SCOPE)
        return()
    endif()
    nros_zsock_poll_array_bytes(_bytes)
    set(${out} "${_bytes}" PARENT_SCOPE)
endfunction()

# The poll knob as the image spells it, for a refusal to name.
function(_nros_zsock_poll_knob out)
    if(DEFINED CONFIG_ZVFS_POLL_MAX)
        set(${out} "CONFIG_ZVFS_POLL_MAX=${CONFIG_ZVFS_POLL_MAX}" PARENT_SCOPE)
    else()
        set(${out} "CONFIG_NET_SOCKETS_POLL_MAX=${CONFIG_NET_SOCKETS_POLL_MAX}" PARENT_SCOPE)
    endif()
endfunction()

# The least CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE the image's Kconfig values
# need, in bytes, or "" when the image has no socket service thread (or runs
# on native_sim).
function(nros_socket_service_stack_floor out)
    set(${out} "" PARENT_SCOPE)
    if(NOT CONFIG_NET_SOCKETS_SERVICE OR NOT DEFINED CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE)
        return()
    endif()
    nros_zsock_poll_array_bytes(_array)
    if(_array STREQUAL "")
        return()
    endif()
    if(CONFIG_64BIT)
        set(_margin 3072)
    else()
        set(_margin 1024)
    endif()
    math(EXPR _floor "${_array} + ${_margin}")
    set(${out} "${_floor}" PARENT_SCOPE)
endfunction()

# Refuse the configure when the socket service stack is below its floor.
function(nros_check_socket_service_stack)
    nros_socket_service_stack_floor(_floor)
    if(_floor STREQUAL "")
        return()
    endif()
    if(CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE LESS _floor)
        _nros_zsock_poll_knob(_knob)
        # Issue 2785.
        message(FATAL_ERROR
            "nros: CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE="
            "${CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE} cannot hold the socket service "
            "thread's poll: Zephyr puts one k_poll_event per poll entry on that "
            "thread's stack (${_knob}), and the thread also runs the services' "
            "callbacks. It needs at least ${_floor} bytes. Nothing guards that "
            "stack, so the overflow writes over .bss with no message. Set "
            "CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=${_floor} or more in the image's "
            "conf, or lower the poll maximum.")
    endif()
endfunction()

# Issue 6729 -- the SNTP re-sync thread (zephyr/nros_platform_zephyr_shims.c,
# sized by `clock.sntp_resync_stack_bytes`) runs `sntp_simple`, which polls
# its socket through `zsock_poll`: the same poll array, on THIS thread's stack.
# The knob's default was a measured peak at the poll maximum that image had
# then, so an image that raised the poll maximum outgrew it with no message:
# the safety island's FVP image raised NET_SOCKETS_POLL_MAX to 256 for
# Cyclone, its re-sync thread then needed 13,776 B (thread analyzer at a
# 16 KiB stack, steady over 37 answers), and at the 8 KiB default Zephyr
# killed the thread on its second answer, so re-sync stopped.
#
# So the stack must hold the array plus the rest of the thread's path:
#   64-bit: 13,776 - 256 x 40 = 3,536 B measured on that image (immediate
#           logging and floating-point cbprintf on; qemu_cortex_a53 with
#           neither: 2,196 - 3 x 40 = 2,076 B), plus 10 %, rounded up: 4,096;
#   32-bit: 1,160 - 3 x 20 = 1,100 B on mps2-an385 (DNS lookup included),
#           plus 10 %, rounded up: 1,280.
# The default, 8,192 B, holds a poll maximum up to 102 on a 64-bit target
# and 345 on a 32-bit one; past that the build names the size it needs.
function(nros_sntp_resync_stack_floor out)
    set(${out} "" PARENT_SCOPE)
    if(NOT CONFIG_SNTP OR NOT DEFINED CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES
       OR NOT DEFINED CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS
       OR NOT CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS GREATER 0)
        return()
    endif()
    nros_zsock_poll_array_bytes(_array)
    if(_array STREQUAL "")
        return()
    endif()
    if(CONFIG_64BIT)
        set(_margin 4096)
    else()
        set(_margin 1280)
    endif()
    math(EXPR _floor "${_array} + ${_margin}")
    set(${out} "${_floor}" PARENT_SCOPE)
endfunction()

# Refuse the configure when the SNTP re-sync stack is below its floor.
function(nros_check_sntp_resync_stack)
    nros_sntp_resync_stack_floor(_floor)
    if(_floor STREQUAL "")
        return()
    endif()
    if(CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES LESS _floor)
        _nros_zsock_poll_knob(_knob)
        # Issue 6729.
        message(FATAL_ERROR
            "nros: clock.sntp_resync_stack_bytes="
            "${CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES} cannot hold the SNTP re-sync "
            "thread's poll: Zephyr's SNTP query polls its socket with one k_poll_event "
            "per poll entry on that thread's stack (${_knob}). It needs at least "
            "${_floor} bytes. An overflow kills the thread, and the wall clock then "
            "stops following the server with no further message. Set "
            "[image.<id>.knobs.clock] sntp_resync_stack_bytes = ${_floor} or more, or "
            "lower the poll maximum.")
    endif()
endfunction()
