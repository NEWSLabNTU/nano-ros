/* See FreeRTOS.h beside this file. */
#ifndef FPU_SLOT_STUB_TASK_H
#define FPU_SLOT_STUB_TASK_H
#include "FreeRTOS.h"
typedef struct model_tcb {
    StackType_t* pxTopOfStack;
    void* slot0;
} StaticTask_t;
typedef StaticTask_t* TaskHandle_t;
#define taskSCHEDULER_NOT_STARTED 1
#define taskSCHEDULER_RUNNING 2
BaseType_t xTaskGetSchedulerState(void);
void vTaskSuspendAll(void);
BaseType_t xTaskResumeAll(void);
BaseType_t xTaskCreateFpu(TaskFunction_t code, const char* name, configSTACK_DEPTH_TYPE depth,
                          void* arg, UBaseType_t prio, TaskHandle_t* created);
#endif
