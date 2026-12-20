# `custom-transport-listener` — linux / rust

Standalone copy-out example: copy this directory anywhere, nothing above it
is required ([example directory layout](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0026-example-directory-layout.md)).

## Build

A one-package workspace: `src/native_custom_transport_listener` holds the program, and
`src/native_custom_transport_listener_bringup` holds the `system.toml` that says what to build. The
program keeps its own `main`, which is what this example demonstrates, so
every image names it as its owned entry (`entry = "native_custom_transport_listener"`) and `nros build`
builds it rather than generating one.

```bash
cp -r examples/linux/rust/custom-transport-listener ~/my-custom-transport-listener && cd ~/my-custom-transport-listener
source /path/to/nano-ros/activate.sh     # puts that checkout's nros on PATH
nros build native_custom_transport_listener_bringup:linux
```

## Run

Needs a zenoh router (`ros2 run rmw_zenoh_cpp rmw_zenohd`).

```bash
nros run linux
```

## Config

Board, RMW, domain and locator: `src/native_custom_transport_listener_bringup/system.toml`
(`[image.*]` + `[system]`). No build command carries any of
them. `src/native_custom_transport_listener/Cargo.toml` names the board crate it calls into
(`nros-board-linux`); its RMW and edition features come from the
`native_custom_transport_listener_nros_derived` adapter crate `nros build` generates from the bringup.

Copy-out contract + the full example matrix: [`examples/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md).
