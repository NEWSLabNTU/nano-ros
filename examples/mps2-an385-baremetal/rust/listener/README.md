# `listener` — mps2-an385-baremetal / rust

Standalone copy-out example: copy this directory anywhere, nothing above it
is required ([example directory layout](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0026-example-directory-layout.md)).

## Build

A single-node workspace: the node package is `src/qemu_bsp_listener`, and
`src/qemu_bsp_listener_bringup` holds the `system.toml` that says what to
build. `nros build` generates the entry that boots the node.

```bash
cp -r examples/mps2-an385-baremetal/rust/listener ~/my-listener && cd ~/my-listener
source /path/to/nano-ros/activate.sh     # puts that checkout's nros on PATH
nros build mps2-an385-baremetal
```

## Run

Cross-built. SDK env comes from `source activate.sh` in the checkout;
QEMU / flashing steps live in the [mps2-an385-baremetal README](https://github.com/nano-ros-project/nano-ros/blob/main/examples/mps2-an385-baremetal/README.md).
`nros run mps2-an385-baremetal` builds the image and boots it under QEMU.

`nros build` prints the image's path: the generated entry
`mps2_an385_baremetal_entry`, under
`build/<coord>/mps2_an385_baremetal_entry/target/<triple>/debug/`
— `<triple>` is the board's Rust target.

The bringup's second image, `docker`, is the one the compose test
(`tests/qemu-baremetal`) runs: `nros build docker`.

## Config

Board, RMW, domain and locator: `src/qemu_bsp_listener_bringup/system.toml`
(`[image.mps2-an385-baremetal]` + `[system]`). No build
command carries any of them, and `src/qemu_bsp_listener/Cargo.toml` names no
board crate: the generated entry states the board, its RMW backend and its
runtime, so switching board is the `[image.*] board` line and
nothing else.

Copy-out contract + the full example matrix: [`examples/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md).
