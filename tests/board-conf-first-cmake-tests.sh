#!/usr/bin/env bash
# tests/board-conf-first-cmake-tests.sh -- #6107, the buildless half.
#
# `zephyr/cmake/nros_board_conf_first.cmake` puts a board package's Kconfig
# fragments AHEAD of the application's CONF_FILE by taking Zephyr's
# `pre_dt_board` step. `tests/zephyr-board-conf-order-tests.sh` measures the
# merged `.config` on a real Zephyr; this pins, with `cmake -P` and no Zephyr,
# what that test's board (native_sim, which ships no `pre_dt_board.cmake`)
# cannot reach:
#
#   B1  the merge: board files first, the application's after, a board file
#       the application already names left where it put it
#   B2  install + apply: CONF_FILE gets the board files first, the board's own
#       `pre_dt_board.cmake` still runs, the step is recorded
#   B3  install twice does not wrap the step in itself
#   B4  a board's missing `pre_dt_board.cmake` is optional, as in Zephyr
#   B5  a conf list that never reached CONF_FILE stops the configure
#   B6  a NROS_BOARD_CONF_FILE entry that is not a file stops the configure
#   B7  the module wires both calls (modules.cmake installs, CMakeLists checks)
#   B8  Zephyr's "too late" watch stays quiet for the step's own set and still
#       fires for any other
#   B9  the board's devicetree overlay goes ahead of the application's
#       discovered DTC_OVERLAY_FILE (#6121), and a list that never got there
#       stops the configure
#
# Usage: ./tests/board-conf-first-cmake-tests.sh

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
STEP="$ROOT/zephyr/cmake/nros_board_conf_first.cmake"
APPLY="$ROOT/zephyr/cmake/nros_board_conf_first_apply.cmake"
for f in "$STEP" "$APPLY"; do
    [ -f "$f" ] || {
        echo "FAIL: $f is missing" >&2
        exit 1
    }
done
command -v cmake >/dev/null 2>&1 || {
    echo "FAIL: cmake is not on PATH -- this test cannot report a verdict without it" >&2
    exit 1
}

# shellcheck source=../scripts/lib/grep-q.sh
. "$ROOT/scripts/lib/grep-q.sh"

mkdir -p "$ROOT/tmp"
WORK="$(mktemp -d "$ROOT/tmp/board-conf-first.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

fail=0
pass() { echo "  ok   $1"; }
bad() {
    echo "  FAIL $1" >&2
    fail=1
}
# A script that must SUCCEED; its FATAL_ERRORs are the assertions.
run_ok() { # <name> <script>
    local log="$WORK/$1.log"
    if cmake -P "$2" >"$log" 2>&1; then
        pass "$1"
    else
        bad "$1"
        sed 's/^/       /' "$log" >&2
    fi
}
# A script that must FAIL, naming <needle>.
run_refused() { # <name> <script> <needle>
    local log="$WORK/$1.log"
    if cmake -P "$2" >"$log" 2>&1; then
        bad "$1 (the configure was not stopped)"
        sed 's/^/       /' "$log" >&2
        return
    fi
    # CMake wraps a message at word boundaries that move with the length of
    # the paths in it (a CI checkout's is longer), so match the needle
    # against the log with every run of whitespace folded to one space.
    tr -s ' \t\n' '   ' <"$log" >"$log.flat"
    nros_grep_q -F -- "$3" "$log.flat"
    case $? in
        0) pass "$1" ;;
        1) bad "$1 (stopped, but without naming \`$3\`)"; sed 's/^/       /' "$log" >&2 ;;
        *) bad "$1 (cannot read $log)" ;;
    esac
}

BOARD_DIR="$WORK/board"
mkdir -p "$BOARD_DIR" "$WORK/noboard"
printf 'set(NROS_TEST_BOARD_PRE_DT_RAN TRUE)\n' > "$BOARD_DIR/pre_dt_board.cmake"
PKG_CONF="$WORK/pkg-prj.conf"
PKG_BOARD_CONF="$WORK/pkg-board.conf"
: > "$PKG_CONF"
: > "$PKG_BOARD_CONF"

cat > "$WORK/b1.cmake" <<EOF
cmake_minimum_required(VERSION 3.20)
include("$STEP")
_nros_board_conf_first_merge(out "a.conf;b.conf" "p.conf;q.conf")
if(NOT out STREQUAL "a.conf;b.conf;p.conf;q.conf")
    message(FATAL_ERROR "board first, then the application: got [\${out}]")
endif()
_nros_board_conf_first_merge(out "a.conf;b.conf" "p.conf;b.conf;q.conf")
if(NOT out STREQUAL "a.conf;p.conf;b.conf;q.conf")
    message(FATAL_ERROR "a board file the application names stays where it put it: got [\${out}]")
endif()
_nros_board_conf_first_merge(out "a.conf" "p.conf q.conf")
if(NOT out STREQUAL "a.conf;p.conf;q.conf")
    message(FATAL_ERROR "a space-separated CONF_FILE (Zephyr's own spelling): got [\${out}]")
endif()
_nros_board_conf_first_merge(out "" "p.conf")
if(NOT out STREQUAL "p.conf")
    message(FATAL_ERROR "no board files leaves CONF_FILE alone: got [\${out}]")
endif()
EOF
run_ok "B1 the merge puts the board's files first" "$WORK/b1.cmake"

# What zephyr_default.cmake does, around the module hook.
zephyr_shape() { # <board dir> -> a script prefix
    cat <<EOF
cmake_minimum_required(VERSION 3.20)
include("$STEP")
set(pre_dt_board "\\\${BOARD_DIR}/pre_dt_board.cmake" OPTIONAL)
set(BOARD_DIR "$1")
set(NROS_BOARD_CONF_FILE "$PKG_CONF;$PKG_BOARD_CONF")
set(CONF_FILE "$WORK/app-prj.conf;$WORK/app-board.conf")
nros_board_conf_first_install()
EOF
}
zephyr_include_step() {
    cat <<'EOF'
string(CONFIGURE "${pre_dt_board}" _m)
string(CONFIGURE "${_m}" _m)
include(${_m})
EOF
}

{
    zephyr_shape "$BOARD_DIR"
    zephyr_include_step
    cat <<EOF
if(NOT CONF_FILE STREQUAL "$PKG_CONF;$PKG_BOARD_CONF;$WORK/app-prj.conf;$WORK/app-board.conf")
    message(FATAL_ERROR "CONF_FILE: [\${CONF_FILE}]")
endif()
if(NOT NROS_TEST_BOARD_PRE_DT_RAN)
    message(FATAL_ERROR "the board's own pre_dt_board.cmake did not run")
endif()
nros_board_conf_first_check()
EOF
} > "$WORK/b2.cmake"
run_ok "B2 install + apply: board first, the board's own step still runs" "$WORK/b2.cmake"

{
    zephyr_shape "$BOARD_DIR"
    cat <<'EOF'
set(_first "${pre_dt_board}")
nros_board_conf_first_install()
if(NOT pre_dt_board STREQUAL _first)
    message(FATAL_ERROR "a second install re-wrapped the step: [${pre_dt_board}]")
endif()
EOF
    zephyr_include_step
    cat <<EOF
if(NOT NROS_TEST_BOARD_PRE_DT_RAN)
    message(FATAL_ERROR "after a second install the board's own step did not run")
endif()
EOF
} > "$WORK/b3.cmake"
run_ok "B3 a second install does not wrap the step in itself" "$WORK/b3.cmake"

{
    zephyr_shape "$WORK/noboard"
    zephyr_include_step
    printf 'nros_board_conf_first_check()\n'
} > "$WORK/b4.cmake"
run_ok "B4 a board with no pre_dt_board.cmake is optional" "$WORK/b4.cmake"

{
    zephyr_shape "$BOARD_DIR"
    printf 'nros_board_conf_first_check()\n'
} > "$WORK/b5.cmake"
run_refused "B5 a conf list that never reached CONF_FILE stops the configure" \
    "$WORK/b5.cmake" "were not merged ahead of the application's CONF_FILE"

{
    zephyr_shape "$BOARD_DIR"
    printf 'set(NROS_BOARD_CONF_FILE "%s/no-such.conf")\n' "$WORK"
    zephyr_include_step
} > "$WORK/b6.cmake"
run_refused "B6 a missing board conf stops the configure" "$WORK/b6.cmake" "no-such.conf"

cat > "$WORK/b8.cmake" <<EOF
cmake_minimum_required(VERSION 3.20)
include("$STEP")
# Zephyr's shape: a callback, and a watch on the variable.
function(zephyr_variable_set_too_late variable access value current_list_file)
    if(access STREQUAL "MODIFIED_ACCESS")
        set_property(GLOBAL APPEND PROPERTY WARNED "\${value}")
    endif()
endfunction()
variable_watch(CONF_FILE zephyr_variable_set_too_late)
_nros_board_conf_first_wrap_watch()
_nros_board_conf_first_wrap_watch()
set(NROS_BOARD_CONF_FIRST_SETTING TRUE)
set(CONF_FILE "ours.conf")
unset(NROS_BOARD_CONF_FIRST_SETTING)
set(CONF_FILE "theirs.conf")
get_property(w GLOBAL PROPERTY WARNED)
if(NOT w STREQUAL "theirs.conf")
    message(FATAL_ERROR "want only the other set warned about; got [\${w}]")
endif()
EOF
run_ok "B8 the watch is quiet for the step's own set and still fires for others" "$WORK/b8.cmake"

PKG_OVERLAY="$WORK/pkg.overlay"
: > "$PKG_OVERLAY"
{
    zephyr_shape "$WORK/noboard"
    printf 'set(NROS_BOARD_DTC_OVERLAY_FILE "%s")\n' "$PKG_OVERLAY"
    printf 'set(DTC_OVERLAY_FILE "%s/app.overlay")\n' "$WORK"
    zephyr_include_step
    cat <<EOF
if(NOT DTC_OVERLAY_FILE STREQUAL "$PKG_OVERLAY;$WORK/app.overlay")
    message(FATAL_ERROR "DTC_OVERLAY_FILE: [\${DTC_OVERLAY_FILE}]")
endif()
nros_board_conf_first_check()
EOF
} > "$WORK/b9.cmake"
run_ok "B9 the board overlay goes ahead of the application's" "$WORK/b9.cmake"
{
    zephyr_shape "$WORK/noboard"
    printf 'set(NROS_BOARD_CONF_FILE "")\n'
    printf 'set(NROS_BOARD_DTC_OVERLAY_FILE "%s")\n' "$PKG_OVERLAY"
    printf 'nros_board_conf_first_check()\n'
} > "$WORK/b9b.cmake"
run_refused "B9 an overlay list that never reached DTC_OVERLAY_FILE stops the configure" \
    "$WORK/b9b.cmake" "was not applied ahead of the"

# B7 -- the two calls are where the module runs them.
nros_grep_q -F 'nros_board_conf_first_install()' "$ROOT/zephyr/modules/modules.cmake"
m=$?
nros_grep_q -F 'nros_board_conf_first_check()' "$ROOT/zephyr/CMakeLists.txt"
c=$?
if [ "$m" -eq 0 ] && [ "$c" -eq 0 ]; then
    pass "B7 the module installs the step and checks it"
elif [ "$m" -gt 1 ] || [ "$c" -gt 1 ]; then
    bad "B7 cannot read the module's cmake files"
else
    bad "B7 the module does not wire both calls (modules.cmake install: $m, CMakeLists.txt check: $c)"
fi

if [ "$fail" -ne 0 ]; then
    echo "check-board-conf-first: FAILED" >&2
    exit 1
fi
echo "check-board-conf-first: OK (board conf and overlay go first, the board's own step chained, fail-closed)"
