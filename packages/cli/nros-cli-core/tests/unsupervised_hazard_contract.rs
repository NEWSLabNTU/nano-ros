// GitHub #6326.
//! A contract that states a hazard and supervises no deadline builds.
//!
//! `fixtures/unsupervised_hazard` is the shape of a real safety island's
//! contract: an ASIL_D hazard with a 70 ms ftti, a fault reaction on each of
//! three nodes that the application itself detects (`mechanism: application`),
//! and service clients. No path has a `supervise:`. That key alone makes an
//! image one the safety stops are for; neither a hazard, its integrity nor
//! its ftti does. So every road builds it, and what its analysis lacks is a
//! warning.
//!
//! Run with:
//! `cargo test --manifest-path packages/cli/Cargo.toml --test unsupervised_hazard_contract`

mod common;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use nros_cli_core::{
    cmd::codegen_system::{self, Args},
    codegen::entry::{plan_from_model, resolve_plan_sched},
};
use nros_orchestration_ir::{
    CallbackGroupDecl, callback_record::FixedPointFollows, cores::BoardCores, derive::ImageFacts,
};
use nros_rt_driver::{Compilation, Inputs, Level, Options, Target, check_contract, compile};
use ros_launch_manifest_model::{
    DetectMechanism, SuperviseContract, SuperviseMechanism, SystemModel,
};

const RTOSES: [&str; 3] = ["posix", "freertos", "zephyr"];

/// The precondition of every test here: the resolved model still has the
/// shape, so a pass is not one over a contract that lost it.
#[test]
fn the_fixture_has_the_shape() {
    let m = load(&scratch("shape").join("system_model.yaml"));
    let hazard = m.contracts.hazards.values().next().expect("a hazard");
    assert_eq!(hazard.integrity.as_deref(), Some("ASIL_D"));
    assert_eq!(hazard.ftti_ms, Some(70.0));
    let application = m
        .contracts
        .sub_endpoints
        .values()
        .filter_map(|s| s.on_violation.as_ref())
        .filter(|v| v.mechanism == DetectMechanism::Application)
        .count();
    assert_eq!(application, 3);
    assert_eq!(m.structure.services["/hpc/arm"].client.len(), 2);
    assert!(
        m.contracts
            .node_paths
            .values()
            .all(|p| p.supervise.is_none())
    );
}

/// The contract-level checks refuse nothing.
#[test]
fn the_contract_checks_refuse_nothing() {
    let m = load(&scratch("contract").join("system_model.yaml"));
    for follows in [FixedPointFollows::Yes, FixedPointFollows::No] {
        let checked = check_contract(&m, follows, "model");
        assert!(!checked.safety);
        assert_eq!(checked.diagnostics, []);
    }
}

/// The real-time driver every road calls reports what the analysis lacks,
/// each finding a warning, and stops nothing.
#[test]
fn the_driver_warns_and_stops_nothing() {
    let m = load(&scratch("driver").join("system_model.yaml"));
    for rtos in RTOSES {
        let c = compiled(&m, rtos);
        assert!(!c.safety, "{rtos}");
        assert!(c.schedule.refusals.is_empty(), "{:?}", c.schedule.refusals);
        assert!(!c.diagnostics.is_empty(), "{rtos}: nothing was analysed");
        for d in &c.diagnostics {
            assert!(d.level <= Level::Warn, "{rtos}: {d:?}");
        }
        assert_eq!(c.report(rtos).error, None);
    }
}

// GitHub #7058 item 1.
/// L4's images write every partition's priority by hand. With each node's
/// group on a sched task of its own whose priority is written for the RTOS,
/// the analysis runs over those priorities as written (FreeRTOS's within the
/// application band, at most 7), moves none, and stops nothing.
#[test]
fn authored_priorities_are_analysed_and_stop_nothing() {
    let mut m = load(&scratch("authored").join("system_model.yaml"));
    let nodes: Vec<String> = m
        .structure
        .nodes
        .keys()
        .map(|fqn| fqn.trim_start_matches('/').to_string())
        .collect();
    for (rtos, first) in [("posix", 80), ("freertos", 7), ("zephyr", 5)] {
        let step = if rtos == "zephyr" { 1 } else { -1 };
        for (i, n) in nodes.iter().enumerate() {
            m.execution.tasks.insert(
                format!("p_{n}"),
                serde_json::from_value(
                    serde_json::json!({ rtos: { "priority": first + step * i as i64 } }),
                )
                .unwrap(),
            );
        }
        let groups: BTreeMap<String, Vec<CallbackGroupDecl>> = nodes
            .iter()
            .map(|n| {
                let g: CallbackGroupDecl =
                    toml::from_str(&format!("id = \"main\"\nsched_task = \"p_{n}\""))
                        .expect("a group");
                (n.clone(), vec![g])
            })
            .collect();
        let why = nros_orchestration_ir::entry_groups::declined(&m, rtos, &groups)
            .unwrap_or_else(|| panic!("{rtos}: every priority is authored"));
        let facts = ImageFacts::default();
        let d = nros_rt_driver::declined(
            rtos,
            &Inputs {
                model: &m,
                callback_groups: &groups,
                facts: &facts,
            },
            &Target {
                rtos,
                priority_plan: None,
            },
            &why,
            &Options::default(),
        );
        let c = d.analysed.unwrap_or_else(|| panic!("{rtos}: analysed"));
        assert!(!c.safety, "{rtos}");
        assert!(
            c.schedule.refusals.is_empty(),
            "{rtos}: {:?}",
            c.schedule.refusals
        );
        for d in &c.diagnostics {
            assert!(d.level <= Level::Warn, "{rtos}: {d:?}");
        }
        assert_eq!(d.report.error, None, "{rtos}");
        m.execution.tasks.clear();
    }
}

/// The one key that changes it: with a path supervised the same contract is a
/// safety image's, and its unbounded arrivals stop the build.
#[test]
fn one_supervised_path_makes_it_a_safety_image() {
    let mut m = load(&scratch("supervised").join("system_model.yaml"));
    let path = m.contracts.node_paths.get_mut("/gate/close").unwrap();
    path.supervise = Some(SuperviseContract {
        route_deadline_ms: 30.0,
        reaction: "/gate/close".into(),
        mechanism: SuperviseMechanism::Timer,
    });
    let checked = check_contract(&m, FixedPointFollows::No, "model");
    assert!(checked.safety);
    assert!(checked.report("road").error.is_some());
    assert!(compiled(&m, "zephyr").report("road").error.is_some());
}

// GitHub #6307 -- drafted by the nros 175 session, fixed on gate host 243.
/// A board that states no core count: the `core-count` premise is named on
/// every image, a warning where nothing is supervised and an error that stops
/// a safety image, naming the core count; a stated count leaves no finding.
/// The finding's lint, `rt-premise`, is shared with other premises, so it is
/// matched by its own subject and tag.
#[test]
fn an_unstated_core_count_warns_and_stops_only_a_safety_image() {
    let core_count = |c: &Compilation| -> Vec<Level> {
        c.diagnostics
            .iter()
            .filter(|d| d.subject == "[board.sched] cores" && d.message.starts_with("[core-count]"))
            .map(|d| d.level)
            .collect()
    };
    let unstated = ImageFacts::default();
    let stated = ImageFacts {
        board_cores: Some(BoardCores::Count(1)),
        ..Default::default()
    };
    let plain = load(&scratch("cores-plain").join("system_model.yaml"));
    let mut safe = load(&scratch("cores-safe").join("system_model.yaml"));
    safe.contracts
        .node_paths
        .get_mut("/gate/close")
        .unwrap()
        .supervise = Some(SuperviseContract {
        route_deadline_ms: 30.0,
        reaction: "/gate/close".into(),
        mechanism: SuperviseMechanism::Timer,
    });
    for rtos in ["freertos", "zephyr"] {
        let p = compiled_with(&plain, rtos, &unstated);
        let s = compiled_with(&safe, rtos, &unstated);
        let counted = compiled_with(&safe, rtos, &stated);
        assert!(
            !p.safety && s.safety,
            "{rtos}: the supervise key decides safety"
        );
        let pf = core_count(&p);
        assert!(
            !pf.is_empty() && pf.iter().all(|l| *l == Level::Warn),
            "{rtos}: a non-safety image only warns: {pf:?}"
        );
        assert_eq!(p.report("road").error, None, "{rtos}: and stops nothing");
        let sf = core_count(&s);
        assert!(
            sf.iter().any(|l| *l > Level::Warn),
            "{rtos}: a safety image's core-count is an error: {sf:?}"
        );
        let err = s.report("road").error.expect("a safety image stops");
        assert!(
            err.contains("how many cores"),
            "{rtos}: naming the core count: {err}"
        );
        assert!(
            core_count(&counted).is_empty(),
            "{rtos}: a stated count leaves no core-count finding"
        );
    }
}

/// The entry road plans it and derives its schedule.
#[test]
fn the_entry_road_builds_it() {
    let model = scratch("entry").join("system_model.yaml");
    for rtos in RTOSES {
        let mut plan = plan_from_model(&model, None, None).expect("a plan");
        assert_eq!(plan.nodes.len(), 4);
        for n in &mut plan.nodes {
            n.callback_groups = vec!["main".into()];
        }
        resolve_plan_sched(&mut plan, rtos).unwrap_or_else(|e| panic!("{rtos}: {e:#}"));
    }
}

/// The system road (a Zephyr image's configure) bakes it.
#[test]
fn the_system_road_builds_it() {
    let dir = scratch("system");
    let out = dir.join("out");
    let ws = workspace(&dir);
    // The bake refuses a model whose recorded inputs are not this workspace's,
    // and `nros configure` is what records them. This model came from the
    // resolver directly, so it records none.
    let model = dir.join("system_model.yaml");
    let text = fs::read_to_string(&model).unwrap();
    let (_, body) = text.split_once("\nstructure:").expect("a structure");
    fs::write(&model, format!("meta:\n  version: 1\nstructure:{body}")).unwrap();
    codegen_system::run(Args {
        workspace: Some(ws),
        bringup: None,
        target: None,
        out: Some(out.clone()),
        ahead_of_vendor: None,
        file: None,
        exec: None,
        rmw: None,
        dotconfig: None,
        levels_dir: None,
        validate_levels: false,
        model: Some(model),
        for_entry: None,
        nano_ros_path: None,
    })
    .expect("the bake");
    assert!(out.join("nros-system/nros-plan.json").is_file());
}

/// The driver on `m` with one callback group per node, so it derives.
fn compiled(m: &SystemModel, rtos: &str) -> Compilation {
    compiled_with(m, rtos, &ImageFacts::default())
}

/// [`compiled`], with the image facts `facts`.
fn compiled_with(m: &SystemModel, rtos: &str, facts: &ImageFacts) -> Compilation {
    let group: CallbackGroupDecl = toml::from_str("id = \"main\"").expect("a group");
    let groups: BTreeMap<String, Vec<CallbackGroupDecl>> = m
        .structure
        .nodes
        .keys()
        .map(|fqn| (fqn.trim_start_matches('/').to_string(), vec![group.clone()]))
        .collect();
    compile(
        &Inputs {
            model: m,
            callback_groups: &groups,
            facts,
        },
        &Target {
            rtos,
            priority_plan: None,
        },
        &Options::default(),
    )
}

/// A cargo workspace whose bringup runs the fixture's four nodes.
fn workspace(dir: &Path) -> PathBuf {
    let ws = dir.join("ws");
    let bringup = ws.join("island_bringup");
    let package = |at: &Path, name: &str, metadata: &str| {
        fs::create_dir_all(at.join("src")).unwrap();
        fs::write(at.join("src/lib.rs"), "").unwrap();
        fs::write(
            at.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [lib]\npath = \"src/lib.rs\"\n{metadata}"
            ),
        )
        .unwrap();
    };
    package(&bringup, "island_bringup", "");
    package(
        &ws.join("island_demo"),
        "island_demo",
        "\n[package.metadata.nros.component]\n",
    );
    fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"island_demo\", \"island_bringup\"]\n\n\
         [workspace.metadata.nros]\ndefault_system = \"island_bringup\"\n",
    )
    .unwrap();
    let mut system = String::from(
        "[system]\nname = \"island\"\nrmw = \"zenoh\"\ndomain_id = 7\n\
         locator = \"tcp/127.0.0.1:7447\"\ndefault_launch = \"island.launch.xml\"\n",
    );
    for node in ["hpc", "watch", "gate", "brake"] {
        system.push_str(&format!(
            "\n[[component]]\npkg = \"island_demo\"\nclass = \"island_demo::Node\"\n\
             name = \"{node}\"\n"
        ));
    }
    system.push_str("\n[image.linux]\nboard = \"linux\"\n");
    fs::write(bringup.join("system.toml"), system).unwrap();
    fs::create_dir_all(bringup.join("launch")).unwrap();
    fs::copy(
        fixture_dir().join("launch/island.launch.xml"),
        bringup.join("launch/island.launch.xml"),
    )
    .unwrap();
    ws
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/unsupervised_hazard")
}

fn load(model: &Path) -> SystemModel {
    SystemModel::from_yaml_str(&fs::read_to_string(model).expect("read the model"))
        .expect("the resolved model parses")
}

/// A scratch directory holding `system_model.yaml`: the fixture resolved the
/// way a build does, through the pinned resolver.
fn scratch(tag: &str) -> PathBuf {
    common::isolate_model_discovery();
    let dir = common::scratch_base().join(format!(
        "unsupervised-hazard-{tag}-{}-{}",
        std::process::id(),
        common::unique_stamp()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(common::pinned_launch_resolver())
        .arg(fixture_dir().join("launch/island.launch.xml"))
        .arg("--bringup-root")
        .arg(fixture_dir())
        .arg("-o")
        .arg(dir.join("system_model.yaml"))
        .output()
        .expect("spawn nros-launch-resolve");
    assert!(
        out.status.success(),
        "nros-launch-resolve failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}
