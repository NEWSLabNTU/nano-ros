#!/usr/bin/env bash
# Make sure a git object a build step names is present, fetching it if not.
#
# GitHub #6223 -- a fixture that builds against an older release (`git archive
# <tag>`) failed in every fixture tree: those are fetched `--depth=1
# --no-tags`, so the tag the row names is not there ("not a valid object
# name"), and in tier 2 the failed row stopped `make -j` before four more rows
# were built. A row that needs a tag, or a commit outside the checked-out
# history, fetches exactly that object here instead of assuming the clone has
# it, so a shallow CI tree, a fresh clone and a full developer checkout behave
# the same.
#
#   nros_git_fetch_object <git-dir> <tag|commit-sha> <source>...
#       Return 0 once <git-dir> holds the object: a 40-hex commit id as is, any
#       other name as `refs/tags/<name>`. Nothing is fetched when it is already
#       there. Otherwise each <source> (a remote name or URL) is tried in turn.
#       The fetch is `--depth=1` when the repository is shallow or empty, so it
#       never truncates a complete history and never pulls a whole history into
#       a throwaway cache. Returns 1 when no source had it.
#
#   nros_git_bare_cache <dir>
#       Create a bare repository at <dir> (if there is none) to fetch into
#       when the object's own repository is absent here.
#
# shellcheck shell=bash

_nros_gfo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=git-hook-env.sh
. "$_nros_gfo_dir/git-hook-env.sh"

nros_git_fetch_object() {
    local gd="$1" want="$2"
    shift 2
    local spec check
    if [[ "$want" =~ ^[0-9a-f]{40}$ ]]; then
        spec="$want"
        check="$want^{commit}"
    else
        spec="+refs/tags/$want:refs/tags/$want"
        check="refs/tags/$want^{commit}"
    fi
    git --git-dir="$gd" rev-parse -q --verify "$check" >/dev/null 2>&1 && return 0
    local depth=()
    if [ "$(git --git-dir="$gd" rev-parse --is-shallow-repository 2>/dev/null)" = true ] \
        || [ -z "$(git --git-dir="$gd" for-each-ref --count=1 2>/dev/null)" ]; then
        depth=(--depth=1)
    fi
    local src
    for src in "$@"; do
        [ -n "$src" ] || continue
        git --git-dir="$gd" fetch -q --no-tags "${depth[@]}" "$src" "$spec" 2>/dev/null || continue
        git --git-dir="$gd" rev-parse -q --verify "$check" >/dev/null 2>&1 && return 0
    done
    return 1
}

nros_git_bare_cache() {
    local dir="$1"
    [ -f "$dir/HEAD" ] && return 0
    # A subshell, so dropping an inherited GIT_DIR (which would turn this
    # `git init` into a write to the CALLER's repository) stays local to it.
    (
        nros_clear_inherited_git_env
        git init -q --bare "$dir"
    )
}
