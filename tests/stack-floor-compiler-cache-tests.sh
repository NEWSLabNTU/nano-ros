#!/usr/bin/env bash
# Issue 3058 -- a walked image's C compiles must not go through a compiler
# cache, because a cache hit restores the object and not the `.su` frames
# `-fstack-usage` writes beside it (sccache 0.17.0, measured), and the stack
# walk then finds no frame for that file.
#
# One project, three libraries, one per way a launcher reaches a compile:
#
#   core   -DCMAKE_C_COMPILER_LAUNCHER=sccache    (the Zephyr fixture leaves)
#   sub    a subdirectory's own CMAKE_C_COMPILER_LAUNCHER variable
#                                                 (CycloneDDS's ProvideCycloneDDS)
#   rule   RULE_LAUNCH_COMPILE                    (Zephyr's ccache)
#
# Built three times into fresh build dirs against one private sccache:
#
#   1  control, walk off   a miss: every `.su` is written
#   2  control, walk off   a HIT: every `.su` is missing -- the negative
#                          control; without it a green 3 proves nothing
#   3  walked              `_nros_stack_floor_apply_closures` ran: no
#                          launcher, every `.su` is there, and the
#                          configure says the cache is bypassed
#
# Both control builds pass the walk's own flags by hand, so the three compile
# commands hash alike, and 3 would be a hit if a launcher survived.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"
# shellcheck source=../scripts/lib/grep-q.sh
source "$PROJECT_ROOT/scripts/lib/grep-q.sh"

FAILURES=0
CHECKS=0
fail() { log_error "$*"; FAILURES=$((FAILURES + 1)); CHECKS=$((CHECKS + 1)); }
pass() { CHECKS=$((CHECKS + 1)); log_success "$*"; }

# The pinned sccache the index resolves (issue 3063): the recipe passes it, and
# a direct run resolves it the same way rather than reading PATH.
SCCACHE="${NROS_TEST_SCCACHE:-$(python3 "$PROJECT_ROOT/scripts/lib/index_tool.py" resolve sccache sccache 2>/dev/null || true)}"
if [ -z "$SCCACHE" ] || [ ! -x "$SCCACHE" ]; then
    log_error "the pinned sccache is not installed (nros setup --tool sccache); the recipe skips before this"
    exit 2
fi

TMP="$(mktemp -d)" || exit 1
export SCCACHE_DIR="$TMP/cache"
export SCCACHE_SERVER_PORT=$((20000 + RANDOM % 20000))
export SCCACHE_IDLE_TIMEOUT=0
unset RUSTC_WRAPPER SCCACHE_GHA_ENABLED SCCACHE_BUCKET SCCACHE_REDIS SCCACHE_GCS_BUCKET
stop_server() { "$SCCACHE" --stop-server >/dev/null 2>&1 || true; }
trap 'stop_server; rm -rf "$TMP"' EXIT
stop_server
"$SCCACHE" --start-server >/dev/null 2>&1 || { log_error "sccache would not start"; exit 1; }

src="$TMP/src"
mkdir -p "$src/sub"
for f in core sub/sub rule; do
    printf 'int %s_fn(int x) { volatile char b[64]; b[0] = (char)x; return b[0]; }\n' \
        "$(basename "$f")" >"$src/$f.c"
done
printf 'int core_fn(int); int sub_fn(int); int rule_fn(int);\nint main(void) { return core_fn(1) + sub_fn(2) + rule_fn(3); }\n' \
    >"$src/main.c"
printf '%s\n' \
    'set(CMAKE_C_COMPILER_LAUNCHER "${LAUNCH}")' \
    'add_library(sub STATIC sub.c)' >"$src/sub/CMakeLists.txt"
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(cachetest C)' \
    'include("${NROS_ROOT}/cmake/NanoRosStackFloor.cmake")' \
    'add_subdirectory(sub)' \
    'add_library(core STATIC core.c)' \
    'add_library(rule STATIC rule.c)' \
    'set_property(TARGET rule PROPERTY C_COMPILER_LAUNCHER "")' \
    'set_property(TARGET rule PROPERTY RULE_LAUNCH_COMPILE "${LAUNCH}")' \
    'add_executable(app main.c)' \
    'target_link_libraries(app core sub rule)' \
    'if(WALK)' \
    '    _nros_stack_floor_schedule_closure(app)' \
    'else()' \
    '    foreach(_t core sub rule app)' \
    '        target_compile_options(${_t} PRIVATE -fstack-usage' \
    '            "$<$<C_COMPILER_ID:GNU>:-fcallgraph-info=su>")' \
    '    endforeach()' \
    'endif()' >"$src/CMakeLists.txt"

hits() { "$SCCACHE" --show-stats 2>/dev/null | awk '/^Cache hits  /{print $NF; exit}'; }

# build <name> <walk 0|1> -> build dir; configure log in <dir>.log
build() {
    local d="$TMP/$1"
    cmake -S "$src" -B "$d" -DNROS_ROOT="$PROJECT_ROOT" -DWALK="$2" \
        -DNROS_STACK_FLOOR="$([ "$2" = 1 ] && echo ON || echo OFF)" \
        -DLAUNCH="$SCCACHE" -DCMAKE_C_COMPILER_LAUNCHER="$SCCACHE" >"$d.log" 2>&1 &&
        cmake --build "$d" >>"$d.log" 2>&1 || { log_error "$1: build failed:"; sed 's/^/    /' "$d.log" >&2; return 1; }
}

# su_count <build dir>: the `.su` files of the three libraries
su_count() {
    local n=0 f
    for f in core sub rule; do
        if [ -n "$(find "$1" -name "$f.c.su" -print -quit)" ]; then n=$((n + 1)); fi
    done
    echo "$n"
}

log_header "stack-floor-compiler-cache: a walked image's C compiles bypass the cache (issue 3058)"

build control1 0 || exit 1
c1="$(su_count "$TMP/control1")"
[ "$c1" = 3 ] && pass "control 1 (cache miss) writes all 3 .su" ||
    fail "control 1 (cache miss) wrote $c1 of 3 .su"

h0="$(hits)"
build control2 0 || exit 1
h1="$(hits)"
c2="$(su_count "$TMP/control2")"
if [ "$((h1 - h0))" -ge 3 ] && [ "$c2" = 0 ]; then
    pass "control 2 (cache hit, $((h1 - h0)) hits) writes no .su: the cache really drops them"
else
    fail "negative control did not reproduce the drop: $((h1 - h0)) hit(s), $c2 of 3 .su (expected >=3 hits, 0 .su)"
fi

build walked 1 || exit 1
h2="$(hits)"
w="$(su_count "$TMP/walked")"
if [ "$w" = 3 ]; then
    pass "walked build writes all 3 .su (launcher var, subdirectory var, RULE_LAUNCH_COMPILE)"
else
    fail "walked build wrote $w of 3 .su: a compile still went through the cache"
fi
[ "$h2" = "$h1" ] && pass "walked build took no cache hit" ||
    fail "walked build took $((h2 - h1)) cache hit(s)"
nros_grep_q "bypass the compiler cache" "$TMP/walked.log"
case $? in
    0) pass "the configure says the walked image bypasses the cache" ;;
    *) fail "the configure did not say the cache is bypassed" ;;
esac

# The cargo half of a FreeRTOS cmake image: cc-rs adopts a sccache
# RUSTC_WRAPPER for the C it compiles (zenoh-pico), and rustc's save-temps
# bitcode is dropped the same way, so the walk's env rows must empty it, as
# the Zephyr lanes and `nros stack-floor` already do.
printf '%s\n' \
    'include("${NROS_ROOT}/cmake/NanoRosStackFloor.cmake")' \
    'set(NROS_PLATFORM freertos)' \
    'set(CMAKE_C_COMPILER_ID GNU)' \
    'nros_stack_floor_cargo_env_list(_env)' \
    'message(STATUS "ENV=${_env}")' >"$TMP/env.cmake"
env_out="$(cmake -DNROS_ROOT="$PROJECT_ROOT" -DNROS_STACK_FLOOR=ON -P "$TMP/env.cmake" 2>&1)"
if [[ "$env_out" == *"ENV="*"RUSTC_WRAPPER="* ]]; then
    pass "the FreeRTOS cargo env empties RUSTC_WRAPPER"
else
    fail "the FreeRTOS cargo env keeps RUSTC_WRAPPER:"; sed 's/^/    /' <<<"$env_out" >&2
fi

if [ "$FAILURES" -ne 0 ]; then
    log_error "stack-floor-compiler-cache: $FAILURES of $CHECKS check(s) failed"
    exit 1
fi
log_success "stack-floor-compiler-cache: $CHECKS checks passed"
