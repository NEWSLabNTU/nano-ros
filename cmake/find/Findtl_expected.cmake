# Find module for tl_expected — RFC-0156 (ported ROS libraries).
#
# nano-ros's port, the `tl_expected/` package of the `cpp_polyfills` port
# repository (in-tree copy `packages/api/nros-tl-expected/`): upstream tl_expected
# 1.3.2's `tl_expected/expected.hpp`, mirrored without <functional>/<cassert> so
# it builds freestanding, and `<tl/expected.hpp>` forwarding to it. Module mode
# is searched before config mode, so a host with ROS installed still gets this
# port.
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-tl-expected nros-tl-expected REPO cpp_polyfills PACKAGE tl_expected)

if(TARGET tl_expected::tl_expected)
    set(tl_expected_FOUND TRUE)
else()
    set(tl_expected_FOUND FALSE)
endif()
