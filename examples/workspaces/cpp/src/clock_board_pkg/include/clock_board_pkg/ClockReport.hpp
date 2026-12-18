#pragma once

#include <rclcpp/rclcpp.hpp>

namespace clock_board_pkg {

/// The wall-clock report of `ClockBoard` without its stub hook: this component's 1 s timer prints
/// `clock-board: wall_ns=<ns> synced=<0|1> source=<id> steps=<n>`, and its TU defines no
/// `nros_board_wall_clock_ns`, so an image launching it keeps its board's own hook (the
/// mps3-an536 board's PL031 RTC, `tests/freertos_an536_board_clock.rs`).
class ClockReport {
    ::rclcpp::Timer timer_;

    void on_tick(); // bound via &ClockReport::on_tick

  public:
    ::rclcpp::Result configure(::rclcpp::Node& node);
};

} // namespace clock_board_pkg
