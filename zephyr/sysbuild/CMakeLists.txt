# The nano-ros module's sysbuild hook (`build: sysbuild-cmake` in
# zephyr/module.yml). Zephyr runs it in every sysbuild build that includes the
# module; it adds images only when `nros build` names several programs
# (`NROS_ZEPHYR_PROGRAMS`) and is a strict no-op otherwise. The rules live in
# cmake/NanoRosZephyrPrograms.cmake.
include("${CMAKE_CURRENT_LIST_DIR}/../../cmake/NanoRosZephyrPrograms.cmake")
nros_sysbuild_add_programs("${DEFAULT_IMAGE}")
