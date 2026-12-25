/*
 * nros-platform-freertos: the FreeRTOS heap API over an rlsf (TLSF) arena.
 *
 * GitHub #7706. This file takes the place of the kernel's
 * `portable/MemMang/heap_4.c` wherever nano-ros builds the kernel. heap_4 is
 * first-fit over an address-ordered free list: an allocation costs O(free
 * blocks), and it runs with the scheduler suspended for that long, so the
 * blocking a higher-priority task sees depends on how fragmented the heap is.
 * The arena behind this file is rlsf (`nros-platform`'s `freertos_heap.rs`,
 * the same TLSF Zephyr and the bare-metal ports use): allocate and free are
 * O(1), so the suspended section is short and bounded.
 *
 * What is the same as heap_4, on purpose:
 *   - The memory is `ucHeap[configTOTAL_HEAP_SIZE]` (or the application's,
 *     under `configAPPLICATION_ALLOCATED_HEAP`), so an image's RAM does not
 *     move and every size derivation that sets `configTOTAL_HEAP_SIZE` still
 *     applies.
 *   - Mutual exclusion is `vTaskSuspendAll` / `xTaskResumeAll`, and the heap
 *     is not callable from an interrupt.
 *   - `traceMALLOC` / `traceFREE`, `vApplicationMallocFailedHook`, and every
 *     function heap_4 exports, with heap_4's meaning.
 *
 * What differs:
 *   - Blocks are aligned to the arena's `ALIGN` (two pointers: 8 bytes on a
 *     32-bit target, 16 on a 64-bit one), which must cover
 *     `portBYTE_ALIGNMENT`; the build checks it.
 *   - Requests of up to 64 bytes are served first from a small separate slab
 *     (512 bytes of `.bss` beside `ucHeap`); the free and minimum-ever-free
 *     figures count the slab and `ucHeap` together.
 *   - `xPortResetHeapMinimumEverFreeHeapSize` and `vPortHeapResetState` do
 *     not reset the arena's peak or region (see each).
 *   - Freed memory is never cleared: `configHEAP_CLEAR_MEMORY_ON_FREE` is
 *     refused rather than ignored.
 */

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#define MPU_WRAPPERS_INCLUDED_FROM_API_FILE

#include "FreeRTOS.h"
#include "task.h"

#undef MPU_WRAPPERS_INCLUDED_FROM_API_FILE

#if (configSUPPORT_DYNAMIC_ALLOCATION == 0)
#error This file must not be used if configSUPPORT_DYNAMIC_ALLOCATION is 0
#endif

#if defined(configHEAP_CLEAR_MEMORY_ON_FREE) && (configHEAP_CLEAR_MEMORY_ON_FREE != 0)
#error "nano-ros's TLSF heap does not clear freed memory; configHEAP_CLEAR_MEMORY_ON_FREE must be 0"
#endif

#if defined(configENABLE_HEAP_PROTECTOR) && (configENABLE_HEAP_PROTECTOR == 1)
#error                                                                                             \
    "nano-ros's TLSF heap keeps no FreeRTOS block links to protect; configENABLE_HEAP_PROTECTOR must be 0"
#endif

/* The arena's block alignment: rlsf's payload alignment, two pointers. */
#define NROS_FREERTOS_HEAP_ALIGN (2u * sizeof(void*))

#if defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)
_Static_assert(NROS_FREERTOS_HEAP_ALIGN % portBYTE_ALIGNMENT == 0,
               "the TLSF arena's alignment must cover portBYTE_ALIGNMENT");
#endif

#if (configAPPLICATION_ALLOCATED_HEAP == 1)
extern uint8_t ucHeap[configTOTAL_HEAP_SIZE];
#else
/* Aligned for the arena: heap_4 aligned its start by hand and lost up to
 * `portBYTE_ALIGNMENT` bytes doing it; the arena refuses a misaligned base. */
PRIVILEGED_DATA static uint8_t ucHeap[configTOTAL_HEAP_SIZE]
    __attribute__((aligned(2 * sizeof(void*))));
#endif

/* The arena (`nros-platform/src/freertos_heap.rs`). Every call is made with
 * the scheduler suspended. */
extern size_t nros_freertos_heap_init(uint8_t* base, size_t len);
extern void* nros_freertos_heap_alloc(size_t size);
extern void* nros_freertos_heap_realloc(void* ptr, size_t size);
extern void nros_freertos_heap_free(void* ptr);
extern size_t nros_freertos_heap_capacity(void);
extern size_t nros_freertos_heap_used(void);
extern size_t nros_freertos_heap_peak(void);
extern int32_t nros_freertos_heap_free_shape(size_t size, size_t* largest, size_t* total);

PRIVILEGED_DATA static BaseType_t xHeapInitialised = pdFALSE;
PRIVILEGED_DATA static size_t xNumberOfSuccessfulAllocations = 0;
PRIVILEGED_DATA static size_t xNumberOfSuccessfulFrees = 0;

/* Hand `ucHeap` to the arena on first use, as heap_4 initialised on its first
 * `pvPortMalloc`. Called with the scheduler suspended. */
static void prvHeapInit(void) {
    if (xHeapInitialised == pdFALSE) {
        const size_t xTaken = nros_freertos_heap_init(ucHeap, sizeof(ucHeap));
        /* Less than the whole array means the arena refused it (misaligned)
         * or clamped it to the most one rlsf pool can hold (4 MiB on a
         * 32-bit target): either way RAM the image paid for is unused. */
        configASSERT(xTaken == sizeof(ucHeap));
        (void)xTaken;
        xHeapInitialised = pdTRUE;
    }
}

static size_t prvFreeBytes(void) {
    const size_t xCapacity = nros_freertos_heap_capacity();
    const size_t xUsed = nros_freertos_heap_used();
    return (xUsed < xCapacity) ? (xCapacity - xUsed) : 0u;
}

void* pvPortMalloc(size_t xWantedSize) {
    void* pvReturn = NULL;

    vTaskSuspendAll();
    {
        prvHeapInit();
        if (xWantedSize > 0u) {
            pvReturn = nros_freertos_heap_alloc(xWantedSize);
            if (pvReturn != NULL) {
                xNumberOfSuccessfulAllocations++;
            }
        }
        traceMALLOC(pvReturn, xWantedSize);
    }
    (void)xTaskResumeAll();

#if (configUSE_MALLOC_FAILED_HOOK == 1)
    if ((pvReturn == NULL) && (xWantedSize > 0u)) {
        vApplicationMallocFailedHook();
    }
#endif

    configASSERT((((size_t)pvReturn) & (size_t)portBYTE_ALIGNMENT_MASK) == 0);
    return pvReturn;
}

void vPortFree(void* pv) {
    if (pv != NULL) {
        vTaskSuspendAll();
        {
            traceFREE(pv, 0);
            nros_freertos_heap_free(pv);
            xNumberOfSuccessfulFrees++;
        }
        (void)xTaskResumeAll();
    }
}

void* pvPortCalloc(size_t xNum, size_t xSize) {
    void* pv = NULL;
    if ((xNum == 0u) || (xSize <= (~((size_t)0) / xNum))) {
        pv = pvPortMalloc(xNum * xSize);
        if (pv != NULL) {
            (void)memset(pv, 0, xNum * xSize);
        }
    }
    return pv;
}

/* `pvPortMalloc` without `vApplicationMallocFailedHook`: the platform funnel
 * (`nros_platform_alloc`) answers a refusal with NULL and a report, and its
 * caller decides (issue 1706 item (d)). Not part of the FreeRTOS API. */
void* nros_freertos_heap_try_alloc(size_t xWantedSize) {
    void* pvReturn = NULL;
    vTaskSuspendAll();
    {
        prvHeapInit();
        if (xWantedSize > 0u) {
            pvReturn = nros_freertos_heap_alloc(xWantedSize);
            if (pvReturn != NULL) {
                xNumberOfSuccessfulAllocations++;
            }
        }
        traceMALLOC(pvReturn, xWantedSize);
    }
    (void)xTaskResumeAll();
    return pvReturn;
}

/* Resize, keeping the contents: the arena's O(1) path, under the same lock as
 * every other call. Not part of the FreeRTOS API; `nros_platform_realloc`
 * uses it, because heap_4 kept no realloc and the platform had to read
 * heap_4's block header to find the old size. Null on failure, and then `pv`
 * is untouched. */
void* nros_freertos_heap_resize(void* pv, size_t xWantedSize) {
    void* pvReturn;
    vTaskSuspendAll();
    {
        prvHeapInit();
        pvReturn = nros_freertos_heap_realloc(pv, xWantedSize);
    }
    (void)xTaskResumeAll();
    return pvReturn;
}

/* Whether a refused `size`-byte request is fragmentation (1) or a heap too
 * small for it (0), with the largest free block and the free total. For the
 * platform's exhaustion report (issue 1370's verdict, which Zephyr already
 * prints). O(blocks): the failure path only. */
int32_t nros_freertos_heap_classify_refusal(size_t size, size_t* largest, size_t* total) {
    int32_t verdict;
    vTaskSuspendAll();
    {
        prvHeapInit();
        verdict = nros_freertos_heap_free_shape(size, largest, total);
    }
    (void)xTaskResumeAll();
    return verdict;
}

size_t xPortGetFreeHeapSize(void) {
    size_t xFree;
    vTaskSuspendAll();
    {
        prvHeapInit();
        xFree = prvFreeBytes();
    }
    (void)xTaskResumeAll();
    return xFree;
}

size_t xPortGetMinimumEverFreeHeapSize(void) {
    size_t xMinimum;
    vTaskSuspendAll();
    {
        prvHeapInit();
        const size_t xCapacity = nros_freertos_heap_capacity();
        const size_t xPeak = nros_freertos_heap_peak();
        xMinimum = (xPeak < xCapacity) ? (xCapacity - xPeak) : 0u;
    }
    (void)xTaskResumeAll();
    return xMinimum;
}

void xPortResetHeapMinimumEverFreeHeapSize(void) {
    /* The arena keeps one peak for its whole life, which is what the
     * boot-time heap report and `configTOTAL_HEAP_SIZE` are sized from.
     * Resetting it would make that figure lie, so this is a no-op. */
}

void vPortInitialiseBlocks(void) {
    /* This just exists to keep the linker quiet, as in heap_4. */
}

void vPortGetHeapStats(HeapStats_t* pxHeapStats) {
    size_t xLargest = 0u;
    size_t xTotal = 0u;
    vTaskSuspendAll();
    {
        prvHeapInit();
        (void)nros_freertos_heap_free_shape(0u, &xLargest, &xTotal);
        pxHeapStats->xAvailableHeapSpaceInBytes = prvFreeBytes();
        pxHeapStats->xSizeOfLargestFreeBlockInBytes = xLargest;
        /* The arena does not count its free blocks or track the smallest;
         * 0 says "not reported" rather than inventing a figure. */
        pxHeapStats->xSizeOfSmallestFreeBlockInBytes = 0u;
        pxHeapStats->xNumberOfFreeBlocks = 0u;
        const size_t xCapacity = nros_freertos_heap_capacity();
        const size_t xPeak = nros_freertos_heap_peak();
        pxHeapStats->xMinimumEverFreeBytesRemaining =
            (xPeak < xCapacity) ? (xCapacity - xPeak) : 0u;
        pxHeapStats->xNumberOfSuccessfulAllocations = xNumberOfSuccessfulAllocations;
        pxHeapStats->xNumberOfSuccessfulFrees = xNumberOfSuccessfulFrees;
    }
    (void)xTaskResumeAll();
}

void vPortHeapResetState(void) {
    /* heap_4 lets an application re-initialise the heap before restarting
     * the scheduler. The arena takes its region once and cannot be handed it
     * again, so a restart keeps the heap it has. */
    xNumberOfSuccessfulAllocations = 0u;
    xNumberOfSuccessfulFrees = 0u;
}
