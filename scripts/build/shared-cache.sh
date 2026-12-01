#!/usr/bin/env bash
# #5202 — the shared compiler cache: this host's sccache dir, synced with the
# lab NAS over rsync+SSH. It is OFF unless the host is configured, and a sync
# failure never fails or hangs a build.
#
# DESIGN (user ruling, 2026-12-02)
#   * Every host keeps its OWN local sccache disk cache, capped by
#     `SCCACHE_CACHE_SIZE` (the justfile's 30G). sccache's backend stays its
#     local disk cache; the NAS is a second copy that rsync fills.
#   * PULL  `rsync -a --ignore-existing <remote>/ <SCCACHE_DIR>/`, before a gate
#     or a fixture build. sccache sizes its cache when its server STARTS, so
#     the pull stops the server first and restarts it after. It does that only
#     when no rustc/cc of this user is running; otherwise it pulls without the
#     restart, which still serves the new entries but leaves the size
#     accounting stale until the next start.
#   * PUSH  the same rsync with source and destination swapped, after a build.
#     `--ignore-existing` in both directions: an entry is content-addressed,
#     so a name that exists already holds the same bytes, and two hosts never
#     fight over one file.
#   * Never cargo `target/`. Only the sccache dir is synced (issue 0616: no
#     cargo target dir is shared, even between workspace roots on one host).
#   * Cache keys must agree across hosts. That needs the same sccache (pinned
#     in nros-sdk-index.toml), the same compilers, and the same
#     `SCCACHE_BASEDIRS`, which strips each host's checkout prefix out of the
#     key. The pull restarts the server with the configured basedirs.
#
# CONFIGURATION — one file per host, never in the repo, because it names a
# host's key and paths:
#   ${XDG_CONFIG_HOME:-~/.config}/nano-ros/shared-cache.env
#     NROS_SHARED_CACHE_REMOTE=nas:/volume1/homes/<user>/sccache/nano-ros
#     SCCACHE_BASEDIRS=<the directory your checkouts live under>
#     # optional: NROS_SHARED_CACHE_TIMEOUT=900  (seconds for one whole sync)
# With no file, or no remote in it, every verb prints `off` and exits 0. The
# NAS module path needs its `/volumeN/<share>/` prefix: a bare `/homes/...`
# fails with rsync's misleading "module is write only".
#
# FAILURE IS A WARNING. ssh runs in BatchMode with a connect timeout, rsync has
# an I/O timeout, and the whole sync has a wall timeout. Any failure prints one
# line and exits 0, and the build then compiles from the local cache.
#
# Usage: shared-cache.sh pull | push | status
set -uo pipefail

verb="${1:-status}"
conf="${XDG_CONFIG_HOME:-$HOME/.config}/nano-ros/shared-cache.env"
if [ -f "$conf" ]; then
    # shellcheck disable=SC1090
    set -a; . "$conf"; set +a
fi
remote="${NROS_SHARED_CACHE_REMOTE:-}"
wall="${NROS_SHARED_CACHE_TIMEOUT:-900}"
sccache="${NROS_SCCACHE_REAL:-$(command -v sccache 2>/dev/null || true)}"

say() { echo "shared-cache: $*" >&2; }

if [ -z "$remote" ]; then
    say "off (no NROS_SHARED_CACHE_REMOTE in $conf)"
    exit 0
fi
if [ -z "$sccache" ]; then
    say "off (no sccache on PATH; builds are uncached)"
    exit 0
fi
if ! command -v rsync >/dev/null 2>&1; then
    say "skipped: rsync is not installed"
    exit 0
fi

# The cache dir the server uses: SCCACHE_DIR, else sccache's own default.
local_dir="${SCCACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/sccache}"
mkdir -p "$local_dir"
remote="${remote%/}/"

ssh_cmd="ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4"
rsync_args=(-a --ignore-existing --timeout=60 -e "$ssh_cmd")

busy() {  # any compiler of this user running right now?
    pgrep -u "$(id -u)" -x 'rustc|cc1|cc1plus|clang|clang\+\+' >/dev/null 2>&1
}

sync_dir() {  # <src> <dst> <label>
    local t0 rc=0 err
    err="$(mktemp)"
    t0=$(date +%s)
    timeout --kill-after=30 "$wall" rsync "${rsync_args[@]}" "$1" "$2" 2>"$err" || rc=$?
    if [ "$rc" -ne 0 ]; then
        say "$3 FAILED (rc $rc after $(( $(date +%s) - t0 )) s; the local cache is used): $(tail -n 1 "$err")"
    else
        say "$3 done in $(( $(date +%s) - t0 )) s"
    fi
    rm -f "$err"
    return 0
}

case "$verb" in
    pull)
        restart=0
        if busy; then
            say "a compiler is running: pulling without restarting the sccache server"
        else
            "$sccache" --stop-server >/dev/null 2>&1 || true
            restart=1
        fi
        sync_dir "$remote" "$local_dir/" "pull $remote -> $local_dir"
        if [ "$restart" = 1 ]; then
            # Started here, so it gets this host's SCCACHE_BASEDIRS from the
            # config and sizes the cache including what was just pulled.
            "$sccache" --start-server >/dev/null 2>&1 \
                || say "sccache server did not start (the first compile starts it)"
        fi
        ;;
    push)
        sync_dir "$local_dir/" "$remote" "push $local_dir -> $remote"
        ;;
    status)
        say "on: $local_dir <-> $remote (basedirs: ${SCCACHE_BASEDIRS:-unset})"
        "$sccache" --show-stats 2>/dev/null | grep -E 'Cache hits|Cache misses|Cache location|Cache size' || true
        ;;
    *)
        echo "usage: shared-cache.sh pull | push | status" >&2
        exit 2
        ;;
esac
exit 0
