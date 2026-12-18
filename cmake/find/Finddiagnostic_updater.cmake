# Find module for diagnostic_updater — part of nano-ros's CMake package.
#
# Pulls in nano-ros's header-only `diagnostic_updater` at
# `packages/api/nros-diagnostic-updater/` (phase-482 W1 moved it out of the
# deleted `cmake/compat/`). That package's CMakeLists creates the
# `diagnostic_updater::diagnostic_updater` alias, matching the upstream
# `target_link_libraries(... diagnostic_updater::diagnostic_updater)` shape.
#
# phase-488 — `<diagnostic_updater/diagnostic_updater.hpp>` includes
# `diagnostic_msgs`, so the target carries that dependency, as upstream's
# `diagnostic_updaterConfig.cmake` does. Without it every consumer had to name
# `diagnostic_msgs__nano_ros_cpp` itself, and a stock package that names only
# `diagnostic_updater` failed on the header. RFC-0156 D6: the body is the one
# every ported library's module runs.
include("${CMAKE_CURRENT_LIST_DIR}/_NrosPortedLibrary.cmake")
_nros_ported_library(nros-diagnostic-updater nros-diagnostic-updater MSGS diagnostic_msgs)

if(TARGET diagnostic_updater::diagnostic_updater)
    set(diagnostic_updater_FOUND TRUE)
else()
    set(diagnostic_updater_FOUND FALSE)
endif()
