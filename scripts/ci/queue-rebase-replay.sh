#!/usr/bin/env bash
#
# Would the merge queue be able to apply this branch?
#
#   scripts/ci/queue-rebase-replay.sh <head> [<base>]     (base defaults to origin/main)
#
# The merge queue REBASES a pull request onto its base commit by commit, while
# a local gate MERGES the head onto the base in one step. A merge only needs the
# FINAL tree to apply; a rebase needs EVERY commit to apply in turn. So a branch
# whose intermediate commit conflicts with the base passes the gate, is marked
# ready, and then sits unmergeable in the queue (2026-12-10: two pull requests
# did, after a full gate each). Run this before a gate: it replays <head> onto
# <base> in a throwaway worktree and says whether every commit applies.
#
# A commit whose change is already on the base is NOT dropped: the queue ejects
# such a branch rather than skipping the commit by patch id, so the replay uses
# --reapply-cherry-picks --empty=ask (git 2.34 spells "stop" as "ask") and
# reports it.
#
# A throwaway worktree, not `git merge-tree --write-tree`: that needs git 2.38,
# and the gate hosts run older ones.
#
# Prints one line and exits:
#   0  CLEAN <n> commit(s)
#   1  CONFLICT <commit> <file>...     the first commit that does not apply
#   1  DUPLICATE <commit>              the first commit already on the base
#   2  a usage or setup failure (no verdict)
set -uo pipefail

usage() { sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'; }
case "${1:-}" in
    -h|--help) usage; exit 0 ;;
    "") usage >&2; exit 2 ;;
esac
HEAD_REF="$1"
BASE_REF="${2:-origin/main}"
REPO="$(git rev-parse --show-toplevel 2>/dev/null)" || { echo "queue-rebase-replay: not in a git checkout" >&2; exit 2; }

head="$(git -C "$REPO" rev-parse --verify --quiet "$HEAD_REF^{commit}")" \
    || { echo "queue-rebase-replay: unknown head '$HEAD_REF'" >&2; exit 2; }
base="$(git -C "$REPO" rev-parse --verify --quiet "$BASE_REF^{commit}")" \
    || { echo "queue-rebase-replay: unknown base '$BASE_REF'" >&2; exit 2; }

tmp="$(mktemp -d)"
wt="$tmp/replay"
cleanup() {
    # `worktree remove` unregisters the replay worktree; a prune only if that
    # failed, since a prune acts on every worktree entry of the shared repo.
    git -C "$REPO" worktree remove --force "$wt" >/dev/null 2>&1 \
        || { rm -rf "$wt"; git -C "$REPO" worktree prune >/dev/null 2>&1; }
    rm -rf "$tmp"
}
trap cleanup EXIT

# Submodules stay uninitialised: a pin conflict is a conflict on the gitlink,
# which the rebase reports without them.
if ! git -C "$REPO" worktree add -q --detach "$wt" "$head" >/dev/null 2>&1; then
    echo "queue-rebase-replay: could not create a worktree at $wt" >&2
    exit 2
fi
n="$(git -C "$REPO" rev-list --count "$base..$head")"
if git -C "$wt" -c user.name=queue-rebase-replay -c user.email=replay@localhost \
        -c core.hooksPath=/dev/null rebase -q --reapply-cherry-picks --empty=ask \
        "$base" >/dev/null 2>&1; then
    echo "CLEAN $n commit(s)"
    exit 0
fi
commit="$(git -C "$wt" rev-parse --verify --quiet --short=10 REBASE_HEAD 2>/dev/null)"
files="$(git -C "$wt" diff --name-only --diff-filter=U | tr '\n' ' ')"
git -C "$wt" rebase --abort >/dev/null 2>&1
if [ -z "$commit" ]; then
    echo "queue-rebase-replay: the rebase failed without stopping on a commit" >&2
    exit 2
fi
if [ -n "$files" ]; then
    echo "CONFLICT $commit ${files% }"
else
    echo "DUPLICATE $commit (already on the base)"
fi
exit 1
