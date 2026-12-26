cmake_minimum_required(VERSION 3.22)
project(weakly_hard_pkg VERSION 0.1.0 LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

# GitHub #7749 - wh: one 20 Hz timer publishing std_msgs/String on /step, the
# path whose 10 ms deadline the contract lets it miss once in four jobs.
nano_ros_auto_add_library(weakly_hard_lib STATIC src/WeaklyHard.c)

nros_components_register_node(weakly_hard_lib
    PLUGIN weakly_hard_pkg::WeaklyHard
    EXECUTABLE wh
    SHAPE configure
    TYPED)
