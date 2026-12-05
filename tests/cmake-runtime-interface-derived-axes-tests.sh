#!/bin/bash
# tests/cmake-runtime-interface-derived-axes-tests.sh
#
# Exercises the DERIVED axes of the runtime-interface table in
# `cmake/NanoRosRuntimeInterfaceTypes.cmake`, in `cmake -P` script mode.
#
# A contract with monitor rows arms a `/diagnostics` reporter on every executor
# that installs them, typed `diagnostic_msgs/msg/DiagnosticArray`. On a
# descriptor-registry backend (Cyclone) the image must carry that type's
# descriptor, so the axis `contract_reporter` is turned on from the entity
# inventory's derived monitor counts, never from the declared features.
#
# WHAT IS ASSERTED:
#
#   A. Rate rows only, age rows only, and both: the axis is on.
#   B. No rows, and an absent inventory: the axis is off.
#   C. A MONITORS-ONLY image (no declared feature at all) still gets the axis
#      from `nros_runtime_interface_axes`, which is what the Zephyr road's
#      guard now asks. It asked "are there declared features", and such an
#      image would have generated nothing.
#   D. Declared and derived axes combine without duplicates, declared first.
#   E. `nros_runtime_interface_derived_types` does nothing on a road that has
#      not run `nros_runtime_interface_types` yet (the Zephyr module's order),
#      and nothing for a backend with no per-message hook.
#   F. The table is a configure dependency by its NORMALIZED path (issue 3088):
#      a `cmake/../packages/...` spelling beside a normalized one is the same
#      file to ninja, which then refuses to load ("defined as an output
#      multiple times").

set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fail=0
run_case() {
    local name="$1" script="$2"
    printf '%s\n' "$script" > "$TMP/case.cmake"
    if out="$(cmake -DREPO="$REPO" -P "$TMP/case.cmake" 2>&1)"; then
        echo "PASS: $name"
    else
        echo "FAIL: $name"
        printf '%s\n' "$out" | sed 's/^/    /'
        fail=1
    fi
}

inv() {
    # inv <file> <rate rows|-> <age rows|->
    : > "$1"
    [ "$2" = "-" ] || printf 'set(NROS_DERIVED_EXECUTOR_MAX_MONITORS %s)\n' "$2" >> "$1"
    [ "$3" = "-" ] || printf 'set(NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS %s)\n' "$3" >> "$1"
}

inv "$TMP/rate.cmake" 2 0
inv "$TMP/age.cmake" 0 3
inv "$TMP/both.cmake" 1 1
inv "$TMP/none.cmake" 0 0
inv "$TMP/unstated.cmake" - -

PRE='include("${REPO}/cmake/NanoRosRuntimeInterfaceTypes.cmake")
macro(expect got want what)
    if(NOT "${got}" STREQUAL "${want}")
        message(FATAL_ERROR "${what}: got [${got}], want [${want}]")
    endif()
endmacro()'

run_case "A: rate, age and both rows turn the reporter axis on" "$PRE
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/rate.cmake\")
expect(\"\${a}\" contract_reporter \"rate rows\")
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/age.cmake\")
expect(\"\${a}\" contract_reporter \"age rows\")
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/both.cmake\")
expect(\"\${a}\" contract_reporter \"both\")"

run_case "B: no rows, unstated rows and no inventory leave it off" "$PRE
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/none.cmake\")
expect(\"\${a}\" \"\" \"zero rows\")
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/unstated.cmake\")
expect(\"\${a}\" \"\" \"no counts stated\")
nros_runtime_interface_derived_axes(a INVENTORY \"$TMP/absent.cmake\")
expect(\"\${a}\" \"\" \"no inventory\")
nros_runtime_interface_derived_axes(a)
expect(\"\${a}\" \"\" \"no inventory named\")
if(DEFINED NROS_DERIVED_EXECUTOR_MAX_MONITORS)
    message(FATAL_ERROR \"the fragment leaked into the caller's scope\")
endif()"

run_case "C: a monitors-only image (no declared feature) gets the axis" "$PRE
set(NROS_FEATURES \"\")
nros_runtime_interface_axes(a FEATURES \${NROS_FEATURES} INVENTORY \"$TMP/rate.cmake\")
expect(\"\${a}\" contract_reporter \"monitors only\")
if(NOT a)
    message(FATAL_ERROR \"the road's guard would skip a monitors-only image\")
endif()"

run_case "D: declared and derived axes combine, declared first, once each" "$PRE
nros_runtime_interface_axes(a FEATURES param_services rosout INVENTORY \"$TMP/both.cmake\")
expect(\"\${a}\" \"param_services;rosout;contract_reporter\" \"combined\")
nros_runtime_interface_axes(a FEATURES param_services INVENTORY \"$TMP/none.cmake\")
expect(\"\${a}\" param_services \"declared only\")"

run_case "E: the derived call stands down before any road ran, and with no hook" "$PRE
nros_runtime_interface_derived_types(INVENTORY \"$TMP/rate.cmake\")
if(TARGET nros_runtime_interface_types)
    message(FATAL_ERROR \"generated before any road recorded itself\")
endif()
set_property(GLOBAL PROPERTY NROS_RUNTIME_INTERFACE_ROAD recorded)
set_property(GLOBAL PROPERTY NROS_RUNTIME_INTERFACE_RMW none)
nros_runtime_interface_derived_types(INVENTORY \"$TMP/rate.cmake\")
get_property(r GLOBAL PROPERTY NROS_RUNTIME_INTERFACE_RMW)
expect(\"\${r}\" none \"the replay must not overwrite the recorded road\")"

# The package walk uses `IN_LIST`, so this case sets the policy a project's
# `cmake_minimum_required` would, BEFORE the include (a function records the
# policies in force where it is defined).
run_case "F: the table is a configure dependency by its normalized path" "cmake_policy(VERSION 3.22)
$PRE
_nros_runtime_interface_packages(contract_reporter p)
get_property(deps DIRECTORY PROPERTY CMAKE_CONFIGURE_DEPENDS)
set(found 0)
foreach(d IN LISTS deps)
    if(d MATCHES \"runtime-interface-types[.]json\$\")
        set(found 1)
        if(d MATCHES \"/[.][.]/\")
            message(FATAL_ERROR \"un-normalized configure dependency: \${d}\")
        endif()
    endif()
endforeach()
expect(\"\${found}\" 1 \"the table is a configure dependency\")"

exit "$fail"
