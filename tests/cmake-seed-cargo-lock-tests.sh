#!/usr/bin/env bash
# tests/cmake-seed-cargo-lock-tests.sh -- GitHub #7550.
#
# WHAT THIS MEASURES
#
# `nros_seed_cargo_lock` (cmake/NanoRosCli.cmake) holds a cargo root that a
# configure GENERATES to the registry pin set (`locks/cargo-registry.lock`),
# then completes it offline. A Zephyr image generates ONE such root for both of
# its API crates (`nros/image`, members `nros-c` and `nros-cpp`), so the root
# is seeded and completed once per member. The completion prunes every pin the
# graph does not use, and the lock check that decided "already seeded" read
# only the packages present. So the second member's packages were resolved
# fresh, against the index, off the pins: `zerocopy 0.8.66` against a pinned
# 0.8.50, silently where the cargo cache held 0.8.66 and as a "builds
# UNSEEDED" warning where it did not (the tier 1 fixture build of run
# 51072657162).
#
# Cases, each on the image generator in script mode (no build):
#   1  a fresh root seeded for nros-cpp alone holds the pinned zerocopy
#   2  the same root after nros-c then nros-cpp holds it too, with no
#      UNSEEDED warning (the defect; reverting the fix turns this red)
#   3  a complete lock already on the pins is left untouched (no rewrite)
#   4  a lock moved off the pins (zerocopy edited to another 0.8 version) is
#      brought back onto them
#
# PRECONDITIONS: cmake, this checkout's `nros`, and a cargo cache holding the
# pinned crates (`nros setup --crates`). Case 1 is the cache probe: if a fresh
# nros-cpp root cannot be seeded, nothing below can say anything, so the run is
# a REPORTED skip, never a pass.
#
# Usage: ./tests/cmake-seed-cargo-lock-tests.sh
# Exit:  0 all assertions held (or a reported skip); 1 otherwise.
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=scripts/build/check-skip.sh
. "$ROOT/scripts/build/check-skip.sh"
# shellcheck source=scripts/build/cargo.sh
source "$ROOT/scripts/build/cargo.sh"

if ! command -v cmake >/dev/null 2>&1; then
    nros_check_skip seed-cargo-lock "missing host tool: cmake"
    exit 0
fi
if ! NROS_BIN="$(nros_cli_bin --checkout-only 2>/dev/null)"; then
    nros_check_skip seed-cargo-lock \
        "NOT VERIFIED -- this checkout built no \`nros\` (run \`just setup-cli\`)"
    exit 0
fi
PATH="$(dirname "$NROS_BIN"):$PATH"
export PATH

mkdir -p "$ROOT/tmp"
WORK="$(mktemp -d "$ROOT/tmp/seed-cargo-lock.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

pass=0
fail=0
ok() { echo "  ok    $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL  $1" >&2; fail=$((fail + 1)); }

# The version a lock (or the pin set) holds for package $2.
version_of() { # <lock> <name>
    awk -v n="$2" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print; exit }' "$1"
}
PIN="$(version_of "$ROOT/locks/cargo-registry.lock" zerocopy)"
if [ -z "$PIN" ]; then
    bad "the pin set holds a zerocopy pin to test against"
    exit 1
fi

gen() { # <root> <flavor> <log>
    cmake -DNROS_IMAGE_FLAVOR="$2" -DNROS_IMAGE_RMW=zenoh -DNROS_IMAGE_EDITION=humble \
        -DNROS_IMAGE_OUT_DIR="$1/nros-$2" -DNROS_IMAGE_WORKSPACE_DIR="$1" \
        "-DNROS_IMAGE_API_FEATURES=platform-zephyr" \
        -P "$ROOT/cmake/NanoRosImageCrate.cmake" > "$3" 2>&1
}
# CMake wraps a WARNING's text to a fixed width, so where the line breaks
# depends on the length of the root's path: under a checkout at
# `/__w/nano-ros/nano-ros` (the hosted runner) it fell between "builds" and
# "UNSEEDED", a line-based grep missed the warning, and an unprovisioned cache
# read as a seeded root. Match across any whitespace.
flat() { tr -s ' \n' '  ' < "$1"; }
unseeded() { flat "$1" | grep -q 'builds UNSEEDED'; }

# 1 -- the cache probe.
r1="$WORK/one"
# Only the UNSEEDED warning is the missing precondition: the seed path warns
# over a cache it cannot complete from and never fails the generator. A
# generation that FAILS is a defect (a stale CLI, a cmake error), so it is
# reported as one, not read as an unprovisioned cache.
if ! gen "$r1" cpp "$WORK/1.log"; then
    bad "1: the nros-cpp generation failed:"
    tail -n 15 "$WORK/1.log" | sed 's/^/        /' >&2
    echo "seed-cargo-lock: $pass passed, $fail failed"
    exit 1
fi
if unseeded "$WORK/1.log"; then
    nros_check_skip seed-cargo-lock \
        "NOT VERIFIED -- a fresh nros-cpp image root cannot be seeded here (is the cargo cache provisioned? \`nros setup --crates\`): $(flat "$WORK/1.log" | grep -o 'builds UNSEEDED.\{0,240\}')"
    exit 0
fi
got="$(version_of "$r1/Cargo.lock" zerocopy)"
[ "$got" = "$PIN" ] && ok "1: a fresh nros-cpp root holds the pinned zerocopy $PIN" \
    || bad "1: a fresh nros-cpp root holds zerocopy '$got', not the pinned $PIN"

# 2 -- the defect: one root, the C member first.
r2="$WORK/two"
gen "$r2" c "$WORK/2c.log" || bad "2: the nros-c generation failed"
gen "$r2" cpp "$WORK/2cpp.log" || bad "2: the nros-cpp generation failed"
if unseeded "$WORK/2cpp.log"; then
    bad "2: nros-cpp after nros-c in one root warns UNSEEDED:"
    grep -A4 'UNSEEDED' "$WORK/2cpp.log" | sed 's/^/        /' >&2
else
    ok "2: nros-cpp after nros-c in one root is seeded"
fi
got="$(version_of "$r2/Cargo.lock" zerocopy)"
[ "$got" = "$PIN" ] && ok "2: ...and holds the pinned zerocopy $PIN" \
    || bad "2: ...but holds zerocopy '$got', not the pinned $PIN"
[ ! -e "$r2/Cargo.lock.nros-prev" ] && ok "2: no set-aside lock left behind" \
    || bad "2: a set-aside Cargo.lock.nros-prev was left behind"

# 3 -- a complete lock on the pins is not rewritten.
[ -f "$r2/Cargo.lock" ] || bad "3: the shared root holds no Cargo.lock to compare"
before="$(stat -c %Y.%s "$r2/Cargo.lock")"
sleep 1
gen "$r2" cpp "$WORK/3.log" || bad "3: the repeat generation failed"
after="$(stat -c %Y.%s "$r2/Cargo.lock")"
[ "$before" = "$after" ] && ok "3: a complete lock on the pins is left untouched" \
    || bad "3: a complete lock on the pins was rewritten ($before -> $after)"

# 4 -- a drifted lock comes back onto the pins.
sed -i "/^name = \"zerocopy\"\$/{n;s/version = \"$PIN\"/version = \"0.8.1\"/}" "$r2/Cargo.lock"
if [ "$(version_of "$r2/Cargo.lock" zerocopy)" != "0.8.1" ]; then
    bad "4: the test could not move the lock off the pins"
else
    gen "$r2" cpp "$WORK/4.log" || bad "4: the generation failed"
    got="$(version_of "$r2/Cargo.lock" zerocopy)"
    [ "$got" = "$PIN" ] && ok "4: a lock moved off the pins is brought back to zerocopy $PIN" \
        || bad "4: a lock moved off the pins still holds zerocopy '$got'"
fi

echo "seed-cargo-lock: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
