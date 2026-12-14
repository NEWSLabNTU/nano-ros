#!/usr/bin/env bash
# RFC-0132, phase-478 I53 amendment (A7) -- the CAN frame driver's `udp`
# backend over loopback: packages/boards/nros-board-common/c/test/can_udp_loopback.c
# plays the gateway on 127.0.0.1 and drives the backend's open, send, recv and
# close against it (wire bytes, source filter, drop counters, timeouts, the
# error codes). Loopback needs no privileges and no namespace.
#
#   ./scripts/test/can-frame-udp.sh <binary>
#
# <binary> is the harness `just linux test-can-frames-udp` built in its build
# stage. A missing binary is an error, not a skip: the build stage is part of
# the recipe. The ports are a random base in 40000..59997 and the two above it.
set -uo pipefail

NAME=can-frame-udp
BIN="${1:?usage: can-frame-udp.sh <harness binary>}"
if [ ! -x "$BIN" ]; then
    echo "$NAME: FAIL -- no harness at $BIN (run \`just linux test-can-frames-udp\`)" >&2
    exit 1
fi
BASE=$(( 40000 + RANDOM % 19998 ))
if out="$("$BIN" "$BASE" 2>&1)"; then
    printf '%s\n' "$out"
    echo "$NAME: OK (ports $BASE..$((BASE + 2)))"
else
    printf '%s\n' "$out" >&2
    echo "$NAME: FAIL" >&2
    exit 1
fi
