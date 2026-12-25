/// @file main.c
/// @brief C companion listener: receives `std_msgs/Int32` on `/chatter` as E2E
///        companion frames and logs every message and every refused frame.
///
/// GitHub #7385. The companion table lists `/chatter` with Data ID 0x0101
/// (what `e2e-fault-talker companion` sends) before the subscription is
/// created, so the callback subscription takes the frames from
/// `/si/e2e/chatter`, checks each one and hands the original message to the
/// validated callback. A frame it refuses goes to the fault callback, on the
/// executor's thread, between the messages around it. Both print the lines
/// the Rust declarative listener prints, so one test reads all three.

#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <rclc/e2e_companion.h>
#include <rclc/rclc.h>

#include "std_msgs.h"

static const rclc_e2e_companion_topic_t COMPANION_TOPICS[] = {
    {"/chatter", 0x0101},
};

static struct {
    rclc_support_t support;
    rclc_executor_t executor;
    rcl_node_t node;
    rcl_subscription_t subscription;
    int count;
} app;

static void on_fault(const rclc_e2e_companion_fault_t* fault, void* context) {
    (void)context;
    // GitHub #7719 -- a frame that carried a message with a verdict that is
    // not valid: the same line every listener prints for it.
    if (fault->kind == RCLC_E2E_COMPANION_JUDGED) {
        printf("[E2E-SINK] topic=%s data_id=%u judged lost=%" PRIu32
               " repeated=%s late=%s publisher_changed=%s withheld=%s reported=%" PRIu32 "\n",
               fault->topic, (unsigned)(fault->data_id), fault->lost,
               fault->repeated ? "true" : "false", fault->late ? "true" : "false",
               fault->publisher_changed ? "true" : "false", fault->withheld ? "true" : "false",
               fault->reported);
        return;
    }
    char reason[96];
    switch (fault->kind) {
    case RCLC_E2E_COMPANION_SHORT_HEADER:
        snprintf(reason, sizeof(reason), "ShortHeader { received: %" PRIu32 " }", fault->received);
        break;
    case RCLC_E2E_COMPANION_LENGTH_MISMATCH:
        snprintf(reason, sizeof(reason),
                 "LengthMismatch { declared: %" PRIu32 ", received: %" PRIu32 " }", fault->declared,
                 fault->received);
        break;
    case RCLC_E2E_COMPANION_CRC_MISMATCH:
        snprintf(reason, sizeof(reason), "CrcMismatch");
        break;
    case RCLC_E2E_COMPANION_WRONG_DATA_ID:
        snprintf(reason, sizeof(reason), "WrongDataId { carried: %u, expected: %u }",
                 (unsigned)fault->carried, (unsigned)fault->expected);
        break;
    default:
        snprintf(reason, sizeof(reason), "Unknown(%d)", (int)fault->kind);
        break;
    }
    printf("[SAFETY] REFUSED topic=%s reason=%s refused=%" PRIu32 "\n", fault->topic, reason,
           fault->refused);
}

static void on_chatter(const uint8_t* data, size_t len, int64_t gap, bool duplicate,
                       int8_t crc_valid, void* context) {
    (void)context;
    std_msgs__msg__Int32 msg;
    memset(&msg, 0, sizeof(msg));
    if (std_msgs__msg__Int32__deserialize(&msg, data, len) != 0) {
        printf("undecodable sample (%zu bytes)\n", len);
        return;
    }
    app.count++;
    const char* crc = crc_valid == 1 ? "ok" : crc_valid == 0 ? "FAIL" : "n-a";
    printf("[%d] Received: data=%d [SAFETY] INTEGRITY seq_gap=%lld dup=%s crc=%s\n", app.count,
           (int)msg.data, (long long)gap, duplicate ? "true" : "false", crc);
}

int main(int argc, char** argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    printf("nros C Companion Listener\n");
    memset(&app, 0, sizeof(app));

    // Before any subscription exists: one created earlier is not affected.
    RCLC_CHECK_RET(rclc_e2e_companion_set_table(COMPANION_TOPICS, 1), 1);
    RCLC_CHECK_RET(rclc_e2e_companion_set_fault_callback(on_fault, NULL), 1);

    rcl_allocator_t allocator = rcl_get_default_allocator();
    RCLC_CHECK_RET(rclc_support_init(&app.support, argc, argv, &allocator), 1);
    RCLC_CHECK_RET(rclc_executor_init(&app.executor, &app.support.context, 1, NULL), 1);
    RCLC_CHECK_RET(rclc_executor_node_init(&app.executor, &app.node, "c_companion_listener", NULL),
                   1);

    app.subscription = rcl_get_zero_initialized_subscription();
    RCLC_CHECK_RET(rclc_subscription_init_default(&app.subscription, &app.node,
                                                  ROSIDL_GET_MSG_TYPE_SUPPORT(std_msgs, msg, Int32),
                                                  "/chatter"),
                   1);
    RCLC_CHECK_RET(rclc_executor_add_subscription_raw_validated(&app.executor, &app.subscription,
                                                                on_chatter, NULL, ON_NEW_DATA),
                   1);
    printf("Safety subscriber created for topic: /chatter\n");

    rclc_executor_spin(&app.executor);

    rcl_subscription_fini(&app.subscription, &app.node);
    rcl_node_fini(&app.node);
    rclc_executor_fini(&app.executor);
    rclc_support_fini(&app.support);
    return 0;
}
