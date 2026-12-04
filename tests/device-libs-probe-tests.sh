#!/usr/bin/env bash
# tests/device-libs-probe-tests.sh -- issue 3030 (RFC-0144).
#
# The host source-metadata probe of a node that links a device-only vendor
# library through `nano_ros_device_link_libraries`, with no
# if(CMAKE_CROSSCOMPILING) guard. The workspace
# (packages/testing/nros-tests/fixtures/device_libs_ws) has one image,
# `linux-aarch64-musl` linked dynamically, whose sysroot is a committed
# stand-in holding the vendor's header and an aarch64 `libvendor.so`:
#
#   P  `nros configure`, failures refused: it exits 0, `dl_cam` (calls the
#      vendor from its timer) is probed and reported "probed without its device
#      libraries: vendor", and `dl_npu` (calls it in its constructor) is
#      recorded un-probeable naming `vendor_media_open` -- a degrade, never a
#      failure (the negative control: the trap is what tells them apart)
#   R  the same configure again: `dl_npu` is skipped on its record and still
#      reported un-probeable, not failed
#   N  the same workspace with no sysroot located: both nodes are recorded
#      un-probeable, naming the missing sysroot, and nothing fails
#
# PRECONDITIONS ARE HARD FAILURES (issue 1758): the in-tree `nros` on PATH,
# cmake, a host C/C++ compiler.
#
# Usage: ./tests/device-libs-probe-tests.sh
# Exit:  0 all steps held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
WS="$PROJECT_ROOT/packages/testing/nros-tests/fixtures/device_libs_ws"
BRINGUP="$WS/src/dl_bringup"

step() { printf '\n== device-libs-probe %s ==\n' "$*"; }
fail() {
    printf 'device-libs-probe: FAIL -- %s\n' "$*" >&2
    exit 1
}

# shellcheck source=scripts/build/cargo.sh
source "$PROJECT_ROOT/scripts/build/cargo.sh"
# shellcheck source=scripts/lib/grep-q.sh
source "$PROJECT_ROOT/scripts/lib/grep-q.sh"
# 0 matched, 1 absent; a grep that fails to run exits the script (issue 0726).
has() { nros_grep_q "$@"; }
# issue 1850 -- this checkout's CLI, first on PATH, and the cmake package
# search pinned to this checkout.
NROS_BIN="$(nros_cli_bin --checkout-only)" || NROS_BIN=""
[ -n "$NROS_BIN" ] || fail "this checkout's nros CLI is not built (just setup-cli)"
export PATH="$(dirname "$NROS_BIN"):$PATH"
export nano_ros_ROOT="$PROJECT_ROOT"
export NROS_REPO_DIR="$PROJECT_ROOT"
export NROS_PROBE_FAILURE=refuse
unset NROS_SYSROOT_LINUX_AARCH64_MUSL

# The probe's records from an earlier run, and only those (each path is
# checked ignored first: never a tracked file).
clean_records() {
    local f
    for f in "$WS"/src/dl_*_pkg/metadata/*; do
        [ -e "$f" ] || continue
        git -C "$PROJECT_ROOT" check-ignore -q "$f" ||
            fail "refusing to remove $f: it is not an ignored probe record"
        rm -f "$f"
    done
}

LOG="$(mktemp)"
trap 'rm -f "$LOG"; [ -f "$BRINGUP/system.toml.orig" ] && mv "$BRINGUP/system.toml.orig" "$BRINGUP/system.toml"' EXIT

# `--force`: a configure whose stamp is current skips the probe entirely.
configure() {
    (cd "$WS" && nros configure --force) >"$LOG" 2>&1
    local rc=$?
    cat "$LOG"
    return $rc
}

step "P: probe with the stand-in sysroot"
clean_records
configure || fail "nros configure refused the workspace (see above)"
[ -f "$WS/src/dl_cam_pkg/metadata/dl_cam.json" ] ||
    fail "dl_cam has no sidecar: the probe did not construct it over the stub"
has "dl_cam_pkg::dl_cam: probed without its device libraries: vendor" "$LOG" ||
    fail "dl_cam was not reported probed without its device libraries"
MARK="$WS/src/dl_npu_pkg/metadata/dl_npu.json.unprobeable"
[ -f "$MARK" ] || fail "dl_npu has no un-probeable record"
has 'un-probeable on the host: .*`vendor_media_open`' "$MARK" ||
    fail "dl_npu's record does not name the vendor function its constructor calls"
[ ! -f "$WS/src/dl_npu_pkg/metadata/dl_npu.json" ] ||
    fail "dl_npu has a sidecar, so its constructor did not reach the vendor stub"
has "probe FAILED" "$LOG" && fail "a probe was reported failed, not un-probeable"

step "R: the same source again, skipped on the record"
configure || fail "nros configure refused the workspace on its second run (see above)"
has "dl_npu_pkg::dl_npu (un-probeable on the host" "$LOG" ||
    fail "dl_npu's record was not reported un-probeable on the second run"
has "probe FAILED" "$LOG" && fail "a recorded un-probeable node was reported failed"

step "N: no sysroot located"
cp "$BRINGUP/system.toml" "$BRINGUP/system.toml.orig"
sed -i '/^\[sources\]/,/^$/d' "$BRINGUP/system.toml"
clean_records
# The image itself is refused without a sysroot; the probe runs first.
(cd "$WS" && nros configure --force) >"$LOG" 2>&1
cat "$LOG"
mv "$BRINGUP/system.toml.orig" "$BRINGUP/system.toml"
for n in cam npu; do
    m="$WS/src/dl_${n}_pkg/metadata/dl_${n}.json.unprobeable"
    [ -f "$m" ] || fail "dl_$n has no un-probeable record with no sysroot located"
    has "no image of the workspace locates a device sysroot" "$m" ||
        fail "dl_$n was not recorded un-probeable for the missing sysroot"
done
has "probe FAILED" "$LOG" && fail "a node with no sysroot to stub from was reported failed"
clean_records

printf '\ndevice-libs-probe: OK\n'
