#!/usr/bin/env bash
# #5203 -- the C/C++ compiler launcher the justfile exports as
# CMAKE_<LANG>_COMPILER_LAUNCHER: prints scripts/bin/sccache-no-jobserver, or
# NOTHING (uncached).
#
# The launcher is exported exactly when there is an sccache to run, and WHICH
# sccache is issue 3133's one answer, `nros_sdk_tool_bin_or_path sccache`
# (scripts/lib/sdk-pin.sh): the pinned store copy, else a host install on PATH,
# never a store copy off the pin. That last rule is the hazard this script
# exists for: on newslab-server-241 (2026-12-05) a server started by a stranded
# 0.8.2-nros1 store copy answered no client, so every compile through it hung
# until the server was killed. Exporting the launcher over such a copy would
# hang every C and C++ compile too.
#
# Under just the answer is already in NROS_SCCACHE_REAL (set, possibly empty:
# empty means uncached, which is also how `--set NROS_SCCACHE_REAL ""` turns
# caching off); outside just the same helper answers. The launcher then runs
# that same binary, so the C/C++ and Rust compiles share one server.
# Test: tests/cmake-sccache-launcher-tests.sh.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
if [ -n "${NROS_SCCACHE_REAL+set}" ]; then
    real="$NROS_SCCACHE_REAL"
else
    # shellcheck source=scripts/lib/sdk-pin.sh
    . "$here/../lib/sdk-pin.sh"
    real="$(nros_sdk_tool_bin_or_path sccache)" || real=""
fi
[ -z "$real" ] || printf '%s\n' "$here/../bin/sccache-no-jobserver"
exit 0
