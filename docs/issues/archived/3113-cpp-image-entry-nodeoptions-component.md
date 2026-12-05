---
id: 3113
title: "The image entry constructs only `X(NodeHandle)`, so a stock `X(const NodeOptions&)` component does not build on the image road"
status: resolved
type: limitation
severity: medium
area: [cpp, codegen]
related: [phase-599, rfc-0089]
found: 2026-12-04
resolved: 2026-12-05
resolved_in: "#5505: `rclcpp::detail::construct_component` builds either constructor shape, on the image entry and in `NROS_COMPONENT`"
---
## What happens
A stock component, `explicit X(const rclcpp::NodeOptions&)` plus
`RCLCPP_COMPONENTS_REGISTER_NODE(X)`, named in a `system.toml`
`[[component]]`, does not build on the image road.

- The generated entry
  (`packages/cli/nros-cli-core/src/codegen/entry/packs/entry/cpp/node_body.jinja`)
  constructs only `X(rclcpp::NodeHandle)`.
- With a NodeHandle-only constructor the macro fails instead:
  `no matching function for call to construct<X>(const rclcpp::NodeOptions&, const char*&)`.
- `register_node_macro.hpp` supports NodeOptions only on the ament-verb
  `main()` road, and only on a hosted build (`NROS_CPP_HAS_SHARED_PTR`).

Reported on GitHub as #5495 by the downstream L4 project (0.6.0-nros11,
Humble, zenoh, boards `linux` and `s32z270-freertos`).

## Want
The image entry accepts the stock NodeOptions constructor, so an unmodified
Autoware component registers. Work: [phase-599](../../roadmap/archived/phase-599-rclcpp-porting-gaps-l4.md) W2.

## Resolution (2026-12-05)

Done in #5505 (adc2075adf).

- The generated entry and `NROS_COMPONENT` construct a component through
  `rclcpp::detail::construct_component`, which takes `X(NodeHandle)` or
  `X(const NodeOptions&)`, hosted and freestanding (`decltype` probes, since
  Zephyr's minimal C++ library has no `std::is_constructible`).
- `RCLCPP_COMPONENTS_REGISTER_NODE` also accepts a NodeHandle-only class.
- `derived-sched-tasks-cpp`'s `stop_mode_operator` is now written in the
  stock shape and runs on its native image; the Zephyr sibling builds it
  freestanding. `component_nodeoptions_runtime.cpp` holds it under
  `just check cpp-runtime`.
