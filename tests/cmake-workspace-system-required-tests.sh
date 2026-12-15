#!/bin/bash
# tests/cmake-workspace-system-required-tests.sh -- issue 1261
#
# A WORKSPACE WHOSE BRINGUP DECLARES A CAPABILITY MUST NAME IT AS `SYSTEM`.
#
# `nano_ros_workspace()` resolves the capability axes (`NROS_FEATURES`)
# only from its `SYSTEM` argument, while codegen reads the same declaration
# through `nros configure`. A root that omitted SYSTEM therefore built nros-cpp
# without `param-services` and generated code that calls
# `nros_cpp_register_parameter_services`. The disagreement surfaced at LINK,
# as an undefined symbol in a build that had configured cleanly.
#
# WHAT IS ASSERTED
#
#   A. THE REFUSAL. A bringup declaring `param_services`, a root with no
#      SYSTEM: configure FAILS, naming `SYSTEM demo_bringup` and the missing
#      SYSTEM argument.
#   B. SYSTEM GIVEN. The same workspace with `SYSTEM demo_bringup`: the
#      refusal does not fire. (The configure may stop later for reasons this
#      test does not own -- an unsynced workspace has no model -- so B asserts
#      the ABSENCE of the refusal, not a green configure.)
#   C. NO BRINGUP. A workspace with no bringup at all: "workspaces without a
#      Bringup pkg are valid", so the refusal does not fire and the configure
#      succeeds.
#
#   M. A GROUPED BRINGUP (#6333). The bringup at `src/<group>/demo_bringup`
#      states per-image knob rows and the root names no image: refused as the
#      flat one is. A reader that looked only at `src/demo_bringup` skipped it
#      and built with the defaults.
#   O. SYSTEM TWICE: the same bringup name in two group folders is refused,
#      naming both, so the order of a walk never picks the system.toml.
#   N. SYSTEM NOT THERE, or with no system.toml: refused, naming where it
#      looked, never configured without the settings.
#
# A is the case the gate exists for, and B and C keep the refusal from being a
# blanket "SYSTEM is required", which would break every bringup-less
# workspace `nros build` generates.
#
# PRECONDITIONS ARE HARD FAILURES; skipping belongs in the `just` recipe.
#
# Usage: ./tests/cmake-workspace-system-required-tests.sh
# Exit:  0 all assertions held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"
# shellcheck source=../scripts/lib/grep-q.sh
source "$PROJECT_ROOT/scripts/lib/grep-q.sh"

FAILURES=0

fail() {
    log_error "$*"
    FAILURES=$((FAILURES + 1))
}

for _t in cmake c++; do
    if ! command -v "$_t" >/dev/null 2>&1; then
        fail "$_t is not on PATH -- this test cannot report a verdict without it"
        exit 1
    fi
done

# shellcheck source=scripts/build/cargo.sh
source "$PROJECT_ROOT/scripts/build/cargo.sh"
# issue 1850 — this checkout's CLI, or the explicit $NROS_CLI the gate passes.
NROS_BIN="$(nros_cli_bin --checkout-only)" || NROS_BIN=""
if [ -z "$NROS_BIN" ]; then
    fail "in-tree CLI not built at $NROS_BIN -- run \`just setup-cli\`"
    exit 1
fi
# Same env discipline as the sibling probe tests (issues 0363, 1280).
export PATH="$(dirname "$NROS_BIN"):$PATH"
export nano_ros_ROOT="$PROJECT_ROOT"
export NROS_WORKSPACE="$PROJECT_ROOT"
export NROS_REPO_DIR="$PROJECT_ROOT"

init_test_tmpdir "nros-workspace-system-required"
trap 'cleanup_test_tmpdir' EXIT

# write_ws <dir> <with-bringup:0|1>
write_ws() {
    local ws="$1"
    mkdir -p "$ws/root"
    if [ "$2" = 1 ]; then
        mkdir -p "$ws/src/demo_bringup"
        printf '%s\n' '<?xml version="1.0"?>' '<package format="3">' \
            '  <name>demo_bringup</name>' '  <version>0.0.0</version>' \
            '  <description>t</description>' '  <maintainer email="t@t">t</maintainer>' \
            '  <license>Apache-2.0</license>' '</package>' \
            > "$ws/src/demo_bringup/package.xml"
        printf '%s\n' '[system]' 'name = "t1261"' 'rmw = "zenoh"' 'domain_id = 0' \
            'features = ["param_services"]' \
            > "$ws/src/demo_bringup/system.toml"
    fi
}

# write_root <ws> <system-line>
write_root() {
    printf '%s\n' 'cmake_minimum_required(VERSION 3.22)' \
        'project(t1261 LANGUAGES C CXX)' \
        'find_package(nano_ros REQUIRED COMPONENTS workspace)' \
        'nano_ros_workspace(' '    WORKSPACE_ROOT ".."' '    BACKEND zenoh' \
        '    PLATFORM "posix"' "$2" '    SUBDIRS' ')' > "$1/root/CMakeLists.txt"
}

# configure <ws> <log> -> sets RC
configure() {
    RC=0
    cmake -S "$1/root" -B "$1/root/b" -Dnano_ros_ROOT="$PROJECT_ROOT" >"$2" 2>&1 || RC=$?
}

# ---- A: capability declared, SYSTEM omitted -> refused -------------------
A="$TEST_TMPDIR/a"
write_ws "$A" 1
write_root "$A" ""
configure "$A" "$TEST_TMPDIR/a.log"
if [ "$RC" -eq 0 ]; then
    fail "A: configure succeeded with SYSTEM omitted over a bringup declaring param_services"
fi
if ! nros_grep_q 'SYSTEM demo_bringup' "$TEST_TMPDIR/a.log" \
    || ! nros_grep_q 'no SYSTEM argument' "$TEST_TMPDIR/a.log"; then
    fail "A: the refusal does not name \`SYSTEM demo_bringup\` and the declared capabilities:"
    tail -15 "$TEST_TMPDIR/a.log" >&2
fi

# ---- B: SYSTEM given -> no refusal ------------------------------------------
B="$TEST_TMPDIR/b"
write_ws "$B" 1
write_root "$B" "    SYSTEM demo_bringup"
configure "$B" "$TEST_TMPDIR/b.log"
if nros_grep_q 'no SYSTEM argument' "$TEST_TMPDIR/b.log"; then
    fail "B: the refusal fired although SYSTEM was given"
    tail -15 "$TEST_TMPDIR/b.log" >&2
fi

# ---- C: no bringup -> no refusal, configure succeeds -----------------------
C="$TEST_TMPDIR/c"
write_ws "$C" 0
write_root "$C" ""
configure "$C" "$TEST_TMPDIR/c.log"
if [ "$RC" -ne 0 ] || nros_grep_q 'no SYSTEM argument' "$TEST_TMPDIR/c.log"; then
    fail "C: a bringup-less workspace did not configure cleanly (rc=$RC)"
    tail -15 "$TEST_TMPDIR/c.log" >&2
fi

# ---- M: a grouped bringup is read, not skipped -------------------------------
for at in src/demo_bringup src/grp/demo_bringup; do
    MG="$TEST_TMPDIR/m-$(basename "$(dirname "$at")")"
    write_ws "$MG" 1
    printf '%s\n' '' '[image.linux]' 'board = "linux"' '[image.linux.knobs.zenoh]' \
        'max_queryables = 9' >> "$MG/src/demo_bringup/system.toml"
    if [ "$at" != src/demo_bringup ]; then
        mkdir -p "$MG/src/grp"
        mv "$MG/src/demo_bringup" "$MG/src/grp/"
    fi
    write_root "$MG" "    SYSTEM demo_bringup
    NO_PLAN"
    configure "$MG" "$MG.log"
    if [ "$RC" -eq 0 ] || ! nros_grep_q 'states per-image' "$MG.log"; then
        fail "M: per-image rows of a bringup at $at did not refuse a configure that names no image (rc=$RC)"
        tail -15 "$MG.log" >&2
    fi
done

# ---- O: one bringup name in two group folders is refused ----------------------
O="$TEST_TMPDIR/o"
write_ws "$O" 1
mkdir -p "$O/src/a" "$O/src/b"
cp -r "$O/src/demo_bringup" "$O/src/a/"
mv "$O/src/demo_bringup" "$O/src/b/"
write_root "$O" "    SYSTEM demo_bringup
    NO_PLAN"
configure "$O" "$TEST_TMPDIR/o.log"
tr -d '[:space:]' <"$TEST_TMPDIR/o.log" >"$TEST_TMPDIR/o.flat"
if [ "$RC" -eq 0 ] || ! nros_grep_q 'isintwoplaces' "$TEST_TMPDIR/o.flat" \
    || ! nros_grep_q '/o/src/a/demo_bringup' "$TEST_TMPDIR/o.flat" \
    || ! nros_grep_q '/o/src/b/demo_bringup' "$TEST_TMPDIR/o.flat"; then
    fail "O: a SYSTEM in two group folders was not refused naming both (rc=$RC)"
    tail -15 "$TEST_TMPDIR/o.log" >&2
fi

# ---- N: a missing bringup or system.toml is refused, naming the path ----------
N="$TEST_TMPDIR/n"
write_ws "$N" 1
write_root "$N" "    SYSTEM other_bringup"
configure "$N" "$TEST_TMPDIR/n1.log"
# CMake wraps a message at its own width: match with the spaces taken out.
tr -d '[:space:]' <"$TEST_TMPDIR/n1.log" >"$TEST_TMPDIR/n1.flat"
if [ "$RC" -eq 0 ] || ! nros_grep_q 'SYSTEM`other_bringup`isnotapackage' "$TEST_TMPDIR/n1.flat"; then
    fail "N: a SYSTEM that is no package was not refused by name (rc=$RC)"
    tail -15 "$TEST_TMPDIR/n1.log" >&2
fi
rm "$N/src/demo_bringup/system.toml"
write_root "$N" "    SYSTEM demo_bringup"
configure "$N" "$TEST_TMPDIR/n2.log"
tr -d '[:space:]' <"$TEST_TMPDIR/n2.log" >"$TEST_TMPDIR/n2.flat"
if [ "$RC" -eq 0 ] || ! nros_grep_q 'n/src/demo_bringup/system.toml,sothesettings' "$TEST_TMPDIR/n2.flat"; then
    fail "N: a SYSTEM with no system.toml was not refused naming the file (rc=$RC)"
    tail -15 "$TEST_TMPDIR/n2.log" >&2
fi

# ---- D-G: the WEST road (zephyr module's `nros_resolve_image_features`) -----
#
# The module runs inside `find_package(Zephyr)`, so the macro is driven here in
# script mode with the two inputs it reads from that configure:
# APPLICATION_SOURCE_DIR and the resolved CLI.
#
#   D. NROS_FEATURES unset -> it becomes the image's axes: the declared ones
#      plus the stock default's `rosout`.
#   E. set, missing a declared axis -> refused, naming the axis and 1261.
#   F. set to a superset -> left alone.
#   G. an application in no workspace -> left undefined (the standalone app).
W="$TEST_TMPDIR/w"
write_ws "$W" 1
printf '%s\n' '[system]' 'name = "t1261"' 'rmw = "zenoh"' 'domain_id = 0' \
    'features = ["param_services", "lifecycle"]' '' \
    '[image.zephyr]' 'board = "zephyr"' > "$W/src/demo_bringup/system.toml"
mkdir -p "$W/src/zephyr_entry" "$TEST_TMPDIR/standalone/app"
# C1 alone (`nros dev bindings`): the query below reads what the sync wrote.
# A full `nros configure` refuses this image (no launch file, so no model to
# derive its entity counts from) and, since issue 3087, exits non-zero on it.
if ! (cd "$W" && "$NROS_BIN" dev bindings) >"$TEST_TMPDIR/w-sync.log" 2>&1; then
    fail "D-G: \`nros dev bindings\` of the synthetic west workspace failed:"
    tail -15 "$TEST_TMPDIR/w-sync.log" >&2
fi
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosImageAgreement.cmake")' \
    'nros_resolve_image_features()' \
    'if(DEFINED NROS_FEATURES)' \
    '  message(STATUS "RESULT=[${NROS_FEATURES}]")' \
    'else()' \
    '  message(STATUS "RESULT=<undefined>")' \
    'endif()' > "$TEST_TMPDIR/probe.cmake"

# probe <app-dir> <log> [-DNROS_FEATURES=...] -> sets RC
probe() {
    local app="$1" log="$2"
    shift 2
    RC=0
    (cd "$TEST_TMPDIR" && cmake -DNROS_REPO_DIR="$PROJECT_ROOT" \
        -DAPPLICATION_SOURCE_DIR="$app" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" \
        "$@" -P "$TEST_TMPDIR/probe.cmake") >"$log" 2>&1 || RC=$?
}

# The declared `param_services` and `lifecycle`, plus the `rosout` writer of
# the stock node interfaces every image gets by default.
probe "$W/src/zephyr_entry" "$TEST_TMPDIR/d.log"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'RESULT=\[param_services;lifecycle;rosout;sim_time\]' "$TEST_TMPDIR/d.log"; then
    fail "D: an unset NROS_FEATURES did not become the image's axes (rc=$RC)"
    tail -15 "$TEST_TMPDIR/d.log" >&2
    # Issue 2180: the macro's empty answer has three causes and it reported
    # none. Ask the CLI directly, without --if-present, so every one of them
    # reaches the log as an error.
    echo "-- the macro's query, asked directly:" >&2
    "$NROS_BIN" dev image facts --for-entry zephyr_entry \
        --workspace "$W/src/zephyr_entry" --cmake 2>&1 | tail -15 >&2
fi

probe "$W/src/zephyr_entry" "$TEST_TMPDIR/e.log" -DNROS_FEATURES=param_services
if [ "$RC" -eq 0 ]; then
    fail "E: NROS_FEATURES omitting the declared \`lifecycle\` was accepted"
fi
if ! nros_grep_q 'missing: *lifecycle' "$TEST_TMPDIR/e.log" \
    || ! nros_grep_q 'omits capability axes' "$TEST_TMPDIR/e.log"; then
    fail "E: the refusal does not name the missing axis and what omits it:"
    tail -15 "$TEST_TMPDIR/e.log" >&2
fi

probe "$W/src/zephyr_entry" "$TEST_TMPDIR/f.log" \
    "-DNROS_FEATURES=param_services;lifecycle;rosout;sim_time"
if [ "$RC" -ne 0 ] \
    || ! nros_grep_q 'RESULT=\[param_services;lifecycle;rosout;sim_time\]' "$TEST_TMPDIR/f.log"; then
    fail "F: a superset of the declared axes was not left alone (rc=$RC)"
    tail -15 "$TEST_TMPDIR/f.log" >&2
fi

probe "$TEST_TMPDIR/standalone/app" "$TEST_TMPDIR/g.log"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'RESULT=<undefined>' "$TEST_TMPDIR/g.log"; then
    fail "G: an application in no workspace was given capability axes (rc=$RC)"
    tail -15 "$TEST_TMPDIR/g.log" >&2
fi

# H. Issue 2180 -- D on a host whose toolchain could not BUILD the image. The
# query names the image; it compiles nothing, so a missing Rust target or
# component is not its business. A `rustup` that lists nothing installed stands
# in for the tier-2 runner's default toolchain, which lacked
# `x86_64-unknown-none` and `clippy` outside the checkout's pin.
mkdir -p "$TEST_TMPDIR/bare-rustup"
printf '%s\n' '#!/bin/sh' 'exit 0' > "$TEST_TMPDIR/bare-rustup/rustup"
chmod +x "$TEST_TMPDIR/bare-rustup/rustup"
PATH="$TEST_TMPDIR/bare-rustup:$PATH" probe "$W/src/zephyr_entry" "$TEST_TMPDIR/h.log"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'RESULT=\[param_services;lifecycle;rosout;sim_time\]' "$TEST_TMPDIR/h.log"; then
    fail "H: a toolchain missing the image's Rust target emptied the query (rc=$RC, issue 2180)"
    tail -15 "$TEST_TMPDIR/h.log" >&2
fi

# ---- I-L: an entry of ANOTHER bringup in one configure (issue 2557) ------
#
# One configure builds nros-c / nros-cpp once, with the axes of the bringup
# `nano_ros_workspace(SYSTEM …)` names. A hand-written root may still call
# `nano_ros_entry(BRINGUP <other>)`; `nros_entry_axes_agree` compares the two
# through the shared rule (`nros_axes_missing`: missing refused, superset ok).
#
#   I. the entry's bringup IS the configure's SYSTEM -> no CLI call, accepted.
#   J. another bringup declaring an axis the configure lacks -> refused,
#      naming BOTH bringups and the axis.
#   K. another bringup whose axes the configure covers -> accepted.
#   L. a REAL configure: `nano_ros_workspace(SYSTEM demo_bringup)` records the
#      property J reads, so a root calling the check for `extra_bringup` after
#      it is refused (the wiring, not just the function).
M="$TEST_TMPDIR/m"
write_ws "$M" 1
for _b in extra_bringup lean_bringup; do
    mkdir -p "$M/src/$_b"
    sed "s/demo_bringup/$_b/" "$M/src/demo_bringup/package.xml" > "$M/src/$_b/package.xml"
done
printf '%s\n' '[system]' 'name = "extra"' 'rmw = "zenoh"' 'domain_id = 0' \
    'features = ["param_services", "lifecycle"]' > "$M/src/extra_bringup/system.toml"
# `lean` turns the stock node interfaces off: with them on (the default) it
# would need `rosout`, which this configure lacks, and K is about covered axes.
printf '%s\n' '[system]' 'name = "lean"' 'rmw = "zenoh"' 'domain_id = 0' \
    'node_interfaces = "none"' 'features = []' > "$M/src/lean_bringup/system.toml"
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosCodegenCore.cmake")' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosEntryAgreement.cmake")' \
    'set_property(GLOBAL PROPERTY NROS_WORKSPACE_SYSTEM demo_bringup)' \
    'set_property(GLOBAL PROPERTY NROS_WORKSPACE_ROOT_DIR "${WS}")' \
    'set_property(GLOBAL PROPERTY NROS_WORKSPACE_SYSTEM_DIR "${WS}/src/demo_bringup")' \
    'set(NROS_FEATURES param_services)' \
    'nros_entry_axes_agree("nano_ros_entry(e)" BRINGUP "${WS}/src/${BRINGUP}")' \
    'message(STATUS "AGREED")' > "$TEST_TMPDIR/axes.cmake"
# axes <bringup> <log> -> sets RC
axes() {
    RC=0
    (cd "$TEST_TMPDIR" && cmake -DNROS_REPO_DIR="$PROJECT_ROOT" -DWS="$M" -DBRINGUP="$1" \
        -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" -P "$TEST_TMPDIR/axes.cmake") >"$2" 2>&1 || RC=$?
}
axes demo_bringup "$TEST_TMPDIR/i.log"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'AGREED' "$TEST_TMPDIR/i.log"; then
    fail "I: an entry of the configure's own bringup was not accepted (rc=$RC)"
    tail -15 "$TEST_TMPDIR/i.log" >&2
fi
axes extra_bringup "$TEST_TMPDIR/j.log"
if [ "$RC" -eq 0 ]; then
    fail "J: an entry of a bringup needing \`lifecycle\` was accepted under param_services only"
fi
if ! nros_grep_q 'BRINGUP `extra_bringup`' "$TEST_TMPDIR/j.log" \
    || ! nros_grep_q 'SYSTEM demo_bringup' "$TEST_TMPDIR/j.log" \
    || ! nros_grep_q 'also needs: lifecycle' "$TEST_TMPDIR/j.log"; then
    fail "J: the refusal does not name both bringups and the missing axis:"
    tail -15 "$TEST_TMPDIR/j.log" >&2
fi
axes lean_bringup "$TEST_TMPDIR/k.log"
if [ "$RC" -ne 0 ] || ! nros_grep_q 'AGREED' "$TEST_TMPDIR/k.log"; then
    fail "K: an entry whose bringup's axes the configure covers was refused (rc=$RC)"
    tail -15 "$TEST_TMPDIR/k.log" >&2
fi
mkdir -p "$M/root"
printf '%s\n' 'cmake_minimum_required(VERSION 3.22)' \
    'project(t2557 LANGUAGES C CXX)' \
    'find_package(nano_ros REQUIRED COMPONENTS workspace)' \
    'nano_ros_workspace(' '    WORKSPACE_ROOT ".."' '    BACKEND zenoh' \
    '    PLATFORM "posix"' '    SYSTEM demo_bringup' '    NO_PLAN' '    SUBDIRS' ')' \
    'include("${NROS_REPO_DIR}/cmake/NanoRosEntryAgreement.cmake")' \
    'nros_entry_axes_agree("nano_ros_entry(e)" BRINGUP "${CMAKE_SOURCE_DIR}/../src/extra_bringup")' \
    > "$M/root/CMakeLists.txt"
# NO_PLAN: the metadata step needs a launch plan this synthetic bringup does
# not have (B's caveat), and the question here is only the recorded SYSTEM.
configure "$M" "$TEST_TMPDIR/l.log"
if [ "$RC" -eq 0 ] || ! nros_grep_q 'also needs: lifecycle' "$TEST_TMPDIR/l.log"; then
    fail "L: a real configure of SYSTEM demo_bringup did not refuse extra_bringup's entry (rc=$RC)"
    tail -15 "$TEST_TMPDIR/l.log" >&2
fi

if [ "$FAILURES" -ne 0 ]; then
    log_error "cmake-workspace-system-required: $FAILURES failure(s)"
    exit 1
fi
log_success "cmake-workspace-system-required: A refused, B and C not; west road D-H; another bringup's entry I-L (issues 1261, 2180, 2557)"
exit 0
