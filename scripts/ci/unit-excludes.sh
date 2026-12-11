#!/usr/bin/env bash
# The unit lane's `--exclude` flags, from the one list both of its runners
# share: scripts/ci/unit-excludes.txt. `just test-unit` and `just ci quick`
# each spelled the list by hand, and so did quick-scope.py; a crate added to
# one would have run in the other. `just check quick-scope` refuses a literal
# `--exclude` in either recipe.
#
#   nros_unit_exclude_args   sets the array UNIT_EXCLUDE_ARGS

nros_unit_exclude_args() {
    local f line
    f="$(dirname "${BASH_SOURCE[0]}")/unit-excludes.txt"
    UNIT_EXCLUDE_ARGS=()
    [ -f "$f" ] || { echo "unit-excludes: $f is missing" >&2; return 1; }
    while IFS= read -r line || [ -n "$line" ]; do
        line="${line%%#*}"
        line="${line//[[:space:]]/}"
        [ -n "$line" ] && UNIT_EXCLUDE_ARGS+=(--exclude "$line")
    done <"$f"
    [ "${#UNIT_EXCLUDE_ARGS[@]}" -gt 0 ] || { echo "unit-excludes: $f names no crate" >&2; return 1; }
}
