// A listener whose subscription keeps a requested deadline: rclcpp's
// `SubscriptionOptions::event_callbacks.deadline_callback`, set at
// `create_subscription`, with the deadline from the image contract.

#include "cpp_deadline_listener_pkg/DeadlineListener.hpp"

#include <cstdio>

namespace cpp_deadline_listener_pkg {

void DeadlineListener::on_chatter(const std_msgs::msg::String& msg) {
    (void)msg;
    received_++;
    std::printf("[%d] Received on /chatter\n", static_cast<int>(received_));
}

void DeadlineListener::on_chatter_lost(::rclcpp::QOSDeadlineRequestedInfo& info) {
    std::printf("[DEADLINE] missed topic=/chatter total=%d change=%d\n",
                static_cast<int>(info.total_count), static_cast<int>(info.total_count_change));
}

::rclcpp::Result DeadlineListener::configure(::rclcpp::Node& node) {
#ifdef _IOLBF
    ::setvbuf(stdout, nullptr, _IOLBF, 0);
#endif
    ::rclcpp::SubscriptionOptions options;
    options.event_callbacks.deadline_callback = [this](::rclcpp::QOSDeadlineRequestedInfo& info) {
        this->on_chatter_lost(info);
    };
    // No QoS deadline: the contract states it, its one source.
    sub_ = node.create_subscription<std_msgs::msg::String>(
        "/chatter", ::rclcpp::QoS(10),
        [this](const std_msgs::msg::String& msg) { this->on_chatter(msg); }, options);
    std::printf("Deadline subscriber created for topic: /chatter\n");
    return ::rclcpp::Result::success();
}

} // namespace cpp_deadline_listener_pkg
