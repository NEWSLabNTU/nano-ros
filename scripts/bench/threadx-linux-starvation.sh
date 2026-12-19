#!/usr/bin/env bash
# GitHub #5355 — run a threadx-linux image repeatedly on ONE host core shared
# with busy loops, and count the runs that never finish.
#
#   scripts/bench/threadx-linux-starvation.sh <image> [runs] [busy-loops] [core]
#
# The ThreadX Linux port preempts a thread by signalling it into a handler that
# sigsuspends. Before the fork carried upstream's b567428f, a thread signalled
# while parked on the port's `_tx_linux_mutex` swallowed the next unlock's
# wake-up, every other waiter stayed parked on a free mutex, and the kernel
# wedged for good. Starving the process of CPU is what makes that interleaving
# likely, so this bench starves it: the image runs pinned to one core beside N
# spinning shells, and so does the router unless one already listens.
#
# Measured on newslab-118 (2026-12-03) with the CI-built image of
# `workspace-c-threadx-linux-service-server` on the old pin, 16 busy loops:
# 4 of 40 runs made no progress for 90 s, and gdb showed the state above. The
# same binary, an hour later on the same host, wedged 0 of 40: the rate
# depends on host timing that this bench does not control. So a zero on a
# fixed image means something only beside a control run of the old image
# under the same conditions, measured back to back.
#
# A wedged run is one still alive at the deadline (default 90 s, or
# NROS_STARVATION_DEADLINE_S). A healthy run took 1-38 s under 16 busy loops,
# depending on the rest of the host's load, so read the slowest healthy run
# before trusting a shorter deadline. Exits 1 when any run wedged.
#
# This is a BENCH, not a gate: it takes a host core for minutes, and the
# wedge is probabilistic. Run it on a quiet host, never beside a gate.
#
# The image must be a zenoh one whose baked locator is tcp/127.0.0.1:<port>;
# the router is ROS's `rmw_zenohd`, so ROS must be sourced
# (`source /opt/ros/<distro>/setup.bash`).
set -uo pipefail
# shellcheck source=scripts/lib/deadline.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/deadline.sh"

image="${1:?usage: threadx-linux-starvation.sh <image> [runs] [busy-loops] [core]}"
runs="${2:-40}"
hogs="${3:-16}"
core="${4:-$(($(nproc) - 1))}"
deadline="${NROS_STARVATION_DEADLINE_S:-90}"

if ! command -v ros2 >/dev/null 2>&1; then
    echo "threadx-linux-starvation: ros2 not on PATH; source /opt/ros/<distro>/setup.bash" >&2
    exit 2
fi
if [ ! -x "$image" ]; then
    echo "threadx-linux-starvation: $image is not an executable image" >&2
    exit 2
fi
# The locator the image dials, as its own boot line reports it (an image holds
# the zenoh default 7447 as a string too, so reading strings would guess). With
# no router listening the image fails its session open at once.
boot="$(NROS_ENTRY_SPIN_MS=1 "${NROS_DEADLINE[@]}" 10 "$image" 2>&1)"
locator="$(printf '%s\n' "$boot" | sed -n 's/.* locator \(tcp\/127\.0\.0\.1:[0-9][0-9]*\) .*/\1/p' | sed -n 1p)"
if [ -z "$locator" ]; then
    echo "threadx-linux-starvation: $image reported no tcp/127.0.0.1 locator at boot" >&2
    exit 2
fi
port="${locator##*:}"
listening() { ss -ltnH | awk '{print $4}' | grep -q ":$port\$"; }

logs="$(mktemp -d)"
pids=()
cleanup() {
    [ "${#pids[@]}" -gt 0 ] && kill "${pids[@]}" 2>/dev/null
    wait 2>/dev/null
}
trap cleanup EXIT

# The router runs on the starved core too, unless one already listens on the
# port: then that one is used, unpinned, and the bench says so. The binary is
# started directly, never through `ros2 run`, whose wrapper is what a kill
# reaches, leaving the router itself running.
router="unpinned, already listening on $port"
if ! listening; then
    # shellcheck source=scripts/dev/zenohd.sh
    . "$(dirname "${BASH_SOURCE[0]}")/../dev/zenohd.sh"
    if ! zenohd="$(nros_zenohd_bin)"; then
        echo "threadx-linux-starvation: no rmw_zenohd (source /opt/ros/<distro>/setup.bash)" >&2
        exit 2
    fi
    ZENOH_CONFIG_OVERRIDE="listen/endpoints=[\"$locator\"];scouting/multicast/enabled=false;$(nros_router_overrides)" \
        taskset -c "$core" "$zenohd" >"$logs/router.log" 2>&1 &
    pids+=($!)
    router="on core $core"
    for _ in $(seq 100); do
        listening && break
        sleep 0.1
    done
    if ! listening; then
        echo "threadx-linux-starvation: the router never listened on $port; see $logs/router.log" >&2
        exit 2
    fi
fi
for _ in $(seq "$hogs"); do
    taskset -c "$core" sh -c 'while :; do :; done' &
    pids+=($!)
done

wedged=0
echo "threadx-linux-starvation: $runs runs of $image on core $core beside $hogs busy loops, router $router, ${deadline}s deadline; logs in $logs"
for i in $(seq "$runs"); do
    start=$(date +%s.%N)
    # A C/C++ entry exits after NROS_ENTRY_SPIN_MS of spinning.
    NROS_ENTRY_SPIN_MS=1 taskset -c "$core" "${NROS_DEADLINE[@]}" "$deadline" "$image" >"$logs/run-$i.log" 2>&1
    rc=$?
    took=$(awk -v s="$start" -v e="$(date +%s.%N)" 'BEGIN { printf "%.2f", e - s }')
    verdict=ok
    if [ "$rc" -eq 124 ] || [ "$rc" -eq 137 ]; then
        verdict=WEDGED
        wedged=$((wedged + 1))
    elif [ "$rc" -ne 0 ]; then
        verdict="exit $rc"
    fi
    printf 'run %3d  %7ss  %s\n' "$i" "$took" "$verdict"
done
echo "threadx-linux-starvation: wedged $wedged of $runs"
[ "$wedged" -eq 0 ]
