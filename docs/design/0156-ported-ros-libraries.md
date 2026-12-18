---
rfc: 0156
title: "Ported ROS libraries: where they live, how upstream is carried, how find_package reaches them"
status: Draft
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7068"]
supersedes: []
superseded-by: null
---

# RFC-0156 — Ported ROS libraries

**Status:** Draft

## Summary

A C++ package ported to nano-ros includes ROS libraries that are not messages and
not `rclcpp`: `tf2`'s math, `tf2_geometry_msgs`' conversions, `angles`, and so on.
This RFC fixes one shape for every such library: one directory per upstream
package, upstream files carried byte for byte from the ROS release nano-ros
targets and pinned by hash, nano-ros-authored replacements only for the headers
that need what nano-ros does not have, and a `Find<pkg>.cmake` so
`find_package(<pkg>)` and `ament_target_dependencies(<t> <pkg>)` work as an
ament package spells them.

## Motivation / problem

L4's trajectory follower ports Autoware 0.53.2's controllers nearly unmodified
(#7067). They call `tf2::getYaw`, `tf2::Quaternion` and `tf2::fromMsg`, and
include them as upstream spells them. The upstream headers cannot simply be
used: `tf2_geometry_msgs.hpp` includes KDL and `tf2_ros/buffer_interface.hpp`
(so `rclcpp` and `<future>`), and `tf2/utils.h` reaches `std::string`,
`std::chrono` and exceptions through `tf2/convert.hpp`. Yet the math under them
(`tf2/LinearMath`) is header-only, BSD, and needs only `<math.h>` and
`<cfloat>`. More libraries follow the same pattern (#7069 `angles`, #7070
`tf2_eigen`), so the shape is decided once, here.

`diagnostic_updater` already has this shape, authored rather than carried
(`packages/api/nros-diagnostic-updater/`, `cmake/find/Finddiagnostic_updater.cmake`).
This RFC names that shape and adds the carried half.

## Design

**D1 — One directory per upstream package.** `packages/api/nros-<pkg>/`, with
the upstream package name in hyphen form (`nros-tf2`, `nros-tf2-geometry-msgs`),
holding `include/` laid out exactly as upstream installs it and a
`CMakeLists.txt` defining an INTERFACE target `nros-<pkg>` and the alias
`<pkg>::<pkg>`. Two upstream packages are two directories, because ament finds
and links them separately and a port names them separately.

**D2 — Carried files are byte for byte, pinned by hash.** A header nano-ros can
use as it is ships unchanged, copied from the ROS release named in D4. The
package's `UPSTREAM.toml` records the upstream package, its version, its
licence, and the SHA-256 of every carried file. `scripts/check-ported-upstream.py`
recomputes them, so an edit to a carried file fails. A carried file is never
edited; when one does not compile somewhere, the fix goes around it (D5).
Carried files keep their licence headers, and `.clang-format-ignore` lists them.

Not a submodule: the files carried are a dozen headers out of a large
repository, a submodule pins a commit where the rule here pins the ROS
*release*, and nano-ros carries no patch line for them.

**D3 — Authored files replace only what cannot be carried.** A header whose
upstream needs something nano-ros does not provide (`rclcpp`, KDL, exceptions,
`std::string`, `std::chrono`, `rosidl_runtime_cpp`) is authored by nano-ros at
upstream's path, with upstream's names and signatures for the subset it
provides. It says at the top which upstream header it stands for, what it
leaves out, and why. Where it reproduces upstream arithmetic (for example
`tf2::impl::getYaw`), it reproduces it exactly, with upstream's licence notice
kept, so a ported node computes the same numbers as on ROS. Conversions to and
from messages are written against nano-ros's generated message types, which
have upstream's field names.

**D4 — Version rule: the ROS distro nano-ros interoperates with.** Carried
files come from that distro's released package (Humble today: the
`ros-humble-<pkg>` deb, verified unmodified with `dpkg -V` before copying). The
same rule pins the cyclonedds fork: a ported node should compute what the ROS
nodes it talks to compute. A distro migration moves every `UPSTREAM.toml`
together.

**D5 — The freestanding include rule.** Every header of a ported library must
parse on every target nano-ros C++ builds for, the `-nostdinc++` lanes
included. A carried header that includes a C++ standard header the minimal
libcpp shims lack is fixed in the SHIM, and only for a header the C++ standard
requires of a freestanding implementation (`<cfloat>`, `<cstdint>`,
`<type_traits>`, `<utility>`, `<exception>`, …), growing it toward that
header's standard content, with compiler builtins where the language cannot
express a trait. `check-cxx-compat-shim-facilities` asserts each facility
against both shims and against the host's own library.

Where the upstream header needs MORE than a freestanding implementation
provides (`<algorithm>`, `<cmath>`, `<functional>`, `<cassert>`), it becomes
an AUTHORED file under D3 that MIRRORS upstream's: upstream's file with only
those uses replaced by local equivalents. Every substitution is listed at the
top of the file and in `UPSTREAM.toml`, which also records the upstream
version it mirrors. It is proved the way a carried file is trusted: the same
unit test runs against the upstream header on a hosted build (parity) and
against the mirror on every target, with negative controls on the substituted
code. `angles` (1.15.0) and `tl_expected` (1.3.2) are the first two.

An authored header written from scratch (not a mirror) follows `nros-cpp`'s
rule: a hosted-only include sits behind both probes (`__STDC_HOSTED__` and
`__has_include`, or `NROS_CPP_STD`), and the API it gates is the hosted-only
part.

**D6 — `find_package` resolves to nano-ros's module.** `cmake/find/Find<pkg>.cmake`
adds the package directory and links the message packages its headers include,
generating them on the validate-only roads exactly as `Finddiagnostic_updater`
does. Module mode is searched before config mode, so a host that also has ROS
installed still resolves the nano-ros port, never `/opt/ros`'s
`<pkg>Config.cmake` and the `rclcpp` it would pull in.
`ament_target_dependencies(<t> <pkg>)` needs nothing more: it links
`<pkg>::<pkg>`.

**D7 — Acceptance per library.** A compile test of the upstream call sites the
port makes, built with gcc and clang and parsed `-nostdinc++`, in
`just check cpp-runtime`. A unit test of the values those call sites compute,
against known answers.

**D8 — `generate_parameter_library` (#7076) is a codegen backend, not a ported header.**

Upstream's `generate_parameter_library(<target> <yaml>)` runs a Python
generator at build time that writes `<target>.hpp`: a `Params` struct and a
`ParamListener` over rclcpp's `NodeParametersInterface`, with validators from
`rsl` and messages from `fmt`. None of those exist on nano-ros's targets, so
the header cannot be carried; the INPUT can.

- Where it runs. In `nros` (the CLI), as a codegen backend beside the message
  generators, invoked by a `generate_parameter_library(<target> <yaml>
  [<validation_header>])` CMake function that a
  `Findgenerate_parameter_library.cmake` module under `cmake/find/` defines
  with upstream's name and arguments. The function adds a build-time `add_custom_command`
  naming the YAML and the CLI in `DEPENDS` (so an edit to either regenerates),
  and an INTERFACE target `<target>` carrying the generated include directory,
  exactly as upstream's does, so `target_link_libraries(<node> <target>)` is
  unchanged in a port. The CLI is the tool because it already owns codegen
  versioning and the freshness edges (`nros_codegen_tool_reconfigure`).
- Input. Upstream's YAML schema unchanged: the top-level namespace key, nested
  structs, `type` (bool, int, double, string and their `_array` forms;
  `string_fixed_N`, `int_array_fixed_N`, …), `default_value`, `description`,
  `read_only`, `validation`, and `__map_<key>` mapped parameters. The generator
  parses that schema itself and refuses, naming the key and the line, anything
  it does not implement. A silently skipped validator would be a parameter that
  accepts what upstream rejects.
- Output. `<target>.hpp`, at upstream's include path, with upstream's names:
  `namespace <ns> { struct Params; class ParamListener; }`. `ParamListener`
  takes the node the way a port passes it (`ParamListener(node)`, `prefix`
  optional), `declare_params()` runs in its constructor, and `get_params()`,
  `try_get_params()`, `is_old()` and `refresh_dynamic_parameters()` keep their
  meaning. It is written against nano-ros's rclcpp parameter surface:
  fixed-capacity strings and arrays (the YAML's `_fixed_N` sizes, or a stated
  default bound), no `std::mutex` where the executor already serialises a
  node's callbacks, and validators emitted as plain checks (bounds, `one_of`,
  `size_lt`, `not_empty`, …) that nano-ros owns. The generated header follows
  D5: its hosted-only parts sit behind both probes.
- How it feeds the declared-parameter facts. Through the route every other
  declaration takes, and no second channel: the generated `declare_params()`
  calls the node's `declare_parameter` for each parameter, with the YAML's type
  and default, so the census hook (`on_param_declare`) records each one, and
  `contracts.node_params` is checked against it as for hand-written code. The
  YAML is ALSO a static statement of the same set. So when it runs, the
  generator compares the YAML with the image's contract `node_params` for that
  node, if the contract states them, and refuses a disagreement in type or a
  parameter the contract does not know. That makes the build, not the census
  run, the first place a mismatch is reported.
- Acceptance. An upstream package's YAML (an Autoware controller's) generates
  a header that compiles hosted and freestanding; a runtime test declares,
  reads and validates against known values; the census of a node using it
  lists exactly the YAML's parameters; one refused YAML key per unimplemented
  feature, each with its message asserted.

## Alternatives considered

- **Use upstream's headers as they are.** Fails on the first include chain
  (`rclcpp`, KDL, `<future>`), and on every freestanding target.
- **Author everything, carry nothing.** Every line of `LinearMath` would then be
  nano-ros's to keep in step with upstream, by reading. Carrying it makes "same
  as upstream" a hash check.
- **A geometry2 submodule.** See D2.

## Open questions

1. `tf2_eigen` (#7070) carries nothing until Eigen reaches the targets. Whether
   Eigen is a ported library under this RFC, an SDK dependency, or hosted-only is
   that issue's decision.

## Changelog

- 2026-12 — created with #7067 (tf2, tf2_geometry_msgs) as the first library.
- 2026-12 — D5: a mirrored authored file where upstream needs more than a
  freestanding implementation (`angles` #7069, `tl_expected` #7075), and the
  shims grow toward freestanding-required content. D8: the
  `generate_parameter_library` backend (#7076).
