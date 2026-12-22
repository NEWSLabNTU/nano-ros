cmake_minimum_required(VERSION 3.22)
project(subscription_burst_c LANGUAGES C CXX)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_add_executable(subscription_burst_c src/main.c)
ament_target_dependencies(subscription_burst_c std_msgs)

install(TARGETS subscription_burst_c DESTINATION lib/${PROJECT_NAME})
ament_package()
