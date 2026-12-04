# cmake/toolchain/NanoRosCrossToolchain.cmake
#
# WHICH cross compiler a build picked, WHERE it came from, and whether it is
# the one this tree pins — printed, every configure. Issue 1117.
#
# WHY THIS FILE EXISTS
#
# `nros-sdk-index.toml` pins `[tool.arm-none-eabi-gcc]` at ARM's 13.2.rel1. On
# a host whose SDK store had never been provisioned with it, `nros build
# freertos` compiled happily against Ubuntu's `gcc-arm-none-eabi` package —
# `/usr/bin/arm-none-eabi-g++` 10.3.1, three major versions below the pin — and
# said NOTHING about the substitution. The build then failed inside a generated
# C++ TU, and the failure was diagnosed twice as a nano-ros codegen bug
# (docs/issues/archived/1113-*.md, retracted) before anyone asked which
# compiler was running. A change to the entry emitter was nearly made to
# accommodate a compiler this project does not ship.
#
# THE FALLBACK IS NOT THE DEFECT
#
# `activate.sh` documents the system cross-gcc fallback on purpose: "A system
# cross-gcc (e.g. /usr/bin/arm-none-eabi-gcc) still resolves when the store has
# none." A contributor with a working distro toolchain should not have to
# download 150 MB to build. That stays. What changes is that the choice is now
# RECORDED — the same remedy issue 0500 landed for Corrosion, where the
# `nano-ros: Corrosion <ver> via <origin>` line is the only evidence of which
# copy won, and issue 0774 wanted one layer lower for `libzenohc`.
#
# TWO THINGS THIS ALSO FIXES, which are not "printing"
#
#  1. The STORE now beats PATH. Before, resolution was CMake looking up a bare
#     `arm-none-eabi-gcc` on `PATH`, and the store's bin dir only reaches PATH
#     via `activate.sh` — which computed it at SOURCE time. So `nros setup
#     --tool arm-none-eabi-gcc` followed by a build IN THE SAME SHELL still
#     used `/usr/bin`, and looked exactly like provisioning having no effect.
#     Resolving the store directly makes provisioning take effect immediately
#     and makes the pin win over an unpinned distro copy. `riscv64-threadx
#     .cmake` already did this for riscv; it is now the shared behaviour.
#  2. Within the store, the PINNED version and nothing else. The store
#     ACCUMULATES (issue 0500) and is SHARED between checkouts, while the pin is
#     per-checkout, so the path is CONSTRUCTED as `<store>/<tool>/<pin>` from
#     `nros-sdk-index.toml` — never found by listing the store. This used to
#     take the newest version present, which let a sibling checkout's NEWER
#     install shadow this tree's pin exactly as a stale one once did (issue
#     1546; the rule is phase-365's, `check-sdk-store-not-enumerated`).
#
# HOW A USER CHOOSES A TOOLCHAIN
#
# Resolution order, highest priority first:
#
#   1. `-DNROS_<PREFIX>_PREFIX=…` or the environment variable of the same name,
#      set to a compiler PREFIX — either a bare command prefix on PATH
#      (`arm-none-eabi`) or an absolute one (`/opt/gcc/bin/arm-none-eabi`).
#      This is the explicit knob; before issue 1117 the only such knob in the
#      tree was `NROS_RISCV64_PREFIX`, undocumented outside its own file.
#   1b. The index row's `env` (phase-581 W17), where a tool has one: an install
#      ROOT, `<root>/bin/<prefix>-gcc` over PREFIXES -- `RISCV_NONE_ELF_GCC_DIR`
#      for `riscv-none-elf-gcc`, which `nros locate tool` reads too. That root
#      replaced `NROS_RISCV64_PREFIX`, which is now refused naming it.
#   2. The SDK store — `$NROS_HOME/sdk`, else `~/.nros/sdk` (RFC-0103 D6) — at `<tool>/<pinned version>/bin/`, the version read from
#      `nros-sdk-index.toml`. Filled by `nros setup --tool <tool>`. Any OTHER
#      version in the store is never used; if only others are there, the
#      configure says so, names them, and falls through to rung 3.
#   3. `PATH`, via `find_program` (the documented distro fallback).
#
# THE FLOOR, and why it is fatal rather than a warning
#
# See `NROS_CROSS_GCC_FLOOR_MAJOR` below. Measured, not assumed.

# ---------------------------------------------------------------------------
# The oldest GCC whose C++ frontend can compile what this tree GENERATES.
#
# MEASURED on the file that started issue 1117 — a designated initializer whose
# member is a `char[N]` initialised from a string literal, which is what
# `codegen/entry/mod.rs` emits for a node name:
#
#     struct C { const char* topic; char node_name[8]; int depth; };
#     static const C c = { .topic = "t", .node_name = "abc", .depth = 3 };
#
#   arm-none-eabi-g++ 10.3.1   error: C99 designator 'node_name' outside
#                              aggregate initializer — at -std=c++14, c++17
#                              AND c++20 alike. The standard is not the
#                              variable; the frontend is.
#   g++ 11.4.0 (host)          accepts it at every one of those standards
#   arm-none-eabi-g++ 13.2.1   accepts it at every one of those standards
#
# The bug is in GCC's C++ FRONTEND, which is target-independent, so the host
# g++ 11.4 measurement is evidence about riscv and arm equally — that is why
# one constant serves every cross gcc here rather than one per architecture.
#
# A WARNING, NOT A REFUSAL — and the choice is about what was MEASURED.
#
# What is measured is that this compiler cannot build the generated C++ ENTRY.
# What is NOT measured is a pure-C cross image on GCC 10: `nros-cpp` is a Rust
# crate compiled by cargo, so a C-only workspace may hand the cross g++ nothing
# that trips the frontend bug, and refusing at configure would take away a build
# that plausibly works today. `activate.sh` documents the system cross-gcc
# fallback deliberately; a floor that turns "supported fallback" into "cannot
# build at all" for the very host that reported issue 1117 — stock Ubuntu 22.04,
# whose `gcc-arm-none-eabi` is 10.3.1 — would resolve the tension by fiat in the
# wrong direction.
#
# So the warning does the one thing that actually costs nothing and would have
# saved issue 1113 outright: it QUOTES THE ERROR THE USER IS ABOUT TO GET. The
# entire cost of 1117 was a compile error that did not name its cause; printing
# the error text before the compile, next to the version and the pin, makes the
# match instant whichever direction someone searches from.
#
# Promoting this to FATAL_ERROR is a one-constant change, and the evidence that
# would justify it is specific: a measurement showing that every nano-ros cross
# image — C-only included — feeds a generated C++ TU to this compiler.
#
# A C++ IMAGE BELOW THE FLOOR IS REFUSED (issue 1936) — the warning stays for C.
#
# Measured 2026-10-17, the FreeRTOS copy-out templates on /usr/bin
# arm-none-eabi-g++ 10.3.1 (Ubuntu 22.04's `gcc-arm-none-eabi`):
#
#   rclcpp-compat-smoke      error: 'std::this_thread' has not been declared
#   topic-state-monitor-port   (both in the ported program's own main loop)
#   cpp-port-minimal-publisher builds
#   all three on the pinned 13.2.1: build
#
# This one is the LIBRARY, not the frontend. GCC 10's newlib `<thread>` wraps
# the whole of `std::this_thread` in `#if defined(_GLIBCXX_HAS_GTHREADS)`, and
# a bare-metal newlib build has no gthreads; 13.2.1's `<thread>` declares
# `sleep_for` in `<bits/this_thread_sleep.h>`, outside that guard (both headers
# read). GCC 11 and 12 are NOT measured here; the floor stays the existing 11,
# which already answers issue 1117's frontend defect. `std::this_thread::sleep_for` is the
# spin-loop idiom of an ordinary ROS 2 `main`, which the rclcpp-compat surface
# exists to compile unchanged, so there is no nano-ros header to fix: the
# template is right and the compiler cannot provide it.
#
# The refusal is made where the image's language is KNOWN — `nano_ros_entry`,
# once the entry resolves to `cpp` — because a toolchain file is read before
# any target exists. This module only records the fact (`_NROS_CT_BELOW_FLOOR`,
# a global property holding the refusal text) so the floor and its wording have
# one home. Cost, stated: a C++ image that happens to avoid every below-floor
# gap (cpp-port-minimal-publisher, above) is refused too; on GCC 10 it builds
# by luck rather than by support.
set(NROS_CROSS_GCC_FLOOR_MAJOR 11)

# ---------------------------------------------------------------------------
# The SDK store: `<store>/sdk`, the store root from `nros_store_root()` — the
# one cmake spelling (RFC-0103 D6; `NROS_SDK_STORE` is retired).
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosStoreRoot.cmake")
function(_nros_ct_store_root out_var)
    nros_store_root(_root)
    set(${out_var} "${_root}/sdk" PARENT_SCOPE)
endfunction()

# The `[tool.<name>]` pin — `nros_sdk_pin()`, shared with every cmake consumer
# that constructs a store path (issue 1546). Moved out of this file so there is
# one cmake reader of the index, not one per module that needs a pin.
include("${CMAKE_CURRENT_LIST_DIR}/../NanoRosSdkPin.cmake")

# ---------------------------------------------------------------------------
# nros_cross_toolchain_resolve(
#     TOOL         <sdk-index tool name, e.g. arm-none-eabi-gcc>
#     PREFIXES     <cmd prefix> [<alternate> ...]   # first is canonical
#     [OVERRIDE_VAR <NROS_..._PREFIX>]              # cache var or env var
#     [ROOT_VAR     <the [tool.*] row's env>]       # an install ROOT
#     [RETIRED_VAR  <a retired override>]           # refused, naming ROOT_VAR
#     OUT_PREFIX   <var>                            # resolved compiler prefix
#     OUT_ORIGIN   <var>)                           # where it came from
#
# OUT_ORIGIN is one of: `override <VAR>`, `SDK store`, `system PATH`,
# `NOT FOUND`. It is the half of the answer that was missing.
#
# ROOT_VAR (phase-581 W17) is the index row's `env`: the directory holding
# `bin/`, searched as `<root>/bin/<prefix>-gcc` over PREFIXES in order -- the
# rung `nros locate tool <TOOL>` reads too, so the CLI and the build agree. A
# root holding none of them is refused rather than fallen through.
function(nros_cross_toolchain_resolve)
    cmake_parse_arguments(_A "" "TOOL;OVERRIDE_VAR;ROOT_VAR;RETIRED_VAR;OUT_PREFIX;OUT_ORIGIN" "PREFIXES" ${ARGN})
    list(GET _A_PREFIXES 0 _canonical)

    # 0. A retired override is refused, naming the root that replaced it and
    #    how a prefix converts (phase-581 W17).
    if(_A_RETIRED_VAR)
        set(_old "")
        if(DEFINED ${_A_RETIRED_VAR} AND NOT "${${_A_RETIRED_VAR}}" STREQUAL "")
            set(_old "${${_A_RETIRED_VAR}}")
        elseif(DEFINED ENV{${_A_RETIRED_VAR}} AND NOT "$ENV{${_A_RETIRED_VAR}}" STREQUAL "")
            set(_old "$ENV{${_A_RETIRED_VAR}}")
        endif()
        if(NOT "${_old}" STREQUAL "")
            get_filename_component(_old_bin "${_old}" DIRECTORY)
            get_filename_component(_old_root "${_old_bin}" DIRECTORY)
            message(FATAL_ERROR
                "nano-ros: ${_A_RETIRED_VAR} is retired: set ${_A_ROOT_VAR} "
                "to the install ROOT of ${_A_TOOL}, the directory holding bin/.\n"
                "  For ${_A_RETIRED_VAR}=${_old} that is ${_A_ROOT_VAR}=${_old_root}")
        endif()
    endif()

    # 1. Explicit override — a `-D` cache entry or the environment variable of
    #    the same name. Named, so a build that uses one says so.
    set(_ov "")
    if(NOT _A_OVERRIDE_VAR)
        # No prefix override for this tool: ROOT_VAR is its only override.
    elseif(DEFINED ${_A_OVERRIDE_VAR} AND NOT "${${_A_OVERRIDE_VAR}}" STREQUAL "")
        set(_ov "${${_A_OVERRIDE_VAR}}")
    elseif(DEFINED ENV{${_A_OVERRIDE_VAR}} AND NOT "$ENV{${_A_OVERRIDE_VAR}}" STREQUAL "")
        set(_ov "$ENV{${_A_OVERRIDE_VAR}}")
    endif()
    if(NOT "${_ov}" STREQUAL "")
        set(${_A_OUT_PREFIX} "${_ov}" PARENT_SCOPE)
        set(${_A_OUT_ORIGIN} "override ${_A_OVERRIDE_VAR}" PARENT_SCOPE)
        return()
    endif()

    # 1b. The row's install root (phase-581 W17), a `-D` or the environment.
    if(_A_ROOT_VAR)
        set(_root "")
        if(DEFINED ${_A_ROOT_VAR} AND NOT "${${_A_ROOT_VAR}}" STREQUAL "")
            set(_root "${${_A_ROOT_VAR}}")
        elseif(DEFINED ENV{${_A_ROOT_VAR}} AND NOT "$ENV{${_A_ROOT_VAR}}" STREQUAL "")
            set(_root "$ENV{${_A_ROOT_VAR}}")
        endif()
        if(NOT "${_root}" STREQUAL "")
            foreach(_p IN LISTS _A_PREFIXES)
                if(EXISTS "${_root}/bin/${_p}-gcc")
                    set(${_A_OUT_PREFIX} "${_root}/bin/${_p}" PARENT_SCOPE)
                    set(${_A_OUT_ORIGIN} "override ${_A_ROOT_VAR}" PARENT_SCOPE)
                    return()
                endif()
            endforeach()
            list(TRANSFORM _A_PREFIXES APPEND "-gcc" OUTPUT_VARIABLE _want)
            message(FATAL_ERROR
                "nano-ros: ${_A_ROOT_VAR}=${_root} holds none of ${_want} under bin/")
        endif()
    endif()

    # 2. The SDK store, at the PINNED version only — CONSTRUCTED, never
    #    enumerated (issue 1546). The store ACCUMULATES (issue 0500) and is
    #    shared between checkouts, so "the newest one there" answers a question
    #    nobody asked: it let a sibling tree's newer install shadow this tree's
    #    pin, the mirror image of 0500's stale copy.
    _nros_ct_store_root(_store_root)
    set(_store "${_store_root}/${_A_TOOL}")
    nros_sdk_pin("${_A_TOOL}" _pin_ver _pin_upstream)
    set_property(GLOBAL PROPERTY "_NROS_CT_STRANDED_${_A_TOOL}" "")
    if(NOT "${_pin_ver}" STREQUAL "")
        foreach(_p IN LISTS _A_PREFIXES)
            if(EXISTS "${_store}/${_pin_ver}/bin/${_p}-gcc")
                set(${_A_OUT_PREFIX} "${_store}/${_pin_ver}/bin/${_p}" PARENT_SCOPE)
                set(${_A_OUT_ORIGIN} "SDK store" PARENT_SCOPE)
                return()
            endif()
        endforeach()
        # The pin is absent. Record what IS there — for the report to NAME,
        # never to pick from — so "not provisioned" and "provisioned at a
        # different version" stop reading alike. Deliberately unsorted: the
        # order carries no meaning here, because nothing is chosen from it.
        if(IS_DIRECTORY "${_store}")
            file(GLOB _others RELATIVE "${_store}" LIST_DIRECTORIES true "${_store}/*")
            list(FILTER _others INCLUDE REGEX "^[0-9]")
            set_property(GLOBAL PROPERTY "_NROS_CT_STRANDED_${_A_TOOL}" "${_others}")
        endif()
    endif()

    # 3. PATH — the documented distro fallback (activate.sh, near the SDK store
    #    PATH block). Supported; simply no longer silent.
    foreach(_p IN LISTS _A_PREFIXES)
        unset(_nros_ct_found CACHE)
        find_program(_nros_ct_found "${_p}-gcc")
        if(_nros_ct_found)
            unset(_nros_ct_found CACHE)
            set(${_A_OUT_PREFIX} "${_p}" PARENT_SCOPE)
            set(${_A_OUT_ORIGIN} "system PATH" PARENT_SCOPE)
            return()
        endif()
        unset(_nros_ct_found CACHE)
    endforeach()

    # Nothing anywhere. Keep the canonical spelling so CMake's own "compiler
    # not found" names a real package instead of an empty string.
    set(${_A_OUT_PREFIX} "${_canonical}" PARENT_SCOPE)
    set(${_A_OUT_ORIGIN} "NOT FOUND" PARENT_SCOPE)
endfunction()

# The build-tree half of a report, shared by every resolver shape: a build
# directory CMake already locked to a different compiler is refused (the
# comment at the call in nros_cross_toolchain_report says why). C and CXX are
# the compilers this configure resolves, absolute or a name on PATH.
#
#   _nros_ct_refuse_changed_compiler(C <c compiler> CXX <c++ compiler>
#                                    ORIGIN <origin> OVERRIDE_VAR <var>
#                                    [REMEDY <the -D a user sets instead>])
function(_nros_ct_refuse_changed_compiler)
    cmake_parse_arguments(_A "" "C;CXX;ORIGIN;OVERRIDE_VAR;REMEDY" "" ${ARGN})
    if(NOT _A_REMEDY)
        set(_A_REMEDY "-D${_A_OVERRIDE_VAR}=<prefix of the compiler below>")
    endif()
    file(REMOVE "${CMAKE_BINARY_DIR}/.nros-toolchain-changed")
    foreach(_lang C CXX)
        # Read the PERSISTED file, not the variable. There is normally no
        # `CMAKE_CXX_COMPILER` cache entry for a cross build: the toolchain
        # file sets it as a NORMAL variable, so CMakeDetermine<LANG>Compiler
        # records the result only in CMakeFiles/<ver>/CMake<LANG>Compiler.cmake
        # and the variable is empty again the next time this file is read.
        # Checking the variable therefore looked correct and detected nothing —
        # verified against the very build tree that motivated the check.
        set(_have "")
        file(GLOB _cc_files
             "${CMAKE_BINARY_DIR}/CMakeFiles/*/CMake${_lang}Compiler.cmake")
        foreach(_cc_file IN LISTS _cc_files)
            file(READ "${_cc_file}" _cc_txt)
            if(_cc_txt MATCHES "set\\(CMAKE_${_lang}_COMPILER \"([^\"]+)\"")
                set(_have "${CMAKE_MATCH_1}")
            endif()
        endforeach()
        if("${_have}" STREQUAL "" AND NOT "${CMAKE_${_lang}_COMPILER}" STREQUAL "")
            set(_have "${CMAKE_${_lang}_COMPILER}")
        endif()
        if("${_have}" STREQUAL "")
            continue()
        endif()
        set(_want "${_A_${_lang}}")
        if(NOT IS_ABSOLUTE "${_want}")
            unset(_nros_ct_want CACHE)
            find_program(_nros_ct_want "${_want}")
            if(_nros_ct_want)
                set(_want "${_nros_ct_want}")
            endif()
            unset(_nros_ct_want CACHE)
        endif()
        get_filename_component(_have_real "${_have}" REALPATH)
        get_filename_component(_want_real "${_want}" REALPATH)
        if(NOT "${_have_real}" STREQUAL "${_want_real}")
            # phase-548 W6 — say so to `nros build` in a file, not only in the
            # message: it reconfigures this directory fresh when it finds one
            # (cmd/build.rs, `TOOLCHAIN_CHANGED_MARKER`). A file because the
            # configure's output goes straight to the terminal, and a message's
            # wording is not an interface. A bare `cmake` keeps the refusal.
            file(WRITE "${CMAKE_BINARY_DIR}/.nros-toolchain-changed"
                 "lang=${_lang}\nhave=${_have}\nwant=${_want}\norigin=${_A_ORIGIN}\n")
            # issue 1117 (a compiler changed in place, unnoticed); phase-548 W6 (`nros build`
            # reconfigures fresh).
            message(FATAL_ERROR
                "nano-ros: this build directory is already configured with a DIFFERENT "
                "${_lang} compiler.\n"
                "  build tree uses:  ${_have}\n"
                "  toolchain resolves: ${_want}  (via ${_A_ORIGIN})\n"
                "\n"
                "  CMake bakes the compiler into CMakeFiles/<ver>/CMake${_lang}Compiler.cmake on\n"
                "  the first configure and reloads it afterwards, so it CANNOT be changed in\n"
                "  place — and it does not complain, so the change goes unnoticed:\n"
                "  the provenance line above would describe a compiler nothing here uses.\n"
                "  Configure into a FRESH build directory (or delete this one) so the\n"
                "  resolved toolchain is the one that compiles. 'nros build' does this for\n"
                "  you: it reconfigures this directory fresh and says so.\n"
                "  If the build tree's compiler is the one you want, select it explicitly:\n"
                "      ${_A_REMEDY}\n"
                "  (the compiler: ${_have})")
        endif()
    endforeach()
endfunction()

# ---------------------------------------------------------------------------
# nros_cross_toolchain_report(TOOL <t> PREFIX <resolved> ORIGIN <o>
#                             [OVERRIDE_VAR <NROS_..._PREFIX>]
#                             [ROOT_VAR <the [tool.*] row's env>])
#
# OVERRIDE_VAR is carried through only so the remedies name the REAL knob. A
# message that says "set -DNROS_..._PREFIX" is a message that has not told
# anyone anything.
#
# Prints the line that did not exist, and enforces the floor.
function(nros_cross_toolchain_report)
    cmake_parse_arguments(_A "" "TOOL;PREFIX;ORIGIN;OVERRIDE_VAR;ROOT_VAR" "" ${ARGN})
    # The one -D a remedy names: the prefix override where the tool has one,
    # else the row's install root (phase-581 W17).
    if(_A_OVERRIDE_VAR)
        set(_remedy "-D${_A_OVERRIDE_VAR}=/path/to/bin/<prefix>")
    else()
        set(_remedy "-D${_A_ROOT_VAR}=/path/to/<install root holding bin/>")
    endif()

    # A toolchain file is re-read for every try_compile. Report from the real
    # configure only; the probes would print the same line N times and their
    # output is discarded unless they fail.
    get_property(_in_try_compile GLOBAL PROPERTY IN_TRY_COMPILE)
    if(_in_try_compile)
        return()
    endif()

    # …and it is read once per LANGUAGE enabled, so a C+CXX project reads it
    # twice in the same process. A global property is the memo that survives
    # both re-reads and any nested project() call; a normal or cache variable
    # would not (the file is re-read into a fresh scope, and a cache write from
    # a toolchain file is the kind of stickiness issue 0500 warns about).
    string(MAKE_C_IDENTIFIER "${_A_TOOL}" _memo)
    get_property(_seen GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}")
    if(_seen)
        return()
    endif()
    set_property(GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}" TRUE)

    set(_gcc "${_A_PREFIX}-gcc")
    set(_ver "unknown")
    if(NOT "${_A_ORIGIN}" STREQUAL "NOT FOUND")
        execute_process(COMMAND "${_gcc}" -dumpfullversion
                        OUTPUT_VARIABLE _ver_out RESULT_VARIABLE _rc
                        OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
        if(NOT _rc EQUAL 0)
            # gcc < 7 has no -dumpfullversion; -dumpversion is the old spelling.
            execute_process(COMMAND "${_gcc}" -dumpversion
                            OUTPUT_VARIABLE _ver_out RESULT_VARIABLE _rc
                            OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
        endif()
        if(_rc EQUAL 0 AND NOT "${_ver_out}" STREQUAL "")
            set(_ver "${_ver_out}")
        endif()
    endif()

    nros_sdk_pin("${_A_TOOL}" _pin_ver _pin_upstream)
    set(_pin_text "unknown — no [tool.${_A_TOOL}] in nros-sdk-index.toml")
    if(NOT "${_pin_upstream}" STREQUAL "")
        set(_pin_text "${_pin_upstream}, store package ${_pin_ver}")
    elseif(NOT "${_pin_ver}" STREQUAL "")
        set(_pin_text "${_pin_ver}")
    endif()

    # THE LINE. Same shape as `nano-ros: Corrosion <ver> via <origin>` — the
    # 0500 remedy, one layer down.
    message(STATUS
        "nano-ros: ${_A_TOOL} ${_ver} via ${_A_ORIGIN} — ${_gcc} (pin ${_pin_text})")

    # Issue 1546 — the store holds this tool, but not at the pin. Those copies
    # are NOT used (the store rung is pinned-only), and saying so is the
    # difference between "you have no toolchain" and "you have the wrong one".
    get_property(_stranded GLOBAL PROPERTY "_NROS_CT_STRANDED_${_A_TOOL}")
    if(NOT "${_stranded}" STREQUAL "")
        string(REPLACE ";" ", " _stranded_text "${_stranded}")
        # History: issue 1546.
        message(NOTICE
            "nano-ros: the SDK store has ${_A_TOOL} ${_stranded_text} but NOT the pinned "
            "${_pin_ver} — those are not used.\n"
            "          The store is shared between checkouts and the pin is per-checkout, so\n"
            "          only <store>/${_A_TOOL}/<pin> counts. Provision the pin:\n"
            "              nros setup --tool ${_A_TOOL}")
    endif()

    # ---------------------------------------------------------------------
    # A BUILD TREE ALREADY LOCKED TO A DIFFERENT COMPILER.
    #
    # This is issue 1117 reappearing one level up, and it is worse than the
    # original because the line above is then a LIE. CMake bakes the chosen
    # compiler into `CMakeFiles/<ver>/CMakeCXXCompiler.cmake` on the first
    # configure and reloads it on every later one; the toolchain file's plain
    # `set(CMAKE_C_COMPILER …)` is a NORMAL variable and does not displace it.
    # Measured on the tree that found 1117: after this module landed, a
    # re-configure of the existing build dir printed
    #     nano-ros: arm-none-eabi-gcc 13.2.1 via SDK store …
    # while every object in that directory was still being compiled by
    # /usr/bin/arm-none-eabi-g++ 10.3.1, with no error from CMake at all.
    #
    # On a re-configure the persisted value is already in scope when the
    # toolchain file is read (it is empty on a first configure), so the
    # disagreement is detectable exactly here.
    #
    # FATAL, and this is one of the two states where "use a fresh build
    # directory" is the honest answer rather than the `rm -rf` antipattern:
    # CMake itself declares a compiler change unrecoverable in place, and no
    # dependency edge can express it.
    _nros_ct_refuse_changed_compiler(C "${_A_PREFIX}-gcc" CXX "${_A_PREFIX}-g++"
                                     ORIGIN "${_A_ORIGIN}" OVERRIDE_VAR "${_A_OVERRIDE_VAR}"
                                     REMEDY "${_remedy}")

    if("${_A_ORIGIN}" STREQUAL "NOT FOUND")
        message(FATAL_ERROR
            "nano-ros: no ${_A_TOOL} found.\n"
            "  Provision the pinned one:  nros setup --tool ${_A_TOOL}\n"
            "  Or point at your own:      ${_remedy}\n"
            "                             (the same name works as an environment variable)")
    endif()

    # Off-pin is SUPPORTED and stays supported — it is told, not refused.
    # NOTICE rather than STATUS so it survives a build log: this is the
    # sentence whose absence cost issue 1113 two wrong diagnoses.
    if(NOT "${_A_ORIGIN}" STREQUAL "SDK store")
        if(_A_ORIGIN MATCHES "^override ")
            set(_why "you selected it explicitly")
        else()
            set(_why "the documented system-toolchain fallback")
        endif()
        message(NOTICE
            "nano-ros: ${_A_TOOL} is UNPINNED — ${_ver} from ${_A_ORIGIN}, not the SDK store.\n"
            "          This tree pins ${_pin_text}, per nros-sdk-index.toml.\n"
            "          Supported (${_why}); this is a notice, not an error.\n"
            "          To use the pin instead:  nros setup --tool ${_A_TOOL}")
    endif()

    if(_ver MATCHES "^([0-9]+)")
        set(_major "${CMAKE_MATCH_1}")
        if(_major LESS NROS_CROSS_GCC_FLOOR_MAJOR)
            # Issue 1936 — the C++ refusal, raised by `nano_ros_entry` when the
            # image turns out to be C++. Worded HERE so the floor, the pin and
            # the knob are named by the module that resolved them.
            string(CONCAT _below_floor
                "${_A_TOOL} ${_ver} (via ${_A_ORIGIN}) is below the C++ floor of "
                "GCC ${NROS_CROSS_GCC_FLOOR_MAJOR}.\n"
                "  Its newlib libstdc++ declares no `std::this_thread` (GCC 10 guards it on\n"
                "  gthreads, which a bare-metal build lacks), so ordinary ROS 2 C++ — the\n"
                "  rclcpp-compat surface — fails to compile with\n"
                "      error: 'std::this_thread' has not been declared\n"
                "  (issue 1936). Refused at configure instead of mid-build.\n"
                "  Fix:  nros setup --tool ${_A_TOOL}      (installs the pinned ${_pin_text})\n"
                "  Or:   ${_remedy}   (any GCC >= "
                "${NROS_CROSS_GCC_FLOOR_MAJOR}, also honoured as an env var)\n"
                "  A C-only image is not refused (it gets the warning above).")
            set_property(GLOBAL PROPERTY _NROS_CT_BELOW_FLOOR "${_below_floor}")
            # WARNING and not FATAL_ERROR — see the floor's own comment above.
            # The text quotes the error the user is ABOUT to get, because the
            # whole cost of issue 1117 was that the error, when it arrived, did
            # not name its cause and looked like a nano-ros bug.
            # History: issues 1117, 1113.
            message(WARNING
                "nano-ros: ${_A_TOOL} ${_ver} (via ${_A_ORIGIN}) is below the floor of "
                "GCC ${NROS_CROSS_GCC_FLOOR_MAJOR}.\n"
                "  It CANNOT compile the C++ entry TU nano-ros generates. If this image has a\n"
                "  C++ entry, the build will fail later with\n"
                "      error: C99 designator '<member>' outside aggregate initializer\n"
                "  in *_entry_nros_main_generated.cpp. THAT ERROR IS THIS — a GCC ${_major} C++\n"
                "  frontend limitation, not a codegen bug. Raising -std= does NOT help: GCC 10 rejects it at\n"
                "  c++14, c++17 and c++20 alike, and GCC 11+ accepts it at all three.\n"
                "  Fix:  nros setup --tool ${_A_TOOL}      (installs ${_pin_text})\n"
                "  Or:   ${_remedy}   (also honoured as an env var)")
        endif()
    endif()
endfunction()

# ---------------------------------------------------------------------------
# A LICENCE-GATED COMPILER (phase-575 W3): a `[gated.<name>]` row nano-ros never
# fetches, TI Arm Clang the first. There is no ladder to resolve: the user's
# own install, named by ROOT_VAR, is the only rung, and a toolchain file that
# finds none refuses. What issue 1117 asks of every cross build still holds:
# the configure says which compiler it used, where from, and what the index
# states. Same line shape as nros_cross_toolchain_report's.
#
#   nros_gated_toolchain_report(TOOL <gated name> ROOT_VAR <VAR>
#                               COMPILER <path to the C compiler>)
function(nros_gated_toolchain_report)
    cmake_parse_arguments(_A "" "TOOL;ROOT_VAR;COMPILER" "" ${ARGN})
    get_property(_in_try_compile GLOBAL PROPERTY IN_TRY_COMPILE)
    if(_in_try_compile)
        return()
    endif()
    string(MAKE_C_IDENTIFIER "${_A_TOOL}" _memo)
    get_property(_seen GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}")
    if(_seen)
        return()
    endif()
    set_property(GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}" TRUE)

    set(_ver "unknown")
    execute_process(COMMAND "${_A_COMPILER}" --version
                    OUTPUT_VARIABLE _ver_out RESULT_VARIABLE _rc ERROR_QUIET)
    if(_rc EQUAL 0 AND _ver_out MATCHES "^([^\n]*)")
        set(_ver "${CMAKE_MATCH_1}")
    endif()

    set(_stated "no [gated.${_A_TOOL}] in nros-sdk-index.toml")
    set(_index "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/../../nros-sdk-index.toml")
    if(EXISTS "${_index}")
        file(READ "${_index}" _txt)
        string(REPLACE "." "\\." _tool_re "${_A_TOOL}")
        string(REGEX MATCH "\n\\[gated\\.${_tool_re}\\]\n(([^\n\\[][^\n]*)?\n)*" _sec "\n${_txt}")
        if(_sec MATCHES "\nversion[ \t]*=[ \t]*\"([^\"]*)\"")
            set(_stated "index states ${CMAKE_MATCH_1}, licence-gated, never fetched")
        endif()
    endif()
    message(STATUS
        "nano-ros: ${_A_TOOL} \"${_ver}\" via ${_A_ROOT_VAR}=${${_A_ROOT_VAR}} — "
        "${_A_COMPILER} (${_stated})")
endfunction()

# ---------------------------------------------------------------------------
# A ZIG-DRIVEN CROSS TOOLCHAIN (RFC-0144 D1): a cross Linux board whose C and
# C++ compile with the provisioned zig, or with a GCC the user names. Two
# rungs, in order:
#
#   1. OVERRIDE_VAR, a GCC prefix (`/path/bin/<prefix>`, so `<prefix>-gcc`
#      exists): a vendor's musl gcc. The cache entry or the environment
#      variable of the same name.
#   2. The SDK store's `[tool.<TOOL>]` at the PINNED version only:
#      `<store>/<TOOL>/<pin>/bin/zig-cc`, `zig-c++`, `zig-ar` (the dist's
#      one-word entry points; a two-word CC loses its second word).
#
# There is NO PATH rung. The GCC helper's would find a stray
# `<prefix>-gcc` on PATH ahead of the pin, and a zig on PATH is a different
# zig from the one the index pins.
#
#   nros_zig_toolchain_resolve(TOOL <tool> OVERRIDE_VAR <NROS_..._PREFIX>
#                              OUT_CC <var> OUT_CXX <var> OUT_AR <var>
#                              OUT_ORIGIN <var>)
#
# OUT_ORIGIN is `override <VAR>`, `SDK store` or `NOT FOUND`.
function(nros_zig_toolchain_resolve)
    cmake_parse_arguments(_A "" "TOOL;OVERRIDE_VAR;OUT_CC;OUT_CXX;OUT_AR;OUT_ORIGIN" "" ${ARGN})
    set(_ov "")
    if(DEFINED ${_A_OVERRIDE_VAR} AND NOT "${${_A_OVERRIDE_VAR}}" STREQUAL "")
        set(_ov "${${_A_OVERRIDE_VAR}}")
    elseif(DEFINED ENV{${_A_OVERRIDE_VAR}} AND NOT "$ENV{${_A_OVERRIDE_VAR}}" STREQUAL "")
        set(_ov "$ENV{${_A_OVERRIDE_VAR}}")
    endif()
    if(NOT "${_ov}" STREQUAL "")
        set(${_A_OUT_CC} "${_ov}-gcc" PARENT_SCOPE)
        set(${_A_OUT_CXX} "${_ov}-g++" PARENT_SCOPE)
        set(${_A_OUT_AR} "${_ov}-ar" PARENT_SCOPE)
        set(${_A_OUT_ORIGIN} "override ${_A_OVERRIDE_VAR}" PARENT_SCOPE)
        return()
    endif()
    _nros_ct_store_root(_store_root)
    nros_sdk_pin("${_A_TOOL}" _pin_ver _pin_upstream)
    set(_bin "${_store_root}/${_A_TOOL}/${_pin_ver}/bin")
    if(NOT "${_pin_ver}" STREQUAL "" AND EXISTS "${_bin}/zig-cc")
        set(${_A_OUT_CC} "${_bin}/zig-cc" PARENT_SCOPE)
        set(${_A_OUT_CXX} "${_bin}/zig-c++" PARENT_SCOPE)
        set(${_A_OUT_AR} "${_bin}/zig-ar" PARENT_SCOPE)
        set(${_A_OUT_ORIGIN} "SDK store" PARENT_SCOPE)
        return()
    endif()
    set(${_A_OUT_CC} "zig-cc" PARENT_SCOPE)
    set(${_A_OUT_CXX} "zig-c++" PARENT_SCOPE)
    set(${_A_OUT_AR} "zig-ar" PARENT_SCOPE)
    set(${_A_OUT_ORIGIN} "NOT FOUND" PARENT_SCOPE)
endfunction()

# The provenance line for nros_zig_toolchain_resolve, plus what every report
# owes: NOT FOUND is refused, a build tree locked to another compiler is
# refused, and an override GCC below the C++ floor is recorded for the C++
# entry's refusal (issue 1936), as nros_cross_toolchain_report records one.
#
#   nros_zig_toolchain_report(TOOL <tool> CC <cc> CXX <c++> ORIGIN <origin>
#                             OVERRIDE_VAR <NROS_..._PREFIX>)
function(nros_zig_toolchain_report)
    cmake_parse_arguments(_A "" "TOOL;CC;CXX;ORIGIN;OVERRIDE_VAR" "" ${ARGN})
    get_property(_in_try_compile GLOBAL PROPERTY IN_TRY_COMPILE)
    if(_in_try_compile)
        return()
    endif()
    string(MAKE_C_IDENTIFIER "${_A_TOOL}" _memo)
    get_property(_seen GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}")
    if(_seen)
        return()
    endif()
    set_property(GLOBAL PROPERTY "_NROS_CT_REPORTED_${_memo}" TRUE)

    nros_sdk_pin("${_A_TOOL}" _pin_ver _pin_upstream)
    set(_pin_text "unknown — no [tool.${_A_TOOL}] in nros-sdk-index.toml")
    if(NOT "${_pin_upstream}" STREQUAL "")
        set(_pin_text "${_pin_upstream}, store package ${_pin_ver}")
    elseif(NOT "${_pin_ver}" STREQUAL "")
        set(_pin_text "${_pin_ver}")
    endif()

    if("${_A_ORIGIN}" STREQUAL "NOT FOUND")
        message(FATAL_ERROR
            "nano-ros: no ${_A_TOOL} found (this board's C and C++ compile with it).\n"
            "  Provision the pinned one:  nros setup --tool ${_A_TOOL}\n"
            "  Or name a GCC of your own: -D${_A_OVERRIDE_VAR}=/path/to/bin/<prefix>\n"
            "                             (the same name works as an environment variable)")
    endif()

    set(_ver "unknown")
    if(_A_ORIGIN MATCHES "^override ")
        set(_what "GCC")
        execute_process(COMMAND "${_A_CC}" -dumpfullversion
                        OUTPUT_VARIABLE _ver_out RESULT_VARIABLE _rc
                        OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
    else()
        set(_what "${_A_TOOL}")
        get_filename_component(_bin "${_A_CC}" DIRECTORY)
        execute_process(COMMAND "${_bin}/zig" version
                        OUTPUT_VARIABLE _ver_out RESULT_VARIABLE _rc
                        OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
    endif()
    if(_rc EQUAL 0 AND NOT "${_ver_out}" STREQUAL "")
        set(_ver "${_ver_out}")
    endif()
    message(STATUS
        "nano-ros: ${_what} ${_ver} via ${_A_ORIGIN} — ${_A_CC} (${_A_TOOL} pin ${_pin_text})")

    _nros_ct_refuse_changed_compiler(C "${_A_CC}" CXX "${_A_CXX}"
                                     ORIGIN "${_A_ORIGIN}" OVERRIDE_VAR "${_A_OVERRIDE_VAR}")

    if(_A_ORIGIN MATCHES "^override " AND _ver MATCHES "^([0-9]+)")
        set(_major "${CMAKE_MATCH_1}")
        if(_major LESS NROS_CROSS_GCC_FLOOR_MAJOR)
            string(CONCAT _below_floor
                "GCC ${_ver} (via ${_A_ORIGIN}) is below the C++ floor of "
                "GCC ${NROS_CROSS_GCC_FLOOR_MAJOR}.\n"
                "  It cannot compile the C++ nano-ros generates, so a C++\n"
                "  entry is refused at configure instead of mid-build.\n"
                "  Fix:  unset ${_A_OVERRIDE_VAR} to build with the pinned ${_A_TOOL}\n"
                "        (${_pin_text}, from nros setup --tool ${_A_TOOL}),\n"
                "  Or:   -D${_A_OVERRIDE_VAR}=/path/to/bin/<prefix> naming a GCC >= "
                "${NROS_CROSS_GCC_FLOOR_MAJOR}.\n"
                "  A C-only image is not refused.")
            set_property(GLOBAL PROPERTY _NROS_CT_BELOW_FLOOR "${_below_floor}")
            message(WARNING "nano-ros: ${_below_floor}")
        endif()
    endif()
endfunction()

# phase-578 W8.b (RFC-0137 D3) -- archives whose bytes do not depend on when
# or by whom they were built. GNU `ar` writes each member's mtime, uid, gid and
# mode into the archive header unless given `D`. Measured: two builds of the
# mps2-an385-freertos C talker produced lwIP archives whose 40 objects were
# byte-identical and whose archives differed, in the member headers alone. A
# prebuilt archive the weekly comparison rebuilds must match byte for byte, so
# the rule writes zeroes instead (`ar D`, `ranlib -D`). The objects are
# untouched; only the header fields change.
#
# For a GNU binutils `ar` (every toolchain file that calls this). TI's
# `tiarmar` is LLVM's archiver, which is deterministic by default. A plain
# variable, not a cache entry: CMake reads these rule variables after the
# toolchain file, and `try_compile` re-reads the file.
macro(nros_deterministic_archives)
    foreach(_nros_da_lang C CXX ASM)
        set(CMAKE_${_nros_da_lang}_ARCHIVE_CREATE "<CMAKE_AR> qcD <TARGET> <LINK_FLAGS> <OBJECTS>")
        set(CMAKE_${_nros_da_lang}_ARCHIVE_APPEND "<CMAKE_AR> qD <TARGET> <LINK_FLAGS> <OBJECTS>")
        set(CMAKE_${_nros_da_lang}_ARCHIVE_FINISH "<CMAKE_RANLIB> -D <TARGET>")
    endforeach()
endmacro()
