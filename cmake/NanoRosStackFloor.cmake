# NanoRosStackFloor.cmake — issue 2400 W2: the cmake road's stack-floor CHECK.
#
# Every build measures the thread stack floor of the image it links
# (`scripts/nros-stack-floor.py`: the image's own frames, from stable
# `-C save-temps` bitcode through the pinned llc for Rust and GCC's
# `-fcallgraph-info=su` `.ci` files (frames by assembler name, so C++ matches
# its mangled symbols; `-fstack-usage` `.su` beside them as the fallback).
# On this road the only stack the image states is the
# FreeRTOS carrier's `.app_stack_bytes`, so the check is
#
#     app_stack_bytes >= floor(OPEN from app_task_entry)
#
# and what the build does with the answer is ruled (issue 2400, 2026-11-10,
# "CHECK by default; auto-raise is opt-in", plus ruling (A)):
#
#   * an image with an [[allowance]] row in config/stack-floors.toml is
#     MEASURED, and a floor above its stack FAILS the build, naming the knob;
#   * an image with no row is UNMEASURED: its floor is printed with a warning
#     and never enforced;
#   * nothing here lowers a stack. Raising one automatically is opt-in and is a
#     separate wave (W2b), because it needs the floor BEFORE the carrier
#     compiles, which is a pre-link edge this POST_BUILD check deliberately
#     does not add.
#
# The image key is the image's stated `stack_floor_image` (the `nros new`
# template it came from), else `<bringup or entry name>@<board>` (issue 2400,
# key (c)). It is decided in ONE place, `_nros_stack_floor_image_key`.
#
# `NROS_STACK_FLOOR=OFF` skips the MEASUREMENT: no save-temps, no .su, no walk,
# no post-link check. It keeps the path map (GitHub #7272, below), so OFF and ON
# ship the same code. It does NOT skip `nros_stack_floor_zephyr_rust_main`, the
# configure-time main-stack floor of an unmeasured Rust Zephyr image (below).
# That check measures nothing (it reads the table's board floor and compares one
# Kconfig value), and what it guards is a halt with no message, so a switch set
# for the walk's cost or an unsupported toolchain must not reopen it. Its escape
# is the image's own measured row, or a larger main stack.

include_guard(GLOBAL)

include("${CMAKE_CURRENT_LIST_DIR}/NanoRosCorrosionEnv.cmake")
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosPlatformFamily.cmake")
# Issue 2869 -- the environment's value is recorded for the build-time check.
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosKnobEnv.cmake")

# ONE off switch, one vocabulary, read the same way on every road: the cargo
# road reads `NROS_STACK_FLOOR` from the environment, and so does this file
# (issue 2803). Before, this road read only the CACHE variable, so
# `NROS_STACK_FLOOR=OFF nros build` still walked a cmake or west image while
# its configure line said the spelling skips it, and the cargo road's `ON` was
# a configure error here.
#
#   on:  ON  CHECK  1  TRUE  YES          off: OFF  0  FALSE  NO   (any case)
#
# An explicit `-DNROS_STACK_FLOOR=` wins. The environment wins otherwise, and
# keeps winning on a reconfigure: the value it last set is remembered, so a
# later change (or unset) of the variable is seen, and a `-D` value never is
# overwritten.
set(NROS_STACK_FLOOR "CHECK" CACHE STRING
    "Stack-floor check on the image's stated stack: ON/CHECK (default) or OFF; also read from the environment. OFF skips the walk, not a Rust Zephyr image's configure-time main-stack floor")
set_property(CACHE NROS_STACK_FLOOR PROPERTY STRINGS ON CHECK OFF)
if("${NROS_STACK_FLOOR}" STREQUAL "${_NROS_STACK_FLOOR_FROM_ENV}"
   OR ("${NROS_STACK_FLOOR}" STREQUAL "CHECK" AND "${_NROS_STACK_FLOOR_FROM_ENV}" STREQUAL ""))
    # the cache holds the default or what the environment set last: the
    # environment decides now
    # (issue 2869: and a later build refuses if it moves, since only a
    # configure reads it).
    nros_configure_env_watch(NROS_STACK_FLOOR)
    if(DEFINED ENV{NROS_STACK_FLOOR} AND NOT "$ENV{NROS_STACK_FLOOR}" STREQUAL "")
        set(NROS_STACK_FLOOR "$ENV{NROS_STACK_FLOOR}" CACHE STRING "" FORCE)
        set(_NROS_STACK_FLOOR_FROM_ENV "$ENV{NROS_STACK_FLOOR}" CACHE INTERNAL "")
    elseif(NOT "${_NROS_STACK_FLOOR_FROM_ENV}" STREQUAL "")
        set(NROS_STACK_FLOOR "CHECK" CACHE STRING "" FORCE)
        set(_NROS_STACK_FLOOR_FROM_ENV "" CACHE INTERNAL "")
    endif()
endif()

set(_NROS_STACK_FLOOR_DIR "${CMAKE_CURRENT_LIST_DIR}" CACHE INTERNAL "")

function(_nros_stack_floor_enabled _out)
    string(TOUPPER "${NROS_STACK_FLOOR}" _mode)
    if(_mode MATCHES "^(OFF|0|FALSE|NO)$")
        set(${_out} FALSE PARENT_SCOPE)
    elseif(_mode MATCHES "^(ON|CHECK|1|TRUE|YES)$")
        set(${_out} TRUE PARENT_SCOPE)
    else()
        # issue 2400 W2b.
        message(FATAL_ERROR "nano-ros: NROS_STACK_FLOOR='${NROS_STACK_FLOOR}' -- expected ON "
            "(or CHECK, 1, TRUE, YES) or OFF (or 0, FALSE, NO). Raising a stack to the floor "
            "is opt-in and not built yet.")
    endif()
endfunction()

# The walk types the image's C call sites from clang IR, which it builds from
# `compile_commands.json` (`--compile-commands`, issue 2516). Zephyr always
# writes that file; a plain cmake project writes it only when asked, and the
# walker skips a missing one, so every C call site of a FreeRTOS, NuttX or
# ThreadX image stayed bound to every function C can hold and the walk did not
# fit the stack the image sets. Asked for here only when nobody stated it:
# `project()` itself creates the cache entry EMPTY (from the environment
# variable of the same name), so a plain `set(... CACHE)` never wins, and an
# empty value is the "unstated" one. A project or `-D` that says ON or OFF keeps
# its choice. A cache value reaches every directory, including the leaf's own
# above `nano_ros`.
_nros_stack_floor_enabled(_nros_sf_on)
if(_nros_sf_on AND "${CMAKE_EXPORT_COMPILE_COMMANDS}" STREQUAL "")
    set(CMAKE_EXPORT_COMPILE_COMMANDS ON CACHE BOOL
        "Write compile_commands.json; the stack-floor walk reads it (NROS_STACK_FLOOR)" FORCE)
endif()
unset(_nros_sf_on)

# The image key (issue 2400, key (c), ruled 2026-11-12): the image's own
# `[image.<id>] stack_floor_image` when it states one -- `nros new` writes the
# template's `<template>/<lang>/<rmw>@<board>` there, so a renamed project keeps
# its row -- else the bringup's name (the entry's, with none) `@<board>`. The
# one place it is decided; the template spelling's one place is the CLI's
# `stack_floor_template_key`.
#
#   _nros_stack_floor_image_key(<out> <entry> <bringup dir> <board> [<stated>])
function(_nros_stack_floor_image_key _out _entry _bringup_dir _board)
    if(ARGC GREATER 4 AND NOT "${ARGV4}" STREQUAL "")
        set(${_out} "${ARGV4}" PARENT_SCOPE)
        return()
    endif()
    if(_bringup_dir)
        get_filename_component(_name "${_bringup_dir}" NAME)
    else()
        set(_name "${_entry}")
    endif()
    set(${_out} "${_name}@${_board}" PARENT_SCOPE)
endfunction()

# Merge `_flag` into the `_var=` entry of a Corrosion env target's environment,
# or add one. Another helper (riscv64's `-Ctarget-feature=+d`) may already have
# set RUSTFLAGS / CFLAGS there, and a second `VAR=` entry would replace the
# first rather than add to it.
function(_nros_stack_floor_merge_env _env_target _var _flag)
    # Corrosion's own name for the property (it differs between versions).
    if(NOT _CORR_PROP_ENV_VARS)
        message(FATAL_ERROR "nros_stack_floor_cargo_env: Corrosion is not loaded")
    endif()
    get_target_property(_envs ${_env_target} ${_CORR_PROP_ENV_VARS})
    if(NOT _envs)
        set(_envs "")
    endif()
    set(_out "")
    set(_done FALSE)
    foreach(_e IN LISTS _envs)
        if(_e MATCHES "^${_var}=(.*)$")
            set(_e "${_var}=${CMAKE_MATCH_1} ${_flag}")
            set(_done TRUE)
        endif()
        list(APPEND _out "${_e}")
    endforeach()
    if(NOT _done)
        list(APPEND _out "${_var}=${_flag}")
    endif()
    set_target_properties(${_env_target} PROPERTIES ${_CORR_PROP_ENV_VARS} "${_out}")
endfunction()

# The frame flags for C and C++ that cc-rs compiles on the cargo road. One
# spelling, the cmake road's rule: `-fcallgraph-info=su` for GCC only.
# TI Arm Clang (and Clang) refuse it and accept `-fstack-usage`, and the walk
# reads its call graph from relocations, so `.ci` files only sharpen a frame's
# name. Passing it to every compiler failed every C build on the cargo road
# under TI Arm Clang (issue 2693).
function(_nros_stack_floor_c_frame_flags _out)
    if(CMAKE_C_COMPILER_ID STREQUAL "GNU")
        set(${_out} "-fstack-usage -fcallgraph-info=su" PARENT_SCOPE)
    else()
        set(${_out} "-fstack-usage" PARENT_SCOPE)
    endif()
endfunction()

# The C flags the cargo road's cc-rs gets: the frame flags plus the path map
# (issue 3027). Kept apart from `_nros_stack_floor_c_frame_flags`, which the
# CLI's cargo road mirrors flag for flag.
function(_nros_stack_floor_cc_flags _out)
    _nros_stack_floor_c_frame_flags(_f)
    _nros_stack_floor_path_map(_rmap _cmap)
    string(STRIP "${_f} ${_cmap}" _f)
    set(${_out} "${_f}" PARENT_SCOPE)
endfunction()

# Issue 3027: the walked image must not depend on where the checkout sits.
# The image embeds the checkout's absolute path in its panic-location and
# `__FILE__` strings, so a checkout at another path lays the image out
# differently. `image_data_pointers` (issue 2658) then matches different
# coincidental data words to function addresses, the bind walk gets a
# different target set, and one tree walked 50,384 to 52,948 B at four paths.
# Rewrite the checkout's prefix in those strings.
#
# In EVERY build the walk could measure, walk on or off (GitHub #7272, user
# ruling 2026-12-20). The remap is not codegen-neutral: shorter path strings
# change the lengths rustc folds into code and the inlining that follows
# (measured on the FreeRTOS island image: 131 of 4,653 runtime functions moved,
# 1,712 B of `.text`, while `-C save-temps` alone moved none). Mapped only under
# the walk, the walked image was not the image `NROS_STACK_FLOOR=OFF` ships, and
# the OFF image's code depended on where its checkout sat. Mapped always, OFF
# and ON ship the same `.text`, and so do two checkouts at different paths.
# What the walk adds on top (`-C save-temps`, `.su`, `--emit-relocs`, no
# compiler cache) moves no code. Rust's debug info then names the checkout
# `/nano-ros`, so each mapped image gets a `<image>.gdbinit` beside it
# (`_nros_stack_floor_gdbinit`).
#
# C gets `-fmacro-prefix-map` and not `-ffile-prefix-map`: only `__FILE__`
# reaches the image's loaded bytes, and the `.su` and DWARF paths the walk
# reads stay as the compiler wrote them. RUSTFLAGS and CFLAGS are
# space-separated, so a checkout path holding a space gets no map. It keeps
# the old behaviour, which is correct, just path-dependent.
#
# GitHub #7713: the maps are not only the checkout's. `nros build` passes the
# image's whole list as `-DNROS_PATH_MAPS=<from>=<to>;...` -- the nano-ros
# tree, the workspace, the store's sources and cargo's registry and git
# checkouts, each as given and as its realpath, most specific LAST because
# rustc and GCC apply the last match -- decided by the CLI's one rule
# (`builder::path_maps`). This file only spells each pair as a flag. A
# configure `nros build` did not run (a raw `cmake` of a leaf) has no list and
# keeps the checkout's map alone, which is this file's own fallback.
#
#   _nros_stack_floor_path_map(<rust flags out> <C flags out>)
function(_nros_stack_floor_path_map _rust_out _c_out)
    _nros_stack_floor_path_pairs(_pairs)
    set(_rust "")
    set(_c "")
    foreach(_p IN LISTS _pairs)
        list(APPEND _rust "--remap-path-prefix=${_p}")
        list(APPEND _c "-fmacro-prefix-map=${_p}")
    endforeach()
    list(JOIN _rust " " _rust)
    list(JOIN _c " " _c)
    set(${_rust_out} "${_rust}" PARENT_SCOPE)
    set(${_c_out} "${_c}" PARENT_SCOPE)
endfunction()

# The `<from>=<to>` pairs of the path map, in order: `NROS_PATH_MAPS` when
# `nros build` passed it, else the checkout (as given and as its realpath) to
# `/nano-ros`. A path holding a space maps nothing (see above).
function(_nros_stack_floor_path_pairs _out)
    if(DEFINED NROS_PATH_MAPS AND NOT "${NROS_PATH_MAPS}" STREQUAL "")
        set(${_out} "${NROS_PATH_MAPS}" PARENT_SCOPE)
        return()
    endif()
    get_filename_component(_abs "${_NROS_STACK_FLOOR_DIR}/.." ABSOLUTE)
    get_filename_component(_real "${_NROS_STACK_FLOOR_DIR}/.." REALPATH)
    set(_pairs "")
    foreach(_p IN LISTS _abs _real)
        # `list(FIND)`, not `IN_LIST`: this file is also read by `cmake -P`
        # scripts, where policy CMP0057 is OLD and `IN_LIST` is not an operator.
        list(FIND _pairs "${_p}=/nano-ros" _seen)
        if(_p MATCHES " " OR NOT _seen EQUAL -1)
            continue()
        endif()
        list(APPEND _pairs "${_p}=/nano-ros")
    endforeach()
    set(${_out} "${_pairs}" PARENT_SCOPE)
endfunction()

# The Rust half of the same flags: `-C save-temps` plus the path map.
function(_nros_stack_floor_rust_flags _out)
    _nros_stack_floor_path_map(_rmap _cmap)
    string(STRIP "-Csave-temps ${_rmap}" _f)
    set(${_out} "${_f}" PARENT_SCOPE)
endfunction()

# The flags a cargo build on a mapped road takes in THIS configure: with the
# walk on, the walk's (`_nros_stack_floor_rust_flags`, `_nros_stack_floor_cc_flags`);
# with it off, the path map alone (GitHub #7272). Either may be empty: a
# checkout path holding a space gets no map.
#
#   _nros_stack_floor_mapped_flags(<rust out> <C out> <walk on out>)
function(_nros_stack_floor_mapped_flags _rust_out _c_out _on_out)
    _nros_stack_floor_enabled(_on)
    if(_on)
        _nros_stack_floor_rust_flags(_r)
        _nros_stack_floor_cc_flags(_c)
    else()
        _nros_stack_floor_path_map(_r _c)
    endif()
    set(${_rust_out} "${_r}" PARENT_SCOPE)
    set(${_c_out} "${_c}" PARENT_SCOPE)
    set(${_on_out} "${_on}" PARENT_SCOPE)
endfunction()

# The debugger half of the path map (GitHub #7272): Rust's debug info names the
# checkout `/nano-ros` (and, GitHub #7713, cargo's registry and the store's
# sources by their stable names), so gdb is told where each really is. Written
# beside the image as `<image>.gdbinit`; load it with
# `gdb -x <image>.gdbinit <image>`. C keeps its real paths in DWARF
# (`-fmacro-prefix-map` rewrites `__FILE__` only), so the substitutions serve
# both. A relative name (the workspace's `.`) needs none: gdb resolves it
# against the compile directory.
#
#   _nros_stack_floor_gdbinit(<output file or genex path>)
function(_nros_stack_floor_gdbinit _file)
    _nros_stack_floor_path_pairs(_pairs)
    set(_lines "")
    set(_names "")
    foreach(_p IN LISTS _pairs)
        string(FIND "${_p}" "=" _eq REVERSE)
        string(SUBSTRING "${_p}" 0 ${_eq} _from)
        math(EXPR _eq "${_eq} + 1")
        string(SUBSTRING "${_p}" ${_eq} -1 _to)
        list(FIND _names "${_to}" _seen)
        if(NOT _to MATCHES "^/" OR NOT _seen EQUAL -1)
            continue()
        endif()
        list(APPEND _names "${_to}")
        string(APPEND _lines "set substitute-path ${_to} ${_from}\n")
    endforeach()
    if(_lines STREQUAL "")
        return()
    endif()
    file(GENERATE OUTPUT "${_file}" CONTENT
"# Generated by nano-ros (cmake/NanoRosStackFloor.cmake). The image's Rust debug
# info names host paths by stable names (a path map that keeps the image
# independent of where it was built). Load: gdb -x <this file> <image>
${_lines}")
endfunction()

# The cargo half: every crate of a Corrosion import keeps its post-opt bitcode
# (`-C save-temps`), and the C that cc-rs compiles inside it writes `.su` files.
# Call it AFTER any other helper that sets RUSTFLAGS / CFLAGS on the same import.
function(nros_stack_floor_cargo_env _target)
    # W2 checks the FreeRTOS carrier only; every other platform's import keeps
    # its plain flags (and its sccache hits) until its own wave wires a check.
    # The path map applies walk on or off (GitHub #7272).
    nros_platform_family(_fam "${NROS_PLATFORM}")
    if(NOT _fam STREQUAL "freertos")
        return()
    endif()
    nros_corrosion_env_target("${_target}" _env_target)
    if(NOT TARGET ${_env_target})
        message(FATAL_ERROR "nros_stack_floor_cargo_env(${_target}): no Corrosion env target "
            "`${_env_target}` -- call it after the crate is imported")
    endif()
    _nros_stack_floor_mapped_flags(_rflags _cflags _on)
    if(NOT _rflags STREQUAL "")
        _nros_stack_floor_merge_env(${_env_target} RUSTFLAGS "${_rflags}")
    endif()
    if(NOT _cflags STREQUAL "")
        _nros_stack_floor_merge_env(${_env_target} CFLAGS "${_cflags}")
        _nros_stack_floor_merge_env(${_env_target} CXXFLAGS "${_cflags}")
    endif()
    if(NOT _on)
        return()
    endif()
    # No compiler cache, as on the Zephyr lanes: a sccache hit restores the
    # rlib and not the save-temps bitcode, and cc-rs adopts a sccache
    # RUSTC_WRAPPER for the C it compiles, whose hit drops the `.su`
    # (issues 2400 and 3058). An empty value disables the wrapper.
    _nros_stack_floor_set_env(${_env_target} RUSTC_WRAPPER "")
endfunction()

# Set `_var=_value` in a Corrosion env target's environment, replacing any
# `_var=` entry already there.
function(_nros_stack_floor_set_env _env_target _var _value)
    get_target_property(_envs ${_env_target} ${_CORR_PROP_ENV_VARS})
    if(NOT _envs)
        set(_envs "")
    endif()
    list(FILTER _envs EXCLUDE REGEX "^${_var}=")
    list(APPEND _envs "${_var}=${_value}")
    set_target_properties(${_env_target} PROPERTIES ${_CORR_PROP_ENV_VARS} "${_envs}")
endfunction()

# The same flags as `cmake -E env` rows, for a cargo command Corrosion does not
# run (the generated message FFI crates, NanoRosGenerateInterfaces.cmake).
# Empty when not FreeRTOS (or a mapped Zephyr image). With the walk off it
# carries the path map alone (GitHub #7272). Such a command sets no RUSTFLAGS
# of its own.
#
# RUSTFLAGS in the environment REPLACES the config files' rustflags. For the
# FreeRTOS triples the only one is the root `[build] rustflags =
# symbol-mangling-version=v0`, which is the toolchain default since 1.99
# (measured: a plain rustc names `_RNv...`), so nothing is lost; a FreeRTOS
# triple that gains a `[target.<t>] rustflags` row needs this revisited.
function(nros_stack_floor_cargo_env_list _out)
    set(${_out} "" PARENT_SCOPE)
    _nros_stack_floor_zephyr_mapped(_zephyr)
    if(_zephyr)
        nros_stack_floor_zephyr_cargo_env(_env)
        set(${_out} "${_env}" PARENT_SCOPE)
        return()
    endif()
    nros_platform_family(_fam "${NROS_PLATFORM}")
    if(NOT _fam STREQUAL "freertos")
        return()
    endif()
    _nros_stack_floor_mapped_flags(_rflags _cflags _on)
    set(_rows "")
    if(NOT _rflags STREQUAL "")
        list(APPEND _rows "RUSTFLAGS=${_rflags}")
    endif()
    if(NOT _cflags STREQUAL "")
        list(APPEND _rows "CFLAGS=${_cflags}" "CXXFLAGS=${_cflags}")
    endif()
    if(_on)
        list(APPEND _rows "RUSTC_WRAPPER=")
    endif()
    set(${_out} "${_rows}" PARENT_SCOPE)
endfunction()

# Every non-imported library the target links, transitively. A library can
# also reach the link through a raw flag, and the RMW backend does:
# `-Wl,--whole-archive,$<TARGET_FILE:x>`, plus issue 0475's
# `LINK_DEPENDS "$<TARGET_FILE:x>"`, the declared edge for it. Neither entry is
# a target name, so the target inside `$<TARGET_FILE:...>` is followed too.
# Without that, the backend and its core library got no `-fstack-usage` and no
# frame, and the walk reached their functions as frameless (issue 2818).
function(_nros_stack_floor_closure _target _out)
    set(_seen "")
    set(_queue "${_target}")
    while(_queue)
        list(POP_FRONT _queue _t)
        if(NOT TARGET "${_t}" OR "${_t}" IN_LIST _seen)
            continue()
        endif()
        get_target_property(_alias "${_t}" ALIASED_TARGET)
        if(_alias)
            set(_t "${_alias}")
        endif()
        list(APPEND _seen "${_t}")
        foreach(_p LINK_LIBRARIES INTERFACE_LINK_LIBRARIES LINK_DEPENDS)
            get_target_property(_libs "${_t}" ${_p})
            if(_libs)
                foreach(_l IN LISTS _libs)
                    if(NOT _l MATCHES "^\\$<" AND TARGET "${_l}")
                        list(APPEND _queue "${_l}")
                    endif()
                    string(REGEX MATCHALL "\\$<TARGET_FILE:[^>]+>" _files "${_l}")
                    foreach(_f IN LISTS _files)
                        string(REGEX REPLACE "^\\$<TARGET_FILE:([^>]+)>$" "\\1" _ft "${_f}")
                        list(APPEND _queue "${_ft}")
                    endforeach()
                endforeach()
            endif()
        endforeach()
    endwhile()
    set(${_out} "${_seen}" PARENT_SCOPE)
endfunction()

# The image half. ROOT is the thread entry the stated stack belongs to, STACK
# its size in bytes, KNOB what the user sets to raise it, with `{bytes}` / `{kb}` for the floor.
#
#   nros_stack_floor_check(<exe> ROOT <fn> STACK <bytes> KNOB <text>
#                          BOARD <board> TARGET <triple> RMW <rmw>
#                          PROFILE <cargo profile> [BRINGUP <dir>])
# The walker, the table and python3, or a STATUS line saying which is missing.
function(_nros_stack_floor_tools _what _ok)
    set(${_ok} FALSE PARENT_SCOPE)
    if(NOT CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
        message(STATUS "nano-ros: stack floor for ${_what} not checked -- "
            "${CMAKE_C_COMPILER_ID} has no -fstack-usage")
        return()
    endif()
    set(_script "${_NROS_STACK_FLOOR_DIR}/../scripts/nros-stack-floor.py")
    # The build reads the table's JSON twin: stdlib `json` loads it on every
    # Python the build supports, where `tomllib` needs 3.11. The TOML is what
    # people edit; `--validate-table` refuses a twin that no longer matches it.
    set(_table "${_NROS_STACK_FLOOR_DIR}/../config/stack-floors.json")
    if(NOT EXISTS "${_script}" OR NOT EXISTS "${_table}")
        message(STATUS "nano-ros: stack floor for ${_what} not checked -- this nano-ros "
            "has no scripts/nros-stack-floor.py or config/stack-floors.json")
        return()
    endif()
    find_package(Python3 COMPONENTS Interpreter QUIET)
    if(NOT Python3_Interpreter_FOUND)
        message(STATUS "nano-ros: stack floor for ${_what} not checked -- no python3")
        return()
    endif()
    set(${_ok} TRUE PARENT_SCOPE)
endfunction()

# No compile of a walked image goes through a compiler cache. A sccache hit
# restores the object and NOT the `.su` / `.ci` files `-fstack-usage` and
# `-fcallgraph-info` write beside it (measured, sccache 0.17.0: a miss writes
# `t.o` and `t.su`, a hit writes `t.o` only), so every file served from the
# cache reaches the walk with no frame, and WHICH files those are depends on
# what the cache holds: two builds of one commit disagree (issue 3058, the C
# twin of issue 2400's `RUSTC_WRAPPER=`). The launcher can come from
# `-DCMAKE_C_COMPILER_LAUNCHER` (the Zephyr fixture leaves), from a variable a
# subdirectory sets for its own targets (CycloneDDS's
# ProvideCycloneDDS.cmake), or from `RULE_LAUNCH_COMPILE` (Zephyr's ccache), so
# all three are cleared on every target of the configure, once it has run and
# every target exists. Called only where the walk applies to an image.
function(_nros_stack_floor_uncached_compiles)
    get_property(_once GLOBAL PROPERTY NROS_STACK_FLOOR_UNCACHED)
    if(_once)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_STACK_FLOOR_UNCACHED TRUE)
    set(_cleared "")
    get_property(_global GLOBAL PROPERTY RULE_LAUNCH_COMPILE)
    if(NOT "${_global}" STREQUAL "")
        set_property(GLOBAL PROPERTY RULE_LAUNCH_COMPILE "")
        list(APPEND _cleared "${_global}")
    endif()
    set(_dirs "${CMAKE_SOURCE_DIR}")
    while(_dirs)
        list(POP_FRONT _dirs _d)
        get_property(_sub DIRECTORY "${_d}" PROPERTY SUBDIRECTORIES)
        list(APPEND _dirs ${_sub})
        get_property(_rule DIRECTORY "${_d}" PROPERTY RULE_LAUNCH_COMPILE)
        if(NOT "${_rule}" STREQUAL "")
            set_property(DIRECTORY "${_d}" PROPERTY RULE_LAUNCH_COMPILE "")
            list(APPEND _cleared "${_rule}")
        endif()
        get_property(_targets DIRECTORY "${_d}" PROPERTY BUILDSYSTEM_TARGETS)
        foreach(_t IN LISTS _targets)
            get_target_property(_type "${_t}" TYPE)
            if(_type STREQUAL "INTERFACE_LIBRARY" OR _type STREQUAL "UTILITY")
                continue()
            endif()
            foreach(_p C_COMPILER_LAUNCHER CXX_COMPILER_LAUNCHER RULE_LAUNCH_COMPILE)
                get_target_property(_l "${_t}" ${_p})
                if(_l)
                    set_property(TARGET "${_t}" PROPERTY ${_p} "")
                    list(APPEND _cleared "${_l}")
                endif()
            endforeach()
        endforeach()
    endwhile()
    if(_cleared)
        list(REMOVE_DUPLICATES _cleared)
        list(JOIN _cleared " | " _what)
        message(STATUS "nano-ros: stack floor: this image's C/C++ compiles bypass the "
            "compiler cache (${_what}): a cache hit restores the object but not the "
            "-fstack-usage frames the walk reads")
    endif()
endfunction()

# `-fstack-usage` on every target an image links, applied once the whole
# configure has run. The images travel by GLOBAL property and the deferred
# call takes no arguments: `cmake_language(DEFER … CALL fn "${_x}")` expands
# its arguments when it runs, in a scope where a function-local `_x` is gone.
function(_nros_stack_floor_schedule_closure _exe)
    set_property(GLOBAL APPEND PROPERTY NROS_STACK_FLOOR_IMAGES "${_exe}")
    _nros_stack_floor_schedule_path_map(${_exe})
endfunction()

# The path-map half alone (GitHub #7272): every C/C++ target an image links
# rewrites the checkout in `__FILE__`, walk on or off, and the image gets its
# `.gdbinit`. A walked image is scheduled here too, by the function above.
function(_nros_stack_floor_schedule_path_map _exe)
    set_property(GLOBAL APPEND PROPERTY NROS_STACK_FLOOR_MAPPED_IMAGES "${_exe}")
    get_property(_scheduled GLOBAL PROPERTY NROS_STACK_FLOOR_CLOSURE_SCHEDULED)
    if(_scheduled)
        return()
    endif()
    set_property(GLOBAL PROPERTY NROS_STACK_FLOOR_CLOSURE_SCHEDULED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL _nros_stack_floor_apply_closures)
endfunction()

function(_nros_stack_floor_apply_closures)
    _nros_stack_floor_path_map(_rmap _cmap)
    separate_arguments(_cmap UNIX_COMMAND "${_cmap}")
    get_property(_mapped GLOBAL PROPERTY NROS_STACK_FLOOR_MAPPED_IMAGES)
    list(REMOVE_DUPLICATES _mapped)
    set(_done "")
    foreach(_exe IN LISTS _mapped)
        _nros_stack_floor_gdbinit(
            "$<TARGET_FILE_DIR:${_exe}>/$<TARGET_FILE_BASE_NAME:${_exe}>.gdbinit")
        _nros_stack_floor_closure(${_exe} _closure)
        foreach(_t IN LISTS _closure)
            if("${_t}" IN_LIST _done)
                continue()
            endif()
            list(APPEND _done "${_t}")
            get_target_property(_imp "${_t}" IMPORTED)
            get_target_property(_type "${_t}" TYPE)
            if(NOT _imp AND _type MATCHES "^(EXECUTABLE|STATIC_LIBRARY|OBJECT_LIBRARY|SHARED_LIBRARY|MODULE_LIBRARY)$")
                foreach(_m IN LISTS _cmap)
                    target_compile_options("${_t}" PRIVATE "$<$<COMPILE_LANGUAGE:C,CXX>:${_m}>")
                endforeach()
            endif()
        endforeach()
    endforeach()
    get_property(_images GLOBAL PROPERTY NROS_STACK_FLOOR_IMAGES)
    if("${_images}" STREQUAL "")
        return()
    endif()
    set(_done "")
    foreach(_exe IN LISTS _images)
        # Issue 3027: keep the link's relocations in the image, so the walk
        # counts a function as address-taken only where the linker wrote its
        # address. The walk refuses an image without them. Not loaded: the
        # bytes on the target are unchanged.
        target_link_options("${_exe}" PRIVATE "LINKER:--emit-relocs")
        _nros_stack_floor_closure(${_exe} _closure)
        foreach(_t IN LISTS _closure)
            if("${_t}" IN_LIST _done)
                continue()
            endif()
            list(APPEND _done "${_t}")
            get_target_property(_imp "${_t}" IMPORTED)
            get_target_property(_type "${_t}" TYPE)
            if(NOT _imp AND _type MATCHES "^(EXECUTABLE|STATIC_LIBRARY|OBJECT_LIBRARY|SHARED_LIBRARY|MODULE_LIBRARY)$")
                target_compile_options("${_t}" PRIVATE
                    "$<$<COMPILE_LANGUAGE:C,CXX>:-fstack-usage>"
                    "$<$<AND:$<COMPILE_LANGUAGE:C,CXX>,$<C_COMPILER_ID:GNU>>:-fcallgraph-info=su>")
            endif()
        endforeach()
    endforeach()
    _nros_stack_floor_uncached_compiles()
    _nros_stack_floor_decide_program_keys()
endfunction()

# phase-583 W4 (RFC-0071 D20) -- an owned entry's carriers, one per program
# (`nros_stack_floor_check(... ENTRY <pkg> PROGRAM <exe>)`), keep the entry's
# key `<pkg>@<board>` and the build dir's one report while the entry checks one
# program. With several, each program is `<pkg>/<exe>@<board>` and reports to
# `nros/stack-floor/<exe>/report.json`: the rule `report_path` in
# scripts/nros-stack-floor.py (and the CLI's `stack_floor_report_path`) spells,
# so every reader finds it. "Several" is known only here, at the end of the top
# directory, and a POST_BUILD cannot be attached from here to a target in a
# subdirectory (measured, CMake 3.22), so the check's command reads its key and
# report through `$<TARGET_PROPERTY:...>`, which evaluates after this runs.
function(_nros_stack_floor_decide_program_keys)
    get_property(_programs GLOBAL PROPERTY NROS_STACK_FLOOR_PROGRAM_IMAGES)
    set(_entries "")
    foreach(_t IN LISTS _programs)
        get_target_property(_e ${_t} NROS_STACK_FLOOR_ENTRY)
        list(APPEND _entries "${_e}")
        list(APPEND _of_${_e} "${_t}")
    endforeach()
    list(REMOVE_DUPLICATES _entries)
    foreach(_e IN LISTS _entries)
        list(LENGTH _of_${_e} _n)
        if(_n LESS 2)
            continue()
        endif()
        set(_names "")
        foreach(_t IN LISTS _of_${_e})
            get_target_property(_x ${_t} NROS_STACK_FLOOR_PROGRAM)
            list(APPEND _names "${_x}")
        endforeach()
        list(JOIN _names ", " _names)
        foreach(_t IN LISTS _of_${_e})
            get_target_property(_stated ${_t} NROS_STACK_FLOOR_STATED)
            if(NOT "${_stated}" STREQUAL "")
                message(FATAL_ERROR
                    "nano-ros: `${_e}` builds several programs (${_names}), so one "
                    "`stack_floor_image = \"${_stated}\"` cannot name all of their stack "
                    "floors. Remove `stack_floor_image` from the image in `system.toml`: "
                    "each program is then checked as `${_e}/<program>@<board>`.")
            endif()
            get_target_property(_x ${_t} NROS_STACK_FLOOR_PROGRAM)
            get_target_property(_board ${_t} NROS_STACK_FLOOR_BOARD)
            set(_dir "${CMAKE_BINARY_DIR}/nros/stack-floor/${_x}")
            file(MAKE_DIRECTORY "${_dir}")
            set_target_properties(${_t} PROPERTIES
                NROS_STACK_FLOOR_KEY "${_e}/${_x}@${_board}"
                NROS_STACK_FLOOR_REPORT "${_dir}/report.json")
            message(STATUS "nano-ros: stack floor of ${_t} checked at build as "
                "${_e}/${_x}@${_board} (one of ${_e}'s programs: ${_names})")
        endforeach()
    endforeach()
endfunction()

# The walker's command line, shared by every road that CHECKs.
#
#   _nros_stack_floor_command(<out> KEY <image key> ROOT <fn> STACK <bytes>
#       KNOB <text> TARGET <triple> RMW <rmw> MAP <link map> DIR <work dir>
#       LINK_DIRS <dir>... BITCODE <glob>... [SHAPE <KNOB=count>...] [ELF <image>]
#       [CC_FRAGMENTS <cargo target dir or glob>...])
#
# ELF is the linked image, whose `.debug_frame` gives a frame to a function no
# input states one for (a prebuilt toolchain library: libgcc, compiler_builtins
# shipped without bitcode). The cargo road passes it too (`--cfi-elf`).
function(_nros_stack_floor_command _out)
    cmake_parse_arguments(_C "" "KEY;ROOT;STACK;KNOB;TARGET;RMW;MAP;DIR;ELF;REPORT;TASK_ROOT;SCHED_TASKS" "LINK_DIRS;BITCODE;SHAPE;CC_FRAGMENTS" ${ARGN})
    # The rustup llvm-tools ship no llvm-cxxfilt, so name the cross
    # toolchain's own demangler (`arm-none-eabi-g++` -> `arm-none-eabi-c++filt`)
    # when it sits beside the compiler; the walker falls back to the host's.
    set(_cxxfilt_arg "")
    if(CMAKE_CXX_COMPILER MATCHES "g\\+\\+(\\.exe)?$")
        string(REGEX REPLACE "g\\+\\+((\\.exe)?)$" "c++filt\\1" _cxxfilt "${CMAKE_CXX_COMPILER}")
        if(EXISTS "${_cxxfilt}")
            set(_cxxfilt_arg --cxxfilt "${_cxxfilt}")
        endif()
    endif()
    set(_cmd "${Python3_EXECUTABLE}" "${_NROS_STACK_FLOOR_DIR}/../scripts/nros-stack-floor.py"
        --table "${_NROS_STACK_FLOOR_DIR}/../config/stack-floors.json"
        --rmw "${_C_RMW}" --target "${_C_TARGET}" --image "${_C_KEY}"
        --role "OPEN=${_C_ROOT}"
        --check-stack "OPEN=${_C_STACK}" --stack-knob "${_C_KNOB}"
        --link-map "${_C_MAP}")
    if(_C_ELF)
        list(APPEND _cmd --cfi-elf "${_C_ELF}")
    endif()
    # Issue 2784 -- one role per sched task of the entry's priority plan, rooted
    # at the board's task trampoline; each task's stack is the static the entry
    # reserves for it, read off the linked image.
    if(_C_SCHED_TASKS AND _C_TASK_ROOT)
        list(APPEND _cmd --sched-tasks "${_C_SCHED_TASKS}" --task-root "${_C_TASK_ROOT}")
    endif()
    foreach(_d IN LISTS _C_LINK_DIRS)
        list(APPEND _cmd --link-dir "${_d}")
    endforeach()
    # The project's own name (the workspace directory `nros build` names):
    # masked out of the walk's callee order, so a project's name never moves
    # its walk (the walk is a heuristic on a cyclic graph, issue 2550, and the
    # order picks which cycle it cuts).
    if(DEFINED NROS_WORKSPACE_ROOT AND NOT NROS_WORKSPACE_ROOT STREQUAL "")
        get_filename_component(_nros_ws_name "${NROS_WORKSPACE_ROOT}" NAME)
        list(APPEND _cmd --name-token "${_nros_ws_name}")
    endif()
    list(APPEND _cmd --su "${CMAKE_BINARY_DIR}")
    # The image's C as clang IR, for C call-site types (issue 2516). Zephyr
    # always exports it; a road that does not keeps every C site bound to
    # every function C can hold (the walker skips a missing file).
    list(APPEND _cmd --compile-commands "${CMAKE_BINARY_DIR}/compile_commands.json")
    # Issue 2658 -- the C the image's cargo build scripts compiled (zenoh-pico,
    # the board and platform C) has no command in the file above; each
    # compile writes its own, and the walker takes an entry only for the
    # object bytes this link used.
    foreach(_f IN LISTS _C_CC_FRAGMENTS)
        list(APPEND _cmd --cc-fragments "${_f}")
    endforeach()
    foreach(_b IN LISTS _C_BITCODE)
        list(APPEND _cmd --bitcode-dir "${_b}")
    endforeach()
    foreach(_s IN LISTS _C_SHAPE)
        list(APPEND _cmd --shape "${_s}")
    endforeach()
    # report.json: what this build measured, for the twin lane
    # (scripts/stack-floor-twin.py), which compares a twin's peak with it.
    if(NOT _C_REPORT)
        set(_C_REPORT "${_C_DIR}/report.json")
    endif()
    list(APPEND _cmd --sysroot --llc-cache "${_C_DIR}/llc" --report "${_C_REPORT}"
        ${_cxxfilt_arg})
    set(${_out} "${_cmd}" PARENT_SCOPE)
endfunction()

# The image half. ROOT is the thread entry the stated stack belongs to, STACK
# its size in bytes, KNOB what the user sets to raise it, with `{bytes}` / `{kb}` for the floor.
#
#   nros_stack_floor_check(<exe> ROOT <fn> STACK <bytes> KNOB <text>
#                          BOARD <board> TARGET <triple> RMW <rmw>
#                          PROFILE <cargo profile> [BRINGUP <dir>]
#                          [ENTRY <package> PROGRAM <exe name>]
#                          [TASK_ROOT <fn>[,<fn>...] SCHED_TASKS <plan json>])
#
# TASK_ROOT/SCHED_TASKS (issue 2784): the board's sched-task trampoline
# (`?fn` for one an image may not link) and the entry's
# `nros_priority_plan.json`; each sched task is then its own role.
#
# ENTRY/PROGRAM name an owned entry's carrier (phase-583 W4): the key is the
# entry's, or the program's once the entry checks several
# (`_nros_stack_floor_decide_program_keys`).
function(nros_stack_floor_check _exe)
    cmake_parse_arguments(_SF "" "ROOT;STACK;KNOB;BOARD;TARGET;RMW;PROFILE;BRINGUP;ENTRY;PROGRAM;TASK_ROOT;SCHED_TASKS" "" ${ARGN})
    # The path map first: walk on or off, tools or not (GitHub #7272).
    _nros_stack_floor_schedule_path_map(${_exe})
    _nros_stack_floor_enabled(_on)
    if(NOT _on)
        return()
    endif()
    foreach(_req ROOT STACK KNOB BOARD TARGET RMW PROFILE)
        if("${_SF_${_req}}" STREQUAL "")
            message(FATAL_ERROR "nros_stack_floor_check(${_exe}): ${_req} is required")
        endif()
    endforeach()
    _nros_stack_floor_tools(${_exe} _ok)
    if(NOT _ok)
        return()
    endif()

    # C frames: every C/C++ TU this image links writes its `.su`. The closure
    # is walked at the END of the configure, not here: this runs when the
    # image is created, and a project links its own libraries after that
    # (`add_executable(app …)` then `target_link_libraries(app my_component)`),
    # so a closure taken now missed them -- their TUs wrote no `.su` and the
    # walk refused over frameless functions of the image's own code.
    _nros_stack_floor_schedule_closure(${_exe})

    # The link's own record of what it loaded, whatever the generator.
    set(_dir "${CMAKE_BINARY_DIR}/nros/stack-floor")
    set(_map "${_dir}/${_exe}.map")
    file(MAKE_DIRECTORY "${_dir}")
    target_link_options(${_exe} PRIVATE "-Wl,-Map=${_map}")

    # The stated key (`[image.<id>] stack_floor_image`) and the opt-in to a
    # raise reach this configure from `nros build` as -D values it passes on
    # every configure, empty included, so neither outlives an edit to
    # system.toml (issue 2461; issue 2400 W2b).
    set(_name "${_exe}")
    if(_SF_ENTRY)
        set(_name "${_SF_ENTRY}")
    endif()
    _nros_stack_floor_image_key(_key "${_name}" "${_SF_BRINGUP}" "${_SF_BOARD}"
        "${NROS_IMAGE_STACK_FLOOR_IMAGE}")
    # The key and report as target properties, read by the command through
    # generator expressions: a program of an entry that checks several gets its
    # own at the end of the configure.
    set_target_properties(${_exe} PROPERTIES
        NROS_STACK_FLOOR_KEY "${_key}"
        NROS_STACK_FLOOR_REPORT "${_dir}/report.json")
    if(_SF_ENTRY)
        if("${_SF_PROGRAM}" STREQUAL "")
            message(FATAL_ERROR "nros_stack_floor_check(${_exe}): ENTRY needs PROGRAM")
        endif()
        set_target_properties(${_exe} PROPERTIES
            NROS_STACK_FLOOR_ENTRY "${_SF_ENTRY}"
            NROS_STACK_FLOOR_PROGRAM "${_SF_PROGRAM}"
            NROS_STACK_FLOOR_BOARD "${_SF_BOARD}"
            NROS_STACK_FLOOR_STATED "${NROS_IMAGE_STACK_FLOOR_IMAGE}")
        set_property(GLOBAL APPEND PROPERTY NROS_STACK_FLOOR_PROGRAM_IMAGES "${_exe}")
    endif()
    get_target_property(_bindir ${_exe} BINARY_DIR)
    _nros_stack_floor_command(_cmd KEY "$<TARGET_PROPERTY:${_exe},NROS_STACK_FLOOR_KEY>"
        REPORT "$<TARGET_PROPERTY:${_exe},NROS_STACK_FLOOR_REPORT>"
        ROOT "${_SF_ROOT}" STACK "${_SF_STACK}"
        KNOB "${_SF_KNOB}" TARGET "${_SF_TARGET}" RMW "${_SF_RMW}" MAP "${_map}" DIR "${_dir}"
        ELF "$<TARGET_FILE:${_exe}>"
        TASK_ROOT "${_SF_TASK_ROOT}" SCHED_TASKS "${_SF_SCHED_TASKS}"
        LINK_DIRS "${_bindir}" "${CMAKE_BINARY_DIR}"
        BITCODE "${CMAKE_BINARY_DIR}/cargo/*/${_SF_TARGET}/${_SF_PROFILE}/deps"
                "${CMAKE_BINARY_DIR}/**/nano_ros_*_ffi_*/target/${_SF_TARGET}/*/deps"
        CC_FRAGMENTS "${CMAKE_BINARY_DIR}/cargo"
                     "${CMAKE_BINARY_DIR}/**/nano_ros_*_ffi_*/target")
    if(NROS_IMAGE_STACK_FLOOR_MODE STREQUAL "raise")
        # A measured floor above the stack is recorded in the report as a
        # raise instead of failing; `nros build` rebuilds once with it.
        list(APPEND _cmd --raise)
    endif()
    add_custom_command(TARGET ${_exe} POST_BUILD
        COMMAND ${_cmd}
        COMMENT "nano-ros: stack floor of ${_exe}"
        VERBATIM)
    set(_tasks_note "")
    if(_SF_SCHED_TASKS AND _SF_TASK_ROOT)
        set(_tasks_note ", and each sched task from ${_SF_TASK_ROOT}")
    endif()
    message(STATUS "nano-ros: stack floor of ${_exe} checked at build as ${_key} "
        "(OPEN from ${_SF_ROOT} against ${_SF_STACK} B${_tasks_note}; NROS_STACK_FLOOR=OFF skips)")
endfunction()

# The FreeRTOS carrier: the app task (`app_task_entry`, freertos_c_entry.c)
# runs registration, Executor::open and the spin loop on `.app_stack_bytes`.
# Both carrier producers (`nano_ros_add_entry`, `nano_ros_node_register`'s
# carrier image) call this with the value they baked into the config TU.
#   nros_stack_floor_freertos_check(<exe> <stack bytes> <bringup dir>
#                                   [ENTRY <package> PROGRAM <exe name>])
function(nros_stack_floor_freertos_check _exe _stack_bytes _bringup_dir)
    cmake_parse_arguments(_FC "" "ENTRY;PROGRAM;SCHED_TASKS" "" ${ARGN})
    set(_program_args "")
    if(_FC_ENTRY)
        set(_program_args ENTRY "${_FC_ENTRY}" PROGRAM "${_FC_PROGRAM}")
    endif()
    _nros_resolve_rust_target(_triple)
    set(_board "${NROS_BOARD}")
    if(_board STREQUAL "")
        set(_board "${NROS_PLATFORM}")
    endif()
    nros_stack_floor_check(${_exe}
        ROOT    app_task_entry
        STACK   "${_stack_bytes}"
        KNOB    "NROS_MEMORY_APP_STACK_BYTES={bytes_kib}"
        BOARD   "${_board}"
        TARGET  "${_triple}"
        RMW     "${NROS_RMW}"
        PROFILE "${NROS_CARGO_PROFILE_DIR}"
        BRINGUP "${_bringup_dir}"
        # Issue 2784 -- the level runner's task and the sched-task runner's
        # (freertos_run_sched_tasks.c); an image links one of them.
        TASK_ROOT "?freertos_level_task,?freertos_sched_task"
        SCHED_TASKS "${_FC_SCHED_TASKS}"
        ${_program_args})
endfunction()

# --- Zephyr (issue 2400 W4) -------------------------------------------------
#
# The main thread runs registration and Executor::open (OPEN), so the check is
#
#     CONFIG_MAIN_STACK_SIZE >= floor(OPEN from rust_main | main)
#
# run after `zephyr_final` links, on its own `zephyr.map`. Not on native_sim
# (CONFIG_ARCH_POSIX): a Zephyr thread there runs on a host pthread's stack,
# and MAIN_STACK_SIZE bounds nothing the frames use. An UNMEASURED image is
# never refused here (ruling (A)); `nros_stack_floor_zephyr_rust_main` above
# keeps an unmeasured Rust image off the silent overflow at configure, against
# its board's measured floor (phase-557 W10, which retired issue 2359's 32 KiB
# literal).

# The main stack an UNMEASURED Rust Zephyr image needs, at configure (phase-557
# W10, user ruling 2026-11-21). It replaces issue 2359's 32 KiB literal: a Rust
# entry registers its nodes on the main thread, an overflow corrupts the idle
# thread's stack and halts the image with no message, and the walk check
# (below) refuses only an image with a measured row. So an image with no row is
# held to its BOARD's measured floor: the largest Rust template peak measured on
# that board plus the table's margin, or the table's fallback on a board with no
# measured row. One producer, `nros-stack-floor.py --board-floor`, which
# `check-zephyr-rust-main-stack` reads too. Not on native_sim
# (CONFIG_ARCH_POSIX): a thread there runs on a host pthread's stack.
#
# NOT behind `NROS_STACK_FLOOR` (#5348, decided 2026-12-03). The switch
# turns off the measurement, and this measures nothing. It began as issue
# 2359's unconditional refusal, and W10's ruling made an image's own measured
# row the way past it ("replaces the override"), never the switch. An image
# that passes OFF for the walk's cost would otherwise boot to nothing.
#
#   nros_stack_floor_zephyr_rust_main(BOARD <nros board> [BRINGUP <dir>])
function(nros_stack_floor_zephyr_rust_main)
    cmake_parse_arguments(_R "" "BOARD;BRINGUP" "" ${ARGN})
    if(CONFIG_ARCH_POSIX OR NOT DEFINED CONFIG_MAIN_STACK_SIZE)
        return()
    endif()
    set(NROS_IMAGE_STACK_FLOOR_IMAGE "")
    get_property(_facts GLOBAL PROPERTY NROS_IMAGE_FACTS_FILE)
    if(_facts AND EXISTS "${_facts}")
        include("${_facts}")
    endif()
    _nros_stack_floor_image_key(_key zephyr "${_R_BRINGUP}" "${_R_BOARD}"
        "${NROS_IMAGE_STACK_FLOOR_IMAGE}")
    set(_py "${Python3_EXECUTABLE}")
    if(NOT _py)
        set(_py "${PYTHON_EXECUTABLE}")
    endif()
    execute_process(
        COMMAND "${_py}" "${_NROS_STACK_FLOOR_DIR}/../scripts/nros-stack-floor.py"
            --board-floor "${_R_BOARD}" --image "${_key}"
            --table "${_NROS_STACK_FLOOR_DIR}/../config/stack-floors.json"
        OUTPUT_VARIABLE _out ERROR_VARIABLE _err RESULT_VARIABLE _rc
        OUTPUT_STRIP_TRAILING_WHITESPACE)
    if(NOT _rc EQUAL 0)
        message(FATAL_ERROR "nros: could not read the main-stack floor of a Rust image on "
            "board `${_R_BOARD}` (scripts/nros-stack-floor.py --board-floor exited ${_rc}):\n"
            "${_err}")
    endif()
    string(JSON _basis GET "${_out}" basis)
    if(_basis STREQUAL "own-row")
        message(STATUS "nano-ros: main stack of `${_key}` is held by its own measured row")
        return()
    endif()
    string(JSON _floor GET "${_out}" floor)
    if(_basis STREQUAL "fallback")
        string(CONCAT _why "board `${_R_BOARD}` has no measured Rust template row, so "
            "the fallback ${_floor} B applies (`fallback_rust_main_stack` in "
            "config/stack-floors.toml)")
        message(WARNING "nros: the main stack of this unmeasured Rust image is checked "
            "against a fallback: ${_why}.")
    else()
        string(JSON _peak GET "${_out}" peak)
        string(JSON _margin GET "${_out}" margin_pct)
        string(JSON _n LENGTH "${_out}" rows)
        set(_rows "")
        math(EXPR _last "${_n} - 1")
        foreach(_i RANGE ${_last})
            string(JSON _r GET "${_out}" rows ${_i})
            list(APPEND _rows "${_r}")
        endforeach()
        list(JOIN _rows ", " _rows)
        string(CONCAT _why "the largest Rust template peak measured on board `${_R_BOARD}`, "
            "${_peak} B (${_rows}), plus ${_margin} %")
    endif()
    if(CONFIG_MAIN_STACK_SIZE LESS _floor)
        message(FATAL_ERROR
            "nros: CONFIG_MAIN_STACK_SIZE=${CONFIG_MAIN_STACK_SIZE} is below the ${_floor} "
            "bytes a Rust nano-ros image needs on this board: ${_why}. A Rust entry "
            "registers its nodes on the main thread, and an overflow corrupts the idle "
            "thread's stack and halts the image with no message. Set "
            "CONFIG_MAIN_STACK_SIZE=${_floor} or more in the board's or the image's conf. "
            "An image whose own peak was measured has a row in config/stack-floors.toml, "
            "and its own measured floor holds it instead. NROS_STACK_FLOOR=OFF does not "
            "skip this check: it turns off the stack-floor walk, and this floor guards a "
            "halt with no message.")
    endif()
endfunction()

# A Zephyr image the walk would measure, whether or not it is on: the path map
# applies to exactly these (GitHub #7272).
function(_nros_stack_floor_zephyr_mapped _out)
    if(DEFINED CONFIG_BOARD AND NOT CONFIG_ARCH_POSIX AND DEFINED CONFIG_MAIN_STACK_SIZE)
        set(${_out} TRUE PARENT_SCOPE)
    else()
        set(${_out} FALSE PARENT_SCOPE)
    endif()
endfunction()

function(_nros_stack_floor_zephyr_applies _out)
    _nros_stack_floor_enabled(_on)
    _nros_stack_floor_zephyr_mapped(_mapped)
    if(_on AND _mapped)
        set(${_out} TRUE PARENT_SCOPE)
    else()
        set(${_out} FALSE PARENT_SCOPE)
    endif()
endfunction()

# The cargo half, as `cmake -E env` rows for BOTH Zephyr lanes (the C lane's
# `nros_cargo_build` command and zephyr-lang-rust's, through
# NROS_BOARD_FACTS_ENV). `CARGO_TARGET_<TRIPLE>_RUSTFLAGS` is target-scoped,
# so build scripts and proc-macros keep their flags, and cargo JOINS it with a
# config file's `[target.<triple>] rustflags` instead of replacing them, as a
# bare RUSTFLAGS would. RUSTC_WRAPPER is emptied: a sccache hit restores the
# rlib and not the save-temps bitcode (issue 2400, 11 of 27 crates).
function(nros_stack_floor_zephyr_cargo_env _out)
    set(${_out} "" PARENT_SCOPE)
    _nros_stack_floor_zephyr_mapped(_mapped)
    if(NOT _mapped OR NOT NROS_RUST_TARGET)
        return()
    endif()
    string(TOUPPER "${NROS_RUST_TARGET}" _t)
    string(REPLACE "-" "_" _t "${_t}")
    string(REPLACE "." "_" _t "${_t}")
    # With the walk off, the path map alone (GitHub #7272).
    _nros_stack_floor_mapped_flags(_rflags _cflags _on)
    set(_rows "")
    if(NOT _rflags STREQUAL "")
        list(APPEND _rows "CARGO_TARGET_${_t}_RUSTFLAGS=${_rflags}")
    endif()
    if(_on)
        list(APPEND _rows "RUSTC_WRAPPER=")
    endif()
    set(${_out} "${_rows}" PARENT_SCOPE)
endfunction()

# The C half of the same lanes (phase-557 W9a, issue 2460): cc-rs builds C
# inside cargo (zpico-sys's zenoh-pico and `platform_aliases.c`), and those
# objects need `.su` frames like every other C in the link closure, stated by
# the compiler that built them rather than hand-read off one board's
# prologues. cc-rs reads the target-scoped `CFLAGS_<triple>` before a bare
# `CFLAGS`, and `nros_cross_cc_env` already sets that one (`--sysroot`), so
# the flags are JOINED into it in `<list_var>`: a second `CFLAGS_<triple>=`
# row on a `cmake -E env` line would replace the first. Call it on the list
# that holds `nros_cross_cc_env`'s rows. Nothing changes on native_sim; with
# NROS_STACK_FLOOR=OFF the rows carry the path map alone (GitHub #7272).
function(nros_stack_floor_zephyr_cc_env _list_var)
    _nros_stack_floor_zephyr_mapped(_mapped)
    if(NOT _mapped OR NOT NROS_RUST_TARGET)
        return()
    endif()
    _nros_stack_floor_mapped_flags(_rflags _flags _on)
    if(_flags STREQUAL "")
        return()
    endif()
    string(REPLACE "-" "_" _t "${NROS_RUST_TARGET}")
    set(_env "${${_list_var}}")
    foreach(_var IN ITEMS "CFLAGS_${_t}" "CXXFLAGS_${_t}")
        set(_out "")
        set(_done FALSE)
        foreach(_e IN LISTS _env)
            if(_e MATCHES "^${_var}=(.*)$")
                string(STRIP "${CMAKE_MATCH_1} ${_flags}" _v)
                set(_e "${_var}=${_v}")
                set(_done TRUE)
            endif()
            list(APPEND _out "${_e}")
        endforeach()
        if(NOT _done)
            list(APPEND _out "${_var}=${_flags}")
        endif()
        set(_env "${_out}")
    endforeach()
    set(${_list_var} "${_env}" PARENT_SCOPE)
endfunction()

# The image half: `-fstack-usage` on every Zephyr library and the app, and the
# walk as a post-build command of `zephyr_final`.
#
#   nros_stack_floor_zephyr_check(BOARD <nros board> RMW <rmw>
#                                 ROOT <rust_main|main> [BRINGUP <dir>])
function(nros_stack_floor_zephyr_check)
    cmake_parse_arguments(_Z "" "BOARD;RMW;ROOT;BRINGUP" "" ${ARGN})
    # The path map first, walk on or off (GitHub #7272): the C half (the Rust
    # half is `nros_stack_floor_zephyr_cargo_env`) and the debugger's half.
    _nros_stack_floor_zephyr_mapped(_mapped)
    if(_mapped)
        _nros_stack_floor_path_map(_rmap _cmap)
        separate_arguments(_cmap UNIX_COMMAND "${_cmap}")
        foreach(_m IN LISTS _cmap)
            zephyr_compile_options("$<$<COMPILE_LANGUAGE:C,CXX>:${_m}>")
        endforeach()
        _nros_stack_floor_gdbinit("${CMAKE_BINARY_DIR}/zephyr/zephyr.gdbinit")
    endif()
    _nros_stack_floor_zephyr_applies(_on)
    if(NOT _on)
        return()
    endif()
    if(_Z_BOARD STREQUAL "" OR _Z_RMW STREQUAL "" OR NOT NROS_RUST_TARGET)
        message(STATUS "nano-ros: stack floor not checked -- no nano-ros board, RMW or "
            "Rust target for this Zephyr image")
        return()
    endif()
    _nros_stack_floor_tools(zephyr _ok)
    if(NOT _ok)
        return()
    endif()
    zephyr_compile_options(
        "$<$<COMPILE_LANGUAGE:C,CXX>:-fstack-usage>"
        "$<$<AND:$<COMPILE_LANGUAGE:C,CXX>,$<C_COMPILER_ID:GNU>>:-fcallgraph-info=su>")
    # Issue 3027: keep the final link's relocations (see
    # _nros_stack_floor_apply_closures). `zephyr_link_libraries`, not
    # `zephyr_ld_options`: the latter compile-checks a flag and drops it
    # silently when the check fails, and the walk then refused every Zephyr
    # image. Zephyr links through a compiler driver (GCC or Clang), so `-Wl,`.
    zephyr_link_libraries(-Wl,--emit-relocs)

    set(_dir "${CMAKE_BINARY_DIR}/nros/stack-floor")
    file(MAKE_DIRECTORY "${_dir}")
    # The stated key rides the image facts `nros dev image facts` wrote for
    # this configure (NanoRosImageAgreement.cmake); a hand-written application
    # outside a workspace has none and keys by its bringup.
    set(NROS_IMAGE_STACK_FLOOR_IMAGE "")
    get_property(_facts GLOBAL PROPERTY NROS_IMAGE_FACTS_FILE)
    if(_facts AND EXISTS "${_facts}")
        include("${_facts}")
    endif()
    _nros_stack_floor_image_key(_key zephyr "${_Z_BRINGUP}" "${_Z_BOARD}"
        "${NROS_IMAGE_STACK_FLOOR_IMAGE}")
    # The image's derived entity counts, which the walker compares with the
    # shape its row was measured on (a mismatch is a loud warning).
    set(_shape "")
    foreach(_fact IN LISTS NROS_BOARD_FACTS_ENV)
        if(_fact MATCHES "^(NROS_EXECUTOR_MAX_NODES|NROS_ENTITY_MAX_PUBLISHERS|NROS_ENTITY_MAX_SUBSCRIBERS|NROS_ENTITY_MAX_QUERYABLES|NROS_EXECUTOR_MAX_CBS|NROS_EXECUTOR_ACTION_CLIENTS)=(-?[0-9]+)$")
            list(APPEND _shape "${CMAKE_MATCH_1}=${CMAKE_MATCH_2}")
        endif()
    endforeach()
    set(_t "${NROS_RUST_TARGET}")
    _nros_stack_floor_command(_cmd KEY "${_key}" ROOT "${_Z_ROOT}" SHAPE ${_shape}
        STACK "${CONFIG_MAIN_STACK_SIZE}" KNOB "CONFIG_MAIN_STACK_SIZE={bytes}"
        TARGET "${_t}" RMW "${_Z_RMW}"
        MAP "${CMAKE_BINARY_DIR}/zephyr/zephyr.map" DIR "${_dir}"
        ELF "${CMAKE_BINARY_DIR}/zephyr/zephyr.elf"
        LINK_DIRS "${CMAKE_BINARY_DIR}"
        BITCODE "${CMAKE_BINARY_DIR}/rust/target/${_t}/*/deps"
                "${CMAKE_BINARY_DIR}/nros-rust*/${_t}/*/deps"
                "${CMAKE_BINARY_DIR}/**/nano_ros_*_ffi_*/target/${_t}/*/deps"
        CC_FRAGMENTS "${CMAKE_BINARY_DIR}/rust/target"
                     "${CMAKE_BINARY_DIR}/nros-rust*"
                     "${CMAKE_BINARY_DIR}/**/nano_ros_*_ffi_*/target")
    # The SNTP re-sync thread (zephyr/nros_platform_zephyr_shims.c) is a stack
    # of its own, defined exactly when CONFIG_SNTP is on and the interval is
    # above 0, and sized by `clock.sntp_resync_stack_bytes`: its own role,
    # walked from the thread's entry and checked against that knob. Its depth
    # is mostly Zephyr's resolver and socket path, which the module's C is
    # walked through like any other.
    if(CONFIG_SNTP AND DEFINED CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS
       AND CONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS GREATER 0
       AND DEFINED CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES)
        list(APPEND _cmd
            --role "SNTP_RESYNC=nros_zephyr_sntp_resync_loop"
            --check-stack "SNTP_RESYNC=${CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES}"
            --role-knob "SNTP_RESYNC=[image.<id>.knobs.clock] sntp_resync_stack_bytes = {bytes}"
            # The thread's name (zephyr/nros_platform_zephyr_shims.c's
            # K_THREAD_DEFINE), so the twin lane reads its analyzer line
            # (issue 2963).
            --role-thread "SNTP_RESYNC=nros_sntp_resync_tid")
        message(STATUS "nano-ros: stack floor also checks SNTP_RESYNC from "
            "nros_zephyr_sntp_resync_loop against "
            "CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=${CONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES}")
    endif()
    # The script is written at the END of the configure (issue 2784): the
    # module configures before the application, so the entry's priority plan,
    # which names the sched tasks, does not exist yet here. The command and its
    # place travel by GLOBAL property (a deferred call's arguments expand when
    # it runs, in a scope where these locals are gone).
    set_property(GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_CMD "${_cmd}")
    set_property(GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_DIR "${_dir}")
    set_property(GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_KEY "${_key}")
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL _nros_stack_floor_zephyr_write)
    set_property(GLOBAL APPEND PROPERTY extra_post_build_commands
        COMMAND ${CMAKE_COMMAND} -P "${_dir}/check.cmake")
    if(NROS_IMAGE_STACK_FLOOR_MODE STREQUAL "raise")
        # The raise reaches a configure through `NROS_STACK_FLOOR_RAISE`, which
        # the FreeRTOS carrier reads; CONFIG_MAIN_STACK_SIZE is Kconfig, which
        # it does not reach, so a Zephyr image keeps the CHECK.
        message(STATUS "nano-ros: `stack_floor = \"raise\"` is not available on Zephyr; "
            "the stack floor is CHECKED (raise CONFIG_MAIN_STACK_SIZE in os_config)")
    endif()
    message(STATUS "nano-ros: stack floor of ${_key} checked at build (OPEN from ${_Z_ROOT} "
        "against CONFIG_MAIN_STACK_SIZE=${CONFIG_MAIN_STACK_SIZE}; NROS_STACK_FLOOR=OFF skips)")
endfunction()

# The deferred half of `nros_stack_floor_zephyr_check`: the post-build script,
# with each sched task of the image's entry as its own role (issue 2784). A
# sched task's stack is the static the C entry reserves for it
# (`<rclc/detail/sched_task_memory_zephyr.h>`), read off zephyr.elf; its
# thread enters at the board runner's `zephyr_sched_task`.
function(_nros_stack_floor_zephyr_write)
    _nros_stack_floor_uncached_compiles()
    get_property(_cmd GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_CMD)
    get_property(_dir GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_DIR)
    get_property(_key GLOBAL PROPERTY NROS_STACK_FLOOR_ZEPHYR_KEY)
    get_property(_plan GLOBAL PROPERTY NROS_ENTRY_PRIORITY_PLAN)
    if(_plan)
        list(APPEND _cmd --sched-tasks "${_plan}" --task-root "?zephyr_sched_task")
    elseif(EXISTS "${APPLICATION_SOURCE_DIR}/nros-sched-tasks.json")
        # A Rust entry (the west application IS the generated entry): its
        # tasks and the stacks `nros::main!` reserves, written by `nros build`.
        # A task left at the port's default runs on the pool slot this Kconfig
        # knob sizes, which this configure reads and the cargo lane cannot.
        list(APPEND _cmd --sched-tasks "${APPLICATION_SOURCE_DIR}/nros-sched-tasks.json"
            --task-root "?~level_task_entry,?zephyr_sched_task")
        if(DEFINED CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES)
            list(APPEND _cmd --task-stack "${CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES}"
                --task-knob "CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES={bytes}")
        endif()
    endif()
    # Zephyr runs its post-build commands without VERBATIM, through the shell,
    # which would expand the bitcode globs; the command lives in a script,
    # each argument a bracket argument, and the shell sees one path.
    set(_args "")
    foreach(_a IN LISTS _cmd)
        string(APPEND _args "\n    [==[${_a}]==]")
    endforeach()
    file(WRITE "${_dir}/check.cmake"
        "# GENERATED by nros_stack_floor_zephyr_check (issue 2400 W4).\n"
        "execute_process(COMMAND${_args}\n    RESULT_VARIABLE _rc)\n"
        "if(NOT _rc EQUAL 0)\n"
        "    message(FATAL_ERROR \"nano-ros: stack floor of ${_key}: see above\")\n"
        "endif()\n")
endfunction()
