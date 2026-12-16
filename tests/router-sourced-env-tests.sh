#!/usr/bin/env bash
#
# GitHub #6919 -- `nros_router_env_exec` (scripts/dev/zenohd.sh) sources the
# router prefix's `setup.bash` unless the prefix is sourced, and "sourced" is
# BOTH `<prefix>/lib` on LD_LIBRARY_PATH and AMENT_PREFIX_PATH naming the
# prefix. A stand-in router in a fake prefix reports whether setup.bash ran:
#   * the loader path without AMENT_PREFIX_PATH (#6919's shell) -> sourced;
#   * AMENT_PREFIX_PATH without the loader path (issue 2344's image) -> sourced;
#   * both -> left alone;
#   * neither -> sourced.
# check-router-sourced-twins holds the two Rust launchers to the same rule.
# No router is started on a port.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }

echo "router-sourced-env tests:"

prefix="$tmp/ros"
mkdir -p "$prefix/lib/rmw_zenoh_cpp"
printf '#!/bin/sh\necho "sourced=${NROS_TEST_SETUP_SOURCED:-no}"\n' >"$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"
chmod +x "$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"
echo 'export NROS_TEST_SETUP_SOURCED=yes' >"$prefix/setup.bash"
bin="$prefix/lib/rmw_zenoh_cpp/rmw_zenohd"

start() { # <LD_LIBRARY_PATH> <AMENT_PREFIX_PATH> -> what the router reports
    env -i PATH="$PATH" HOME="$HOME" LD_LIBRARY_PATH="$1" AMENT_PREFIX_PATH="$2" \
        bash -c 'source "$1"; nros_router_env_exec "$2"' _ "$root/scripts/dev/zenohd.sh" "$bin"
}

expect() { # <want> <what> <LD> <AMENT>
    local got
    got="$(start "$3" "$4")"
    if [ "$got" = "sourced=$1" ]; then ok "$2"; else bad "$2: the router reported '$got'"; fi
}

expect yes "the loader path without AMENT_PREFIX_PATH is sourced" "$prefix/lib:/usr/lib" ""
expect yes "AMENT_PREFIX_PATH without the loader path (issue 2344's image) is sourced" "/usr/lib" "$prefix"
expect no "a prefix with both is left alone" "/usr/lib:$prefix/lib" "/opt/other:$prefix"
expect yes "neither is sourced" "" ""

if [ "$failed" -eq 0 ]; then
    echo "router-sourced-env tests: OK"
else
    echo "router-sourced-env tests: FAILED" >&2
    exit 1
fi
