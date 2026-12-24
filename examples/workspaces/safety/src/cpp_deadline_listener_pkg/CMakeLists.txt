cmake_minimum_required(VERSION 3.22)
project(cpp_deadline_listener_pkg VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

# A listener on /chatter whose subscription states rclcpp's
# `SubscriptionOptions::event_callbacks.deadline_callback`, a member call: the
# executor keeps the contract's requested deadline and runs it once per silent
# period. The same source builds for a hosted and a freestanding image.
nano_ros_auto_add_library(cpp_deadline_listener_lib STATIC src/DeadlineListener.cpp)

nros_components_register_node(cpp_deadline_listener_lib
    PLUGIN cpp_deadline_listener_pkg::DeadlineListener
    EXECUTABLE cpp_deadline_listener
    SHAPE configure)

if(TARGET std_msgs__nano_ros_cpp)
    target_link_libraries(cpp_deadline_listener_lib
        PUBLIC std_msgs__nano_ros_cpp)
endif()
