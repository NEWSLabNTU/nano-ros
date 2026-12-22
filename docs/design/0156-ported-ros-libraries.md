---
rfc: 0156
title: "Ported ROS libraries: where they live, how upstream is carried, how find_package reaches them"
status: Accepted
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7068"]
supersedes: []
superseded-by: null
---

# RFC-0156 — Ported ROS libraries

**Status:** Accepted. D8a ruled by the user 2026-12-22 (#7068); no open questions.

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

A SUBSET is copied, and a WHOLE library is a submodule. Copying fits a dozen
headers out of a large repository (tf2's LinearMath is not a repository of its
own). A library carried whole (Eigen, ~330 headers, 6.8 MB) is instead a
submodule of the upstream repository at the release tag, untouched, under
`third-party/<pkg>/`: nothing large lands in history, and it follows the
repository's rule for an untouched third-party pin, with no `branch` in
`.gitmodules`. The package directory still exists for its `UPSTREAM.toml`,
whose `[submodule]` table records the path, tag and commit; the same gate
checks that the gitlink is that commit, that `.gitmodules` sets no `branch`,
and that a checked-out submodule has no local edits. Where the ROS distro
builds against a distribution's package of the library rather than the
upstream release, `UPSTREAM.toml` records every byte the two differ in and why
it does not matter on a nano-ros target.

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

**D8a — What real packages ask of the generator.** *(Its two open choices were
ruled by the user on 2026-12-22, recorded on #7068.)* Measured on 2026-12-22 over the 17
packages in autoware_core and autoware_universe (default branches) whose
`CMakeLists.txt` calls `generate_parameter_library`: one YAML each, 708
parameters, and the call sites of six of the packages.

| Asked for | In the 17 YAMLs |
| --- | --- |
| types | `double` 518, `bool` 127, `string_array` 26, `int` 21, `double_array` 9, `string` 7; no `_fixed_N` type |
| validators | `bounds`, `gt`, `gt_eq`, `lt`, `lt_eq`, `one_of`, `fixed_size` |
| the custom validation header (third argument) | none |
| `__map_<key>` | one package, twice |
| parameters with no `default_value` | 194, in 10 packages |
| parameters in one YAML | 1 to 212 |

- **First version.** The six types, the seven validators, `read_only`,
  `description` and `__map_<key>`. Everything else in upstream's schema is
  refused by name, the third argument included: a custom validator is C++
  written against `rsl` and `tl::expected`. The other types and validators
  follow when a package needs them.
- **Which upstream version.** D4's rule: the version ROS Humble ships, 0.7.7.
  Its `ParamListener` has more members than D8 lists, and the generated one
  carries them all: `try_update_params`, `get_stack_params`, `setUserCallback`
  and `clearUserCallback`, and the constructors from a node, from its
  parameters interface, and from the interface with a logger. All six packages
  read construct it from the interface.
- **What the parameters interface lacks.** nano-ros's
  `NodeParametersInterface` has no `add_on_set_parameters_callback` and no
  declaration by type alone. The generated code needs both, so they are added
  there, where hand-written ports use them too, and not worked around in the
  generator.
- **Field types: upstream's, heap-backed, and refused in control-loop code under
  the analysable and safety profiles (ruled).** Upstream's `Params` gives a
  `string` a `std::string`, a `string_array` a `std::vector<std::string>` and a
  `__map_` a `std::map`, and call sites use them as such
  (`param.obstacle_types_map.at(label)`), so the generated `Params` uses those
  types by default and call sites compile unchanged, as #7076 requires. Nine of
  the 17 packages have such a field; the other eight have only scalars, which
  need no heap either way. Under the analysable and safety profiles a string,
  array or map parameter is refused in control-loop code, where its heap use and
  its per-call copy (`get_params()` returns one) would sit on the timed path;
  elsewhere it stays allowed. This amends #7076's "no heap on embedded" for those
  fields, and D8's fixed-capacity sentence with it.
- **A parameter with no value: an error at startup, and at build time when it is
  known then (ruled).** Upstream declares a parameter with no default by type,
  and constructing the listener throws unless a launch or YAML value sets it.
  This is common (194 such parameters, in 10 packages), so it cannot be refused
  outright. Instead it is never continued with a zero value: when the image's
  contract states the node's parameters, a missing value stops the build, naming
  the parameter; otherwise the listener's constructor reports it at startup,
  through the error channel a refused `declare_parameter` already uses.
- **Store size.** An image whose parameter count nobody stated or declared gets 8
  store slots, and the largest YAML has 212 parameters. No new channel is needed:
  each generated declaration is counted by the census like a hand-written one. The
  acceptance test for the census uses a YAML with more parameters than that
  fallback, so that a missed count fails.

**D9 — Eigen (#7074): which targets build it, and in what configuration.**
Eigen 3.4.0 needs a C++ standard library (`<cmath>`, `<complex>`, `<limits>`,
`<algorithm>`, ...), so it is not a candidate for the shim growth D5 allows:
growing a minimal shim to that is writing a C++ library. `FindEigen3.cmake`
therefore REFUSES at configure time, naming the target and the remedy, on the
two targets whose only C++ library is a minimal one: Zephyr against its
minimal libcpp (remedy: `CONFIG_GLIBCXX_LIBCPP=y`), and any toolchain where
`<Eigen/Core>` does not compile, such as the rv-virt ThreadX board's
`cxx-compat` shim. Everywhere else it is the toolchain's answer, asked with a
`try_compile`.

Packages use Eigen directly, as in ROS 2 (`find_package(Eigen3)` or
`eigen3_cmake_module`, `Eigen3::Eigen`, `${EIGEN3_INCLUDE_DIR}`), and nano-ros
wraps none of its API (user ruling, #7074). What nano-ros adds is DEFAULTS:
`EIGEN_NO_MALLOC`, `EIGEN_DONT_VECTORIZE`, `EIGEN_NO_IO` and `EIGEN_NO_DEBUG`.
Whether a build takes them is keyed on the nano-ros PLATFORM, not on
cross-compiling. An RTOS or bare-metal family (freertos, threadx, nuttx, zephyr,
baremetal, px4) takes them. A hosted one is stock Eigen; that includes posix
and a cross build to Linux, such as an aarch64 image. With no platform named,
Zephyr is recognised by `ZEPHYR_BASE` and a `Generic` system as bare metal.
`-DNROS_EIGEN_EMBEDDED_DEFAULTS=OFF` turns them off for the build, and
`nros_eigen_defaults(<target> OFF)` for one target.

A package's own definition wins, untouched, so the defaults cannot be `-D`
flags on the interface. Measured with gcc and clang: `-DM` followed by a
package's `-DM=<other>` is a hard error under `-Werror` ("redefined"). CMake
also cannot see a consumer's own definitions from an interface property (the
genex reads empty). The defaults are therefore a header,
`packages/api/nros-eigen3/config/nros_eigen_embedded_defaults.h`. It is
force-included ahead of each C++ source of a target that links Eigen, and it
defines each default only where the package has not. A header runs after every
`-D`, so nothing is redefined. As in stock Eigen, which tests these with
`#ifdef`, a package's `M=0` still means ON. The gate builds a target that
defines `EIGEN_NO_DEBUG=7` and asserts at compile time that Eigen sees 7, and
a target opted out, whose assertions must be back. A package that defines one
of these in a SOURCE file, after the forced header, must spell it as Eigen
documents it, `#define M` (empty); any other value is a redefinition.

Why `EIGEN_NO_DEBUG` and not `NDEBUG`, measured on the pinned
arm-none-eabi-gcc 13.2 with newlib-nano: with Eigen's assertions on,
`eigen_assert` reaches newlib's `__assert_func`, whose `fiprintf` pulls stdio
and `_malloc_r` into an image whose Eigen code never allocates. With
`EIGEN_NO_DEBUG` neither symbol is linked; `NDEBUG` would do the same and also
silence the package's own `assert`s. On the host, the tests run with
`EIGEN_NO_MALLOC` and assertions on, so any allocation in fixed-size use is a
failure.

Measured text size of the acceptance probe (fixed-size `Matrix3d`/`Vector3d`,
`Quaterniond`, `Isometry3d`, a 4x4 LU and LLT solve), `-Os`, `--gc-sections`,
entry at the probe, the embedded defaults, no malloc linked:

| Toolchain | Target | text | data | bss |
| --- | --- | ---: | ---: | ---: |
| arm-none-eabi-gcc 13.2 (FreeRTOS, NuttX) | Cortex-M3 | 20,388 | 80 | 4 |
| arm-none-eabi-gcc 13.2 | Cortex-M4F | 20,748 | 80 | 4 |
| arm-none-eabi-gcc 13.2 | Cortex-R5 (VFPv3-D16) | 16,568 | 80 | 4 |

The first three are gated (`just check eigen-embedded`), and the probe runs on
QEMU's mps2-an385 (`just check eigen-embedded-qemu`). Measured by hand, not
gated, with assertions still on: the Zephyr SDK 0.16.9 arm-zephyr-eabi
(Cortex-M3, 41,449 text) and aarch64-zephyr-elf (51,205) toolchains, and
riscv-none-elf-gcc 14.2 for rv32imac (54,353). riscv64-zephyr-elf compiles it
only with `zephyr/cxx-compat` ahead of the toolchain's headers, whose `<cmath>`
supplies the `fabsl` Eigen uses; xtensa (esp32s2) compiles. Measured, `EIGEN_DONT_VECTORIZE` moves the probe's
text little on these targets (+80 bytes without it on Cortex-M4F, -16 on
Cortex-R5).

Eigen is MPL-2.0 (a few files carry BSD, Apache-2.0 or MINPACK notices, listed
in its `COPYING.README`). MPL-2.0 is file-level copyleft: an image that
includes Eigen's headers unchanged owes Eigen's source, which the submodule's
URL and pin already name, and nothing for its own files. A change to an Eigen
file would have to be published under MPL-2.0, which is one more reason D2
carries it untouched.

## Alternatives considered

- **Use upstream's headers as they are.** Fails on the first include chain
  (`rclcpp`, KDL, `<future>`), and on every freestanding target.
- **Author everything, carry nothing.** Every line of `LinearMath` would then be
  nano-ros's to keep in step with upstream, by reading. Carrying it makes "same
  as upstream" a hash check.
- **A geometry2 submodule.** See D2.


**D10 — An unchanged library from the store (`magic_enum`, #7467).** A library
nano-ros carries with no change at all is not copied into the tree and is not a
submodule: it is a `[source.<name>]` row with `location = "store"`, pinned to the
commit of the upstream tag at the version the distro ships, which
`nros setup --source <name>` provisions. Its `Find<pkg>.cmake` stays in nano-ros
and reaches the tree through `nros_locate_source`, as RFC-0157 D4 has the ports
do; with no tree it fails naming the `nros setup` command. `magic_enum` 0.9.5 is
the first. Its headers need a full C++ standard library, so it refuses where D9
refuses Eigen, and also under `-ffreestanding`, by the same `try_compile`.

## Open questions

None open. D8a's two were ruled on 2026-12-22. (`tf2_eigen`, #7070, waited on how
Eigen reaches the targets; D9 settled it, and the port follows D1-D7 on the targets
D9 allows.)

## Changelog

- 2026-12 — created with #7067 (tf2, tf2_geometry_msgs) as the first library.
- 2026-12 — D5: a mirrored authored file where upstream needs more than a
  freestanding implementation (`angles` #7069, `tl_expected` #7075), and the
  shims grow toward freestanding-required content. D8: the
  `generate_parameter_library` backend (#7076).
- 2026-12 — D2: a library carried whole is an untouched upstream submodule
  (Eigen, #7074). D9: Eigen's targets, refusals and embedded configuration.
- 2026-12 — [RFC-0157](0157-ported-library-repositories.md) moves the ported
  libraries to one repository per upstream repository after nros13, amending D1
  (location), D6 (resolution through the store) and D7 (acceptance split between
  the port repositories and nano-ros). Until that lands, this RFC describes the
  tree as it is.
- 2026-12 — `tf2_eigen` (#7070): an authored mirror like `tf2_geometry_msgs`,
  with the same cut (no `doTransform`, no `tf2::Stamped`); it builds where D9
  lets Eigen build.
- 2026-12 — D10: an unchanged library comes from the store, not the tree
  (`magic_enum` 0.9.5, #7467).
- 2026-12 — D8a: the `generate_parameter_library` backend's first version, sized
  by what 17 Autoware packages use. Its two choices, ruled by the user: upstream's
  heap-backed field types, refused in control-loop code under the analysable and
  safety profiles; and a missing parameter value is an error at startup, and
  stops the build when it is known then.
- 2026-12 — Accepted: D8a's two choices ruled, and no open questions remain.
