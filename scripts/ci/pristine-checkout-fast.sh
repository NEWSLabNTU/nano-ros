#!/usr/bin/env bash
#
# Run the fast gate tier in a checkout with NO submodules, and require green.
#
# Issue 1373. The fast tier is documented to run green on a pristine worktree
# (issue 0650): `git worktree add` populates no submodules, and a worktree per
# task is how the parallel sessions here work. Two gates once failed hard there
# (capability-conditionals, xrce-vendored-versions). Issue 1345 turned both into
# NOT VERIFIED skips through the `nros_check_skip` ledger, which is the
# documented route (issue 1043's middle outcome). Nothing proved the fix
# COMPLETE, though. Every gate that grows a submodule dependency can bring the
# failure back, and a static census of "which gates read a submodule" cannot
# find them all. Measured: matching submodule PATHS in a gate's recipe and
# scripts selects 17 of 456 gates and misses BOTH of the original two, because
# they build the path from parts. Matching basenames selects 226, which is half
# the tier for a heuristic. So the honest check is the behavioural one: build
# the shape, run the tier, and read the verdict.
#
# The shape is a `git clone --local --shared` of HEAD. It has the same tracked
# tree as a fresh `git worktree add`, with every submodule uninitialised. Unlike
# a worktree, it registers nothing in this repository's admin dir (issue 1465:
# a gate asserts only on a repository it built). Uncommitted tracked edits and
# untracked, non-ignored files are overlaid so the run probes what you are
# EDITING, not only what you committed. Nothing outside the clone is written,
# and the clone is removed on exit.
#
# The inner run is the `pristine` lane (`.config/gate-lanes.toml`, phase-543):
# it claims no submodules and no CLI, so a gate that declares
# `[group('needs:submodules')]` (or `needs:cli`) is out of its scope and listed
# as not run, by name. A gate that FAILS there is the defect, and so is one that
# SKIPS: under the nextest harness a skip is a red. Fix it by declaring what the
# gate needs on its recipe. Never fix it by provisioning the clone.
#
# Not a fast gate (it RUNS the fast tier, so the tier would recurse). Its recipe
# is tier `compile`, and `just ci gate` runs it after `check::fast`.
#
# Usage: scripts/ci/pristine-checkout-fast.sh [--keep | --self-test]

set -uo pipefail

# Building a repository from inside a hook would otherwise write into the
# CALLER's (issues 0986/0988).
# shellcheck source=scripts/lib/git-hook-env.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/git-hook-env.sh"
nros_clear_inherited_git_env
# shellcheck source=scripts/lib/grep-q.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/grep-q.sh"

keep=0
[ "${1:-}" = "--keep" ] && keep=1

repo_root="$(git rev-parse --show-toplevel)" || exit 2
cd "$repo_root" || exit 2

# Outside every checkout, so `activate.sh`'s re-rooting treats this clone as
# its OWN checkout and not a nested part of this one (issues 1280/1391).
tmp="$(mktemp -d "${TMPDIR:-/tmp}/nros-pristine.XXXXXX")" || exit 2
clone="$tmp/checkout"
cleanup() {
    if [ "$keep" = 1 ]; then
        echo "pristine-checkout: kept $clone" >&2
    else
        rm -rf "$tmp"
    fi
}
trap cleanup EXIT

# The baseline is the BRANCH POINT, exactly as the in-tree gates resolve it
# (`pin-baseline.sh resolve`: CI's event base, else the merge-base with
# origin/main), never main's tip. Handing the clone `origin/main` itself made
# every gate that reads this baseline compare a branch BEHIND main with main:
# codes main added since were "removed from codes.lock", while the in-tree
# `check diagnostics` on the same tree passed (issue 2988). So the clone gets
# `merge-base(HEAD, <candidate>)`: the caller's own baseline when it set one,
# else the resolver's answer. A candidate that is already an ancestor of HEAD
# is unchanged, and a tip can no longer arrive as a baseline. The objects are
# shared, so the clone resolves the commit. Nothing resolvable: unset, and
# the clone's gate says so as it always did.
pristine_pin_baseline() {  # <repo> <candidate or empty>
    local repo="$1" cand="$2"
    if [ -z "$cand" ]; then
        cand="$(cd "$repo" && bash "$repo/scripts/ci/pin-baseline.sh" resolve HEAD 2>/dev/null)" \
            || return 1
    fi
    git -C "$repo" rev-parse --verify -q "${cand}^{commit}" >/dev/null || return 1
    git -C "$repo" merge-base HEAD "$cand" 2>/dev/null
}

# Selftest on the normal path (~0.1 s): a branch one commit behind main gets
# its branch point, not main's tip, whether the candidate is main itself or
# left to the resolver. Built in a scratch repository, after the inherited git
# environment was cleared above.
pristine_baseline_selftest() {
    local r="$tmp/baseline-selftest" fork tip got
    git init -q -b main "$r" && git -C "$r" config user.email t@t \
        && git -C "$r" config user.name t || return 1
    mkdir -p "$r/scripts/ci" "$r/scripts/lib"
    cp "$repo_root/scripts/ci/pin-baseline.sh" "$r/scripts/ci/"
    cp "$repo_root/scripts/lib/git-history.sh" "$r/scripts/lib/"
    git -C "$r" add -A && git -C "$r" commit -qm base
    fork="$(git -C "$r" rev-parse HEAD)"
    git -C "$r" commit -q --allow-empty -m "main moves on"
    tip="$(git -C "$r" rev-parse HEAD)"
    git -C "$r" update-ref refs/remotes/origin/main "$tip"
    git -C "$r" checkout -q -b behind "$fork"
    git -C "$r" commit -q --allow-empty -m "branch work"
    for cand in "$tip" ""; do
        got="$(unset GITHUB_EVENT_NAME GITHUB_EVENT_PATH; pristine_pin_baseline "$r" "$cand")" || got=""
        if [ "$got" != "$fork" ]; then
            echo "pristine-checkout SELFTEST FAILED: a branch behind main got baseline" \
                "'${got:-none}' for candidate '${cand:-<resolver>}', want its branch point $fork" >&2
            return 1
        fi
    done
}
# `--self-test` runs only the selftest above: the one place this script builds
# a repository with `git init`, which is what `check-hook-repo-side-effects`
# probes it for. The normal path runs the whole fast lane in a clone, which no
# probe budget fits.
if [ "${1:-}" = "--self-test" ]; then
    pristine_baseline_selftest || exit 1
    echo "pristine-checkout: selftest OK (a branch behind main gets its branch point)"
    exit 0
fi


if ! git clone --quiet --local --shared --no-checkout "$repo_root" "$clone" 2>"$tmp/clone.log" \
    || ! git -C "$clone" checkout --quiet --detach "$(git rev-parse HEAD)" 2>>"$tmp/clone.log"; then
    echo "pristine-checkout: could not build the clone" >&2
    sed 's/^/    /' "$tmp/clone.log" >&2
    exit 2
fi

# Overlay: tracked edits (staged + unstaged), then untracked non-ignored files.
# A gitlink change is deliberately NOT applied: the clone has no submodules.
# `--index` applies the edits to the clone's INDEX as well as its files (issue
# 1994). Without it a staged new file or a `git mv` landed on disk only, so a
# gate that asks `git ls-files` did not see the new path and still listed the
# old one -- red here, green once committed.
if ! git diff --binary HEAD --ignore-submodules=all > "$tmp/edits.patch"; then
    echo "pristine-checkout: could not read the working-tree edits" >&2
    exit 2
fi
if [ -s "$tmp/edits.patch" ] \
    && ! git -C "$clone" apply --index --whitespace=nowarn "$tmp/edits.patch" 2>"$tmp/apply.log"; then
    echo "pristine-checkout: could not overlay the working-tree edits" >&2
    sed 's/^/    /' "$tmp/apply.log" >&2
    exit 2
fi
# The overlay must leave the clone's index saying what this tree says, path for
# path, or a git-asking gate measures a different tree (issue 1994).
git diff --name-status --no-renames --ignore-submodules=all HEAD > "$tmp/want.status"
git -C "$clone" diff --cached --name-status --no-renames --ignore-submodules=all HEAD \
    > "$tmp/got.status"
if ! cmp -s "$tmp/want.status" "$tmp/got.status"; then
    echo "pristine-checkout: the clone's index does not match the working-tree edits" >&2
    echo "  (issue 1994); want vs got:" >&2
    diff "$tmp/want.status" "$tmp/got.status" | sed 's/^/    /' >&2
    exit 2
fi
git ls-files -z --others --exclude-standard > "$tmp/untracked.z"
if [ -s "$tmp/untracked.z" ]; then
    xargs -0 -r cp --parents -t "$clone" < "$tmp/untracked.z"
    # Intent-to-add in the CLONE's index, so a gate that asks `git ls-files` /
    # `git grep` sees a new file, as it will once committed. Without this, a
    # new script was invisible to two such gates here and red the moment it
    # was committed.
    (cd "$clone" && xargs -0 -r git add -N -- < "$tmp/untracked.z")
fi

# The precondition this lane exists to test: no submodule is initialised.
initialised="$(git -C "$clone" submodule status 2>/dev/null | grep -vc '^-' || true)"
if [ "${initialised:-0}" != 0 ]; then
    echo "pristine-checkout: the clone has $initialised initialised submodule(s);" >&2
    echo "  it is not the shape issue 1373 is about, so its verdict proves nothing." >&2
    exit 2
fi

# The inner run is a PERSON in a fresh worktree, not this lane: a fresh shell,
# no CI identity (a gate may be stricter under GITHUB_ACTIONS, and the pin gate
# would read this job's event payload against a clone that cannot resolve it),
# and no strict-skip knob — a SKIP is the documented outcome here, a FAIL is the
# defect.
# The pin baseline is resolved HERE, in the source checkout, and handed to the
# clone as a commit. A `--local --shared` clone's `origin` is this repository,
# so its `origin/main` is this repository's LOCAL `main`, which in a primary
# checkout nobody pulls can be hundreds of commits old: measured 774 behind on
# one host, so every pin moved since read "moved, NOT VERIFIED" and, once a
# skip became a red, `check::pristine-checkout` failed in every worktree of it.
pristine_baseline_selftest || exit 1

pin_baseline="$(pristine_pin_baseline "$repo_root" "${NROS_SUBMODULE_PIN_BASELINE:-}")" || pin_baseline=""

# The same stale `origin/main` would make `changelog-required` diff the branch
# against that old local main, so the clone's gates get this checkout's own
# `origin/main` as the branch base (scripts/changelog-audit.py branch_base).
main_baseline="$(git -C "$repo_root" rev-parse --verify -q 'origin/main^{commit}' || true)"
# The event the run serves, read before the clone's environment clears it.
changelog_event="${NROS_CHANGELOG_EVENT:-${GITHUB_EVENT_NAME:-}}"

run_in_clone() {
    (
        cd "$clone" || exit 2
        unset NROS_CHECK_SKIP_STRICT NROS_SUBMODULE_PIN_BASELINE NROS_MAIN_BASELINE NROS_CHANGELOG_EVENT \
            GITHUB_ACTIONS CI GITHUB_EVENT_NAME GITHUB_EVENT_PATH
        # GitHub #7300 -- the clone is ANOTHER checkout, so its lane gets its
        # own run state. Inheriting the outer run's cache served the clone's
        # family verdicts to the main tree's rules; inheriting its usage and
        # skip records would mix two trees' records in one place.
        unset NROS_GATE_CACHE_DIR NROS_GATE_TERMINATED_DIR NROS_GATE_RUN NROS_GATE_RUSAGE_DIR \
            NROS_GATE_PRECONDITIONS NROS_GATE_SKIP_LEDGER
        if [ -n "$main_baseline" ]; then
            export NROS_MAIN_BASELINE="$main_baseline"
        fi
        # Issue 2936 -- the CI identity is cleared above, but which event this
        # run serves decides whether `changelog-required` has a pull request to
        # judge: a schedule or dispatch run has none, and its shallow checkout
        # cannot read a moved-on branch's merge base.
        if [ -n "$changelog_event" ]; then
            export NROS_CHANGELOG_EVENT="$changelog_event"
        fi
        if [ -n "$pin_baseline" ]; then
            export NROS_SUBMODULE_PIN_BASELINE="$pin_baseline"
        fi
        # shellcheck disable=SC1091
        NROS_QUIET_ACTIVATE=1 source ./activate.sh >/dev/null 2>&1
        export NROS_GATE_SCOPE=pristine
        "$@"
    )
}

# --- selftest, on the NORMAL path -------------------------------------------
#
# The verdict below is only worth something if a gate that NEEDS a submodule
# really goes red in this clone, through the same runner. So plant one — a
# recipe whose whole job is to find content inside a submodule — run exactly that
# list, and require a non-zero exit. It proves both halves at once: the clone
# has no submodule content, and the runner's status reaches us. Then the
# planted recipe is removed byte for byte, before the real run (the clone's own
# `check-gate-lists` would otherwise see an unclassified recipe). ~3 s.
pristine_selftest() {
    local probe_file src rec
    local sub
    # The submodule is READ from .gitmodules, not spelled: which one does not
    # matter, only that its directory is empty in the clone. (A spelled path
    # is also what `check-store-source-readers` refuses for a store-first tree.)
    sub="$(git -C "$clone" config -f .gitmodules --get-regexp '^submodule\..*\.path$' \
           | awk 'NR == 1 { print $2 }')"
    if [ -z "$sub" ]; then
        echo "pristine-checkout SELFTEST FAILED: .gitmodules names no submodule" >&2
        exit 1
    fi
    probe_file="just/check/lanes.just"
    cp "$clone/$probe_file" "$tmp/lanes.just.orig"
    printf '\npristine-selftest-probe:\n    @[ -n "$(ls -A %s 2>/dev/null)" ]\n' "$sub" \
        >> "$clone/$probe_file"
    src=0
    run_in_clone bash scripts/build/gate-lane.sh pristine \
        -E 'test(=fast::check::pristine-selftest-probe)' \
        > "$tmp/probe.log" 2>&1 || src=$?
    cp "$tmp/lanes.just.orig" "$clone/$probe_file"
    # Non-zero is not enough: the runner also exits non-zero when it cannot RUN
    # the list, which would pass this control while proving nothing. Require the
    # planted gate's own FAIL record.
    rec=0
    nros_grep_q 'FAIL .* fast::check::pristine-selftest-probe$' "$tmp/probe.log" || rec=$?
    if [ "$rec" -ge 2 ]; then
        echo "pristine-checkout SELFTEST: could not read $tmp/probe.log" >&2
        exit 2
    fi
    # Issue 2382 — a runner that exits non-zero with NO record of the probe
    # never ran it: a lane preflight or the free-disk floor refused first. That
    # is NOT VERIFIED, not "the gate passed", and saying it passed sent the
    # reader looking for a submodule leak that did not exist. Still red: a
    # control that could not run proves nothing, and the lane after it would
    # not run either.
    if [ "$src" -ne 0 ] && [ "$rec" -ne 0 ] \
        && ! nros_grep_q 'fast::check::pristine-selftest-probe' "$tmp/probe.log" \
        && cmp -s "$tmp/lanes.just.orig" "$clone/$probe_file"; then
        echo "pristine-checkout SELFTEST NOT VERIFIED: the gate runner exited rc=$src" >&2
        echo "  without running the planted probe -- a lane preflight or the free-disk" >&2
        echo "  floor refused before any gate ran, so neither the control nor the lane" >&2
        echo "  can say anything on this host. The runner's last lines:" >&2
        tail -15 "$tmp/probe.log" | sed 's/^/    /' >&2
        exit 1
    fi
    if [ "$src" -eq 0 ] || [ "$rec" -ne 0 ] \
        || ! cmp -s "$tmp/lanes.just.orig" "$clone/$probe_file"; then
        echo "pristine-checkout SELFTEST FAILED: a gate that reads a file inside an" >&2
        echo "  uninitialised submodule passed in the clone (rc=$src), so a green" >&2
        echo "  verdict from this lane would prove nothing. Its output:" >&2
        sed 's/^/    /' "$tmp/probe.log" >&2
        exit 1
    fi
}

# GitHub #7284 -- the `pristine` lane claims `crates` (.config/gate-lanes.toml):
# the root workspace's crates in the cargo cache, which the fast tier reads
# offline (`required-features-reachable`). The clone shares this host's cargo
# cache, so the claim is provisioned the way any host's is, by `nros setup
# --crates`, from THIS checkout's CLI and against the CLONE's lock (an edited
# `Cargo.lock` in the overlay is what gets fetched). That is host provisioning,
# not provisioning the clone: no submodule, CLI or source tree is added to it.
# A no-op on a warm cache. A failure stops here by name; the lane preflight
# inside the clone would otherwise refuse the same gap less directly.
crates_rc=0
(
    # shellcheck disable=SC1091
    NROS_QUIET_ACTIVATE=1 source ./activate.sh >/dev/null 2>&1
    # shellcheck source=scripts/build/cargo.sh
    source scripts/build/cargo.sh
    # This checkout's own CLI, never another tree's found on PATH (issue 1850).
    cli="$(nros_cli_bin --checkout-only)" || {
        echo "no \`nros\` CLI built in this checkout: run \`just setup-cli\`" >&2
        exit 1
    }
    "$cli" setup --crates "$clone"
) > "$tmp/crates.log" 2>&1 || crates_rc=$?
if [ "$crates_rc" -ne 0 ]; then
    echo "pristine-checkout: could not provision the clone's \`crates\` claim" >&2
    echo "  (nros setup --crates, rc=$crates_rc). Its output:" >&2
    tail -20 "$tmp/crates.log" | sed 's/^/    /' >&2
    exit 1
fi

# The selftest runs the gate runner in the clone, and its lane preflight
# probes every claim, `crates` included, so it runs after the claim above is
# provisioned: run before it, a cold cargo cache stopped the control in the
# preflight with no gate run (the nightly's pristine-checkout step, 2026-12-21).
pristine_selftest

echo "pristine-checkout: running \`just check fast\` in a submodule-free clone of"
echo "  $(git rev-parse --short HEAD) (+ working-tree edits) at $clone"
log="$tmp/fast.log"
rc=0
run_in_clone just check fast > "$log" 2>&1 || rc=$?

# nextest's closing block carries the verdict: the Summary line and, on a
# red, each failing test's name.
sed -n '/^ *Summary \[/,$p' "$log"
if [ "$rc" -ne 0 ]; then
    echo "" >&2
    # Each failing test's own output, as nextest printed it (`FAIL [...]` plus
    # its stdout/stderr), so a red here names the gate AND says why (issue
    # 2008). Capped per record; the clone has the rest.
    if nros_grep_q '^ *FAIL \[' "$log"; then
        awk -v cap="${NROS_PRISTINE_FAIL_LINES:-60}" '
            /^ *FAIL \[/                     { on = 1; n = 0; print; next }
            /^ *(PASS|SLOW|SIGKILL|START) \[/ { on = 0 }
            /^ *Summary \[/                  { on = 0 }
            on && ++n <= cap                 { print }
            on && n == cap + 1               { print "    ... (record truncated; re-run with --keep)" }
        ' "$log" >&2
    else
        tail -40 "$log" >&2
    fi
    echo "" >&2
    echo "pristine-checkout: FAILED (rc=$rc) -- the fast tier is red in a checkout" >&2
    echo "  with no submodules, which is what \`git worktree add\` produces." >&2
    echo "  A gate whose subject lives in a submodule declares it on its recipe," >&2
    echo "  \`[group('needs:submodules')]\`, so this lane leaves it out of scope by" >&2
    echo "  name (phase-543; issues 1373, 1345, 1043). A skip here is a red too." >&2
    echo "  Re-run with --keep to inspect the clone." >&2
    exit 1
fi
echo "pristine-checkout: OK -- the fast tier is green with no submodules checked out."
