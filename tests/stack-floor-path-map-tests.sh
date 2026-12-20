#!/usr/bin/env bash
# GitHub #7272 -- the checkout-path map (issue 3027) applies to every build the
# stack-floor walk could measure, walk ON or OFF, so the two ship the same code.
#
# The map is not codegen-neutral: shorter path strings change the lengths rustc
# folds into code (measured on the FreeRTOS island image: 131 of 4,653 runtime
# functions moved). It used to ride the walk alone, so the image the floors
# were measured on was not the image `NROS_STACK_FLOOR=OFF` shipped.
#
# What this checks, against cmake/NanoRosStackFloor.cmake itself:
#
#   1  FreeRTOS cargo rows, OFF: the map only (no save-temps, no frame flags,
#      the compiler cache kept).
#   2  FreeRTOS cargo rows, ON: the walk's flags AND the same map.
#   3  Zephyr Rust and cc-rs rows: the map OFF and ON, none on native_sim.
#   4  A configured image, OFF: its C targets get `-fmacro-prefix-map` and the
#      image gets `<image>.gdbinit` naming the checkout.
#
# The byte-identity itself is measured by a build (the issue's table); this
# is the rule that build depends on, at configure speed.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"

FAILURES=0
CHECKS=0
fail() { log_error "$*"; FAILURES=$((FAILURES + 1)); CHECKS=$((CHECKS + 1)); }
pass() { CHECKS=$((CHECKS + 1)); log_success "$*"; }

TMP="$(mktemp -d)" || exit 1
trap 'rm -rf "$TMP"' EXIT

ROOT_ABS="$(cd "$PROJECT_ROOT" && pwd)"
case "$ROOT_ABS" in
    *" "*)
        log_error "the checkout path holds a space, where the map is deliberately empty; run from a checkout without one"
        exit 2
        ;;
esac
MAP_RUST="--remap-path-prefix=$ROOT_ABS=/nano-ros"
MAP_C="-fmacro-prefix-map=$ROOT_ABS=/nano-ros"

log_header "stack-floor-path-map: the checkout map applies walk on or off (GitHub #7272)"

# rows <mode> <script body...> -> the module's rows, one per line.
rows() {
    local mode="$1"; shift
    printf '%s\n' 'include("${NROS_ROOT}/cmake/NanoRosStackFloor.cmake")' "$@" \
        'foreach(_r IN LISTS _env)' 'message(STATUS "ROW ${_r}")' 'endforeach()' >"$TMP/rows.cmake"
    cmake -DNROS_ROOT="$PROJECT_ROOT" -DNROS_STACK_FLOOR="$mode" -P "$TMP/rows.cmake" 2>&1 |
        sed -n 's/^-- ROW //p'
}

has() { [[ $'\n'"$1"$'\n' == *"$2"* ]]; }

# 1 and 2: the FreeRTOS cargo rows (the FFI crates' `cmake -E env` list).
FR=('set(NROS_PLATFORM freertos)' 'set(CMAKE_C_COMPILER_ID GNU)' 'nros_stack_floor_cargo_env_list(_env)')
off="$(rows OFF "${FR[@]}")"
on="$(rows ON "${FR[@]}")"
if has "$off" "RUSTFLAGS=$MAP_RUST" && has "$off" "CFLAGS=$MAP_C"; then
    pass "FreeRTOS OFF: the cargo rows carry the path map"
else
    fail "FreeRTOS OFF: no path map in the cargo rows:"; sed 's/^/    /' <<<"$off" >&2
fi
if has "$off" "save-temps" || has "$off" "-fstack-usage" || has "$off" "RUSTC_WRAPPER="; then
    fail "FreeRTOS OFF: the walk's own flags leaked into an OFF build:"; sed 's/^/    /' <<<"$off" >&2
else
    pass "FreeRTOS OFF: no save-temps, no frame flags, the compiler cache kept"
fi
if has "$on" "-Csave-temps" && has "$on" "$MAP_RUST" && has "$on" "-fstack-usage" &&
    has "$on" "$MAP_C" && has "$on" "RUSTC_WRAPPER="; then
    pass "FreeRTOS ON: the walk's flags and the same path map"
else
    fail "FreeRTOS ON: rows incomplete:"; sed 's/^/    /' <<<"$on" >&2
fi

# 3: Zephyr (a board the walk would measure, then native_sim).
ZB=('set(CONFIG_BOARD mps2)' 'set(CONFIG_MAIN_STACK_SIZE 8192)' 'set(NROS_RUST_TARGET thumbv7m-none-eabi)')
zoff="$(rows OFF "${ZB[@]}" 'nros_stack_floor_zephyr_cargo_env(_env)')"
zon="$(rows ON "${ZB[@]}" 'nros_stack_floor_zephyr_cargo_env(_env)')"
if has "$zoff" "CARGO_TARGET_THUMBV7M_NONE_EABI_RUSTFLAGS=$MAP_RUST" && ! has "$zoff" "save-temps" &&
    ! has "$zoff" "RUSTC_WRAPPER="; then
    pass "Zephyr OFF: the Rust lane carries the path map alone"
else
    fail "Zephyr OFF: Rust rows wrong:"; sed 's/^/    /' <<<"$zoff" >&2
fi
if has "$zon" "-Csave-temps $MAP_RUST" && has "$zon" "RUSTC_WRAPPER="; then
    pass "Zephyr ON: the walk's flags and the same path map"
else
    fail "Zephyr ON: Rust rows wrong:"; sed 's/^/    /' <<<"$zon" >&2
fi
zcc="$(rows OFF "${ZB[@]}" 'set(_env "CFLAGS_thumbv7m_none_eabi=--sysroot=/s")' \
    'nros_stack_floor_zephyr_cc_env(_env)')"
if has "$zcc" "CFLAGS_thumbv7m_none_eabi=--sysroot=/s $MAP_C" && ! has "$zcc" "-fstack-usage"; then
    pass "Zephyr OFF: the cc-rs row joins the path map onto the existing flags"
else
    fail "Zephyr OFF: cc-rs rows wrong:"; sed 's/^/    /' <<<"$zcc" >&2
fi
zsim="$(rows ON "${ZB[@]}" 'set(CONFIG_ARCH_POSIX y)' 'nros_stack_floor_zephyr_cargo_env(_env)')"
if [ -z "$zsim" ]; then
    pass "Zephyr native_sim: no rows (the walk never measures it)"
else
    fail "Zephyr native_sim: rows where none belong:"; sed 's/^/    /' <<<"$zsim" >&2
fi

# 4: a configured image with the walk OFF.
mkdir -p "$TMP/proj"
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(pm C)' \
    'include("${NROS_ROOT}/cmake/NanoRosStackFloor.cmake")' \
    'add_library(core STATIC core.c)' \
    'add_executable(app main.c)' \
    'target_link_libraries(app core)' \
    '_nros_stack_floor_schedule_path_map(app)' >"$TMP/proj/CMakeLists.txt"
printf 'int core(void) { return 1; }\n' >"$TMP/proj/core.c"
printf 'int core(void);\nint main(void) { return core(); }\n' >"$TMP/proj/main.c"
if cmake -S "$TMP/proj" -B "$TMP/proj/b" -DNROS_ROOT="$PROJECT_ROOT" -DNROS_STACK_FLOOR=OFF \
    -DCMAKE_EXPORT_COMPILE_COMMANDS=ON >"$TMP/proj.log" 2>&1; then
    n="$(grep -c -- "$MAP_C" "$TMP/proj/b/compile_commands.json" || true)"
    if [ "$n" = 2 ]; then
        pass "OFF image: both C targets compile with the path map"
    else
        fail "OFF image: $n of 2 compiles carry the path map"
    fi
    gi="$TMP/proj/b/app.gdbinit"
    gn=0
    if [ -f "$gi" ]; then
        gn="$(grep -cxF "set substitute-path /nano-ros $ROOT_ABS" "$gi" || true)"
    fi
    if [ "$gn" = 1 ]; then
        pass "OFF image: app.gdbinit maps /nano-ros back to the checkout"
    else
        fail "OFF image: no app.gdbinit naming the checkout"
    fi
else
    fail "OFF image: configure failed:"; sed 's/^/    /' "$TMP/proj.log" >&2
fi

if [ "$FAILURES" -eq 0 ]; then
    log_success "stack-floor-path-map: $CHECKS checks passed"
    exit 0
fi
log_error "stack-floor-path-map: $FAILURES of $CHECKS checks failed"
exit 1
