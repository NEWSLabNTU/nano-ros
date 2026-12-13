/*
 * The timing suite, Zephyr on Cortex-M (#6328, slice E1; RFC-0151 D9).
 *
 * One benchmark per kernel overhead the response-time analysis charges. Each
 * prints its result twice: as prose for a human and as an `NROS_TIMING_V1`
 * line for `scripts/bench/timing-log-to-profile.py`, which turns a run on the
 * board into the board's measured timing profile.
 *
 * Times are cycles of the DWT cycle counter (ARMv7-M and ARMv8-M Mainline).
 * Each term is an UPPER BOUND on its mechanism, measured from the
 * application, and some include part of another's work (a semaphore give
 * includes the reschedule decision; a yield includes a context switch on
 * Cortex-M, where every swap goes through PendSV). Their sum over-charges,
 * which errs toward "unschedulable" and never toward "schedulable". The read
 * of the counter itself is inside every sample and is not subtracted, for
 * the same reason.
 *
 * Every sample is kept, cold ones included: on a part that executes from
 * flash through a cache, the first iterations miss, and that miss is a cost
 * the deployment can meet.
 *
 * A dead counter (QEMU does not implement DWT cycle counting) reports
 * `counter_valid 0` and NO terms: zero is the most optimistic value an
 * overhead can take, so a counter that never advanced must not read as
 * "free". The writer refuses such a run.
 */

#include <zephyr/irq.h>
#include <zephyr/kernel.h>
#include <zephyr/sys/printk.h>
#include <zephyr/version.h>

#define MARKER "NROS_TIMING_V1"

#ifndef TIMING_ITERATIONS
#define TIMING_ITERATIONS 1000
#endif
#ifndef TIMING_IRQ
#error "TIMING_IRQ: an interrupt line no driver uses (set by CMakeLists.txt)"
#endif
/* How long the tick handler is sampled, in milliseconds. */
#ifndef TIMING_TICK_WINDOW_MS
#define TIMING_TICK_WINDOW_MS 2000
#endif

/* The DWT, by address: the same on ARMv7-M and ARMv8-M Mainline, and so on
 * every Cortex-M this suite runs on, without a CMSIS header per part. */
#define DEMCR (*(volatile uint32_t *)0xE000EDFCu)
#define DEMCR_TRCENA (1u << 24)
#define DWT_CTRL (*(volatile uint32_t *)0xE0001000u)
#define DWT_CTRL_CYCCNTENA (1u << 0)
#define DWT_CYCCNT (*(volatile uint32_t *)0xE0001004u)
#define NVIC_ISPR ((volatile uint32_t *)0xE000E200u)

static inline uint32_t cyc(void)
{
    return DWT_CYCCNT;
}

struct stat {
    uint32_t min;
    uint32_t max;
    uint32_t n;
};

static void stat_init(struct stat *s)
{
    s->min = UINT32_MAX;
    s->max = 0;
    s->n = 0;
}

static void stat_add(struct stat *s, uint32_t v)
{
    if (v < s->min) {
        s->min = v;
    }
    if (v > s->max) {
        s->max = v;
    }
    s->n++;
}

static void report(const char *term, const char *what, const struct stat *s)
{
    printk("%s: %s: min %u, max %u cycles over %u runs\n", term, what, s->min, s->max, s->n);
    printk("%s\tterm\t%s\t%u\t%u\t%u\n", MARKER, term, s->min, s->max, s->n);
}

/* ---- release: an event makes a waiting thread ready ------------------- */

K_SEM_DEFINE(release_go, 0, 1);
K_SEM_DEFINE(release_ack, 0, 1);

/* Below main, so a give readies it without preempting main. */
static void release_waiter(void *a, void *b, void *c)
{
    ARG_UNUSED(a);
    ARG_UNUSED(b);
    ARG_UNUSED(c);
    for (;;) {
        /* Bounded waits, re-tested: its contract is to wait for ever. */
        if (k_sem_take(&release_go, K_MSEC(100)) == 0) {
            k_sem_give(&release_ack);
        }
    }
}
K_THREAD_DEFINE(release_tid, 1024, release_waiter, NULL, NULL, NULL, 5, 0, 0);

static void bench_release(void)
{
    struct stat s;
    stat_init(&s);
    for (int i = 0; i < TIMING_ITERATIONS; i++) {
        uint32_t t0 = cyc();
        k_sem_give(&release_go);
        uint32_t t1 = cyc();
        stat_add(&s, t1 - t0);
        /* main blocks; the waiter runs, takes, acks. */
        if (k_sem_take(&release_ack, K_SECONDS(1)) != 0) {
            printk("release: the waiter never acknowledged; refusing the term\n");
            return;
        }
    }
    report("release", "a semaphore give readying a lower-priority waiter", &s);
}

/* ---- scheduling: one decision, nothing else to run -------------------- */

static void bench_scheduling(void)
{
    struct stat s;
    stat_init(&s);
    for (int i = 0; i < TIMING_ITERATIONS; i++) {
        uint32_t t0 = cyc();
        k_yield();
        uint32_t t1 = cyc();
        stat_add(&s, t1 - t0);
    }
    report("scheduling", "a yield with no other thread ready at its priority", &s);
}

/* ---- context switch: a hand-off between two threads ------------------- */

static volatile uint32_t cs_stamp;
/* A stamp waiting to be read: a flag, not a sentinel stamp value, because
 * the counter can read any value, zero included. */
static volatile int cs_armed;
static volatile int cs_run;
static struct stat cs_stat;

/* At main's priority: each yield hands the CPU to the other. */
static void cs_partner(void *a, void *b, void *c)
{
    ARG_UNUSED(a);
    ARG_UNUSED(b);
    ARG_UNUSED(c);
    for (;;) {
        if (cs_run) {
            uint32_t now = cyc();
            if (cs_armed) {
                stat_add(&cs_stat, now - cs_stamp);
                cs_armed = 0;
            }
        }
        k_yield();
    }
}
K_THREAD_STACK_DEFINE(cs_stack, 1024);
static struct k_thread cs_thread;

static void bench_context_switch(void)
{
    stat_init(&cs_stat);
    /* Created here, at main's priority, and gone after: alive during the
     * scheduling bench, it would turn each of that bench's yields into a
     * switch. */
    k_tid_t tid = k_thread_create(&cs_thread, cs_stack, K_THREAD_STACK_SIZEOF(cs_stack),
                                  cs_partner, NULL, NULL, NULL,
                                  k_thread_priority_get(k_current_get()), 0, K_NO_WAIT);
    cs_run = 1;
    while (cs_stat.n < TIMING_ITERATIONS) {
        cs_stamp = cyc();
        cs_armed = 1;
        k_yield();
    }
    cs_run = 0;
    k_thread_abort(tid);
    report("context_switch", "a yield handing over to another thread at its priority",
           &cs_stat);
}

/* ---- interrupt: entry and exit, around an empty handler ---------------- */

static volatile uint32_t isr_seen;

static void bench_isr(const void *arg)
{
    ARG_UNUSED(arg);
    isr_seen = 1;
}

static void bench_interrupt(void)
{
    struct stat s;
    stat_init(&s);
    IRQ_CONNECT(TIMING_IRQ, 0, bench_isr, NULL, 0);
    irq_enable(TIMING_IRQ);
    for (int i = 0; i < TIMING_ITERATIONS; i++) {
        isr_seen = 0;
        uint32_t t0 = cyc();
        NVIC_ISPR[TIMING_IRQ / 32] = 1u << (TIMING_IRQ % 32);
        __asm__ volatile("dsb\n\tisb" ::: "memory");
        uint32_t t1 = cyc();
        if (!isr_seen) {
            printk("interrupt: line %d never fired; refusing the term\n", TIMING_IRQ);
            irq_disable(TIMING_IRQ);
            return;
        }
        stat_add(&s, t1 - t0);
    }
    irq_disable(TIMING_IRQ);
    report("interrupt", "pending an interrupt to an empty handler and back", &s);
}

/* ---- tick handler: the gap the tick leaves in a tight loop ------------- */

static void bench_tick_handler(void)
{
    struct stat s;
    stat_init(&s);
    /* The loop's own step, with nothing interrupting it. */
    uint32_t step = UINT32_MAX;
    for (int i = 0; i < 1000; i++) {
        uint32_t a = cyc();
        uint32_t b = cyc();
        if (b - a < step) {
            step = b - a;
        }
    }
    uint32_t threshold = step * 8 + 16;
    int64_t until = k_uptime_get() + TIMING_TICK_WINDOW_MS;
    uint32_t prev = cyc();
    while (k_uptime_get() < until) {
        uint32_t now = cyc();
        if (now - prev > threshold) {
            stat_add(&s, now - prev);
        }
        prev = now;
    }
    if (s.n == 0) {
        printk("tick_handler: no tick seen in %d ms; refusing the term\n", TIMING_TICK_WINDOW_MS);
        return;
    }
    report("tick_handler", "the longest gap a tick leaves in a tight loop", &s);
}

/* ---- conditions -------------------------------------------------------- */

/* The CPU clock, measured: DWT cycles over one second of kernel uptime. */
static uint32_t measure_clock_hz(void)
{
    int64_t start = k_uptime_get();
    while (k_uptime_get() == start) {
    }
    start = k_uptime_get();
    uint32_t c0 = cyc();
    while (k_uptime_get() < start + 1000) {
    }
    uint32_t c1 = cyc();
    return c1 - c0;
}

int main(void)
{
    DEMCR |= DEMCR_TRCENA;
    DWT_CYCCNT = 0;
    DWT_CTRL |= DWT_CTRL_CYCCNTENA;

    uint32_t a = cyc();
    k_busy_wait(1000);
    uint32_t b = cyc();
    int valid = b != a;

    printk("nano-ros timing suite: %s on %s, %d iterations per term\n", KERNEL_VERSION_STRING,
           CONFIG_SOC, TIMING_ITERATIONS);
    printk("%s\tcondition\tcpu\t%s\n", MARKER, CONFIG_SOC);
    printk("%s\tcondition\tkernel\tZephyr %s, CONFIG_SYS_CLOCK_TICKS_PER_SEC=%d\n", MARKER,
           KERNEL_VERSION_STRING, CONFIG_SYS_CLOCK_TICKS_PER_SEC);
    printk("%s\tcondition\ttick_us\t%d\n", MARKER, 1000000 / CONFIG_SYS_CLOCK_TICKS_PER_SEC);
    printk("%s\tcondition\tcounter_valid\t%d\n", MARKER, valid);
    if (!valid) {
        printk("the DWT cycle counter did not advance (an emulator?): no term is measured\n");
        printk("nano-ros timing suite: refused\n");
        return 0;
    }
    printk("%s\tcondition\tclock_hz\t%u\n", MARKER, measure_clock_hz());

    bench_release();
    bench_scheduling();
    bench_context_switch();
    bench_interrupt();
    bench_tick_handler();
    printk("nano-ros timing suite: done\n");
    return 0;
}
