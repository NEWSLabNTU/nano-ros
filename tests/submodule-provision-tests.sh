#!/usr/bin/env bash
# Issue 2306 — `nros_submodule_provision_state` against every shape a
# submodule's checkout can be left in, on a synthetic superproject built here.
#
# The two rows that motivated it: an interrupted checkout on its pin (HEAD
# right, every tracked file staged as deleted) and one on another line (HEAD at
# upstream `main`). Both used to read as provisioned. `behind` and `ahead` are
# asserted NOT red, because a developer's un-updated or mid-fork submodule must
# not refuse a lane. Issue 2505 adds the linked-worktree shape: a checkout
# whose shared registration another worktree's deinit removed. Issue 3009 adds
# the checkouts that cannot prove themselves: an unborn HEAD, a missing or
# empty index, no `.git` of their own.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/lib/git-hook-env.sh
. "$here/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env
# shellcheck source=scripts/lib/submodule-provision.sh
. "$here/scripts/lib/submodule-provision.sh"

work="$(mktemp -d "${TMPDIR:-/tmp}/submodule-provision-XXXXXX")"
trap 'rm -rf "$work"' EXIT
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
g() { git -c init.defaultBranch=main -c protocol.file.allow=always "$@"; }

# Upstream with a pin (c2), one commit after it (c3), and an unrelated line.
g init -q "$work/up"
for i in 1 2; do echo "$i" >"$work/up/f$i"; g -C "$work/up" add "f$i"; g -C "$work/up" commit -qm "c$i"; done
pin="$(g -C "$work/up" rev-parse HEAD)"
echo 3 >"$work/up/f3"; g -C "$work/up" add f3; g -C "$work/up" commit -qm c3
g -C "$work/up" checkout -q --orphan other
g -C "$work/up" rm -rq --cached .; g -C "$work/up" clean -fdq
echo x >"$work/up/x"; g -C "$work/up" add x; g -C "$work/up" commit -qm other
g -C "$work/up" checkout -q main

g init -q "$work/super"
g -C "$work/super" submodule -q add "$work/up" sub
g -C "$work/super/sub" checkout -q "$pin"
g -C "$work/super" add sub; g -C "$work/super" commit -qm pin
cd "$work/super"

fails=0
expect() {
    local what="$1" want="$2" got red=no
    got="$(nros_submodule_provision_state sub)"
    nros_submodule_state_is_red "$got" && red=yes
    # A wanted word with a `:` names the whole state; without, its kind.
    local cmp="${got%%:*}"
    case "${want%% *}" in *:*) cmp="$got" ;; esac
    if [ "$cmp" != "${want%% *}" ] || [ "$red" != "${want##* }" ]; then
        echo "[FAIL] $what: got $got (red=$red), want ${want%% *} (red=${want##* })"
        fails=$((fails + 1))
    else
        echo "  ok    $what: $got"
    fi
}

expect "on the pin, complete" "ok no"
[ "$(nros_submodule_provision_state nowhere)" = not-submodule ] \
    || { echo "[FAIL] a path that names no submodule"; fails=$((fails + 1)); }

rm "sub/f1"
expect "a tracked file deleted from the tree" "incomplete yes"
g -C sub checkout -q -- f1

g -C sub rm -q --cached f1 f2
expect "on the pin, every file staged as deleted (the micro-cdr row)" "incomplete yes"
g -C sub reset -q

g -C sub checkout -q main
expect "ahead of the pin (a fork fix in progress)" "ahead no"
g -C sub checkout -q "$pin"

g -C sub checkout -q other
expect "on an unrelated line (upstream main)" "diverged yes"
g -C sub checkout -q "$pin"

# Behind: pin the superproject to c3, leave the checkout at c2.
g -C sub checkout -q main; g add sub; g commit -qm bump; g -C sub checkout -q "$pin"
expect "behind the pin (left un-updated)" "behind no"

# GitHub #7252 -- a behind checkout may be moved to its pin when that loses
# nothing: HEAD is an ancestor of the pin (that is what `behind` means), so
# only the working tree is at stake. Any change in it keeps the checkout.
clean_case() {
    local what="$1" want="$2" got=no
    nros_submodule_behind_is_clean sub && got=yes
    if [ "$got" != "$want" ]; then
        echo "[FAIL] behind, $what: clean=$got, want $want"
        fails=$((fails + 1))
    else
        echo "  ok    behind, $what: clean=$got"
    fi
}
echo modified >sub/f1
clean_case "a modified file" no
g -C sub add f1
clean_case "a staged change" no
g -C sub reset -q; g -C sub checkout -q -- f1
echo new >sub/untracked
clean_case "an untracked file" no
rm sub/untracked
mkdir -p sub/deep/er && echo new >sub/deep/er/file
clean_case "an untracked file in a new directory" no
rm -r sub/deep
clean_case "a clean tree" yes
# The update `claim_submodules` then runs reaches the pin.
g submodule -q update -- sub
expect "the clean behind checkout, after the update" "ok no"
g -C sub checkout -q "$pin"
expect "put back behind" "behind no"
g -C sub checkout -q main

# Issue 3009 -- checkouts that cannot prove themselves. Each made every probe
# above read 0, so each read `ok`. The first is the shape measured on
# zenoh-pico: the gitdir holds the objects, HEAD is an unborn `main`, there is
# no index, and the working tree holds only `.git`.
subgit="$(g -C sub rev-parse --path-format=absolute --git-dir)"
rm -f sub/f1 sub/f2 sub/f3
rm -f "$subgit/index"
g -C sub symbolic-ref HEAD refs/heads/never-born
expect "unborn HEAD, no index, empty tree (the zenoh-pico row)" "incomplete:no-head yes"
# Each state's own remedy must repair it: a remedy the state names and that
# does not work is the next "already checked out".
repair() {
    local fix
    fix="$(nros_submodule_state_remedy "$(nros_submodule_provision_state sub)" sub)"
    eval "${fix%%   (*}" >/dev/null 2>&1 || { echo "[FAIL] $1: remedy failed: $fix"; fails=$((fails + 1)); }
    expect "$1, repaired by its own remedy" "ok no"
}
repair "the zenoh-pico row"

g -C sub symbolic-ref HEAD refs/heads/never-born
expect "unborn HEAD over a complete tree" "incomplete:no-head yes"
repair "unborn HEAD over a complete tree"

rm -f "$subgit/index"
expect "HEAD on the pin, no index" "incomplete:no-index yes"
repair "no index"

g -C sub read-tree --empty
expect "HEAD on the pin, an empty index" "incomplete:empty-index yes"
repair "an empty index"

# No `.git` at all: `status` already marks it uninitialised, so it is
# `missing` (red), and `git -C` never gets to answer for the superproject.
mv sub/.git "$work/sub.gitfile"
expect "no .git of its own" "missing yes"
mv "$work/sub.gitfile" sub/.git
expect "the .git restored" "ok no"

echo modified >"sub/f2"
expect "a modified file is someone's work, not a broken checkout" "ok no"
g -C sub checkout -q -- f2

# Issue 2505 -- linked worktrees share the registration. A deinit in one
# unregisters the submodule in every other, whose checkout stays on disk.
g worktree add -q "$work/wtA"
g worktree add -q "$work/wtB"
for w in wtA wtB; do g -C "$work/$w" submodule -q update --init; done
g -C "$work/wtA" submodule -q deinit -f sub
# In this shell, not a subshell: `expect` counts into `fails`.
cd "$work/wtB"
expect "checked out here, unregistered by another worktree's deinit" "deregistered yes"
# The remedy re-registers it without touching the checkout.
g submodule -q init -- sub
expect "re-registered by the remedy" "ok no"
cd "$work/super"
g -C "$work/wtA" submodule -q update --init

g submodule -q deinit -f sub
expect "not initialised" "missing yes"

if [ "$fails" -ne 0 ]; then
    echo "submodule-provision: $fails case(s) failed"
    exit 1
fi
echo "submodule-provision: OK"
