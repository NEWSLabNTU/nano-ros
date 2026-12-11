#!/usr/bin/env bash
# #6000 -- the two-program owned entry, configured AGAIN in the same sysbuild
# build dir, the way a reused dir is: the sysbuild cache and each image's
# cache outlive the run that wrote them. A fresh dir cannot show a stale entry,
# so this row records the image caches after each of four configures, and
# tests/west_hand_written_entry.rs asserts them:
#
#   a   `nros build ... -- --cmake-only`, then the same dir with two probe
#       carriers added: NROS_TEST_DROPPED=old and NROS_TEST_EMPTIED=filled;
#   b   NROS_TEST_DROPPED dropped from the carrier list (its value stays in
#       the sysbuild cache, as a stale -D does) and NROS_TEST_EMPTIED passed
#       empty;
#   c   no programs named (`-DNROS_ZEPHYR_PROGRAMS=`): neither the sysbuild
#       cache nor the default image may keep a program, or the default image
#       would still build one program and skip the rest. (`nros build` never
#       makes this configure -- one program is a plain west build in its own
#       dir -- so it is expected to fail: the image, told no program, imports
#       no carriers. What it must not do is carry the old program forward.)
#
# The probes are read by nothing; they only ride the carrier mechanism.
#
#   build.sh <out-dir>
#
# Into <out-dir>: `<state>/<image>.CMakeCache.txt` for a and b, and for c
# `c/exit`, `c/stderr`, the sysbuild cache and the default image's cache. Exits non-zero only if a
# step that must configure does not.
set -euo pipefail
out="$1"
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ws="$out/ws"
rm -rf "$ws" "$out/a" "$out/b" "$out/c"
mkdir -p "$ws" "$out/a" "$out/b" "$out/c"
cp -r "$here/src" "$here/.colcon_workspace" "$ws/"

(cd "$ws" && nros build two_prog_bringup:zephyr_zenoh -- --cmake-only) >"$out/nros-build.log" 2>&1

sys="$(ls -d "$ws"/build/*/two_prog_bringup__zephyr_zenoh_west_sysbuild)"
app="$ws/src/two_prog"
cache_value() { sed -n "s/^$1:[A-Z]*=//p" "$sys/CMakeCache.txt" | head -n 1; }
carriers="$(cache_value NROS_SYSBUILD_CARRIERS)"
zephyr_base="$(cache_value ZEPHYR_BASE)"
[ -n "$carriers" ] && [ -n "$zephyr_base" ] || {
    echo "build.sh: the first configure left no carrier list or ZEPHYR_BASE in $sys" >&2
    exit 1
}
west_again() {
    ZEPHYR_BASE="$zephyr_base" west build --sysbuild -d "$sys" "$app" --cmake-only -- "$@"
}
record() {
    local state="$1" image
    for image in two_prog prog_large; do
        if [ -f "$sys/$image/CMakeCache.txt" ]; then
            cp "$sys/$image/CMakeCache.txt" "$out/$state/$image.CMakeCache.txt"
        fi
    done
}

west_again -DNROS_TEST_DROPPED=old -DNROS_TEST_EMPTIED=filled \
    "-DNROS_SYSBUILD_CARRIERS=$carriers;NROS_TEST_DROPPED;NROS_TEST_EMPTIED" \
    >"$out/a/west.log" 2>&1
record a

west_again -DNROS_TEST_EMPTIED= "-DNROS_SYSBUILD_CARRIERS=$carriers;NROS_TEST_EMPTIED" \
    >"$out/b/west.log" 2>&1
record b

rc=0
west_again -DNROS_ZEPHYR_PROGRAMS= >"$out/c/stdout" 2>"$out/c/stderr" || rc=$?
printf '%s\n' "$rc" >"$out/c/exit"
cp "$sys/CMakeCache.txt" "$out/c/sysbuild.CMakeCache.txt"
cp "$sys/two_prog/CMakeCache.txt" "$out/c/two_prog.CMakeCache.txt"
