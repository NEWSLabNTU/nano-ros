// issue 3113 -- the image entry constructs a stock rclcpp component, the shape
// `RCLCPP_COMPONENTS_REGISTER_NODE` registers: `X(const rclcpp::NodeOptions&)`
// whose `Node` base is `Node("its_name", options)`. It used to construct only
// `X(rclcpp::NodeHandle)`, so an unmodified Autoware component did not build.
//
// `rclcpp::detail::construct_component<X>(storage, handle)` is what the
// generated entry and `NROS_COMPONENT` call. For the NodeOptions shape it
// hands the launch's handle to the component's `Node` base, so the node opens
// on the entry's executor under the launch's name and namespace, exactly as
// the NodeHandle shape does. The scope must not leak: a node constructed
// afterwards opens as it would anywhere else.
//
// RUNTIME, because the questions are which name and which executor the node
// got. Also compiled FREESTANDING (no -DNROS_CPP_STD) with -fsyntax-only by
// `just check cpp-runtime`, because the image entry runs on RTOS boards.
//
// Real `libnros_cpp.a` + the stub backend.

#include <rclcpp/rclcpp.hpp>
#include <rclcpp/detail/component.hpp>
#include <rclcpp_components/register_node_macro.hpp>

extern "C" {
#include "stub_rmw_backend.h"
}

#include <cstdio>
#include <cstring>

extern "C" void nros_app_register_backends(void);
extern "C" void nros_app_register_backends(void) {
    (void)nros_stub_rmw_register();
}

namespace stock_pkg {
/// Upstream's component shape, unmodified.
class Stock : public rclcpp::Node {
  public:
    explicit Stock(const rclcpp::NodeOptions& options) : Node("stock_default", options) {}
};
} // namespace stock_pkg
RCLCPP_COMPONENTS_REGISTER_NODE(stock_pkg::Stock)

namespace handle_pkg {
/// The nano-ros component shape. With the macro beside it, this did not
/// compile on a hosted build: the macro's factory knew no NodeHandle form.
class HandleOnly : public rclcpp::Node {
  public:
    explicit HandleOnly(rclcpp::NodeHandle handle) : Node(handle, "handle_default") {}
};
} // namespace handle_pkg
RCLCPP_COMPONENTS_REGISTER_NODE(handle_pkg::HandleOnly)

namespace {

int g_failures = 0;

void check(bool cond, const char* what) {
    if (!cond) {
        ++g_failures;
        std::fprintf(stderr, "FAIL: %s\n", what);
    }
}

bool same(const char* a, const char* b) {
    return a != nullptr && b != nullptr && std::strcmp(a, b) == 0;
}

alignas(stock_pkg::Stock) unsigned char g_stock_buf[sizeof(stock_pkg::Stock)];
alignas(handle_pkg::HandleOnly) unsigned char g_handle_buf[sizeof(handle_pkg::HandleOnly)];

} // namespace

int main() {
    if (!rclcpp::init_with_rmw(NROS_STUB_RMW_NAME, nullptr, 0, "i3113").ok()) {
        std::fprintf(stderr, "component_nodeoptions_runtime: init on the stub failed\n");
        return 1;
    }
    nros_stub_rmw_set_accept_entities(true);
    void* exec = rclcpp::global_handle();

    // --- the stock NodeOptions shape, under a launch name and namespace -----
    const rclcpp::NodeHandle launch(exec, "launch_stock", "/island");
    stock_pkg::Stock* stock =
        rclcpp::detail::construct_component<stock_pkg::Stock>(g_stock_buf, launch);
    check(stock != nullptr && stock->ok(), "a NodeOptions component comes up from the entry");
    check(same(stock->get_name(), "launch_stock"),
          "...named by the launch, not by its own literal");
    check(same(stock->get_namespace(), "/island"), "...in the launch's namespace");
    check(stock->executor_handle() == exec, "...on the entry's executor");
    check(rclcpp::detail::component_handle_scope() == nullptr,
          "the entry's handle is not left installed");

    // --- the scope does not leak into a node built afterwards ---------------
    {
        rclcpp::Node plain("plain_after");
        check(plain.ok() && same(plain.get_name(), "plain_after"),
              "a node constructed afterwards keeps its own name");
    }

    // --- the NodeHandle shape, with no launch name --------------------------
    const rclcpp::NodeHandle bare(exec);
    handle_pkg::HandleOnly* handle_only =
        rclcpp::detail::construct_component<handle_pkg::HandleOnly>(g_handle_buf, bare);
    check(handle_only != nullptr && handle_only->ok(), "a NodeHandle component still comes up");
    check(same(handle_only->get_name(), "handle_default"), "...under its own literal");

    // Released before the macro cases: the executor's node table is small.
    handle_only->~HandleOnly();
    stock->~Stock();

#if defined(NROS_CPP_HAS_SHARED_PTR)
    // --- the macro's factory on the ament road, for a NodeHandle class -----
    std::shared_ptr<rclcpp::Node> via_macro =
        nros_ament_component_detail::make_component<handle_pkg::HandleOnly>(rclcpp::NodeOptions(),
                                                                            "via_macro");
    check(via_macro && via_macro->ok() && same(via_macro->get_name(), "via_macro"),
          "RCLCPP_COMPONENTS_REGISTER_NODE builds a NodeHandle component, named by its caller");
    // (Its NodeOptions form is the macro's existing path, covered by the ament
    // verb tests; the stub's node table has no room for a fourth node here.)
#endif

    if (g_failures != 0) {
        std::fprintf(stderr, "component_nodeoptions_runtime: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("component_nodeoptions_runtime: OK\n");
    return 0;
}
