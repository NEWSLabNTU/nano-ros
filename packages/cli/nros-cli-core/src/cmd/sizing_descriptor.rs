//! phase-454 W4 — `nros ws sizing-descriptor`, the READ side of RFC-0100 D4.
//!
//! `nros sync` writes `build/nros/sizing/<entry>.toml`. This verb reads one back
//! and answers the two questions a consumer that is not a Rust build script has:
//!
//! * **cmake** — `--output-cmake <path>` writes an `include()`able projection.
//!   CMake does not parse TOML and must not learn to: the schema has ONE reader
//!   ([`nros_sizing_descriptor`]) and a second parser in a `.cmake` file is the
//!   drift class the FFI-mirror gates police one layer down. The cmake road
//!   reaches the same reader through this verb.
//! * **a human** — with no `--output-cmake`, the summary on stdout, one line per
//!   fact, refusals included. `[meta] status` says whether declaring more would
//!   buy anything; the per-field statuses say what.
//!
//! The freshness rule the cmake side owes is issue 1018's: `execute_process()`
//! has already run by the time ninja decides anything, so a configure-time
//! reader must register BOTH the descriptor and this tool in
//! `CMAKE_CONFIGURE_DEPENDS`. `nros_sizing_descriptor_read()` in
//! `cmake/NanoRosSizingDescriptor.cmake` does both; this verb is only the answer.
//!
//! # `--from-model` — the WRITE side, for a road that is not cargo (phase-454 W14)
//!
//! `nros sync` writes a descriptor for a single-package cargo LEAF, where
//! `cmd::leaf_settings::write` has the leaf's inventories to hand. A cmake /
//! Zephyr west / NuttX entry has no such moment: its one statement of what the
//! image declares is the resolved SystemModel, and the only process that reads
//! it during a configure is this CLI. So the write side lives here, beside the
//! read side, rather than as a second producer nobody can reach from cmake.
//!
//! **A model that describes no wiring writes NOTHING and says so.**
//! `EntityInventory::from_model` returns `None` there, and an all-refused file
//! would put an artifact in front of seven consumers in order to say nothing —
//! while moving the `[meta] basis` every one of them guards on. "No contract, no
//! change" is W12's own control and it holds on this road too.

use std::path::PathBuf;

use clap::Args as ClapArgs;
use eyre::{Result, WrapErr};

#[derive(Debug, ClapArgs)]
pub struct SizingDescriptorArgs {
    /// The descriptor to READ. `<build>/nros/sizing/<entry>.toml`.
    #[arg(long, value_name = "PATH", conflicts_with = "from_model")]
    pub descriptor: Option<PathBuf>,

    /// Write the `include()`able CMake projection here.
    #[arg(long, value_name = "PATH")]
    pub output_cmake: Option<PathBuf>,

    /// Write a descriptor from this resolved SystemModel.
    ///
    /// The model-only road: counts and all four QoS policies are stated, and
    /// every field that needs a leaf's inventories is refused by name.
    ///
    /// Repeatable with `--composed-entry`: the runtime descriptor of a
    /// multi-entry configure, composed over every model. Without
    /// `--composed-entry` exactly one is accepted, because one entry has one
    /// model.
    // phase-454 W14. Repeatable form: RFC-0100 D12 (issue 1649), composed by
    // issue 1600's reduction.
    #[arg(long, value_name = "PATH", requires = "build_dir", requires = "entry")]
    pub from_model: Vec<PathBuf>,

    /// An entry that links the shared runtime this descriptor sizes.
    ///
    /// Repeat once per entry; any one given switches
    /// `--from-model` to the runtime write: the file lands at
    /// `<build-dir>/nros/sizing/runtime/shared.toml`, `--entry` names the
    /// runtime, and these become `[meta] composed_entries`.
    // RFC-0100 D12 (issue 1649).
    #[arg(long = "composed-entry", value_name = "NAME", requires = "from_model")]
    pub composed_entry: Vec<String>,

    /// Write a descriptor for a standalone leaf, from its own `system.toml`.
    ///
    /// Reads the leaf's `[[component]] entities`. A copy-out cmake project has
    /// no bringup and no SystemModel, so `--from-model` can never reach it.
    /// Same `EntityDecl` grammar, same counting rules, same refusals as the
    /// model road — only the input differs.
    // phase-457 W0.b (issues 1407 / 1378). The road `nros ws entity-facts
    // --leaf` already answers and the one issue 1378 measured FAILING; until
    // this mode existed the four `NROS_DECLARED_*` queryable facts were the
    // only thing that described such an image.
    #[arg(
        long,
        value_name = "DIR",
        conflicts_with = "descriptor",
        conflicts_with = "from_model",
        requires = "build_dir",
        requires = "entry"
    )]
    pub from_leaf: Option<PathBuf>,

    /// `--from-leaf`: the image the build selected (`-DNROS_IMAGE`). Absent,
    /// the leaf's own rule picks (one image, or `[system] default_images`).
    // phase-530 W2 (M1): the census default depends on the image's board.
    #[arg(long, value_name = "ID", requires = "from_leaf")]
    pub leaf_image: Option<String>,
    /// `--from-leaf`: also write the leaf's entity-inventory fragment here.
    ///
    /// The fragment the configure's readers include, composed from the same
    /// declaration as the descriptor, before any of them runs. Written only
    /// when the leaf declares its entities; its path is then printed as an
    /// `entity-fragment <path>` line after the descriptor's.
    // phase-530 W7 (RFC-0120 D5, Ruling R37): the cmake leaf's seed, the
    // text `west-leaf-sizing` writes for a Zephyr C/C++ leaf.
    #[arg(long, value_name = "PATH", requires = "from_leaf")]
    pub entity_cmake: Option<PathBuf>,

    // RFC-0071 D19 (owned entry); issue 2433 (census sizing).
    /// `--from-leaf <bringup>` with `--leaf-image`: the image builds this
    /// OWNED entry, and is sized by the census of it
    /// (`entity-census take --image`) rather than by a
    /// declaration. The bringup states the image's deployment; the census
    /// states every entity, its nodes standing in for the components the
    /// bringup has none of.
    #[arg(
        long,
        value_name = "DIR",
        requires = "from_leaf",
        requires = "leaf_image"
    )]
    pub owned_entry: Option<PathBuf>,

    /// `--owned-entry`: the census of that entry was NOT taken (its
    /// bringup's `[census] on_missing = "warn"`). The descriptor is still
    /// written, and refuses every count the census would have stated, with
    /// the take's reason, so the image's defaults are listed rather than
    /// silent. The configure passes it; nothing else should.
    #[arg(long, requires = "owned_entry")]
    pub census_not_taken: bool,

    /// `--from-model` / `--from-leaf`: the image's build dir. The descriptor
    /// lands at `<build-dir>/nros/sizing/<entry>.toml`.
    #[arg(long, value_name = "DIR")]
    pub build_dir: Option<PathBuf>,

    /// `--from-model`: the entry name, which becomes `[meta] entry`.
    #[arg(long, value_name = "NAME")]
    pub entry: Option<String>,

    /// `--from-model`: the `[image.<id>]` this configure builds
    /// (`-DNROS_IMAGE`). Its own `features` and `node_interfaces` decide the
    /// runtime service families the descriptor states (`infra_families`),
    /// the same list its build reads. Absent, the bringup's `[system]` list
    /// answers.
    // Issue 2700.
    #[arg(long, value_name = "ID")]
    pub image: Option<String>,

    /// The `nros-metadata.json` this configure wrote.
    ///
    /// Composed with `--from-model`'s contract exactly as `nros ws
    /// entity-inventory` composes it.
    ///
    /// The two producers of one descriptor schema must read ONE inventory. The
    /// model names the nodes a CONTRACT describes; the metadata names every
    /// component `nano_ros_node_register()` put in the image, which is the
    /// population a node table has to hold. Deriving over the contract's set
    /// alone publishes a count smaller than the image needs — see
    /// [`crate::entity_inventory::EntityInventory::merged_per_kind_max`] for
    /// why this is a per-kind MAX and not a replacement.
    // phase-457 W0 (issue 1407).
    #[arg(long, value_name = "PATH")]
    pub metadata: Option<PathBuf>,

    /// `--from-model`: the colcon workspace whose metadata probe sidecars
    /// record each subscription's registration path.
    ///
    /// The sidecars carry each subscription's REGISTRATION observation
    /// (`in_place`). Without it every subscription on an in-place backend
    /// refuses its `registration_path` (the safe direction). With it, a FRESH
    /// sidecar's observation is joined onto the model's rows by the contract
    /// join's own rule. Every sidecar read is printed as an `input <path>`
    /// line after the descriptor path, so a configure can register it.
    // issue 1594; the `input <path>` lines are for issue 1018.
    #[arg(long, value_name = "DIR")]
    pub workspace: Option<PathBuf>,

    /// A bound table this image's interface closure registered.
    ///
    /// The `nros_message_bounds.json` codegen emitted beside a
    /// `nros_message_bounds.cmake` fragment. Repeat once per table.
    ///
    /// `--from-model` / `--from-leaf` only. Read through the same reader the
    /// cargo leaf road uses over its `generated/` tree, so a cmake image and a
    /// cargo leaf with one contract price one type one way. None given refuses
    /// the payload class, naming the missing registration; a table named here and not on disk yet is
    /// a per-field refusal naming its package, never an error — on the
    /// non-Zephyr cmake lane that is the ordinary first-configure state.
    // phase-457-payload W2.
    #[arg(long = "bound-inventory", value_name = "PATH")]
    pub bound_inventory: Vec<PathBuf>,

    /// `--from-model`: the backend this image links, when it names one.
    #[arg(long, value_name = "NAME")]
    pub rmw: Option<String>,

    /// `--from-model`: the rustc triple the board pins, when the caller knows it.
    #[arg(long, value_name = "TRIPLE")]
    pub target_triple: Option<String>,

    /// `--from-model`: the target IS this host, so `[target]` may be read here.
    ///
    /// A native configure's target is the machine running this process.
    // The one case RFC-0100 D1's "build scripts run for the host" does not
    // bite.
    #[arg(long)]
    pub host_build: bool,

    /// `--from-model`: `[knobs.memory] heap_bytes`, when the caller knows it.
    #[arg(long, value_name = "BYTES")]
    pub heap_budget_bytes: Option<usize>,

    /// `--from-model`: the board's `[board.rx] frame_cost_us`, when the
    /// caller knows it.
    ///
    /// The per-frame receive cost `c` the zenoh read-task budget is derived
    /// with and checked against. Absent: `c = 0`, nothing checked.
    // phase-462 W6c, RFC-0074.
    #[arg(long, value_name = "US")]
    pub board_rx_frame_cost_us: Option<u32>,

    /// `--from-model`: the board's `[board.rx] floor_us`. Only with
    /// `--board-rx-frame-cost-us`.
    #[arg(long, value_name = "US", requires = "board_rx_frame_cost_us")]
    pub board_rx_floor_us: Option<u32>,

    /// The road, in prose, for every refusal written.
    ///
    /// Defaults per mode: "a cmake entry" with `--from-model`, "a standalone
    /// cmake leaf" with `--from-leaf`.
    // phase-457 W0.b — `Option`, with the default resolved PER MODE
    // ([`DEFAULT_MODEL_ROAD`] / [`DEFAULT_LEAF_ROAD`]) rather than by clap. A
    // single `default_value` is a claim about which producer is running, and
    // it was wrong for the one added later: `--from-leaf` with no `--road`
    // wrote "a cmake entry" into every refusal on a road that has no entry at
    // all. A refusal's job is to name what is missing and where, so prose that
    // names the wrong road is the defect this whole schema exists to prevent.
    #[arg(long, value_name = "PROSE")]
    pub road: Option<String>,

    /// `codegen entry`'s priority record (`nros_priority_plan.json`) for this
    /// entry.
    ///
    /// When it names the sched tasks of a
    /// board whose runner sizes each sched task's executor from its own members, the
    /// descriptor states one `[[sched_task]]` row per sched task. Absent or unreadable,
    /// nothing is added.
    // Issue 1970.
    #[arg(long, value_name = "PATH", requires = "from_model")]
    pub sched_task_record: Option<PathBuf>,
}

/// `--road`'s default for `--from-model`.
///
/// The cmake entry road is the one that reaches this producer in a build
/// (`nros_sizing_descriptor_from_model` passes it explicitly); a workspace cargo
/// image passes its own. Named so the two defaults sit beside each other and a
/// reader can see that they differ on purpose.
pub const DEFAULT_MODEL_ROAD: &str = "a cmake entry";

/// `--road`'s default for `--from-leaf`.
pub const DEFAULT_LEAF_ROAD: &str = "a standalone cmake leaf";

pub fn run(args: SizingDescriptorArgs) -> Result<()> {
    if !args.composed_entry.is_empty() {
        return write_runtime_from_models(&args);
    }
    match args.from_model.as_slice() {
        [] => {}
        [model] => return write_from_model(&args, model),
        several => eyre::bail!(
            // See RFC-0100 D12.
            "{} `--from-model`s and no `--composed-entry`: several models size a SHARED runtime, so name the entries that link it",
            several.len()
        ),
    }
    if let Some(leaf) = &args.from_leaf {
        return write_from_leaf(&args, leaf);
    }
    let Some(descriptor) = &args.descriptor else {
        eyre::bail!(
            "pass `--descriptor <path>` to read one, or `--from-model <path>` / \
             `--from-leaf <dir>` to write one"
        );
    };
    // A MISSING descriptor is an error here and not a shrug. The caller named a
    // path; "it wasn't there so I printed nothing" is the silent-default shape
    // RFC-0100 D6 exists to forbid, and cmake would `include()` an empty file
    // and size from its own literals believing it had been told.
    let desc =
        nros_sizing_descriptor::read(descriptor).wrap_err("reading the sizing descriptor")?;

    if let Some(out) = &args.output_cmake {
        let body = crate::sizing_descriptor::to_cmake(&desc);
        if let Some(dir) = out.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir).wrap_err_with(|| format!("create `{}`", dir.display()))?;
        }
        // Write-if-changed: the consumer registers the result with
        // `CMAKE_CONFIGURE_DEPENDS`, so identical bytes must keep their mtime or
        // every configure re-arms the next one (issue 1018's sibling failure).
        crate::atomic_file::atomic_write(out, &body)
            .map_err(|e| eyre::eyre!("write `{}`: {e}", out.display()))?;
        return Ok(());
    }

    print!("{}", summary(&desc));
    Ok(())
}

/// phase-454 W14 — the model-only WRITE.
///
/// Prints the path it wrote on stdout, so a caller that did not want to spell
/// the path rule a second time can read it back. A model with no wiring prints
/// nothing and exits 0: the absence of a contract is a normal state, not a
/// broken configure, and it is the state 109 of 114 resolvable models are in.
fn write_from_model(args: &SizingDescriptorArgs, model_path: &std::path::Path) -> Result<()> {
    let (Some(build_dir), Some(entry)) = (&args.build_dir, &args.entry) else {
        // `requires =` above already enforces this; the bail is the one that
        // survives a caller reaching `run` without clap (a test, a future verb).
        eyre::bail!("`--from-model` needs `--build-dir` and `--entry`");
    };

    let model = load_model(model_path, args.image.as_deref())?;

    // phase-457 W0 (issue 1407) — read the metadata BEFORE the contract's own
    // predicate is consulted, so a metadata file the caller named and this
    // process cannot read is an ERROR rather than a silently poorer inventory.
    // That is the whole defect this wave closes, one level up: an absent half
    // that nothing announces reads exactly like a half that was empty.
    let mut metadata_inventory = match &args.metadata {
        Some(path) => Some(crate::cmd::entity_inventory::inventory_from_metadata_file(
            path,
        )?),
        None => None,
    };

    // Issue 1694 -- floored by the workspace's probe sidecars when the caller
    // names one, exactly as `nros ws entity-inventory --workspace` composes the
    // same image: a contract never shrinks a count below what the code creates.
    let inventory = crate::orchestration::metadata_refresh::contract_inventory_reported(
        model_path.display().to_string(),
        &model,
        args.workspace.as_deref(),
        "nros dev image sizing-descriptor",
    )?
    // phase-457 W0 (issue 1407) — COMPOSE the metadata's component population
    // with the contract's, exactly as `nros ws entity-inventory` does and in
    // the same direction (metadata on the left, model on the right), so the two
    // producers of this schema derive over ONE inventory.
    //
    // Inside the `Some` arm and nowhere else: "no contract, no descriptor" is
    // W12's control and a metadata file must never resurrect a file for an
    // image that declared nothing — `merged_per_kind_max` is also documented as
    // safe only under this guard (issue 1402's `NotLaunched` rests on a model
    // with wiring existing).
    .map(|model_inv| match metadata_inventory.take() {
        Some(decl) => decl.merged_per_kind_max(&model_inv),
        None => model_inv,
    })
    // phase-454 (issue 1408) — the contract's `params:` ride along, exactly as
    // the configure-time producer and `nros build`'s seed attach them
    // (`cmd::entity_inventory`, `cmd::build::resolve_image`). Three composers
    // of one inventory must attach the same things, or the descriptor this
    // verb writes and the one a build writes describe different images
    // (issue 1228's shape).
    //
    // AFTER the merge, which is the order `cmd::entity_inventory::run` uses:
    // the declarations exist only in the model, so attaching them to the merged
    // result is the one placement that cannot depend on which side won.
    //
    // Issue 2768 -- floored by what the probe recorded of the code's own
    // declarations, which the composition above carries.
    .map(|mut inv| {
        // Issue 2964 -- and an image watched whole that declares nothing
        // declares zero.
        let params = inv.observed_param_declarations(&model);
        inv.set_param_declarations(params);
        inv
    });
    let Some(inventory) = inventory else {
        // Issue 1706 -- unless the bringup implies a parameter store, which a
        // model with no wiring still says (`Wiring::Unwired`).
        let parent = model_path.parent();
        let params = crate::entity_inventory::ParamDeclarations::from_model(&model);
        let infra = crate::entity_inventory::InfraServices::from_model(&model);
        let written =
            crate::sizing_descriptor::write_for_model(&crate::sizing_descriptor::ModelImage {
                build_dir,
                entry,
                wiring: crate::sizing_descriptor::Wiring::Unwired {
                    params: &params,
                    infra,
                    model_nodes: Some(infra.model_nodes),
                    roots: parent.as_slice(),
                    census_refused: None,
                },
                target_triple: args.target_triple.clone(),
                host_build: args.host_build,
                heap_budget_bytes: args.heap_budget_bytes,
                rmw: args.rmw.clone(),
                bound_inventories: &args.bound_inventory,
                horizon: crate::sizing_descriptor::ModelHorizon::new(
                    args.road.as_deref().unwrap_or(DEFAULT_MODEL_ROAD),
                ),
            })?;
        if let Some(written) = written {
            eprintln!(
                // See issue 1706, phase-486 W9.
                "nros dev image sizing-descriptor: `{}` describes no wiring; the descriptor states only \
                 what the model does -- its node count, the closure's wire bound and the \
                 parameter store",
                model_path.display(),
            );
            println!("{}", written.path.display());
            return Ok(());
        }
        eprintln!(
            "nros dev image sizing-descriptor: `{}` describes no wiring, so no sizing descriptor is \
             written and every consumer keeps its own defaults. State what each node creates in \
             the contract sidecar beside the launch file.",
            model_path.display()
        );
        return Ok(());
    };

    let mut inventory = inventory;
    // #6615 -- the bringup's `[census.waive]` rows, which the join honours for
    // an endpoint this boot never creates. The inventory carries them whether
    // or not a probe is joined below (#6797).
    let waivers = crate::cmd::entity_census::census_waivers(
        crate::model_gate::infer_bringup_dir(model_path)
            .map(|b| b.join("system.toml"))
            .as_deref(),
    )?;
    inventory.waive_declared_inventory(&waivers);

    // issue 1594 — the probe's per-subscription registration observation. AFTER
    // the composition, so it lands on the rows the descriptor actually writes.
    let (inventory, observation_inputs) = match &args.workspace {
        // NOT fatal on a workspace that does not discover: a configure's best
        // guess at the root can be a plain cmake project, and losing the whole
        // descriptor over an observation would be the regression RFC-0100 D6
        // forbids. Every row then stays unobserved, which refuses.
        Some(ws) => {
            match crate::contract_join::observe_workspace_registrations(
                &inventory, &model, ws, None, &waivers,
            ) {
                Ok(o) => {
                    for n in &o.notes {
                        eprintln!("nros dev image sizing-descriptor: {n}");
                    }
                    // The probe WAS read: a mismatch with the contract is a
                    // verdict, fatal as on the leaf road.
                    o.check()?;
                    (o.inventory, o.read)
                }
                Err(e) => {
                    eprintln!(
                        "nros dev image sizing-descriptor: no registration observation joined from `{}` \
                         ({e}); every subscription keeps its receive region",
                        ws.display()
                    );
                    (inventory, Vec::new())
                }
            }
        }
        None => (inventory, Vec::new()),
    };

    // phase-462 W6c -- the board's per-frame receive cost, which
    // `write_for_model` checks the declared arrival curve against.
    let mut inventory = inventory;
    inventory.set_board_rx_cost(board_rx_cost(args));
    let sched_tasks = sched_task_rows_for(args, &inventory);
    let written = crate::sizing_descriptor::write_for_model_with_sched_tasks(
        &crate::sizing_descriptor::ModelImage {
            build_dir,
            entry,
            wiring: crate::sizing_descriptor::Wiring::Composed(&inventory),
            target_triple: args.target_triple.clone(),
            host_build: args.host_build,
            heap_budget_bytes: args.heap_budget_bytes,
            rmw: args.rmw.clone(),
            bound_inventories: &args.bound_inventory,
            horizon: crate::sizing_descriptor::ModelHorizon::new(
                args.road.as_deref().unwrap_or(DEFAULT_MODEL_ROAD),
            ),
        },
        sched_tasks,
    )?
    .expect("a composed inventory always states its wiring");
    println!("{}", written.path.display());
    for p in observation_inputs {
        println!("input {}", p.display());
    }
    Ok(())
}

/// phase-462 W6c -- `[board.rx]` as the configure handed it
/// (`--board-rx-frame-cost-us` / `--board-rx-floor-us`).
/// Issue 1970 -- each sched task's own `[[sched_task]]` row, when `--sched-task-record` names a
/// per-sched-task-sized sched task table. A sched task table the inventory cannot describe sched task
/// by sched task yields no row, says why, and leaves every sched task on the image's
/// executor size.
fn sched_task_rows_for(
    args: &SizingDescriptorArgs,
    inventory: &crate::entity_inventory::EntityInventory,
) -> Vec<nros_sizing_descriptor::SchedTask> {
    let Some(text) = args
        .sched_task_record
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
    else {
        return Vec::new();
    };
    let Some(sched_tasks) = crate::sizing_descriptor::sched_tasks_from_priority_record(&text)
    else {
        return Vec::new();
    };
    match crate::sizing_descriptor::sched_task_rows(inventory, &sched_tasks) {
        Ok(rows) => rows,
        Err(why) => {
            eprintln!(
                // See issue 1970.
                "nros dev image sizing-descriptor: no per-sched-task executor sizing ({why}); every sched task keeps \
                 the image's executor size"
            );
            Vec::new()
        }
    }
}

pub(crate) fn board_rx_cost(
    args: &SizingDescriptorArgs,
) -> Option<crate::entity_inventory::RxFrameCost> {
    args.board_rx_frame_cost_us
        .map(|frame_cost_us| crate::entity_inventory::RxFrameCost {
            frame_cost_us,
            floor_us: args.board_rx_floor_us,
        })
}

/// Read one SystemModel and apply the two refusals every model producer makes.
pub(crate) fn load_model(
    model_path: &std::path::Path,
    image: Option<&str>,
) -> Result<nros_orchestration_ir::overlay::LoadedModel> {
    let raw = std::fs::read_to_string(model_path)
        .wrap_err_with(|| format!("reading `{}`", model_path.display()))?;
    let model = ros_launch_manifest_model::SystemModel::from_yaml_str(&raw)
        .wrap_err_with(|| format!("parsing `{}`", model_path.display()))?;

    // phase-454 W3 / W7 — the same two refusals the seed makes, and for the same
    // reason: a descriptor composed from a QoS value this build could not read,
    // or from a contract a `qos_overrides.*` parameter disagrees with, describes
    // an image nobody is going to run. FATAL here rather than a refusal reason,
    // because unlike the seed this producer is reached only when a contract was
    // authored -- so a broken one is a configuration error, not a normal state.
    crate::cmd::entity_inventory::reject_unknown_qos_values(&model)?;
    crate::cmd::entity_inventory::reject_qos_override_divergence(&model)?;
    // phase-486 W3 -- the nano-ros switches beside the model.
    nros_orchestration_ir::overlay::LoadedModel::with_overlay_beside(model, model_path, image)
        .map_err(|e| eyre::eyre!(e))
}

/// RFC-0100 D12 (issue 1649) — the RUNTIME write: one descriptor for the
/// shared staticlib a multi-entry cmake configure links into every entry.
///
/// ONE REDUCTION, three outputs (D12 rule 1). The inventory is composed by
/// `cmd::entity_inventory::fold_models_for_shared_runtime` — the call the
/// entity-inventory FRAGMENT makes over the same `NROS_ENTITY_INVENTORY_MODELS`
/// list (issue 1600) — so the descriptor's `[image]` counts and the fragment's
/// `NROS_DECLARED_*` carriers cannot disagree. Then the per-endpoint QoS is
/// reconciled (rule 2: disagreement REFUSES, never maxes), the registration
/// observation is joined per model, and the closure facts (`wire_bound_bytes`,
/// `[types]`) come from the configure's registered tables unchanged (rule 3).
///
/// No model wired ⇒ no file, exactly as for one entry ("no contract, no
/// change"). A STALE runtime descriptor is deleted then, because the cmake
/// side names whatever is at the path to cargo.
fn write_runtime_from_models(args: &SizingDescriptorArgs) -> Result<()> {
    let (Some(build_dir), Some(entry)) = (&args.build_dir, &args.entry) else {
        eyre::bail!("a runtime descriptor needs `--build-dir` and `--entry`");
    };
    if args.from_model.is_empty() {
        eyre::bail!("a runtime descriptor needs at least one `--from-model`");
    }
    let mut models = Vec::new();
    for path in &args.from_model {
        models.push((path.clone(), load_model(path, args.image.as_deref())?));
    }
    let metadata_inventory = match &args.metadata {
        Some(path) => crate::cmd::entity_inventory::inventory_from_metadata_file(path)?,
        // No metadata is the contract's set alone -- the single-entry road's
        // `None` arm, spelled as an empty left side so the ONE fold runs.
        None => crate::entity_inventory::EntityInventory::new("no component metadata"),
    };

    let wired: Vec<(String, crate::entity_inventory::EntityInventory)> = models
        .iter()
        .filter_map(|(p, m)| {
            crate::entity_inventory::EntityInventory::from_model(p.display().to_string(), m)
                .map(|inv| (crate::sizing_descriptor::model_label(p), inv))
        })
        .collect();
    let model_paths: Vec<PathBuf> = models.iter().map(|(p, _)| p.clone()).collect();
    let image = |wiring| crate::sizing_descriptor::ModelImage {
        build_dir,
        entry,
        wiring,
        target_triple: args.target_triple.clone(),
        host_build: args.host_build,
        heap_budget_bytes: args.heap_budget_bytes,
        rmw: args.rmw.clone(),
        bound_inventories: &args.bound_inventory,
        horizon: crate::sizing_descriptor::ModelHorizon::new(
            args.road.as_deref().unwrap_or(DEFAULT_MODEL_ROAD),
        ),
    };
    if wired.is_empty() {
        // Issue 1706 -- a store-only runtime file when ANY image implies a
        // store (RFC-0100 D12: the envelope over images, the union rule
        // `InfraServices::union` and `ParamDeclarations::union_over_images`).
        let labelled: Vec<(String, crate::entity_inventory::ParamDeclarations)> = models
            .iter()
            .map(|(p, m)| {
                (
                    p.display().to_string(),
                    crate::entity_inventory::ParamDeclarations::from_model(m),
                )
            })
            .collect();
        let infra = models
            .iter()
            .map(|(_, m)| crate::entity_inventory::InfraServices::from_model(m))
            .fold(crate::entity_inventory::InfraServices::default(), |a, b| {
                a.union(b)
            });
        let params = crate::entity_inventory::ParamDeclarations::union_over_images(&labelled);
        let written = crate::sizing_descriptor::write_for_runtime(
            &image(crate::sizing_descriptor::Wiring::Unwired {
                params: &params,
                infra,
                model_nodes: Some(infra.model_nodes),
                roots: &[],
                census_refused: None,
            }),
            &crate::sizing_descriptor::RuntimeComposition {
                entries: &args.composed_entry,
                model_paths: &model_paths,
                conflicts: &[],
            },
        )?;
        if let Some(written) = written {
            eprintln!(
                "nros dev image sizing-descriptor: none of the {} model(s) this runtime is shared by \
                 describes wiring; the runtime descriptor states only what the models do -- \
                 their node count, the closure's wire bound and the parameter store",
                models.len()
            );
            println!("{}", written.path.display());
        } else {
            eprintln!(
                "nros dev image sizing-descriptor: none of the {} model(s) this runtime is shared by \
                 describes wiring, so no runtime descriptor is written and every consumer keeps \
                 its own defaults",
                models.len()
            );
        }
        return Ok(());
    }

    let labelled: Vec<(String, nros_orchestration_ir::overlay::LoadedModel)> = models
        .iter()
        .map(|(p, m)| (p.display().to_string(), m.clone()))
        .collect();
    let composed = crate::cmd::entity_inventory::fold_models_for_shared_runtime(
        &metadata_inventory,
        &labelled,
        args.workspace.as_deref(),
    )?;
    let (mut inventory, conflicts) =
        crate::sizing_descriptor::reconcile_runtime_qos(&composed, &wired);
    for c in &conflicts {
        eprintln!(
            "nros dev image sizing-descriptor: {} {} `{}`: {} REFUSED -- {}",
            c.kind.tag(),
            c.topic,
            c.type_name,
            c.field,
            c.detail
        );
    }

    // issue 1594 — the registration observation, joined per MODEL: each one
    // attributes only within its own contract, and a row already observed
    // keeps its observation.
    let mut observation_inputs = Vec::new();
    if let Some(ws) = &args.workspace {
        let nano_ros = crate::orchestration::nano_ros_root::resolve(None, ws);
        // GitHub #7683 -- per model: each reads its own launch variants.
        for (path, model) in &models {
            match crate::orchestration::metadata_refresh::fresh_probe_inventory_for(
                ws,
                nano_ros.as_deref(),
                Some(&model.model),
            ) {
                Ok((probe, read, notes)) => {
                    for n in notes {
                        eprintln!("nros dev image sizing-descriptor: {n}");
                    }
                    // #6615 -- each model's own bringup waivers.
                    let waivers = crate::cmd::entity_census::census_waivers(
                        crate::model_gate::infer_bringup_dir(path)
                            .map(|b| b.join("system.toml"))
                            .as_deref(),
                    )?;
                    inventory = crate::contract_join::observe_registrations_waived(
                        &inventory, &probe, model, &waivers,
                    )
                    .inventory;
                    for r in read {
                        if !observation_inputs.contains(&r) {
                            observation_inputs.push(r);
                        }
                    }
                }
                Err(e) => eprintln!(
                    "nros dev image sizing-descriptor: no registration observation joined from `{}` ({e}); \
                     every subscription keeps its receive region",
                    ws.display()
                ),
            }
        }
    }

    // phase-462 W6c -- one runtime, one board: its per-frame receive cost.
    inventory.set_board_rx_cost(board_rx_cost(args));
    let written = crate::sizing_descriptor::write_for_runtime(
        &image(crate::sizing_descriptor::Wiring::Composed(&inventory)),
        &crate::sizing_descriptor::RuntimeComposition {
            entries: &args.composed_entry,
            model_paths: &model_paths,
            conflicts: &conflicts,
        },
    )?
    .expect("a composed inventory always states its wiring");
    println!("{}", written.path.display());
    for p in observation_inputs {
        println!("input {}", p.display());
    }
    Ok(())
}

/// phase-457 W0.b — the STANDALONE LEAF write (issues 1407 / 1378).
///
/// A copy-out cmake project states what it creates in its own `system.toml`
/// `[[component]] entities` and has no bringup, no launch file and no
/// SystemModel — so [`write_from_model`] can never reach it, and it is the road
/// issue 1378 measured failing: `examples/qemu-armv7a-nuttx/{c,cpp}/action-server`
/// sized `ZPICO_MAX_QUERYABLES` to its three declared action services and died at
/// boot on the `/status` cache queryable that is the fourth.
///
/// ONE ROW PER `[[component]]`, not one row for the leaf. The counting rules read
/// the component set — `max_nodes` IS `components().len()` — and collapsing a
/// three-component leaf into one row would state a node table two slots short,
/// which is the same under-count W0 just closed on the model road.
///
/// **It stands down for a CARGO leaf**, and that is a property of the leaf rather
/// than of any file's state: such a leaf's descriptor is `nros sync`'s
/// (`write_for_leaf`), which has all three inventories and STATES the payload
/// class this producer must refuse. Twelve leaves in the tree carry both a
/// `CMakeLists.txt` and a `[package]` manifest, and for those the two producers
/// resolve the same path whenever the cmake build dir is the leaf's own `build/`
/// — overwriting the richer file with a poorer one is an UNDER-statement, the one
/// direction RFC-0100 D6 exists to keep out of this artifact.
fn write_from_leaf(args: &SizingDescriptorArgs, leaf: &std::path::Path) -> Result<()> {
    let (Some(build_dir), Some(entry)) = (&args.build_dir, &args.entry) else {
        eyre::bail!("`--from-leaf` needs `--build-dir` and `--entry`");
    };
    let dir = leaf
        .canonicalize()
        .wrap_err_with(|| format!("leaf dir `{}`", leaf.display()))?;

    // A cargo leaf has a richer producer. Detected from the MANIFEST rather than
    // from whether a descriptor happens to be on disk: a file-state test is not
    // idempotent (our own output looks like somebody else's on the next
    // configure) and cannot distinguish the two producers at all.
    if args.owned_entry.is_none() && is_cargo_leaf(&dir) {
        eprintln!(
            "nros dev image sizing-descriptor: `{}` is a cargo leaf, so its sizing descriptor comes \
             from `nros configure` (which has the message-bound inventory this road does not). \
             Nothing written.",
            dir.display()
        );
        return Ok(());
    }

    let LeafDeclaration {
        system,
        inventory,
        census_backed,
        census_refused,
    } = match (&args.owned_entry, &args.leaf_image) {
        (Some(pkg), Some(image)) if args.census_not_taken => {
            owned_not_taken_declaration(&dir, image, pkg, args.workspace.as_deref())?
        }
        (Some(pkg), Some(image)) => owned_declaration(&dir, image, pkg, args.workspace.as_deref())?,
        _ => leaf_declaration(&dir, args.leaf_image.as_deref())?,
    };
    let origin = system.origin_path().display().to_string();
    let image = |wiring| crate::sizing_descriptor::ModelImage {
        build_dir,
        entry,
        wiring,
        target_triple: args.target_triple.clone(),
        host_build: args.host_build,
        heap_budget_bytes: args.heap_budget_bytes,
        // The leaf states its own backend; `--rmw` still wins, for a caller
        // that resolved it more specifically (a cmake `-D`).
        rmw: args.rmw.clone().or_else(|| system.rmw.clone()),
        bound_inventories: &args.bound_inventory,
        // Issue 2043 -- a leaf whose entities are its CENSUS states every
        // image-wide count: they were observed by running the program, not
        // written by hand and checked for queryables alone.
        horizon: if census_backed {
            crate::sizing_descriptor::ModelHorizon::for_leaf_census(
                args.road.as_deref().unwrap_or(DEFAULT_LEAF_ROAD),
            )
        } else {
            crate::sizing_descriptor::ModelHorizon::for_leaf_declaration(
                args.road.as_deref().unwrap_or(DEFAULT_LEAF_ROAD),
            )
        },
    };
    let Some(inventory) = inventory else {
        // Issue 1706 -- `[system] features` can still imply a parameter store.
        let written = crate::sizing_descriptor::write_for_model(&image(
            crate::sizing_descriptor::Wiring::Unwired {
                params: &crate::entity_inventory::ParamDeclarations::Absent,
                infra: crate::entity_inventory::InfraServices::from_features(
                    &system.features,
                    system.components.len(),
                )
                .with_declared_managed_nodes(system.lifecycle_managed_nodes),
                // The declaration is the opt-in: an undescribed leaf states no
                // node count, as `entity-facts --leaf` carried none. Issue
                // 2904 -- except that `[lifecycle] managed_nodes = N` says the
                // program makes N nodes managed, so it has at least N nodes.
                model_nodes: system.lifecycle_managed_nodes,
                roots: &[dir.as_path()],
                census_refused: census_refused.as_deref(),
            },
        ))?;
        if let (Some(written), Some(why)) = (&written, &census_refused) {
            // Issue 2806.
            eprintln!(
                "nros dev image sizing-descriptor: {origin}: {why}. The descriptor refuses each \
                 count the census would have stated, so every consumer keeps its default and \
                 `nros build --explain-sizing` lists each one"
            );
            println!("{}", written.path.display());
            return Ok(());
        }
        if let Some(written) = written {
            eprintln!(
                // See issue 1706.
                "nros dev image sizing-descriptor: {origin} declares no entities; the descriptor states \
                 only what its `[system]` table does"
            );
            println!("{}", written.path.display());
            return Ok(());
        }
        eprintln!(
            // See RFC-0098 D8.
            "nros dev image sizing-descriptor: {origin} declares no entities, so no sizing descriptor \
             is written and every consumer keeps its own defaults. Add `entities = [...]` to its \
             `[[component]]`; the runtime's own service families are \
             `[system] features`."
        );
        return Ok(());
    };

    let written = crate::sizing_descriptor::write_for_model(&image(
        crate::sizing_descriptor::Wiring::Composed(&inventory),
    ))?
    .expect("a composed inventory always states its wiring");
    println!("{}", written.path.display());
    if let Some(frag) = &args.entity_cmake {
        if let Some(d) = frag.parent() {
            std::fs::create_dir_all(d).wrap_err_with(|| format!("create `{}`", d.display()))?;
        }
        // Write-if-changed: the fragment is a configure dependency.
        crate::cmd::entity_inventory::write_if_changed(frag, &inventory.to_cmake())?;
        println!("entity-fragment {}", frag.display());
    }
    Ok(())
}

/// What a standalone C/C++ leaf's `system.toml` DECLARES about its entities,
/// as one image's inventory: `entities = [...]` parsed, or `entities =
/// "census"` read from the leaf's census (issue 1556).
pub(crate) struct LeafDeclaration {
    pub system: nros_orchestration_ir::leaf_system::LeafSystem,
    /// `None` when no component declares anything: such a leaf gets no
    /// descriptor and no derived counts (phase-454 W12's control).
    pub inventory: Option<crate::entity_inventory::EntityInventory>,
    /// Some component's entities came from the census.
    pub census_backed: bool,
    /// Issue 2806 -- the image is sized by a census that was not taken: why,
    /// for every count the descriptor then refuses (`Wiring::Unwired`'s
    /// `census_refused`). `None` everywhere else.
    pub census_refused: Option<String>,
}

/// Compose [`LeafDeclaration`] for `dir`. ONE composer for the two roads that
/// size a C/C++ leaf from its declaration: `sizing-descriptor --from-leaf`
/// (the `find_package(nano_ros)` and `add_subdirectory` roads) and
/// `west-leaf-sizing` (a Zephyr application, issue 2086).
pub(crate) fn leaf_declaration(
    dir: &std::path::Path,
    image: Option<&str>,
) -> Result<LeafDeclaration> {
    use crate::entity_inventory::{ComponentEntities, Declaration, EntityDecl, EntityInventory};

    let (system, source) = crate::leaf_census::read(dir, image)?.ok_or_else(|| {
        eyre::eyre!(
            // See RFC-0098 D3.
            "{}: declares no deployment -- write {}",
            dir.display(),
            dir.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                .display()
        )
    })?;

    // The DECLARATION is the opt-in, as it was in the retired
    // ~~`cmd::entity_facts::facts_from_leaf`~~.
    // A leaf nobody described gets NO descriptor: an all-refused file would move
    // the `[meta] basis` every consumer guards on in order to say nothing, which
    // is phase-454 W12's control and holds on this road too.
    let origin = system.origin_path().display().to_string();
    let mut rows = Vec::new();
    let mut any_declared = false;
    let mut census_backed = false;
    // RFC-0120 D4 -- `entities = "census"`, or the C/C++ default.
    if let Some(why) = source.refusal(dir) {
        eyre::bail!("{why}");
    }
    let from_census = source.is_census();
    // Ruling R29 -- a component-less leaf counted by its census: the census's
    // nodes ARE its components (the reader below refuses a missing one).
    if from_census
        && system.components.is_empty()
        && crate::leaf_entity_env::declared_entities(dir, image)?.is_some()
    {
        any_declared = true;
        census_backed = true;
        let nodes = crate::leaf_entity_env::census_node_entities(dir)?
            .map_err(|why| eyre::eyre!("{origin}: {why}"))?;
        let pkg = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for (node, decls) in nodes {
            rows.push(ComponentEntities {
                pkg: pkg.clone(),
                component: node.clone(),
                class: node,
                declaration: if decls.is_empty() {
                    Declaration::None
                } else {
                    Declaration::Stated(decls)
                },
            });
        }
    }
    for (i, c) in system.components.iter().enumerate() {
        let declaration = match &c.entities {
            // Issue 1556 -- `entities = "census"`: the leaf's census answers,
            // through the ONE leaf reader `entity-facts --leaf` uses, so the
            // descriptor and the `NROS_DECLARED_*` carriers cannot read two
            // different things (a missing or stale census refuses there).
            None if from_census => {
                match crate::leaf_entity_env::declared_entities(dir, image)? {
                    Some(_) => {
                        any_declared = true;
                        census_backed = true;
                        // Issue 2086 -- one row per NODE the program created,
                        // because the inventory counts a node per row. The
                        // reader above already refused a missing, stale or
                        // incomplete census, so this one answers.
                        let nodes = crate::leaf_entity_env::census_node_entities(dir)?
                            .map_err(|why| eyre::eyre!("{origin}: {why}"))?;
                        for (node, decls) in nodes {
                            rows.push(ComponentEntities {
                                pkg: c.pkg.clone().unwrap_or_default(),
                                component: node.clone(),
                                class: c.class.clone().unwrap_or(node),
                                declaration: if decls.is_empty() {
                                    Declaration::None
                                } else {
                                    Declaration::Stated(decls)
                                },
                            });
                        }
                        continue;
                    }
                    // The host census build reads no census (it IS the
                    // producer): no descriptor, exactly as a leaf nobody
                    // described.
                    None => Declaration::Absent,
                }
            }
            None => Declaration::Absent,
            Some(specs) => {
                any_declared = true;
                let mut decls = Vec::new();
                for spec in specs {
                    decls.extend(
                        EntityDecl::parse(spec)
                            .map_err(|e| eyre::eyre!("{origin}: entities entry `{spec}`: {e}"))?,
                    );
                }
                if decls.is_empty() {
                    Declaration::None
                } else {
                    Declaration::Stated(decls)
                }
            }
        };
        let name = c
            .name
            .clone()
            .or_else(|| c.class.clone())
            .unwrap_or_else(|| format!("component{i}"));
        rows.push(ComponentEntities {
            pkg: c.pkg.clone().unwrap_or_default(),
            component: name.clone(),
            class: c.class.clone().unwrap_or(name),
            declaration,
        });
    }
    if !any_declared {
        return Ok(LeafDeclaration {
            system,
            inventory: None,
            census_backed,
            census_refused: None,
        });
    }
    let mut inventory = EntityInventory::new(origin);
    for row in rows {
        inventory.insert(row);
    }
    // Issue 1270 — the runtime's own service families, from the SAME key a
    // bringup states them in. `InfraServices::from_features` is also what
    // `InfraServices::from_model` reads on the model road, so the two roads
    // cannot come to disagree about which spelling turns a family on.
    inventory.set_infra(
        crate::entity_inventory::InfraServices::from_features(
            &system.features,
            system.components.len(),
        )
        .with_declared_managed_nodes(system.lifecycle_managed_nodes),
    );
    // Issue 2650 -- the census ran the leaf's whole program, so it says how
    // long its parameter descriptions are. A leaf with no census was never
    // watched and keeps the default room (absent, not refused).
    if census_backed {
        inventory.set_param_prose(crate::leaf_entity_env::census_description_prose(dir));
    }
    Ok(LeafDeclaration {
        system,
        inventory: Some(inventory),
        census_backed,
        census_refused: None,
    })
}

/// Issue 2806 -- [`LeafDeclaration`] for an owned entry's image whose census
/// was NOT taken: the deployment from the bringup, no inventory, and the
/// reason every census count is refused. The reason is the take's own first
/// error line when the take recorded one (`entity_census::owned_census_not_taken`),
/// else that this configure did not take it.
pub(crate) fn owned_not_taken_declaration(
    bringup: &std::path::Path,
    image: &str,
    pkg: &std::path::Path,
    workspace: Option<&std::path::Path>,
) -> Result<LeafDeclaration> {
    let system = nros_orchestration_ir::leaf_system::read_image(bringup, image)
        .map_err(|e| eyre::eyre!(e))?
        .ok_or_else(|| {
            eyre::eyre!(
                "{}: declares no deployment",
                bringup
                    .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                    .display()
            )
        })?;
    // Issue 2862 -- the census is keyed on the bringup's NAME, which a
    // nested bringup's directory need not spell.
    let bringup_name = crate::cmd::entity_census::bringup_key(bringup);
    let pkg_name = pkg
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ws = workspace
        .map(std::path::Path::to_path_buf)
        .or_else(|| nros_orchestration_ir::model_location::workspace_root(bringup).ok());
    let cause = ws
        .and_then(|ws| crate::cmd::entity_census::owned_census_not_taken(&ws, &bringup_name, image))
        .unwrap_or_else(|| "this configure did not take it".to_string());
    Ok(LeafDeclaration {
        system,
        inventory: None,
        census_backed: false,
        census_refused: Some(format!(
            "the census of the owned entry `{pkg_name}` was not taken ({cause}), and the \
             bringup's `[census] on_missing = \"warn\"` builds the image without it, so this \
             count keeps its default. Take it with: nros dev image entity-census take \
             --image {bringup_name}:{image}"
        )),
    })
}

/// Issue 2433 -- [`LeafDeclaration`] for image `image` of the bringup at
/// `bringup`, whose program is the OWNED entry at `pkg`: the deployment from
/// the bringup, every entity from the census of that entry
/// (`entity_census::owned_census_path`). The census's nodes are the
/// components, as for a component-less census leaf (Ruling R29). A missing or
/// stale census refuses: the image has no other statement to fall back on.
/// One program's census of the owned entry `pkg`, as an inventory: one row per
/// node it created, and the runtime services the bringup's features imply.
fn owned_program_inventory(
    census: &std::path::Path,
    pkg: &std::path::Path,
    pkg_name: &str,
    q: &str,
    system: &nros_orchestration_ir::leaf_system::LeafSystem,
) -> Result<crate::entity_inventory::EntityInventory> {
    use crate::entity_inventory::{ComponentEntities, Declaration, EntityInventory};
    let nodes = crate::leaf_entity_env::census_node_entities_at(census, pkg)?.map_err(|why| {
        eyre::eyre!(
            "`{q}` builds the owned entry `{pkg_name}`, which is sized by its census, and {why}. \
             Take it: nros dev image entity-census take --image {q}"
        )
    })?;
    let mut inventory = EntityInventory::new(census.display().to_string());
    // Issue 2871 -- a census recorded empty by `runs_nano_ros = false` is the
    // image's statement that it creates nothing, so its counts are zero.
    if nodes.is_empty() && crate::cmd::entity_census::census_is_stated(census) {
        inventory.set_stated_empty();
    }
    let node_count = nodes.len();
    for (node, decls) in nodes {
        inventory.insert(ComponentEntities {
            pkg: pkg_name.to_string(),
            component: node.clone(),
            class: node,
            declaration: if decls.is_empty() {
                Declaration::None
            } else {
                Declaration::Stated(decls)
            },
        });
    }
    inventory.set_infra(
        crate::entity_inventory::InfraServices::from_features(&system.features, node_count)
            .with_declared_managed_nodes(system.lifecycle_managed_nodes),
    );
    Ok(inventory)
}

/// phase-583 (RFC-0071 D20) -- several programs of one owned entry, which link
/// ONE runtime, folded by RFC-0100 D12's rule for several entries sharing one
/// (`EntityInventory::shared_runtime_over`): the rows are the union, each
/// program is an image of its own, so every count is the largest single
/// program's, and a per-endpoint QoS the programs disagree on is cleared on
/// every row (`reconcile_runtime_qos`), so its consumers keep their worst case;
/// the conflicts are returned for the caller to name.
pub(crate) fn fold_owned_programs(
    origin: &str,
    programs: Vec<(String, crate::entity_inventory::EntityInventory)>,
) -> (
    crate::entity_inventory::EntityInventory,
    Vec<crate::sizing_descriptor::QosConflict>,
) {
    use crate::entity_inventory::{EntityInventory, ParamDeclarations};
    let images: Vec<_> = programs
        .iter()
        .map(|(exe, inv)| (exe.clone(), Some(inv.clone()), ParamDeclarations::Absent))
        .collect();
    let (union, _) = EntityInventory::new(origin.to_string()).shared_runtime_over(&images);
    crate::sizing_descriptor::reconcile_runtime_qos(&union, &programs)
}

pub(crate) fn owned_declaration(
    bringup: &std::path::Path,
    image: &str,
    pkg: &std::path::Path,
    workspace: Option<&std::path::Path>,
) -> Result<LeafDeclaration> {
    let system = nros_orchestration_ir::leaf_system::read_image(bringup, image)
        .map_err(|e| eyre::eyre!(e))?
        .ok_or_else(|| {
            eyre::eyre!(
                "{}: declares no deployment",
                bringup
                    .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
                    .display()
            )
        })?;
    // Issue 2862 -- keyed on the bringup's NAME (see `bringup_key`).
    let bringup_name = crate::cmd::entity_census::bringup_key(bringup);
    let ws = match workspace {
        Some(w) => w.to_path_buf(),
        // Issue 2862 -- the one rule, which also finds a nested bringup's.
        None => nros_orchestration_ir::model_location::workspace_root(bringup)
            .map_err(|e| eyre::eyre!(e))?,
    };
    let pkg_name = pkg
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let q = format!("{bringup_name}:{image}");
    // phase-583 (RFC-0071 D20) -- an entry with several programs has a census
    // per program, folded by RFC-0100 D12's runtime rule: every program links
    // one runtime, so its rows are the union and its counts the largest
    // single program's.
    let inventory = match crate::cmd::entity_census::owned_programs(&ws, &bringup_name, image) {
        None => owned_program_inventory(
            &crate::cmd::entity_census::owned_census_path(&ws, &bringup_name, image),
            pkg,
            &pkg_name,
            &q,
            &system,
        )?,
        Some(programs) => {
            let mut each = Vec::with_capacity(programs.len());
            for exe in programs {
                let census = crate::cmd::entity_census::owned_program_census_path(
                    &ws,
                    &bringup_name,
                    image,
                    &exe,
                );
                each.push((
                    exe,
                    owned_program_inventory(&census, pkg, &pkg_name, &q, &system)?,
                ));
            }
            let (folded, conflicts) =
                fold_owned_programs(&format!("the programs of `{pkg_name}`"), each);
            for c in &conflicts {
                eprintln!(
                    "nros dev image sizing-descriptor: `{q}`: the programs of `{pkg_name}` state \
                     `{}` differently for `{}` ({}), so it is left unstated and every consumer \
                     keeps its worst case for it",
                    c.field, c.topic, c.detail
                );
            }
            folded
        }
    };
    Ok(LeafDeclaration {
        system,
        inventory: Some(inventory),
        census_backed: true,
        census_refused: None,
    })
}

/// Does this leaf have a `[package]` cargo manifest?
///
/// The discriminator for "`nros sync` writes this leaf's descriptor". A
/// `Cargo.toml` with only `[workspace]` is not a leaf's own package, so the
/// section is what is read rather than the file's existence.
pub(crate) fn is_cargo_leaf(dir: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return false;
    };
    text.lines()
        .any(|l| l.trim_start().starts_with("[package]"))
}

/// phase-569 W3 — every derived count the descriptor states, by section, in
/// the order the human summary prints them. `nros image show --derived` and
/// [`summary`] both read this list, so a fact added here appears in both.
pub(crate) fn derived_facts(
    desc: &nros_sizing_descriptor::SizingDescriptor,
) -> Vec<(
    &'static str,
    &'static str,
    nros_sizing_descriptor::Fact<usize>,
)> {
    let mut v = vec![
        ("target", "pointer_bytes", desc.target.pointer_bytes()),
        ("target", "max_align", desc.target.max_align()),
        (
            "target",
            "heap_budget_bytes",
            desc.target.heap_budget_bytes(),
        ),
        ("image", "node_count", desc.image.node_count()),
        ("image", "backend_count", desc.image.backend_count()),
        ("image", "subscriber_count", desc.image.subscriber_count()),
    ];
    // Issue 1577 — what the executor arena's per-kind model sums.
    for (name, f) in [
        ("subscription_entities", desc.image.subscription_entities()),
        ("timer_entities", desc.image.timer_entities()),
        (
            "service_server_entities",
            desc.image.service_server_entities(),
        ),
        (
            "action_client_entities",
            desc.image.action_client_entities(),
        ),
        (
            "action_server_entities",
            desc.image.action_server_entities(),
        ),
        (
            "service_client_entities",
            desc.image.service_client_entities(),
        ),
        (
            "guard_condition_entities",
            desc.image.guard_condition_entities(),
        ),
        // Issue 1655 — the image-wide derived counts.
        ("callback_slots", desc.image.callback_slots()),
        ("action_client_slots", desc.image.action_client_slots()),
        ("publisher_count", desc.image.publisher_count()),
        ("sched_context_count", desc.image.sched_context_count()),
        ("monitor_rows", desc.image.monitor_rows()),
        ("age_monitor_rows", desc.image.age_monitor_rows()),
        // phase-462 W6b -- the zenoh read-task budget.
        ("rx_task_budget_frames", desc.image.rx_task_budget_frames()),
        (
            "rx_task_budget_rest_us",
            desc.image.rx_task_budget_rest_us(),
        ),
        ("cell_entities", desc.image.cell_entities()),
        (
            "service_server_queryables",
            desc.image.service_server_queryables(),
        ),
        // Issue 1713.
        (
            "entity_liveliness_tokens",
            desc.image.entity_liveliness_tokens(),
        ),
    ] {
        v.push(("image", name, f));
    }
    v.extend([
        ("types", "distinct_count", desc.types.distinct_count()),
        ("types", "max_fields", desc.types.max_fields()),
        ("types", "max_kinds", desc.types.max_kinds()),
        ("types", "max_nested_depth", desc.types.max_nested_depth()),
        (
            "types",
            "max_wire_bound_bytes",
            desc.types.max_wire_bound_bytes(),
        ),
    ]);
    v
}

/// The human report. One line per fact, and a refusal prints its reason.
fn summary(desc: &nros_sizing_descriptor::SizingDescriptor) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "entry {} -- status {}, basis {} (schema {})",
        desc.meta.entry,
        desc.meta.status.tag(),
        desc.meta.basis.tag(),
        desc.schema_version
    );
    if !desc.meta.composed_entries().is_empty() {
        let _ = writeln!(
            s,
            // RFC-0100 D12.
            "  composed entries (a shared runtime): {}",
            desc.meta.composed_entries().join(", ")
        );
    }
    let _ = writeln!(
        s,
        "  undeclared endpoints: {}",
        desc.meta.undeclared_endpoints()
    );
    // The target, image and types facts, from the one list `nros image show
    // --derived` also prints (phase-569 W3). The first three image counts
    // keep the narrower column they always had.
    let mut section = "";
    let mut in_section = 0;
    for (sec, name, f) in derived_facts(desc) {
        if sec != section {
            let _ = writeln!(s, "  {sec}:");
            section = sec;
            in_section = 0;
        }
        if sec == "image" && in_section >= 3 {
            let _ = writeln!(s, "    {name:<23} {f}");
        } else {
            let _ = writeln!(s, "    {name:<17} {f}");
        }
        in_section += 1;
    }
    let _ = writeln!(s, "  endpoints: {}", desc.endpoints.len());
    for ep in &desc.endpoints {
        let _ = writeln!(s, "    {} {} [{}]", ep.kind.tag(), ep.topic, ep.type_name);
        let _ = writeln!(
            s,
            "      history {} depth {} reliability {} durability {}",
            ep.history(),
            ep.depth(),
            ep.reliability(),
            ep.durability()
        );
        let _ = writeln!(
            s,
            "      registration_path {} wire_bound_bytes {} storage_bytes {}",
            ep.registration_path(),
            ep.wire_bound_bytes(),
            ep.storage_bytes()
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 2433 -- an image whose owned entry has no census refuses, naming
    /// the take that makes one, rather than sizing the image from nothing; the
    /// census it looks for is keyed by bringup and image under the workspace.
    #[test]
    fn an_owned_entry_without_its_census_refuses_naming_the_take() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let bringup = ws.join("src/tx_bringup");
        let pkg = ws.join("src/c_talker");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"tx\"\nrmw = \"zenoh\"\n\n\
             [image.threadx-linux]\nboard = \"threadx-linux\"\nentry = \"c_talker\"\n",
        )
        .unwrap();
        let err = owned_declaration(&bringup, "threadx-linux", &pkg, Some(ws))
            .err()
            .expect("no census, no declaration");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("entity-census take --image tx_bringup:threadx-linux"),
            "{msg}"
        );
        assert_eq!(
            crate::cmd::entity_census::owned_census_path(ws, "tx_bringup", "threadx-linux"),
            ws.join("build/nros/census/owned/tx_bringup/threadx-linux.census.json")
        );
    }

    /// Issue 2806 -- the same image under `[census] on_missing = "warn"`,
    /// whose take could not run: the declaration has no inventory and refuses
    /// by the take's own recorded cause, naming the take; with no record (a
    /// configure that did not take it) it says so instead.
    #[test]
    fn an_owned_entry_whose_census_was_not_taken_refuses_by_the_takes_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let bringup = ws.join("src/tx_bringup");
        let pkg = ws.join("src/c_talker");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            bringup.join("system.toml"),
            "[system]\nname = \"tx\"\nrmw = \"zenoh\"\n\n[census]\non_missing = \"warn\"\n\n\
             [image.threadx-linux]\nboard = \"threadx-linux\"\nentry = \"c_talker\"\n",
        )
        .unwrap();
        let why = |ws| {
            owned_not_taken_declaration(&bringup, "threadx-linux", &pkg, Some(ws))
                .unwrap()
                .census_refused
                .expect("a census not taken refuses")
        };
        let unrecorded = why(ws);
        assert!(
            unrecorded.contains("this configure did not take it"),
            "{unrecorded}"
        );
        assert!(
            unrecorded.contains("entity-census take --image tx_bringup:threadx-linux"),
            "{unrecorded}"
        );

        let record = crate::cmd::entity_census::owned_census_not_taken_path(
            ws,
            "tx_bringup",
            "threadx-linux",
        );
        assert_eq!(
            record,
            ws.join("build/nros/census/owned/tx_bringup/threadx-linux.not-taken")
        );
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, "no host C compiler found\n").unwrap();
        let recorded = why(ws);
        assert!(
            recorded.contains("(no host C compiler found)"),
            "{recorded}"
        );

        let decl = owned_not_taken_declaration(&bringup, "threadx-linux", &pkg, Some(ws)).unwrap();
        assert!(decl.inventory.is_none());
        assert!(!decl.census_backed);
    }
    use nros_sizing_descriptor::{
        Basis, Endpoint, EndpointKind, History, RegistrationPath, SizingDescriptor, Status, Target,
    };

    fn desc() -> SizingDescriptor {
        let mut d = SizingDescriptor::new("talker", Status::Partial, Basis::Contract);
        d.meta.set_undeclared_endpoints(Some(0));
        d.target = Target::new(Some(4), Some(8), None);
        d.target
            .refuse("heap_budget_bytes", "board states no memory rung");
        let mut ep = Endpoint::new(
            EndpointKind::Subscription,
            "std_msgs/msg/String",
            "/chatter",
        );
        ep.set_history(Some(History::KeepLast))
            .set_depth(Some(10))
            .set_registration_path(Some(RegistrationPath::Unbounded))
            .set_wire_bound_bytes(Some(1170))
            .set_storage_bytes(Some(12914));
        d.endpoints.push(ep);
        d
    }

    #[test]
    fn the_cmake_projection_hides_a_refused_field_behind_if_defined() {
        let out = crate::sizing_descriptor::to_cmake(&desc());
        assert!(
            out.contains("set(NROS_SIZING_TARGET_POINTER_BYTES 4)"),
            "{out}"
        );
        // The refused field has NO value variable at all, so a consumer's
        // `if(DEFINED ...)` is the only road to a number -- D6 in CMake's
        // vocabulary. The reason travels beside it.
        assert!(
            !out.contains("set(NROS_SIZING_TARGET_HEAP_BUDGET_BYTES "),
            "{out}"
        );
        assert!(
            out.contains("set(NROS_SIZING_TARGET_HEAP_BUDGET_BYTES_REFUSED "),
            "{out}"
        );
    }

    #[test]
    fn the_endpoint_columns_stay_aligned_when_a_field_is_refused() {
        // An empty cmake list element vanishes on the next `list()` operation,
        // which would shorten one column and mis-align every row after it. A
        // refused slot is the literal `REFUSED` for exactly that reason.
        let mut d = desc();
        let mut ka = Endpoint::new(EndpointKind::Subscription, "sensor_msgs/msg/Image", "/i");
        ka.set_history(Some(History::KeepAll))
            .refuse("depth", "history = keep_all")
            .refuse("storage_bytes", "depends on depth");
        d.endpoints.push(ka);
        d.sort_endpoints();
        let out = crate::sizing_descriptor::to_cmake(&d);
        let depths = out
            .lines()
            .find(|l| l.starts_with("set(NROS_SIZING_ENDPOINT_DEPTH "))
            .unwrap();
        assert!(depths.contains("REFUSED"), "{depths}");
        assert_eq!(depths.matches(';').count(), 1, "{depths}");
        assert!(out.contains("set(NROS_SIZING_ENDPOINT_COUNT 2)"), "{out}");
    }

    #[test]
    fn the_summary_prints_a_refusal_rather_than_a_blank() {
        let s = summary(&desc());
        assert!(s.contains("heap_budget_bytes refused"), "{s}");
        // Absent prints as `absent`, never as a blank -- a blank column reads
        // as a value nobody bothered to fill in, and those are the two states
        // `Fact` exists to keep apart.
        assert!(s.contains("max_fields        absent"), "{s}");
        assert!(s.contains("unbounded"), "{s}");
    }

    /// Every field default, so a test states only what it is about.
    fn args() -> SizingDescriptorArgs {
        SizingDescriptorArgs {
            descriptor: None,
            output_cmake: None,
            from_model: Vec::new(),
            composed_entry: Vec::new(),
            build_dir: None,
            entry: None,
            image: None,
            metadata: None,
            workspace: None,
            rmw: None,
            target_triple: None,
            host_build: false,
            heap_budget_bytes: None,
            board_rx_frame_cost_us: None,
            board_rx_floor_us: None,
            // phase-457 W0.b — `None`, so every case exercises the PER-MODE default
            // the cmake callers rely on rather than overriding it.
            road: None,
            sched_task_record: None,
            from_leaf: None,
            leaf_image: None,
            entity_cmake: None,
            owned_entry: None,
            census_not_taken: false,
            // phase-457-payload W2 -- no tables: the payload class refuses,
            // naming the missing registration (issue 1393 closed the road).
            bound_inventory: Vec::new(),
        }
    }

    #[test]
    fn a_missing_descriptor_is_an_error_not_an_empty_projection() {
        let dir = tempfile::tempdir().unwrap();
        let err = run(SizingDescriptorArgs {
            descriptor: Some(dir.path().join("nope.toml")),
            output_cmake: Some(dir.path().join("out.cmake")),
            ..args()
        })
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("no sizing descriptor"),
            "{err:#}"
        );
        assert!(!dir.path().join("out.cmake").exists());
    }

    /// phase-454 W14 — a model that describes no wiring writes NOTHING and
    /// exits 0.
    ///
    /// "No contract, no change" is W12's own control, and this is the only
    /// place it can be asserted on the model road: every consumer treats a
    /// NAMED-but-absent descriptor as a hard error, so a file written here for
    /// an image with nothing to say would have to be all-refused — which moves
    /// the `[meta] basis` every one of them guards on in order to say nothing.
    #[test]
    fn a_model_with_no_wiring_writes_no_descriptor_and_does_not_fail() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("system_model.yaml");
        // A REAL empty model, serialised from the shared type rather than
        // hand-written: a hand-written stub that fails to parse would red this
        // test for the wrong reason and read exactly like the right one.
        let empty = ros_launch_manifest_model::SystemModel::default();
        std::fs::write(&model, serde_yaml_ng::to_string(&empty).unwrap()).unwrap();
        // phase-556 W13 -- the image opts out of the stock node interfaces,
        // which would otherwise be a fact to state.
        std::fs::write(
            model
                .parent()
                .unwrap()
                .join(nros_orchestration_ir::overlay::OVERLAY_FILE),
            format!(
                "[meta]\nversion = {}\n[system]\nnode_interfaces = \"none\"\n",
                nros_orchestration_ir::overlay::OVERLAY_VERSION
            ),
        )
        .unwrap();
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![model],
            build_dir: Some(build_dir.clone()),
            entry: Some("nobody".into()),
            ..args()
        })
        .expect("a model with no wiring is a normal state, not a broken configure");
        assert!(
            !nros_sizing_descriptor::descriptor_path(&build_dir, "nobody").exists(),
            "an image with nothing to declare must get no descriptor at all"
        );
    }

    /// Issue 2700 -- the CMAKE road (C/C++ entry, Zephyr bake), which names
    /// its image with `-DNROS_IMAGE`. Each image's own `features` and
    /// `node_interfaces` reach the build (`codegen entry`'s plan, and the
    /// capability list `config show` / `codegen-system` lower) and this verb's
    /// descriptor (`--from-model --image`).
    #[test]
    fn the_cmake_road_builds_and_sizes_each_images_own_features() {
        use crate::orchestration::facade::image_features_fixture as fx;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        let model = config.join("system_model.yaml");
        std::fs::write(&model, fx::MODEL).unwrap();
        std::fs::write(
            config.join(nros_orchestration_ir::overlay::OVERLAY_FILE),
            fx::overlay().render(),
        )
        .unwrap();
        let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
            toml::from_str(fx::SYSTEM).unwrap();
        for case in fx::CASES {
            // The build half.
            let plan = crate::codegen::entry::plan_from_model(
                &model,
                Some("linux".into()),
                Some(case.image),
            )
            .expect("plan");
            assert_eq!(plan.param_services, case.param, "{}", case.image);
            case.assert_axes(
                &sys.with_image_features(Some(case.image))
                    .effective_features(),
            );
            // The sizing half.
            let build_dir = dir.path().join("build").join(case.image);
            run(SizingDescriptorArgs {
                from_model: vec![model.clone()],
                build_dir: Some(build_dir.clone()),
                entry: Some("img".into()),
                image: Some(case.image.into()),
                ..args()
            })
            .expect("descriptor");
            case.assert_families(&fx::families_at(&nros_sizing_descriptor::descriptor_path(
                &build_dir, "img",
            )));
        }
    }

    // ---- RFC-0100 D12 (issue 1649) — the RUNTIME descriptor -------------

    /// A model YAML with a `/listener` subscribing `/chatter` (contract QoS
    /// `reliability`) and, when `with_talker`, a `/talker` publishing it.
    fn runtime_model(with_talker: bool, reliability: &str) -> String {
        let talker_node = if with_talker {
            "    /talker:\n      scope: system.launch.xml\n      pkg: demo\n      exec: talker\n      node_name: talker\n"
        } else {
            ""
        };
        let talker_pub = if with_talker {
            "      pub:\n      - /talker/out\n"
        } else {
            ""
        };
        format!(
            "meta:\n  version: 1\nstructure:\n  nodes:\n{talker_node}    /listener:\n      scope: system.launch.xml\n      pkg: demo\n      exec: listener\n      node_name: listener\n  topics:\n    /chatter:\n      type: std_msgs/msg/Int32\n{talker_pub}      sub:\n      - /listener/in\ncontracts:\n  sub_endpoints:\n    /listener/in:\n      qos:\n        history: keep_last\n        depth: 1\n        reliability: {reliability}\n"
        )
    }

    fn write_model(dir: &std::path::Path, name: &str, yaml: &str) -> std::path::PathBuf {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("system_model.yaml");
        std::fs::write(&p, yaml).unwrap();
        p
    }

    /// THE ACCEPTANCE (issue 1649): two entries share one runtime, and the
    /// LAST one's model is the SMALLER -- it launches only the listener. A
    /// last-writer-wins composition (issue 1600's defect, one artifact over)
    /// would describe one node and no publisher; the runtime descriptor holds
    /// the UNION, names itself, and lists both entries.
    #[test]
    fn a_shared_runtime_descriptor_holds_the_union_with_the_smaller_entry_last() {
        let dir = tempfile::tempdir().unwrap();
        let big = write_model(dir.path(), "big", &runtime_model(true, "reliable"));
        let small = write_model(dir.path(), "small", &runtime_model(false, "reliable"));
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![big, small],
            composed_entry: vec!["big_entry".into(), "small_entry".into()],
            build_dir: Some(build_dir.clone()),
            entry: Some("shared-runtime".into()),
            host_build: true,
            ..args()
        })
        .unwrap();
        let path = nros_sizing_descriptor::runtime_descriptor_path(&build_dir);
        let desc = nros_sizing_descriptor::read(&path).unwrap();
        assert_eq!(desc.meta.entry, "shared-runtime");
        assert_eq!(
            desc.meta.composed_entries(),
            ["big_entry".to_string(), "small_entry".to_string()]
        );
        assert_eq!(
            desc.image.node_count().stated().copied(),
            Some(2),
            "the union holds both nodes, though the LAST model launches one"
        );
        assert!(
            desc.endpoints
                .iter()
                .any(|e| e.kind == nros_sizing_descriptor::EndpointKind::Publisher),
            "the bigger image's publisher must be in the runtime's table"
        );
        let sub = desc
            .endpoints
            .iter()
            .find(|e| e.kind == nros_sizing_descriptor::EndpointKind::Subscription)
            .expect("the subscription row");
        assert!(
            sub.reliability().is_stated(),
            "two images that AGREE keep the policy"
        );
        // Neither entry's own file is written by the runtime write, and the
        // runtime's never lands at an entry's path.
        assert!(!nros_sizing_descriptor::descriptor_path(&build_dir, "big_entry").exists());
        assert!(!nros_sizing_descriptor::descriptor_path(&build_dir, "small_entry").exists());
    }

    /// D12 rule 2 through the verb: two images state DIFFERENT reliability for
    /// one endpoint, and the runtime descriptor refuses it naming both models
    /// rather than keeping either (the Rust declared-QoS check reads it).
    #[test]
    fn a_shared_runtime_descriptor_refuses_a_policy_its_entries_disagree_on() {
        let dir = tempfile::tempdir().unwrap();
        let a = write_model(dir.path(), "a", &runtime_model(true, "reliable"));
        let b = write_model(dir.path(), "b", &runtime_model(false, "best_effort"));
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![a, b],
            composed_entry: vec!["a_entry".into(), "b_entry".into()],
            build_dir: Some(build_dir.clone()),
            entry: Some("shared-runtime".into()),
            host_build: true,
            ..args()
        })
        .unwrap();
        let desc = nros_sizing_descriptor::read(&nros_sizing_descriptor::runtime_descriptor_path(
            &build_dir,
        ))
        .unwrap();
        let sub = desc
            .endpoints
            .iter()
            .find(|e| e.kind == nros_sizing_descriptor::EndpointKind::Subscription)
            .unwrap();
        let rel = sub.reliability();
        let why = rel.refusal().expect("a disagreement refuses");
        assert!(why.contains("a/system_model.yaml"), "{why}");
        assert!(why.contains("b/system_model.yaml"), "{why}");
        // The depth both state alike stays stated -- per FACT, not per row.
        assert_eq!(sub.depth().stated().copied(), Some(1));
    }

    /// No model wired ⇒ no runtime file, and a stale one is REMOVED: the
    /// cmake side names whatever is at the runtime path to cargo.
    #[test]
    fn a_runtime_with_no_wired_model_writes_nothing_and_clears_a_stale_file() {
        let dir = tempfile::tempdir().unwrap();
        let empty = ros_launch_manifest_model::SystemModel::default();
        let m = write_model(dir.path(), "e", &serde_yaml_ng::to_string(&empty).unwrap());
        let model = &m;
        // phase-556 W13 -- the image opts out of the stock node interfaces,
        // which would otherwise be a fact to state.
        std::fs::write(
            model
                .parent()
                .unwrap()
                .join(nros_orchestration_ir::overlay::OVERLAY_FILE),
            format!(
                "[meta]\nversion = {}\n[system]\nnode_interfaces = \"none\"\n",
                nros_orchestration_ir::overlay::OVERLAY_VERSION
            ),
        )
        .unwrap();
        let build_dir = dir.path().join("build");
        let stale = nros_sizing_descriptor::runtime_descriptor_path(&build_dir);
        std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
        std::fs::write(&stale, "schema_version = 2\n").unwrap();
        run(SizingDescriptorArgs {
            from_model: vec![m],
            composed_entry: vec!["x".into(), "y".into()],
            build_dir: Some(build_dir.clone()),
            entry: Some("shared-runtime".into()),
            ..args()
        })
        .unwrap();
        assert!(
            !stale.exists(),
            "a stale runtime descriptor must not survive"
        );
    }

    /// Several models with no `--composed-entry` is a caller error, not a
    /// silent pick of one.
    #[test]
    fn several_models_without_entries_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = write_model(dir.path(), "a", &runtime_model(true, "reliable"));
        let err = run(SizingDescriptorArgs {
            from_model: vec![a.clone(), a],
            build_dir: Some(dir.path().join("build")),
            entry: Some("e".into()),
            ..args()
        })
        .unwrap_err();
        assert!(format!("{err:#}").contains("composed-entry"), "{err:#}");
    }

    /// A model that publishes `/chatter` from node `/talker`, so
    /// `EntityInventory::from_model` describes exactly ONE component.
    fn model_with_one_contracted_node() -> ros_launch_manifest_model::SystemModel {
        use ros_launch_manifest_model::{SystemModel, TopicWiring};
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/chatter".to_string(),
            TopicWiring {
                msg_type: "std_msgs/msg/String".to_string(),
                publishers: vec!["/talker/pub_out".to_string()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        m
    }

    /// phase-457 W0 (issue 1407) — the model-written descriptor must derive over
    /// the SAME component set `nros ws entity-inventory` derives over.
    ///
    /// **The reproduction, and it fails before the composition exists.** The
    /// contract describes one node; `nano_ros_node_register()` put THREE
    /// components in `nros-metadata.json`, which is the population the node
    /// table has to hold. Deriving over the contract's set alone states
    /// `node_count = 1` for an image that creates three nodes, and a short
    /// `NROS_EXECUTOR_MAX_NODES` is `NodeError::NodeTableFull` at boot — the
    /// direction RFC-0100 D6 exists to keep a descriptor out of.
    ///
    /// The metadata carries no `entities` key (that producer retired in
    /// phase-412 and the field with it in phase-454 W9), so this is the LIVE
    /// shape of a cmake configure: rows whose declaration is `Absent` and whose
    /// only contribution is that they EXIST.
    #[test]
    fn a_component_the_contract_does_not_describe_still_counts_toward_the_node_table() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("system_model.yaml");
        std::fs::write(
            &model,
            serde_yaml_ng::to_string(&model_with_one_contracted_node()).unwrap(),
        )
        .unwrap();
        let metadata = dir.path().join("nros-metadata.json");
        std::fs::write(
            &metadata,
            r#"{"components":[
                 {"name":"talker","pkg":"talker_pkg","class":"talker_pkg::Talker"},
                 {"name":"worker","pkg":"worker_pkg","class":"worker_pkg::Worker"},
                 {"name":"relay","pkg":"relay_pkg","class":"relay_pkg::Relay"}
               ]}"#,
        )
        .unwrap();
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![model],
            metadata: Some(metadata),
            workspace: None,
            build_dir: Some(build_dir.clone()),
            entry: Some("island".into()),
            host_build: true,
            rmw: Some("zenoh".into()),
            ..args()
        })
        .expect("a contract was authored, so a descriptor is written");
        let desc = nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(
            &build_dir, "island",
        ))
        .expect("the descriptor was written");
        assert_eq!(
            desc.image.node_count().stated().copied(),
            Some(3),
            "the node table holds every REGISTERED component, not only the \
             contracted ones -- {:?}",
            desc.image.node_count()
        );
    }

    /// phase-457 W0 — the two producers derive over ONE inventory, checked by
    /// comparing the descriptor against the verb's own derivation.
    ///
    /// This is the invariant, not the node count: 1407's mechanism 1 is that the
    /// SETS differ, and any field either producer derives from the set inherits
    /// the difference. Comparing the composed `Derivation` with what the file
    /// says binds them without this test having to enumerate the fields.
    ///
    /// **What it cannot assert, measured here rather than assumed.** 1407's
    /// acceptance was written as "a component the metadata names and the
    /// contract does not makes the descriptor REFUSE". That shape no longer
    /// refuses on EITHER producer: issue 1402 reclassifies exactly it to
    /// `Declaration::NotLaunched`, which `derive` deliberately does not filter
    /// on, and phase-454 W9 retired the metadata `entities` key so every
    /// metadata row is `Absent` to begin with. So the composed refusal the two
    /// producers now share is unreachable from this input, and what the sharing
    /// actually buys is the COUNT below. If 1402's proxy for "launched" ever
    /// changes, this assertion is where the refusal reappears on both roads at
    /// once — which is the property the wave was for.
    #[test]
    fn the_descriptor_states_what_the_inventory_verb_derives() {
        let dir = tempfile::tempdir().unwrap();
        let m = model_with_one_contracted_node();
        let model = dir.path().join("system_model.yaml");
        std::fs::write(&model, serde_yaml_ng::to_string(&m).unwrap()).unwrap();
        let metadata = dir.path().join("nros-metadata.json");
        std::fs::write(
            &metadata,
            r#"{"components":[
                 {"name":"talker","pkg":"talker_pkg","class":"talker_pkg::Talker"},
                 {"name":"worker","pkg":"worker_pkg","class":"worker_pkg::Worker"}
               ]}"#,
        )
        .unwrap();

        // The verb's own composition, through the same two functions it calls.
        let decl = crate::cmd::entity_inventory::inventory_from_metadata_file(&metadata).unwrap();
        let model_inv = crate::entity_inventory::EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("wiring");
        let composed = decl.merged_per_kind_max(&model_inv);
        let knobs = composed.derive();
        let knobs = knobs.knobs().expect("the composed inventory derives");

        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![model],
            metadata: Some(metadata),
            workspace: None,
            build_dir: Some(build_dir.clone()),
            entry: Some("island".into()),
            host_build: true,
            ..args()
        })
        .unwrap();
        let desc = nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(
            &build_dir, "island",
        ))
        .unwrap();
        assert_eq!(
            desc.image.node_count().stated().copied(),
            Some(knobs.max_nodes),
            "the descriptor and `ws entity-inventory` must derive over one set"
        );
        assert_eq!(
            desc.image.subscriber_count().stated().copied(),
            Some(knobs.max_subscribers),
        );
    }

    /// The control: with no `--metadata`, the model stands alone and nothing
    /// changes. A configure that registered nothing has no metadata file, and
    /// the contract's set is then the whole truth.
    #[test]
    fn with_no_metadata_the_contract_alone_still_answers() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("system_model.yaml");
        std::fs::write(
            &model,
            serde_yaml_ng::to_string(&model_with_one_contracted_node()).unwrap(),
        )
        .unwrap();
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_model: vec![model],
            build_dir: Some(build_dir.clone()),
            entry: Some("island".into()),
            host_build: true,
            ..args()
        })
        .expect("written");
        let desc = nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(
            &build_dir, "island",
        ))
        .unwrap();
        assert_eq!(desc.image.node_count().stated().copied(), Some(1));
    }

    // --- W0.b: the standalone-leaf road (issues 1407 / 1378) ----------------

    /// Write a leaf whose `system.toml` declares `body`, and return the dir.
    ///
    /// The `CMakeLists.txt` is not decoration: `leaf_system::is_package_dir` is
    /// what separates a LEAF from a workspace BRINGUP, and a `system.toml` with
    /// no package manifest beside it is the latter — its images are chosen by the
    /// workspace builder, not by this reader. So a standalone cmake leaf is
    /// exactly "a `system.toml` beside a `CMakeLists.txt`", and that is the shape
    /// under test.
    fn leaf_with(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        let leaf = dir.join("action-server");
        std::fs::create_dir_all(&leaf).unwrap();
        std::fs::write(leaf.join("system.toml"), body).unwrap();
        std::fs::write(
            leaf.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.22)\nproject(leaf LANGUAGES C)\n",
        )
        .unwrap();
        leaf
    }

    /// phase-457 W0.b — the road issue 1378 measured FAILING now gets a
    /// descriptor, and the fact it failed on is in it.
    ///
    /// `examples/qemu-armv7a-nuttx/{c,cpp}/action-server`'s shape: one component,
    /// one declared action server, no bringup and no SystemModel. The action
    /// server's `/status` publisher is `TRANSIENT_LOCAL` whatever anything
    /// declares, so it owes a cache queryable — the FOURTH slot on an image sized
    /// to three, which is the boot failure. `transient_local_publishers` is the
    /// ONE rule that counts it, and the point of this wave is that the rule can
    /// now be fed from a descriptor on this road instead of only from an env
    /// carrier.
    #[test]
    fn a_standalone_leaf_declaration_gets_a_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = leaf_with(
            dir.path(),
            r#"
[system]
name = "nuttx_c_action_server"
rmw = "zenoh"

[[component]]
pkg = "nuttx_c_action_server"
class = "nuttx_c_action_server::ActionServer"
name = "fibonacci_action_server"
entities = ["action_server:example_interfaces/action/Fibonacci:/fibonacci"]

[image.qemu-armv7a-nuttx]
board = "qemu-armv7a-nuttx"
"#,
        );
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf),
            build_dir: Some(build_dir.clone()),
            entry: Some("c_action_server".into()),
            host_build: true,

            ..args()
        })
        .expect("a leaf that declares its entities gets a descriptor");

        let desc = nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(
            &build_dir,
            "c_action_server",
        ))
        .expect("the descriptor was written");
        assert_eq!(desc.endpoints.len(), 1, "{:?}", desc.endpoints);
        assert_eq!(desc.endpoints[0].kind, EndpointKind::ActionServer);
        assert_eq!(desc.endpoints[0].topic, "/fibonacci");
        // Issue 1378's fact, through the one rule that owns it.
        assert_eq!(
            nros_sizing_descriptor::transient_local_publishers(&desc).stated(),
            Some(&1),
            "an action server owes one cache queryable for its `/status`"
        );
        assert_eq!(desc.image.node_count().stated().copied(), Some(1));
    }

    /// phase-530 W7 (RFC-0120 D5, Ruling R37) -- a standalone cmake leaf's
    /// entity-inventory fragment is written by the SAME call that writes its
    /// descriptor, before any reader of the configure: `--entity-cmake` gets
    /// exactly the text `west-leaf-sizing` writes for a Zephyr C/C++ leaf
    /// (one composer, `leaf_declaration`), and a leaf that declares nothing
    /// gets no fragment, so the composer that reads its metadata still runs.
    #[test]
    fn from_leaf_writes_the_entity_fragment_before_the_configure_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = leaf_with(
            dir.path(),
            r#"
[system]
name = "leaf"
rmw = "zenoh"

[[component]]
name = "n"
entities = ["publisher:std_msgs/msg/String:/chatter", "timer"]

[image.i]
board = "qemu-armv7a-nuttx"
"#,
        );
        let build_dir = dir.path().join("build");
        let frag = build_dir.join("nros/entity_inventory.cmake");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf.clone()),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,
            entity_cmake: Some(frag.clone()),
            ..args()
        })
        .unwrap();
        let written = std::fs::read_to_string(&frag).expect("the fragment was written");
        let want = leaf_declaration(&leaf.canonicalize().unwrap(), None)
            .unwrap()
            .inventory
            .unwrap()
            .to_cmake();
        assert_eq!(written, want, "one composer, one text");

        // Write-if-changed: a second call with the same declaration keeps the
        // fragment's mtime (it is a configure dependency).
        let before = std::fs::metadata(&frag).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf.clone()),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,
            entity_cmake: Some(frag.clone()),
            ..args()
        })
        .unwrap();
        assert_eq!(
            std::fs::metadata(&frag).unwrap().modified().unwrap(),
            before,
            "equal bytes were rewritten"
        );
        assert!(
            written.contains("NROS_ENTITY_INVENTORY_STATUS \"derived\""),
            "{written}"
        );

        // A leaf that declares nothing: no fragment.
        let bare = dir.path().join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        let bare = leaf_with(
            &bare,
            r#"
[system]
name = "bare"
rmw = "zenoh"

[[component]]
name = "n"
entities = "defaults"

[image.i]
board = "qemu-armv7a-nuttx"
"#,
        );
        let bare_frag = dir.path().join("bare-build/nros/entity_inventory.cmake");
        run(SizingDescriptorArgs {
            from_leaf: Some(bare),
            build_dir: Some(dir.path().join("bare-build")),
            entry: Some("e".into()),
            host_build: true,
            entity_cmake: Some(bare_frag.clone()),
            ..args()
        })
        .unwrap();
        assert!(
            !bare_frag.exists(),
            "a leaf that declares nothing gets no fragment"
        );
    }

    /// The payload class stays REFUSED, and the refusal names the LEAF's input
    /// rather than a SystemModel this road does not have.
    ///
    /// A C or C++ leaf has no `generated/` bound table, so `wire_bound_bytes` is
    /// as unavailable here as on the model road — but telling its author that
    /// "the resolved SystemModel carries no message-bound inventory" points at an
    /// artifact that does not exist on their road, which is the diagnostic
    /// failure issue 1033 records one layer down.
    #[test]
    fn the_leaf_roads_refusal_names_the_declaration_not_a_model() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = leaf_with(
            dir.path(),
            r#"
[system]
name = "leaf"
rmw = "zenoh"

[[component]]
name = "n"
entities = ["subscription:std_msgs/msg/String:/chatter"]

[image.i]
board = "qemu-armv7a-nuttx"
"#,
        );
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,

            ..args()
        })
        .unwrap();
        let desc =
            nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(&build_dir, "e"))
                .unwrap();
        let why = desc.endpoints[0]
            .wire_bound_bytes()
            .refusal()
            .expect("the payload class is refused on this road")
            .to_string();
        assert!(why.contains("system.toml"), "{why}");
        assert!(why.contains("a standalone cmake leaf"), "{why}");
        assert!(
            !why.contains("resolved SystemModel"),
            "this road has no model, so its refusal must not name one: {why}"
        );
        // issue 1393 — the reason names the input that is MISSING (no table was
        // handed over), not a road-wide incapacity this road no longer has:
        // `--bound-inventory` reaches it too.
        assert!(why.contains("no message-bound table"), "{why}");
        assert!(!why.contains("issue 1393"), "{why}");

        // `registration_path` is refused on BOTH roads and for DIFFERENT reasons,
        // so the prose must not be shared. A model image has no one entry
        // language because it is several packages; a leaf is ONE package whose
        // language is perfectly well known, and what it cannot state is the CALL
        // SITE. Saying the model's reason here would name a fact that is not
        // missing, which is how a refusal stops being actionable.
        let reg = desc.endpoints[0]
            .registration_path()
            .refusal()
            .expect("the registration path is refused on this road")
            .to_string();
        assert!(reg.contains("CALL SITE"), "{reg}");
        assert!(
            !reg.contains("sidecars") && !reg.contains("issue 1594"),
            "a standalone leaf has no probe sidecar to join; that clause belongs to the \
             model road: {reg}"
        );

        // And `--road`'s DEFAULT is this mode's, not the model mode's. Passing no
        // `--road` here is deliberate: the bug this pins was a single clap
        // `default_value`, so a test that supplied the road explicitly could
        // never see it. Found by running the verb by hand and reading the file —
        // every refusal said "a cmake entry" on a road with no entry at all.
        assert!(
            why.contains(DEFAULT_LEAF_ROAD),
            "the leaf mode's default road must be `{DEFAULT_LEAF_ROAD}`: {why}"
        );
        assert!(
            !why.contains(DEFAULT_MODEL_ROAD),
            "the MODEL mode's road must not leak into a leaf refusal: {why}"
        );
    }

    /// EVERY `[[component]]` is a row, because `max_nodes` IS the component
    /// count. Collapsing a three-component leaf into one row would state a node
    /// table two slots short — the same under-count W0 closed on the model road.
    #[test]
    fn each_leaf_component_is_its_own_row() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = leaf_with(
            dir.path(),
            r#"
[system]
name = "leaf"
rmw = "zenoh"

[[component]]
name = "a"
entities = ["publisher:std_msgs/msg/String:/a"]

[[component]]
name = "b"
entities = ["subscription:std_msgs/msg/String:/b"]

[[component]]
name = "c"
entities = ["timer"]

[image.i]
board = "qemu-armv7a-nuttx"
"#,
        );
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,
            ..args()
        })
        .unwrap();
        let desc =
            nros_sizing_descriptor::read(&nros_sizing_descriptor::descriptor_path(&build_dir, "e"))
                .unwrap();
        assert_eq!(desc.image.node_count().stated().copied(), Some(3));
        // The timer is a component row and NOT an endpoint: it carries no type
        // and no topic, so no endpoint table can key on it.
        assert_eq!(desc.endpoints.len(), 2, "{:?}", desc.endpoints);
    }

    /// The control W12 owns: a leaf that declares NOTHING gets NO file.
    ///
    /// An all-refused descriptor would move the `[meta] basis` every consumer
    /// guards on in order to say nothing, and `entity-facts --leaf` abstains on
    /// exactly this input — the two roads must agree about when there is no
    /// answer, not only about what the answer is.
    ///
    /// RFC-0120 D4 -- on a C/C++ cross leaf "nothing" must be WRITTEN
    /// (`entities = "defaults"`): one that states no `entities` is counted by
    /// its census, and with no census taken that refuses, naming `take`.
    #[test]
    fn a_leaf_that_declares_no_entities_gets_no_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let system = |entities: &str| {
            format!(
                "[system]\nname = \"leaf\"\nrmw = \"zenoh\"\nnode_interfaces = \"none\"\n\n\
                 [[component]]\nname = \"n\"\n{entities}\n[image.i]\nboard = \"qemu-armv7a-nuttx\"\n"
            )
        };
        let leaf = leaf_with(dir.path(), &system(""));
        let refused = run(SizingDescriptorArgs {
            from_leaf: Some(leaf.clone()),
            build_dir: Some(dir.path().join("build")),
            entry: Some("e".into()),
            host_build: true,
            ..args()
        })
        .expect_err("stating nothing is the census, and there is none");
        assert!(
            format!("{refused:#}").contains("entity-census take --leaf"),
            "{refused:#}"
        );
        let leaf = leaf_with(dir.path(), &system("entities = \"defaults\""));
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,
            ..args()
        })
        .expect("declaring nothing is a normal state, not a broken configure");
        assert!(
            !nros_sizing_descriptor::descriptor_path(&build_dir, "e").exists(),
            "an image with nothing to declare must get no descriptor at all"
        );
    }

    /// A CARGO leaf keeps `nros sync`'s descriptor, which states strictly more.
    ///
    /// Twelve leaves in the tree carry both a `CMakeLists.txt` and a `[package]`
    /// manifest, and for those the two producers can resolve the SAME path.
    /// Overwriting the richer file with one that refuses the whole payload class
    /// is an UNDER-statement — the direction RFC-0100 D6 exists to keep out of
    /// this artifact. Decided from the MANIFEST, not from whether a file happens
    /// to be on disk: a file-state test is not idempotent across configures.
    #[test]
    fn a_cargo_leaf_keeps_the_descriptor_sync_writes() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = leaf_with(
            dir.path(),
            r#"
[system]
name = "leaf"
rmw = "zenoh"

[[component]]
name = "n"
entities = ["publisher:std_msgs/msg/String:/a"]

[image.i]
board = "qemu-armv7a-nuttx"
"#,
        );
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"leaf\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let build_dir = dir.path().join("build");
        run(SizingDescriptorArgs {
            from_leaf: Some(leaf),
            build_dir: Some(build_dir.clone()),
            entry: Some("e".into()),
            host_build: true,
            ..args()
        })
        .expect("standing down is not a failure");
        assert!(
            !nros_sizing_descriptor::descriptor_path(&build_dir, "e").exists(),
            "the cargo road's producer has every input this one lacks"
        );
    }

    /// Neither `--descriptor` nor `--from-model` is an error naming both.
    #[test]
    fn the_verb_names_both_modes_when_given_neither() {
        let err = run(args()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("--descriptor"), "{msg}");
        assert!(msg.contains("--from-model"), "{msg}");
    }
}
