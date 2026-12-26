cmake_minimum_required(VERSION 3.20)
project(nros-platform-chibios
    VERSION 0.1.0
    DESCRIPTION "Native C implementation of the nros canonical platform ABI for ChibiOS/RT"
    LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

# The canonical platform ABI headers (`nros/platform.h`, `platform_timer.h`),
# in-tree under nros-platform-api. A downstream superbuild may point elsewhere
# with -DNROS_PLATFORM_CFFI_INCLUDE (the name every C port uses).
get_filename_component(_nros_platform_api_include
    "${CMAKE_CURRENT_LIST_DIR}/../nros-platform-api/include" ABSOLUTE)
set(NROS_PLATFORM_CFFI_INCLUDE "${_nros_platform_api_include}"
    CACHE PATH "Path to the nros platform C ABI headers (contains nros/platform.h)")
if(NOT EXISTS "${NROS_PLATFORM_CFFI_INCLUDE}/nros/platform.h")
    message(FATAL_ERROR
        "Cannot find <nros/platform.h> under NROS_PLATFORM_CFFI_INCLUDE="
        "'${NROS_PLATFORM_CFFI_INCLUDE}'. Pass -DNROS_PLATFORM_CFFI_INCLUDE=<path to "
        "packages/platform/nros-platform-api/include>.")
endif()

# The kernel comes from the parent build as a CMake target carrying the RT
# include directories, the port's (ARMv7-M, ...), the board's chconf.h and the
# CPU flags. The port compiles against exactly the kernel configuration the
# image links, and refuses at compile time one that lacks what it needs (see
# the `#error`s at the top of src/platform.c).
set(CHIBIOS_KERNEL_TARGET chibios CACHE STRING
    "Name of the CMake target that provides the ChibiOS/RT headers and chconf.h")

add_library(nros_platform_chibios STATIC src/platform.c src/timer.c)
target_include_directories(nros_platform_chibios PUBLIC ${NROS_PLATFORM_CFFI_INCLUDE})
target_compile_options(nros_platform_chibios PRIVATE -Wall -Wextra -Wpedantic -Werror)

if(TARGET ${CHIBIOS_KERNEL_TARGET})
    target_link_libraries(nros_platform_chibios PUBLIC ${CHIBIOS_KERNEL_TARGET})
else()
    message(FATAL_ERROR
        "CHIBIOS_KERNEL_TARGET '${CHIBIOS_KERNEL_TARGET}' is not a target. Declare it in "
        "the parent build (the ChibiOS/RT include directories plus chconf.h), or pass "
        "-DCHIBIOS_KERNEL_TARGET=<name>.")
endif()
