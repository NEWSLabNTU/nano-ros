# Autoware's rcutils call sites (GitHub #7080)

`just check cpp-runtime` compiles these against nano-ros's `<rcutils/logging.h>`
and `<rcutils/allocator.h>`. The Autoware files are carried UNCHANGED, with
their Apache-2.0 headers, so a change to nano-ros that breaks them breaks here:

| File | Upstream | SHA-256 |
| --- | --- | --- |
| `autoware_utils_logging/logger_level_configure.hpp` | autoware_utils 1.11.0, `autoware_utils_logging/include/` | `f8ab4d06f54998d344b23937bee916ea2a3c0258bb3ced4d52b35d9ab7c04a04` |
| `ros_log_writer.cpp` | autoware_universe 0.53.2, `control/autoware_mpc_lateral_controller/src/` | `d32a047430c67622be19c98671d840b53e9196e9ddefe5a2289cb303e082800e` |
| `autoware/mpc_lateral_controller/ros_log_writer.hpp` | autoware_universe 0.53.2, `control/autoware_mpc_lateral_controller/include/` | `5640e00bf781d4681b18ed4ad887b653e74f664441596193f88039eb7ff6067a` |
| `autoware/mpc_lateral_controller/log_writer.hpp` | autoware_universe 0.53.2, same directory | `b84d02eaea403b8ad6336ef32e602db8c39da674537d996001191473cb4b3707` |

Written for this test:

- `logger_level_configure_instantiation.cpp` instantiates `LoggerLevelConfigure`,
  so its body is type-checked, not only parsed.
- `logging_demo/srv/config_logger.hpp` stands in for the codegen'd service: the
  shape `nros interface generate cpp` emits for Humble's `logging_demo/srv/ConfigLogger`,
  with the FFI entry points returning 0, so nothing generated is linked.
- `fmt/format.h` is empty: `log_writer.hpp` uses fmt only in a macro that
  `ros_log_writer.cpp` never expands.
