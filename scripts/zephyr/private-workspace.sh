#!/usr/bin/env bash
# scripts/zephyr/private-workspace.sh <checkout> <line> [--if-needed]
#
# GitHub #6837 -- a private FULL copy of the host's shared Zephyr workspace for
# <line>, for a checkout whose patch set is not main's. The shared workspace
# (`$NROS_HOME/workspaces/zephyr/<line>`) takes main's set only; a branch with
# a different one builds in this copy, and `nros build` keeps the copy on the
# branch's set (it carries `.nros-private-workspace`, which names the line).
#
# `cp -a`, never `cp -al`: the patch scripts write files in place, and a
# hardlinked copy would carry each edit back into the shared tree.
#
# Prints `export NROS_ZEPHYR_WORKSPACE=<copy>` on stdout. With --if-needed
# (what `just ci gate` runs) it copies and prints only when the checkout's set
# differs from main's AND has something to write in the shared workspace;
# otherwise, and when NROS_ZEPHYR_WORKSPACE is already set, it prints nothing.
# Notes go to stderr.
set -euo pipefail

co="${1:?usage: private-workspace.sh <checkout> <line> [--if-needed]}"
line="${2:?usage: private-workspace.sh <checkout> <line> [--if-needed]}"
mode="${3:-}"
co="$(cd "$co" && pwd)"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=scripts/lib/zephyr-patchset.sh
source "$here/scripts/lib/zephyr-patchset.sh"
# shellcheck source=scripts/build/build-root.sh
source "$here/scripts/build/build-root.sh"

src="${NROS_HOME:-$HOME/.nros}/workspaces/zephyr/$line"

if [ "$mode" = "--if-needed" ]; then
    if [ -n "${NROS_ZEPHYR_WORKSPACE:-}" ]; then
        exit 0 # the run already names its workspace
    fi
    if [ ! -d "$src/zephyr" ] || ! nros_zephyr_ws_is_shared "$src"; then
        exit 0 # no shared workspace for this line on this host
    fi
    set_now="$(nros_patch_set_of "$co")"
    if [ "${set_now%% *}" != "branch" ] || nros_patch_set_check_clean "$co" "$src"; then
        exit 0 # main's set, or nothing of the branch's left to write there
    fi
    echo "private-workspace: this checkout's Zephyr $line patch set is not main's" >&2
    echo "  (it differs in: ${set_now#* }); building in a private copy" >&2
    echo "  instead of the shared $src (GitHub #6837)." >&2
elif [ -n "$mode" ]; then
    echo "private-workspace: unknown option '$mode'" >&2
    exit 2
fi

if [ ! -d "$src/zephyr" ] || [ ! -d "$src/.west" ]; then
    echo "private-workspace: $src is not a provisioned workspace (just zephyr setup)" >&2
    exit 1
fi

dst="$(NROS_REPO_ROOT="$co" nros_build_root)/zephyr-private/$line"
if [ -d "$dst/zephyr" ] && [ -f "$dst/.nros-private-workspace" ]; then
    echo "private-workspace: reusing $dst" >&2
elif [ -e "$dst" ]; then
    echo "private-workspace: $dst exists and is not a copy this script made; move it aside" >&2
    exit 1
else
    rm -rf -- "${dst:?}.partial"
    mkdir -p "$(dirname "$dst")"
    echo "private-workspace: copying $src -> $dst (a full copy, not hardlinks)" >&2
    cp -a "$src" "$dst.partial"
    {
        echo "line=$line"
        echo "source=$src"
        echo "checkout=$co"
        echo "made=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    } >"$dst.partial/.nros-private-workspace"
    mv "$dst.partial" "$dst"
fi
echo "export NROS_ZEPHYR_WORKSPACE=$dst"
