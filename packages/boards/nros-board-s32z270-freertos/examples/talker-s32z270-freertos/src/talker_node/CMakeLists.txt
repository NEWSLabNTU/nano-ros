cmake_minimum_required(VERSION 3.22)
# §212.L.4 — class prefix must equal PROJECT_NAME.
project(talker_node VERSION 0.1.0 LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(nano_ros REQUIRED)
find_package(std_msgs REQUIRED)

# Typed component. No add_executable, no `main()`; the linked
# Entry pkg's typed runtime constructs this class + calls `configure(node)`
# on the real executor.
nano_ros_add_node(talker_node CLASS talker_node::Talker
    SOURCES src/Talker.cpp)

# The verb generated the package.xml `<depend>` closure as INTERFACE libs
# (`std_msgs__nano_ros_cpp` etc.) carrying the generated headers' include
# dirs + FFI-glue link. The typed component's messages need them.
target_link_libraries(talker_node_talker_node_component
    PUBLIC std_msgs__nano_ros_cpp)
