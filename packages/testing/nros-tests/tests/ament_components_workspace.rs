//! Components registered the upstream ways build into an image beside a typed
//! nano-ros component (GitHub #7189, #7195).
//!
//! `examples/templates/ament-components-workspace/` holds one package that
//! calls upstream's `rclcpp_components_register_node`, one that calls
//! Autoware's `autoware_agnocast_wrapper_register_node`, and a typed
//! `nano_ros_add_node` package subscribing `std_msgs/String`, whose `data` the
//! workspace bounds in `nros-codegen.toml`. The `ament_components_workspace`
//! cmake fixture (`compile-check-fixtures.sh`, run by `build-test-fixtures`)
//! builds it the way a user does, `nros configure` + `nros build`, in a staged
//! copy. These tests inspect that prebuilt copy; nothing compiles here.
//!
//! Before #7189 the workspace scan found no producer for either stock
//! package, so the typed package's configure, which seeds from that scan,
//! refused the image with "entity inventory differs".

use std::path::{Path, PathBuf};

/// The staged workspace the fixture built: `<ws>/build/<coord>/cmake/linux_entry`.
fn workspace_of(exe: &Path) -> PathBuf {
    exe.ancestors()
        .nth(4)
        .expect("the entry sits four levels under its workspace")
        .to_path_buf()
}

#[test]
fn upstream_registered_components_build_beside_a_typed_component() -> nros_tests::TestResult<()> {
    let exe = nros_tests::fixtures::require_cmake_fixture_output("ament_components_workspace")?;
    assert!(exe.is_file(), "missing entry at {}", exe.display());

    let gen_tu = exe.with_file_name("linux_entry_nros_main_generated.cpp");
    let body = std::fs::read_to_string(&gen_tu)
        .unwrap_or_else(|e| panic!("read {}: {e}", gen_tu.display()));
    // A class registered by name alone is constructed through the factory its
    // own source defines, never by including a header it does not name.
    for class in ["stock_talker::Talker", "agnocast_talker::Talker"] {
        let call = format!("::nros_ament_component_detail::construct_static< ::{class}>(__h,");
        assert!(
            body.contains(&call),
            "{class} not constructed through its factory:\n{body}"
        );
    }
    assert!(
        body.contains("#include \"typed_listener/listener.hpp\""),
        "the typed component is included by its header:\n{body}"
    );
    Ok(())
}

/// GitHub #7208 -- the same workspace as a FreeRTOS image. On a board a
/// stock `add_executable` becomes an image, and in a workspace build each
/// stock-registered package's own `EXECUTABLE` then had no app config and
/// failed to link `NROS_APP_CONFIG`, taking the whole build with it. The
/// bringup's image builds and constructs both stock classes, and no package
/// program was built beside it.
#[test]
fn a_freertos_image_of_the_workspace_builds_only_its_own_entry() -> nros_tests::TestResult<()> {
    let exe = nros_tests::fixtures::require_cmake_fixture_output("ament_components_workspace")?;
    let ws = workspace_of(&exe);
    // The FreeRTOS image's build dir is `cmake_coordinate`'s to name, so find
    // it by the entry it holds rather than spelling the coordinate here.
    let dirs: Vec<_> = std::fs::read_dir(ws.join("build"))?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("cmake"))
        .filter(|d| d.join("freertos_entry_nros_main_generated.cpp").is_file())
        .collect();
    assert_eq!(
        dirs.len(),
        1,
        "expected one FreeRTOS image build dir under {}, found {dirs:?}",
        ws.join("build").display()
    );
    let dir = &dirs[0];
    let entry = dir.join("freertos_entry");
    assert!(
        entry.is_file(),
        "missing FreeRTOS entry at {}",
        entry.display()
    );
    let body = std::fs::read_to_string(dir.join("freertos_entry_nros_main_generated.cpp"))?;
    for class in ["stock_talker::Talker", "agnocast_talker::Talker"] {
        let call = format!("::nros_ament_component_detail::construct_static< ::{class}>(__h,");
        assert!(
            body.contains(&call),
            "{class} not constructed in the FreeRTOS entry:\n{body}"
        );
    }
    for (pkg, program) in [
        ("stock_talker", "stock_talker_node"),
        ("agnocast_talker", "agnocast_talker_node"),
    ] {
        let built = dir.join("pkg").join(pkg).join(program);
        assert!(
            !built.exists(),
            "{} was built as an image of its own in the FreeRTOS workspace build",
            built.display()
        );
    }
    Ok(())
}

/// GitHub #7456 -- the same workspace as a Zephyr image. A Zephyr build is one
/// program, and each stock package's own `EXECUTABLE` claimed it before the
/// bringup's entry could, so the configure was refused. The entry constructs
/// both stock classes, and no package program is compiled into the image.
#[test]
fn a_zephyr_image_of_the_workspace_builds_only_its_own_entry() -> nros_tests::TestResult<()> {
    let ninja = nros_tests::fixtures::require_west_fixture(
        "west_ament_components_workspace",
        "build.ninja",
    )?;
    let build_dir = ninja.parent().expect("west fixture build dir");
    let body = std::fs::read_to_string(build_dir.join("zephyr_entry_nros_main_generated.cpp"))?;
    for class in ["stock_talker::Talker", "agnocast_talker::Talker"] {
        let call = format!("::nros_ament_component_detail::construct_static< ::{class}>(__h,");
        assert!(
            body.contains(&call),
            "{class} not constructed in the Zephyr entry:\n{body}"
        );
    }
    let in_app: Vec<String> = std::fs::read_to_string(&ninja)?
        .lines()
        // The object each rule makes; its inputs name every target it waits for.
        .filter_map(|l| l.strip_prefix("build ")?.split_once(": "))
        .map(|(object, _)| object.to_string())
        .filter(|object| object.contains("CMakeFiles/app.dir/"))
        .collect();
    assert!(
        in_app
            .iter()
            .any(|l| l.contains("zephyr_entry_nros_main_generated.cpp")),
        "the bringup's entry is not compiled into `app`: {in_app:?}"
    );
    for program in ["stock_talker_node", "agnocast_talker_node"] {
        assert!(
            !in_app.iter().any(|l| l.contains(program)),
            "{program}, a package's own program, is compiled into the Zephyr image: {in_app:?}"
        );
    }
    Ok(())
}

/// Each component was found by the workspace scan and probed: a stock
/// registration reported "no producer" and had no sidecar before #7189, and
/// the typed listener's probe compiles only if the workspace's `String` bound
/// reached it (#7195).
#[test]
fn every_component_has_a_probed_sidecar() -> nros_tests::TestResult<()> {
    let exe = nros_tests::fixtures::require_cmake_fixture_output("ament_components_workspace")?;
    let ws = workspace_of(&exe);
    for (pkg, executable) in [
        ("stock_talker", "stock_talker_node"),
        ("agnocast_talker", "agnocast_talker_node"),
        ("typed_listener", "listener"),
    ] {
        let sidecar = ws
            .join("src")
            .join(pkg)
            .join("metadata")
            .join(format!("{executable}.json"));
        let raw = std::fs::read_to_string(&sidecar)
            .unwrap_or_else(|e| panic!("{pkg}: no probed sidecar at {}: {e}", sidecar.display()));
        let doc: serde_json::Value = serde_json::from_str(&raw).expect("sidecar is JSON");
        let nodes = doc["nodes"].as_array().expect("sidecar lists its nodes");
        assert!(
            !nodes.is_empty(),
            "{pkg}: the probe recorded no node: {raw}"
        );
        let failed = sidecar.with_extension("json.unprobeable");
        assert!(
            !failed.exists(),
            "{pkg}: its probe failed: {}",
            std::fs::read_to_string(&failed).unwrap_or_default()
        );
    }
    // GitHub #7209 -- a stock-registered class names its own node
    // (`Node("stock_talker")`); the registration's `EXECUTABLE`
    // (`stock_talker_node`) is a program name and must not rename it.
    for (pkg, executable, node) in [
        ("stock_talker", "stock_talker_node", "stock_talker"),
        ("agnocast_talker", "agnocast_talker_node", "agnocast_talker"),
    ] {
        let path = ws
            .join("src")
            .join(pkg)
            .join("metadata")
            .join(format!("{executable}.json"));
        let doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path)?).expect("sidecar is JSON");
        let ids: Vec<&str> = doc["nodes"]
            .as_array()
            .map(|a| a.iter().filter_map(|n| n["id"].as_str()).collect())
            .unwrap_or_default();
        assert_eq!(ids, [node], "{pkg}: the probe named its node {ids:?}");
    }
    let listener = std::fs::read_to_string(ws.join("src/typed_listener/metadata/listener.json"))?;
    assert!(
        listener.contains("\"name\": \"msg/String\""),
        "the listener's String subscription was recorded: {listener}"
    );
    Ok(())
}
