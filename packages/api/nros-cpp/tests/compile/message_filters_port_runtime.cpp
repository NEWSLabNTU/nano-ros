// GitHub #7477 (RFC-0159 D3) -- upstream message_filters 4.3.20, from the store,
// unchanged, driven the way Autoware's perception packages drive it: two
// inputs (`PassThrough`, on the same filter base class as `Subscriber`), and an
// `ApproximateTime` synchronizer, an `ExactTime` synchronizer and a
// `TimeSynchronizer` over them, with callbacks registered through `std::bind`
// of a member and of a free function, and through a member-function pointer
// (upstream's `registerCallback` does not take a bare lambda; Autoware never
// passes one). Checks the pairing against upstream's
// behaviour, a disconnected callback, and that message_filters' rcutils warning
// reaches nano-ros's log at WARN severity.
//
// Built by `just check message-filters` against nano-ros's C and C++
// libraries. The warning is read back through a log sink
// (`rclc_log_add_sink`), so it takes the real path: rcutils macro, nano-ros
// log, sink.

#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <functional>
#include <memory>
#include <string>

#include <message_filters/pass_through.h>
#include <message_filters/sync_policies/approximate_time.h>
#include <message_filters/sync_policies/exact_time.h>
#include <message_filters/synchronizer.h>
#include <message_filters/time_synchronizer.h>

// ---- nano-ros's log, read through a sink -----------------------------------
namespace {
int g_warns = 0;
std::string g_last_warn;

void record_warn(void*, rcl_log_severity_t severity, const char*, size_t, const char* message,
                 size_t message_len, const char*, size_t, uint32_t, uint64_t) {
    if (severity == RCLC_LOG_SEVERITY_WARN) {
        ++g_warns;
        g_last_warn.assign(message, message_len);
    }
}
} // namespace

// No session is opened, so no RMW backend is registered; the C API still names
// the hook a real image defines.
extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {}

// ---- Two stamped messages, shaped as generated ones are ---------------------
namespace test_msgs {
struct Stamp {
    int32_t sec = 0;
    uint32_t nanosec = 0;
};
struct Header {
    Stamp stamp;
    std::string frame_id;
};
struct Temperature {
    Header header;
    double temperature = 0.0;
};
struct FluidPressure {
    Header header;
    double fluid_pressure = 0.0;
};
} // namespace test_msgs

using test_msgs::FluidPressure;
using test_msgs::Temperature;
using TempPtr = std::shared_ptr<const Temperature>;
using PressPtr = std::shared_ptr<const FluidPressure>;

namespace {
int g_failures = 0;

void expect(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_failures;
    }
}

struct Counter {
    int pairs = 0;
    int late_pairs = 0; // pairs whose pressure carried the 3 ms offset
    void on_pair(const TempPtr& t, const PressPtr& p) {
        ++pairs;
        if (p->header.stamp.nanosec != 0u) {
            ++late_pairs;
        }
        if (static_cast<int>(t->temperature) != static_cast<int>(p->fluid_pressure) - 1000) {
            std::fprintf(stderr, "FAIL: a pair joined messages %d and %d\n",
                         static_cast<int>(t->temperature),
                         static_cast<int>(p->fluid_pressure) - 1000);
            ++g_failures;
        }
    }
};

TempPtr temperature(int n) {
    auto m = std::make_shared<Temperature>();
    m->header.stamp.sec = n;
    m->temperature = n;
    return m;
}

Counter g_tsync_count;
void count_tsync(const TempPtr& t, const PressPtr& p) { g_tsync_count.on_pair(t, p); }

PressPtr pressure(int n, uint32_t nanosec) {
    auto m = std::make_shared<FluidPressure>();
    m->header.stamp.sec = n;
    m->header.stamp.nanosec = nanosec;
    m->fluid_pressure = 1000.0 + n;
    return m;
}
} // namespace

int main() {
    expect(rclc_log_add_sink(&record_warn, nullptr), "a log sink is installed");
    using Approx = message_filters::sync_policies::ApproximateTime<Temperature, FluidPressure>;
    using Exact = message_filters::sync_policies::ExactTime<Temperature, FluidPressure>;

    message_filters::PassThrough<Temperature> temp_in;
    message_filters::PassThrough<FluidPressure> press_in;

    Counter approx_count;
    Counter exact_count;
    Counter& tsync_count = g_tsync_count;
    Counter dropped_count;

    message_filters::Synchronizer<Approx> approx(Approx(10), temp_in, press_in);
    approx.registerCallback(std::bind(&Counter::on_pair, &approx_count, std::placeholders::_1,
                                      std::placeholders::_2));
    message_filters::Synchronizer<Exact> exact(Exact(10), temp_in, press_in);
    exact.registerCallback(&Counter::on_pair, &exact_count);
    message_filters::TimeSynchronizer<Temperature, FluidPressure> tsync(temp_in, press_in, 10);
    tsync.registerCallback(std::bind(&count_tsync, std::placeholders::_1, std::placeholders::_2));

    // Registered, then disconnected before any message: never called.
    message_filters::Connection dropped = exact.registerCallback(&Counter::on_pair, &dropped_count);
    dropped.disconnect();

    // 60 pairs, one per second of stamp time; every fifth pressure is stamped
    // 3 ms after its temperature. The 60th pair only lets approximate time
    // settle on the 59th, so 59 pairs are counted.
    const int kPairs = 59;
    for (int n = 1; n <= kPairs + 1; ++n) {
        temp_in.add(temperature(n));
        press_in.add(pressure(n, (n % 5 == 0) ? 3000000u : 0u));
    }

    const int late = kPairs / 5; // n = 5, 10, ..., 55: 11 of the 59
    std::printf("approximate time %d pairs (%d late), exact time %d, time synchronizer %d\n",
                approx_count.pairs, approx_count.late_pairs, exact_count.pairs, tsync_count.pairs);
    expect(approx_count.pairs >= kPairs, "approximate time pairs every message");
    expect(approx_count.late_pairs >= late, "approximate time pairs the late ones too");
    expect(exact_count.pairs == kPairs + 1 - (kPairs + 1) / 5,
           "exact time pairs only equal stamps (60 less the 12 offset ones)");
    expect(exact_count.late_pairs == 0, "exact time never pairs an offset stamp");
    expect(tsync_count.pairs == exact_count.pairs, "TimeSynchronizer is exact time");
    expect(dropped_count.pairs == 0, "a disconnected callback is never called");

    // An out-of-order message: approximate time drops it, and says so once
    // through rcutils' RCUTILS_LOG_WARN_ONCE, which lands in nano-ros's log.
    approx.setInterMessageLowerBound(0, rclcpp::Duration(0, 500000000));
    const int warns_before = g_warns;
    temp_in.add(temperature(70));
    temp_in.add(temperature(70)); // closer than the 0.5 s lower bound
    expect(g_warns > warns_before, "message_filters' rcutils warning reaches the log at WARN");
    std::printf("logged warning: %s\n", g_last_warn.c_str());

    if (g_failures != 0) {
        std::fprintf(stderr, "%d check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("message_filters: every check passes\n");
    return 0;
}
