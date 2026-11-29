# NanoRosSysroot.cmake — how a C/C++ compile reads a device sysroot's headers
# (RFC-0144 D3). SPDX-License-Identifier: MIT OR Apache-2.0
#
#   nros_sysroot_header_flags(<out_var> <sysroot>)
#       Sets <out_var> to the compile flags that make the headers under
#       <sysroot>/usr/include (a vendor SDK's, such as `ss_mpi.h`) visible to
#       a C or C++ compile: `-idirafter <sysroot>/usr/include`.
#
# Flags only: no check, no side effect. Every compile that reads a device
# sysroot's headers asks this one place, so the placement has one spelling:
# the cross toolchain file for the device build, and the host metadata probe
# for a node that includes a vendor header.
#
# Why `-idirafter`, and never `-isystem` / `-I`: a sysroot's usr/include also
# holds the device's own C library headers. Searched BEFORE the compiler's
# libc headers, they would replace them, and a node would compile against two
# C libraries at once. `-idirafter` is searched after every system directory,
# so a vendor header is found there while the compiler's libc stays the one
# libc. zig searches no sysroot header directory of its own (measured,
# zig 0.17.1: a header under usr/include was not found), so this is how its
# compile reaches one at all.

include_guard(GLOBAL)

function(nros_sysroot_header_flags out_var sysroot)
    if(NOT sysroot)
        message(FATAL_ERROR "nros_sysroot_header_flags: no sysroot given")
    endif()
    set(${out_var} "-idirafter ${sysroot}/usr/include" PARENT_SCOPE)
endfunction()
