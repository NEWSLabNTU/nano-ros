cmake_minimum_required(VERSION 3.22)
project(dl_cam_pkg VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)

nano_ros_auto_add_library(dl_cam_lib STATIC src/Camera.cpp)
# The vendor library exists only in the device's sysroot. No
# if(CMAKE_CROSSCOMPILING) guard: the host metadata probe stands a stub in.
nano_ros_device_link_libraries(dl_cam_lib vendor)
nros_components_register_node(dl_cam_lib
    HEADER dl_cam_pkg/Camera.hpp
    PLUGIN dl_cam_pkg::Camera
    EXECUTABLE dl_cam
    SHAPE rclcpp)
