#!/usr/bin/env bash
# phase-596 W7 acceptance (#5204): a planted start race is red in a parallel
# run, passes solo, and gets a quarantine entry the gate accepts.
#
# The planted crate is a throwaway project in a temp dir, so no lane of this
# repository ever runs it. What IS this repository's is every step after the
# red run, called exactly as `just retest-failures-solo` calls them:
#   - scripts/test/failed-filterset.py builds the solo filterset from the red
#     junit;
#   - the solo run is `--test-threads=1` over that filterset;
#   - scripts/test/flake-triage.py classifies each failure and drafts entries;
#   - scripts/test/quarantine.py --check judges the drafted entry.
#
# The planted race is deterministic, not timing luck. `holds_the_port` binds a
# port and publishes it in a marker named by NEXTEST_RUN_ID; the racer waits
# for that marker and binds the same port, so in one run of both it fails
# with EADDRINUSE. Solo, in a new run id, no marker appears and it binds its
# own port. A third test fails both ways, the defect control.
#
#   tests/flake-start-race-acceptance.sh
#
# Needs cargo and cargo-nextest; builds one dependency-free test crate.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d "${TMPDIR:-/tmp}/flake-acceptance.XXXXXX")"
trap 'rm -rf "$t"' EXIT

fail() { echo "FAIL: $*" >&2; exit 1; }
# shellcheck source=scripts/lib/grep-q.sh
. "$ROOT/scripts/lib/grep-q.sh"
# has PATTERN FILE: 0 on a match, 1 on none; a grep ERROR fails the test
# rather than reading as either (issue 0726).
has() { local rc=0; nros_grep_q "$1" "$2" || rc=$?; [ "$rc" -le 1 ] || fail "grep failed on $2"; return "$rc"; }
pass=0
ok() { echo "  ok   $*"; pass=$((pass + 1)); }

mkdir -p "$t/p/tests" "$t/p/.config"
cat > "$t/p/Cargo.toml" <<'EOF'
[package]
name = "planted_start_race"
version = "0.0.0"
edition = "2021"
publish = false

[workspace]
EOF
mkdir -p "$t/p/src"
: > "$t/p/src/lib.rs"
cat > "$t/p/.config/nextest.toml" <<'EOF'
[profile.default]
fail-fast = false
test-threads = 3
slow-timeout = { period = "30s", terminate-after = 2 }

[profile.default.junit]
path = "junit.xml"

# The store, and so the junit file, is placed explicitly: where nextest puts
# it by default is not the target dir on every version (0.9.99 puts it under
# the workspace root even with CARGO_TARGET_DIR set).
[store]
dir = "target/nextest"
EOF
cat > "$t/p/tests/race.rs" <<'EOF'
use std::{net::TcpListener, path::PathBuf, thread::sleep, time::{Duration, Instant}};

fn marker() -> PathBuf {
    let run = std::env::var("NEXTEST_RUN_ID").expect("run under cargo nextest");
    std::env::temp_dir().join(format!("planted-start-race-{run}.port"))
}

#[test]
fn holds_the_port() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::fs::write(marker(), port.to_string()).unwrap();
    sleep(Duration::from_secs(4));
    let _ = std::fs::remove_file(marker());
}

#[test]
fn starts_against_a_held_port() {
    // The planted start race: a server that assumes its port is free.
    let t0 = Instant::now();
    let mut port = 0u16;
    while t0.elapsed() < Duration::from_secs(2) {
        if let Ok(s) = std::fs::read_to_string(marker()) {
            port = s.trim().parse().unwrap();
            break;
        }
        sleep(Duration::from_millis(20));
    }
    TcpListener::bind(("127.0.0.1", port))
        .unwrap_or_else(|e| panic!("start race: port {port} is held by another test: {e}"));
}

#[test]
fn always_fails() {
    panic!("the defect control: fails in the lane and solo");
}
EOF

export CARGO_TARGET_DIR="$t/target"
junit="$t/p/target/nextest/default/junit.xml"
cd "$t/p"

echo "== red run: all three in parallel"
rc=0
cargo nextest run --no-fail-fast >"$t/red.log" 2>&1 || rc=$?
[ "$rc" -ne 0 ] || { cat "$t/red.log"; fail "the parallel run passed; the plant did not race"; }
cp "$junit" "$t/red.xml"
has 'name="starts_against_a_held_port"' "$t/red.xml" || fail "no junit row for the racer"
python3 - "$t/red.xml" <<'EOF' || fail "the racer is not red in the parallel run"
import sys, xml.etree.ElementTree as ET
r = {tc.get("name"): tc.find("failure") is not None for tc in ET.parse(sys.argv[1]).iter("testcase")}
sys.exit(0 if r.get("starts_against_a_held_port") and r.get("always_fails")
         and not r.get("holds_the_port") else 1)
EOF
ok "the racer and the defect are red in the parallel run; the holder is green"

echo "== solo re-run, as retest-failures-solo does it"
filter="$(cd "$ROOT/scripts/test" && python3 failed-filterset.py "$t/red.xml")"
[ -n "$filter" ] || fail "failed-filterset found no failures"
case "$filter" in *holds_the_port*) fail "the solo filter re-runs a green test: $filter" ;; esac
rc=0
cargo nextest run --no-fail-fast --test-threads=1 -E "$filter" >"$t/solo.log" 2>&1 || rc=$?
[ "$rc" -ne 0 ] || fail "the solo run passed: the defect control should still fail"
cp "$junit" "$t/solo.xml"
ok "the solo run re-ran the two failures only"

echo "== triage"
python3 "$ROOT/scripts/test/flake-triage.py" "$t/red.xml" "$t/solo.xml" \
    --lane acceptance > "$t/triage.md"
has '`starts_against_a_held_port` | \*\*FLAKE\*\*' "$t/triage.md" \
    || { cat "$t/triage.md"; fail "the racer is not classified FLAKE"; }
has '`always_fails` | \*\*DEFECT\*\*' "$t/triage.md" \
    || { cat "$t/triage.md"; fail "the defect control is not classified DEFECT"; }
[ "$(grep -c '^\[\[quarantined\]\]' "$t/triage.md")" = 1 ] \
    || fail "expected exactly one drafted entry (the flake's)"
ok "the racer is a FLAKE with one drafted entry; the defect gets none"

# The drafted entry, as the triage wrote it.
sed -n '/^```toml$/,/^```$/p' "$t/triage.md" | sed '1d;$d' > "$t/draft.toml"

# The test's OWN issues mirror. The gate refuses an entry whose issue is not
# open, so an entry naming a real issue made this test's verdict a function of
# that issue's live state: closing #5204 turned `just check cli-tests` red for
# every gate. #901 is open and #902 closed here, and nowhere else.
printf '%s\n' '{"mirror": 1}' '{"number": 901, "state": "OPEN"}' \
    '{"number": 902, "state": "CLOSED"}' > "$t/issues.jsonl"
qcheck() {
    NROS_ISSUES_MIRROR="$t/issues.jsonl" NROS_QUARANTINE_REGISTRY="$1" \
        python3 "$ROOT/scripts/test/quarantine.py" --check
}

echo "== the gate on the entry"
rc=0; qcheck "$t/draft.toml" >"$t/q0.log" 2>&1 || rc=$?
[ "$rc" -ne 0 ] || fail "the gate accepted a drafted entry with no issue"
ok "the gate refuses the draft until its issue is filled in"

sed 's/^issue = .*/issue = "#901"/' "$t/draft.toml" > "$t/filled.toml"
rc=0; qcheck "$t/filled.toml" >"$t/q1.log" 2>&1 || rc=$?
if [ "$rc" -ne 0 ]; then cat "$t/q1.log" >&2; fail "the gate refused the filled entry"; fi
ok "the gate accepts the entry with its open issue filled in"

sed 's/^issue = .*/issue = "#902"/' "$t/draft.toml" > "$t/closed.toml"
rc=0; qcheck "$t/closed.toml" >/dev/null 2>&1 || rc=$?
[ "$rc" -ne 0 ] || fail "the gate accepted an entry whose issue is closed"
ok "the gate refuses the same entry once its issue is closed"

for field in evidence expires issue; do
    grep -v "^$field = " "$t/filled.toml" > "$t/no-$field.toml"
    rc=0; qcheck "$t/no-$field.toml" >/dev/null 2>&1 || rc=$?
    [ "$rc" -ne 0 ] || fail "the gate accepted an entry with no \`$field\`"
done
ok "the gate refuses an entry with no evidence, no expiry or no issue"

echo "flake-start-race-acceptance: OK ($pass checks)"
