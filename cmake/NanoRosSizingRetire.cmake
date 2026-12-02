# Issue 3077 -- retiring the sizing descriptor of an owned entry this configure
# no longer sizes. Its own file, included only by the generated cmake root of a
# workspace with owned entries, so a configure that never retires anything
# (the island-shaped Zephyr image, every hand-written root) does not read it.
include_guard(GLOBAL)
include("${CMAKE_CURRENT_LIST_DIR}/NanoRosSizingDescriptor.cmake")

# nros_sizing_descriptor_retire(ENTRY <entry> [BUILD_DIR <dir>])
#
# Issue 3077 -- delete the descriptor of an entry this configure writes none
# for. The producers below are the only writers, and each deletes a stale file
# only when it RUNS; an owned entry whose sizing arm went away (a host image's
# census opt-in removed) reaches none of them, so the file an earlier shape
# wrote outlived the configure and its readers reported pools the image does
# not have. The generated cmake root calls this for exactly those entries, by
# name, so it never touches another road's descriptor.
function(nros_sizing_descriptor_retire)
    cmake_parse_arguments(_nsr "" "ENTRY;BUILD_DIR" "" ${ARGN})
    if(NOT _nsr_ENTRY)
        message(FATAL_ERROR "nros_sizing_descriptor_retire: ENTRY is required")
    endif()
    set(_build_dir "${_nsr_BUILD_DIR}")
    if(NOT _build_dir)
        set(_build_dir "${CMAKE_BINARY_DIR}")
    endif()
    # The one path rule, from the module that owns it.
    nros_sizing_descriptor_path(_desc "${_build_dir}" "${_nsr_ENTRY}")
    if(EXISTS "${_desc}")
        file(REMOVE "${_desc}")
        message(STATUS
            "nano-ros: removed the sizing descriptor of `${_nsr_ENTRY}` -- this configure "
            "sizes it from nothing, so the file an earlier configure wrote is stale (${_desc})")
    endif()
endfunction()
