# cmake/toolchain/armv7a-nuttx-eabihf.cmake
#
# CMake toolchain file for NuttX on ARM Cortex-A7 (QEMU virt board).
#
# Selects the arm-none-eabi cross-compiler and sets the Rust target triple
# so that Corrosion compiles nros-c / nros-cpp for armv7a-nuttx-eabihf (hard-float).
#
# Usage:
#   cmake -S . -B build \
#         -DCMAKE_TOOLCHAIN_FILE=cmake/toolchain/armv7a-nuttx-eabihf.cmake \
#         -DNROS_RMW=zenoh \
#         -DNROS_PLATFORM=nuttx_armv7a \
#         -DNROS_BUILD_CODEGEN=OFF
#   cmake --build build
#   cmake --install build --prefix /path/to/prefix

set(CMAKE_SYSTEM_NAME       Generic)
set(CMAKE_SYSTEM_PROCESSOR  arm)

# Issue 1117 — WHICH arm-none-eabi-gcc, and from WHERE. The bare names below
# used to resolve on PATH alone, so a host that had never run `nros setup
# --tool arm-none-eabi-gcc` silently built with Ubuntu's 10.3.1 against a
# 13.2.rel1 pin, and said nothing. Shared module: resolution order, the
# provenance line, and the GCC floor.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCrossToolchain.cmake")
nros_cross_toolchain_resolve(
    TOOL         arm-none-eabi-gcc
    PREFIXES     arm-none-eabi
    OVERRIDE_VAR NROS_ARM_NONE_EABI_PREFIX
    OUT_PREFIX   _NROS_ARM_PREFIX
    OUT_ORIGIN   _NROS_ARM_ORIGIN)
nros_cross_toolchain_report(
    TOOL   arm-none-eabi-gcc
    PREFIX "${_NROS_ARM_PREFIX}"
    ORIGIN "${_NROS_ARM_ORIGIN}"
    OVERRIDE_VAR NROS_ARM_NONE_EABI_PREFIX)

set(CMAKE_C_COMPILER    ${_NROS_ARM_PREFIX}-gcc)
set(CMAKE_CXX_COMPILER  ${_NROS_ARM_PREFIX}-g++)
set(CMAKE_ASM_COMPILER  ${_NROS_ARM_PREFIX}-gcc)
set(CMAKE_AR            ${_NROS_ARM_PREFIX}-ar  CACHE FILEPATH "Archiver")
set(CMAKE_RANLIB        ${_NROS_ARM_PREFIX}-ranlib CACHE FILEPATH "Ranlib")

# phase-550 W3b — no CPU flags here. NuttX states them (its export's
# `scripts/Make.defs` ARCHCPUFLAGS), and every object a NuttX image links is
# compiled inside the cargo build, which takes them from the export's
# `nros-cargo.toml` (`nros_nuttx_build_example`). CMake compiles nothing that
# reaches the image (measured: no object outside cargo-target/ in a NuttX
# build dir), so restating `-mcpu`/`-march` here would only be a second copy,
# one a reconfigured kernel would leave behind. Do not add one back: there is
# nothing for it to fix here, and `just check nuttx-cpu-flag-copies` refuses it.
set(CMAKE_C_FLAGS_INIT   "-ffunction-sections -fdata-sections")
# GNU dialect, not strict ISO: newlib and picolibc hide M_PI and other
# non-ISO names under __STRICT_ANSI__, and the cross g++ does not predefine
# _GNU_SOURCE as the Linux one does. A project's own CXX_STANDARD still
# wins: CMake puts its -std after these flags.
# GitHub #7085.
set(CMAKE_CXX_FLAGS_INIT "-ffunction-sections -fdata-sections -fno-exceptions -fno-rtti -std=gnu++14")

# Rust target triple — armv7a-nuttx-eabihf for hard-float ABI.
# This is a Tier 3 target requiring nightly + build-std.
set(Rust_CARGO_TARGET "armv7a-nuttx-eabihf" CACHE STRING "Rust target triple" FORCE)
# Pin the EXACT nightly, not generic "nightly": NuttX uses -Z build-std against a
# patched libc whose version must match this nightly's std libc dep (see
# examples/qemu-armv7a-nuttx/rust-toolchain.toml — the SSOT). A generic "nightly"
# (a) isn't what's installed (the pin is dated) and (b) would break the libc
# match. Keep in lockstep with examples/qemu-armv7a-nuttx/rust-toolchain.toml.
# The channel is the first `nightly-*` row of config/rust-toolchains.txt, the
# same row the CLI builds a nightly board with (`board_rust_channel`); that row
# lists the example's file among its sources while the two pins agree.
# Issue 2312 — read from its one source, never a literal.
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosRustToolchain.cmake")
nros_pinned_nightly(_nros_nightly)
set(Rust_TOOLCHAIN "${_nros_nightly}" CACHE STRING "Rust toolchain" FORCE)

# Don't search host paths for libraries / headers when cross-compiling.
# PROGRAM is NEVER so CMake can still find host tools (cmake, ninja, etc.).
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE NEVER)

# Skip compiler capability tests — the cross-compiler produces bare-metal
# ELFs that cannot be executed on the host.
set(CMAKE_C_COMPILER_WORKS   TRUE CACHE BOOL "Compiler works" FORCE)
set(CMAKE_CXX_COMPILER_WORKS TRUE CACHE BOOL "Compiler works" FORCE)

# phase-578 W8.b: archive headers carry no mtime, uid or gid.
nros_deterministic_archives()
