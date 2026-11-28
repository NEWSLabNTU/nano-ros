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

# RFC-0144 D2 — a static image by default: no dynamic loader, nothing needed on
# the device. An image stating `link = "dynamic"` gets NROS_LINK_MODE and the
# board's loader from the root `nros build` generates, set before project().
# The Rust runtime staticlib is the same either way: its `+crt-static` leaves
# only `-lc` and an unwinder archive on the link line, which a dynamic link
# resolves like any other (measured, zig 0.17.1).
if(NOT DEFINED NROS_LINK_MODE OR NROS_LINK_MODE STREQUAL "static")
    set(_NROS_MUSL_LINK_FLAGS "-static")
elseif(NROS_LINK_MODE STREQUAL "dynamic")
    if(NOT NROS_DYNAMIC_LOADER)
        message(FATAL_ERROR
            "nano-ros: this image links dynamically and names no dynamic loader. "
            "Build it with `nros build`, which reads the board's, or pass "
            "-DNROS_DYNAMIC_LOADER=<the device's loader, e.g. /lib/ld-musl-aarch64.so.1>.")
    endif()
    set(_NROS_MUSL_LINK_FLAGS "-Wl,--dynamic-linker=${NROS_DYNAMIC_LOADER}")
    if(NOT _NROS_MUSL_ORIGIN MATCHES "^override ")
        # zig links musl statically unless told otherwise; a GCC links
        # dynamically by default and takes no such flag.
        string(PREPEND _NROS_MUSL_LINK_FLAGS "-dynamic ")
    endif()
else()
    message(FATAL_ERROR
        "nano-ros: NROS_LINK_MODE is `${NROS_LINK_MODE}`: write `static` or `dynamic`.")
endif()
# A normal variable, set on every configure, ahead of the user's own cache
# value. Not CMAKE_EXE_LINKER_FLAGS_INIT: that seeds the cache once, so a build
# tree whose image changed its link mode kept linking the old way (measured).
set(CMAKE_EXE_LINKER_FLAGS "${_NROS_MUSL_LINK_FLAGS} $CACHE{CMAKE_EXE_LINKER_FLAGS}")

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
