#!/usr/bin/env bash
# Issue 2893: a lane reaches `scripts/build/fixture-lane.sh` in two spellings,
# `tier2` and `lane=tier2`, because `just build-test-fixtures lane=tier2`
# passes the second verbatim (just's `name=value` sets variables, not recipe
# parameters). A helper that validated the raw value refused the second, and
# when `_require-owned-provisioned-roots` started forwarding `{{lane}}` to
# `nros_lane_modules`, every scheduled tier 2 run stopped at
# `fixture-lane: unknown lane 'lane=tier2'` before building anything.
#
# Three checks:
#   1. structural: every function in fixture-lane.sh that validates a lane
#      (`nros_lane_validate "$lane"`) first set it through `nros_lane_arg`;
#   2. the recipe the scheduled run died in, with both spellings, on the
#      `linux` lane (it resolves its modules without cargo, so the check is
#      buildless). Negative control: a copy of the helper with the normaliser
#      removed refuses the `lane=` spelling, so check 2 can fail.
#   3. (GitHub #7005) every `{{lane}}` in a recipe body reaches a helper
#      that normalises it, or is only printed.
set -uo pipefail
cd "$(dirname "$0")/.."
fail=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; fail=1; }

lib=scripts/build/fixture-lane.sh

# 1. Every validating function normalises first.
python3 - "$lib" <<'PY' || fail=1
import re, sys
src = open(sys.argv[1]).read()
bad = []
for m in re.finditer(r'^(nros_[a-z_]+)\(\) \{\n(.*?)^\}', src, re.S | re.M):
    name, body = m.group(1), m.group(2)
    if name == "nros_lane_validate" or 'nros_lane_validate "$lane"' not in body:
        continue
    head = body.split('nros_lane_validate "$lane"', 1)[0]
    if 'nros_lane_arg' not in head:
        bad.append(name)
if bad:
    print("  FAIL these validate a lane without normalising it through nros_lane_arg: "
          + ", ".join(bad))
    sys.exit(1)
print("  ok   every lane-validating helper normalises through nros_lane_arg")
PY

# 3. GitHub #7005: a recipe body may use `{{lane}}` only as the argument of a
#    fixture-lane.sh helper that normalises it, or in text it only prints.
#    `_require-fixture-disk-floor` built `fixtures-{{lane}}` from the raw
#    value, so every scheduled fixture lane asked for
#    `[floor.fixtures-lane=tier1]` and stopped before building anything.
#    Negative control: that line, fed back in, is refused.
cat > "${TMPDIR:-/tmp}/lane-raw-use.py.$$" <<'PY'
import re, sys
lib = open(sys.argv[1]).read()
normalising = set()
for m in re.finditer(r'^(nros_[a-z_]+)\(\) \{\n(.*?)^\}', lib, re.S | re.M):
    if 'nros_lane_arg' in m.group(2) or m.group(1) == "nros_lane_arg":
        normalising.add(m.group(1))
use = re.compile(r'\{\{\s*lane\s*\}\}')
ok_arg = re.compile(r'(nros_[a-z_]+)\s+["\']?\{\{\s*lane\s*\}\}')
bad = []
for path in sys.argv[2:]:
    for n, line in enumerate(open(path), 1):
        code = line.strip()
        if not use.search(code) or code.startswith("#"):
            continue
        if re.match(r'echo\b|printf\b', code) or code.startswith(">&2"):
            continue
        rest = code
        for m in ok_arg.finditer(code):
            if m.group(1) in normalising:
                rest = rest.replace(m.group(0), "")
        if use.search(rest):
            bad.append(f"{path}:{n}: {code}")
if bad:
    print("  FAIL these use {{lane}} raw, outside a helper that normalises it "
          "(nros_lane_arg); `lane=tier1` reaches them verbatim:")
    for b in bad:
        print("       " + b)
    sys.exit(1)
print(f"  ok   every {{{{lane}}}} in a recipe goes through a normalising helper "
      f"({len(normalising)} helpers)")
PY
python3 "${TMPDIR:-/tmp}/lane-raw-use.py.$$" "$lib" justfile just/*.just just/*/*.just || fail=1
neg="$(mktemp)"
printf 'x lane="all":\n    nros_start_floor build-test-fixtures "fixtures-{{lane}}" X 60\n' > "$neg"
if python3 "${TMPDIR:-/tmp}/lane-raw-use.py.$$" "$lib" "$neg" >/dev/null; then
    bad "negative control: the raw floor key was not refused"
else
    ok "negative control: a raw \`fixtures-{{lane}}\` is refused"
fi
rm -f "$neg" "${TMPDIR:-/tmp}/lane-raw-use.py.$$"

# 2. The helper and the recipe take both spellings.
for spelling in linux lane=linux; do
    out="$(bash -c 'source scripts/build/fixture-lane.sh; nros_lane_modules "$1"' _ "$spelling" 2>&1)"
    [ "$out" = linux ] && ok "nros_lane_modules $spelling -> linux" \
        || bad "nros_lane_modules $spelling: '$out'"
    rc=0
    out="$(NROS_QUIET_ACTIVATE=1 just _require-owned-provisioned-roots "$spelling" 2>&1)" || rc=$?
    case "$out" in
        *"lane linux builds no Zephyr fixture"*)
            [ "$rc" -eq 0 ] && ok "_require-owned-provisioned-roots $spelling skips the Zephyr probes" \
                || bad "_require-owned-provisioned-roots $spelling: rc $rc" ;;
        *) bad "_require-owned-provisioned-roots $spelling (rc $rc): $out" ;;
    esac
done

# Negative control: without the normaliser the `lane=` spelling is refused.
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
python3 - "$lib" "$tmp/fixture-lane.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
s = s.replace('nros_lane_modules() {\n    local lane\n    lane="$(nros_lane_arg "$1")"\n',
              'nros_lane_modules() {\n    local lane="$1"\n', 1)
open(sys.argv[2], "w").write(s)
PY
rc=0
out="$(bash -c 'source "$1"; nros_lane_modules lane=linux' _ "$tmp/fixture-lane.sh" 2>&1)" || rc=$?
case "$out" in
    *"unknown lane 'lane=linux'"*) ok "negative control: an unnormalised helper refuses lane=linux (rc $rc)" ;;
    *) bad "negative control did not reproduce the refusal (rc $rc): $out" ;;
esac

if [ "$fail" -ne 0 ]; then
    echo "lane-arg-spelling: FAIL"
    exit 1
fi
echo "lane-arg-spelling: OK"
