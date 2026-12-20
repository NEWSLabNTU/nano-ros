#!/usr/bin/env bash
#
# GitHub #6916 -- `nros_router_env_exec` (scripts/dev/zenohd.sh) puts the
# router's own `<prefix>/opt/zenoh_cpp_vendor/lib` first on the loader path,
# whatever the caller inherited. It used to source `setup.bash` only when
# `<prefix>/lib` was missing from LD_LIBRARY_PATH, so a shell that inherited
# part of a ROS setup (`<prefix>/lib` but not the vendor dir) skipped it and
# the router died on `libzenohc.so: cannot open shared object file`.
#
#   * a stand-in router in a fake prefix, started from that partial
#     environment, sees the vendor dir FIRST on LD_LIBRARY_PATH;
#   * the negative control: the function as it was before this fix (a
#     checked-in copy, tests/fixtures/router-zenohc-pairing/), from the same
#     environment, does not (so this file can see the defect);
#   * a prefix with no vendor libzenohc leaves LD_LIBRARY_PATH as it was;
#   * where `nros_zenohd_bin` resolves a real router, the loader resolves its
#     libzenohc to that install's vendor dir under the paired path.
# No router is started on a port: the host is shared.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# shellcheck source=scripts/lib/grep-q.sh
source "$root/scripts/lib/grep-q.sh"
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }

echo "router-zenohc-pairing tests:"

# A fake ROS prefix: a stand-in router that prints its loader path, the vendor
# libzenohc, and a setup.bash that says so if it is ever sourced.
prefix="$tmp/ros"
mkdir -p "$prefix/lib/rmw_zenoh_cpp" "$prefix/opt/zenoh_cpp_vendor/lib"
: >"$prefix/opt/zenoh_cpp_vendor/lib/libzenohc.so"
printf '#!/bin/sh\nprintf "%%s\\n" "$LD_LIBRARY_PATH"\n' >"$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"
chmod +x "$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"
echo 'export NROS_TEST_SETUP_SOURCED=1' >"$prefix/setup.bash"
bin="$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"
vendor="$prefix/opt/zenoh_cpp_vendor/lib"

start() { # <zenohd.sh> <LD_LIBRARY_PATH> -> the router's loader path
    env -i PATH="$PATH" HOME="$HOME" LD_LIBRARY_PATH="$2" \
        bash -c 'source "$1"; nros_router_env_exec "$2"' _ "$1" "$bin"
}

got="$(start "$root/scripts/dev/zenohd.sh" "$prefix/lib:/usr/lib")"
if [ "${got%%:*}" = "$vendor" ]; then
    ok "a partial ROS environment gets the router's vendor libzenohc dir first"
else
    bad "partial environment: the router saw LD_LIBRARY_PATH=$got"
fi

# Negative control: the function as it was before the fix, a checked-in copy
# (GitHub #7292). It used to be read from `origin/main`, a moving ref: the
# control then ran only while main lacked the fix, so it skipped on every
# synced host, and in pristine-checkout's `--local --shared` clone
# `origin/main` is the source repository's LOCAL main, however old. Read from
# git history instead, it would skip in every shallow clone, which is every
# hosted run. A fixture needs neither, so the control runs everywhere.
before="$root/tests/fixtures/router-zenohc-pairing/router-env-exec-before-fix.sh"
if nros_grep_q nros_router_paired_lib_dir "$before"; then
    bad "negative control: $before already pairs, so it is not the function before the fix"
else
    got="$(start "$before" "$prefix/lib:/usr/lib")"
    if [[ ":$got:" != *":$vendor:"* ]]; then
        ok "negative control: before the fix the same environment had no vendor dir"
    else
        bad "negative control: the function before the fix already paired ($got), so this file models nothing"
    fi
fi

rm "$vendor/libzenohc.so"
got="$(start "$root/scripts/dev/zenohd.sh" "$prefix/lib:/usr/lib")"
if [ "$got" = "$prefix/lib:/usr/lib" ]; then
    ok "a prefix with no vendor libzenohc leaves the loader path as it was"
else
    bad "no vendor libzenohc: LD_LIBRARY_PATH became $got"
fi

# The real thing, where a ROS install has one: under the paired path the
# loader resolves libzenohc to that install's vendor dir.
# shellcheck source=scripts/dev/zenohd.sh
source "$root/scripts/dev/zenohd.sh"
real="$(nros_zenohd_bin 2>/dev/null || true)"
if [ -n "$real" ] && [ -x "$real" ] && command -v ldd >/dev/null 2>&1; then
    paired="$(nros_router_paired_lib_dir "$real")"
    rprefix="$(dirname "$(dirname "$(dirname "$real")")")"
    line="$(LD_LIBRARY_PATH="$paired:$rprefix/lib" ldd "$real" | grep 'libzenohc' || true)"
    if [ -n "$paired" ] && [[ "$line" == *"=> $paired/libzenohc.so"* ]]; then
        ok "the real $real loads libzenohc from its own vendor dir"
    else
        bad "the real router under the paired path: '${line:-no libzenohc line}' (paired: ${paired:-none})"
    fi
else
    echo "  skip real router: nros_zenohd_bin resolves none here"
fi

if [ "$failed" -eq 0 ]; then
    echo "router-zenohc-pairing tests: OK"
else
    echo "router-zenohc-pairing tests: FAILED" >&2
    exit 1
fi
