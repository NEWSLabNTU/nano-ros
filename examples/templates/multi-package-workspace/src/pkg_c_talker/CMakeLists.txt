cmake_minimum_required(VERSION 3.22)
# C CXX: the node logic is a C typed component (src/Talker.c), but the generated
# native typed-entry carrier is C++ (drives NativeBoard::run_components).
project(pkg_c_talker LANGUAGES C CXX)

# The C talker as a typed component: the node is
# `RCLC_C_COMPONENT(talker_t, talker_configure)` (src/Talker.c, a raw /chatter
# publisher + 1 Hz timer). The library owns the sources and the register owns
# the identity; the board and the image are the bringup's
# (`../pkg_c_talker_bringup`), and `nros build` generates the entry.
find_package(nano_ros REQUIRED)

nano_ros_auto_add_library(pkg_c_talker_lib STATIC src/Talker.c)

nros_components_register_node(pkg_c_talker_lib
    PLUGIN pkg_c_talker::Talker
    EXECUTABLE pkg_c_talker
    SHAPE configure
    TYPED)
