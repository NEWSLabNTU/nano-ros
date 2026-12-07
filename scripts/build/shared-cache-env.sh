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
nros_shared_cache_env() {
    local conf="${XDG_CONFIG_HOME:-$HOME/.config}/nano-ros/shared-cache.env"
    if [ -f "$conf" ]; then
        # shellcheck disable=SC1090
        set -a; . "$conf"; set +a
    fi
    [ -n "${NROS_SHARED_CACHE_REMOTE:-}" ] || return 0
    local dir="${NROS_SHARED_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/sccache-nano-ros}"
    export SCCACHE_DIR="${dir%/}"
    # The uid WITHOUT `id`: the rustc wrapper may run under a PATH that holds
    # only its own tools (check-rustc-wrapper-staticlib drives it that way),
    # and a missing `id` made the port `4400 +  % 1000`, a syntax error, on
    # every host with a config (2026-12-03). bash's UID, else the kernel's own
    # answer read with builtins only, else `id` if there is one.
    local uid="${UID:-}" k v
    if [ -z "$uid" ] && [ -r /proc/self/status ]; then
        while read -r k v _; do
            [ "$k" = "Uid:" ] && { uid="$v"; break; }
        done < /proc/self/status
    fi
    if [ -z "$uid" ] && command -v id >/dev/null 2>&1; then uid="$(id -u)"; fi
    case "$uid" in ''|*[!0-9]*) uid=0 ;; esac
    export SCCACHE_SERVER_PORT="${NROS_SHARED_CACHE_PORT:-$((4400 + uid % 1000))}"
    # The local cap, so a server started OUTSIDE `just` (the pull restarts
    # it) caps where the justfile's does, not at sccache's own 10G default
    # (issue 3156: 175's env had none, with 31G on disk). An explicit
    # SCCACHE_CACHE_SIZE wins; NROS_SHARED_CACHE_SIZE sets it per host.
    export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-${NROS_SHARED_CACHE_SIZE:-30G}}"
    export NROS_SHARED_CACHE_ON=1
}
