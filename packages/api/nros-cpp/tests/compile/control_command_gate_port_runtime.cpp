// GitHub #6934, #6935, #6936 -- the rclcpp surface Autoware's
// `autoware_control_command_gate` (autoware_universe 0.53.2) uses, found by
// the L4 safety-island port. The blocks marked UPSTREAM are that package's
// code, unmodified (Apache-2.0); everything else is this test's.
//
// What this RUNS, on the real `libnros_cpp.a` + the stub backend:
//
//   1. `std::optional` and `std::isfinite` with nothing but the rclcpp and
//      diagnostic_updater headers included, as upstream's files do
//      (`common/timeout_diagnostics.hpp`, `command/subscription.cpp`);
//   2. `RCLCPP_ERROR_STREAM_THROTTLE(logger_, *clock_, 1000, "..." + name)`
//      with a `std::string` operand: one record, then throttled;
//   3. `diag_(this, 0.5)` declares `diagnostic_updater.period` = 0.5 and
//      `diagnostic_updater.use_fqn` = false on the node, and a period the node
//      already holds (a parameter file's, or a second updater's) is the one
//      the updater runs at.

#include <diagnostic_updater/diagnostic_updater.hpp>
#include <rclcpp/rclcpp.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <string>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    nros_stub_rmw_set_accept_entities(true);
    nros_stub_rmw_set_entity_wake_supported(false);
    (void)nros_stub_rmw_register();
}

namespace {

int g_failures = 0;

void check(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++g_failures;
    }
}

size_t g_invalid_records = 0;

extern "C" void capture_sink(void*, rcl_log_severity_t, const char*, size_t, const char* message,
                             size_t message_len, const char*, size_t, uint32_t, uint64_t) {
    static const char needle[] = "invalid control from ";
    if (message_len >= sizeof(needle) - 1 &&
        std::memcmp(message, needle, sizeof(needle) - 1) == 0) {
        ++g_invalid_records;
    }
}

} // namespace

namespace autoware::control_command_gate {

// Test-local stand-ins for the autoware_control_msgs fields the snippet reads.
struct Control {
    struct {
        float velocity = 0.0f;
        float acceleration = 0.0f;
        float jerk = 0.0f;
    } longitudinal;
    struct {
        float steering_tire_angle = 0.0f;
        float steering_tire_rotation_rate = 0.0f;
    } lateral;
};

// clang-format off
// UPSTREAM: src/command/subscription.cpp (validate_command).
bool validate_command(const Control & msg)
{
  if (!std::isfinite(msg.longitudinal.velocity)) return false;
  if (!std::isfinite(msg.longitudinal.acceleration)) return false;
  if (!std::isfinite(msg.longitudinal.jerk)) return false;
  if (!std::isfinite(msg.lateral.steering_tire_angle)) return false;
  if (!std::isfinite(msg.lateral.steering_tire_rotation_rate)) return false;
  return true;
}
// END UPSTREAM
// clang-format on

class CommandSubscription {
  public:
    CommandSubscription(const std::string& name, rclcpp::Node& node)
        : source_name_(name), clock_(node.get_clock()), logger_(node.get_logger()) {}

    int sent_ = 0;

    // clang-format off
    // UPSTREAM: src/command/subscription.cpp (on_control), with the call
    // that forwards a valid command replaced by a count.
    void on_control(const Control & msg)
    {
      // NOTE: The control command filter does not handle NaN.
      if (!validate_command(msg)) {
        RCLCPP_ERROR_STREAM_THROTTLE(logger_, *clock_, 1000, "invalid control from " + source_name_);
        return;
      }
      ++sent_;
    }
    // END UPSTREAM
    // clang-format on

  private:
    std::string source_name_;
    rclcpp::Clock::SharedPtr clock_;
    rclcpp::Logger logger_;
};

// clang-format off
// UPSTREAM: src/common/timeout_diagnostics.hpp (the class's data members).
class TimeoutStamp {
  public:
    std::optional<rclcpp::Time> last_stamp_;
};
// END UPSTREAM
// clang-format on

class Gate : public rclcpp::Node {
  public:
    // clang-format off
    // UPSTREAM: src/control_command_gate.cpp, the Updater's construction.
    explicit Gate(const rclcpp::NodeOptions & options)
    : Node("control_command_gate", options), diag_(this, 0.5)
    // END UPSTREAM
    // clang-format on
    {
        diag_.setHardwareID("none");
    }
    diagnostic_updater::Updater diag_;
};

} // namespace autoware::control_command_gate

int main(int argc, char** argv) {
    using namespace autoware::control_command_gate;
    rclcpp::init(argc, argv);
    if (!rclc_log_add_sink(&capture_sink, nullptr)) {
        std::fprintf(stderr, "FAIL: rclc_log_add_sink refused the sink\n");
        return 1;
    }
    {
        auto gate = std::make_shared<Gate>(rclcpp::NodeOptions{});

        // (1) + (2)
        CommandSubscription sub("joystick", *gate);
        Control ok;
        sub.on_control(ok);
        check(sub.sent_ == 1, "a finite control passes validate_command");
        Control bad;
        bad.longitudinal.velocity = std::numeric_limits<float>::quiet_NaN();
        for (int i = 0; i < 5; ++i) {
            sub.on_control(bad);
        }
        check(sub.sent_ == 1, "a NaN control is refused by std::isfinite");
        check(g_invalid_records == 1,
              "RCLCPP_ERROR_STREAM_THROTTLE logs the std::string operand once, then throttles");
        TimeoutStamp stamp;
        check(!stamp.last_stamp_, "std::optional<rclcpp::Time> starts empty");
        stamp.last_stamp_ = gate->now();
        check(stamp.last_stamp_.has_value(), "...and holds a stamp");

        // (3) the upstream construction declares both parameters.
        check(gate->diag_.getPeriod() == 0.5, "diag_(this, 0.5) runs at 0.5 s with no override");
        check(gate->has_parameter("diagnostic_updater.period"),
              "the updater declares diagnostic_updater.period");
        check(gate->get_parameter<double>("diagnostic_updater.period") == 0.5,
              "...with the constructor's period as its default");
        check(gate->has_parameter("diagnostic_updater.use_fqn"),
              "the updater declares diagnostic_updater.use_fqn");
        check(!gate->get_parameter<bool>("diagnostic_updater.use_fqn"), "...false by default");

        // A period the node already holds wins over the constructor's.
        auto island = std::make_shared<rclcpp::Node>("island_gate");
        (void)island->declare_parameter("diagnostic_updater.period", rclcpp::ParameterValue(0.01));
        diagnostic_updater::Updater fast(island, 0.5);
        check(fast.getPeriod() == 0.01, "a declared diagnostic_updater.period sets the period");
    }
    rclcpp::shutdown();
    if (g_failures != 0) {
        std::fprintf(stderr, "control_command_gate_port_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("control_command_gate_port_runtime: OK\n");
    return 0;
}
