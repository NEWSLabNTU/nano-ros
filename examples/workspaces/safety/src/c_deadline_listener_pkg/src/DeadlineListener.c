/// @file DeadlineListener.c
/// @brief A C listener whose subscription keeps a requested deadline.
///
/// Subscribes to `std_msgs/String` on `/chatter`. The image contract states the
/// subscription's requested deadline (1.5 s) and a reaction detected by it, so
/// the executor keeps the deadline; `rclc_executor_add_subscription_deadline`
/// gives it this listener's own handler, the deadline left to the contract, which runs once per silent period with
/// the missed periods counted, as a job at the subscription's level.

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

#include <std_msgs/std_msgs.h>
#include <rclc/rclc.h>

typedef struct {
    rcl_subscription_t sub;
    std_msgs__msg__String msg;
    std_msgs__msg__String__Storage msg_storage;
    int recv;
} deadline_listener_t;

static void on_msg(const void* msgin, void* ctx) {
    deadline_listener_t* self = (deadline_listener_t*)ctx;
    (void)msgin;
    self->recv++;
    printf("[%d] Received on /chatter\n", self->recv);
}

static void on_chatter_lost(rcl_subscription_t* sub, rclc_count_status_t status, void* ctx) {
    (void)sub;
    (void)ctx;
    printf("[DEADLINE] missed topic=/chatter total=%u change=%u\n", (unsigned)status.total_count,
           (unsigned)status.total_count_change);
}

static rcl_ret_t listener_configure(rcl_node_t* node, rclc_executor_t* executor,
                                    deadline_listener_t* self) {
#ifdef _IOLBF
    setvbuf(stdout, NULL, _IOLBF, 0);
#endif
    self->recv = 0;
    std_msgs__msg__String__init_in(&self->msg, &self->msg_storage);
    self->sub = rcl_get_zero_initialized_subscription();
    rcl_ret_t rc = rclc_subscription_init_default(
        &self->sub, node, ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, String), "/chatter");
    if (rc != RCL_RET_OK) {
        return rc;
    }
    rc = rclc_executor_add_subscription_with_context(executor, &self->sub, &self->msg, on_msg, self,
                                                     ON_NEW_DATA);
    if (rc != RCL_RET_OK) {
        return rc;
    }
    /* 0: the deadline is the contract's, its one source (the QoS states none). */
    rc = rclc_executor_add_subscription_deadline(executor, &self->sub, 0, on_chatter_lost, self);
    if (rc == RCL_RET_OK) {
        printf("Deadline subscriber created for topic: %s\n",
               rcl_subscription_get_topic_name(&self->sub));
    }
    return rc;
}

RCLC_C_COMPONENT(deadline_listener_t, listener_configure)
