#!/usr/bin/env bash
# `just ci quick` — turn one workspace's package list from quick-scope.py into
# the nextest filterset and the clippy `-p` list. Sourced by just/ci.just.
#
#   nros_quick_filter "<pkgs>"   sets QUICK_FILTER and the array QUICK_CLIP
#
# `<pkgs>` is space-separated crate names, where `*` means every package of the
# workspace. That `*` is why this is its own function with a self-test: the
# recipe used to split the list with an unquoted `for p in $pkgs`, and bash
# glob-expanded `*` against the repo root, so a diff touching packages/cli
# outside a member's own scope became `rdeps(=activate.fish) |
# rdeps(=AGENTS.md) | ...` and nextest refused the filterset. The list is now
# read into an array (`read -ra`, which never globs), and `*` maps to `all()`.
#
#   bash scripts/ci/quick-filter.sh --self-test

nros_quick_filter() {
    local p words=()
    QUICK_FILTER=""
    QUICK_CLIP=()
    read -ra words <<<"$1"
    for p in "${words[@]}"; do
        if [ "$p" = "*" ]; then
            QUICK_FILTER="all()"
            continue
        fi
        QUICK_CLIP+=(-p "$p")
        [ "$QUICK_FILTER" = "all()" ] || QUICK_FILTER="${QUICK_FILTER:+$QUICK_FILTER | }rdeps(=$p)"
    done
}

nros_quick_filter_selftest() {
    local bad="" d
    # Run from a directory with files in it, so an unquoted `*` would expand.
    d="$(mktemp -d "${TMPDIR:-/tmp}/quick-filter-st.XXXXXX")" || return 1
    : > "$d/AGENTS.md"; : > "$d/activate.fish"
    (
        cd "$d" || exit 1
        nros_quick_filter "*"
        [ "$QUICK_FILTER" = "all()" ] && [ "${#QUICK_CLIP[@]}" -eq 0 ] || exit 1
    ) || bad="$bad star-is-all-not-a-glob;"
    (
        cd "$d" || exit 1
        nros_quick_filter "* nros-cli-core"
        [ "$QUICK_FILTER" = "all()" ] && [ "${QUICK_CLIP[*]}" = "-p nros-cli-core" ] || exit 1
    ) || bad="$bad star-with-a-member;"
    nros_quick_filter "nros-core nros-node"
    [ "$QUICK_FILTER" = "rdeps(=nros-core) | rdeps(=nros-node)" ] \
        && [ "${QUICK_CLIP[*]}" = "-p nros-core -p nros-node" ] || bad="$bad two-members;"
    nros_quick_filter ""
    [ -z "$QUICK_FILTER" ] && [ "${#QUICK_CLIP[@]}" -eq 0 ] || bad="$bad empty;"
    rm -rf "$d"
    if [ -n "$bad" ]; then
        echo "quick-filter selftest: FAILED:$bad" >&2
        return 1
    fi
    echo "quick-filter selftest: OK (4 cases)"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    case "${1:-}" in
        --self-test) nros_quick_filter_selftest; exit $? ;;
        *) echo "usage: quick-filter.sh --self-test (or source it)" >&2; exit 2 ;;
    esac
fi
