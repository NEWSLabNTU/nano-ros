#!/usr/bin/env bash
# Which nano-ros patch set a Zephyr west workspace carries (issue 2764).
#
# `scripts/zephyr/patches/<line>.sh` edits tracked files of west projects in
# place (zephyr's nsos_*.c, zephyr-lang-rust's CMakeLists.txt, ...). Nothing
# recorded that it had run, so a workspace that never got it, or lost it to a
# `west update` that reset those edits, looked like any other workspace until a
# configure failed: the LLEXT EDK generator-expression error on 3.7, a Rust
# image refused at configure on 4.4.
#
# Whether a workspace carries the set is asked of the TREE (issue 2831): every
# patch script has a check mode (`nros_patch_would_apply` below), and
# `check-zephyr-pin-drift.py` runs the line's set that way. The record of
# which set had run (`<ws>/.west/nros-patchset`, a digest of the scripts) is
# retired: it keyed on the scripts' bytes, not on their edits, so branches
# sharing one workspace refused each other. A workspace provisioned before
# may still hold the file; nothing reads it.
#
# Sourced. Every function returns non-zero rather than exiting, except
# `nros_patch_would_apply` in check mode, whose exit IS the verdict. It also
# brings `nros_grep_q`, which a patch script's guard uses.

# shellcheck source=scripts/lib/grep-q.sh
source "$(dirname "${BASH_SOURCE[0]}")/grep-q.sh"

# The Zephyr line a workspace checks out, read from `<ws>/zephyr/VERSION`
# (`VERSION_MAJOR = 3`, `VERSION_MINOR = 7` -> `3.7`). This is the tree the
# patch set must fit, whatever manifest it came from.
nros_zephyr_workspace_line() {
    local v="$1/zephyr/VERSION" maj min
    [ -f "$v" ] || return 1
    maj="$(sed -n 's/^VERSION_MAJOR[[:space:]]*=[[:space:]]*\([0-9]*\).*/\1/p' "$v")"
    min="$(sed -n 's/^VERSION_MINOR[[:space:]]*=[[:space:]]*\([0-9]*\).*/\1/p' "$v")"
    [ -n "$maj" ] && [ -n "$min" ] || return 1
    printf '%s.%s\n' "$maj" "$min"
}

# nros_patch_would_apply <tag> <what>
# Issue 2831 — the CHECK mode every patch script shares. A patch script calls
# it immediately before EACH write it would make (after the guard that found
# the edit absent). Normally it returns 0 and the script writes. Under
# `NROS_PATCH_CHECK=1` it prints that the edit is missing and EXITS 1, so the
# script never writes: `NROS_PATCH_CHECK=1 bash patches/<line>.sh <ws>` asks
# the TREE whether this checkout's edits are present, instead of comparing a
# digest of the scripts that make them (which flipped on any byte, including
# a comment, between branches sharing one workspace).
nros_patch_would_apply() {
    if [ "${NROS_PATCH_CHECK:-0}" = 1 ]; then
        echo "[$1] MISSING: $2" >&2
        exit 1
    fi
}

# nros_patch_checking
# True under `NROS_PATCH_CHECK=1`, for a set's steps that are not tree edits
# (provisioning a venv, adding a rustup target): a check skips them.
nros_patch_checking() {
    [ "${NROS_PATCH_CHECK:-0}" = 1 ]
}

# nros_zephyr_apply_patchset <checkout> <workspace> <who>
# The ONE way a script that has just written a workspace's projects (`west
# init` + `west update`, or a `west update` alone) applies the line's patch set:
# read the line from the tree and run `<checkout>/scripts/zephyr/patches/<line>.sh`.
# Returns non-zero, saying the workspace is UNPATCHED, when the line is
# unreadable, the checkout has no set for it, or the set fails. <who> prefixes
# the messages.
#
# Issue 2764: two scripts wrote projects and each decided for itself what to
# re-apply. The sync relied on its caller, and `scripts/zephyr/setup.sh`, which
# documents itself as runnable on its own, applied two of a line's ~20 patches
# by name. `check-west-update-patchset.py` keeps every
# writer on this function.
nros_zephyr_apply_patchset() {
    local co="$1" ws="$2" who="$3" line set
    if ! line="$(nros_zephyr_workspace_line "$ws")"; then
        echo "$who: $ws/zephyr/VERSION is missing or unreadable, so which line's patch set" >&2
        echo "  to apply is unknown. The workspace is UNPATCHED;" >&2
        echo "  run: bash $co/scripts/zephyr/patches/<line>.sh $ws" >&2
        return 1
    fi
    set="$co/scripts/zephyr/patches/$line.sh"
    if [ ! -f "$set" ]; then
        echo "$who: the workspace checks out Zephyr $line and $co has no" >&2
        echo "  patch set for it ($set). The workspace is UNPATCHED." >&2
        return 1
    fi
    echo "[zephyr setup] applying the $line patch set ($set)"
    if ! bash "$set" "$ws"; then
        echo "$who: the $line patch set failed, so $ws is not (fully) patched;" >&2
        echo "  a build there fails at configure. Fix the failure above, then run:" >&2
        echo "  bash $set $ws" >&2
        return 1
    fi
}

# ---------------------------------------------------------------------------
# GitHub #6837 -- the SHARED workspace carries main's patch set, and only it.
#
# The store's workspaces (`$NROS_HOME/workspaces/zephyr/<line>`) are used by
# every session and every gate on the host. A gate that applied its BRANCH's
# patch set there left the PR's patches in place for every later build on that
# host, PRs without the patch included, until main caught up, and nothing
# recorded or reverted it. So a patch set is applied to a shared workspace only
# when it is main's; a branch whose set differs builds in its own FULL copy
# (`just zephyr private-workspace`; never `cp -al`, because the patch scripts
# write files in place and a hardlink would carry the edit into the shared
# tree). Every apply records which set the workspace carries, in
# `<ws>/.nros-patch-set`, which `check zephyr-pin-drift` reports.

# The files that ARE a patch set: what one workspace's patched state is made
# of. Changing anything else under scripts/zephyr/ (setup, sync, preflight)
# changes no workspace's content.
NROS_PATCH_SET_PATHS=(
    ':(glob)scripts/zephyr/*patch*.sh'
    ':(glob)scripts/zephyr/patches/*.sh'
    'zephyr/patches'
    'zephyr/patches.yml'
)

# nros_patch_set_of <checkout>
# Prints `main <id>` when <checkout>'s patch set is origin/main's (committed
# and uncommitted alike), `branch <files>` when it differs, or `unknown
# <reason>` when origin/main is not there to compare against. <id> is a short
# hash of origin/main's patch-set trees, so two checkouts on the same main
# print the same id.
nros_patch_set_of() {
    local co="$1" main ids p diff untracked
    # shellcheck source=scripts/lib/git-history.sh
    source "$(dirname "${BASH_SOURCE[0]}")/git-history.sh"
    if ! main="$(git -C "$co" rev-parse --verify --quiet 'origin/main^{commit}')"; then
        echo "unknown origin/main is not in $co"
        return 0
    fi
    # A diff against origin/main reads its trees; in a partial or truncated
    # clone that would fetch them one object at a time (issue 2442).
    if ! nros_git_tree_present "$main" -C "$co"; then
        echo "unknown origin/main's trees are not in $co"
        return 0
    fi
    ids=""
    for p in scripts/zephyr zephyr/patches zephyr/patches.yml; do
        ids="$ids $(git -C "$co" rev-parse --verify --quiet "$main:$p" || echo "-")"
    done
    diff="$(nros_git_history_run 30 -C "$co" diff --name-only "$main" -- "${NROS_PATCH_SET_PATHS[@]}" 2>/dev/null)"
    untracked="$(git -C "$co" ls-files --others --exclude-standard -- "${NROS_PATCH_SET_PATHS[@]}" 2>/dev/null)"
    if [ -n "$diff$untracked" ]; then
        echo "branch $(printf '%s\n%s\n' "$diff" "$untracked" | sed '/^$/d' | sort -u | tr '\n' ' ')"
    else
        echo "main $(printf '%s' "$ids" | sha256sum | cut -c1-12)"
    fi
}

# nros_patch_set_check_clean <checkout> <ws>: true when <checkout>'s per-line
# patch set, run in check mode, finds nothing missing in <ws>.
nros_patch_set_check_clean() {
    local co="$1" ws="$2" line
    line="$(nros_zephyr_workspace_line "$ws")" || return 1
    [ -f "$co/scripts/zephyr/patches/$line.sh" ] || return 1
    NROS_PATCH_CHECK=1 bash "$co/scripts/zephyr/patches/$line.sh" "$ws" >/dev/null 2>&1
}

# nros_zephyr_ws_is_shared <ws>: true when <ws> is in the host-wide store.
# A GitHub-hosted runner's store lives and dies with one job, so nothing
# there is shared; a self-hosted runner's store persists across jobs and is.
nros_zephyr_ws_is_shared() {
    local ws store
    [ "${RUNNER_ENVIRONMENT:-}" = "github-hosted" ] && return 1
    ws="$(realpath -m "$1")"
    store="$(realpath -m "${NROS_HOME:-$HOME/.nros}/workspaces")"
    case "$ws/" in "$store"/*) return 0 ;; esac
    return 1
}

# nros_zephyr_patch_target_ok <checkout> <ws> <who>
# Called before a patch set (or any one of its scripts) is applied to <ws>.
# Refuses (non-zero) when <ws> is shared and <checkout>'s set is not main's
# and has something to write there; otherwise records the set the workspace
# now carries (unless nothing will change) and returns 0. In check
# mode (`NROS_PATCH_CHECK=1`) nothing is written and nothing refused: a check
# reads the workspace and never edits it.
nros_zephyr_patch_target_ok() {
    local co="$1" ws="$2" who="$3" set kind rest
    nros_patch_checking && return 0
    set="$(nros_patch_set_of "$co")"
    kind="${set%% *}"
    rest="${set#* }"
    if nros_zephyr_ws_is_shared "$ws"; then
        case "$kind" in
        branch)
            # A differing set that has nothing to WRITE here leaves the shared
            # tree as main's: its check mode finds every edit already present
            # (a branch that only adds the guard line, say). Allowed, and
            # nothing is recorded, because nothing changed.
            if nros_patch_set_check_clean "$co" "$ws"; then
                return 0
            fi
            echo "$who: REFUSED -- $ws is the host's SHARED Zephyr workspace, and this" >&2
            echo "  checkout's patch set is not main's (it differs in: $rest)." >&2
            echo "  Applying it here would leave this branch's patches in every later" >&2
            echo "  build on the host (GitHub #6837). Build in a private FULL copy:" >&2
            echo "    just zephyr private-workspace" >&2
            echo "  then run again with the NROS_ZEPHYR_WORKSPACE it prints (\`just ci gate\`" >&2
            echo "  does this by itself)." >&2
            return 1
            ;;
        unknown)
            echo "$who: NOTE: cannot tell whether this checkout's patch set is main's" >&2
            echo "  ($rest); applying to the shared workspace unverified." >&2
            ;;
        esac
    fi
    {
        echo "set=$set"
        echo "checkout=$co"
        echo "applied=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    } >"$ws/.nros-patch-set" 2>/dev/null || true
    return 0
}
