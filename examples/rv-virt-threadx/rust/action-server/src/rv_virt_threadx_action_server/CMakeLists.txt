cmake_minimum_required(VERSION 3.22)
project(riscv64_threadx_rust_action_server VERSION 0.1.0 LANGUAGES C CXX ASM)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

# Phase 175.B — ThreadX Rust CycloneDDS uses the same C startup path as
# the C/C++ examples. CMake owns Cyclone's C++ backend + generated
# descriptors; the Rust crate is imported as a staticlib exposing
# app_main().
# phase-531 W7 — a package of a one-package workspace, built as its image's
# OWNED entry (RFC-0071 D19): the workspace's generated CMake root has
# already added nano-ros, chosen the platform and the RMW (`NROS_RMW`, from
# the image), so this file only finds the package and imports its crate.
find_package(nano_ros REQUIRED)
# phase-369 W2 — cyclone-only setup, guarded so the same CMakeLists serves both
# RMWs. The typesupport module below hard-requires `CycloneDDS::ddsc`, so an
# unguarded include fails the zenoh configure outright.
if(NROS_RMW STREQUAL "cyclonedds")
    set(NROS_RMW_CYCLONEDDS_MSG_TO_IDL
        "${NROS_REPO_DIR}/scripts/cyclonedds/msg_to_cyclone_idl.py"
        CACHE FILEPATH "nano-ros Cyclone DDS .msg/.srv to IDL converter" FORCE)
endif()
if(NROS_RMW STREQUAL "cyclonedds")
    include("${NROS_REPO_DIR}/packages/rmw/cyclonedds/nros-rmw-cyclonedds/cmake/NrosRmwCycloneddsTypeSupport.cmake")
endif()

# Action role — resolve example_interfaces (Fibonacci.action) + its action_msgs /
# unique_identifier_msgs / builtin_interfaces closure from package.xml, matching
# the c/action-server cyclone setup (nros_find_interfaces reads <depend>).
nros_find_interfaces(LANGUAGE C SKIP_INSTALL)
# Phase 212.M.10 — `nros.toml` retired; the Config literal lives in
# `src/lib.rs::start_from_reset()`. The Cyclone path here doesn't
# reference `NROS_APP_CONFIG`, so the generated app_config.h was dead
# weight + dropped along with the source-of-truth toml.

# Issue #205 step 3 — the corrosion import, generated link-anchor TU,
# executable, and platform/RMW link calls collapse into the board-overlay
# seam (cmake/board/nano-ros-board-rv-virt-threadx.cmake). The Rust crate's
# `app_main!(register)` (board macro) provides `app_main`.
nros_threadx_rv64_rust_app(riscv64_threadx_rust_action_server
    CRATE rv-virt-threadx-action-server
    LINK  example_interfaces__nano_ros_c)
