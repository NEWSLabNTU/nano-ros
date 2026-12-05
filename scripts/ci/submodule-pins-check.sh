#!/usr/bin/env bash
#
# A submodule pin may only move FORWARD.
#
# Every submodule here lives on `main` (or a dedicated branch) with linear
# history, so advancing a pin means "fast-forward to a descendant". Anything
# else — an older commit, or a commit on a different line — is either a mistake
# or a decision that needs saying out loud.
#
# WHY THIS EXISTS. On 2026-08-15 `f003d0cb1` bumped zenoh-pico to d3f0d268 with
# a message naming the fix ("Zephyr declares `socklen_t` as..."). Ninety minutes
# later `e56354410` — a 24-file commit about renumbering ISSUE IDS, whose
# message never mentions the submodule — moved the same pin back to 43ddb0ec.
# The Zephyr build fix was silently unshipped for seven hours, and nothing
# noticed until a rebase conflict surfaced it. That is the `git add -A` hazard
# CLAUDE.md already warns about, one layer down: the pointer is a FILE, a
# blanket add scoops it up, and a pointer diff looks like noise in a large
# commit.
#
# A backward move cannot be caught by reading a diff — `-Subproject commit
# d3f0d26 / +Subproject commit 43ddb0e` is two hex strings, and which one is
# newer is not visible without asking the submodule. So ask it.
#
# Usage:
#   scripts/ci/submodule-pins-check.sh [<baseline-ref> [<local-ref>]]
#     baseline defaults to `pin-baseline.sh resolve` (issue 1912: the commit
#     under test's own baseline, never main's live tip), local to HEAD.
#   The pre-push hook passes the REMOTE's actual sha as the baseline, which is
#   more precise than origin/main (that ref can be stale).
#
# Cost is proportional to pins that MOVED: an unchanged pin needs no submodule
# and no network.
#
# "CANNOT EVALUATE" IS NOT A VERDICT (issue 1043)
#
# Reading a pin's history needs that submodule's OBJECT STORE, and no lane
# checks out all twenty. `gate.yml`'s `check` job initialises exactly
# `packages/cli/third-party/play_launch` plus the `-sys` sources `nros setup`
# provisions. So a bump to any OTHER submodule used to arrive here with nothing
# to read and was reported as `CANNOT VERIFY ... fail`, with a remedy
# (`git submodule update --init <path>`) addressed to a developer who has a
# checkout. In CI nobody could act on it: the failure was UNCONDITIONAL, so the
# nuttx pin bump of issue 1034 passed `just check fast` locally and could not
# pass the required lane at all, however many times it was rebased or re-pushed.
#
# A gate that fails when it cannot evaluate is indistinguishable from a gate
# that found a defect, which is the same shape as a gate that reports OK when it
# compared nothing — the failure this script's baseline arm already fixes, in
# the other direction. So the three outcomes are now distinct:
#
#   FAIL        the ancestry was MEASURED and the move is not a fast-forward.
#   NOT VERIFIED  the objects to measure with are absent here, OR they are
#               present in a SHALLOW store whose graft cuts the history
#               between them (issue 1476 — a truncated clone answers "no
#               relation" for a related pair, and reading that as a verdict
#               turns a fast-forward into a reported REWIND). Reported per
#               path AND in the verdict line, so `OK` never overstates what was
#               checked. Never silent.
#   OK          measured, fast-forward.
#
# Escalate a skip to a failure with NROS_SUBMODULE_PINS_STRICT=1 — for a lane
# that CLAIMS to provide every submodule, where "not checked out" really is a
# defect in the lane. Do not set it on a lane that checks out a subset: that
# reinstates the unconditional failure this note exists about.
#
# Bypass for a deliberate rollback: NROS_ALLOW_SUBMODULE_REWIND=1, and say why
# in the commit message.

set -uo pipefail

# This script's own selftest builds throwaway repositories
# (`nros_submodule_pins_mutation_selftest`, below), so an inherited
# repository-local git environment (GIT_DIR and friends) would silently
# redirect that `git init` into the CALLER's repository instead of the
# fixture — the exact hazard issue 0986 is about. Cleared here because every
# git invocation below (selftest and main body alike) names its target
# explicitly.
# shellcheck source=scripts/lib/git-hook-env.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/git-hook-env.sh"
# shellcheck source=scripts/lib/git-history.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")/../lib" && pwd)/git-history.sh"
nros_clear_inherited_git_env

# shellcheck source=scripts/ci/pin-baseline.sh
. "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/pin-baseline.sh" || {
    echo "submodule-pins: cannot load scripts/ci/pin-baseline.sh — no baseline rule" >&2
    exit 2
}

# Explicit argument (the pre-push hook passes the remote's sha), then the
# workflow's export, then the ONE rule in pin-baseline.sh — the commit under
# test's own baseline, never the moving tip of main (issue 1912). When that
# cannot be named, the unresolvable-baseline arm below reports it (FATAL in CI,
# NOT CHECKED locally) — never a silent fall-back to `origin/main`, which is
# the live tip this rule exists to stop comparing against.
local_ref="${2:-HEAD}"
baseline="${1:-${NROS_SUBMODULE_PIN_BASELINE:-}}"
if [ -z "$baseline" ]; then
    baseline="$(nros_pin_baseline_resolve "$local_ref")" \
        || baseline="<no pin baseline for ${GITHUB_EVENT_NAME:-a local checkout}>"
fi
exceptions_file="${NROS_SUBMODULE_PIN_EXCEPTIONS:-docs/reference/submodule-pin-exceptions.txt}"
allowed=0

# --- selftest, on the NORMAL path (phase-395) -------------------------------
#
# This gate spent its life able to report OK without comparing anything, and a
# negative control nobody runs would not have caught that. So it runs here, and
# it exercises the exact decision that was wrong: what happens when the baseline
# cannot be resolved. It re-invokes this same script, so the selftest cannot
# drift from the shipped logic.
#
# NROS_SUBMODULE_PINS_REENTRY is a RECURSION guard, not an opt-in flag — the
# inner runs must not selftest themselves. Named for what it does, because an
# earlier spelling with SELFTEST in the name read to both check-gate-selftests
# and to a human as "this only runs when asked", which is the thing being
# forbidden.
nros_submodule_pins_selftest() {
    [ -n "${NROS_SUBMODULE_PINS_REENTRY:-}" ] && return 0
    local missing="refs/heads/__nros_selftest_absent__" rc

    NROS_SUBMODULE_PINS_REENTRY=1 GITHUB_ACTIONS=true \
        bash "$0" "$missing" >/dev/null 2>&1
    rc=$?
    if [ "$rc" -ne 1 ]; then
        echo "submodule-pins SELFTEST FAILED (got rc=$rc, want 1): an unresolvable" >&2
        echo "  baseline must be FATAL in CI. That it was not is how this gate" >&2
        echo "  passed a real pin rewind at PR stage while comparing nothing." >&2
        exit 1
    fi

    NROS_SUBMODULE_PINS_REENTRY=1 GITHUB_ACTIONS= CI= \
        bash "$0" "$missing" >/dev/null 2>&1
    rc=$?
    if [ "$rc" -ne 0 ]; then
        echo "submodule-pins SELFTEST FAILED (got rc=$rc, want 0): a fresh LOCAL" >&2
        echo "  clone with no origin/main must still be able to run the fast tier." >&2
        exit 1
    fi

    nros_submodule_pins_mutation_selftest
    nros_submodule_pins_baseline_selftest
}

# Issue 1912, on a CONSTRUCTED repo (issue 1465: a gate asserts only on a
# repository it built). The superseded-commit race, both directions:
#
#   S0 pins sub@old · S1 moves NO pin (the commit under test) · S2 bumps
#   sub@old -> sub@new and is `origin/main` (main moved on while S1's gate
#   was queued) · S3 pins sub@old again on top of S2 (a REAL rewind).
#
# Checking S1 against the live tip S2 is the bug: REWIND for a commit that
# touched nothing. That arm is kept as the fixture's own control — if it stops
# saying REWIND the fixture no longer reproduces the race and the two "no
# REWIND" assertions below would be vacuous.
nros_submodule_pins_baseline_selftest() {
    local tmp super sub self ev s0 s1 s2 s3 out rc
    command -v mktemp >/dev/null 2>&1 || return 0
    self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
    tmp="$(mktemp -d 2>/dev/null)" || return 0
    super="$tmp/super"
    sub="$super/sub"
    (
        set -e
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        export GIT_AUTHOR_NAME=nros GIT_AUTHOR_EMAIL=nros@invalid
        export GIT_COMMITTER_NAME=nros GIT_COMMITTER_EMAIL=nros@invalid
        git init -q "$super"
        git init -q "$sub"
        git -C "$sub" commit -q --allow-empty -m "sub: older"
        git -C "$sub" rev-parse HEAD > "$tmp/old"
        git -C "$sub" commit -q --allow-empty -m "sub: newer"
        git -C "$sub" rev-parse HEAD > "$tmp/new"
        git -C "$super" update-index --add --cacheinfo "160000,$(cat "$tmp/old"),sub"
        git -C "$super" commit -q -m "S0 pin older"
        git -C "$super" rev-parse HEAD > "$tmp/s0"
        git -C "$super" commit -q --allow-empty -m "S1 moves no pin"
        git -C "$super" rev-parse HEAD > "$tmp/s1"
        git -C "$super" update-index --add --cacheinfo "160000,$(cat "$tmp/new"),sub"
        git -C "$super" commit -q -m "S2 pin newer"
        git -C "$super" rev-parse HEAD > "$tmp/s2"
        git -C "$super" update-index --add --cacheinfo "160000,$(cat "$tmp/old"),sub"
        git -C "$super" commit -q -m "S3 pin older again (rewind)"
        git -C "$super" rev-parse HEAD > "$tmp/s3"
        git -C "$super" update-ref refs/remotes/origin/main "$(cat "$tmp/s2")"
        git -C "$super" checkout -q --detach "$(cat "$tmp/s1")"
    ) >"$tmp/build.log" 2>&1 || {
        echo "submodule-pins SELFTEST FAILED: could not build the issue-1912 fixture" >&2
        sed 's/^/    /' "$tmp/build.log" >&2
        rm -rf "$tmp"
        exit 1
    }
    s0="$(cat "$tmp/s0")"; s1="$(cat "$tmp/s1")"
    s2="$(cat "$tmp/s2")"; s3="$(cat "$tmp/s3")"
    ev="$tmp/event.json"

    # $1 = label, $2 = expected "rc:REWIND|rc:clean", $3.. = env for the run
    _pins_baseline_case() {
        local label="$1" want="$2" got; shift 2
        out="$(cd "$super" && env -u NROS_SUBMODULE_PIN_BASELINE -u GITHUB_EVENT_NAME \
               -u GITHUB_EVENT_PATH -u GITHUB_ACTIONS -u CI \
               NROS_SUBMODULE_PINS_REENTRY=1 NROS_ALLOW_SUBMODULE_REWIND=0 \
               NROS_SUBMODULE_PINS_STRICT= NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
               "$@" bash "$self" 2>&1)"
        rc=$?
        # `clean` means COMPARED and found nothing: an unresolvable baseline
        # also exits 0 locally (NOT CHECKED), and must not pass for clean.
        case "$out" in
            *REWIND*) got="$rc:REWIND" ;;
            *"does not resolve"*) got="$rc:unresolved" ;;
            *"submodule-pins: OK"*) got="$rc:clean" ;;
            *) got="$rc:other" ;;
        esac
        [ "$got" = "$want" ] && return 0
        echo "submodule-pins SELFTEST FAILED (issue 1912): $label" >&2
        echo "  got $got, want $want" >&2
        echo "$out" | sed 's/^/    /' >&2
        rm -rf "$tmp"
        exit 1
    }

    # Control: the live tip as baseline reproduces the race.
    _pins_baseline_case "control: live origin/main must read S1 as REWIND" \
        "1:REWIND" NROS_SUBMODULE_PIN_BASELINE=origin/main
    # Local default: the branch point, so S1 moved nothing.
    _pins_baseline_case "local default (merge-base) must not call S1 a REWIND" \
        "0:clean"
    # Push event: `before` is S0, the commit S1's push replaced.
    printf '{"before":"%s","after":"%s"}\n' "$s0" "$s1" > "$ev"
    _pins_baseline_case "push event (before=S0) must not call S1 a REWIND" \
        "0:clean" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=push GITHUB_EVENT_PATH="$ev"
    # merge_group / pull_request: the base named in the payload (S0 here).
    # The payload carries a NEWER sha in the fields a wrong arm would read,
    # so reading the wrong one is a REWIND, not a coincidental pass.
    printf '{"before":"%s","after":"%s","merge_group":{"base_sha":"%s","head_sha":"%s"},"pull_request":{"base":{"sha":"%s"},"head":{"sha":"%s"}}}\n' \
        "$s2" "$s1" "$s0" "$s2" "$s0" "$s2" > "$ev"
    _pins_baseline_case "merge_group (base_sha=S0) must not call S1 a REWIND" \
        "0:clean" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=merge_group GITHUB_EVENT_PATH="$ev"
    _pins_baseline_case "pull_request (base.sha=S0) must not call S1 a REWIND" \
        "0:clean" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=pull_request GITHUB_EVENT_PATH="$ev"
    # A payload that names no base must be FATAL in CI as an unresolvable
    # baseline (rc 1, no REWIND) — never a quiet fall-back to the live tip,
    # which would turn it back into the false REWIND above.
    printf '{}\n' > "$tmp/empty.json"
    _pins_baseline_case "merge_group with no base_sha must fail as UNRESOLVED, not REWIND" \
        "1:unresolved" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=merge_group GITHUB_EVENT_PATH="$tmp/empty.json"
    # schedule / dispatch: the tested commit's first parent.
    _pins_baseline_case "dispatch (first parent) must not call S1 a REWIND" \
        "0:clean" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=workflow_dispatch GITHUB_EVENT_PATH="$ev"

    # The REAL rewind still fails, down every arm.
    git -C "$super" checkout -q --detach "$s3" 2>/dev/null
    printf '{"before":"%s","after":"%s","merge_group":{"base_sha":"%s"},"pull_request":{"base":{"sha":"%s"}}}\n' \
        "$s2" "$s3" "$s2" "$s2" > "$ev"
    _pins_baseline_case "push event: a real rewind must still FAIL" \
        "1:REWIND" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=push GITHUB_EVENT_PATH="$ev"
    _pins_baseline_case "merge_group: a real rewind must still FAIL" \
        "1:REWIND" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=merge_group GITHUB_EVENT_PATH="$ev"
    _pins_baseline_case "pull_request: a real rewind must still FAIL" \
        "1:REWIND" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=pull_request GITHUB_EVENT_PATH="$ev"
    _pins_baseline_case "dispatch (first parent): a real rewind must still FAIL" \
        "1:REWIND" GITHUB_ACTIONS=true GITHUB_EVENT_NAME=workflow_dispatch GITHUB_EVENT_PATH="$ev"
    # S3 is built ON origin/main (S2), so the branch point is S2 itself.
    _pins_baseline_case "local default: a real rewind on top of main must still FAIL" \
        "1:REWIND"

    rm -rf "$tmp"
}

# The two directions of issue 1043, on a CONSTRUCTED repo.
#
# Making "cannot evaluate" a skip is a coverage LOSS if it also swallows a real
# rewind, and no gate in this repo has ever been able to demonstrate its own red
# on the pin-ancestry path — the 2026-08-15 zenoh-pico rewind was found by a
# human, and issue 1043 was found by a pin bump. So both mutations run here, on
# the normal path, for the reason `check-gate-selftests` exists: a negative
# control nobody runs decays into a comment.
#
# The fixture is a throwaway superproject whose gitlink is written with
# `update-index --cacheinfo` — no clone, no network, no `git submodule add`.
# Measured cost: ~120 ms for both mutations.
nros_submodule_pins_mutation_selftest() {
    local tmp super sub self out rc
    command -v mktemp >/dev/null 2>&1 || return 0
    # The mutations run with cwd INSIDE the fixture, so `$0` (relative, as
    # `just` and the pre-push hook spell it) would not resolve there. Absolute
    # it once. Getting this wrong is not silent — the selftest reported
    # `rc=127 ... No such file or directory` rather than passing.
    self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
    tmp="$(mktemp -d 2>/dev/null)" || return 0
    super="$tmp/super"
    sub="$super/sub"

    (
        set -e
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        export GIT_AUTHOR_NAME=nros GIT_AUTHOR_EMAIL=nros@invalid
        export GIT_COMMITTER_NAME=nros GIT_COMMITTER_EMAIL=nros@invalid
        git init -q "$super"
        git init -q "$sub"
        git -C "$sub" commit -q --allow-empty -m "sub: older"
        git -C "$sub" rev-parse HEAD > "$tmp/old"
        git -C "$sub" commit -q --allow-empty -m "sub: newer"
        git -C "$sub" rev-parse HEAD > "$tmp/new"
        # Baseline commit pins the NEWER sha, head commit pins the OLDER one:
        # a rewind, the exact move this gate exists to refuse.
        git -C "$super" update-index --add --cacheinfo "160000,$(cat "$tmp/new"),sub"
        git -C "$super" commit -q -m "pin newer"
        git -C "$super" update-index --add --cacheinfo "160000,$(cat "$tmp/old"),sub"
        git -C "$super" commit -q -m "pin older (rewind)"
    ) >"$tmp/build.log" 2>&1 || {
        # LOUD, not `return 0`. A selftest that skips itself when its fixture
        # fails to build is the silent-skip shape this whole gate is about; it
        # would report OK for a mutation it never ran.
        echo "submodule-pins SELFTEST FAILED: could not build the fixture repo" >&2
        sed 's/^/    /' "$tmp/build.log" >&2
        rm -rf "$tmp"
        exit 1
    }

    # Mutation 1 — the submodule IS readable and the pin moved BACKWARD.
    # Must still FAIL, and say REWIND.
    out="$(cd "$super" && NROS_SUBMODULE_PINS_REENTRY=1 NROS_ALLOW_SUBMODULE_REWIND=0 \
           NROS_SUBMODULE_PINS_STRICT= NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
           bash "$self" HEAD~1 HEAD 2>&1)"
    rc=$?
    case "$rc:$out" in
        1:*REWIND*) ;;
        *)
            echo "submodule-pins SELFTEST FAILED: a readable REWIND must fail" >&2
            echo "  (got rc=$rc, want 1 with 'REWIND'). Making 'cannot evaluate'" >&2
            echo "  a skip must not also swallow a measured backward move." >&2
            echo "$out" | sed 's/^/    /' >&2
            rm -rf "$tmp"
            exit 1
            ;;
    esac

    # Mutation 2 — the SAME rewind with the submodule not checked out. Must
    # SKIP (rc=0) and SAY it skipped: this is issue 1043's case, and a silent
    # pass here would be the defect one level down.
    mv "$sub/.git" "$tmp/sub-git-away"
    out="$(cd "$super" && NROS_SUBMODULE_PINS_REENTRY=1 NROS_SUBMODULE_PINS_STRICT= \
           NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
           bash "$self" HEAD~1 HEAD 2>&1)"
    rc=$?
    case "$rc:$out" in
        0:*"NOT VERIFIED"*) ;;
        *)
            echo "submodule-pins SELFTEST FAILED: an ABSENT submodule must skip" >&2
            echo "  and report it (got rc=$rc, want 0 with 'NOT VERIFIED'). A gate" >&2
            echo "  that fails when it cannot evaluate is issue 1043; one that" >&2
            echo "  passes silently is worse." >&2
            echo "$out" | sed 's/^/    /' >&2
            rm -rf "$tmp"
            exit 1
            ;;
    esac

    # Mutation 3 — issue 1476's arm. The SAME rewind, with a store that HOLDS
    # both commits and has the history between them cut. Mutation 2 covers the
    # objects being absent; this one covers the harder case, where they resolve
    # and `merge-base` still answers no. It must report NOT VERIFIED, because
    # calling it a REWIND is a verdict the clone cannot support — that is the
    # mistake `check-roadmap-commit-refs` made about main.
    (
        set -e
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        git -C "$tmp/sub-git-away" --work-tree="$tmp" branch -f old "$(cat "$tmp/old")"
        git -C "$tmp/sub-git-away" --work-tree="$tmp" branch -f new "$(cat "$tmp/new")"
        git init -q "$sub"
        git -C "$sub" remote add origin "file://$tmp/sub-git-away"
        git -C "$sub" fetch -q --depth 1 origin "refs/heads/old:refs/heads/old"
        git -C "$sub" fetch -q --depth 1 origin "refs/heads/new:refs/heads/new"
        git -C "$sub" checkout -q --detach new
    ) >"$tmp/shallow.log" 2>&1 || {
        echo "submodule-pins SELFTEST FAILED: could not build the SHALLOW fixture" >&2
        sed 's/^/    /' "$tmp/shallow.log" >&2
        rm -rf "$tmp"
        exit 1
    }
    out="$(cd "$super" && NROS_SUBMODULE_PINS_REENTRY=1 NROS_ALLOW_SUBMODULE_REWIND=0 \
           NROS_SUBMODULE_PINS_STRICT= NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
           bash "$self" HEAD~1 HEAD 2>&1)"
    rc=$?
    case "$rc:$out" in
        0:*"NOT VERIFIED"*) ;;
        *)
            echo "submodule-pins SELFTEST FAILED: a SHALLOW store that holds both" >&2
            echo "  pins must skip and report it (got rc=$rc, want 0 with 'NOT" >&2
            echo "  VERIFIED'). A graft answers 'no relation' for a related pair," >&2
            echo "  and reading that as a measurement is issue 1476." >&2
            echo "$out" | sed 's/^/    /' >&2
            rm -rf "$tmp"
            exit 1
            ;;
    esac

    # Mutations 4 and 5 — issue 3031. A gate host that never initialised the
    # submodule: no store at all. The lane's provisioning step
    # (`pin-baseline.sh provide-moved`, run by `just ci gate`) must hand the
    # check what it needs to give a VERDICT both ways: a fast-forward is OK
    # and a rewind is still a REWIND. A provider that fetched nothing would
    # leave both at NOT VERIFIED, which the gate harness fails.
    local up mv_super mv_super2
    up="$tmp/upstream"
    mv_super="$tmp/moved"
    mv_super2="$tmp/moved-rewind"
    (
        set -e
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        export GIT_AUTHOR_NAME=nros GIT_AUTHOR_EMAIL=nros@invalid
        export GIT_COMMITTER_NAME=nros GIT_COMMITTER_EMAIL=nros@invalid
        git init -q "$up"
        git -C "$up" commit -q --allow-empty -m "sub: older"
        git -C "$up" rev-parse HEAD > "$tmp/mv-old"
        git -C "$up" commit -q --allow-empty -m "sub: newer"
        git -C "$up" rev-parse HEAD > "$tmp/mv-new"
        git init -q "$mv_super"
        printf '[submodule "sub"]\n\tpath = sub\n\turl = file://%s\n' "$up" > "$mv_super/.gitmodules"
        git -C "$mv_super" add .gitmodules
        git -C "$mv_super" update-index --add --cacheinfo "160000,$(cat "$tmp/mv-old"),sub"
        git -C "$mv_super" commit -q -m "pin older"
        git -C "$mv_super" update-index --add --cacheinfo "160000,$(cat "$tmp/mv-new"),sub"
        git -C "$mv_super" commit -q -m "pin newer (fast-forward)"
        git -C "$mv_super" update-index --add --cacheinfo "160000,$(cat "$tmp/mv-old"),sub"
        git -C "$mv_super" commit -q -m "pin older (rewind)"
        git clone -q --no-recurse-submodules "$mv_super" "$mv_super2"
        git -C "$mv_super" checkout -q --detach HEAD~1
        test ! -e "$mv_super/sub/.git" && test ! -e "$mv_super2/sub/.git"
    ) >"$tmp/moved.log" 2>&1 || {
        echo "submodule-pins SELFTEST FAILED: could not build the moved-pin fixture" >&2
        sed 's/^/    /' "$tmp/moved.log" >&2
        rm -rf "$tmp"
        exit 1
    }
    local provider label dir want_rc want_word
    provider="$(dirname "$self")/pin-baseline.sh"
    for label in fast-forward rewind; do
        if [ "$label" = fast-forward ]; then
            dir="$mv_super" want_rc=0 want_word="(1 pin(s) moved — 1 verified fast-forward)"
        else
            dir="$mv_super2" want_rc=1 want_word=REWIND
        fi
        out="$(cd "$dir" \
               && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null \
                  GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=protocol.file.allow GIT_CONFIG_VALUE_0=always \
                  NROS_SUBMODULE_PIN_BASELINE=HEAD~1 bash "$provider" provide-moved 2>&1 \
               && NROS_SUBMODULE_PINS_REENTRY=1 NROS_ALLOW_SUBMODULE_REWIND=0 \
                  NROS_SUBMODULE_PINS_STRICT= NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
                  bash "$self" HEAD~1 HEAD 2>&1)"
        rc=$?
        case "$rc:$out" in
            "$want_rc":*"$want_word"*) ;;
            *)
                echo "submodule-pins SELFTEST FAILED: with no store for the submodule," >&2
                echo "  \`pin-baseline.sh provide-moved\` then this check must give the" >&2
                echo "  $label a verdict (got rc=$rc, want $want_rc with '$want_word')." >&2
                echo "  Without one, \`just ci gate\` fails a correct pin move (issue 3031)." >&2
                echo "$out" | sed 's/^/    /' >&2
                rm -rf "$tmp"
                exit 1
                ;;
        esac
    done

    # Mutation 6 — the xrce agent pin move that filed issue 3031. The store exists but was cloned from the OLD
    # URL, and the change moves the pin onto a fork commit that URL never had.
    # A fetch from the store's own remote cannot find it; the provider must
    # fetch it from the URL the commit under test names.
    local fork mv_super3
    fork="$tmp/fork"
    mv_super3="$tmp/moved-fork"
    (
        set -e
        export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=protocol.file.allow GIT_CONFIG_VALUE_0=always
        export GIT_AUTHOR_NAME=nros GIT_AUTHOR_EMAIL=nros@invalid
        export GIT_COMMITTER_NAME=nros GIT_COMMITTER_EMAIL=nros@invalid
        git clone -q "$up" "$fork"
        git -C "$fork" commit -q --allow-empty -m "fork: our patch"
        git -C "$fork" rev-parse HEAD > "$tmp/mv-fork"
        git init -q "$mv_super3"
        printf '[submodule "sub"]\n\tpath = sub\n\turl = file://%s\n' "$up" > "$mv_super3/.gitmodules"
        git -C "$mv_super3" add .gitmodules
        git -C "$mv_super3" update-index --add --cacheinfo "160000,$(cat "$tmp/mv-new"),sub"
        git -C "$mv_super3" commit -q -m "pin upstream"
        git -C "$mv_super3" submodule update -q --init
        printf '[submodule "sub"]\n\tpath = sub\n\turl = file://%s\n' "$fork" > "$mv_super3/.gitmodules"
        git -C "$mv_super3" add .gitmodules
        git -C "$mv_super3" update-index --add --cacheinfo "160000,$(cat "$tmp/mv-fork"),sub"
        git -C "$mv_super3" commit -q -m "pin the fork"
        ! git -C "$mv_super3/sub" cat-file -e "$(cat "$tmp/mv-fork")^{commit}"
    ) >"$tmp/fork.log" 2>&1 || {
        echo "submodule-pins SELFTEST FAILED: could not build the fork-URL fixture" >&2
        sed 's/^/    /' "$tmp/fork.log" >&2
        rm -rf "$tmp"
        exit 1
    }
    out="$(cd "$mv_super3" \
           && GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null \
              GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=protocol.file.allow GIT_CONFIG_VALUE_0=always \
              NROS_SUBMODULE_PIN_BASELINE=HEAD~1 bash "$provider" provide-moved 2>&1 \
           && NROS_SUBMODULE_PINS_REENTRY=1 NROS_ALLOW_SUBMODULE_REWIND=0 \
              NROS_SUBMODULE_PINS_STRICT= NROS_SUBMODULE_PIN_EXCEPTIONS=/dev/null \
              bash "$self" HEAD~1 HEAD 2>&1)"
    rc=$?
    case "$rc:$out" in
        "0:"*"(1 pin(s) moved — 1 verified fast-forward)"*) ;;
        *)
            echo "submodule-pins SELFTEST FAILED: a pin moved onto a fork commit the" >&2
            echo "  store's own URL lacks must still get a verdict, fetched from the URL" >&2
            echo "  the commit under test names (got rc=$rc, want 0 with '1 verified" >&2
            echo "  fast-forward'). Issue 3031." >&2
            echo "$out" | sed 's/^/    /' >&2
            rm -rf "$tmp"
            exit 1
            ;;
    esac

    rm -rf "$tmp"
}
nros_submodule_pins_selftest

repo_root="$(git rev-parse --show-toplevel)"
cd "$repo_root" || exit 2

if ! git rev-parse --verify --quiet "$baseline^{commit}" >/dev/null; then
    # A gate that cannot check must SAY SO, not report OK.
    #
    # `actions/checkout` is shallow by default, so on a pull request
    # `origin/main` usually does not exist — and this branch used to `exit 0`.
    # The gate therefore ran on every PR and compared NOTHING, for as long as it
    # had existed. Measured: a real play_launch pin rewind reached a pushed
    # branch and was caught only by a LOCAL run.
    #
    # gate.yml already documents this exact trap for a sibling check:
    # "the base ref is usually absent and the diff would fail — which the
    # fail-safe would turn into code=true forever, i.e. safe but never actually
    # firing". Same trap, different gate.
    #
    # Locally the skip is still right: a fresh clone genuinely has nothing to
    # compare against, and refusing to run the fast tier there helps nobody.
    if [ -n "${GITHUB_ACTIONS:-}${CI:-}" ]; then
        echo "submodule-pins: FAILED — baseline '$baseline' does not resolve, in CI." >&2
        echo "" >&2
        echo "  This gate is NETWORK-FREE by the check-fast contract, so it cannot" >&2
        echo "  fetch the base itself. The workflow must provide it before" >&2
        echo "  \`just check fast\`, with the step every gate.yml job uses:" >&2
        echo "" >&2
        echo "    bash scripts/ci/pin-baseline.sh provide" >&2
        echo "" >&2
        echo "  or pass one via \$NROS_SUBMODULE_PIN_BASELINE. Failing instead of" >&2
        echo "  skipping is deliberate: a silent skip here is indistinguishable" >&2
        echo "  from a green check." >&2
        exit 1
    fi
    echo "submodule-pins: NOT CHECKED — baseline '$baseline' does not resolve." >&2
    echo "  (a fresh LOCAL clone with no origin/main yet; nothing to compare" >&2
    echo "   against. In CI this is a FAILURE, not a skip.)" >&2
    exit 0
fi

# Issue 2442 — the baseline's TREE must be here too, and asking must not
# fetch it. CI's history is `--filter=tree:0 --unshallow`: the commit resolves
# above, and `ls-tree -r` of it would then fetch every subtree from the
# network one at a time. `pin-baseline.sh provide` fetches the tree; this is
# the same precondition, stated for the tree.
if ! nros_git_tree_present "$baseline"; then
    if [ -n "${GITHUB_ACTIONS:-}${CI:-}" ]; then
        echo "submodule-pins: FAILED — the tree of baseline '$baseline' is not in" >&2
        echo "  this clone, in CI. \`bash scripts/ci/pin-baseline.sh provide\` fetches" >&2
        echo "  it; it must run before \`just check fast\`." >&2
        exit 1
    fi
    echo "submodule-pins: NOT CHECKED — the tree of baseline '$baseline' is not in" >&2
    echo "  this clone (a partial clone; reading it would fetch it object by object)." >&2
    exit 0
fi

# `<mode> <type> <sha>\t<path>` for every gitlink, at one commit. Bounded
# (issue 2442); a read that fails or runs out of time is not an empty pin set.
pins_at() {
    local out
    out="$(nros_git_history_run "$NROS_GIT_HISTORY_TIMEOUT_S" ls-tree -r "$1" 2>/dev/null)" \
        || return 1
    awk '$2 == "commit" { print $4 "\t" $3 }' <<<"$out"
}

if ! baseline_pins="$(pins_at "$baseline")" || ! local_pins="$(pins_at "$local_ref")"; then
    echo "submodule-pins: FAILED — could not read the gitlinks at '$baseline' or" >&2
    echo "  '$local_ref' within ${NROS_GIT_HISTORY_TIMEOUT_S} s; nothing was compared." >&2
    exit 1
fi

# The object store to ask about a submodule's history, or nothing.
#
# `$path/.git` is the usual answer and NOT the only one: `git submodule deinit`
# — and an `--init` that half-finished — removes the WORKTREE and leaves the
# objects at `.git/modules/<name>`. Asking only about the worktree calls a
# perfectly readable history absent, which turns a verdict this gate COULD give
# into a skip. So resolve the store, not the checkout.
#
# BOTH admin dirs, per-worktree FIRST — issue 1336.
#
# This asked `--git-common-dir` only, on the stated reasoning that "in a linked
# WORKTREE `--git-dir` is `.git/worktrees/<wt>`, which has no `modules/`". That
# is measurably false: a submodule initialised inside a worktree keeps its store
# under THAT worktree's admin dir, and `packages/cli/third-party/play_launch`'s
# gitlink here reads `gitdir: …/.git/worktrees/<wt>/modules/packages/cli/
# third-party/play_launch`. Both `<wt>/modules/<name>` and `<common>/modules/
# <name>` exist on this host and they are DIFFERENT object stores, so the
# common-dir-only spelling answered with the MAIN checkout's history for a
# submodule deinit'd in a worktree — or found nothing and downgraded a verdict
# to a skip, which is the outcome this function exists to avoid. Agents work in
# worktrees, so the wrong spelling was wrong exactly where it is used most.
submodule_git_dir() {
    local path="$1" name dir modules
    if [ -e "$path/.git" ]; then
        git -C "$path" rev-parse --absolute-git-dir 2>/dev/null && return 0
    fi
    name="$(git config -f .gitmodules --get-regexp '^submodule\..*\.path$' 2>/dev/null \
            | awk -v p="$path" '$2 == p { print $1 }' \
            | sed -e 's/^submodule\.//' -e 's/\.path$//' | head -1)"
    [ -n "$name" ] || name="$path"
    # Per-worktree before common: in a main checkout the two are the same
    # directory, so the order only matters where it is load-bearing.
    for dir in \
        "$(git rev-parse --path-format=absolute --git-dir 2>/dev/null)" \
        "$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)"
    do
        [ -n "$dir" ] || continue
        modules="$dir/modules/$name"
        if [ -d "$modules" ]; then
            printf '%s\n' "$modules"
            return 0
        fi
    done
    return 1
}

# A narrowing has to reach the LANE's summary, not just this gate's stdout.
#
# The gate harness (nextest) discards the output of every gate that exits 0 and
# prints only failures, so a `NOT VERIFIED` line on the happy path is invisible
# in the lane that runs on every push — which would make this fix a silent skip,
# the exact defect issue 0650 removed from the other six gates. The ledger is
# the SHARED spelling for "this green is narrower than it looks" (check-skip.sh,
# read by both the serial and the parallel closing lines), so use it rather than
# inventing a second one.
#
# Not during the selftest: those runs are re-entrant and their cwd is a
# throwaway fixture, so their narrowing is not this checkout's.
record_narrowing() {
    local reason="$1" lib="$repo_root/scripts/build/check-skip.sh"
    [ -z "${NROS_SUBMODULE_PINS_REENTRY:-}" ] || return 0
    [ -f "$lib" ] || return 0
    # shellcheck source=scripts/build/check-skip.sh
    . "$lib" 2>/dev/null || return 0
    command -v nros_check_skip >/dev/null 2>&1 || return 0
    nros_check_skip submodule-pins "$reason" || true
}

# A pin move this checkout has no way to evaluate. NOT a verdict — see the
# header. Loud per path, counted, and repeated in the summary line.
unverifiable() {
    local path="$1" old="$2" new="$3"
    unverified=$((unverified + 1))
    unverified_paths="${unverified_paths}${unverified_paths:+ }${path}"
    echo "submodule-pins: NOT VERIFIED $path" >&2
    echo "    the pin moved ${old:0:12} -> ${new:0:12}; this checkout cannot read" >&2
    echo "    that submodule's history, so the move was NOT evaluated either way." >&2
}

fail=0
moved=0
verified=0
unverified=0
unverified_paths=""

while IFS=$'\t' read -r path new_sha; do
    [ -n "${path:-}" ] || continue
    old_sha="$(printf '%s\n' "$baseline_pins" | awk -F'\t' -v p="$path" '$1 == p { print $2 }')"

    # New submodule, or unchanged: nothing to prove.
    [ -z "$old_sha" ] && continue
    [ "$old_sha" = "$new_sha" ] && continue

    moved=$((moved + 1))

    # A rebased fork patch line is deliberately not a descendant of the old pin,
    # and the only bypass used to be an environment variable NOTHING IN CI CAN
    # SET -- so a correct pin passed locally and could never pass the merge
    # queue. An allowlist row names the exact path and both shas, so it expires
    # as soon as either moves; the variable stays for the interactive case.
    #
    # This runs BEFORE the object-availability checks below, deliberately. After
    # a force-push the OLD commit is no longer reachable from the branch, so a
    # CI clone cannot fetch it however deep it digs, and the comparison that
    # needs it can never run -- `CANNOT VERIFY`, not `DIVERGED`. A row is a
    # human asserting the relationship, which is exactly the evidence that the
    # unreachable object would have provided, so requiring both is requiring the
    # impossible.
    if [ -f "$exceptions_file" ] \
       && grep -qE "^[[:space:]]*${path}[[:space:]]+${old_sha}[[:space:]]+${new_sha}[[:space:]]" \
                "$exceptions_file"; then
        reason="$(grep -E "^[[:space:]]*${path}[[:space:]]+${old_sha}[[:space:]]+${new_sha}[[:space:]]" \
                       "$exceptions_file" | head -1 | cut -d' ' -f4-)"
        echo "submodule-pins: $path — non-fast-forward ALLOWED by" >&2
        echo "  ${exceptions_file}: ${reason}" >&2
        allowed=$((allowed + 1))
        continue
    fi

    # NOT initialised here. This is the issue-1043 case and it is NOT a verdict
    # about the pin: no lane checks out every submodule, so the old `fail=1`
    # was unconditional for anything outside the small set gate.yml initialises.
    if ! store="$(submodule_git_dir "$path")"; then
        unverifiable "$path" "$old_sha" "$new_sha"
        if [ -n "${GITHUB_ACTIONS:-}${CI:-}" ]; then
            echo "    THIS LANE does not check out $path. gate.yml's" >&2
            echo "    'Init submodules whose pin moved (commits only)' step exists to" >&2
            echo "    provide it; if you are reading this in CI, that step did not run" >&2
            echo "    or could not fetch. Nothing you can push fixes it from the" >&2
            echo "    branch — the LANE has to hand the objects over." >&2
        else
            echo "    Run \`bash scripts/ci/pin-baseline.sh provide-moved\` (what" >&2
            echo "    \`just ci gate\` runs first, issue 3031) to turn this skip into" >&2
            echo "    a verdict; the pin is unchecked until you do." >&2
        fi
        continue
    fi

    # Both commits must be present locally to compare them. A pin that moved
    # forward normally has them; fetch once if not (the sha may live only on the
    # remote when someone else advanced it).
    for sha in "$old_sha" "$new_sha"; do
        if ! git --git-dir="$store" cat-file -e "${sha}^{commit}" 2>/dev/null; then
            git --git-dir="$store" fetch --quiet --all 2>/dev/null || true
            break
        fi
    done

    for sha in "$old_sha" "$new_sha"; do
        if ! git --git-dir="$store" cat-file -e "${sha}^{commit}" 2>/dev/null; then
            # Same class as the arm above: the objects are absent, so the
            # ancestry was not measured. Both causes below are OTHER gates' or
            # the LANE's to answer, and neither is evidence about this move.
            unverifiable "$path" "$old_sha" "$new_sha"
            echo "    commit ${sha:0:12} is not in the submodule's object store, even" >&2
            echo "    after a fetch. Two causes, neither established here:" >&2
            echo "" >&2
            echo "    1. The commit was never pushed. A pin nobody can resolve" >&2
            echo "       clones as a broken tree; push it FIRST, then bump the" >&2
            echo "       pointer. \`check submodule-commits-reachable\` is the gate" >&2
            echo "       that asks the remote, and it FAILS on this — which is why" >&2
            echo "       this arm does not have to." >&2
            echo "" >&2
            echo "    2. The submodule is a SHALLOW clone, so the baseline commit" >&2
            echo "       (the one before the tip) is simply absent. This is the" >&2
            echo "       usual case in CI, and it is not your pin's fault. The" >&2
            echo "       fetch above cannot help: \`git fetch --all\` does not" >&2
            echo "       deepen a shallow clone. check-fast is network-free by" >&2
            echo "       contract, so the WORKFLOW must provide the objects --" >&2
            echo "       see the 'Fetch submodule history' step in gate.yml." >&2
            continue 2
        fi
    done

    if [ "$(nros_git_ancestry "$old_sha" "$new_sha" --git-dir="$store")" = yes ]; then
        verified=$((verified + 1))
        continue  # fast-forward: the sanctioned move
    fi

    # Both objects are here and neither contains the other — which is a
    # MEASUREMENT only where the history is complete. A shallow store grafts
    # its tip parentless, so it answers no in both directions for a pair that
    # is related, and the arms below would then call a legitimate
    # fast-forward a REWIND or a fork. Same class as the absent-object arm
    # above, one step further in: there the objects are missing, here the path
    # between them is. Issue 1476 is what this costs when it is not checked.
    if nros_git_history_truncated --git-dir="$store"; then
        unverifiable "$path" "$old_sha" "$new_sha"
        echo "    both commits are present, but this submodule's clone is SHALLOW:" >&2
        echo "    its graft cuts the history BETWEEN them, so \`merge-base" >&2
        echo "    --is-ancestor\` reports no relation for a pair that may well be a" >&2
        echo "    fast-forward. Deepen the store to get a verdict:" >&2
        echo "      git --git-dir=$store fetch --unshallow" >&2
        continue
    fi


    # Not an ancestor. Say WHICH kind of wrong it is — a rewind and a fork need
    # different fixes, and the diff looks identical for both.
    if [ "$(nros_git_ancestry "$new_sha" "$old_sha" --git-dir="$store")" = yes ]; then
        kind="REWIND — the new pin is an ANCESTOR of the old one"
        remedy="If you meant to keep the newer commit, restore it:
        git -C $path checkout $old_sha && git add $path"
    else
        kind="DIVERGED — neither pin contains the other"
        remedy="Rebase the submodule work onto its branch so the move is a
        fast-forward, then re-add the pointer. Merges are not used here."
    fi

    subject="$(git --git-dir="$store" log -1 --format='%s' "$old_sha" 2>/dev/null)"
    echo "submodule-pins: $path" >&2
    echo "    $kind" >&2
    echo "      was: ${old_sha:0:12}  $subject" >&2
    echo "      now: ${new_sha:0:12}  $(git --git-dir="$store" log -1 --format='%s' "$new_sha" 2>/dev/null)" >&2
    echo "    $remedy" >&2
    fail=1
done <<< "$local_pins"

# A lane that CLAIMS to provide every submodule can ask for the old behaviour —
# there, "not checked out" really is the lane's defect. Opt-in, because the
# default must not be the unconditional failure of issue 1043.
if [ "$unverified" -ne 0 ] && [ "${NROS_SUBMODULE_PINS_STRICT:-0}" = "1" ]; then
    echo "" >&2
    echo "submodule-pins: FAILED — NROS_SUBMODULE_PINS_STRICT=1 and $unverified moved" >&2
    echo "  pin(s) could not be evaluated here: $unverified_paths" >&2
    echo "  Initialise them, or drop the strict flag on a lane that checks out a" >&2
    echo "  SUBSET of the submodules." >&2
    exit 1
fi

if [ "$fail" -ne 0 ]; then
    if [ "${NROS_ALLOW_SUBMODULE_REWIND:-0}" = "1" ]; then
        echo "" >&2
        echo "submodule-pins: OVERRIDDEN by NROS_ALLOW_SUBMODULE_REWIND=1 — say why in" >&2
        echo "  the commit message, or the next reader will assume it was an accident." >&2
        exit 0
    fi
    echo "" >&2
    echo "  A pin moving backward silently unships whatever the skipped commits fixed." >&2
    echo "  Deliberate rollback: NROS_ALLOW_SUBMODULE_REWIND=1 (and say why)." >&2
    exit 1
fi

# The verdict line states the NARROWING, not just the outcome. `OK (2 pins
# moved)` after skipping one of them claims a check that did not happen — the
# same overstatement as the silent baseline skip this gate already fixed, so it
# is spelled out here rather than left to whoever reads the log.
summary="$verified verified fast-forward"
[ "$allowed" -ne 0 ] && summary="$summary; $allowed allowed by $exceptions_file"
if [ "$unverified" -ne 0 ]; then
    echo "" >&2
    echo "submodule-pins: NARROWED — $unverified of $moved moved pin(s) were NOT" >&2
    echo "  evaluated in this checkout: $unverified_paths" >&2
    echo "  This verdict is about the rest of them. Set NROS_SUBMODULE_PINS_STRICT=1" >&2
    echo "  on a lane that provides every submodule to make this a failure." >&2
    summary="$summary; $unverified NOT VERIFIED ($unverified_paths)"
    record_narrowing "PARTIAL — $unverified of $moved moved pin(s) NOT VERIFIED (not checked out here): $unverified_paths"
fi
echo "submodule-pins: OK ($moved pin(s) moved — $summary)"
exit 0
