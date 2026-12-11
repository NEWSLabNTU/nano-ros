# nros_check_declared_platform(<configured platform> <who>)
#
# #6351 -- an image states its board, and the board its platform. The
# package `nros build` configures for that image must configure as that
# platform. When it does not, the build used to go on, as the wrong one: an
# owned entry on a Zephyr image whose CMakeLists never called
# `find_package(Zephyr)` was configured by `west build` as a plain HOST project
# (`/usr/bin/cc`, `NROS_PLATFORM_POSIX`), with no error, and a host binary
# carried a Zephyr image's name.
#
# `nros build` passes the image's platform as `-DNROS_DECLARED_PLATFORM` on
# every road that builds an image (west, and cmake, leaf and workspace); a
# configure nobody started that way (a plain `cmake`, the census probe, which
# builds on the host on purpose) states none and is not checked.
#
# The two are compared by FAMILY, because the spellings differ by design: the
# board descriptor says `threadx-linux`, the configure `threadx_linux`;
# `freertos_armcm3` and `nuttx_armv7a` are variants of their family. The family
# is the part before the first `-` or `_`, after one rename: the descriptor's
# `bare-metal` (and `stm32`, which selects the bare-metal platform) is the
# configure's `baremetal`, so it is renamed first, or its family would be `bare`.

if(COMMAND nros_check_declared_platform)
    return()
endif()

function(_nros_platform_family _platform _out)
    string(TOLOWER "${_platform}" _p)
    if(_p STREQUAL "bare-metal" OR _p STREQUAL "stm32")
        set(_p "baremetal")
    endif()
    string(REGEX REPLACE "[-_].*$" "" _p "${_p}")
    set(${_out} "${_p}" PARENT_SCOPE)
endfunction()

function(nros_check_declared_platform _configured _who)
    if(NOT DEFINED NROS_DECLARED_PLATFORM OR "${NROS_DECLARED_PLATFORM}" STREQUAL "")
        return()
    endif()
    _nros_platform_family("${NROS_DECLARED_PLATFORM}" _want)
    _nros_platform_family("${_configured}" _got)
    if(_want STREQUAL _got)
        return()
    endif()
    if(_want STREQUAL "zephyr")
        message(FATAL_ERROR
            "${_who}: the image's board is a Zephyr board, but this package is not "
            "configured as a Zephyr application: it configured as `${_configured}`. "
            "A package built for a Zephyr image is a Zephyr application, so its "
            "CMakeLists.txt must call `find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})` "
            "before `project()`, and hold a `prj.conf`. Without it, west configures "
            "a host build and the image would be a host program.")
    elseif(_got STREQUAL "zephyr")
        message(FATAL_ERROR
            "${_who}: the image's board is a `${NROS_DECLARED_PLATFORM}` board, but "
            "this package configured inside a Zephyr build (it calls "
            "`find_package(Zephyr)`). Remove that call, or build the package for a "
            "Zephyr image.")
    else()
        message(FATAL_ERROR
            "${_who}: the image's board is a `${NROS_DECLARED_PLATFORM}` board, but "
            "this configure resolved the platform `${_configured}`. The board decides "
            "the platform: remove any `NROS_PLATFORM` the package or its "
            "command line sets, and build with the board's toolchain.")
    endif()
endfunction()
