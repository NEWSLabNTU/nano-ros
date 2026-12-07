# cmake/NanoRosCodegenRange.cmake
#
# Issue 3148 -- the codegen accepted range, read the way every reader reads it.
#
# The range lives in `packages/core/nros-core/src/codegen_version.range`: one
# line, exactly `<min> <max>`. Rust compiles its constants from that file
# (`codegen_version.rs`, `parse_range`), the CLI's guard reads it at run time,
# and this module reads it at configure. Nothing parses the
# `.rs` as text any more, so there is no second regex here to drift from it.
#
# Pure functions with no file-scope side effects, so the shared case table
# (`packages/core/nros-core/tests/codegen_range_cases.tsv`) can drive them from
# `cmake -P` (`scripts/check/codegen-range-cases.cmake`, run by
# `just check codegen-range-readers`).
include_guard(GLOBAL)

# nros_codegen_range_parse(<text> <status_var> <min_var> <max_var>)
#
# `<status_var>` is `ok` or `malformed`. Well-formed is exactly two unsigned
# decimal integers that fit a u32, separated and optionally surrounded by
# spaces, tabs, CRs and newlines, with min <= max -- the same rule as the Rust
# `parse_range`. A `;` is refused before the split, because cmake would read it
# as a list separator and accept `18;21` the other readers refuse.
function(nros_codegen_range_parse _text _status_var _min_var _max_var)
    set(${_status_var} "malformed" PARENT_SCOPE)
    set(${_min_var} "" PARENT_SCOPE)
    set(${_max_var} "" PARENT_SCOPE)
    string(FIND "${_text}" ";" _semi)
    if(NOT _semi EQUAL -1)
        return()
    endif()
    string(REGEX REPLACE "[ \t\r\n]+" ";" _toks "${_text}")
    list(REMOVE_ITEM _toks "")
    list(LENGTH _toks _n)
    if(NOT _n EQUAL 2)
        return()
    endif()
    set(_vals "")
    foreach(_t IN LISTS _toks)
        if(NOT _t MATCHES "^[0-9]+$")
            return()
        endif()
        # Leading zeros are an integer's, not its size: drop them before the
        # length bound, so `0000000000021` reads as 21 as it does in Rust.
        string(REGEX REPLACE "^0+([0-9])" "\\1" _t "${_t}")
        string(LENGTH "${_t}" _len)
        if(_len GREATER 10 OR _t GREATER 4294967295)
            return()
        endif()
        list(APPEND _vals "${_t}")
    endforeach()
    list(GET _vals 0 _lo)
    list(GET _vals 1 _hi)
    if(_lo GREATER _hi)
        return()
    endif()
    set(${_status_var} "ok" PARENT_SCOPE)
    set(${_min_var} "${_lo}" PARENT_SCOPE)
    set(${_max_var} "${_hi}" PARENT_SCOPE)
endfunction()

# nros_codegen_range_read(<file> <status_var> <min_var> <max_var>)
#
# `<status_var>` is `ok`, `absent` (no file: the tree predates the range file,
# or is not a nano-ros tree) or `malformed`.
function(nros_codegen_range_read _file _status_var _min_var _max_var)
    set(${_min_var} "" PARENT_SCOPE)
    set(${_max_var} "" PARENT_SCOPE)
    if(NOT EXISTS "${_file}")
        set(${_status_var} "absent" PARENT_SCOPE)
        return()
    endif()
    file(READ "${_file}" _text)
    nros_codegen_range_parse("${_text}" _st _lo _hi)
    set(${_status_var} "${_st}" PARENT_SCOPE)
    set(${_min_var} "${_lo}" PARENT_SCOPE)
    set(${_max_var} "${_hi}" PARENT_SCOPE)
endfunction()

# nros_codegen_range_verdict(<status> <min> <max> <emitted> <out_var>)
#
# The contract, for one range read and one CLI answer (`<emitted>` empty or
# non-numeric: the CLI could not answer `--codegen-version`). One of `accept`,
# `refuse`, `malformed`, `unchecked-range`, `unchecked-cli` -- the spellings of
# the shared table. The range is judged first: a malformed range refuses
# whatever the CLI says.
function(nros_codegen_range_verdict _status _min _max _emitted _out_var)
    if(_status STREQUAL "absent")
        set(${_out_var} "unchecked-range" PARENT_SCOPE)
    elseif(NOT _status STREQUAL "ok")
        set(${_out_var} "malformed" PARENT_SCOPE)
    elseif(NOT "${_emitted}" MATCHES "^[0-9]+$")
        set(${_out_var} "unchecked-cli" PARENT_SCOPE)
    elseif(_emitted LESS _min OR _emitted GREATER _max)
        set(${_out_var} "refuse" PARENT_SCOPE)
    else()
        set(${_out_var} "accept" PARENT_SCOPE)
    endif()
endfunction()
