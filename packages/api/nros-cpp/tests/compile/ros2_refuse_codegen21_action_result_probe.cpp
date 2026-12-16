/*
 * NEGATIVE probe — an action Result type from codegen 21 or older.
 *
 * An action result travels as the whole GetResult_Response, one CDR stream,
 * serialized with the generated `Result::ffi_serialize_response`. A type from
 * an older generator has only `ffi_serialize` / `ffi_deserialize`. The action
 * templates must refuse it with ONE readable diagnostic that names the remedy,
 * never a missing-member error deep in a template (#6840).
 *
 * `just check cpp` requires this TU to FAIL with `REFUSED by nano-ros` and
 * `nros configure` in the text, and WITHOUT a "has no member" / "is not a member"
 * error.
 */

#include <rclcpp/rclcpp.hpp>

#include <rclcpp_action/server.hpp>

namespace {

// The shape codegen 21 emitted for a result: no response codec.
struct Payload {
    int32_t value{0};
    static const size_t SERIALIZED_SIZE_MAX = 32;
    static constexpr const char* TYPE_NAME = "test_msgs::action::dds_::Fib_";
    static constexpr const char* TYPE_HASH = "RIHS01_fib_stub";
    static int ffi_deserialize(const uint8_t*, size_t, Payload*) { return 0; }
    static int ffi_serialize(const Payload*, uint8_t*, size_t, size_t* out) {
        if (out) *out = 0;
        return 0;
    }
};

struct Fib {
    using Goal = Payload;
    using Result = Payload;
    using Feedback = Payload;
    static constexpr const char* TYPE_NAME = "test_msgs::action::dds_::Fib_";
};

} // namespace

int ros2_refuse_codegen21_action_result_probe(rclcpp_action::Server<Fib>& server,
                                              const uint8_t goal_id[16]);
int ros2_refuse_codegen21_action_result_probe(rclcpp_action::Server<Fib>& server,
                                              const uint8_t goal_id[16]) {
    (void)server.complete_goal(goal_id, rclcpp_action::GoalStatus::Succeeded, Payload{});
    return 0;
}
