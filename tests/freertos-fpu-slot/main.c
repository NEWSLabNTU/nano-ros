/* GitHub #7867 -- nano-ros's FreeRTOS task creators on NXP's ARM_CR52_GIC
 * port must set TLS slot 0 (the lazy-FPU save area) before the new task can
 * run.
 *
 * The kernel and port below are a MODEL of the ordering that broke, not
 * FreeRTOS: `xTaskCreate[Static]` lays out the initial frame, and a task
 * created above its creator's priority runs at once (unless the scheduler is
 * suspended), blocks, and leaves its top of stack 0x30 bytes lower; the
 * port's `xTaskCreate[Static]Fpu` then sets slot 0 from the CURRENT top of
 * stack, as NXP's port.c does. Asserted: through NROS_FREERTOS_TASK_CREATE
 * and _STATIC, slot 0 is the initial top plus the FPU area for a task above,
 * below and before the scheduler; called directly (the negative control), a
 * task above its creator gets a slot inside its live stack. */
#include <stdio.h>
#include <stdlib.h>

#include "FreeRTOS.h"
#include "task.h"

TaskHandle_t xTaskCreateStaticFpu(TaskFunction_t, const char*, uint32_t, void*, UBaseType_t,
                                  StackType_t*, StaticTask_t*);
#include "nros_freertos_task_create.h"

#define FPU_AREA_BYTES ((68U + 18U) * 4U)
#define RUN_DEPTH_BYTES 0x30U
#define CREATOR_PRIO 3U

static int scheduler_running;
static int suspended;
static StaticTask_t* pending; /* a task that becomes ready while suspended */

BaseType_t xTaskGetSchedulerState(void) {
    return scheduler_running ? taskSCHEDULER_RUNNING : taskSCHEDULER_NOT_STARTED;
}
void vTaskSuspendAll(void) {
    suspended++;
}
static void run(StaticTask_t* t) {
    t->pxTopOfStack = (StackType_t*)((uint8_t*)t->pxTopOfStack - RUN_DEPTH_BYTES);
}
BaseType_t xTaskResumeAll(void) {
    if (--suspended == 0 && pending != NULL) {
        run(pending);
        pending = NULL;
    }
    return 0;
}

static StackType_t stacks[8][256];
static StaticTask_t tcbs[8];
static int next_task;

static StaticTask_t* model_create(UBaseType_t prio, StackType_t* stack, uint32_t depth,
                                  StaticTask_t* tcb) {
    tcb->slot0 = NULL;
    /* The port's initial frame: the FP area and the 18-word frame below it. */
    tcb->pxTopOfStack = (StackType_t*)((uint8_t*)(stack + depth) - FPU_AREA_BYTES);
    if (scheduler_running && prio > CREATOR_PRIO) {
        if (suspended) {
            pending = tcb;
        } else {
            run(tcb);
        }
    }
    return tcb;
}

BaseType_t xTaskCreateFpu(TaskFunction_t code, const char* name, configSTACK_DEPTH_TYPE depth,
                          void* arg, UBaseType_t prio, TaskHandle_t* created) {
    (void)code, (void)name, (void)arg;
    int i = next_task++;
    StaticTask_t* t = model_create(prio, stacks[i], depth, &tcbs[i]);
    t->slot0 = (uint8_t*)t->pxTopOfStack + FPU_AREA_BYTES; /* after the create */
    if (created != NULL) {
        *created = t;
    }
    return 1;
}

TaskHandle_t xTaskCreateStaticFpu(TaskFunction_t code, const char* name, uint32_t depth, void* arg,
                                  UBaseType_t prio, StackType_t* stack, StaticTask_t* tcb) {
    (void)code, (void)name, (void)arg;
    StaticTask_t* t = model_create(prio, stack, depth, tcb);
    t->slot0 = (uint8_t*)t->pxTopOfStack + FPU_AREA_BYTES;
    return t;
}

static void entry(void* arg) {
    (void)arg;
}

static int failures;

static void expect_slot(const char* what, StaticTask_t* t, StackType_t* stack, uint32_t depth,
                        int want_right) {
    void* right = (uint8_t*)(stack + depth);
    int is_right = t->slot0 == right;
    if (is_right != want_right) {
        printf("FAIL %s: slot 0 %p, the FPU area ends at %p\n", what, t->slot0, right);
        failures++;
    } else {
        printf("ok   %s\n", what);
    }
}

int main(void) {
    TaskHandle_t h;
    StackType_t sstack[256];
    StaticTask_t stcb;

    /* Before the scheduler: nothing preempts, with or without the wrapper. */
    NROS_FREERTOS_TASK_CREATE(entry, "early", 256, NULL, CREATOR_PRIO + 1, &h);
    expect_slot("before the scheduler, a task above its creator", h, stacks[0], 256, 1);

    scheduler_running = 1;
    NROS_FREERTOS_TASK_CREATE(entry, "above", 256, NULL, CREATOR_PRIO + 1, &h);
    expect_slot("a task created above its creator's priority", h, stacks[1], 256, 1);
    NROS_FREERTOS_TASK_CREATE(entry, "below", 256, NULL, CREATOR_PRIO - 1, &h);
    expect_slot("a task created below its creator's priority", h, stacks[2], 256, 1);
    h = NROS_FREERTOS_TASK_CREATE_STATIC(entry, "static", 256, NULL, CREATOR_PRIO + 1, sstack,
                                         &stcb);
    expect_slot("a static task created above its creator's priority", h, sstack, 256, 1);
    if (suspended != 0) {
        printf("FAIL the scheduler was left suspended (%d)\n", suspended);
        failures++;
    }

    /* Negative control: the port's creators called directly. */
    xTaskCreateFpu(entry, "raw", 256, NULL, CREATOR_PRIO + 1, &h);
    expect_slot("negative control: the port's xTaskCreateFpu unwrapped (slot inside the "
                "live stack)",
                h, stacks[3], 256, 0);

    if (failures != 0) {
        printf("freertos-fpu-slot: %d failure(s)\n", failures);
        return 1;
    }
    printf("freertos-fpu-slot: OK\n");
    return 0;
}
