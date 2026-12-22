#!/bin/bash
# tests/fixtures-manifest-subcommands-tests.sh -- every subcommand runs
#
# `scripts/build/fixtures-manifest.py` is read by build scripts through
# `while ... done < <(python3 fixtures-manifest.py <cmd>)`, and a process
# substitution drops the producer's exit status (issue 2424). So a subcommand
# that crashes reads, to its consumer, as an EMPTY listing. That happened:
# #3449 added a module function `west_rows()` while `main()` later assigned a
# local `west_rows = [...]`, which made the name local for all of `main()`;
# `west-overrides` raised UnboundLocalError and every Zephyr row built with no
# west overrides, silently, until issue 2363's fix.
#
# This runs every subcommand against the real manifest and fails on a non-zero
# exit or a Python traceback. The subcommand list is read from the script's
# own argparse `--help`, so a new subcommand is covered without editing this
# file; one that needs arguments gets them from ARGS below, and a subcommand
# this file has never seen still runs with none.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/lib/grep-q.sh
source "$ROOT/scripts/lib/grep-q.sh"
manifest_py="$ROOT/scripts/build/fixtures-manifest.py"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# The argparse choices line: `{list,list-workspaces,...}`.
help_rc=0
help="$(python3 "$manifest_py" --help 2>&1)" || help_rc=$?
if [ "$help_rc" -ne 0 ]; then
    echo "FAIL: fixtures-manifest.py --help exited $help_rc:" >&2
    sed 's/^/       /' <<< "$help" >&2
    exit 1
fi
if ! braces="$(grep -m1 -oE '\{[a-z0-9,-]+\}' <<< "$help")"; then
    echo "FAIL: no subcommand list found in fixtures-manifest.py --help" >&2
    exit 1
fi
choices="${braces//[\{\}]/}"
choices="${choices//,/ }"

# Arguments for the subcommands that refuse to run without one.
first_id="$(grep -m1 -oE '^id = "[^"]+"' "$ROOT/examples/fixtures.toml" | cut -d'"' -f2)"
# `lane-dirs` and `lane-boards` refuse without a lane's coordinates (each
# names a scope); give them one real coordinate.
printf 'linux,rust,zenoh\n' > "$WORK/coords"
declare -A ARGS=(
    [describe-id]="--id $first_id"
    [lane-dirs]="--coords-from $WORK/coords"
    [lane-boards]="--coords-from $WORK/coords"
)

fail=0
n=0
for cmd in $choices; do
    n=$((n + 1))
    rc=0
    # shellcheck disable=SC2086  # ARGS values are deliberately word-split
    python3 "$manifest_py" "$cmd" ${ARGS[$cmd]:-} >"$WORK/out" 2>"$WORK/err" || rc=$?
    traced=1
    nros_grep_q '^Traceback' "$WORK/err" || traced=$?
    if [ "$rc" -ne 0 ] || [ "$traced" -eq 0 ]; then
        echo "FAIL: fixtures-manifest.py $cmd ${ARGS[$cmd]:-} exited $rc:" >&2
        tail -n 8 "$WORK/err" | sed 's/^/       /' >&2
        fail=1
    else
        echo "ok   $cmd"
    fi
done

# GitHub #6743 -- `lane-boards` takes exactly one of `--coords-from` and
# `--every-row`. A caller that lost its scope is refused, never handed every
# board, and `--every-row` (the `all` lane) names a board each coordinate
# file does: the tier-preconditions check reads its boards from it.
for bad in "" "--coords-from $WORK/coords --every-row"; do
    # shellcheck disable=SC2086  # deliberately word-split
    if python3 "$manifest_py" lane-boards $bad >/dev/null 2>&1; then
        echo "FAIL: lane-boards ${bad:-with no scope} was not refused" >&2
        fail=1
    fi
done
every="$(python3 "$manifest_py" lane-boards --every-row)"
some="$(python3 "$manifest_py" lane-boards --coords-from "$WORK/coords")"
if [ -z "$some" ] || [ -n "$(comm -23 <(sort <<< "$some") <(sort <<< "$every"))" ]; then
    echo "FAIL: lane-boards --every-row is not a superset of a lane's boards:" >&2
    echo "       every-row: $(tr '\n' ' ' <<< "$every")" >&2
    echo "       linux,rust,zenoh: $(tr '\n' ' ' <<< "$some")" >&2
    fail=1
else
    echo "ok   lane-boards scope (refused without one; --every-row holds every lane's boards)"
fi

# GitHub #7221 -- every board `lane-boards` names is one the SDK index has a
# `[board.*]` row for, because the tier-preconditions probe looks each up
# there and remedies it with `nros setup <board>`. A board example keyed by an
# alias (`freertos`, for mps2-an385-freertos) used to be named by the alias,
# which no index row and no setup run could satisfy.
unknown=""
for b in $every; do
    python3 "$ROOT/scripts/lib/index_tool.py" board-packages "$b" >/dev/null 2>&1 || unknown="$unknown $b"
done
has_an385=0
case $'\n'"$every"$'\n' in *$'\nmps2-an385-freertos\n'*) has_an385=1 ;; esac
if [ -n "$unknown" ] || [ "$has_an385" -eq 0 ]; then
    echo "FAIL: lane-boards names board(s) the SDK index has no [board.*] for:${unknown:- (none; but mps2-an385-freertos is missing)}" >&2
    fail=1
else
    echo "ok   lane-boards names only boards the SDK index knows (mps2-an385-freertos, not its alias freertos)"
fi

# GitHub #7047 -- `lane-sources` derives a build's platform sources from its
# rows. The `linux` module lane builds the compile-check stage unnarrowed, so
# its `nuttx_env_probe` row needs the NuttX kernel and apps; a lane holding
# only linux coordinates needs no platform source (the negative control); and
# a lane holding a nuttx coordinate needs both.
printf 'nuttx,c,zenoh\n' > "$WORK/nuttx-coords"
linux_mod="$(python3 "$manifest_py" lane-sources --platform linux)"
linux_coords="$(python3 "$manifest_py" lane-sources --coords-from "$WORK/coords")"
nuttx_coords="$(python3 "$manifest_py" lane-sources --coords-from "$WORK/nuttx-coords")"
want_nuttx() { nros_grep_q -x nuttx-kernel <<< "$1" && nros_grep_q -x nuttx-apps <<< "$1"; }
if ! want_nuttx "$linux_mod" || ! want_nuttx "$nuttx_coords" || [ -n "$linux_coords" ]; then
    echo "FAIL: lane-sources does not follow the rows:" >&2
    echo "       --platform linux: $(tr '\n' ' ' <<< "$linux_mod")" >&2
    echo "       linux,rust,zenoh: $(tr '\n' ' ' <<< "$linux_coords")" >&2
    echo "       nuttx,c,zenoh: $(tr '\n' ' ' <<< "$nuttx_coords")" >&2
    fail=1
else
    echo "ok   lane-sources (a NuttX row needs the NuttX sources; a linux-only lane needs none)"
fi

if [ "$fail" -ne 0 ]; then
    exit 1
fi
echo "fixtures-manifest-subcommands: OK ($n subcommands ran clean against examples/fixtures.toml)"
