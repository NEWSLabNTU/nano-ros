#!/usr/bin/env bash
#
# GitHub #6837 -- the host's SHARED Zephyr workspace carries main's patch set,
# and only it. A gate used to apply its BRANCH's set there, and every later
# Zephyr build on the host then used the PR's patches.
#
# Cases, each on scratch repositories and scratch workspaces only:
#   * a checkout whose patch set is main's records it in a shared workspace;
#   * a checkout whose set differs is REFUSED on a shared workspace when it
#     has something to write there, and the workspace is not touched (no
#     record written either); with nothing to write, it is allowed and
#     records nothing;
#   * the same checkout is allowed on a private workspace, recording `branch`;
#   * check mode (`NROS_PATCH_CHECK=1`) neither refuses nor writes;
#   * a GitHub-hosted job's store is not shared;
#   * every `just` recipe that runs a patch script on a workspace asks the
#     guard first, and so does every per-line patch set.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/git-hook-env.sh
source "$root/scripts/lib/git-hook-env.sh"
# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
nros_clear_inherited_git_env

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }

# A scratch checkout with an origin/main to compare against.
co="$tmp/checkout"
mkdir -p "$co/scripts/zephyr/patches" "$co/zephyr/patches"
echo 'echo one' >"$co/scripts/zephyr/one-patch.sh"
# The per-line set's check mode reports a missing edit unless the workspace
# holds `applied`: that is what "has something to write" means to the guard.
printf '%s\n' 'if [ "${NROS_PATCH_CHECK:-0}" = 1 ] && [ ! -f "$1/applied" ]; then exit 1; fi' \
    >"$co/scripts/zephyr/patches/9.9.sh"
echo 'patches: []' >"$co/zephyr/patches.yml"
git -C "$co" init -q
git -C "$co" -c user.email=t@t -c user.name=t add -A
git -C "$co" -c user.email=t@t -c user.name=t commit -qm base
git -C "$co" update-ref refs/remotes/origin/main HEAD

home="$tmp/home"
shared="$home/workspaces/zephyr/9.9"
private="$tmp/private/9.9"
mkdir -p "$shared/zephyr" "$private/zephyr"
for w in "$shared" "$private"; do
    printf 'VERSION_MAJOR = 9\nVERSION_MINOR = 9\n' >"$w/zephyr/VERSION"
done

guard() { # <ws> -> rc, out
    rc=0
    out="$(env -u RUNNER_ENVIRONMENT NROS_HOME="$home" "$@" bash -c \
        'source "$0/scripts/lib/zephyr-patchset.sh"; nros_zephyr_patch_target_ok "$1" "$2" test' \
        "$root" "$co" "$ws" 2>&1)" || rc=$?
}

echo "zephyr-shared-workspace-patch-set tests:"
ws="$shared"; guard
if [ "$rc" -eq 0 ] && nros_grep_q '^set=main ' "$shared/.nros-patch-set"; then
    ok "main's set is applied to the shared workspace, and recorded as main's"
else bad "main's set on the shared workspace (rc $rc): $out"; fi

rm -f "$shared/.nros-patch-set"
echo 'echo two' >"$co/scripts/zephyr/two-patch.sh"   # a branch adds a patch
ws="$shared"; guard
if [ "$rc" -ne 0 ] && [[ "$out" == *"REFUSED"*"SHARED"*"two-patch.sh"*"private-workspace"* ]] \
    && [ ! -e "$shared/.nros-patch-set" ]; then
    ok "a branch's set is refused on the shared workspace, naming the file and the remedy, and writes nothing"
else bad "a branch's set on the shared workspace (rc $rc): $out"; fi

touch "$shared/applied"
ws="$shared"; guard
if [ "$rc" -eq 0 ] && [ ! -e "$shared/.nros-patch-set" ]; then
    ok "a branch's set with nothing left to write there is allowed, and records nothing"
else bad "a branch's set with nothing to write (rc $rc): $out"; fi
rm -f "$shared/applied"

ws="$private"; guard
if [ "$rc" -eq 0 ] && nros_grep_q '^set=branch .*two-patch.sh' "$private/.nros-patch-set"; then
    ok "the same branch is allowed on a private workspace, and recorded as a branch's"
else bad "a branch's set on a private workspace (rc $rc): $out"; fi

ws="$shared"; guard NROS_PATCH_CHECK=1
if [ "$rc" -eq 0 ] && [ ! -e "$shared/.nros-patch-set" ]; then
    ok "check mode neither refuses nor writes"
else bad "check mode (rc $rc): $out"; fi

ws="$shared"; guard RUNNER_ENVIRONMENT=github-hosted
if [ "$rc" -eq 0 ]; then
    ok "a GitHub-hosted job's store is not shared"
else bad "a GitHub-hosted job (rc $rc): $out"; fi
rm -f "$shared/.nros-patch-set"

# A modified (not only added) patch file is a branch's set too.
git -C "$co" -c user.email=t@t -c user.name=t add -A
git -C "$co" -c user.email=t@t -c user.name=t commit -qm two
git -C "$co" update-ref refs/remotes/origin/main HEAD
echo 'echo changed' >"$co/zephyr/patches.yml"
ws="$shared"; guard
if [ "$rc" -ne 0 ] && [[ "$out" == *"zephyr/patches.yml"* ]]; then
    ok "an edited patch file is a branch's set"
else bad "an edited patch file (rc $rc): $out"; fi

# Every caller asks first. A `just` recipe that runs a patch script on
# "$workspace" must call the guard before its first one; every per-line set
# must call it before applying anything.
missing=""
for f in "$root"/justfile "$root"/just/*.just; do
    missing="$missing$(awk -v f="${f#"$root"/}" '
        /^[A-Za-z_@\[]/ { guarded = 0; name = $1 }
        /nros_zephyr_patch_target_ok/ { guarded = 1 }
        /bash \.\/scripts\/zephyr\/[A-Za-z0-9_.-]*patch[A-Za-z0-9_.-]*\.sh "\$workspace"/ {
            if (!guarded) { print f ":" NR " (" name ")"; guarded = 1 }
        }' "$f")"
done
for f in "$root"/scripts/zephyr/patches/*.sh; do
    nros_grep_q 'nros_zephyr_patch_target_ok' "$f" || missing="$missing ${f#"$root"/}"
done
if [ -z "$missing" ]; then
    ok "every recipe and per-line patch set asks the guard before patching"
else bad "patching without asking the guard: $missing"; fi

[ "$failed" -eq 0 ] && echo "zephyr-shared-workspace-patch-set tests: OK" || {
    echo "zephyr-shared-workspace-patch-set tests: FAILED" >&2
    exit 1
}
