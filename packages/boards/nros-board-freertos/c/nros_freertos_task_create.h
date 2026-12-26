/*
 * The task creators nano-ros's FreeRTOS glue calls -- issue 2632.
 *
 * NXP's GCC/ARM_CR52_GIC port (the S32Z270 RTD distribution) disables
 * FPEXC.EN per task and re-enables it lazily in its undefined-instruction
 * handler, which finds the task's FP save area through TLS slot 0. Only the
 * port's `xTaskCreateFpu` / `xTaskCreateStaticFpu` set that slot up, so a task
 * that may touch floating point (every DDS and executor task) must be created
 * with them. The upstream ports have no such variants.
 *
 * A board whose port needs them says so in its FreeRTOSConfig.h with
 * `#define nrosconfigTASK_CREATE_FPU 1` (the `s32z270-freertos-rtd` board's
 * `config-rtd/FreeRTOSConfig.h`); every other board gets the plain creators.
 * On that port the creators are wrapped so a new task cannot run before its
 * slot is set (GitHub #7867, below). Include after "task.h"; the board's
 * FreeRTOSConfig.h must set INCLUDE_xTaskGetSchedulerState.
 */
#ifndef NROS_FREERTOS_TASK_CREATE_H
#define NROS_FREERTOS_TASK_CREATE_H

#if defined(nrosconfigTASK_CREATE_FPU) && (nrosconfigTASK_CREATE_FPU == 1)
/* Defined in the NXP port's port.c; its portmacro.h declares only the dynamic
 * one. Signature as the port defines it (proven by ASI's pthread shim). */
extern TaskHandle_t xTaskCreateStaticFpu(TaskFunction_t pxTaskCode, const char* pcName,
                                         uint32_t ulStackDepth, void* pvParameters,
                                         UBaseType_t uxPriority, StackType_t* puxStackBuffer,
                                         StaticTask_t* pxTaskBuffer);
/* GitHub #7867 -- the port's two creators are NOT atomic: they call
 * `xTaskCreate[Static]` and only then set TLS slot 0 from the new task's
 * CURRENT `pxTopOfStack`. A task created above its creator's priority runs
 * inside that call, blocks, and has a lower top of stack by the time the slot
 * is set, so the slot points into its live stack and each lazy FP save (272
 * bytes) overwrites its frames. With the scheduler suspended across the whole
 * call the new task cannot run until the slot is set; the suspension nests
 * with the one the board's trace hooks take, and is skipped before the
 * scheduler starts, when no task can preempt. */
static inline BaseType_t nros_freertos_task_create_fpu(TaskFunction_t code, const char* name,
                                                       const configSTACK_DEPTH_TYPE depth,
                                                       void* arg, UBaseType_t prio,
                                                       TaskHandle_t* created) {
    const int running = xTaskGetSchedulerState() != taskSCHEDULER_NOT_STARTED;
    if (running) {
        vTaskSuspendAll();
    }
    BaseType_t ret = xTaskCreateFpu(code, name, depth, arg, prio, created);
    if (running) {
        (void)xTaskResumeAll();
    }
    return ret;
}

static inline TaskHandle_t nros_freertos_task_create_static_fpu(TaskFunction_t code,
                                                                const char* name, uint32_t depth,
                                                                void* arg, UBaseType_t prio,
                                                                StackType_t* stack,
                                                                StaticTask_t* tcb) {
    const int running = xTaskGetSchedulerState() != taskSCHEDULER_NOT_STARTED;
    if (running) {
        vTaskSuspendAll();
    }
    TaskHandle_t h = xTaskCreateStaticFpu(code, name, depth, arg, prio, stack, tcb);
    if (running) {
        (void)xTaskResumeAll();
    }
    return h;
}

#define NROS_FREERTOS_TASK_CREATE nros_freertos_task_create_fpu
#define NROS_FREERTOS_TASK_CREATE_STATIC nros_freertos_task_create_static_fpu
#else
#define NROS_FREERTOS_TASK_CREATE xTaskCreate
#define NROS_FREERTOS_TASK_CREATE_STATIC xTaskCreateStatic
#endif

#endif /* NROS_FREERTOS_TASK_CREATE_H */
