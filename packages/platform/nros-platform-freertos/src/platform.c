/*
 * Phase 121.3.freertos — native C implementation of the canonical
 * platform ABI for FreeRTOS.
 *
 * Behavioural parity with `nros-platform-freertos`'s Rust impl:
 *
 *   - Clock        — xTaskGetTickCount() scaled by configTICK_RATE_HZ,
 *                    refined below a tick by SysTick on Cortex-M and
 *                    replaced by the generic timer's CNTPCT on ARMv8-R.
 *   - Allocation   — pvPortMalloc / vPortFree. realloc is emulated
 *                    via malloc + memcpy + free since FreeRTOS has
 *                    no `pvPortRealloc`; the copy length is the old
 *                    block's, read from the heap (issue 1719).
 *   - Sleep        — vTaskDelay(ms_to_ticks).
 *   - Yield        — vTaskDelay(1). taskYIELD() is a tick-quantum
 *                    busy-spin on cooperative scheduling; one tick
 *                    is the closest portable cross-port behaviour.
 *   - Tasks        — xTaskCreate + vTaskDelete. ZTask storage shape
 *                    matches zenoh-pico's `_z_task_t` (4 pointers).
 *   - Mutexes      — xSemaphoreCreate{Mutex,RecursiveMutex} stored
 *                    inside a `_z_mutex_t` (single-pointer storage).
 *   - Condvars     — mutex + counting-semaphore + waiters counter
 *                    (matches the Rust impl + zenoh-pico's _z_condvar_t
 *                    layout).
 *   - Random       — deterministic xorshift seeded from
 *                    nros_platform_freertos_seed_rng() (optional;
 *                    defaults to a fixed seed).
 *   - Time         — wall clock not provided by FreeRTOS; returns 0.
 *
 * Build verification requires a FreeRTOS-Kernel checkout and a
 * `FreeRTOSConfig.h` for the target board; CMakeLists.txt parametrises
 * both. The integration test for this port lives at the application
 * level (per-board, see examples/).
 */

#include <nros/platform.h>
#include <nros/platform_freertos.h>

/* Issue 0044 — on esp-idf (riscv), `freertos/config/riscv/include/freertos/
 * FreeRTOSConfig_arch.h` defines
 *     #define configTOTAL_HEAP_SIZE ( &_heap_end - &_heap_start )
 * using the linker heap-region symbols but does NOT declare them; esp-idf's own
 * build pulls a prior header that does. This TU includes <FreeRTOS.h> directly
 * (no esp-idf system headers), so the symbols are undeclared and the *compile*
 * fails. Declare them ahead of the FreeRTOS include with the SAME type esp-idf
 * uses (`extern int`, e.g. `components/heap/port/esp32c3/memory_layout.c`), so
 * `&_heap_end - &_heap_start` is a well-formed `int*` pointer subtraction and the
 * declaration can't clash with esp-idf's. Gated to `ESP_PLATFORM` (esp-idf's
 * compiler define) so no other FreeRTOS port is touched. */
#if defined(ESP_PLATFORM)
extern int _heap_start;
extern int _heap_end;
#endif

#include <FreeRTOS.h>
#include <task.h>

/* Issue 2632 -- a port whose FP context is per task (NXP's GCC/ARM_CR52_GIC)
 * needs its `xTaskCreateFpu`; the board says so in FreeRTOSConfig.h. The same
 * switch as nros-board-freertos/c/nros_freertos_task_create.h, which this
 * package cannot include. */
#if defined(nrosconfigTASK_CREATE_FPU) && (nrosconfigTASK_CREATE_FPU == 1)
/* GitHub #7867 -- with the scheduler suspended, as the board header's
 * `nros_freertos_task_create_fpu` does: the port sets TLS slot 0 after
 * `xTaskCreate` returns, from the new task's CURRENT top of stack, which a
 * task created above its creator's priority has already moved. */
static BaseType_t freertos_task_create_fpu_suspended(TaskFunction_t code, const char* name,
                                                     const configSTACK_DEPTH_TYPE depth, void* arg,
                                                     UBaseType_t prio, TaskHandle_t* created) {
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
#define NROS_FREERTOS_TASK_CREATE freertos_task_create_fpu_suspended
#else
#define NROS_FREERTOS_TASK_CREATE xTaskCreate
#endif
#include <semphr.h>

/* The FreeRTOS POSIX port (the freertos-posix board: FreeRTOS tasks as host
 * threads), recognised by macros only its `portmacro.h` defines, as ThreadX's
 * hosted port is (`threadx_context.h`). It runs on a host C library, so it has
 * what a bare-metal port does not: host threads, and the host's wall clock.
 * A host test forces it to 0 to measure the bare-metal arm on the host
 * (`tests/freertos-clock-board`); no build does. */
#ifdef NROS_FREERTOS_POSIX_PORT
/* stated by the compile line */
#elif defined(portTICK_RATE_MICROSECONDS) && defined(portPRE_TASK_DELETE_HOOK)
#define NROS_FREERTOS_POSIX_PORT 1
#else
#define NROS_FREERTOS_POSIX_PORT 0
#endif

#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* ---- Tick-rate scaling ---- */

#ifndef configTICK_RATE_HZ
#  error "FreeRTOSConfig.h must define configTICK_RATE_HZ before including this source"
#endif

#define MS_PER_TICK ((uint64_t) (1000U / configTICK_RATE_HZ))
#define US_PER_TICK ((uint64_t) (1000000U / configTICK_RATE_HZ))

/* ---- Clock ---- */

/* RFC-0073 — nanoseconds, and cheaper than the microseconds they replace.
 * The sub-tick interpolation (issue 0502) used to finish with a runtime
 * division; where `configCPU_CLOCK_HZ` divides 1e9 — 25/50/100/125/200/250
 * MHz, i.e. most Cortex-M parts — the conversion is instead a compile-time
 * ns-per-cycle multiply. Measured on mps2-an385 (25 MHz, 40 ns/cycle):
 * 37 instructions per read against 91 for the old us path.
 *
 * The tick-boundary, ISR-pending and tickless hazards are unchanged from
 * #502; see the retry loop below. */
/* `configCPU_CLOCK_HZ` / `configTICK_RATE_HZ` expand to CASTS, so they are
 * not usable in `#if` — the branch below is an ordinary `if` on constant
 * expressions instead, which the compiler folds and dead-code-eliminates
 * exactly like a preprocessor test. */
#define NROS_CPU_HZ ((uint64_t) configCPU_CLOCK_HZ)
#define NROS_NS_PER_CYCLE (1000000000ULL / NROS_CPU_HZ)
#define NROS_CPU_HZ_DIVIDES_1E9 (NROS_NS_PER_CYCLE * NROS_CPU_HZ == 1000000000ULL)

#define NS_PER_TICK ((uint64_t) (1000000000ULL / (uint64_t) configTICK_RATE_HZ))

#if (defined(__ARM_ARCH_6M__) || defined(__ARM_ARCH_7M__) ||       \
     defined(__ARM_ARCH_7EM__) || defined(__ARM_ARCH_8M_BASE__) || \
     defined(__ARM_ARCH_8M_MAIN__)) &&                             \
    !defined(NROS_PLATFORM_FREERTOS_NO_SUBTICK)
#define NROS_SYSTICK_SUBTICK 1
#endif

/* An ARMv8-R core (Cortex-R52: S32Z2, mps3-an536) has no SysTick, so the
 * clock above fell back to the tick, 1 ms at 1 kHz: timer releases, the
 * executor's callback timing and the contract monitors' latencies all had
 * tick resolution there. It has the generic timer instead: `CNTPCT`, a 64-bit
 * physical count at `CNTFRQ` (40 MHz on S32Z2, 25 ns), free-running and
 * monotonic, so there is no tick to interpolate and no boundary to retry on.
 * Reading it at EL1 needs `CNTHCTL.EL1PCTEN`, which the boot code sets with
 * `EL1PCEN`, the bit the boards' CNTP tick timer already needs; a board that
 * leaves it clear defines NROS_PLATFORM_FREERTOS_NO_SUBTICK and keeps the tick.
 * ARMv7-R (Cortex-R5) has no generic timer and keeps the tick. */
#if defined(__ARM_ARCH_PROFILE) && (__ARM_ARCH_PROFILE == 'R') && defined(__ARM_ARCH) &&           \
    (__ARM_ARCH >= 8) && !defined(NROS_PLATFORM_FREERTOS_NO_SUBTICK)
#define NROS_GENERIC_TIMER_CLOCK 1
#include "counter_ns.h"

static inline uint32_t nros_read_cntfrq(void) {
    uint32_t v;
    __asm volatile("mrc p15, 0, %0, c14, c0, 0" : "=r"(v));
    return v;
}

static inline uint64_t nros_read_cntpct(void) {
    uint32_t lo, hi;
    /* The ISB keeps the read from being taken early, ahead of the code
     * before it, which would let two reads straddle an event out of order. */
    __asm volatile("isb\n\tmrrc p15, 0, %0, %1, c14" : "=r"(lo), "=r"(hi) : : "memory");
    return ((uint64_t)hi << 32) | lo;
}
#endif

uint64_t nros_platform_clock_ns(void) {
#ifdef NROS_GENERIC_TIMER_CLOCK
    const uint32_t freq = nros_read_cntfrq();
    if (freq != 0U) {
        return nros_counter_to_ns(nros_read_cntpct(), freq);
    }
    /* CNTFRQ unprogrammed: no frequency to convert by, so keep the tick. */
#endif
#ifdef NROS_SYSTICK_SUBTICK
    volatile uint32_t *const syst_load = (volatile uint32_t *) 0xE000E014UL;
    volatile uint32_t *const syst_val = (volatile uint32_t *) 0xE000E018UL;
    volatile uint32_t *const scb_icsr = (volatile uint32_t *) 0xE000ED04UL;
    const uint32_t pendstset = 1UL << 26;

    const uint32_t load = *syst_load & 0x00FFFFFFUL;
    if (load != 0U) {
        for (;;) {
            const TickType_t t1 = xTaskGetTickCount();
            const uint32_t pend1 = *scb_icsr & pendstset;
            const uint32_t val = *syst_val & 0x00FFFFFFUL;
            const uint32_t pend2 = *scb_icsr & pendstset;
            const TickType_t t2 = xTaskGetTickCount();
            if (t1 != t2 || pend1 != pend2) {
                continue;
            }
            const uint64_t ticks = (uint64_t) t1 + (pend1 ? 1U : 0U);
            const uint64_t subtick_cycles = (uint64_t) (load - val);
            if (NROS_CPU_HZ_DIVIDES_1E9) {
                /* Fast path: a compile-time multiply. Measured on
                 * mps2-an385 (25 MHz, 40 ns/cycle) at 37 instructions per
                 * read against 91 for the divide below. */
                return ticks * NS_PER_TICK + subtick_cycles * NROS_NS_PER_CYCLE;
            }
            return ticks * NS_PER_TICK
                   + subtick_cycles * NS_PER_TICK / ((uint64_t) load + 1U);
        }
    }
    /* SysTick unprogrammed — some other timer drives the tick. */
#endif
    return (uint64_t) xTaskGetTickCount() * NS_PER_TICK;
}

uint64_t nros_platform_clock_resolution_ns(void) {
#ifdef NROS_GENERIC_TIMER_CLOCK
    const uint32_t freq = nros_read_cntfrq();
    if (freq != 0U) {
        return nros_counter_resolution_ns(freq);
    }
#endif
#ifdef NROS_SYSTICK_SUBTICK
    volatile uint32_t *const syst_load = (volatile uint32_t *) 0xE000E014UL;
    if ((*syst_load & 0x00FFFFFFUL) != 0U) {
        /* One CPU cycle — never zero, even above 1 GHz. */
        return NROS_NS_PER_CYCLE == 0ULL ? 1ULL : NROS_NS_PER_CYCLE;
    }
#endif
    return NS_PER_TICK;
}

/* issue 0758 — no wall-clock source on this platform, so `0` is the honest
 * answer, not a placeholder. The header makes `0` mean "no epoch here", which
 * lets a caller keep stamping boot-relative time knowingly instead of
 * publishing a confidently wrong absolute one.
 *
 * A port gains a real epoch by acquiring one (SNTP, an RTC handoff) and
 * returning it here; until then this is correct rather than unfinished.
 * Monotonic time is `nros_platform_clock_ns` and is unaffected. */
uint64_t nros_platform_epoch_us(void) {
    return 0;
}

/* ---- Allocation ---- */

#if defined(NROS_FREERTOS_HEAP_TLSF)
/* GitHub #7706 -- the kernel's heap is nano-ros's TLSF arena
 * (`heap_tlsf.c`, in place of heap_4.c), which gives the funnel three things
 * heap_4 could not: an allocation that answers NULL without calling
 * `vApplicationMallocFailedHook`, a realloc, and the reason a request was
 * refused. */
extern void *nros_freertos_heap_try_alloc(size_t size);
extern void *nros_freertos_heap_resize(void *ptr, size_t size);
extern int32_t nros_freertos_heap_classify_refusal(size_t size, size_t *largest, size_t *total);
extern size_t nros_freertos_heap_capacity(void);
extern size_t nros_freertos_heap_used(void);
static void nros_freertos_report_refusal(size_t request);
#elif !defined(NROS_FREERTOS_HEAP_3)
static void nros_freertos_report_exhaustion(size_t request, size_t free_bytes);
#else
/* Issue 1769 -- on heap_3 the platform heap calls the C library DIRECTLY, not
 * through `pvPortMalloc` / `vPortFree`.
 *
 * heap_3 is the C library's `malloc` inside a `vTaskSuspendAll()` /
 * `xTaskResumeAll()` bracket. The bracket is the part only a FreeRTOS task may
 * call: on the POSIX port it updates the kernel's suspension count and the
 * port's GLOBAL critical nesting with nothing excluding another thread, and
 * `xTaskResumeAll` can reach `vPortYield`, which asserts that the caller is a
 * FreeRTOS thread. This board's heap has callers that are not: a host library
 * linked into the image runs threads of its own -- Cyclone's ddsrt heap is
 * funnelled here (issue 0832) when Cyclone is self-provisioned, and measured
 * under gdb its `gc`, `tev`, `dq.builtins`, `dq.user` and `recv` threads made
 * ~400 `vTaskSuspendAll` calls in a 4 s run (issue 1750's class, one board
 * over).
 *
 * And the bracket buys nothing here. heap_3 only exists on the host simulator
 * board (`NROS_PLATFORM_FREERTOS_HEAP_3`), whose C library allocator is already
 * thread-safe; the suspension serialises FreeRTOS tasks against one another
 * for a libc that is not, which is an MCU concern. So every caller, task or
 * not, gets the same allocator without it -- no "is this a kernel thread?"
 * predicate is needed, which matters because the POSIX port keeps that answer
 * static (`prvIsFreeRTOSThread`) in an unmodified upstream kernel.
 *
 * What heap_3 did besides the bracket is kept: `vApplicationMallocFailedHook`
 * on NULL (this board's hook prints and aborts, both safe from any thread).
 * `traceMALLOC`/`traceFREE` are not defined by this board's config. */
#  include <stdlib.h>
static void *nros_freertos_host_malloc(size_t size) {
    void *p = malloc(size);
#  if (configUSE_MALLOC_FAILED_HOOK == 1)
    if (p == NULL) {
        vApplicationMallocFailedHook();
    }
#  endif
    return p;
}
#endif

void *nros_platform_alloc(size_t size) {
    if (size == 0) {
        return NULL;
    }
#if defined(NROS_FREERTOS_HEAP_TLSF)
    /* GitHub #7706 -- every refusal is answered here, with NULL and the
     * verdict, and the caller decides (issue 1706 item (d)): the arena's
     * allocation does not call `vApplicationMallocFailedHook`, so a request
     * refused for FRAGMENTATION now returns too, where on heap_4 it still
     * reached the hook and halted. The kernel's own `pvPortMalloc` calls keep
     * the hook. */
    void *out = nros_freertos_heap_try_alloc(size);
    if (out == NULL) {
        nros_freertos_report_refusal(size);
    }
    return out;
#elif !defined(NROS_FREERTOS_HEAP_3)
    /* Issue 1706 -- say how much was asked for BEFORE heap_4 calls
     * `vApplicationMallocFailedHook`, which takes no arguments and halts
     * (`*** MALLOC FAILED ***`), so the request size never reached anyone.
     * The parameter store is the case that made this matter: ONE request of
     * ~285 KiB that an image with parameters makes at boot, whose failure read
     * exactly like any other. Zephyr's funnel names the request the same way
     * (`HEAP EXHAUSTED`, issue 1370).
     *
     * Only the CERTAIN failure is reported: more than the whole free total.
     * A request below it can still fail on fragmentation (and heap_4 adds a
     * block header), and then the hook's line is all there is -- a report
     * here that guessed would be sized from. Not on heap_3, which keeps no
     * free total to compare against.
     *
     * `free_bytes == 0` is skipped: heap_4 initialises on its FIRST
     * `pvPortMalloc`, and until then reports 0 free. Measured: the first
     * allocation of every boot (56 bytes, from lwIP) read as an exhaustion
     * of a 409,600-byte heap. A heap that is genuinely at 0 fails anyway,
     * and the hook says so.
     *
     * And the certain failure is ANSWERED here, with NULL, rather than handed
     * to heap_4 (issue 1706 item (d)). heap_4's arena is FIXED
     * (`configTOTAL_HEAP_SIZE`, a static `ucHeap[]`), so "more than the whole
     * free total" cannot be served by anything -- and passing it on made
     * heap_4 call `vApplicationMallocFailedHook`, which halts, before the
     * caller's fallible path (the parameter store's named refusal,
     * `try_box`) could return. The caller decides, as on ThreadX since issue
     * 1717. A request that fails only on FRAGMENTATION still reaches heap_4
     * and its hook: that one cannot be predicted from the free total. */
    const size_t free_bytes = xPortGetFreeHeapSize();
    if (free_bytes != 0u && size > free_bytes) {
        nros_freertos_report_exhaustion(size, free_bytes);
        return NULL;
    }
#endif
#if defined(NROS_FREERTOS_HEAP_3)
    return nros_freertos_host_malloc(size);
#elif !defined(NROS_FREERTOS_HEAP_TLSF)
    return pvPortMalloc(size);
#endif
}

void nros_platform_dealloc(void *ptr) {
    if (ptr != NULL) {
#if defined(NROS_FREERTOS_HEAP_3)
        free(ptr);
#else
        vPortFree(ptr);
#endif
    }
}

/* ---- The C library's own heap ----
 *
 * `malloc`, and C++ `new` through it, is a SECOND heap on a bare-metal image,
 * beside `pvPortMalloc`, and the C library asks the platform to lock it.
 * newlib's default `__malloc_lock` / `__malloc_unlock` do nothing, so two
 * tasks that preempt one another inside `malloc` / `free` corrupt its free
 * lists. On the AN536 an application task allocating over Cyclone's `gc` task
 * freeing made 8 of 21 90 s runs jump through a freed sample's
 * function table and stop without a word (GitHub #6730).
 *
 * Suspending the scheduler is what heap_4 and heap_3 do for the same job: it
 * nests (newlib re-enters the lock from `realloc`), it allocates nothing, and
 * it is safe before the scheduler starts. As with `pvPortMalloc`, an ISR must
 * not allocate.
 *
 * STRONG on purpose. This object is in every image, so libc's do-nothing
 * member is normally never extracted; if a link order ever extracted it first,
 * a weak definition would lose to it in silence, and a strong one fails the
 * link. An integrator whose project already locks newlib's heap gets that
 * duplicate too, and says so with NROS_FREERTOS_LIBC_HEAP_LOCKED=1. */
#if defined(NROS_FREERTOS_LIBC_HEAP_LOCKED) && (NROS_FREERTOS_LIBC_HEAP_LOCKED == 1)
/* The integrator's own lock. */
#elif NROS_FREERTOS_POSIX_PORT || defined(NROS_FREERTOS_HEAP_3) || defined(__GLIBC__)
/* A host C library, whose allocator is thread-safe. */
#elif defined(ESP_PLATFORM)
/* ESP-IDF's `malloc` is `heap_caps_malloc`, which takes its own lock. */
#elif defined(__NEWLIB__)
struct _reent;
void __malloc_lock(struct _reent *reent);
void __malloc_unlock(struct _reent *reent);

void __malloc_lock(struct _reent *reent) {
    (void) reent;
    vTaskSuspendAll();
}

void __malloc_unlock(struct _reent *reent) {
    (void) reent;
    (void) xTaskResumeAll();
}
#elif defined(__ti__)
/* GitHub #6748 -- TI Arm Clang's C library (`__ti__`, predefined by
 * tiarmclang). Its prebuilt RTS is built without
 * `__TI_RECURSIVE_RESOURCE_MUTEXES`, so `malloc`, `free` and their friends
 * (lib/src/memory.c, measured with `tiarmnm` on the armv7r libc.a: `U _lock`,
 * `U _unlock`), and stdio too, take ONE system-wide lock through the function
 * pointers `_lock` / `_unlock` (<_lock.h>), which start as `_nop`. An
 * application registers its own with `_register_lock` / `_register_unlock`.
 *
 * The same pair as newlib's: suspend the scheduler. It nests (stdio holds
 * the lock and may allocate), allocates nothing and is safe before the
 * scheduler starts. Registered from a constructor, which TI's boot
 * (`_c_int00` -> `__TI_auto_init`) runs before `main`, so before any task;
 * priority 101 puts it ahead of every default-priority C++ static constructor
 * that might allocate. A lock someone registered first (a vendor DPL) is
 * left in place: replacing it would undo theirs in silence. */
#include <_lock.h>

static void nros_freertos_ti_heap_lock(void) {
    vTaskSuspendAll();
}

static void nros_freertos_ti_heap_unlock(void) {
    (void) xTaskResumeAll();
}

__attribute__((constructor(101))) static void nros_freertos_ti_register_heap_lock(void) {
    if (SYSTEM_WIDE_LOCK_REGISTERED || SYSTEM_WIDE_UNLOCK_REGISTERED) {
        return;
    }
    _register_lock(nros_freertos_ti_heap_lock);
    _register_unlock(nros_freertos_ti_heap_unlock);
}
#else
#error "nros-platform-freertos: this C library's malloc has no known lock. Two tasks inside malloc/free corrupt its heap. Lock it and define NROS_FREERTOS_LIBC_HEAP_LOCKED=1, or add its arm here."
#endif

/* ---- Heap stats (phase-230 1b / RFC-0034 D7) ----
 * FreeRTOS heap_4/5: used = configTOTAL_HEAP_SIZE − current free. FreeRTOS
 * is a Mode-A platform (nano-ros owns the allocator; zenoh-pico's z_malloc
 * → pvPortMalloc once Wave 1c funnels it), so this tracks the nano-ros +
 * RMW heap. `xPortGetFreeHeapSize` is available on heap_4/heap_5.
 *
 * phase-370 — and NOT on heap_3, which is a thin wrapper over the C library's
 * `malloc`/`free` and keeps no free-list to measure. The sentence above already
 * said "heap_4/heap_5"; until the FreeRTOS POSIX simulator board there was no
 * heap_3 build to make it a link error, and it presented as `undefined
 * reference to xPortGetFreeHeapSize` from this TU with nothing naming the heap
 * scheme.
 *
 * On heap_3 the numbers come from the C library instead, which is BETTER than
 * the `return 0` an unknown would justify: heap_3 forwards to the same
 * allocator `mallinfo2` reports on, so the answer is exact rather than absent.
 * `nros-platform-posix` reads the same interface for the same reason, and falls
 * back to 0 where it is unavailable — the two are one policy, not two.
 *
 * `configTOTAL_HEAP_SIZE` is deliberately not consulted on heap_3: the port
 * never enforces it, so reporting it as a total would describe a budget nothing
 * applies. */
#if defined(NROS_FREERTOS_HEAP_3)
#  if defined(__GLIBC__)
#    include <malloc.h>
size_t nros_platform_heap_used_bytes(void) {
    struct mallinfo2 mi = mallinfo2();
    return (size_t) mi.uordblks;
}

size_t nros_platform_heap_total_bytes(void) {
    struct mallinfo2 mi = mallinfo2();
    return (size_t) (mi.arena + mi.hblkhd);
}
#  else
size_t nros_platform_heap_used_bytes(void) { return 0u; }
size_t nros_platform_heap_total_bytes(void) { return 0u; }
#  endif
#elif defined(NROS_FREERTOS_HEAP_TLSF)
/* GitHub #7706 -- the arena's own figures. Its capacity is `ucHeap` plus the
 * 512-byte small-block slab beside it, and `used` counts both, so the two
 * agree with each other (a used figure taken against `configTOTAL_HEAP_SIZE`
 * would not). */
size_t nros_platform_heap_used_bytes(void) { return nros_freertos_heap_used(); }

size_t nros_platform_heap_total_bytes(void) { return nros_freertos_heap_capacity(); }
#else
size_t nros_platform_heap_used_bytes(void) {
    return (size_t) (configTOTAL_HEAP_SIZE - xPortGetFreeHeapSize());
}

size_t nros_platform_heap_total_bytes(void) {
    return (size_t) configTOTAL_HEAP_SIZE;
}
#endif

/* ---- Realloc (issue 1719) ----
 *
 * FreeRTOS has no `pvPortRealloc`, so this is alloc + copy + free -- and the
 * copy length must come from the ALLOCATOR, never from the request. It used
 * to be `size`: on a grow that read past the old block's end, into the next
 * block's header and contents. The old size comes from whichever heap
 * `pvPortMalloc` is:
 *
 *   - heap_3 (`NROS_FREERTOS_HEAP_3`, the POSIX simulator board): a wrapper
 *     over the C library's `malloc`, so the C library's `realloc` IS the
 *     answer -- called directly, without heap_3's scheduler suspension, like
 *     the alloc/free pair (issue 1769).
 *   - ESP-IDF (`ESP_PLATFORM`): `pvPortMalloc` is `heap_caps_malloc`, and the
 *     C library's `realloc` is `heap_caps_realloc` over the same heaps.
 *     UNMEASURED here -- no IDF build exists in-tree (RFC-0065 D3).
 *   - otherwise heap_4 (every in-tree board) or heap_5, whose block layout is
 *     identical: a `BlockLink_t { next; xBlockSize }` padded to
 *     `xHeapStructSize` sits immediately before the returned pointer, and
 *     `xBlockSize` -- header included -- carries the allocated flag in its top
 *     bit while the block is in use. Mirrored below from the pinned kernel
 *     (`portable/MemMang/heap_4.c`, V11.2.0); a header without the flag is
 *     not one heap_4 wrote, and is REFUSED with NULL (the old block untouched,
 *     as a failed `realloc` leaves it) rather than copied by a guess. */
#if defined(NROS_FREERTOS_HEAP_TLSF)
/* GitHub #7706 -- the arena resizes in place when it can and copies the old
 * block's own length when it cannot, so no block header is read here. */
void *nros_platform_realloc(void *ptr, size_t size) {
    if (size == 0) {
        nros_platform_dealloc(ptr);
        return NULL;
    }
    if (ptr == NULL) {
        return nros_platform_alloc(size);
    }
    void *out = nros_freertos_heap_resize(ptr, size);
    if (out == NULL) {
        nros_freertos_report_refusal(size);
    }
    return out;
}
#elif defined(NROS_FREERTOS_HEAP_3) || defined(ESP_PLATFORM)
#include <stdlib.h>

void *nros_platform_realloc(void *ptr, size_t size) {
    if (size == 0) {
        nros_platform_dealloc(ptr);
        return NULL;
    }
    if (ptr == NULL) {
        return nros_platform_alloc(size);
    }
    void *out;
    /* heap_3: the C library directly, no scheduler suspension -- issue 1769,
     * see `nros_freertos_host_malloc`. ESP-IDF: `heap_caps_realloc`. */
    out = realloc(ptr, size);
    return out;
}
#else
typedef struct nros_freertos_block_link {
    struct nros_freertos_block_link *next;
    size_t block_size;
} nros_freertos_block_link_t;

#define NROS_FREERTOS_HEAP_STRUCT_SIZE                                                             \
    ((sizeof(nros_freertos_block_link_t) + ((size_t) (portBYTE_ALIGNMENT - 1))) &                  \
     ~((size_t) portBYTE_ALIGNMENT_MASK))
#define NROS_FREERTOS_BLOCK_ALLOCATED_BIT ((size_t) 1 << ((sizeof(size_t) * 8u) - 1u))

/* How many bytes the block at `ptr` owns past its header, or 0 when the header
 * is not an allocated heap_4/heap_5 block. */
static size_t nros_freertos_block_bytes(void *ptr) {
    const nros_freertos_block_link_t *link =
        (const nros_freertos_block_link_t *) (void *) ((uint8_t *) ptr -
                                                        NROS_FREERTOS_HEAP_STRUCT_SIZE);
    const size_t raw = link->block_size;
    if ((raw & NROS_FREERTOS_BLOCK_ALLOCATED_BIT) == 0u) {
        return 0u;
    }
    const size_t whole = raw & ~NROS_FREERTOS_BLOCK_ALLOCATED_BIT;
    if (whole <= NROS_FREERTOS_HEAP_STRUCT_SIZE) {
        return 0u;
    }
    return whole - NROS_FREERTOS_HEAP_STRUCT_SIZE;
}

void *nros_platform_realloc(void *ptr, size_t size) {
    if (size == 0) {
        nros_platform_dealloc(ptr);
        return NULL;
    }
    if (ptr == NULL) {
        return nros_platform_alloc(size);
    }
    const size_t old_bytes = nros_freertos_block_bytes(ptr);
    if (old_bytes == 0u) {
        return NULL;
    }
    void *out = nros_platform_alloc(size);
    if (out == NULL) {
        return NULL;
    }
    memcpy(out, ptr, old_bytes < size ? old_bytes : size);
    vPortFree(ptr);
    return out;
}
#endif

/* ---- Sleep ---- */

/* phase-436 C1 — microseconds to ticks, rounded UP. The ONE conversion every
 * timed wait and sleep in this port goes through — `timer.c` included, which
 * is why it has external linkage (the `nros_freertos_` prefix keeps it out of
 * the platform ABI).
 *
 * `pdMS_TO_TICKS` TRUNCATES: exact at the usual 1000 Hz tick, but at a coarser
 * tick a sub-tick request becomes 0 ticks, which `xSemaphoreTake` and
 * `vTaskDelay` both read as "do not block" — a busy loop for a waiter, a
 * no-op for a sleeper (the platform-layer twin of issue 1193). The old
 * `sleep_us` had the opposite defect: it rounded up, but to MILLISECONDS
 * counted as ticks, so at 100 Hz a 1 ms sleep lasted 10 ms and a 15 ms sleep
 * 150 ms.
 *
 * Rounded up because a wait shorter than asked is a missed deadline while a
 * longer one is merely late. Note FreeRTOS counts the current, partly elapsed
 * tick as one of the N, so N ticks is (N-1, N] tick periods: up to one tick
 * EARLY. That band is exactly the granularity this port declares
 * (`nros_platform_wake_park_granularity_us`), so the error is stated, not
 * hidden. Saturates below `portMAX_DELAY`, which means "forever" when
 * `INCLUDE_vTaskSuspend` is set. */
TickType_t nros_freertos_us_to_ticks_ceil(uint64_t us);
TickType_t nros_freertos_us_to_ticks_ceil(uint64_t us) {
    if (us == 0u) {
        return 0;
    }
    const uint64_t hz = (uint64_t) configTICK_RATE_HZ;
    const uint64_t max_ticks = (uint64_t) (portMAX_DELAY - 1);
    if (us > (UINT64_MAX - 999999ULL) / hz) {
        return (TickType_t) max_ticks;
    }
    uint64_t n = (us * hz + 999999ULL) / 1000000ULL;
    if (n == 0u) {
        n = 1u;
    }
    return (TickType_t) (n > max_ticks ? max_ticks : n);
}

/* Milliseconds through the same ceiling. `ms * 1000` saturates rather than
 * wraps; the conversion above then saturates the tick count. */
static inline TickType_t ms_to_ticks(uint64_t ms) {
    uint64_t us = (ms > UINT64_MAX / 1000ULL) ? UINT64_MAX : ms * 1000ULL;
    return nros_freertos_us_to_ticks_ceil(us);
}

void nros_platform_sleep_us(size_t us) {
    if (us == 0) {
        return;
    }
    vTaskDelay(nros_freertos_us_to_ticks_ceil((uint64_t) us));
}

void nros_platform_sleep_ms(size_t ms) {
    vTaskDelay(ms_to_ticks((uint64_t) ms));
}

void nros_platform_sleep_s(size_t s) {
    vTaskDelay(ms_to_ticks((uint64_t) s * 1000ULL));
}

/* ---- Yield ---- */

void nros_platform_yield_now(void) {
    /* Mirror the Rust impl's choice: vTaskDelay(1) gives the
     * scheduler a clean tick boundary. taskYIELD() is also valid
     * but doesn't always re-schedule under cooperative configs. */
    vTaskDelay(1);
}

/* ---- Random — deterministic xorshift64 ---- */

static uint64_t s_rng_state = 0x9E3779B97F4A7C15ULL;

void nros_platform_freertos_seed_rng(uint32_t value) {
    s_rng_state = ((uint64_t) value) | (((uint64_t) value) << 32) | 1ULL;
}

static uint64_t rng_next(void) {
    uint64_t x = s_rng_state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    s_rng_state = x;
    return x;
}

uint8_t  nros_platform_random_u8(void)   { return (uint8_t)  rng_next(); }
uint16_t nros_platform_random_u16(void)  { return (uint16_t) rng_next(); }
uint32_t nros_platform_random_u32(void)  { return (uint32_t) rng_next(); }
uint64_t nros_platform_random_u64(void)  { return rng_next(); }

void nros_platform_random_fill(void *buf, size_t len) {
    uint8_t *p = (uint8_t *) buf;
    while (len >= 8) {
        uint64_t v = rng_next();
        memcpy(p, &v, 8);
        p += 8;
        len -= 8;
    }
    if (len > 0) {
        uint64_t v = rng_next();
        memcpy(p, &v, len);
    }
}

/* ---- Wall clock ----
 *
 * `nros_platform_time_now_ns` / `nros_platform_wall_clock_state` are at the
 * end of this file (RFC-0141), after the log writer they report through. */

/* ---- Tasks ----
 *
 * Layout must match `nros-platform-freertos::types::ZTask` and
 * zenoh-pico's `_z_task_t` (16 bytes on ARM32).
 */

typedef struct {
    void *handle;          /* TaskHandle_t */
    void *join_event;      /* unused on FreeRTOS C port; reserved for future use */
    void *(*entry)(void *);
    void *arg;
} nros_freertos_task_t;

/* phase-364 W3 — private task attr struct deleted; the ABI defines
 * `nros_platform_task_attr_t` for every port. */

/* Phase 121.3.freertos-parity — pin storage layout. zenoh-pico's
 * `_z_task_t` allocates exactly `4 * sizeof(void*)` bytes (handle,
 * join_event, fun, arg) when `configSUPPORT_STATIC_ALLOCATION = 0`;
 * the trait-side opaque buffer in `zpico-platform-shim` is
 * `[u8; 64]` which is an upper bound. A `_Static_assert` catches
 * accidental field reordering or alignment drift at compile time
 * without resorting to hand-math comments. */
_Static_assert(sizeof(nros_freertos_task_t) == 4 * sizeof(void *),
               "nros_freertos_task_t must be 4 pointers (handle, join_event, entry, arg)");
_Static_assert(offsetof(nros_freertos_task_t, handle) == 0,
               "handle must be the first field (matches zenoh-pico _z_task_t)");
_Static_assert(offsetof(nros_freertos_task_t, join_event) == sizeof(void *),
               "join_event must follow handle");
_Static_assert(offsetof(nros_freertos_task_t, entry) == 2 * sizeof(void *),
               "entry/fun must be the third field");
_Static_assert(offsetof(nros_freertos_task_t, arg) == 3 * sizeof(void *),
               "arg must be the fourth field");

static void freertos_task_trampoline(void *raw) {
    nros_freertos_task_t *t = (nros_freertos_task_t *) raw;
    if (t->entry != NULL) {
        (void) t->entry(t->arg);
    }
    /* Self-delete — task_join below polls `eTaskGetState` until the
     * task hits `eDeleted`. Matches zpico's own _z_task_wrapper
     * semantics for non-static-allocation builds. */
    vTaskDelete(NULL);
}

void nros_platform_task_attr_init(nros_platform_task_attr_t *attr) {
    if (attr == NULL) {
        return;
    }
    memset(attr, 0, sizeof(*attr));
    attr->priority = INT32_MIN;
    attr->core = -1;
}

int8_t nros_platform_task_init(void *task, void *attr,
                               void *(*entry)(void *), void *arg) {
    /* phase-364 W1 — INVALID: a NULL where storage or an entry is required. */
    if (task == NULL || entry == NULL) {
        return NROS_PLATFORM_RET_INVALID;
    }
    nros_freertos_task_t *t = (nros_freertos_task_t *) task;
    t->handle = NULL;
    t->join_event = NULL;
    t->entry = entry;
    t->arg = arg;

    /* Phase 121.3.freertos-parity — defaults match the deleted Rust
     * impl (~~`DEFAULT_PRIORITY=3`~~, ~~`DEFAULT_STACK_DEPTH=5120`~~ words).
     * configMINIMAL_STACK_SIZE = 256 words is too small for zenoh-pico
     * RTPS / message parsing — task overflows the stack silently and
     * the binary appears to hang in zenoh-pico's read loop. */
    /* phase-364 W3 — one ABI-defined attribute struct; `NULL` = every default. */
    const nros_platform_task_attr_t *a = (const nros_platform_task_attr_t *) attr;
    const char *name = (a != NULL && a->name != NULL) ? a->name : "nros";
    /* phase-364 W5 — map the normalised band onto this kernel's range.
     *
     * FreeRTOS runs the SAME direction as the band (larger = more urgent), so
     * this is a scale, not an inversion — unlike ThreadX, where the identical
     * authored number means the opposite. `configMAX_PRIORITIES` is commonly 5
     * to 32, so distinct band values do collapse onto one level; the band is a
     * portable ORDERING, not a promise of 256 levels. */
    uint32_t priority = (uint32_t) (configMAX_PRIORITIES / 2);
    if (a != NULL) {
        if (NROS_PLATFORM_PRIORITY_IS_RAW(a->priority)) {
            priority = (uint32_t) NROS_PLATFORM_PRIORITY_RAW_VALUE(a->priority);
        } else if (a->priority != NROS_PLATFORM_PRIORITY_INHERIT && a->priority >= 0) {
            int32_t band = a->priority > NROS_PLATFORM_PRIORITY_MAX
                               ? NROS_PLATFORM_PRIORITY_MAX
                               : a->priority;
            priority = (uint32_t) ((band * (configMAX_PRIORITIES - 1)) / NROS_PLATFORM_PRIORITY_MAX);
        }
    }
    if (priority >= (uint32_t) configMAX_PRIORITIES) {
        priority = (uint32_t) configMAX_PRIORITIES - 1u;
    }
    size_t stack_bytes = (a != NULL && a->stack_bytes > 0u)
                             ? a->stack_bytes
                             : (size_t) (20480);
    /* issue 0612 — `stack_bytes` is a FLOOR, and this port has one of its own.
     * Passing a smaller request straight through does not refuse it, which
     * would at least be visible; it creates a task whose stack overflows later,
     * somewhere else. The POSIX port had the same defect in its loud form (a
     * refusal that killed `signal_fd()` on every Linux host); this is the quiet
     * form of it. */
    if (stack_bytes < (size_t) (configMINIMAL_STACK_SIZE * sizeof(StackType_t))) {
        stack_bytes = (size_t) (configMINIMAL_STACK_SIZE * sizeof(StackType_t));
    }
    /* phase-364 W3 — BYTES to WORDS. `xTaskCreate` takes a stack DEPTH in
     * words; the ABI speaks bytes because the private struct this replaced
     * called the field `stack_depth` and meant words here while ThreadX's
     * identically-named field meant bytes. One conversion, in the one port that
     * needs it. */
    uint32_t stack_depth = (uint32_t) (stack_bytes / sizeof(StackType_t));

    TaskHandle_t handle = NULL;
    BaseType_t rc = NROS_FREERTOS_TASK_CREATE(
        freertos_task_trampoline,
        name,
        stack_depth,
        (void *) t,
        priority,
        &handle);
    /* phase-364 W1 — NOMEM: `xTaskCreate` returns
     * `errCOULD_NOT_ALLOCATE_REQUIRED_MEMORY` when the heap cannot carry the
     * stack + TCB. Supported, and may succeed later — the caller must retry
     * rather than cache (issue 0246's distinction). */
    if (rc != pdPASS) {
        return NROS_PLATFORM_RET_NOMEM;
    }
    t->handle = handle;
    return 0;
}

int8_t nros_platform_task_join(void *task) {
    /* Poll `eTaskGetState` until the trampoline has called
     * `vTaskDelete(NULL)`. After vTaskDelete the TCB is queued for
     * idle-task cleanup; eTaskGetState returns `eDeleted` until the
     * idle task frees the memory. */
    if (task == NULL) return -1;
    nros_freertos_task_t *t = (nros_freertos_task_t *) task;
    if (t->handle == NULL) return -1;
    while (eTaskGetState((TaskHandle_t) t->handle) != eDeleted) {
        vTaskDelay(1);
    }
    t->handle = NULL;
    return 0;
}

int8_t nros_platform_task_detach(void *task) {
    if (task == NULL) return -1;
    /* No FreeRTOS-side detach. */
    ((nros_freertos_task_t *) task)->handle = NULL;
    return 0;
}

int8_t nros_platform_task_cancel(void *task) {
    if (task == NULL) return -1;
    nros_freertos_task_t *t = (nros_freertos_task_t *) task;
    if (t->handle == NULL) return -1;
    vTaskDelete((TaskHandle_t) t->handle);
    t->handle = NULL;
    return 0;
}

void nros_platform_task_exit(void) {
    vTaskDelete(NULL);
}

void nros_platform_task_free(void **task) {
    (void) task; /* caller-owned storage */
}

/* ---- Mutex ----
 *
 * Layout matches `nros-platform-freertos::types::ZMutex` (single
 * pointer).
 */

typedef struct {
    void *handle;  /* SemaphoreHandle_t */
} nros_freertos_mutex_t;

_Static_assert(sizeof(nros_freertos_mutex_t) == sizeof(void *),
               "nros_freertos_mutex_t must be one pointer (matches zenoh-pico _z_mutex_t)");
_Static_assert(offsetof(nros_freertos_mutex_t, handle) == 0,
               "handle must be the first / only field");

/* Phase 121.3.freertos-parity — `mutex_*` (non-recursive in name) is
 * implemented over `xSemaphoreCreateRecursiveMutex` so it matches the
 * deleted Rust impl byte-for-byte. zenoh-pico holds the same `_z_mutex_t`
 * recursively in several read-task code paths; a strict non-recursive
 * mutex deadlocks the task on the second take and the listener never
 * receives a message. Both `mutex_*` and `mutex_rec_*` share the same
 * underlying primitive — the trait split exists for callers that need
 * the distinction, but FreeRTOS recursive mutexes satisfy both. */
int8_t nros_platform_mutex_init(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = xSemaphoreCreateRecursiveMutex();
    if (h == NULL) return -1;
    ((nros_freertos_mutex_t *) m)->handle = h;
    return 0;
}

int8_t nros_platform_mutex_drop(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    if (h == NULL) return -1;
    vSemaphoreDelete(h);
    ((nros_freertos_mutex_t *) m)->handle = NULL;
    return 0;
}

int8_t nros_platform_mutex_lock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreTakeRecursive(h, portMAX_DELAY) == pdTRUE ? 0 : -1;
}

int8_t nros_platform_mutex_try_lock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreTakeRecursive(h, 0) == pdTRUE ? 0 : 1;
}

int8_t nros_platform_mutex_unlock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreGiveRecursive(h) == pdTRUE ? 0 : -1;
}

int8_t nros_platform_mutex_rec_init(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = xSemaphoreCreateRecursiveMutex();
    if (h == NULL) return -1;
    ((nros_freertos_mutex_t *) m)->handle = h;
    return 0;
}

int8_t nros_platform_mutex_rec_drop(void *m) {
    return nros_platform_mutex_drop(m);
}

int8_t nros_platform_mutex_rec_lock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreTakeRecursive(h, portMAX_DELAY) == pdTRUE ? 0 : -1;
}

int8_t nros_platform_mutex_rec_try_lock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreTakeRecursive(h, 0) == pdTRUE ? 0 : 1;
}

int8_t nros_platform_mutex_rec_unlock(void *m) {
    if (m == NULL) return -1;
    SemaphoreHandle_t h = (SemaphoreHandle_t) ((nros_freertos_mutex_t *) m)->handle;
    return xSemaphoreGiveRecursive(h) == pdTRUE ? 0 : -1;
}

/* ---- Condvar ----
 *
 * Layout matches `nros-platform-freertos::types::ZCondvar` (12 bytes
 * on ARM32: { mutex, sem, waiters }). The pattern follows zenoh-pico's
 * FreeRTOS system.c.
 */

typedef struct {
    void *mutex;     /* SemaphoreHandle_t guarding the waiter count */
    void *sem;       /* SemaphoreHandle_t counting semaphore */
    int32_t waiters;
} nros_freertos_condvar_t;

/* zenoh-pico's `_z_condvar_t` layout: { mutex, sem, int waiters }.
 * On ARM32 with int=32-bit and ptr=32-bit, that's 12 bytes — matches
 * `sizeof(void*) * 2 + sizeof(int32_t)`. The trailing alignment
 * padding is implementation-defined; we don't pin total size, only
 * field offsets. */
_Static_assert(offsetof(nros_freertos_condvar_t, mutex) == 0,
               "mutex must be the first field");
_Static_assert(offsetof(nros_freertos_condvar_t, sem) == sizeof(void *),
               "sem must follow mutex");
_Static_assert(offsetof(nros_freertos_condvar_t, waiters) == 2 * sizeof(void *),
               "waiters must follow sem");

int8_t nros_platform_condvar_init(void *cv) {
    if (cv == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;
    c->mutex = (void *) xSemaphoreCreateMutex();
    c->sem   = (void *) xSemaphoreCreateCounting(UINT32_MAX, 0);
    c->waiters = 0;
    if (c->mutex == NULL || c->sem == NULL) {
        if (c->mutex != NULL) vSemaphoreDelete((SemaphoreHandle_t) c->mutex);
        if (c->sem   != NULL) vSemaphoreDelete((SemaphoreHandle_t) c->sem);
        c->mutex = NULL;
        c->sem   = NULL;
        return -1;
    }
    return 0;
}

int8_t nros_platform_condvar_drop(void *cv) {
    if (cv == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;
    if (c->sem   != NULL) vSemaphoreDelete((SemaphoreHandle_t) c->sem);
    if (c->mutex != NULL) vSemaphoreDelete((SemaphoreHandle_t) c->mutex);
    c->sem = NULL;
    c->mutex = NULL;
    return 0;
}

int8_t nros_platform_condvar_signal(void *cv) {
    if (cv == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;
    xSemaphoreTake((SemaphoreHandle_t) c->mutex, portMAX_DELAY);
    if (c->waiters > 0) {
        xSemaphoreGive((SemaphoreHandle_t) c->sem);
        c->waiters--;
    }
    xSemaphoreGive((SemaphoreHandle_t) c->mutex);
    return 0;
}

int8_t nros_platform_condvar_signal_all(void *cv) {
    if (cv == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;
    xSemaphoreTake((SemaphoreHandle_t) c->mutex, portMAX_DELAY);
    while (c->waiters > 0) {
        xSemaphoreGive((SemaphoreHandle_t) c->sem);
        c->waiters--;
    }
    xSemaphoreGive((SemaphoreHandle_t) c->mutex);
    return 0;
}

/* Phase 124.B.7.a — ISR-safe signal.
 *
 * Uses xSemaphoreGiveFromISR which is the FreeRTOS ISR-safe
 * primitive. We can't take the mutex from ISR context, so we skip
 * the waiter-count decrement (it's an optimisation — waiters will
 * either consume the semaphore or re-arm on the next wait).
 *
 * After yielding any pending higher-priority task, portYIELD_FROM_ISR
 * triggers a context switch on return from the ISR if a higher-pri
 * task became runnable. */
int8_t nros_platform_condvar_signal_from_isr(void *cv) {
    if (cv == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;
    BaseType_t higher_pri = pdFALSE;
    xSemaphoreGiveFromISR((SemaphoreHandle_t) c->sem, &higher_pri);
    portYIELD_FROM_ISR(higher_pri);
    return 0;
}

/* Issue 1907 -- the caller must hold `m` exactly once (`nros/platform.h`).
 * Every mutex here is recursive and the unlock below releases one level. The
 * recursion count is private to the kernel's queue object, so unlike ThreadX
 * and Zephyr this port cannot refuse a caller holding it twice. */
int8_t nros_platform_condvar_wait_until(void *cv, void *m, uint64_t abstime_ms) {
    if (cv == NULL || m == NULL) return -1;
    nros_freertos_condvar_t *c = (nros_freertos_condvar_t *) cv;

    uint64_t now = (nros_platform_clock_ns() / 1000000ULL);
    uint64_t rel_ms = abstime_ms > now ? abstime_ms - now : 0;
    /* Issue 1906 -- round UP and stay finite. `pdMS_TO_TICKS` rounds down,
     * so the wait timed out before its deadline, and a remainder under one
     * tick became a zero-tick poll that a predicate loop spins on. A
     * product that landed on `portMAX_DELAY` would also have turned this
     * bounded wait into an unbounded one. */
    uint64_t ticks64 = (rel_ms * (uint64_t) configTICK_RATE_HZ + 999U) / 1000U;
    TickType_t ticks = ticks64 >= (uint64_t) portMAX_DELAY ? (TickType_t) (portMAX_DELAY - 1)
                                                         : (TickType_t) ticks64;

    xSemaphoreTake((SemaphoreHandle_t) c->mutex, portMAX_DELAY);
    c->waiters++;
    xSemaphoreGive((SemaphoreHandle_t) c->mutex);

    nros_platform_mutex_unlock(m);
    BaseType_t ret = xSemaphoreTake((SemaphoreHandle_t) c->sem, ticks);
    nros_platform_mutex_lock(m);

    if (ret != pdTRUE) {
        /* Issue 1906 -- a timeout is `1`, the code every other port and the
         * header give it. This returned `-1`, an error, so a caller could not
         * tell a timeout from a failure. (Phase 121.3 chose `-1` so that a
         * zenoh-pico caller would not read `+1` as success. The answer to
         * that is translating at the zenoh-pico seam, which
         * `platform_aliases.c` now does.) */
        /* Phase-502 -- a signaller gives `sem` and decrements `waiters`
         * together under `c->mutex`, and that can land between our timeout
         * and this block. A bare `waiters--` would then count us out twice
         * and leave a token that spuriously wakes the next waiter. Under
         * `c->mutex` every registered waiter is counted either in `waiters`
         * or by one token, so: if a token is there, take it (the signaller
         * already counted us out) and report the signal; otherwise count
         * ourselves out and report the timeout. */
        xSemaphoreTake((SemaphoreHandle_t) c->mutex, portMAX_DELAY);
        int8_t rc = 1;
        if (xSemaphoreTake((SemaphoreHandle_t) c->sem, 0) == pdTRUE) {
            rc = 0;
        } else {
            c->waiters--;
        }
        xSemaphoreGive((SemaphoreHandle_t) c->mutex);
        return rc;
    }
    return 0;
}

/* ============================================================
 *   Wake primitive (Phase 130)
 *
 *   Binary semaphore backed by `xSemaphoreCreateBinary`. ISR
 *   signal uses `xSemaphoreGiveFromISR` (FreeRTOS ISR-safe by
 *   spec). Storage holds a `SemaphoreHandle_t` (pointer); the
 *   actual semaphore object is allocated by FreeRTOS on init.
 * ============================================================ */

typedef struct {
    void *handle;  /* SemaphoreHandle_t */
} nros_wake_t;

int8_t nros_platform_wake_init(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    wp->handle = (void *) xSemaphoreCreateBinary();
    return wp->handle != NULL ? 0 : -1;
}

int8_t nros_platform_wake_drop(void *w) {
    if (w == NULL) return 0;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->handle != NULL) {
        vSemaphoreDelete((SemaphoreHandle_t) wp->handle);
        wp->handle = NULL;
    }
    return 0;
}

int8_t nros_platform_wake_wait_ms(void *w, uint32_t timeout_ms) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->handle == NULL) return -1;
    /* phase-436 C1 — rounded UP (`ms_to_ticks`); `pdMS_TO_TICKS` truncated a
     * sub-tick timeout to 0 ticks, i.e. a non-blocking poll. */
    TickType_t ticks = ms_to_ticks((uint64_t) timeout_ms);
    BaseType_t rc = xSemaphoreTake((SemaphoreHandle_t) wp->handle, ticks);
    return rc == pdTRUE ? 0 : 1;
}

int8_t nros_platform_wake_signal(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->handle == NULL) return -1;
    /* Binary semaphore: give is a no-op when already signaled. */
    (void) xSemaphoreGive((SemaphoreHandle_t) wp->handle);
    return 0;
}

int8_t nros_platform_wake_signal_from_isr(void *w) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->handle == NULL) return -1;
    BaseType_t higher_pri = pdFALSE;
    (void) xSemaphoreGiveFromISR((SemaphoreHandle_t) wp->handle, &higher_pri);
    portYIELD_FROM_ISR(higher_pri);
    return 0;
}

size_t nros_platform_wake_storage_size(void) {
    return sizeof(nros_wake_t);
}

size_t nros_platform_wake_storage_align(void) {
    return __alignof__(nros_wake_t);
}

/* phase-436 C1 — the optional microsecond park, for FreeRTOS.
 *
 * FreeRTOS has no sub-tick wait: `xSemaphoreTake` counts ticks. So, as on
 * ThreadX, this exists to make the executor round its park to what the kernel
 * can do and to stop it CLAIMING more (issue 1242), not to gain resolution.
 * At the usual 1000 Hz tick that is the millisecond `wake_wait_ms` already
 * had; at a coarser `configTICK_RATE_HZ` it is the coarser truth.
 *
 * `deadline_us` is microseconds from now (the executor's `ParkUntilFn`
 * contract), rounded UP to whole ticks by `nros_freertos_us_to_ticks_ceil` —
 * never to zero for a non-zero request, which is the busy loop
 * `pdMS_TO_TICKS` produced.
 *
 * `w` MUST be the executor's own wake object (`wake_raw_ptr` /
 * `nros_cpp_executor_wake_handle`): the backend's listener signals that one,
 * and a park on anything else sleeps its whole deadline with data waiting.
 *
 * Contract: 0 = signalled, 1 = deadline expired, -1 = cannot park. */
int8_t nros_platform_wake_park_until_us(void *w, uint64_t deadline_us) {
    if (w == NULL) return -1;
    nros_wake_t *wp = (nros_wake_t *) w;
    if (wp->handle == NULL) return -1;
    TickType_t ticks = nros_freertos_us_to_ticks_ceil(deadline_us);
    BaseType_t rc = xSemaphoreTake((SemaphoreHandle_t) wp->handle, ticks);
    return rc == pdTRUE ? 0 : 1;
}

/* The tick period, rounded UP — the real floor of the park above, and of every
 * other timed wait in this port. 1000 us at the usual 1000 Hz; 10000 us at
 * 100 Hz. Rounded up so a rate that does not divide a second is never
 * reported finer than it is. */
uint64_t nros_platform_wake_park_granularity_us(void) {
    const uint64_t hz = (uint64_t) configTICK_RATE_HZ;
    return (1000000ULL + hz - 1ULL) / hz;
}

/* phase-521 W3 (RFC-0113 D3) — this port has no OS handles for a park to
 * multiplex: an RMW session's readiness here is a Notify (its wake callback),
 * never a file descriptor. -1 tells the executor to keep the park it has. */
int8_t nros_platform_wake_park_handles_us(void *w, const int32_t *handles, size_t n,
                                          uint64_t deadline_us) {
    (void) w;
    (void) handles;
    (void) n;
    (void) deadline_us;
    return -1;
}

/* phase-359 W10 — opaque-storage sizing for `task`, the sibling of the wake
 * probes above. `task_init`'s contract says the implementor decides the size;
 * these let a caller ASK instead of hard-coding it (issue 0570's trap). */
size_t nros_platform_task_storage_size(void) {
    return sizeof(nros_freertos_task_t);
}

size_t nros_platform_task_storage_align(void) {
    return _Alignof(nros_freertos_task_t);
}
/* phase-364 W2 (RFC-0076 D1) — opaque-storage sizing for the lock family, the
 * siblings of the `wake` and `task` probes.
 *
 * Two forms because callers need two. A Rust or otherwise-dynamic caller asks
 * at RUNTIME and allocates; zenoh-pico embeds `_z_mutex_t` BY VALUE and needs
 * the number at COMPILE time, which a function call cannot provide. The
 * `_Static_assert`s below are what stop the two from drifting: the macro and
 * the type are checked against each other in the port that owns both, so a
 * wrong macro is a compile error here rather than a buffer overrun in a
 * consumer.
 *
 * This replaces a hand-computed table in `zpico-sys` that guessed OTHER
 * platforms' struct sizes with `≈` and a "2× safety margin". */
size_t nros_platform_mutex_storage_size(void) { return sizeof(nros_freertos_mutex_t); }
size_t nros_platform_mutex_storage_align(void) { return _Alignof(nros_freertos_mutex_t); }
size_t nros_platform_mutex_rec_storage_size(void) { return sizeof(nros_freertos_mutex_t); }
size_t nros_platform_mutex_rec_storage_align(void) { return _Alignof(nros_freertos_mutex_t); }
size_t nros_platform_condvar_storage_size(void) { return sizeof(nros_freertos_condvar_t); }
size_t nros_platform_condvar_storage_align(void) { return _Alignof(nros_freertos_condvar_t); }

_Static_assert(NROS_PLATFORM_MUTEX_STORAGE_SIZE >= sizeof(nros_freertos_mutex_t),
               "NROS_PLATFORM_MUTEX_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE >= sizeof(nros_freertos_mutex_t),
               "NROS_PLATFORM_MUTEX_REC_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_CONDVAR_STORAGE_SIZE >= sizeof(nros_freertos_condvar_t),
               "NROS_PLATFORM_CONDVAR_STORAGE_SIZE too small for this port");
_Static_assert(NROS_PLATFORM_TASK_STORAGE_SIZE >= sizeof(nros_freertos_task_t),
               "NROS_PLATFORM_TASK_STORAGE_SIZE too small for this port");


/* ============================================================
 *   Critical section (Phase 121.9)
 * ============================================================ */
/* Cortex-M PRIMASK + nested-call counter (taskENTER_CRITICAL /
 * taskEXIT_CRITICAL already track nesting at the FreeRTOS port
 * level via uxCriticalNesting). The canonical ABI uses the FreeRTOS
 * primitive directly so kernel-aware bookkeeping stays consistent.
 *
 * Token is unused (returns 0); FreeRTOS's port layer handles the
 * restore posture internally. */
uint32_t nros_platform_critical_section_acquire(void) {
    /* ESP-IDF's FreeRTOS port redefines `taskENTER_CRITICAL` to take
     * a `portMUX_TYPE *` arg (SMP-aware). The vanilla zero-arg form
     * doesn't compile under IDF. Drop to the underlying
     * `vPortEnterCritical()` primitive which is portable across
     * vanilla and IDF FreeRTOS. */
#if defined(ESP_PLATFORM)
    vPortEnterCritical();
#else
    taskENTER_CRITICAL();
#endif
    return 0;
}

void nros_platform_critical_section_release(uint32_t token) {
    (void) token;
#if defined(ESP_PLATFORM)
    vPortExitCritical();
#else
    taskEXIT_CRITICAL();
#endif
}

/* ============================================================
 *   Logging (Phase 88)
 *
 *   FreeRTOS has no native text logger. The board crate registers
 *   a writer fn-ptr at startup via `nros_platform_register_log_writer`
 *   (e.g. mps2-an385-freertos hands over its semihosting helper;
 *   another board might hand over a `configPRINTF` adapter).
 *
 *   Until a writer is registered, `nros_platform_log_write` is a
 *   no-op. This keeps the ABI total — every consumer call returns
 *   immediately on a board that hasn't wired logging.
 *
 *   ISR safety inherits from the registered writer.
 * ============================================================ */
#include <string.h>

typedef void (*nros_platform_log_writer_fn)(
    uint8_t        severity,
    const uint8_t *name_ptr, uintptr_t name_len,
    const uint8_t *msg_ptr,  uintptr_t msg_len);

typedef void (*nros_platform_log_flush_fn)(void);

/* Phase 166 — promoted from `static` to external linkage so the
 * linker dedups the storage across multiple TU compilations of
 * this file (cmake's `libnros_platform_freertos.a` + cargo's
 * `nros-board-freertos` build script both compile `platform.c`).
 * With file-static linkage each TU got its own private slot;
 * `nros_platform_register_log_writer` from one archive would
 * write its slot, and `nros_platform_log_write` from the other
 * archive would read a NULL slot. That broke the Phase 88.16.H
 * C/C++ FreeRTOS log path. Single external symbol = single slot. */
nros_platform_log_writer_fn nros_platform_freertos_log_writer = NULL;
nros_platform_log_flush_fn  nros_platform_freertos_log_flusher = NULL;

/* Board-crate hook. Pass NULL for `flusher` if the writer is fully
 * synchronous. Re-calling replaces the current writer; the swap
 * is plain pointer store — boards must call this BEFORE any task
 * starts logging. */
void nros_platform_register_log_writer(nros_platform_log_writer_fn writer,
                                       nros_platform_log_flush_fn  flusher) {
    nros_platform_freertos_log_writer  = writer;
    nros_platform_freertos_log_flusher = flusher;
}

void nros_platform_log_write(uint8_t severity,
                             const uint8_t *name_ptr, uintptr_t name_len,
                             const uint8_t *msg_ptr,  uintptr_t msg_len) {
    nros_platform_log_writer_fn writer = nros_platform_freertos_log_writer;
    if (writer == NULL) {
        return;
    }
    writer(severity, name_ptr, name_len, msg_ptr, msg_len);
}

void nros_platform_log_flush(void) {
    nros_platform_log_flush_fn flusher = nros_platform_freertos_log_flusher;
    if (flusher != NULL) {
        flusher();
    }
}

#if defined(NROS_FREERTOS_HEAP_TLSF) || !defined(NROS_FREERTOS_HEAP_3)
/* Issue 1706 -- see `nros_platform_alloc`. Through the registered writer, as
 * `nros_platform_panic` does, and without a libc formatter: the line is
 * written on the way into a halt, from whichever task asked. */
static size_t nros_freertos_append(uint8_t *buf, size_t at, size_t cap, const char *s) {
    while (*s != '\0' && at < cap) {
        buf[at++] = (uint8_t) *s++;
    }
    return at;
}

static size_t nros_freertos_append_dec(uint8_t *buf, size_t at, size_t cap, size_t v) {
    char digits[24];
    size_t n = 0;
    do {
        digits[n++] = (char) ('0' + (v % 10u));
        v /= 10u;
    } while (v != 0u && n < sizeof(digits));
    while (n > 0u && at < cap) {
        buf[at++] = (uint8_t) digits[--n];
    }
    return at;
}

#if !defined(NROS_FREERTOS_HEAP_TLSF)
static void nros_freertos_report_exhaustion(size_t request, size_t free_bytes) {
    nros_platform_log_writer_fn writer = nros_platform_freertos_log_writer;
    if (writer == NULL) {
        return;
    }
    static const uint8_t kName[] = "nros";
    uint8_t msg[200];
    const size_t cap = sizeof(msg);
    size_t at = 0;
    at = nros_freertos_append(msg, at, cap, "HEAP EXHAUSTED: request ");
    at = nros_freertos_append_dec(msg, at, cap, request);
    at = nros_freertos_append(msg, at, cap, " bytes, free ");
    at = nros_freertos_append_dec(msg, at, cap, free_bytes);
    at = nros_freertos_append(msg, at, cap, " of ");
    at = nros_freertos_append_dec(msg, at, cap, (size_t) configTOTAL_HEAP_SIZE);
    // issue 1706
    at = nros_freertos_append(msg, at, cap, " bytes -- raise NROS_MEMORY_HEAP_BYTES");
    /* Severity 4 = error, the level `nros_log` gives its own error lines. */
    writer(4, kName, sizeof(kName) - 1, msg, at);
}
#endif /* !NROS_FREERTOS_HEAP_TLSF */
#endif

#if defined(NROS_FREERTOS_HEAP_TLSF)
/* GitHub #7706 -- the refusal line, with WHICH exhaustion it is (issue
 * 1370, as Zephyr's funnel prints it): a heap too small is fixed by raising
 * it, fragmentation only postponed. The walk behind the verdict is
 * O(free blocks), which is why it runs on this path and nowhere else. */
static void nros_freertos_report_refusal(size_t request) {
    nros_platform_log_writer_fn writer = nros_platform_freertos_log_writer;
    if (writer == NULL) {
        return;
    }
    size_t largest = 0u;
    size_t total = 0u;
    const int32_t fragmented = nros_freertos_heap_classify_refusal(request, &largest, &total);
    static const uint8_t kName[] = "nros";
    uint8_t msg[240];
    const size_t cap = sizeof(msg);
    size_t at = 0;
    at = nros_freertos_append(msg, at, cap, "HEAP EXHAUSTED (");
    at = nros_freertos_append(msg, at, cap, fragmented ? "FRAGMENTED" : "TOO SMALL");
    at = nros_freertos_append(msg, at, cap, "): request ");
    at = nros_freertos_append_dec(msg, at, cap, request);
    at = nros_freertos_append(msg, at, cap, " bytes, arena ");
    at = nros_freertos_append_dec(msg, at, cap, nros_freertos_heap_capacity());
    at = nros_freertos_append(msg, at, cap, " bytes, free ");
    at = nros_freertos_append_dec(msg, at, cap, total);
    at = nros_freertos_append(msg, at, cap, " bytes, largest free block ");
    at = nros_freertos_append_dec(msg, at, cap, largest);
    at = nros_freertos_append(msg, at, cap,
                              fragmented ? " bytes -- a larger NROS_MEMORY_HEAP_BYTES only "
                                           "postpones this"
                                         : " bytes -- raise NROS_MEMORY_HEAP_BYTES");
    /* Severity 4 = error, the level `nros_log` gives its own error lines. */
    writer(4, kName, sizeof(kName) - 1, msg, at);
}
#endif

/* ---- Fatal error (phase-366 / RFC-0077) ----
 *
 * FreeRTOS's own model is application hooks — `configASSERT`,
 * `vApplicationMallocFailedHook`, `vApplicationStackOverflowHook` — and
 * nano-ros already implements two of them in `nros-board-freertos`'s
 * `freertos_hooks.c`, hardcoded. This is the same ending, reachable from the
 * ABI so C, C++ and Rust all land on it.
 *
 * Through the registered writer, not the log ABI's queueing path: this must run
 * with the scheduler suspended or from an ISR.
 *
 * Then `taskDISABLE_INTERRUPTS()` and halt. Halting rather than resetting is the
 * conservative default for a board we know nothing about; a product that wants a
 * watchdog reset overrides this symbol strongly. The board's existing hooks add
 * a `bkpt` for an attached debugger — that is board knowledge and stays there,
 * which is why this does not emit one.
 */
__attribute__((weak))
_Noreturn void nros_platform_panic(const char *msg, size_t len) {
    nros_platform_log_writer_fn writer = nros_platform_freertos_log_writer;
    if (writer != NULL) {
        static const uint8_t kName[] = "nros";
        writer(5, kName, sizeof(kName) - 1,
               (const uint8_t *) msg, (uintptr_t) (msg != NULL ? len : 0));
    }
    taskDISABLE_INTERRUPTS();
    for (;;) {
    }
}

/* Headroom for the calling task. `uxTaskGetStackHighWaterMark(NULL)` answers
 * in WORDS of free space, so scale by the stack word size to reach the ABI's
 * bytes. Gated on INCLUDE_uxTaskGetStackHighWaterMark, which FreeRTOSConfig.h
 * may leave off; the documented 0 covers that build rather than failing to
 * link. */
size_t nros_platform_task_stack_unused_bytes(void) {
#if (INCLUDE_uxTaskGetStackHighWaterMark == 1)
    return (size_t) uxTaskGetStackHighWaterMark(NULL) * sizeof(StackType_t);
#else
    return 0;
#endif
}

/* phase-436 E5: the capped query (`nros/platform.h`). `uxTaskGetStackHighWaterMark` takes no
 * limit, so this is the full query, capped. */
/* Issue 2762 -- the calling task's identity, for nros_log's per-task
 * recursion bound (`nros_platform_current_task_id`, nros/platform.h).
 * FreeRTOS: the running task's TCB handle; from an interrupt, the interrupted task's. */
uintptr_t nros_platform_current_task_id(void) {
    return (uintptr_t)xTaskGetCurrentTaskHandle();
}

size_t nros_platform_task_stack_unused_bytes_upto(size_t limit) {
    size_t unused = nros_platform_task_stack_unused_bytes();
    return unused < limit ? unused : limit;
}

/* Issue 1763 (first met in issue 1759) — `rust_eh_personality`, WEAK, for a
 * HOST image whose Rust half links no libstd.
 *
 * The sysroot `liballoc` for a Linux host triple is built for unwinding, so
 * its landing pads reference `rust_eh_personality` through a
 * `DW.ref.rust_eh_personality` data word. libstd defines that symbol. A
 * `#![no_std]` image on a Linux host does not have it: every threadx-linux Rust
 * image since issue 1759, and every C/C++ runtime staticlib that is `alloc`
 * rather than `std` since issue 1763. Without it the link fails on a symbol no
 * nano-ros source names, as phase-370 recorded on the FreeRTOS POSIX host.
 *
 * WEAK, and in the PORT, because "is libstd in this link" is a fact about the
 * final link and nothing else. It cannot be a Rust `cfg`: `nros-platform` and
 * `nros-c` carry separate `std` features, and measured on freertos-posix (its
 * staticlib `std`), a strong Rust definition gated on `not(feature = "std")`
 * collided with libstd's (`duplicate symbol: rust_eh_personality`). A weak
 * definition yields to libstd's strong one when it is there, and satisfies the
 * reference when it is not. `__linux__` only: a cross target's `core`/`alloc`
 * is built `panic = abort` and never references the symbol.
 *
 * Never CALLED. A personality routine runs only while unwinding, and nothing in
 * a nano-ros image unwinds. Every `#[panic_handler]` the tree offers diverges
 * (`nros_platform_panic`, or `panic-halt`'s park). So the empty body is exact. */
#if defined(__linux__)
void rust_eh_personality(void);
__attribute__((weak)) void rust_eh_personality(void) {
}
#endif

/* ---- Foreign-thread wake bridge (issue 2217) ----
 *
 * `<nros/platform_foreign_wake.h>`, on the POSIX port only: there a host
 * library's own threads (Cyclone's receive thread) are not FreeRTOS tasks and
 * may not enter the kernel (issue 1237: `vPortYield` asserts). The port is
 * recognised by macros only its `portmacro.h` defines, as ThreadX's hosted
 * port is (`threadx_context.h`).
 *
 * The forwarder is a task at the IDLE priority blocked in a host `poll()` on
 * an eventfd. The POSIX port counts a task blocked in a host call as running,
 * so it may only ever sit below every other task, and at the idle priority it
 * is reached as soon as the image is idle (`configIDLE_SHOULD_YIELD`). A
 * higher task made ready by the tick preempts it: the port's SIGALRM handler
 * runs on the current task's thread, interrupts the `poll()` (EINTR, retried)
 * and switches. With nothing else ready the host CPU sleeps in `poll()`. */
#if NROS_FREERTOS_POSIX_PORT
#  include <errno.h>
#  include <poll.h>
#  include <sys/eventfd.h>
#  include <unistd.h>
#  include <nros/platform_foreign_wake.h>

typedef struct {
    void (*fn)(void *);
    void *ctx;
    volatile uint8_t pending; /* set by any thread, taken by the forwarder */
} nros_foreign_slot_t;

static nros_foreign_slot_t s_foreign[NROS_PLATFORM_FOREIGN_WAKE_SLOTS];
static SemaphoreHandle_t s_foreign_lock = NULL;
static int s_foreign_fd = -1;

static void nros_foreign_forwarder(void *arg) {
    (void) arg;
    for (;;) {
        struct pollfd p = {.fd = s_foreign_fd, .events = POLLIN, .revents = 0};
        if (poll(&p, 1, -1) <= 0) {
            continue; /* EINTR: the port switched to a higher task */
        }
        uint64_t n;
        while (read(s_foreign_fd, &n, sizeof(n)) > 0) {
        }
        for (int i = 0; i < NROS_PLATFORM_FOREIGN_WAKE_SLOTS; i++) {
            if (__atomic_exchange_n(&s_foreign[i].pending, 0, __ATOMIC_ACQ_REL) == 0) {
                continue;
            }
            (void) xSemaphoreTake(s_foreign_lock, portMAX_DELAY);
            if (s_foreign[i].fn != NULL) {
                s_foreign[i].fn(s_foreign[i].ctx);
            }
            (void) xSemaphoreGive(s_foreign_lock);
        }
    }
}

static int nros_foreign_start_once(void) {
    if (s_foreign_fd >= 0) {
        return 0;
    }
    s_foreign_lock = xSemaphoreCreateMutex();
    if (s_foreign_lock == NULL) {
        return -1;
    }
    int fd = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    if (fd < 0) {
        return -1;
    }
    s_foreign_fd = fd;
    if (xTaskCreate(nros_foreign_forwarder, "nros-foreign-wake", configMINIMAL_STACK_SIZE * 4,
                    NULL, tskIDLE_PRIORITY, NULL) != pdPASS) {
        close(fd);
        s_foreign_fd = -1;
        return -1;
    }
    return 0;
}

int32_t nros_platform_foreign_wake_bind(void (*fn)(void *ctx), void *ctx) {
    if (fn == NULL || nros_foreign_start_once() != 0) {
        return -1;
    }
    (void) xSemaphoreTake(s_foreign_lock, portMAX_DELAY);
    int32_t slot = -1;
    for (int i = 0; i < NROS_PLATFORM_FOREIGN_WAKE_SLOTS; i++) {
        if (s_foreign[i].fn == NULL) {
            s_foreign[i].ctx = ctx;
            s_foreign[i].fn = fn;
            slot = i;
            break;
        }
    }
    (void) xSemaphoreGive(s_foreign_lock);
    return slot;
}

void nros_platform_foreign_wake_unbind(int32_t slot) {
    if (slot < 0 || slot >= NROS_PLATFORM_FOREIGN_WAKE_SLOTS || s_foreign_lock == NULL) {
        return;
    }
    (void) xSemaphoreTake(s_foreign_lock, portMAX_DELAY);
    s_foreign[slot].fn = NULL;
    s_foreign[slot].ctx = NULL;
    (void) xSemaphoreGive(s_foreign_lock);
}

void nros_platform_foreign_wake_post(int32_t slot) {
    if (slot < 0 || slot >= NROS_PLATFORM_FOREIGN_WAKE_SLOTS || s_foreign_fd < 0) {
        return;
    }
    __atomic_store_n(&s_foreign[slot].pending, 1, __ATOMIC_RELEASE);
    uint64_t one = 1;
    ssize_t r = write(s_foreign_fd, &one, sizeof(one));
    (void) r; /* a saturated counter already guarantees a wake */
}
#endif /* FreeRTOS POSIX port */

/* ---- Wall clock (RFC-0141) ----
 *
 * A bare-metal FreeRTOS image has no wall clock of its own, so its
 * `platform` source does not answer: 0 means "no wall clock", per the ABI.
 * The POSIX port runs on a host C library, and its `platform` is the host's
 * CLOCK_REALTIME, as on the POSIX platform port. */
#if NROS_FREERTOS_POSIX_PORT
#  include <time.h>
static bool nros_freertos_host_realtime_ns(uint64_t *out_ns) {
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return false;
    }
    /* ONE sample (issue 0532 item 5). */
    *out_ns = (uint64_t) ts.tv_sec * 1000000000ULL + (uint64_t) ts.tv_nsec;
    return true;
}
#endif

#ifndef NROS_CLOCK_SOURCE_CSV
/* The default `[knobs.clock] source = "platform"`: the port's own clock, with
 * no resolution step. The build defines NROS_CLOCK_SOURCE_CSV only for an
 * image that states another list (`nros_zephyr_build::clock_selection`). */
uint64_t nros_platform_time_now_ns(void) {
#if NROS_FREERTOS_POSIX_PORT
    uint64_t ns = 0ULL;
    return nros_freertos_host_realtime_ns(&ns) ? ns : 0ULL;
#else
    return 0ULL;
#endif
}

/* ...and the state says so: the port's own clock, never stepped; synced only
 * where the port has one. */
nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    nros_wall_clock_state_t st = {false, NROS_WALL_CLOCK_SOURCE_PLATFORM, 0u};
#if NROS_FREERTOS_POSIX_PORT
    uint64_t ns = 0ULL;
    st.synced = nros_freertos_host_realtime_ns(&ns);
#endif
    return st;
}

/* No list, nothing to resolve: the boot point the entries call is a no-op. */
void nros_platform_freertos_clock_resolve_point(void) {}

#else /* NROS_CLOCK_SOURCE_CSV */
/* RFC-0141 D1/D2 -- the image states a source list. It is resolved ONCE, at
 * an explicit boot point: the board entry calls
 * `nros_platform_freertos_clock_resolve_point` (`nros/platform_freertos.h`)
 * from the app task after it has brought the network up and registered the
 * log writer, as Zephyr resolves after its network wait:
 *   - `platform`: the host's CLOCK_REALTIME on the POSIX port; on bare metal
 *     it does NOT answer (no wall clock), so a list ending in it reaches
 *     `epoch_failure`;
 *   - `board`: the board hook, given `clock.fallback_settle_ms` to answer
 *     (`nros_clock_board__set_by__knobs_clock_source.c`, polling every 10 ms).
 * So while the board is unanswered the point blocks the app task for up to
 * the window, as Zephyr's boot resolution blocks boot. After it no read calls
 * the hook again.
 *
 * NOT lazily on the first read, as the POSIX port does: a FreeRTOS image's
 * first read comes before the network exists. A Cyclone static constructor
 * (its random-seed set-up) reads the wall clock from the entry's `.init_array`
 * walk, which runs before network init, so a lazy first read
 * spent the whole window with the network the board hook needs still down,
 * latched "unanswered", and printed the verdict before any log writer was
 * registered. Until the point, a read resolves nothing: it reads 0, the state
 * is "not synced" naming the first listed source, and no window is spent.
 *
 * The "once" is the port's critical section and a phase flag: the critical
 * section cannot be held across the window's sleeps, so it only claims the
 * resolution, and a second caller waits for the verdict. The verdict is
 * reported once through the board's log writer. */
#include <nros/clock_epoch.h>
#include <nros/clock_resolve.h>

#define NROS_FREERTOS_CLOCK_UNRESOLVED 0u
#define NROS_FREERTOS_CLOCK_RESOLVING 1u
#define NROS_FREERTOS_CLOCK_RESOLVED 2u
static uint8_t s_wall_clock_phase = NROS_FREERTOS_CLOCK_UNRESOLVED;
static uint8_t s_wall_clock_latched = NROS_CLOCK_SOURCE_NONE;

static void nros_freertos_clock_report(const char *msg, size_t len, void *ctx) {
    (void) ctx;
    nros_platform_log_writer_fn writer = nros_platform_freertos_log_writer;
    if (writer != NULL) {
        /* Severity 2 = info. No logger name: the line already says `nros:`. */
        writer(2, (const uint8_t *) "", 0, (const uint8_t *) msg, (uintptr_t) len);
    }
}

static bool nros_freertos_clock_try(uint8_t source, uint32_t settle_ms, void *ctx) {
    (void) settle_ms;
    (void) ctx;
    switch (source) {
#if NROS_FREERTOS_POSIX_PORT
    case NROS_WALL_CLOCK_SOURCE_PLATFORM: {
        uint64_t ns = 0ULL;
        return nros_freertos_host_realtime_ns(&ns);
    }
#else
    case NROS_WALL_CLOCK_SOURCE_PLATFORM: {
        /* GitHub #7062: bare-metal FreeRTOS keeps no wall clock of its own, so
         * `platform` never answers here. Say so, and what does answer. */
        static const char why[] =
            "nros: this FreeRTOS port has no platform wall clock; for epoch stamps "
            "select [knobs.clock] source = \"board\" on a board that defines "
            "nros_board_wall_clock_ns";
        nros_freertos_clock_report(why, sizeof(why) - 1, ctx);
        return false;
    }
#endif
#ifdef NROS_CLOCK_HAS_BOARD
    case NROS_WALL_CLOCK_SOURCE_BOARD:
        return nros_clock_board_try__set_by__knobs_clock_source(settle_ms);
#endif
    default:
        return false;
    }
}

/* What the boot paid for the resolution, on the image's own monotonic clock,
 * in the same words Zephyr prints: the whole of a source's settle time when it
 * never answered, so an operator sizing clock.fallback_settle_ms reads the cost
 * rather than guessing it. Formatted by hand: the bare-metal port links no
 * stdio. */
static void nros_freertos_clock_report_took(uint64_t start_ns) {
    static const char prefix[] = "nros: clock resolution took ";
    static const char suffix[] = " ms";
    char line[sizeof(prefix) - 1 + 20 + sizeof(suffix)];
    uint64_t ms = (nros_platform_clock_ns() - start_ns) / 1000000ULL;
    char digits[20];
    size_t n = 0;
    do {
        digits[n++] = (char) ('0' + (ms % 10ULL));
        ms /= 10ULL;
    } while (ms != 0ULL && n < sizeof(digits));
    size_t len = sizeof(prefix) - 1;
    memcpy(line, prefix, len);
    while (n > 0) {
        line[len++] = digits[--n];
    }
    memcpy(line + len, suffix, sizeof(suffix) - 1);
    len += sizeof(suffix) - 1;
    nros_freertos_clock_report(line, len, NULL);
}

/* Whether the boot point has resolved the list. A read never resolves. */
static bool nros_freertos_clock_resolved(void) {
    return __atomic_load_n(&s_wall_clock_phase, __ATOMIC_ACQUIRE) == NROS_FREERTOS_CLOCK_RESOLVED;
}

void nros_platform_freertos_clock_resolve_point(void) {
    if (nros_freertos_clock_resolved()) {
        return;
    }
#if (INCLUDE_xTaskGetSchedulerState == 1) || (configUSE_TIMERS == 1)
    /* The window sleeps; before the scheduler runs nothing can. */
    if (xTaskGetSchedulerState() != taskSCHEDULER_RUNNING) {
        return;
    }
#endif
    bool mine = false;
    taskENTER_CRITICAL();
    if (s_wall_clock_phase == NROS_FREERTOS_CLOCK_UNRESOLVED) {
        s_wall_clock_phase = NROS_FREERTOS_CLOCK_RESOLVING;
        mine = true;
    }
    taskEXIT_CRITICAL();
    if (mine) {
        uint8_t sources[NROS_CLOCK_MAX_SOURCES];
        nros_clock_policy_t policy;
        nros_clock_policy_from_build(&policy, sources);
        uint64_t start_ns = nros_platform_clock_ns();
        s_wall_clock_latched = nros_clock_resolve(&policy, nros_freertos_clock_try,
                                                  nros_freertos_clock_report, NULL);
        nros_freertos_clock_report_took(start_ns);
        __atomic_store_n(&s_wall_clock_phase, NROS_FREERTOS_CLOCK_RESOLVED, __ATOMIC_RELEASE);
#ifdef NROS_CLOCK_HAS_BOARD
        /* `clock.board_resync_interval_ms`: re-ask the board on its own task
         * (nothing when the interval is 0), after the verdict is published so
         * its first install meets a resolved clock. */
        nros_clock_board_resync_start__set_by__knobs_clock_source();
#endif
        return;
    }
    while (!nros_freertos_clock_resolved()) {
        nros_platform_sleep_ms(10);
    }
}

uint64_t nros_platform_time_now_ns(void) {
    if (!nros_freertos_clock_resolved()) {
        return 0ULL; /* before the boot point: no wall clock yet */
    }
#if NROS_FREERTOS_POSIX_PORT
    if (s_wall_clock_latched == NROS_WALL_CLOCK_SOURCE_PLATFORM) {
        uint64_t ns = 0ULL;
        return nros_freertos_host_realtime_ns(&ns) ? ns : 0ULL;
    }
#endif
    /* A store source (`board`), or nothing answered: the store reads 0
     * ("no wall clock") until an offset is installed. */
    return nros_clock_epoch_us() * 1000ULL;
}

nros_wall_clock_state_t nros_platform_wall_clock_state(void) {
    if (!nros_freertos_clock_resolved()) {
        /* Before the boot point: not synced, waiting on the first listed
         * source. */
        nros_wall_clock_state_t st = {false, nros_clock_first_source_from_build(), 0u};
        return st;
    }
#if NROS_FREERTOS_POSIX_PORT
    if (s_wall_clock_latched == NROS_WALL_CLOCK_SOURCE_PLATFORM) {
        nros_wall_clock_state_t st = {false, NROS_WALL_CLOCK_SOURCE_PLATFORM, 0u};
        uint64_t ns = 0ULL;
        st.synced = nros_freertos_host_realtime_ns(&ns);
        return st;
    }
#endif
    return nros_clock_epoch_state(nros_clock_first_source_from_build());
}
#endif /* NROS_CLOCK_SOURCE_CSV */
