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
#   5. one name defined twice stops the configure, naming both files.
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

[ "$fail" -eq 0 ] || exit 1
echo "cmake-interface-files: OK"
