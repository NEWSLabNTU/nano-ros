// GitHub #6953 -- EXPECTED TO FAIL to compile: `ResultOf<bool>` has no bool
// conversion. Its conversion would read whether the CALL succeeded, while the
// upstream API it stands in for returns the ANSWER as a `bool`, so
// `if (!x.probe())` would compile and test the wrong thing.
//
// Built twice by `just check cpp`: as is, it must be refused with the
// static_assert's text; with `-DNROS_RESULTOF_BOOL_CONTROL` it spells the
// question `.ok()` / `.value()` and must compile, so the refusal is the
// conversion's and nothing else's.

#include "rclcpp/result.hpp"

namespace {

rclcpp::ResultOf<bool> probe() {
    return rclcpp::ResultOf<bool>::ok(false);
}

} // namespace

int main() {
    const rclcpp::ResultOf<bool> ready = probe();
#if defined(NROS_RESULTOF_BOOL_CONTROL)
    return (ready.ok() && ready.value()) ? 0 : 1;
#else
    return !ready ? 1 : 0;
#endif
}
