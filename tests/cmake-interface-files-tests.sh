#!/bin/bash
# tests/cmake-interface-files-tests.sh -- #6218
#
# `_nros_package_interface_files` / `_nros_dir_has_interfaces`
# (cmake/NanoRosInterfaceFiles.cmake) are the one CMake rule for where a
# package keeps its interface files. rosidl names a type by the file's
# IMMEDIATE parent folder, so `system/msg/Foo.msg` is `<pkg>/msg/Foo`; every
# road globbed only `<pkg>/{msg,srv,action}/` and generated nothing for such a
# package. Cases:
#   1. a grouped package (`system/msg/Foo.msg`) is found, and is an interface
#      package;
#   2. a flat package reads as before;
#   3. the kind is the immediate parent only (`msg/versioned/X.msg` is not one,
#      nor is a node's `src/msg/` module): not an interface package;
#   4. a nested package, build output (by name or by `CMakeCache.txt`), a
#      hidden folder and a COLCON_IGNOREd folder are not entered;
#   5. one name defined twice stops the configure, naming both files;
#   7. a search-path entry's package under any ignore marker is not one of its
#      packages (`nros_interface_packages`), while an entry that itself
#      carries a marker is still read; a package below a group folder is one,
#      by the name it declares and not its directory's;
#   8. the find-stub layer skips it too: no `Find<pkg>.cmake` is written for
#      it, and the package-root lookup does not resolve it;
#   9. `nros_workspace_interfaces(PACKAGES ...)` builds the named packages
#      only, in dependency order; without PACKAGES it builds every one found,
#      and PACKAGES with no names builds none;
#  10. one name in the workspace, in an underlay on the search path and in an
#      ament prefix resolves to the workspace's copy, and to the next one as
#      each is taken away, on the CMake, west and cargo roads alike; a package added under a group re-runs the configure;
#  11. one name twice under the workspace is refused where it is used, naming
#      both, on the three roads; an unused one stops nothing.
#  12. a package nothing on the search list holds is NROS-0044 on the cargo
#      road, and the CMake and west roads print the same text: the package,
#      the package that wanted it, every entry searched with its reason, and
#      the remedy (RFC-0152 D6, GitHub #6336).
#  13. a package that is on the list and declares no interfaces is that
#      reason, never "not found", on the three roads alike.
#  14. an interface file that does not parse is NROS-0044 naming the file and
#      line, the same text on the three roads;
#  15. so is one using a construct nano-ros generates no code for, in an
#      .idl the CMake and west roads now list as the cargo road does (#6335).
#  16. two packages whose types nest each other's are one NROS-0044 naming
#      each field on the cycle, the same text on the three roads.
#  17. an interface file belongs to the folder holding its package.xml, never
#      to its kind folder's parent (a grouped `<pkg>/common/msg/` file is
#      `<pkg>`'s); among several files the root is the package declaring the
#      target's name (GitHub #7115).
#  18. a source package's list is what its rosidl_generate_interfaces call
#      declares: a grouped file it lists is read, one in its folders it does
#      not list is not (RFC-0152 D1, GitHub #6332);
#  19. an installed package's list is its rosidl_interfaces resource: an
#      unlisted file is not read, nor the .idl rosidl_adapter wrote;
#  20. a package declaring nothing is walked, a hand-written .idl is listed,
#      and the configure says the list was inferred;
#  21. an .idl-only package generates C on the CMake road, and C and C++
#      through the generate front doors (GitHub #6335).
# A throwaway `project(NONE)` configure per case (CONFIGURE_DEPENDS is refused
# in script mode); no compiler, seconds.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=scripts/lib/cmake-message.sh
source "$root/scripts/lib/cmake-message.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0

put() { mkdir -p "$(dirname "$1")"; printf '%s\n' "${2:-}" >"$1"; }

# issue 1850 -- this checkout's CLI, or the explicit $NROS_CLI the gate passes:
# it answers where a package is (#6333).
# shellcheck source=scripts/build/cargo.sh
source "$root/scripts/build/cargo.sh"
NROS_BIN="${NROS_CLI:-$(nros_cli_bin --checkout-only 2>/dev/null || true)}"
if [ -z "$NROS_BIN" ]; then
    echo "  FAIL  in-tree CLI not built -- run \`just setup-cli\`"
    exit 1
fi

# run <pkg dir> -> rc, out (FILES=<rel paths, ;-separated> HAS=<bool>)
run() {
    local d="$tmp/proj"
    rm -rf "$d"
    mkdir -p "$d"
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(interface_files_probe NONE)' \
        "include(\"$root/cmake/NanoRosInterfaceFiles.cmake\")" \
        "set(_pkg \"$1\")" \
        '_nros_package_interface_files("${_pkg}" _f)' \
        'set(_rel "")' \
        'foreach(_x IN LISTS _f)' \
        '  file(RELATIVE_PATH _r "${_pkg}" "${_x}")' \
        '  list(APPEND _rel "${_r}")' \
        'endforeach()' \
        '_nros_dir_has_interfaces("${_pkg}" _h)' \
        'message(STATUS "FILES=${_rel}")' \
        'message(STATUS "HAS=${_h}")' \
        >"$d/CMakeLists.txt"
    rc=0
    out="$(cmake -S "$d" -B "$d/b" 2>&1)" || rc=$?
}
check() { # <what> <0 = holds>
    if [ "$2" = 0 ]; then echo "  ok   $1"; else echo "  FAIL $1"; echo "$out" | sed 's/^/       /'; fail=1; fi
}

p="$tmp/grouped_msgs"
put "$p/package.xml" '<package format="3"><name>grouped_msgs</name></package>'
put "$p/system/msg/Foo.msg" 'uint8 state'
put "$p/operation/srv/Bar.srv" '---'
run "$p"
check "1. a grouped package is found, and is an interface package" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=system/msg/Foo.msg;operation/srv/Bar.srv$' <<<"$out" \
        && grep -q -- '-- HAS=TRUE$' <<<"$out"; echo $?)"

p="$tmp/flat_msgs"
put "$p/msg/Point.msg" 'float64 x'
put "$p/srv/Get.srv" '---'
put "$p/action/Go.action" $'---\n---'
run "$p"
check "2. a flat package reads as before" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=msg/Point.msg;srv/Get.srv;action/Go.action$' <<<"$out"; echo $?)"

p="$tmp/node_pkg"
put "$p/package.xml" '<package format="3"/>'
put "$p/msg/versioned/Old.msg" 'uint8 a'
put "$p/src/msg/mod.rs" ''
run "$p"
check "3. the kind is the immediate parent only; not an interface package" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=$' <<<"$out" \
        && grep -q -- '-- HAS=FALSE$' <<<"$out"; echo $?)"

p="$tmp/nested"
put "$p/package.xml" '<package format="3"/>'
put "$p/msg/Foo.msg" 'uint8 a'
put "$p/inner/package.xml" '<package/>'
put "$p/inner/msg/Foo.msg" 'uint8 b'
for skipped in build install log target .hidden ign cmake-build; do
    put "$p/$skipped/msg/Foo.msg" 'uint8 c'
done
put "$p/ign/COLCON_IGNORE" ''
put "$p/cmake-build/CMakeCache.txt" ''
run "$p"
check "4. nested packages, build output, hidden and ignored folders are not entered" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=msg/Foo.msg$' <<<"$out"; echo $?)"

p="$tmp/not_a_pkg"
put "$p/msg/Flat.msg" 'uint8 a'
put "$p/deep/tree/msg/Hidden.msg" 'uint8 b'
run "$p"
# #6218: a directory with no package.xml is read flat only, never walked.
check "6. a directory that is not a package is read flat, never walked" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=msg/Flat.msg$' <<<"$out"; echo $?)"

p="$tmp/dup"
put "$p/package.xml" '<package format="3"/>'
put "$p/a/msg/Foo.msg" 'uint8 a'
put "$p/b/msg/Foo.msg" 'uint8 b'
run "$p"
check "5. one name defined twice stops the configure, naming both files" \
    "$([ "$rc" -ne 0 ] && nros_cmake_says "$out" 'is defined twice' \
        && nros_cmake_says "$out" "$p/a/msg/Foo.msg" \
        && nros_cmake_says "$out" "$p/b/msg/Foo.msg"; echo $?)"

# run_root <root> -> rc, out (PXS=<rel package.xml paths> STUBS=<Find*.cmake>
# KEPT=<root lookup of kept_msgs> IGN=<root lookup of an ignored package>)
run_root() {
    local d="$tmp/proj"
    rm -rf "$d"
    mkdir -p "$d"
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(search_root_probe NONE)' \
        "include(\"$root/cmake/NanoRosInterfaceFiles.cmake\")" \
        "set(_root \"$1\")" \
        'set(NROS_INTERFACE_SEARCH_PATH "${_root}")' \
        "include(\"$root/cmake/find/_NrosFindRosMsgPackage.cmake\")" \
        'nros_interface_packages(_pxs workspace)' \
        'message(STATUS "PXS=${_pxs}")' \
        'file(GLOB _stubs RELATIVE "${CMAKE_BINARY_DIR}/nros-find-stubs" "${CMAKE_BINARY_DIR}/nros-find-stubs/Find*.cmake")' \
        'list(SORT _stubs)' \
        'message(STATUS "STUBS=${_stubs}")' \
        '_nros_find_msg_package_root(kept_msgs _k)' \
        'message(STATUS "KEPT=${_k}")' \
        '_nros_find_msg_package_root(v2x_msgs _i)' \
        'message(STATUS "IGN=${_i}")' \
        >"$d/CMakeLists.txt"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$d" -B "$d/b" \
        -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
put "$tmp/external/tier4_autoware_msgs/group/other_dir/package.xml" \
    '<package format="3"><name>grouped_below_msgs</name></package>'
put "$tmp/external/tier4_autoware_msgs/group/other_dir/msg/Ping.msg" 'int32 seq'

r="$tmp/external/tier4_autoware_msgs"
mkdir -p "$r/.git"
i=0
for marker in COLCON_IGNORE AMENT_IGNORE NROS_IGNORE .nros-ignore; do
    name=ign${i}_msgs
    [ "$i" -eq 0 ] && name=v2x_msgs
    put "$r/$name/package.xml" "<package format=\"3\"><name>$name</name></package>"
    put "$r/$name/msg/Ping.msg" 'int32 seq'
    put "$r/$name/$marker" ''
    mkdir -p "$r/$name/.git"
    i=$((i + 1))
done
put "$r/kept_msgs/package.xml" '<package format="3"><name>kept_msgs</name></package>'
put "$r/kept_msgs/msg/Ping.msg" 'int32 seq'
run_root "$r"
check "7. a package under any ignore marker is not one of an entry's packages" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- PXS=grouped_below_msgs;kept_msgs$' <<<"$out"; echo $?)"
check "8. no Find stub is written for an ignored package, and the lookup misses it" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- STUBS=Findgrouped_below_msgs.cmake;Findkept_msgs.cmake$' <<<"$out" \
        && grep -q -- "-- KEPT=$r/kept_msgs\$" <<<"$out" \
        && grep -q -- '-- IGN=NOTFOUND$' <<<"$out"; echo $?)"
put "$r/COLCON_IGNORE" ''
run_root "$r"
check "7. an entry that itself carries a marker is still read" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- PXS=grouped_below_msgs;kept_msgs$' <<<"$out"; echo $?)"

# run_ws <root> <args> -> rc, out: `nros_workspace_interfaces(PATHS <root>
# <args>)`. Each package's CMakeLists prints `BUILT=<name>` when it is added.
run_ws() {
    local d="$tmp/proj"
    rm -rf "$d"
    mkdir -p "$d"
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(workspace_interfaces_probe NONE)' \
        "include(\"$root/cmake/NanoRosGenerateInterfaces.cmake\")" \
        "nros_workspace_interfaces(PATHS \"$1\" $2)" \
        >"$d/CMakeLists.txt"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$d" -B "$d/b" \
        -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
built() { grep -o -- '-- BUILT=[a-z_]*' <<<"$out" | sed 's/-- BUILT=//' | tr '\n' ' '; }
w="$tmp/ws_select"
for name in a_msgs b_msgs c_msgs; do
    dep=""
    [ "$name" = a_msgs ] && dep="<depend>c_msgs</depend>"
    put "$w/$name/package.xml" "<package format=\"3\"><name>$name</name>$dep</package>"
    put "$w/$name/msg/Ping.msg" 'int32 seq'
    put "$w/$name/CMakeLists.txt" "message(STATUS \"BUILT=$name\")"
done
run_ws "$w" "PACKAGES a_msgs c_msgs"
check "9. PACKAGES builds the named packages only, dependencies first" \
    "$([ "$rc" -eq 0 ] && [ "$(built)" = "c_msgs a_msgs " ]; echo $?)"
run_ws "$w" ""
check "9. without PACKAGES every package found is built" \
    "$([ "$rc" -eq 0 ] && [ "$(built)" = "b_msgs c_msgs a_msgs " ]; echo $?)"
run_ws "$w" "PACKAGES"
check "9. PACKAGES with no names builds none" \
    "$([ "$rc" -eq 0 ] && [ "$(built)" = "" ]; echo $?)"

o="$tmp/order"
for at in ws/src/grp under/deep ament/share; do
    put "$o/$at/my_msgs/package.xml" '<package format="3"><name>my_msgs</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>'
    put "$o/$at/my_msgs/msg/Ping.msg" "int32 from_${at%%/*}"
done
mkdir -p "$o/proj"
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(search_order_probe NONE)' \
    "set(NROS_INTERFACE_SEARCH_PATH \"$o/ws/src\")" \
    "include(\"$root/cmake/NanoRosInterfacePackages.cmake\")" \
    'nros_interface_package(my_msgs _d _o)' \
    'message(STATUS "AT=${_o}:${_d}")' \
    'nros_interface_package(late_msgs _l)' \
    'message(STATUS "LATE=${_l}")' \
    "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
    "include(\"$root/zephyr/cmake/nros_generate_interfaces.cmake\")" \
    '_nros_zephyr_resolve_interface(my_msgs msg/Ping.msg _w)' \
    'message(STATUS "WEST=${_w}")' \
    >"$o/proj/CMakeLists.txt"
run_order() {
    rc=0
    out="$(AMENT_PREFIX_PATH="$o/ament" NROS_INTERFACE_SEARCH_PATH="$o/under" \
        cmake -S "$o/proj" -B "$o/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
# The three roads' answers: CMake's, the west generator's, and the index
# `nros configure` generates a cargo image's messages from.
at_is() { # <origin> <dir> <field>
    local shown
    shown="$(cd "$o/ws" && AMENT_PREFIX_PATH="$o/ament" NROS_INTERFACE_SEARCH_PATH="$o/under" \
        "$NROS_BIN" interface show my_msgs/msg/Ping 2>&1)" || true
    out="$out"$'\n'"$shown"
    [ "$rc" -eq 0 ] && grep -qF -- "-- AT=$1:$2" <<<"$out" \
        && grep -qF -- "-- WEST=$2/msg/Ping.msg" <<<"$out" \
        && grep -qF -- "from_$3" <<<"$shown"
    echo $?
}
run_order
check "10. the workspace's copy wins over an underlay's and ament's" \
    "$(at_is workspace "$o/ws/src/grp/my_msgs" ws)"
touch "$o/ws/src/grp/my_msgs/COLCON_IGNORE"
run_order
check "10. ...then the underlay's" "$(at_is workspace "$o/under/deep/my_msgs" under)"
touch "$o/under/deep/my_msgs/AMENT_IGNORE"
run_order
check "10. ...then ament's" "$(at_is ament "$o/ament/share/my_msgs" ament)"
sleep 1
put "$o/ws/src/grp/late_dir/package.xml" '<package format="3"><name>late_msgs</name></package>'
rc=0
out="$(AMENT_PREFIX_PATH="$o/ament" NROS_INTERFACE_SEARCH_PATH="$o/under" cmake --build "$o/b" 2>&1)" || rc=$?
check "10. a package added under a group re-runs the configure" \
    "$([ "$rc" -eq 0 ] && grep -qF -- "-- LATE=$o/ws/src/grp/late_dir" <<<"$out"; echo $?)"

d="$tmp/dup_ws"
for at in a b; do
    put "$d/src/$at/my_msgs/package.xml" '<package format="3"><name>my_msgs</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>'
    put "$d/src/$at/my_msgs/msg/Ping.msg" "int32 from_$at"
done
put "$d/src/ok_msgs/package.xml" '<package format="3"><name>ok_msgs</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$d/src/ok_msgs/msg/Ping.msg" 'int32 ok'
# run_dup <package> <call> -> rc, out
run_dup() {
    rm -rf "$d/proj"
    mkdir -p "$d/proj"
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(dup_probe NONE)' \
        "set(NROS_INTERFACE_SEARCH_PATH \"$d/src\")" \
        "include(\"$root/cmake/find/_NrosFindRosMsgPackage.cmake\")" \
        "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
        "include(\"$root/zephyr/cmake/nros_generate_interfaces.cmake\")" \
        "$1" \
        'message(STATUS "GOT=${_r}")' \
        >"$d/proj/CMakeLists.txt"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$d/proj" -B "$d/proj/b" \
        -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
names_both() {
    [ "$rc" -ne 0 ] && nros_cmake_says "$out" 'is in two places' \
        && nros_cmake_says "$out" "$d/src/a/my_msgs" && nros_cmake_says "$out" "$d/src/b/my_msgs"
    echo $?
}
run_dup '_nros_find_msg_package_root(my_msgs _r)'
check "11. a name in two places is refused where it is used (CMake)" "$(names_both)"
run_dup '_nros_zephyr_resolve_interface(my_msgs msg/Ping.msg _r)'
check "11. ...on the west road" "$(names_both)"
rc=0
out="$(cd "$d" && env -u AMENT_PREFIX_PATH "$NROS_BIN" interface show my_msgs/msg/Ping 2>&1)" || rc=$?
check "11. ...and by the index the cargo road reads" "$(names_both)"
run_dup '_nros_find_msg_package_root(ok_msgs _r)'
check "11. a duplicate nobody uses stops nothing" \
    "$([ "$rc" -eq 0 ] && grep -qF -- "-- GOT=$d/src/ok_msgs" <<<"$out"; echo $?)"

n="$tmp/notfound_ws"
put "$n/src/mid_msgs/package.xml" '<package format="3"><name>mid_msgs</name><version>0.1.0</version><depend>missing_msgs</depend><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$n/src/mid_msgs/msg/Mid.msg" 'missing_msgs/Foo f'
put "$n/node/package.xml" '<package format="3"><name>my_node</name><version>0.1.0</version><depend>mid_msgs</depend></package>'
# The cargo road: generating my_node's bindings needs mid_msgs, whose Mid.msg
# nests a type of missing_msgs.
rc=0
cargo_out="$(env -u AMENT_PREFIX_PATH NROS_INTERFACE_SEARCH_PATH="$n/src" \
    "$NROS_BIN" interface generate c --manifest "$n/node/package.xml" --output "$n/out" 2>&1)" || rc=$?
block="$(sed -n '/error\[NROS-0044\]/,/explain: nros code show NROS-0044/p' <<<"$cargo_out")"
check "12. not found is NROS-0044 on the cargo road, naming the wanting package" \
    "$([ "$rc" -ne 0 ] && grep -qF 'interface package `missing_msgs` cannot be read' <<<"$block" \
        && grep -qF "wanted by: mid_msgs ($n/src/mid_msgs/package.xml)" <<<"$block" \
        && grep -qF "1. $n/src  (NROS_INTERFACE_SEARCH_PATH)" <<<"$block"; echo $?)"
# says_block <out>: every line of the cargo road's block, however CMake wrapped it.
says_block() {
    local line
    [ "$rc" -ne 0 ] && [ -n "$block" ] || { echo 1; return; }
    while IFS= read -r line; do
        nros_cmake_says "$1" "$line" || { echo 1; return; }
    done <<<"$block"
    echo 0
}
# run_nf <generator file> -> rc, out: mid_msgs's own CMakeLists asks for the
# missing package's file, so mid_msgs is the package that wanted it.
run_nf() {
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(mid_msgs NONE)' \
        "set(NROS_INTERFACE_SEARCH_PATH \"$n/src\")" \
        "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
        "include(\"$1\")" \
        'nros_generate_interfaces(missing_msgs "msg/Foo.msg")' \
        >"$n/src/mid_msgs/CMakeLists.txt"
    rm -rf "$n/b"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$n/src/mid_msgs" \
        -B "$n/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
run_nf "$root/cmake/NanoRosGenerateInterfaces.cmake"
check "12. ...and the CMake road prints the same text" "$(says_block "$out")"
run_nf "$root/zephyr/cmake/nros_generate_interfaces.cmake"
check "12. ...and the west road" "$(says_block "$out")"
rm -f "$n/src/mid_msgs/CMakeLists.txt"

e="$tmp/empty_ws"
put "$e/src/empty_msgs/package.xml" '<package format="3"><name>empty_msgs</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$e/src/user_msgs/package.xml" '<package format="3"><name>user_msgs</name><version>0.1.0</version><depend>empty_msgs</depend><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$e/src/user_msgs/msg/User.msg" 'empty_msgs/Foo f'
put "$e/node/package.xml" '<package format="3"><name>my_node</name><version>0.1.0</version><depend>user_msgs</depend></package>'
rc=0
cargo_out="$(env -u AMENT_PREFIX_PATH NROS_INTERFACE_SEARCH_PATH="$e/src" \
    "$NROS_BIN" interface generate c --manifest "$e/node/package.xml" --output "$e/out" 2>&1)" || rc=$?
block="$(sed -n '/error\[NROS-0044\]/,/explain: nros code show NROS-0044/p' <<<"$cargo_out")"
check "13. no interfaces is NROS-0044 with that reason on the cargo road" \
    "$([ "$rc" -ne 0 ] && grep -qF "cannot be read: it is at $e/src/empty_msgs, and declares no interfaces" <<<"$block" \
        && ! grep -qF 'not on the search list' <<<"$block"; echo $?)"
# my_node's CMakeLists asks for every interface of empty_msgs, so my_node is
# the package that wanted it there; every other line is the cargo road's.
run_empty() {
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(my_node NONE)' \
        "set(NROS_INTERFACE_SEARCH_PATH \"$e/src\")" \
        "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
        "include(\"$1\")" \
        'nros_generate_interfaces(empty_msgs)' \
        >"$e/node/CMakeLists.txt"
    rm -rf "$e/b"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$e/node" \
        -B "$e/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
}
says_empty() {
    local got
    got="$(block="$(grep -v 'wanted by:' <<<"$block")" says_block "$1")"
    [ "$got" = 0 ] && nros_cmake_says "$1" "wanted by: my_node ($e/node/package.xml)"
    echo $?
}
run_empty "$root/cmake/NanoRosGenerateInterfaces.cmake"
check "13. ...and the CMake road prints the same text" "$(says_empty "$out")"
run_empty "$root/zephyr/cmake/nros_generate_interfaces.cmake"
check "13. ...and the west road" "$(says_empty "$out")"

# bad_file_case <n> <label> <pkg> <file rel> <content> <expect>: the cargo
# road's NROS-0044 for a file of <pkg>, then the CMake and west roads print
# every line of it, generating <pkg> from a node's CMakeLists.
bad_file_case() {
    local num="$1" label="$2" pkg="$3" rel="$4" body="$5" expect="$6" roads="${7:-all}" w="$tmp/bad_$1"
    put "$w/src/$pkg/package.xml" "<package format=\"3\"><name>$pkg</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>"
    put "$w/src/$pkg/$rel" "$body"
    put "$w/node/package.xml" "<package format=\"3\"><name>my_node</name><version>0.1.0</version><depend>$pkg</depend></package>"
    rc=0
    cargo_out="$(env -u AMENT_PREFIX_PATH NROS_INTERFACE_SEARCH_PATH="$w/src" \
        "$NROS_BIN" interface generate c --manifest "$w/node/package.xml" --output "$w/out" 2>&1)" || rc=$?
    block="$(sed -n '/error\[NROS-0044\]/,/explain: nros code show NROS-0044/p' <<<"$cargo_out")"
    check "$num. $label is NROS-0044 on the cargo road" \
        "$([ "$rc" -ne 0 ] && grep -qF "$expect" <<<"$block"; echo $?)"
    [ "$roads" = all ] || return 0
    local gen
    for gen in "$root/cmake/NanoRosGenerateInterfaces.cmake" "$root/zephyr/cmake/nros_generate_interfaces.cmake"; do
        printf '%s\n' \
            'cmake_minimum_required(VERSION 3.22)' \
            'project(my_node NONE)' \
            "set(NROS_INTERFACE_SEARCH_PATH \"$w/src\")" \
            "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
            "include(\"$gen\")" \
            "nros_generate_interfaces($pkg)" \
            >"$w/node/CMakeLists.txt"
        rm -rf "$w/b"
        rc=0
        out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$w/node" \
            -B "$w/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
        case "$gen" in
            */zephyr/*) check "$num. ...and the west road prints the same text" "$(says_block "$out")" ;;
            *) check "$num. ...and the CMake road prints the same text" "$(says_block "$out")" ;;
        esac
    done
}
bad_file_case 14 "a file that does not parse" bad_msgs msg/Bad.msg \
    $'int32 x\nint32[q] y' "bad_msgs/msg/Bad.msg:2 does not parse"
bad_file_case 15 "a construct with no .msg spelling" grid_msgs msg/Grid.idl \
    'module grid_msgs { module msg { struct Grid { long double x; }; }; };' \
    "uses a construct nano-ros does not generate code for"

c="$tmp/cycle"
for p in cyc_a_msgs:cyc_b_msgs cyc_b_msgs:cyc_a_msgs; do
    put "$c/src/${p%%:*}/package.xml" "<package format=\"3\"><name>${p%%:*}</name><version>0.1.0</version><depend>${p#*:}</depend><member_of_group>rosidl_interface_packages</member_of_group></package>"
done
put "$c/src/cyc_a_msgs/msg/A.msg" 'cyc_b_msgs/B[] bs'
put "$c/src/cyc_b_msgs/msg/B.msg" 'cyc_a_msgs/A[] as'
put "$c/node/package.xml" '<package format="3"><name>my_node</name><version>0.1.0</version><depend>cyc_a_msgs</depend></package>'
rc=0
cargo_out="$(env -u AMENT_PREFIX_PATH NROS_INTERFACE_SEARCH_PATH="$c/src" \
    "$NROS_BIN" interface generate c --manifest "$c/node/package.xml" --output "$c/out" 2>&1)" || rc=$?
block="$(sed -n '/error\[NROS-0044\]/,/explain: nros code show NROS-0044/p' <<<"$cargo_out")"
check "16. a cycle is NROS-0044 naming each field on it, on the cargo road" \
    "$([ "$rc" -ne 0 ] && grep -qF 'interface package `cyc_a_msgs` cannot be read: it is on a dependency cycle:' <<<"$block" \
        && grep -qF 'cyc_a_msgs/msg/A.bs: cyc_b_msgs/B' <<<"$block" \
        && grep -qF 'cyc_b_msgs/msg/B.as: cyc_a_msgs/A' <<<"$block" \
        && grep -qF "wanted by: cyc_b_msgs ($c/src/cyc_b_msgs/package.xml)" <<<"$block"; echo $?)"
for gen in "$root/cmake/NanoRosGenerateInterfaces.cmake" "$root/zephyr/cmake/nros_generate_interfaces.cmake"; do
    printf '%s\n' \
        'cmake_minimum_required(VERSION 3.22)' \
        'project(my_node NONE)' \
        "set(NROS_INTERFACE_SEARCH_PATH \"$c/src\")" \
        "set(_NROS_ZEPHYR_CODEGEN_TOOL \"$NROS_BIN\")" \
        "include(\"$gen\")" \
        'nros_generate_interfaces(cyc_a_msgs)' \
        >"$c/node/CMakeLists.txt"
    rm -rf "$c/b"
    rc=0
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$c/node" \
        -B "$c/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
    case "$gen" in
        */zephyr/*) check "16. ...and the west road prints the same text" "$(says_block "$out")" ;;
        *) check "16. ...and the CMake road prints the same text" "$(says_block "$out")" ;;
    esac
done

# 17. GitHub #7115 -- the package an interface file belongs to is the folder
# holding its package.xml, never the parent of its kind folder (the Cyclone
# typesupport took that, which is the group folder for a grouped package).
# run_pkgdir <pkg name> <file>... -> rc, out (ONE=<dir per file> ROOT=<dir>)
run_pkgdir() {
    local d="$tmp/proj" name="$1"
    shift
    rm -rf "$d"
    mkdir -p "$d"
    {
        printf '%s\n' \
            'cmake_minimum_required(VERSION 3.22)' \
            'project(interface_pkgdir_probe NONE)' \
            "include(\"$root/cmake/NanoRosInterfaceFiles.cmake\")" \
            "set(_files \"$(IFS=';'; echo "$*")\")" \
            'foreach(_x IN LISTS _files)' \
            '  _nros_interface_package_dir("${_x}" _one)' \
            '  message(STATUS "ONE=${_one}")' \
            'endforeach()'
        printf '_nros_interface_files_package_dir("%s" _root ${_files})\n' "$name"
        printf '%s\n' 'message(STATUS "ROOT=${_root}")'
    } >"$d/CMakeLists.txt"
    rc=0
    out="$(cmake -S "$d" -B "$d/b" 2>&1)" || rc=$?
}

g="$tmp/pkgdir/autoware_like_msgs"
put "$g/package.xml" '<package format="3"><name>autoware_like_msgs</name></package>'
put "$g/common/msg/ResponseStatus.msg" 'bool success'
put "$g/routing/srv/SetRoute.srv" '---'
run_pkgdir autoware_like_msgs "$g/common/msg/ResponseStatus.msg" "$g/routing/srv/SetRoute.srv"
check "17. a grouped package's files belong to the package, not the group folder" \
    "$([ "$rc" -eq 0 ] && [ "$(grep -c -- "-- ONE=$g\$" <<<"$out")" -eq 2 ] \
        && grep -q -- "-- ROOT=$g\$" <<<"$out"; echo $?)"

s="$tmp/pkgdir/prefix/share/flat_like_msgs"
put "$s/package.xml" '<package format="3"><name>flat_like_msgs</name></package>'
put "$s/msg/Point.msg" 'float64 x'
run_pkgdir flat_like_msgs "$s/msg/Point.msg"
check "17. ...an installed share dir's file belongs to it" \
    "$([ "$rc" -eq 0 ] && grep -q -- "-- ROOT=$s\$" <<<"$out"; echo $?)"

# A consumer's patched copy of one message comes first in an explicit list;
# its nearest package.xml is the consumer's, so the root is the one that
# declares the target's name.
o="$tmp/pkgdir/consumer"
put "$o/package.xml" '<package format="3"><name>consumer</name></package>'
put "$o/patches/msg/ResponseStatus.msg" 'bool success'
run_pkgdir autoware_like_msgs "$o/patches/msg/ResponseStatus.msg" "$g/routing/srv/SetRoute.srv"
check "17. ...the root is the package that declares the target's name" \
    "$([ "$rc" -eq 0 ] && grep -q -- "-- ROOT=$g\$" <<<"$out"; echo $?)"

n="$tmp/pkgdir/loose/msg/Loose.msg"
put "$n" 'uint8 a'
run_pkgdir loose_msgs "$n"
check "17. ...and a file with no package above it has none" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- ROOT=$' <<<"$out"; echo $?)"

# The recording configure caches its answer: keep it in this run's scratch.
export NROS_CACHE_DIR="$tmp/nros-cache"

p="$tmp/declared_msgs"
put "$p/package.xml" '<package format="3"><name>declared_msgs</name><version>0.1.0</version><buildtool_depend>ament_cmake</buildtool_depend><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$p/system/msg/Foo.msg" 'uint8 state'
put "$p/operation/srv/Bar.srv" '---'
put "$p/unused/msg/Nope.msg" 'uint8 b'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(declared_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
rosidl_generate_interfaces(${PROJECT_NAME} "system/msg/Foo.msg" "operation/srv/Bar.srv")
ament_package()'
run "$p"
check "18. a source package's list is what it declares; an unlisted file is not read" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=system/msg/Foo.msg;operation/srv/Bar.srv$' <<<"$out" \
        && ! grep -q 'were found by a walk' <<<"$out"; echo $?)"

s="$tmp/installed/share/res_msgs"
put "$s/package.xml" '<package format="3"><name>res_msgs</name></package>'
put "$s/msg/Listed.msg" 'uint8 a'
put "$s/msg/Listed.idl" '// generated from rosidl_adapter/resource/msg.idl.em'
put "$s/msg/Unlisted.msg" 'uint8 b'
put "$tmp/installed/share/ament_index/resource_index/rosidl_interfaces/res_msgs" $'msg/Listed.idl\nmsg/Listed.msg'
run "$s"
check "19. an installed package's list is its resource, less the adapter's .idl" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=msg/Listed.msg$' <<<"$out"; echo $?)"

p="$tmp/walked_msgs"
put "$p/package.xml" '<package format="3"><name>walked_msgs</name></package>'
put "$p/msg/Native.msg" 'uint8 a'
put "$p/msg/OnlyIdl.idl" 'module walked_msgs { module msg { struct OnlyIdl { uint8 a; }; }; };'
run "$p"
check "20. an undeclared package is walked, its .idl listed, and the configure says so" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- FILES=msg/Native.msg;msg/OnlyIdl.idl$' <<<"$out" \
        && grep -q 'were found by a walk' <<<"$out"; echo $?)"

# 21. An .idl-only package generates. The CMake road's C configure runs the
# codegen and predicts its outputs from the list; C++ and C through the
# `interface generate` front doors, which run the generator bodies the CMake
# args-file path runs. (Case 15 already shows the west road hands an .idl to
# the same codegen.)
w="$tmp/idl_only"
put "$w/src/idl_msgs/package.xml" '<package format="3"><name>idl_msgs</name><version>0.1.0</version><member_of_group>rosidl_interface_packages</member_of_group></package>'
put "$w/src/idl_msgs/msg/Reading.idl" 'module idl_msgs { module msg { struct Reading { int32 value; string label; }; }; };'
put "$w/src/idl_msgs/srv/Calibrate.idl" 'module idl_msgs { module srv { struct Calibrate_Request { double offset; }; struct Calibrate_Response { boolean ok; }; }; };'
put "$w/node/package.xml" '<package format="3"><name>my_node</name><version>0.1.0</version><depend>idl_msgs</depend></package>'
printf '%s\n' \
    'cmake_minimum_required(VERSION 3.22)' \
    'project(my_node C)' \
    "set(NROS_INTERFACE_SEARCH_PATH \"$w/src\")" \
    "include(\"$root/cmake/NanoRosGenerateInterfaces.cmake\")" \
    'nros_generate_interfaces(idl_msgs LANGUAGE C)' \
    >"$w/node/CMakeLists.txt"
rc=0
out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$w/node" \
    -B "$w/b" -D_NANO_ROS_CODEGEN_TOOL="$NROS_BIN" 2>&1)" || rc=$?
check "21. an .idl-only package configures and generates C on the CMake road" \
    "$([ "$rc" -eq 0 ] \
        && [ -n "$(find "$w/b" -path '*/msg/reading.h' -print -quit)" ] \
        && [ -n "$(find "$w/b" -path '*/srv/calibrate.h' -print -quit)" ]; echo $?)"
for lang in c cpp; do
    rc=0
    out="$(env -u AMENT_PREFIX_PATH NROS_INTERFACE_SEARCH_PATH="$w/src" \
        "$NROS_BIN" interface generate "$lang" --manifest "$w/node/package.xml" \
        --output "$w/out-$lang" 2>&1)" || rc=$?
    if [ "$lang" = c ]; then ext=h; else ext=hpp; fi
    check "21. ...and $lang through the generate front door" \
        "$([ "$rc" -eq 0 ] \
            && [ -n "$(find "$w/out-$lang" -path '*/msg/*reading*.'"$ext" -print -quit)" ] \
            && [ -n "$(find "$w/out-$lang" -path '*/srv/*calibrate*.'"$ext" -print -quit)" ]; echo $?)"
done

[ "$fail" -eq 0 ] || exit 1
echo "cmake-interface-files: OK"
