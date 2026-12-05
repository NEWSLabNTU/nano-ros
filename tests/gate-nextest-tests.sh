#!/usr/bin/env bash
# #5204 follow-up -- scripts/test/gate-nextest.sh decides a gate's verdict the
# way test-unit does, and the quarantine reaches it. A scratch crate outside
# the checkout stands in for a gate's workspace:
#   * a failing test that is NOT quarantined: red, and named;
#   * the same test quarantined: green, and the demotion is reported;
#   * a crate that does not compile: red as a build failure, never tolerated;
#   * the nextest store follows CARGO_TARGET_DIR, so the crate grows no target/;
#   * NROS_GATE_NEXTEST_INHERIT keeps a named profile's default-filter, and
#     refuses a profile the config lacks;
#   * a caller's --no-fail-fast is dropped (the runner passes it), and its own
#     --config-file/--profile is refused by name.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/ws/src"
cat > "$t/ws/Cargo.toml" <<'TOML'
[package]
name = "gate_probe"
version = "0.1.0"
edition = "2021"
[workspace]
TOML
cat > "$t/ws/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    fn passes() {}
    #[test]
    fn planted_failure() {
        panic!("planted");
    }
}
RS
cat > "$t/none.toml" <<'TOML'
TOML
cat > "$t/q.toml" <<TOML
[[quarantined]]
test = "tests::planted_failure"
binary = "gate_probe"
issue = "0001"
added = "2026-12-02"
expires = "2099-01-01"
evidence = "a test of the gate runner"
reason = "a test of the gate runner"
TOML
fail=0
check() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
run() { NROS_QUARANTINE_REGISTRY="$1" CARGO_TARGET_DIR="$t/target" \
    bash "$here/scripts/test/gate-nextest.sh" probe --manifest-path "$t/ws/Cargo.toml" "${@:2}" >"$t/out" 2>&1; }

run "$t/none.toml"; rc=$?
out="$(<"$t/out")"
check "an unquarantined failure is red, and named" '[ $rc -ne 0 ] && [[ $out == *"real failure"* ]] && [[ $out == *planted_failure* ]]'
cp "$t/target/nextest/gate-probe/junit.xml" "$t/red.xml"
check "the junit is under CARGO_TARGET_DIR, and the crate grew no target/" '[ -f "$t/target/nextest/gate-probe/junit.xml" ] && [ ! -e "$t/ws/target" ]'
run "$t/q.toml"; rc=$?
out="$(<"$t/out")"
check "a quarantined failure is demoted, and the gate passes" '[ $rc -eq 0 ] && [[ $out == *"every failure was quarantined"* ]]'
# NROS_GATE_NEXTEST_INHERIT: the gate profile inherits a NAMED profile of the
# workspace's config, so its default-filter still applies (`test-ignored`'s
# `[profile.ignored]`); a profile the config lacks is refused, not replaced.
mkdir -p "$t/ws/.config"
printf '[profile.dropfail]\ndefault-filter = "not test(planted_failure)"\n' > "$t/ws/.config/nextest.toml"
NROS_GATE_NEXTEST_INHERIT=dropfail run "$t/none.toml"; rc=$?
check "an inherited profile's default-filter applies" '[ $rc -eq 0 ]'
run "$t/none.toml"; rc=$?
check "without the inherit, the same run is red (the filter was the difference)" '[ $rc -ne 0 ]'
NROS_GATE_NEXTEST_INHERIT=nosuch run "$t/none.toml"; rc=$?
check "an inherited profile the config lacks is refused" '[ $rc -ne 0 ] && [[ $(<"$t/out") == *"defines no [profile.nosuch]"* ]]'
# The flags the runner owns. nextest refuses one given twice before running
# anything, which read as "build or setup failed" (host-tests rt-sched,
# 2026-12-05): a caller's --no-fail-fast is dropped, its own profile refused.
run "$t/q.toml" --no-fail-fast; rc=$?
check "a caller's --no-fail-fast is the runner's own, not a setup failure" '[ $rc -eq 0 ] && [[ $(<"$t/out") != *"cannot be used multiple times"* ]]'
run "$t/q.toml" --profile ci; rc=$?
check "a caller's --profile is refused by name" '[ $rc -eq 2 ] && [[ $(<"$t/out") == *"--profile"*"is the gate"* ]]'
echo 'fn broken( {' >> "$t/ws/src/lib.rs"
run "$t/q.toml"; rc=$?
out="$(<"$t/out")"
check "a build failure is red, never tolerated" '[ $rc -ne 0 ] && [[ $out == *"build or setup failed"* ]]'
# --verdict: the same decider for a runner that ran nextest itself. The gate
# lanes' `nextest-gates` is one (#5204: #5243's gate flake could not be
# quarantined, because that runner exited with nextest's raw status).
verdict() { cp "$t/red.xml" "$t/v.xml"
    NROS_QUARANTINE_REGISTRY="$1" bash "$here/scripts/test/gate-nextest.sh" --verdict probe "$2" "$t/v.xml" >"$t/out" 2>&1; }
verdict "$t/none.toml" 100; rc=$?
check "--verdict: an unquarantined failure is red" '[ $rc -ne 0 ] && [[ $(<"$t/out") == *planted_failure* ]]'
verdict "$t/q.toml" 100; rc=$?
check "--verdict: the same failure quarantined passes" '[ $rc -eq 0 ]'
verdict "$t/q.toml" 101; rc=$?
check "--verdict: a build failure stays red, quarantine or not" '[ $rc -ne 0 ]'
bash "$here/scripts/test/gate-nextest.sh" --verdict probe 100 >/dev/null 2>&1; rc=$?
check "--verdict: a wrong argument count is a usage error" '[ $rc -eq 2 ]'
# A caller's knobs must not reach the runner's own self-test: a lane that runs
# with NROS_GATE_NEXTEST_SKIPS_FAIL=1 made the self-test red, so every run of
# that lane refused to start (gate run 47295765109).
NROS_GATE_NEXTEST_SKIPS_FAIL=1 NROS_GATE_NEXTEST_INHERIT=ignored \
    bash "$here/scripts/test/gate-nextest.sh" --verdict probe 0 "$t/none" >/dev/null 2>&1; rc=$?
check "the self-test holds under a caller's SKIPS_FAIL and INHERIT" '[ $rc -eq 0 ]'
check "nextest-gates decides through --verdict" \
    'grep -q "gate-nextest.sh --verdict nextest-gates" "$here/just/check/gates.just"'
[ "$fail" -eq 0 ] && echo "gate-nextest tests: OK" || { echo "gate-nextest tests: FAILED" >&2; exit 1; }
