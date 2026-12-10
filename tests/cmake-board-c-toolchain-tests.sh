#!/bin/bash
# tests/cmake-board-c-toolchain-tests.sh -- #6045 / #6046
#
# THE CMAKE HALF OF AN IMAGE AND ITS CC-RS HALF COMPILE C THE SAME WAY.
#
# #6045: cc-rs builds C inside cargo with whatever it defaults to for the
# triple unless `CC_<triple>` says otherwise, so a TI Arm Clang board's image
# mixed newlib objects into a TI-libc link. Every cmake road now hands cc-rs
# CMake's own compiler (`nros_cmake_cc_rows`), and NOT a `CFLAGS_<triple>`
# row, which is the image's arch profile's alone (issue 2692).
#
# #6046: a board's `[board.c]` include dirs and defines travel as two
# board-facts rows separated by ASCII 31; `nros_board_c_split` turns them back
# into cmake lists for the targets.
#
# WHAT IS ASSERTED (script mode, no toolchain)
#
#   A. a cross configure gets CC_, CXX_ and AR_ rows for the triple, with
#      CMake's compiler, C++ compiler and archiver.
#   B. none of the rows is a CFLAGS_ row.
#   C. a host configure (not cross-compiling) gets no rows.
#   D. two include dirs and two defines, one define holding `:`, split back
#      into two-element lists with the `:` intact.
#   E. no `[board.c]` rows split to empty lists.
#
# Usage: ./tests/cmake-board-c-toolchain-tests.sh
# Exit:  0 all assertions held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"
# shellcheck source=../scripts/lib/grep-q.sh
source "$PROJECT_ROOT/scripts/lib/grep-q.sh"

FAILURES=0
fail() {
    log_error "$*"
    FAILURES=$((FAILURES + 1))
}

if ! command -v cmake >/dev/null 2>&1; then
    fail "cmake is not on PATH -- this test cannot report a verdict without it"
    exit 1
fi

init_test_tmpdir "nros-board-c-toolchain"
trap 'cleanup_test_tmpdir' EXIT

printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosCrossCc.cmake")' \
    'set(CMAKE_CROSSCOMPILING "${CROSS}")' \
    'set(CMAKE_C_COMPILER /opt/ti/bin/tiarmclang)' \
    'set(CMAKE_CXX_COMPILER /opt/ti/bin/tiarmclang)' \
    'set(CMAKE_AR /opt/ti/bin/tiarmar)' \
    'nros_cmake_cc_rows(_rows armv7r-none-eabihf)' \
    'foreach(_r IN LISTS _rows)' \
    '  message(STATUS "ROW=${_r}")' \
    'endforeach()' \
    'list(LENGTH _rows _n)' \
    'message(STATUS "ROWS=${_n}")' > "$TEST_TMPDIR/cc.cmake"

rows() {  # <log> <cross> -> RC
    RC=0
    (cd "$TEST_TMPDIR" && cmake -DNROS_REPO_DIR="$PROJECT_ROOT" -DCROSS="$2" \
        -P "$TEST_TMPDIR/cc.cmake") >"$1" 2>&1 || RC=$?
}

rows "$TEST_TMPDIR/a.log" TRUE
for want in 'ROW=CC_armv7r_none_eabihf=/opt/ti/bin/tiarmclang$' \
    'ROW=CXX_armv7r_none_eabihf=/opt/ti/bin/tiarmclang$' \
    'ROW=AR_armv7r_none_eabihf=/opt/ti/bin/tiarmar$' 'ROWS=3$'; do
    if [ "$RC" -ne 0 ] || ! nros_grep_q "$want" "$TEST_TMPDIR/a.log"; then
        fail "A: a cross configure lacks \`$want\` (rc=$RC)"
        tail -8 "$TEST_TMPDIR/a.log" >&2
    fi
done
if nros_grep_q 'ROW=C\(XX\)\?FLAGS_' "$TEST_TMPDIR/a.log"; then
    fail "B: a CFLAGS_ row was emitted; that row is the arch profile's (issue 2692)"
fi

rows "$TEST_TMPDIR/c.log" FALSE
if [ "$RC" -ne 0 ] || ! nros_grep_q 'ROWS=0$' "$TEST_TMPDIR/c.log"; then
    fail "C: a host configure got rows (rc=$RC)"
    tail -8 "$TEST_TMPDIR/c.log" >&2
fi

# D/E -- the facts rows as `nros dev image board-facts` writes them.
US=$'\x1f'
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosBoardFacts.cmake")' \
    'nros_board_c_split("${FACTS}" _dirs _defs)' \
    'list(LENGTH _dirs _nd)' \
    'list(LENGTH _defs _nf)' \
    'message(STATUS "DIRS=${_nd} DEFS=${_nf}")' \
    'foreach(_d IN LISTS _dirs _defs)' \
    '  message(STATUS "ITEM=${_d}")' \
    'endforeach()' > "$TEST_TMPDIR/split.cmake"

split() {  # <log> <facts> -> RC
    RC=0
    (cd "$TEST_TMPDIR" && cmake -DNROS_REPO_DIR="$PROJECT_ROOT" "-DFACTS=$2" \
        -P "$TEST_TMPDIR/split.cmake") >"$1" 2>&1 || RC=$?
}

FACTS="NROS_BOARD=j784s4;NROS_INCLUDE_DIRS=/opt/ti/pdk${US}/opt/ti/pdk/packages;NROS_DEFINES=BUILD_MCU2_0${US}VER=1:2"
split "$TEST_TMPDIR/d.log" "$FACTS"
for want in 'DIRS=2 DEFS=2$' 'ITEM=/opt/ti/pdk$' 'ITEM=/opt/ti/pdk/packages$' \
    'ITEM=BUILD_MCU2_0$' 'ITEM=VER=1:2$'; do
    if [ "$RC" -ne 0 ] || ! nros_grep_q "$want" "$TEST_TMPDIR/d.log"; then
        fail "D: the split lacks \`$want\` (rc=$RC)"
        tail -8 "$TEST_TMPDIR/d.log" >&2
    fi
done

split "$TEST_TMPDIR/e.log" "NROS_BOARD=j784s4"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'DIRS=0 DEFS=0$' "$TEST_TMPDIR/e.log"; then
    fail "E: no [board.c] rows did not split to empty lists (rc=$RC)"
    tail -8 "$TEST_TMPDIR/e.log" >&2
fi

if [ "$FAILURES" -ne 0 ]; then
    log_error "cmake-board-c-toolchain: $FAILURES failure(s)"
    exit 1
fi
log_success "cmake-board-c-toolchain: all assertions held"
