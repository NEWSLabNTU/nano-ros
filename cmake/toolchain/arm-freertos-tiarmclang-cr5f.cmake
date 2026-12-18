# cmake/toolchain/arm-freertos-tiarmclang-cr5f.cmake
#
# CMake toolchain file for FreeRTOS on ARM Cortex-R5F, hard float, built with
# TI Arm Clang (`tiarmclang`) and linked by TI's `tiarmlnk` (phase-575 W3).
# The TI sibling of arm-freertos-armcr5f.cmake: the same
# `-mcpu=cortex-r5 -mfpu=vfpv3-d16 -mfloat-abi=hard`, so every object agrees on
# AAPCS-VFP, and the Rust half is the same `armv7r-none-eabihf` staticlib, which
# rustc builds. Every C translation unit of the image is built here, nano-ros's
# included: an image links ONE C library, and nano-ros's C must be compiled
# against its headers (TI's libc is not newlib: errno, stdio and assert differ).
#
# TI Arm Clang is licence-gated (`[gated.ti-arm-clang]` in nros-sdk-index.toml):
# nano-ros never fetches it. `TI_ARM_CLANG_ROOT` (-D or the environment) names
# an install, the directory holding `bin/tiarmclang`.
#
# The image's linker command file is the board's (a `.cmd`, not a GNU script);
# the board package passes it as `-Wl,<file>`.

# CMake knows TI Arm Clang as `TIClang` (its `.out` images, its linker's
# options) from 3.29. An older CMake takes it for upstream Clang, and the image
# then links with GNU ld options tiarmlnk refuses (`--gc-sections`), or links
# under a name nothing looks for. Refuse here, naming the cause.
# GitHub #6748.
if(CMAKE_VERSION VERSION_LESS 3.29)
    message(FATAL_ERROR
        "arm-freertos-tiarmclang-cr5f: CMake ${CMAKE_VERSION} does not know TI Arm "
        "Clang (CMake names it TIClang from 3.29) and would build it as upstream "
        "Clang. Use CMake 3.29 or newer for this board.")
endif()
set(CMAKE_SYSTEM_NAME       Generic)
set(CMAKE_SYSTEM_PROCESSOR  cortex-r5f)

if(NOT DEFINED TI_ARM_CLANG_ROOT AND DEFINED ENV{TI_ARM_CLANG_ROOT})
    set(TI_ARM_CLANG_ROOT "$ENV{TI_ARM_CLANG_ROOT}")
endif()
if(NOT DEFINED TI_ARM_CLANG_ROOT OR NOT EXISTS "${TI_ARM_CLANG_ROOT}/bin/tiarmclang")
    message(FATAL_ERROR
        "arm-freertos-tiarmclang-cr5f: TI_ARM_CLANG_ROOT does not name a TI Arm "
        "Clang install (a directory holding bin/tiarmclang). It is licence-gated "
        "and never fetched: install it from TI, then set TI_ARM_CLANG_ROOT in the "
        "environment or pass -DTI_ARM_CLANG_ROOT=<dir>.")
endif()
set(TI_ARM_CLANG_ROOT "${TI_ARM_CLANG_ROOT}" CACHE PATH "TI Arm Clang install root")

# Which compiler, from where, against what the index states (issue 1117).
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCrossToolchain.cmake")
nros_gated_toolchain_report(
    TOOL     ti-arm-clang
    ROOT_VAR TI_ARM_CLANG_ROOT
    COMPILER "${TI_ARM_CLANG_ROOT}/bin/tiarmclang")

set(CMAKE_C_COMPILER    "${TI_ARM_CLANG_ROOT}/bin/tiarmclang")
set(CMAKE_CXX_COMPILER  "${TI_ARM_CLANG_ROOT}/bin/tiarmclang")
set(CMAKE_ASM_COMPILER  "${TI_ARM_CLANG_ROOT}/bin/tiarmclang")
set(CMAKE_AR            "${TI_ARM_CLANG_ROOT}/bin/tiarmar" CACHE FILEPATH "Archiver")

# `__STDC_WANT_LIB_EXT1__`: TI's libc declares strnlen only as C11 Annex K's
# strnlen_s, which zenoh-pico calls by the POSIX name.
set(_cr5f_flags "-mcpu=cortex-r5 -mfpu=vfpv3-d16 -mfloat-abi=hard -ffunction-sections -fdata-sections -fno-common -D__STDC_WANT_LIB_EXT1__=1")
set(CMAKE_C_FLAGS_INIT   "${_cr5f_flags}")
# GNU dialect, not strict ISO: newlib and picolibc hide M_PI and other
# non-ISO names under __STRICT_ANSI__, and the cross g++ does not predefine
# _GNU_SOURCE as the Linux one does. A project's own CXX_STANDARD still
# wins: CMake puts its -std after these flags.
# GitHub #7085.
set(CMAKE_CXX_FLAGS_INIT "${_cr5f_flags} -std=gnu++17")
set(CMAKE_ASM_FLAGS_INIT "${_cr5f_flags}")
# tiarmlnk error 16004-D refuses objects whose Tag_ABI_VFP_args differ. Rust's
# compiler_builtins assembles `__udivsi3` / `__udivmodsi4` with none (0, the
# base variant). That is safe to mix: a function that takes and returns no
# floating-point value passes nothing in VFP registers, so the two variants
# agree on every call it makes. The diagnostic is discretionary, so it is
# downgraded to a warning here, for this toolchain only.
set(CMAKE_EXE_LINKER_FLAGS_INIT "-Wl,--diag_warning=16004")

set(Rust_CARGO_TARGET "armv7r-none-eabihf" CACHE STRING "Rust target triple" FORCE)

# The stack-floor check stays off here until it has run on a TI Arm Clang
# build (issue 2693). The flag that failed every C build is no longer passed:
# `-fcallgraph-info` now goes to GCC only, and tiarmclang accepts
# `-fstack-usage`. What is unproven is the walk itself: whether it reads
# tiarmlnk's link map, which is not a GNU ld or LLD map, and TI's objects.
set(NROS_STACK_FLOOR OFF CACHE STRING "Stack-floor check (not yet run on a TI Arm Clang build; issue 2693)" FORCE)

set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE NEVER)

# Bare metal: a test link would need the board's startup and linker command file.
set(CMAKE_C_COMPILER_WORKS   TRUE CACHE BOOL "Compiler works" FORCE)
set(CMAKE_CXX_COMPILER_WORKS TRUE CACHE BOOL "Compiler works" FORCE)
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
