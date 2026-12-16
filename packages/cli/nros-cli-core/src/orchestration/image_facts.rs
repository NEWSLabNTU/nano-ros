//! #6319 -- facts about an image that the scheduling derivation needs and may
//! not look up itself.
//!
//! The derivation lives in a core crate, and a core crate names no backend
//! (RFC-0071). Whether an arrival waits one more executor pass (RFC-0150
//! S7.R2b) is a property of the backend's dispatch, so the backend states it
//! in its `nros-rmw.toml` (`[rmw.facts] arrival_waits_a_pass`). This module is
//! the road side that resolves the image's RMW through the index and asks for
//! the fact by key, on the same pattern as `service_facts`. A backend that
//! does not state it, an RMW the index cannot resolve, or an image whose RMW
//! is not known all give `None`, which the analysis reports as a gap: unknown
//! is never read as either answer.

use nros_orchestration_ir::derive::ImageFacts;

use crate::orchestration::cargo_metadata_schema::{
    SystemToml, TimingProfile, TimingSelectionError, WcetProfile, WcetSelectionError,
};

// GitHub #6763.
/// A WCET profile with the name the image selects it by (`[wcet.select]`):
/// the name says whether a zero clock rate is the host convention.
pub type SelectedWcet<'a> = (&'a str, &'a WcetProfile);

/// The `[rmw.facts]` key for whether an arrival waits one more pass.
pub const ARRIVAL_WAITS_A_PASS: &str = "arrival_waits_a_pass";

/// The facts for an image on `rmw`, resolved through `rmws`, with the
/// timing profile it selects ([`timing_profile`]): its tick and kernel
/// overheads; and the WCET profile it selects ([`wcet_profile`]): each
/// callback's execution-time bound and suspension.
pub fn image_facts(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
    timing: Option<&TimingProfile>,
    wcet: Option<SelectedWcet<'_>>,
    clocks: nros_orchestration_ir::clock_offset::ClockFacts,
    lifecycle_activation_us: Option<u64>,
) -> ImageFacts {
    // #6309 -- the backend's start-up bounds, and the image's activation.
    let (session_us, discovery_us) = rmw
        .filter(|r| !r.is_empty())
        .and_then(|name| rmws.resolve(name).ok())
        .map_or((None, None), |r| r.startup_us());
    // GitHub #6456 -- the locks inside the backend's library, as it states
    // them; a backend that states none leaves them unknown (a gap).
    let rmw_locks = rmw
        .filter(|r| !r.is_empty())
        .and_then(|name| rmws.resolve(name).ok())
        .and_then(|r| r.lock_facts().map(<[_]>::to_vec));
    // GitHub #6689 -- and its own tasks, the same way.
    let rmw_tasks = rmw
        .filter(|r| !r.is_empty())
        .and_then(|name| rmws.resolve(name).ok())
        .and_then(|r| r.task_facts().map(<[_]>::to_vec));
    ImageFacts {
        timing: timing.cloned(),
        wcet: wcet.map(|(_, p)| p.clone()),
        wcet_profile: wcet.map(|(name, _)| name.to_string()),
        clocks,
        rmw_locks,
        rmw_tasks,
        startup: nros_orchestration_ir::horizons::StartupFacts {
            session_us,
            discovery_us,
            lifecycle_activation_us,
        },
        ..image_facts_with(rmw, |name| {
            rmws.resolve(name).ok()?.states_fact(ARRIVAL_WAITS_A_PASS)
        })
    }
}

/// #6305 -- the timing profile `image` on `board` selects in `sys`, or
/// `None` when the road does not know the image or its board, or the image
/// selects none. A selection that names no profile, one that cannot be
/// believed, or another board's is an error.
pub fn timing_profile<'a>(
    sys: &'a SystemToml,
    image: Option<&str>,
    board: Option<&str>,
) -> Result<Option<&'a TimingProfile>, TimingSelectionError> {
    match (image, board) {
        (Some(image), Some(board)) => sys.timing_profile_for_image(image, board),
        _ => Ok(None),
    }
}

// GitHub #6763 -- the selection `nros build` validates, now carried.
/// The WCET measurement profile `image` selects in `sys`
/// (`[wcet.select]`), validated, with the name it selects it by, or `None` when the road does not know the
/// image or the image selects none. `platform` is the image board's
/// platform (`posix` for the host board), which refuses a host profile on
/// any other; a road that cannot name it passes `None`, and the selection
/// is still validated but not held to the image's platform. A selection
/// that names no profile, or one that cannot be believed, is an error.
pub fn wcet_profile<'a>(
    sys: &'a SystemToml,
    image: Option<&str>,
    platform: Option<&str>,
) -> Result<Option<SelectedWcet<'a>>, WcetSelectionError> {
    let Some(image) = image else {
        return Ok(None);
    };
    let profile = match platform {
        Some(platform) => sys.wcet_profile_for_image(image, platform)?,
        None => sys.wcet_profile_for(image)?,
    };
    // A selected profile was found by this name, so it is there.
    let name = sys.wcet.as_ref().and_then(|w| w.select.get(image));
    Ok(profile.zip(name).map(|(p, n)| (n.as_str(), p)))
}

/// The platform a board family's images run on, as [`wcet_profile`] reads
/// it: the host family's is `posix`.
pub fn family_platform(family: nros_entry_lower::BoardFamily) -> &'static str {
    match family {
        nros_entry_lower::BoardFamily::Linux => "posix",
        other => other.as_str(),
    }
}

/// #6308 -- what the build knows about `image`'s clock: the networks it is
/// on, from its board network files, with what each states about its clock
/// (`[network.<n>.clock]`), and the other images that may run alongside it
/// (every image not declared with it in one `[image_alternatives]` group).
/// Each part is `None` when the road does not know it: the image is unknown,
/// or its network files cannot be read. An unknown set is never reported as
/// an empty one. Folds a copy, so the caller's `sys` is left as it was.
pub fn image_clocks(
    sys: &SystemToml,
    bringup_dir: &std::path::Path,
    image: Option<&str>,
) -> nros_orchestration_ir::clock_offset::ClockFacts {
    let Some(image) = image.filter(|id| sys.image.contains_key(*id)) else {
        return Default::default();
    };
    let alongside = sys
        .image
        .keys()
        .filter(|other| other.as_str() != image)
        .filter(|other| {
            !sys.image_alternatives
                .values()
                .any(|g| g.iter().any(|m| m == image) && g.iter().any(|m| m == *other))
        })
        .cloned()
        .collect();
    let mut folded = sys.clone();
    // A file that cannot be read is refused by the build road, which reads
    // the same files; here it only leaves the networks unknown.
    let networks = folded.fold_os_config(bringup_dir).ok().and_then(|()| {
        folded.image_for(image).map(|img| {
            img.networks
                .iter()
                .map(|(name, net)| (name.clone(), net.clock.clone()))
                .collect()
        })
    });
    nros_orchestration_ir::clock_offset::ClockFacts {
        networks,
        alongside: Some(alongside),
    }
}

/// #6309 -- the activation time `image` states for its managed nodes,
/// `[image.<id>.startup] lifecycle_activation_us` over `[image_defaults]`.
pub fn lifecycle_activation_us(sys: &SystemToml, image: Option<&str>) -> Option<u64> {
    sys.image_for(image?)?.startup?.lifecycle_activation_us
}

// GitHub #6713.
/// What each probed component's code set on its executor, keyed by its
/// package and executable ([`nros_orchestration_ir::rta::component_key`]),
/// from the workspace's FRESH probe sidecars: the facts a level's pass depends
/// on. The analysis joins them to the nodes that launch each component.
///
/// For an entry this road GENERATES only: the generated entry opens its
/// executors with the standard semantics and the any-trigger and sets
/// nothing after, so what a node's executor runs is what its component's
/// registration set, which the probe watched. A component with no fresh
/// sidecar, one whose sidecar did not watch, or one with two sidecars is left
/// out, and the levels its nodes run on stay a gap. A hand-written `main` is
/// not this road: it is never handed these facts.
pub fn executor_facts(
    rows: &[crate::orchestration::metadata_refresh::ProbeRow],
) -> std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass> {
    use crate::orchestration::source_metadata::{ExecutorSemanticsSeen, ExecutorTriggerSeen};
    let key = |r: &crate::orchestration::metadata_refresh::ProbeRow| {
        r.executable
            .as_deref()
            .map(|exe| nros_orchestration_ir::rta::component_key(&r.entities.pkg, exe))
    };
    rows.iter()
        .filter_map(|r| {
            let k = key(r)?;
            // Two sidecars for one executable: neither is attributed.
            if rows.iter().filter(|o| key(o).as_ref() == Some(&k)).count() > 1 {
                return None;
            }
            let seen = r.executor?;
            Some((
                k,
                nros_orchestration_ir::rta::ExecutorPass {
                    logical_execution_time: seen.semantics
                        == ExecutorSemanticsSeen::LogicalExecutionTime,
                    narrow_trigger: seen.trigger == ExecutorTriggerSeen::Narrow,
                    // A component reaches only the executor its nodes are
                    // handed, unless its code opens one of its own; the probe
                    // counts that open rather than trust the API to forbid it.
                    opens_own_executor: !seen.whole_program && seen.opened,
                },
            ))
        })
        .collect()
}

/// [`executor_facts`] over the fresh sidecars of the workspace at `ws_root`.
/// `None` when they cannot be read at all.
pub fn executor_facts_in(
    ws_root: &std::path::Path,
    nano_ros: Option<&std::path::Path>,
) -> Option<std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass>> {
    let (rows, _, _) =
        crate::orchestration::metadata_refresh::fresh_probe_rows(ws_root, nano_ros).ok()?;
    Some(executor_facts(&rows))
}

/// [`image_facts`] with the fact lookup injected, for tests.
pub fn image_facts_with(
    rmw: Option<&str>,
    arrival_waits_a_pass: impl Fn(&str) -> Option<bool>,
) -> ImageFacts {
    ImageFacts {
        arrival_waits_a_pass: rmw.filter(|r| !r.is_empty()).and_then(arrival_waits_a_pass),
        timing: None,
        wcet: None,
        wcet_profile: None,
        clocks: Default::default(),
        startup: Default::default(),
        rmw_locks: None,
        rmw_tasks: None,
        // GitHub #6852: no road resolves the session's drive mode yet (the
        // image's platform and knobs against the backend's rx rows), so the
        // analysis charges every image the boot worker's drain.
        session_drive: None,
        // #6597: no road resolves the transport profiles yet, so every guard
        // hop is a gap that says so (the second part fills this).
        transport: None,
        executors: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_component_states_its_observed_executor_settings_and_nothing_else() {
        use crate::orchestration::{
            metadata_refresh::ProbeRow,
            source_metadata::{
                ExecutorSemanticsSeen as Sem, ExecutorSettings, ExecutorTriggerSeen as Trig,
            },
        };
        use nros_orchestration_ir::rta::ExecutorPass;
        let row = |pkg: &str, exe: &str, executor| ProbeRow {
            executable: Some(exe.into()),
            entities: crate::entity_inventory::ComponentEntities {
                pkg: pkg.into(),
                component: exe.into(),
                class: exe.into(),
                declaration: crate::entity_inventory::Declaration::None,
            },
            description_max_len: None,
            parameters: Vec::new(),
            parameters_watched: None,
            executor,
        };
        let seen = |semantics, trigger| {
            Some(ExecutorSettings {
                whole_program: false,
                opened: false,
                semantics,
                trigger,
            })
        };
        let rows = [
            row("demo", "talker", seen(Sem::Standard, Trig::Any)),
            row(
                "demo",
                "snapshot",
                seen(Sem::LogicalExecutionTime, Trig::Narrow),
            ),
            // A sidecar from before the probe watched: no executor key.
            row("demo", "old", None),
            // A registration that opened an executor of its own.
            row(
                "demo",
                "own",
                Some(ExecutorSettings {
                    whole_program: false,
                    opened: true,
                    semantics: Sem::Standard,
                    trigger: Trig::Any,
                }),
            ),
            // Two sidecars for one executable: neither is attributed.
            row("demo", "twice", seen(Sem::Standard, Trig::Any)),
            row("demo", "twice", seen(Sem::Standard, Trig::Any)),
        ];
        let facts = executor_facts(&rows);
        assert_eq!(
            facts,
            [
                (
                    "demo/snapshot".to_string(),
                    ExecutorPass {
                        logical_execution_time: true,
                        narrow_trigger: true,
                        opens_own_executor: false,
                    }
                ),
                (
                    "demo/own".to_string(),
                    ExecutorPass {
                        opens_own_executor: true,
                        ..ExecutorPass::default()
                    },
                ),
                ("demo/talker".to_string(), ExecutorPass::default()),
            ]
            .into()
        );
    }

    #[test]
    fn an_unknown_rmw_or_an_unstated_fact_is_none() {
        assert_eq!(
            image_facts_with(None, |_| Some(true)).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some(""), |_| Some(true)).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some("acme"), |_| None).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some("acme"), |_| Some(false)).arrival_waits_a_pass,
            Some(false)
        );
    }

    /// #6305 -- the tick is the selected profile's, checked against the
    /// image's board; an image that selects none, or a road that does not
    /// know the image, has none.
    #[test]
    fn the_tick_is_the_selected_profiles_on_its_own_board() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [timing.profiles.p]\nboard = \"mps2-an385\"\nsource = \"stated\"\ntick_us = 1000\n\
             [timing.select]\ntalker = \"p\"\nghost = \"nope\"\n",
        )
        .unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let tick = |image, board| {
            timing_profile(&sys, image, board).map(|p| {
                image_facts(&idx, Some("zenoh"), p, None, Default::default(), None)
                    .timing
                    .and_then(|t| t.tick_us)
            })
        };
        assert_eq!(tick(Some("talker"), Some("mps2-an385")), Ok(Some(1000)));
        assert_eq!(tick(Some("listener"), Some("mps2-an385")), Ok(None));
        assert_eq!(tick(None, Some("mps2-an385")), Ok(None));
        assert!(matches!(
            tick(Some("talker"), Some("native")),
            Err(TimingSelectionError::OtherBoard { .. })
        ));
        assert!(matches!(
            tick(Some("ghost"), Some("native")),
            Err(TimingSelectionError::UnknownProfile { .. })
        ));
    }

    /// The image's selected WCET profile reaches its facts, held to the
    /// image's platform; an image that selects none, or a road that does not
    /// know the image, has none, and a bad selection is an error.
    #[test]
    fn the_wcet_profile_is_the_images_selection_on_its_platform() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [wcet.profiles.m4]\ncpu = \"cortex-m4\"\nclock_hz = 1000000\nprofile = \"release\"\n\
             measured_at_commit = \"c\"\ncounter_valid = true\nsource = \"s\"\n\
             [wcet.profiles.m4.boundaries.\"/talker/tick\"]\nmin_observed_cycles = 1\n\
             max_observed_cycles = 2\niterations = 3\nbound_cycles = 40\nsuspension = \"none\"\n\
             [wcet.profiles.host-x86_64-release]\ncpu = \"x86_64\"\nclock_hz = 0\n\
             profile = \"release\"\nmeasured_at_commit = \"c\"\ncounter_valid = true\n\
             source = \"s\"\n\
             [wcet.select]\ntalker = \"m4\"\nghost = \"nope\"\nnative = \"host-x86_64-release\"\n",
        )
        .unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let wcet = |image, platform| {
            wcet_profile(&sys, image, platform).map(|p| {
                let f = image_facts(&idx, Some("zenoh"), None, p, Default::default(), None);
                f.wcet.map(|w| w.cpu).zip(f.wcet_profile)
            })
        };
        // The name it is selected by rides with the profile.
        assert_eq!(
            wcet(Some("talker"), Some("zephyr")),
            Ok(Some(("cortex-m4".to_string(), "m4".to_string())))
        );
        assert_eq!(
            wcet(Some("native"), Some("posix")),
            Ok(Some((
                "x86_64".to_string(),
                "host-x86_64-release".to_string()
            )))
        );
        assert_eq!(wcet(Some("listener"), Some("zephyr")), Ok(None));
        assert_eq!(wcet(None, Some("zephyr")), Ok(None));
        assert!(matches!(
            wcet(Some("native"), Some("zephyr")),
            Err(WcetSelectionError::HostProfileOnTarget { .. })
        ));
        assert!(matches!(
            wcet(Some("ghost"), Some("zephyr")),
            Err(WcetSelectionError::UnknownProfile { .. })
        ));
        // A road that cannot name the platform still validates the selection.
        assert!(matches!(
            wcet(Some("ghost"), None),
            Err(WcetSelectionError::UnknownProfile { .. })
        ));
        let facts = image_facts(
            &idx,
            Some("zenoh"),
            None,
            wcet_profile(&sys, Some("talker"), Some("zephyr")).unwrap(),
            Default::default(),
            None,
        );
        let p = facts.wcet.expect("selected");
        assert_eq!(p.bound_cycles("/talker/tick"), Some(40));
        assert_eq!(
            p.suspension("/talker/tick"),
            Some(nros_orchestration_ir::rta::Suspension::None)
        );
    }

    /// The in-tree backends' own descriptors, through the real index: the
    /// slot-dispatching ones wait a pass, the queueing ones do not.
    #[test]
    fn the_in_tree_backends_state_the_fact() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let fact = |rmw| {
            image_facts(&idx, Some(rmw), None, None, Default::default(), None).arrival_waits_a_pass
        };
        assert_eq!(fact("xrce"), Some(true));
        assert_eq!(fact("uorb"), Some(true));
        assert_eq!(fact("zenoh"), Some(false));
        assert_eq!(fact("cyclonedds"), Some(false));
        assert_eq!(fact("no-such-rmw"), None);
    }

    /// #6308 -- the image's networks come from its board network files, with
    /// each one's clock fact; an image the road does not know, or files that
    /// cannot be read, leave them unknown rather than empty.
    #[test]
    fn the_clocks_come_from_the_board_network_files() {
        use nros_orchestration_ir::clock_offset::{ClockMethod, ClockSync};
        let dir = std::env::temp_dir().join(format!("nros-image-clocks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ctrl.toml"),
            "[eth0]\nnetwork = \"ctrl\"\nhost = 20\n\
             [network.ctrl]\nsubnet = \"192.168.50.0/24\"\n\
             [network.ctrl.clock]\nsync = \"gptp\"\noffset_bound_us = 3\n",
        )
        .unwrap();
        let head = "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                    [image.a]\nboard = \"mps2-an385-baremetal\"\nos_config = [\"ctrl.toml\"]\n\
                    [image.b]\nboard = \"linux\"\n[image.c]\nboard = \"linux\"\n";
        // `b` is an alternative build of `a`; `c` may run alongside it.
        let sys: SystemToml = toml::from_str(&format!(
            "{head}[image_alternatives]\nhost = [\"a\", \"b\"]\n"
        ))
        .unwrap();
        let clocks = image_clocks(&sys, &dir, Some("a"));
        assert_eq!(
            clocks.networks.expect("known networks")["ctrl"],
            Some(ClockSync {
                sync: ClockMethod::Gptp,
                offset_bound_us: Some(3),
            })
        );
        assert_eq!(clocks.alongside, Some(vec!["c".to_string()]));
        assert_eq!(image_clocks(&sys, &dir, None), Default::default());
        assert_eq!(image_clocks(&sys, &dir, Some("other")), Default::default());
        let bad: SystemToml = toml::from_str(&format!(
            "{head}[image.bad]\nboard = \"b\"\nos_config = [\"missing.toml\"]\n"
        ))
        .unwrap();
        assert_eq!(
            image_clocks(&bad, &dir, Some("a")).networks,
            None,
            "unreadable files"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #6309 -- the image's activation comes from `[image.<id>.startup]`,
    /// over `[image_defaults]`; an image that states none has none.
    #[test]
    fn the_lifecycle_activation_is_the_images_over_its_defaults() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [image_defaults.startup]\nlifecycle_activation_us = 50000\n\
             [image.a]\nboard = \"linux\"\n\
             [image.b]\nboard = \"linux\"\n[image.b.startup]\nlifecycle_activation_us = 9000\n",
        )
        .unwrap();
        assert_eq!(lifecycle_activation_us(&sys, Some("a")), Some(50_000));
        assert_eq!(lifecycle_activation_us(&sys, Some("b")), Some(9_000));
        assert_eq!(lifecycle_activation_us(&sys, None), None);
        let bare: SystemToml = toml::from_str(
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n[image.a]\nboard = \"linux\"\n",
        )
        .unwrap();
        assert_eq!(lifecycle_activation_us(&bare, Some("a")), None);
        // No in-tree backend states its start-up yet, so the horizon is a gap
        // for every image until one does.
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), Some(1));
        assert_eq!(
            (
                f.startup.session_us,
                f.startup.discovery_us,
                f.startup.lifecycle_activation_us
            ),
            (None, None, Some(1))
        );
    }

    // GitHub #6456 -- the zenoh backend states its locks, and the road hands
    // them on as written: the tx lock is held across a socket write, every
    // stated protocol is inheritance, and a backend that states none (or an
    // unknown RMW) leaves them unknown.
    #[test]
    fn the_zenoh_backends_stated_locks_reach_the_image_facts() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), None);
        let locks = f.rmw_locks.expect("zenoh states its locks");
        let tx = locks
            .iter()
            .find(|l| l.name == "zp.tx")
            .expect("the tx lock");
        assert!(tx.io, "a publish writes to the socket under it");
        assert!(
            locks
                .iter()
                .all(|l| l.protocol == Some(nros_orchestration_ir::rta::LockProtocol::Inheritance))
        );
        assert_eq!(
            image_facts(&idx, None, None, None, Default::default(), None).rmw_locks,
            None
        );
    }

    // GitHub #6689 -- the zenoh backend states its own tasks, and the road
    // hands them on as written. Until their costs are measured, stating them
    // charges nothing: the backend stays a gap, and the gap names the first
    // part it cannot charge.
    #[test]
    fn the_zenoh_backends_stated_tasks_reach_the_image_facts() {
        use nros_orchestration_ir::rta::WorkRelease;
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), None);
        let tasks = f.rmw_tasks.expect("zenoh states its tasks");
        let exec = tasks
            .iter()
            .find(|t| t.name == "zpico_exec")
            .expect("the executor thread");
        assert!(
            exec.work
                .iter()
                .any(|w| w.name == "message" && w.release == WorkRelease::PerMessage)
        );
        let err = nros_orchestration_ir::rta::backend_rows(&tasks, &[]).unwrap_err();
        assert!(err.contains("`zpico_exec`"), "{err}");
        assert_eq!(
            image_facts(&idx, None, None, None, Default::default(), None).rmw_tasks,
            None
        );
    }
}
