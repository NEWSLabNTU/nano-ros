/*
 * Issue #6199 -- a periodic thread-statistics report, the knob
 * `zephyr.thread_stats_period_ms` (CONFIG_NROS_ZEPHYR_THREAD_STATS_PERIOD_MS).
 *
 * Carried over from the Autoware Safety Island port, where it was written for
 * the real-time evaluation's FVP lane; the island's own copy is retired.
 *
 * This exists because Zephyr's own CONFIG_THREAD_ANALYZER_AUTO cannot be used
 * here. Its worker is
 *
 *     for (;;) { thread_analyzer_print(); k_sleep(K_SECONDS(INTERVAL)); }
 *
 * behind a K_THREAD_DEFINE with a ZERO start delay, so the first dump always
 * runs during boot no matter how the interval is set. On this application that
 * dump -- which walks every thread and printks a block each -- pushes network
 * initialisation past an internal timeout: the DDS loopback test fails with
 * `nros::init failed: -100`, where the identical image without the analyzer
 * passes in 12.187 s. Intervals of 5 s and 20 s fail identically, which is the
 * signature that the interval is not what matters.
 *
 * The fix is the start delay upstream lacks. CONFIG_THREAD_ANALYZER stays on
 * (it provides thread_analyzer_print()), CONFIG_THREAD_ANALYZER_AUTO stays off,
 * and this thread does the printing after init has settled.
 *
 * Self-registering: K_THREAD_DEFINE needs no call from main() or from any test,
 * so every image that sets the knob gets the same reporting with no entry point
 * to modify.
 *
 * The report is Zephyr's own `thread_analyzer_print()` block, one line per
 * thread (name, stack unused / usage / size and percentage, CPU), printed by
 * printk when CONFIG_THREAD_ANALYZER_USE_PRINTK is on. This file adds only
 * the schedule: a start delay, a period and a report cap.
 */

#include <zephyr/kernel.h>
#include <zephyr/debug/thread_analyzer.h>

/* Low enough that reporting never preempts real work; the analyzer walks the
 * thread list and printks, which is not something to do at an interesting
 * priority.
 */
#define NROS_THREAD_STATS_PRIO K_LOWEST_APPLICATION_THREAD_PRIO

static void nros_thread_stats_fn(void *a, void *b, void *c)
{
	ARG_UNUSED(a);
	ARG_UNUSED(b);
	ARG_UNUSED(c);

	unsigned int emitted = 0;

	for (;;) {
		/* Sleep FIRST. Combined with the start delay below this is
		 * belt-and-braces: even if the delay were ever set to 0, no
		 * dump would land during initialisation.
		 */
		k_sleep(K_MSEC(CONFIG_NROS_ZEPHYR_THREAD_STATS_PERIOD_MS));
		thread_analyzer_print();

		/* Bound the output. Under the FVP the model fast-forwards
		 * through WFI, so once the workload finishes and everything
		 * idles, guest time races ahead of host time -- an uncapped
		 * reporter emitted 2000 blocks (104k lines) in a 130 s host
		 * run, which is unusable as a CI artifact. Zero means no cap.
		 */
		emitted++;
		if (CONFIG_NROS_ZEPHYR_THREAD_STATS_MAX_REPORTS != 0 &&
		    emitted >= CONFIG_NROS_ZEPHYR_THREAD_STATS_MAX_REPORTS) {
			return;
		}
	}
}

K_THREAD_DEFINE(nros_thread_stats,
		CONFIG_NROS_ZEPHYR_THREAD_STATS_STACK_BYTES,
		nros_thread_stats_fn,
		NULL, NULL, NULL,
		NROS_THREAD_STATS_PRIO,
		0,
		CONFIG_NROS_ZEPHYR_THREAD_STATS_START_DELAY_MS);
