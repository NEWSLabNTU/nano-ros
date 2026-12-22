/// @file main.c
/// @brief GitHub #7448: four messages published together all reach a typed C
/// subscription of depth 2 within 1 s, though the executor spins with a 4 s
/// budget. Each pass takes at most two of them, so the rest must not wait out
/// a park. Prints one `BURST` line and exits 0 only when every message was
/// prompt. Written by nros 175 to reproduce the defect, which delivered at 0,
/// 0, 4 and 4 s.

#include <stdio.h>
#include <string.h>
#include <time.h>

#include <rclc/executor.h>
#include <rclc/init.h>
#include <rclc/node.h>
#include <rclc/publisher.h>
#include <rclc/subscription.h>

#include "std_msgs.h"

#define BURST 4

static struct {
    rclc_support_t support;
    rcl_node_t node;
    rcl_publisher_t pub;
    rcl_subscription_t sub;
    rclc_executor_t ex;
    std_msgs__msg__Int32 rx;
    std_msgs__msg__Int32 tx;
} app;

static struct timespec g_start;
static int g_armed = 0;
static double g_late[BURST];
static int g_got = 0;

static double since_start(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (double)(now.tv_sec - g_start.tv_sec) + (double)(now.tv_nsec - g_start.tv_nsec) / 1e9;
}

static void on_msg(const void* msgin) {
    (void)msgin;
    if (g_armed && g_got < BURST) {
        g_late[g_got++] = since_start();
    }
}

int main(int argc, char** argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    memset(&app, 0, sizeof(app));
    rcl_allocator_t allocator = rcl_get_default_allocator();
    RCLC_CHECK_RET(rclc_support_init(&app.support, argc, argv, &allocator), 1);
    RCLC_CHECK_RET(rclc_executor_init(&app.ex, &app.support.context, 4, NULL), 1);
    RCLC_CHECK_RET(rclc_executor_node_init(&app.ex, &app.node, "subscription_burst_c", NULL), 1);
    RCLC_CHECK_RET(rclc_publisher_init_default(&app.pub, &app.node,
                                               ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, Int32),
                                               "/subscription_burst_c"),
                   1);
    rclc_qos_t qos = RCLC_QOS_DEFAULT;
    qos.depth = 2;
    app.sub = rcl_get_zero_initialized_subscription();
    RCLC_CHECK_RET(rclc_subscription_init_with_qos(
                       &app.sub, &app.node, ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, Int32),
                       "/subscription_burst_c", &qos),
                   1);
    RCLC_CHECK_RET(rclc_executor_add_subscription(&app.ex, &app.sub, &app.rx, on_msg, ON_NEW_DATA),
                   1);

    for (int i = 0; i < 100; i++) {
        (void)rclc_executor_spin_some(&app.ex, 10000000ULL);
    }
    clock_gettime(CLOCK_MONOTONIC, &g_start);
    g_armed = 1;
    for (int i = 0; i < BURST; i++) {
        app.tx.data = i;
        RCLC_CHECK_RET(rcl_publish(&app.pub, &app.tx, NULL), 1);
    }
    while (g_got < BURST && since_start() < 20.0) {
        (void)rclc_executor_spin_some(&app.ex, 4000000000ULL);
    }

    int ok = g_got == BURST;
    printf("BURST c got=%d", g_got);
    for (int i = 0; i < g_got; i++) {
        printf(" %.3f", g_late[i]);
        ok = ok && g_late[i] < 1.0;
    }
    printf(" s -> %s\n", ok ? "PROMPT" : "LATE");

    rcl_subscription_fini(&app.sub, &app.node);
    rcl_publisher_fini(&app.pub, &app.node);
    rcl_node_fini(&app.node);
    rclc_executor_fini(&app.ex);
    rclc_support_fini(&app.support);
    return ok ? 0 : 3;
}
