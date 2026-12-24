//! issue 1426 — the four authoring shapes it measured, and what each one does
//! now. Precedence between an AUTHORED placement and an ALLOCATED one, per
//! FACT rather than per TABLE.
//!
//! The fixture is `examples/workspaces/derived-sched-tasks-cpp` (phase-459 W0): four
//! C++ components in the shape of the Autoware Safety Island, one wall timer
//! each, two at 30 Hz and two at 10 Hz, `CALLBACK_GROUPS main` on every
//! registration. Every case below edits only its `system.toml`, which is the
//! whole authoring surface the issue is about.
//!
//! The rules are stated once, on
//! [`nros_orchestration_ir::derive::placement_is_unauthored`]; this file is the
//! gate that each of them is reachable from what a cmake image can write.
//!
//! # The bullet this file does NOT move
//!
//! `group_tasks` naming a sched task with no `[tasks.<name>]` at all stays a
//! REFUSAL - rule 4's `None` arm. A typo in a sched task name must not silently
//! become a derived sched task, which is the same reason phase-459 W3 chose an
//! explicit marker over an undeclared name. What changed is that the author now
//! has somewhere to go: declaring the sched task and writing NO platform sub-table is
//! rule 2, an allocation request, and needs no new key in the `[tasks.*]`
//! schema (`ros-launch-manifest`'s `SchedTaskDef` is `deny_unknown_fields`, so a new
//! key cannot land from this repository).

mod common;

use std::collections::BTreeMap;

use common::derived_sched_tasks::{FAST, Fixture, SLOW, resolve_model, resolve_model_path};
use nros_cli_core::{
    codegen::entry::{Lang, Plan, emit, metadata, plan_from_model, resolve_plan_sched},
    orchestration::{
        cargo_metadata_schema::SystemToml, model_ingest, nros_config::NrosConfig,
        sched_task_resolver::collect_callback_groups,
    },
};
use nros_orchestration_ir::derive::{
    DerivedSchedule, derive_sched_tasks_from_contracts, placement_is_unauthored,
};

/// The board these bakes are for. The fixture's `[image.zephyr]` names
/// `zephyr`, whose descriptor's platform gives this sched task key.
const TARGET_RTOS: &str = "zephyr";

/// The Zephyr application pool this board's Kconfig resolves to (RFC-0079
/// section 4.1, phase-459 W4): the transport owns k_thread [0, 4], the
/// application [5, 14].
const POOL: (i64, i64) = (5, 14);

/// The fixture's own `system.toml`, as the bake loads it.
fn system_toml(fixture: &Fixture) -> SystemToml {
    let raw =
        std::fs::read_to_string(fixture.bringup().join("system.toml")).expect("read system.toml");
    toml::from_str(&raw).expect("system.toml parses")
}

/// What `codegen-system` does between collecting the groups and deriving.
fn bake(fixture: &Fixture, with_system: bool) -> (DerivedSchedule, bool) {
    let model = resolve_model(&fixture.bringup(), with_system);
    let system = system_toml(fixture);
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    let wanted = placement_is_unauthored(&model, TARGET_RTOS, &groups);
    (
        derive_sched_tasks_from_contracts(&model, TARGET_RTOS, &groups),
        wanted,
    )
}

/// The whole bake, as `cmd::codegen_system` runs it: apply the model's
/// execution layer, then derive into what it left unauthored.
fn bake_into_system(fixture: &Fixture) -> eyre::Result<(SystemToml, usize)> {
    let model = resolve_model(&fixture.bringup(), true);
    let mut system = system_toml(fixture);
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    model_ingest::apply_model_execution(&mut system, &model, TARGET_RTOS, &groups)?;
    let mut n = 0;
    if placement_is_unauthored(&model, TARGET_RTOS, &groups) {
        let (derived, _) = model_ingest::derive_execution_from_contracts(
            &mut system,
            &model,
            TARGET_RTOS,
            &groups,
        )?;
        n = derived;
    }
    Ok((system, n))
}

/// `cmd::codegen::run_entry`'s own sequence for a typed C++ Zephyr entry.
fn entry_plan(fixture: &Fixture, with_system: bool) -> Plan {
    let meta = fixture.configure(&["main"]);
    let model = resolve_model_path(&fixture.bringup(), with_system);
    let mut plan =
        plan_from_model(&model, Some(TARGET_RTOS.to_string()), None).expect("plan from the model");
    let index = metadata::ComponentIndex::load(&meta).expect("the cmake metadata loads");
    metadata::enrich_plan(&mut plan, &index).expect("enrich from the cmake metadata");
    resolve_plan_sched(&mut plan, TARGET_RTOS).expect("resolve (and derive what is unauthored)");
    plan
}

/// `node -> the Zephyr priority its resolved sched_task carries`.
fn priorities(plan: &Plan) -> BTreeMap<String, i64> {
    let table = plan
        .resolved_sched_tasks
        .as_ref()
        .expect("a sched-task entry resolves a sched task table");
    let mut out = BTreeMap::new();
    for sched_task in &table.sched_tasks {
        for (node, _group) in &sched_task.members {
            out.insert(node.clone(), sched_task.priority);
        }
    }
    out
}

// ============================================================================
// bullet 1 - `group_tasks` naming an undeclared sched task: still refused
// ============================================================================

/// issue 1426 bullet 1, UNCHANGED and deliberately so.
///
/// `group_tasks = { main = "ctrl" }` with no `[tasks.ctrl]` anywhere is a
/// binding to a sched task that does not exist. It was refused before this fix and it
/// is refused after: the alternative is that `ctrll` becomes a derived sched task and
/// the author never learns they misspelled `ctrl`.
///
/// The refusal may come from either half of the chain - `nros-launch-resolve`
/// reading the `system.toml` it was handed, or `apply_model_execution` reading
/// the model - so this asserts that ONE of them refuses and that the message
/// names the sched task, rather than pinning which.
#[test]
fn a_binding_to_an_undeclared_sched_task_is_refused_by_name() {
    let fixture = Fixture::copy("prec-undeclared");
    fixture.configure(&["main"]);
    fixture.author("ctrl", &FAST, "");

    let resolver_refusal = std::process::Command::new(common::pinned_launch_resolver())
        .arg(fixture.bringup().join("launch/system.launch.xml"))
        .arg("--bringup-root")
        .arg(fixture.bringup())
        .arg("--system")
        .arg(fixture.bringup().join("system.toml"))
        .arg("-o")
        .arg(fixture.root.join("model.yaml"))
        .output()
        .expect("spawn nros-launch-resolve");

    let text = if resolver_refusal.status.success() {
        // The resolver accepted it; the bake must not.
        bake_into_system(&fixture)
            .expect_err("a binding to an undeclared sched task must not bake")
            .to_string()
    } else {
        String::from_utf8_lossy(&resolver_refusal.stderr).to_string()
    };
    assert!(
        text.contains("ctrl"),
        "the refusal must name the sched task the binding could not find, so a typo \
         reads as a typo: {text}"
    );
}

// ============================================================================
// bullet 2 - a DECLARED sched task with no placement: the fix
// ============================================================================

/// issue 1426 bullet 2, FIXED. `[tasks.ctrl]` declared with no platform
/// sub-table is rule 2: an ALLOCATION REQUEST, not a table that disables the
/// derivation.
///
/// Before: `codegen_system.rs` derived only when `model.execution.tasks` was
/// empty, so declaring the sched task a binding needs was exactly what turned the
/// derivation off - "a `group_tasks` binding needs a declared sched task, and a
/// declared sched task disables derivation", the dead end the issue describes.
#[test]
fn a_declared_sched_task_with_no_placement_has_its_priority_allocated() {
    let fixture = Fixture::copy("prec-unplaced");
    fixture.configure(&["main"]);
    // Every component binds its one group to `ctrl`; `ctrl` states a name and a
    // class and NO priority.
    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    fixture.author("ctrl", &all, "[tasks.ctrl]\nclass = \"real_time\"\n");

    let (derived, wanted) = bake(&fixture, true);
    assert!(
        wanted,
        "an authored sched task with no `[tasks.ctrl.{TARGET_RTOS}]` is an unauthored \
         PLACEMENT, so the derivation must be wanted"
    );
    let spec = derived
        .placements
        .get("ctrl")
        .unwrap_or_else(|| panic!("`ctrl` must get an allocated placement: {derived:?}"));
    let spec_priority = spec
        .priority
        .level()
        .expect("a derived placement is a level");
    assert!(
        POOL.0 <= spec_priority && spec_priority <= POOL.1,
        "the allocated priority {} must be inside the board's application pool \
         {POOL:?} - a derived sched task may not outrank the transport that feeds it \
         (issue 1427)",
        spec_priority
    );
    assert!(
        derived.groupless_notes.is_empty(),
        "every node declares `CALLBACK_GROUPS main`: {:?}",
        derived.groupless_notes
    );
    assert!(
        derived.shadowed.is_empty(),
        "nothing authored a placement, so nothing was shadowed: {:?}",
        derived.shadowed
    );

    // Four nodes over two ranks bound to ONE sched task: the sched task is one thread at one
    // priority, so it takes the more urgent rank and REPORTS the split it lost.
    let collapsed: Vec<&str> = derived
        .degradations
        .iter()
        .filter(|d| d.reason.contains("do not share a rank"))
        .map(|d| d.node.as_str())
        .collect();
    assert!(
        !collapsed.is_empty(),
        "the 30 Hz and 10 Hz pairs rank differently, so collapsing them into one \
         authored sched task loses the rate-monotonic split and must be recorded: {:?}",
        derived.degradations
    );

    // And the whole bake installs it on the sched task the author wrote, leaving the
    // head alone.
    let (system, n) = bake_into_system(&fixture).expect("the bake succeeds");
    assert_eq!(n, 1, "one sched task had a priority allocated for it");
    let def = system
        .sched_tasks
        .get("ctrl")
        .expect("`ctrl` survives the merge");
    assert_eq!(
        def.class.as_deref(),
        Some("real_time"),
        "the authored head is untouched: {def:?}"
    );
    assert_eq!(
        def.zephyr.as_ref().map(|z| z.priority),
        Some(spec.priority),
        "the allocated placement is installed on the authored sched task: {def:?}"
    );
}

/// Issue 1967, end to end: `[tasks.ctrl] above = "transport"` written in
/// the `system.toml` reaches the model through the pinned resolver (rlm
/// v0.1.67's `SchedTaskDef::above`) and the derivation allocates the sched task ABOVE
/// the reserved transport band; the same sched task without the key is allocated
/// in the application pool, below it.
///
/// The plan is the island's (15 preemptive priorities, the zenoh read band
/// at its default, transport `[4, 4]`), which leaves room above the band;
/// the Kconfig-defaults projection the other cases use reserves `[0, 4]`,
/// where nothing fits above.
#[test]
fn a_sched_task_that_names_the_transport_is_allocated_above_it() {
    use nros_orchestration_ir::{derive::derive_sched_tasks_in_plan, priority_plan::zephyr_plan};
    use ros_launch_manifest_sched::ReservedBand;

    let plan = zephyr_plan(15, 16, &[200, 200], "island");
    let transport = plan.reserved["transport"];
    let above_band = plan.slots_above_transport();
    assert!(
        !above_band.is_empty(),
        "the island plan has room above the transport {transport:?}"
    );

    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    for names_it in [true, false] {
        let fixture = Fixture::copy(if names_it {
            "prec-above-transport"
        } else {
            "prec-below-transport"
        });
        fixture.configure(&["main"]);
        let head = if names_it {
            "[tasks.ctrl]\nclass = \"real_time\"\nabove = \"transport\"\n"
        } else {
            "[tasks.ctrl]\nclass = \"real_time\"\n"
        };
        fixture.author("ctrl", &all, head);

        let model = resolve_model(&fixture.bringup(), true);
        assert_eq!(
            model.execution.tasks["ctrl"].above,
            names_it.then_some(ReservedBand::Transport),
            "the key reaches the model as written"
        );
        let system = system_toml(&fixture);
        let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
        let groups = collect_callback_groups(&cfg, &system.components);
        let derived = derive_sched_tasks_in_plan(&model, TARGET_RTOS, &groups, &plan);
        let prio = derived
            .placements
            .get("ctrl")
            .unwrap_or_else(|| panic!("`ctrl` must get an allocated placement: {derived:?}"))
            .priority
            .level()
            .expect("a derived placement is a level");

        if names_it {
            assert!(
                prio < transport.lo && above_band.contains(&prio),
                "`above = \"transport\"` allocates the sched task above the transport \
                 {transport:?} (Zephyr: a smaller number): got {prio}, {:?}",
                derived.degradations
            );
            assert!(
                !derived.above_transport.is_empty(),
                "the sched task's leader is recorded as lifted"
            );
        } else {
            assert!(
                prio > transport.hi && plan.app.contains(prio),
                "without the key the sched task stays in the application pool {:?}, below \
                 the transport {transport:?}: got {prio}",
                plan.app
            );
            assert!(derived.above_transport.is_empty(), "nothing is lifted");
        }
    }
}

/// The negative control for rule 2, and the measurement of what the
/// table-shaped guard did with this exact input: with no allocation,
/// `[tasks.ctrl]` has no `[tasks.ctrl.<rtos>]` and `resolve_sched_tasks` REFUSES.
///
/// So before this fix the acceptance image was not "built with the wrong
/// priority" - it could not be built at all. `codegen entry` saw a non-empty
/// `model.execution.tasks`, skipped the derivation, and handed `resolve_sched_tasks` a
/// sched task with a binding and no placement.
#[test]
fn without_the_allocation_an_unplaced_sched_task_cannot_resolve() {
    use std::collections::BTreeSet;

    use nros_orchestration_ir::{
        SchedTaskResolveError, resolve_sched_tasks, sched_task_from_model,
    };

    let fixture = Fixture::copy("prec-unplaced-refused");
    fixture.configure(&["main"]);
    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    fixture.author("ctrl", &all, "[tasks.ctrl]\n");

    let model = resolve_model(&fixture.bringup(), true);
    let system = system_toml(&fixture);
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    // The groups as the bake sees them, with each one bound to `ctrl` by
    // `group_tasks` - i.e. exactly what `resolve_sched_tasks` is given, minus the
    // allocation.
    let mut groups = collect_callback_groups(&cfg, &system.components);
    for decls in groups.values_mut() {
        for d in decls.iter_mut() {
            d.sched_task = "ctrl".to_string();
        }
    }
    let sched_tasks = model
        .execution
        .tasks
        .iter()
        .map(|(name, t)| (name.clone(), sched_task_from_model(t, TARGET_RTOS)))
        .collect();
    let names: BTreeSet<&str> = all.iter().copied().collect();
    let err = resolve_sched_tasks(&sched_tasks, &[], &names, &groups, TARGET_RTOS)
        .expect_err("an unplaced sched task cannot resolve without an allocation");
    assert!(
        matches!(err, SchedTaskResolveError::MissingRtosSpec { .. }),
        "the refusal is the missing sub-table, not something else: {err}"
    );
    let text = err.to_string();
    assert!(
        text.contains("allocated from the contract"),
        "and it must name the other way out, or the author has no route from \
         here: {text}"
    );
}

/// The same shape, through the ENTRY - which is where issue 1426 says a fix has
/// to land, because a derived sched task that reaches only `nros-plan.json` reaches no
/// image. The generated C++ must end in `run_sched_tasks` over the allocated table.
#[test]
fn the_entry_runs_an_allocated_authored_sched_task() {
    let fixture = Fixture::copy("prec-unplaced-entry");
    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    fixture.author("ctrl", &all, "[tasks.ctrl]\n");

    let plan = entry_plan(&fixture, true);
    let prio = priorities(&plan);
    let mut placed: Vec<&str> = prio.keys().map(String::as_str).collect();
    placed.sort_unstable();
    let mut want = all.clone();
    want.sort_unstable();
    assert_eq!(placed, want, "all four components are placed: {prio:?}");
    for (node, p) in &prio {
        assert!(
            POOL.0 <= *p && *p <= POOL.1,
            "{node} at {p} is outside the application pool {POOL:?}: {prio:?}"
        );
    }

    let src = emit::emit_typed(Lang::Cpp, &plan).expect("the typed C++ entry emits");
    assert!(
        src.contains("::rclcpp::board::ZephyrBoard::run_levels("),
        "an allocated sched task must reach the IMAGE (its levels runner, phase-509 P9), not \
         just the plan; src:\n{src}"
    );
    assert!(
        !src.contains("run_components("),
        "a sched-task entry must not fall back to run_components; src:\n{src}"
    );
    assert!(
        src.contains("\"ctrl\""),
        "the baked table names the sched task the author declared; src:\n{src}"
    );
}

// ============================================================================
// bullet 3 - groups with no bindings, model resolved without `--system`
// ============================================================================

/// issue 1426 bullet 3. A `system.toml` carrying `group_tasks`, resolved into a
/// model WITHOUT `--system`, produces a model with no bindings at all - and the
/// bake then refuses, because the `group_tasks` the author wrote reached no
/// node.
///
/// The refusal is CORRECT and stays: silently ignoring a binding is issue 0398,
/// and `nros sync` passes `--system` whenever the file exists (`cmd/ws.rs`), so
/// no supported road produces this pairing. It is asserted here because the
/// issue lists it, and because the message has to keep naming the component -
/// that is the only thing distinguishing it from "your sched task is misspelled".
#[test]
fn a_binding_that_reached_no_node_is_refused_naming_the_component() {
    let fixture = Fixture::copy("prec-no-system");
    fixture.configure(&["main"]);
    fixture.author("ctrl", &["mrm_handler"], "[tasks.ctrl]\n");

    // `with_system: false` - the pairing the issue measured.
    let model = resolve_model(&fixture.bringup(), false);
    assert!(
        model.execution.bindings.is_empty(),
        "without `--system` the model carries no bindings: {:?}",
        model.execution.bindings
    );
    let mut system = system_toml(&fixture);
    let cfg = NrosConfig::from_workspace(&fixture.bake_workspace()).expect("workspace");
    let groups = collect_callback_groups(&cfg, &system.components);
    let err = model_ingest::apply_model_execution(&mut system, &model, TARGET_RTOS, &groups)
        .expect_err("a `group_tasks` that reached no node must be refused");
    let text = err.to_string();
    assert!(
        text.contains("mrm_handler"),
        "the refusal names the component whose binding was lost: {text}"
    );
}

// ============================================================================
// bullet 4 - an authored placement wins, and says what it beat
// ============================================================================

/// issue 1426 bullet 4. `[tasks.ctrl.zephyr] priority = 5` is rule 1: AUTHORED
/// wins verbatim. What changed is that it no longer wins SILENTLY, and no longer
/// wins for nodes that did not author it.
#[test]
fn an_authored_placement_wins_and_names_the_rank_it_beat() {
    let fixture = Fixture::copy("prec-authored");
    fixture.configure(&["main"]);
    fixture.author(
        "ctrl",
        &["mrm_handler"],
        "[tasks.ctrl]\n[tasks.ctrl.zephyr]\npriority = 9\n",
    );

    let (derived, wanted) = bake(&fixture, true);
    assert!(
        wanted,
        "three of the four nodes have no authored placement, so the derivation \
         is still wanted - which is the whole of issue 1426's second bullet"
    );

    // Rule 1: the authored number wins, and the rank it beat is recorded.
    let shadow = derived
        .shadowed
        .iter()
        .find(|s| s.node == "mrm_handler")
        .unwrap_or_else(|| {
            panic!(
                "an authored priority that beat a rank must be recorded: {:?}",
                derived.shadowed
            )
        });
    assert_eq!(shadow.sched_task, "ctrl");
    assert_eq!(
        shadow.authored, 9,
        "the recorded number is the one the author wrote: {shadow:?}"
    );
    assert!(
        POOL.0 <= shadow.allocated && shadow.allocated <= POOL.1,
        "and the rank it beat is a real pool address, so the two are comparable: \
         {shadow:?}"
    );
    assert!(
        !derived.placements.contains_key("ctrl"),
        "a PLACED sched task is never given a second placement: {:?}",
        derived.placements
    );

    // Rule 4: the other three are allocated, which is what the table-shaped
    // guard prevented.
    let mut names: Vec<String> = derived.overrides.iter().map(|o| o.name.clone()).collect();
    names.sort();
    let mut want: Vec<String> = FAST
        .iter()
        .chain(SLOW.iter())
        .filter(|n| **n != "mrm_handler")
        .map(|n| n.to_string())
        .collect();
    want.sort();
    assert_eq!(
        names, want,
        "every node the author said nothing about gets its own derived sched task: \
         {:?}",
        derived.overrides
    );
}

/// The negative control for the whole file: a workspace whose every node is
/// bound to an authored, PLACED sched task derives NOTHING and prints nothing.
///
/// This is what keeps "authored wins" a rule rather than a preference. It is
/// also the byte-identical guarantee for every workspace that authors its
/// schedule today (`examples/workspaces/realtime-cpp` is the in-tree one).
#[test]
fn a_fully_authored_workspace_derives_nothing() {
    let fixture = Fixture::copy("prec-fully-authored");
    fixture.configure(&["main"]);
    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    fixture.author(
        "ctrl",
        &all,
        "[tasks.ctrl]\n[tasks.ctrl.zephyr]\npriority = 8\n",
    );

    let (derived, wanted) = bake(&fixture, true);
    assert!(
        !wanted,
        "every group names a sched task with an authored `[tasks.ctrl.{TARGET_RTOS}]`, \
         so there is no unauthored placement and the derivation must not run"
    );
    assert!(
        derived.sched_tasks.is_empty() && derived.overrides.is_empty(),
        "nothing may be derived beside a fully authored table: {:?}",
        derived.sched_tasks.keys().collect::<Vec<_>>()
    );
    assert!(
        derived.placements.is_empty(),
        "and nothing may be allocated into it: {:?}",
        derived.placements
    );

    // The entry agrees: one authored sched task, its authored number, all four nodes.
    let plan = entry_plan(&fixture, true);
    let prio = priorities(&plan);
    for node in &all {
        assert_eq!(
            prio.get(*node),
            Some(&8),
            "{node} runs at the authored priority: {prio:?}"
        );
    }
    assert_eq!(
        plan.sched_tasks.keys().collect::<Vec<_>>(),
        vec!["ctrl"],
        "the authored table is the whole table when it authors every placement"
    );
}

/// phase-536 W3 (acceptance) -- a model saved before rlm v0.3.11 (schema 4:
/// the task table is `execution.tiers`) and the same system written as
/// schema 5 (`execution.tasks`) produce the same build artifacts: the resolved
/// task table and the emitted entry are identical. The negative control moves
/// the authored priority in the schema-4 twin, and the entry moves with it.
#[test]
fn a_schema_4_model_and_its_schema_5_twin_emit_the_same_entry() {
    let fixture = Fixture::copy("schema-5-twin");
    let meta = fixture.configure(&["main"]);
    let all: Vec<&str> = FAST.iter().chain(SLOW.iter()).copied().collect();
    fixture.author(
        "ctrl",
        &all,
        "[tasks.ctrl]\n[tasks.ctrl.zephyr]\npriority = 8\n",
    );
    let new_path = resolve_model_path(&fixture.bringup(), true);
    let new_text = std::fs::read_to_string(&new_path).expect("read the resolved model");
    assert!(
        new_text.contains("\n  tasks:\n") && !new_text.contains("\n  tiers:\n"),
        "rlm v0.3.11 writes the schema-5 key:\n{new_text}"
    );
    // The current schema is READ, not restated: rlm v0.3.27 writes schema 6,
    // and a literal here goes stale at every bump. What this test is about is
    // the schema-4 `tiers:` key, so any schema from 5 on is the "new" twin.
    let version_line = new_text
        .lines()
        .find(|l| l.trim_start().starts_with("version: "))
        .expect("the model states its schema version")
        .to_string();
    let schema: u32 = version_line
        .trim()
        .trim_start_matches("version: ")
        .parse()
        .expect("a numeric schema version");
    assert!(
        schema >= 5,
        "rlm v0.3.11+ writes schema 5 or later:\n{new_text}"
    );
    let old_text = new_text
        .replacen("\n  tasks:\n", "\n  tiers:\n", 1)
        .replacen(
            &version_line,
            &version_line.replace(&format!("version: {schema}"), "version: 4"),
            1,
        );

    let artifacts = |text: &str, name: &str| {
        let path = new_path.with_file_name(name);
        std::fs::write(&path, text).expect("write the twin");
        let mut plan = plan_from_model(&path, Some(TARGET_RTOS.to_string()), None)
            .expect("plan from the model");
        let index = metadata::ComponentIndex::load(&meta).expect("the cmake metadata loads");
        metadata::enrich_plan(&mut plan, &index).expect("enrich from the cmake metadata");
        resolve_plan_sched(&mut plan, TARGET_RTOS).expect("resolve the authored table");
        let table = format!("{:?}", plan.resolved_sched_tasks);
        let src = emit::emit_typed(Lang::Cpp, &plan).expect("the typed C++ entry emits");
        // The provenance header names the model file, which differs by
        // construction; everything the entry builds from must not.
        let src: String = src
            .lines()
            .filter(|l| !l.starts_with("//   launch  ="))
            .collect::<Vec<_>>()
            .join("\n");
        (table, src)
    };
    let new = artifacts(&new_text, "schema5.yaml");
    let old = artifacts(&old_text, "schema4.yaml");
    assert!(new.0.contains("priority: 8"), "{}", new.0);
    assert_eq!(old, new, "the schema-4 model emits the schema-5 entry");

    let moved_text = old_text.replacen("priority: 8", "priority: 9", 1);
    assert_ne!(moved_text, old_text, "the control edits the twin");
    let moved = artifacts(&moved_text, "schema4-moved.yaml");
    assert_ne!(moved.1, new.1, "the entry must move with the priority");
}
