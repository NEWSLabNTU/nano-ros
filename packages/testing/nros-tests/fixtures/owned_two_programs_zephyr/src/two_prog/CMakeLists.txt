# #6000 (RFC-0071 D20, Zephyr half) -- ONE owned entry package that builds TWO
# programs for a Zephyr image. A west build is one image with one `main`, so
# `nros build` builds it with sysbuild, one image per program: the default
# image (this dir) builds `prog_small`, a second image of the same source
# builds `prog_large`. tests/west_hand_written_entry.rs checks that every nano-ros
# setting reaches BOTH images.
#
# An owned entry on a Zephyr image is a Zephyr application (#6351):
# `find_package(Zephyr)` before `project()`, and a `prj.conf` here.
cmake_minimum_required(VERSION 3.20.0)
find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(two_prog LANGUAGES C CXX)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_add_executable(prog_small src/small.c)
nano_ros_add_executable(prog_large src/large.c)
