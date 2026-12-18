# Find module for rcutils — phase-488; part of nano-ros's CMake package.
#
# nano-ros does not ship rcutils as a library. The part a ported package calls
# — logging by logger name and the default allocator, `<rcutils/logging.h>` and
# `<rcutils/allocator.h>` (GitHub #7080) — is header-only in the nano-ros C API's
# include directory, which every nano-ros C and C++ target already has, so
# there is no target to link. Any other `<rcutils/...>` header fails on its
# include, naming it. Without this module `find_package(rcutils)` fell through
# to the installed ROS package in CONFIG mode, whose extras need ament
# internals ("Unknown CMake command normalize_path"), before any source was
# compiled.
set(rcutils_FOUND TRUE)
