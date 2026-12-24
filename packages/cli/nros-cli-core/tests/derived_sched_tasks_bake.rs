//! phase-459 W1 (issue 1426) - the cmake road reaches the rate-monotonic
//! derivation.
//!
//! The fixture is `examples/workspaces/derived-sched-tasks-cpp` (phase-459 W0): four
//! `SHAPE rclcpp` C++ components in the shape of the Autoware Safety Island,
//! one wall timer each, two at 30 Hz and two at 10 Hz, `CALLBACK_GROUPS main`
//! on every registration, and a `system.toml` that authors no `group_tasks`
//! and no `[tasks.*]`.
//!
//! What issue 1426 measured on exactly that shape: the derivation is complete
//! code with tests, and no authored input reaches it. `codegen-system`
//! collected groups from `[[component]].group_tasks` (which a workspace
//! deriving its schedule does not write) and from `cfg.component_packages`
//! (empty for every workspace with no root `Cargo.toml`), so all four nodes
//! arrived at `derive_sched_tasks_from_contracts` groupless, every one of them went
//! into `groupless_notes`, and the derived schedule was empty. W1 adds the
//! third source - the `nros-metadata.json` a configure writes from the cmake
//! keyword - and this asserts the before and the after on one fixture.
//!
//! The fixture and its `nros-metadata.json` writer live in
//! `common::derived_sched_tasks` (issue 1426 folded three copies into one).
//!
//! # What is asserted
//!
//! RANKS, MEMBERSHIP, and - since phase-459 W4 landed (issue 1427) - the
//! PRIORITY NUMBERS, against the plan the island's own Kconfig resolves rather
//! than as literals. This header used to say the opposite, and its reason was
//! good while it held: `rank_to_priority` mapped dense rank 0 to Zephyr
//! priority 0, above the transport threads that feed the application, so a
//! test pinning 0 and 1 would have read as if 0 were the intended answer.
//! W4 made the allocation come out of the board's application pool, and
//! `the_derived_table_lands_below_the_transport_band` is the end-to-end half of
//! that: the unit tests prove the realizer allocates inside a pool, this proves
//! the numbers a BAKE of the W0 fixture produces are in the pool the island's
//! `.config` implies, and below the band its transport threads sit in.

mod common;

use std::{collections::BTreeMap, fs, path::Path};

use common::derived_sched_tasks::{FAST, Fixture, SLOW, resolve_model};
use nros_cli_core::orchestration::{
    cargo_metadata_schema::SystemToml, model_ingest, nros_config::NrosConfig,
    sched_task_resolver::collect_callback_groups,
};
use nros_orchestration_ir::{
    derive::{DerivedSchedule, derive_sched_tasks_from_contracts},
    priority_plan::{Band, PriorityPlan},
};
use ros_launch_manifest_model::SystemModel;

/// The board this bake is for. The fixture's `[image.zephyr]` names
/// `zephyr`, whose descriptor's platform gives this sched task key.
const TARGET_RTOS: &str = "zephyr";

/// The fixture's own `system.toml`, as the bake loads it.
fn system_toml(bringup: &Path) -> SystemToml {
    let raw = fs::read_to_string(bringup.join("system.toml")).expect("read system.toml");
    toml::from_str(&raw).expect("system.toml parses")
}

/// What `codegen-system` does between the two, with nothing in between: collect
/// the groups from the workspace, then derive.
fn derive(fixture: &Fixture, model: &SystemModel, system: &SystemToml) -> DerivedSchedule {
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace())
        .expect("the fixture's src/ tree loads as a workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    derive_sched_tasks_from_contracts(model, TARGET_RTOS, &groups)
}

/// `node name -> the Zephyr priority its derived sched_task carries`, from the
/// schedule's overrides and sched tasks. Read as an ORDER, never as a number.
fn priorities(derived: &DerivedSchedule) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for ov in &derived.overrides {
        let sched_task_name = &ov
            .callback_groups
            .first()
            .expect("a derived override binds at least one group")
            .sched_task;
        let sched_task = derived.sched_tasks.get(sched_task_name).unwrap_or_else(|| {
            panic!("override names sched task `{sched_task_name}`, which is not derived")
        });
        let spec = sched_task.zephyr.as_ref().unwrap_or_else(|| {
            panic!("sched task `{sched_task_name}` has no [tasks.*.zephyr] sub-table")
        });
        out.insert(
            ov.name.clone(),
            spec.priority
                .level()
                .expect("a derived sched task runs at a level"),
        );
    }
    out
}

/// The wave, on the fixture: the keyword reaches the bake, every node is
/// placed, and the placement is rate-monotonic.
#[test]
fn the_cmake_keyword_makes_the_fixture_derive_a_schedule() {
    let fixture = Fixture::copy("bake-keyword");
    fixture.configure(&["main"]);
    let model = resolve_model(&fixture.bringup(), false);
    let system = system_toml(&fixture.bringup());
    let derived = derive(&fixture, &model, &system);

    assert!(
        derived.groupless_notes.is_empty(),
        "every node declares `CALLBACK_GROUPS main`, so none may be groupless: {:?}",
        derived.groupless_notes
    );
    assert_eq!(
        derived.overrides.len(),
        4,
        "four components, four placements: {:?}",
        derived.overrides
    );

    let prio = priorities(&derived);
    let mut placed: Vec<&str> = prio.keys().map(String::as_str).collect();
    placed.sort_unstable();
    let mut want: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    want.sort_unstable();
    assert_eq!(placed, want, "the four members of the derived schedule");

    // RANKS, not numbers (see the module header). Zephyr is
    // `low_number_is_high`, so "more urgent" is a SMALLER priority.
    let fast: Vec<i64> = FAST.iter().map(|n| prio[*n]).collect();
    let slow: Vec<i64> = SLOW.iter().map(|n| prio[*n]).collect();
    assert_eq!(
        fast[0], fast[1],
        "equal periods share a rank (the pinned ranker gives one `fine_group` \
         one rank); the two 30 Hz nodes must land together: {prio:?}"
    );
    assert_eq!(
        slow[0], slow[1],
        "the two 10 Hz nodes must land together: {prio:?}"
    );
    assert!(
        fast[0] < slow[0],
        "rate-monotonic: 30 Hz outranks 10 Hz. Zephyr counts down, so the fast \
         pair must carry the smaller number: {prio:?}"
    );

    // Exactly two ranks over the four nodes - the island's projection, and the
    // shape every later wave's gate reads.
    let ranks: std::collections::BTreeSet<i64> = prio.values().copied().collect();
    assert_eq!(ranks.len(), 2, "two ranks over four nodes: {prio:?}");

    // Every derived sched task is a real `[tasks.*]` row the rest of the pipeline can
    // consume, carrying the Zephyr sub-table the target selects. phase-509 P5
    // (RFC-0108 D4 rule 1): one LEVEL per distinct rank, not a sched task per node,
    // so the four nodes at two ranks are two levels of two nodes each.
    assert_eq!(
        derived.sched_tasks.keys().collect::<Vec<_>>(),
        ["derived-level-0", "derived-level-1"],
        "`derive_sched_tasks_from_contracts` derives a sched task per level"
    );
    let [levels] = derived.levels.as_slice() else {
        panic!("one plan, nothing placed: {:?}", derived.levels)
    };
    assert_eq!(levels.levels.len(), 2);
    for level in &levels.levels {
        assert_eq!(level.members.len(), 2, "{level:?}");
    }
}

/// The bake's own count, through the wrapper `codegen-system` calls - the line
/// an operator sees, and the mutation the rest of the pipeline consumes.
#[test]
fn the_bake_reports_the_derived_sched_tasks_and_binds_every_node() {
    let fixture = Fixture::copy("bake-count");
    fixture.configure(&["main"]);
    let model = resolve_model(&fixture.bringup(), false);
    let mut system = system_toml(&fixture.bringup());
    assert!(
        system.sched_tasks.is_empty(),
        "the fixture authors no sched task; derivation only runs on an empty table"
    );

    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    let (derived, warnings) =
        model_ingest::derive_execution_from_contracts(&mut system, &model, TARGET_RTOS, &groups)
            .expect("the derived bake succeeds");

    // phase-509 P5: two levels (one per rank), not a sched task per node.
    assert_eq!(derived, 2, "`derived {derived} sched task(s)`");
    // GitHub #6307: the fixture's board states no core count, which is the
    // one finding.
    assert_eq!(
        warnings.iter().map(|w| w.dim.as_str()).collect::<Vec<_>>(),
        ["core-count"],
        "no path declares a deadline or a budget, so the realizer weakens no \
         guarantee: {warnings:?}"
    );
    // The bake writes the derivation back as ordinary rows, which is what makes
    // `resolve_system_sched_tasks` -> `run_sched_tasks` consume it unchanged.
    assert_eq!(system.sched_tasks.len(), 2);
    assert_eq!(
        system.node_overrides.len(),
        4,
        "every node is bound to its level"
    );
    for ov in &system.node_overrides {
        assert_eq!(
            ov.callback_groups.len(),
            1,
            "`CALLBACK_GROUPS main` declares one group: {ov:?}"
        );
        assert_eq!(ov.callback_groups[0].id, "main");
    }
}

/// The island's Zephyr `.config`, as the fixture mirrors it: 15 preemptive
/// priorities, both Kconfig gates on. The two transport bands are the ones the
/// image creates its zenoh read and lease tasks at - Kconfig's default 200, and
/// the 255 the island raises the lease to.
///
/// Written out here rather than read from a build tree on purpose: this repo
/// does not compile inside tests, so there is no `.config` to read, and the
/// checker that DOES read one (`scripts/check-sched-task-priority-plan-image.py`,
/// run by `just zephyr build-fixtures`) is the half that judges a built image.
/// Two implementations of one arithmetic, one of them a test - RFC-0079 §4.1.
const ISLAND_DOTCONFIG: &str = "CONFIG_NUM_PREEMPT_PRIORITIES=15\n\
     CONFIG_NUM_COOP_PRIORITIES=16\n\
     CONFIG_POSIX_PRIORITY_SCHEDULING=y\n\
     CONFIG_PREEMPT_ENABLED=y\n";
// One band since RFC-0110 D2: zenoh-pico 1.10 runs the lease on its executor
// (read) task, so the second (lease) band at 255 that widened the reservation to
// k_thread 0 is gone. The pool it leaves is the same.
const ISLAND_TRANSPORT_BANDS: [i64; 1] = [200];

/// issue 1427, end to end: the numbers a bake of the W0 fixture produces sit
/// INSIDE the application pool the island's image resolves, and therefore below
/// the k_thread priorities its transport threads run at.
///
/// The two unit-test halves (`priority_plan_allocates_inside_the_application_pool`,
/// `an_empty_application_pool_derives_no_sched_task_rather_than_a_reserved_one`) prove
/// the realizer's rule. This proves the rule survives the whole road the
/// operator drives - launch file -> resolved model -> callback groups ->
/// `derive_sched_tasks_from_contracts` -> `[tasks.*.zephyr] priority` - which is where
/// issue 1427 was measured, and where a green unit test would not have caught
/// a bake that passed a different plan.
#[test]
fn the_derived_table_lands_below_the_transport_band() {
    let fixture = Fixture::copy("band");
    fixture.configure(&["main"]);
    let model = resolve_model(&fixture.bringup(), false);
    let system = system_toml(&fixture.bringup());
    let derived = derive(&fixture, &model, &system);
    let prio = priorities(&derived);

    // The plan the island's image resolves, by the same arithmetic the bake
    // projects from Kconfig's defaults.
    let plan = PriorityPlan::from_zephyr_dotconfig(ISLAND_DOTCONFIG, &ISLAND_TRANSPORT_BANDS)
        .expect("the island's .config resolves a plan");
    let transport = plan.reserved["transport"];
    assert_eq!(transport, Band::new(4, 4), "the island's band");
    assert_eq!(plan.app, Band::new(5, 14), "the measured island pool");

    for (node, p) in &prio {
        assert!(
            plan.app.contains(*p),
            "{node} derived priority {p} is outside the island's pool.app {:?} \
             (transport {transport:?}) - this is issue 1427's inversion: {prio:?}",
            plan.app
        );
        // Zephyr counts DOWN, so "below the transport band" is a LARGER number.
        assert!(
            *p > transport.hi,
            "{node} at {p} is at least as urgent as the transport's least urgent \
             thread ({}) - a derived sched task must never preempt the link it publishes \
             over (issues 0623, 1427)",
            transport.hi
        );
    }
    // The measured allocation, for the record and for the next reader: the two
    // 30 Hz components take the pool's most urgent address, the two 10 Hz ones
    // the next. Not 0 and 1, which is what this bake produced before W4.
    let fast: Vec<i64> = FAST.iter().map(|n| prio[*n]).collect();
    let slow: Vec<i64> = SLOW.iter().map(|n| prio[*n]).collect();
    assert_eq!(
        fast,
        vec![5, 5],
        "30 Hz rank -> pool.app's urgent end: {prio:?}"
    );
    assert_eq!(
        slow,
        vec![6, 6],
        "10 Hz rank -> the next one down: {prio:?}"
    );
    assert!(
        !derived.degradations.iter().any(|d| d.dim == "priority"),
        "two ranks fit a ten-wide pool with nothing compressed: {:?}",
        derived.degradations
    );
}

/// The negative control: the same fixture with the keyword removed - which,
/// for a source the cmake road carries only in `nros-metadata.json`, is a
/// workspace that never configured one.
///
/// This is the state issue 1426 measured. It must still be a groupless note
/// per node and an empty schedule, because the fix is a new SOURCE and not a
/// new default: a node that declares no group has nothing for the gating
/// executor to bind, and inventing a group for it would place code on a sched task
/// nobody asked for.
#[test]
fn without_the_keyword_every_node_is_groupless_and_nothing_derives() {
    let fixture = Fixture::copy("bake-no-keyword");
    let model = resolve_model(&fixture.bringup(), false);
    let system = system_toml(&fixture.bringup());
    let derived = derive(&fixture, &model, &system);

    assert!(
        derived.sched_tasks.is_empty() && derived.overrides.is_empty(),
        "nothing may be derived: {:?}",
        derived.sched_tasks.keys().collect::<Vec<_>>()
    );
    let mut notes: Vec<&str> = derived
        .groupless_notes
        .iter()
        .map(|n| n.rsplit('/').next().unwrap_or(n))
        .collect();
    notes.sort_unstable();
    let mut want: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    want.sort_unstable();
    assert_eq!(
        notes, want,
        "one groupless note per node (issue 1371's persisted form)"
    );
}

/// The fixture's contract, edited in place in its private copy: every
/// occurrence of `from` replaced by `to`, and `count` of them required, so an
/// edit that matched nothing fails here rather than as a schedule that did not
/// move.
fn edit_contract(fixture: &Fixture, from: &str, to: &str, count: usize) {
    let path = fixture.bringup().join("launch/system.contract.yaml");
    let raw = fs::read_to_string(&path).expect("read the fixture's contract");
    assert_eq!(
        raw.matches(from).count(),
        count,
        "the fixture's contract no longer spells `{from}` {count} time(s)"
    );
    fs::write(&path, raw.replace(from, to)).expect("write the fixture's contract");
}

/// `node name -> the derived sched_task's period (us)`.
fn periods(derived: &DerivedSchedule) -> BTreeMap<String, Option<u64>> {
    derived
        .overrides
        .iter()
        .map(|ov| {
            let sched_task = &ov.callback_groups[0].sched_task;
            (ov.name.clone(), derived.sched_tasks[sched_task].period_us)
        })
        .collect()
}

/// phase-459 W7 / issue 1372: the schedule follows each path's
/// `trigger.timer.rate_hz`, not the `min_rate_hz` its output promises.
///
/// The fixture's two numbers DIFFER, chosen so that ranking by the promises
/// inverts the schedule (30 Hz pair promises 5 Hz, 10 Hz pair 8 Hz). Before
/// phase-495 W2 the mapper rebuilt a node's rate from its first output's
/// `min_rate_hz`, which would put the 10 Hz pair first with 125 ms / 200 ms
/// periods; the issue measured exactly that substitution on the island, where
/// it was invisible because every contract stated the two numbers equal.
///
/// Then the issue's own experiment, reversed: editing the TRIGGER must move the
/// schedule. Issue 1372: "A reader editing `trigger: { timer: { rate: 10Hz } }`
/// to `20` and rebuilding gets a byte-identical schedule". Raising the slow
/// pair's trigger to 60 Hz while leaving every promise untouched must put it
/// FIRST, at 16.7 ms.
#[test]
fn the_schedule_follows_the_timer_trigger_not_the_publication_promise() {
    let fixture = Fixture::copy("trigger-rate");
    fixture.configure(&["main"]);
    let model = resolve_model(&fixture.bringup(), false);

    // Precondition: the promises really do disagree with the triggers, in the
    // direction that would invert the order. Without this the test below could
    // pass on a fixture whose numbers had been made equal again.
    let promise = |node: &str| -> f64 {
        model
            .contracts
            .pub_endpoints
            .iter()
            .find(|(ep, _)| ep.starts_with(&format!("/{node}/")))
            .and_then(|(_, c)| c.min_rate_hz)
            .unwrap_or_else(|| panic!("/{node} promises a min_rate_hz"))
    };
    for f in FAST {
        for s in SLOW {
            assert!(
                promise(f) < promise(s),
                "the fixture must promise LESS on the 30 Hz pair than on the 10 Hz \
                 pair, or it cannot tell the trigger from the promise: {f}={} {s}={}",
                promise(f),
                promise(s)
            );
        }
    }

    let system = system_toml(&fixture.bringup());
    let derived = derive(&fixture, &model, &system);
    let per = periods(&derived);
    for f in FAST {
        assert_eq!(
            per[f],
            Some(33_333),
            "{f}: 30 Hz trigger -> 33.3 ms. 200000 is its `min_rate_hz: 5` \
             promise (the issue-1372 substitute): {per:?}"
        );
    }
    for s in SLOW {
        assert_eq!(
            per[s],
            Some(100_000),
            "{s}: 10 Hz trigger -> 100 ms. 125000 is its `min_rate_hz: 8` \
             promise: {per:?}"
        );
    }
    let prio = priorities(&derived);
    assert!(
        FAST.iter()
            .all(|f| SLOW.iter().all(|s| prio[*f] < prio[*s])),
        "rate-monotonic by TRIGGER: the 30 Hz pair outranks the 10 Hz pair \
         although it promises less: {prio:?}"
    );

    // The experiment: move the trigger, touch no promise.
    let raised = Fixture::copy("trigger-rate-raised");
    raised.configure(&["main"]);
    edit_contract(&raised, "timer: { rate: 10Hz }", "timer: { rate: 60Hz }", 2);
    let model = resolve_model(&raised.bringup(), false);
    let system = system_toml(&raised.bringup());
    let derived = derive(&raised, &model, &system);
    let per = periods(&derived);
    for s in SLOW {
        // 16666.67 µs rounds DOWN: a period is a lower bound (#6559).
        assert_eq!(
            per[s],
            Some(16_666),
            "{s}: the edited 60 Hz trigger is the period now: {per:?}"
        );
    }
    let prio = priorities(&derived);
    assert!(
        SLOW.iter()
            .all(|s| FAST.iter().all(|f| prio[*s] < prio[*f])),
        "editing the TRIGGER reorders the schedule - the pair now at 60 Hz \
         outranks the 30 Hz pair: {prio:?}"
    );
}

/// Issue 1372 item 1: a contract whose promise EXCEEDS its own timer is
/// reported where both numbers exist - by the resolver, as
/// `[min-rate-mismatch]`, carried in the model's `meta.diagnostics` and
/// printed by `nros sync` (`cmd::ws::resolver_warnings`).
///
/// A promise BELOW the timer is a loose floor and true, so the shipped fixture
/// (5 Hz and 8 Hz floors under 30 Hz and 10 Hz timers) is the negative control:
/// it must resolve with no warning at all.
#[test]
fn a_promise_above_the_timer_rate_is_a_resolver_warning() {
    let shipped = Fixture::copy("promise-shipped");
    let model = resolve_model(&shipped.bringup(), false);
    let warnings: Vec<&String> = model
        .meta
        .diagnostics
        .iter()
        .filter(|d| d.contains("] warning:"))
        .collect();
    assert!(
        warnings.is_empty(),
        "the shipped fixture's promises are all below their timers: {warnings:?}"
    );

    let over = Fixture::copy("promise-over");
    edit_contract(
        &over,
        "status: { min_rate: 8Hz }",
        "status: { min_rate: 30Hz }",
        1,
    );
    let model = resolve_model(&over.bringup(), false);
    let mismatch = model
        .meta
        .diagnostics
        .iter()
        .find(|d| d.contains("[min-rate-mismatch] warning:"))
        .unwrap_or_else(|| {
            panic!(
                "a 30 Hz promise on a 10 Hz timer must be reported; the resolver \
                 emitted:\n{}",
                model.meta.diagnostics.join("\n")
            )
        });
    assert!(
        mismatch.contains("/mrm_comfortable_stop_operator/status")
            && mismatch.contains("min_rate 30 Hz"),
        "{mismatch}"
    );
}

/// Issue 1371 — the groupless notes reach the PLAN, not only stderr: one
/// `callback_groups` verdict per node, which `nros explain` renders.
#[test]
fn a_groupless_node_is_a_persisted_verdict() {
    let fixture = Fixture::copy("bake-no-keyword");
    let model = resolve_model(&fixture.bringup(), false);
    let mut system = system_toml(&fixture.bringup());
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    let (derived, warnings) =
        model_ingest::derive_execution_from_contracts(&mut system, &model, TARGET_RTOS, &groups)
            .expect("the derived bake succeeds");

    assert_eq!(derived, 0, "a groupless system derives nothing");
    let mut nodes: Vec<&str> = warnings
        .iter()
        .filter(|w| w.dim == model_ingest::GROUPLESS_DIM)
        .map(|w| w.node.rsplit('/').next().unwrap_or(&w.node))
        .collect();
    nodes.sort_unstable();
    let mut want: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    want.sort_unstable();
    assert_eq!(
        nodes, want,
        "one persisted `callback_groups` verdict per groupless node: {warnings:?}"
    );
    for w in warnings
        .iter()
        .filter(|w| w.dim == model_ingest::GROUPLESS_DIM)
    {
        assert!(
            w.reason.contains("default sched task"),
            "the reason says where the callbacks run: {}",
            w.reason
        );
    }
}

/// RFC-0151 D7: every bake writes every level of a real bake as JSON, each
/// built, two bakes of one image write the same bytes, and the text rendered
/// from those files names what was built.
#[test]
fn the_bake_emits_every_level_and_two_bakes_write_the_same_bytes() {
    let fixture = Fixture::copy("bake-emit");
    fixture.configure(&["main"]);
    let model = resolve_model(&fixture.bringup(), false);
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let bake = |into: &Path| {
        let mut system = system_toml(&fixture.bringup());
        let groups = collect_callback_groups(&cfg, &system.components);
        let rt = nros_cli_core::codegen::entry::RtRequest {
            levels: Some(nros_rt_driver::LevelsTo {
                dir: into.to_path_buf(),
                image: "zephyr".into(),
                model_sha256: None,
            }),
            ..Default::default()
        };
        model_ingest::derive_execution_in_plan(
            &mut system,
            &model,
            TARGET_RTOS,
            &groups,
            None,
            &Default::default(),
            &rt,
        )
        .expect("the derived bake succeeds");
        assert!(
            rt.written.get(),
            "the compiler ran, so the levels were written"
        );
        let mut files: Vec<(String, String)> = fs::read_dir(into)
            .expect("the emit dir")
            .map(|e| {
                let p = e.expect("an entry").path();
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    fs::read_to_string(&p).expect("an emitted file"),
                )
            })
            .collect();
        files.sort();
        files
    };
    let root = fixture.bake_workspace().join("build/nros/rt");
    let first = bake(&root.join("a"));
    let second = bake(&root.join("b"));
    assert_eq!(first.len(), 4, "JSON for tir, dir, rir and report");
    assert_eq!(first, second, "two bakes of one image write the same bytes");
    let text = |name: &str| &first.iter().find(|(n, _)| n == name).expect(name).1;
    for level in ["tir", "dir", "rir", "report"] {
        let name = format!("zephyr.{level}.json");
        golden_rt_emission(&name, text(&name));
    }
    let rendered = |level: &str| {
        let v: serde_json::Value =
            serde_json::from_str(text(&format!("zephyr.{level}.json"))).expect("valid JSON");
        nros_rt_driver::render_text(&v).expect("a written level renders")
    };
    for level in ["dir", "rir"] {
        assert!(
            !rendered(level).contains("not built"),
            "the bake builds the {level} level"
        );
    }
    let tir = rendered("tir");
    for node in FAST.iter().chain(SLOW.iter()) {
        assert!(tir.contains(node), "the timing level names {node}");
    }
}

/// A bake whose contract supervises a deadline is a safety image: it builds,
/// and the report it writes names what nothing checked.
//
// The user's ruling on #6819.
#[test]
fn a_safety_bake_writes_its_unchecked_assumption() {
    let fixture = Fixture::copy("bake-safety");
    fixture.configure(&["main"]);
    let mut model = resolve_model(&fixture.bringup(), false);
    let path = model
        .contracts
        .node_paths
        .values_mut()
        .next()
        .expect("the fixture's contract states a path");
    path.supervise = Some(ros_launch_manifest_model::SuperviseContract {
        route_deadline_ms: 100.0,
        reaction: "stop".into(),
        mechanism: ros_launch_manifest_model::SuperviseMechanism::Executor,
    });
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let mut system = system_toml(&fixture.bringup());
    // The fixture leaves other premises unstated, which stop a safety image
    // and are not what this is about.
    for lint in nros_rt_driver::SAFETY_DENY {
        system.lints.insert((*lint).into(), "warn".into());
    }
    let groups = collect_callback_groups(&cfg, &system.components);
    let into = fixture.bake_workspace().join("build/nros/rt");
    let rt = nros_cli_core::codegen::entry::RtRequest {
        levels: Some(nros_rt_driver::LevelsTo {
            dir: into.clone(),
            image: "zephyr".into(),
            model_sha256: None,
        }),
        ..Default::default()
    };
    model_ingest::derive_execution_in_plan(
        &mut system,
        &model,
        TARGET_RTOS,
        &groups,
        None,
        &Default::default(),
        &rt,
    )
    .expect("the assumption does not stop the bake");
    let report: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(into.join("zephyr.report.json")).expect("the report is written"),
    )
    .expect("valid JSON");
    assert_eq!(report["safety"], true);
    let assumed = &report["report"]["assumptions"];
    assert_eq!(assumed.as_array().map(Vec::len), Some(1), "{assumed}");
    assert_eq!(assumed[0]["checked"], false);
    assert_eq!(assumed[0]["issue"], 6819);
}

/// Compare one emitted JSON level with its committed copy under
/// `tests/golden/rt-emit/`. The JSON is schema version 1, which tools read,
/// so renaming, adding or dropping an IR field, or moving a value, must not
/// change it unnoticed. A difference fails, and the message names the two
/// ways out: re-record the copy if the change is a new value, or raise the
/// driver's `SCHEMA_VERSION` too if a field changed.
//
// RFC-0151 D7, R8: the versioned JSON schema.
fn golden_rt_emission(name: &str, actual: &str) {
    let value: serde_json::Value = serde_json::from_str(actual).expect("valid JSON");
    let mut rust_names = Vec::new();
    rust_variant_names(&value, &mut rust_names);
    assert!(
        rust_names.is_empty(),
        "{name} carries Rust variant names {rust_names:?}: give the enum a snake_case \
         wire name (`#[serde(rename_all = \"snake_case\")]`, plus `tag = \"kind\"` when a \
         variant carries data), so renaming the variant cannot change the file"
    );
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/rt-emit")
        .join(name);
    if std::env::var_os("NROS_BLESS_RT_EMIT").is_some() {
        fs::create_dir_all(path.parent().unwrap()).expect("the golden dir");
        fs::write(&path, actual).expect("write the golden copy");
        return;
    }
    let expected = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read the golden copy {}: {e}", path.display()));
    assert!(
        expected == actual,
        "{name} differs from its golden copy {}.\n\
         If a value moved, re-record it:\n    \
         NROS_BLESS_RT_EMIT=1 cargo test --manifest-path packages/cli/Cargo.toml \\\n        \
         -p nros-cli-core --test derived_sched_tasks_bake\n\
         If a field was renamed, added or dropped, also raise \
         nros_rt_driver::SCHEMA_VERSION (now {}): tools read version {} by its field names.\n\
         --- emitted ---\n{actual}",
        path.display(),
        nros_rt_driver::SCHEMA_VERSION,
        nros_rt_driver::SCHEMA_VERSION,
    );
}

/// Every object key or string in `value` spelled like a Rust variant
/// (`Meets`, `KeepLast`): serde's default for an enum, which a level file
/// must never carry.
//
// #6669: the level files are read outside Rust.
fn rust_variant_names(value: &serde_json::Value, out: &mut Vec<String>) {
    fn is_variant(s: &str) -> bool {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_ascii_uppercase())
            && s.chars().all(|c| c.is_ascii_alphanumeric())
            && s.chars().any(|c| c.is_ascii_lowercase())
    }
    match value {
        serde_json::Value::String(s) if is_variant(s) => out.push(s.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|v| rust_variant_names(v, out)),
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if is_variant(k) {
                    out.push(k.clone());
                }
                rust_variant_names(v, out);
            }
        }
        _ => {}
    }
}
