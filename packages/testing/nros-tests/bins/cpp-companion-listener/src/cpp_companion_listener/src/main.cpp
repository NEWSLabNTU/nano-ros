/// @file main.cpp
/// @brief C++ companion listener: receives `std_msgs/Int32` on `/chatter` as
///        E2E companion frames and logs every message and every refused frame.
///
/// GitHub #7385. The C++ face of the C companion listener: the table lists
/// `/chatter` with Data ID 0x0101 (what `e2e-fault-talker companion` sends)
/// through `nros_e2e::companion::set_table` before the subscription is
/// created, and refused frames reach `set_fault_callback`'s function on the
/// executor's thread, between the messages around them. The lines match the
/// Rust declarative listener's, so one test reads all three.
#include <cinttypes>
#include <cstdint>
#include <stdio.h>

#define RCLCPP_TRY_LOG(file, line, expr, ret)                                                      \
    fprintf(stderr, "[nros] %s:%d %s -> %d\n", (file), (line), (expr), (int)(ret))

#include <nros/e2e_companion.hpp>
#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

namespace {

const nros_e2e::companion::Topic COMPANION_TOPICS[] = {
    {"/chatter", 0x0101},
};

int g_count = 0;

void on_fault(const nros_e2e::companion::Fault* fault, void* /*context*/) {
    // GitHub #7719 -- a frame that carried a message with a verdict that is
    // not valid: the same line every listener prints for it.
    if (fault->kind == RCLC_E2E_COMPANION_JUDGED) {
        printf("[E2E-SINK] topic=%s data_id=%u judged lost=%" PRIu32
               " repeated=%s late=%s publisher_changed=%s withheld=%s reported=%" PRIu32 "\n",
               fault->topic, static_cast<unsigned>(fault->data_id), fault->lost,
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
                 static_cast<unsigned>(fault->carried), static_cast<unsigned>(fault->expected));
        break;
    default:
        snprintf(reason, sizeof(reason), "Unknown(%d)", static_cast<int>(fault->kind));
        break;
    }
    printf("[SAFETY] REFUSED topic=%s reason=%s refused=%" PRIu32 "\n", fault->topic, reason,
           fault->refused);
}

void on_chatter(const std_msgs::msg::Int32& msg, const rclcpp::IntegrityStatus& status) {
    g_count++;
    const char* crc = status.crc_valid == 1 ? "ok" : status.crc_valid == 0 ? "FAIL" : "n-a";
    printf("[%d] Received: data=%d [SAFETY] INTEGRITY seq_gap=%lld dup=%s crc=%s\n", g_count,
           static_cast<int>(msg.data), static_cast<long long>(status.gap),
           status.duplicate ? "true" : "false", crc);
}

} // namespace

int main(int argc, char** argv) {
    (void)argc;
    (void)argv;
    setvbuf(stdout, nullptr, _IOLBF, 0);
    printf("nros C++ Companion Listener\n");

    // Before any subscription exists: one created earlier is not affected.
    RCLCPP_TRY_RET(nros_e2e::companion::set_table(COMPANION_TOPICS), 1);
    RCLCPP_TRY_RET(nros_e2e::companion::set_fault_callback(on_fault), 1);

    RCLCPP_TRY_RET(rclcpp::init_in(), 1);
    rclcpp::Node node;
    RCLCPP_TRY_RET(rclcpp::create_node(node, "cpp_companion_listener"), 1);
    rclcpp::Subscription<std_msgs::msg::Int32> sub;
    RCLCPP_TRY_RET(node.create_subscription_with_safety<std_msgs::msg::Int32>(
                       sub, "/chatter", rclcpp::QoS::default_profile(), &on_chatter),
                   1);
    printf("Safety subscriber created for topic: /chatter\n");

    RCLCPP_TRY_RET(rclcpp::spin_in(), 1);
    rclcpp::shutdown();
    return 0;
}
