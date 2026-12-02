# shellcheck shell=bash
# The ROS-paired XRCE Agent's freshness key (issue 2978).
#
# `build.sh` builds that Agent from a patch-line BRANCH of our fork
# (`nano-ros-<version>`). Its stamp used to be the branch name, the URL, the
# ROS prefix and the logger profile, with no commit. A branch moves, so after
# a fix was pushed to it every existing build still matched its stamp, said
# "up to date", and kept the Agent without the fix. The commit is the key:
#
#   nros_xrce_paired_head <url> <branch> <src>
#       The branch's commit: the remote's head when it can be asked, else the
#       commit already checked out in <src> (offline), else empty.
#   nros_xrce_paired_want <branch> <commit> <url> <ros_prefix> <logger>
#       The stamp line. An empty commit is spelled `unknown`, which no stamp
#       written by a build that knew its commit matches.
#
# `scripts/check/check-xrce-agent-paired-stamp.sh` holds both to a local
# remote whose branch moves.

nros_xrce_paired_head() {
    local url=$1 branch=$2 src=$3 head=""
    head="$(git ls-remote "$url" "refs/heads/$branch" 2>/dev/null | cut -f1 | head -1)" || head=""
    if [ -z "$head" ] && [ -d "$src/.git" ]; then
        head="$(git -C "$src" rev-parse HEAD 2>/dev/null)" || head=""
    fi
    printf '%s\n' "$head"
}

nros_xrce_paired_want() {
    printf '%s@%s %s %s logger=%s\n' "$1" "${2:-unknown}" "$3" "$4" "$5"
}
