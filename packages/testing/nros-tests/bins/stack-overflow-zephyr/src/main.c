/* #6484 -- a thread that overflows its stack must be a fatal error that names
 * the thread, never silent corruption. The nros module turns the guard on for
 * every image; this image overflows one thread on purpose.
 *
 * `overflower` recurses with 128-byte frames on a 2 KiB stack. Each frame
 * yields, so a context switch runs the stack sentinel's check promptly on an
 * arch with no hardware guard; with the hardware guard the access that crosses
 * into the guard region faults at once. Either way the fatal report names the
 * thread. `stack-overflow: survived` must never print. */
#include <stddef.h>
#include <zephyr/kernel.h>
#include <zephyr/sys/printk.h>

#define OVERFLOW_STACK_BYTES 2048

K_THREAD_STACK_DEFINE(overflow_stack, OVERFLOW_STACK_BYTES);
static struct k_thread overflow_thread;
static volatile int deepest;

static int __attribute__((noinline)) dig(int n) {
    volatile char frame[128];
    /* EVERY byte: the sentinel is one word at the stack's low end, and a frame
     * that writes only some of its bytes can step over it and corrupt what lies
     * below unseen (the hole tests/log_sink_small_stack.rs records). Writing
     * the whole frame is how a real deep call chain overflows. */
    for (size_t i = 0; i < sizeof(frame); i++) {
        frame[i] = (char)n;
    }
    deepest = n;
    k_yield();
    /* Not a tail call: the frame must stay live below the next one. */
    return dig(n + 1) + frame[0] + frame[sizeof(frame) - 1];
}

static void overflower(void* a, void* b, void* c) {
    ARG_UNUSED(a);
    ARG_UNUSED(b);
    ARG_UNUSED(c);
    printk("stack-overflow: digging\n");
    (void)dig(0);
}

int main(void) {
    printk("stack-overflow: guard=%s\n", IS_ENABLED(CONFIG_HW_STACK_PROTECTION) ? "hardware"
                                         : IS_ENABLED(CONFIG_STACK_SENTINEL)    ? "sentinel"
                                                                                : "none");
    k_tid_t t = k_thread_create(&overflow_thread, overflow_stack, OVERFLOW_STACK_BYTES, overflower,
                                NULL, NULL, NULL, K_PRIO_PREEMPT(5), 0, K_FOREVER);
    k_thread_name_set(t, "overflower");
    k_thread_start(t);
    (void)k_thread_join(t, K_SECONDS(10));
    printk("stack-overflow: survived at depth %d\n", deepest);
    return 0;
}
