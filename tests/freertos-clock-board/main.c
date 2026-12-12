/* RFC-0141 D1/D2 -- the FreeRTOS port's wall-clock resolution at its boot
 * point (`nros_platform_freertos_clock_resolve_point`), checked from a FreeRTOS
 * task on the POSIX port, the way a board entry calls it. One case per
 * build (CLOCK_TEST_CASE); tests/clock-board-freertos-tests.sh drives them.
 * Prints `ok`/`FAIL` lines and exits non-zero on the first failed case. */
#include <nros/platform.h>
#include <nros/platform_freertos.h>

#include <FreeRTOS.h>
#include <task.h>

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define BOARD_NS 1700000000123456789ULL

extern int hook_calls;
extern volatile int hook_network_up;
static int bad;

#define CHECK(name, cond)                                                                          \
    do {                                                                                           \
        if (cond) {                                                                                \
            printf("  ok   %s\n", name);                                                           \
        } else {                                                                                   \
            printf("  FAIL %s\n", name);                                                           \
            bad = 1;                                                                               \
        }                                                                                          \
    } while (0)

extern void nros_platform_register_log_writer(void (*writer)(uint8_t, const uint8_t*, uintptr_t,
                                                             const uint8_t*, uintptr_t),
                                              void (*flusher)(void));

/* The board's log writer: one line per record, as the boards' writers do. */
static void log_writer(uint8_t severity, const uint8_t* name, uintptr_t name_len,
                       const uint8_t* msg, uintptr_t msg_len) {
    (void)severity;
    (void)name;
    (void)name_len;
    printf("%.*s\n", (int)msg_len, (const char*)msg);
    fflush(stdout);
}

__attribute__((unused)) static uint64_t realtime_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

/* The HOST's monotonic clock. The waits are measured on it, not on the port's
 * tick clock: the hook's 200 ms is host time. The window, though, is counted
 * in ticks. The POSIX port's tick now catches up with host time (it no longer
 * runs slow under load), so N ticks span N tick periods of host time, less up
 * to one period: a window that starts partway through a tick ends on a tick
 * boundary. A window measured on the host is therefore at most one tick short,
 * never more (`TICK_NS`). */
#define TICK_NS (1000000000ULL / (uint64_t)configTICK_RATE_HZ)
static uint64_t host_mono_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

/* Reads after the verdict ask the board nothing. */
__attribute__((unused)) static void check_no_more_calls(void) {
    int calls = hook_calls;
    for (int i = 0; i < 100; i++) {
        (void)nros_platform_time_now_ns();
        (void)nros_platform_wall_clock_state();
    }
    CHECK("later reads never ask the hook again", hook_calls == calls);
}

/* A read before the boot point resolves nothing: 0, not synced, waiting on
 * the first listed source, and the hook is never asked. */
__attribute__((unused)) static void check_before_point(uint8_t first_source) {
    uint64_t t = nros_platform_time_now_ns();
    nros_wall_clock_state_t st = nros_platform_wall_clock_state();
    printf("  read before the point: %" PRIu64 ", hook asked %d times\n", t, hook_calls);
    CHECK("a read before the point reads 0", t == 0ULL);
    CHECK("...is not synced", !st.synced);
    CHECK("...names the first listed source", st.source == first_source);
    CHECK("...and never asks the hook", hook_calls == 0);
}

/* Host monotonic time when the boot point was last called. The board answers
 * inside the point, so a reading after it is that answer plus at most the host
 * time since (#6544: bounded by elapsed time, never by a fixed margin). */
static uint64_t point_start_ns;

/* A reading that is the FIRST answer, not the +1 h step, sits below half the
 * step. No elapsed time on a loaded host reaches 30 min, so this bound states
 * which side of the step a reading is on and nothing about the host (#6544). */
#define HALF_STEP_NS 1800000000000ULL

/* Call the boot point, timed on the host's monotonic clock. */
static uint64_t timed_point(void) {
    uint64_t m0 = host_mono_ns();
    point_start_ns = m0;
    nros_platform_freertos_clock_resolve_point();
    uint64_t m1 = host_mono_ns();
    printf("  the point took %" PRIu64 " ms, hook asked %d times\n",
           (uint64_t)((m1 - m0) / 1000000ULL), hook_calls);
    return m1 - m0;
}

static void clock_task(void* arg) {
    (void)arg;
#if defined(CASE_BOARD_LATE)
    /* source = board, window 1000 ms, hook answers 200 ms after its first
     * call: the point waits for it. */
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    uint64_t waited = timed_point();
    CHECK("the point waited for the board (>= 200 ms)", waited >= 200000000ULL);
    /* #6544: no upper bound. A point that never returns is killed by the
     * script's 20 s deadline (`run`), which fails the case. */
#elif defined(CASE_BOARD_NET)
    /* source = board, window 300 ms, a hook that answers only once the
     * network is up. Reads before the point find nothing; the network comes
     * up; the point installs the board's answer. */
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    vTaskDelay(pdMS_TO_TICKS(50));
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    hook_network_up = 1;
    uint64_t waited = timed_point();
    /* #6544: this upper bound IS the property (the point did not wait out
     * the window), so it stays. If it goes red under load, widen the window;
     * never drop the bound. */
    CHECK("the point did not wait out the window (< 300 ms)", waited < 300000000ULL);
#elif defined(CASE_BOARD_EARLY)
    /* The same hook; a read early, then longer than the whole window passes
     * before the network is up and the point runs: the early read spent no
     * window, so the point still installs the board's answer. */
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    uint64_t m0 = host_mono_ns();
    vTaskDelay(pdMS_TO_TICKS(600));
    while (host_mono_ns() - m0 < 600000000ULL) {
        vTaskDelay(pdMS_TO_TICKS(10));
    }
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    hook_network_up = 1;
    (void)timed_point();
#elif defined(CASE_BOARD_NEVER)
    /* source = board, window 300 ms, hook never answers, unstamped. */
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    uint64_t waited = timed_point();
    CHECK("the point waited out the 300 ms window (to within one tick)",
          waited + TICK_NS >= 300000000ULL);
    /* #6544: no upper bound. A point that never returns is killed by the
     * script's 20 s deadline (`run`), which fails the case. */
#elif defined(CASE_BOARD_RESYNC) || defined(CASE_BOARD_ONCE)
    /* source = board, a hook that answers the instant once and the instant
     * + 1 h after. RESYNC re-asks every 100 ms
     * (clock.board_resync_interval_ms); ONCE states no interval. */
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    (void)timed_point();
    uint64_t first = nros_platform_time_now_ns();
    CHECK("right after the point the reading is the first answer",
          first + 2000000ULL >= BOARD_NS && first < BOARD_NS + HALF_STEP_NS);
    uint64_t m0 = host_mono_ns();
    while (host_mono_ns() - m0 < 600000000ULL) {
        vTaskDelay(pdMS_TO_TICKS(10));
    }
#elif defined(CASE_PLATFORM_HOST) || defined(CASE_PLATFORM_NONE)
    check_before_point(NROS_WALL_CLOCK_SOURCE_BOARD);
    (void)timed_point();
#else
    /* No list: the point has nothing to resolve. */
    (void)timed_point();
#endif
    uint64_t r0 = realtime_ns();
    uint64_t t = nros_platform_time_now_ns();
    uint64_t r1 = realtime_ns();
    uint64_t h1 = host_mono_ns();
    nros_wall_clock_state_t st = nros_platform_wall_clock_state();
    printf("  read after the point: %" PRIu64 ", hook asked %d times\n", t, hook_calls);
    (void)r0;
    (void)r1;
    (void)h1; /* read only by the board-late/net/early cases */
#if defined(CASE_BOARD_LATE) || defined(CASE_BOARD_NET) || defined(CASE_BOARD_EARLY)
    /* At most the host time since the point started, plus one tick (the
     * port's tick is never ahead of host time; see TICK_NS). */
    CHECK("reading is the board's instant",
          t + 2000000ULL >= BOARD_NS && t <= BOARD_NS + (h1 - point_start_ns) + TICK_NS);
    CHECK("state: synced", st.synced);
    CHECK("state: source board", st.source == NROS_WALL_CLOCK_SOURCE_BOARD);
    CHECK("the hook was asked", hook_calls >= 1);
    check_no_more_calls();
    /* A second call of the point resolves nothing. */
    int calls = hook_calls;
    nros_platform_freertos_clock_resolve_point();
    CHECK("a second call of the point asks nothing", hook_calls == calls);
#elif defined(CASE_BOARD_RESYNC)
    /* 600 ms at a 100 ms interval: re-asked several times, so the stepped
     * answer is installed (a re-answer by the latched source is no step). */
    CHECK("the board was re-asked", hook_calls >= 3);
    /* The same 2 ms slack as every other "reads the board's instant" check: a
     * reading is the latest answer plus whole ticks since it, so a read in the
     * very tick of a re-ask truncates the answer's sub-tick part. With the
     * tick tracking host time, the 600 ms loop ends on a re-ask's tick. */
    CHECK("the reading followed the board's step (+1 h)",
          t + 2000000ULL >= BOARD_NS + 3600000000000ULL &&
              t < BOARD_NS + 3600000000000ULL + HALF_STEP_NS);
    CHECK("state: synced, board", st.synced && st.source == NROS_WALL_CLOCK_SOURCE_BOARD);
#elif defined(CASE_BOARD_ONCE)
    /* No interval: asked once at the point, so the step never arrives. */
    CHECK("the board was asked once", hook_calls == 1);
    CHECK("state: synced, board", st.synced && st.source == NROS_WALL_CLOCK_SOURCE_BOARD);
    CHECK("the reading never followed the step",
          t + 2000000ULL >= BOARD_NS && t < BOARD_NS + HALF_STEP_NS);
#elif defined(CASE_BOARD_NEVER)
    CHECK("reading is 0 (unstamped)", t == 0ULL);
    CHECK("state: not synced", !st.synced);
    CHECK("state: names board", st.source == NROS_WALL_CLOCK_SOURCE_BOARD);
    check_no_more_calls();
#elif defined(CASE_PLATFORM_HOST)
    /* freertos-posix: source = board,platform, hook never: platform answers
     * the host's CLOCK_REALTIME. */
    CHECK("reading >= CLOCK_REALTIME before", t >= r0);
    CHECK("reading <= CLOCK_REALTIME after", t <= r1);
    CHECK("state: synced", st.synced);
    CHECK("state: source platform", st.source == NROS_WALL_CLOCK_SOURCE_PLATFORM);
    check_no_more_calls();
#elif defined(CASE_PLATFORM_NONE)
    /* bare metal: source = board,platform, hook never: platform does NOT
     * answer, so epoch_failure (unstamped) applies. */
    CHECK("reading is 0 (platform has no wall clock)", t == 0ULL);
    CHECK("state: not synced", !st.synced);
    CHECK("state: names board", st.source == NROS_WALL_CLOCK_SOURCE_BOARD);
#elif defined(CASE_DEFAULT_HOST)
    /* freertos-posix, no list: the host's CLOCK_REALTIME. */
    CHECK("default reading >= CLOCK_REALTIME before", t >= r0);
    CHECK("default reading <= CLOCK_REALTIME after", t <= r1);
    CHECK("default state: synced, platform",
          st.synced && st.source == NROS_WALL_CLOCK_SOURCE_PLATFORM);
#elif defined(CASE_DEFAULT_NONE)
    /* bare metal, no list: 0, unsynced, as before the knob existed. */
    CHECK("default reading is 0", t == 0ULL);
    CHECK("default state: unsynced, platform",
          !st.synced && st.source == NROS_WALL_CLOCK_SOURCE_PLATFORM);
#else
#error "set CLOCK_TEST_CASE"
#endif
    fflush(stdout);
    exit(bad);
}

int main(void) {
    nros_platform_register_log_writer(log_writer, NULL);
    /* Before the scheduler runs, a read resolves nothing and reads 0. */
    uint64_t pre = nros_platform_time_now_ns();
    int pre_calls = hook_calls;
    printf("  pre-scheduler read %" PRIu64 ", hook asked %d times\n", pre, pre_calls);
#if defined(CASE_BOARD_LATE) || defined(CASE_BOARD_NEVER) || defined(CASE_BOARD_NET) ||            \
    defined(CASE_BOARD_EARLY)
    CHECK("a pre-scheduler read resolves nothing", pre == 0ULL && pre_calls == 0);
    /* ...and the point, which cannot sleep yet, does nothing. */
    nros_platform_freertos_clock_resolve_point();
    CHECK("a pre-scheduler point resolves nothing", hook_calls == 0);
#endif
    if (xTaskCreate(clock_task, "clock", configMINIMAL_STACK_SIZE * 8, NULL, tskIDLE_PRIORITY + 1,
                    NULL) != pdPASS) {
        fprintf(stderr, "FAIL: xTaskCreate\n");
        return 1;
    }
    vTaskStartScheduler();
    fprintf(stderr, "FAIL: scheduler exited\n");
    return 1;
}

void vApplicationMallocFailedHook(void) {
    fprintf(stderr, "FAIL: malloc failed in FreeRTOS heap\n");
    exit(1);
}
void vApplicationIdleHook(void) {}
void vApplicationTickHook(void) {}
void vApplicationStackOverflowHook(TaskHandle_t task, char* name) {
    (void)task;
    fprintf(stderr, "FAIL: stack overflow in task %s\n", name);
    exit(1);
}
void vApplicationGetIdleTaskMemory(StaticTask_t** tcb, StackType_t** stack, uint32_t* stack_size) {
    static StaticTask_t s_tcb;
    static StackType_t s_stack[configMINIMAL_STACK_SIZE];
    *tcb = &s_tcb;
    *stack = s_stack;
    *stack_size = configMINIMAL_STACK_SIZE;
}
void vApplicationGetTimerTaskMemory(StaticTask_t** tcb, StackType_t** stack, uint32_t* stack_size) {
    static StaticTask_t s_tcb;
    static StackType_t s_stack[configTIMER_TASK_STACK_DEPTH];
    *tcb = &s_tcb;
    *stack = s_stack;
    *stack_size = configTIMER_TASK_STACK_DEPTH;
}
