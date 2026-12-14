#!/usr/bin/env bash
# RFC-0132, phase-478 I53 amendment (A7) -- the CAN frame driver's `udp`
# backend through `nros dev can-gateway` onto a SocketCAN interface and back.
#
#   ./scripts/test/can-frame-udp-gateway.sh <nros> <e2e harness>
#
# Runs in a private user + network namespace (`unshare -rn`): loopback up, its
# own vcan0 with the CAN FD MTU, nothing on the host, no root. The gateway
# listens on 127.0.0.1:<base> for the image on <base+1>;
# packages/boards/nros-board-common/c/test/can_udp_gateway_e2e.c sends a
# classic and an FD frame through the backend, reads them on vcan0, writes one
# on vcan0 and receives it through the backend. Then the gateway stops and
# its counters must read 2 to the bus, 1 to the image, nothing refused.
#
# Where the kernel gives no unprivileged namespace or no vcan, the check is
# REPORTED as not verified (`nros_check_unverified`), never passed; under
# NROS_CHECK_SKIP_STRICT=1 that fails.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NAME=can-frame-udp-gateway
NROS="${1:?usage: can-frame-udp-gateway.sh <nros> <e2e harness>}"
E2E="${2:?usage: can-frame-udp-gateway.sh <nros> <e2e harness>}"

if [ "${NROS_CAN_UDP_IN_NETNS:-0}" != 1 ]; then
    # shellcheck source=../build/check-skip.sh
    source "$ROOT/scripts/build/check-skip.sh"
    for f in "$NROS" "$E2E"; do
        if [ ! -x "$f" ]; then
            echo "$NAME: FAIL -- no executable at $f (run \`just linux test-can-frames-udp\`)" >&2
            exit 1
        fi
    done
    if ! unshare -rn sh -c 'ip link add dev vcan0 type vcan' 2>/dev/null; then
        nros_check_unverified "$NAME" "no unprivileged network namespace with vcan (unshare -rn; modprobe vcan): the gateway path was not checked" || exit 1
        exit 0
    fi
    exec unshare -rn env NROS_CAN_UDP_IN_NETNS=1 bash "$0" "$NROS" "$E2E"
fi

# shellcheck source=../lib/grep-q.sh
source "$ROOT/scripts/lib/grep-q.sh"
ip link set lo up
ip link add dev vcan0 type vcan
ip link set vcan0 mtu 72
ip link set vcan0 up
BASE=$(( 40000 + RANDOM % 19998 ))
LOG="$(mktemp)"
trap 'rm -f "$LOG"' EXIT
"$NROS" dev can-gateway --listen "127.0.0.1:$BASE" --image "127.0.0.1:$((BASE + 1))" \
    --can vcan0 --duration 30 >"$LOG" 2>&1 &
GW=$!
# The gateway is up once its banner is out.
for _ in $(seq 50); do
    nros_grep_q -F -- '<->' "$LOG" && break
    sleep 0.1
done
rc=0
"$E2E" "$BASE" || rc=1
kill -TERM "$GW" 2>/dev/null
wait "$GW" 2>/dev/null
cat "$LOG"
want="2 to the bus, 1 to the image; refused: 0 not from the image, 0 malformed, 0 unknown version, 0 FD on a classic interface, 0 remote or error frames; sequence: 0 skipped, 0 reordered"
nros_grep_q -F -- "$want" "$LOG"
case $? in
    0) ;;
    1)
        echo "$NAME: FAIL -- the gateway's counters are not: $want" >&2
        rc=1
        ;;
    *)
        echo "$NAME: FAIL -- could not read the gateway's log $LOG" >&2
        rc=1
        ;;
esac
if [ "$rc" = 0 ]; then
    echo "$NAME: OK (ports $BASE..$((BASE + 1)))"
else
    echo "$NAME: FAIL" >&2
fi
exit "$rc"
