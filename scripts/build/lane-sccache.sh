#!/usr/bin/env bash
# Run a gate lane's command with the lane's OWN sccache server, inside the
# lane's token pool.
#
#   scripts/build/lane-sccache.sh <command> [args...]
#
# gate-lane.sh runs this as the command its pool owner (`nros_pool_own`)
# starts, so it runs under the pool's FIFO jobserver.
#
# WHY. With `RUSTC_WRAPPER` set, a cacheable rustc is run by the sccache SERVER,
# and a crate type sccache does not cache (a test binary is a `bin`) by the
# sccache CLIENT. Both hand rustc a jobserver of their own, one token per CPU,
# and the user's port server is long-lived and shared by every lane, worktree
# and session on the host. So the lane's pool bounded cargo's job count and
# nothing below it: measured on a 4-CPU box with a 4-token pool, 4 rustcs ran
# 16 LLVM threads at once, and on an 80-CPU host each one may run 80.
#
# WHAT. Our sccache (0.17.0-nros4 and later) takes the caller's jobserver when
# `SCCACHE_INHERIT_JOBSERVER=1` is set, in the server and in the client. This
# starts a server for this lane only, on a socket of its own
# (`SCCACHE_SERVER_UDS`, which sccache prefers to any port), with the same
# cache directory and size as the port server (`nros_shared_cache_env`), so
# every hit is still a hit. Then it runs the command, and stops the server by
# its PID BEFORE returning: a server holding the FIFO when the pool's owner
# exits would keep it waiting.
#
# It steps aside, and the command runs exactly as before, when the lane
# compiles nothing through sccache (no pinned or installed sccache), when
# there is no jobserver to join (the pool is OFF without make 4.4), when the
# sccache does not have the opt-in, and inside a nested lane, which reuses the
# outer lane's server (`SCCACHE_SERVER_UDS` already set). `NROS_LANE_SCCACHE=0`
# turns it off, for a comparison or if it misbehaves.
#
# Two servers on one cache directory: sccache writes an entry to a temp file
# and renames it, and takes no lock on the directory. Each server's size
# accounting knows only the files it saw at start plus its own writes, so the
# directory can pass the cap by what this lane writes until the next start
# rescans it, and one server may delete an entry the other indexed: the other
# then reads a cache error and compiles, which is a miss. The NAS pull already
# writes into the directory behind a running server in the same way.
set -uo pipefail

if [ "$#" -eq 0 ]; then
    echo "usage: $0 <command> [args...]" >&2
    exit 2
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# The sccache every gate's compiles will reach: the justfile sets RUSTC_WRAPPER
# and NROS_SCCACHE_REAL from this same resolver when a gate's recipe runs, which
# is after this point, so ask it here rather than read the environment.
real="${NROS_SCCACHE_REAL:-}"
if [ -z "$real" ]; then
    # shellcheck source=scripts/lib/sdk-pin.sh
    real="$(. "$here/../lib/sdk-pin.sh" && nros_sdk_tool_bin_or_path sccache 2>/dev/null)" || real=""
fi
why=""
if [ "${NROS_LANE_SCCACHE:-1}" = 0 ]; then
    why="NROS_LANE_SCCACHE=0"
elif [ -z "$real" ] || [ ! -x "$real" ]; then
    why="no sccache in use"
elif [ -n "${SCCACHE_SERVER_UDS:-}" ]; then
    why="an outer lane's server is in use"
else
    case " ${MAKEFLAGS:-} " in
        *" --jobserver-auth="*) ;;
        *) why="no jobserver to join (the token pool is off)" ;;
    esac
fi
if [ -z "$why" ]; then
    # A grep that could not run exits the wrapper with 2 rather than reading as
    # "this sccache predates the variable" and quietly dropping the lane's cache.
    # shellcheck source=scripts/lib/grep-q.sh
    . "$here/../lib/grep-q.sh"
    nros_grep_q -F SCCACHE_INHERIT_JOBSERVER "$real"
    case $? in
        1) why="$real cannot join a jobserver (it predates SCCACHE_INHERIT_JOBSERVER)" ;;
    esac
fi
if [ -n "$why" ]; then
    echo "lane sccache: none of its own: $why"
    exec "$@"
fi

# shellcheck source=scripts/build/shared-cache-env.sh
. "$here/shared-cache-env.sh"
nros_shared_cache_env
# When the port server is already running, it may have been started from a
# shell with another SCCACHE_DIR than this one would derive, and its directory
# is the one that is warm. Take the local directory it reports, so a lane's
# hits are the hits the port server would have served. Probed with a socket
# open first, like the wrapper does, so this never starts a server.
port="${SCCACHE_SERVER_PORT:-4226}"
if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
    # `cache_location` reads `Local disk: "<dir>"` for a local cache.
    stats="$("$real" --show-stats --stats-format=json 2>/dev/null)" || stats=""
    live_dir="$(printf '%s' "$stats" | python3 -c 'import json, re, sys; loc = json.load(sys.stdin).get("cache_location") or ""; m = re.fullmatch("Local disk: \x22(.+)\x22", loc); print(m.group(1) if m else "")' 2>/dev/null)" || live_dir=""
    if [ -n "$live_dir" ] && [ -d "$live_dir" ]; then
        export SCCACHE_DIR="$live_dir"
    fi
fi
# The same stable TMPDIR the port server gets (a gate's own TMPDIR is removed
# when the gate ends), and a short one: a unix socket path has ~107 bytes.
server_tmp="$(nros_sccache_server_tmpdir)" || server_tmp="${TMPDIR:-/tmp}"
if ! sock_dir="$(mktemp -d "$server_tmp/lane.XXXXXX")"; then
    echo "lane sccache: none of its own: cannot make a socket directory under $server_tmp"
    exec "$@"
fi
export SCCACHE_SERVER_UDS="$sock_dir/s.sock" SCCACHE_INHERIT_JOBSERVER=1

TMPDIR="$server_tmp" SCCACHE_NO_DAEMON=1 SCCACHE_START_SERVER=1 SCCACHE_IDLE_TIMEOUT=0 \
    "$real" >"$sock_dir/server.log" 2>&1 &
server=$!

stop_server() {
    if kill -0 "$server" 2>/dev/null; then
        kill -TERM "$server" 2>/dev/null
        wait "$server" 2>/dev/null
    fi
    rm -rf "$sock_dir"
}
trap 'stop_server; exit 130' INT
trap 'stop_server; exit 143' TERM

ready=0
for _ in $(seq 1 100); do
    if [ -S "$SCCACHE_SERVER_UDS" ]; then ready=1; break; fi
    kill -0 "$server" 2>/dev/null || break
    sleep 0.1
done
if [ "$ready" -ne 1 ]; then
    echo "lane sccache: its server did not start; the lane runs on the shared server:" >&2
    sed 's/^/  /' "$sock_dir/server.log" >&2
    stop_server
    trap - INT TERM
    unset SCCACHE_SERVER_UDS SCCACHE_INHERIT_JOBSERVER
    exec "$@"
fi
echo "lane sccache: its own server (pid $server, cache ${SCCACHE_DIR:-the default dir}), joined to the lane's token pool"

rc=0
"$@" || rc=$?
stop_server
trap - INT TERM
exit "$rc"
