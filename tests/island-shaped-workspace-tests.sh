#!/usr/bin/env bash
# tests/island-shaped-workspace-tests.sh -- phase-567 W4.
#
# The island-shaped workspace (examples/workspaces/island-shaped), built the
# way the safety island builds, so a layout the island hit breaks the merge
# queue (`check-workspace-all`) and not a downstream build:
#
#   (K runs first: it needs no build.)
#   D  the snapshot's NROS_DERIVED_* counts equal this census (issue 2957)
#   R  this tree's CLI renders the Zephyr image as the snapshot records
#      (`nros dev image leaf-system`, issue 2957 gap 2)
#   M  the model records both sibling-package param files (absolute and
#      $(dirname)-relative) as absolute inputs, and every consumer reads it
#      (issue 2615: model_gate refused every absolute input)
#   C  `nros configure --census island_bringup:freertos` builds the native
#      image of the C and Rust components, runs it and records the census
#   B  `nros build island_bringup:freertos`, the board build, with its pools
#      stated above the derived counts
#   K  check-knob-delivery over the committed snapshot of the Zephyr image's
#      configured build dir, whose Kconfig fragment states the pools above the
#      derived counts (issue 2618). The merge queue has no west workspace; the
#      daily Zephyr lane (`just check island-shaped-zephyr`) checks the live
#      build dir and fails when the snapshot differs from it.
#
# PRECONDITIONS ARE HARD FAILURES (issue 1758): the in-tree `nros` on PATH,
# arm-none-eabi-gcc and the FreeRTOS kernel + lwIP sources (`nros setup --tool
# arm-none-eabi-gcc --source freertos-kernel --source lwip`).
#
# Usage: ./tests/island-shaped-workspace-tests.sh
# Exit:  0 all steps held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
WS="$PROJECT_ROOT/examples/workspaces/island-shaped"
FIXTURE="$PROJECT_ROOT/tests/fixtures/knob-delivery/island-shaped-zephyr"
MODEL="$WS/build/nros/models/island_bringup/system_model.yaml"

step() { printf '\n== island-shaped %s ==\n' "$*"; }
fail() {
    printf 'island-shaped-workspace: FAIL -- %s\n' "$*" >&2
    exit 1
}

# shellcheck source=scripts/build/cargo.sh
source "$PROJECT_ROOT/scripts/build/cargo.sh"
# issue 1850 -- this checkout's CLI. The cmake modules resolve `nros` off PATH,
# and another checkout's binary there would configure this tree with that
# checkout's codegen (issue 0363), so put this one first; and pin the cmake
# package search and the checkout the CLI reports against the same way.
NROS_BIN="$(nros_cli_bin --checkout-only)" || NROS_BIN=""
[ -n "$NROS_BIN" ] || fail "this checkout's nros CLI is not built (just setup-cli)"
export PATH="$(dirname "$NROS_BIN"):$PATH"
export nano_ros_ROOT="$PROJECT_ROOT"
export NROS_REPO_DIR="$PROJECT_ROOT"

# Buildless first, so a refusal here costs seconds.
step "K: knob delivery over the Zephyr build-dir snapshot"
python3 "$PROJECT_ROOT/scripts/check-knob-delivery.py" "$FIXTURE" ||
    fail "check-knob-delivery refused the island-shaped Zephyr image's snapshot ($FIXTURE)"

# A clean tree: a model or a stamp left by an earlier run must not decide
# whether this one passes.
rm -rf "$WS/build" "$WS/generated"
cd "$WS" || fail "no workspace at $WS"

step "C: configure + census (island_bringup:freertos)"
nros configure --census island_bringup:freertos ||
    fail "configure --census refused the workspace (see the output above)"

# Issue 2957 -- the census half of the Zephyr snapshot, with no west
# workspace. The Zephyr image's configure takes its NROS_DERIVED_* counts from
# this same census (measured equal on 2026-11-25), so a change that moves a
# derived count (issue 2886) fails here, on the pull request, instead of in
# the next nightly.
step "D: the snapshot's derived counts equal this census"
# The census build dir is the one configured dir under build/ with a derived
# inventory, the metadata probe's aside (it counts a different program).
mapfile -t inventories < <(find "$WS/build" -path "$WS/build/nros-metadata" -prune -o \
    -path '*/nros/entity_inventory.cmake' -print)
wait $! || fail "could not list the inventories under $WS/build"
[ "${#inventories[@]}" -eq 1 ] ||
    fail "expected one census inventory under $WS/build, found ${#inventories[@]}: ${inventories[*]:-none}"
census_dir="$(dirname "$(dirname "${inventories[0]}")")"
printf 'census build dir: %s\n' "$census_dir"
python3 "$PROJECT_ROOT/scripts/knob-delivery-fixture.py" diff-derived "$census_dir" "$FIXTURE" ||
    fail "the Zephyr snapshot's derived counts differ from this tree's census"

# Issue 2957 (gap 2) -- the CLI half, with no west workspace. The Zephyr
# image's configure reads what `nros dev image leaf-system` renders for it; the
# snapshot records that command and its output, so this tree's CLI renders it
# again here. A change to the CLI alone that moves a knob fails on the pull
# request instead of in the next nightly.
step "R: this tree's CLI renders the Zephyr image as the snapshot records"
python3 "$PROJECT_ROOT/scripts/knob-delivery-fixture.py" diff-rendered "$FIXTURE" "$NROS_BIN" ||
    fail "this tree's CLI renders the Zephyr image differently from the snapshot"

step "M: the sibling param files are absolute model inputs"
[ -f "$MODEL" ] || fail "no model at $MODEL"
n=$(grep -cE "^  - path: /.*/src/c_controller_pkg/config/.*\\.param\\.yaml$" "$MODEL")
[ "$n" -eq 2 ] ||
    fail "expected the 2 sibling param files as absolute inputs in $MODEL, found $n -- the workspace no longer has the issue-2615 shape"

step "B: board build (island_bringup:freertos, pools raised)"
nros build island_bringup:freertos ||
    fail "the board build refused the workspace (see the output above)"

printf '\nisland-shaped-workspace: every step held.\n'
