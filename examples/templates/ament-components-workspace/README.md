# `ament-components-workspace` — upstream component registration, unchanged

A ROS 2 component package registers its node with
`rclcpp_components_register_node`, and an Autoware one often with
`autoware_agnocast_wrapper_register_node`. Both build here with their
`CMakeLists.txt` unchanged, beside a typed nano-ros component, in one image.

## Layout

- `src/stock_talker/` — `ament_cmake_auto` + `rclcpp_components_register_node`.
  An `rclcpp::Node` subclass publishing `std_msgs/String` on `/chatter`; its
  source ends in `RCLCPP_COMPONENTS_REGISTER_NODE(stock_talker::Talker)`.
- `src/agnocast_talker/` — the same component through `autoware_cmake` and
  `autoware_agnocast_wrapper_register_node`, in the other spellings Autoware
  packages use: sources given as `DIRECTORY src`, a plain
  `target_link_libraries`, an `EXECUTABLE` written with `${PROJECT_NAME}`, and
  `autoware_ament_auto_package()`. nano-ros has no agnocast, so the wrapper
  registers the rclcpp variant and ignores the executor keywords.
- `src/typed_listener/` — a typed component (`nano_ros_add_node`) that
  subscribes `/chatter`.
- `src/demo_bringup/` — `system.toml` and `launch/system.launch.xml`, which
  places all three. Each `exec` is the `EXECUTABLE` its package's register call
  names.
- `nros-codegen.toml` — bounds `std_msgs/String.data`, which its `.msg` leaves
  unbounded. Message field capacities go in this file, not in `nros.toml`.

- Three images of the same three nodes: `linux` (a host process), `freertos`
  (FreeRTOS on the host, board `freertos-posix`) and `zephyr` (Zephyr on an ARM
  board under QEMU, board `mps2-an385-zephyr`). On a board, a
  package's own program (the `EXECUTABLE` each register call names) is not
  built in a workspace build: the images are the bringup's.

A class registered by name alone is never included: the image's entry
constructs it through the factory `RCLCPP_COMPONENTS_REGISTER_NODE` defines in
the component's own source.

## Build

```sh
source /path/to/nano-ros/activate.sh   # puts that checkout's nros on PATH
nros configure
nros build linux        # or: nros build freertos, nros build zephyr
```

## Run

```sh
ZENOH_CONFIG_OVERRIDE='listen/endpoints=["tcp/127.0.0.1:7447"];scouting/multicast/enabled=false' ros2 run rmw_zenoh_cpp rmw_zenohd &
./build/posix-zenoh-linux-demo_bringup-linux/cmake/linux_entry
```

The listener prints a `Received:` line for each message either talker sends.
