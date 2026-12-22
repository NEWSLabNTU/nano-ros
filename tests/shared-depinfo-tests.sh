#!/usr/bin/env bash
#
# GitHub #7549 -- a compile-check row copies the dep-info of the cargo target
# it shares with sibling rows while a sibling's cargo may be rewriting it.
#
# A stand-in for that cargo holds the build directory's lock exclusively, as
# cargo does for a whole build, and deletes and rewrites a unit's `.d` files
# under it. The copy must neither fail on a file that vanished nor drop one:
# every run sees the whole union. No cargo, no build.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
failed=0
ok() { echo "  ok   $*"; }
bad() { echo "  FAIL $*"; failed=1; }

echo "shared-depinfo tests:"

command -v flock >/dev/null 2>&1 || {
    echo "shared-depinfo: flock(1) is not installed (util-linux); NOT VERIFIED" >&2
    exit 1
}
# The reader under test; NROS_SHARED_DEPINFO_LIB points it at another copy
# (how the race is shown against the reader before the fix).
# shellcheck source=scripts/build/shared-depinfo.sh
source "${NROS_SHARED_DEPINFO_LIB:-$root/scripts/build/shared-depinfo.sh}"

work="$(mktemp -d "${TMPDIR:-/tmp}/shared-depinfo.XXXXXX")"
writer=""
cleanup() {
    if [ -n "$writer" ]; then kill "$writer" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

shared="$work/target"
units=40
cc="$shared/debug/build/zpico-sys-0/out/cc"
mkdir -p "$cc" "$shared/debug/deps"
: > "$shared/debug/.cargo-build-lock"
printf 'demo: src/lib.rs\n' > "$shared/debug/deps/demo.d"
for ((i = 0; i < units; i++)); do
    printf 'obj%d.o: src/unit%d.c\n' "$i" "$i" > "$cc/unit$i.d"
done

# The stand-in cargo: each "build" takes the lock, removes the unit's dep-info,
# and writes it back one file at a time, as the cc crate's compiles do.
(
    while :; do
        flock -x "$shared/debug/.cargo-build-lock" bash -c '
            rm -f "$1"/*.d
            for ((i = 0; i < $2; i++)); do
                printf "obj%d.o: src/unit%d.c\n" "$i" "$i" > "$1/unit$i.d"
            done' _ "$cc" "$units"
    done
) &
writer=$!

runs=60 short=0 errs=0 first_err=""
for ((r = 0; r < runs; r++)); do
    staged="$work/row$r"
    mkdir -p "$staged"
    if ! (_cc_copy_shared_depinfo "$shared" "$staged") 2>"$staged/err"; then
        errs=$((errs + 1))
        [ -n "$first_err" ] || first_err="$(head -1 "$staged/err")"
        continue
    fi
    n="$(grep -c '^obj' "$staged/shared-target.d" || true)"
    [ "$n" = "$units" ] || short=$((short + 1))
    case "$(cat "$staged/shared-target.d")" in
        *"demo: src/lib.rs"*) ;;
        *) short=$((short + 1)) ;;
    esac
done
kill "$writer"
wait "$writer" 2>/dev/null || true
writer=""
if [ "$errs" = 0 ]; then
    ok "$runs copies beside a rebuilding sibling: none failed on a vanished file"
else
    bad "$errs of $runs copies failed beside a rebuilding sibling (first: $first_err)"
fi
if [ "$short" = 0 ]; then
    ok "every completed copy holds the whole union ($units unit files and the crate's own)"
else
    bad "$short of $runs copies dropped dep-info"
fi

# While cargo holds the build lock, the copy waits for it. The lock is held by
# its own process: a lock taken on a descriptor of this shell would be
# inherited by the reader's subshell and never released under it.
mkdir -p "$work/held"
flock -x "$shared/debug/.cargo-build-lock" sleep 2 &
holder=$!
sleep 0.3
(_cc_copy_shared_depinfo "$shared" "$work/held") &
reader=$!
sleep 1
if kill -0 "$reader" 2>/dev/null; then
    ok "the copy waits while the build directory's lock is held"
else
    bad "the copy ran while the build directory's lock was held"
fi
wait "$holder"
if wait "$reader"; then
    ok "and finishes once it is released"
else
    bad "the copy failed after the lock was released"
fi

# Dep-info outside every build directory is still in the union.
mkdir -p "$shared/elsewhere" "$work/outside"
printf 'stray: src/stray.rs\n' > "$shared/elsewhere/stray.d"
(_cc_copy_shared_depinfo "$shared" "$work/outside")
case "$(cat "$work/outside/shared-target.d")" in
    *"stray: src/stray.rs"*) ok "dep-info outside a build directory stays in the union" ;;
    *) bad "dep-info outside a build directory was dropped" ;;
esac

if [ "$failed" = 0 ]; then
    echo "shared-depinfo: all checks passed"
else
    exit 1
fi
