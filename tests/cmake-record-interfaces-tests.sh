#!/bin/bash
# tests/cmake-record-interfaces-tests.sh -- RFC-0152 D1 (#6332)
#
# The recording configure (cmake/recording/NanoRosRecordInterfaces.cmake):
# CMake runs a source package's own CMakeLists.txt, and the record holds what
# its `rosidl_generate_interfaces(...)` call declares. Nothing parses the
# CMakeLists.txt as text. Cases:
#   1. a grouped literal list: exactly the listed files, by the relative path
#      rosidl names them, and an interface file the call does NOT list is not
#      recorded (colcon would not generate it either);
#   2. a list built with variables and foreach: resolved as CMake resolves it;
#   3. an `<absolute base>:<relative>` tuple is the file `<base>/<relative>`,
#      named by its relative half (as rosidl resolves it);
#   4. a REQUIRED dependency that is not installed does not stop the record
#      (ruling Q1, option (c));
#   5. DEPENDENCIES are recorded, and LIBRARY_NAME's value is not a file;
#   6. an error AFTER the call leaves a complete record (it ends with END);
#   7. nano-ros's own verb with no files (the shape of
#      examples/linux/c/custom-msg): UNDECLARED, and nano_ros is never loaded,
#      so its codegen cannot start a second recording of the same package;
#   8. nros_generate_interfaces with files records them like rosidl's call.
# One configure per case, enabling no language, so it needs no compiler.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
shim="$root/cmake/recording/NanoRosRecordInterfaces.cmake"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail=0

put() { mkdir -p "$(dirname "$1")"; printf '%s\n' "${2:-}" >"$1"; }

# A package.xml, so a real ament_cmake (when ROS is installed) is satisfied.
pkg_xml() {
    put "$1/package.xml" "<?xml version=\"1.0\"?>
<package format=\"3\"><name>$2</name><version>0.0.0</version><description>t</description>
<maintainer email=\"t@example.com\">t</maintainer><license>Apache-2.0</license>
<buildtool_depend>ament_cmake</buildtool_depend>
<member_of_group>rosidl_interface_packages</member_of_group>
<export><build_type>ament_cmake</build_type></export></package>"
}

# record <pkg dir> -> rc, out, rec (the record's text)
record() {
    rm -rf "$tmp/b" "$tmp/rec.txt"
    rc=0
    out="$(cmake -S "$1" -B "$tmp/b" -DCMAKE_PROJECT_INCLUDE_BEFORE="$shim" \
        -DNROS_RECORD_OUT="$tmp/rec.txt" 2>&1)" || rc=$?
    rec="$(cat "$tmp/rec.txt" 2>/dev/null || true)"
}
# Whole-line match, in bash: no grep whose error would read as a non-match.
has() { [[ $'\n'"$rec"$'\n' == *$'\n'"$1"$'\n'* ]]; }
lacks() { [[ $rec != *"$1"* ]]; }
check() { # <what> <0 = holds>
    if [ "$2" = 0 ]; then echo "  ok   $1"; else
        echo "  FAIL $1"; echo "$rec" | sed 's/^/       rec: /'
        echo "$out" | tail -15 | sed 's/^/       /'; fail=1; fi
}

p="$tmp/grouped_msgs"
pkg_xml "$p" grouped_msgs
put "$p/system/msg/Foo.msg" 'uint8 a'
put "$p/operation/srv/Bar.srv" '---'
put "$p/unused/msg/Nope.msg" 'uint8 b'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(grouped_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
rosidl_generate_interfaces(${PROJECT_NAME} "system/msg/Foo.msg" "operation/srv/Bar.srv")
ament_package()'
record "$p"
check "1. exactly the listed files, by rosidl's relative path; an unlisted one is not recorded" \
    "$(has "FILE $p/system/msg/Foo.msg|system/msg/Foo.msg" \
        && has "FILE $p/operation/srv/Bar.srv|operation/srv/Bar.srv" \
        && lacks Nope && has END; echo $?)"

p="$tmp/built_msgs"
pkg_xml "$p" built_msgs
for n in A B C; do put "$p/msg/$n.msg" 'uint8 x'; done
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(built_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
set(_names A B C)
set(_files "")
foreach(_n IN LISTS _names)
  list(APPEND _files "msg/${_n}.msg")
endforeach()
rosidl_generate_interfaces(${PROJECT_NAME} ${_files})
ament_package()'
record "$p"
check "2. a list built with variables and foreach resolves as CMake resolves it" \
    "$(has "FILE $p/msg/A.msg|msg/A.msg" && has "FILE $p/msg/B.msg|msg/B.msg" \
        && has "FILE $p/msg/C.msg|msg/C.msg" && has END; echo $?)"

p="$tmp/tuple_msgs"
pkg_xml "$p" tuple_msgs
put "$p/gen/msg/Odd.msg" 'uint8 x'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(tuple_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
rosidl_generate_interfaces(${PROJECT_NAME} "${CMAKE_CURRENT_SOURCE_DIR}/gen:msg/Odd.msg")
ament_package()'
record "$p"
check "3. an <absolute base>:<relative> tuple is the file <base>/<relative>, by its relative half" \
    "$(has "FILE $p/gen/msg/Odd.msg|msg/Odd.msg" && has END; echo $?)"

p="$tmp/dep_msgs"
pkg_xml "$p" dep_msgs
put "$p/msg/D.msg" 'uint8 x'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(dep_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
find_package(nros_record_test_no_such_package REQUIRED)
rosidl_generate_interfaces(${PROJECT_NAME} msg/D.msg
  DEPENDENCIES nros_record_test_no_such_package LIBRARY_NAME not_a_file ADD_LINTER_TESTS)
ament_package()'
record "$p"
check "4. a REQUIRED dependency that is not installed does not stop the record" \
    "$(has "FILE $p/msg/D.msg|msg/D.msg" && has END; echo $?)"
check "5. DEPENDENCIES are recorded; LIBRARY_NAME's value is not a file" \
    "$(has "DEPENDENCY nros_record_test_no_such_package" \
        && lacks not_a_file; echo $?)"

p="$tmp/late_error_msgs"
pkg_xml "$p" late_error_msgs
put "$p/msg/E.msg" 'uint8 x'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(late_error_msgs NONE)
find_package(ament_cmake REQUIRED)
find_package(rosidl_default_generators REQUIRED)
rosidl_generate_interfaces(${PROJECT_NAME} msg/E.msg)
message(FATAL_ERROR "something after the call")'
record "$p"
check "6. an error after the call leaves a complete record" \
    "$(test "$rc" -ne 0 && has "FILE $p/msg/E.msg|msg/E.msg" && has END; echo $?)"

p="$tmp/nano_ros_msgs"
pkg_xml "$p" nano_ros_msgs
put "$p/msg/F.msg" 'uint8 x'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(nano_ros_msgs NONE)
find_package(nano_ros REQUIRED)
nano_ros_generate_interfaces(${PROJECT_NAME} LANGUAGE C)
nano_ros_add_executable(test_messages src/main.c)'
record "$p"
check "7. nano_ros_generate_interfaces with no files records UNDECLARED" \
    "$(has UNDECLARED && lacks FILE && has END; echo $?)"

p="$tmp/nros_listed_msgs"
pkg_xml "$p" nros_listed_msgs
put "$p/msg/G.msg" 'uint8 x'
put "$p/srv/H.srv" '---'
put "$p/CMakeLists.txt" 'cmake_minimum_required(VERSION 3.8)
project(nros_listed_msgs NONE)
find_package(NanoRos REQUIRED)
nros_generate_interfaces(${PROJECT_NAME} "msg/G.msg" "srv/H.srv"
  LANGUAGE C DEPENDENCIES std_msgs SKIP_INSTALL)'
record "$p"
check "8. nros_generate_interfaces records its listed files and DEPENDENCIES" \
    "$(has "FILE $p/msg/G.msg|msg/G.msg" && has "FILE $p/srv/H.srv|srv/H.srv" \
        && has "DEPENDENCY std_msgs" && lacks UNDECLARED && lacks SKIP_INSTALL \
        && has END; echo $?)"

if [ "$fail" -ne 0 ]; then echo "cmake-record-interfaces: FAIL"; exit 1; fi
echo "cmake-record-interfaces: OK"
