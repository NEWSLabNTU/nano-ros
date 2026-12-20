# `component-node-poc` — test bin / cpp

**Not a user example** (phase-499 W7, RFC-0089 amendment 2026-10-13). It drives
`rclcpp::board::LinuxBoard::run_components` from `<rclcpp/detail/main.hpp>`, the entry
machinery the generated entry owns, so it lives with the test bins; a user
image declares its nodes in `system.toml` + a launch file instead (see
`examples/workspaces/features`). Kept as a build fixture.

Standalone: nothing above this directory is required ([RFC-0026](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0026-example-directory-layout.md)).

## Build

A one-package workspace: `src/component_node_poc` holds the program, and
`src/component_node_poc_bringup` holds the `system.toml` that says what to build. The
program keeps its own `main`, so the `linux` image names it as its owned entry
(`entry = "component_node_poc"`) and `nros build` builds it rather than generating one.

```bash
cp -r packages/testing/nros-tests/bins/component-node-poc ~/my-component-node-poc && cd ~/my-component-node-poc
source /path/to/nano-ros/activate.sh     # puts that checkout's nros on PATH
nros build component_node_poc_bringup:linux
```

No `nros configure` here: a C/C++ package's message bindings are a CMake-time
output.

## Run

```bash
nros run linux
```

Needs a zenoh router (`ros2 run rmw_zenoh_cpp rmw_zenohd`).

## Config

Board, RMW, domain and locator: `src/component_node_poc_bringup/system.toml`
(`[image.linux]` + `[system]`, RFC-0098 D3/D5). No build command carries any
of them.

Copy-out contract + the full example matrix: [`examples/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md).
