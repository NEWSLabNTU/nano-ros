#!/usr/bin/env bash
# check-xrce-agent-paired-stamp: the ROS-paired XRCE Agent is rebuilt when its
# patch-line branch moves (issue 2978).
#
# `scripts/xrce-agent/build.sh` builds that Agent from a BRANCH of our fork.
# Its stamp named the branch and not the commit, so after a fix was pushed to
# the branch every existing build still matched it and kept the Agent without
# the fix. The stamp now carries the commit (`scripts/xrce-agent/paired-stamp.sh`).
#
#   1. Wiring: build.sh keys the stamp, and the re-clone, on that commit.
#   2. Behaviour, on the real functions against a throwaway remote (the
#      selftest, run on every invocation): a stamp written at one commit stops
#      matching when the branch moves (the negative control: same branch, URL,
#      prefix and logger, commit moved -> rebuild); it matches again at the new
#      commit; offline, the commit checked out is the key; with neither, the
#      key is `unknown`, which no stamp of a build that knew its commit equals.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=../lib/git-hook-env.sh
. "$repo/scripts/lib/git-hook-env.sh"
nros_clear_inherited_git_env
fail=0
say() { echo "check-xrce-agent-paired-stamp: $*"; }
bad() { say "FAIL: $*"; fail=1; }
# shellcheck source=../lib/grep-q.sh
. "$repo/scripts/lib/grep-q.sh"

need() { # <what> <fixed text>
    local r=0
    nros_grep_q -F -- "$2" "$repo/scripts/xrce-agent/build.sh" || r=$?
    case $r in
        0) ;;
        1) bad "$1 (scripts/xrce-agent/build.sh no longer says: $2)" ;;
        *) exit 2 ;;
    esac
}

# 1. Wiring.
need "build.sh does not take the paired stamp helper" 'source "$SCRIPT_DIR/paired-stamp.sh"'
need "build.sh does not key the stamp on the branch's commit" \
    'want="$(nros_xrce_paired_want "$agent_branch" "$agent_head"'
need "build.sh does not re-clone a checkout behind the branch" \
    '[ "$(git -C "$src" rev-parse HEAD 2>/dev/null)" != "$agent_head" ]'

# 2. Behaviour.
selftest() {
    command -v git >/dev/null || { bad "git not on PATH"; return; }
    mkdir -p "$repo/tmp"
    local work
    work="$(mktemp -d "$repo/tmp/xrce-paired-stamp.XXXXXX")"
    # shellcheck disable=SC2064
    trap "rm -rf '$work'" RETURN
    # shellcheck source=../xrce-agent/paired-stamp.sh
    . "$repo/scripts/xrce-agent/paired-stamp.sh"
    # A literal `git init`, so check-hook-repo-side-effects finds and probes
    # this script; the other calls carry the identity a commit needs.
    git init -q "$work/remote"
    local g=(git -c user.name=t -c user.email=t@t -c commit.gpgsign=false)
    "${g[@]}" -C "$work/remote" checkout -q -b nano-ros-9.9.9
    echo 1 > "$work/remote/f"
    "${g[@]}" -C "$work/remote" add f
    "${g[@]}" -C "$work/remote" commit -q -m one
    local url="file://$work/remote" br=nano-ros-9.9.9 src="$work/src"
    local h1 h2 stamp want
    h1="$(nros_xrce_paired_head "$url" "$br" "$src")"
    [ "$h1" = "$("${g[@]}" -C "$work/remote" rev-parse HEAD)" ] \
        || bad "the head is not the remote branch's commit: [$h1]"
    stamp="$(nros_xrce_paired_want "$br" "$h1" "$url" /opt/ros/x OFF)"
    want="$(nros_xrce_paired_want "$br" "$h1" "$url" /opt/ros/x OFF)"
    [ "$stamp" = "$want" ] || bad "an unmoved branch does not match its own stamp"

    # The negative control: the branch moves, nothing else does.
    echo 2 > "$work/remote/f"
    "${g[@]}" -C "$work/remote" commit -q -am two
    h2="$(nros_xrce_paired_head "$url" "$br" "$src")"
    [ -n "$h2" ] && [ "$h2" != "$h1" ] || bad "a moved branch did not change the head: [$h1] [$h2]"
    want="$(nros_xrce_paired_want "$br" "$h2" "$url" /opt/ros/x OFF)"
    [ "$stamp" != "$want" ] \
        || bad "a stamp written before the branch moved still matches: the build would say up to date"
    [ "$(nros_xrce_paired_want "$br" "$h2" "$url" /opt/ros/x OFF)" = "$want" ] \
        || bad "the moved branch does not match a stamp written at its new commit"

    # Offline: the remote cannot be asked, the checkout's commit is the key.
    "${g[@]}" clone -q --depth 1 --branch "$br" "$url" "$src"
    local off
    off="$(nros_xrce_paired_head "file://$work/nowhere" "$br" "$src")"
    [ "$off" = "$h2" ] || bad "offline, the head is not the checked-out commit: [$off]"
    # Neither: `unknown`, never equal to a stamp that named a commit.
    off="$(nros_xrce_paired_head "file://$work/nowhere" "$br" "$work/absent")"
    [ -z "$off" ] || bad "with no remote and no checkout the head is not empty: [$off]"
    case "$(nros_xrce_paired_want "$br" "$off" "$url" /opt/ros/x OFF)" in
        "$br@unknown "*) ;;
        *) bad "an unknown commit is not spelled unknown" ;;
    esac
}
selftest

if [ "$fail" -ne 0 ]; then
    exit 1
fi
say "OK (build.sh keys the paired Agent on its commit; a moved branch rebuilds, an unmoved one does not)"
