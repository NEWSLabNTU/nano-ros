#!/bin/bash
# tests/cmake-ament-surface-tests.sh -- phase-488 W3
#
# `cmake/NanoRosAmentSurface.cmake` against the CMakeLists shape a stock ROS 2
# C++ package has (Autoware's `autoware_external_cmd_selector` @0.45.0 was the
# port that found each of these). Configured in a real `project()` with a stand-in
# `NanoRos::NanoRosCpp`, because every assertion is about what the verbs DECLARE,
# not about the runtime they link:
#
#   1. `rclcpp_components_register_node(... EXECUTABLE ...)` configures (it
#      failed on EVERY call: "Unknown argument to GENERATE subcommand") and
#      generates a main that forward-declares the PLUGIN class in its
#      namespaces and calls the factory the registration macro defines;
#   2. a PLUGIN at global scope works too, and one that is not a qualified C++
#      name is refused by name;
#   3. `ament_auto_add_library(... SHARED ...)` builds STATIC (one image is one
#      binary: a SHARED library linked a second copy of the runtime);
#   4. `ament_auto_add_*` give a target the package's `include/` (PUBLIC on a
#      library, PRIVATE on an executable) and every `package.xml` dependency
#      nano-ros answers for, and REPORT one it does not, without a lookup;
#   5. a message package installed under `AMENT_PREFIX_PATH` gets a Find stub
#      routing `find_package()` to the nano-ros resolver; one nano-ros ships a
#      module for does not;
#   6. `find_package(diagnostic_updater)` carries `diagnostic_msgs`, which its
#      header includes (a template that linked the messages by hand hid this);
#   7. an ament package that declares no `NROS_FEATURES` gets the stock node
#      interfaces, `param_services` and `rosout`, on every platform (upstream
#      runs them in every node); one that depends on `rclcpp_lifecycle` gets
#      `lifecycle` too; a declaration, even an empty one, wins, and a
#      non-ament project gets nothing;
#   8. with `param_services` in `NROS_FEATURES`, an ament target (and
#      `rclcpp::rclcpp`) is compiled with NROS_AMENT_START_PARAMETER_SERVICES,
#      so its node constructor serves the parameters; without it, it is not.
#   9. the plain-CMake component shape (ros2/demos `composition` @jazzy):
#      `add_library(<c> SHARED)` builds STATIC (an IMPORTED SHARED library is
#      left alone); `rclcpp_components_register_nodes` and
#      `ament_environment_hooks` are accepted; `ament_target_dependencies`
#      claims no `target_link_libraries` signature, so a plain AND a keyword
#      link beside it both configure, a library passes its dependencies on and
#      `INTERFACE` passes them on only; and a plain `add_executable` that takes
#      rclcpp that way gets the platform link pass, once.
#  10. the multi-package shape (Nav2's `nav2_common` / `nav2_util` /
#      `nav2_velocity_smoother`): a library package of the workspace is found
#      by its sibling through a workspace Find stub, as `<pkg>::<pkg>` over what
#      it exported, with its CONFIG_EXTRAS run (the macro it defines exists) and
#      `<pkg>_TARGETS` set; a package found before it is configured is refused
#      by name; `find_package()` of an INSTALLED package nano-ros has no module
#      for is refused naming the package and the file, not as an unknown ament
#      command; `rclcpp_lifecycle`, `rclcpp_action`, `ament_cmake_python` and
#      `rcutils` resolve; and a message package's `<pkg>_TARGETS` is set
#      (`rcl_interfaces` included, which was a no-op module).
#  11. on a road with no platform link command (Zephyr), the link pass the
#      ament verbs ask for is a no-op, not a deferred call to a missing one;
#  12. the C/C++ FreeRTOS carrier's app stack is 64 KiB unless the configure
#      sets `NROS_MEMORY_APP_STACK_BYTES` (issue 2070).
#  14. `nano_ros_add_plain_executable` is the builtin `add_executable` on a
#      board too: a helper that is not an image (issue 2678).
#  15. in a configure that states its Zephyr image, an entry in a SUBDIRECTORY
#      of the application with no DEPLOY is refused (issue 2861).
#  16. released Autoware packages configure unmodified (GitHub #6929).
#  17. ...and so do the other spellings they use (GitHub #7084).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
fail=0

# issue 1850 — this checkout's CLI, or the explicit $NROS_CLI the gate passes.
# The message resolver asks `nros dev profile`, and without this the cmake modules
# fall through to whatever `nros` the host has installed, which may predate it.
# shellcheck source=scripts/build/cargo.sh
source "$ROOT/scripts/build/cargo.sh"
NROS_BIN="$(nros_cli_bin --checkout-only)" || NROS_BIN=""
if [ -z "$NROS_BIN" ]; then
    echo "  FAIL  in-tree CLI not built -- run \`just setup-cli\`"
    exit 1
fi
export NROS_CLI="$NROS_BIN"
export PATH="$(dirname "$NROS_BIN"):$PATH"

expect() {
    if [[ "$3" == *"$2"* ]]; then echo "  ok    $1"; else
        echo "  FAIL  $1 -- wanted '$2' in:"; sed 's/^/        /' <<<"$3"; fail=1; fi
}
refute() {
    if [[ "$3" != *"$2"* ]]; then echo "  ok    $1"; else
        echo "  FAIL  $1 -- did not want '$2' in:"; sed 's/^/        /' <<<"$3"; fail=1; fi
}

# A package with a component, a tool executable and its own header.
# Every case but 7 includes NanoRosAmentSurface.cmake, whose message-package
# resolver needs this checkout's `nros`. A pristine clone (`git worktree add`)
# has none, so those cases are a REPORTED skip there, never a failure and never
# a pass (issues 1373, 1043); case 7 needs no CLI and always runs.
# shellcheck source=scripts/build/cargo.sh
source "$ROOT/scripts/build/cargo.sh"
have_cli=1
nros_cli_bin --checkout-only >/dev/null 2>&1 || have_cli=0
if [ "$have_cli" -eq 0 ]; then
    # shellcheck source=scripts/build/check-skip.sh
    . "$ROOT/scripts/build/check-skip.sh"
    nros_check_skip cmake-ament-surface \
        "cases 1-6 and 8 NOT VERIFIED -- this checkout built no \`nros\` (run \`just setup-cli\`)"
fi

if [ "$have_cli" -eq 1 ]; then
mk() {
    local d="$WORK/$1"
    mkdir -p "$d/src" "$d/include/demo_pkg"
    : > "$d/src/comp.cpp"
    : > "$d/src/tool.cpp"
    : > "$d/include/demo_pkg/comp.hpp"
    cat > "$d/package.xml" <<'XML'
<?xml version="1.0"?>
<package format="3">
  <name>demo_pkg</name>
  <version>0.0.0</version>
  <description>phase-488 ament surface fixture</description>
  <maintainer email="none@example.com">none</maintainer>
  <license>Apache-2.0</license>
  <buildtool_depend>ament_cmake_auto</buildtool_depend>
  <depend>rclcpp</depend>
  <depend>rclcpp_components</depend>
  <build_depend>not_provided_by_nano_ros</build_depend>
</package>
XML
    cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(demo_pkg CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosPackageXml.cmake")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(ament_cmake_auto REQUIRED)
ament_auto_find_build_dependencies()
ament_auto_add_library(comp SHARED src/comp.cpp)
ament_auto_add_executable(tool src/tool.cpp)
rclcpp_components_register_node(comp PLUGIN "$2" EXECUTABLE comp_node)
get_target_property(_t comp TYPE)
get_target_property(_ci comp INTERFACE_INCLUDE_DIRECTORIES)
get_target_property(_ti tool INCLUDE_DIRECTORIES)
get_target_property(_tii tool INTERFACE_INCLUDE_DIRECTORIES)
get_target_property(_tl tool LINK_LIBRARIES)
message(STATUS "comp TYPE=[\${_t}]")
message(STATUS "comp IFACE_INC=[\${_ci}]")
message(STATUS "tool INC=[\${_ti}] IFACE_INC=[\${_tii}]")
message(STATUS "tool LINK=[\${_tl}]")
message(STATUS "found=[\${demo_pkg_FOUND_BUILD_DEPENDS}]")
ament_auto_package()
CML
}
run() { cmake -S "$WORK/$1" -B "$WORK/$1/b" "${@:2}" 2>&1; }

mk ok "demo_ns::inner::Comp"
rc=0
out="$(AMENT_PREFIX_PATH= run ok)" || rc=$?
expect "1. register_node with EXECUTABLE configures" "Generating done" "$out"
# GitHub #6930 -- and records the component, constructed through the
# factory its translation unit defines, so a launch file can name it.
meta="$(cat "$WORK/ok/b/nros-metadata.json" 2>/dev/null || true)"
expect "1. the component is recorded for an image to construct" \
    '"name": "comp_node", "pkg": "demo_pkg", "class": "demo_ns::inner::Comp", "construct": "factory", "class_header": ""' "$meta"
main="$WORK/ok/b/nros_ament_main/comp_node_main.cpp"
if [ -f "$main" ]; then
    body="$(cat "$main")"
    expect "1. main forward-declares the class in its namespaces" \
        "namespace demo_ns { namespace inner { class Comp; } }" "$body"
    expect "1. main calls the factory the macro defines" \
        "nros_ament_component_detail::make_component<demo_ns::inner::Comp>(" "$body"
else
    echo "  FAIL  1. no generated main at $main"; fail=1
fi
expect "3. a SHARED component builds STATIC" "comp TYPE=[STATIC_LIBRARY]" "$out"
expect "4. a library exports the package include/" "comp IFACE_INC=[$WORK/ok/include]" "$out"
expect "4. an executable gets include/ privately" "tool INC=[$WORK/ok/include] IFACE_INC=[_tii-NOTFOUND]" "$out"
expect "4. package.xml deps nano-ros answers are found" "found=[rclcpp;rclcpp_components]" "$out"
expect "4. ...and linked" "rclcpp::rclcpp" "$out"
expect "4. a dep nano-ros does not provide is reported" \
    'depends on `not_provided_by_nano_ros`, which nano-ros does not provide' "$out"

mk flat "Comp"
AMENT_PREFIX_PATH= run flat >/dev/null || true
expect "2. a global-scope PLUGIN is declared at global scope" \
    "class Comp; " "$(cat "$WORK/flat/b/nros_ament_main/comp_node_main.cpp" 2>&1)"
mk bad "demo-ns::Comp"
rc=0
out="$(AMENT_PREFIX_PATH= run bad)" || rc=$?
expect "2. a PLUGIN that is not a C++ name is refused" "PLUGIN 'demo-ns::Comp' is not a" "$out"
[ "$rc" -ne 0 ] || { echo "  FAIL  2. the refusal did not fail the configure"; fail=1; }

# 5. An AMENT install with one message package nano-ros ships no module for, one
#    it does (std_msgs), and a share dir that is not a message package.
ament="$WORK/ament"
mkdir -p "$ament/share/vendor_msgs/msg" "$ament/share/std_msgs/msg" "$ament/share/vendor_tool/config"
mk am "demo_ns::Comp"
out="$(AMENT_PREFIX_PATH="$ament" run am)" || true
stubs="$WORK/am/b/nros-find-stubs"
if [ -f "$stubs/Findvendor_msgs.cmake" ]; then
    expect "5. an AMENT message package gets a stub naming the resolver" \
        "_nros_find_ros_msg_package(vendor_msgs)" "$(cat "$stubs/Findvendor_msgs.cmake")"
else
    echo "  FAIL  5. no Findvendor_msgs.cmake under $stubs"; fail=1
fi
[ ! -e "$stubs/Findstd_msgs.cmake" ] && echo "  ok    5. a package nano-ros ships a module for is skipped" \
    || { echo "  FAIL  5. std_msgs got a stub over the shipped module"; fail=1; }
[ ! -e "$stubs/Findvendor_tool.cmake" ] && echo "  ok    5. a non-message share dir gets none" \
    || { echo "  FAIL  5. vendor_tool got a stub"; fail=1; }

# 6. A stand-in message target, so the find module need not run codegen.
d="$WORK/du"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(du CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
add_library(diagnostic_msgs__nano_ros_cpp INTERFACE)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(diagnostic_updater REQUIRED)
find_package(diagnostic_updater REQUIRED)
get_target_property(_l nros-diagnostic-updater INTERFACE_LINK_LIBRARIES)
message(STATUS "du LINK=[\${_l}]")
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "6. diagnostic_updater links diagnostic_msgs" ";diagnostic_msgs__nano_ros_cpp;::@]" "$out"
refute "6. ...once, however often it is found" \
    "diagnostic_msgs__nano_ros_cpp;diagnostic_msgs__nano_ros_cpp" "$out"

# 6b. GitHub #7067 (RFC-0156 D6) -- a ported ROS library resolves to
#     nano-ros's module, carries its message package once and the library it
#     builds on, and `ament_target_dependencies` reaches it by its upstream name.
d="$WORK/tf2"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(tf2probe CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
add_library(geometry_msgs__nano_ros_cpp INTERFACE)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(tf2_geometry_msgs REQUIRED)
find_package(tf2 REQUIRED)
find_package(tf2_geometry_msgs REQUIRED)
add_library(consumer INTERFACE)
ament_target_dependencies(consumer INTERFACE tf2 tf2_geometry_msgs)
get_target_property(_t nros-tf2 INTERFACE_LINK_LIBRARIES)
get_target_property(_g nros-tf2-geometry-msgs INTERFACE_LINK_LIBRARIES)
get_target_property(_c consumer INTERFACE_LINK_LIBRARIES)
message(STATUS "tf2 LINK=[\${_t}] tgm LINK=[\${_g}] consumer LINK=[\${_c}]")
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
# (`::@(...)` / `::@` are CMake's directory-scope markers around a link made
# from another directory, as in case 6.)
expect "6b. tf2 carries geometry_msgs" ";geometry_msgs__nano_ros_cpp;::@] tgm" "$out"
expect "6b. tf2_geometry_msgs carries tf2 and geometry_msgs" \
    "tgm LINK=[tf2::tf2;::@(" "$out"
refute "6b. ...each once, however often they are found" \
    "geometry_msgs__nano_ros_cpp;geometry_msgs__nano_ros_cpp" "$out"
expect "6b. ament_target_dependencies links both by upstream name" \
    "consumer LINK=[tf2::tf2;tf2_geometry_msgs::tf2_geometry_msgs]" "$out"

# 6c. GitHub #7069 / #7075 -- the message-free ported libraries resolve the
#     same way and reach a consumer by their upstream names.
d="$WORK/pl"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(plprobe CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(angles REQUIRED)
find_package(tl_expected REQUIRED)
add_library(consumer INTERFACE)
ament_target_dependencies(consumer INTERFACE angles tl_expected)
get_target_property(_c consumer INTERFACE_LINK_LIBRARIES)
get_target_property(_ai nros-angles INTERFACE_INCLUDE_DIRECTORIES)
get_target_property(_ti nros-tl-expected INTERFACE_INCLUDE_DIRECTORIES)
message(STATUS "pl consumer LINK=[\${_c}] angles INC=[\${_ai}] tlx INC=[\${_ti}]")
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "6c. ament_target_dependencies links angles and tl_expected by name" \
    "pl consumer LINK=[angles::angles;tl_expected::tl_expected]" "$out"
expect "6c. angles' include dir is nano-ros's port" "packages/api/nros-angles/include" "$out"
expect "6c. tl_expected's include dir is nano-ros's port" "packages/api/nros-tl-expected/include" "$out"

# 6d. GitHub #7074 -- `find_package(Eigen3)` resolves to the pinned Eigen
#     3.4.0 submodule with the variables and targets upstream's config sets,
#     and REFUSES, naming the target and the remedy, where Eigen cannot build.
d="$WORK/e3"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(e3probe CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(eigen3_cmake_module REQUIRED)
find_package(Eigen3 3.3 REQUIRED)
add_library(consumer INTERFACE)
ament_target_dependencies(consumer INTERFACE Eigen3)
get_target_property(_c consumer INTERFACE_LINK_LIBRARIES)
get_target_property(_d nros-eigen3 INTERFACE_COMPILE_OPTIONS)
message(STATUS "e3 LINK=[\${_c}] DEFS=[\${_d}] INC=[\${EIGEN3_INCLUDE_DIR}] VER=[\${Eigen3_VERSION}] FOUND=[\${EIGEN3_FOUND}]")
if(TARGET Eigen3::Eigen)
    message(STATUS "e3 target Eigen3::Eigen exists")
endif()
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
# GitHub #7863 -- the tree the ladder answers for `[source.eigen]` (the store,
# else the checkout submodule), never a joined checkout path.
eigen_tree="$(nros_locate_source eigen)" || eigen_tree="(not located)"
expect "6d. Eigen3 resolves to the pinned 3.4.0 tree the ladder locates" \
    "INC=[$eigen_tree] VER=[3.4.0] FOUND=[TRUE]" "$out"
expect "6d. ament_target_dependencies links Eigen3 by name" "e3 LINK=[Eigen3::Eigen3]" "$out"
expect "6d. upstream's target name Eigen3::Eigen exists" "e3 target Eigen3::Eigen exists" "$out"
expect "6d. a host build is stock Eigen (no embedded defaults)" "DEFS=[_d-NOTFOUND]" "$out"
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/on" -DNROS_EIGEN_EMBEDDED_DEFAULTS=ON 2>&1)" || true
expect "6d. the knob ON gives the embedded defaults header" "nros_eigen_embedded_defaults.h" "$out"
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/rtos" -DNROS_PLATFORM=freertos_armcm3 2>&1)" || true
expect "6d. an RTOS platform takes the embedded defaults" \
    "Eigen embedded defaults ON (platform family \`freertos\`)" "$out"
# A cross build to Linux (CMAKE_SYSTEM_NAME set, so CMAKE_CROSSCOMPILING is
# TRUE) is a hosted platform and stays stock Eigen.
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/linuxcross" -DCMAKE_SYSTEM_NAME=Linux 2>&1)" || true
expect "6d. a cross build to Linux stays stock Eigen" \
    "Eigen embedded defaults OFF (platform family \`Linux\`)" "$out"
# CMake wraps an error at a width the checkout path moves, so the refusals are
# matched with their whitespace collapsed.
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/zmin" -DCONFIG_CPP=y -DBOARD=mps2/an385 2>&1 | tr -s ' \n' '  ')" || true
expect "6d. a Zephyr minimal-libcpp image is refused, naming the board" \
    "Eigen3 is not available for" "$out"
expect "6d. ...and the remedy" "CONFIG_GLIBCXX_LIBCPP=y" "$out"
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/shim" \
    "-DCMAKE_CXX_FLAGS=-nostdinc++ -isystem $ROOT/packages/boards/nros-board-threadx-qemu-riscv64/cxx-compat" 2>&1 | tr -s ' \n' '  ')" || true
expect "6d. a toolchain whose only C++ library is a cxx-compat shim is refused" \
    "does not compile with this toolchain" "$out"

# 6e. GitHub #7070 -- `find_package(tf2_eigen)` resolves to nano-ros's port,
#     which carries tf2, Eigen and geometry_msgs, and a consumer reaches it by
#     its upstream name. Eigen's refusals (6d) are its refusals too.
d="$WORK/tfe"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(tfeprobe CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
add_library(geometry_msgs__nano_ros_cpp INTERFACE)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(tf2_eigen REQUIRED)
find_package(tf2_eigen REQUIRED)
add_library(consumer INTERFACE)
ament_target_dependencies(consumer INTERFACE tf2_eigen)
get_target_property(_e nros-tf2-eigen INTERFACE_LINK_LIBRARIES)
get_target_property(_i nros-tf2-eigen INTERFACE_INCLUDE_DIRECTORIES)
get_target_property(_c consumer INTERFACE_LINK_LIBRARIES)
message(STATUS "tfe LINK=[\${_e}] INC=[\${_i}] consumer LINK=[\${_c}]")
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "6e. tf2_eigen carries tf2 and Eigen" "tfe LINK=[tf2::tf2;Eigen3::Eigen;" "$out"
expect "6e. ...and geometry_msgs" "geometry_msgs__nano_ros_cpp" "$out"
refute "6e. ...once, however often it is found" \
    "geometry_msgs__nano_ros_cpp;geometry_msgs__nano_ros_cpp" "$out"
expect "6e. its include dir is nano-ros's port" "packages/api/nros-tf2-eigen/include" "$out"
expect "6e. ament_target_dependencies links it by upstream name" \
    "consumer LINK=[tf2_eigen::tf2_eigen]" "$out"
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/zmin" -DCONFIG_CPP=y -DBOARD=mps2/an385 2>&1 | tr -s ' \n' '  ')" || true
expect "6e. a Zephyr minimal-libcpp image is refused through Eigen" "CONFIG_GLIBCXX_LIBCPP=y" "$out"

fi  # have_cli (cases 1-6)

# 7. The default is asked from the nano-ros root's directory, so the probe
#    calls it from a subdirectory standing in for that root.
mk_caps() {
    local d="$WORK/caps-$1"
    mkdir -p "$d/nros"
    printf '%s\n' "$2" > "$d/package.xml"
    cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(caps NONE)
$3
add_subdirectory(nros)
CML
    cat > "$d/nros/CMakeLists.txt" <<CML
include("$ROOT/cmake/NanoRosCapabilities.cmake")
nros_ament_port_default_features(_d)
message(STATUS "default=[\${_d}]")
CML
    cmake -S "$d" -B "$d/b" 2>&1
}
ament_xml='<package><buildtool_depend>ament_cmake_auto</buildtool_depend></package>'
expect "7. an ament package on posix gets the stock node interfaces" "default=[param_services;rosout]" \
    "$(mk_caps ament "$ament_xml" 'set(NROS_PLATFORM posix)')"
mk_caps umbrella '<workspace/>' 'set(NROS_PLATFORM posix)' >/dev/null
mkdir -p "$WORK/caps-umbrella/src/grp/pkg"
printf '%s\n' "${ament_xml/<package>/<package><name>pkg</name>}" > "$WORK/caps-umbrella/src/grp/pkg/package.xml"
rm -rf "$WORK/caps-umbrella/b"
expect "7. so does an umbrella over a colcon-layout src/" "default=[param_services;rosout]" \
    "$(cmake -S "$WORK/caps-umbrella" -B "$WORK/caps-umbrella/b" 2>&1)"
expect "7. a declared (empty) NROS_FEATURES wins" "default=[]" \
    "$(mk_caps declared "$ament_xml" 'set(NROS_PLATFORM posix)
set(NROS_FEATURES "")')"
expect "7. so does one on an embedded platform" "default=[param_services;rosout]" \
    "$(mk_caps rtos "$ament_xml" 'set(NROS_PLATFORM freertos)')"
lc_xml='<package><buildtool_depend>ament_cmake</buildtool_depend><depend>rclcpp_lifecycle</depend></package>'
expect "7. a package depending on rclcpp_lifecycle also gets lifecycle" \
    "default=[param_services;rosout;lifecycle]" "$(mk_caps lifecycle "$lc_xml" 'set(NROS_PLATFORM posix)')"
expect "7. an embedded package depending on rclcpp_lifecycle gets lifecycle too" \
    "default=[param_services;rosout;lifecycle]" "$(mk_caps rtoslc "$lc_xml" 'set(NROS_PLATFORM freertos)')"
expect "7. ...not one that does not" "default=[param_services;rosout]" \
    "$(mk_caps nolc '<package><buildtool_depend>ament_cmake</buildtool_depend><depend>rclcpp</depend></package>' 'set(NROS_PLATFORM posix)')"
expect "7. a project that is not an ament package gets nothing" "default=[]" \
    "$(mk_caps plain '<package><buildtool_depend>catkin</buildtool_depend></package>' 'set(NROS_PLATFORM posix)')"

if [ "$have_cli" -eq 1 ]; then
# 8.
mk_ps() {
    local d="$WORK/ps-$1"; mkdir -p "$d"; : > "$d/a.cpp"
    cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ps CXX)
$2
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosPackageXml.cmake")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(rclcpp REQUIRED)
ament_auto_add_executable(exe a.cpp)
get_target_property(_d exe COMPILE_DEFINITIONS)
get_target_property(_r rclcpp::rclcpp INTERFACE_COMPILE_DEFINITIONS)
message(STATUS "exe DEFS=[\${_d}] rclcpp DEFS=[\${_r}]")
CML
    AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1
}
out="$(mk_ps on 'set(NROS_FEATURES param_services)')"
expect "8. an ament target serves parameters when the runtime has them" \
    "exe DEFS=[NROS_CPP_STD=1;NROS_AMENT_START_PARAMETER_SERVICES=1]" "$out"
expect "8. ...and so does rclcpp::rclcpp" \
    "rclcpp DEFS=[NROS_CPP_STD=1;NROS_AMENT_START_PARAMETER_SERVICES=1]" "$out"
out="$(mk_ps off 'set(NROS_FEATURES "")')"
refute "8. not without param_services" "NROS_AMENT_START_PARAMETER_SERVICES" "$out"

fi  # have_cli (case 8)

if [ "$have_cli" -eq 1 ]; then
# 9.
d="$WORK/comp"; mkdir -p "$d"; : > "$d/a.cpp"; : > "$d/m.cpp"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(comp CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
# Stand-in for the platform pass: records each target it is run for.
function(nros_platform_link_app t)
    set_property(GLOBAL APPEND PROPERTY LINKED_APPS \${t})
endfunction()
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
find_package(rclcpp REQUIRED)
find_package(rclcpp_components REQUIRED)
add_library(talker SHARED a.cpp)
add_library(prebuilt SHARED IMPORTED)
ament_target_dependencies(talker rclcpp rclcpp_components)
rclcpp_components_register_nodes(talker "demo::Talker")
ament_environment_hooks("hook.sh")
add_executable(plain m.cpp)
target_link_libraries(plain talker)
ament_target_dependencies(plain rclcpp)
ament_target_dependencies(plain rclcpp)
add_executable(keyword m.cpp)
target_link_libraries(keyword PRIVATE talker)
ament_target_dependencies(keyword rclcpp)
add_library(iface INTERFACE)
ament_target_dependencies(iface INTERFACE rclcpp)
foreach(_t talker prebuilt)
    get_target_property(_ty \${_t} TYPE)
    message(STATUS "\${_t} TYPE=[\${_ty}]")
endforeach()
get_target_property(_l talker LINK_LIBRARIES)
get_target_property(_il talker INTERFACE_LINK_LIBRARIES)
get_target_property(_pl plain LINK_LIBRARIES)
get_target_property(_fl iface INTERFACE_LINK_LIBRARIES)
message(STATUS "talker LINK=[\${_l}] IFACE=[\${_il}]")
message(STATUS "plain LINK=[\${_pl}]")
message(STATUS "iface IFACE=[\${_fl}]")
function(_report)
    get_property(_a GLOBAL PROPERTY LINKED_APPS)
    message(STATUS "linked=[\${_a}]")
endfunction()
cmake_language(DEFER CALL _report)
CML
rc=0
out="$(AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || rc=$?
expect "9. the composition shape configures" "Generating done" "$out"
expect "9. add_library(SHARED) builds STATIC" "talker TYPE=[STATIC_LIBRARY]" "$out"
expect "9. ...and says so" "add_library(talker SHARED) builds STATIC" "$out"
expect "9. an IMPORTED SHARED library is left alone" "prebuilt TYPE=[SHARED_LIBRARY]" "$out"
expect "9. a library takes its dependencies and passes them on" \
    "talker LINK=[rclcpp::rclcpp;rclcpp_components::rclcpp_components] IFACE=[rclcpp::rclcpp;rclcpp_components::rclcpp_components]" "$out"
expect "9. a plain link beside it keeps both" "plain LINK=[talker;rclcpp::rclcpp;rclcpp::rclcpp]" "$out"
expect "9. INTERFACE passes them on only" "iface IFACE=[rclcpp::rclcpp]" "$out"
expect "9. each executable taking rclcpp gets the platform pass, once" "linked=[plain;keyword]" "$out"

fi  # have_cli (case 9)

if [ "$have_cli" -eq 1 ]; then
# 10.
w="$WORK/ws"; mkdir -p "$w/src/libpkg/include/libpkg" "$w/src/libpkg/cmake" "$w/src/user" \
    "$w/ament/share/upstream_lib/cmake"
: > "$w/src/libpkg/a.cpp"; : > "$w/src/user/u.cpp"
for p in libpkg user; do
    printf '<package format="3"><name>%s</name><buildtool_depend>ament_cmake</buildtool_depend></package>\n' "$p" \
        > "$w/src/$p/package.xml"
done
cat > "$w/src/libpkg/cmake/libpkg_macro.cmake" <<'CML'
macro(libpkg_setup)
    set(LIBPKG_SETUP_RAN TRUE)
endmacro()
CML
cat > "$w/src/libpkg/libpkg-extras.cmake" <<'CML'
include("${libpkg_DIR}/libpkg_macro.cmake")
CML
cat > "$w/src/libpkg/CMakeLists.txt" <<'CML'
project(libpkg CXX)
find_package(ament_cmake REQUIRED)
find_package(ament_cmake_python REQUIRED)
ament_python_install_package(libpkg)
add_library(libpkg_core SHARED a.cpp)
ament_export_libraries(libpkg_core)
ament_package(CONFIG_EXTRAS "libpkg-extras.cmake")
CML
cat > "$w/src/user/CMakeLists.txt" <<'CML'
project(user CXX)
find_package(ament_cmake REQUIRED)
find_package(libpkg REQUIRED)
libpkg_setup()
find_package(rclcpp_lifecycle REQUIRED)
find_package(rclcpp_action REQUIRED)
find_package(rcutils REQUIRED)
add_library(user_lib STATIC u.cpp)
ament_target_dependencies(user_lib libpkg rclcpp_lifecycle)
get_target_property(_l user_lib LINK_LIBRARIES)
get_target_property(_li libpkg::libpkg INTERFACE_LINK_LIBRARIES)
get_target_property(_ii libpkg::libpkg INTERFACE_INCLUDE_DIRECTORIES)
message(STATUS "setup=[${LIBPKG_SETUP_RAN}] TARGETS=[${libpkg_TARGETS}]")
message(STATUS "user LINK=[${_l}]")
message(STATUS "libpkg IFACE=[${_li}] INC=[${_ii}]")
if(TARGET libpkg::libpkg_core)
    message(STATUS "aliased")
endif()
foreach(_p rclcpp_lifecycle rclcpp_action)
    if(TARGET ${_p}::${_p})
        message(STATUS "${_p}: target")
    endif()
endforeach()
CML
cat > "$w/ament/share/upstream_lib/cmake/upstream_libConfig.cmake" <<'CML'
include("${CMAKE_CURRENT_LIST_DIR}/ament_cmake_export_include_directories-extras.cmake")
CML
cat > "$w/ament/share/upstream_lib/cmake/ament_cmake_export_include_directories-extras.cmake" <<'CML'
normalize_path(_d "${CMAKE_CURRENT_LIST_DIR}")
CML
mkws() {
    cat > "$w/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ws CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
set(NROS_INTERFACE_SEARCH_PATH "\${CMAKE_SOURCE_DIR}/src")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
# Stand-in for a message package codegen already wired.
add_library(vendor_msgs__nano_ros_cpp INTERFACE)
add_library(rcl_interfaces__nano_ros_cpp INTERFACE)
include("$ROOT/cmake/find/_NrosFindRosMsgPackage.cmake")
_nros_find_ros_msg_package(vendor_msgs)
find_package(rcl_interfaces REQUIRED)
message(STATUS "msg TARGETS=[\${vendor_msgs_TARGETS}] rcl=[\${rcl_interfaces_TARGETS}]")
$1
CML
    rm -rf "$w/b"
    AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b" -DCMAKE_PREFIX_PATH="$w/ament" 2>&1
}
out="$(mkws 'add_subdirectory(src/libpkg)
add_subdirectory(src/user)')" || true
expect "10. the multi-package workspace configures" "Generating done" "$out"
expect "10. a sibling finds the library package and its CONFIG_EXTRAS ran" \
    "setup=[TRUE] TARGETS=[libpkg::libpkg]" "$out"
expect "10. ament_target_dependencies links it" "user LINK=[libpkg::libpkg;rclcpp_lifecycle::rclcpp_lifecycle]" "$out"
expect "10. <pkg>::<pkg> carries the exported library and the package include/" \
    "libpkg IFACE=[libpkg_core] INC=[$w/src/libpkg/include]" "$out"
expect "10. an exported library is aliased <pkg>::<target>" "aliased" "$out"
expect "10. rclcpp_lifecycle resolves to a target" "rclcpp_lifecycle: target" "$out"
expect "10. rclcpp_action resolves to a target" "rclcpp_action: target" "$out"
expect "10. a message package states <pkg>_TARGETS, rcl_interfaces too" \
    "msg TARGETS=[vendor_msgs::vendor_msgs] rcl=[rcl_interfaces::rcl_interfaces]" "$out"
out="$(mkws 'add_subdirectory(src/user)
add_subdirectory(src/libpkg)')" || true
expect "10. a package found before it is configured is refused by name" \
    "find_package(libpkg) asks for a package of this workspace" "$out"
out="$(mkws 'find_package(upstream_lib REQUIRED)')" || true
expect "10. an installed package with no module is refused naming it" \
    "find_package(upstream_lib) loaded the INSTALLED ROS 2 package's" "$out"
refute "10. ...not as an unknown ament command" 'Unknown CMake command "normalize_path"' "$out"

fi  # have_cli (case 10)

# 11. phase-518 -- the link pass on a road with no platform link command
#     (Zephyr: NanoRosEntry defines the deferred wrapper, nothing defines
#     `nros_platform_link_app`). It used to schedule a call to the missing
#     command, and the configure died at the end of the directory.
d="$WORK/link-no-platform"; mkdir -p "$d"; : > "$d/a.cpp"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(lnp CXX)
function(nros_platform_link_app_deferred target)
    cmake_language(EVAL CODE
        "cmake_language(DEFER CALL nros_platform_link_app_once [[\${target}]])")
endfunction()
include("$ROOT/cmake/NanoRosAmentTargetDeps.cmake")
add_executable(img a.cpp)
_nros_ament_link_app(img)
message(STATUS "link pass asked")
CML
out="$(cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "11. with no platform link command the link pass is a no-op" "Generating done" "$out"
refute "11. ...and schedules no call to a missing command" "Unknown CMake command" "$out"

# 12. phase-518 -- the C/C++ FreeRTOS carrier's app stack, from
#     NROS_MEMORY_APP_STACK_BYTES (issue 2070), 64 KiB unset.
d="$WORK/app-stack"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(appstack NONE)
include("$ROOT/cmake/NanoRosBoardNet.cmake")
_nros_freertos_entry_app_stack(_def)
set(NROS_MEMORY_APP_STACK_BYTES 196608)
_nros_freertos_entry_app_stack(_set)
message(STATUS "stack default=[\${_def}] set=[\${_set}]")
CML
out="$(cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "12. the app stack defaults to 64 KiB and follows NROS_MEMORY_APP_STACK_BYTES" \
    "stack default=[65536] set=[196608]" "$out"

# 13. issue 2095 -- `nros_link_app_dependency` on a STATIC library (Zephyr's
#     `app`) does what `target_link_libraries(<t> PRIVATE <lib>)` does: the
#     link item, and `$<LINK_ONLY:<lib>>` in INTERFACE_LINK_LIBRARIES. Without
#     the interface half the runtime dropped off `app`'s own link items, the
#     final line put it ahead of the whole-archived message FFI staticlib, and
#     every native_sim C++ image defined `__popcountdi2` twice. An executable
#     takes no interface half, and the user's signature stays free either way.
d="$WORK/link-app-dep"; mkdir -p "$d"; : > "$d/a.cpp"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(lad CXX)
include("$ROOT/cmake/NanoRosLinkAppDependency.cmake")
add_library(rt INTERFACE)
add_library(app STATIC a.cpp)
target_link_libraries(app user_lib_plain)
nros_link_app_dependency(app rt)
add_executable(img a.cpp)
nros_link_app_dependency(img rt)
get_target_property(_al app LINK_LIBRARIES)
get_target_property(_ai app INTERFACE_LINK_LIBRARIES)
get_target_property(_il img LINK_LIBRARIES)
get_target_property(_ii img INTERFACE_LINK_LIBRARIES)
message(STATUS "static LINK=[\${_al}] IFACE=[\${_ai}]")
message(STATUS "exe LINK=[\${_il}] IFACE=[\${_ii}]")
CML
out="$(cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "13. a static app keeps the user's plain signature and configures" "Generating done" "$out"
expect "13. ...links the runtime" "static LINK=[user_lib_plain;rt]" "$out"
expect "13. ...and carries it to the final link as LINK_ONLY" 'IFACE=[user_lib_plain;$<LINK_ONLY:rt>]' "$out"
expect "13. an executable takes the link item and no interface half" "exe LINK=[rt] IFACE=[_ii-NOTFOUND]" "$out"

if [ "$have_cli" -eq 1 ]; then
# 14. issue 2678 -- on a board every `add_executable` is an image, and
#     `nano_ros_add_plain_executable` is the builtin: a helper with its own
#     main, not routed to the image verb. The verb is a stand-in that records
#     each image it is asked for; the next plain `add_executable` after the
#     helper is an image again (the switch is function-scoped).
mk_plain() {
    local d="$WORK/plain-$1"; mkdir -p "$d"; : > "$d/a.cpp"; : > "$d/h.cpp"
    cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(plainexe CXX)
set(NROS_PLATFORM $1)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
include("$ROOT/cmake/NanoRosVerbs.cmake")
# Stand-in for the image verb: record the image, build nothing.
function(nano_ros_add_executable name)
    set_property(GLOBAL APPEND PROPERTY IMAGES \${name})
endfunction()
add_executable(img a.cpp)
nano_ros_add_plain_executable(helper h.cpp)
add_executable(img2 a.cpp)
get_property(_i GLOBAL PROPERTY IMAGES)
get_target_property(_ht helper TYPE)
get_target_property(_hp helper NROS_PLAIN_EXECUTABLE)
message(STATUS "images=[\${_i}] helper TYPE=[\${_ht}] plain=[\${_hp}]")
CML
    AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1
}
out="$(mk_plain freertos)" || true
expect "14. on a board the helper is the builtin, both add_executables images" \
    "images=[img;img2] helper TYPE=[EXECUTABLE] plain=[TRUE]" "$out"
out="$(mk_plain posix)" || true
expect "14. on posix it is the same builtin" \
    "helper TYPE=[EXECUTABLE] plain=[TRUE]" "$out"
d="$WORK/plain-refused"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(plainref NONE)
include("$ROOT/cmake/NanoRosVerbs.cmake")
nano_ros_add_plain_executable(nothing)
CML
out="$(cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "14. a plain executable with no sources is refused by name" \
    "nano_ros_add_plain_executable(nothing) names no sources" "$out"

# 15. issue 2861 -- in a configure that states its Zephyr image, only the
#     application's OWN CMakeLists deploys to it by default. The same call in a
#     subdirectory of the application, with no DEPLOY, is refused by name
#     rather than falling through to the host deploy (an `int main(int,
#     char**)` program that fails at link).
d="$WORK/sub-entry"; mkdir -p "$d/sub"; : > "$d/sub/a.c"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(subentry C)
set(ZEPHYR_BASE "$d/no-zephyr")
add_library(app INTERFACE)
set(APPLICATION_SOURCE_DIR "\${CMAKE_CURRENT_SOURCE_DIR}")
set(NROS_IMAGE_SYSTEM_DIR "$d/bringup")
set(NROS_IMAGE zephyr)
include("$ROOT/cmake/NanoRosVerbs.cmake")
add_subdirectory(sub)
CML
echo 'nano_ros_add_executable(talker a.c)' > "$d/sub/CMakeLists.txt"
out="$(cmake -S "$d" -B "$d/b" 2>&1 | tr -s ' \n' '  ')" || true
expect "15. an entry in a subdirectory of the Zephyr application is refused" \
    "this is a subdirectory of the Zephyr application" "$out"
expect "15. ...naming both remedies" "or state DEPLOY zephyr" "$out"

fi  # have_cli (cases 14-15)

# 16. GitHub #6929 / #6941 -- released Autoware packages, CMakeLists.txt
#     unmodified (autoware_universe 0.53.2): `autoware_package()` from
#     `autoware_cmake`, a component registered through
#     `autoware_agnocast_wrapper_register_node`, and the `<test_depend>`s
#     every Autoware package names. The package.xml keeps the upstream
#     dependency names this case can answer without message codegen.
if [ "$have_cli" -eq 1 ]; then
w="$WORK/autoware"; d="$w/src/autoware_command_mode_decider"
mkdir -p "$d/src/plugin" "$w/src/autoware_stop_mode_operator/src"
for f in src/plugin/plugin.cpp src/plugin/status.cpp src/command_mode_decider_base.cpp; do
    : > "$d/$f"
done
: > "$w/src/autoware_stop_mode_operator/src/stop_mode_operator.cpp"
: > "$w/src/autoware_stop_mode_operator/src/continuous_condition.cpp"
cat > "$d/package.xml" <<'XML'
<?xml version="1.0"?>
<package format="3">
  <name>autoware_command_mode_decider</name>
  <version>0.53.0</version>
  <description>The autoware_command_mode_decider package</description>
  <maintainer email="isamu.takagi@tier4.jp">Takagi, Isamu</maintainer>
  <license>Apache License 2.0</license>
  <buildtool_depend>ament_cmake_auto</buildtool_depend>
  <buildtool_depend>autoware_cmake</buildtool_depend>
  <depend>autoware_agnocast_wrapper</depend>
  <depend>autoware_utils_rclcpp</depend>
  <depend>rclcpp</depend>
  <depend>rclcpp_components</depend>
  <test_depend>ament_lint_auto</test_depend>
  <test_depend>autoware_lint_common</test_depend>
  <export>
    <build_type>ament_cmake</build_type>
  </export>
</package>
XML
sed -e 's/autoware_command_mode_decider/autoware_stop_mode_operator/' \
    -e '/agnocast/d' -e '/autoware_utils_rclcpp/d' "$d/package.xml" \
    > "$w/src/autoware_stop_mode_operator/package.xml"
# autoware_utils_rclcpp (autoware_utils 1.4.2): a header-only package, built
# from source as a sibling, CMakeLists verbatim.
u="$w/src/autoware_utils_rclcpp"
mkdir -p "$u/include/autoware_utils_rclcpp"
: > "$u/include/autoware_utils_rclcpp/polling_subscriber.hpp"
sed -e 's/autoware_command_mode_decider/autoware_utils_rclcpp/' \
    -e '/agnocast/d' -e '/autoware_utils_rclcpp<\/depend>/d' -e '/rclcpp_components/d' \
    "$d/package.xml" > "$u/package.xml"
cat > "$u/CMakeLists.txt" <<'CML'
cmake_minimum_required(VERSION 3.14)
project(autoware_utils_rclcpp)

find_package(autoware_cmake REQUIRED)
autoware_package()

if(BUILD_TESTING)
  file(GLOB_RECURSE test_files test/*.cpp)
  ament_auto_add_gtest(test_${PROJECT_NAME} ${test_files})
endif()

ament_auto_package()
CML
# Verbatim from autoware_universe 0.53.2.
cat > "$d/CMakeLists.txt" <<'CML'
cmake_minimum_required(VERSION 3.8)
project(autoware_command_mode_decider)

find_package(autoware_cmake REQUIRED)
autoware_package()

ament_auto_add_library(${PROJECT_NAME} SHARED
  "src/plugin/plugin.cpp"
  "src/plugin/status.cpp"
  "src/command_mode_decider_base.cpp"
)

target_include_directories(${PROJECT_NAME} PRIVATE
  "src"
)

autoware_agnocast_wrapper_register_node(${PROJECT_NAME}
  PLUGIN "autoware::command_mode_decider::CommandModeDeciderBase"
  EXECUTABLE "command_mode_decider_node"
  AGNOCAST_EXECUTOR CallbackIsolatedAgnocastExecutor
  ROS2_EXECUTOR MultiThreadedExecutor
)

if(BUILD_TESTING)
endif()

ament_auto_package(INSTALL_TO_SHARE config launch)
CML
cat > "$w/src/autoware_stop_mode_operator/CMakeLists.txt" <<'CML'
cmake_minimum_required(VERSION 3.8)
project(autoware_stop_mode_operator)

find_package(autoware_cmake REQUIRED)
autoware_package()

ament_auto_add_library(${PROJECT_NAME} SHARED
  "src/stop_mode_operator.cpp"
  "src/continuous_condition.cpp"
)

rclcpp_components_register_node(${PROJECT_NAME}
  PLUGIN "autoware::stop_mode_operator::StopModeOperator"
  EXECUTABLE "stop_mode_operator_node"
)

if(BUILD_TESTING)
endif()

ament_auto_package(INSTALL_TO_SHARE config launch)
CML
cat > "$w/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ws CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
set(NROS_INTERFACE_SEARCH_PATH "\${CMAKE_SOURCE_DIR}/src")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
add_subdirectory(src/autoware_utils_rclcpp)
add_subdirectory(src/autoware_command_mode_decider)
add_subdirectory(src/autoware_stop_mode_operator)
foreach(_t command_mode_decider_node stop_mode_operator_node)
    get_target_property(_std \${_t} CXX_STANDARD)
    message(STATUS "\${_t} std=[\${_std}]")
endforeach()
get_directory_property(_opts DIRECTORY src/autoware_command_mode_decider COMPILE_OPTIONS)
get_directory_property(_root_opts COMPILE_OPTIONS)
message(STATUS "decider opts=[\${_opts}] root opts=[\${_root_opts}]")
get_target_property(_dl autoware_command_mode_decider LINK_LIBRARIES)
message(STATUS "decider LINK=[\${_dl}]")
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b" 2>&1)" || true
expect "16. released Autoware packages configure unmodified" "Generating done" "$out"
expect "16. the agnocast-wrapped component is an executable, built as C++17" \
    "command_mode_decider_node std=[17]" "$out"
expect "16. ...and the plain rclcpp_components one" "stop_mode_operator_node std=[17]" "$out"
expect "16. autoware_utils_rclcpp builds from source and the component links it" \
    "autoware_utils_rclcpp::autoware_utils_rclcpp" "$out"
expect "16. ...and upstream's warning flags, in the package's own directory" \
    "decider opts=[-Wall;-Wextra;-Wpedantic] root opts=[]" "$out"
main="$w/b/src/autoware_command_mode_decider/nros_ament_main/command_mode_decider_node_main.cpp"
if [ -f "$main" ]; then
    expect "16. the wrapper's main constructs the PLUGIN" \
        "make_component<autoware::command_mode_decider::CommandModeDeciderBase>" "$(cat "$main")"
else
    echo "  FAIL  16. no generated main at $main"; fail=1
fi
out="$(ENABLE_AGNOCAST=1 AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b2" 2>&1)" || true
expect "16. ENABLE_AGNOCAST=1 is refused by name" \
    "ENABLE_AGNOCAST=1, but nano-ros has no agnocast" "$out"
sed -i 's/ROS2_EXECUTOR MultiThreadedExecutor/ROS2_EXECUTOR EventsExecutor/' "$d/CMakeLists.txt"
out="$(AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b3" 2>&1 | tr -s ' \n' '  ')" || true
expect "16. an executor upstream does not accept is refused as upstream does" \
    "invalid ROS2_EXECUTOR 'EventsExecutor'" "$out"
fi  # have_cli (case 16)

# 17. GitHub #7084 -- the CMake spellings released Autoware packages use beside
#     the verbs (osqp_interface, utils_debug, motion_utils, pid): the PLAIN
#     `target_link_libraries` signature on a target an ament verb made, and the
#     keyword one on another; sources as `DIRECTORY`; a second target of the
#     package linking the first without saying so; and
#     `autoware_ament_auto_package()`. Built, not only configured: the link
#     lines are what the signatures decide.
if [ "$have_cli" -eq 1 ]; then
w="$WORK/aw-spellings"; d="$w/src/aw_lib"; c="$w/src/aw_user"
mkdir -p "$d/src/deep" "$d/include/aw_lib" "$c/src"
echo 'int aw_one(); int aw_vendor(); int aw_one() { return aw_vendor(); }' > "$d/src/one.cpp"
echo 'int aw_two(); int aw_two() { return 2; }' > "$d/src/deep/two.cc"
echo 'int aw_vendor(); int aw_vendor() { return 1; }' > "$d/vendor.cpp"
echo 'int aw_one(); int aw_two(); int main() { return aw_one() + aw_two() == 3 ? 0 : 1; }' \
    | tee "$d/tool.cpp" > "$c/src/main.cpp"
echo 'int aw_one(); int aw_three(); int aw_three() { return aw_one(); }' > "$d/three.cpp"
for p in aw_lib aw_user; do cat > "$w/src/$p/package.xml" <<XML
<?xml version="1.0"?>
<package format="3">
  <name>$p</name>
  <version>0.0.0</version>
  <description>the spellings of a released Autoware package</description>
  <maintainer email="none@example.com">none</maintainer>
  <license>Apache-2.0</license>
  <buildtool_depend>autoware_cmake</buildtool_depend>
</package>
XML
done
cat > "$d/CMakeLists.txt" <<'CML'
cmake_minimum_required(VERSION 3.14)
project(aw_lib)
find_package(autoware_cmake REQUIRED)
autoware_package()
add_library(aw_vendor STATIC vendor.cpp)
ament_auto_add_library(${PROJECT_NAME} SHARED DIRECTORY src)
target_link_libraries(${PROJECT_NAME} aw_vendor)
ament_auto_add_library(aw_lib_more SHARED three.cpp)
target_link_libraries(aw_lib_more PUBLIC aw_vendor)
ament_auto_add_library(aw_lib_alone SHARED NO_TARGET_LINK_LIBRARIES vendor.cpp)
ament_auto_add_executable(aw_tool DIRECTORY tool)
target_link_libraries(aw_tool aw_vendor)
rclcpp_components_register_node(${PROJECT_NAME} PLUGIN "aw::Node" EXECUTABLE ${PROJECT_NAME}_node)
target_link_libraries(${PROJECT_NAME}_node aw_vendor)
set_target_properties(${PROJECT_NAME}_node PROPERTIES EXCLUDE_FROM_ALL TRUE)
autoware_ament_auto_package(INSTALL_TO_SHARE config USE_SCOPED_HEADER_INSTALL_DIR EXPORT_LIBRARY_TARGETS)
CML
mkdir -p "$d/tool"; mv "$d/tool.cpp" "$d/tool/tool.cpp"
cat > "$c/CMakeLists.txt" <<'CML'
cmake_minimum_required(VERSION 3.14)
project(aw_user)
find_package(autoware_cmake REQUIRED)
autoware_package()
ament_auto_add_executable(aw_user_main src/main.cpp)
target_link_libraries(aw_user_main aw_lib::aw_lib)
autoware_ament_auto_package()
CML
cat > "$w/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ws CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
add_subdirectory(src/aw_lib)
add_subdirectory(src/aw_user)
foreach(_t aw_lib_more aw_lib_alone)
    get_target_property(_l \${_t} LINK_LIBRARIES)
    message(STATUS "\${_t} LINK=[\${_l}]")
endforeach()
CML
out="$(AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b" 2>&1)" || true
expect "17. plain and keyword links beside the ament verbs configure" "Generating done" "$out"
expect "17. a library links the package's earlier ones" "aw_lib_more LINK=[aw_lib;" "$out"
refute "17. ...not with NO_TARGET_LINK_LIBRARIES" "aw_lib_alone LINK=[aw_lib" "$out"
rc=0; bout="$(cmake --build "$w/b" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && "$w/b/src/aw_lib/aw_tool" && "$w/b/src/aw_user/aw_user_main"; then
    echo "  ok    17. DIRECTORY sources, the plain link and the exported library build and run"
else
    echo "  FAIL  17. build rc=$rc"; tail -20 <<<"$bout"; fail=1
fi
sed -i 's/DIRECTORY src)/DIRECTORY nowhere)/' "$d/CMakeLists.txt"
out="$(AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b2" 2>&1 | tr -s ' \n' '  ')" || true
expect "17. a DIRECTORY with no sources is refused by name" "no source files found in directory" "$out"
fi  # have_cli (case 17)

# 18. A library nano-ros provides steps aside for the workspace's own copy of it.
#     L4 vendors OSQP as a workspace package `osqp_vendor` whose CMakeLists
#     defines `osqp` and creates `osqp::osqp` only if it is not a target yet; a
#     consumer runs find_package(osqp_vendor), then find_package(osqp). The
#     package below is that shape. find_package(osqp) is nano-ros's module (no
#     workspace package is NAMED osqp, so no workspace stub shadows it), and:
#       - with osqp_vendor configured first, it hands out the workspace's
#         osqp::osqp, says so once, and builds nothing of its own;
#       - run before osqp_vendor is configured, it refuses, naming the <depend>
#         that orders it first (before, it built nano-ros's OSQP, claimed
#         osqp::osqp, and the workspace package silently skipped its own);
#       - a configured osqp_vendor with no osqp::osqp is refused by name.
#     A ported library whose find name IS a workspace package name is shadowed
#     by that package's stub already: a workspace `angles` wins over the port.
if [ "$have_cli" -eq 1 ]; then
w="$WORK/ws-step-aside"
mkdir -p "$w/src/osqp_vendor" "$w/src/mpc" "$w/src/early" "$w/src/angles/include/angles" "$w/src/user_angles"
for p in osqp_vendor mpc early angles user_angles; do
    printf '<package format="3"><name>%s</name><buildtool_depend>ament_cmake</buildtool_depend></package>\n' "$p" \
        > "$w/src/$p/package.xml"
done
: > "$w/src/osqp_vendor/osqp.c"
cat > "$w/src/osqp_vendor/CMakeLists.txt" <<'CML'
project(osqp_vendor C)
find_package(ament_cmake REQUIRED)
add_library(osqp STATIC osqp.c)
if(NOT NO_OSQP_TARGET AND NOT TARGET osqp::osqp)
    add_library(osqp::osqp INTERFACE IMPORTED GLOBAL)
    target_link_libraries(osqp::osqp INTERFACE osqp)
endif()
ament_export_libraries(osqp)
ament_package()
CML
for p in mpc early; do
cat > "$w/src/$p/CMakeLists.txt" <<CML
project($p CXX)
find_package(ament_cmake REQUIRED)
find_package(osqp REQUIRED)
get_target_property(_l osqp::osqp INTERFACE_LINK_LIBRARIES)
message(STATUS "$p osqp::osqp=[\${_l}]")
if(TARGET nros-osqp)
    message(STATUS "$p: nano-ros built its own OSQP")
endif()
CML
done
cat > "$w/src/angles/CMakeLists.txt" <<'CML'
project(angles CXX)
find_package(ament_cmake REQUIRED)
ament_package()
CML
cat > "$w/src/user_angles/CMakeLists.txt" <<'CML'
project(user_angles CXX)
find_package(ament_cmake REQUIRED)
find_package(angles REQUIRED)
if(TARGET nros-angles)
    message(STATUS "user_angles: the nano-ros port was loaded")
else()
    message(STATUS "user_angles: the workspace's angles")
endif()
CML
mksa() {
    cat > "$w/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ws_step_aside C CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
set(NROS_INTERFACE_SEARCH_PATH "\${CMAKE_SOURCE_DIR}/src")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
$1
CML
    rm -rf "$w/b"
    AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b" "${@:2}" 2>&1 | tr -s ' \n' '  '
}
out="$(mksa 'add_subdirectory(src/osqp_vendor)
add_subdirectory(src/mpc)')" || true
expect "18. osqp_vendor first: the workspace configures" "Generating done" "$out"
expect "18. ...find_package(osqp) hands out the workspace's osqp::osqp" "mpc osqp::osqp=[osqp]" "$out"
expect "18. ...and says so once" "find_package(osqp) uses this workspace's own \`osqp_vendor\` package" "$out"
refute "18. ...and builds no OSQP of its own" "mpc: nano-ros built its own OSQP" "$out"
out="$(mksa 'add_subdirectory(src/early)
add_subdirectory(src/osqp_vendor)')" || true
expect "18. find_package(osqp) before osqp_vendor is configured is refused" \
    "find_package(osqp) in early ran before this workspace's own \`osqp_vendor\` package was configured" "$out"
expect "18. ...naming the <depend> that orders it first" "Add <depend>osqp_vendor</depend> to early's package.xml" "$out"
refute "18. ...and builds no OSQP" "early: nano-ros built its own OSQP" "$out"
out="$(mksa 'add_subdirectory(src/osqp_vendor)
add_subdirectory(src/mpc)' -DNO_OSQP_TARGET=ON)" || true
expect "18. a configured osqp_vendor with no osqp::osqp is refused by name" \
    "\`osqp_vendor\` package is configured but defines no \`osqp::osqp\` target" "$out"
out="$(mksa 'add_subdirectory(src/angles)
add_subdirectory(src/user_angles)')" || true
expect "18. a same-name workspace package shadows a ported library" "user_angles: the workspace's angles" "$out"
fi  # have_cli (case 18)

# 19. find_package(Eigen3) steps aside too (GitHub #7863). The workspace
#     package `eigen` below is the shape a user project ships: header-only, an
#     `eigen_headers` INTERFACE target, `Eigen3::Eigen` IMPORTED GLOBAL
#     linking it only if not a target yet, `Eigen3_DIR` forced to its own
#     `cmake/`, which holds an Eigen3Config.cmake (3.4.0) that refuses without
#     the package's include dir. Consumers are upstream packages calling
#     find_package(Eigen3 REQUIRED) and reading EIGEN3_INCLUDE_DIRS.
#       - eigen configured first: its config answers (include dir, version
#         3.4.0), said once, and nano-ros's Eigen is not loaded;
#       - the same without the config (NO_EIGEN_CONFIG): its target answers,
#         with the include dir of the target it links;
#       - find_package(Eigen3) before eigen is configured: refused, naming the
#         <depend>;
#       - a configured eigen with no Eigen3::Eigen: refused by name;
#       - no workspace package, an Eigen3::Eigen defined earlier: used, not
#         shadowed by nano-ros's copy.
if [ "$have_cli" -eq 1 ]; then
w="$WORK/ws-step-aside-eigen"
mkdir -p "$w/src/eigen/include/eigen3" "$w/src/eigen/cmake" "$w/src/traj" "$w/src/early"
for p in eigen traj early; do
    printf '<package format="3"><name>%s</name><buildtool_depend>ament_cmake</buildtool_depend></package>\n' "$p" \
        > "$w/src/$p/package.xml"
done
cat > "$w/src/eigen/CMakeLists.txt" <<'CML'
project(eigen CXX)
find_package(ament_cmake REQUIRED)
set(EIGEN_PATCHED_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/include/eigen3" CACHE INTERNAL "")
if(NOT NO_EIGEN_TARGET)
    add_library(eigen_headers INTERFACE)
    target_include_directories(eigen_headers SYSTEM INTERFACE "${EIGEN_PATCHED_INCLUDE_DIR}")
    if(NOT TARGET Eigen3::Eigen)
        add_library(Eigen3::Eigen INTERFACE IMPORTED GLOBAL)
        target_link_libraries(Eigen3::Eigen INTERFACE eigen_headers)
    endif()
endif()
if(NOT NO_EIGEN_CONFIG)
    set(Eigen3_DIR "${CMAKE_CURRENT_SOURCE_DIR}/cmake" CACHE PATH "" FORCE)
endif()
ament_package()
CML
cat > "$w/src/eigen/cmake/Eigen3Config.cmake" <<'CML'
if(NOT EIGEN_PATCHED_INCLUDE_DIR)
    message(FATAL_ERROR "eigen's Eigen3Config: EIGEN_PATCHED_INCLUDE_DIR is not set")
endif()
if(NOT TARGET Eigen3::Eigen)
    add_library(Eigen3::Eigen INTERFACE IMPORTED GLOBAL)
    target_include_directories(Eigen3::Eigen INTERFACE "${EIGEN_PATCHED_INCLUDE_DIR}")
endif()
set(Eigen3_FOUND TRUE)
set(EIGEN3_FOUND TRUE)
set(EIGEN3_INCLUDE_DIR "${EIGEN_PATCHED_INCLUDE_DIR}")
set(EIGEN3_INCLUDE_DIRS "${EIGEN_PATCHED_INCLUDE_DIR}")
set(EIGEN3_VERSION_STRING 3.4.0)
CML
cat > "$w/src/eigen/cmake/Eigen3ConfigVersion.cmake" <<'CML'
set(PACKAGE_VERSION 3.4.0)
if(PACKAGE_FIND_VERSION VERSION_GREATER PACKAGE_VERSION)
    set(PACKAGE_VERSION_COMPATIBLE FALSE)
else()
    set(PACKAGE_VERSION_COMPATIBLE TRUE)
endif()
CML
for p in traj early; do
cat > "$w/src/$p/CMakeLists.txt" <<CML
project($p CXX)
find_package(ament_cmake REQUIRED)
find_package(Eigen3 3.3 REQUIRED)
message(STATUS "$p EIGEN3_INCLUDE_DIRS=[\${EIGEN3_INCLUDE_DIRS}] version=[\${EIGEN3_VERSION_STRING}]")
if(TARGET nros-eigen3)
    message(STATUS "$p: nano-ros loaded its own Eigen")
endif()
CML
done
mkse() {
    cat > "$w/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(ws_step_aside_eigen C CXX)
add_library(nros_runtime_stand_in INTERFACE)
add_library(NanoRos::NanoRosCpp ALIAS nros_runtime_stand_in)
set(NROS_INTERFACE_SEARCH_PATH "\${CMAKE_SOURCE_DIR}/src")
include("$ROOT/cmake/NanoRosAmentSurface.cmake")
$1
CML
    rm -rf "$w/b"
    AMENT_PREFIX_PATH= cmake -S "$w" -B "$w/b" "${@:2}" 2>&1 | tr -s ' \n' '  '
}
inc="$w/src/eigen/include/eigen3"
out="$(mkse 'add_subdirectory(src/eigen)
add_subdirectory(src/traj)')" || true
expect "19. eigen first: the workspace configures" "Generating done" "$out"
expect "19. ...its Eigen3 config answers, with its include dir and version" \
    "traj EIGEN3_INCLUDE_DIRS=[$inc] version=[3.4.0]" "$out"
expect "19. ...and says so once" "find_package(Eigen3) uses the Eigen3 config at $w/src/eigen/cmake" "$out"
refute "19. ...and loads no Eigen of its own" "traj: nano-ros loaded its own Eigen" "$out"
out="$(mkse 'add_subdirectory(src/eigen)
add_subdirectory(src/traj)' -DNO_EIGEN_CONFIG=ON)" || true
expect "19. eigen without a config: its target answers, with the include dir it links" \
    "traj EIGEN3_INCLUDE_DIRS=[$inc] version=[]" "$out"
expect "19. ...and says so once" "find_package(Eigen3) uses this workspace's own \`eigen\` package" "$out"
refute "19. ...and loads no Eigen of its own" "traj: nano-ros loaded its own Eigen" "$out"
out="$(mkse 'add_subdirectory(src/early)
add_subdirectory(src/eigen)')" || true
expect "19. find_package(Eigen3) before eigen is configured is refused" \
    "find_package(Eigen3) in early ran before this workspace's own \`eigen\` package was configured" "$out"
expect "19. ...naming the <depend> that orders it first" "Add <depend>eigen</depend> to early's package.xml" "$out"
out="$(mkse 'add_subdirectory(src/eigen)
add_subdirectory(src/traj)' -DNO_EIGEN_TARGET=ON -DNO_EIGEN_CONFIG=ON)" || true
expect "19. a configured eigen with no Eigen3::Eigen is refused by name" \
    "\`eigen\` package is configured but defines neither an \`Eigen3::Eigen\` target nor an \`Eigen3_DIR\`" "$out"
out="$(mkse 'add_subdirectory(src/eigen)
add_subdirectory(src/traj)' -DNO_EIGEN_TARGET=ON)" || true
expect "19. a configured eigen shipping only its Eigen3 config: the config answers" \
    "traj EIGEN3_INCLUDE_DIRS=[$inc] version=[3.4.0]" "$out"
refute "19. ...and nano-ros's Eigen is not loaded" "traj: nano-ros loaded its own Eigen" "$out"
rm -rf "$w/src/eigen"
# An Eigen3_DIR the workspace did not set (a host config another package
# found in config mode) is not followed: the pinned copy answers.
mkdir -p "$WORK/host-eigen/cmake"
cat > "$WORK/host-eigen/cmake/Eigen3Config.cmake" <<'CML'
set(Eigen3_FOUND TRUE)
set(EIGEN3_INCLUDE_DIRS "/usr/include/eigen3")
set(EIGEN3_VERSION_STRING 3.4.99)
message(STATUS "the host Eigen3 config was read")
CML
printf 'set(PACKAGE_VERSION 3.4.99)\nset(PACKAGE_VERSION_COMPATIBLE TRUE)\n' \
    > "$WORK/host-eigen/cmake/Eigen3ConfigVersion.cmake"
out="$(mkse 'add_subdirectory(src/traj)' -DEigen3_DIR="$WORK/host-eigen/cmake")" || true
expect "19. no workspace package and a foreign Eigen3_DIR: nano-ros's Eigen answers" \
    "traj: nano-ros loaded its own Eigen" "$out"
expect "19. ...at the pinned version" "version=[3.4.0]" "$out"
refute "19. ...and the foreign config is not read" "the host Eigen3 config was read" "$out"
out="$(mkse 'add_library(other_eigen INTERFACE)
target_include_directories(other_eigen INTERFACE "/opt/other-eigen/include")
add_library(Eigen3::Eigen ALIAS other_eigen)
add_subdirectory(src/traj)')" || true
expect "19. an Eigen3::Eigen defined earlier is used" "traj EIGEN3_INCLUDE_DIRS=[/opt/other-eigen/include]" "$out"
expect "19. ...and said" "find_package(Eigen3) uses an \`Eigen3::Eigen\` target defined before this find" "$out"
refute "19. ...and nano-ros's Eigen is not loaded beside it" "traj: nano-ros loaded its own Eigen" "$out"
out="$(mkse 'add_library(other_eigen INTERFACE)
target_include_directories(other_eigen INTERFACE "\$<BUILD_INTERFACE:/opt/other-eigen/include>" "\$<INSTALL_INTERFACE:include/eigen3>")
add_library(Eigen3::Eigen ALIAS other_eigen)
add_subdirectory(src/traj)')" || true
expect "19. an earlier target's include generator expressions: the build side, unwrapped" \
    "traj EIGEN3_INCLUDE_DIRS=[/opt/other-eigen/include] version=[]" "$out"
fi  # have_cli (case 19)

# 20. GitHub #7863 -- an INSTALLED SDK has no third-party/: find_package(Eigen3)
#     reaches Eigen from the store. The layout below is an SDK's share/nano-ros
#     (cmake/, the index and packages/api/nros-eigen3, no third-party/):
#       - with the store holding `[source.eigen]`, the configure succeeds from
#         the store tree;
#       - with an empty store, it refuses, naming `nros setup --source eigen`
#         and no submodule command (the negative control: the store is what
#         answered above).
if [ "$have_cli" -eq 1 ] && eigen_store="$(nros_locate_source eigen)" \
        && [ "${eigen_store#"$ROOT"/}" = "$eigen_store" ]; then
sdk="$WORK/sdk/share/nano-ros"
mkdir -p "$sdk/packages/api"
cp -r "$ROOT/cmake" "$sdk/cmake"
cp "$ROOT/nros-sdk-index.toml" "$sdk/"
cp -r "$ROOT/packages/api/nros-eigen3" "$sdk/packages/api/"
d="$WORK/e3-installed"; mkdir -p "$d"
cat > "$d/CMakeLists.txt" <<CML
cmake_minimum_required(VERSION 3.22)
project(e3installed CXX)
list(PREPEND CMAKE_MODULE_PATH "$sdk/cmake/find")
find_package(Eigen3 3.3 REQUIRED)
message(STATUS "e3i INC=[\${EIGEN3_INCLUDE_DIR}] VER=[\${Eigen3_VERSION}]")
CML
out="$(cd "$WORK" && AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b" 2>&1)" || true
expect "20. an installed SDK finds Eigen in the store" "e3i INC=[$eigen_store] VER=[3.4.0]" "$out"
mkdir -p "$WORK/empty-nros-home"
out="$(cd "$WORK" && NROS_HOME="$WORK/empty-nros-home" AMENT_PREFIX_PATH= cmake -S "$d" -B "$d/b2" 2>&1)" || true
expect "20. ...with an empty store it refuses, naming the setup command" \
    "Run: nros setup --source eigen" "$out"
refute "20. ...and names no submodule command" "git submodule" "$out"
elif [ "$have_cli" -eq 1 ]; then
    # The gate claims `sources`, whose provisioning includes eigen: a store
    # without it is this gate's unmet precondition, which fails, never passes.
    echo "  FAIL  20. the store holds no [source.eigen] tree, so the installed-SDK case cannot run (nros setup --source eigen)"
    fail=1
fi

[ "$fail" -eq 0 ] && echo "cmake-ament-surface: OK" || { echo "cmake-ament-surface: FAILED"; exit 1; }
