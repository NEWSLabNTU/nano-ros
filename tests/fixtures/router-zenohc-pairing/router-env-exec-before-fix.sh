# The router start function as it was BEFORE the libzenohc pairing fix:
# `nros_router_env_exec` from scripts/dev/zenohd.sh at the parent of commit
# 959698d4ab (GitHub #6916), copied verbatim. It is the negative control of
# tests/router-zenohc-pairing-tests.sh, which must see the defect here. It is
# checked in rather than read from git history so the control runs in every
# clone, shallow ones included (GitHub #7292). Never edit it to track the live
# function: the point is that it does not.

nros_router_env_exec() {
    local bin="${1:?nros_router_env_exec: a router path is required}" dir prefix
    dir="$(dirname "$bin")"
    prefix="$(dirname "$(dirname "$dir")")"
    # "Sourced" means the prefix's lib dir is on the loader path, which is
    # what running needs -- not AMENT_PREFIX_PATH naming the prefix: issue
    # 2344's runner image sets that as a plain ENV with nothing sourced.
    if [ "$(basename "$dir")" = "rmw_zenoh_cpp" ] && [ -f "$prefix/setup.bash" ] \
       && [[ ":${LD_LIBRARY_PATH:-}:" != *":$prefix/lib:"* ]]; then
        # setup.bash reads unset variables, so it cannot run under `set -u`.
        set +u
        # shellcheck disable=SC1091
        . "$prefix/setup.bash"
    fi
    if command -v setpriv >/dev/null 2>&1 \
       && setpriv --help 2>&1 | grep -q -- '--pdeathsig'; then
        exec setpriv --pdeathsig KILL -- "$bin"
    fi
    exec "$bin"
}
