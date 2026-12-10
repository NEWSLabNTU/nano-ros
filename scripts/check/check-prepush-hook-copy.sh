#!/usr/bin/env bash
# check-prepush-hook-copy -- the pre-push hook refuses to run as ANOTHER
# checkout's copy (issue 2929).
#
# `core.hooksPath` lives in the config every linked worktree shares. Relative
# (`.githooks`, what `just setup-hooks` writes from config/git-settings.txt),
# git resolves it per worktree and each one runs its own hook. Absolute, every
# worktree runs the one checkout's copy, however old, and its verdicts read as
# this checkout's: on host 133 a two-month-old copy refused a branch deletion
# for a bug main had fixed. The hook now compares itself with the pushing
# checkout's `.githooks/pre-push` before any verdict.
#
# Every case runs in a repository this script BUILDS (issue 1465): a checkout
# with this tree's hook, a stand-in "older" copy elsewhere, and a bare remote.
#
#   1. relative hooksPath           -> the checkout's own copy runs; push passes
#   2. absolute path to the old copy -> refused, naming both paths and the fix
#   3. a linked worktree, relative   -> its own copy runs; push passes
#   4. absolute path to the checkout's OWN copy -> same bytes; push passes
#   5. config/git-settings.txt still asks for the RELATIVE `.githooks`, so the
#      fix the refusal prints cannot itself write the absolute value
#
# Usage: check-prepush-hook-copy.sh
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NAME=check-prepush-hook-copy
# shellcheck source=scripts/lib/git-hook-env.sh
. "$REPO_ROOT/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env

self_test() {
local t
t="$(mktemp -d)"
trap 'rm -rf "$t"' RETURN
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_CEILING_DIRECTORIES="$t"
g() { git -c user.name=t -c user.email=t@t -c init.defaultBranch=main "$@"; }

# A checkout shaped like this one where the hook looks: the hook and the one
# file it sources, plus a justfile whose `check` recipe does nothing. None of
# the hook's other checks has its script here, and the fast tier is that stub,
# so a hook that gets past the copy check passes -- every verdict below is the
# copy check's.
lay_out() {  # <dir>
    mkdir -p "$1/.githooks" "$1/scripts/lib"
    cp "$REPO_ROOT/.githooks/pre-push" "$1/.githooks/pre-push"
    cp "$REPO_ROOT/scripts/lib/git-hook-env.sh" "$1/scripts/lib/git-hook-env.sh"
    printf '%s\n' 'check *args:' '    @true' > "$1/justfile"
}

g init -q --bare "$t/remote.git"
g init -q "$t/co"
lay_out "$t/co"
echo x > "$t/co/f"
g -C "$t/co" add -A && g -C "$t/co" commit -qm one
g -C "$t/co" remote add origin "$t/remote.git"

# The "older" copy: another checkout's hook, one line different.
lay_out "$t/old"
printf '# an older revision\n' >> "$t/old/.githooks/pre-push"

bad=0
pass() { echo "  ok   $*"; }
fail() { echo "  FAIL $*" >&2; bad=1; }
push() {  # <checkout> <branch> -> sets out, rc
    rc=0
    out="$(g -C "$1" push -q origin "HEAD:refs/heads/$2" 2>&1)" || rc=$?
}

g -C "$t/co" config core.hooksPath .githooks
push "$t/co" one
[ "$rc" -eq 0 ] && pass "a relative hooksPath runs the checkout's own copy" \
    || fail "relative hooksPath refused (rc=$rc): $out"

g -C "$t/co" config core.hooksPath "$t/old/.githooks"
push "$t/co" two
if [ "$rc" -ne 0 ] && [[ "$out" == *"not this checkout's copy"* ]] \
    && [[ "$out" == *"$t/old/.githooks/pre-push"* ]] && [[ "$out" == *"$t/co/.githooks/pre-push"* ]] \
    && [[ "$out" == *"just setup-hooks"* ]]; then
    pass "an absolute hooksPath to another copy refuses, naming both and the fix"
else
    fail "an absolute hooksPath to another copy was not refused as such (rc=$rc): $out"
fi
g -C "$t/remote.git" rev-parse -q --verify refs/heads/two >/dev/null \
    && fail "the refused push still reached the remote" || pass "the refused push moved nothing"

g -C "$t/co" config core.hooksPath .githooks
g -C "$t/co" worktree add -q "$t/wt" -b wt
push "$t/wt" three
[ "$rc" -eq 0 ] && pass "a linked worktree with the relative value runs its own copy" \
    || fail "linked worktree refused (rc=$rc): $out"

g -C "$t/co" config core.hooksPath "$t/co/.githooks"
push "$t/co" four
[ "$rc" -eq 0 ] && pass "an absolute path to the checkout's own copy is not refused" \
    || fail "an identical copy was refused (rc=$rc): $out"

want="$(awk '$1 == "core.hooksPath" { print $2 }' "$REPO_ROOT/config/git-settings.txt")"
[ "$want" = .githooks ] && pass "just setup-hooks writes the relative .githooks" \
    || fail "config/git-settings.txt asks for core.hooksPath '$want', not the relative .githooks"

[ "$bad" -eq 0 ]
}

# The whole gate IS the hook's negative control: there is no tree state to
# check, only the hook's behaviour, so the self-test runs on every invocation.
self_test || { echo "$NAME: FAILED" >&2; exit 1; }
echo "$NAME: OK"
