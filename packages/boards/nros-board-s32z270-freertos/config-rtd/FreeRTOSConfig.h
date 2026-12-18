/* FreeRTOS kernel configuration -- s32z270-freertos-rtd (issue 2632).
 *
 * The NXP RTD variant of the S32Z270 RTU board: the same board facts as
 * `../config/FreeRTOSConfig.h`, run on NXP's GCC/ARM_CR52_GIC port from a
 * provisioned FreeRTOS_S32ZE kernel instead of the in-tree GCC/ARM_CRx_No_GIC.
 *
 * That port owns the GIC and the tick, so the CRx_No_GIC tick seam and EOI
 * placeholder below are inert there. What it changes for nano-ros: its FP
 * context is per task and is set up only by `xTaskCreateFpu` /
 * `xTaskCreateStaticFpu`, so nano-ros's own task creation must use them
 * (nros-board-freertos/c/nros_freertos_task_create.h). */
#define nrosconfigTASK_CREATE_FPU 1

#include "../config/FreeRTOSConfig.h"

/* ---- Every task gets an FPU context, the kernel's own included ----
 *
 * The port reserves a task's FP save area only while its `task_use_fpu` flag
 * is set at stack initialisation, and finds the area through TLS slot 0. Its
 * `xTaskCreateFpu` does both, but the kernel creates the idle and timer tasks
 * with plain `xTaskCreateStatic`, and lwIP or a board may call `xTaskCreate`
 * directly. Such a task has no save area, and the port's undefined-instruction
 * handler aborts the first time it touches VFP/NEON: a timer callback doing
 * floating point would kill the image.
 *
 * So every creation goes through these kernel trace hooks:
 * - `traceENTER_xTaskCreate*` suspends the scheduler (no other creation can
 *   take the flag between here and stack initialisation) and sets the flag;
 * - `traceTASK_CREATE` points slot 0 at the save area, exactly as the port's
 *   `xTaskCreateFpu` does (the save area ends where the port's 18-word initial
 *   frame and 68-word FP area began, `portSIZE_OF_TASK_STACK_USE_FPU` above
 *   the new top of stack);
 * - `traceRETURN_xTaskCreate*` resumes the scheduler.
 * A task the port's own `xTaskCreateFpu` makes passes through the same hooks
 * and ends with the same slot value.
 * GitHub #7104. */
#define NROS_CR52_GIC_FPU_FRAME_BYTES ((68U + 18U) * 4U)

#define traceENTER_xTaskCreate(pxTaskCode, pcName, uxStackDepth, pvParameters, uxPriority, \
                               pxCreatedTask)                                               \
    do {                                                                                    \
        extern UBaseType_t task_use_fpu;                                                    \
        vTaskSuspendAll();                                                                  \
        task_use_fpu = 1;                                                                   \
    } while (0)
#define traceRETURN_xTaskCreate(xReturn) ((void)xTaskResumeAll())

#define traceENTER_xTaskCreateStatic(pxTaskCode, pcName, uxStackDepth, pvParameters,  \
                                     uxPriority, puxStackBuffer, pxTaskBuffer)       \
    do {                                                                             \
        extern UBaseType_t task_use_fpu;                                             \
        vTaskSuspendAll();                                                           \
        task_use_fpu = 1;                                                            \
    } while (0)
#define traceRETURN_xTaskCreateStatic(xReturn) ((void)xTaskResumeAll())

#define traceTASK_CREATE(pxNewTCB)                                              \
    ((pxNewTCB)->pvThreadLocalStoragePointers[0] =                             \
         (void *)((uint8_t *)(pxNewTCB)->pxTopOfStack + NROS_CR52_GIC_FPU_FRAME_BYTES))
