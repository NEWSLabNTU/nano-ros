#!/usr/bin/env bash
# GitHub #7782 -- the parameter store's text capacities reach the C++ API.
#
# `nros-params` resolves `[knobs.params] max_name_bytes` / `max_string_value_bytes`,
# `nros-node` forwards them over `links`, and `nros-cpp`'s build script writes
# them into its per-build header as `NROS_CPP_PARAMS_MAX_NAME_BYTES` /
# `NROS_CPP_PARAMS_MAX_STRING_VALUE_BYTES`. `node_parameters.hpp` sizes its
# string read buffer from the second, plus the NUL the FFI keeps in it.
#
# Before this the C++ side carried a hand-copied 256: the store's DEFAULT
# without the NUL, so a full-length value came back cut by one byte, and a
# raised capacity never reached C++ at all.
#
# The three element bounds (array, string array, byte array) ride the same
# channel, for the inline value a `Parameter` holds.
#
# One build, with ALL five capacities raised to values no default spells
# (300, 80, 40, 12, 500),
# so finding them in the header proves delivery: a header that kept a default,
# or a hand-copied number, fails. Then one C++ TU checks the buffer the header
# derives (`NROS_NODE_PARAM_STRING_BUF == 301`) through the real include chain.
# A gate, not a test: it compiles, at gate time, in its own target dir.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
# shellcheck source=scripts/build/cargo.sh
source scripts/build/cargo.sh

features="${NROS_CPP_PARAM_CAPACITY_FEATURES:?the recipe passes the shipped C API features}"
gen="$(nros_scoped_target_dir check-cpp-param-capacities)"
export CARGO_TARGET_DIR="$gen"
placed="$gen/placed"

fail() {
    echo "cpp-param-capacity-header: FAIL -- $*" >&2
    exit 1
}

NROS_PARAMS_MAX_STRING_VALUE_BYTES=300 NROS_PARAMS_MAX_NAME_BYTES=80 \
    NROS_PARAMS_MAX_ARRAY_LEN=40 NROS_PARAMS_MAX_STRING_ARRAY_LEN=12 \
    NROS_PARAMS_MAX_BYTE_ARRAY_BYTES=500 \
    nros_cargo_placed "$placed" nros-cpp nros-c -- \
    build -p nros-c -p nros-cpp --no-default-features --features "$features" --quiet

cgen="$(nros_locate_artifact c-include --placed-dir "$placed")"
cppgen="$(nros_locate_artifact cpp-include --placed-dir "$placed")"
header="$cppgen/rclcpp/detail/nros_cpp_config_generated.h"
[ -f "$header" ] || fail "the build placed no $header"

want() {
    local macro="$1" value="$2" got
    got="$(sed -n "s/^#define $macro \\([0-9]*\\)\$/\\1/p" "$header")"
    [ "$got" = "$value" ] ||
        fail "$macro is '${got:-<absent>}' in $header, want $value (the knob did not reach the C++ header)"
    echo "  ok $macro = $value"
}
want NROS_CPP_PARAMS_MAX_STRING_VALUE_BYTES 300
want NROS_CPP_PARAMS_MAX_NAME_BYTES 80
want NROS_CPP_PARAMS_MAX_ARRAY_LEN 40
want NROS_CPP_PARAMS_MAX_STRING_ARRAY_LEN 12
want NROS_CPP_PARAMS_MAX_BYTE_ARRAY_BYTES 500

probe="$gen/param-capacity-probe.cpp"
printf '%s\n' \
    '#include "rclcpp/node_parameters.hpp"' \
    'static_assert(NROS_NODE_PARAM_STRING_BUF == 301,' \
    '              "the string read buffer is the store capacity plus the NUL");' \
    > "$probe"
"${CXX:-c++}" -std=c++17 -fsyntax-only \
    -I"$cppgen" -I"$cgen" \
    -Ipackages/api/nros-cpp/include \
    -Ipackages/api/nros-c/include \
    -Ipackages/platform/nros-platform-api/include \
    "$probe" || fail "NROS_NODE_PARAM_STRING_BUF is not the string capacity + 1 (see the compiler output)"
echo "  ok NROS_NODE_PARAM_STRING_BUF = 301"
echo "cpp-param-capacity-header: OK"
