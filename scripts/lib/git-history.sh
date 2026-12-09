# What a git ancestry answer is worth when the checkout's history is cut.
#
# Shell twin of `scripts/lib/git_history.py`, same names and the same rule.
# The Python file carries the reasoning and the measurement (issue 1476); this
# one exists because two of the call sites are shell and a second hand-written
# spelling of the rule is how the first one drifted.
#
# Truncation can only manufacture a FALSE NEGATIVE: if git finds a path, the
# path exists. So a `yes` counts from any clone, and a `no` from a shallow one
# becomes `unknown` — which the caller must REPORT, never read as a verdict.
#
# Usage:
#   . scripts/lib/git-history.sh
#   nros_git_history_truncated -C "$path"            # rc 0 when shallow
#   nros_git_ancestry <a> <b> [git-locator-args...]  # echoes yes|no|unknown
#   (old trees and blobs: see "History OBJECT reads" at the end)
#
# The locator args are whatever names the repository to ask — `-C <path>`,
# `--git-dir=<store>`, or nothing for the current directory.

# rc 0 when this checkout's COMMIT HISTORY is cut (a shallow clone). A PARTIAL
# clone (`--filter=blob:none`) has every commit and is deliberately NOT this.
nros_git_history_truncated() {
    [ "$(git "$@" rev-parse --is-shallow-repository 2>/dev/null)" = "true" ]
}

# Is <a> in <b>'s history, as far as this checkout can tell?
#
#   yes      measured: git walked a path from <b> back to <a>
#   no       measured: it walked the whole history and found none
#   unknown  NOT measured: the history is truncated here, so the negative
#            above is not evidence. Say so; do not fail on it.
nros_git_ancestry() {
    local a="${1:?nros_git_ancestry: <a>}" b="${2:?nros_git_ancestry: <b>}"
    shift 2
    if git "$@" merge-base --is-ancestor "$a" "$b" 2>/dev/null; then
        echo yes
        return 0
    fi
    if nros_git_history_truncated "$@"; then
        echo unknown
        return 0
    fi
    echo no
}

# ---------------------------------------------------------------------------
# History OBJECT reads (issue 2442). The Python file carries the reasoning:
# a PARTIAL clone (CI's `--filter=tree:0 --unshallow`) is not shallow, so the
# predicate above lets it through, and any read of an OLD tree or blob there
# fetches it lazily from the network, one object per round trip. Same names
# as the Python helper, same rule.
#
#   nros_git_partial [locator...]                 # rc 0 when partial
#   nros_git_history_objects_unreadable [loc...]  # rc 0 + reason on stdout
#                                                 #   when old trees cannot
#                                                 #   be read here
#   nros_git_tree_present <rev> [locator...]      # rc 0 when <rev>'s whole
#                                                 #   tree is HERE (no fetch)
#   nros_git_history_run <timeout-s> <git args...> # one bounded read; rc 124
#                                                 #   when it ran out of time
#
# An unreadable or timed-out answer is NOT VERIFIED (nros_check_skip /
# nros_check_unverified), never a pass.

NROS_GIT_HISTORY_TIMEOUT_S=60
# shellcheck source=scripts/lib/deadline.sh
. "$(dirname "${BASH_SOURCE[0]}")/deadline.sh"

# rc 0 when some objects live only on a promisor remote.
nros_git_partial() {
    local out
    out="$(GIT_TERMINAL_PROMPT=0 git "$@" config --get-regexp \
        '^(extensions\.partialclone|remote\..*\.promisor)$' </dev/null 2>/dev/null)" || return 1
    [ -n "$out" ]
}

# rc 0, with the reason on stdout, when a read of old trees/blobs across
# history cannot be answered in this checkout. rc 1 when it can.
nros_git_history_objects_unreadable() {
    if nros_git_history_truncated "$@"; then
        echo "this clone is shallow, so history before its tip is absent"
        return 0
    fi
    if nros_git_partial "$@"; then
        echo "this clone is partial (trees or blobs live on a promisor remote), and reading old trees would fetch them one object at a time"
        return 0
    fi
    return 1
}

# rc 0 when <rev>'s whole tree (every subtree; blobs not asked) is here.
# Locator args after <rev> name the repository, as for the functions above.
# `rev-list --missing=print` reports a missing object instead of fetching it;
# `cat-file -e <rev>^{tree}` would fetch it.
nros_git_tree_present() {
    local rev="${1:?nros_git_tree_present: <rev>}" out
    shift
    out="$(GIT_TERMINAL_PROMPT=0 GIT_NO_LAZY_FETCH=1 "${NROS_DEADLINE[@]}" "${NROS_GIT_HISTORY_TIMEOUT_S}" \
        git "$@" rev-list --objects --no-object-names --missing=print \
        --filter=blob:none --no-walk "$rev" </dev/null 2>/dev/null)" || return 1
    ! grep -q '^?' <<<"$out"
}

# One bounded git read: no prompt, no lazy fetch where git honours it, stdin
# closed, a deadline. Exit status is git's, or 124 when the deadline hit.
nros_git_history_run() {
    local t="${1:?nros_git_history_run: <timeout-s>}"
    shift
    GIT_TERMINAL_PROMPT=0 GIT_NO_LAZY_FETCH=1 \
        "${NROS_DEADLINE[@]}" "$t" git "$@" </dev/null
}

# ---------------------------------------------------------------------------
# Fetching a base branch's history into a SHALLOW checkout (issue 3158).
#
#   nros_fetch_base_history <base> <tree:0|blob:none> <timeout-s>
#
# The one spelling of a filtered `--unshallow`. A depth-1 checkout of a branch
# tip (actions/checkout's default) has no merge base with <base>, so a caller
# that needs one unshallows. With git 2.34, a treeless (`tree:0`) unshallow
# from a tip that is NOT on the fetched ref, with <base>'s own tip absent,
# fetches trees one round trip at a time and does not finish. Measured
# 2026-12-09 on newslab-server133 (git 2.34.1, the runner image's version),
# from a depth-1 checkout of a branch tip:
#
#   tree:0 unshallow, base tip absent            killed at 120 s, still going
#   tree:0 unshallow, base tip fetched first     2 s + 7 s, merge base found
#   blob:none unshallow, base tip absent         41 s, merge base found
#
# island-snapshot-check hung for 45 min twice that way (runs 48021557204 and
# 48029302307). So the base tip is fetched FIRST, whatever the filter, then
# the unshallow. Both are bounded and keep stderr, so a stall fails here, by
# name, and not at a job's timeout.
#
# `tree:0` is for commit-only questions (merge-base, ancestry). `blob:none` is
# for a caller that diffs old trees, which a treeless clone would fetch one
# object at a time (issue 2442). A checkout that is not shallow is left
# alone: rc 0, nothing fetched. Returns git's status, or 124 when a deadline
# hit.
nros_fetch_base_history() {
    local base="${1:?nros_fetch_base_history: <base>}"
    local filter="${2:?nros_fetch_base_history: <tree:0|blob:none>}"
    local t="${3:?nros_fetch_base_history: <timeout-s>}"
    case "$filter" in
        tree:0 | blob:none) ;;
        *)
            echo "nros_fetch_base_history: the filter is tree:0 or blob:none, not '$filter'" >&2
            return 2
            ;;
    esac
    nros_git_history_truncated || return 0
    local ref="+refs/heads/$base:refs/remotes/origin/$base" rc=0
    GIT_TERMINAL_PROMPT=0 "${NROS_DEADLINE[@]}" "$t" \
        git fetch --no-tags --quiet --depth=1 origin "$ref" </dev/null || rc=$?
    if [ "$rc" -ne 0 ]; then
        echo "nros_fetch_base_history: fetching $base's tip failed (rc $rc; 124 is the ${t} s deadline)" >&2
        return "$rc"
    fi
    GIT_TERMINAL_PROMPT=0 "${NROS_DEADLINE[@]}" "$t" \
        git fetch --no-tags --quiet --filter="$filter" --unshallow origin "$ref" </dev/null || rc=$?
    if [ "$rc" -ne 0 ]; then
        echo "nros_fetch_base_history: the $filter unshallow of $base failed (rc $rc; 124 is the ${t} s deadline)" >&2
    fi
    return "$rc"
}

# Self-test: the same full / shallow / partial negative control as the Python
# twin, against throwaway repos under $TMPDIR. Run:
#   bash -c '. scripts/lib/git-history.sh && nros_git_history_self_test'
nros_git_history_self_test() (
    set -u
    # shellcheck source=scripts/lib/git-hook-env.sh
    . "$(dirname "${BASH_SOURCE[0]}")/git-hook-env.sh"
    nros_clear_inherited_git_env
    export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t \
        GIT_COMMITTER_EMAIL=t@t GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
    tmp="$(mktemp -d "${TMPDIR:-/tmp}/git-history-sh-selftest.XXXXXX")" || exit 1
    trap 'rm -rf "$tmp"' EXIT
    git init -q "$tmp/src" || exit 1
    for i in 0 1 2 3; do
        mkdir -p "$tmp/src/d/$i" && echo "$i" > "$tmp/src/d/$i/f"
        git -C "$tmp/src" add -A && git -C "$tmp/src" commit -qm "c$i" || exit 1
    done
    git -C "$tmp/src" config uploadpack.allowFilter true
    git clone -q --depth 1 "file://$tmp/src" "$tmp/shallow" </dev/null || exit 1
    git clone -q --depth 1 "file://$tmp/src" "$tmp/partial" </dev/null || exit 1
    git -C "$tmp/partial" fetch -q --no-tags --filter=tree:0 --unshallow origin </dev/null || exit 1
    bad=0
    t() { if "${@:2}"; then :; else echo "git-history.sh self-test: $1: FAILED" >&2; bad=$((bad + 1)); fi; }
    t "full: readable" eval '! nros_git_history_objects_unreadable -C "$tmp/src" >/dev/null'
    t "full: old tree here" nros_git_tree_present HEAD~2 -C "$tmp/src"
    t "shallow: unreadable" eval 'nros_git_history_objects_unreadable -C "$tmp/shallow" >/dev/null'
    t "partial: is partial" nros_git_partial -C "$tmp/partial"
    t "partial: not truncated" eval '! nros_git_history_truncated -C "$tmp/partial"'
    t "partial: unreadable" eval 'nros_git_history_objects_unreadable -C "$tmp/partial" >/dev/null'
    t "partial: tip tree here" nros_git_tree_present HEAD -C "$tmp/partial"
    t "partial: old tree absent" eval '! nros_git_tree_present HEAD~2 -C "$tmp/partial"'
    t "partial: probe fetched nothing" eval '! nros_git_tree_present HEAD~2 -C "$tmp/partial"'
    t "bounded read of HEAD" eval 'nros_git_history_run 30 -C "$tmp/partial" ls-tree -r --name-only HEAD | grep -q "^d/"'
    # A command that cannot finish inside the deadline, so the answer never
    # depends on how fast this host runs git: a 1 ms deadline on a real
    # `git log` lost the race in CI whenever git won it.
    t "a timeout is rc 124" eval 'nros_git_history_run 1 -C "$tmp/src" -c "alias.hang=!sleep 5" hang >/dev/null 2>&1; [ $? -eq 124 ]'
    # nros_fetch_base_history (issue 3158): a depth-1 checkout of a branch tip
    # that is NOT on the base, the shape that hung, gets a merge base. A local
    # remote cannot reproduce the stall itself; this pins the contract.
    git -C "$tmp/src" branch -M main || exit 1
    git -C "$tmp/src" checkout -q -b side HEAD~1 || exit 1
    echo s > "$tmp/src/side" && git -C "$tmp/src" add side && git -C "$tmp/src" commit -qm side || exit 1
    git -C "$tmp/src" checkout -q main || exit 1
    git clone -q --depth 1 --branch side "file://$tmp/src" "$tmp/tip" </dev/null || exit 1
    for f in tree:0 blob:none; do
        rm -rf "$tmp/tip-$f" && cp -a "$tmp/tip" "$tmp/tip-$f"
        t "base history ($f): fetched" eval '(cd "$tmp/tip-'"$f"'" && nros_fetch_base_history main '"$f"' 30)'
        t "base history ($f): no longer shallow" eval '! nros_git_history_truncated -C "$tmp/tip-'"$f"'"'
        t "base history ($f): merge base found" eval 'git -C "$tmp/tip-'"$f"'" merge-base HEAD origin/main >/dev/null'
    done
    t "base history: an unknown filter refuses" eval '(cd "$tmp/tip" && nros_fetch_base_history main blob:limit=1k 30 2>/dev/null); [ $? -eq 2 ]'
    t "base history: a full clone fetches nothing" eval '(cd "$tmp/src" && nros_fetch_base_history no-such-branch tree:0 30)'
    [ "$bad" -eq 0 ] || exit 1
    echo "git-history.sh self-test: OK (full, shallow, partial, base history)"
)
