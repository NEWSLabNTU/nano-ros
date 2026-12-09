#!/usr/bin/env bash
# #5201 — `just setup-disk-sweep`'s install, with no systemd and no host change:
# a stub `systemctl` records its calls, stub `cargo-sweep`/`cargo` stand in for
# the tools, and every path lives under a temp dir.
#   * the scripts are COPIED out of the checkout, and the unit runs the copy:
#     a host's main checkout can be stale (on 241 it predated disk-sweep.py);
#   * the unit's PATH holds the directory the tools were resolved from;
#   * the installed copy's own self-test passes under `env -i` with ONLY the
#     unit's PATH, i.e. the way the timer runs it, so an import the copy lacks
#     fails here, not in a weekly run nobody reads;
#   * no `cargo-sweep` on PATH refuses the install and writes no unit.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
t="$(mktemp -d)"; trap 'rm -rf "$t"' EXIT
mkdir -p "$t/stub" "$t/tools" "$t/cfg" "$t/data"
printf '#!/bin/sh\necho "$*" >>"%s/systemctl-calls"\n' "$t" >"$t/stub/systemctl"
printf '#!/bin/sh\nexit 0\n' >"$t/tools/cargo-sweep"
printf '#!/bin/sh\nexit 0\n' >"$t/tools/cargo"
chmod +x "$t/stub/systemctl" "$t/tools/cargo-sweep" "$t/tools/cargo"
fail=0
check() { if eval "$2"; then echo "  ok   $1"; else echo "  FAIL $1"; fail=1; fi; }
install() {  # <tools dir or empty>
    ( cd "$here" && env -i HOME="$t" PATH="$t/stub${1:+:$1}:/usr/bin:/bin" \
        XDG_CONFIG_HOME="$t/cfg" XDG_DATA_HOME="$t/data" NROS_WORKTREE_OWNER=t \
        bash scripts/maint/setup-disk-sweep.sh ) >"$t/out" 2>&1
}
unit="$t/cfg/systemd/user/nros-disk-sweep@.service"
copy="$t/data/nano-ros/disk-sweep"

install ""; rc=$?
check "no cargo-sweep on PATH refuses the install" '[ $rc -ne 0 ] && grep -q "REFUSED" "$t/out"'
check "and writes no unit" '[ ! -e "$unit" ]'

install "$t/tools"; rc=$?
check "the install succeeds with the tools on PATH" '[ $rc -eq 0 ]'
exec_line="$(sed -n 's/^ExecStart=//p' "$unit" | sed -n 1p)"
measure_line="$(sed -n 's/^ExecStart=//p' "$unit" | sed -n 2p)"
unit_path="$(sed -n 's/^Environment=PATH=//p' "$unit")"
check "the unit runs the COPY, not a checkout's script" '[[ "$exec_line" == *"$copy/scripts/maint/disk-sweep.py --apply" ]]'
check "the unit's PATH holds the tools' directory" '[[ ":$unit_path:" == *":$t/tools:"* ]]'
check "the timer is enabled for the owner" 'grep -q "enable --now nros-disk-sweep@t.timer" "$t/systemctl-calls"'
script="${exec_line#/usr/bin/env python3 }"; script="${script% --apply}"
( cd "$here" && env -i HOME="$t" PATH="$unit_path" python3 "$script" --self-test ) >"$t/self" 2>&1; rc=$?
check "the installed copy's self-test passes under the unit's PATH alone" '[ $rc -eq 0 ]'
[ "$rc" -eq 0 ] || sed 's/^/      /' "$t/self"
# Phase-596 W4: the same unit refreshes the mount sizes the floor's refusal names.
check "the unit also measures the mount, with the COPY" '[[ "$measure_line" == *"$copy/scripts/maint/disk-reclaim.py --measure-mount" ]]'
reclaim="${measure_line#/usr/bin/env python3 }"; reclaim="${reclaim% --measure-mount}"
( cd "$here" && env -i HOME="$t" PATH="$unit_path" python3 "$reclaim" --self-test ) >"$t/self2" 2>&1; rc=$?
check "the installed disk-reclaim copy's self-test passes under the unit's PATH alone" '[ $rc -eq 0 ]'
[ "$rc" -eq 0 ] || sed 's/^/      /' "$t/self2"
[ "$fail" -eq 0 ] && echo "disk-sweep install tests: OK" || { echo "disk-sweep install tests: FAILED" >&2; exit 1; }
