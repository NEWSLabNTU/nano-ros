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
    export SCCACHE_SERVER_PORT="${NROS_SHARED_CACHE_PORT:-$((4400 + $(id -u) % 1000))}"
    export NROS_SHARED_CACHE_ON=1
}
