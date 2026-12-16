// GitHub #6969 -- MUST FAIL to compile: `rclcpp::SyncParametersClient` exists
// as a name so a header that mentions it in an uncalled template parses (see
// `autoware_utils_polling_runtime.cpp`), and refuses any code that USES it.
// `just check cpp-headers` requires the failure AND the refusal text.
//
// With `-DNROS_SYNC_PARAMS_CONTROL` it names the type without using it, and
// MUST compile: the control that proves the failure is the use, not the
// include.

#include <rclcpp/rclcpp.hpp>

#if !defined(NROS_SYNC_PARAMS_CONTROL)
int use(rclcpp::Node* node) {
    auto client = std::make_shared<rclcpp::SyncParametersClient>(node, "remote");
    return client->get_parameter<int>("p");
}
#else
template <typename NodeT> int unused(NodeT* node) {
    auto client = std::make_shared<rclcpp::SyncParametersClient>(node, "remote");
    return client->template get_parameter<int>("p");
}
#endif

int main() {
    return 0;
}
