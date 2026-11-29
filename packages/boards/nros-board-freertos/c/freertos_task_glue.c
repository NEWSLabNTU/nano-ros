/*
 * freertos_task_glue.c — FreeRTOS kernel helpers with no network dependency.
 *
 * phase-370 W1. These three functions were part of `network_glue.c` until the
 * FreeRTOS POSIX simulator board arrived. They touch no lwIP symbol, but that
 * TU includes `lwip/init.h`, `lwip/tcpip.h`, `lwip/netif.h`, `lwip/ip4_addr.h`
 * and `lwip/sockets.h` unconditionally — reasonably, since its whole subject is
 * lwIP bring-up. A board whose network stack is the HOST kernel's has no lwIP
 * to include, and needed exactly these three.
 *
 * Split rather than copied: a second `xTaskCreate` wrapper in a second file is
 * how the stack-depth truncation this one documents would have come back in
 * only one of them. Every FreeRTOS board compiles this TU; only boards with
 * lwIP also compile `network_glue.c`.
 */

#include <stddef.h>
#include <stdint.h>

#include "FreeRTOS.h"
#include "task.h"

#include "nros_freertos_task_create.h" /* issue 2632 */

/*
 * Start the FreeRTOS scheduler.  Does not return.
 */
void nros_freertos_start_scheduler(void) {
    vTaskStartScheduler();
    /* Should never reach here */
    for (;;) {}
}

/*
 * Create a FreeRTOS task.
 * Returns 0 on success, -1 on failure.
 */
int nros_freertos_create_task(
    void (*entry)(void *),
    const char *name,
    uint32_t stack_words,
    void *arg,
    uint32_t priority)
{
    /* configSTACK_DEPTH_TYPE defaults to StackType_t (uint32_t on Cortex-M3
     * via portmacro.h). The previous (uint16_t) cast silently truncated
     * stack depths > 65535 words (>256 KB), leaving tasks with a 0-word
     * stack and a wild SP. Drop the cast — xTaskCreate accepts the full
     * uint32_t we already declared in this wrapper. */
    BaseType_t ret = NROS_FREERTOS_TASK_CREATE(entry, name, stack_words, arg,
                                 (UBaseType_t)priority, NULL);
    return (ret == pdPASS) ? 0 : -1;
}

/*
 * Issue 1598 — create a FreeRTOS task over CALLER-OWNED memory: the Rust
 * `nros::main!` entry's `SchedTaskMemory` static (stack + control-block region),
 * so a sched task's stack is `.bss` the linker prices instead of a heap_4 block.
 *
 * `tcb_bytes` is the region the entry reserved for the control block, an upper
 * bound stated in Rust (`SCHED_TASK_TCB_U64S`) because Rust cannot name a C
 * type's size. It is CHECKED here, where `sizeof(StaticTask_t)` is known: a
 * kernel whose control block outgrew the bound is refused by name rather than
 * overrunning. Returns 0 on success, -1 on refusal or failure.
 */
int nros_freertos_create_task_static(void (*entry)(void*), const char* name, void* stack,
                                     uint32_t stack_bytes, void* arg, uint32_t priority, void* tcb,
                                     uint32_t tcb_bytes) {
#if (configSUPPORT_STATIC_ALLOCATION == 1)
    if (stack == NULL || tcb == NULL || tcb_bytes < (uint32_t)sizeof(StaticTask_t) ||
        stack_bytes < (uint32_t)(configMINIMAL_STACK_SIZE * sizeof(StackType_t))) {
        return -1;
    }
    TaskHandle_t h = NROS_FREERTOS_TASK_CREATE_STATIC(entry, name, stack_bytes / (uint32_t)sizeof(StackType_t),
                                       arg, (UBaseType_t)priority, (StackType_t*)stack,
                                       (StaticTask_t*)tcb);
    return (h != NULL) ? 0 : -1;
#else
    (void)entry;
    (void)name;
    (void)stack;
    (void)stack_bytes;
    (void)arg;
    (void)priority;
    (void)tcb;
    (void)tcb_bytes;
    return -1;
#endif
}

/*
 * Set the CALLING task's priority (raw FreeRTOS units), clamped to
 * configMAX_PRIORITIES - 1 (the shared FreeRTOSConfig.h defines a live
 * configASSERT, so an out-of-range value must not reach
 * vTaskPrioritySet). Used by the multi-sched-task boot path: the boot task is
 * created at the generic app priority but then RUNS sched_tasks[0] (the
 * highest sched task), so it must assume that sched task's declared priority the
 * same way a spawned sched task is born with its own.
 */
void nros_freertos_set_current_task_priority(uint32_t priority)
{
    if (priority >= (uint32_t)configMAX_PRIORITIES) {
        priority = (uint32_t)configMAX_PRIORITIES - 1u;
    }
    vTaskPrioritySet(NULL, (UBaseType_t)priority);
}

/*
 * Issue 2016 -- the executor lock's thread identity for the Rust level
 * runner (`run_sched_tasks_entry`): the running task's handle, as the C runner's
 * `freertos_thread_id` gives it (`freertos_run_sched_tasks.c`).
 */
uintptr_t nros_freertos_current_task_id(void)
{
    return (uintptr_t)xTaskGetCurrentTaskHandle();
}

/*
 * The task census: every task the kernel holds, with its priority, printed
 * once when the image is fully up (after the last level's setup). A priority
 * plan reserves bands for threads nano-ros does not create (lwIP's
 * `tcpip_thread`, the kernel's timer service task); FreeRTOS has no procfs to
 * read them from, so the image says what is there and a test classifies each
 * task against the plan. One line per task:
 *
 *   nros: task census name=`<name>` prio=<n>
 *
 * then `nros: task census done tasks=<n>`. Without the kernel's trace
 * facility it says so instead, and the plan's foreign band stays unmeasured.
 */
extern void nros_board_freertos_console_write(const char* s);
extern void* nros_platform_alloc(size_t size);
extern void nros_platform_dealloc(void* ptr);

static const char* census_dec(uint32_t v, char* buf, size_t len) {
    size_t i = len - 1u;
    buf[i] = '\0';
    do {
        buf[--i] = (char)('0' + (v % 10u));
        v /= 10u;
    } while (v != 0u && i > 0u);
    return &buf[i];
}

void nros_board_freertos_report_task_census(void) {
#if defined(configUSE_TRACE_FACILITY) && configUSE_TRACE_FACILITY
    char nb[12];
    /* Room for tasks created between the count and the read. */
    UBaseType_t cap = uxTaskGetNumberOfTasks() + 4u;
    TaskStatus_t* st = (TaskStatus_t*)nros_platform_alloc(cap * sizeof(TaskStatus_t));
    if (st == NULL) {
        nros_board_freertos_console_write("nros: task census unavailable: no heap for it\n");
        return;
    }
    UBaseType_t n = uxTaskGetSystemState(st, cap, NULL);
    for (UBaseType_t i = 0; i < n; ++i) {
        nros_board_freertos_console_write("nros: task census name=`");
        nros_board_freertos_console_write(st[i].pcTaskName != NULL ? st[i].pcTaskName : "?");
        nros_board_freertos_console_write("` prio=");
        nros_board_freertos_console_write(
            census_dec((uint32_t)st[i].uxBasePriority, nb, sizeof(nb)));
        nros_board_freertos_console_write("\n");
    }
    nros_board_freertos_console_write("nros: task census done tasks=");
    nros_board_freertos_console_write(census_dec((uint32_t)n, nb, sizeof(nb)));
    nros_board_freertos_console_write("\n");
    nros_platform_dealloc(st);
#else
    nros_board_freertos_console_write(
        "nros: task census unavailable: configUSE_TRACE_FACILITY is 0\n");
#endif
}

/* The runner-neutral name the single-executor runner calls
 * (`nros_board_optional_hook.h`). */
void nros_board_report_task_census(void) {
    nros_board_freertos_report_task_census();
}

/*
 * phase-575 W5 -- the port's sporadic server: a `real_time` sched task's
 * budget, enforced on the task by priority, as NuttX's SCHED_SPORADIC does.
 *
 * FreeRTOS has no budget mechanism of its own, so the port builds the one the
 * sibling kernels have. A task runs at its declared priority while it has
 * used less than `budget_us` of CPU in the current `period_us` window. When it
 * reaches the budget it drops to the floor priority, below every sched task, so
 * it runs only on CPU nothing else wants; at the end of the window its budget
 * is refilled in full and its priority restored. That is the bare-metal
 * `sporadic_timer.rs` pattern (a periodic full refill), with the throttle a
 * cooperative executor cannot apply: it preempts a callback that is still
 * running. Lowering is safe where suspending would not be, with one rule: a
 * task is never lowered while it holds a mutex, any mutex (the levels'
 * executor lock, zenoh-pico's). The kernel inherits priority only when a
 * waiter blocks, so a holder lowered below a waiter that blocked earlier would
 * keep it waiting behind the floor: measured, the boot level waited 137 to
 * 550 ms on the executor lock that way, and up to 460 ms once that one lock
 * was guarded. The throttle waits for the task to let go, a tick or so.
 *
 * The CPU time is charged by the kernel's switch hooks (`traceTASK_SWITCHED_IN`
 * / `_OUT`, the family config's `NROS_FREERTOS_BUDGET_SERVER` arm), from the
 * port's monotonic clock, in nanoseconds. One software timer polls every
 * server each tick, on the timer service task (`configTIMER_TASK_PRIORITY`,
 * the plan's `reserved.foreign` band, above every sched task), so the task it
 * judges is switched out and its account is current. The cost is the tick: a
 * task can use up to one tick past its budget before it is lowered.
 *
 * When the port enforces a task's budget the runner hands it over, and the
 * executor stops enforcing a second copy (`defer_budget_to_kernel`), exactly
 * as the NuttX and Linux runners do for their kernels.
 */
#include <string.h>

#include "timers.h"

/* The priority a throttled task drops to: the plan's `throttle_floor`
 * (nros-platform-freertos/nros-platform.toml), below `pool.app`, so a
 * throttled task runs only on CPU no sched task wants. The kernel's idle task
 * shares it, and `configIDLE_SHOULD_YIELD` hands the CPU over each time the
 * throttled task is ready. A plan fact, not a knob:
 * check-sched-task-priority-plan holds this line to the band. */
#define NROS_FREERTOS_BUDGET_FLOOR_PRIORITY 0

/* How many sched tasks may carry a budget at once. A table this size costs
 * under 100 bytes a slot, and only in an image that has the server. */
#ifndef NROS_FREERTOS_MAX_BUDGET_SERVERS
#define NROS_FREERTOS_MAX_BUDGET_SERVERS 8
#endif
#if NROS_FREERTOS_MAX_BUDGET_SERVERS < 1
#error "NROS_FREERTOS_MAX_BUDGET_SERVERS must be >= 1: it sizes a C array"
#endif

/* Report every Nth throttle after the first, so the log shows a task that
 * keeps running into its budget without a line per period. */
#define NROS_FREERTOS_BUDGET_REPORT_EVERY 50u

#if defined(NROS_FREERTOS_BUDGET_SERVER) && NROS_FREERTOS_BUDGET_SERVER

extern uint64_t nros_platform_clock_ns(void);

#if !defined(configNUMBER_OF_CORES) || (configNUMBER_OF_CORES != 1)
// phase-575 W5 -- the switch hooks charge ONE running task (pxCurrentTCB).
#error "nros: the FreeRTOS budget server supports a single-core kernel only"
#endif

typedef struct {
    TaskHandle_t task;
    char name[configMAX_TASK_NAME_LEN];
    UBaseType_t priority;
    uint64_t budget_ns;
    uint64_t period_ns;
    /* The shared step's two words: the window's end, and the task's CPU time
     * the window's use is counted from (less any debt carried in). */
    uint64_t window_end_ns;
    uint64_t run_at_window_ns;
    /* The task's CPU time, charged at each switch out, and when it last
     * switched in while `on_cpu`. Written in the kernel's switch (interrupts
     * masked), read by the poll in a critical section. */
    uint64_t run_ns;
    uint64_t in_at_ns;
    uint8_t on_cpu;
    /* Mutexes the task held when it last switched out. */
    unsigned long mutexes_held;
    uint32_t throttles;
    uint8_t throttled;
    /* The task's level, for its budget events and overrun reports;
     * NROS_FREERTOS_BUDGET_NO_LEVEL when the runner has no levels. */
    uint32_t level;
} nros_freertos_budget_server_t;

static nros_freertos_budget_server_t g_budget[NROS_FREERTOS_MAX_BUDGET_SERVERS];
/* Written by registration (task context, before the slot is published) and
 * read by the poll (the timer task). A slot is filled before the count moves
 * past it, and the count never falls. */
static volatile UBaseType_t g_budget_n;
static StaticTimer_t g_budget_timer_storage;
static TimerHandle_t g_budget_timer;

/* A console line assembled whole and written in ONE call. The poll runs on
 * the timer task, above every sched task, so a line written in pieces by a
 * lower task gets the poll's line spliced into its middle (measured: the boot
 * marker came out as "sched_task=`cappednros: budget exhausted ..."). */
typedef struct {
    char buf[192];
    size_t len;
} budget_line_t;

static void line_put(budget_line_t* l, const char* t) {
    while (*t != '\0' && l->len + 1u < sizeof(l->buf)) {
        l->buf[l->len++] = *t++;
    }
    l->buf[l->len] = '\0';
}

static void line_dec(budget_line_t* l, uint32_t v) {
    char nb[12];
    line_put(l, census_dec(v, nb, sizeof(nb)));
}

static void budget_report(const nros_freertos_budget_server_t* s, const char* what,
                          uint64_t used_ns) {
    budget_line_t l = {.len = 0};
    line_put(&l, "nros: budget ");
    line_put(&l, what);
    line_put(&l, " sched_task=`");
    line_put(&l, s->name);
    line_put(&l, "` used=");
    line_dec(&l, (uint32_t)(used_ns / 1000u));
    line_put(&l, "us of ");
    line_dec(&l, (uint32_t)(s->budget_ns / 1000u));
    line_put(&l, "us per ");
    line_dec(&l, (uint32_t)(s->period_ns / 1000u));
    line_put(&l, "us, priority ");
    line_dec(&l, (uint32_t)s->priority);
    line_put(&l, " -> ");
    line_dec(&l, (uint32_t)NROS_FREERTOS_BUDGET_FLOOR_PRIORITY);
    line_put(&l, " until the period refills it, throttles=");
    line_dec(&l, s->throttles);
    line_put(&l, "\n");
    nros_board_freertos_console_write(l.buf);
}

/* The kernel's switch hooks (the family config's traceTASK_SWITCHED_IN/_OUT):
 * charge the outgoing task's slice to its account, if it has one. Called with
 * the scheduler's interrupts masked, on whatever task is switching. */
void nros_freertos_budget_switched_in(void) {
    const TaskHandle_t t = xTaskGetCurrentTaskHandle();
    const UBaseType_t n = g_budget_n;
    for (UBaseType_t i = 0; i < n; ++i) {
        if (g_budget[i].task == t) {
            g_budget[i].in_at_ns = nros_platform_clock_ns();
            g_budget[i].on_cpu = 1u;
            return;
        }
    }
}

void nros_freertos_budget_switched_out(unsigned long mutexes_held) {
    const TaskHandle_t t = xTaskGetCurrentTaskHandle();
    const UBaseType_t n = g_budget_n;
    for (UBaseType_t i = 0; i < n; ++i) {
        if (g_budget[i].task == t && g_budget[i].on_cpu) {
            g_budget[i].run_ns += nros_platform_clock_ns() - g_budget[i].in_at_ns;
            g_budget[i].on_cpu = 0u;
            g_budget[i].mutexes_held = mutexes_held;
            return;
        }
    }
}

/* `s`'s CPU time so far, its current slice included. */
static uint64_t budget_run_ns(const nros_freertos_budget_server_t* s) {
    taskENTER_CRITICAL();
    uint64_t run = s->run_ns;
    if (s->on_cpu) {
        run += nros_platform_clock_ns() - s->in_at_ns;
    }
    taskEXIT_CRITICAL();
    return run;
}

/* The poll, on the timer service task, every tick. */
/* The shared decision (nros-platform `board/budget.rs`, unit-tested on the
 * host): throttle, restore, or keep, with a mutex holder's throttle deferred
 * and an overrun carried as debt into the next window. */
/* RFC-0142 D1 -- the executor's (nros-node): the budget events 30 and 31 into
 * the trace, and the overrun into the level's one violation path, which its
 * next pass records. Both are lock-free and safe from the timer task. */
extern void nros_trace_sched_event(uint32_t id, uint32_t task);
extern void nros_sched_budget_overrun(uint32_t level, uint32_t measured_us, uint32_t budget_us);
#define NROS_TRACE_BUDGET_EXHAUSTED 30u
#define NROS_TRACE_BUDGET_REPLENISHED 31u
#define NROS_FREERTOS_BUDGET_NO_LEVEL 0xFFu

extern uint8_t nros_sched_budget_step(uint64_t* window_end_ns, uint64_t* base_ns, uint64_t now_ns,
                                      uint64_t run_ns, uint64_t mutexes_held, uint8_t throttled,
                                      uint64_t budget_ns, uint64_t period_ns);

static void budget_poll(TimerHandle_t timer) {
    (void)timer;
    const uint64_t now = nros_platform_clock_ns();
    const UBaseType_t n = g_budget_n;
    for (UBaseType_t i = 0; i < n; ++i) {
        nros_freertos_budget_server_t* s = &g_budget[i];
        const uint64_t run = budget_run_ns(s);
        /* The task is switched out while the poll runs, so its held-mutex
         * count, taken at its last switch out, is current. */
        const uint8_t action = nros_sched_budget_step(&s->window_end_ns, &s->run_at_window_ns, now,
                                                      run, (uint64_t)s->mutexes_held, s->throttled,
                                                      s->budget_ns, s->period_ns);
        if (action == 1u) {
            vTaskPrioritySet(s->task, (UBaseType_t)NROS_FREERTOS_BUDGET_FLOOR_PRIORITY);
            s->throttled = 1;
            s->throttles += 1u;
            const uint64_t used_ns = run - s->run_at_window_ns;
            if (s->level != NROS_FREERTOS_BUDGET_NO_LEVEL) {
                nros_trace_sched_event(NROS_TRACE_BUDGET_EXHAUSTED, s->level);
                nros_sched_budget_overrun(s->level, (uint32_t)(used_ns / 1000u),
                                          (uint32_t)(s->budget_ns / 1000u));
            }
            if (s->throttles == 1u || (s->throttles % NROS_FREERTOS_BUDGET_REPORT_EVERY) == 0u) {
                budget_report(s, "exhausted", used_ns);
            }
        } else if (action == 2u) {
            vTaskPrioritySet(s->task, s->priority);
            s->throttled = 0;
            if (s->level != NROS_FREERTOS_BUDGET_NO_LEVEL) {
                nros_trace_sched_event(NROS_TRACE_BUDGET_REPLENISHED, s->level);
            }
        }
    }
}

int nros_freertos_apply_current_budget(const char* name, const char* sched_task_class,
                                       uint64_t budget_us, uint64_t period_us, uint32_t level) {
    if (sched_task_class == NULL || strcmp(sched_task_class, "real_time") != 0 || budget_us == 0u ||
        period_us == 0u) {
        return 0;
    }
    const char* who = (name != NULL) ? name : "?";
    const UBaseType_t prio = uxTaskPriorityGet(NULL);
    const char* refusal = NULL;
    if (budget_us >= period_us) {
        refusal = "its budget is not less than its period, so there is nothing to throttle";
    } else if (prio <= (UBaseType_t)NROS_FREERTOS_BUDGET_FLOOR_PRIORITY) {
        refusal = "it already runs at the floor priority a throttle lowers it to";
    } else if (g_budget_n >= (UBaseType_t)NROS_FREERTOS_MAX_BUDGET_SERVERS) {
        refusal = "every server slot is taken (raise NROS_FREERTOS_MAX_BUDGET_SERVERS)";
    }
    if (refusal == NULL && g_budget_timer == NULL) {
        g_budget_timer = xTimerCreateStatic("nros_budget", (TickType_t)1, pdTRUE, NULL, budget_poll,
                                            &g_budget_timer_storage);
        if (g_budget_timer == NULL || xTimerStart(g_budget_timer, 0) != pdPASS) {
            g_budget_timer = NULL;
            refusal = "the poll timer could not be started";
        }
    }
    if (refusal != NULL) {
        budget_line_t l = {.len = 0};
        line_put(&l, "nros: budget NOT enforced by the PORT sched_task=`");
        line_put(&l, who);
        line_put(&l, "`: ");
        line_put(&l, refusal);
        line_put(&l, " (the executor's cooperative budget remains)\n");
        nros_board_freertos_console_write(l.buf);
        return 0;
    }

    nros_freertos_budget_server_t* s = &g_budget[g_budget_n];
    s->task = xTaskGetCurrentTaskHandle();
    strncpy(s->name, who, sizeof(s->name) - 1u);
    s->name[sizeof(s->name) - 1u] = '\0';
    s->priority = prio;
    s->budget_ns = budget_us * 1000u;
    s->period_ns = period_us * 1000u;
    s->run_ns = 0u;
    s->in_at_ns = nros_platform_clock_ns();
    s->on_cpu = 1u; /* registered on the task itself, which is running */
    s->mutexes_held = 0u;
    s->level = level;
    s->run_at_window_ns = 0u;
    s->window_end_ns = s->in_at_ns + s->period_ns;
    s->throttles = 0u;
    s->throttled = 0u;
    /* Said before the slot is published, so the poll has nothing of this
     * task's to print yet. */
    budget_line_t l = {.len = 0};
    line_put(&l, "nros: budget set sched_task=`");
    line_put(&l, who);
    line_put(&l, "` ");
    line_dec(&l, (uint32_t)budget_us);
    line_put(&l, "us/");
    line_dec(&l, (uint32_t)period_us);
    line_put(&l, "us enforced by the PORT, priority ");
    line_dec(&l, (uint32_t)prio);
    line_put(&l, " with floor ");
    line_dec(&l, (uint32_t)NROS_FREERTOS_BUDGET_FLOOR_PRIORITY);
    line_put(&l, "\n");
    nros_board_freertos_console_write(l.buf);

    taskENTER_CRITICAL();
    g_budget_n = g_budget_n + 1u;
    taskEXIT_CRITICAL();
    return 1;
}

#else /* !NROS_FREERTOS_BUDGET_SERVER */

int nros_freertos_apply_current_budget(const char* name, const char* sched_task_class,
                                       uint64_t budget_us, uint64_t period_us, uint32_t level) {
    (void)level;
    if (sched_task_class == NULL || strcmp(sched_task_class, "real_time") != 0 || budget_us == 0u ||
        period_us == 0u) {
        return 0;
    }
    /* Fail-loud (RFC-0052): the task declared a budget the port cannot hold,
     * because this image was built without the server's kernel input. */
    nros_board_freertos_console_write("nros: budget NOT enforced by the PORT sched_task=`");
    nros_board_freertos_console_write((name != NULL) ? name : "?");
    nros_board_freertos_console_write("`: this image was built without NROS_FREERTOS_BUDGET_SERVER "
                                      "(the executor's cooperative budget remains)\n");
    return 0;
}

#endif /* NROS_FREERTOS_BUDGET_SERVER */
