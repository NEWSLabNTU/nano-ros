#!/usr/bin/env bash
# check-zephyr-programs — the rules in `cmake/NanoRosZephyrPrograms.cmake`
# (#6000): several programs from one Zephyr owned-entry package, one sysbuild
# image each. Run under `cmake -P`, with Zephyr's two entry points stubbed:
#
#   ExternalZephyrProject_Add  records the images the hook adds;
#   zephyr_get(<var> SYSBUILD LOCAL)
#                              resolves as Zephyr's does for an image: the
#                              image's own `<image>_<var>`, else, for the
#                              default (main) image only, the global `<var>`.
#
# What each row guards:
#   * the program selector;
#   * the hook is a strict NO-OP without a programs list: no image added, no
#     cache entry written (a sysbuild build that merely includes the nano-ros
#     module -- one using mcuboot -- must be unchanged);
#   * each child image is handed its own program and its own copy of every
#     carrier, and nothing under another image's name;
#   * an image imports exactly the carriers this run listed: a value set for
#     ANOTHER image does not leak in, and an entry left in the sysbuild cache
#     by an earlier configure (not on the list) is not imported.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
MODULE="$ROOT/cmake/NanoRosZephyrPrograms.cmake"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# The stubs, before the module.
cat > "$tmp/stubs.cmake" <<'EOF'
function(ExternalZephyrProject_Add)
    cmake_parse_arguments(A "" "APPLICATION;SOURCE_DIR" "" ${ARGN})
    if(STUB_NO_IMAGES)
        message(FATAL_ERROR "the hook added an image (`${A_APPLICATION}`) with no programs list")
    endif()
    set_property(GLOBAL APPEND PROPERTY STUB_IMAGES "${A_APPLICATION}")
endfunction()
# Zephyr's lookup for an image: STUB_IMAGE names it, STUB_MAIN says whether it
# is the default image; the sysbuild cache is the `SB_<name>` variables.
function(zephyr_get var)
    set(${var} PARENT_SCOPE)
    if(DEFINED SB_${STUB_IMAGE}_${var})
        set(${var} "${SB_${STUB_IMAGE}_${var}}" PARENT_SCOPE)
    elseif(STUB_MAIN AND DEFINED SB_${var})
        set(${var} "${SB_${var}}" PARENT_SCOPE)
    elseif(DEFINED CACHE{${var}})
        # As Zephyr's does, the lookup falls back to the image's OWN cache,
        # which a reused build dir carries over from the last configure.
        set(${var} "$CACHE{${var}}" PARENT_SCOPE)
    endif()
endfunction()
macro(want _what _got _expected)
    if(NOT "${_got}" STREQUAL "${_expected}")
        message(FATAL_ERROR "${_what}: got `${_got}`, expected `${_expected}`")
    endif()
endmacro()
EOF

fail=0
# row <label> <want: accept|refuse> <cmake body> [module file]
row() {
    local label="$1" want="$2" body="$3" module="${4:-$MODULE}" got rc=0
    printf 'include("%s")\ninclude("%s")\n%s\n' "$tmp/stubs.cmake" "$module" "$body" > "$tmp/t.cmake"
    cmake -P "$tmp/t.cmake" > "$tmp/out" 2>&1 || rc=$?
    if [ "$rc" -eq 0 ]; then got=accept; else got=refuse; fi
    if [ "$got" = "$want" ]; then
        echo "  ok    $label: $got"
    else
        echo "  FAIL  $label: wanted $want, got $got" >&2
        sed 's/^/        /' "$tmp/out" >&2
        fail=1
    fi
}

rows() {
    local m="${1:-$MODULE}"
    row "selector: no program named builds every one" accept '
        nros_zephyr_program_selected(a s)
        want("selected" "${s}" TRUE)' "$m"
    row "selector: the image's own program" accept '
        set(NROS_ZEPHYR_PROGRAM a)
        nros_zephyr_program_selected(a s)
        want("selected" "${s}" TRUE)' "$m"
    row "selector: another image's program is skipped" accept '
        set(NROS_ZEPHYR_PROGRAM a)
        nros_zephyr_program_selected(b s)
        want("selected" "${s}" FALSE)' "$m"
    row "hook: no programs list is a strict no-op" accept '
        set(STUB_NO_IMAGES TRUE)
        set(NROS_X x)
        set(EXTRA_CONF_FILE e.conf)
        get_cmake_property(before CACHE_VARIABLES)
        nros_sysbuild_add_programs(pkg)
        get_cmake_property(after CACHE_VARIABLES)
        want("cache entries" "${after}" "${before}")' "$m"
    row "hook: each image its program, each child its carriers" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b;c")
        set(NROS_SYSBUILD_CARRIERS "NROS_X;NROS_Y")
        set(NROS_X x)
        set(NROS_Y y)
        set(NROS_NOT_LISTED z)
        set(EXTRA_CONF_FILE e.conf)
        nros_sysbuild_add_programs(pkg)
        get_property(images GLOBAL PROPERTY STUB_IMAGES)
        want("images added" "${images}" "b;c")
        want("default program" "$CACHE{pkg_NROS_ZEPHYR_PROGRAM}" a)
        want("b program" "$CACHE{b_NROS_ZEPHYR_PROGRAM}" b)
        want("c program" "$CACHE{c_NROS_ZEPHYR_PROGRAM}" c)
        want("b carrier" "$CACHE{b_NROS_X}" x)
        want("c carrier" "$CACHE{c_NROS_Y}" y)
        want("b conf" "$CACHE{b_EXTRA_CONF_FILE}" e.conf)
        want("b list" "$CACHE{b_NROS_SYSBUILD_CARRIERS}" "NROS_X;NROS_Y")
        if(DEFINED CACHE{b_NROS_NOT_LISTED})
            message(FATAL_ERROR "a variable not on the list was handed to an image")
        endif()
        if(DEFINED CACHE{pkg_NROS_X})
            message(FATAL_ERROR "the default image was handed a copy it reads globally")
        endif()' "$m"
    row "hook: one program is not a sysbuild build" refuse '
        set(NROS_ZEPHYR_PROGRAMS a)
        nros_sysbuild_add_programs(pkg)' "$m"
    row "hook: a program named like the package dir" refuse '
        set(APP_DIR /pkg)
        set(NROS_ZEPHYR_PROGRAMS "a;pkg")
        nros_sysbuild_add_programs(pkg)' "$m"
    row "import: a child takes its own, not another image's or a stale one" accept '
        set(SYSBUILD TRUE)
        set(STUB_IMAGE b)
        set(SB_b_NROS_ZEPHYR_PROGRAM b)
        set(SB_b_NROS_SYSBUILD_CARRIERS NROS_X)
        set(SB_b_NROS_X own)
        set(SB_c_NROS_X leaked)
        set(SB_NROS_X global)
        set(SB_b_NROS_STALE stale)
        set(SB_NROS_STALE stale)
        nros_sysbuild_import_carriers()
        want("program" "$CACHE{NROS_ZEPHYR_PROGRAM}" b)
        want("carrier" "$CACHE{NROS_X}" own)
        if(DEFINED NROS_STALE OR DEFINED CACHE{NROS_STALE})
            message(FATAL_ERROR "a cache entry not on this run'"'"'s list was imported")
        endif()' "$m"
    row "import: the default image reads the globals" accept '
        set(SYSBUILD TRUE)
        set(STUB_IMAGE pkg)
        set(STUB_MAIN TRUE)
        set(SB_pkg_NROS_ZEPHYR_PROGRAM a)
        set(SB_NROS_SYSBUILD_CARRIERS NROS_X)
        set(SB_NROS_X global)
        set(SB_c_NROS_X leaked)
        nros_sysbuild_import_carriers()
        want("program" "$CACHE{NROS_ZEPHYR_PROGRAM}" a)
        want("carrier" "$CACHE{NROS_X}" global)' "$m"
    row "import: a carrier passed empty is cached empty, as a plain build" accept '
        set(SYSBUILD TRUE)
        set(STUB_IMAGE b)
        set(SB_b_NROS_ZEPHYR_PROGRAM b)
        set(SB_b_NROS_SYSBUILD_CARRIERS NROS_EMPTY)
        nros_sysbuild_import_carriers()
        if(NOT DEFINED CACHE{NROS_EMPTY})
            message(FATAL_ERROR "a listed carrier passed empty is not cached")
        endif()
        want("empty carrier" "$CACHE{NROS_EMPTY}" "")' "$m"
    row "import: a sysbuild build nano-ros did not start imports nothing" accept '
        set(SYSBUILD TRUE)
        set(STUB_IMAGE mcuboot)
        set(STUB_MAIN TRUE)
        set(SB_NROS_SYSBUILD_CARRIERS NROS_X)
        set(SB_NROS_X x)
        get_cmake_property(before CACHE_VARIABLES)
        nros_sysbuild_import_carriers()
        get_cmake_property(after CACHE_VARIABLES)
        want("cache entries" "${after}" "${before}")' "$m"
    row "reuse: an emptied list unsets what the last configure wrote" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b")
        set(NROS_SYSBUILD_CARRIERS NROS_X)
        set(NROS_X x)
        nros_sysbuild_add_programs(pkg)
        set(NROS_ZEPHYR_PROGRAMS "")
        set(STUB_NO_IMAGES TRUE)
        nros_sysbuild_add_programs(pkg)
        foreach(n pkg_NROS_ZEPHYR_PROGRAM b_NROS_ZEPHYR_PROGRAM b_NROS_X b_NROS_SYSBUILD_CARRIERS _NROS_SYSBUILD_WRITTEN)
            if(DEFINED CACHE{${n}})
                message(FATAL_ERROR "`${n}` outlived the configure that wrote it")
            endif()
        endforeach()' "$m"
    row "reuse: a shrunk list unsets the dropped image" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b;c")
        set(NROS_SYSBUILD_CARRIERS NROS_X)
        set(NROS_X x)
        nros_sysbuild_add_programs(pkg)
        set(NROS_ZEPHYR_PROGRAMS "a;b")
        nros_sysbuild_add_programs(pkg)
        want("b program" "$CACHE{b_NROS_ZEPHYR_PROGRAM}" b)
        if(DEFINED CACHE{c_NROS_ZEPHYR_PROGRAM} OR DEFINED CACHE{c_NROS_X})
            message(FATAL_ERROR "the dropped image kept its entries")
        endif()' "$m"
    row "per-image: a value the user set for one image is kept, then and on reconfigure" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b")
        set(NROS_SYSBUILD_CARRIERS "")
        set(EXTRA_CONF_FILE global.conf)
        set(b_EXTRA_CONF_FILE user.conf CACHE STRING "-D by hand")
        nros_sysbuild_add_programs(pkg)
        want("first configure" "$CACHE{b_EXTRA_CONF_FILE}" user.conf)
        nros_sysbuild_add_programs(pkg)
        want("reconfigure" "$CACHE{b_EXTRA_CONF_FILE}" user.conf)' "$m"
    row "per-image: a -D that replaces one of our copies later is kept" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b")
        set(NROS_SYSBUILD_CARRIERS NROS_X)
        set(NROS_X x)
        nros_sysbuild_add_programs(pkg)
        want("ours" "$CACHE{b_NROS_X}" x)
        set(b_NROS_X user CACHE STRING "-D by hand" FORCE)
        nros_sysbuild_add_programs(pkg)
        want("the user replaced ours" "$CACHE{b_NROS_X}" user)' "$m"
    row "per-image: our own copy still follows a changed value" accept '
        set(APP_DIR /app)
        set(NROS_ZEPHYR_PROGRAMS "a;b")
        set(NROS_SYSBUILD_CARRIERS NROS_X)
        set(NROS_X x)
        nros_sysbuild_add_programs(pkg)
        set(NROS_X y)
        nros_sysbuild_add_programs(pkg)
        want("ours, updated" "$CACHE{b_NROS_X}" y)' "$m"
    row "reuse: a dropped carrier and an emptied one, then no program" accept '
        set(SYSBUILD TRUE)
        set(STUB_IMAGE b)
        set(SB_b_NROS_ZEPHYR_PROGRAM b)
        set(SB_b_NROS_SYSBUILD_CARRIERS "NROS_KEPT;NROS_DROPPED;NROS_EMPTIED")
        set(SB_b_NROS_KEPT k)
        set(SB_b_NROS_DROPPED old)
        set(SB_b_NROS_EMPTIED filled)
        nros_sysbuild_import_carriers()
        want("first run" "$CACHE{NROS_EMPTIED}" filled)
        # Second configure of the same image: one carrier dropped from the
        # list, one passed empty (an empty value reaches no image).
        set(SB_b_NROS_SYSBUILD_CARRIERS "NROS_KEPT;NROS_EMPTIED")
        unset(SB_b_NROS_EMPTIED)
        nros_sysbuild_import_carriers()
        want("kept" "$CACHE{NROS_KEPT}" k)
        want("emptied" "$CACHE{NROS_EMPTIED}" "")
        if(DEFINED CACHE{NROS_DROPPED})
            message(FATAL_ERROR "a carrier dropped from the list kept its old value")
        endif()
        # Third: no program named at all.
        unset(SB_b_NROS_ZEPHYR_PROGRAM)
        nros_sysbuild_import_carriers()
        foreach(n NROS_ZEPHYR_PROGRAM NROS_KEPT NROS_EMPTIED _NROS_SYSBUILD_IMPORTED)
            if(DEFINED CACHE{${n}})
                message(FATAL_ERROR "`${n}` outlived a configure that names no program")
            endif()
        endforeach()' "$m"
    row "import: outside sysbuild, nothing" accept '
        set(STUB_IMAGE b)
        set(SB_b_NROS_ZEPHYR_PROGRAM b)
        nros_sysbuild_import_carriers()
        if(DEFINED NROS_ZEPHYR_PROGRAM)
            message(FATAL_ERROR "imported outside sysbuild")
        endif()' "$m"
}

rows

# The negative control, on every run: an import that ignores the run's list
# (taking every name it is asked about) must fail the stale row, and a hook
# that drops its no-op guard must fail the no-op row. Without it, a harness
# that could not tell a pass from a failure would print `ok` throughout.
selftest() {
    local saved=$fail broken="$tmp/broken.cmake"
    sed -e 's/foreach(_var IN LISTS NROS_SYSBUILD_CARRIERS)$/foreach(_var IN ITEMS ${NROS_SYSBUILD_CARRIERS} NROS_STALE)/' \
        -e 's/if(NOT DEFINED NROS_ZEPHYR_PROGRAMS OR "${NROS_ZEPHYR_PROGRAMS}" STREQUAL "")/if(FALSE)/' \
        "$MODULE" > "$broken"
    if cmp -s "$broken" "$MODULE"; then
        echo "  FAIL  selftest: the mutation no longer applies to the module" >&2
        fail=1
        return
    fi
    fail=0
    rows "$broken" > /dev/null 2>&1 || true
    if [ "$fail" -eq 0 ]; then
        echo "  FAIL  selftest: a module that imports stale entries and adds images unasked passed" >&2
        fail=1
    else
        echo "  ok    selftest: a broken module fails its rows"
        fail=$saved
    fi
}
selftest

if [ "$fail" -ne 0 ]; then
    echo "check-zephyr-programs: FAIL" >&2
    exit 1
fi
echo "check-zephyr-programs: OK (18 rows over NanoRosZephyrPrograms.cmake)"
