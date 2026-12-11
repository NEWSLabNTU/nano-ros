# shellcheck shell=bash
# How every script here configures a NuttX tree (`build-nuttx.sh`,
# `make-road-build.sh`). Sourced, never run.
#
# A board's kernel config is a FRAGMENT over an upstream NuttX config: it
# `#include`s that config and lists only what this board does differently.
# NuttX's own `tools/configure.sh` expands it (`tools/process_config.sh`),
# then resolves it with `make olddefconfig`. configure.sh's host step
# (`tools/sethost.sh`) runs `kconfig-tweak`, and olddefconfig runs
# `kconfig-conf`. Both come from the kconfig-frontends tools, and nothing
# else ships `kconfig-tweak`, so a NuttX build REQUIRES them: on Debian and
# Ubuntu that is the `kconfig-frontends-nox` package.
#
# nros_nuttx_kconfig_frontend
#   Returns 0 when both tools are on PATH; otherwise says which are missing
#   and how to install them, and returns 1.
nros_nuttx_kconfig_frontend() {
    local missing=() tool
    for tool in kconfig-conf kconfig-tweak; do
        command -v "$tool" &>/dev/null || missing+=("$tool")
    done
    [ "${#missing[@]}" -eq 0 ] && return 0
    {
        echo "ERROR: configuring a NuttX kernel needs the kconfig-frontends tools,"
        echo "  and this host has no ${missing[*]}."
        echo "  Install them, then re-run the build:"
        echo "    Debian/Ubuntu:  sudo apt install kconfig-frontends-nox"
        echo "    elsewhere:      build kconfig-frontends from source, as NuttX's"
        echo "                    own setup guide describes"
        echo "  (\`nros setup <nuttx board> --sudo\` installs them too.)"
    } >&2
    return 1
}

# nros_nuttx_configure <nuttx-dir> <apps-dir> <defconfig> <board-makedefs> <stage-dir>
#   Configure <nuttx-dir> from the board fragment <defconfig> with NuttX's
#   own `tools/configure.sh`. The caller distcleans first: configure.sh
#   refuses a tree that is already configured, and the caller may have apps
#   to stage between the distclean and the configure.
#   configure.sh takes an out-of-tree board config as a DIRECTORY that holds
#   `defconfig` with `Make.defs` beside it. So the fragment is staged into
#   <stage-dir> next to a link to the board's <board-makedefs> (an absolute
#   path into the kernel's own boards/ tree).
#   <apps-dir> reaches configure.sh relative to <nuttx-dir>, which is the only
#   form it accepts.
nros_nuttx_configure() {
    local nuttx_dir="$1" apps_dir="$2" defconfig="$3" makedefs="$4" stage="$5"
    nros_nuttx_kconfig_frontend || return 1
    if [ ! -f "$makedefs" ]; then
        echo "ERROR: no board Make.defs at $makedefs" >&2
        return 1
    fi
    mkdir -p "$stage"
    cp "$defconfig" "$stage/defconfig"
    ln -sfn "$makedefs" "$stage/Make.defs"
    local apps_rel
    apps_rel="$(realpath --relative-to="$nuttx_dir" "$apps_dir")"
    (
        cd "$nuttx_dir" || exit 1
        rm -f .config Make.defs defconfig
        tools/configure.sh -a "$apps_rel" "$stage"
    ) || return 1
    nros_nuttx_own_makedefs "$nuttx_dir"
}

# nros_nuttx_own_makedefs <nuttx-dir>
#
# #6443 -- NuttX's configure.sh LINKS the tree's Make.defs to its source, and
# ours is the stage dir under `build/nuttx-configure/<id>/`, itself a link to
# the board's file. So the configured tree depended on a build dir that may
# go away (an operator clearing `build/`, a moved checkout, or a pre-1840
# tree linking into ANOTHER checkout). With the link dangling, the distclean
# below skipped as "nothing configured" while `.config` and every object of
# the old arch remained, and an arch switch exported them. The tree now owns
# a COPY: its Make.defs names nothing outside it.
nros_nuttx_own_makedefs() {
    local mk="$1/Make.defs" src
    [ -L "$mk" ] || return 0
    if ! src="$(readlink -e "$mk")"; then
        echo "ERROR: $mk is a dangling link ($(readlink "$mk")); reconfigure the tree" >&2
        return 1
    fi
    cp --remove-destination "$src" "$mk"
}

# nros_nuttx_distclean  (in the NuttX tree, $PWD)
#
# `make distclean`, which removes the configured build: every object, the
# archives, `.config` and `Make.defs`. Issues 2773/2807: a half-done one
# leaves the previous arch's objects, so a failure is fatal.
#
# #6443 -- it is keyed on `.config` alone. A tree with `.config` but no usable
# Make.defs (a dangling link, see nros_nuttx_own_makedefs) IS configured and
# holds objects; NuttX's make cannot run without Make.defs, so it is restored
# from the board `.config` names (`nros_nuttx_board_makedefs`, the rule the
# configure used) and the distclean then runs. If it cannot be derived, the
# clean REFUSES: skipping it is how an arch switch exported the old arch.
nros_nuttx_distclean() {
    local log rc=0 mk
    if [ ! -f .config ]; then
        echo "  (no .config in $PWD: no configured build to distclean)"
        return 0
    fi
    if [ ! -f Make.defs ]; then
        if ! declare -F nros_nuttx_board_makedefs >/dev/null \
            || ! mk="$(nros_nuttx_board_makedefs "$PWD" .config)"; then
            echo "build-nuttx.sh: $PWD has a .config but no usable Make.defs" \
                "($(readlink Make.defs 2>/dev/null || echo absent)), and the board's" \
                "cannot be derived from .config; refusing to skip the distclean," \
                "since the configured build's objects would reach the next one." >&2
            return 1
        fi
        echo "  Make.defs unusable ($(readlink Make.defs 2>/dev/null || echo absent));" \
            "restored from .config's board: $mk"
        cp --remove-destination "$mk" Make.defs
    fi
    log="${PROJECT_ROOT:-$PWD}/build/nuttx-configure/distclean.log"
    mkdir -p "$(dirname "$log")"
    make distclean >"$log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
        # Issues 2773/2807: a half-done distclean leaves the previous arch's objects.
        echo "build-nuttx.sh: 'make distclean' failed (rc $rc) in $PWD; the previous" \
            "configuration's objects would reach this build." >&2
        echo "  full output: $log" >&2
        tail -n 20 "$log" | sed 's/^/  | /' >&2
        return 1
    fi
}

# #6443 -- the export machine check, the one spelling build-nuttx.sh's two
# decisions use. NROS_NUTTX_EXPORT_CHECK replaces the checker (tests only: a
# real check needs cross-built archives).
_nros_nuttx_export_check() { # <export-dir> <arch>
    if [ -n "${NROS_NUTTX_EXPORT_CHECK:-}" ]; then
        "$NROS_NUTTX_EXPORT_CHECK" "$@"
    else
        python3 "$PROJECT_ROOT/scripts/nuttx/check-export-machine.py" "$@"
    fi
}

# nros_nuttx_export_foreign <export-dir> <arch>
#   0 when an export EXISTS and holds another machine's object, keyed or not.
#   A refused export never gets a key, so a check that ran only for a keyed
#   export never re-examined a poisoned one (#6443, 243's m596 tree).
nros_nuttx_export_foreign() {
    [ -d "$1" ] || return 1
    ! _nros_nuttx_export_check "$1" "$2" 2>/dev/null
}

# nros_nuttx_accept_export <export-dir> <arch> <tree-marker>
#   0 when the export holds only <arch> objects. Otherwise the check's verdict
#   is printed, the tree marker is dropped so the next build reconfigures and
#   distcleans instead of rebuilding over the same objects, and 1 is returned.
nros_nuttx_accept_export() {
    _nros_nuttx_export_check "$1" "$2" && return 0
    rm -f "$3"
    return 1
}
