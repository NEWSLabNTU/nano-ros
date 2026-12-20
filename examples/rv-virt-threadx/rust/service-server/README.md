# `service-server` — rv-virt-threadx / rust

Standalone copy-out example: copy this directory anywhere, nothing above it
is required ([example directory layout](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0026-example-directory-layout.md)).

## Build

A single-package workspace: the package is `src/rv_virt_threadx_service_server`, and
`src/rv_virt_threadx_service_server_bringup` holds the `system.toml` that says what to build. The
package keeps its own `CMakeLists.txt`, which imports the Rust crate as a
staticlib, and each image names the package as its `entry`, so `nros build`
builds it on the CMake road.

```bash
cp -r examples/rv-virt-threadx/rust/service-server ~/my-service-server && cd ~/my-service-server
source /path/to/nano-ros/activate.sh     # puts that checkout's nros on PATH
nros build rv-virt-threadx               # or rv-virt-threadx-cyclonedds
```

## Run

Cross-built. SDK env comes from `source activate.sh` in the checkout;
QEMU / flashing steps live in the [rv-virt-threadx README](https://github.com/nano-ros-project/nano-ros/blob/main/examples/rv-virt-threadx/README.md).

`nros build` prints the image's path and the QEMU command that boots it: the
package's own executable, `riscv64_threadx_rust_service_server`, under
`build/<coord>/cmake/pkg/rv_virt_threadx_service_server/`.

## Config

Board, RMW, domain and locator: `src/rv_virt_threadx_service_server_bringup/system.toml`
(`[image.*]` + `[system]`). No build command carries any of them.

Switching board is two edits, not one: the `[image.*] board` line
and the board crate the package names in `Cargo.toml`'s `[dependencies]`.

Copy-out contract + the full example matrix: [`examples/README.md`](https://github.com/nano-ros-project/nano-ros/blob/main/examples/README.md).
