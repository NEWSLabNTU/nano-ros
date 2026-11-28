# cmake/toolchain/aarch64-linux-musl.cmake
#
# RFC-0144 D1 — the C and C++ cross toolchain of the `linux-aarch64-musl`
# board: an aarch64 Linux system with a musl userland. The provisioned zig by
# default; a GCC the user names (a vendor's musl gcc) through
# NROS_LINUX_MUSL_TOOLCHAIN_PREFIX. No PATH fallback (see
# nros_zig_toolchain_resolve).

set(CMAKE_SYSTEM_NAME       Linux)
set(CMAKE_SYSTEM_PROCESSOR  aarch64)

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCrossToolchain.cmake")
nros_zig_toolchain_resolve(
    TOOL         zig
    OVERRIDE_VAR NROS_LINUX_MUSL_TOOLCHAIN_PREFIX
    OUT_CC       _NROS_MUSL_CC
    OUT_CXX      _NROS_MUSL_CXX
    OUT_AR       _NROS_MUSL_AR
    OUT_ORIGIN   _NROS_MUSL_ORIGIN)
nros_zig_toolchain_report(
    TOOL         zig
    CC           "${_NROS_MUSL_CC}"
    CXX          "${_NROS_MUSL_CXX}"
    ORIGIN       "${_NROS_MUSL_ORIGIN}"
    OVERRIDE_VAR NROS_LINUX_MUSL_TOOLCHAIN_PREFIX)

# The Rust runtime the C and C++ link against, for the same machine.
set(Rust_CARGO_TARGET "aarch64-unknown-linux-musl" CACHE STRING "Rust target triple" FORCE)

# A static image by default (RFC-0144 D2): no dynamic loader, nothing needed on
# the device. The image's `link = "dynamic"` arrives with phase-589 W8.b.
set(CMAKE_EXE_LINKER_FLAGS_INIT "-static")

set(CMAKE_C_COMPILER    "${_NROS_MUSL_CC}")
set(CMAKE_CXX_COMPILER  "${_NROS_MUSL_CXX}")
set(CMAKE_AR            "${_NROS_MUSL_AR}" CACHE FILEPATH "Archiver")

if(NOT _NROS_MUSL_ORIGIN MATCHES "^override ")
    # zig takes the target as clang does. Its spelling is `aarch64-linux-musl`:
    # it refuses Rust's `aarch64-unknown-linux-musl`. zig's default
    # `-fsanitize=undefined` in an unoptimised build needs a runtime the link
    # does not carry.
    set(CMAKE_C_COMPILER_TARGET   aarch64-linux-musl)
    set(CMAKE_CXX_COMPILER_TARGET aarch64-linux-musl)
    set(CMAKE_C_FLAGS_INIT   "-fno-sanitize=all")
    set(CMAKE_CXX_FLAGS_INIT "-fno-sanitize=all")
    # The archiver is `zig ar`, an llvm-ar with no `ranlib` of its own: it
    # writes the symbol index itself (`s`), so no host ranlib, which may not
    # read aarch64 objects, ever touches the archive.
    foreach(_lang C CXX)
        set(CMAKE_${_lang}_ARCHIVE_CREATE "<CMAKE_AR> qcs <TARGET> <LINK_FLAGS> <OBJECTS>")
        set(CMAKE_${_lang}_ARCHIVE_APPEND "<CMAKE_AR> qs <TARGET> <LINK_FLAGS> <OBJECTS>")
        set(CMAKE_${_lang}_ARCHIVE_FINISH "")
    endforeach()
endif()
