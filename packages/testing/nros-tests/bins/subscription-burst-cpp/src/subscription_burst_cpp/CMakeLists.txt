cmake_minimum_required(VERSION 3.22)
project(subscription_burst_cpp LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_add_executable(subscription_burst_cpp src/main.cpp)
ament_target_dependencies(subscription_burst_cpp std_msgs)

install(TARGETS subscription_burst_cpp DESTINATION lib/${PROJECT_NAME})
ament_package()
