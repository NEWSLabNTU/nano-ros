# Several programs from one Zephyr owned-entry package, one sysbuild image each
# (#6000, RFC-0071 D20's Zephyr half).
#
# A west build is one Zephyr image with one `main`. An owned entry that builds
# several programs (`nano_ros_add_executable` twice) is therefore built with
# sysbuild: `nros build` passes `--sysbuild`, the program list
# (`-DNROS_ZEPHYR_PROGRAMS=a;b`) and the names of the carriers it passed on
# this run (`-DNROS_SYSBUILD_CARRIERS=...`). Three pieces here:
#
#   * `nros_sysbuild_add_programs()`, from the module's sysbuild hook
#     (`zephyr/sysbuild/CMakeLists.txt`): the default image (the owned package)
#     builds the first program; every other program is its own image of the
#     same source dir. Each image is told its program, and each CHILD is handed
#     its own `<image>_<carrier>` copy of every carrier, because sysbuild gives
#     a child image only the variables prefixed with its name.
#   * `nros_sysbuild_import_carriers()`, early in every image: sysbuild hands an
#     image its variables only through `zephyr_get()` (never as plain CMake
#     variables), so nano-ros's readers, which read plain variables, saw none of
#     them (measured by #5999's prototype: the two images disagreed even on the
#     C or C++ API). Only the names this run passed are imported, so an entry
#     left in the sysbuild cache by an earlier configure is not.
#   * `nros_zephyr_program_selected(<name> <out>)`: whether this image builds
#     the program `<name>`. The other programs of the package are skipped
#     rather than refused (the configure-time "second program" refusal stays
#     for a build without sysbuild).
#
# Without `NROS_ZEPHYR_PROGRAMS` every piece is a strict no-op, so a sysbuild
# build that merely includes the nano-ros module (an application using
# mcuboot, say) is unchanged.

if(COMMAND nros_zephyr_program_selected)
    return()
endif()

# The Zephyr variables an image reads per image (`zephyr_get` with the image's
# prefix), which a child must therefore be handed under its own name too.
set(_NROS_SYSBUILD_ZEPHYR_PER_IMAGE
    APPLICATION_CONFIG_DIR EXTRA_CONF_FILE EXTRA_DTC_OVERLAY_FILE FILE_SUFFIX SNIPPET)

function(nros_zephyr_program_selected _name _out)
    if(DEFINED NROS_ZEPHYR_PROGRAM AND NOT "${NROS_ZEPHYR_PROGRAM}" STREQUAL ""
       AND NOT "${NROS_ZEPHYR_PROGRAM}" STREQUAL "${_name}")
        set(${_out} FALSE PARENT_SCOPE)
    else()
        set(${_out} TRUE PARENT_SCOPE)
    endif()
endfunction()

# In the sysbuild scope. `_default` is the default image's name (sysbuild's
# DEFAULT_IMAGE, the application dir's name).
function(nros_sysbuild_add_programs _default)
    if(NOT DEFINED NROS_ZEPHYR_PROGRAMS OR "${NROS_ZEPHYR_PROGRAMS}" STREQUAL "")
        return()
    endif()
    list(LENGTH NROS_ZEPHYR_PROGRAMS _n)
    if(_n LESS 2)
        message(FATAL_ERROR
            "nano-ros: a sysbuild build of several programs names fewer than two "
            "(NROS_ZEPHYR_PROGRAMS=`${NROS_ZEPHYR_PROGRAMS}`). One program is built "
            "without sysbuild.")
    endif()
    list(GET NROS_ZEPHYR_PROGRAMS 0 _first)
    set(${_default}_NROS_ZEPHYR_PROGRAM "${_first}" CACHE STRING
        "nano-ros: the program this image builds" FORCE)
    list(SUBLIST NROS_ZEPHYR_PROGRAMS 1 -1 _others)
    foreach(_prog IN LISTS _others)
        if(_prog STREQUAL _default)
            message(FATAL_ERROR
                "nano-ros: the program `${_prog}` has the name of the package's "
                "directory, which sysbuild gives the image of the first program "
                "(`${_first}`). Rename the program, or list it first.")
        endif()
        ExternalZephyrProject_Add(APPLICATION ${_prog} SOURCE_DIR "${APP_DIR}")
        set(${_prog}_NROS_ZEPHYR_PROGRAM "${_prog}" CACHE STRING
            "nano-ros: the program this image builds" FORCE)
        foreach(_var IN LISTS NROS_SYSBUILD_CARRIERS _NROS_SYSBUILD_ZEPHYR_PER_IMAGE)
            if(DEFINED ${_var})
                set(${_prog}_${_var} "${${_var}}" CACHE STRING
                    "nano-ros: ${_var}, handed to the image `${_prog}`" FORCE)
            endif()
        endforeach()
        # And the list itself, so the child knows which names to import.
        set(${_prog}_NROS_SYSBUILD_CARRIERS "${NROS_SYSBUILD_CARRIERS}" CACHE STRING
            "nano-ros: the carriers handed to the image `${_prog}`" FORCE)
    endforeach()
endfunction()

# In an image, before any nano-ros reader. A no-op outside sysbuild and for a
# sysbuild build nano-ros did not start.
function(nros_sysbuild_import_carriers)
    if(NOT SYSBUILD OR NOT COMMAND zephyr_get)
        return()
    endif()
    zephyr_get(NROS_ZEPHYR_PROGRAM SYSBUILD LOCAL)
    if(NOT DEFINED NROS_ZEPHYR_PROGRAM OR "${NROS_ZEPHYR_PROGRAM}" STREQUAL "")
        return()
    endif()
    set(NROS_ZEPHYR_PROGRAM "${NROS_ZEPHYR_PROGRAM}" CACHE STRING
        "nano-ros: the program this image builds" FORCE)
    zephyr_get(NROS_SYSBUILD_CARRIERS SYSBUILD LOCAL)
    foreach(_var IN LISTS NROS_SYSBUILD_CARRIERS)
        set(${_var})
        zephyr_get(${_var} SYSBUILD LOCAL)
        # A carrier passed empty (`-DNROS_BOARD_HEAP_BUDGET_BYTES=`) reaches no
        # image through `zephyr_get`; a plain west build caches it empty, so
        # it is cached empty here too, and the image reads as a plain one.
        if(NOT DEFINED ${_var})
            set(${_var} "")
        endif()
        set(${_var} "${${_var}}" CACHE STRING "nano-ros: from sysbuild" FORCE)
    endforeach()
endfunction()
