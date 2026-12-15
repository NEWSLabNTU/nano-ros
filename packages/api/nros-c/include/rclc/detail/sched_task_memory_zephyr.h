/*
 * sched_task_memory_zephyr.h — how a generated Zephyr entry spells
 * one sched task's memory.
 *
 * The entry declares each SPAWNED sched task's thread object and stack, the stack
 * with `K_THREAD_STACK_DEFINE` at the sched task's own declared `stack_bytes`, and
 * hands them to `nros_board_zephyr_run_sched_tasks_memory_in` as
 * `nros_sched_task_memory_t` rows (see <rclc/detail/main.h>). Before this every sched task
 * thread got the shim's fixed `NROS_ZEPHYR_SCHED_TASK_STACK_SIZE` pool slot, whatever
 * it declared: a sched task declaring more ran undersized behind a printk.
 *
 * A sched task that declares nothing (`bytes` 0) gets the board default,
 * CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES — the same number the pool slot used, so
 * the knob keeps its meaning for undeclared sched tasks. `K_THREAD_STACK_DEFINE`
 * applies the architecture's alignment, guard and reserved area; the row
 * carries `K_THREAD_STACK_SIZEOF`, the size the thread can use.
 *
 * Included only by a generated Zephyr sched-task entry.
 */
#ifndef NROS_SCHED_TASK_MEMORY_ZEPHYR_H
#define NROS_SCHED_TASK_MEMORY_ZEPHYR_H

#include <stddef.h>

#include <zephyr/kernel.h>

#include <rclc/detail/main.h>

#ifdef CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES
#define NROS_SCHED_TASK_STACK_DEFAULT_ CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES
#else
#define NROS_SCHED_TASK_STACK_DEFAULT_ 16384
#endif

#define NROS_SCHED_TASK_STACK_BYTES_(bytes)                                                        \
    ((bytes) > 0u ? (bytes) : NROS_SCHED_TASK_STACK_DEFAULT_)

/* A LEVEL's stack, derived from its members: the
 * largest member's stated stack, or the per-callback default for a member that
 * states none, plus the worker's own frame (the spin loop, spin_once and the
 * transport drive under it). Never the platform's thread default. The
 * per-callback default is the level knob minus the frame, so a level whose
 * members state nothing gets exactly CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES, the
 * stack every sched task got before. A generated entry passes a spawned level that
 * declares no `stack_bytes` as `NROS_LEVEL_STACK_BYTES(member)`, and the cost
 * report (`scripts/nros-mem-report.py --levels`) checks the static holds at
 * least the members' need and the worker frame (the poll array below comes on
 * top).
 *
 * The frame covers the level's own setup (open_level, the
 * members' registration), which runs on the level's stack before its first
 * pass and is that stack's peak on every port measured. We measured
 * the C runner on Zephyr (the S32K344 island: setup peak 12,464 B, steady
 * 6,920 B), so the default is 13,312 B; a board whose members register more
 * measures its own and sets CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES. */
#ifdef CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES
#define NROS_LEVEL_WORKER_FRAME_ CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES
#else
#define NROS_LEVEL_WORKER_FRAME_ 13312
#endif
#define NROS_LEVEL_CALLBACK_STACK_DEFAULT_                                                         \
    (NROS_SCHED_TASK_STACK_DEFAULT_ - NROS_LEVEL_WORKER_FRAME_)
/* A level that parks on its sessions' handles (the handle
 * park, compiled in under the condition platform.c's NROS_ZEPHYR_HANDLE_PARK
 * uses) runs `zsock_poll` on its own stack, and Zephyr puts the whole poll
 * array there: one k_poll_event per poll-maximum entry, whatever is polled
 * (10,240 B at a poll maximum of 256 on a 64-bit target). So every derived
 * level stack holds it on top of the members' need and the worker frame. The
 * module defines NROS_ZSOCK_POLL_ARRAY_BYTES from the image's Kconfig
 * (`nros_zsock_poll_array_definition`, zephyr/cmake/nros_socket_service_stack.cmake;
 * 0 on native_sim). A level that declares its own `stack_bytes` is used as
 * stated. */
#if defined(CONFIG_NET_SOCKETS) && defined(CONFIG_ZVFS_EVENTFD)
#ifndef NROS_ZSOCK_POLL_ARRAY_BYTES
#error                                                                                             \
    "nano-ros: this image parks levels on socket handles, but the build gives no NROS_ZSOCK_POLL_ARRAY_BYTES (the poll maximum is unknown), so no level stack can be sized to hold zsock_poll's array"
#endif
#define NROS_LEVEL_POLL_ARRAY_ NROS_ZSOCK_POLL_ARRAY_BYTES
#else
#define NROS_LEVEL_POLL_ARRAY_ 0
#endif
#define NROS_LEVEL_STACK_BYTES(member)                                                             \
    (((member) > 0u ? (member) : NROS_LEVEL_CALLBACK_STACK_DEFAULT_) + NROS_LEVEL_WORKER_FRAME_ +  \
     NROS_LEVEL_POLL_ARRAY_)
BUILD_ASSERT(
    NROS_LEVEL_WORKER_FRAME_ < NROS_SCHED_TASK_STACK_DEFAULT_,
    "CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES must stay below "
    "CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES: their difference is the per-callback default");

/* A declared level stack follows the same placement rule as the
 * shim's pool (`nros_sched_task_stacks`): CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM
 * puts both in the devicetree's "DTCM" region, each in its own input section
 * under `.nros_dtcm_stacks`, which the module's linker snippet places there
 * without KEEP, so an unused one is dropped (the shim refuses a devicetree
 * without the region, and CONFIG_USERSPACE). Without the knob it is the stock
 * `K_THREAD_STACK_DEFINE`. */
#ifdef CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM
#define NROS_SCHED_TASK_STACK_DEFINE_(sym, size)                                                   \
    Z_KERNEL_STACK_DEFINE_IN(sym, size, __attribute__((section(".nros_dtcm_stacks." #sym))))
#else
#define NROS_SCHED_TASK_STACK_DEFINE_(sym, size) K_THREAD_STACK_DEFINE(sym, size)
#endif

/* Sched task `i`'s stack and thread object, as file-scope statics named for
 * `mem-report`. */
#define NROS_SCHED_TASK_MEMORY_DEFINE(i, bytes)                                                    \
    static NROS_SCHED_TASK_STACK_DEFINE_(__nros_sched_task_stack_##i,                              \
                                         NROS_SCHED_TASK_STACK_BYTES_(bytes));                     \
    static struct k_thread __nros_sched_task_thread_##i

/* Sched task `i`'s row of the `nros_sched_task_memory_t` array. */
#define NROS_SCHED_TASK_MEMORY(i)                                                                  \
    {                                                                                              \
        (void*)__nros_sched_task_stack_##i, K_THREAD_STACK_SIZEOF(__nros_sched_task_stack_##i),    \
            (void*)&__nros_sched_task_thread_##i                                                   \
    }

/* The boot sched task's row: it runs on the `main()` thread and has no memory here. */
#define NROS_SCHED_TASK_MEMORY_NONE                                                                \
    { NULL, 0u, NULL }

#endif /* NROS_SCHED_TASK_MEMORY_ZEPHYR_H */
