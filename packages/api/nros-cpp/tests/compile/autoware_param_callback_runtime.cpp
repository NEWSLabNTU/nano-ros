// GitHub #7083 -- the MPC lateral controller's parameter callback, in upstream's
// shape (autoware_mpc_lateral_controller 2.1.0, Apache-2.0): a member
// `rclcpp::Node::OnSetParametersCallbackHandle::SharedPtr`, registered with
// `add_on_set_parameters_callback(std::bind(&C::paramCallback, this, _1))`,
// whose callback takes `const std::vector<rclcpp::Parameter>&` and returns
// `rcl_interfaces::msg::SetParametersResult`. A RUN against the
// `param-services` archive: a rejecting callback blocks the write and the old
// value stays.

#include <cstdio>
#include <functional>
#include <memory>
#include <vector>

#include <rclcpp/rclcpp.hpp>

#include <rcl_interfaces/msg/set_parameters_result.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

// The stub RMW backend, accepting entities, as the other runtime probes register it.
extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    nros_stub_rmw_set_accept_entities(true);
    nros_stub_rmw_set_entity_wake_supported(false);
    (void)nros_stub_rmw_register();
}

static int failures = 0;
#define CHECK(cond)                                                                                \
    do {                                                                                           \
        if (!(cond)) {                                                                             \
            std::printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond);                            \
            ++failures;                                                                            \
        }                                                                                          \
    } while (0)

// ---- the MPC controller's parameter callback (upstream's shape) ------------
class MpcLike {
  public:
    explicit MpcLike(rclcpp::Node& node) {
        using std::placeholders::_1;
        m_set_param_res =
            node.add_on_set_parameters_callback(std::bind(&MpcLike::paramCallback, this, _1));
    }
    int calls = 0;

  private:
    rcl_interfaces::msg::SetParametersResult
    paramCallback(const std::vector<rclcpp::Parameter>& parameters) {
        rcl_interfaces::msg::SetParametersResult result;
        result.successful = true;
        result.reason = "success";
        for (const auto& p : parameters) {
            ++calls;
            if (p.get_name() == "mpc_prediction_horizon" && p.as_int() < 1) {
                result.successful = false;
                result.reason = "horizon must be positive";
            }
        }
        return result;
    }

    rclcpp::Node::OnSetParametersCallbackHandle::SharedPtr m_set_param_res;
};

int main(int argc, char** argv) {
    rclcpp::init(argc, argv);
    auto node = std::make_shared<rclcpp::Node>("mpc_like");

    // A rejecting callback blocks the write; an accepted one goes through.
    node->declare_parameter("mpc_prediction_horizon", 50);
    MpcLike mpc(*node);
    auto ok = node->set_parameter(rclcpp::Parameter("mpc_prediction_horizon", 40));
    CHECK(ok.successful);
    auto bad = node->set_parameter(rclcpp::Parameter("mpc_prediction_horizon", 0));
    CHECK(!bad.successful);
    CHECK(node->get_parameter("mpc_prediction_horizon").as_int() == 40);
    CHECK(mpc.calls == 2);

    rclcpp::shutdown();
    if (failures) {
        std::printf("mpc parameter callback: %d check(s) failed\n", failures);
        return 1;
    }
    std::printf("mpc parameter callback: every check passes\n");
    return 0;
}
