# scripts/zephyr/armfvp-env.sh -- sourced, not run.
#
# Zephyr's `cmake/emu/armfvp.cmake` runs
# `find_program(ARMFVP ... PATHS ENV ARMFVP_BIN_PATH)` when the image is
# CONFIGURED and caches the answer. A build dir configured with no
# `ARMFVP_BIN_PATH` caches `ARMFVP-NOTFOUND`, and `west build -t run` does not
# reconfigure an unchanged dir, so a path exported only at run time is never
# searched: the run dies with exit code 127 in `run_armfvp`. Nothing pins the
# value -- `cmake <build-dir>` with the variable set finds the model -- so the
# answer is to export it at every configure, and to reconfigure a dir that
# missed it before running.
#
# Every road that configures or runs an FVP image goes through these two
# functions: the `just zephyr build-fvp-*` / `run-fvp-*` recipes and the
# Zephyr fixture lane (`zephyr-fixture-run-one.sh`). The model is
# user-provided, so neither function installs anything.

# shellcheck source=scripts/lib/grep-q.sh
source "$(dirname "${BASH_SOURCE[0]}")/../lib/grep-q.sh"

# Export ARMFVP_BIN_PATH from `resolve-fvp-bin.sh`, best-effort: building an
# FVP image needs only the aarch64 SDK, never the model, so an unresolvable
# model leaves the variable as it was and the build goes on.
#   $1 = the nano-ros checkout root
nros_armfvp_export() {
    local dir
    if dir="$(bash "$1/scripts/zephyr/resolve-fvp-bin.sh" 2>/dev/null)"; then
        export ARMFVP_BIN_PATH="$dir"
    fi
}

# Before a run: a build dir whose cache says `ARMFVP-NOTFOUND` was configured
# without the model, so re-run its configure (with ARMFVP_BIN_PATH exported by
# the caller) rather than letting the run fail with 127. Never a wipe: the
# configure re-searches a cached NOTFOUND by itself. Returns non-zero, naming
# the variable, when the model is still not found.
#   $1 = the image's build dir
nros_armfvp_cache_refresh() {
    local build_dir="$1" cache="$1/CMakeCache.txt" notfound='ARMFVP:FILEPATH=ARMFVP-NOTFOUND'
    local rc=0
    [ -f "$cache" ] || return 0
    # A cache that names the model needs nothing. nros_grep_q exits 2 on a
    # grep that did not run, rather than reading it as "found".
    nros_grep_q -xF "$notfound" "$cache" || rc=$?
    [ "$rc" -eq 0 ] || return 0
    echo "note: $build_dir was configured without ARMFVP_BIN_PATH; re-running its configure so it finds the model" >&2
    rc=0
    cmake "$build_dir" >/dev/null || rc=$?
    if [ "$rc" -eq 0 ]; then
        nros_grep_q -xF "$notfound" "$cache" && rc=1 || :
    fi
    if [ "$rc" -ne 0 ]; then
        echo "error: $build_dir still finds no FVP model. Set ARMFVP_BIN_PATH to the directory holding ${ARMFVP_BIN_NAME:-FVP_BaseR_AEMv8R}, then run \`cmake $build_dir\`." >&2
        return 1
    fi
}
