#!/bin/bash
# tests/cmake-stale-launcher-tests.sh -- #5672
#
# CMake reads the CMAKE_<LANG>_COMPILER_LAUNCHER ENVIRONMENT variable only to
# initialize a new cache. A reconfigure with it empty keeps the cached
# launcher, so a build dir configured while the justfile exported
# sccache-no-jobserver kept it after no sccache resolved, and every compile
# failed with rc 127. `nros_cmake_launcher_defs` (cmake-cache-guard.sh rule 6)
# passes a SET environment value as an explicit -D. Asserted against a real
# cmake, through `nros_cmake_configure_if_needed`:
#
#   0. negative control: a bare reconfigure with the environment emptied keeps
#      the cached launcher (the defect, measured, so the test cannot pass over
#      a cmake that behaves differently);
#   1. through the helper, the same sequence clears it, and the build then
#      compiles after the launcher is deleted;
#   2. a caller's own -D wins over the environment;
#   3. an UNSET environment variable adds nothing, so the cache's answer stands;
#   4. a launcher path with a space survives as one argument.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
fail=0
command -v cmake >/dev/null || { echo "  FAIL cmake is not on PATH"; exit 1; }

# shellcheck source=scripts/build/cmake-incremental.sh
. "$ROOT/scripts/build/cmake-incremental.sh"

mkdir -p "$WORK/src" "$WORK/with space"
printf 'cmake_minimum_required(VERSION 3.20)\nproject(l C)\nadd_library(x STATIC x.c)\n' \
    > "$WORK/src/CMakeLists.txt"
echo 'int x(void) { return 0; }' > "$WORK/src/x.c"
for l in "$WORK/L" "$WORK/with space/L"; do
    printf '#!/bin/sh\nexec "$@"\n' > "$l"
    chmod +x "$l"
done

cached() { sed -n 's/^CMAKE_C_COMPILER_LAUNCHER:[A-Z]*=//p' "$1/CMakeCache.txt"; }
check() { # <label> <want> <got>
    if [ "$2" = "$3" ]; then echo "  ok   $1"; else
        echo "  FAIL $1: cached launcher is '$3', want '$2'"; fail=1; fi
}

unset CMAKE_C_COMPILER_LAUNCHER CMAKE_CXX_COMPILER_LAUNCHER

# 0. The defect, measured with cmake alone.
CMAKE_C_COMPILER_LAUNCHER="$WORK/L" cmake -S "$WORK/src" -B "$WORK/b0" >/dev/null
CMAKE_C_COMPILER_LAUNCHER= cmake -S "$WORK/src" -B "$WORK/b0" >/dev/null
check "control: cmake keeps a cached launcher when the environment empties" \
    "$WORK/L" "$(cached "$WORK/b0")"

# 1. Through the helper, the empty environment clears it.
CMAKE_C_COMPILER_LAUNCHER="$WORK/L" \
    nros_cmake_configure_if_needed "$WORK/src" "$WORK/b1" >/dev/null
check "a set environment launcher is configured" "$WORK/L" "$(cached "$WORK/b1")"
CMAKE_C_COMPILER_LAUNCHER= \
    nros_cmake_configure_if_needed "$WORK/src" "$WORK/b1" >/dev/null
check "an emptied environment clears the cached launcher" "" "$(cached "$WORK/b1")"
mv "$WORK/L" "$WORK/L.gone"
if cmake --build "$WORK/b1" >"$WORK/b1.log" 2>&1; then
    echo "  ok   the build compiles after the launcher is deleted"
else
    echo "  FAIL the build still runs the deleted launcher:"; sed 's/^/       /' "$WORK/b1.log"; fail=1
fi
mv "$WORK/L.gone" "$WORK/L"

# 2. A caller's own -D wins.
CMAKE_C_COMPILER_LAUNCHER= nros_cmake_configure_if_needed "$WORK/src" "$WORK/b2" \
    "-DCMAKE_C_COMPILER_LAUNCHER=$WORK/L" >/dev/null
check "a caller's own -D wins over the environment" "$WORK/L" "$(cached "$WORK/b2")"

# 3. Unset adds nothing: the cache's answer stands.
CMAKE_C_COMPILER_LAUNCHER="$WORK/L" \
    nros_cmake_configure_if_needed "$WORK/src" "$WORK/b3" >/dev/null
nros_cmake_launcher_defs
if [ "${#NROS_CMAKE_LAUNCHER_DEFS[@]}" -eq 0 ]; then
    echo "  ok   an unset environment adds no -D"
else
    echo "  FAIL an unset environment added: ${NROS_CMAKE_LAUNCHER_DEFS[*]}"; fail=1
fi
check "an unset environment keeps the cached launcher" "$WORK/L" "$(cached "$WORK/b3")"

# 4. A path with a space is one argument.
CMAKE_C_COMPILER_LAUNCHER="$WORK/with space/L" \
    nros_cmake_configure_if_needed "$WORK/src" "$WORK/b4" >/dev/null
check "a launcher path with a space survives" "$WORK/with space/L" "$(cached "$WORK/b4")"

if [ "$fail" -ne 0 ]; then
    echo "cmake-stale-launcher-tests: FAILED"
    exit 1
fi
echo "cmake-stale-launcher-tests: OK"
