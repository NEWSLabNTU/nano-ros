---
id: 3113
title: "The image entry constructs only `X(NodeHandle)`, so a stock `X(const NodeOptions&)` component does not build on the image road"
status: open
type: limitation
severity: medium
area: [cpp, codegen]
related: [phase-599, rfc-0089]
found: 2026-12-04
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
Autoware component registers. Work: [phase-599](../roadmap/phase-599-rclcpp-porting-gaps-l4.md) W2.
