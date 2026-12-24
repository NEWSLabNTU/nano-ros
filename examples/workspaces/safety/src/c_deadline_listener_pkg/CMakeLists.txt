cmake_minimum_required(VERSION 3.22)
project(c_deadline_listener_pkg VERSION 0.1.0 LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

# A listener on /chatter whose contract states a requested deadline: the
# executor keeps it and runs the handler registered with
# rclc_executor_add_subscription_deadline once per silent period.
nano_ros_auto_add_library(c_deadline_listener_lib STATIC src/DeadlineListener.c)

nros_components_register_node(c_deadline_listener_lib
    PLUGIN c_deadline_listener_pkg::DeadlineListener
    EXECUTABLE c_deadline_listener
    SHAPE configure
    TYPED)
