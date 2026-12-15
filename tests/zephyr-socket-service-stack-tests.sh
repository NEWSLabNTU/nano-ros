#!/usr/bin/env bash
# tests/zephyr-socket-service-stack-tests.sh -- issue 2785.
#
# WHAT THIS MEASURES
#
# Zephyr puts the socket service thread's whole poll array on that thread's
# stack (one k_poll_event per CONFIG_NET_SOCKETS_POLL_MAX entry). A Cyclone
# image with POLL_MAX=256 and a 4096-byte service stack overflowed it by
# 8.7 KB into .bss, over nano-ros's log dispatch guard: every log record was
# then queued and none printed. The module now refuses that configure
# (`nros_check_socket_service_stack`, zephyr/cmake/nros_socket_service_stack.cmake).
#
#   A  the measured image (64-bit, POLL_MAX=256, stack 4096) is refused, and
#      the message names the stack knob, the poll knob and the 13312-byte floor
#   B  the same image with a 16384-byte stack configures
#   C  a 32-bit image on the defaults nano-ros ships (POLL_MAX=8, Zephyr's
#      1200-byte stack) configures: the check does not refuse a working image
#   D  an image with no socket service thread, and a native_sim image
#      (CONFIG_ARCH_POSIX, host pthread stacks), are not judged
#   E  Zephyr 4.x's spelling (CONFIG_ZVFS_POLL_MAX) is read too
#   F  REACH: zephyr/CMakeLists.txt calls the check on every IP image
#
# Issue 6729 -- the SNTP re-sync thread polls through the same array
# (`nros_check_sntp_resync_stack`). The island's FVP image (64-bit,
# POLL_MAX=256) needed 13,776 B there and died at the 8,192-byte default.
#
#   G  that image on the 8192-byte default is refused, naming the knob a user
#      sets, the poll knob and the 14336-byte floor
#   H  the same image at 16384 (the island's measured-good size) configures
#   I  the default 8192 holds every poll maximum this module ships: 64-bit
#      POLL_MAX=8 (Cyclone) and 3 (Zephyr's own), and 32-bit at 8
#   J  no re-sync thread (no SNTP, or interval 0) is not judged
#   K  REACH: zephyr/CMakeLists.txt calls this check too
#
# GitHub #6737 -- a level that parks on its sessions' handles polls through
# the same array, on a stack <rclc/detail/sched_task_memory_zephyr.h> derives
# at compile time, so the module hands the header the array's size as
# NROS_ZSOCK_POLL_ARRAY_BYTES (`nros_zsock_poll_array_definition`).
#
#   L  the definition is 10240 for 64-bit at POLL_MAX=256, 0 on native_sim,
#      and empty (nothing defined) when the poll maximum is unknown
#   M  the header, compiled on the host with stub Zephyr headers: a level
#      whose members state nothing gets the knob plus the poll array when the
#      handle park is compiled in (16384 + 10240), only the knob when it is
#      not, and a stated member's stack plus frame plus array
#   N  the header refuses an image with the handle park and no definition
#   O  REACH: zephyr/CMakeLists.txt defines it from the helper
#
# A probe project that includes the module file, so seconds; no Zephyr
# workspace. PRECONDITIONS ARE HARD FAILURES (issue 1758): no cmake, red.
#
# Usage: ./tests/zephyr-socket-service-stack-tests.sh
# Exit:  0 all assertions held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
MODULE="$PROJECT_ROOT/zephyr/cmake/nros_socket_service_stack.cmake"
# shellcheck source=../scripts/lib/grep-q.sh
source "$PROJECT_ROOT/scripts/lib/grep-q.sh"

FAILURES=0
fail() {
    echo "FAIL: $*" >&2
    FAILURES=$((FAILURES + 1))
}

command -v cmake >/dev/null 2>&1 || { echo "FAIL: cmake not found" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/src"
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(probe NONE)' \
    'include("${MODULE}")' \
    'nros_check_socket_service_stack()' \
    'nros_check_sntp_resync_stack()' \
    'message(STATUS "PROBE_CONFIGURED")' \
    > "$WORK/src/CMakeLists.txt"

# configure -DCONFIG_...=...: prints cmake's output; returns cmake's status.
configure() {
    rm -rf "$WORK/b"
    cmake -S "$WORK/src" -B "$WORK/b" "-DMODULE=$MODULE" "$@" 2>&1
}

ASI=(-DCONFIG_NET_SOCKETS_SERVICE=y -DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=256)

if out="$(configure "${ASI[@]}" -DCONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=4096)"; then
    fail "A: a 4096-byte service stack with POLL_MAX=256 configured"
else
    flat="$(printf '%s' "$out" | tr -s ' \n' ' ')"
    for want in 'CONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=4096' \
                'CONFIG_NET_SOCKETS_POLL_MAX=256' 'at least 13312 bytes'; do
        [[ "$flat" == *"$want"* ]] || fail "A: the refusal does not say '$want': $flat"
    done
fi

out="$(configure "${ASI[@]}" -DCONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=16384)" ||
    fail "B: a 16384-byte service stack was refused: $out"

out="$(configure -DCONFIG_NET_SOCKETS_SERVICE=y -DCONFIG_NET_SOCKETS_POLL_MAX=8 \
    -DCONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=1200)" ||
    fail "C: a 32-bit image on the default stack and POLL_MAX=8 was refused: $out"

out="$(configure -DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=256)" ||
    fail "D: an image with no socket service thread was judged: $out"
out="$(configure "${ASI[@]}" -DCONFIG_ARCH_POSIX=y -DCONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=1200)" ||
    fail "D: a native_sim image was judged: $out"

if out="$(configure -DCONFIG_NET_SOCKETS_SERVICE=y -DCONFIG_64BIT=y -DCONFIG_ZVFS_POLL_MAX=64 \
    -DCONFIG_NET_SOCKETS_SERVICE_STACK_SIZE=2048)"; then
    fail "E: CONFIG_ZVFS_POLL_MAX=64 with a 2048-byte stack configured"
elif [[ "$(printf '%s' "$out" | tr -s ' \n' ' ')" != *'CONFIG_ZVFS_POLL_MAX=64'* ]]; then
    fail "E: the 4.x refusal does not name CONFIG_ZVFS_POLL_MAX: $out"
fi

nros_grep_q 'nros_check_socket_service_stack()' "$PROJECT_ROOT/zephyr/CMakeLists.txt" ||
    fail "F: zephyr/CMakeLists.txt does not call nros_check_socket_service_stack"

# Issue 6729: the re-sync thread. The ASI flags carry no socket service
# stack here, so only the re-sync check can refuse.
SNTP=(-DCONFIG_SNTP=y -DCONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS=2000)
ISLAND=(-DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=256 "${SNTP[@]}")

if out="$(configure "${ISLAND[@]}" -DCONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=8192)"; then
    fail "G: an 8192-byte re-sync stack with POLL_MAX=256 configured"
else
    flat="$(printf '%s' "$out" | tr -s ' \n' ' ')"
    for want in 'clock.sntp_resync_stack_bytes=8192' 'CONFIG_NET_SOCKETS_POLL_MAX=256' \
                'at least 14336 bytes' 'sntp_resync_stack_bytes = 14336'; do
        [[ "$flat" == *"$want"* ]] || fail "G: the refusal does not say '$want': $flat"
    done
fi

out="$(configure "${ISLAND[@]}" -DCONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=16384)" ||
    fail "H: a 16384-byte re-sync stack with POLL_MAX=256 was refused: $out"

for case in "-DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=8" \
            "-DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=3" \
            "-DCONFIG_NET_SOCKETS_POLL_MAX=8"; do
    # shellcheck disable=SC2086 # one flag set per case, split on purpose
    out="$(configure $case "${SNTP[@]}" -DCONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=8192)" ||
        fail "I: the 8192-byte default was refused for '$case': $out"
done

out="$(configure -DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=256 \
    -DCONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS=2000 \
    -DCONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=1024)" ||
    fail "J: an image with no SNTP was judged: $out"
out="$(configure "${ISLAND[@]}" -DCONFIG_NROS_CLOCK_SNTP_RESYNC_INTERVAL_MS=0 \
    -DCONFIG_NROS_CLOCK_SNTP_RESYNC_STACK_BYTES=1024)" ||
    fail "J: an image with re-sync off (interval 0) was judged: $out"

nros_grep_q 'nros_check_sntp_resync_stack()' "$PROJECT_ROOT/zephyr/CMakeLists.txt" ||
    fail "K: zephyr/CMakeLists.txt does not call nros_check_sntp_resync_stack"

# GitHub #6737.
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(probe NONE)' \
    'include("${MODULE}")' \
    'nros_zsock_poll_array_definition(_d)' \
    'message(STATUS "POLL_ARRAY_DEF=[${_d}]")' \
    > "$WORK/src/CMakeLists.txt"
def_of() { configure "$@" | sed -n 's/.*POLL_ARRAY_DEF=\[\(.*\)\].*/\1/p'; }
got="$(def_of -DCONFIG_64BIT=y -DCONFIG_NET_SOCKETS_POLL_MAX=256)"
[ "$got" = 10240 ] || fail "L: 64-bit POLL_MAX=256 defined [$got], not 10240"
got="$(def_of -DCONFIG_64BIT=y -DCONFIG_ARCH_POSIX=y -DCONFIG_NET_SOCKETS_POLL_MAX=256)"
[ "$got" = 0 ] || fail "L: native_sim defined [$got], not 0"
got="$(def_of -DCONFIG_64BIT=y)"
[ -z "$got" ] || fail "L: an unknown poll maximum defined [$got], not nothing"

if command -v cc >/dev/null 2>&1; then
    HDR_ROOT="$PROJECT_ROOT/packages/api/nros-c/include"
    mkdir -p "$WORK/stub/zephyr" "$WORK/stub/rclc/detail"
    printf '%s\n' '#define BUILD_ASSERT(c, m) _Static_assert(c, m)' > "$WORK/stub/zephyr/kernel.h"
    : > "$WORK/stub/rclc/detail/main.h"
    cp "$HDR_ROOT/rclc/detail/sched_task_memory_zephyr.h" "$WORK/stub/rclc/detail/"
    printf '%s\n' '#include <stdio.h>' '#include <rclc/detail/sched_task_memory_zephyr.h>' \
        'int main(void) { printf("%lu %lu\n", (unsigned long)NROS_LEVEL_STACK_BYTES(0u),' \
        '    (unsigned long)NROS_LEVEL_STACK_BYTES(6000u)); return 0; }' > "$WORK/level.c"
    level() { cc -I"$WORK/stub" "$@" -o "$WORK/level" "$WORK/level.c" 2>&1 && "$WORK/level"; }
    PARK=(-DCONFIG_NET_SOCKETS=1 -DCONFIG_ZVFS_EVENTFD=1)
    got="$(level "${PARK[@]}" -DNROS_ZSOCK_POLL_ARRAY_BYTES=10240)"
    [ "$got" = "26624 29552" ] || fail "M: a parking image's level stacks are [$got], not [26624 29552]"
    got="$(level -DCONFIG_NET_SOCKETS=1 -DNROS_ZSOCK_POLL_ARRAY_BYTES=10240)"
    [ "$got" = "16384 19312" ] || fail "M: an image with no handle park got [$got], not [16384 19312]"
    if out="$(level "${PARK[@]}")"; then
        fail "N: a parking image with no NROS_ZSOCK_POLL_ARRAY_BYTES compiled: $out"
    elif [[ "$out" != *NROS_ZSOCK_POLL_ARRAY_BYTES* ]]; then
        fail "N: the refusal does not name NROS_ZSOCK_POLL_ARRAY_BYTES: $out"
    fi
else
    fail "M: no host C compiler (cc), so the header's arithmetic was not checked"
fi

nros_grep_q 'zephyr_compile_definitions(NROS_ZSOCK_POLL_ARRAY_BYTES=' "$PROJECT_ROOT/zephyr/CMakeLists.txt" ||
    fail "O: zephyr/CMakeLists.txt does not define NROS_ZSOCK_POLL_ARRAY_BYTES"

if [ "$FAILURES" -ne 0 ]; then
    echo "zephyr-socket-service-stack: $FAILURES failure(s)" >&2
    exit 1
fi
echo "zephyr-socket-service-stack: OK (a socket service or SNTP re-sync stack too small for its poll array is refused; a parking level's derived stack holds it)"
