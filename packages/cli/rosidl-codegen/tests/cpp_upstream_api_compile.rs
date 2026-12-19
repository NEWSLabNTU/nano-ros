//! GitHub #7081 / #7082 — generated C++ messages take the rosidl C++ API that
//! upstream call sites use, and compile under g++ AND clang++, with and without
//! the porting surface (`NROS_CPP_STD`).
//!
//! The probe is written in upstream spellings, taken from the Autoware call
//! sites the L4 build met:
//!
//! * `marker.type = Marker::ARROW;` — a field named `type` (#7082);
//! * `points.emplace_back(p)`, `points.reserve(n)`,
//!   `decltype(points)::value_type` — sequences;
//! * `msg.scale_array.size()`, `.fill()`, `.data()`, `std::array` assignment —
//!   fixed-size arrays;
//! * `geometry_msgs::build<geometry_msgs::msg::Point>().x(..).y(..).z(..)`;
//! * `#include <geometry_msgs/msg/detail/point__struct.hpp>`;
//! * `rclcpp::Duration d = msg.lifetime;` and `msg.lifetime = d;`.
//!
//! The headers are generated here from `.msg` text, laid out as the emitters
//! lay them out (`<pkg>/msg/<canonical>.hpp`, the `<pkg>.hpp` umbrella a
//! dependent header includes, and the ROS-style aliases named by
//! `generator::naming`), so no ament install is needed.
//!
//! The run itself (not only the compile) checks the bounded behaviour: past its
//! capacity `push_back` answers `false` and `reserve` answers `false`, the
//! sequence unchanged.
//!
//! Both compilers are a precondition, never a skip: a missing one fails the
//! test (GL-0026). The runner image carries both.

use rosidl_codegen::{CapacityResolver, generate_cpp_message_package, generator::naming};
use rosidl_parser::parse_message;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf()
}

/// Generate one message into `inc/<pkg>/msg/`, with its ROS-style alias and
/// `detail/` headers, and return its canonical header name.
fn emit(inc: &Path, pkg: &str, name: &str, msg_text: &str) -> String {
    let resolver = CapacityResolver::empty();
    let msg = parse_message(msg_text).unwrap();
    let out = generate_cpp_message_package(pkg, name, &msg, "h", &resolver).unwrap();
    let dir = inc.join(pkg).join("msg");
    fs::create_dir_all(dir.join("detail")).unwrap();
    fs::write(dir.join(&out.header_name), &out.header).unwrap();
    fs::write(
        dir.join(naming::ros_alias_header(name)),
        format!("#pragma once\n#include \"{}\"\n", out.header_name),
    )
    .unwrap();
    for detail in naming::ros_detail_alias_headers(name) {
        fs::write(
            dir.join(detail),
            format!("#pragma once\n#include \"../{}\"\n", out.header_name),
        )
        .unwrap();
    }
    // The `<pkg>.hpp` umbrella a dependent header includes.
    let umbrella = inc.join(pkg).join(format!("{pkg}.hpp"));
    let mut body = fs::read_to_string(&umbrella).unwrap_or_else(|_| "#pragma once\n".into());
    body.push_str(&format!("#include \"msg/{}\"\n", out.header_name));
    fs::write(umbrella, body).unwrap();
    out.header_name
}

const PROBE: &str = r#"
#include <cstdint>
#include <cstdio>

#include <builtin_interfaces/msg/duration.hpp>
#include <geometry_msgs/msg/detail/point__struct.hpp>
#include <geometry_msgs/msg/detail/point__builder.hpp>
#include <visualization_msgs/msg/marker.hpp>
#include <rclcpp/duration.hpp>

extern "C" void nros_app_register_backends(void) {}

// nros-c's decomposition, which `rclcpp::Duration::to_msg` calls, stands in
// here so the probe links without the nros-c archive. This test checks the
// conversion's wiring; nros-c's own tests own the decomposition.
extern "C" struct rcl_duration_t rclc_duration_from_nanoseconds(int64_t ns) {
    struct rcl_duration_t d;
    d.sec = static_cast<int32_t>(ns / 1000000000LL);
    d.nanosec = static_cast<uint32_t>(ns % 1000000000LL);
    return d;
}

using visualization_msgs::msg::Marker;
using geometry_msgs::msg::Point;

static int fail(const char* what) {
    std::printf("FAIL: %s\n", what);
    return 1;
}

int main() {
    Marker marker;
    // GitHub #7082: `type` is spelled as written.
    marker.type = Marker::ARROW;
    if (marker.type != 0) return fail("marker.type");

    // Builders.
    Point p = geometry_msgs::build<Point>().x(1.0).y(2.0).z(3.0);
    if (p.x != 1.0 || p.y != 2.0 || p.z != 3.0) return fail("build<Point>()");

    // Sequences: value_type, reserve, emplace_back, push_back.
    using Elem = decltype(marker.points)::value_type;
    Elem q = p;
    if (!marker.points.reserve(4)) return fail("reserve within capacity");
    marker.points.emplace_back(q);
    Point& r = marker.points.emplace_back();
    r.x = 5.0;
    if (marker.points.size() != 2 || marker.points.back().x != 5.0) return fail("emplace_back");
    // Bounded, stated: past the capacity reserve and push_back refuse.
    if (marker.points.reserve(marker.points.max_size() + 1)) return fail("reserve past capacity");
    while (marker.points.size() < marker.points.max_size()) marker.points.push_back(p);
    if (marker.points.push_back(p)) return fail("push_back past capacity");
    if (marker.points.size() != marker.points.max_size()) return fail("size after refusal");

    // Fixed-size arrays: std::array's members, on both surfaces.
    marker.scale_array.fill(0.5);
    if (marker.scale_array.size() != 3) return fail("array size()");
    double sum = 0;
    for (double v : marker.scale_array) sum += v;
    if (sum != 1.5) return fail("array iteration");
    marker.scale_array.data()[0] = 2.0;
    if (marker.scale_array[0] != 2.0 || marker.scale_array.at(0) != 2.0) return fail("array data()");
    Marker::_scale_array_type copy = marker.scale_array;
    if (copy[0] != 2.0) return fail("array copy");

    // Duration <-> rclcpp::Duration.
    builtin_interfaces::msg::Duration lifetime;
    lifetime.sec = 1;
    lifetime.nanosec = 500000000u;
    marker.lifetime = lifetime;
    rclcpp::Duration d = marker.lifetime;
    if (d.nanoseconds() != 1500000000LL) return fail("Duration from msg");
    marker.lifetime = rclcpp::Duration::from_seconds(2.25);
    if (marker.lifetime.sec != 2 || marker.lifetime.nanosec != 250000000u) {
        return fail("Duration to msg");
    }

    // Field-wise equality still reaches the array and the sequence.
    Marker other = marker;
    if (!(other == marker)) return fail("operator==");
    other.scale_array[2] = 9.0;
    if (other == marker) return fail("operator!= on an array element");

    std::printf("OK\n");
    return 0;
}
"#;

#[test]
fn upstream_message_spellings_compile_and_run_under_gcc_and_clang() {
    let root = repo_root();
    let tmp = tempfile::tempdir().unwrap();
    let inc = tmp.path().join("include");

    emit(
        &inc,
        "builtin_interfaces",
        "Duration",
        "int32 sec\nuint32 nanosec\n",
    );
    emit(
        &inc,
        "geometry_msgs",
        "Point",
        "float64 x\nfloat64 y\nfloat64 z\n",
    );
    emit(
        &inc,
        "visualization_msgs",
        "Marker",
        "int32 ARROW=0\n\
         int32 type\n\
         geometry_msgs/Point[] points\n\
         float64[3] scale_array\n\
         builtin_interfaces/Duration lifetime\n",
    );
    let probe = tmp.path().join("probe.cpp");
    fs::write(&probe, PROBE).unwrap();

    let mut ran = 0;
    for cxx in ["g++", "clang++"] {
        for std_arm in [Some("-DNROS_CPP_STD=1"), None] {
            let exe = tmp
                .path()
                .join(format!("probe-{cxx}-{}", std_arm.is_some()));
            let mut cmd = Command::new(cxx);
            cmd.args([
                "-std=c++14",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fno-exceptions",
                "-fno-rtti",
                // No build here: the committed buildless config snapshot, as
                // every header-only check does (issue 1569).
                "-DNROS_CONFIG_BUILDLESS",
            ]);
            if let Some(arm) = std_arm {
                cmd.arg(arm);
            }
            for pkg in ["builtin_interfaces", "geometry_msgs", "visualization_msgs"] {
                cmd.arg("-I").arg(inc.join(pkg));
            }
            cmd.arg("-I")
                .arg(&inc)
                .arg("-I")
                .arg(root.join("packages/api/nros-cpp/include"))
                .arg("-I")
                .arg(root.join("packages/api/nros-c/include"))
                .arg("-I")
                .arg(root.join("packages/platform/nros-platform-api/include"))
                .arg(&probe)
                .arg("-o")
                .arg(&exe);
            let out = cmd
                .output()
                .unwrap_or_else(|e| panic!("{cxx} is a precondition of this test: {e}"));
            assert!(
                out.status.success(),
                "{cxx} {std_arm:?}: the upstream spellings failed to compile:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let run = Command::new(&exe).output().unwrap();
            assert!(
                run.status.success(),
                "{cxx} {std_arm:?}: the probe failed:\n{}{}",
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            );
            ran += 1;
        }
    }
    assert_eq!(ran, 4, "two compilers x two surfaces");
}
