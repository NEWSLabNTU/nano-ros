# The FreeRTOS malloc lock probe (GitHub 6730).
#
# One image runs the test and its negative control. `--wrap` puts the probe
# (src/malloc_probe.cpp) between newlib and two symbols:
#
#   _sbrk                   newlib calls it inside malloc, with the lock held:
#                           the fixed point at which the probe wakes a
#                           higher-priority task;
#   __malloc_lock/_unlock   passed through to the lock the image links, until
#                           the control phase, which skips them.
#
# The lock under test is untouched. If the image lost it, the pass-through
# would reach libc's do-nothing pair, and the first phase would fail.
cmake_minimum_required(VERSION 3.22)
project(malloc_lock LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)

nano_ros_add_executable(malloc_lock src/malloc_probe.cpp ROS2_MAIN)
target_link_options(malloc_lock PRIVATE
    "-Wl,--wrap=_sbrk"
    "-Wl,--wrap=__malloc_lock"
    "-Wl,--wrap=__malloc_unlock")

install(TARGETS malloc_lock DESTINATION lib/${PROJECT_NAME})
ament_package()
