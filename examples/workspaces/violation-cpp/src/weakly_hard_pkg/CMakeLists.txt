cmake_minimum_required(VERSION 3.22)
project(weakly_hard_pkg VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

# GitHub #7749 - wh: one 20 Hz wall timer publishing std_msgs/Int32 on /step,
# the path whose 10 ms deadline the contract lets it miss once in four jobs.
nano_ros_auto_add_library(weakly_hard_lib STATIC src/WeaklyHard.cpp)

nros_components_register_node(weakly_hard_lib
    HEADER weakly_hard_pkg/WeaklyHard.hpp
    PLUGIN weakly_hard_pkg::WeaklyHard
    EXECUTABLE wh
    SHAPE rclcpp
    CALLBACK_GROUPS main)

if(TARGET std_msgs__nano_ros_cpp)
    target_link_libraries(weakly_hard_lib
        PUBLIC std_msgs__nano_ros_cpp)
endif()
