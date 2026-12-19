# Is a submodule's CHECKOUT usable, not only its HEAD? (issue 2306)
#
# `git submodule status --cached` compares the gitlink with the submodule's
# HEAD. That is all the provisioning checks asked, and an interrupted checkout
# answers it wrongly: a submodule whose HEAD is on the pin over a working tree
# that holds only `.git` (every tracked file staged as deleted) reads as
# "initialised, on the pin". Measured on 2026-11-06 after a killed
# `just setup-worktree`: micro-cdr read as provisioned, and `just ci gate`
# failed three gates later on "vendored micro-cdr source root ... is missing".
# Three other submodules were left with HEAD on upstream `main` and their
# files staged as deleted, which `status` marks `+` and the preflight let
# through as well.
#
# This file is the one answer to "is this submodule provisioned", for the
# lane preflight (`_require-worktree-provisioning`), `just setup-worktree` and
# `check-submodule-drift.sh` (run by `check-tier-preconditions`).
#
# Usage:
#   . scripts/lib/submodule-provision.sh
#   nros_submodule_provision_state <path>   # echoes one state word, see below
#
# States, and which a caller must treat as unprovisioned:
#
#   missing          not initialised (`status` marks `-`)            RED
#   deregistered     `status` marks `-`, yet this worktree HAS it     RED
#                    checked out: its registration in the config every
#                    linked worktree shares was removed under it, which
#                    is what `git submodule deinit` in ANY linked worktree
#                    does (issue 2505). Re-registering restores it and
#                    touches no file.
#   not-submodule    the path names no submodule of this checkout    RED
#   incomplete:<n>   initialised, but <n> tracked files are absent   RED
#                    from its working tree or staged as deleted: an
#                    interrupted checkout. Nothing here can build.
#   incomplete:<why> initialised, but the checkout cannot prove      RED
#                    itself (issue 3009). <why> is one of
#                    no-checkout  no `.git` of its own, or git resolves
#                                 it to another repository (the
#                                 superproject);
#                    no-head      its HEAD names no commit: an unborn
#                                 branch, the checkout never ran;
#                    no-index     it has no index;
#                    empty-index  its index lists nothing its HEAD has.
#                    Each of these also makes every count below read 0, so
#                    without this row they read as `ok`.
#   diverged         HEAD shares no line with the pin (neither is an  RED
#                    ancestor of the other): checked out at some other
#                    branch, e.g. upstream `main`.
#   behind:<n>       HEAD is <n> commits behind the pin               not red
#   ahead:<n>        HEAD is <n> commits ahead of the pin             not red
#   unknown-pin      the pin is not fetched here, or the history is   not red
#                    truncated, so the relation cannot be measured
#   ok               on the pin, working tree complete
#
# `behind` and `ahead` are not red ON PURPOSE. Ahead is a fork fix in progress
# (AGENTS.md's vendored-fork workflow). Behind is what a pull leaves until
# `git submodule update`, and `check-submodule-drift.sh` already fails it, with
# the commits listed, in `check-tier-preconditions`; failing it here too would
# refuse every lane in a checkout someone left un-updated on purpose. What
# this file adds is the two states no check could see: a broken working tree,
# and a HEAD on an unrelated line.
#
# Only the WORKING TREE's completeness is read, never its cleanliness: a
# modified file is someone's work, and `git status --porcelain` being empty
# is not a provisioning requirement.

# shellcheck source=scripts/lib/git-history.sh
. "$(dirname "${BASH_SOURCE[0]}")/git-history.sh"

nros_submodule_provision_state() {
    local p="$1" line mark recorded current deleted staged
    line="$(git submodule status --cached -- "$p" 2>/dev/null || true)"
    if [ -z "$line" ]; then
        echo not-submodule
        return 0
    fi
    mark="${line:0:1}"
    if [ "$mark" = "-" ]; then
        # Issue 2505 -- a checkout that git no longer counts as initialised.
        # The working tree has its own git dir and a commit, so it was
        # provisioned; only the shared registration is gone.
        if [ -e "$p/.git" ] && [ -n "$(git -C "$p" ls-files 2>/dev/null | head -n 1)" ] \
            && git -C "$p" rev-parse --verify -q HEAD >/dev/null 2>&1; then
            echo deregistered
            return 0
        fi
        echo missing
        return 0
    fi
    # Issue 3009 -- the checkout must PROVE itself before anything below reads
    # it. Every probe after this one fails quietly on a checkout that never
    # happened: `git -C` on a directory with no `.git` answers for the
    # SUPERPROJECT, `diff --cached HEAD` on an unborn HEAD errors to an empty
    # list, and `ls-files` with no index lists nothing to be missing. So a
    # gitdir holding the objects, `HEAD` on an unborn `main` and no index read
    # as `ok`, and `just setup-worktree` printed "already checked out" over an
    # empty directory. Measured 2026-11-27 on zenoh-pico in a linked worktree.
    local top here gitlink
    if [ ! -e "$p/.git" ]; then
        echo incomplete:no-checkout
        return 0
    fi
    top="$(git -C "$p" rev-parse --show-toplevel 2>/dev/null || true)"
    here="$(cd "$p" 2>/dev/null && pwd -P || true)"
    if [ -z "$top" ] || [ "$(cd "$top" 2>/dev/null && pwd -P || true)" != "$here" ]; then
        echo incomplete:no-checkout
        return 0
    fi
    current="$(git -C "$p" rev-parse --verify -q 'HEAD^{commit}' 2>/dev/null || true)"
    if [ -z "$current" ]; then
        echo incomplete:no-head
        return 0
    fi
    if [ ! -e "$(git -C "$p" rev-parse --path-format=absolute --git-path index 2>/dev/null)" ]; then
        echo incomplete:no-index
        return 0
    fi
    if [ -z "$(git -C "$p" ls-files 2>/dev/null | head -n 1)" ] \
        && [ -n "$(git -C "$p" ls-tree --name-only HEAD 2>/dev/null | head -n 1)" ]; then
        echo incomplete:empty-index
        return 0
    fi
    # Tracked files the working tree lacks, and files the index has staged
    # for deletion against the submodule's own HEAD. The second is the
    # interrupted-checkout signature (an index emptied, a tree with only
    # `.git`); the first is a tree emptied under an intact index.
    deleted="$(git -C "$p" ls-files --deleted 2>/dev/null | wc -l)"
    staged="$(git -C "$p" diff --cached --name-only --diff-filter=D HEAD 2>/dev/null | wc -l)"
    if [ "$((deleted + staged))" -gt 0 ]; then
        echo "incomplete:$((deleted + staged))"
        return 0
    fi
    # `ok` is a measured equality, never the mark alone: the mark is what
    # `status` concluded, and it concluded ` ` over the unborn HEAD above.
    gitlink="$(git ls-files -s -- "$p" 2>/dev/null | awk '$1 == "160000" {print $2; exit}')"
    if [ "$mark" = " " ] && [ -n "$gitlink" ] && [ "$current" = "$gitlink" ]; then
        echo ok
        return 0
    fi
    recorded="$(git ls-tree HEAD -- "$p" | awk '{print $3}')"
    [ -n "$recorded" ] || recorded="$gitlink"
    if [ -z "$recorded" ] || [ -z "$current" ] \
        || ! git -C "$p" cat-file -e "${recorded}^{commit}" 2>/dev/null; then
        echo unknown-pin
        return 0
    fi
    case "$(nros_git_ancestry "$current" "$recorded" -C "$p")" in
        yes)
            echo "behind:$(git -C "$p" rev-list --count "${current}..${recorded}")"
            return 0
            ;;
        unknown)
            echo unknown-pin
            return 0
            ;;
    esac
    case "$(nros_git_ancestry "$recorded" "$current" -C "$p")" in
        yes) echo "ahead:$(git -C "$p" rev-list --count "${recorded}..${current}")" ;;
        unknown) echo unknown-pin ;;
        *) echo diverged ;;
    esac
}

# rc 0 when <state> (from `nros_submodule_provision_state`) is unprovisioned.
nros_submodule_state_is_red() {
    case "$1" in
        missing | deregistered | not-submodule | incomplete:* | diverged) return 0 ;;
        *) return 1 ;;
    esac
}

# What an `incomplete:<x>` <state> means, in one phrase, or nothing.
nros_submodule_incomplete_reason() {
    case "$1" in
        incomplete:no-checkout) echo "it has no checkout of its own (no .git, or git resolves it to another repository)" ;;
        incomplete:no-head) echo "its HEAD names no commit (an unborn branch: the checkout never ran)" ;;
        incomplete:no-index) echo "it has no index" ;;
        incomplete:empty-index) echo "its index lists none of its HEAD's files" ;;
        incomplete:*) echo "${1#incomplete:} tracked file(s) absent or staged as deleted" ;;
    esac
}

# The one-line repair for a red <state> of <path>, or nothing.
nros_submodule_state_remedy() {
    local state="$1" p="$2"
    case "$state" in
        missing) echo "git submodule update --init $p" ;;
        deregistered)
            echo "git submodule init -- $p   (re-registers it; its checkout is untouched. Another worktree's \`git submodule deinit\` unregistered it: remove a finished worktree with \`just worktree-prune\` or \`git worktree remove --force\`, never deinit)"
            ;;
        not-submodule) echo "fix its [[provision.submodule]] row in .config/gate-lanes.toml (renamed?)" ;;
        incomplete:no-head)
            # `git submodule update` reads the current revision first, and an
            # unborn HEAD has none ("Unable to find current revision").
            echo "git -C $p checkout --detach -f $(git ls-files -s -- "$p" 2>/dev/null | awk '$1 == "160000" {print $2; exit}')   (the checkout never ran, so there is nothing in it to keep)"
            ;;
        incomplete:*)
            echo "git submodule update --init --force $p   (an interrupted checkout; first check git -C $p status holds nothing you need)"
            ;;
        diverged)
            echo "git submodule update --force $p   (HEAD is on another line; first check it holds nothing you need)"
            ;;
    esac
}

# GitHub #7252 -- may a `behind:<n>` submodule at <path> be moved to its pin
# with nothing lost? `behind` already means HEAD is an ANCESTOR of the pin, so
# every commit in the checkout is in the pin's history and an update drops
# none. What an update CAN drop is work in the working tree, so the tree must
# be clean: no modified, staged or untracked file (`--untracked-files=all`).
# Nested submodules are left out (`--ignore-submodules=all`): a non-recursive
# `git submodule update` of <path> moves its gitlinks, never their checkouts,
# and a nested checkout that reads modified is normal here (play_launch's
# layer-3 submodules are never built). Ignored files (build output) stay.
# Exit 0 = safe to update; 1 = keep it and report it.
nros_submodule_behind_is_clean() {
    local p="$1" out
    out="$(git -C "$p" status --porcelain --untracked-files=all --ignore-submodules=all 2>/dev/null)" \
        || return 1
    [ -z "$out" ]
}
