#!/usr/bin/env bash
# Round-trip latency of the zenoh RMW in its two POSIX threading modes
# (RFC-0151 D18, issue #6456): THREAD, where zenoh-pico's own `zpico_exec`
# thread reads the link, and CALLER over a single-thread build
# (`NROS_ZENOH_MULTI_THREAD=0`), where the executor reads it inside its spin.
#
# Usage: scripts/bench/zenoh-thread-mode.sh <bin-mt1> <bin-mt0> [samples] [busy_us]
#
# Each binary is `native-rs-zenoh-stress-test` built with the matching
# NROS_ZENOH_MULTI_THREAD. Ping, pong and the router each get a core of their
# own (PING_CORE, PONG_CORE, ROUTER_CORE), so the comparison is about the
# threading mode and not about who shares a core. The host's load average is
# printed beside every result: a number measured on a busy host says so.
set -euo pipefail

bin1="${1:?the multi-thread binary}"
bin0="${2:?the single-thread binary}"
samples="${3:-2000}"
busy_us="${4:-0}"
port="${PORT:-17447}"
ping_core="${PING_CORE:-2}"
pong_core="${PONG_CORE:-4}"
router_core="${ROUTER_CORE:-6}"
period_ms="${PERIOD_MS:-10}"
spin_ms="${SPIN_MS:-10}"
locator="tcp/127.0.0.1:$port"
logs="$(mktemp -d "${TMPDIR:-/tmp}/zenoh-thread-mode.XXXXXX")"

pids=()
cleanup() {
    for p in "${pids[@]}"; do
        kill "$p" 2>/dev/null || true
    done
    wait 2>/dev/null || true
}
trap cleanup EXIT

listening() { ss -ltnH | awk '{print $4}' | grep -q ":$port\$"; }
if listening; then
    echo "zenoh-thread-mode: port $port is already in use; set PORT" >&2
    exit 2
fi
# shellcheck source=scripts/lib/grep-q.sh
. "$(dirname "${BASH_SOURCE[0]}")/../lib/grep-q.sh"
# shellcheck source=scripts/dev/zenohd.sh
. "$(dirname "${BASH_SOURCE[0]}")/../dev/zenohd.sh"
if ! zenohd="$(nros_zenohd_bin)"; then
    echo "zenoh-thread-mode: no rmw_zenohd (source /opt/ros/<distro>/setup.bash)" >&2
    exit 2
fi
ZENOH_CONFIG_OVERRIDE="listen/endpoints=[\"$locator\"];scouting/multicast/enabled=false" \
    taskset -c "$router_core" "$zenohd" >"$logs/router.log" 2>&1 &
pids+=($!)
for _ in $(seq 100); do
    listening && break
    sleep 0.1
done
if ! listening; then
    echo "zenoh-thread-mode: the router never listened on $port; see $logs/router.log" >&2
    exit 2
fi

echo "zenoh-thread-mode: $samples samples, period ${period_ms} ms, spin ${spin_ms} ms, busy ${busy_us} us;" \
    "cores ping $ping_core pong $pong_core router $router_core; logs in $logs"
duration=$(( samples * period_ms / 1000 + 30 ))
for mode in mt1 mt0; do
    bin="$bin1"
    [ "$mode" = mt0 ] && bin="$bin0"
    NROS_LOCATOR="$locator" MODE=pong SPIN_MS="$spin_ms" BUSY_US="$busy_us" DURATION_SECS="$duration" \
        taskset -c "$pong_core" "$bin" >"$logs/$mode-pong.log" 2>&1 &
    pong=$!
    pids+=("$pong")
    for _ in $(seq 100); do
        nros_grep_q '^Ready: pong' "$logs/$mode-pong.log" && break
        sleep 0.1
    done
    load_before="$(cut -d' ' -f1-3 /proc/loadavg)"
    NROS_LOCATOR="$locator" MODE=ping SAMPLES="$samples" PERIOD_MS="$period_ms" SPIN_MS="$spin_ms" \
        taskset -c "$ping_core" "$bin" >"$logs/$mode-ping.log" 2>&1 || true
    load_after="$(cut -d' ' -f1-3 /proc/loadavg)"
    kill "$pong" 2>/dev/null || true
    wait "$pong" 2>/dev/null || true
    result="$(grep '^PING_DONE' "$logs/$mode-ping.log" || echo "PING_DONE: no result, see $logs/$mode-ping.log")"
    echo "$mode $result load_before=[$load_before] load_after=[$load_after]"
done
