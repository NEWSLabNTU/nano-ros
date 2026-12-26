cmake_minimum_required(VERSION 3.22)
project(healthy_pkg VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_auto_add_library(healthy_lib STATIC src/Node.cpp)

nros_components_register_node(healthy_lib
    HEADER healthy_pkg/Node.hpp
    PLUGIN healthy_pkg::Node
    EXECUTABLE healthy
    SHAPE rclcpp
    CALLBACK_GROUPS main)

if(TARGET std_msgs__nano_ros_cpp)
    target_link_libraries(healthy_lib PUBLIC std_msgs__nano_ros_cpp)
endif()
