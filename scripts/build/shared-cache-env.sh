# shellcheck shell=sh
# POSIX sh: sourced by the /bin/sh launcher too.
#
# #5202 — the environment of nano-ros's OWN sccache server, when the shared
# cache is on. ONE spelling, sourced by every compile entry point
# (scripts/bin/rustc-wrapper/sccache, scripts/bin/sccache-no-jobserver) and by
# scripts/build/shared-cache.sh.
#
#   nros_shared_cache_env    # exports the variables below, or nothing when off
#
# WHY A SERVER OF ITS OWN. sccache runs ONE server per port, and a client that
# finds none starts one with ITS environment. Every agent session on a host
# shares one uid, so on the default port the dir and base directories were
# whatever the first compile of ANY project carried. 241's acceptance run hit
# exactly that: during a 15-minute pull another compile auto-started the
# default server on ~/.cache/sccache with no base directories, the pull's
# restart then failed ("Address in use"), and the build ran unshared. With the
# shared cache on, every nano-ros compile names its own port, dir and basedirs,
# so a server it starts is right by construction, and no other project's
# compile can start the wrong one.
#
# On (the config, or a runner container's environment, names a remote):
#   SCCACHE_SERVER_PORT  NROS_SHARED_CACHE_PORT, default 4400 + uid % 1000
#   SCCACHE_DIR          NROS_SHARED_CACHE_DIR, default ~/.cache/sccache-nano-ros
#   SCCACHE_BASEDIRS     from the config
#   SCCACHE_CACHE_SIZE   kept if set, else NROS_SHARED_CACHE_SIZE, default 30G
# Off: nothing is touched, and builds use whatever sccache setup they had.
# nros_sccache_server_tmpdir -> a TMPDIR for any process that may START an
# sccache server (#6452).
#
# A server outlives whoever started it and keeps the TMPDIR it inherited, and
# that is where it makes every compile's temp dir. Every gate now runs in its
# own TMPDIR (#6221), removed when the gate ends, so the first gate to start
# the server left it pointing at a deleted dir. From then on every compile
# through it failed with "Failed to create temp dir ... os error 2", naming
# neither the server nor its TMPDIR (seen on 241, port 4405, 2026-12-12).
# Sccache's own client starts a server when it finds none, so this applies to
# every sccache invocation, not only the explicit `--start-server` sites. The
# dir sits beside the cache dir, which outlives every gate. Builtins only: the
# wrapper calls this per compile.
# Also sets NROS_SCCACHE_SERVER_TMPDIR, so a per-compile caller reads it
# without a `$(...)` fork.
#
# SHORT, too (#6452, found on 175): sccache's client binds its startup socket
# at `$TMPDIR/sccacheXXXXXX/sock`, 19 bytes past TMPDIR, and a unix socket path
# has 107 usable bytes (sun_path). So a TMPDIR over 88 bytes makes every server
# start fail. Past NROS_SCCACHE_SERVER_TMPDIR_MAX (80, a margin under 88) the
# dir is a short per-user one instead, `$XDG_RUNTIME_DIR/nros-sccache` when that
# is set and short, else `/tmp/nros-sccache-<uid>`. A live server's own temp
# dirs keep it fresh, so an age-based /tmp sweep does not take it.
NROS_SCCACHE_SERVER_TMPDIR_MAX=80
nros_sccache_server_tmpdir() {
    local d="${SCCACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/sccache}"
    d="${d%/}.server-tmp"
    if [ "${#d}" -gt "$NROS_SCCACHE_SERVER_TMPDIR_MAX" ]; then
        d="${XDG_RUNTIME_DIR:+${XDG_RUNTIME_DIR%/}/nros-sccache}"
        if [ -z "$d" ] || [ "${#d}" -gt "$NROS_SCCACHE_SERVER_TMPDIR_MAX" ]; then
            d="/tmp/nros-sccache-$(_nros_uid)"
        fi
    fi
    [ -d "$d" ] || mkdir -p "$d" 2>/dev/null || return 1
    NROS_SCCACHE_SERVER_TMPDIR="$d"
    printf '%s\n' "$d"
}

# The uid WITHOUT `id`: the rustc wrapper may run under a PATH that holds only
# its own tools (check-rustc-wrapper-staticlib drives it that way), and a
# missing `id` made the shared-cache port `4400 +  % 1000`, a syntax error, on
# every host with a config (2026-12-03). bash's UID, else the kernel's own
# answer read with builtins only, else `id` if there is one, else 0.
_nros_uid() {
    local uid="${UID:-}" k v
    if [ -z "$uid" ] && [ -r /proc/self/status ]; then
        while read -r k v _; do
            [ "$k" = "Uid:" ] && { uid="$v"; break; }
        done < /proc/self/status
    fi
    if [ -z "$uid" ] && command -v id >/dev/null 2>&1; then uid="$(id -u)"; fi
    case "$uid" in ''|*[!0-9]*) uid=0 ;; esac
    printf '%s\n' "$uid"
}

# nros_sccache_server_tmpdir_gone <port> -> 0 when an sccache server of this
# user listens on <port> with a TMPDIR that no longer exists (#6452), printing
# that TMPDIR; 1 otherwise, including when no such server is found.
nros_sccache_server_tmpdir_gone() {
    local port="$1" env_file line tmp port_ok server
    for env_file in /proc/[0-9]*/environ; do
        # Ours and readable: a setuid process we own has an unreadable environ.
        [ -O "$env_file" ] && [ -r "$env_file" ] || continue
        tmp=""; port_ok=0; server=0
        # sccache runs its server as a process with SCCACHE_START_SERVER=1 in
        # its environment (both `--start-server` and a client's auto-start).
        {
            while IFS= read -r -d '' line; do
                case "$line" in
                    SCCACHE_START_SERVER=1) server=1 ;;
                    SCCACHE_SERVER_PORT="$port") port_ok=1 ;;
                    TMPDIR=*) tmp="${line#TMPDIR=}" ;;
                esac
            done < "$env_file"
        } 2>/dev/null
        [ "$server" = 1 ] && [ "$port_ok" = 1 ] || continue
        if [ -n "$tmp" ] && [ ! -d "$tmp" ]; then
            printf '%s\n' "$tmp"
            return 0
        fi
    done
    return 1
}

nros_shared_cache_env() {
    local conf="${XDG_CONFIG_HOME:-$HOME/.config}/nano-ros/shared-cache.env"
    if [ -f "$conf" ]; then
        # shellcheck disable=SC1090
        set -a; . "$conf"; set +a
    fi
    [ -n "${NROS_SHARED_CACHE_REMOTE:-}" ] || return 0
    local dir="${NROS_SHARED_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/sccache-nano-ros}"
    export SCCACHE_DIR="${dir%/}"
    local uid
    uid="$(_nros_uid)"
    export SCCACHE_SERVER_PORT="${NROS_SHARED_CACHE_PORT:-$((4400 + uid % 1000))}"
    # The local cap, so a server started OUTSIDE `just` (the pull restarts
    # it) caps where the justfile's does, not at sccache's own 10G default
    # (issue 3156: 175's env had none, with 31G on disk). An explicit
    # SCCACHE_CACHE_SIZE wins; NROS_SHARED_CACHE_SIZE sets it per host.
    export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-${NROS_SHARED_CACHE_SIZE:-30G}}"
    export NROS_SHARED_CACHE_ON=1
}
