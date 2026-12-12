# #6484 -- a thread that overflows its stack is a fatal error that names it.
# Built for two boards (examples/fixtures.toml): mps2/an385 (Cortex-M3 MPU:
# the hardware guard) and qemu_cortex_a53/smp (no hardware guard on Cortex-A
# here: the stack sentinel). Consumed by tests/stack_overflow_guard.rs.
cmake_minimum_required(VERSION 3.20.0)

find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})
project(stack_overflow_zephyr)

target_sources(app PRIVATE src/main.c)
