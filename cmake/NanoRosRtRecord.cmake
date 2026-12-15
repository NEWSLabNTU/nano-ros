# NanoRosRtRecord.cmake -- where this configure's entries write their
# real-time levels.
#
# Every configure that includes nano_ros writes ONE file,
# `${CMAKE_BINARY_DIR}/nros/rt-record.txt`, listing each entry's levels
# directory and image name, one tab-separated line per entry. A reader
# (`nros-tests`' every-image views check) reads where the levels are instead
# of walking the build tree for them.
#
# The file is written whenever nano_ros is included, so an ABSENT file means
# the build predates the record (rebuild it), and a file with no entry lines
# means the configure declared no entry. It is one file per configure, not one
# per entry, so a removed or renamed entry leaves no stale line behind. It is
# rewritten only when its content changes.
#
# GitHub #6662 (RFC-0151 D10): the build stage records, the test reads.

include_guard(GLOBAL)

# Record one entry: `dir` is the directory `nros dev codegen entry` writes the
# levels to, `image` the name it writes them under (`<image>.<level>.json`).
function(nros_rt_record_entry dir image)
    set_property(GLOBAL APPEND PROPERTY NROS_RT_RECORD_ENTRIES "${dir}\t${image}")
endfunction()

function(_nros_rt_record_write)
    get_property(_entries GLOBAL PROPERTY NROS_RT_RECORD_ENTRIES)
    set(_text "# nano-ros rt record v1: <levels dir><TAB><image>, one line per entry\n")
    foreach(_e IN LISTS _entries)
        string(APPEND _text "${_e}\n")
    endforeach()
    set(_path "${CMAKE_BINARY_DIR}/nros/rt-record.txt")
    set(_old "")
    if(EXISTS "${_path}")
        file(READ "${_path}" _old)
    endif()
    if(NOT _old STREQUAL _text)
        file(WRITE "${_path}" "${_text}")
    endif()
endfunction()

# Written once, after the top-level directory (and so every subdirectory and
# entry) has been processed.
get_property(_nros_rt_record_armed GLOBAL PROPERTY NROS_RT_RECORD_ARMED)
if(NOT _nros_rt_record_armed)
    set_property(GLOBAL PROPERTY NROS_RT_RECORD_ARMED TRUE)
    cmake_language(DEFER DIRECTORY "${CMAKE_SOURCE_DIR}" CALL _nros_rt_record_write)
endif()
unset(_nros_rt_record_armed)
