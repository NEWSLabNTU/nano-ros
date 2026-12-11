#include "violation_pkg/Handler.hpp"

#include <chrono>
#include <cstdio>

#if defined(__ZEPHYR__)
#include <zephyr/kernel.h>
#endif

namespace violation_pkg {

namespace {
// Busy-wait, not sleep: the overrun is CPU work inside the callback, which is
// what `max-latency-runtime` measures. On Zephyr it is `k_busy_wait`: on
// native_sim simulated time does not move while a thread spins on a clock,
// so a steady_clock loop never ends there; `k_busy_wait` advances it.
void busy_ms(int ms) {
#if defined(__ZEPHYR__)
    k_busy_wait(static_cast<uint32_t>(ms) * 1000u);
#else
    auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
    while (std::chrono::steady_clock::now() < until) {
    }
#endif
}
// A point on a fine monotonic clock, in microseconds, for the per-publish
// cost line below. On Zephyr it is the cycle counter: the kernel tick the
// portable clocks fall back to on mps2/an385 is far coarser than one publish.
uint32_t now_us() {
#if defined(__ZEPHYR__)
    return static_cast<uint32_t>(k_cyc_to_us_floor64(k_cycle_get_32()));
#else
    return static_cast<uint32_t>(std::chrono::duration_cast<std::chrono::microseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
#endif
}
constexpr int RUN_AT_TICK = 3;
constexpr int OVERRUN_AT_TICK = 6;
// phase10-B3: the take of the sample this tick publishes on /t4/avail does
// 250 ms of work before returning, so the NEXT tick is late and the route
// from that take to /t4/answer exceeds its 180 ms while the tick itself is
// short.
constexpr int LATE_TICK_AFTER = 9;
} // namespace

void Handler::on_avail(const std_msgs::msg::Int32& msg) {
    if (msg.data == LATE_TICK_AFTER) {
        std::printf("[handler] took avail %d: 250 ms before the next tick\n", msg.data);
        busy_ms(250);
    }
}

void Handler::on_timer() {
    tick_++;
    std_msgs::msg::Int32 msg;
    msg.data = tick_;
    const uint32_t t0 = now_us();
    (void)pub_.publish(msg);
    const uint32_t t1 = now_us();
    // phase10-B3: the route's output (the answer to the last take of
    // /t4/avail), then this tick's sample of /t4/avail, which the handler
    // takes itself (same session, local delivery).
    (void)answer_.publish(msg);
    const uint32_t t2 = now_us();
    (void)avail_.publish(msg);
    const uint32_t t3 = now_us();
    // What each publish cost this tick: a remote-only one, another, and the
    // one the handler also takes (local delivery). Read under a fixed QEMU
    // icount, where guest time counts instructions, this is a series a test
    // can hold a ceiling on.
    std::printf("[handler] publish cost tick=%d state=%u answer=%u avail=%u us\n", tick_,
                static_cast<unsigned>(t1 - t0), static_cast<unsigned>(t2 - t1),
                static_cast<unsigned>(t3 - t2));
    if (tick_ == 1) {
        busy_ms(80); // INIT: start-up work over the budget, before arming
    }
    if (tick_ == RUN_AT_TICK) {
        std::printf("[handler] RUN at tick %d: arming the monitors\n", tick_);
        ::rclcpp::arm_monitors();
    }
    // Issue 2508: the overrun is sized for headroom on BOTH sides of the
    // 180 ms `react` budget. The whole dispatch (this busy-wait plus three
    // publishes and a printf) must stay under the callback-level 180 ms row
    // on /t4/answer: on mps2/an385 under the board's `shift=auto` icount the
    // publishes read ~37 ms, so 150 ms read 189 and fired it. Tick 6's route
    // (the take waits one period, then this) must still exceed 180. At 110 ms
    // both margins are about 30 ms even there. Issue 2971: that ~37 ms was
    // QEMU's adaptive shift, not the publishes, which cost under 1 ms at a
    // fixed shift, the icount the QEMU cell now boots at.
    if (tick_ == OVERRUN_AT_TICK) {
        std::printf("[handler] overrun at tick %d: 110 ms\n", tick_);
        busy_ms(110);
    }
    std::printf("[handler] tick=%d\n", tick_);
}

Handler::Handler(::rclcpp::NodeHandle h) : ::rclcpp::NodeWithTimers<1>(h, "handler") {
    ::setvbuf(stdout, nullptr, _IOLBF, 0);
    pub_ = create_publisher_in<std_msgs::msg::Int32>("/t4/state");
    answer_ = create_publisher_in<std_msgs::msg::Int32>("/t4/answer");
    avail_ = create_publisher_in<std_msgs::msg::Int32>("/t4/avail");
    create_subscription_in<std_msgs::msg::Int32, Handler, &Handler::on_avail>(
        "/t4/avail", ::rclcpp::QoS(1));
    create_wall_timer_in<Handler, &Handler::on_timer>(100);
}

} // namespace violation_pkg
