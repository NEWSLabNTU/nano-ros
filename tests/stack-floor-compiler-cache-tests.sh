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
export SCCACHE_IDLE_TIMEOUT=0
export SCCACHE_ERROR_LOG="$TMP/sccache-server.log"
unset RUSTC_WRAPPER SCCACHE_GHA_ENABLED SCCACHE_BUCKET SCCACHE_REDIS SCCACHE_GCS_BUCKET
# A gate lane's private server is addressed by SCCACHE_SERVER_UDS, which
# sccache prefers to any port. This test starts and stops its OWN server on a
# probed port, so it must not inherit the lane's socket, or its --stop-server
# would stop the server every other gate of the lane is compiling through.
unset SCCACHE_SERVER_UDS SCCACHE_INHERIT_JOBSERVER
# The justfile exports CMAKE_<LANG>_COMPILER_LAUNCHER (#5203). CMake applies an
# environment launcher to its own compiler-detection compile too, and a
# detection compile is the same command every time, so it is a cache hit in
# every build after the first: counted as the walked build's, it reads as a
# leak in a build whose image compiles all missed. Each case below names its
# launchers itself; the environment one has its own case, which counts `.su`.
unset CMAKE_C_COMPILER_LAUNCHER CMAKE_CXX_COMPILER_LAUNCHER
HOLDER_PID=""
stop_server() {
    [ -n "${SCCACHE_SERVER_PORT:-}" ] && "$SCCACHE" --stop-server >/dev/null 2>&1 || true
    [ -n "$HOLDER_PID" ] && kill "$HOLDER_PID" 2>/dev/null || true
}
trap 'stop_server; rm -rf "$TMP"' EXIT

# Issue 3069 -- the private server's port. It was `20000 + RANDOM % 20000`,
# which overlaps the kernel's ephemeral range (32768-60999 on Linux), so under
# a gate run's load the port was sometimes a client socket's already, and the
# server failed with `Address in use` -- printed to a stderr this script threw
# away, so the gate said only "sccache would not start". Now: a port BELOW the
# ephemeral range, which only an explicit listener can hold, confirmed free by
# binding it; where the range leaves no room below it, the kernel assigns one.
pick_port() {
    python3 - <<'PY'
import random, socket
def free(port):
    s = socket.socket()
    try:
        s.bind(("127.0.0.1", port))
        return True
    except OSError:
        return False
    finally:
        s.close()
try:
    lo = int(open("/proc/sys/net/ipv4/ip_local_port_range").read().split()[0])
except (OSError, ValueError, IndexError):
    lo = 0
if lo - 1 >= 2048:
    for port in random.sample(range(max(1024, lo - 10000), lo), 64):
        if free(port):
            print(port)
            raise SystemExit
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()
PY
}

# start_on <port> <stderr file>: 0 started, 3 the port was taken (a bind
# collision, proven by sccache's own `Address in use`), 1 anything else.
start_on() {
    if SCCACHE_SERVER_PORT="$1" "$SCCACHE" --start-server >/dev/null 2>"$2"; then
        return 0
    fi
    # A collision only on sccache's own words; a stderr we cannot read is not
    # proof of one (issue 1077: grep's 2 is an error, never a "no").
    nros_grep_q "Address in use" "$2"
    case $? in
        0) return 3 ;;
        *) return 1 ;;
    esac
}

# Retry ONLY on a proven bind collision, with a fresh port, at most 3 times;
# any other failure stops at once. Every attempt's stderr is printed on failure.
started=0
for attempt in 1 2 3; do
    port="$(pick_port)" || { log_error "could not pick a port for sccache"; exit 1; }
    rc=0; start_on "$port" "$TMP/start.$attempt.err" || rc=$?
    if [ "$rc" = 0 ]; then
        export SCCACHE_SERVER_PORT="$port"; started=1; break
    fi
    log_warn "sccache could not start on port $port (attempt $attempt):"
    sed 's/^/    /' "$TMP/start.$attempt.err" >&2
    [ "$rc" = 3 ] || break
done
if [ "$started" != 1 ]; then
    log_error "sccache would not start (stderr above; server log below)"
    [ -s "$SCCACHE_ERROR_LOG" ] && sed 's/^/    /' "$SCCACHE_ERROR_LOG" >&2
    exit 1
fi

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

# build <name> <walk 0|1> [env] -> build dir; configure log in <dir>.log.
# With `env`, `core`'s launcher comes from the ENVIRONMENT, as under just.
build() {
    local d="$TMP/$1" launch=(-DCMAKE_C_COMPILER_LAUNCHER="$SCCACHE") envl=()
    if [ "${3:-}" = env ]; then launch=(); envl=(CMAKE_C_COMPILER_LAUNCHER="$SCCACHE"); fi
    env ${envl[@]+"${envl[@]}"} cmake -S "$src" -B "$d" -DNROS_ROOT="$PROJECT_ROOT" -DWALK="$2" \
        -DNROS_STACK_FLOOR="$([ "$2" = 1 ] && echo ON || echo OFF)" \
        -DLAUNCH="$SCCACHE" ${launch[@]+"${launch[@]}"} >"$d.log" 2>&1 &&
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

# The launcher from the ENVIRONMENT (the justfile's export, #5203): the walk
# clears it from every target as well. Its own hit count would include CMake's
# detection compile, so the evidence is the `.su`: a hit writes none, and the
# cache holds all three files from the controls.
build walked-env 1 env || exit 1
we="$(su_count "$TMP/walked-env")"
[ "$we" = 3 ] && pass "walked build with an environment launcher writes all 3 .su" ||
    fail "walked build with an environment launcher wrote $we of 3 .su: a compile went through the cache"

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

# Negative control for the port handling (issue 3069): a port somebody holds
# must read as a bind COLLISION -- the one failure the start loop retries --
# with sccache's own reason kept, not as an anonymous failure.
held="$(mktemp -u "$TMP/held.XXXXXX")"
python3 -c 'import socket,sys,time
s=socket.socket(); s.bind(("127.0.0.1",0)); s.listen()
open(sys.argv[1],"w").write(str(s.getsockname()[1])); time.sleep(120)' "$held" &
HOLDER_PID=$!
for _ in $(seq 50); do [ -s "$held" ] && break; sleep 0.1; done
hport="$(cat "$held" 2>/dev/null)"
rc=0; start_on "$hport" "$TMP/held.err" || rc=$?
kept=0; nros_grep_q "Address in use" "$TMP/held.err" || kept=$?
if [ "$rc" = 3 ] && [ "$kept" = 0 ]; then
    pass "a held port is reported as a bind collision, with sccache's reason kept"
else
    fail "a held port (${hport:-none}) read as rc=$rc, not a bind collision:"
    sed 's/^/    /' "$TMP/held.err" >&2 2>/dev/null || true
fi
kill "$HOLDER_PID" 2>/dev/null || true; HOLDER_PID=""

if [ "$FAILURES" -ne 0 ]; then
    log_error "stack-floor-compiler-cache: $FAILURES of $CHECKS check(s) failed"
    exit 1
fi
log_success "stack-floor-compiler-cache: $CHECKS checks passed"
