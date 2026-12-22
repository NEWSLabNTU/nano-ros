/// @file main.cpp
/// @brief GitHub #7448: four messages published together all reach a C++
/// subscription whose callback takes a `MessageInfo` within 1 s, though the
/// spin's budget is 4 s. Such a callback takes one message per pass, so the
/// rest must not wait out a park. Prints one `BURST` line and exits 0 only
/// when every message was prompt. Written by nros 175 to reproduce the defect,
/// which delivered at 0, 4, 8 and 12 s.

#include <chrono>
#include <cstdio>
#include <vector>

#define RCLCPP_TRY_LOG(file, line, expr, ret)                                                      \
    std::fprintf(stderr, "[nros] %s:%d %s -> %d\n", (file), (line), (expr), (int)(ret))

#include <rclcpp/rclcpp.hpp>

#include "std_msgs.hpp"

using Clock = std::chrono::steady_clock;

static constexpr std::size_t BURST = 4;
static std::vector<double> g_late;
static Clock::time_point g_start;
static bool g_armed = false;

int main(int, char**) {
    std::setvbuf(stdout, nullptr, _IOLBF, 0);
    RCLCPP_TRY_RET(rclcpp::init_in(), 1);
    rclcpp::Node node;
    RCLCPP_TRY_RET(rclcpp::create_node(node, "subscription_burst_cpp"), 1);
    rclcpp::Publisher<std_msgs::msg::Int32> pub;
    RCLCPP_TRY_RET(node.create_publisher(pub, "/subscription_burst_cpp"), 1);
    auto sub = node.create_subscription<std_msgs::msg::Int32>(
        "/subscription_burst_cpp", 10, [](const std_msgs::msg::Int32&, const rclcpp::MessageInfo&) {
            if (g_armed) {
                g_late.push_back(std::chrono::duration<double>(Clock::now() - g_start).count());
            }
        });
    (void)sub;

    for (int i = 0; i < 100; i++) {
        (void)rclcpp::spin_once(10);
    }
    g_start = Clock::now();
    g_armed = true;
    for (std::size_t i = 0; i < BURST; i++) {
        std_msgs::msg::Int32 m;
        m.data = static_cast<int32_t>(i);
        RCLCPP_TRY_RET(pub.publish(m), 1);
    }
    while (g_late.size() < BURST && Clock::now() - g_start < std::chrono::seconds(20)) {
        (void)rclcpp::spin_once(4000);
    }

    bool ok = g_late.size() == BURST;
    std::printf("BURST cpp got=%zu", g_late.size());
    for (double d : g_late) {
        std::printf(" %.3f", d);
        ok = ok && d < 1.0;
    }
    std::printf(" s -> %s\n", ok ? "PROMPT" : "LATE");
    rclcpp::shutdown();
    return ok ? 0 : 3;
}
