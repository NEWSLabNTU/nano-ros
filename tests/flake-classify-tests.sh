#!/usr/bin/env bash
# phase-596 W7 (#5204): a flake is classified by its SOLO re-run, end to end,
# on a REAL planted start race (tests/data/flake-race/: two tests racing for
# one lock file, recorded once with nextest; nothing here compiles it).
#
#   * the lane run is red, the solo re-run passes: flake-triage says FLAKE and
#     drafts a quarantine entry;
#   * the drafted entry is REFUSED while its issue is the `#N` placeholder,
#     and accepted once a real issue is filled in;
#   * with the entry in place, --demote takes the failure out of the real
#     count: the next batch is not blocked, while the red run's own verdict
#     (its junit) is unchanged;
#   * the same failure that ALSO fails solo is a DEFECT: no entry is drafted;
#   * an entry missing its evidence, its expiry or its issue is refused.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
data="$here/tests/data/flake-race"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
. "$here/scripts/lib/grep-q.sh"
fail=0
# A grep that ERRORS (exit 2) is a broken test, never a match or a non-match.
has() { nros_grep_q "$@"; local r=$?; [ "$r" -lt 2 ] || { echo "  FAIL grep error on $*"; exit 2; }; return "$r"; }
check() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
triage() { python3 "$here/scripts/test/flake-triage.py" "$@" --lane demo --today 2026-12-10; }
# The issue lookup reads a mirror this test writes: one open issue (#5204,
# W7's own) and one closed. Never the live mirror, whose states move.
printf '{"number": 5204, "state": "OPEN"}\n{"number": 6028, "state": "CLOSED"}\n' >"$t/mirror.jsonl"
export NROS_ISSUES_MIRROR="$t/mirror.jsonl"
qcheck() { NROS_QUARANTINE_REGISTRY="$1" python3 "$here/scripts/test/quarantine.py" --check >"$t/q.out" 2>&1; }

triage "$data/lane-junit.xml" "$data/solo-junit.xml" >"$t/report.md"
check "the planted race is red in the lane and passes solo: FLAKE" \
    'has "tests::racer_b\` | \*\*FLAKE\*\*" "$t/report.md"'
check "the passing test of the lane run is not classified" '! has "racer_a" "$t/report.md"'
# The drafted entry, exactly as printed.
sed -n '/^```toml$/,/^```$/p' "$t/report.md" | sed '1d;$d' >"$t/draft.toml"
check "a quarantine entry is drafted, with its evidence and an expiry" \
    'has "^evidence = \"failed in demo" "$t/draft.toml" && has "^expires = " "$t/draft.toml"'
qcheck "$t/draft.toml"; rc=$?
check "the draft is refused while its issue is the #N placeholder" '[ $rc -ne 0 ]'
# The issue W7 itself is tracked in: a real one, so the entry may land.
# Its expiry moves far out, or this test would go red the day the draft's
# two-week expiry passes.
sed -e 's/^issue = "#N"$/issue = "#5204"/' -e 's/^expires = .*/expires = "2099-12-31"/' \
    "$t/draft.toml" >"$t/filled.toml"
qcheck "$t/filled.toml"; rc=$?
check "the same entry with a real issue is accepted" '[ $rc -eq 0 ]'
[ "$rc" -eq 0 ] || sed 's/^/      /' "$t/q.out"
cp "$data/lane-junit.xml" "$t/lane.xml"
NROS_QUARANTINE_REGISTRY="$t/filled.toml" python3 "$here/scripts/test/quarantine.py" \
    --demote "$t/lane.xml" >"$t/demote.out" 2>&1
check "with the entry, --demote takes the failure out of the run it examines" \
    '! has "<failure" "$t/lane.xml"'
check "...and the recorded red run itself is unchanged" 'has "<failure" "$data/lane-junit.xml"'

# A DEFECT: the same test fails solo too (the solo junit with racer_b failing).
sed 's#<testcase name="tests::racer_b"\([^>]*\)>#<testcase name="tests::racer_b"\1><failure type="test failure with exit code 101"/>#' \
    "$data/solo-junit.xml" >"$t/solo-fail.xml"
triage "$data/lane-junit.xml" "$t/solo-fail.xml" >"$t/defect.md"
check "a failure that also fails solo is a defect" 'has "racer_b.*DEFECT\|racer_b.*FAILED SOLO" "$t/defect.md"'
check "...and no quarantine entry is drafted for it" '! has "^\[\[quarantined\]\]" "$t/defect.md"'

sed 's/^issue = .*/issue = "#6028"/' "$t/filled.toml" >"$t/closed.toml"
qcheck "$t/closed.toml"; rc=$?
check "an entry whose issue is closed is refused" '[ $rc -ne 0 ] && has "closed" "$t/q.out"'

# An entry missing evidence, expiry or issue is refused, each on its own.
for field in evidence expires issue; do
    grep -v "^$field = " "$t/filled.toml" >"$t/no-$field.toml"
    qcheck "$t/no-$field.toml"; rc=$?
    check "an entry without \`$field\` is refused" '[ $rc -ne 0 ]'
done

[ "$fail" -eq 0 ] && echo "flake-classify tests: OK" || { echo "flake-classify tests: FAILED" >&2; exit 1; }
