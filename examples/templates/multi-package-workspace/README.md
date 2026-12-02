# Multi-Package Workspace Demo

> For several nodes in ONE program, see [`multi-node-workspace/`](../multi-node-workspace/): one bringup whose launch file composes two node packages into one image. Here each program is its own image: three node packages in three languages, one bringup each, and `nros build` generates every entry.

A workspace with a C, a C++ and a Rust node package, each with its own
bringup.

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

In one terminal, start the router and the C talker in the background, then the
C++ listener in the foreground:

```bash
ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd &
./build/posix-zenoh-linux-pkg_c_talker_bringup-c_talker/cmake/c_talker_entry &
./build/posix-zenoh-linux-pkg_cpp_listener_bringup-cpp_listener/cmake/cpp_listener_entry
```

The listener prints one line a second, for example:

```text
[pkg_cpp_listener] received: 1 (total=1)
[pkg_cpp_listener] received: 2 (total=2)
```

For a Rust↔C interop demo, start the Rust publisher instead of the C talker:

```bash
./build/posix-zenoh/rust_publisher_entry/target/debug/rust_publisher_entry &
```

The C++ listener picks up either publisher's stream — both round-trip
through the same `std_msgs/Int32` wire format.

## Colcon integration

Every package declares itself in `package.xml`, so `colcon build` discovers
them; with the `colcon_nano_ros` extension installed it builds them through
`nros` (`build_type` `nros_cmake` / `nros_cargo`).
