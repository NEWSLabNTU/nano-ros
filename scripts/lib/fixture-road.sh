#!/usr/bin/env bash
# The road a `[[workspace_fixture]]` row builds on (issue 2463): its authored
# `builder` (the record's 15th column) when it states one, else its language
# (`rust` -> cargo, anything else -> cmake).
#
# The ONE bash spelling. Its twins are `row_road` in
# `scripts/build/workspace-fixture-units.py` and `road` in
# `packages/testing/nros-tests/src/fixtures/migrated_leaf.rs`;
# `check-workspace-fixture-road` holds the bash and Python ones to each other
# over every manifest row, and the Rust one has a unit test over the same
# table. A hand-written copy of this in `workspace-fixtures-build.sh` once
# tested the variable it was assigning, so every row with no `builder`
# stopped at `road: unbound variable`.
#
# Usage: nros_ws_row_road <lang> <builder>   (prints `cargo` or `cmake`)
nros_ws_row_road() {
    local lang="${1-}" builder="${2-}"
    if [ -n "$builder" ]; then
        printf '%s\n' "$builder"
    elif [ "$lang" = rust ]; then
        printf 'cargo\n'
    else
        printf 'cmake\n'
    fi
}

# The directory a row's `.nros-workspace-fixture.<id>.inputsig` stamp lives in,
# relative to the row's `dir` (issue 3163). It follows the ROAD, like the
# artifacts beside it: cargo -> the row's `target_dir` (default `target`),
# cmake -> its `build_subdir`. The fixture build writes the stamp here and the
# staleness check reads it here; a reader that chose by LANGUAGE looked in
# `target/` for a Rust row built on the cmake road and called every such row
# missing. Its Python twin is `row_artifact_root` in
# `scripts/build/fixtures-manifest.py` (`<dir>/<this>`), which the test-side
# resolver reads; `check-workspace-fixture-road` holds the two to each other.
#
# Usage: nros_ws_row_stamp_dir <lang> <builder> <build_subdir> <target_dir>
#        (prints the dir, empty when the row names none)
nros_ws_row_stamp_dir() {
    local lang="${1-}" builder="${2-}" build_subdir="${3-}" target_dir="${4-}"
    if [ "$(nros_ws_row_road "$lang" "$builder")" = cargo ]; then
        printf '%s\n' "${target_dir:-target}"
    else
        printf '%s\n' "$build_subdir"
    fi
}
