/// @file WeaklyHard.c
/// @brief A weakly-hard control step as a typed C component (GitHub #7749).
///
/// A 20 Hz timer whose contract tolerates one missed 10 ms deadline in any
/// four jobs (`miss_window.contract.yaml`). Jobs 3 and 5 of every eight spin
/// for 20 ms, so two of the four jobs 2 to 5 miss and the executor's miss
/// window reports `miss-window-runtime` on job 5. Each overrun prints
/// `WH_OVERRUN <job>`. Linux only: the overrun reads CLOCK_MONOTONIC.

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#include <std_msgs/std_msgs.h>
#include <rclc/rclc.h>

/// Twice the 10 ms deadline, as CPU work inside the callback.
#define OVERRUN_NS 20000000LL

typedef struct {
    rcl_publisher_t pub;
    rcl_timer_t timer;
    std_msgs__msg__String msg;
    std_msgs__msg__String__Storage msg_storage;
    int32_t jobs;
} weakly_hard_t;

static int64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}

static void on_step(rcl_timer_t* timer, int64_t last_call_time) {
    weakly_hard_t* self = RCLC_CONTAINER_OF(timer, weakly_hard_t, timer);
    (void)last_call_time;
    const int32_t job = self->jobs++;
    if (job % 8 == 3 || job % 8 == 5) {
        printf("WH_OVERRUN %d\n", (int)job);
        const int64_t until = now_ns() + OVERRUN_NS;
        while (now_ns() < until) {
        }
    }
    snprintf(self->msg.data.data, self->msg.data.capacity, "%d", (int)job);
    self->msg.data.size = strlen(self->msg.data.data);
    (void)rcl_publish(&self->pub, &self->msg, NULL);
}

static rcl_ret_t weakly_hard_configure(rcl_node_t* node, rclc_executor_t* executor,
                                       weakly_hard_t* self) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    self->jobs = 0;
    std_msgs__msg__String__init_in(&self->msg, &self->msg_storage);
    self->pub = rcl_get_zero_initialized_publisher();
    rcl_ret_t rc = rclc_publisher_init_default(
        &self->pub, node, ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, String), "/step");
    if (rc != RCL_RET_OK) {
        return rc;
    }
    self->timer = rcl_get_zero_initialized_timer();
    rc = rclc_timer_init_default(&self->timer, NULL, 50000000ULL, on_step);
    if (rc != RCL_RET_OK) {
        return rc;
    }
    return rclc_executor_add_timer(executor, &self->timer);
}

RCLC_C_COMPONENT(weakly_hard_t, weakly_hard_configure)
