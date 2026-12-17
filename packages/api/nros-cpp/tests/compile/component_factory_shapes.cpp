// SPDX-License-Identifier: Apache-2.0
// Every constructor shape `RCLCPP_COMPONENTS_REGISTER_NODE` accepts, registered
// once each. The macro defines the image entry's factory for the class, a
// non-template function whose body is compiled wherever the macro is used, so
// compiling this TU is the check that each shape is constructible by it. The
// hosted build adds `Class(std::string)`; `NROS_PROBE_NO_SHAPE` adds a class
// with none, which must FAIL to compile (the negative control).
#include <rclcpp/rclcpp.hpp>

namespace probe {
class WithHandle : public rclcpp::Node {
  public:
    explicit WithHandle(rclcpp::NodeHandle h) : rclcpp::Node(h, "with_handle") {}
};
class WithOptions : public rclcpp::Node {
  public:
    explicit WithOptions(const rclcpp::NodeOptions& o) : rclcpp::Node("with_options", o) {}
};
class DefaultOnly : public rclcpp::Node {
  public:
    DefaultOnly() : rclcpp::Node("default_only") {}
};
#if defined(NROS_CPP_HAS_STD_STRING)
class NamedOnly : public rclcpp::Node {
  public:
    explicit NamedOnly(const std::string& name) : rclcpp::Node(name.c_str()) {}
};
#endif
// Both nano-ros's shape and upstream's: the entry builds it through the
// handle, the generated main (hosted) through `NodeOptions`.
class BothShapes : public rclcpp::Node {
  public:
    explicit BothShapes(rclcpp::NodeHandle h) : rclcpp::Node(h, "both") {}
    explicit BothShapes(const rclcpp::NodeOptions& o) : rclcpp::Node("both", o) {}
};
#if defined(NROS_PROBE_NO_SHAPE)
class NoShape : public rclcpp::Node {
  public:
    explicit NoShape(int) : rclcpp::Node("no_shape") {}
};
#endif
} // namespace probe

#include <rclcpp_components/register_node_macro.hpp>
RCLCPP_COMPONENTS_REGISTER_NODE(probe::WithHandle)
RCLCPP_COMPONENTS_REGISTER_NODE(probe::WithOptions)
RCLCPP_COMPONENTS_REGISTER_NODE(probe::DefaultOnly)
RCLCPP_COMPONENTS_REGISTER_NODE(probe::BothShapes)

// The shape the image entry picks for each, pinned.
using rclcpp::detail::component_entry_shape;
static_assert(component_entry_shape<probe::WithHandle>::value == 4u, "the handle");
static_assert(component_entry_shape<probe::WithOptions>::value == 3u, "NodeOptions");
static_assert(component_entry_shape<probe::DefaultOnly>::value == 2u, "Class()");
static_assert(component_entry_shape<probe::BothShapes>::value == 4u,
              "the entry prefers the handle (component.hpp says why)");
#if defined(NROS_CPP_HAS_STD_STRING)
RCLCPP_COMPONENTS_REGISTER_NODE(probe::NamedOnly)
static_assert(component_entry_shape<probe::NamedOnly>::value == 1u, "Class(std::string)");
#endif
#if defined(NROS_PROBE_NO_SHAPE)
RCLCPP_COMPONENTS_REGISTER_NODE(probe::NoShape)
#endif
