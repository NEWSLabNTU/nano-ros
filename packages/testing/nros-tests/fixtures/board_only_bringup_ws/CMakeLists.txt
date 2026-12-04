# GitHub #5419 -- the configure-VERDICT fixture behind
# `cmake_platform_matrix::*board_only*` (rows `cmake_workspace_board_only_bringup_configures`
# and `cmake_workspace_host_image_rows_refused`).
#
# A hand-written workspace root (`nano_ros_workspace(SYSTEM ...)`, no
# -DNROS_IMAGE) whose bringup states per-image knob rows. When every image is on
# a cross board (`board_only/`), this native configure is a host build of the
# components: it must succeed and say why the rows do not apply. Add one host
# image (`with_host/`) and the rows could belong to the image being built, so
# the configure is refused and names it. The build stage configures this
# (`builder = "cmake-configure-verdict"`, one `cases/<id>.cmake` per row) and
# records the verdict; the test asserts it.
cmake_minimum_required(VERSION 3.22)
project(board_only_bringup_ws LANGUAGES C CXX)

include("${CMAKE_CURRENT_SOURCE_DIR}/cases/${NROS_VERDICT_CASE}.cmake")

set(nano_ros_ROOT "@NROS_REPO_DIR@")
find_package(nano_ros REQUIRED COMPONENTS workspace)
nano_ros_workspace(
    WORKSPACE_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/${_case_ws}"
    BACKEND zenoh
    PLATFORM "posix"
    SYSTEM island_bringup
    NO_PLAN
    SUBDIRS
)
