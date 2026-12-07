#!/bin/bash
# tests/cmake-codegen-tool-cache-tests.sh -- phase-478 I24 (GitHub #4067)
#
# A build dir caches `_NANO_ROS_CODEGEN_TOOL` on its first configure, and
# `nros_bootstrap_codegen()` (cmake/NanoRosBootstrapCodegen.cmake) honors a
# cached tool. The island configured a dir with an in-tree CLI, ran a release
# `nros build` into it, and the configure kept running the in-tree binary
# until the RMW dispatch query failed "in-tree nros CLI is STALE".
#
# Two halves, and this gates the CMAKE one:
#
#   * `nros build` passes `-D_NANO_ROS_CODEGEN_TOOL=<its own path>` on every
#     configure -- asserted in Rust (`build_verb_pipeline.rs`,
#     `every_configure_names_the_invoking_nros_as_the_codegen_tool`). Arm B
#     here checks that such a `-D` replaces the cached tool, which is what
#     makes that pass enough.
#   * a bare `cmake` re-configure has no invoker, so the cache is kept; but a
#     cached tool whose `--codegen-version` this tree does not accept is
#     refused AT the bootstrap, naming both sides (arm C, the negative
#     control). Arms A and D are the controls that the refusal does not fire
#     on a usable tool or on a tool that cannot answer.
#
# THE CLI IS STUBBED: the question is what the cmake module does with a
# tool's answer, not what the real CLI answers.
#
# Usage: ./tests/cmake-codegen-tool-cache-tests.sh
# Exit:  0 all assertions held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"

MODULE="$PROJECT_ROOT/cmake/NanoRosBootstrapCodegen.cmake"
VERSION_RANGE="$PROJECT_ROOT/packages/core/nros-core/src/codegen_version.range"

FAILURES=0
CHECKS=0
fail() { log_error "$*"; FAILURES=$((FAILURES + 1)); }
check() { CHECKS=$((CHECKS + 1)); }

for f in "$MODULE" "$VERSION_RANGE"; do
    [ -f "$f" ] || { fail "missing: $f"; exit 1; }
done
if ! command -v cmake >/dev/null 2>&1; then
    fail "cmake is not on PATH -- this test cannot report a verdict without it"
    exit 1
fi

# The tree's accepted range, through the one shell/Python reader (issue 3148).
if ! range="$(python3 "$PROJECT_ROOT/scripts/lib/codegen_range.py" "$VERSION_RANGE")"; then
    fail "cannot read the accepted range from $VERSION_RANGE"
    exit 1
fi
min="${range% *}"
max="${range#* }"

init_test_tmpdir "nros-codegen-tool-cache"
trap 'cleanup_test_tmpdir' EXIT
T="$TEST_TMPDIR"

# stub <path> <answer|fail>: a `nros` that answers `--codegen-version`.
stub() {
    if [ "$2" = fail ]; then
        printf '#!/bin/sh\nexit 2\n' >"$1"
    else
        printf '#!/bin/sh\n[ "$1" = --codegen-version ] && echo %s\n' "$2" >"$1"
    fi
    chmod +x "$1"
}

mkdir -p "$T/src"
cat >"$T/src/CMakeLists.txt" <<EOF
cmake_minimum_required(VERSION 3.22)
project(codegen_tool_cache NONE)
include("$MODULE")
nros_bootstrap_codegen()
message(STATUS "TOOL=\${_NANO_ROS_CODEGEN_TOOL}")
EOF

configure() {
    # The ambient environment must not pick the tool: no NROS_CLI.
    env -u NROS_CLI cmake -S "$T/src" -B "$T/build" "$@" >"$T/out" 2>&1
}
cached_tool() {
    sed -n "s/^_NANO_ROS_CODEGEN_TOOL:[A-Z]*=//p" "$T/build/CMakeCache.txt"
}

stub "$T/tool-a" "$max"
stub "$T/tool-b" "$min"

# A. a usable cached tool is kept by a bare re-configure.
check
if configure -D_NANO_ROS_CODEGEN_TOOL="$T/tool-a" && configure \
    && [ "$(cached_tool)" = "$T/tool-a" ]; then
    log_success "A: a bare re-configure keeps a usable cached tool"
else
    fail "A: expected tool-a kept; cache has '$(cached_tool)'"; cat "$T/out"
fi

# B. the invoker's `-D` replaces the cached tool (what `nros build` passes).
check
if configure -D_NANO_ROS_CODEGEN_TOOL="$T/tool-b" && [ "$(cached_tool)" = "$T/tool-b" ] \
    && grep -q "TOOL=$T/tool-b" "$T/out"; then
    log_success "B: a configure naming another tool uses it"
else
    fail "B: expected tool-b; cache has '$(cached_tool)'"; cat "$T/out"
fi

# C. the cached tool now emits a version this tree refuses: a bare
#    re-configure stops at the bootstrap, naming the tool and both numbers.
check
stub "$T/tool-b" 999999
if configure; then
    fail "C: a cached tool emitting 999999 configured (accepts $min..$max)"; cat "$T/out"
elif grep -q "cached CLI:        $T/tool-b" "$T/out" \
    && grep -q "it emits codegen:  999999" "$T/out" \
    && grep -q "this tree accepts: $min..$max" "$T/out"; then
    log_success "C: a cached tool this tree cannot use is refused at configure"
else
    fail "C: refused, but not with the bootstrap's message"; cat "$T/out"
fi

# D. a tool that cannot answer `--codegen-version` is not refused -- and the
#    configure SAYS the check did not run (issue 3148; it used to be silent).
check
stub "$T/tool-b" fail
if ! configure; then
    fail "D: a tool with no codegen-version answer was refused"; cat "$T/out"
elif grep -q "codegen version not checked -- $T/tool-b does not answer" "$T/out"; then
    log_success "D: a tool with no codegen-version answer continues, with a line saying so"
else
    fail "D: continued, but printed no 'not checked' line"; cat "$T/out"
fi

# E/F. the tree's range file absent (a STATUS line, continue) and malformed (a
#      FATAL_ERROR naming it), through the configure's own reader pointed at a
#      fake tree.
mkdir -p "$T/range-src" "$T/fake/packages/core/nros-core/src"
cat >"$T/range-src/CMakeLists.txt" <<EOF
cmake_minimum_required(VERSION 3.22)
project(codegen_range_file NONE)
include("$PROJECT_ROOT/cmake/NanoRosCodegenCore.cmake")
set(_NROS_CODEGEN_CORE_TREE "$T/fake" CACHE INTERNAL "" FORCE)
nros_codegen_accepted_range(_lo _hi)
message(STATUS "RANGE=[\${_lo}..\${_hi}]")
EOF
range_configure() {
    rm -rf "$T/range-build"
    env -u NROS_CLI cmake -S "$T/range-src" -B "$T/range-build" >"$T/out" 2>&1
}
check
if range_configure \
    && grep -q "codegen version not checked -- $T/fake/packages/core/nros-core/src/codegen_version.range is absent" "$T/out" \
    && grep -q 'RANGE=\[\.\.\]' "$T/out"; then
    log_success "E: an absent range file continues, with a line saying so"
else
    fail "E: an absent range file was not reported, or did not continue"; cat "$T/out"
fi
check
printf '21 18\n' >"$T/fake/packages/core/nros-core/src/codegen_version.range"
if range_configure; then
    fail "F: a malformed range file (min > max) configured"; cat "$T/out"
# cmake wraps the message, so the path and the verdict are separate lines.
elif grep -q "fake/packages/core/nros-core/src/codegen_version.range" "$T/out" \
    && grep -q "is malformed" "$T/out"; then
    log_success "F: a malformed range file stops the configure, naming it"
else
    fail "F: refused, but not naming the malformed file"; cat "$T/out"
fi

echo "cmake-codegen-tool-cache: $CHECKS checks, $FAILURES failure(s)"
[ "$FAILURES" -eq 0 ]
