/* FreeRTOS kernel configuration — NXP S32Z270 RTU (Cortex-R52).
 * phase-372 W2: the board supplies its facts; the rest is shared.
 * Seeded from the ASI consumer's hardware-proven RTU0 configuration.
 *
 * NOTE the port split: the in-tree GCC/ARM_CRx_No_GIC port (the
 * link-complete default) needs the tick macros below; the NXP
 * GCC/ARM_CR52_GIC port a hardware consumer provisions brings its own
 * tick + GIC handling and typically its own FreeRTOSConfig additions —
 * override via FREERTOS_CONFIG_DIR in that case. */
#define NROS_BOARD_CPU_CLOCK_HZ 800000000 /* RTU0 R52 lock-step, 800 MHz */
#define NROS_BOARD_PRIO_BITS    5         /* GIC priority bits (unused by CRx_No_GIC) */

/* Every task gets an FPU context (issue 0997) — the same Cortex-R52, the same
 * -mfloat-abi=hard -mfpu=neon-fp-armv8 objects and the same ARM_CRx default
 * as the mps3-an536 sibling, where the default (1: a task has no FPU context
 * until it calls vPortTaskUsesFPU(), which nothing here does) let tasks
 * clobber each other's d-registers and was measured silencing a CycloneDDS
 * participant ~100 ms after discovery. The reasoning is in that board's
 * FreeRTOSConfig.h; configFPU_D32 is a compile definition for the same reason
 * (cmake/board/nano-ros-board-s32z270-freertos.cmake). */
#define configUSE_TASK_FPU_SUPPORT 2

/* Heap for a DDS (Cyclone / XRCE) image: 1 MiB, not the family's 640 KiB.
 *
 * MEASURED on this board's emulated twin (mps3-an536-freertos: the same
 * Cortex-R52, kernel port and C++ entry), with the Autoware Safety Island
 * controller (MPC + PID, Cyclone DDS) in a closed loop with Autoware's
 * planning simulator over a tap, so remote participants and their proxy
 * state were present, 2026-12-17:
 *
 *     nros: heap peak 688872 of 33554432 bytes
 *
 * That is 33,512 bytes past the family default, which was measured with no
 * remote participant on the LAN (nros_freertos_family_config.h). 1024 KiB is
 * 1.52x the measured peak, the family default's own margin (1.54x). It fits:
 * a Cyclone controller image links at about 1.2 MB of this board's 3.5 MiB RAM
 * with the 640 KiB heap, so the extra 384 KiB leaves room for the lwIP pools
 * below. An image that states `memory.heap_bytes` still wins (the define is
 * then on the command line); a zenoh image keeps its own default. */
/* GitHub #7029. */
#if !defined(NROS_FREERTOS_HEAP_KB) && defined(NROS_FREERTOS_HEAP_DEFAULT_DDS) &&                \
    NROS_FREERTOS_HEAP_DEFAULT_DDS
#define NROS_FREERTOS_HEAP_KB 1024
#endif

#include "nros_freertos_family_config.h"

/* GCC/ARM_CRx_No_GIC tick seam — board hooks, weak-stubbed in
 * c/board_s32z270.c, strong-overridden by the consumer. */
#ifndef configSETUP_TICK_INTERRUPT
void nros_board_setup_tick_interrupt(void);
void nros_board_clear_tick_interrupt(void);
#define configSETUP_TICK_INTERRUPT() nros_board_setup_tick_interrupt()
#define configCLEAR_TICK_INTERRUPT() nros_board_clear_tick_interrupt()
#endif

/* GCC/ARM_CRx_No_GIC end-of-interrupt register: the port writes the
 * acknowledged interrupt ID here on exit. S32Z270 GICv3 uses the system
 * register interface (ICC_EOIR1) rather than a memory-mapped GICC, so no
 * MMIO EOI address exists; point the port at the GICD base as a
 * link-complete placeholder. A hardware consumer runs the NXP
 * GCC/ARM_CR52_GIC port (its own EOI handling) — this value is never
 * reached there. GICD base 0x4780_0000 per the public S32Z2 map. */
#ifndef configEOI_ADDRESS
#define configEOI_ADDRESS 0x47800000UL
#endif
