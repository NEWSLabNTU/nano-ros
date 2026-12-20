# `listener` — threadx-linux / rust

Standalone copy-out example: copy this directory anywhere, nothing above it
is required ([example directory layout](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0026-example-directory-layout.md)).

## Build

A single-node workspace: the node package is `src/threadx_linux_rs_listener`,
and `src/threadx_linux_rs_listener_bringup` holds the `system.toml` that says
what to build. `nros build` generates the entry that boots the node.

```bash
cp -r examples/threadx-linux/rust/listener ~/my-listener && cd ~/my-listener
source /path/to/nano-ros/activate.sh     # puts that checkout's nros on PATH
nros build threadx-linux
```

## Run

Needs a zenoh router (`ros2 run rmw_zenoh_cpp rmw_zenohd`).
`nros build` prints the binary's path: the generated entry,
`build/threadx-linux-zenoh/threadx_linux_entry/target/debug/threadx_linux_entry`.

## Config

Board, RMW, domain and locator: `src/threadx_linux_rs_listener_bringup/system.toml`
(`[image.threadx-linux]` + `[system]`). No build command
carries any of them, and `src/threadx_linux_rs_listener/Cargo.toml` names no
board crate: the generated entry states the board, its RMW backend and its
runtime, so switching board is the `[image.*] board` line and
nothing else.

Copy-out contract + the full example matrix: [`examples/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md).
