# Find module for osqp_vendor -- GitHub #7472.
#
# On ROS 2 Humble, `osqp_vendor` is the package a `package.xml` names
# (`<depend>osqp_vendor</depend>`, so `ament_auto_find_build_dependencies()`
# finds it); it builds OSQP and exports it. Here it is a thin front for
# Findosqp.cmake, which builds OSQP from the store: `osqp_vendor_FOUND`,
# `osqp_vendor_LIBRARIES` / `osqp_vendor_TARGETS` naming `osqp::osqp`, and an
# `osqp_vendor::osqp_vendor` target, which is what
# `ament_target_dependencies(<t> osqp_vendor)` links.
if(osqp_vendor_FIND_REQUIRED)
    find_package(osqp MODULE REQUIRED)
else()
    find_package(osqp MODULE QUIET)
endif()
if(NOT osqp_FOUND)
    set(osqp_vendor_FOUND FALSE)
    return()
endif()
if(NOT TARGET osqp_vendor::osqp_vendor)
    add_library(osqp_vendor::osqp_vendor INTERFACE IMPORTED GLOBAL)
    set_target_properties(osqp_vendor::osqp_vendor PROPERTIES INTERFACE_LINK_LIBRARIES osqp::osqp)
endif()
set(osqp_vendor_VERSION "0.2.0")
set(osqp_vendor_LIBRARIES osqp::osqp)
set(osqp_vendor_TARGETS osqp::osqp)
get_target_property(osqp_vendor_INCLUDE_DIRS osqp::osqp INTERFACE_INCLUDE_DIRECTORIES)
set(osqp_vendor_FOUND TRUE)
