/*
 * The kernel's view of its static object sizes (issue 3034).
 *
 * Compiled INTO the kernel library, with the kernel's own flags, on every road
 * that builds the kernel: `nros-board-freertos` and `nros-board-freertos-posix`
 * (cargo) and `nros_freertos_kernel_layout()` (cmake). Every other FreeRTOS TU
 * references the symbol for the sizes IT sees; see nros_freertos_layout.h.
 */
#define NROS_FREERTOS_LAYOUT_KERNEL_TU 1
#include "nros_freertos_layout.h"

NROS_FREERTOS_LAYOUT_DEFINE()
