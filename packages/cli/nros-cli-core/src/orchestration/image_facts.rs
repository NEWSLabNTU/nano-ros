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

// GitHub #7573.
/// The `[rmw.facts]` key for whether a subscription's QoS deadline restarts
/// from each sample's arrival (`true`) or from the call that takes it.
pub const DEADLINE_ANCHORED_AT_ARRIVAL: &str = "deadline_anchored_at_arrival";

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
) -> eyre::Result<ImageFacts> {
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
    // GitHub #6761 -- with the costs the image's board measured for them
    // (`[timing.profiles.<p>.rmw.<backend>] tasks`) in place of the
    // backend's own. A board cost for a task or part the backend does not
    // state stops the build: it would read as covering work that exists.
    let board_costs = rmw
        .zip(timing)
        .and_then(|(name, t)| t.rmw.as_ref()?.get(name))
        .map(|f| f.tasks.as_slice())
        .filter(|c| !c.is_empty());
    let rmw_tasks = match (rmw_tasks, board_costs) {
        (Some(tasks), Some(costs)) => Some(
            nros_orchestration_ir::rta::BackendTaskFact::with_board_costs(
                &tasks,
                costs,
                timing.and_then(TimingProfile::measured_run),
            )
            .map_err(|e| {
                eyre::eyre!(
                    "timing profile of board `{}`, `rmw.{}`: {e}",
                    timing.map_or("", |t| t.board.as_str()),
                    rmw.unwrap_or_default()
                )
            })?,
        ),
        (None, Some(_)) => eyre::bail!(
            "timing profile of board `{}` states costs for the tasks of RMW backend `{}`, \
             which states no tasks of its own",
            timing.map_or("", |t| t.board.as_str()),
            rmw.unwrap_or_default()
        ),
        (tasks, None) => tasks,
    };
    // GitHub #6767 -- and what a write under its socket-writing lock does on
    // the board, applied to both. It needs the backend's locks and tasks to
    // apply to: stated without them, it bounds nothing and stops the build.
    let rmw_write = rmw
        .zip(timing)
        .and_then(|(name, t)| t.rmw.as_ref()?.get(name))
        .and_then(|f| f.write.clone());
    let (rmw_locks, rmw_tasks) = match (&rmw_write, rmw_locks, rmw_tasks) {
        (Some(w), Some(locks), Some(tasks)) => {
            let (l, t) = nros_orchestration_ir::rta::BackendTaskFact::with_board_write(
                &locks,
                &tasks,
                w,
                timing.and_then(TimingProfile::measured_run),
            )
            .map_err(|e| {
                eyre::eyre!(
                    "timing profile of board `{}`, `rmw.{}.write`: {e}",
                    timing.map_or("", |t| t.board.as_str()),
                    rmw.unwrap_or_default()
                )
            })?;
            (Some(l), Some(t))
        }
        (Some(_), _, _) => eyre::bail!(
            "timing profile of board `{}` states `rmw.{}.write`, but the backend does not \
             state both its locks and its tasks, so the write has nothing to bound",
            timing.map_or("", |t| t.board.as_str()),
            rmw.unwrap_or_default()
        ),
        (None, locks, tasks) => (locks, tasks),
    };
    Ok(ImageFacts {
        timing: timing.cloned(),
        wcet: wcet.map(|(_, p)| p.clone()),
        wcet_profile: wcet.map(|(name, _)| name.to_string()),
        clocks,
        rmw_locks,
        rmw_tasks,
        rmw_write,
        startup: nros_orchestration_ir::horizons::StartupFacts {
            session_us,
            discovery_us,
            lifecycle_activation_us,
        },
        // GitHub #7573.
        deadline_detection: deadline_detection_with(rmw, |name| {
            rmws.resolve(name)
                .ok()?
                .states_fact(DEADLINE_ANCHORED_AT_ARRIVAL)
        }),
        ..image_facts_with(rmw, |name| {
            rmws.resolve(name).ok()?.states_fact(ARRIVAL_WAITS_A_PASS)
        })
    })
}

// GitHub #7573.
/// How the image's executor detects a missed QoS deadline, from the backend's
/// `[rmw.facts] deadline_anchored_at_arrival` (`lookup`): the executor keeps
/// the deadline either way, and the backend states only where it restarts.
/// `None` when the image's RMW is unknown or does not state it, which the
/// analysis reports as an unstated premise.
pub fn deadline_detection_with(
    rmw: Option<&str>,
    lookup: impl Fn(&str) -> Option<bool>,
) -> Option<nros_orchestration_ir::image_facts::DeadlineDetection> {
    use nros_orchestration_ir::image_facts::{DeadlineAnchor, DeadlineDetection};
    let at_arrival = rmw.filter(|r| !r.is_empty()).and_then(lookup)?;
    Some(DeadlineDetection {
        anchor: if at_arrival {
            DeadlineAnchor::Arrival
        } else {
            DeadlineAnchor::Take
        },
    })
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
            Some((k, executor_pass(r.executor.as_ref()?)))
        })
        .collect()
}

/// The pass facts one sidecar's executor settings state. One conversion for
/// the road and for a test that states the settings itself.
#[must_use]
pub fn executor_pass(
    seen: &crate::orchestration::source_metadata::ExecutorSettings,
) -> nros_orchestration_ir::rta::ExecutorPass {
    use crate::orchestration::source_metadata::{ExecutorSemanticsSeen, ExecutorTriggerSeen};
    nros_orchestration_ir::rta::ExecutorPass {
        logical_execution_time: seen.semantics == ExecutorSemanticsSeen::LogicalExecutionTime,
        narrow_trigger: seen.trigger == ExecutorTriggerSeen::Narrow,
        // A component reaches only the executor its nodes are handed, unless
        // its code opens one of its own; the probe counts that open rather
        // than trust the API to forbid it.
        opens_own_executor: !seen.whole_program && seen.opened,
        // GitHub #7140 -- a wake source the code registered runs its
        // next-deadline function in every pass.
        registers_wake_source: seen.registers_wake_source,
        // GitHub #6820 -- the executor states how it holds its lock across the
        // tail. Whether a release hands the lock over is the port's, applied
        // where the board is known, so it starts at none here.
        pass_tail: seen
            .pass_tail
            .map(|tail| nros_orchestration_ir::rta::PassTail {
                tail,
                handoff: nros_orchestration_ir::rta::Handoff::None,
            }),
        // GitHub #6832 -- the executor's wake sources, as the runtime the
        // probe linked states them.
        pass_wake: seen.wake.as_ref().map(|w| w.pass_wake()),
        // GitHub #6820 -- an image fact the road sets, never the probe's.
        measure_whole_tail: false,
        executor_capacity: None,
    }
}

/// [`executor_facts`] over the fresh sidecars of the workspace at `ws_root`.
/// `None` when they cannot be read at all.
///
/// GitHub #7683 -- workspace scope: a component whose launch variants differ
/// in structure yields one row per variant, and [`executor_facts`] attributes
/// none of them (absent states nothing), so no variant's settings stand for
/// another's. An image's own road uses [`executor_facts_for`].
pub fn executor_facts_in(
    ws_root: &std::path::Path,
    nano_ros: Option<&std::path::Path>,
) -> Option<std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass>> {
    executor_facts_for(ws_root, nano_ros, None)
}

/// GitHub #7683 -- [`executor_facts_in`] for the image `model` resolves: each
/// component read from the launch variant its instances in `model` resolve to.
pub fn executor_facts_for(
    ws_root: &std::path::Path,
    nano_ros: Option<&std::path::Path>,
    model: Option<&ros_launch_manifest_model::SystemModel>,
) -> Option<std::collections::BTreeMap<String, nros_orchestration_ir::rta::ExecutorPass>> {
    let (rows, _, _, _) =
        crate::orchestration::metadata_refresh::probe_rows_and_stale_for(ws_root, nano_ros, model)
            .ok()?;
    Some(executor_facts(&rows))
}

// GitHub #6852.
/// The knob rows `image`'s build reads, as its roads compose them: its
/// board's `[knobs]` under its own `[image.<id>.knobs]` and `env`
/// ([`crate::cmd::leaf_settings::image_block_layers_over`]), by env
/// spelling. No board: the image's rows alone, as its build has. `None` when
/// a rung cannot be read: the image is not in `sys`, its board is not in
/// `catalog`, or a row is refused (the build refuses it too).
pub fn image_knob_rows(
    sys: &SystemToml,
    image_id: &str,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: Option<&crate::orchestration::board_descriptor::BoardCatalog>,
) -> Option<std::collections::BTreeMap<String, String>> {
    use crate::cmd::leaf_settings::{BoardPackages, BoardRung, BoardRungCarries};
    let mut image = sys.image_for(image_id)?;
    // GitHub #6895 -- under the image's own knobs, its board's
    // `[board_config]` ones, as `nros build` folds them.
    let site = crate::cmd::board_facts::site_image_knobs(
        &sys.board_config,
        catalog,
        image.board.as_deref(),
        Some(&sys.resolved_rmw(Some(image_id), None)),
        &bringup_dir.join("system.toml").display().to_string(),
    )
    .ok()?;
    for (k, v) in site {
        image.knobs.0.entry(k).or_insert(v);
    }
    let pkg = crate::knob_catalog::load_written_for(bringup_dir);
    let rung = match image.board.as_deref() {
        None => BoardRung::new(),
        Some(board) => {
            let descriptor = crate::cmd::board_facts::resolve_board(catalog?, board)?;
            let linked = crate::knob_catalog::linked_owners(
                image.rmw.as_deref(),
                Some(board),
                Some(descriptor.platform.kebab()),
                nano_ros_root,
            );
            crate::cmd::leaf_settings::board_rung_of(
                descriptor,
                nano_ros_root,
                board,
                // Every key the board states: the knob may reach the build
                // by `NROS_BOARD_TOML` rather than these rows.
                BoardRungCarries::Every,
                BoardPackages {
                    catalog: pkg.as_ref(),
                    linked: &linked,
                },
            )
            .ok()?
        }
    };
    crate::cmd::leaf_settings::image_block_layers_over(Some(image_id), &image, &rung, pkg.as_ref())
        .ok()
}

// GitHub #6852.
/// A registry knob's value on a build, by its key (`zenoh.multi_thread`),
/// through the ladder: the environment (`env`, given the knob's env
/// spelling), then `rows` ([`image_knob_rows`]), then the registry's own
/// unconditional default. A bool reads 1 or 0. `None` when no rung states
/// it, the rows are unknown, or the value is not a number.
pub fn knob_value(
    key: &str,
    rows: Option<&std::collections::BTreeMap<String, String>>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<f64> {
    let row = nros_zephyr_build::knob_by_image_key(key)?;
    let default = || match row.default {
        nros_zephyr_build::KnobDefault::Kconfig([only]) if only.when.is_none() => {
            Some(only.value.to_string())
        }
        _ => None,
    };
    let stated = match env(row.env) {
        Some(v) => v,
        None => match rows?.get(row.env) {
            Some(v) => v.clone(),
            None => default()?,
        },
    };
    // A number is its value; a switch spelling reads by the registry's one
    // table (`knob_switch`), the one a build script reads it by.
    match stated.trim().parse::<f64>() {
        Ok(v) => Some(v),
        Err(_) => nros_zephyr_build::knob_switch(&stated).map(|on| if on { 1.0 } else { 0.0 }),
    }
}

// GitHub #6820.
/// Whether `image_id` is built for measurement with the knob
/// `executor.measure_whole_tail`, read over its knob rows
/// ([`image_knob_rows`]) and the environment. The system's answer
/// (`image_id` naming no image) reads the environment alone, as its build
/// does. Rows that cannot be read count as not stated.
pub fn measure_whole_tail_on(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> bool {
    let rows = match image_id.filter(|id| sys.image.contains_key(*id)) {
        Some(id) => image_knob_rows(sys, id, bringup_dir, nano_ros_root, Some(catalog)),
        None => Some(Default::default()),
    };
    let env = |e: &str| nros_zephyr_build::knob(e).stated_str();
    knob_value("executor.measure_whole_tail", rows.as_ref(), &env).is_some_and(|v| v != 0.0)
}

// GitHub #7802.
/// The executor capacity `image_id` states with the knob `executor.max_cbs`,
/// read as [`measure_whole_tail_on`] reads its knob. `None` when it derives
/// the capacity (`-1`, the default) or the value is not a positive count.
pub fn executor_capacity_on(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> Option<u64> {
    let rows = match image_id.filter(|id| sys.image.contains_key(*id)) {
        Some(id) => image_knob_rows(sys, id, bringup_dir, nano_ros_root, Some(catalog)),
        None => Some(Default::default()),
    };
    let env = |e: &str| nros_zephyr_build::knob(e).stated_str();
    let v = knob_value("executor.max_cbs", rows.as_ref(), &env)?;
    (v >= 1.0 && v.fract() == 0.0).then_some(v as u64)
}

// GitHub #7802.
/// [`executor_capacity_on`] for a road that holds no board catalog, loaded as
/// [`measure_whole_tail_for_image`] loads it.
pub fn executor_capacity_for_image(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<u64> {
    use crate::orchestration::{board_descriptor::BoardCatalog, sched_task_resolver};
    let catalog = match sched_task_resolver::target_board_id(sys, image_id) {
        None => BoardCatalog::default(),
        Some(_) => nano_ros_root
            .and_then(|r| crate::cmd::board::catalog_for_dir(r, bringup_dir).ok())
            .unwrap_or_default(),
    };
    executor_capacity_on(sys, image_id, bringup_dir, nano_ros_root, &catalog)
}

// GitHub #6820.
/// [`measure_whole_tail_on`] for a road that holds no board catalog: the
/// catalog is loaded as [`transport_for_image`] loads it.
pub fn measure_whole_tail_for_image(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> bool {
    use crate::orchestration::{board_descriptor::BoardCatalog, sched_task_resolver};
    let catalog = match sched_task_resolver::target_board_id(sys, image_id) {
        None => BoardCatalog::default(),
        Some(_) => nano_ros_root
            .and_then(|r| crate::cmd::board::catalog_for_dir(r, bringup_dir).ok())
            .unwrap_or_default(),
    };
    measure_whole_tail_on(sys, image_id, bringup_dir, nano_ros_root, &catalog)
}

// GitHub #7058.
/// The priority count `image_id`'s board states for its kernel
/// (`[board.sched] priorities`). `None` when the image names no board, or
/// the board states none.
pub fn board_priorities_on(
    sys: &SystemToml,
    image_id: Option<&str>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> Option<u16> {
    let (origin, board) =
        crate::orchestration::sched_task_resolver::target_board_id(sys, image_id)?;
    let d = crate::orchestration::image::resolve_board_id(catalog, &origin, &board).ok()?;
    Some(d.sched?.priorities?.get())
}

// GitHub #7058.
/// [`board_priorities_on`] for a road that holds no board catalog, loaded as
/// [`measure_whole_tail_for_image`] loads it.
pub fn board_priorities_for_image(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<u16> {
    let catalog = crate::cmd::board::catalog_for_dir(nano_ros_root?, bringup_dir).ok()?;
    board_priorities_on(sys, image_id, &catalog)
}

// GitHub #6307.
/// How many cores `image_id`'s board says one image's kernel schedules
/// (`[board.sched] cores`). `None` when the image names no board, or the
/// board states none.
pub fn board_cores_on(
    sys: &SystemToml,
    image_id: Option<&str>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> Option<nros_orchestration_ir::cores::BoardCores> {
    use crate::orchestration::board_descriptor::CoreCount;
    use nros_orchestration_ir::cores::BoardCores;
    let (origin, board) =
        crate::orchestration::sched_task_resolver::target_board_id(sys, image_id)?;
    let d = crate::orchestration::image::resolve_board_id(catalog, &origin, &board).ok()?;
    Some(match d.sched?.cores? {
        CoreCount::Count(n) => BoardCores::Count(n.get()),
        CoreCount::Host => BoardCores::Host,
    })
}

// GitHub #6307.
/// [`board_cores_on`] for a road that holds no board catalog, loaded as
/// [`board_priorities_for_image`] loads it.
pub fn board_cores_for_image(
    sys: &SystemToml,
    image_id: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<nros_orchestration_ir::cores::BoardCores> {
    let catalog = crate::cmd::board::catalog_for_dir(nano_ros_root?, bringup_dir).ok()?;
    board_cores_on(sys, image_id, &catalog)
}

// GitHub #6852.
/// Who reads the image's RMW sessions on its build: the backend's
/// `[[rmw.realtime.rx]]` server rows read with the image's platform port
/// (`platform.<port>`) and its knobs ([`knob_value`] over `rows`). A task
/// of the backend's own, or the executor's caller with the cost of one drain
/// and the board fact that would state it. A board fact's cost is left for
/// the image's timing profile, which the analysis reads it from
/// (`ImageFacts::session_drive_costed`), so it is unstated here. `None` when the RMW, its profile or the platform is not
/// known, which the analysis reads as the caller with the cost unstated.
pub fn session_drive(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
    platform: Option<&str>,
    rows: Option<&std::collections::BTreeMap<String, String>>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<nros_orchestration_ir::rta::SessionDrive> {
    let platform = platform?;
    let backend = rmws.resolve(rmw.filter(|r| !r.is_empty())?).ok()?;
    let fact = |f: &str| {
        if let Some(port) = f.strip_prefix("platform.") {
            return Some(if port == platform { 1.0 } else { 0.0 });
        }
        knob_value(f.strip_prefix("knob.")?, rows, env)
    };
    backend.session_drive(&fact, &|_board_fact| None)
}

/// [`session_drive`] with the environment rung read through the one ladder
/// (`nros_zephyr_build::knob`).
pub fn session_drive_of_build(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
    platform: Option<&str>,
    rows: Option<&std::collections::BTreeMap<String, String>>,
) -> Option<nros_orchestration_ir::rta::SessionDrive> {
    session_drive(rmws, rmw, platform, rows, &|env| {
        nros_zephyr_build::knob(env).stated_str()
    })
}

// GitHub #6852.
/// [`session_drive_of_build`] for `image_id` (`None`: the system's answer),
/// for a road that has not resolved the image's platform: it is resolved
/// here as `codegen-system` resolves it (the image's board's platform; no
/// board, the host's). `None` when the board catalog, the platform or the
/// knob rows cannot be read.
pub fn session_drive_for_image(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    sys: &SystemToml,
    image_id: Option<&str>,
    rmw: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<nros_orchestration_ir::rta::SessionDrive> {
    use crate::orchestration::{board_descriptor::BoardCatalog, sched_task_resolver};
    let catalog = match sched_task_resolver::target_board_id(sys, image_id) {
        None => BoardCatalog::default(),
        Some(_) => crate::cmd::board::catalog_for_dir(nano_ros_root?, bringup_dir).ok()?,
    };
    let platform = sched_task_resolver::derive_target_platform(sys, image_id, &catalog).ok()?;
    session_drive_on(
        rmws,
        sys,
        image_id,
        rmw,
        platform.kebab(),
        bringup_dir,
        nano_ros_root,
        &catalog,
    )
}

// GitHub #6852.
/// [`session_drive_of_build`] for `image_id` on `platform`, its knob rows
/// read over `catalog` ([`image_knob_rows`]); the system's answer
/// (`image_id` naming no image) reads none, as its build does.
#[allow(clippy::too_many_arguments)]
pub fn session_drive_on(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    sys: &SystemToml,
    image_id: Option<&str>,
    rmw: Option<&str>,
    platform: &str,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> Option<nros_orchestration_ir::rta::SessionDrive> {
    let rows = match image_id.filter(|id| sys.image.contains_key(*id)) {
        Some(id) => image_knob_rows(sys, id, bringup_dir, nano_ros_root, Some(catalog))?,
        None => Default::default(),
    };
    let mut drive = session_drive_of_build(rmws, rmw, Some(platform), Some(&rows));
    // GitHub #6861 -- the image's one RMW session and the link it uses; the
    // system's answer names no session, and its drain says so.
    if let Some(nros_orchestration_ir::rta::SessionDrive::Caller { fact, sessions, .. }) =
        &mut drive
        && let Some(id) = image_id.filter(|id| sys.image.contains_key(*id))
    {
        let min_message_bytes = rmw
            .filter(|r| !r.is_empty())
            .and_then(|r| rmws.resolve(r).ok())
            .and_then(|b| b.realtime.as_ref().and_then(|p| p.min_message_bytes));
        sessions.push(image_session_link(
            sys,
            id,
            fact,
            min_message_bytes,
            bringup_dir,
            nano_ros_root,
            catalog,
        ));
    }
    drive
}

// GitHub #6597.
/// The link stage of a remote hop into an image that dials `locator`. No
/// hop stage models a shared medium's busy period yet, and no board states
/// the other flows or background traffic on a link, so it is always a gap,
/// named for the link the locator selects.
pub fn remote_link_stage(locator: Option<&str>) -> nros_orchestration_ir::guard_hops::HopStage {
    let scheme = locator.and_then(|l| l.split_once('/')).map(|(s, _)| s);
    let why = match (locator, scheme) {
        (None, _) => {
            "the image states no locator, so the link a sample crosses is unknown".to_string()
        }
        (Some(l), Some("tcp" | "udp")) => format!(
            "locator `{l}` is an IP link on a shared medium: no hop stage bounds its busy \
             period, and the other flows and background traffic on it are unstated"
        ),
        (Some(l), Some("serial")) => format!(
            "locator `{l}` is a serial link: its rate and the other flows on it are unstated"
        ),
        (Some(l), _) => format!("locator `{l}` names no link class"),
    };
    nros_orchestration_ir::guard_hops::HopStage::Unstated {
        component: "link".to_string(),
        missing: vec![why],
    }
}

// GitHub #6597.
/// What the image's RMW states about a sample's hop on this build
/// ([`nros_orchestration_ir::guard_hops::TransportFacts`]), from the
/// backend's `[rmw.realtime]` profile:
///
/// - `local`: its `local` components, read with the image's platform port
///   and knobs (`fact`, as [`session_drive`] reads them);
/// - `remote`: the sender's `tx` components, read with no fact of the
///   sender's build (it is another image, or outside), so a component that
///   needs one names it; then the one link ([`remote_link_stage`]); then this
///   image's `rx` components;
/// - `message_bytes`: empty, so each message's size is a gap. Only a remote
///   hop's fragment reads it, and that hop is a gap at its link today.
///
/// `None` when the RMW or its profile is not known, which leaves every hop a
/// gap that says the road states no transport facts.
pub fn transport_facts(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
    fact: &dyn Fn(&str) -> Option<f64>,
    locator: Option<&str>,
) -> Option<nros_orchestration_ir::guard_hops::TransportFacts> {
    use cargo_nano_ros::transport_profile::hop_stages;
    use nros_orchestration_ir::guard_hops::TransportFacts;
    let backend = rmws.resolve(rmw.filter(|r| !r.is_empty())?).ok()?;
    let p = backend.realtime.as_ref()?;
    let sender = |_: &str| None;
    let mut remote = hop_stages(&p.tx, &sender, "the sender's", &mut || None);
    remote.push(remote_link_stage(locator));
    remote.extend(hop_stages(&p.rx, fact, "", &mut || None));
    Some(TransportFacts {
        local: hop_stages(&p.local, fact, "", &mut || None),
        remote,
        message_bytes: Default::default(),
    })
}

// GitHub #6597.
/// [`transport_facts`] for `image_id` on `platform`: its knob rows read over
/// `catalog` as [`session_drive_on`] reads them, and its locator (image >
/// system). The system's answer (`image_id` naming no image) reads no rows.
#[allow(clippy::too_many_arguments)]
pub fn transport_on(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    sys: &SystemToml,
    image_id: Option<&str>,
    rmw: Option<&str>,
    platform: &str,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> Option<nros_orchestration_ir::guard_hops::TransportFacts> {
    let image = image_id.filter(|id| sys.image.contains_key(*id));
    let rows = match image {
        Some(id) => image_knob_rows(sys, id, bringup_dir, nano_ros_root, Some(catalog))?,
        None => Default::default(),
    };
    let env = |e: &str| nros_zephyr_build::knob(e).stated_str();
    let fact = |f: &str| {
        if let Some(port) = f.strip_prefix("platform.") {
            return Some(if port == platform { 1.0 } else { 0.0 });
        }
        knob_value(f.strip_prefix("knob.")?, Some(&rows), &env)
    };
    let locator = image
        .and_then(|id| sys.image_for(id))
        .and_then(|i| i.locator)
        .or_else(|| sys.system.locator.clone());
    transport_facts(rmws, rmw, &fact, locator.as_deref())
}

// GitHub #6597.
/// [`transport_on`] for a road that has not resolved the image's platform,
/// resolved as [`session_drive_for_image`] resolves it.
pub fn transport_for_image(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    sys: &SystemToml,
    image_id: Option<&str>,
    rmw: Option<&str>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
) -> Option<nros_orchestration_ir::guard_hops::TransportFacts> {
    use crate::orchestration::{board_descriptor::BoardCatalog, sched_task_resolver};
    let catalog = match sched_task_resolver::target_board_id(sys, image_id) {
        None => BoardCatalog::default(),
        Some(_) => crate::cmd::board::catalog_for_dir(nano_ros_root?, bringup_dir).ok()?,
    };
    let platform = sched_task_resolver::derive_target_platform(sys, image_id, &catalog).ok()?;
    transport_on(
        rmws,
        sys,
        image_id,
        rmw,
        platform.kebab(),
        bringup_dir,
        nano_ros_root,
        &catalog,
    )
}

// GitHub #6861.
/// The board's `[net.<iface>]` tables (its `nros-net.toml`), or why they are
/// not known: the board does not resolve, its descriptor is not found, the
/// file is absent, unreadable or does not parse. The reason is a sentence
/// the drain's gap quotes.
pub type NetTables =
    Result<std::collections::BTreeMap<String, nros_orchestration_ir::net_link::NetTable>, String>;

// GitHub #6861.
/// What [`session_link`] reads for one session.
pub struct SessionInputs<'a> {
    /// The session, as the image names it.
    pub session: &'a str,
    /// The board fact that states one `drive_io` of it.
    pub fact: &'a str,
    /// The locator the session dials (image > system), if stated.
    pub locator: Option<&'a str>,
    /// The image's resolved interfaces, by name, or why its network does not
    /// resolve.
    pub interfaces: Result<&'a [String], &'a str>,
    /// The image's board, or `None` when no board resolves; a reason then
    /// names the image.
    pub board: Option<&'a str>,
    /// The board's tables ([`NetTables`]).
    pub tables: &'a NetTables,
    /// The least IP bytes a frame of a link class (`stream`, `datagram`)
    /// takes for a payload: its link profile's `overhead.min`, or why the
    /// road cannot evaluate it.
    pub overhead_min: &'a dyn Fn(&str, u64) -> Result<u64, String>,
    /// The backend's smallest transport message (`[rmw.realtime]
    /// min_message_bytes`).
    pub min_message_bytes: Option<u64>,
}

// GitHub #6861 (the rulings in its issue comment 7764808096).
/// One RMW session's link and its least frame distance, or why it has none.
///
/// The link is the interface the session's locator reaches: the image's one
/// resolved interface. With several, or none, the interface is never guessed;
/// the session names its locator instead. Its table is the board's
/// `[net.<iface>]`. The smallest frame depends on the link's class, from the
/// locator's scheme: on a datagram link (`udp`) each of the backend's
/// smallest transport messages is one datagram; on a stream link (`tcp`) a
/// message may arrive split, and every segment can wake the drain, so the
/// worst is a 1-byte segment, whatever the backend sends. A serial link has
/// no table yet.
#[must_use]
pub fn session_link(i: &SessionInputs<'_>) -> nros_orchestration_ir::rta::SessionLink {
    let link = |gap: Result<u64, String>| nros_orchestration_ir::rta::SessionLink {
        session: i.session.to_string(),
        fact: i.fact.to_string(),
        min_frame_gap_us: gap.as_ref().ok().copied(),
        unknown: gap.err(),
    };
    link((|| {
        let locator = i
            .locator
            .ok_or("the image states no `locator`, so the link its session uses is not known")?;
        let (class, payload) = match locator.split_once('/').map(|(s, _)| s) {
            Some("tcp") => ("stream", 1),
            Some("udp") => (
                "datagram",
                i.min_message_bytes.ok_or(
                    "its backend states no `[rmw.realtime] min_message_bytes`, the smallest \
                     datagram that wakes the drain",
                )?,
            ),
            Some("serial") => {
                return Err(format!(
                    "locator `{locator}` is a serial link, and no serial link states its rate yet"
                ));
            }
            _ => {
                return Err(format!(
                    "the link class of locator `{locator}` is not known"
                ));
            }
        };
        let iface = match i.interfaces {
            Err(e) => {
                return Err(format!(
                    "the image's network does not resolve ({e}), so the link locator \
                     `{locator}` reaches is not known"
                ));
            }
            Ok([one]) => one,
            Ok([]) => {
                return Err(format!(
                    "the image resolves no interface, so the link locator `{locator}` reaches \
                     is not known"
                ));
            }
            Ok(_) => {
                return Err(format!(
                    "the image resolves several interfaces, and which one locator `{locator}` \
                     reaches is not known"
                ));
            }
        };
        let tables = i.tables.as_ref().map_err(|why| {
            format!("{why}, so the rate of `[net.{iface}]`, the link locator `{locator}` reaches, is not known")
        })?;
        let table = tables.get(iface).ok_or_else(|| {
            format!(
                "board `{}` states no `[net.{iface}]` in its `nros-net.toml`, the rate of the \
                 link locator `{locator}` reaches",
                i.board.unwrap_or("?")
            )
        })?;
        let ip = (i.overhead_min)(class, payload)?;
        Ok(table.min_frame_gap_us(ip))
    })())
}

// GitHub #6861.
/// The in-tree link profile of an IP link class (`stream`, `datagram`): the
/// one place its location is spelled.
#[must_use]
pub fn link_profile_path(nano_ros_root: &std::path::Path, class: &str) -> std::path::PathBuf {
    nano_ros_root
        .join("packages/drivers/net/links")
        .join(class)
        .join("nros-link.toml")
}

/// The board's `nros-net.toml` tables for `image_id`, or the sentence that
/// says which step failed.
fn board_net_tables(
    img: Option<&crate::orchestration::cargo_metadata_schema::ImageBlock>,
    image_id: &str,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> NetTables {
    let img = img.ok_or_else(|| format!("image `{image_id}` does not resolve"))?;
    let Some(board) = img.board.as_deref() else {
        return Err(format!("image `{image_id}` names no board"));
    };
    let d = crate::orchestration::image::resolve_image_board(catalog, image_id, img)
        .map_err(|e| format!("board `{board}`'s descriptor is not found: {e}"))?;
    let file = crate::cmd::build::board_descriptor_file(d, nano_ros_root)
        .and_then(|f| Some(f.parent()?.join("nros-net.toml")))
        .ok_or_else(|| format!("board `{board}`'s descriptor has no path in this checkout"))?;
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "board `{board}` has no `nros-net.toml` beside its descriptor"
            ));
        }
        Err(e) => {
            return Err(format!(
                "board `{board}`'s `nros-net.toml` cannot be read: {e}"
            ));
        }
    };
    nros_orchestration_ir::net_link::parse_net_tables(&text)
        .map_err(|e| format!("board `{board}`'s `nros-net.toml` does not parse: {e}"))
}

/// The least IP bytes of a `class` frame carrying `payload`: the in-tree
/// link profile's `overhead.min` at that payload, or why the road cannot
/// evaluate it.
fn link_overhead_min(
    nano_ros_root: Option<&std::path::Path>,
    class: &str,
    payload: u64,
) -> Result<u64, String> {
    let root = nano_ros_root.ok_or_else(|| {
        format!("no nano-ros checkout is known, so the `{class}` link profile is not read")
    })?;
    let path = link_profile_path(root, class);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("the `{class}` link profile cannot be read: {e}"))?;
    let link =
        cargo_nano_ros::transport_profile::parse_link_profile(&text, &path.display().to_string())?;
    let min = link
        .overhead
        .and_then(|o| o.min)
        .ok_or_else(|| format!("the `{class}` link profile states no `overhead.min`"))?;
    let cargo_nano_ros::transport_profile::Param::Expr(e) = min else {
        return Err(format!(
            "the `{class}` link profile's `overhead.min` is not an expression over \
             `frame.payload`, so the road cannot evaluate it"
        ));
    };
    #[allow(clippy::cast_precision_loss)]
    let v = e
        .value(&|k| (k == "frame.payload").then_some(payload as f64))
        .map_err(|_| {
            format!(
                "the `{class}` link profile's `overhead.min` reads a fact other than \
                 `frame.payload`, so the road cannot evaluate it"
            )
        })?;
    if !(v.is_finite() && v >= 0.0) {
        return Err(format!(
            "the `{class}` link profile's `overhead.min` is not a size"
        ));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(v.ceil() as u64)
}

/// [`session_link`] for `image_id`'s one RMW session, its inputs read here:
/// the locator (image > system), the image's resolved network, its board's
/// `nros-net.toml` beside the descriptor the catalog resolves, and the link
/// profiles in this checkout.
fn image_session_link(
    sys: &SystemToml,
    image_id: &str,
    fact: &str,
    min_message_bytes: Option<u64>,
    bringup_dir: &std::path::Path,
    nano_ros_root: Option<&std::path::Path>,
    catalog: &crate::orchestration::board_descriptor::BoardCatalog,
) -> nros_orchestration_ir::rta::SessionLink {
    let img = sys
        .resolved_images()
        .into_iter()
        .find(|(id, _)| id == image_id)
        .map(|(_, img)| img);
    let locator = img
        .as_ref()
        .and_then(|i| i.locator.clone())
        .or_else(|| sys.system.locator.clone());
    let interfaces: Result<Vec<String>, String> =
        crate::cmd::build::workspace_image_net(catalog, bringup_dir, image_id, nano_ros_root)
            .map(|n| {
                n.map(|n| n.interfaces.into_iter().map(|i| i.name).collect())
                    .unwrap_or_default()
            })
            .map_err(|e| e.to_string());
    let tables = board_net_tables(img.as_ref(), image_id, nano_ros_root, catalog);
    session_link(&SessionInputs {
        session: image_id,
        fact,
        locator: locator.as_deref(),
        interfaces: interfaces.as_deref().map_err(String::as_str),
        board: img.as_ref().and_then(|i| i.board.as_deref()),
        tables: &tables,
        overhead_min: &|class, payload| link_overhead_min(nano_ros_root, class, payload),
        min_message_bytes,
    })
}

/// [`image_facts`] with the fact lookup injected, for tests.
pub fn image_facts_with(
    rmw: Option<&str>,
    arrival_waits_a_pass: impl Fn(&str) -> Option<bool>,
) -> ImageFacts {
    ImageFacts {
        arrival_waits_a_pass: rmw.filter(|r| !r.is_empty()).and_then(arrival_waits_a_pass),
        // GitHub #7573: `image_facts` sets it ([`deadline_detection_with`]).
        deadline_detection: None,
        timing: None,
        wcet: None,
        wcet_profile: None,
        clocks: Default::default(),
        startup: Default::default(),
        rmw_locks: None,
        rmw_tasks: None,
        // GitHub #6852: each road sets it ([`session_drive`]), with the
        // image's platform and knobs this constructor is not handed.
        session_drive: None,
        // GitHub #6597: each road sets it ([`transport_on`]), with the
        // image's platform and knobs this constructor is not handed.
        transport: None,
        executors: None,
        rmw_write: None,
        // GitHub #6820: each road sets it ([`measure_whole_tail_on`]), with
        // the image's knobs this constructor is not handed.
        measure_whole_tail: false,
        executor_capacity: None,
        // GitHub #6307: each road sets it ([`board_cores_on`]), with the
        // image's board this constructor is not handed.
        board_cores: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GitHub #6820 -- 142's review: the analysis reads the measurement switch
    // as nros-node's build script does, on every spelling the registry takes.
    #[test]
    fn the_measurement_switch_reads_as_the_build_script_reads_it() {
        let rows = |v: &str| {
            std::collections::BTreeMap::from([(
                "NROS_EXECUTOR_MEASURE_WHOLE_TAIL".to_string(),
                v.to_string(),
            )])
        };
        let none = |_: &str| None;
        for v in [
            "0", "false", "FALSE", "off", "OFF", "n", "N", "1", "true", "on", "y", "Y",
        ] {
            let analysis = knob_value("executor.measure_whole_tail", Some(&rows(v)), &none)
                .is_some_and(|x| x != 0.0);
            let build = nros_zephyr_build::knob_switch(v).unwrap_or(false);
            assert_eq!(analysis, build, "{v:?}");
        }
    }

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
                registers_wake_source: false,
                wake: None,
                pass_tail: None,
            })
        };
        // GitHub #6832 -- the executor's wake sources, in the recorder's
        // shape (schema v11), are carried as they are.
        let wake: crate::orchestration::source_metadata::SourceWake = serde_json::from_str(
            r#"{"complete":true,"sources":[{"name":"caller budget","on":"every",
            "effect":"turn","period_us":10000,"call_site":"spin_once"},
            {"name":"monitor window","on":"boot","effect":"turn",
            "per_row":"monitor_window","call_site":"spin_once"}]}"#,
        )
        .expect("the recorder's shape parses");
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
                    registers_wake_source: false,
                    wake: Some(wake.clone()),
                    pass_tail: None,
                }),
            ),
            // GitHub #7140 -- a registration that registered a wake source.
            row(
                "demo",
                "waker",
                Some(ExecutorSettings {
                    whole_program: false,
                    opened: false,
                    semantics: Sem::Standard,
                    trigger: Trig::Any,
                    registers_wake_source: true,
                    wake: None,
                    pass_tail: None,
                }),
            ),
            // GitHub #6820 -- the executor's statement of its pass tail, which
            // carries no handoff: that is the port's.
            row(
                "demo",
                "pieces",
                Some(ExecutorSettings {
                    whole_program: false,
                    opened: false,
                    semantics: Sem::Standard,
                    trigger: Trig::Any,
                    registers_wake_source: false,
                    wake: None,
                    pass_tail: Some(nros_orchestration_ir::rta::TailLock::PerPiece),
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
                        registers_wake_source: false,
                        pass_tail: None,
                        pass_wake: None,
                        measure_whole_tail: false,
                        executor_capacity: None,
                    }
                ),
                (
                    "demo/own".to_string(),
                    ExecutorPass {
                        opens_own_executor: true,
                        pass_wake: Some(wake.pass_wake()),
                        ..ExecutorPass::default()
                    },
                ),
                ("demo/talker".to_string(), ExecutorPass::default()),
                (
                    "demo/pieces".to_string(),
                    ExecutorPass {
                        pass_tail: Some(nros_orchestration_ir::rta::PassTail {
                            tail: nros_orchestration_ir::rta::TailLock::PerPiece,
                            handoff: nros_orchestration_ir::rta::Handoff::None,
                        }),
                        ..ExecutorPass::default()
                    },
                ),
                (
                    "demo/waker".to_string(),
                    ExecutorPass {
                        registers_wake_source: true,
                        ..ExecutorPass::default()
                    },
                ),
            ]
            .into()
        );
    }

    /// GitHub #7573 -- the anchor follows the backend's fact; an unknown RMW
    /// or an unstated fact is no detection, never either anchor.
    #[test]
    fn the_deadline_anchor_follows_the_backend_fact() {
        use nros_orchestration_ir::image_facts::{DeadlineAnchor, DeadlineDetection};
        assert_eq!(
            deadline_detection_with(Some("zenoh"), |_| Some(false)),
            Some(DeadlineDetection {
                anchor: DeadlineAnchor::Take
            })
        );
        assert_eq!(
            deadline_detection_with(Some("acme"), |_| Some(true)),
            Some(DeadlineDetection {
                anchor: DeadlineAnchor::Arrival
            })
        );
        assert_eq!(deadline_detection_with(Some("acme"), |_| None), None);
        assert_eq!(deadline_detection_with(None, |_| Some(false)), None);
        assert_eq!(deadline_detection_with(Some(""), |_| Some(false)), None);
    }

    /// GitHub #7573 -- every in-tree backend states where its deadline
    /// restarts, and none claims an arrival anchor yet (no backend stamps
    /// arrivals on the executor's monotonic clock).
    #[test]
    fn every_in_tree_backend_states_a_take_anchor() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for rmw in ["zenoh", "xrce", "cyclonedds", "uorb"] {
            let p = root.join(format!("packages/rmw/{rmw}/nros-rmw-{rmw}/nros-rmw.toml"));
            let doc: toml::Value = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            assert_eq!(
                doc["rmw"]["facts"].get(DEADLINE_ANCHORED_AT_ARRIVAL),
                Some(&toml::Value::Boolean(false)),
                "{}",
                p.display()
            );
        }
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
                    .unwrap()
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
                let f =
                    image_facts(&idx, Some("zenoh"), None, p, Default::default(), None).unwrap();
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
        )
        .unwrap();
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
            image_facts(&idx, Some(rmw), None, None, Default::default(), None)
                .unwrap()
                .arrival_waits_a_pass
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
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), Some(1)).unwrap();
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
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), None).unwrap();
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
            image_facts(&idx, None, None, None, Default::default(), None)
                .unwrap()
                .rmw_locks,
            None
        );
    }

    // GitHub #6767 -- a board's write table bounds zenoh's `zp.tx`, and a
    // deferred one charges its retry holder.
    #[test]
    fn a_boards_write_table_bounds_zenohs_tx_lock_and_charges_the_retry_holder() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let profile = |write: &str| -> TimingProfile {
            toml::from_str(&format!(
                "board = \"mps2-an385\"\nsource = \"stated\"\n[rmw.zenoh.write]\n\
                 blocks = false\nc_us = 40\nevidence = \"declared\"\n{write}"
            ))
            .unwrap()
        };
        let facts = |p: &TimingProfile| {
            image_facts(&idx, Some("zenoh"), Some(p), None, Default::default(), None).unwrap()
        };
        let host = image_facts(&idx, Some("zenoh"), None, None, Default::default(), None).unwrap();
        let tx = |f: &ImageFacts| {
            f.rmw_locks
                .as_ref()
                .unwrap()
                .iter()
                .find(|l| l.name == "zp.tx")
                .cloned()
                .expect("zenoh states zp.tx")
        };
        assert!(tx(&host).io, "zenoh's own facts: a socket write under it");

        let dropped = facts(&profile("full_buffer = \"dropped\"\n"));
        assert!(!tx(&dropped).io);
        assert!(tx(&dropped).users.iter().all(|u| u.cs_us == 40));
        assert_eq!(dropped.rmw_tasks, host.rmw_tasks);
        assert!(dropped.rmw_write.is_some());

        let deferred = facts(&profile(
            "full_buffer = \"deferred\"\ndeferral_us = 500\nqueue = 4\nretry_holder = \"zpico_flush\"\n",
        ));
        let flush = |f: &ImageFacts| {
            f.rmw_tasks
                .as_ref()
                .unwrap()
                .iter()
                .find(|t| t.name == "zpico_flush")
                .cloned()
                .unwrap()
        };
        assert_eq!(
            flush(&deferred).work[0].c_us,
            flush(&host).work[0].c_us.map(|c| c + 4 * 40)
        );
        assert!(tx(&deferred).users.iter().any(|u| u.holder
            == nros_orchestration_ir::rta::Holder::Task {
                name: "zpico_flush".into()
            }));
    }

    // GitHub #6761 -- the board's measured costs replace zenoh's host ones
    // for the parts it names, and a part zenoh does not state stops the
    // build.
    #[test]
    fn a_boards_measured_task_costs_replace_the_backends_and_unknown_work_is_refused() {
        use nros_orchestration_ir::evidence::Evidence;
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let profile = |work: &str| -> TimingProfile {
            toml::from_str(&format!(
                "board = \"mps2-an385\"\nsource = \"measured\"\nrun = \"r1\"\n\
                 [conditions]\nrunner = \"hardware\"\ncommit = \"c0ffee\"\n\
                 build = \"release\"\nload = \"the suite alone\"\n\
                 [[rmw.zenoh.tasks]]\nname = \"zpico_exec\"\nevidence = \"measured\"\n\
                 work = [{work}]\n"
            ))
            .unwrap()
        };
        let p = profile("{ name = \"message\", c_us = 35 }");
        let f = image_facts(
            &idx,
            Some("zenoh"),
            Some(&p),
            None,
            Default::default(),
            None,
        )
        .unwrap();
        let tasks = f.rmw_tasks.expect("zenoh states its tasks");
        let exec = tasks.iter().find(|t| t.name == "zpico_exec").unwrap();
        let message = exec.work.iter().find(|w| w.name == "message").unwrap();
        assert_eq!(
            (message.c_us, message.evidence, message.run.as_deref()),
            (Some(35), Some(Evidence::Measured), Some("r1"))
        );
        // Its other parts are zenoh's own, so the task stays `declared`.
        assert_eq!(exec.charged_evidence(), Evidence::Declared);
        // `zpico_flush` is untouched.
        let flush = tasks.iter().find(|t| t.name == "zpico_flush").unwrap();
        assert_eq!(flush.work[0].evidence, None);

        let unknown = profile("{ name = \"rx\", c_us = 35 }");
        let err = image_facts(
            &idx,
            Some("zenoh"),
            Some(&unknown),
            None,
            Default::default(),
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("board `mps2-an385`")
                && err.contains("`rmw.zenoh`")
                && err.contains("`rx` work of backend task `zpico_exec`"),
            "{err}"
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
        let f = image_facts(&idx, Some("zenoh"), None, None, Default::default(), None).unwrap();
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
            image_facts(&idx, None, None, None, Default::default(), None)
                .unwrap()
                .rmw_tasks,
            None
        );
    }

    // GitHub #6852 -- a knob's value through the ladder: the environment,
    // then the image's rows, then the registry's default; rows that could
    // not be read state nothing below the environment.
    #[test]
    fn a_knob_is_read_env_first_then_the_rows_then_the_registry_default() {
        let rows = |v: &str| {
            std::collections::BTreeMap::from([(
                "NROS_ZENOH_MULTI_THREAD".to_string(),
                v.to_string(),
            )])
        };
        let no_env = |_: &str| None;
        let off_env = |_: &str| Some("0".to_string());
        let empty = std::collections::BTreeMap::new();
        assert_eq!(
            knob_value("zenoh.multi_thread", Some(&empty), &no_env),
            Some(1.0)
        );
        assert_eq!(
            knob_value("zenoh.multi_thread", Some(&rows("0")), &no_env),
            Some(0.0)
        );
        assert_eq!(
            knob_value("zenoh.multi_thread", Some(&rows("1")), &off_env),
            Some(0.0)
        );
        assert_eq!(knob_value("zenoh.multi_thread", None, &no_env), None);
        assert_eq!(knob_value("zenoh.multi_thread", None, &off_env), Some(0.0));
        assert_eq!(knob_value("no.such_knob", Some(&empty), &no_env), None);
    }

    // GitHub #6852 -- the road's answer to who reads the sessions, port by
    // port: zenoh's own thread where its port runs one (POSIX and Zephyr
    // with the knob on, its default; FreeRTOS; NuttX), the caller elsewhere
    // (ThreadX, bare metal, POSIX with the knob off) and always on XRCE,
    // each with the drain cost no board states and the fact that would.
    // Anything the road cannot read is unknown, never a task.
    // GitHub #6861 (the rulings in its issue comment 7764808096) -- a
    // session's link: the one interface,
    // its board's `[net.<iface>]`, and the smallest frame its link class
    // allows. Anything the road cannot pin down is a gap naming what would,
    // never a guessed interface or a default link.
    // GitHub #6861: both IP link classes' profiles are where the road reads
    // them, and each states the `overhead.min` a session's frame is sized
    // with.
    #[test]
    fn each_ip_link_class_has_a_profile_with_a_least_overhead() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for class in ["stream", "datagram"] {
            let path = link_profile_path(&root, class);
            let text = std::fs::read_to_string(&path).unwrap();
            let link = cargo_nano_ros::transport_profile::parse_link_profile(&text, class).unwrap();
            assert_eq!(link.class, class);
            assert!(
                link.overhead.and_then(|o| o.min).is_some(),
                "{class}: no overhead.min"
            );
        }
    }

    #[test]
    fn a_sessions_link_bounds_its_frame_rate_or_names_what_would() {
        let eth = "bandwidth_bps = 100_000_000\nmtu = 1500\nl2_overhead = 38\n\
                   min_frame_bytes = 84\n";
        let tables: NetTables = Ok(std::collections::BTreeMap::from([(
            "eth0".to_string(),
            nros_orchestration_ir::net_link::parse_net_table(eth).unwrap(),
        )]));
        let one = ["eth0".to_string()];
        let two = ["eth0".to_string(), "eth1".to_string()];
        // The stream and datagram profiles' `overhead.min`.
        let overhead_min = |class: &str, payload: u64| match class {
            "stream" => Ok(payload + 40),
            "datagram" => Ok(payload + 28),
            _ => Err(format!("no `{class}` profile")),
        };
        let link = |locator: Option<&str>,
                    ifs: Result<&[String], &str>,
                    tables: &NetTables,
                    n: Option<u64>| {
            session_link(&SessionInputs {
                session: "board",
                fact: "zenoh.drive_io_cost",
                locator,
                interfaces: ifs,
                board: Some("mps2-an385"),
                tables,
                overhead_min: &overhead_min,
                min_message_bytes: n,
            })
        };
        // 12.5 MB/s. TCP: a 1-byte segment, 41 IP bytes + 38 = 79, padded
        // to 84: 6 µs (6.72, rounded down). UDP: a 1-byte message, 29 + 38
        // = 67, padded to 84 too.
        let tcp = link(Some("tcp/10.0.2.2:7447"), Ok(&one), &tables, Some(1));
        assert_eq!((tcp.min_frame_gap_us, tcp.unknown), (Some(6), None));
        let udp = link(Some("udp/10.0.2.2:7447"), Ok(&one), &tables, Some(1));
        assert_eq!(udp.min_frame_gap_us, Some(6));
        // A stream link never reads the backend's message size.
        assert_eq!(
            link(Some("tcp/h:1"), Ok(&one), &tables, None).min_frame_gap_us,
            Some(6)
        );
        let why = |l: nros_orchestration_ir::rta::SessionLink| {
            assert_eq!(l.min_frame_gap_us, None);
            l.unknown.unwrap()
        };
        assert!(why(link(Some("udp/h:1"), Ok(&one), &tables, None)).contains("min_message_bytes"));
        assert!(why(link(None, Ok(&one), &tables, Some(1))).contains("`locator`"));
        assert!(why(link(Some("serial/ttyS0"), Ok(&one), &tables, Some(1))).contains("serial"));
        assert!(
            why(link(Some("tcp/h:1"), Ok(&two), &tables, Some(1))).contains("several interfaces")
        );
        assert!(why(link(Some("tcp/h:1"), Ok(&[]), &tables, Some(1))).contains("no interface"));
        let unresolved = why(link(
            Some("tcp/h:1"),
            Err("no such network"),
            &tables,
            Some(1),
        ));
        assert!(
            unresolved.contains("does not resolve") && unresolved.contains("no such network"),
            "{unresolved}"
        );
        // Why the tables are unknown is the road's sentence, quoted.
        let absent: NetTables = Err("board `mps2-an385` has no `nros-net.toml`".into());
        let missing = why(link(Some("tcp/h:1"), Ok(&one), &absent, Some(1)));
        assert!(
            missing.contains("has no `nros-net.toml`") && missing.contains("`[net.eth0]`"),
            "{missing}"
        );
        let other: NetTables = Ok(std::collections::BTreeMap::new());
        let no_table = why(link(Some("tcp/h:1"), Ok(&one), &other, Some(1)));
        assert!(
            no_table.contains("`mps2-an385` states no `[net.eth0]`"),
            "{no_table}"
        );
        // A link profile the road cannot evaluate says so.
        let unread = session_link(&SessionInputs {
            session: "board",
            fact: "zenoh.drive_io_cost",
            locator: Some("tcp/h:1"),
            interfaces: Ok(&one),
            board: Some("mps2-an385"),
            tables: &tables,
            overhead_min: &|_, _| Err("not an expression".into()),
            min_message_bytes: None,
        });
        assert_eq!(unread.unknown.as_deref(), Some("not an expression"));
    }

    // GitHub #6861: the road's reasons for a board's tables name the step
    // that failed, and the image when no board resolves.
    #[test]
    fn a_boards_net_tables_say_which_step_failed() {
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::default();
        let e = board_net_tables(None, "img", None, &catalog).unwrap_err();
        assert!(e.contains("image `img`"), "{e}");
        let unnamed = crate::orchestration::cargo_metadata_schema::ImageBlock::default();
        let e = board_net_tables(Some(&unnamed), "img", None, &catalog).unwrap_err();
        assert!(e.contains("image `img` names no board"), "{e}");
        let mut named = unnamed.clone();
        named.board = Some("no-such-board".into());
        let e = board_net_tables(Some(&named), "img", None, &catalog).unwrap_err();
        assert!(
            e.contains("`no-such-board`'s descriptor is not found"),
            "{e}"
        );
    }

    #[test]
    fn the_road_reads_the_session_drive_from_the_platform_and_its_knobs() {
        use nros_orchestration_ir::rta::SessionDrive;
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let no_env = |_: &str| None;
        let empty = std::collections::BTreeMap::new();
        let off = std::collections::BTreeMap::from([(
            "NROS_ZENOH_MULTI_THREAD".to_string(),
            "0".to_string(),
        )]);
        // GitHub #6832 -- each descriptor's session deadline: zenoh's
        // keep-alive (10000 / 3 ms), XRCE's heartbeat knob at its default.
        let caller = |fact: &str| {
            Some(SessionDrive::Caller {
                c: None,
                fact: fact.into(),
                sessions: Vec::new(),
                link_callback: Some(true),
                session_deadline_us: Some(if fact.starts_with("zenoh") {
                    3_333_000
                } else {
                    100_000
                }),
                session_deadline_unrated: fact.starts_with("zenoh").then(|| {
                    "the lease check, paced on the peer's announced lease, which no fact \
                     states"
                        .to_string()
                }),
                // GitHub #7203 -- zenoh's reopen attempt: two socket timeouts
                // at the knob's default, re-armed a second after it ends, its
                // overhead the board's. XRCE's drive never reopens a session.
                reconnect: Some(if fact.starts_with("zenoh") {
                    nros_orchestration_ir::rta::SessionReconnect::Attempt {
                        base_us: 200_000,
                        overhead: None,
                        fact: "zenoh.reconnect_overhead".into(),
                        rearm_us: 1_000_000,
                    }
                } else {
                    nros_orchestration_ir::rta::SessionReconnect::Off
                }),
            })
        };
        let drive = |rmw: &str, platform: Option<&str>, rows| {
            session_drive(&idx, Some(rmw), platform, rows, &no_env)
        };
        for platform in ["posix", "zephyr", "freertos", "nuttx"] {
            assert_eq!(
                drive("zenoh", Some(platform), Some(&empty)),
                Some(SessionDrive::Task),
                "{platform}"
            );
        }
        for platform in ["threadx-linux", "threadx-riscv64", "bare-metal", "stm32"] {
            assert_eq!(
                drive("zenoh", Some(platform), Some(&empty)),
                caller("zenoh.drive_io_cost"),
                "{platform}"
            );
        }
        assert_eq!(
            drive("zenoh", Some("posix"), Some(&off)),
            caller("zenoh.drive_io_cost")
        );
        // GitHub #7203 -- with no knob rows the socket timeout is unknown, so
        // the reopen attempt is unstated (a gap), never a guessed bound.
        let unknown_reconnect = caller("zenoh.drive_io_cost").map(|d| match d {
            SessionDrive::Caller {
                c,
                fact,
                sessions,
                link_callback,
                session_deadline_us,
                session_deadline_unrated,
                ..
            } => SessionDrive::Caller {
                c,
                fact,
                sessions,
                link_callback,
                session_deadline_us,
                session_deadline_unrated,
                reconnect: None,
            },
            other => other,
        });
        assert_eq!(drive("zenoh", Some("posix"), None), unknown_reconnect);
        assert_eq!(
            drive("xrce", Some("posix"), Some(&empty)),
            caller("xrce.drive_io_cost")
        );
        assert_eq!(drive("zenoh", None, Some(&empty)), None);
        assert_eq!(
            session_drive(&idx, None, Some("posix"), Some(&empty), &no_env),
            None
        );
        // GitHub #7203 -- a build that turns reconnection off is charged none.
        let no_reconnect = std::collections::BTreeMap::from([(
            "NROS_ZENOH_AUTO_RECONNECT".to_string(),
            "0".to_string(),
        )]);
        assert!(matches!(
            drive("zenoh", Some("bare-metal"), Some(&no_reconnect)),
            Some(SessionDrive::Caller {
                reconnect: Some(nros_orchestration_ir::rta::SessionReconnect::Off),
                ..
            })
        ));
    }

    // GitHub #6597.
    #[test]
    fn zenoh_transport_facts_read_the_build_and_name_what_is_missing() {
        use nros_orchestration_ir::guard_hops::{HopStage, QueueFull};
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let posix_mt = |f: &str| match f {
            "platform.posix" => Some(1.0),
            "knob.zenoh.subscriber_ring_depth" => Some(4.0),
            "knob.zenoh.multi_thread" => Some(1.0),
            f if f.starts_with("platform.") => Some(0.0),
            _ => None,
        };
        let t = transport_facts(&idx, Some("zenoh"), &posix_mt, Some("tcp/10.0.2.2:7447"))
            .expect("zenoh states a realtime profile");
        // Local delivery: inside the publish call, into the ring.
        assert_eq!(
            t.local,
            [
                HopStage::ServerInPublisher {},
                HopStage::Queue {
                    depth: 4,
                    on_full: QueueFull::OverwriteOldest
                },
            ]
        );
        // Remote: the sender's batch is a gap naming the sender's knob, the
        // fragment is a constant, the link is one gap, then this image's
        // read task and ring.
        let kinds: Vec<&str> = t
            .remote
            .iter()
            .map(|st| match st {
                HopStage::Unstated { component, .. } => component.as_str(),
                HopStage::Fragment { .. } => "fragment",
                HopStage::ServerTask { .. } => "server-task",
                HopStage::Queue { .. } => "queue",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            ["black-box", "fragment", "link", "server-task", "queue"],
            "{t:?}"
        );
        let HopStage::Unstated { missing, .. } = &t.remote[0] else {
            unreachable!()
        };
        assert!(
            missing
                .iter()
                .any(|m| m == "the sender's knob.zenoh.tx_batch"),
            "{missing:?}"
        );
        assert_eq!(t.remote[1], HopStage::Fragment { payload: 57 });
        let HopStage::Unstated { missing, .. } = &t.remote[2] else {
            unreachable!()
        };
        assert!(missing[0].contains("shared medium"), "{missing:?}");
        assert_eq!(
            t.remote[3],
            HopStage::ServerTask {
                task: "zpico_exec".into(),
                rmin_us: 0
            }
        );
        assert!(t.message_bytes.is_empty());
    }

    // GitHub #6597.
    #[test]
    fn an_unstated_knob_is_a_named_gap_never_a_default() {
        use nros_orchestration_ir::guard_hops::HopStage;
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let no_knobs = |f: &str| {
            f.strip_prefix("platform.")
                .map(|p| f64::from(u8::from(p == "posix")))
        };
        let t = transport_facts(&idx, Some("zenoh"), &no_knobs, None).unwrap();
        assert_eq!(
            t.local[1],
            HopStage::Unstated {
                component: "queue".into(),
                missing: vec!["knob.zenoh.subscriber_ring_depth".into()],
            }
        );
        // The read task's condition reads `zenoh.multi_thread` on posix, so
        // both server rows are gaps rather than either guessed.
        let servers = t
            .remote
            .iter()
            .filter(
                |st| matches!(st, HopStage::Unstated { component, .. } if component == "server"),
            )
            .count();
        assert_eq!(servers, 2, "{:?}", t.remote);
        // No locator: the link is unknown, and says so.
        assert!(t.remote.iter().any(|st| matches!(
            st,
            HopStage::Unstated { component, missing } if component == "link"
                && missing[0].contains("no locator")
        )));
    }

    // GitHub #6597.
    #[test]
    fn an_unknown_rmw_states_no_transport_facts() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let none = |_: &str| None;
        assert_eq!(
            transport_facts(&idx, Some("no-such-rmw"), &none, None),
            None
        );
        assert_eq!(transport_facts(&idx, None, &none, None), None);
    }

    // GitHub #6597.
    #[test]
    fn each_link_class_names_why_it_is_a_gap() {
        use nros_orchestration_ir::guard_hops::HopStage;
        let why = |l: Option<&str>| match remote_link_stage(l) {
            HopStage::Unstated { component, missing } => {
                assert_eq!(component, "link");
                missing.join(" ")
            }
            other => panic!("a link is a gap today, got {other:?}"),
        };
        assert!(why(Some("udp/h:1")).contains("shared medium"));
        assert!(why(Some("serial/ttyS0")).contains("serial link"));
        assert!(why(Some("ws/h:1")).contains("names no link class"));
        assert!(why(None).contains("no locator"));
    }
}
