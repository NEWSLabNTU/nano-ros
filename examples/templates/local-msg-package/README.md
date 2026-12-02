# local-msg-package — fixture

Demonstrates nano-ros's **ROS-convention codegen**:

* `src/local_msgs/` — a **verbatim** ROS 2 msg package (stock `package.xml` +
  stock `CMakeLists.txt` calling `rosidl_generate_interfaces(...)`). Zero
  nano-ros-specific lines in the package's files. The same directory builds
  unchanged under `colcon build`.

* `src/extra_msgs/` — second workspace msg pkg with `<depend>local_msgs
  </depend>`; proves topo-sort + cross-workspace deps.

* `src/consumer/` — a **verbatim** ROS 2 C++ consumer node, **pulling msgs
  from both the workspace and the AMENT_PREFIX_PATH** (the stock ROS
  install). Includes:
    * `local_msgs::msg::Greeting`  — workspace
    * `extra_msgs::msg::Echo`      — workspace (depends on local_msgs)
    * `geometry_msgs::msg::Point`  — AMENT (`/opt/ros/.../share/geometry_msgs`)
    * `sensor_msgs::msg::Imu`      — AMENT (transitively pulls geometry_msgs
                                      + std_msgs)

  All four pkgs resolve through the same `find_package(<pkg>)` call shape —
  the smart Find-stub walks the layered search path
  (`NROS_INTERFACE_SEARCH_PATH > AMENT_PREFIX_PATH > bundled`) and routes
  each pkg's codegen identically regardless of which layer it lived in.

* `src/rust_consumer/` — Rust sibling of the C++ consumer, as a node package
  (`src/lib.rs`, no `main`). Same four-msg-family coverage.

* `src/consumer_bringup/` and `src/rust_consumer_bringup/` — what each program
  runs on: the board, the RMW and the image, in `system.toml`.
  `consumer_bringup` names the stock `consumer` package as its image's entry,
  so its own `main` boots; `rust_consumer_bringup` names the Rust node, and
  `nros build` generates the entry that boots it.

* No root build file. `nros build` builds both images: for the C++ consumer it
  generates the cmake root a stock ament package needs (nano-ros,
  `NROS_INTERFACE_SEARCH_PATH` at `./src/`, the rclcpp / ament surface); the
  msg pkgs are not built on their own — their bindings are generated into the
  packages that use them.

## Build

```sh
source /path/to/nano-ros/activate.sh   # puts that checkout's nros on PATH
nros configure
nros build                             # both images
```

Each bringup declares `default_images = ["linux"]`, so a bare `nros build`
builds both programs. To build one, name it as `<bringup>:<image>`, for
example `nros build rust_consumer_bringup:linux`: both bringups name their
image `linux`, so the bare id is ambiguous here. `nros build` prints where
each artifact landed:

* `build/posix-zenoh-linux-consumer_bringup-linux/cmake/pkg/consumer/consumer`
* `build/posix-zenoh/linux_entry/target/debug/linux_entry` (the Rust consumer)

### Running it — which RMW, and whether you need a router

**This template declares `rmw = "zenoh"`** in both bringups'
`system.toml`. That line, not anything in the node source, is what decides the
transport — so read it before following the commands below, and re-read it if
you change it.

zenoh needs a router to be up first:

```sh
ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' \
  ros2 run rmw_zenoh_cpp rmw_zenohd &
./build/posix-zenoh/linux_entry/target/debug/linux_entry   # publishes on /greetings, /echoes, /points, /imu
```

Change `rmw` in a bringup's `system.toml` and the run step changes with it —
**`cyclonedds` needs no router at all**. Note that `nros new --workspace`
defaults to `--rmw cyclonedds`, so a workspace you scaffold yourself will *not*
need the router line above; this template is the zenoh case.

Re-run `nros configure` after editing any `.msg` file; `nros configure --check`
exits non-zero if the generated crates are stale.

## What's exercised

| Codegen piece | Where |
|---|---|
| `rosidl_generate_interfaces(...)` wrapper | `src/local_msgs/CMakeLists.txt` |
| Message-package resolver (`cmake/find/_NrosFindRosMsgPackage.cmake`) | `find_package(local_msgs)` in `src/consumer/CMakeLists.txt` |
| Per-pkg Find delegators | `find_package(std_msgs)` |
| Workspace Find-stub auto-emit | `NROS_INTERFACE_SEARCH_PATH=./src` → auto-emits `Findlocal_msgs.cmake` so the consumer resolves it |
| `nros_workspace_interfaces()` bulk + topo-sort | `local_msgs` built before `extra_msgs` automatically |
| Mixed workspace + AMENT msg sources | `find_package(local_msgs)` + `find_package(geometry_msgs)` resolve identically; codegen wires both |
| Multi-level dep closure cache (`_NROS_PKG_<pkg>_GENERATED_RS_FILES`) | `sensor_msgs` FFI sees `std_msgs` types even though `std_msgs` was generated indirectly via `local_msgs` earlier in the configure pass |
| `${pkg}::${pkg}` upstream-shape link target | `target_link_libraries(consumer local_msgs::local_msgs)` |

## Cross-build parity

The C++ consumer and the msg packages are stock ROS 2 packages
(`ament_cmake`), so an upstream ROS 2 build compiles the same source:

```sh
cd src
colcon build --packages-up-to consumer   # upstream ROS 2 build of the same source
```

Both build systems compile the same `consumer.cpp` against the same
`local_msgs/msg/Greeting.msg`; the difference is just which RCL implementation
links in. The Rust consumer and the two bringups are `nros_cargo` /
`nros_cmake` packages, which colcon builds only with the `colcon_nano_ros`
extension installed.
