cmake_minimum_required(VERSION 3.22)
# A C component that logs one record at every severity. No `main()`: the
# image's generated entry owns the executor and spins it.
project(logging_smoke_c LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)

nano_ros_auto_add_library(logging_smoke_c_lib STATIC src/LoggingSmoke.c)

nros_components_register_node(logging_smoke_c_lib
    PLUGIN logging_smoke_c::LoggingSmoke
    EXECUTABLE logging_smoke
    SHAPE configure
    TYPED)
