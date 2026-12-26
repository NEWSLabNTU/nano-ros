cmake_minimum_required(VERSION 3.22)
project(broken_pkg VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# GitHub #7864 -- a find module that refuses, the way an SDK's FindEigen3 did
# for a user project: this component's probe fails, and the healthy one beside
# it must still be inventoried.
list(APPEND CMAKE_MODULE_PATH "${CMAKE_CURRENT_LIST_DIR}/cmake")
find_package(NrosProbeBroken REQUIRED)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_auto_add_library(broken_lib STATIC src/Node.cpp)

nros_components_register_node(broken_lib
    HEADER broken_pkg/Node.hpp
    PLUGIN broken_pkg::Node
    EXECUTABLE broken
    SHAPE rclcpp
    CALLBACK_GROUPS main)

if(TARGET std_msgs__nano_ros_cpp)
    target_link_libraries(broken_lib PUBLIC std_msgs__nano_ros_cpp)
endif()
