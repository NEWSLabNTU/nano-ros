cmake_minimum_required(VERSION 3.22)
project(publisher_graph_gid_probe_cpp LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# Built the way a real C++ consumer builds, against the zenoh backend, so the
# two publisher accessors it calls answer from a real graph and a real backend
# gid rather than the stub RMW the compile probes link.
find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

nano_ros_add_executable(publisher_graph_gid_probe_cpp src/main.cpp)
ament_target_dependencies(publisher_graph_gid_probe_cpp std_msgs)

install(TARGETS publisher_graph_gid_probe_cpp DESTINATION lib/${PROJECT_NAME})
ament_package()
