#!/usr/bin/env bash
# scripts/zephyr/sentinel-log-panic-patch.sh
#
# GitHub #6829 -- a stack overflow the stack sentinel catches must reach the
# console on an SMP image with deferred logging, instead of hanging it in
# silence.
#
# On Cortex-A the sentinel (CONFIG_STACK_SENTINEL) is Zephyr's only overflow
# detector: ARM64_STACK_PROTECTION depends on ARM_MPU, on 3.7 and on 4.4.
# `z_check_stack_sentinel` runs inside `do_swap` with `_sched_spinlock` held,
# and the fatal path that follows logs. In deferred mode a log call that has
# to wake the log thread (`z_log_dropped`, the trigger threshold,
# `z_log_notify_backend_enabled` from `log_panic`'s early init) gives
# `log_process_thread_sem`, which takes `_sched_spinlock` again on the same
# CPU: it spins forever, and nothing queued is ever printed. Measured on
# qemu_cortex_a53/smp, Zephyr 3.7.2 (gdb backtrace in #6829).
#
# Three edits, the same on both lines:
#   * subsys/logging/log_core.c: no `k_sem_give(&log_process_thread_sem)` in
#     panic mode (nothing is left for the thread to do: panic mode processes
#     each message where it is logged), and `log_panic` enters panic mode
#     BEFORE its early `z_log_init`, so that init gives no semaphore either;
#     it also marks the log buffer `MPSC_PBUF_NO_WAKE`, and a message logged
#     in panic mode drains the queue instead of printing one message; and
#     the log thread stops consuming once panic mode is set, with the panic
#     waiting (bounded) for the message it is printing, because on SMP both
#     CPUs formatted into the backend's one output buffer at once and the
#     report came out garbled or cut short; `backend_attached` is set before
#     the first backend wakes the log thread, not after, because a panic that
#     read it false (while that wake waited on the lock) printed nothing;
#   * include/zephyr/sys/mpsc_pbuf.h + lib/os/mpsc_pbuf.c: a buffer marked
#     `MPSC_PBUF_NO_WAKE` gives no semaphore when an item is freed or
#     claimed. The flush frees every message it prints, and that give (for
#     writers blocked on a full buffer) took the scheduler lock the same way;
#   * kernel/thread.c: a sentinel trip calls `log_panic()` before raising
#     the fault, so the queue is flushed with polled output and the fatal
#     report that follows is printed as it is logged.
#
# After a sentinel trip logging stays in panic mode, as after any LOG_PANIC.
#
# `zephyr/patches.yml` carries the same change for `west patch` (4.4).
# Idempotent: each edit is skipped once its marker is present.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
NROS_REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
WORKSPACE="${1:?usage: sentinel-log-panic-patch.sh <zephyr-workspace-dir>}"

if [ ! -d "$WORKSPACE/zephyr" ]; then
    echo "ERROR: $WORKSPACE: missing zephyr/ (not a Zephyr workspace)" >&2
    exit 1
fi
LOG_CORE="$WORKSPACE/zephyr/subsys/logging/log_core.c"
THREAD_C="$WORKSPACE/zephyr/kernel/thread.c"
PBUF_H="$WORKSPACE/zephyr/include/zephyr/sys/mpsc_pbuf.h"
PBUF_C="$WORKSPACE/zephyr/lib/os/mpsc_pbuf.c"
for f in "$LOG_CORE" "$THREAD_C" "$PBUF_H" "$PBUF_C"; do
    if [ ! -f "$f" ]; then
        echo "ERROR: $f missing" >&2
        exit 1
    fi
done

# shellcheck source=scripts/lib/grep-q.sh
source "$NROS_REPO_DIR/scripts/lib/grep-q.sh"
# shellcheck source=scripts/lib/zephyr-patchset.sh
source "$NROS_REPO_DIR/scripts/lib/zephyr-patchset.sh"

MARK='nano-ros (GitHub #6829)'

applied() { # <file>
    local rc=0
    nros_grep_q -F "$MARK" "$1" || rc=$?
    if [ "$rc" -gt 1 ]; then
        echo "ERROR: could not read $1 (grep exit $rc)" >&2
        exit 1
    fi
    [ "$rc" -eq 0 ]
}

if applied "$LOG_CORE"; then
    echo "sentinel-log-panic-patch: log_core.c already applied"
else
    nros_patch_would_apply sentinel-log-panic-patch "$LOG_CORE: no log-thread wake in panic mode"
    python3 - "$LOG_CORE" <<'PY'
import sys, pathlib
p = pathlib.Path(sys.argv[1])
t = p.read_text()
give = "k_sem_give(&log_process_thread_sem);"
n = t.count(give)
assert n >= 5, f"log_core.c: expected the log thread's semaphore gives, found {n}"
decl = "static bool panic_mode;\n"
assert t.count(decl) == 1, "log_core.c: `static bool panic_mode;` is not where expected"
t = t.replace(give, "z_log_wake_thread();")
# Panic mode processed ONE message per message logged, which drains nothing
# when a backlog exists. On SMP one does: the log thread on another CPU
# claims a message while the panicking CPU flushes, the flush stops at that
# busy message, and the report's last lines were never printed.
one = """k_spin_lock(&process_lock);
		(void)log_process();
"""
assert t.count(one) == 1, "log_core.c: the panic branch of z_log_msg_post_finalize is not where expected"
t = t.replace(one, """k_spin_lock(&process_lock);
		/* nano-ros (GitHub #6829): drain, not one: a backlog left by
		 * another CPU's log thread would otherwise never be printed.
		 */
		while (log_process()) {
		}
""", 1)
t = t.replace(decl, decl + """
/* nano-ros (GitHub #6829): in panic mode every message is processed where it
 * is logged, so the log thread has nothing to do, and waking it takes the
 * scheduler lock. A fatal error raised under that lock (the stack sentinel,
 * checked in do_swap) would then spin on it forever before printing anything.
 */
static atomic_t z_log_thread_busy;

#define z_log_wake_thread()                                                  \\
	do {                                                                   \\
		if (!panic_mode) {                                             \\
			k_sem_give(&log_process_thread_sem);                   \\
		}                                                              \\
	} while (false)
""", 1)
# Attached before the wake, not after: on SMP the log thread's own start-up
# can be inside that wake (stuck on the scheduler lock a panicking CPU holds),
# and a panic that read `backend_attached` false printed nothing at all.
notify = """	if (IS_ENABLED(CONFIG_LOG_PROCESS_THREAD) && !backend_attached) {
		z_log_wake_thread();
	}

	backend_attached = true;
"""
assert t.count(notify) == 1, "log_core.c: z_log_notify_backend_enabled is not where expected"
t = t.replace(notify, """	bool first = !backend_attached;

	/* nano-ros (GitHub #6829): attached before the wake, so that a panic on
	 * another CPU while this one waits for the scheduler lock still prints.
	 */
	backend_attached = true;
	__atomic_thread_fence(__ATOMIC_SEQ_CST);
	if (IS_ENABLED(CONFIG_LOG_PROCESS_THREAD) && first) {
		z_log_wake_thread();
	}
""", 1)
# One consumer at a time. On SMP the log thread on another CPU can be
# printing while the panicking CPU flushes; both format into the backend's one
# output buffer, and the report came out garbled or cut short. The thread
# stops consuming once panic mode is set, and the panic waits (bounded) for
# the message it is printing.
call = "		if (log_process() == false) {"
assert t.count(call) == 1, "log_core.c: the log thread's log_process call is not where expected"
t = t.replace(call, "		if (z_log_thread_process() == false) {", 1)
anchor = "static void log_process_thread_func(void *dummy1, void *dummy2, void *dummy3)"
assert t.count(anchor) == 1, "log_core.c: log_process_thread_func is not where expected"
t = t.replace(anchor, """/* nano-ros (GitHub #6829): the log thread's log_process. It stops consuming
 * once panic mode is set, and says when it is mid-message, so that a panic on
 * another CPU does not format into the same output buffer.
 */
static bool z_log_thread_process(void)
{
	bool more;

	atomic_set(&z_log_thread_busy, 1);
	__atomic_thread_fence(__ATOMIC_SEQ_CST);
	if (panic_mode) {
		atomic_set(&z_log_thread_busy, 0);
		return false;
	}
	more = log_process();
	atomic_set(&z_log_thread_busy, 0);
	return more;
}

""" + anchor, 1)
old = """	if (panic_mode) {
		return;
	}

	/* If panic happened early logger might not be initialized."""
assert t.count(old) == 1, "log_core.c: z_impl_log_panic's opening is not where expected"
t = t.replace(old, """	if (panic_mode) {
		return;
	}

	/* nano-ros (GitHub #6829): panic mode first, so that the early init
	 * below (which notifies the log thread when a backend is enabled) and
	 * every message logged from here on wake no thread.
	 */
	panic_mode = true;
	__atomic_thread_fence(__ATOMIC_SEQ_CST);

	/* nano-ros (GitHub #6829): let a log thread on another CPU finish the
	 * message it is printing (bounded: it may be the one that faulted).
	 */
	for (int spins = 0; spins < 100000 && atomic_get(&z_log_thread_busy) != 0; spins++) {
		k_busy_wait(1);
	}

	/* If panic happened early logger might not be initialized.""", 1)
old = """	(void)z_log_init(true, false);

	if (IS_ENABLED(CONFIG_LOG_FRONTEND)) {
		log_frontend_panic();"""
assert t.count(old) == 1, "log_core.c: z_impl_log_panic's init call is not where expected"
t = t.replace(old, """	(void)z_log_init(true, false);

#ifdef CONFIG_MPSC_PBUF
	/* nano-ros (GitHub #6829): the flush below frees each message, and a
	 * free wakes writers blocked on a full buffer; none can be woken here.
	 */
	if (curr_log_buffer != NULL) {
		k_spinlock_key_t pkey = k_spin_lock(&curr_log_buffer->lock);

		curr_log_buffer->flags |= MPSC_PBUF_NO_WAKE;
		k_spin_unlock(&curr_log_buffer->lock, pkey);
	}
#endif

	if (IS_ENABLED(CONFIG_LOG_FRONTEND)) {
		log_frontend_panic();""", 1)
p.write_text(t)
PY
    echo "  [patched] $LOG_CORE"
fi

if applied "$PBUF_H"; then
    echo "sentinel-log-panic-patch: mpsc_pbuf already applied"
else
    nros_patch_would_apply sentinel-log-panic-patch "$PBUF_C: a NO_WAKE buffer gives no semaphore"
    python3 - "$PBUF_H" "$PBUF_C" <<'PY'
import sys, pathlib
h = pathlib.Path(sys.argv[1])
t = h.read_text()
old = """#define MPSC_PBUF_FULL BIT(3)
"""
assert t.count(old) == 1, "mpsc_pbuf.h: MPSC_PBUF_FULL is not where expected"
h.write_text(t.replace(old, old + """
/** @brief Flag: give no semaphore on free or claim. nano-ros (GitHub #6829):
 * set by a panicking logger, which frees under the scheduler lock.
 */
#define MPSC_PBUF_NO_WAKE BIT(4)
""", 1))
c = pathlib.Path(sys.argv[2])
t = c.read_text()
give = "k_sem_give(&buffer->sem);"
n = t.count(give)
assert n >= 1, "mpsc_pbuf.c: no semaphore give found"
t = t.replace(give, "if (!(buffer->flags & MPSC_PBUF_NO_WAKE)) {\n\t\t\tk_sem_give(&buffer->sem);\n\t\t}")
c.write_text(t)
PY
    echo "  [patched] $PBUF_H, $PBUF_C"
fi

if applied "$THREAD_C"; then
    echo "sentinel-log-panic-patch: thread.c already applied"
else
    nros_patch_would_apply sentinel-log-panic-patch "$THREAD_C: flush the log before a sentinel fault"
    python3 - "$THREAD_C" <<'PY'
import sys, pathlib
p = pathlib.Path(sys.argv[1])
t = p.read_text()
old = """		*stack = STACK_SENTINEL;
		z_except_reason(K_ERR_STACK_CHK_FAIL);"""
assert t.count(old) == 1, "thread.c: z_check_stack_sentinel's fault is not where expected"
p.write_text(t.replace(old, """		*stack = STACK_SENTINEL;
#ifdef CONFIG_LOG
		/* nano-ros (GitHub #6829): this runs under the scheduler lock, so
		 * the fatal report must not wake the log thread. Panic mode
		 * flushes what is queued and prints the rest as it is logged.
		 */
		extern void z_impl_log_panic(void);
		z_impl_log_panic();
#endif
		z_except_reason(K_ERR_STACK_CHK_FAIL);""", 1))
PY
    echo "  [patched] $THREAD_C"
fi
echo "sentinel-log-panic-patch: done"
