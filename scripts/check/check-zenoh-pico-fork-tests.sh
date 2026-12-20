#!/usr/bin/env bash
# check-zenoh-pico-fork-tests: the zenoh-pico fork's own tests for nano-ros's
# patches are built and RUN, with the features they exercise (GitHub #7298).
#
# Each patch on the fork's line adds or extends a ctest test under its `tests/`
# (z_matched_only_wire_test, z_tx_split_lock_order_test, ...), and the fork
# labels every one of them `nano-ros`. Nothing in nano-ros ran them, so a patch
# could break its own test and still ship, and several of those tests used to
# PASS without running anything: a fallback `main` for a build missing their
# features printed a line and returned 0. The fork now returns 77 there
# (SKIP_RETURN_CODE), which ctest reports as skipped.
#
# This gate:
#   1. configures the located zenoh-pico tree with every feature those tests
#      need (the local subscriber and queryable, matched-only wire, the CAN
#      link, the split TX lock) and builds it;
#   2. runs `ctest -L nano-ros` and FAILS on any test that fails or is skipped,
#      and on an empty set. z_can_link_test is the one exception: it needs a
#      `vcan0` SocketCAN interface, which only root can create, so it runs in
#      its own unit (`--can`, the recipe `zenoh-pico-fork-can-test`,
#      `needs:vcan`), and this unit excludes it;
#   3. checks the label covers every test source the patches touch: each
#      `tests/*.c` changed since the fork's upstream merge base must be a
#      labelled test. That list is RECORDED in-tree
#      (`scripts/check/zenoh-pico-fork-test-sources.txt`, keyed by the pin it
#      was read at), so the check needs no git history: CI reads zenoh-pico
#      from the SDK store, a source archive. Where the located tree has the
#      fork's history, the recorded list is also checked against it, and a pin
#      the list was not recorded for fails, naming `--write-sources`, which
#      rewrites it from a checkout with history.
# Its selftest (run on every invocation) feeds the three verdicts synthetic
# input: a skipped test, an unlabelled touched source, and a forks page.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=../build/check-skip.sh
. "$repo/scripts/build/check-skip.sh"
# shellcheck source=../build/build-root.sh
. "$repo/scripts/build/build-root.sh"
# shellcheck source=../lib/grep-q.sh
. "$repo/scripts/lib/grep-q.sh"
# shellcheck source=../lib/git-history.sh
. "$repo/scripts/lib/git-history.sh"

# --- verdicts, pure over their input (the selftest drives these) -----------

# ctest output -> rc 0 when some test was skipped.
any_skipped() { nros_grep_q '\*\*\*Skipped' <<<"$1"; }

# forks.md text -> the zenoh-pico merge base's full sha, or nothing.
fork_merge_base() {
    sed -n '/<a id="zenoh-pico"><\/a>/,/Pinned commit/s|.*merge base \[[0-9a-f]*\](https://github.com/[^)]*/commit/\([0-9a-f]\{40\}\)).*|\1|p' \
        <<<"$1" | head -1
}

# <touched test names> <labelled test names> (newline lists) -> the touched
# ones carrying no label.
unlabelled() {
    comm -23 <(printf '%s\n' "$1" | sed '/^$/d' | sort -u) \
        <(printf '%s\n' "$2" | sed '/^$/d' | sort -u)
}

selftest() {
    local ok=1
    any_skipped $'  1/2 Test  #2: z_a ..***Skipped   0.00 sec' || { echo "selftest: a skip was not seen"; ok=0; }
    if any_skipped $'  1/1 Test  #1: z_a ...   Passed    0.00 sec'; then
        echo "selftest: a pass read as a skip"
        ok=0
    fi
    local page='<a id="zenoh-pico"></a>
| Upstream base | `1.10.1` (merge base [e1ab223a28aa](https://github.com/example-org/example-repo/commit/e1ab223a28aaebb5dec1e70d98eab152332f777a)) |
**Pinned commit:** `abc`'
    [ "$(fork_merge_base "$page")" = e1ab223a28aaebb5dec1e70d98eab152332f777a ] ||
        { echo "selftest: the forks page's merge base was not read"; ok=0; }
    [ "$(unlabelled $'z_a\nz_b' $'z_a')" = z_b ] || { echo "selftest: an unlabelled source was missed"; ok=0; }
    [ -z "$(unlabelled $'z_a' $'z_a\nz_b')" ] || { echo "selftest: a labelled source was reported"; ok=0; }
    [ "$ok" = 1 ] || { echo "check-zenoh-pico-fork-tests: SELFTEST FAILED" >&2; exit 1; }
}
selftest

# --- the gate --------------------------------------------------------------

name=zenoh-pico-fork-tests
mode=main
if [ "${1:-}" = "--can" ]; then
    name=zenoh-pico-fork-can-test
    mode=can
elif [ "${1:-}" = "--write-sources" ]; then
    mode=write
fi
# GitHub #7298 -- the test sources the fork's patches touch, recorded for the
# pin they were read at (see 3. above).
sources_file="$repo/scripts/check/zenoh-pico-fork-test-sources.txt"

say() { echo "check-${name}: $*"; }
# The pin, as nros-sdk-index.toml records it (`check-source-refs` keeps it in
# step with the submodule's gitlink).
pin="$(python3 -c 'import sys,tomli; print(tomli.load(open(sys.argv[1],"rb"))["source"]["zenoh-pico"]["ref"])' "$repo/nros-sdk-index.toml")" || {
    say "FAIL: cannot read the zenoh-pico pin from nros-sdk-index.toml"
    exit 1
}

# RFC-0103 D5 -- located (store copy, local edit or checkout), never joined.
src="$(python3 "$repo/scripts/lib/source_locate.py" zenoh-pico tests/z_matched_only_wire_test.c)" || {
    say "FAIL: no zenoh-pico tree with the fork's tests (\`nros locate zenoh-pico --why\`)"
    exit 1
}
# The fork's upstream merge base, and the test sources its patches touch
# from the located tree's own history when it has one (see 3. below).
base="$(fork_merge_base "$(cat "$repo/book/src/reference/forks.md")")"
if [ -z "$base" ]; then
    say "FAIL: book/src/reference/forks.md records no merge base for zenoh-pico"
    exit 1
fi
# The touched sources from the located tree's own history, when it has one:
# empty `why` means `from_history` holds them.
why=""
from_history=""
if ! git -C "$src" rev-parse --git-dir >/dev/null 2>&1; then
    why="the located tree ($src) is not a git checkout"
elif why="$(nros_git_history_objects_unreadable -C "$src")"; then
    :
elif ! nros_git_tree_present "$base" -C "$src"; then
    why="the fork's merge base ${base:0:12} is not in this clone"
else
    diff_rc=0
    from_history="$(nros_git_history_run "$NROS_GIT_HISTORY_TIMEOUT_S" -C "$src" diff --name-only "$base" HEAD -- 'tests/*.c')" ||
        diff_rc=$?
    if [ "$diff_rc" -ne 0 ]; then
        why="reading the fork's history failed or timed out (rc $diff_rc)"
    fi
    from_history="$(sed -n 's|^tests/\(.*\)\.c$|\1|p' <<<"$from_history" | sort -u)"
fi
if [ "$mode" = write ]; then
    if [ -n "$why" ]; then
        say "FAIL: --write-sources needs the fork's history: $why"
        exit 1
    fi
    {
        echo "# Test sources the zenoh-pico fork's patches touch (tests/<name>.c since"
        echo "# the upstream merge base), for scripts/check/check-zenoh-pico-fork-tests.sh."
        echo "# Generated by that script's --write-sources; do not edit."
        echo "pin $pin"
        echo "base $base"
        printf '%s\n' "$from_history"
    } >"$sources_file"
    say "wrote $(wc -l <<<"$from_history") source(s) for pin ${pin:0:12} to ${sources_file#"$repo"/}"
    exit 0
fi
# Keyed by the located tree: the ladder can move between runs, and cmake
# refuses a foreign cache.
build="$(nros_located_source_build_dir "$NROS_KIND_ZPICO_FORK_TESTS" "$src")"
mkdir -p "$build"

# The feature set the labelled tests need. Z_FEATURE_TX_SPLIT_LOCK has no
# cache option in the fork's CMakeLists (config.h.in defaults it with
# `#ifndef`), so it goes in as a compile definition.
cfg=(-G Ninja
    -DBUILD_TESTING=ON
    -DCMAKE_BUILD_TYPE=Release
    -DZ_FEATURE_LOCAL_SUBSCRIBER=1
    -DZ_FEATURE_LOCAL_QUERYABLE=1
    -DZ_FEATURE_LINK_CAN=1
    -DZ_FEATURE_MATCHED_ONLY_WIRE=1
    -DCMAKE_C_FLAGS=-DZ_FEATURE_TX_SPLIT_LOCK=1)
cfg_rc=0
cmake -S "$src" -B "$build" "${cfg[@]}" >"$build/configure.log" 2>&1 || cfg_rc=$? # copy-out-root-ok: the vendored zenoh-pico library itself, which never finds nano_ros
if [ "$cfg_rc" -ne 0 ]; then
    say "FAIL: configure failed; see $build/configure.log"
    tail -20 "$build/configure.log"
    exit 1
fi
cmake --build "$build" >"$build/build.log" 2>&1 || {
    say "FAIL: build failed; see $build/build.log"
    tail -30 "$build/build.log"
    exit 1
}

if [ "$mode" = can ]; then
    sel=(-L nano-ros -R '^z_can_link_test$')
else
    sel=(-L nano-ros -E '^z_can_link_test$')
fi
rc=0
out="$(cd "$build" && ctest "${sel[@]}" --parallel 4 --no-tests=error --output-on-failure 2>&1)" || rc=$?
grep -E 'Test +#' <<<"$out" | sed 's/^/  /' || true
if [ "$rc" -ne 0 ]; then
    tail -40 <<<"$out"
    say "FAIL: a labelled fork test failed (or none matched)"
    exit 1
fi
if any_skipped "$out"; then
    say "FAIL: a labelled fork test did not run (skipped); what it said:"
    grep -E 'NOT RUN' <<<"$out" | sed 's/^/    /' || true
    exit 1
fi
if [ "$mode" = can ]; then
    say "OK — z_can_link_test ran on a CAN interface"
    exit 0
fi
ran="$(grep -c 'Test *#' <<<"$out")"

# 3. Label coverage.
if [ ! -f "$sources_file" ]; then
    say "FAIL: ${sources_file#"$repo"/} is missing; run this script with --write-sources on a checkout with the fork's history"
    exit 1
fi
rec_pin="$(sed -n 's/^pin //p' "$sources_file")"
rec_base="$(sed -n 's/^base //p' "$sources_file")"
recorded="$(grep -v '^#\|^pin \|^base ' "$sources_file" | sed '/^$/d' | sort -u)"
if [ "$rec_pin" != "$pin" ] || [ "$rec_base" != "$base" ]; then
    say "FAIL: ${sources_file#"$repo"/} was recorded for pin ${rec_pin:0:12} (base ${rec_base:0:12}); the pin is ${pin:0:12} (base ${base:0:12}). Rerun with --write-sources on a checkout with the fork's history, and commit it with the pin."
    exit 1
fi
if [ -z "$why" ] && [ "$from_history" != "$recorded" ]; then
    say "FAIL: ${sources_file#"$repo"/} disagrees with the fork's history at this pin:"
    diff <(printf '%s\n' "$recorded") <(printf '%s\n' "$from_history") | sed 's/^/    /' || true
    say "rerun with --write-sources and commit the result"
    exit 1
fi
labelled="$(cd "$build" && ctest -N -L nano-ros 2>/dev/null | sed -n 's/^ *Test *#[0-9]*: *//p')"
missing="$(unlabelled "$recorded" "$labelled")"
if [ -n "$missing" ]; then
    say "FAIL: test sources the patches touch that carry no \`nano-ros\` label (so this gate never runs them):"
    sed 's/^/    /' <<<"$missing"
    say "label each with set_tests_properties(<test> PROPERTIES LABELS nano-ros) on the fork's patch branch"
    exit 1
fi
if [ -n "$why" ]; then
    checked="against the recorded list (the located tree has no history to recheck it: $why)"
else
    checked="against the recorded list, which matches the fork's history"
fi
say "OK — ${ran} labelled fork test(s) ran (z_can_link_test is its own unit); every test source the patches touch is labelled, ${checked}"
