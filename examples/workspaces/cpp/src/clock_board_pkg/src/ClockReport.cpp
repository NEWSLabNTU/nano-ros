// The wall-clock report of `ClockBoard.cpp`, with no board hook in this TU: an image that
// launches only this component reads its BOARD's hook (GitHub #7096).

#include "clock_board_pkg/ClockReport.hpp"

#include <cstdint>
#include <cstdio>

#include <rclcpp/rclcpp.hpp>

namespace clock_board_pkg {

void ClockReport::on_tick() {
    const ::rclcpp::Clock clock(RCL_SYSTEM_TIME);
    const std::int64_t wall_ns = clock.now().nanoseconds();
    const nros_wall_clock_state_t st = ::rclcpp::Clock::wall_clock_state();
    // Same line as `ClockBoard::on_tick`, so one parser reads both.
    std::printf("clock-board: wall_ns=%lld synced=%d source=%u steps=%lu\n",
                static_cast<long long>(wall_ns), st.synced ? 1 : 0,
                static_cast<unsigned>(st.source), static_cast<unsigned long>(st.steps));
}

::rclcpp::Result ClockReport::configure(::rclcpp::Node& node) {
    ::setvbuf(stdout, nullptr, _IONBF, 0);
    return node.create_wall_timer<ClockReport, &ClockReport::on_tick>(timer_, 1000, this);
}

} // namespace clock_board_pkg
