#!/usr/bin/env bash
# #5203 -- the C/C++ compiler launcher the justfile exports as
# CMAKE_<LANG>_COMPILER_LAUNCHER: prints scripts/bin/sccache-no-jobserver, or
# NOTHING (uncached).
#
# Only when the `sccache` on PATH IS the store's copy of the version
# nros-sdk-index.toml pins. An older sccache is a hazard, not a slower cache:
# on newslab-server-241 (2026-12-05) a server started by the store's
# 0.8.2-nros1 answered no client, so every compile through it hung until the
# server was killed. With the Rust wrapper alone that hung rustc; exporting
# the launcher would hang every C and C++ compile too. So:
#
#   no sccache on PATH       -> nothing, silently (uncached, as before)
#   the pinned store copy    -> the launcher
#   any other sccache        -> nothing, and one line on stderr saying why
#
# "Pinned" is a PATH, never a version parse: `<store>/sdk/sccache/<pin>/bin/
# sccache`, the pin read by the one shell reader (scripts/lib/sdk-pin.sh) and
# the store by scripts/lib/store-root.sh, the way activate.sh decides what it
# puts on PATH. Test: tests/cmake-sccache-launcher-tests.sh.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=scripts/lib/sdk-pin.sh
. "$here/../lib/sdk-pin.sh"
# shellcheck source=scripts/lib/store-root.sh
. "$here/../lib/store-root.sh"

found="$(command -v sccache 2>/dev/null)" || exit 0
pin="$(nros_sdk_pinned_version sccache)" || {
    echo "nano-ros: C/C++ compiles are uncached: nros-sdk-index.toml pins no sccache" >&2
    exit 0
}
root="$(nros_store_root 2>/dev/null)" || exit 0
want="$root/sdk/sccache/$pin/bin/sccache"
if [ -x "$want" ] && [ "$(readlink -f "$found")" = "$(readlink -f "$want")" ]; then
    printf '%s\n' "$here/../bin/sccache-no-jobserver"
else
    echo "nano-ros: C/C++ compiles are uncached: the sccache on PATH ($found) is not the pinned $pin; \`nros setup --tool sccache\` provisions it" >&2
fi
exit 0
