/* A model of the kernel surface nros_freertos_task_create.h touches, for
 * tests/freertos-fpu-slot (GitHub #7867). Not FreeRTOS. */
#ifndef FPU_SLOT_STUB_FREERTOS_H
#define FPU_SLOT_STUB_FREERTOS_H
#include <stdint.h>
typedef long BaseType_t;
typedef unsigned long UBaseType_t;
typedef uint32_t StackType_t;
typedef void (*TaskFunction_t)(void*);
#define configSTACK_DEPTH_TYPE uint32_t
#define nrosconfigTASK_CREATE_FPU 1
#endif
