# Multi-Package Workspace Demo

> For the canonical 3-role (Node + Bringup + Entry) workspace pattern, see [`multi-node-workspace/`](../multi-node-workspace/). This template demonstrates a polyglot (Rust/C/C++) app-node workspace.

A concrete Pattern A workspace with mixed C / C++ / Rust
packages sharing one nano-ros source tree.

## Layout

```
multi-package-workspace/
├── README.md
├── build-all.sh                   # `nros configure` + `nros build`
└── src/
    ├── pkg_c_talker/              # C node package — publishes /chatter
    │   ├── package.xml
    │   ├── CMakeLists.txt
    │   └── src/Talker.c
    ├── pkg_c_talker_bringup/      # what the C talker runs on
    │   ├── package.xml
    │   └── system.toml
    ├── pkg_cpp_listener/          # C++ node package — subscribes /chatter
    │   ├── package.xml
    │   ├── CMakeLists.txt
    │   └── src/{Listener.cpp,Listener.hpp}
    ├── pkg_cpp_listener_bringup/  # what the C++ listener runs on
    │   ├── package.xml
    │   └── system.toml
    ├── pkg_rust_publisher/        # Rust node package — alt publisher
    │   ├── package.xml
    │   ├── Cargo.toml
    │   └── src/lib.rs
    └── pkg_rust_publisher_bringup/  # what the Rust publisher runs on
        ├── package.xml
        └── system.toml
```

Each node package holds only its node: no `main`, no board, no root build file.
Each bringup's `system.toml` names the board, the RMW and the node, and
its one `[image.*]` (`c_talker`, `cpp_listener`, `rust_publisher`) is the
program `nros build` generates an entry for and builds.
Three bringups, so three independent programs that talk over `/chatter`.

There is no `.cargo/config.toml` and no workspace-root `Cargo.toml` or
`CMakeLists.txt`: `nros configure` writes what each image needs under `build/`,
and the build reads it from there.

## What it shows

* **Three languages, one workflow.** C (rclc-shaped), C++ (rclcpp-shaped) and
  Rust (rclrs-shaped) node packages co-exist, and one `nros build` builds all
  three programs.
* **The node is portable; the bringup decides where it runs.** Switching board
  is editing `[image.*] board` in a bringup and re-running `nros configure`;
  the node packages do not change.
* **Registry-style Rust dependencies.** The Rust package names nano-ros crates
  by version, and `nros configure` resolves them against the nano-ros it
  finds, so the template still builds when copied out of this checkout.

## Prerequisites

Bootstrap the nano-ros checkout once:

```bash
cd <nano-ros-checkout>
./scripts/bootstrap.sh                  # builds the `nros` CLI from source
source ./activate.sh
nros setup linux --rmw zenoh           # host toolchains + the zenoh router
```

No install step: the source tree IS the consumption surface.

## Build

```bash
cd examples/templates/multi-package-workspace
nros configure
nros build                             # all three images; or ./build-all.sh
```

Each bringup declares its image as its default (`default_images`), so a bare
`nros build` builds every program; `nros build c_talker` builds one.
`nros build` prints where each artifact landed:

* `build/posix-zenoh-linux-pkg_c_talker_bringup-c_talker/cmake/c_talker_entry`
* `build/posix-zenoh-linux-pkg_cpp_listener_bringup-cpp_listener/cmake/cpp_listener_entry`
* `build/posix-zenoh/rust_publisher_entry/target/debug/rust_publisher_entry` (the Rust publisher)

## Run

In separate terminals:

```bash
# 1. zenoh router (background)
ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd &

# 2. C talker
./build/posix-zenoh-linux-pkg_c_talker_bringup-c_talker/cmake/c_talker_entry

# 3. C++ listener (in another terminal)
./build/posix-zenoh-linux-pkg_cpp_listener_bringup-cpp_listener/cmake/cpp_listener_entry
```

Each listener should print `received: N` once per second.

For a Rust↔C interop demo, swap step 2 with:

```bash
./build/posix-zenoh/rust_publisher_entry/target/debug/rust_publisher_entry
```

The C++ listener picks up either publisher's stream — both round-trip
through the same `std_msgs/Int32` wire format.

## Colcon integration

Every package declares itself in `package.xml`, so `colcon build` discovers
them; with the `colcon_nano_ros` extension installed it builds them through
`nros` (`build_type` `nros_cmake` / `nros_cargo`).

## Open follow-ups

* A workspace-level `Cargo.toml` is **not** the plan and will not arrive: a
  workspace is a directory of packages with no root build file, and the cargo
  settings an image needs are generated per image under `build/`.
