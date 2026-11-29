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
set(_NROS_MUSL_COMPILE_FLAGS "")
if(NOT DEFINED NROS_LINK_MODE OR NROS_LINK_MODE STREQUAL "static")
    set(_NROS_MUSL_LINK_FLAGS "-static")
elseif(NROS_LINK_MODE STREQUAL "dynamic")
    if(NOT NROS_DYNAMIC_LOADER)
        message(FATAL_ERROR
            "nano-ros: this image links dynamically and names no dynamic loader. "
            "Build it with `nros build`, which reads the board's, or pass "
            "-DNROS_DYNAMIC_LOADER=<the device's loader, e.g. /lib/ld-musl-aarch64.so.1>.")
    endif()
    # RFC-0144 D3 — the device's sysroot, which `nros build` locates
    # (`nros locate sysroot-linux-aarch64-musl --why`) and passes here.
    if(NOT NROS_SYSROOT)
        message(FATAL_ERROR
            "nano-ros: this image links dynamically, against the device's libraries, "
            "and names no sysroot. State it in the bringup's system.toml "
            "(`[sources] sysroot-linux-aarch64-musl = \"<dir>\"`) or set "
            "NROS_SYSROOT_LINUX_AARCH64_MUSL, and build with `nros build`; or pass "
            "-DNROS_SYSROOT=<dir>.")
    endif()
    # find_library / find_path look under it first, so a node's own
    # `find_library(... ss_mpi)` names the device's copy.
    list(APPEND CMAKE_FIND_ROOT_PATH "${NROS_SYSROOT}")
    # Position-independent, as the Rust road's is. A non-PIE executable
    # copy-relocates the C library's data objects (`stdout`, `environ`,
    # `__stack_chk_guard`) into itself, taking each one's address and size
    # from the library it was linked against. zig links against its own stub
    # libc.so, where every data object shares one of two addresses, so the
    # image bound `__environ` and `__stack_chk_guard` to one slot and crashed
    # in getenv before main (measured against musl 1.2.3). A PIE reaches them
    # through the GOT, resolved against the device's libc at load.
    set(_NROS_MUSL_LINK_FLAGS "-pie -Wl,--dynamic-linker=${NROS_DYNAMIC_LOADER}")
    set(_NROS_MUSL_COMPILE_FLAGS "-fPIE")
    if(_NROS_MUSL_ORIGIN MATCHES "^override ")
        # A GCC links dynamically by default and reads its libraries under
        # --sysroot.
        set(CMAKE_SYSROOT "${NROS_SYSROOT}")
    else()
        # zig links musl statically unless told otherwise. It prefixes
        # --sysroot onto every -L, absolute ones included, and searches no
        # library directory of it by default (measured), so the sysroot is
        # the loader's own directories, named whole, and no --sysroot.
        string(PREPEND _NROS_MUSL_LINK_FLAGS
            "-dynamic -L${NROS_SYSROOT}/lib -L${NROS_SYSROOT}/usr/lib ")
        # zig does not search the sysroot's headers either: the one
        # placement, and why it is after zig's own libc headers, is
        # NanoRosSysroot.cmake's.
        include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosSysroot.cmake")
        nros_sysroot_header_flags(_nros_headers "${NROS_SYSROOT}")
        string(APPEND _NROS_MUSL_COMPILE_FLAGS " ${_nros_headers}")
    endif()
else()
    message(FATAL_ERROR
        "nano-ros: NROS_LINK_MODE is `${NROS_LINK_MODE}`: write `static` or `dynamic`.")
endif()
# A normal variable, set on every configure, ahead of the user's own cache
# value. Not CMAKE_EXE_LINKER_FLAGS_INIT: that seeds the cache once, so a build
# tree whose image changed its link mode kept linking the old way (measured).
# Its base is the cache once it exists, else CMAKE_EXE_LINKER_FLAGS_INIT, as
# for the compile flags below.
if(DEFINED CACHE{CMAKE_EXE_LINKER_FLAGS})
    set(_nros_base "$CACHE{CMAKE_EXE_LINKER_FLAGS}")
else()
    set(_nros_base "${CMAKE_EXE_LINKER_FLAGS_INIT}")
endif()
set(CMAKE_EXE_LINKER_FLAGS "${_NROS_MUSL_LINK_FLAGS} ${_nros_base}")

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

# The sysroot's headers, as a normal variable for the same reason as the link
# flags. It shadows the cache, and on a first configure the cache does not
# exist yet: CMake seeds it from CMAKE_<LANG>_FLAGS_INIT only later, at
# enable_language. So the base is the cache once it exists and the _INIT flags
# above before it does, which gives a first configure and a reconfigure the
# same flags (measured: taking both doubled `-fno-sanitize=all` on a
# reconfigure). Without the _INIT flags, a dynamic image compiled without
# `-fno-sanitize=all`, and zig linked its UBSan runtime, whose `statx` musl
# 1.2.3 lacks, so the image did not load on such a device (measured).
if(_NROS_MUSL_COMPILE_FLAGS)
    foreach(_lang C CXX)
        if(DEFINED CACHE{CMAKE_${_lang}_FLAGS})
            set(_nros_base "$CACHE{CMAKE_${_lang}_FLAGS}")
        else()
            set(_nros_base "${CMAKE_${_lang}_FLAGS_INIT}")
        endif()
        set(CMAKE_${_lang}_FLAGS "${_NROS_MUSL_COMPILE_FLAGS} ${_nros_base}")
    endforeach()
endif()
