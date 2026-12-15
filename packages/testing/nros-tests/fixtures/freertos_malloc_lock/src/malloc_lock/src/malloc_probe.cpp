// GitHub 6730 -- no task runs inside another task's malloc on FreeRTOS.
//
// newlib's default malloc lock does nothing, so on a board that does not
// replace it, a task that preempts another inside malloc finds the free lists
// half updated. A race shows that only now and then. This probe does not race:
// newlib's malloc calls `_sbrk` with the lock held whenever it needs more
// memory, and the probe's `_sbrk` wakes a higher-priority task there.
//
//   locked    the lock the image links. The task must wait until malloc has
//             returned.
//   bypassed  the negative control: the lock is skipped, and the task must run
//             inside malloc. If it does not, the first phase proves nothing.
//
// Each line is `MALLOC_PROBE <phase> <name>=<value>`;
// `tests/freertos_malloc_lock.rs` holds the expectations.

#if !__has_include(<FreeRTOS.h>)
// The host census also compiles this program. There is nothing to probe there.
int main() { return 0; }
#else

#include <cstddef>
#include <cstdio>
#include <cstdlib>

#include <FreeRTOS.h>
#include <semphr.h>
#include <task.h>

struct _reent;

namespace {

SemaphoreHandle_t g_wake = nullptr;

volatile bool g_bypass = false;
volatile bool g_armed = false;
volatile bool g_in_malloc = false;

volatile unsigned g_fired = 0;         // `_sbrk` reached while armed
volatile unsigned g_ran = 0;           // the higher-priority task ran
volatile unsigned g_ran_in_malloc = 0; // ... while the other was in malloc

// It only records. Calling malloc here would corrupt the heap in the control
// phase, and the image might then die before it reports.
void intruder(void*) {
    for (;;) {
        if (xSemaphoreTake(g_wake, pdMS_TO_TICKS(1000)) == pdTRUE) {
            if (g_in_malloc) {
                g_ran_in_malloc = g_ran_in_malloc + 1;
            }
            g_ran = g_ran + 1;
        }
    }
}

void run_phase(const char* phase) {
    g_fired = 0;
    g_ran = 0;
    g_ran_in_malloc = 0;

    // Grow the request until newlib has to ask `_sbrk`. Nothing is freed, so
    // the second phase has to ask again.
    g_armed = true;
    bool allocated = true;
    for (size_t size = 64; g_armed && allocated; size *= 2) {
        void* volatile block = std::malloc(size);
        allocated = block != nullptr;
    }
    g_armed = false;
    // Long enough for a wake that was held back to be delivered.
    vTaskDelay(pdMS_TO_TICKS(50));

    const unsigned fired = g_fired;
    const unsigned ran = g_ran;
    const unsigned ran_in_malloc = g_ran_in_malloc;
    std::printf("MALLOC_PROBE %s fired=%u\n", phase, fired);
    std::printf("MALLOC_PROBE %s ran=%u\n", phase, ran);
    std::printf("MALLOC_PROBE %s ran_in_malloc=%u\n", phase, ran_in_malloc);
}

} // namespace

extern "C" void* __real__sbrk(ptrdiff_t incr);
extern "C" void* __wrap__sbrk(ptrdiff_t incr) {
    if (g_armed) {
        g_armed = false;
        g_fired = g_fired + 1;
        g_in_malloc = true;
        xSemaphoreGive(g_wake); // switches here, unless the lock forbids it
        g_in_malloc = false;
    }
    return __real__sbrk(incr);
}

extern "C" void __real___malloc_lock(struct _reent* reent);
extern "C" void __wrap___malloc_lock(struct _reent* reent) {
    if (!g_bypass) {
        __real___malloc_lock(reent);
    }
}

extern "C" void __real___malloc_unlock(struct _reent* reent);
extern "C" void __wrap___malloc_unlock(struct _reent* reent) {
    if (!g_bypass) {
        __real___malloc_unlock(reent);
    }
}

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
    std::printf("MALLOC_PROBE start\n");

    g_wake = xSemaphoreCreateBinary();
    const UBaseType_t above = uxTaskPriorityGet(nullptr) + 1;
    if (g_wake == nullptr || above >= configMAX_PRIORITIES ||
        xTaskCreate(intruder, "intruder", configMINIMAL_STACK_SIZE * 2, nullptr, above, nullptr) !=
            pdPASS) {
        std::printf("MALLOC_PROBE setup failed\n");
        return 1;
    }

    run_phase("locked");
    g_bypass = true;
    run_phase("bypassed");
    g_bypass = false;

    std::printf("MALLOC_PROBE done\n");
    return 0;
}

#endif // FreeRTOS.h
