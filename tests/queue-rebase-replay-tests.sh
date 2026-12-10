#!/usr/bin/env bash
# `scripts/ci/queue-rebase-replay.sh`: a branch the merge queue could not
# rebase is caught before a gate, even when a one-step MERGE of the same head
# applies cleanly. Each case runs in a throwaway repository this test builds,
# never in the checkout, and each has its control: the merge that the old gate
# did succeeds where the replay reports the conflict.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/git-hook-env.sh
. "$here/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env
# shellcheck source=scripts/lib/grep-q.sh
. "$here/scripts/lib/grep-q.sh"
t="$(mktemp -d)"
trap 'rm -rf "$t"' EXIT
fail=0
ok()  { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }
g() { git -C "$t/r" -c user.name=t -c user.email=t@t -c init.defaultBranch=main "$@"; }
replay="$here/scripts/ci/queue-rebase-replay.sh"

echo "queue-rebase-replay-tests:"
git init -q -b main "$t/r"
printf 'one\ntwo\nthree\n' > "$t/r/f"; g add f; g commit -qm base
g branch topic
# main moves line two.
printf 'one\nTWO-main\nthree\n' > "$t/r/f"; g commit -qam main-edit
g checkout -q topic
# topic edits line two in its FIRST commit, then puts it back to main's text in
# its second: the final tree merges cleanly, the first commit does not apply.
printf 'one\nTWO-topic\nthree\n' > "$t/r/f"; g commit -qam topic-1
printf 'one\nTWO-main\nthree\n' > "$t/r/f"; g commit -qam topic-2
g checkout -q main

# Control: the one-step merge the old gate did applies.
if g merge -q --no-edit --no-ff topic >/dev/null 2>&1; then
    ok "control: a one-step merge of the head applies"
    g reset -q --hard HEAD~1
else
    bad "control: the merge itself conflicted, so the case proves nothing"
    g merge --abort 2>/dev/null
fi

# 1. The replay reports the intermediate conflict.
out="$(cd "$t/r" && bash "$replay" topic main 2>&1)"; rc=$?
if [ "$rc" = 1 ] && nros_grep_q '^CONFLICT [0-9a-f]* f$' <<<"$out"; then
    ok "an intermediate conflict is CONFLICT, naming the commit and the file"
else
    bad "intermediate conflict: rc=$rc, $out"
fi

# 2. A branch every commit of which applies is CLEAN, with its count.
g checkout -q -b clean main
printf 'zero\n' > "$t/r/g"; g add g; g commit -qm c1
printf 'zero\nmore\n' > "$t/r/g"; g commit -qam c2
g checkout -q main
out="$(cd "$t/r" && bash "$replay" clean main 2>&1)"; rc=$?
[ "$rc" = 0 ] && [ "$out" = "CLEAN 2 commit(s)" ] && ok "a clean branch is CLEAN 2 commit(s)" \
    || bad "clean branch: rc=$rc, $out"

# 3. Nothing is left behind: no worktree, and the checkout is untouched.
if [ "$(git -C "$t/r" worktree list | wc -l)" = 1 ] && [ -z "$(git -C "$t/r" status --porcelain)" ]; then
    ok "no worktree or change is left in the repository"
else
    bad "left behind: $(git -C "$t/r" worktree list) / $(git -C "$t/r" status --porcelain)"
fi

# 4. An unknown head is a setup failure, never a verdict.
out="$(cd "$t/r" && bash "$replay" no-such-ref main 2>&1)"; rc=$?
[ "$rc" = 2 ] && ok "an unknown head exits 2, no verdict" || bad "unknown head: rc=$rc, $out"

[ "$fail" = 0 ] && echo "queue-rebase-replay-tests: all passed" || { echo "queue-rebase-replay-tests: FAILED"; exit 1; }
