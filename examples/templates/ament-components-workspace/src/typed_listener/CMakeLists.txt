# A typed nano-ros component beside the stock-registered ones. Its build seeds
# configure from the workspace's metadata scan, so every other component must
# be found there too.
cmake_minimum_required(VERSION 3.22)
project(typed_listener VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_add_node(listener
  CLASS typed_listener::Listener
  HEADER typed_listener/listener.hpp
  SOURCES src/listener.cpp)
target_include_directories(typed_listener_listener_component PUBLIC include)
target_link_libraries(typed_listener_listener_component PUBLIC std_msgs__nano_ros_cpp)
