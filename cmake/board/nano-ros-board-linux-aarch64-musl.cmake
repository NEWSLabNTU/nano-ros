# cmake/board/nano-ros-board-linux-aarch64-musl.cmake
#
# The musl Linux cross board on the CMake road (RFC-0144, phase-589 W8). The
# compiler, the Rust target and the static link come from the board's
# toolchain file, `cmake/toolchain/aarch64-linux-musl.cmake`. What is left for
# the board is what differs from the host board's posix platform.

if(DEFINED _NROS_BOARD_LINUX_AARCH64_MUSL_INCLUDED)
    return()
endif()
set(_NROS_BOARD_LINUX_AARCH64_MUSL_INCLUDED TRUE)

if(NOT CMAKE_CROSSCOMPILING)
    # Without the board's toolchain file this configure would build a program
    # for this machine and call it the board's.
    message(FATAL_ERROR
        "nano-ros: board `linux-aarch64-musl` needs its cross toolchain, and this "
        "configure has none. Build with `nros build`, or pass "
        "-DCMAKE_TOOLCHAIN_FILE=<nano-ros>/cmake/toolchain/aarch64-linux-musl.cmake.")
endif()

# zig (or the named GCC) drives the link itself, so the posix platform's
# `-fuse-ld=lld` probe does not apply: it would find the HOST's ld.lld.
set(NROS_NATIVE_USE_LLD OFF)
