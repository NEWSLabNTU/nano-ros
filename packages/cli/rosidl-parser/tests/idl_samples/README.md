# IDL samples

Files ROS 2 installs, copied as they are, so the IDL parser's coverage of the
rosidl subset is tested with no ROS install:

- `test_msgs/` from `ros-jazzy-test-msgs` 2.0.4, Apache License 2.0: every
  field shape rosidl writes (fixed arrays as typedefs, bounded and unbounded
  sequences, bounded strings, wide strings, constants, defaults, nesting), plus
  services and actions.
- `diagnostic_msgs/msg/DiagnosticArray.idl` from `ros-jazzy-diagnostic-msgs`,
  Apache License 2.0: `#include` lines and scoped type names.

Each is what `rosidl_adapter` generates from the `.msg`, `.srv` or `.action`
beside it in that package. The whole installed set (886 files on Humble, 272
on Jazzy with `test_msgs` and `test_interface_files`) is swept on demand, on a
host that has it:

    cargo run -p rosidl-parser --example idl-sweep -- /opt/ros/jazzy/share
