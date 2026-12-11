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
#      packages (`_nros_search_root_package_xmls`), while an entry that itself
#      carries a marker is still read;
#   8. the find-stub layer skips it too: no `Find<pkg>.cmake` is written for
#      it, and the package-root lookup does not resolve it;
#   9. `nros_workspace_interfaces(PACKAGES ...)` builds the named packages
#      only, in dependency order; without PACKAGES it builds every one found,
#      and PACKAGES with no names builds none.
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
        '_nros_search_root_package_xmls("${_root}" _pxs)' \
        'message(STATUS "PXS=${_pxs}")' \
        'set(NROS_INTERFACE_SEARCH_PATH "${_root}")' \
        "include(\"$root/cmake/find/_NrosFindRosMsgPackage.cmake\")" \
        'file(GLOB _stubs RELATIVE "${CMAKE_BINARY_DIR}/nros-find-stubs" "${CMAKE_BINARY_DIR}/nros-find-stubs/Find*.cmake")' \
        'list(SORT _stubs)' \
        'message(STATUS "STUBS=${_stubs}")' \
        '_nros_find_msg_package_root(kept_msgs _k)' \
        'message(STATUS "KEPT=${_k}")' \
        '_nros_find_msg_package_root(v2x_msgs _i)' \
        'message(STATUS "IGN=${_i}")' \
        >"$d/CMakeLists.txt"
    rc=0
    # The Find module resolves the codegen tool on include. These cases run no
    # codegen, so a stub stands in: a fresh checkout has no `nros` built yet.
    out="$(env -u AMENT_PREFIX_PATH -u NROS_INTERFACE_SEARCH_PATH cmake -S "$d" -B "$d/b" \
        -D_NANO_ROS_CODEGEN_TOOL="$codegen_stub" 2>&1)" || rc=$?
}
codegen_stub="$tmp/nros-codegen-stub"
printf '#!/bin/sh\nexit 0\n' >"$codegen_stub"
chmod +x "$codegen_stub"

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
    "$([ "$rc" -eq 0 ] && grep -q -- '-- PXS=kept_msgs/package.xml$' <<<"$out"; echo $?)"
check "8. no Find stub is written for an ignored package, and the lookup misses it" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- STUBS=Findkept_msgs.cmake$' <<<"$out" \
        && grep -q -- "-- KEPT=$r/kept_msgs\$" <<<"$out" \
        && grep -q -- '-- IGN=NOTFOUND$' <<<"$out"; echo $?)"
put "$r/COLCON_IGNORE" ''
run_root "$r"
check "7. an entry that itself carries a marker is still read" \
    "$([ "$rc" -eq 0 ] && grep -q -- '-- PXS=kept_msgs/package.xml$' <<<"$out"; echo $?)"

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
        -D_NANO_ROS_CODEGEN_TOOL="$codegen_stub" 2>&1)" || rc=$?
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

[ "$fail" -eq 0 ] || exit 1
echo "cmake-interface-files: OK"
