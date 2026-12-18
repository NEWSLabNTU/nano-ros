/*
 * lwIP's FreeRTOS sys_arch, as every FreeRTOS board builds it.
 *
 * This unit compiles lwIP's own `contrib/ports/freertos/sys_arch.c` (included
 * below, unmodified) with two names remapped first:
 *
 * - Thread-local storage. sys_arch.c keeps the per-thread netconn semaphore
 *   (LWIP_NETCONN_SEM_PER_THREAD, which the family turns on) in TLS slot 0,
 *   hard-coded. NXP's GCC/ARM_CR52_GIC port keeps each task's FPU-context
 *   pointer in slot 0 as well, so on that port the two overwrote each other:
 *   the lazy FPU switch saved registers into lwIP's semaphore memory, and lwIP
 *   waited on an FPU save area as a semaphore (measured on an S32Z280-400EVB).
 *   lwIP's slots start at nrosconfigLWIP_TLS_BASE instead (1 by default, from
 *   the family configuration), clear of anything the port owns.
 *
 * - Task creation. sys_thread_new (tcpip_thread, and any driver thread made
 *   through it) calls xTaskCreate; on a port that needs FPU-aware creation
 *   (nrosconfigTASK_CREATE_FPU) a task made the plain way has no FPU context,
 *   and the port's FPU trap aborts the first time it touches VFP/NEON. It
 *   calls NROS_FREERTOS_TASK_CREATE instead, as nano-ros's own tasks do.
 *
 * The configuration is checked here, where lwIP is built: a slot count that
 * cannot hold lwIP's slot, or a base that lands on the port's slot, refuses to
 * compile.
 *
 * GitHub #7104.
 */

#include "lwip/opt.h"

#include "FreeRTOS.h"
#include "task.h"

#include "nros_freertos_task_create.h"

#ifndef nrosconfigLWIP_TLS_BASE
#define nrosconfigLWIP_TLS_BASE 1
#endif

#if LWIP_NETCONN_SEM_PER_THREAD
/* sys_arch.c uses one slot (its index 0), so lwIP needs slot BASE. */
#if configNUM_THREAD_LOCAL_STORAGE_POINTERS <= nrosconfigLWIP_TLS_BASE
#error "lwIP's per-thread netconn semaphore needs TLS slot nrosconfigLWIP_TLS_BASE: raise configNUM_THREAD_LOCAL_STORAGE_POINTERS above it"
#endif
#if defined(nrosconfigTASK_CREATE_FPU) && (nrosconfigTASK_CREATE_FPU == 1) && \
    (nrosconfigLWIP_TLS_BASE == 0)
#error "TLS slot 0 is the FPU-context pointer on this port (nrosconfigTASK_CREATE_FPU): lwIP's slots must start above it"
#endif
#endif /* LWIP_NETCONN_SEM_PER_THREAD */

/* After task.h, so the prototypes are not rewritten; sys_arch.c's own
 * includes of FreeRTOS.h and task.h are then no-ops. */
#define pvTaskGetThreadLocalStoragePointer(task, index) \
    pvTaskGetThreadLocalStoragePointer((task), (index) + nrosconfigLWIP_TLS_BASE)
#define vTaskSetThreadLocalStoragePointer(task, index, value) \
    vTaskSetThreadLocalStoragePointer((task), (index) + nrosconfigLWIP_TLS_BASE, (value))
#define xTaskCreate NROS_FREERTOS_TASK_CREATE

#include "sys_arch.c"
