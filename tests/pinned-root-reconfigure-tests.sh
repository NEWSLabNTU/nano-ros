#!/usr/bin/env bash
# tests/pinned-root-reconfigure-tests.sh -- GitHub #6168.
#
# After `nros pin` moves a project to a newer SDK, a build dir that configured
# against the OLD SDK must load the NEW SDK's `nano_rosConfig.cmake` on the next
# configure. `find_package` caches `nano_ros_DIR` on a build dir's first
# configure and reads `nano_ros_ROOT` only while that entry is unset, so a
# configure that names the root alone keeps loading the old config -- whose
# cache re-root then moved the new root back onto the old one, and the image ran
# the previous nightly's runtime. Every configure site must name both.
#
# Two halves, both cheap (cmake only, no compiler, ~1 s):
#
#   B  behaviour: two fake SDK roots, configure with A, reconfigure with B the
#      way `nros build` does (`builder::nano_ros_root_args`): B's config loads.
#      NEGATIVE CONTROL: the same reconfigure naming only `nano_ros_ROOT` must
#      still load A, or this half proves nothing about the defect.
#   S  sweep: the next site that forgets is the defect's real shape (the
#      metadata probe passed both for issue 1593; the four `nros build` sites
#      passed only the root). A tracked source that puts `-Dnano_ros_ROOT=` on a
#      cmake command line must also put `-Dnano_ros_DIR=` there. Rust code must
#      go through the one helper; a shell or Python site must spell both.
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$PROJECT_ROOT"
# shellcheck source=../scripts/lib/grep-q.sh
source scripts/lib/grep-q.sh

fail() {
    printf 'pinned-root-reconfigure: FAIL -- %s\n' "$*" >&2
    exit 1
}

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nros-pinned-root.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

# --- B: behaviour, with its negative control ---------------------------------
for sdk in a b; do
    mkdir -p "$tmp/$sdk"
    printf 'set(NANO_ROS_LOADED_FROM "%s")\n' "$sdk" > "$tmp/$sdk/nano_rosConfig.cmake"
done
mkdir -p "$tmp/project"
cat > "$tmp/project/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(pinned_root_probe LANGUAGES NONE)
find_package(nano_ros REQUIRED)
message(STATUS "nano-ros config loaded from: ${NANO_ROS_LOADED_FROM}")
EOF

loaded() {  # <build-dir> <args...> -> prints the loaded SDK
    local b="$1"
    shift
    cmake -S "$tmp/project" -B "$b" "$@" 2>&1 |
        sed -n 's/.*nano-ros config loaded from: //p' | tail -1
}

# The way `nros build` configures (both defines).
args_a=("-Dnano_ros_ROOT=$tmp/a" "-Dnano_ros_DIR=$tmp/a")
args_b=("-Dnano_ros_ROOT=$tmp/b" "-Dnano_ros_DIR=$tmp/b")

[ "$(loaded "$tmp/build" "${args_a[@]}")" = a ] ||
    fail "the first configure did not load SDK a"
got="$(loaded "$tmp/build" "${args_b[@]}")"
[ "$got" = b ] ||
    fail "a reconfigure naming SDK b (root and config dir) loaded '$got'"

# Negative control: naming only the root must reproduce the defect.
[ "$(loaded "$tmp/control" "-Dnano_ros_ROOT=$tmp/a" "-Dnano_ros_DIR=$tmp/a")" = a ] ||
    fail "control: the first configure did not load SDK a"
got="$(loaded "$tmp/control" "-Dnano_ros_ROOT=$tmp/b")"
[ "$got" = a ] ||
    fail "negative control: a root-only reconfigure loaded '$got', not the cached a -- \
this cmake no longer caches nano_ros_DIR the way this gate assumes, so half B proves nothing"
echo "pinned-root-reconfigure: B ok (both defines load the new SDK; the root alone keeps the old one)"

# --- S: sweep ----------------------------------------------------------------
# A non-comment line that puts `-Dnano_ros_ROOT=` on a command line. Allowed:
# the helper itself; tests and checks that ASSERT on the spelling (they build
# no tree); prose and generated docs. Each exemption says why.
allowed() {
    case "$1" in
        packages/cli/nros-cli-core/src/builder/mod.rs) return 0 ;;     # the one helper
        */tests/*|tests/*) return 0 ;;                                  # assert on args, configure nothing
        scripts/check*|scripts/docs/*) return 0 ;;                      # checks and doc generators
        *.md) return 0 ;;
    esac
    return 1
}
bad=""
nros_git_grep hits -n -e '-Dnano_ros_ROOT=' -- '*.rs' '*.sh' '*.py'
[ -n "$hits" ] || fail "the sweep found no -Dnano_ros_ROOT= site at all, not even the helper -- the pattern or pathspec is wrong"
while IFS= read -r hit; do
    file="${hit%%:*}"
    rest="${hit#*:}"
    text="${rest#*:}"
    allowed "$file" && continue
    # A comment or a test-only array in a Rust file.
    case "$(printf '%s' "$text" | sed 's/^[[:space:]]*//')" in
        '#'*|'//'*) continue ;;
    esac
    if [[ "$file" == *.rs ]]; then
        # Rust goes through `builder::nano_ros_root_args`; the only other
        # spelling allowed is inside a `#[cfg(test)]` module's literal args.
        if awk -v want="${rest%%:*}" 'NR==1{t=0} /#\[cfg\(test\)\]/{t=1} NR==want{exit !t}' "$file"; then
            continue
        fi
        bad="$bad\n  $file:${rest%%:*}: build the configure with builder::nano_ros_root_args, which also names nano_ros_DIR"
        continue
    fi
    # nros_grep_q exits 2 itself on a grep that did not run.
    rc=0
    nros_grep_q -F -- '-Dnano_ros_DIR=' "$file" || rc=$?
    [ "$rc" -eq 0 ] ||
        bad="$bad\n  $file:${rest%%:*}: names -Dnano_ros_ROOT= without -Dnano_ros_DIR="
done <<<"$hits"
[ -z "$bad" ] || fail "a configure site names the root but not the config dir:$(printf '%b' "$bad")"
echo "pinned-root-reconfigure: S ok (every configure site names both)"
