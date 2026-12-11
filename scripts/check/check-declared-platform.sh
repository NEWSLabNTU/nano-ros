#!/usr/bin/env bash
# check-declared-platform — the configure-time refusal in
# `cmake/NanoRosDeclaredPlatform.cmake` (#6351), one row per road.
#
# `nros build` states the image's platform (`-DNROS_DECLARED_PLATFORM`) on the
# west road and on the cmake road, leaf and workspace, and the package's
# configure must resolve the same platform family. The bug this guards: an
# owned entry on a Zephyr image whose CMakeLists has no `find_package(Zephyr)`
# was configured by west as a host build, with no error. Each road's agreeing
# and disagreeing cases are rows here, so a check that stopped refusing (or
# started refusing a variant spelling like `freertos_armcm3`) fails.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
# shellcheck source=scripts/lib/grep-q.sh
. "$ROOT/scripts/lib/grep-q.sh"
CHECK="$ROOT/cmake/NanoRosDeclaredPlatform.cmake"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail=0
# row <road> <label> <want: accept|refuse> <declared, or - for none> <configured> [text a refusal must name] [check file]
row() {
    local road="$1" label="$2" want="$3" declared="$4" configured="$5" text="${6:-}"
    local check="${7:-$CHECK}" got rc=0
    {
        if [ "$declared" != "-" ]; then
            printf 'set(NROS_DECLARED_PLATFORM "%s")\n' "$declared"
        fi
        printf 'include("%s")\n' "$check"
        printf 'nros_check_declared_platform("%s" "find_package(nano_ros) in `pkg`")\n' "$configured"
    } > "$tmp/t.cmake"
    cmake -P "$tmp/t.cmake" > "$tmp/out" 2>&1 || rc=$?
    if [ "$rc" -eq 0 ]; then got=accept; else got=refuse; fi
    local named=0
    if [ -n "$text" ]; then
        nros_grep_q -F -- "$text" "$tmp/out" || named=$?
        if [ "$named" -ge 2 ]; then
            echo "  FAIL  [$road] $label: could not read the configure's output" >&2
            fail=1
            return
        fi
    fi
    if [ "$got" = "$want" ] && [ "$named" -eq 0 ]; then
        echo "  ok    [$road] $label: $got"
    else
        echo "  FAIL  [$road] $label: wanted $want${text:+ naming '$text'}, got $got" >&2
        sed 's/^/        /' "$tmp/out" >&2
        fail=1
    fi
}

rows() {
    local check="${1:-$CHECK}"
    row west  "a Zephyr app on a Zephyr image"            accept zephyr zephyr "" "$check"
    row west  "a host configure on a Zephyr image"        refuse zephyr posix "find_package(Zephyr" "$check"
    row cmake "freertos, a variant spelling"              accept freertos freertos_armcm3 "" "$check"
    row cmake "threadx-linux against threadx_linux"       accept threadx-linux threadx_linux "" "$check"
    row cmake "nuttx, a variant spelling"                 accept nuttx nuttx_armv7a "" "$check"
    row cmake "posix"                                     accept posix posix "" "$check"
    row cmake "bare-metal against baremetal"              accept bare-metal baremetal "" "$check"
    row cmake "stm32 selects the bare-metal platform"     accept stm32 baremetal "" "$check"
    row cmake "a bare-metal image configured as posix"    refuse bare-metal posix "\`posix\`" "$check"
    row cmake "a freertos image configured as posix"      refuse freertos posix "\`posix\`" "$check"
    row cmake "a Zephyr app on a posix image"             refuse posix zephyr "find_package(Zephyr)" "$check"
    row any   "a configure nros build did not start"      accept - posix "" "$check"
}

rows

# The negative control, on every run: a check whose refusal was downgraded to
# a STATUS line must make a `refuse` row FAIL. Without it, a harness that could
# not tell a refusal from an acceptance would print twelve `ok`s.
selftest() {
    local saved=$fail
    fail=0
    sed 's/message(FATAL_ERROR/message(STATUS/' "$CHECK" > "$tmp/downgraded.cmake"
    rows "$tmp/downgraded.cmake" > /dev/null 2>&1 || true
    if [ "$fail" -eq 0 ]; then
        echo "  FAIL  selftest: a check that never refuses passed every row" >&2
        fail=1
    else
        echo "  ok    selftest: a check that never refuses fails the refuse rows"
        fail=$saved
    fi
}
selftest

if [ "$fail" -ne 0 ]; then
    echo "check-declared-platform: FAIL" >&2
    exit 1
fi
echo "check-declared-platform: OK (12 rows over NanoRosDeclaredPlatform.cmake, west and cmake roads)"
