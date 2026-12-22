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
#   I  every file and directory search the Zephyr image's configure stamp
#      covers (`nros locate configured`) is in the snapshot's inputs.txt, so
#      a change that makes the CLI read MORE files cannot slip past the
#      trailer gate (GitHub #7112)
#   M  the model records both sibling-package param files (absolute and
#      $(dirname)-relative) as absolute inputs, and every consumer reads it
#      (issue 2615: model_gate refused every absolute input)
#   C  `nros configure --census island_bringup:freertos` builds the native
#      image of the C and Rust components, runs it and records the census
#   B  `nros build island_bringup:freertos`, the board build, with its pools
#      stated above the derived counts
#   G  the same workspace with its packages in group folders
#      (`src/<group>/<pkg>`, the bringup two deep) and no `package_paths`
#      builds the same board image: the same declared capabilities, and the
#      same RAM to the byte, so no setting was lost on the way (#6333)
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

# GitHub #7112 -- the trailer gate (`check island-snapshot-inputs`) decides
# from inputs.txt, so a change that ADDS an input touches no listed file and
# reads as needing no live check: #7059 made planning read every platform's
# `nros-platform.toml`, merged green, and staled main's snapshot. The CLI's
# half of the configure-input edge is the stamp's own input list, which needs
# no west workspace, so configure here and hold the stamp to the snapshot.
# A bare configure, so a host with no Zephyr tree (the hosted workspace-all
# job) skips the image with a stamp instead of failing: planning reads every
# input before the host refuses, so the skipped stamp records the same list
# as a full configure (measured on 118: the same 25 files and 3 searches).
step "I: the Zephyr image's stamp reads nothing the snapshot does not list"
nros configure . ||
    fail "nros configure refused the workspace (see the output above)"
python3 "$PROJECT_ROOT/scripts/knob-delivery-fixture.py" diff-stamp-inputs \
    . island_bringup:zephyr "$FIXTURE" "$NROS_BIN" ||
    fail "the Zephyr image's configure reads inputs the snapshot does not list"

step "B: board build (island_bringup:freertos, pools raised)"
FLAT_LOG="$WS/build/island-flat-build.log"
nros build island_bringup:freertos 2>&1 | tee "$FLAT_LOG"
[ "${PIPESTATUS[0]}" -eq 0 ] ||
    fail "the board build refused the workspace (see the output above)"

# ram_of <log> -- the `(text .. data N + bss N in RAM ..)` pair of a build.
ram_of() { grep -oE 'data [0-9]+ \+ bss [0-9]+ in RAM' "$1" | tail -1; }
# caps_of <workspace> -- the capability axes the CMake configure was given.
caps_of() { find "$1/build" -name nros_capabilities.cmake -path '*freertos*' -exec grep -h '^set(NROS_FEATURES' {} +; }

step "G: the same image from group folders"
GROUPED="$PROJECT_ROOT/build/island-shaped-grouped"
rm -rf "$GROUPED"
mkdir -p "$GROUPED"
git ls-files -z | xargs -0 cp --parents -t "$GROUPED" ||
    fail "could not copy the workspace to $GROUPED"
mkdir -p "$GROUPED/src/system/control" "$GROUPED/src/nodes"
# The bringup's `$(dirname)`-relative param file climbs to its sibling, so the
# two move together.
mv "$GROUPED/src/island_bringup" "$GROUPED/src/c_controller_pkg" "$GROUPED/src/system/control/"
mv "$GROUPED/src/rust_monitor_pkg" "$GROUPED/src/nodes/"
cd "$GROUPED" || fail "no workspace at $GROUPED"
# B owns the stack-floor walk on this image: it is the same image, and B walks
# it at build. G skips it, about 80 s on a hosted runner. G asserts the
# capabilities and the RAM, and neither moves with the walk: measured on this
# workspace, walk on and off both give data 15516 + bss 819100, and this
# workspace states no `stack_floor = "raise"`. The flash TEXT does move
# (3728 B, GitHub #7272), but G compares RAM, not the whole size line, so
# that is outside what G checks. The comparison below is between this
# walk-off build and B's walk-on one, so a walk that moved RAM would fail it.
export NROS_STACK_FLOOR=OFF
nros configure --census island_bringup:freertos ||
    fail "configure --census refused the grouped workspace"
nros build island_bringup:freertos 2>&1 | tee build/island-grouped-build.log
[ "${PIPESTATUS[0]}" -eq 0 ] ||
    fail "the board build refused a bringup in a group folder (see the output above)"
[ -n "$(caps_of "$WS")" ] && [ "$(caps_of "$GROUPED")" = "$(caps_of "$WS")" ] ||
    fail "the grouped image was configured with other capabilities: \`$(caps_of "$GROUPED")\`, flat \`$(caps_of "$WS")\`"
[ -n "$(ram_of "$FLAT_LOG")" ] && [ "$(ram_of build/island-grouped-build.log)" = "$(ram_of "$FLAT_LOG")" ] ||
    fail "the grouped image's RAM differs: \`$(ram_of build/island-grouped-build.log)\`, flat \`$(ram_of "$FLAT_LOG")\`"

printf '\nisland-shaped-workspace: every step held.\n'
