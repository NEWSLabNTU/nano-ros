# The FreeRTOS TLSF heap probe (GitHub 7706).
#
# One program, src/heap_probe.cpp, drives the platform allocation funnel
# (`nros_platform_alloc` / `_realloc` / `_dealloc`) on mps2-an385 and prints
# what it saw. `tests/freertos_heap_tlsf.rs` holds the expectations.
cmake_minimum_required(VERSION 3.22)
project(heap_tlsf LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)

nano_ros_add_executable(heap_tlsf src/heap_probe.cpp ROS2_MAIN)

install(TARGETS heap_tlsf DESTINATION lib/${PROJECT_NAME})
ament_package()
