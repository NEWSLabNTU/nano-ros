cmake_minimum_required(VERSION 3.22)
project(env_notice_probe_c LANGUAGES C CXX)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

# phase-581 W14 -- a hand `main` that opens two sessions (RFC-0140 D9/D11:
# a notice is printed once per process however many sessions resolve it).
find_package(nano_ros REQUIRED)

nano_ros_add_executable(env_notice_probe_c src/main.c)
install(TARGETS env_notice_probe_c DESTINATION lib/${PROJECT_NAME})

ament_package()
