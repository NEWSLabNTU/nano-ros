#!/usr/bin/env bash
# #5204 follow-up -- run a GATE's tests under nextest with a junit, so the flake
# quarantine reaches them.
#
#   scripts/test/gate-nextest.sh <name> [cargo nextest run args...]
#   scripts/test/gate-nextest.sh --verdict <name> <nextest exit> <junit>
#       the verdict alone, for a runner that ran nextest itself (the gate
#       lanes' `nextest-gates`, #5204: a quarantined GATE flake, #5243's, still
#       blocked `check fast` because that runner exited with nextest's status)
#
# The quarantine (`scripts/test/quarantine.py --demote`) rewrites a nextest
# junit. A gate that ran plain `cargo test` wrote none, so a quarantine entry
# for one of its tests was INERT: it read as quarantined while the test still
# blocked. Issue 3080 found that in `check cli-tests`. This is the ONE spelling
# for a gate's test run, and it decides the verdict the way `test-unit` does:
#
#   * exit 0                         -> pass;
#   * an exit other than 100, or no junit -> a build or setup failure, never
#     tolerated (issue 0029: a crate that does not compile writes no case);
#   * exit 100                       -> the `[SKIPPED]` rewrite and the
#     quarantine demotion are applied to the junit; the gate fails on any
#     failure left, naming it, and passes if every failure was quarantined.
#
# Each gate gets its own nextest profile, `gate-<name>`, and so its own junit
# (`<store>/gate-<name>/junit.xml`, the store being `$CARGO_TARGET_DIR/nextest`
# when that is set, else `<workspace root>/target/nextest`): gates run in parallel, and one
# shared junit would be overwritten mid-read. The profile lives in a config
# generated per run. For the ROOT workspace it is the repo's
# `.config/nextest.toml` (its overrides and test groups apply) plus the profile,
# inheriting `default`. For another workspace (`--manifest-path`) it is that
# workspace's own `.config/nextest.toml` if it has one, else just the profile:
# the root config's `binary()` filters name root binaries, and a filter that
# matches no binary is a parse error (issue 0743).
#
# No retries, ever (the 2026-11-02 ruling): nothing here re-runs a test.
set -uo pipefail

# decide <name> <nextest exit> <junit> -- the verdict; returns 0 or 1.
decide() {
    local name="$1" rc="$2" junit="$3" left
    [ "$rc" -eq 0 ] && return 0
    if [ "$rc" -eq 4 ]; then
        # nextest's NO_TESTS_RUN: the filter matched nothing, so a test was
        # renamed or its cfg is off. Red, as `cargo test` exiting 0 on it never was.
        echo "gate-nextest $name: the filter matched no test (renamed, or its cfg is off)" >&2
        return 1
    fi
    if [ "$rc" -ne 100 ] || [ ! -f "$junit" ]; then
        echo "gate-nextest $name: build or setup failed (nextest exit $rc), not a test result" >&2
        return 1
    fi
    # NROS_GATE_NEXTEST_SKIPS_FAIL=1: a `[SKIPPED]` panic stays a failure. For a
    # lane whose whole membership must reach a verdict (`test-lane-contracts`,
    # phase-475 W4: an admitted target that skips has a stale admission), the
    # skip rewrite would turn that red into a pass. The quarantine still applies.
    if [ "${NROS_GATE_NEXTEST_SKIPS_FAIL:-}" != 1 ]; then
        python3 "$root/scripts/test/rewrite-skipped-junit.py" "$junit" >/dev/null || true
    fi
    python3 "$root/scripts/test/quarantine.py" --demote "$junit" || true
    if ! left="$(python3 - "$junit" <<'PY'
import sys, xml.etree.ElementTree as ET
t = ET.parse(sys.argv[1])
for tc in t.iter("testcase"):
    if tc.find("failure") is not None or tc.find("error") is not None:
        print(f"{tc.get('classname')} {tc.get('name')}")
PY
)"; then
        echo "gate-nextest $name: cannot read $junit" >&2
        return 1
    fi
    if [ -n "$left" ]; then
        echo "gate-nextest $name: real failure(s), not quarantined:" >&2
        sed 's/^/  /' <<<"$left" >&2
        return 1
    fi
    echo "gate-nextest $name: every failure was quarantined (the entries above); the gate passes"
    return 0
}

# The verdict's negative controls, on every call (no cargo; ~0.3 s): a pass,
# a filter that matched nothing, a build failure, an unquarantined failure, and
# the same failure quarantined. tests/gate-nextest-tests.sh drives the whole
# runner against a real crate.
decide_selftest() {
    # The cases set the knobs they test themselves. A caller's knob must not
    # reach them: a lane that runs with NROS_GATE_NEXTEST_SKIPS_FAIL=1 made the
    # "skips are tolerated by default" case red, and every run refused to start
    # (gate run 47295765109). `local -x` scopes the clear to this function.
    local -x NROS_GATE_NEXTEST_SKIPS_FAIL= NROS_GATE_NEXTEST_INHERIT=
    local d bad=""
    d="$(mktemp -d "${TMPDIR:-/tmp}/gate-nextest-st.XXXXXX")" || return 1
    printf '%s\n' '<?xml version="1.0"?>' '<testsuites><testsuite name="b">' \
        '<testcase classname="b" name="t::f"><failure message="x">boom</failure></testcase>' \
        '</testsuite></testsuites>' > "$d/j.xml"
    cp "$d/j.xml" "$d/j2.xml"
    : > "$d/none.toml"
    printf '%s\n' '[[quarantined]]' 'test = "t::f"' 'binary = "b"' 'issue = "0001"' \
        'added = "2026-12-02"' 'expires = "2099-01-01"' 'evidence = "selftest"' 'reason = "selftest"' > "$d/q.toml"
    decide st 0 "$d/none" 2>/dev/null || bad="$bad pass;"
    decide st 4 "$d/none" 2>/dev/null && bad="$bad no-tests-matched;"
    decide st 101 "$d/none" 2>/dev/null && bad="$bad build-failure;"
    NROS_QUARANTINE_REGISTRY="$d/none.toml" decide st 100 "$d/j.xml" >/dev/null 2>&1 && bad="$bad unquarantined;"
    NROS_QUARANTINE_REGISTRY="$d/q.toml" decide st 100 "$d/j2.xml" >/dev/null 2>&1 || bad="$bad quarantined;"
    printf '%s\n' '<?xml version="1.0"?>' '<testsuites><testsuite name="b">' \
        '<testcase classname="b" name="t::s"><failure message="[SKIPPED] no peer">[SKIPPED] no peer</failure></testcase>' \
        '</testsuite></testsuites>' > "$d/s.xml"
    cp "$d/s.xml" "$d/s2.xml"
    NROS_QUARANTINE_REGISTRY="$d/none.toml" decide st 100 "$d/s.xml" >/dev/null 2>&1 || bad="$bad skip-tolerated;"
    NROS_GATE_NEXTEST_SKIPS_FAIL=1 NROS_QUARANTINE_REGISTRY="$d/none.toml" decide st 100 "$d/s2.xml" >/dev/null 2>&1 \
        && bad="$bad skips-fail;"
    rm -rf "$d"
    if [ -n "$bad" ]; then
        echo "gate-nextest selftest: FAILED:$bad" >&2
        return 1
    fi
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
if [ "${1:-}" = --verdict ]; then
    [ "$#" -eq 4 ] || { echo "usage: gate-nextest.sh --verdict <name> <nextest exit> <junit>" >&2; exit 2; }
    decide_selftest || exit 1
    decide "$2" "$3" "$4"
    exit $?
fi
name="${1:?usage: gate-nextest.sh <name> [cargo nextest run args...]}"
shift
# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
decide_selftest || exit 1

# The PINNED cargo-nextest, from the index's store path (else a PATH copy that
# passes the pin's smoke probe), the way `nextest-gates` resolves it: never
# whatever `cargo nextest` PATH happens to reach. A hosted runner has none on
# PATH, so the weekly ros-editions lane installs the pin first.
nx_rc=0
nx="$(python3 "$root/scripts/lib/index_tool.py" resolve cargo-nextest cargo-nextest)" || nx_rc=$?
if [ "$nx_rc" -ne 0 ]; then
    echo "gate-nextest $name: the pinned cargo-nextest is not installed at $nx" >&2
    echo "  Remedy: python3 scripts/lib/index_tool.py install cargo-nextest --prefix \"$(dirname "$(dirname "$nx")")\"" >&2
    exit 1
fi

# The flags this script owns: it always passes `--no-fail-fast`, its own
# `--config-file` and `--profile gate-<name>`. nextest refuses a flag given
# twice, before it runs anything (2026-12-05: host-tests' rt-sched job also
# passed `--no-fail-fast`, and the scheduled run read "build or setup failed
# (nextest exit 2), not a test result"). A caller's `--no-fail-fast` says
# what this script already does, so it is dropped; a caller's own config or
# profile would replace the gate's, so it is refused by name.
args=()
for a in "$@"; do
    case "$a" in
        --no-fail-fast) ;;
        --config-file|--config-file=*|--profile|--profile=*|-P)
            echo "gate-nextest $name: '$a' is the gate's own (gate-$name over the workspace config); pass NROS_GATE_NEXTEST_INHERIT=<profile> to inherit a profile" >&2
            exit 2 ;;
        *) args+=("$a") ;;
    esac
done
set -- ${args[@]+"${args[@]}"}

manifest=""
prev=""
for a in "$@"; do
    case "$a" in
        --manifest-path=*) manifest="${a#--manifest-path=}" ;;
        *) [ "$prev" = "--manifest-path" ] && manifest="$a" ;;
    esac
    prev="$a"
done

cfg="$(mktemp "${TMPDIR:-/tmp}/gate-nextest.XXXXXX.toml")" || exit 1
trap 'rm -f "$cfg"' EXIT
profile="gate-$name"
ws_dir="$root"
[ -n "$manifest" ] && ws_dir="$(cd "$(dirname "$manifest")" && pwd)"
inherit=""
# NROS_GATE_NEXTEST_INHERIT=<profile>: the gate's profile inherits that profile
# of the workspace's config instead of `default`, so its `default-filter` and
# overrides still apply (`test-ignored`'s `[profile.ignored]` drops the tests a
# build-variant lane owns). A profile the config does not define is refused,
# never silently replaced by `default`.
base_profile="${NROS_GATE_NEXTEST_INHERIT:-default}"
if [ "$ws_dir" = "$root" ]; then
    cat "$root/.config/nextest.toml" > "$cfg"
    inherit="inherits = \"$base_profile\""
elif [ -f "$ws_dir/.config/nextest.toml" ]; then
    cat "$ws_dir/.config/nextest.toml" > "$cfg"
    inherit="inherits = \"$base_profile\""
else
    : > "$cfg"
fi
if [ "$base_profile" != default ] && ! nros_grep_q "^\[profile\.$base_profile\]" "$cfg"; then
    echo "gate-nextest $name: NROS_GATE_NEXTEST_INHERIT=$base_profile, but the workspace's nextest config defines no [profile.$base_profile]" >&2
    exit 1
fi
printf '\n[profile.%s]\n%s\n[profile.%s.junit]\npath = "junit.xml"\n' "$profile" "$inherit" "$profile" >> "$cfg"

# nextest's store defaults to `<workspace root>/target/nextest`, whatever
# CARGO_TARGET_DIR says (measured: a CARGO_TARGET_DIR elsewhere still wrote the
# junit under the workspace root). A gate that sets CARGO_TARGET_DIR does so to
# keep build output out of the source tree (phase-340 P2: a crate outside every
# workspace otherwise grows its own `target/`), so the store follows it there.
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
    store="$CARGO_TARGET_DIR/nextest"
    if nros_grep_q '^\[store\]' "$cfg"; then
        echo "gate-nextest $name: the workspace's nextest config sets [store]; cannot move it under CARGO_TARGET_DIR" >&2
        exit 1
    fi
    printf '\n[store]\ndir = "%s"\n' "$store" >> "$cfg"
else
    meta_args=(--format-version 1 --no-deps)
    [ -n "$manifest" ] && meta_args+=(--manifest-path "$manifest")
    if ! wsroot="$(cargo metadata "${meta_args[@]}" 2>/dev/null \
            | python3 -c 'import json,sys; print(json.load(sys.stdin)["workspace_root"])')"; then
        echo "gate-nextest $name: cannot read the workspace root" >&2
        exit 1
    fi
    store="$wsroot/target/nextest"
fi
junit="$store/$profile/junit.xml"
rm -f "$junit"

# The proxy's toolchain, as `cargo nextest` would have had it (#5388).
# shellcheck source=scripts/lib/nextest-toolchain.sh
source "$root/scripts/lib/nextest-toolchain.sh"
nros_nextest_toolchain

rc=0
"$nx" nextest run --config-file "$cfg" --profile "$profile" --no-fail-fast "$@" || rc=$?
decide "$name" "$rc" "$junit"
exit $?
