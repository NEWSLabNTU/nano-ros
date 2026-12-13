# The timing suite, Zephyr on Cortex-M (#6328, RFC-0151 D9). A kernel-only
# image: it measures the kernel's overheads, so it links no nano-ros runtime.
cmake_minimum_required(VERSION 3.20.0)

find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(timing_suite_zephyr)

set(TIMING_ITERATIONS 1000 CACHE STRING "samples per term")
# An interrupt line no driver on the board uses: the suite pends it to time
# entry and exit. A line already connected fails the build (two registrations
# of one line), never silently. Default: the board's last line.
set(TIMING_IRQ "" CACHE STRING "an unused interrupt line (default: CONFIG_NUM_IRQS - 1)")
if(TIMING_IRQ STREQUAL "")
    math(EXPR TIMING_IRQ "${CONFIG_NUM_IRQS} - 1")
endif()

target_sources(app PRIVATE src/main.c)
target_compile_definitions(app PRIVATE
    TIMING_ITERATIONS=${TIMING_ITERATIONS}
    TIMING_IRQ=${TIMING_IRQ})
