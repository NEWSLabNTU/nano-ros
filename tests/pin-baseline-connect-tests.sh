#!/usr/bin/env bash
# tests/pin-baseline-connect-tests.sh — `pin-baseline.sh provide` leaves the
# commit under test and `origin/main` with a merge base.
#
# Main's run-matrix 47049902579: a scheduled job checked out main at depth 1,
# main moved on, and `provide` re-fetched `origin/main` at depth 1. The new
# tip was grafted as a root, `git merge-base origin/main HEAD` had no path,
# and `check-unsafe-census` reported NOT VERIFIED, red under strict skips.
#
# Builds an `origin` with a linear main, a depth-1 clone at an OLDER main
# commit (the scheduled checkout), moves main on, and runs `provide`'s fetch
# plus `nros_pin_connect_base`. Negative control: the depth-1 fetch alone
# leaves no merge base, so the case below is about the deepen and nothing
# else.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/git-hook-env.sh
. "$repo_root/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
pass=0
fail=0
ok() { echo "  [ok]   $1"; pass=$((pass + 1)); }
bad() { echo "  [FAIL] $1" >&2; fail=$((fail + 1)); }

g() { git -c user.name=t -c user.email=t@t -c init.defaultBranch=main -c protocol.file.allow=always "$@"; }

# origin: main with 40 commits; the job tests commit 30.
g init -q --bare "$work/origin.git"
g init -q "$work/seed"
for i in $(seq 1 40); do
    echo "$i" > "$work/seed/f"
    g -C "$work/seed" add f
    g -C "$work/seed" commit -qm "c$i"
    [ "$i" -eq 30 ] && tested="$(g -C "$work/seed" rev-parse HEAD)"
done
g -C "$work/seed" push -q "$work/origin.git" "HEAD~10:refs/heads/main"

# The scheduled checkout: depth 1 at main as it was (commit 30), the way
# actions/checkout fetches `+<sha>:refs/remotes/origin/main`.
clone() {
    rm -rf "$work/job"
    g init -q "$work/job"
    g -C "$work/job" remote add origin "file://$work/origin.git"
    g -C "$work/job" fetch -q --no-tags --depth=1 origin "+$tested:refs/remotes/origin/main"
    g -C "$work/job" checkout -q --detach "$tested"
}
clone
# Main moves on by 10 commits after the job started.
g -C "$work/seed" push -q "$work/origin.git" "HEAD:refs/heads/main"

# Negative control: provide's depth-1 base fetch alone.
g -C "$work/job" fetch -q --no-tags --depth=1 origin "+refs/heads/main:refs/remotes/origin/main"
if g -C "$work/job" merge-base origin/main HEAD >/dev/null 2>&1; then
    bad "control: a depth-1 fetch of a moved main should leave no merge base (the test would prove nothing)"
else
    ok "control: a depth-1 fetch of a moved main leaves no merge base"
fi

# The fix: the same fetch, then nros_pin_connect_base.
out="$(cd "$work/job" && git() { command git -c protocol.file.allow=always "$@"; } \
    && . "$repo_root/scripts/ci/pin-baseline.sh" && nros_pin_connect_base main 2>&1)"
mb="$(g -C "$work/job" merge-base origin/main HEAD 2>/dev/null || true)"
if [ "$mb" = "$tested" ]; then
    ok "after nros_pin_connect_base the merge base is the commit under test"
else
    bad "no merge base after nros_pin_connect_base (got '${mb}'): $out"
fi
if [ "$(g -C "$work/job" rev-parse origin/main)" = "$(g -C "$work/seed" rev-parse HEAD)" ]; then
    ok "origin/main is still the live tip"
else
    bad "origin/main moved off the live tip"
fi

# Already connected: no fetch is needed, and nothing is printed.
clone
out="$(cd "$work/job" && git() { command git -c protocol.file.allow=always "$@"; } \
    && . "$repo_root/scripts/ci/pin-baseline.sh" && nros_pin_connect_base main 2>&1)"
if [ -z "$out" ] && g -C "$work/job" merge-base origin/main HEAD >/dev/null 2>&1; then
    ok "an already-connected base is left alone"
else
    bad "an already-connected base printed '$out' or lost its merge base"
fi

echo
echo "pin-baseline-connect: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
