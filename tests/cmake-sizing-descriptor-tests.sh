#!/bin/bash
# tests/cmake-sizing-descriptor-tests.sh -- phase-454 W4 (RFC-0100 D4)
#
# Exercises the CMake READER for the sizing descriptor:
# `cmake/NanoRosSizingDescriptor.cmake`. Sibling of
# `tests/cmake-entity-inventory-tests.sh` and shaped like it, including the
# stubbed CLI.
#
# THE CLI IS STUBBED, DELIBERATELY. The descriptor's schema, its per-field
# refusal and its CMake projection are all unit-tested in Rust
# (`nros-sizing-descriptor`, `nros_cli_core::sizing_descriptor`). What CMAKE
# owns is a different set of facts, and each is a failure mode this tree has
# already paid for once:
#
#   A. The values reach the CALLER's scope. `include()` inside a function keeps
#      its `set()`s in that frame, which pops -- the `_NROS_ENTRY_DIR` trap in
#      AGENTS.md's CMake pitfalls, reached a different way. A reader that
#      publishes into the wrong scope reads as working right up until a caller
#      asks.
#
#   B. A REFUSED field has NO value variable and a `_REFUSED` reason instead, so
#      `if(DEFINED ...)` is the only road to a number (RFC-0100 D6).
#
#   C. The descriptor is registered in CMAKE_CONFIGURE_DEPENDS -- issue 1018.
#      `execute_process()` has already run by the time ninja decides anything,
#      so this list is the ONLY thing that makes the emitted fragment fresh.
#
#   C2. It is registered even when the descriptor does NOT EXIST YET. CMake
#      re-configures when a listed file appears, so this is what makes the first
#      `nros configure` after a configure visible; without it that sync is invisible
#      until something unrelated triggers a reconfigure.
#
#   D. A MISSING descriptor is a reported NO-OP, not a fatal. An image nobody
#      has synced has none, and every consumer keeps its own defaults.
#
#   E. A descriptor that EXISTS and cannot be read is FATAL. Somebody generated
#      it; sizing from our own literals while a user believes they supplied
#      numbers is the silent default this artifact exists to remove. This is the
#      NEGATIVE CONTROL for the whole transport.
#
#   F. The endpoint columns stay aligned. A refused cell is the literal
#      `REFUSED`; an empty list element would vanish on the next `list()`
#      operation and mis-align every row after it.
#
# Usage: ./tests/cmake-sizing-descriptor-tests.sh
# Exit:  0 all assertions held; 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck source=lib/common.sh
source "$SCRIPT_DIR/lib/common.sh"

MODULE="$PROJECT_ROOT/cmake/NanoRosSizingDescriptor.cmake"

FAILURES=0
CHECKS=0

fail() {
    log_error "$*"
    FAILURES=$((FAILURES + 1))
}

check() {
    CHECKS=$((CHECKS + 1))
}

if [ ! -f "$MODULE" ]; then
    fail "module not found: $MODULE"
    exit 1
fi
if ! command -v cmake >/dev/null 2>&1; then
    fail "cmake is not on PATH -- this test cannot report a verdict without it"
    exit 1
fi

init_test_tmpdir "nros-sizing-descriptor"
trap 'cleanup_test_tmpdir' EXIT

# ---------------------------------------------------------------------------
# A stub `nros`. It writes the fragment named by --output-cmake, copying a body
# this script supplies through NROS_STUB_BODY, and exits with NROS_STUB_RC.
#
# The bodies below are the shape `nros_cli_core::sizing_descriptor::to_cmake`
# emits (see its unit tests) -- if that emitter changes shape, these stop
# matching and this test is where it is noticed.
# ---------------------------------------------------------------------------
STUB="$TEST_TMPDIR/nros-stub"
cat > "$STUB" <<'STUB_EOF'
#!/bin/bash
out=""
prev=""
for a in "$@"; do
    if [ "$prev" = "--output-cmake" ]; then out="$a"; fi
    prev="$a"
done
if [ -n "${NROS_STUB_BODY:-}" ] && [ -n "$out" ]; then
    mkdir -p "$(dirname "$out")"
    cp "$NROS_STUB_BODY" "$out"
fi
if [ -n "${NROS_STUB_STDERR:-}" ]; then echo "$NROS_STUB_STDERR" >&2; fi
exit "${NROS_STUB_RC:-0}"
STUB_EOF
chmod +x "$STUB"

BODY="$TEST_TMPDIR/projection.cmake"
cat > "$BODY" <<'EOF'
set(NROS_SIZING_SCHEMA_VERSION 1)
set(NROS_SIZING_ENTRY "talker")
set(NROS_SIZING_STATUS "partial")
set(NROS_SIZING_BASIS "contract")
set(NROS_SIZING_UNDECLARED_ENDPOINTS 0)
set(NROS_SIZING_TARGET_POINTER_BYTES 4)
set(NROS_SIZING_TARGET_MAX_ALIGN 8)
set(NROS_SIZING_TARGET_HEAP_BUDGET_BYTES_REFUSED "the board states no memory rung")
set(NROS_SIZING_TYPES_DISTINCT_COUNT 2)
set(NROS_SIZING_ENDPOINT_COUNT 2)
set(NROS_SIZING_ENDPOINT_KIND "subscription;subscription")
set(NROS_SIZING_ENDPOINT_TYPE "sensor_msgs/msg/Image;std_msgs/msg/String")
set(NROS_SIZING_ENDPOINT_TOPIC "/image;/chatter")
set(NROS_SIZING_ENDPOINT_DEPTH "REFUSED;10")
set(NROS_SIZING_ENDPOINT_REGISTRATION_PATH "rust_typed_schemaless;rust_typed_schemaless")
set(NROS_SIZING_ENDPOINT_STORAGE_BYTES "REFUSED;12914")
EOF

# A driver that stands in for a real configure: it supplies the two commands
# the module reaches for (`nros_resolve_cli`, `nros_codegen_tool_reconfigure`),
# includes the module, calls it, and prints what landed IN THE DRIVER'S OWN
# SCOPE -- which is assertion A.
DRIVER="$TEST_TMPDIR/driver.cmake"
cat > "$DRIVER" <<'EOF'
function(nros_resolve_cli _out)
    set(${_out} "$ENV{NROS_TEST_CLI}" PARENT_SCOPE)
endfunction()
function(nros_codegen_tool_reconfigure _tool)
    # A GLOBAL property and not a variable: a `set(... CACHE)` inside a function
    # is shadowed by any normal variable of the same name in the caller, which
    # is how the first version of this stub reported "no" while the call had
    # happened.
    set_property(GLOBAL PROPERTY NROS_TEST_TOOL_RECONFIGURE_SEEN "yes")
endfunction()
include("$ENV{NROS_TEST_MODULE}")
nros_sizing_descriptor_read("$ENV{NROS_TEST_DESCRIPTOR}")
message(STATUS "SCOPE_STATUS=${NROS_SIZING_STATUS}")
message(STATUS "SCOPE_POINTER=${NROS_SIZING_TARGET_POINTER_BYTES}")
message(STATUS "SCOPE_ENDPOINT_COUNT=${NROS_SIZING_ENDPOINT_COUNT}")
message(STATUS "SCOPE_DEPTHS=${NROS_SIZING_ENDPOINT_DEPTH}")
message(STATUS "SCOPE_TOPICS=${NROS_SIZING_ENDPOINT_TOPIC}")
if(DEFINED NROS_SIZING_TARGET_HEAP_BUDGET_BYTES)
    message(STATUS "SCOPE_HEAP_DEFINED=yes value=${NROS_SIZING_TARGET_HEAP_BUDGET_BYTES}")
else()
    message(STATUS "SCOPE_HEAP_DEFINED=no")
endif()
message(STATUS "SCOPE_HEAP_REFUSED=${NROS_SIZING_TARGET_HEAP_BUDGET_BYTES_REFUSED}")
get_directory_property(_deps CMAKE_CONFIGURE_DEPENDS)
message(STATUS "SCOPE_CONFIGURE_DEPENDS=${_deps}")
get_property(_tool_seen GLOBAL PROPERTY NROS_TEST_TOOL_RECONFIGURE_SEEN)
message(STATUS "SCOPE_TOOL_RECONFIGURE=${_tool_seen}")
EOF

# A real project, not `cmake -P`: `set_property(DIRECTORY ... CMAKE_CONFIGURE_DEPENDS)`
# needs a directory scope, and assertion C is precisely about that property.
PROJ="$TEST_TMPDIR/proj"
mkdir -p "$PROJ"
cat > "$PROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_reader_test NONE)
include("$ENV{NROS_TEST_DRIVER}")
EOF

# run <descriptor> <body-or-empty> <rc> -> stdout+stderr; returns cmake's rc
run() {
    local descriptor="$1" body="$2" rc="$3"
    rm -rf "$PROJ/build"
    NROS_TEST_MODULE="$MODULE" \
    NROS_TEST_DRIVER="$DRIVER" \
    NROS_TEST_CLI="$STUB" \
    NROS_TEST_DESCRIPTOR="$descriptor" \
    NROS_STUB_BODY="$body" \
    NROS_STUB_RC="$rc" \
        cmake -S "$PROJ" -B "$PROJ/build" 2>&1
}

DESCRIPTOR="$TEST_TMPDIR/build/nros/sizing/talker.toml"
mkdir -p "$(dirname "$DESCRIPTOR")"
# Content is irrelevant to the CMake side -- the CLI is what reads it. What
# matters here is only that it EXISTS.
echo 'schema_version = 2' > "$DESCRIPTOR"

# ---------------------------------------------------------------------------
# A. the values reach the CALLER's scope
# ---------------------------------------------------------------------------
log_info "A. a projection reaches the caller's scope"
OUT="$(run "$DESCRIPTOR" "$BODY" 0)"
check
if ! nros_grep_q "SCOPE_STATUS=partial" <<<"$OUT"; then
    fail "A: status did not reach the caller -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_POINTER=4" <<<"$OUT"; then
    fail "A: [target] pointer_bytes did not reach the caller -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_ENDPOINT_COUNT=2" <<<"$OUT"; then
    fail "A: endpoint count did not reach the caller -- $OUT"
fi

# ---------------------------------------------------------------------------
# B. a REFUSED field has no value variable, only a reason
# ---------------------------------------------------------------------------
log_info "B. a refused field publishes a reason and NO number"
check
if ! nros_grep_q "SCOPE_HEAP_DEFINED=no" <<<"$OUT"; then
    fail "B: a refused field left a value variable defined -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_HEAP_REFUSED=the board states no memory rung" <<<"$OUT"; then
    fail "B: the refusal reason did not reach the caller -- $OUT"
fi

# ---------------------------------------------------------------------------
# C. the descriptor is on CMAKE_CONFIGURE_DEPENDS, and so is the tool
# ---------------------------------------------------------------------------
log_info "C. issue 1018 -- the descriptor and the tool are configure dependencies"
check
if ! nros_grep_q "SCOPE_CONFIGURE_DEPENDS=.*talker.toml" <<<"$OUT"; then
    fail "C: the descriptor is not a configure dependency -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_TOOL_RECONFIGURE=yes" <<<"$OUT"; then
    fail "C: the CLI was not registered as a configure dependency -- $OUT"
fi

# ---------------------------------------------------------------------------
# F. the endpoint columns stay aligned, with REFUSED as a literal cell
# ---------------------------------------------------------------------------
log_info "F. a refused cell is a literal, so the columns stay aligned"
check
if ! nros_grep_q "SCOPE_DEPTHS=REFUSED;10" <<<"$OUT"; then
    fail "F: the depth column lost its refused cell -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_TOPICS=/image;/chatter" <<<"$OUT"; then
    fail "F: the topic column did not survive -- $OUT"
fi

# ---------------------------------------------------------------------------
# D + C2. a MISSING descriptor is a reported no-op, still watched
# ---------------------------------------------------------------------------
log_info "D. a missing descriptor reports and keeps the consumer's defaults"
MISSING="$TEST_TMPDIR/build/nros/sizing/absent.toml"
OUT="$(run "$MISSING" "$BODY" 0)"
RC=$?
check
if [ "$RC" -ne 0 ]; then
    fail "D: a missing descriptor was fatal -- $OUT"
fi
check
if ! nros_grep_q "no sizing descriptor at" <<<"$OUT"; then
    fail "D: a missing descriptor was silent -- $OUT"
fi
check
if ! nros_grep_q "SCOPE_ENDPOINT_COUNT=$" <<<"$OUT"; then
    fail "D: something was published for a descriptor that does not exist -- $OUT"
fi
log_info "C2. a descriptor that does not exist yet is still watched"
check
if ! nros_grep_q "SCOPE_CONFIGURE_DEPENDS=.*absent.toml" <<<"$OUT"; then
    fail "C2: an absent descriptor was not registered, so the sync that creates it \
would be invisible -- $OUT"
fi

# ---------------------------------------------------------------------------
# E. the NEGATIVE CONTROL -- a descriptor that exists and cannot be read
# ---------------------------------------------------------------------------
log_info "E. a descriptor that exists and cannot be read is FATAL"
OUT="$(NROS_STUB_STDERR='sizing descriptor does not parse: expected an integer' \
       run "$DESCRIPTOR" "" 1)"
RC=$?
check
if [ "$RC" -eq 0 ]; then
    fail "E: a broken descriptor configured cleanly -- the consumer would size from its \
own literals while a user believes they supplied numbers -- $OUT"
fi
check
# CMake wraps a long `message(FATAL_ERROR)`, so match a fragment that
# cannot land on a line boundary.
if ! nros_grep_q "could not be read" <<<"$OUT"; then
    fail "E: the fatal did not name the failure -- $OUT"
fi
check
if ! nros_grep_q "nros configure" <<<"$OUT"; then
    fail "E: the fatal did not name the remedy -- $OUT"
fi

# ---------------------------------------------------------------------------
# G. the WRITER (phase-454 W14) -- `nros_sizing_descriptor_from_model` and the
#    cargo row it feeds.
#
# CMake owns three facts here and the Rust side owns none of them:
#
#   G1. a model that produces no descriptor (the CLI prints nothing) leaves the
#       out-var EMPTY and does not fail the configure -- "no contract, no
#       change", and an image with no contract is most of the tree;
#   G2. ONE descriptor in a configure yields the cargo `[env]` row, which is
#       how the knob reaches the emitted command rather than `set(ENV{})`
#       (issue 0460);
#   G3. TWO entries name the RUNTIME's descriptor (RFC-0100 D12, issue 1649),
#       never either entry's. One shared cargo archive serves every entry and
#       `NROS_SIZING_DESCRIPTOR` names a single file, so handing cargo one of N
#       would size the archive from one image and call it derived -- the
#       reason phase-457 W0.c named none. The runtime descriptor is composed
#       over EVERY entry's model (`NROS_ENTITY_INVENTORY_MODELS`, issue 1600's
#       list), and the case is built so the LAST entry's model is the smaller:
#       a last-writer-wins composition would hand the CLI one model.
#   G6. TWO entries whose runtime write produces nothing (no model wired) name
#       NONE -- the negative control for G3: a function that always produced a
#       row, or fell back to one entry's file, would pass G3 and fail nothing.
# ---------------------------------------------------------------------------
WRITER_STUB="$TEST_TMPDIR/nros-writer-stub"
cat > "$WRITER_STUB" <<'STUB_EOF'
#!/bin/bash
# Mimics `nros dev image sizing-descriptor --from-model`: writes the file at the path
# rule and echoes it. NROS_WRITER_SILENT=1 mimics a model with no wiring.
# With `--composed-entry` it is the RUNTIME write (RFC-0100 D12): the file lands
# at the runtime path and records the models and entries it was handed, so the
# test can assert the composition's INPUT (the reduction itself is Rust's, and
# is tested there). NROS_WRITER_RUNTIME_SILENT=1 mimics no wired model.
build_dir="" entry="" prev="" models="" entries=""
if [ -n "${NROS_WRITER_ARGS_LOG:-}" ]; then echo "$*" >> "$NROS_WRITER_ARGS_LOG"; fi
# #5599 -- NROS_WRITER_RC fails the write with that status and NROS_WRITER_STDERR.
if [ -n "${NROS_WRITER_RC:-}" ]; then
    echo "${NROS_WRITER_STDERR:-}" >&2
    exit "$NROS_WRITER_RC"
fi
for a in "$@"; do
    case "$prev" in
        --build-dir) build_dir="$a" ;;
        --entry) entry="$a" ;;
        --from-model) models="$models $a" ;;
        --composed-entry) entries="$entries $a" ;;
    esac
    prev="$a"
done
if [ -n "$entries" ]; then
    if [ -n "${NROS_WRITER_RUNTIME_SILENT:-}" ]; then exit 0; fi
    mkdir -p "$build_dir/nros/sizing/runtime"
    printf 'schema_version = 2\n# entry %s\n# models%s\n# entries%s\n' \
        "$entry" "$models" "$entries" > "$build_dir/nros/sizing/runtime/shared.toml"
    echo "$build_dir/nros/sizing/runtime/shared.toml"
    exit 0
fi
if [ -n "${NROS_WRITER_SILENT:-}" ]; then exit 0; fi
mkdir -p "$build_dir/nros/sizing"
echo 'schema_version = 2' > "$build_dir/nros/sizing/$entry.toml"
echo "$build_dir/nros/sizing/$entry.toml"
# Issue 1594 -- the probe sidecars the observation join read, one per line.
if [ -n "${NROS_WRITER_INPUT:-}" ]; then echo "input $NROS_WRITER_INPUT"; fi
STUB_EOF
chmod +x "$WRITER_STUB"

MODEL="$TEST_TMPDIR/system_model.yaml"
echo 'meta: {}' > "$MODEL"
# G3 -- the SECOND entry's model, the smaller one, declared LAST.
MODEL_SMALL="$TEST_TMPDIR/small/system_model.yaml"
mkdir -p "$(dirname "$MODEL_SMALL")"
echo 'meta: {}' > "$MODEL_SMALL"

WRITER_DRIVER="$TEST_TMPDIR/writer-driver.cmake"
cat > "$WRITER_DRIVER" <<'EOF'
include("$ENV{NROS_TEST_MODULE}")
# Issue 1600's model list, as `nros_derive_entity_inventory_knobs` records it
# for each entry before this producer runs (the inventory module is not loaded
# here, so the driver records what it would).
set_property(GLOBAL APPEND PROPERTY NROS_ENTITY_INVENTORY_MODELS "$ENV{NROS_TEST_MODEL}")
nros_sizing_descriptor_from_model(_first
    CLI       "$ENV{NROS_TEST_CLI}"
    MODEL     "$ENV{NROS_TEST_MODEL}"
    ENTRY     "one"
    BUILD_DIR "${CMAKE_BINARY_DIR}"
    RMW       "zenoh")
message(STATUS "WROTE_FIRST=${_first}")
string(FIND "${_first}" "input" _input_at)
message(STATUS "WROTE_FIRST_INPUT_AT=${_input_at}")
get_property(_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
message(STATUS "CONFIGURE_DEPENDS=${_deps}")
nros_sizing_descriptor_cargo_env(_row)
message(STATUS "CARGO_ROW_ONE=${_row}")
# Issue 1407 -- the Zephyr WEST road's record of the same decision, read back
# the way `_nros_load_west_sizing_descriptor` reads it.
function(_west_record_and_read _tag)
    nros_sizing_descriptor_record_for_west()
    nros_sizing_descriptor_west_fragment(_west)
    unset(NROS_SIZING_DESCRIPTOR_FOR_CARGO)
    include("${_west}")
    message(STATUS "WEST_${_tag}=${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
    # phase-439 W6 -- the path is fixed; what it HOLDS is the decision.
    nros_sizing_descriptor_cargo_env(_chosen)
    string(REGEX REPLACE "^NROS_SIZING_DESCRIPTOR=" "" _chosen "${_chosen}")
    set(_same 0)
    if(EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}" AND EXISTS "${_chosen}")
        file(READ "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}" _a)
        file(READ "${_chosen}" _b)
        if(_a STREQUAL _b)
            set(_same 1)
        endif()
    endif()
    message(STATUS "WEST_${_tag}_COPY_OF=${_chosen} SAME=${_same}")
endfunction()
_west_record_and_read(ONE)
if(DEFINED ENV{NROS_TEST_SECOND})
    set_property(GLOBAL APPEND PROPERTY NROS_ENTITY_INVENTORY_MODELS
        "$ENV{NROS_TEST_MODEL_SMALL}")
    nros_sizing_descriptor_from_model(_second
        CLI       "$ENV{NROS_TEST_CLI}"
        MODEL     "$ENV{NROS_TEST_MODEL_SMALL}"
        ENTRY     "two"
        BUILD_DIR "${CMAKE_BINARY_DIR}"
        RMW       "zenoh")
    nros_sizing_descriptor_cargo_env(_row2)
    message(STATUS "CARGO_ROW_TWO=${_row2}")
    _west_record_and_read(TWO)
endif()
EOF

WPROJ="$TEST_TMPDIR/wproj"
mkdir -p "$WPROJ"
cat > "$WPROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_writer_test NONE)
include("$ENV{NROS_TEST_DRIVER}")
EOF

# run_writer <silent> <second> -> stdout+stderr
run_writer() {
    rm -rf "$WPROJ/build"
    NROS_TEST_MODULE="$MODULE_ENV" \
    NROS_TEST_DRIVER="$WRITER_DRIVER" \
    NROS_TEST_CLI="$WRITER_STUB" \
    NROS_TEST_MODEL="$MODEL" \
    NROS_TEST_MODEL_SMALL="$MODEL_SMALL" \
    NROS_WRITER_SILENT="$1" \
    NROS_TEST_SECOND="$2" \
        cmake -S "$WPROJ" -B "$WPROJ/build" \
            ${NROS_TEST_HEAP:+"-DNROS_BOARD_HEAP_BUDGET_BYTES=$NROS_TEST_HEAP"} 2>&1
}
MODULE_ENV="$MODULE"

log_info "G1. a model that writes no descriptor is a no-op, not a failure"
OUT="$(NROS_TEST_SECOND= run_writer 1 "")"
RC=$?
check
if [ "$RC" -ne 0 ]; then
    fail "G1: a model with no wiring failed the configure -- most of the tree has no \
contract and every one of those images must configure -- $OUT"
fi
check
if ! nros_grep_q "WROTE_FIRST=$" <<<"$OUT"; then
    fail "G1: the out-var was not empty, so a caller would name a file nobody wrote -- $OUT"
fi
check
if ! nros_grep_q "CARGO_ROW_ONE=$" <<<"$OUT"; then
    fail "G1: a cargo row was emitted for a descriptor that does not exist -- every \
consumer treats a NAMED-but-absent descriptor as a hard error -- $OUT"
fi

log_info "G2. ONE descriptor reaches cargo as an env row (issue 0460)"
OUT="$(run_writer "" "")"
check
if ! nros_grep_q "WROTE_FIRST=.*/nros/sizing/one.toml" <<<"$OUT"; then
    fail "G2: the writer did not report the path it wrote -- $OUT"
fi
check
if ! nros_grep_q "CARGO_ROW_ONE=NROS_SIZING_DESCRIPTOR=.*/nros/sizing/one.toml" <<<"$OUT"; then
    fail "G2: no cargo env row, so the Rust half of a cmake image sizes from its own \
literals while the C half reads the descriptor (issue 0460's shape) -- $OUT"
fi

log_info "G4. an observation input is a configure dependency, never part of the path (issue 1594)"
SIDECAR="$TEST_TMPDIR/listener.json"
echo '{}' > "$SIDECAR"
OUT="$(NROS_WRITER_INPUT="$SIDECAR" run_writer "" "")"
check
if ! nros_grep_q "WROTE_FIRST_INPUT_AT=-1\$" <<<"$OUT"; then
    fail "G4: the descriptor path absorbed the \`input\` line, so every consumer would be \
handed a path that does not exist -- $OUT"
fi
check
if ! nros_grep_q "CONFIGURE_DEPENDS=.*$SIDECAR" <<<"$OUT"; then
    fail "G4: the sidecar the observation came from is not a configure dependency, so a \
re-probed \`in_place\` would not reach the descriptor until something else re-configured \
(issue 1018) -- $OUT"
fi
check
if ! nros_grep_q "CARGO_ROW_ONE=NROS_SIZING_DESCRIPTOR=[^ ]*/nros/sizing/one.toml\$" <<<"$OUT"; then
    fail "G4: the cargo row carries more than the descriptor path -- $OUT"
fi

log_info "G5. the west road records the SAME one-or-none decision (issue 1407)"
OUT="$(run_writer "" "")"
check
if ! nros_grep_q "WEST_ONE=[^ ]*/nros/sizing/west-cargo.toml\$" <<<"$OUT"; then
    fail "G5: one descriptor and the west fragment does not name the FIXED cargo path -- \
the Zephyr knob resolver would forward nothing, or a path it cannot know on a clean \
build dir (phase-439 W6) -- $OUT"
fi
check
if ! nros_grep_q "WEST_ONE_COPY_OF=[^ ]*/nros/sizing/one.toml SAME=1" <<<"$OUT"; then
    fail "G5: the fixed cargo path does not hold the entry's descriptor -- $OUT"
fi
OUT="$(run_writer "" 1)"
check
if ! nros_grep_q "WEST_TWO_COPY_OF=[^ ]*/nros/sizing/runtime/shared.toml SAME=1" <<<"$OUT"; then
    fail "G5: two entries and the fixed cargo path does not hold the RUNTIME descriptor -- \
the shared archive would be sized from one of N images, or from nothing, on the west \
road only (RFC-0100 D12) -- $OUT"
fi
OUT="$(NROS_TEST_SECOND= run_writer 1 "")"
check
if ! nros_grep_q "WEST_ONE=\$" <<<"$OUT"; then
    fail "G5: no descriptor was written and the west fragment still names one -- cargo \
would be handed a file that is not there (RFC-0100 D6) -- $OUT"
fi

log_info "G3. TWO entries name the RUNTIME descriptor, composed over both models (D12)"
OUT="$(run_writer "" 1)"
check
if ! nros_grep_q "CARGO_ROW_TWO=NROS_SIZING_DESCRIPTOR=[^ ]*/nros/sizing/runtime/shared.toml\$" <<<"$OUT"; then
    fail "G3: two entries share one cargo archive and the row does not name the \
runtime's descriptor -- one entry's file would size every image, or none would \
(issue 1649) -- $OUT"
fi
RUNTIME_DESC="$WPROJ/build/nros/sizing/runtime/shared.toml"
check
if ! nros_grep_q "# models $MODEL $MODEL_SMALL\$" "$RUNTIME_DESC"; then
    fail "G3: the runtime write was not handed BOTH entries' models in configure order \
-- with the smaller model declared LAST, a last-writer-wins list sizes the shared \
runtime from it (issue 1600's shape) -- $(cat "$RUNTIME_DESC" 2>&1)"
fi
check
if ! nros_grep_q "# entries one two\$" "$RUNTIME_DESC"; then
    fail "G3: the runtime descriptor does not name the entries it composed \
([meta] composed_entries, D12 rule 4) -- $(cat "$RUNTIME_DESC" 2>&1)"
fi

log_info "G6. TWO entries and no runtime descriptor written name NONE (G3's control)"
OUT="$(NROS_WRITER_RUNTIME_SILENT=1 run_writer "" 1)"
check
if ! nros_grep_q "CARGO_ROW_TWO=$" <<<"$OUT"; then
    fail "G6: no runtime descriptor was written and a row was still emitted -- it can \
only name one ENTRY's file, which sizes the shared archive from one image -- $OUT"
fi

log_info "G10. a refused contract stops the configure; any other failed write keeps the defaults (#5599)"
# The CLI exits 4 for the contract join's verdict and 1 for anything else. A
# writer that carried on past the verdict built a C image whose contract was
# refused, with no declared row and so no boot check either.
OUT="$(NROS_WRITER_RC=4 \
    NROS_WRITER_STDERR="Error: the endpoints the code creates do not match the contract (1 refusal(s))" \
    run_writer "" "")"
RC=$?
check
if [ "$RC" -eq 0 ]; then
    fail "G10: a contract verdict (exit 4) did not stop the configure -- $OUT"
fi
check
if ! nros_grep_q "do not match the contract" <<<"$OUT"; then
    fail "G10: the fatal did not carry the CLI's refusal -- $OUT"
fi
# Negative control: a write that failed for another reason keeps RFC-0100 D6's
# soft path, so the check above is about the status, not about any failure.
OUT="$(NROS_WRITER_RC=1 NROS_WRITER_STDERR="Error: something else" run_writer "" "")"
RC=$?
check
if [ "$RC" -ne 0 ]; then
    fail "G10: a non-verdict failure (exit 1) stopped the configure; it must keep the \
defaults -- $OUT"
fi
check
if ! nros_grep_q "no sizing descriptor written for" <<<"$OUT"; then
    fail "G10: a non-verdict failure was not reported -- $OUT"
fi

log_info "G7. the board heap stage 4 hands the configure reaches the producer (issue 1653)"
ARGS_LOG="$TEST_TMPDIR/writer-args.log"
rm -f "$ARGS_LOG"
OUT="$(NROS_WRITER_ARGS_LOG="$ARGS_LOG" NROS_TEST_HEAP=65536 run_writer "" 1)"
check
if ! nros_grep_q -- "--from-model .* --heap-budget-bytes 65536" "$ARGS_LOG"; then
    fail "G7: -DNROS_BOARD_HEAP_BUDGET_BYTES did not reach the entry producer as \
--heap-budget-bytes, so [target] heap_budget_bytes stays refused and Cyclone's D11 \
check is inert on the cmake road -- $(cat "$ARGS_LOG" 2>&1)"
fi
check
if ! nros_grep_q -- "--composed-entry .*--heap-budget-bytes 65536" "$ARGS_LOG"; then
    fail "G7: the RUNTIME producer was not handed the board heap -- $(cat "$ARGS_LOG" 2>&1)"
fi
rm -f "$ARGS_LOG"
OUT="$(NROS_WRITER_ARGS_LOG="$ARGS_LOG" run_writer "" "")"
check
if nros_grep_q -- "--heap-budget-bytes" "$ARGS_LOG"; then
    fail "G7: no board heap was stated and the producer was handed one anyway -- \
'nobody said' must stay refused, never a default (RFC-0100 D6) -- $(cat "$ARGS_LOG")"
fi
OUT="$(NROS_TEST_HEAP=lots run_writer "" "" 2>&1)"
RC=$?
check
if ! nros_grep_q "is not a count of bytes" <<<"$OUT"; then
    fail "G7: a non-numeric board heap configured silently -- $OUT"
fi

# ---------------------------------------------------------------------------
# H. the STANDALONE LEAF writer (phase-457 W0.b, issues 1407/1378).
#
# `nros_sizing_descriptor_from_leaf` is the third producer: a copy-out cmake
# project has no bringup and no SystemModel, so `from_model` can never reach it,
# and it is the road issue 1378 measured failing at boot.
#
#   H1. a leaf descriptor reaches cargo when there is no ENTRY descriptor -- the
#       whole point, since that road previously named nothing;
#   H2. an ENTRY descriptor WINS when both exist. The two lists are kept apart
#       precisely so a leaf path cannot turn a one-entry configure into "two
#       descriptors, therefore none" (G3) and silently withdraw a fact the
#       carrier still delivers. This is H1's negative control: a function that
#       merged the lists would pass H1 and emit NOTHING here.
# ---------------------------------------------------------------------------
LEAF_DIR="$TEST_TMPDIR/leafproj"
mkdir -p "$LEAF_DIR"
echo '[system]' > "$LEAF_DIR/system.toml"

LEAF_STUB="$TEST_TMPDIR/nros-leaf-stub"
cat > "$LEAF_STUB" <<'STUB_EOF'
#!/bin/bash
# Mimics `nros dev image sizing-descriptor --from-leaf`: writes at the path rule and
# echoes it. Refuses to be mistaken for the model writer -- if the caller did
# not pass --from-leaf, that is the bug this stub exists to catch.
build_dir="" entry="" prev="" saw_leaf=""
for a in "$@"; do
    case "$a" in --from-leaf) saw_leaf=1 ;; esac
    case "$prev" in
        --build-dir) build_dir="$a" ;;
        --entry) entry="$a" ;;
    esac
    prev="$a"
done
if [ -z "$saw_leaf" ]; then echo "stub: no --from-leaf" >&2; exit 2; fi
mkdir -p "$build_dir/nros/sizing"
echo 'schema_version = 2' > "$build_dir/nros/sizing/$entry.toml"
echo "$build_dir/nros/sizing/$entry.toml"
STUB_EOF
chmod +x "$LEAF_STUB"

LEAF_DRIVER="$TEST_TMPDIR/leaf-driver.cmake"
cat > "$LEAF_DRIVER" <<'EOF'
include("$ENV{NROS_TEST_MODULE}")
# NOT `if(DEFINED ENV{...})`: an environment variable set to the EMPTY STRING is
# DEFINED in CMake, so that spelling made the no-entry case run the entry block
# and H1 silently measured H2 instead.
if(NOT "$ENV{NROS_TEST_ENTRY_FIRST}" STREQUAL "")
    nros_sizing_descriptor_from_model(_entry
        CLI       "$ENV{NROS_TEST_CLI}"
        MODEL     "$ENV{NROS_TEST_MODEL}"
        ENTRY     "entry"
        BUILD_DIR "${CMAKE_BINARY_DIR}"
        RMW       "zenoh")
    message(STATUS "WROTE_ENTRY=${_entry}")
endif()
nros_sizing_descriptor_from_leaf(_leaf
    CLI       "$ENV{NROS_TEST_LEAF_CLI}"
    LEAF      "$ENV{NROS_TEST_LEAF}"
    ENTRY     "leafentry"
    BUILD_DIR "${CMAKE_BINARY_DIR}")
message(STATUS "WROTE_LEAF=${_leaf}")
nros_sizing_descriptor_cargo_env(_row)
message(STATUS "LEAF_CARGO_ROW=${_row}")
EOF

cat > "$WPROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_writer_test NONE)
include("$ENV{NROS_TEST_DRIVER}")
EOF

# run_leaf <entry_first> -> stdout+stderr
run_leaf() {
    rm -rf "$WPROJ/build"
    NROS_TEST_MODULE="$MODULE_ENV" \
    NROS_TEST_DRIVER="$LEAF_DRIVER" \
    NROS_TEST_CLI="$WRITER_STUB" \
    NROS_TEST_LEAF_CLI="$LEAF_STUB" \
    NROS_TEST_MODEL="$MODEL" \
    NROS_TEST_LEAF="$LEAF_DIR" \
    NROS_TEST_ENTRY_FIRST="$1" \
        cmake -S "$WPROJ" -B "$WPROJ/build" 2>&1
}

# ---------------------------------------------------------------------------
# G8 -- phase-439 W6: the west resolver's DEFAULT decision, and the backstop
# that takes a "named" default back when no descriptor was written. The
# resolver lives in the Zephyr module; these are the two functions it calls.
BPROJ="$TEST_TMPDIR/backstop"
mkdir -p "$BPROJ"
cat > "$BPROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_west_backstop_test NONE)
include("$ENV{NROS_TEST_MODULE}")
set(_leaf "")
if(NOT "$ENV{NROS_TEST_LEAF_FILE}" STREQUAL "")
    set(_leaf "${CMAKE_BINARY_DIR}/leaf.toml")
    file(WRITE "${_leaf}" "schema_version = 2\n")
endif()
nros_sizing_descriptor_west_fragment(_frag)
# The resolver's own clean-dir arm (the module calls the same function).
nros_sizing_descriptor_west_default_if_absent("$ENV{NROS_TEST_RESOLVED}" "${_leaf}")
nros_promise_read("${_frag}")
include("${_frag}")
message(STATUS "DEFAULT=${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
# The entry's half, when the case has one: an entry that names a descriptor
# writes the same fragment text the default did, and copies the file.
if(NOT "$ENV{NROS_TEST_ENTRY_WRITES}" STREQUAL "")
    file(WRITE "${CMAKE_BINARY_DIR}/one.toml" "schema_version = 2\n")
    set_property(GLOBAL APPEND PROPERTY NROS_SIZING_DESCRIPTOR_PATHS
        "${CMAKE_BINARY_DIR}/one.toml")
    nros_sizing_descriptor_record_for_west()
endif()
if(NOT NROS_SIZING_DESCRIPTOR_FOR_CARGO STREQUAL ""
   AND NOT EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
    nros_sizing_descriptor_west_arm_backstop("${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
endif()
cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL _g8_report)
function(_g8_report)
    nros_sizing_descriptor_west_fragment(_f)
    unset(NROS_SIZING_DESCRIPTOR_FOR_CARGO)
    include("${_f}")
    message(STATUS "FINAL=${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
endfunction()
EOF

# run_backstop <resolved-dir-or-empty> <leaf-file:1|empty> <entry-writes:1|empty>
run_backstop() {
    rm -rf "$BPROJ/build"
    NROS_TEST_MODULE="$MODULE" \
    NROS_TEST_RESOLVED="$1" \
    NROS_TEST_LEAF_FILE="$2" \
    NROS_TEST_ENTRY_WRITES="$3" \
        cmake -S "$BPROJ" -B "$BPROJ/build" 2>&1
}

log_info "G8. the west default names the fixed path only behind a resolve, and a backstop takes it back"
OUT="$(run_backstop "$TEST_TMPDIR" "" 1)"
check
if ! nros_grep_q "DEFAULT=[^ ]*/nros/sizing/west-cargo.toml\$" <<<"$OUT"; then
    fail "G8: behind a resolve, a clean build dir did not default to the fixed path -- \
the descriptor would reach cargo only after a re-configure (phase-439 W5) -- $OUT"
fi
check
if nros_grep_q "changed after the readers" <<<"$OUT"; then
    fail "G8: the entry agreed with the default and a re-configure was still armed -- \
the pass W6 removes -- $OUT"
fi
check
if ! nros_grep_q "FINAL=[^ ]*/nros/sizing/west-cargo.toml\$" <<<"$OUT"; then
    fail "G8: an entry that wrote its descriptor lost the decision -- $OUT"
fi
OUT="$(run_backstop "$TEST_TMPDIR" "" "")"
check
if ! nros_grep_q "FINAL=\$" <<<"$OUT"; then
    fail "G8: nothing wrote the forwarded descriptor and the fragment still names it -- \
cargo would be handed a file that is not there (RFC-0100 D6) -- $OUT"
fi
check
if ! nros_grep_q "none was written" <<<"$OUT"; then
    fail "G8: the backstop took the decision back and the end-of-configure check did \
not report it, so THIS configure's resolver keeps the missing path silently -- $OUT"
fi
check
if nros_grep_q "earlier configure" <<<"$OUT"; then
    fail "G8: on a CLEAN build dir the promise check called the resolver's own default \
an earlier configure's answer -- the default was not noted absent before it was \
written (phase-530 W7 review M1) -- $OUT"
fi
OUT="$(run_backstop "" "" "")"
check
if ! nros_grep_q "DEFAULT=\$" <<<"$OUT"; then
    fail "G8: a bare west build (no resolve) defaulted to naming a descriptor -- every \
image built without \`nros build\` would arm the backstop's pass -- $OUT"
fi
OUT="$(run_backstop "$TEST_TMPDIR" 1 "")"
check
if ! nros_grep_q "DEFAULT=\$" <<<"$OUT"; then
    fail "G8: a standalone leaf with its own descriptor defaulted to the entry path -- \
issue 1662's leaf would lose its descriptor for a pass -- $OUT"
fi

# ---------------------------------------------------------------------------
# G9 -- phase-530 W3 (issue 2233): a Zephyr west RUST image calls no
# `nano_ros_entry()`, so nothing in its configure decides one-or-none, and G8's
# "named" default waited for a writer that never came -- the backstop's pass.
# `nros build` now writes the decision into the resolve directory
# (`resolved-sizing.cmake`), and the module TAKES it: the descriptor is copied
# to the fixed path, the fragment says what was decided, and nothing is armed.
# The resolver (`_nros_load_west_sizing_descriptor`) calls the one function
# this drives, `nros_sizing_descriptor_west_decide`.
DPROJ="$TEST_TMPDIR/decide"
DRES="$TEST_TMPDIR/decide-resolve"
mkdir -p "$DPROJ" "$DRES"
cat > "$DPROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_west_decide_test NONE)
include("$ENV{NROS_TEST_MODULE}")
nros_sizing_descriptor_west_fragment(_frag)
nros_sizing_descriptor_west_decide("$ENV{NROS_TEST_RESOLVED}" "")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${_frag}")
nros_promise_read("${_frag}")
include("${_frag}")
message(STATUS "DECIDED=${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
if(NOT NROS_SIZING_DESCRIPTOR_FOR_CARGO STREQUAL ""
   AND NOT EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
    nros_sizing_descriptor_west_arm_backstop("${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
endif()
add_custom_target(go ALL COMMAND ${CMAKE_COMMAND} -E echo "BUILT")
EOF

# run_decide -- configure a clean build dir, then build it once.
run_decide() {
    rm -rf "$DPROJ/build"
    DECIDE_OUT="$(NROS_TEST_MODULE="$MODULE" NROS_TEST_RESOLVED="$DRES" \
        cmake -G Ninja -S "$DPROJ" -B "$DPROJ/build" 2>&1)"
    DECIDE_RC=$?
    DECIDE_BUILD="$(timeout 120 ninja -C "$DPROJ/build" 2>&1)"
    DECIDE_RERUNS="$(printf '%s\n' "$DECIDE_BUILD" | grep -c 'Re-running CMake')"
}

log_info "G9. the resolve's decision for a Rust west image is taken: one pass, either way"
printf 'schema_version = 2\n# the image descriptor\n' > "$DRES/zephyr.toml"
printf 'set(NROS_RESOLVED_SIZING_DESCRIPTOR "%s")\n' "$DRES/zephyr.toml" \
    > "$DRES/resolved-sizing.cmake"
run_decide
check
if [ "$DECIDE_RC" -ne 0 ] || ! nros_grep_q "DECIDED=[^ ]*/nros/sizing/west-cargo.toml\$" <<<"$DECIDE_OUT" \
   || ! cmp -s "$DRES/zephyr.toml" "$DPROJ/build/nros/sizing/west-cargo.toml"; then
    fail "G9: a resolve that NAMED a descriptor did not reach cargo's fixed path in pass 1 \
(rc=$DECIDE_RC) -- $DECIDE_OUT"
fi
check
if [ "$DECIDE_RERUNS" -ne 0 ] || nros_grep_q "changed after the readers" <<<"$DECIDE_OUT"; then
    fail "G9: a named decision still cost a re-configure ($DECIDE_RERUNS) -- $DECIDE_OUT
$DECIDE_BUILD"
fi
printf 'set(NROS_RESOLVED_SIZING_DESCRIPTOR "")\n' > "$DRES/resolved-sizing.cmake"
run_decide
check
if ! nros_grep_q "DECIDED=\$" <<<"$DECIDE_OUT" || [ -e "$DPROJ/build/nros/sizing/west-cargo.toml" ]; then
    fail "G9: a resolve that decided NONE still named a descriptor to cargo -- $DECIDE_OUT"
fi
check
if [ "$DECIDE_RERUNS" -ne 0 ] || nros_grep_q "none was written" <<<"$DECIDE_OUT"; then
    fail "G9: a none decision still armed the backstop's re-configure ($DECIDE_RERUNS) -- \
$DECIDE_OUT"
fi
# No decision file (a C/C++ west image, whose entry decides): G8's default, unchanged.
rm -f "$DRES/resolved-sizing.cmake"
run_decide
check
if ! nros_grep_q "DECIDED=[^ ]*/nros/sizing/west-cargo.toml\$" <<<"$DECIDE_OUT"; then
    fail "G9: with no decision file the behind-a-resolve default changed -- $DECIDE_OUT"
fi

log_info "H1. a standalone leaf's descriptor reaches cargo (issues 1407/1378)"
OUT="$(NROS_TEST_ENTRY_FIRST= run_leaf "")"
RC=$?
check
if [ "$RC" -ne 0 ]; then
    fail "H1: the leaf writer failed the configure -- a leaf with no descriptor must \
configure exactly as before (RFC-0100 D6) -- $OUT"
fi
check
if ! nros_grep_q "WROTE_LEAF=.*/nros/sizing/leafentry.toml" <<<"$OUT"; then
    fail "H1: the leaf writer did not report the path it wrote -- $OUT"
fi
check
if ! nros_grep_q "LEAF_CARGO_ROW=NROS_SIZING_DESCRIPTOR=.*/nros/sizing/leafentry.toml" <<<"$OUT"; then
    fail "H1: no cargo env row, so the standalone-leaf road still names nothing and \
issue 1378's queryable count reaches the backend only through the env carrier -- $OUT"
fi

log_info "H2. an ENTRY descriptor outranks a leaf one, and both still yield a row"
OUT="$(run_leaf 1)"
check
if ! nros_grep_q "LEAF_CARGO_ROW=NROS_SIZING_DESCRIPTOR=.*/nros/sizing/entry.toml" <<<"$OUT"; then
    fail "H2: with an entry AND a leaf descriptor in scope the ENTRY's must win. \
Emitting nothing here would mean the two lists were merged, so a leaf path turned a \
ONE-entry configure into G3's 'two descriptors, therefore none' -- withdrawing a fact \
the NROS_DECLARED_* carrier still delivers -- $OUT"
fi

# ---------------------------------------------------------------------------
# I. the Cyclone facts reach `nros_rmw_cyclonedds` (issues 1653 + 1661,
#    RFC-0100 D5/D11) -- `nros_sizing_descriptor_apply_cyclonedds`.
#
#   I1. every STATED fact Cyclone reads (`[target] heap_budget_bytes`, `[types]`
#       `max_fields` / `max_kinds` / `max_nested_depth`) becomes ONE definition
#       on the target, however many times the function is called. Before issue
#       1661 only the heap arrived, so D11's floor was computed from the
#       header's 256 kinds while the descriptor stated 1;
#   I2. the facts come from the descriptor CARGO is named -- with several
#       entries that is the RUNTIME's (RFC-0100 D12), never an entry's: the
#       target is shared, so a per-entry `-D` let the last entry win;
#   I3. a REFUSED fact defines nothing -- the negative control. A function that
#       defined every knob it knows (or a default for a refused one) passes I1
#       and fails here.
# ---------------------------------------------------------------------------
CYC_BODY="$TEST_TMPDIR/cyclone-projection.cmake"
cat > "$CYC_BODY" <<'EOF'
set(NROS_SIZING_SCHEMA_VERSION 2)
set(NROS_SIZING_STATUS "derived")
set(NROS_SIZING_BASIS "contract")
set(NROS_SIZING_ENDPOINT_COUNT 0)
set(NROS_SIZING_TARGET_HEAP_BUDGET_BYTES 65536)
set(NROS_SIZING_TYPES_DISTINCT_COUNT 1)
set(NROS_SIZING_TYPES_MAX_FIELDS 3)
set(NROS_SIZING_TYPES_MAX_KINDS 5)
set(NROS_SIZING_TYPES_MAX_NESTED_DEPTH 2)
EOF
CYC_REFUSED_BODY="$TEST_TMPDIR/cyclone-refused.cmake"
cat > "$CYC_REFUSED_BODY" <<'EOF'
set(NROS_SIZING_SCHEMA_VERSION 2)
set(NROS_SIZING_STATUS "partial")
set(NROS_SIZING_BASIS "contract")
set(NROS_SIZING_ENDPOINT_COUNT 0)
set(NROS_SIZING_TARGET_HEAP_BUDGET_BYTES_REFUSED "the board states no memory rung")
set(NROS_SIZING_TYPES_MAX_FIELDS_REFUSED "a type has no schema")
set(NROS_SIZING_TYPES_MAX_KINDS_REFUSED "a type has no schema")
set(NROS_SIZING_TYPES_MAX_NESTED_DEPTH_REFUSED "a type has no schema")
EOF

CYC_DRIVER="$TEST_TMPDIR/cyclone-driver.cmake"
cat > "$CYC_DRIVER" <<'EOF'
function(nros_resolve_cli _out)
    set(${_out} "$ENV{NROS_TEST_CLI}" PARENT_SCOPE)
endfunction()
include("$ENV{NROS_TEST_MODULE}")
file(WRITE "${CMAKE_BINARY_DIR}/cyc.c" "int nros_test_cyc;\n")
add_library(nros_rmw_cyclonedds STATIC "${CMAKE_BINARY_DIR}/cyc.c")
# The configure's recorded entries and descriptors, as `nano_ros_entry()` and
# the producers leave them.
foreach(_e IN LISTS NROS_TEST_ENTRIES)
    set_property(GLOBAL APPEND PROPERTY NROS_SIZING_RUNTIME_ENTRIES "${_e}")
endforeach()
set_property(GLOBAL APPEND PROPERTY NROS_SIZING_DESCRIPTOR_PATHS "$ENV{NROS_TEST_DESCRIPTOR}")
if(NOT "$ENV{NROS_TEST_RUNTIME}" STREQUAL "")
    # What `nros_sizing_descriptor_from_model` records for D12's runtime write.
    set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_CLI "$ENV{NROS_TEST_CLI}")
    set_property(GLOBAL PROPERTY NROS_SIZING_RUNTIME_BUILD_DIR "${CMAKE_BINARY_DIR}")
    set_property(GLOBAL APPEND PROPERTY NROS_ENTITY_INVENTORY_MODELS "$ENV{NROS_TEST_MODEL}")
    set_property(GLOBAL APPEND PROPERTY NROS_SIZING_RUNTIME_RMWS "cyclonedds")
endif()
if(NOT "$ENV{NROS_TEST_WEST_DEFERRED}" STREQUAL "")
    # phase-530 W7 -- the module's call happens inside `find_package(Zephyr)`,
    # BEFORE the entry copies the descriptor to `west-cargo.toml`. `early` is
    # the retired shape (read now), `deferred` the fix (read at the end).
    add_library(nros STATIC "${CMAKE_BINARY_DIR}/cyc.c")
    if("$ENV{NROS_TEST_WEST_DEFERRED}" STREQUAL "early")
        nros_sizing_descriptor_west_fragment(_wf)
        set(NROS_SIZING_DESCRIPTOR_FOR_CARGO "")
        if(EXISTS "${_wf}")
            include("${_wf}")
        endif()
        set(_wd "")
        if(NOT NROS_SIZING_DESCRIPTOR_FOR_CARGO STREQUAL ""
           AND EXISTS "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
            set(_wd "${NROS_SIZING_DESCRIPTOR_FOR_CARGO}")
        endif()
        nros_sizing_descriptor_apply_cyclonedds(TARGET nros DESCRIPTOR "${_wd}")
    else()
        nros_sizing_descriptor_west_apply_cyclonedds_deferred(nros)
    endif()
    # ... then the ENTRY, later in the configure: it copies its descriptor to
    # the fixed path and records "named" (`nros_sizing_descriptor_record_for_west`).
    nros_sizing_descriptor_west_cargo_path(_wc)
    configure_file("$ENV{NROS_TEST_DESCRIPTOR}" "${_wc}" COPYONLY)
    nros_sizing_descriptor_west_fragment(_wf)
    nros_sizing_descriptor_west_body(_wb TRUE)
    file(WRITE "${_wf}" "${_wb}")
    file(GENERATE OUTPUT "${CMAKE_BINARY_DIR}/nros-defs.txt"
        CONTENT "$<TARGET_PROPERTY:nros,COMPILE_DEFINITIONS>\n")
    set(_defs "(see nros-defs.txt)")
elseif("$ENV{NROS_TEST_WEST}" STREQUAL "")
    nros_sizing_descriptor_apply_cyclonedds()
    nros_sizing_descriptor_apply_cyclonedds()
    get_target_property(_defs nros_rmw_cyclonedds COMPILE_DEFINITIONS)
else()
    # The Zephyr WEST road (issue 1653): the module's own `nros` library, and
    # the descriptor the west fragment names -- possibly none.
    add_library(nros STATIC "${CMAKE_BINARY_DIR}/cyc.c")
    nros_sizing_descriptor_apply_cyclonedds(
        TARGET nros DESCRIPTOR "$ENV{NROS_TEST_WEST_DESCRIPTOR}")
    get_target_property(_defs nros COMPILE_DEFINITIONS)
    get_target_property(_cdefs nros_rmw_cyclonedds COMPILE_DEFINITIONS)
    message(STATUS "CYC_OTHER_TARGET=${_cdefs}")
endif()
message(STATUS "CYC_DEFS=${_defs}")
EOF
CYC_PROJ="$TEST_TMPDIR/cycproj"
mkdir -p "$CYC_PROJ"
cat > "$CYC_PROJ/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_descriptor_cyclone_test C)
set(NROS_TEST_ENTRIES "$ENV{NROS_TEST_ENTRIES}")
include("$ENV{NROS_TEST_DRIVER}")
EOF

# run_cyc <body> <entries;...> <runtime-stub-or-empty> -> stdout+stderr
run_cyc() {
    rm -rf "$CYC_PROJ/build"
    NROS_TEST_MODULE="$MODULE" \
    NROS_TEST_DRIVER="$CYC_DRIVER" \
    NROS_TEST_CLI="${3:-$STUB}" \
    NROS_TEST_RUNTIME="$3" \
    NROS_TEST_MODEL="$MODEL" \
    NROS_TEST_DESCRIPTOR="$DESCRIPTOR" \
    NROS_TEST_ENTRIES="$2" \
    NROS_STUB_BODY="$1" \
    NROS_STUB_RC=0 \
        cmake -S "$CYC_PROJ" -B "$CYC_PROJ/build" 2>&1
}

log_info "I1. every stated Cyclone fact reaches nros_rmw_cyclonedds, once (issue 1661)"
OUT="$(run_cyc "$CYC_BODY" "talker" "")"
for want in NROS_CYCLONEDDS_HEAP_BUDGET_BYTES=65536 NROS_CYCLONEDDS_MAX_FIELDS=3 \
            NROS_CYCLONEDDS_MAX_KINDS=5 NROS_CYCLONEDDS_MAX_NESTED_DEPTH=2; do
    check
    if ! nros_grep_q "CYC_DEFS=.*$want" <<<"$OUT"; then
        fail "I1: $want did not reach nros_rmw_cyclonedds, so heap_budget.hpp keeps its \
default and D11's floor is not this image's -- $OUT"
    fi
done
check
if nros_grep_q "CYC_DEFS=.*MAX_KINDS=5.*MAX_KINDS=5" <<<"$OUT"; then
    fail "I1: a second call defined the facts twice -- the function must apply once per \
configure -- $OUT"
fi
check
if nros_grep_q "CYC_DEFS=.*MAX_DESCRIPTOR_TYPES" <<<"$OUT"; then
    fail "I1: MAX_DESCRIPTOR_TYPES was defined from the descriptor, a second writer of \
model_ingest's knob -- $OUT"
fi

log_info "I2. several entries: the RUNTIME descriptor decides, never an entry's (D12)"
# Answers D12's runtime write with a file, serves the I1 projection for a read of
# THAT file and a different one (max_kinds 99) for any other -- so an entry's
# descriptor reaching the target is visible as 99.
CYC_RT_STUB="$TEST_TMPDIR/nros-cyc-runtime-stub"
cat > "$CYC_RT_STUB" <<'STUB_EOF'
#!/bin/bash
build_dir="" out="" prev="" composed=""
for a in "$@"; do
    case "$prev" in
        --build-dir) build_dir="$a" ;;
        --output-cmake) out="$a" ;;
    esac
    case "$a" in --composed-entry) composed=1 ;; esac
    prev="$a"
done
if [ -n "$composed" ]; then
    mkdir -p "$build_dir/nros/sizing/runtime"
    echo 'schema_version = 2' > "$build_dir/nros/sizing/runtime/shared.toml"
    echo "$build_dir/nros/sizing/runtime/shared.toml"
    exit 0
fi
if [ -n "$out" ]; then
    case "$*" in
        *runtime/shared.toml*) cp "$NROS_STUB_BODY" "$out" ;;
        *) echo 'set(NROS_SIZING_TYPES_MAX_KINDS 99)' > "$out" ;;
    esac
fi
STUB_EOF
chmod +x "$CYC_RT_STUB"
OUT="$(run_cyc "$CYC_BODY" "one;two" "$CYC_RT_STUB")"
check
if ! nros_grep_q "CYC_DEFS=.*NROS_CYCLONEDDS_MAX_KINDS=5" <<<"$OUT"; then
    fail "I2: the runtime descriptor's facts did not reach the shared target -- $OUT"
fi
check
if nros_grep_q "MAX_KINDS=99" <<<"$OUT"; then
    fail "I2: an ENTRY's descriptor sized the shared Cyclone target -- issue 1600's \
last-writer shape on the C++ half -- $OUT"
fi

log_info "I4. the west road: TARGET nros, DESCRIPTOR from the west fragment (issue 1653)"
OUT="$(NROS_TEST_WEST=1 NROS_TEST_WEST_DESCRIPTOR="$DESCRIPTOR" run_cyc "$CYC_BODY" "talker" "")"
check
if ! nros_grep_q "CYC_DEFS=.*NROS_CYCLONEDDS_HEAP_BUDGET_BYTES=65536.*MAX_KINDS=5" <<<"$OUT"; then
    fail "I4: the west road's descriptor did not reach the module's nros library, so a \
Zephyr Cyclone image's D11 check stays inert -- $OUT"
fi
check
if nros_grep_q "CYC_OTHER_TARGET=.*NROS_CYCLONEDDS_" <<<"$OUT"; then
    fail "I4: TARGET nros was asked for and nros_rmw_cyclonedds got the facts -- $OUT"
fi
log_info "I5. the west road reads west-cargo.toml AFTER the entry copies it (phase-530 W7, issue 1653)"
# The fifth configure-time producer RFC-0120 D6 names. Read where the module is
# processed, the C++ half compiled from the PREVIOUS configure's copy (a clean
# build dir: from nothing), and issue 0991's fixed point paid a pass to catch
# up. Deferred to the end of the configure, the read follows the write.
OUT="$(NROS_TEST_WEST_DEFERRED=early run_cyc "$CYC_BODY" "talker" "")"
check
if nros_grep_q "NROS_CYCLONEDDS_" "$CYC_PROJ/build/nros-defs.txt"; then
    fail "I5 control: an EARLY read saw the copy the entry wrote after it -- the case \
below proves nothing -- $(cat "$CYC_PROJ/build/nros-defs.txt")"
fi
OUT="$(NROS_TEST_WEST_DEFERRED=deferred run_cyc "$CYC_BODY" "talker" "")"
check
if ! nros_grep_q "NROS_CYCLONEDDS_HEAP_BUDGET_BYTES=65536" "$CYC_PROJ/build/nros-defs.txt" \
   || ! nros_grep_q "NROS_CYCLONEDDS_MAX_KINDS=5" "$CYC_PROJ/build/nros-defs.txt"; then
    fail "I5: the deferred west apply did not read the descriptor the entry copied in \
this configure, so the Cyclone C++ half lags a configure behind its Rust half -- \
$(cat "$CYC_PROJ/build/nros-defs.txt" 2>/dev/null) -- $OUT"
fi

log_info "I4b. the west road named NO descriptor: nothing, even though cargo_env has one"
OUT="$(NROS_TEST_WEST=1 NROS_TEST_WEST_DESCRIPTOR= run_cyc "$CYC_BODY" "talker" "")"
check
if nros_grep_q "CYC_DEFS=.*NROS_CYCLONEDDS_" <<<"$OUT"; then
    fail "I4b: an empty DESCRIPTOR fell back to another file -- the west road names its \
descriptor or none, never a guess -- $OUT"
fi

log_info "I3. a refused fact defines nothing (negative control)"
OUT="$(run_cyc "$CYC_REFUSED_BODY" "talker" "")"
check
if nros_grep_q "CYC_DEFS=.*NROS_CYCLONEDDS_" <<<"$OUT"; then
    fail "I3: a refused fact produced a definition -- D6 forbids a value for a fact \
nobody stated -- $OUT"
fi
check
if ! nros_grep_q "states no Cyclone fact" <<<"$OUT"; then
    fail "I3: an all-refused descriptor was silent about keeping the defaults -- $OUT"
fi

# ---------------------------------------------------------------------------
# J. the bound tables a configure that REGISTERED none hands the writer.
#
# A Rust `nros::main!` entry on the cmake road calls no
# `nros_find_interfaces()`, so `NROS_MESSAGE_BOUNDS_FRAGMENTS` is empty, while
# `nros configure` composed the image's message-bound seed over the metadata
# probe's tables and names them in the seed's input record
# (`NROS_RESOLVED_BOUNDS_TABLE_FILES`). Before, the writer got no table, every
# subscription row refused `wire_bound_bytes`, and the zenoh payload classes
# fell to the crate defaults.
#
#   J1. nothing registered: the seed's tables are passed, the branch is SAID,
#       and the record is a configure dependency (issue 1018);
#   J2. a registered package keeps ITS OWN table -- the seed only fills in the
#       packages this configure did not register, so a C/C++ configure is
#       unchanged;
#   J3. no configure in front (no resolve dir published): refused, as before --
#       the negative control;
#   J4. a record from a CLI that wrote no paths: refused, never guessed.
# ---------------------------------------------------------------------------
BND_ROOT="$TEST_TMPDIR/bounds"
mkdir -p "$BND_ROOT/resolve" "$BND_ROOT/probe/auo_msgs" "$BND_ROOT/probe/std_msgs" \
    "$BND_ROOT/registered/std_msgs" "$BND_ROOT/src"
for t in "$BND_ROOT/probe/auo_msgs" "$BND_ROOT/probe/std_msgs" "$BND_ROOT/registered/std_msgs"; do
    printf '{"types": []}\n' > "$t/nros_message_bounds.json"
done
printf 'set(BOUND seeded)\n' > "$BND_ROOT/resolve/resolved-message-bounds.cmake"
write_bnd_record() { # [files]  (empty -> a record with no TABLE_FILES line)
    {
        printf 'set(NROS_RESOLVED_BOUNDS_INPUTS_SCHEMA 1)\n'
        printf 'set(NROS_RESOLVED_BOUNDS_TABLES [==[auo_msgs=aa;std_msgs=bb]==])\n'
        printf 'set(NROS_RESOLVED_BOUNDS_ENTITY_SHA256 cc)\n'
        printf 'set(NROS_RESOLVED_BOUNDS_CEILING 2048)\n'
        if [ -n "$1" ]; then
            printf 'set(NROS_RESOLVED_BOUNDS_TABLE_FILES [==[%s]==])\n' "$1"
        fi
    } > "$BND_ROOT/resolve/resolved-message-bounds-inputs.cmake"
}
SEED_FILES="$BND_ROOT/probe/auo_msgs/nros_message_bounds.json;$BND_ROOT/probe/std_msgs/nros_message_bounds.json"
cat > "$BND_ROOT/src/CMakeLists.txt" <<EOF
cmake_minimum_required(VERSION 3.20)
project(nros_sizing_bound_args_probe NONE)
include("$PROJECT_ROOT/cmake/NanoRosMessageBounds.cmake")
include("$PROJECT_ROOT/cmake/NanoRosResolved.cmake")
include("$MODULE")
# The one name rule \`nros_message_bounds_files()\` owns (NanoRosCodegenCore,
# not loaded here): the JSON beside the fragment.
if(NOT COMMAND nros_message_bounds_files)
    function(nros_message_bounds_files _dir _json _cmake)
        set(\${_json} "\${_dir}/nros_message_bounds.json" PARENT_SCOPE)
        set(\${_cmake} "\${_dir}/nros_message_bounds.cmake" PARENT_SCOPE)
    endfunction()
endif()
if(PROBE_PUBLISH)
    nros_configured_publish("$BND_ROOT/resolve")
else()
    nros_configured_publish("")
endif()
if(PROBE_REGISTER)
    nros_message_bounds_register_fragment("$BND_ROOT/registered/std_msgs/nros_message_bounds.cmake")
endif()
_nros_sizing_bound_args(_args)
string(REPLACE ";" " " _args "\${_args}")
message(STATUS "BOUND_ARGS=\${_args}")
get_property(_deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
message(STATUS "BOUND_DEPS=\${_deps}")
EOF
run_bnd() { # <publish> <register>
    rm -rf "$BND_ROOT/build"
    cmake -S "$BND_ROOT/src" -B "$BND_ROOT/build" \
        -DPROBE_PUBLISH="$1" -DPROBE_REGISTER="$2" 2>&1
}

log_info "J1. nothing registered: the seed's tables reach the writer, and it says so"
write_bnd_record "$SEED_FILES"
OUT="$(run_bnd 1 "")"
check
if ! nros_grep_q "BOUND_ARGS=--bound-inventory $BND_ROOT/probe/auo_msgs/nros_message_bounds.json --bound-inventory $BND_ROOT/probe/std_msgs/nros_message_bounds.json$" <<<"$OUT"; then
    fail "J1: a configure that registered no table did not hand the writer the tables \
\`nros configure\` composed the seed over -- every subscription row refuses its bound -- $OUT"
fi
check
if ! nros_grep_q "bounds from 0 registered table(s) and 2 table(s)" <<<"$OUT"; then
    fail "J1: the seeded branch was not said -- $OUT"
fi
check
if ! nros_grep_q "BOUND_DEPS=.*resolved-message-bounds-inputs.cmake" <<<"$OUT"; then
    fail "J1: the record naming the tables is not a configure dependency (issue 1018) -- $OUT"
fi

log_info "J2. a registered package keeps its own table; the seed fills in the rest"
OUT="$(run_bnd 1 1)"
check
if ! nros_grep_q "BOUND_ARGS=--bound-inventory $BND_ROOT/registered/std_msgs/nros_message_bounds.json --bound-inventory $BND_ROOT/probe/auo_msgs/nros_message_bounds.json$" <<<"$OUT"; then
    fail "J2: expected the registered std_msgs table plus the seed's auo_msgs only -- $OUT"
fi
check
if ! nros_grep_q "bounds from 1 registered table(s) and 1 table(s)" <<<"$OUT"; then
    fail "J2: the mixed branch was not said -- $OUT"
fi

log_info "J3. no configure in front: refused, as before (negative control)"
OUT="$(run_bnd "" "")"
check
if ! nros_grep_q "BOUND_ARGS=$" <<<"$OUT"; then
    fail "J3: tables were passed with no resolve dir published -- $OUT"
fi
check
if ! nros_grep_q "sizing descriptor bounds REFUSED" <<<"$OUT"; then
    fail "J3: the refusal was not said -- $OUT"
fi
check
if nros_grep_q "BOUND_DEPS=.*resolved-message-bounds-inputs.cmake" <<<"$OUT"; then
    fail "J3: a record nobody read became a configure dependency -- $OUT"
fi

log_info "J4. a record that names no table files: refused, never guessed"
write_bnd_record ""
OUT="$(run_bnd 1 "")"
check
if ! nros_grep_q "BOUND_ARGS=$" <<<"$OUT"; then
    fail "J4: tables were passed from a record that names none -- $OUT"
fi

# ---------------------------------------------------------------------------
echo
if [ "$FAILURES" -eq 0 ]; then
    log_success "cmake sizing-descriptor reader: $CHECKS checks passed"
    exit 0
fi
log_error "cmake sizing-descriptor reader: $FAILURES of $CHECKS checks failed"
exit 1
