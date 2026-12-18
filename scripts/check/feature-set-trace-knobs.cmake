# GitHub #7073 -- the CMake road turns the image's trace knobs into features.
#
# `trace.callbacks` (NROS_TRACE_CALLBACKS) must reach nros-c / nros-cpp as
# `trace-callbacks`, and with a non-zero `trace.ring_bytes`
# (NROS_TRACE_RING_BYTES, default 8192) as `trace-ring` too, on every platform
# `nros_feature_set` serves; with the knob off, neither. The cargo road's twin
# is `apply_image_trace` in the CLI's facade, held by its unit tests.
#
# This ASKS `nros_feature_set` (its output, never its source) with the knob
# rows in the environment, the rung `nros_image_env_value` reads first. A
# planted feature list that is missing the ring is the negative control,
# every run.
#
# Usage: cmake -P scripts/check/feature-set-trace-knobs.cmake

cmake_minimum_required(VERSION 3.22)
get_filename_component(_root "${CMAKE_CURRENT_LIST_DIR}/../.." ABSOLUTE)
include("${_root}/cmake/NanoRosFeatureSet.cmake")

set(_platforms posix freertos freertos_armcm3 threadx threadx_linux threadx_riscv64)

# The problem with `feats` for a case expecting `want_hooks` / `want_ring`, or "".
function(_trace_problem out feats want_hooks want_ring)
    set(_p "")
    if(want_hooks AND NOT "trace-callbacks" IN_LIST feats)
        string(APPEND _p " missing trace-callbacks;")
    elseif(NOT want_hooks AND "trace-callbacks" IN_LIST feats)
        string(APPEND _p " trace-callbacks with the knob off;")
    endif()
    if(want_ring AND NOT "trace-ring" IN_LIST feats)
        string(APPEND _p " missing trace-ring;")
    elseif(NOT want_ring AND "trace-ring" IN_LIST feats)
        string(APPEND _p " trace-ring where it must be absent;")
    endif()
    set(${out} "${_p}" PARENT_SCOPE)
endfunction()

# Negative control: the rule refuses a planted set that lacks the ring.
_trace_problem(_ctl "alloc;trace-callbacks" TRUE TRUE)
if(_ctl STREQUAL "")
    message(FATAL_ERROR "feature-set-trace-knobs: the negative control passed; the rule checks nothing")
endif()

# case: callbacks ring_bytes want_hooks want_ring
set(_cases
    "unset|unset|0|0"
    "0|unset|0|0"
    "1|unset|1|1"
    "true|4096|1|1"
    "1|0|1|0")
set(_bad "")
set(_n 0)
foreach(_case IN LISTS _cases)
    string(REPLACE "|" ";" _f "${_case}")
    list(GET _f 0 _cb)
    list(GET _f 1 _rb)
    list(GET _f 2 _wh)
    list(GET _f 3 _wr)
    unset(ENV{NROS_TRACE_CALLBACKS})
    unset(ENV{NROS_TRACE_RING_BYTES})
    if(NOT _cb STREQUAL "unset")
        set(ENV{NROS_TRACE_CALLBACKS} "${_cb}")
    endif()
    if(NOT _rb STREQUAL "unset")
        set(ENV{NROS_TRACE_RING_BYTES} "${_rb}")
    endif()
    foreach(_crate c cpp)
        foreach(_platform IN LISTS _platforms)
            nros_feature_set(_feats CRATE ${_crate} RMW none PLATFORM ${_platform})
            _trace_problem(_p "${_feats}" ${_wh} ${_wr})
            math(EXPR _n "${_n} + 1")
            if(NOT _p STREQUAL "")
                string(APPEND _bad "\n  ${_crate}/${_platform} callbacks=${_cb} ring_bytes=${_rb}:${_p}")
            endif()
        endforeach()
    endforeach()
endforeach()
unset(ENV{NROS_TRACE_CALLBACKS})
unset(ENV{NROS_TRACE_RING_BYTES})
if(NOT _bad STREQUAL "")
    message(FATAL_ERROR "feature-set-trace-knobs: FAIL${_bad}")
endif()
message(STATUS "feature-set-trace-knobs: OK -- ${_n} feature sets follow trace.callbacks and trace.ring_bytes")
