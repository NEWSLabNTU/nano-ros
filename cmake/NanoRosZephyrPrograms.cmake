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
#
# A build dir is reused across configures, and every entry here is FORCE-
# written into the sysbuild cache, which outlives the run that wrote it. So the
# names written are recorded (`_NROS_SYSBUILD_WRITTEN`), and each configure
# first unsets what the last one wrote: a list that shrank or emptied must not
# leave `<image>_NROS_ZEPHYR_PROGRAM` behind, or the default image would still
# select one program and skip the rest.
#
# #6366 -- a `<image>_<var>` the user set by hand (`-Dprog_large_EXTRA_CONF_FILE=
# extra.conf`) is theirs: the hook neither overwrites it nor unsets it later.
# Each copy the hook writes records its value (`_NROS_SB_VALUE_<name>`), and
# the clean-up removes a name only while the cache still holds that value, so
# a `-D` that replaced one of ours on a later configure survives too. Whatever
# is left in the cache after the clean-up is the user's, and the write skips
# it. `<image>_NROS_ZEPHYR_PROGRAM` and the carrier list are always ours.
function(nros_sysbuild_add_programs _default)
    foreach(_name IN LISTS _NROS_SYSBUILD_WRITTEN)
        if(DEFINED CACHE{_NROS_SB_VALUE_${_name}})
            if("$CACHE{${_name}}" STREQUAL "$CACHE{_NROS_SB_VALUE_${_name}}")
                unset(${_name} CACHE)
            endif()
            unset(_NROS_SB_VALUE_${_name} CACHE)
        else()
            unset(${_name} CACHE)
        endif()
    endforeach()
    if(NOT DEFINED NROS_ZEPHYR_PROGRAMS OR "${NROS_ZEPHYR_PROGRAMS}" STREQUAL "")
        if(DEFINED CACHE{_NROS_SYSBUILD_WRITTEN})
            unset(_NROS_SYSBUILD_WRITTEN CACHE)
        endif()
        return()
    endif()
    list(LENGTH NROS_ZEPHYR_PROGRAMS _n)
    if(_n LESS 2)
        message(FATAL_ERROR
            "nano-ros: a sysbuild build of several programs names fewer than two "
            "(NROS_ZEPHYR_PROGRAMS=`${NROS_ZEPHYR_PROGRAMS}`). One program is built "
            "without sysbuild.")
    endif()
    set(_written "")
    list(GET NROS_ZEPHYR_PROGRAMS 0 _first)
    set(${_default}_NROS_ZEPHYR_PROGRAM "${_first}" CACHE STRING
        "nano-ros: the program this image builds" FORCE)
    list(APPEND _written ${_default}_NROS_ZEPHYR_PROGRAM)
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
        list(APPEND _written ${_prog}_NROS_ZEPHYR_PROGRAM)
        foreach(_var IN LISTS NROS_SYSBUILD_CARRIERS _NROS_SYSBUILD_ZEPHYR_PER_IMAGE)
            if(DEFINED CACHE{${_prog}_${_var}})
                # The user's (the clean-up above removed every copy of ours).
                continue()
            endif()
            if(DEFINED ${_var})
                set(${_prog}_${_var} "${${_var}}" CACHE STRING
                    "nano-ros: ${_var}, handed to the image `${_prog}`" FORCE)
                set(_NROS_SB_VALUE_${_prog}_${_var} "${${_var}}" CACHE INTERNAL
                    "nano-ros: the value the hook wrote to ${_prog}_${_var}")
                list(APPEND _written ${_prog}_${_var})
            endif()
        endforeach()
        # And the list itself, so the child knows which names to import.
        set(${_prog}_NROS_SYSBUILD_CARRIERS "${NROS_SYSBUILD_CARRIERS}" CACHE STRING
            "nano-ros: the carriers handed to the image `${_prog}`" FORCE)
        list(APPEND _written ${_prog}_NROS_SYSBUILD_CARRIERS)
    endforeach()
    set(_NROS_SYSBUILD_WRITTEN "${_written}" CACHE INTERNAL
        "nano-ros: the sysbuild cache entries the last configure wrote")
endfunction()

# In an image, before any nano-ros reader. A no-op outside sysbuild and for a
# sysbuild build nano-ros did not start.
#
# The image's build dir is reused too, and `zephyr_get` also reads the image's
# OWN cache, so a value imported by an earlier configure would answer for a
# carrier this run dropped or passed empty, and an old program would answer
# for a run that names none. So every name the last configure imported
# (`_NROS_SYSBUILD_IMPORTED`) is unset first, and each carrier's cached copy is
# unset before it is looked up.
function(nros_sysbuild_import_carriers)
    if(NOT SYSBUILD OR NOT COMMAND zephyr_get)
        return()
    endif()
    foreach(_name IN LISTS _NROS_SYSBUILD_IMPORTED)
        unset(${_name} CACHE)
    endforeach()
    if(DEFINED CACHE{NROS_ZEPHYR_PROGRAM})
        unset(NROS_ZEPHYR_PROGRAM CACHE)
    endif()
    set(NROS_ZEPHYR_PROGRAM)
    zephyr_get(NROS_ZEPHYR_PROGRAM SYSBUILD LOCAL)
    if(NOT DEFINED NROS_ZEPHYR_PROGRAM OR "${NROS_ZEPHYR_PROGRAM}" STREQUAL "")
        if(DEFINED CACHE{_NROS_SYSBUILD_IMPORTED})
            unset(_NROS_SYSBUILD_IMPORTED CACHE)
        endif()
        return()
    endif()
    set(NROS_ZEPHYR_PROGRAM "${NROS_ZEPHYR_PROGRAM}" CACHE STRING
        "nano-ros: the program this image builds" FORCE)
    set(_imported NROS_ZEPHYR_PROGRAM)
    set(NROS_SYSBUILD_CARRIERS)
    zephyr_get(NROS_SYSBUILD_CARRIERS SYSBUILD LOCAL)
    foreach(_var IN LISTS NROS_SYSBUILD_CARRIERS)
        unset(${_var} CACHE)
        set(${_var})
        zephyr_get(${_var} SYSBUILD LOCAL)
        # A carrier passed empty (`-DNROS_BOARD_HEAP_BUDGET_BYTES=`) reaches no
        # image through `zephyr_get`; a plain west build caches it empty, so
        # it is cached empty here too, and the image reads as a plain one.
        if(NOT DEFINED ${_var})
            set(${_var} "")
        endif()
        set(${_var} "${${_var}}" CACHE STRING "nano-ros: from sysbuild" FORCE)
        list(APPEND _imported ${_var})
    endforeach()
    set(_NROS_SYSBUILD_IMPORTED "${_imported}" CACHE INTERNAL
        "nano-ros: the carriers the last configure imported into this image")
endfunction()
