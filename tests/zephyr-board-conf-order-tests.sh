#!/usr/bin/env bash
# tests/zephyr-board-conf-order-tests.sh -- #6107: a board package's
# Kconfig fragments merge AHEAD of the application's conf files, so the
# application overrides its board.
#
# WHAT THIS MEASURES
#
# Zephyr merges Kconfig fragments last-wins: board defconfig, CONF_FILE (the
# application's `prj.conf` and discovered `boards/<board>.conf`), then
# EXTRA_CONF_FILE. The board package's `prj.conf` used to arrive as an extra,
# so it beat the application. Measured on the safety island: the application
# set `MAIN_STACK_SIZE=16384` and the image had the board's 131072.
#
# A real Zephyr configure of a hello-world application, with a stand-in module
# whose hooks call the REAL `zephyr/cmake/nros_board_conf_first.cmake` (the
# nano-ros module's `modules/modules.cmake` and `CMakeLists.txt` make the same
# two calls). The application's `boards/<board>.conf` and the board package's
# `prj.conf` both set `MAIN_STACK_SIZE` and `HEAP_MEM_POOL_SIZE`:
#
#   1  -DNROS_BOARD_CONF_FILE=<board>    the application's values win; a
#                                         symbol only the board sets still
#                                         lands; an EXTRA_CONF_FILE fragment
#                                         beats both
#   2  a re-configure of the same dir    the same answer, the board file
#                                         merged once (discovery stays live)
#   3  control: the board file as an     the board's values win -- the defect,
#      EXTRA_CONF_FILE entry              so case 1 can see it at all
#
# PRECONDITIONS ARE HARD FAILURES: no Zephyr workspace is a red, never a skip
# (the `just` recipe's ledger is where a skip belongs).
#
# Usage: ./tests/zephyr-board-conf-order-tests.sh
#   ./tests/zephyr-board-conf-order-tests.sh --print-workspace   (the workspace it uses)
#   ZEPHYR_WS (default: the workspace `scripts/lib/zephyr-workspace.sh`
#   resolves for NROS_ZEPHYR_VERSION, default 3.7; the order is the same on
#   4.4, measured), BOARD (default native_sim/native/64).

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"
# shellcheck source=../scripts/lib/deadline.sh
source "$PROJECT_ROOT/scripts/lib/deadline.sh"

STEP="$PROJECT_ROOT/zephyr/cmake/nros_board_conf_first.cmake"
ZEPHYR_LINE="${NROS_ZEPHYR_VERSION:-3.7}"
ZEPHYR_WS="${ZEPHYR_WS:-$("$PROJECT_ROOT/scripts/lib/zephyr-workspace.sh" --version "$ZEPHYR_LINE" resolve-or-default)}"
BOARD="${BOARD:-native_sim/native/64}"
if [ "${1:-}" = "--print-workspace" ]; then
    printf '%s\n' "$ZEPHYR_WS"
    exit 0
fi

FAILURES=0
CHECKS=0
fail() { log_error "$*"; FAILURES=$((FAILURES + 1)); }
check() { CHECKS=$((CHECKS + 1)); }

if [ ! -f "$STEP" ]; then
    fail "step not found: $STEP"
    exit 1
fi
if [ ! -d "$ZEPHYR_WS/zephyr" ]; then
    fail "no Zephyr workspace at $ZEPHYR_WS (set ZEPHYR_WS; \`nros setup zephyr\` provisions one)"
    exit 1
fi
for _t in cmake ninja; do
    if ! command -v "$_t" >/dev/null 2>&1; then
        fail "$_t is not on PATH -- this test cannot report a verdict without it"
        exit 1
    fi
done
# shellcheck source=scripts/build/zephyr-python.sh
source "$PROJECT_ROOT/scripts/build/zephyr-python.sh"
PY="$(nros_zephyr_python "$ZEPHYR_WS")"
if [ -z "$PY" ]; then
    fail "no interpreter imports west at Python >= $(nros_zephyr_python_floor "$ZEPHYR_WS") for $ZEPHYR_WS -- this test cannot report a verdict without one"
    exit 1
fi
PATH="$(dirname "$PY"):$PATH"
export ZEPHYR_BASE="$ZEPHYR_WS/zephyr"
# shellcheck source=scripts/build/zephyr-toolchain.sh
source "$PROJECT_ROOT/scripts/build/zephyr-toolchain.sh"
ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant "$BOARD")"
export ZEPHYR_TOOLCHAIN_VARIANT

init_test_tmpdir "nros-board-conf-order"
trap 'cleanup_test_tmpdir' EXIT

MOD="$TEST_TMPDIR/mod"
APP="$TEST_TMPDIR/app"
PKG="$TEST_TMPDIR/board-package"
mkdir -p "$MOD/zephyr/modules" "$APP/src" "$APP/boards" "$PKG"
cat > "$MOD/zephyr/module.yml" <<'EOF'
name: nros_board_conf_order_probe
build:
  cmake: zephyr
  settings:
    module_ext_root: zephyr
EOF
# The two calls the nano-ros module makes, on the real file.
cat > "$MOD/zephyr/modules/modules.cmake" <<EOF
include("$STEP")
nros_board_conf_first_install()
EOF
cat > "$MOD/zephyr/CMakeLists.txt" <<EOF
include("$STEP")
nros_board_conf_first_check()
EOF

cat > "$APP/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20.0)
find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(nros_board_conf_order_app)
target_sources(app PRIVATE src/main.c)
EOF
printf 'int main(void) { return 0; }\n' > "$APP/src/main.c"
: > "$APP/prj.conf"
# Zephyr's own discovery picks this up: `boards/<board with / as _>.conf`.
APP_BOARD_CONF="$APP/boards/$(printf '%s' "$BOARD" | tr '/' '_').conf"
printf 'CONFIG_MAIN_STACK_SIZE=16384\nCONFIG_HEAP_MEM_POOL_SIZE=0\n' > "$APP_BOARD_CONF"
# The board package: the two values the island measured, plus one only it sets.
BOARD_CONF="$PKG/prj.conf"
printf 'CONFIG_MAIN_STACK_SIZE=131072\nCONFIG_HEAP_MEM_POOL_SIZE=8192\nCONFIG_ISR_STACK_SIZE=4096\n' \
    > "$BOARD_CONF"
# An image fragment (EXTRA_CONF_FILE) still overrides the application.
IMAGE_CONF="$TEST_TMPDIR/image.conf"
printf 'CONFIG_HEAP_MEM_POOL_SIZE=4096\n' > "$IMAGE_CONF"

configure_clean() { # <build> [-D...]
    local b="$1"; shift
    STEP_OUT="$(cd "$ZEPHYR_WS" && "${NROS_DEADLINE[@]}" 900 cmake -G Ninja -S "$APP" -B "$b" \
        -DBOARD="$BOARD" -DZEPHYR_EXTRA_MODULES="$MOD" -DWEST_PYTHON="$PY" "$@" 2>&1)"
    STEP_RC=$?
}
reconfigure() { # <build>
    STEP_OUT="$(cd "$ZEPHYR_WS" && "${NROS_DEADLINE[@]}" 900 cmake "$1" 2>&1)"
    STEP_RC=$?
}
value() { # <build> <symbol>
    sed -n "s/^CONFIG_$2=//p" "$1/zephyr/.config"
}
# How many times the merge list names <file>: Zephyr records it in the
# checksum input it writes beside .config.
# Zephyr's "too late to make changes" warning, which its watch on CONF_FILE
# prints for a set after configuration_files.cmake. The step's own set is
# used (Kconfig has not read it yet), so the warning would be false.
no_too_late() {
    ! grep -q -- 'This is too late to make changes' <<<"$STEP_OUT"
}
merged_once() { # <build> <file>
    [ "$(grep -c -- "Merged configuration '$2'" <<<"$STEP_OUT")" -eq 1 ]
}

B="$TEST_TMPDIR/build"
log_header "1. the board package's file merges first"
configure_clean "$B" -DNROS_BOARD_CONF_FILE="$BOARD_CONF" -DEXTRA_CONF_FILE="$IMAGE_CONF"
check
if [ "$STEP_RC" -ne 0 ]; then
    fail "configure failed (rc=$STEP_RC):
$STEP_OUT"
    exit 1
fi
if [ "$(value "$B" MAIN_STACK_SIZE)" = "16384" ] \
   && [ "$(value "$B" ISR_STACK_SIZE)" = "4096" ] \
   && [ "$(value "$B" HEAP_MEM_POOL_SIZE)" = "4096" ] \
   && merged_once "$B" "$BOARD_CONF" && no_too_late; then
    log_success "the application's MAIN_STACK_SIZE beat the board's, the board's ISR_STACK_SIZE landed, the image fragment beat both"
else
    fail "want MAIN_STACK_SIZE=16384 (application), ISR_STACK_SIZE=4096 (board only), \
HEAP_MEM_POOL_SIZE=4096 (image fragment), board file merged once, no \"too late\" warning; got \
$(value "$B" MAIN_STACK_SIZE), $(value "$B" ISR_STACK_SIZE), $(value "$B" HEAP_MEM_POOL_SIZE):
$STEP_OUT"
fi

log_header "2. a re-configure keeps the order"
reconfigure "$B"
check
if [ "$STEP_RC" -eq 0 ] && [ "$(value "$B" MAIN_STACK_SIZE)" = "16384" ] \
   && [ "$(value "$B" ISR_STACK_SIZE)" = "4096" ]; then
    log_success "re-configure: the application still wins and the board still applies"
else
    fail "re-configure: want MAIN_STACK_SIZE=16384 and ISR_STACK_SIZE=4096; got rc=$STEP_RC, \
$(value "$B" MAIN_STACK_SIZE), $(value "$B" ISR_STACK_SIZE):
$STEP_OUT"
fi

log_header "3. control: the board file as an extra wins over the application"
C="$TEST_TMPDIR/control"
configure_clean "$C" -DEXTRA_CONF_FILE="$BOARD_CONF"
check
if [ "$STEP_RC" -eq 0 ] && [ "$(value "$C" MAIN_STACK_SIZE)" = "131072" ] \
   && [ "$(value "$C" HEAP_MEM_POOL_SIZE)" = "8192" ]; then
    log_success "control: as EXTRA_CONF_FILE the board beats the application (the defect is visible here)"
else
    fail "the control did not reproduce #6107, so case 1 proves nothing \
(rc=$STEP_RC, MAIN_STACK_SIZE $(value "$C" MAIN_STACK_SIZE), HEAP_MEM_POOL_SIZE $(value "$C" HEAP_MEM_POOL_SIZE)):
$STEP_OUT"
fi

log_header "Summary"
if [ "$FAILURES" -eq 0 ]; then
    log_success "$CHECKS checks passed"
    exit 0
fi
log_error "$FAILURES of $CHECKS checks failed"
exit 1
