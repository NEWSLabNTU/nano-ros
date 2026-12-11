/// @file main.c
/// @brief C talker example - publishes std_msgs/String "Hello World: N" using a timer

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <signal.h>

// The C API at rcl/rclc's include paths
#include <rclc/executor.h>
#include <rclc/init.h>
#include <rclc/node.h>
#include <rclc/publisher.h>
#include <rclc/timer.h>

// Generated message bindings
#include "std_msgs.h"

// Issue 2899 -- a header of a sibling workspace package this one <depend>s on.
// The ThreadX fixture shares this period through a sibling package; one
// image here needs no such package, so it is stated in place.
#define TWO_PROG_TIMER_PERIOD_NS (1000000000LL)

// ----------------------------------------------------------------------------
// Application state
// ----------------------------------------------------------------------------

typedef struct {
    rcl_publisher_t* publisher;
    std_msgs__msg__String message;
    // The bytes behind `message.data` (phase-492 W7): the caller owns them,
    // wired by `std_msgs__msg__String__init_in` below. Nothing allocates.
    std_msgs__msg__String__Storage message_storage;
    int count;
} talker_context_t;

// Static allocation — all nros structs live in .bss, not on the stack
static struct {
    rclc_support_t support;
    rcl_node_t node;
    rcl_publisher_t publisher;
    talker_context_t talker_ctx;
    rcl_timer_t timer;
    rcl_publisher_t extra_pub[3];
    rcl_timer_t extra_timer[2];
    rclc_executor_t executor;
} app;

static volatile sig_atomic_t g_running = 1;
static rclc_executor_t* g_executor = NULL;

// ----------------------------------------------------------------------------
// Signal handler for graceful shutdown
// ----------------------------------------------------------------------------

static void signal_handler(int signum) {
    (void)signum;
    g_running = 0;
    if (g_executor) {
        rclc_executor_cancel(g_executor);
    }
}

// ----------------------------------------------------------------------------
// Timer callback - publish a message
// ----------------------------------------------------------------------------

static void timer_callback(struct rcl_timer_t* timer, int64_t last_call_time) {
    (void)timer;
    talker_context_t* ctx = &app.talker_ctx;
    (void)last_call_time;

    // Pre-increment so the first payload is "Hello World: 1", matching the
    // official ROS 2 demo talker (demo_nodes_cpp `talker.cpp`).
    ctx->count++;
    snprintf(ctx->message.data.data, ctx->message.data.capacity, "Hello World: %d", ctx->count);
    ctx->message.data.size = strlen(ctx->message.data.data);
    RCLC_SOFTCHECK(rcl_publish(ctx->publisher, &ctx->message, NULL));
    printf("Publishing: '%s'\n", ctx->message.data.data);
}

// ----------------------------------------------------------------------------
// Main
// ----------------------------------------------------------------------------

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;

    // Line-buffer stdout: glibc full-buffers non-tty stdout, so when piped to
    // a test harness each line must flush on its newline.
#ifdef _IOLBF /* absent on the bare-metal riscv64-threadx libc */
    setvbuf(stdout, NULL, _IOLBF, 0);
#endif

    // Zero-initialize all static state (avoids return-by-value temporaries on stack)
    memset(&app, 0, sizeof(app));

    // Initialize support context
    rcl_allocator_t allocator = rcl_get_default_allocator();
    RCLC_CHECK_RET(rclc_support_init(&app.support, argc, argv, &allocator), 1);
    // Executor first, then the node bound to it: the node's entities land in
    // that executor, so it has to exist before them.
    RCLC_CHECK_RET(rclc_executor_init(&app.executor, &app.support.context, 8, NULL), 1);
    g_executor = &app.executor;
    RCLC_CHECK_RET(rclc_executor_node_init(&app.executor, &app.node, "talker", NULL), 1);

    RCLC_CHECK_RET(rclc_publisher_init_default(&app.publisher, &app.node,
                                               ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, String),
                                               "/chatter"),
                   1);

    // Create application context
    app.talker_ctx = (talker_context_t){
        .publisher = &app.publisher,
        .message = {0},
        .count = 0,
    };
    std_msgs__msg__String__init_in(&app.talker_ctx.message, &app.talker_ctx.message_storage);

    RCLC_CHECK_RET(rclc_timer_init_default(&app.timer, &app.support, TWO_PROG_TIMER_PERIOD_NS, timer_callback),
                   1);
    RCLC_CHECK_RET(rclc_executor_add_timer(&app.executor, &app.timer), 1);

    // The LARGER program: three more publishers and two more timers than its
    // sibling `prog_small`, so a runtime sized from `prog_small`'s census
    // alone would be short of them (phase-583 census fold).
    static const char* const extra_topics[3] = {"/chatter2", "/chatter3", "/chatter4"};
    for (int i = 0; i < 3; i++) {
        RCLC_CHECK_RET(rclc_publisher_init_default(&app.extra_pub[i], &app.node,
                                                   ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, String),
                                                   extra_topics[i]),
                       1);
    }
    for (int i = 0; i < 2; i++) {
        RCLC_CHECK_RET(rclc_timer_init_default(&app.extra_timer[i], &app.support, TWO_PROG_TIMER_PERIOD_NS,
                                               timer_callback),
                       1);
        RCLC_CHECK_RET(rclc_executor_add_timer(&app.executor, &app.extra_timer[i]), 1);
    }
    printf("prog_large: 4 publishers and 3 timers registered\n");

    // Set up signal handler
    signal(SIGINT, signal_handler);
    signal(SIGTERM, signal_handler);

    // Spin with 100ms period
    rcl_ret_t ret = rclc_executor_spin_period(&app.executor, 100000000ULL);
    if (ret != RCL_RET_OK && g_running) {
        fprintf(stderr, "Executor spin failed: %d\n", ret);
    }

    // Cleanup
    rcl_timer_fini(&app.timer);
    rcl_publisher_fini(&app.publisher, &app.node);
    rcl_node_fini(&app.node);
    rclc_executor_fini(&app.executor);
    rclc_support_fini(&app.support);

    return 0;
}
