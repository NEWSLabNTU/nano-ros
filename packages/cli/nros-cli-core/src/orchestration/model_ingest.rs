//! RFC-0052 / phase-296 W1 — SystemModel ingestion.
//!
//! `nros codegen-system --model system_model.yaml` consumes the checked
//! artifact play_launch `resolve` emits (RFC-0050): the model's execution
//! layer REPLACES the bringup's `[tasks.*]` + `[[node_overrides]]` before
//! the existing `resolve_system_sched_tasks` pipeline runs — same resolver, same
//! `nros-plan.json`, same `run_sched_tasks` output as the `system.toml`-authored
//! equivalent, by construction.
//!
//! Schema note: the sched task tables exist twice by design — the shared
//! `ros-launch-manifest-sched::TaskDef` (authoring + model schema, both
//! projects vendor it) and `nros-orchestration-ir::SchedTaskDef` (the no_std
//! resolver input the proc-macro also uses). This module is the ONE
//! conversion point. Its mirror-drift guard,
//! ~~`sched_task_roundtrip_covers_every_field`~~ (issue-0160 lesson, applied
//! cross-repo), is gone, and nothing has replaced it.

use std::{collections::BTreeMap, path::Path};

use eyre::{Result, WrapErr, bail};
// RFC-0052 — `sched_task_from_model` moved to nros-orchestration-ir (the shared home
// for the CLI codegen + the nros::main! proc-macro); re-exported here so the
// existing `model_ingest::sched_task_from_model` call sites and tests keep working.
pub use nros_orchestration_ir::sched_task_from_model;
use nros_orchestration_ir::{CallbackGroupDecl, CallbackGroupOverride, NodeOverride};
use ros_launch_manifest_model::SystemModel;

use serde_json::Value as JsonValue;

use crate::orchestration::{cargo_metadata_schema::SystemToml, source_metadata::SourceMetadata};

/// Load + schema-gate a SystemModel, RESOLVING it from the bringup's inputs
/// when no build has produced one.
///
/// The model is an intermediate artifact (phase-330): a consumer asks for it by
/// its inputs and never requires the user to have produced one. This is the
/// same rule `nros::main!` follows — `model_location::ensure_model` is the one
/// implementation both use — extended here so the CMake path gets it too.
/// `nano_ros_entry(LAUNCH …)` shells out to `nros codegen entry`, which landed
/// on this function and died with
///
/// ```text
/// Error: read SystemModel …/config/system_model.yaml
///   No such file or directory (os error 2)
/// ```
///
/// for a bringup whose `system.toml` and launch file were sitting right there
/// (issue 0414, the CMake half).
///
/// A conventional model path is `<bringup>/config/<name>.yaml`, which is how
/// `model_location` builds its search paths in the first place — so the bringup
/// is recoverable from the path when the file is absent. A path of any other
/// shape (a temp file a caller resolved itself) exists by construction, so the
/// fallback never sees it.
///
/// `image` is the `[image.<id>]` the caller reads the model FOR
/// ([`nros_orchestration_ir::overlay::LoadedModel::image`]); `None` when it
/// reads no image's switches.
pub fn load_model(
    path: &Path,
    image: Option<&str>,
) -> Result<nros_orchestration_ir::overlay::LoadedModel> {
    let resolved: std::borrow::Cow<'_, Path> = if path.is_file() {
        std::borrow::Cow::Borrowed(path)
    } else {
        let bringup_dir = path
            .parent()
            .and_then(|config| config.parent())
            .ok_or_else(|| eyre::eyre!("read SystemModel {}: no such file", path.display()))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| eyre::eyre!("read SystemModel {}: no file name", path.display()))?;
        let model_rel = format!("config/{name}");
        let (produced, _inputs) =
            nros_orchestration_ir::model_location::ensure_model(bringup_dir, &model_rel)
                .map_err(|e| eyre::eyre!("resolve SystemModel for {}: {e}", path.display()))?;
        std::borrow::Cow::Owned(produced)
    };
    let yaml = std::fs::read_to_string(resolved.as_ref())
        .wrap_err_with(|| format!("read SystemModel {}", resolved.display()))?;
    let model = SystemModel::from_yaml_str(&yaml)
        .map_err(|e| eyre::eyre!("load SystemModel {}: {e}", resolved.display()))?;
    // phase-486 W3 — the nano-ros facts travel beside the model, not in it.
    nros_orchestration_ir::overlay::LoadedModel::with_overlay_beside(
        model,
        resolved.as_ref(),
        image,
    )
    .map_err(|e| eyre::eyre!("{e}"))
}

/// Bare node name from a model FQN (`/ns/node` → `node`).
fn bare(fqn: &str) -> &str {
    fqn.rsplit('/').next().unwrap_or(fqn)
}

/// Apply the model's execution layer onto the bringup system: sched tasks
/// replace `[tasks.*]`, bindings become `[[node_overrides]]` rows.
///
/// Binding keys are `<node FQN>` (whole node → every declared group) or
/// `<node FQN>/<callback group>`. Fail-loud (RFC-0052): a binding that
/// names no known component, or a group the node never declares, is an
/// error — never a silent no-op.
pub fn apply_model_execution(
    system: &mut SystemToml,
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
) -> Result<()> {
    system.sched_tasks = model
        .execution
        .tasks
        .iter()
        .map(|(name, t)| (name.clone(), sched_task_from_model(t, target_rtos)))
        .collect();
    // The contract's `miss.action` is the source of `deadline_policy`; the
    // one lowering every road that builds this table applies.
    nros_orchestration_ir::violation_agreement::apply_contract_deadline_policies(
        model,
        &mut system.sched_tasks,
    )
    .map_err(|e| eyre::eyre!("{e}"))?;

    let component_names: Vec<&str> = system.components.iter().map(|c| c.name.as_str()).collect();

    let mut overrides: BTreeMap<String, Vec<CallbackGroupOverride>> = BTreeMap::new();
    for (key, sched_task) in &model.execution.bindings {
        if !model.execution.tasks.contains_key(sched_task) {
            bail!("SystemModel binding '{key}' references undeclared sched task '{sched_task}'");
        }
        // `<FQN>/<group>` vs `<FQN>`: the segment before the last is the
        // node when the last segment matches one of its declared groups.
        let (node, groups): (String, Vec<String>) = {
            let node_level = bare(key);
            if component_names.contains(&node_level) {
                // whole-node binding → every declared group (or the
                // implicit default group when none are declared).
                let declared = callback_groups
                    .get(node_level)
                    .map(|gs| gs.iter().map(|g| g.id.clone()).collect::<Vec<_>>())
                    .unwrap_or_default();
                if declared.is_empty() {
                    bail!(
                        "SystemModel binding '{key}': node '{node_level}' declares no \
                         callback groups to bind (whole-node sched-task binding needs at least \
                         the node's group declarations in its package metadata)"
                    );
                }
                (node_level.to_string(), declared)
            } else if let Some((node_part, group)) = key.rsplit_once('/')
                && !bare(node_part).is_empty()
            {
                let node = bare(node_part).to_string();
                if !component_names.contains(&node.as_str()) {
                    bail!(
                        "SystemModel binding '{key}': no component named '{node}' \
                         in the bringup (components: {component_names:?})"
                    );
                }
                let declared = callback_groups.get(&node);
                if !declared.is_some_and(|gs| gs.iter().any(|g| g.id == group)) {
                    bail!(
                        "SystemModel binding '{key}': node '{node}' declares no \
                         callback group '{group}'"
                    );
                }
                (node, vec![group.to_string()])
            } else {
                bail!(
                    "SystemModel binding '{key}': no component named '{node_level}' \
                     in the bringup (components: {component_names:?})"
                );
            }
        };
        let entry = overrides.entry(node).or_default();
        for g in groups {
            entry.push(CallbackGroupOverride {
                id: g,
                sched_task: sched_task.clone(),
            });
        }
    }
    // ISSUE 0398 — the other direction, which was silent.
    //
    // A binding that names no component already bails above. The reverse never
    // did: a `[[component]]` that declares `group_tasks` and matches NO launch
    // node produces no binding at all, so there is nothing here to reject, and
    // the node quietly runs on the default sched task.
    //
    // That is not hypothetical. `[[component]].name` is an instance id that must
    // be unique across a bringup, while the launch node keeps the plain role
    // name — phase-331's consolidation made all 20 of `features/`'s component
    // names differ from all 8 of its launch node names. The params projection
    // survived only because rlm v0.1.2 added a package-based fallback and emits
    // a diagnostic when even that misses; `group_tasks` has neither. The first
    // consolidated workspace to declare one would have lost its sched tasks with no
    // trace.
    //
    // The matching rule itself belongs upstream (the resolver decides which node
    // a component binds to). What belongs HERE is refusing to bake a declaration
    // that reached nothing.
    // ABSENT-IN-VARIANT is not the same as RENAMED, and only the second is a
    // defect. A bringup is a CATALOG: `features/` declares 20 components and
    // each of its 8 launches uses a handful, so most components legitimately
    // reach no node in any given model (`realtime-cpp`'s `aux_node` is in the
    // freertos launch and not the native one). Failing on that would make a
    // multi-variant bringup unbakeable.
    //
    // The rename hazard has a signature that tells them apart: the model DOES
    // contain a node from the component's package, under a different name. That
    // is a component whose node is right there and did not match — the phase-331
    // shape — and it is an error. A package with no node in this model is simply
    // not part of this variant.
    let bound: std::collections::BTreeSet<&str> = overrides.keys().map(|s| s.as_str()).collect();
    let renamed: Vec<String> = system
        .components
        .iter()
        .filter(|c| !c.group_tasks.is_empty() && !bound.contains(c.name.as_str()))
        .filter_map(|c| {
            let node = model
                .structure
                .nodes
                .iter()
                .find(|(_, n)| n.pkg.as_deref() == Some(c.pkg.as_str()))?;
            Some(format!(
                "`{}` (its package `{}` runs in this model as `{}`)",
                c.name, c.pkg, node.0
            ))
        })
        .collect();
    if !renamed.is_empty() {
        bail!(
            "these `[[component]]`s declare `group_tasks` that reached no node, while a node \
             of the SAME PACKAGE is in the resolved model: {}. A component binds to a launch \
             node by NAME (`[[component]].name` vs the node's `name=`), so a component renamed \
             for workspace-wide uniqueness stops matching its own node and its sched tasks fall back \
             to the default silently. Give the node the component's name, or bind \
             it with an explicit `[[node_overrides]]`. (A component whose package has no node \
             here is simply absent from this variant, and is not an error.)",
            renamed.join(", ")
        );
    }

    system.node_overrides = overrides
        .into_iter()
        .map(|(name, callback_groups)| NodeOverride {
            name,
            callback_groups,
        })
        .collect();
    Ok(())
}

/// phase-296 W5.5 follow-up — the RFC-0052 realizer as the DERIVED-schedule
/// path: when the model declares NO `execution.tasks`, derive per-node sched tasks
/// from the contract layer (`node_paths` + criticality) via the shared
/// platform-agnostic core + the RTOS realizer, and synthesize them into the
/// bringup as ordinary `[tasks.*]` + `[[node_overrides]]` rows so the ENTIRE
/// existing pipeline (resolve_system_sched_tasks → validation → plan → run_sched_tasks)
/// consumes them unchanged.
///
/// issue 1426 — AUTHORED still wins, per FACT rather than per TABLE. This used
/// to run only when `model.execution.tasks` was empty and to ASSIGN over
/// whatever was there; it now runs whenever
/// [`nros_orchestration_ir::derive::placement_is_unauthored`] holds and MERGES:
/// derived `derived-<node>` sched tasks are added, allocated placements are installed
/// on the authored sched tasks that asked for one, and an authored placement that
/// beat a rank is printed. With an empty authored table `extend` is `assign`,
/// so the no-sched-task road is unchanged.
///
/// The board capability (`SchedCaps`) honors the per-deploy `edf` knob
/// (`Deploy.extra["edf"]`, RFC-0052 §"CAPS provenance"): entries carrying the
/// knob must agree, else the bake fails loud. Every degradation the realizer
/// records is printed — a guarantee weakening is never silent.
///
/// Returns the number of sched tasks this call ALLOCATED a priority for — derived
/// sched tasks plus authored sched tasks whose placement it filled (0 = nothing schedulable;
/// the bake proceeds exactly as before).
pub fn derive_execution_from_contracts(
    system: &mut SystemToml,
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
) -> Result<(usize, Vec<crate::orchestration::plan::PlanSchedWarning>)> {
    derive_execution_in_plan(
        system,
        model,
        target_rtos,
        callback_groups,
        None,
        &nros_orchestration_ir::derive::ImageFacts::default(),
        &crate::codegen::entry::RtRequest::default(),
    )
}

/// The `PlanSchedWarning::dim` of a node the derived schedule could not bind
/// because it declares no callback groups (issue 1371).
pub const GROUPLESS_DIM: &str = "callback_groups";

/// [`derive_execution_from_contracts`], allocating out of the priority plan the
/// caller resolved from the image's `.config` (issue 1508); `None` is the sched task
/// key's projection.
pub fn derive_execution_in_plan(
    system: &mut SystemToml,
    model: &SystemModel,
    target_rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    priority_plan: Option<&nros_orchestration_ir::priority_plan::PriorityPlan>,
    facts: &nros_orchestration_ir::derive::ImageFacts,
    rt: &crate::codegen::entry::RtRequest,
) -> Result<(usize, Vec<crate::orchestration::plan::PlanSchedWarning>)> {
    // The derive CORE lives in `nros-orchestration-ir` (shared with the
    // `nros::main!` proc-macro so pure-cargo Rust entries derive identically).
    // This wrapper surfaces the recorded degradations + groupless notes on
    // stderr and mutates the bringup `SystemToml` — behavior-identical to the
    // pre-relocation inline version.
    // #6319 -- the image facts this road resolved (the RMW's dispatch).
    // RFC-0151 D6 -- the one driver; this road only renders its result.
    let compiled = nros_rt_driver::compile(
        &nros_rt_driver::Inputs {
            model,
            callback_groups,
            facts,
        },
        &nros_rt_driver::Target {
            rtos: target_rtos,
            priority_plan,
        },
        &nros_rt_driver::Options {
            // RFC-0151 D4 -- the bringup's `[lints]` table, which is this
            // road's whole table.
            lints: nros_rt_driver::lint_table(&system.lints, "system.toml")
                .map_err(|e| eyre::eyre!("codegen-system: {e}"))?,
            ..rt.options.clone()
        },
    );
    // RFC-0151 D7 -- written before any stop below, as the entry road does.
    rt.write(&compiled)
        .map_err(|e| eyre::eyre!("codegen-system: {e}"))?;
    let report = compiled.report("codegen-system");
    let derived = compiled.schedule;
    // Issue 0259 — surface on stderr AND carry into the plan. stderr is for the
    // person watching this bake; the plan is for everyone who reads the system
    // afterwards, and a verdict that exists only in scrollback cannot be
    // audited.
    // issue 2432 - the derived table, in the line every road prints.
    for line in nros_orchestration_ir::entry_groups::derived_lines(&derived, target_rtos) {
        eprintln!("codegen-system: {line}");
    }
    let mut warnings = Vec::new();
    // RFC-0151 D4: the driver codes and levels every finding; this road prints.
    // A refusal is one of them, at `forbid`: a safety image whose schedule
    // cannot back its guarantee stops here, before the bringup is written.
    for line in &report.lines {
        eprintln!("{line}");
    }
    if let Some(error) = report.error {
        bail!("{error}");
    }
    for d in &derived.degradations {
        warnings.push(crate::orchestration::plan::PlanSchedWarning {
            node: d.node.clone(),
            dim: d.dim.to_string(),
            reason: d.reason.clone(),
        });
    }
    // Issue 1371 — and a groupless note goes into the plan too. It is a
    // verdict about one node with a reason, the shape `PlanSchedWarning` was
    // written for; on stderr alone it took four artifacts to establish that an
    // image's every callback ran on the default sched task.
    for name in &derived.groupless_notes {
        eprintln!(
            "codegen-system: derived-schedule note — node '{}' declares no \
             callback groups; it stays on the default sched task",
            name
        );
        warnings.push(crate::orchestration::plan::PlanSchedWarning {
            node: name.clone(),
            dim: GROUPLESS_DIM.to_string(),
            reason: "declares no callback groups, so the derived schedule has nothing \
                     to bind it to: its callbacks stay on the default sched task"
                .to_string(),
        });
    }
    // issue 1426 — "authored wins" may not win silently. Same channel as a
    // degradation, and into the plan for the same reason (issue 0259): the
    // person who wrote the number is the one who needs to see what it beat.
    for s in &derived.shadowed {
        // The allocation rule is RFC-0079.
        let reason = format!(
            "`[tasks.{}]` authors priority {} for this board, so it wins; the \
             contract's rank would have allocated {}. Remove every platform \
             sub-table from that sched task to have the priority allocated instead.",
            s.sched_task, s.authored, s.allocated
        );
        eprintln!(
            "codegen-system: authored priority wins — {} [priority]: {reason}",
            s.node
        );
        warnings.push(crate::orchestration::plan::PlanSchedWarning {
            node: s.node.clone(),
            dim: "priority".to_string(),
            reason,
        });
    }
    let n = derived.sched_tasks.len() + derived.placements.len();
    // MERGE, never assign (issue 1426). A derived sched task is named
    // `derived-<node>`, which no author writes, so `extend` cannot clobber an
    // authored row; a placement is installed on the authored sched task that asked
    // for it, leaving its head facts alone.
    system.sched_tasks.extend(derived.sched_tasks);
    for (sched_task, spec) in derived.placements {
        if let Some(def) = system.sched_tasks.get_mut(&sched_task) {
            nros_orchestration_ir::install_placement(def, target_rtos, spec);
        }
    }
    system.node_overrides.extend(derived.overrides);
    Ok((n, warnings))
}

/// Issue 0257 — read `[package.metadata.nros.entry] max_callbacks` from an
/// entry pkg's `Cargo.toml`. `None` for a non-Cargo (C/C++) bringup, an absent
/// key, or anything unparseable: the caller then compares against the build
/// default, which is exactly what such an entry compiles with.
pub fn declared_max_callbacks(manifest_path: &Path) -> Option<usize> {
    if manifest_path.file_name()? != "Cargo.toml" {
        return None;
    }
    let raw = std::fs::read_to_string(manifest_path).ok()?;
    let v: toml::Value = toml::from_str(&raw).ok()?;
    let n = v
        .get("package")?
        .get("metadata")?
        .get("nros")?
        .get("entry")?
        .get("max_callbacks")?
        .as_integer()?;
    (n > 0).then_some(n as usize)
}

/// phase-307 W4 — `(package, executable)` → recorded callback slots, the key
/// `SystemModel::structure.nodes` entries carry as `pkg` + `exec`.
///
/// The accounting itself lives in `nros_orchestration_ir::sidecar_slots`, NOT
/// here: the `nros::main!` macro reads the same sidecars, and the two bakes
/// must agree — this one REFUSES an over-capacity system while the macro SIZES
/// the executor, so a disagreement is an image that passes this check and dies
/// at boot anyway. Same reasoning that already shares `count_callbacks`.
pub fn metadata_slot_counts(metadata: &[JsonValue]) -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    for md in metadata {
        let Some((key, slots)) = nros_orchestration_ir::sidecar_slots::slots_of_component(md)
        else {
            continue;
        };
        // A component declaring several nodes contributes all of them under
        // one executable; several sidecars for one executable would be a
        // producer bug, so take the max rather than silently halving a count.
        let entry = out.entry(key).or_insert(0usize);
        *entry = (*entry).max(slots);
    }
    out
}

/// Read + parse every source-metadata sidecar the workspace carries.
///
/// Unparseable sidecars are SKIPPED with a warning rather than failing the
/// bake: the fallback is the SystemModel bound, which is merely less precise,
/// and a bake that dies because a stale sidecar exists would be a worse
/// failure than the one this phase set out to fix.
///
/// GitHub #7683 -- a `<component>.json` whose launch variants differ in
/// structure (`variants.dominates: false`) does not stand for them, so EVERY
/// variant it lists is returned in its place, through the rule the
/// `nros::main!` macro reads them by
/// (`nros_orchestration_ir::sidecar_variants::component_documents`). Each
/// consumer folds per component by its own rule: the slot count by max (one
/// image's node runs one variant, so the max over variants covers every
/// image), the callback groups by union. A listed variant that cannot be read
/// is an `Err`, never the copy: counting the copy alone could size an image
/// below its own variant.
pub fn load_workspace_metadata(ws_root: &Path) -> eyre::Result<Vec<JsonValue>> {
    let (docs, errors) = workspace_metadata_documents(ws_root);
    if !errors.is_empty() {
        eyre::bail!("source metadata cannot be counted: {}", errors.join("; "));
    }
    Ok(docs)
}

/// [`load_workspace_metadata`]'s documents, and the launch variants that could
/// not be read, for a reader that reports them rather than refusing.
pub fn workspace_metadata_documents(ws_root: &Path) -> (Vec<JsonValue>, Vec<String>) {
    let Ok(workspace) = crate::orchestration::workspace::Workspace::discover(ws_root) else {
        return (Vec::new(), Vec::new());
    };
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for path in workspace.source_metadata_files() {
        // Parsed TYPED first — that parse is the schema gate, and it is why a
        // garbage or schema-drifted sidecar is skipped instead of silently
        // counted as zero. The counting then runs on the raw value through the
        // shared rule, so the macro (which cannot dep this crate for the typed
        // schema) and this bake do the same arithmetic.
        let parse = |path: &Path| {
            std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|raw| {
                    serde_json::from_str::<SourceMetadata>(&raw)
                        .map_err(|e| e.to_string())
                        .and_then(|_| {
                            serde_json::from_str::<JsonValue>(&raw).map_err(|e| e.to_string())
                        })
                })
        };
        let md = match parse(&path) {
            Ok(md) => md,
            Err(err) => {
                eprintln!(
                    "codegen-system: ignoring unreadable source metadata {}: {err}",
                    path.display()
                );
                continue;
            }
        };
        match nros_orchestration_ir::sidecar_variants::component_documents(&path, md) {
            Ok(docs) => {
                for (doc_path, doc) in docs {
                    if doc_path == path {
                        out.push(doc);
                        continue;
                    }
                    // A variant goes through the same schema gate.
                    match parse(&doc_path) {
                        Ok(_) => out.push(doc),
                        Err(err) => errors.push(format!(
                            "{}: launch variant {} does not parse as source metadata: {err}",
                            path.display(),
                            doc_path.display()
                        )),
                    }
                }
            }
            Err(why) => errors.push(why),
        }
    }
    (out, errors)
}

/// phase-307 W4 — the entity count the capacity check runs on:
/// `max(model_wiring, recorded_metadata)` PER NODE, summed.
///
/// Neither source is complete on its own, which is why the rule is a max and
/// not a choice:
///
/// - the model has no timer entity, so a `talker` that publishes on a 500 ms
///   timer counts ZERO in the model and ONE in the recorder — the exact hole
///   issue 0257 documented;
/// - the recorder only sees what `Component::register` declares as an entity,
///   while the model's wiring names things the recorder never runs to see.
///
/// That second bullet used to read "service/action CLIENTS are not recorded as
/// node entities". That is no longer true (issue 0900): the recorder always
/// captured them and the SIDECAR WRITER dropped them on the way out, which is
/// fixed — `action_clients` and `service_clients` are emitted arrays now. The
/// max rule still holds, for the reason above and for the timer hole below; it
/// no longer holds for the client reason, and a stale rationale is how the next
/// reader concludes the sidecar cannot answer a question it now can.
///
/// Taking the max per node is monotone (never below today's model bound, so no
/// existing build regresses) and never over-counts a node by mixing the two
/// sources' blind spots together.
///
/// The rule itself lives in `nros-orchestration-ir` because the `nros::main!`
/// macro applies it too (phase-307 W4 second half). This is only the CLI's
/// adapter from a materialised map; a disagreement between the two would be an
/// image that passes the bake's check and dies at boot anyway.
pub fn count_callbacks_with_metadata(
    model: &SystemModel,
    slots: &BTreeMap<(String, String), usize>,
) -> usize {
    nros_orchestration_ir::executor_sizing::count_callbacks_with_recorded(
        model,
        |_| true,
        |pkg, exec| {
            slots
                .get(&(pkg.to_string(), exec.to_string()))
                .copied()
                .unwrap_or(0)
        },
    )
}

/// phase-400 W6 — the ladder's answer for `executor.max_cbs`, or `None` when no
/// platform tree is reachable.
///
/// `platform` is a name in the RFC-0049 PLATFORMS-TREE vocabulary
/// (`PlatformKind::kebab`: `posix`, `zephyr`, `freertos`, `nuttx`,
/// `threadx-linux`, …) — never an `[image.*]` / `[deploy.*]` block id, which is
/// the author's namespace and names no platform (issue 1397).
///
/// Deliberately tolerant: this is a CHECK, and a check that hard-fails because
/// it could not find a config tree is a worse outcome than one that falls back
/// to the documented default. A platform with no tree entry of its own
/// (`esp32`, `stm32`) takes the same fallback.
fn resolve_max_cbs_through_ladder(platform: &str) -> Option<usize> {
    use nros_board_build::platform_config::PlatformsTree;
    use nros_orchestration_ir::executor_sizing as sz;

    // The one SDK-root ladder (RFC-0103 D6): a checkout enclosing cwd, then
    // this binary's own SDK root, so an installed `nros` reads its shipped
    // tree instead of falling back to the default (phase-517 W2).
    let repo = super::nano_ros_root::resolve(None, &std::env::current_dir().ok()?)?;
    let path = PlatformsTree::default_search_path(
        &repo,
        std::env::var("NROS_PLATFORMS_DIR").ok().as_deref(),
    );
    let tree = crate::configure_stamp::load_platforms_tree(&path).ok()?;
    let env_get = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let resolved = tree
        .resolve_executor(
            platform,
            None,
            &env_get,
            &[("max_cbs", sz::DEFAULT_MAX_CBS)],
        )
        .ok()?;
    resolved
        .into_iter()
        .find(|(n, _)| *n == "max_cbs")
        .map(|(_, r)| r.value)
}

/// Issue 0257 — the CLI twin of the `nros::main!` capacity check: refuse to
/// bake a system whose modelled entity count cannot fit the executor callback
/// table the image will compile with.
///
/// Capacity mirrors the macro exactly (shared derivation in
/// `nros_orchestration_ir::executor_sizing`, so the two bakes cannot drift):
///
/// - an entry that declares `max_callbacks` is sized by it;
/// - otherwise a board that honors per-entry sizing gets the DERIVED size, so
///   it always fits and the check is vacuous;
/// - every other board opens at the build-time `NROS_EXECUTOR_MAX_CBS`
///   (read from the env when the bake sets it, else the default).
///
/// A model with no wiring counts zero and is never checked — the pre-0257
/// bake, unchanged.
///
/// Issue 1397 — `platform` is the image's RESOLVED platform
/// ([`sched_task_resolver::derive_target_platform`](super::sched_task_resolver::derive_target_platform)),
/// not the `--target` / `--for-entry` block id. Both facts this check needs —
/// the `max_cbs` ladder's platform name and whether the board honors per-entry
/// sizing — are read off it through their own accessors, so no one string
/// carries two meanings. It used to take the BLOCK ID and spend it on both,
/// which is right for `native`/`posix` only because an image is conventionally
/// named after its platform: a hosted image called `rt_host` was told to raise
/// `NROS_EXECUTOR_MAX_CBS` for a model it sizes its way out of, and a Zephyr
/// image called `native` was waved through to a boot-time `code=-6 Full`.
///
/// phase-463 W6 -- `census_slots` is the count a CURRENT, complete census of
/// this model records ([`crate::cmd::entity_census::census_callback_slots`]).
/// Where it exists it IS the count, and the `max(model, recorded)` rule is not
/// consulted: that max exists because neither of its two sources is complete
/// (the model sees no timers, a sidecar sees only what one component's probe
/// ran), and the census is the run of the whole image's code. The max stays
/// only where no census exists -- a model with no contract (nothing takes a
/// census of it) and the `nros::main!` macro's leaf packages.
pub fn check_executor_capacity(
    model: &SystemModel,
    platform: super::board_descriptor::PlatformKind,
    declared: Option<usize>,
    slots: &BTreeMap<(String, String), usize>,
    census_slots: Option<usize>,
) -> Result<()> {
    use nros_orchestration_ir::executor_sizing as sz;

    // phase-463 W6 -- exact from a census where one exists. Otherwise
    // phase-307 W4: exact where a sidecar exists, model bound where it does
    // not; with no sidecars this is byte-identical to the pre-307 check.
    let counted = match census_slots {
        Some(n) => n,
        None => count_callbacks_with_metadata(model, slots),
    };
    if counted == 0 {
        return Ok(());
    }
    // phase-400 W6/W8 — resolve through the LADDER, not the env alone.
    //
    // This read used to be `std::env::var("NROS_EXECUTOR_MAX_CBS")`, which was
    // correct while env was the knob's only home. Now that the knob has
    // platform and board rungs, reading the env directly makes this check
    // disagree with the value the build actually bakes: a platform-set
    // `max_cbs` would be invisible here and the model would be validated
    // against the wrong capacity. That is the second-reader hazard
    // `check-knob-single-reader` exists to catch, and it caught this one.
    //
    // Falls back to the previous behaviour when no platform tree is reachable
    // (an out-of-tree consumer, or no platform named), because a capacity check
    // that refuses to run is worse than one using the built-in default.
    let build_default = resolve_max_cbs_through_ladder(platform.kebab()).unwrap_or_else(|| {
        nros_board_build::platform_config::executor_env_only("max_cbs", sz::DEFAULT_MAX_CBS)
    });
    let (capacity, fix) = match declared {
        Some(n) => (
            n,
            format!(
                "raise `[package.metadata.nros.entry] max_callbacks` (currently {n}) to at \
                 least {}",
                sz::derive_max_callbacks(counted)
            ),
        ),
        None if platform.honors_entry_sizing() => (
            sz::derive_max_callbacks(counted).max(build_default),
            String::new(),
        ),
        None => (
            build_default,
            format!(
                "raise it from {build_default} to at least {need} in the bringup's \
                 `system.toml` (`[image.<id>.knobs.executor] max_cbs = {need}`), and rebuild \
                 from clean — resizing the executor arena mixes stale objects",
                need = sz::derive_max_callbacks(counted)
            ),
        ),
    };
    if counted > capacity {
        bail!(
            "codegen-system: the SystemModel registers {counted} callback entities but the \
             executor callback table holds {capacity}: {fix}."
        );
    }
    Ok(())
}

/// Issue 0284 — resolve the CycloneDDS type-registry size for a bake, mirroring
/// [`check_executor_capacity`]'s "size it or fail loud" shape. Unlike the
/// callback count the model is COMPLETE for types (only pub/sub/service/action
/// register DDS types — timers/guard conditions register none), so no sidecar
/// union is needed.
///
/// Returns the value the bake should EMIT as `NROS_CYCLONEDDS_MAX_TYPES` (a power
/// of two `>=` the distinct-type count), or `None` when nothing needs emitting:
///
/// - **env unset** (the common case): auto-size. `Some(derived)` when the derived
///   size exceeds the build-time default, else `None` (a small system keeps the
///   default 32 → byte-identical, no config churn).
/// - **env set by the user**: respect it. `None`, UNLESS the user's value is
///   smaller than the count — then `bail!` loudly (they explicitly under-sized;
///   auto-emit would silently override their intent).
///
/// A model with no DDS-registering wiring counts zero and returns `None`. On a
/// non-CycloneDDS image the env is inert (the registry crate isn't linked), so
/// an emitted value is harmless; the gate half only ever fires on a genuinely
/// over-`N` type set the user pinned too small.
pub fn resolve_cyclonedds_max_types(
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Result<Option<usize>> {
    let user_pin = std::env::var("NROS_CYCLONEDDS_MAX_TYPES")
        .ok()
        .map(|raw| raw.parse::<usize>().unwrap_or(0));
    resolve_cyclonedds_max_types_with(model, user_pin)
}

/// The ONE count both CycloneDDS type tables are sized from — phase-454 W6.c.
///
/// Extracted so the registry knob and the descriptor-table knob cannot read
/// different inputs. They did not, when there was one consumer; the moment there
/// are two, "the same count answers both" stops being a sentence in a doc comment
/// and becomes something a reader can check by following one call.
fn count_cyclonedds_registered_types(model: &nros_orchestration_ir::overlay::LoadedModel) -> usize {
    use nros_orchestration_ir::type_descriptor_sizing as ty;

    // Issue 1268 — the model names what an ENTRY wires; the six parameter
    // services (and, since issue 1293, the lifecycle family) are the
    // EXECUTOR's, so they are counted from the same feature
    // predicate the queryable counts use (the retired ~~`entity_facts`~~ did
    // too), not from a second
    // reading of `execution.features`.
    let infra = crate::entity_inventory::InfraServices::from_model(model);
    // The `/diagnostics` reporter's type, when the contract has monitor rows
    // (an inconsistent contract is the emitters' refusal, so it counts none).
    let reporter = matches!(
        (monitor_rows(model), age_rows(model)),
        (Ok(r), Ok(a)) if !r.is_empty() || !a.is_empty()
    );
    ty::count_dds_types(model, |_| true)
        + ty::infra_types(
            infra.param_services,
            infra.lifecycle,
            infra.rosout,
            reporter,
        )
}

/// phase-454 W6.c — resolve `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES` for a bake.
///
/// The `descriptors.cpp` sibling of [`resolve_cyclonedds_max_types`], and
/// deliberately the same shape: unset ⇒ auto-size when the model needs more than
/// the build default, pinned ⇒ respect it unless it is known-too-small.
///
/// What is NOT the same is the arithmetic, and the difference is the whole point
/// of deriving each at its own consumer (RFC-0100 D5): the registry rounds to a
/// power of two for `heapless` and floors at 32, while a C array wants the bare
/// demand (D7). `derive_max_descriptor_types` holds that, and this function holds
/// only the emit policy.
///
/// The failure this removes is not a loud one. Over the cap, `register_descriptor`
/// DROPS the registration — it runs from a static constructor that cannot signal
/// and may predate the console — and the operator meets it later as
/// `publisher_create` returning UNSUPPORTED for an arbitrary package. The warning
/// `find_descriptor` prints on the first miss (issue 0280's residual fix) is a
/// diagnosis after the fact; this is the size before it.
pub fn resolve_cyclonedds_max_descriptor_types(
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Result<Option<usize>> {
    let user_pin = std::env::var("NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES")
        .ok()
        .map(|raw| raw.parse::<usize>().unwrap_or(0));
    resolve_cyclonedds_max_descriptor_types_with(model, user_pin)
}

/// Pure core of [`resolve_cyclonedds_max_descriptor_types`].
pub fn resolve_cyclonedds_max_descriptor_types_with(
    model: &nros_orchestration_ir::overlay::LoadedModel,
    user_pin: Option<usize>,
) -> Result<Option<usize>> {
    use nros_orchestration_ir::type_descriptor_sizing as ty;

    let counted = count_cyclonedds_registered_types(model);
    if counted == 0 {
        return Ok(None);
    }
    match user_pin {
        Some(user) => {
            if counted > user {
                // phase-454 W6.c.
                bail!(
                    "codegen-system: the SystemModel registers {counted} distinct DDS types but \
                     `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES` is pinned to {user}: raise it to at \
                     least {counted} in the build env and rebuild, or unset it to let nros size \
                     it. Over the cap `descriptors.cpp` drops registrations from a static \
                     constructor that cannot report, and the drop surfaces later as \
                     publisher_create UNSUPPORTED."
                );
            }
            Ok(None)
        }
        None => {
            let derived = ty::derive_max_descriptor_types(counted);
            Ok((derived > ty::DEFAULT_MAX_DESCRIPTOR_TYPES).then_some(derived))
        }
    }
}

/// Pure core of [`resolve_cyclonedds_max_types`] — `user_pin` is the parsed
/// `NROS_CYCLONEDDS_MAX_TYPES` value (`None` = unset). Split out so the env read
/// stays at the edge and the policy is deterministically testable.
pub fn resolve_cyclonedds_max_types_with(
    model: &nros_orchestration_ir::overlay::LoadedModel,
    user_pin: Option<usize>,
) -> Result<Option<usize>> {
    use nros_orchestration_ir::type_descriptor_sizing as ty;

    let counted = count_cyclonedds_registered_types(model);
    if counted == 0 {
        return Ok(None);
    }
    match user_pin {
        // User pinned it — respect, but refuse a known-too-small value.
        Some(user) => {
            if counted > user {
                bail!(
                    "codegen-system: the SystemModel registers {counted} distinct DDS types but \
                     `NROS_CYCLONEDDS_MAX_TYPES` is pinned to {user}: raise it to at least {} (a \
                     power of two) in the build env and rebuild, or unset it to let nros size it.",
                    ty::derive_max_types(counted)
                );
            }
            Ok(None)
        }
        // Unset — auto-size when the model needs more than the default.
        None => {
            let derived = ty::derive_max_types(counted);
            Ok((derived > ty::DEFAULT_MAX_TYPES).then_some(derived))
        }
    }
}

/// Issue 0284 — insert / update / remove the nros-managed
/// `NROS_CYCLONEDDS_MAX_TYPES` in `<workspace>/.cargo/config.toml`'s `[env]`
/// table. Thin wrapper over [`manage_cyclonedds_env_knob`], kept because it is
/// the spelling every existing caller and the issue-0284 prose use.
pub fn manage_cyclonedds_max_types(workspace: &Path, value: Option<usize>) -> Result<bool> {
    manage_cyclonedds_env_knob(
        workspace,
        "NROS_CYCLONEDDS_MAX_TYPES",
        value,
        "derived from the SystemModel",
    )
}

/// phase-454 W6.c — the same, for `NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES`.
pub fn manage_cyclonedds_max_descriptor_types(
    workspace: &Path,
    value: Option<usize>,
) -> Result<bool> {
    manage_cyclonedds_env_knob(
        workspace,
        "NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES",
        value,
        // phase-454 W6.c.
        "sizes the CycloneDDS descriptor table; derived from the SystemModel",
    )
}

/// Insert / update / remove one nros-managed CycloneDDS sizing knob in
/// `<workspace>/.cargo/config.toml`'s `[env]` table (cargo reads it for the whole
/// build — an `option_env!` in the Rust registry and a `std::env::var` in the
/// `-sys` build script that `cc::Build::define`s the C++ table both pick it up),
/// format-preserving (`toml_edit`). `value`:
///
/// - `Some(n)` — set `<key> = { value = "n", force = true }` (`force` overrides a
///   stale ambient env). Tagged `# nros-managed` so a re-bake evicts only its own.
/// - `None` — remove a previously-managed line (the model shrank back under the
///   default); leave a user's UN-managed hand-set line untouched.
///
/// Returns whether the file changed. A user's own `[env]` entry (no
/// `nros-managed` tag) is never clobbered — the emit is skipped, leaving their
/// value authoritative.
///
/// **One writer for both knobs, deliberately.** The second knob is where this
/// function's rules (the tag, `force`, never clobbering a hand-set line, the
/// remove-on-shrink arm) would otherwise get a second, slightly different
/// implementation — the drift class this repo re-pays for in the sizes-header
/// mirror and the Zephyr unset-variable guard.
pub fn manage_cyclonedds_env_knob(
    workspace: &Path,
    key: &str,
    value: Option<usize>,
    reason: &str,
) -> Result<bool> {
    use toml_edit::{DocumentMut, Item, Value};
    const TAG: &str = "nros-managed";

    let cfg_dir = workspace.join(".cargo");
    let cfg = cfg_dir.join("config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap_or_default();
    let mut doc: DocumentMut = text
        .parse()
        .wrap_err_with(|| format!("codegen-system: parse {}", cfg.display()))?;

    // Is an existing entry ours (tagged) vs a user's hand-set line?
    let existing = doc
        .get("env")
        .and_then(|e| e.as_table())
        .and_then(|t| t.get(key));
    let existing_is_managed = existing
        .and_then(|it| it.as_value())
        .and_then(|v| v.decor().suffix())
        .and_then(|s| s.as_str())
        .map(|s| s.contains(TAG))
        .unwrap_or(false);

    match value {
        Some(_) if existing.is_some() && !existing_is_managed => {
            // A user pinned it in the config by hand — respect it, don't clobber.
            return Ok(false);
        }
        Some(n) => {
            let mut inline = toml_edit::InlineTable::new();
            inline.insert("value", Value::from(n.to_string()));
            inline.insert("force", Value::from(true));
            let mut v = Value::InlineTable(inline);
            v.decor_mut().set_suffix(format!("  # {TAG} ({reason})"));
            let env = doc
                .as_table_mut()
                .entry("env")
                .or_insert(Item::Table(toml_edit::Table::new()));
            let env = env.as_table_mut().ok_or_else(|| {
                eyre::eyre!("codegen-system: [env] is not a table in {}", cfg.display())
            })?;
            env[key] = Item::Value(v);
        }
        None => {
            if existing_is_managed
                && let Some(env) = doc.get_mut("env").and_then(|e| e.as_table_mut())
            {
                env.remove(key);
                if env.is_empty() {
                    doc.as_table_mut().remove("env");
                }
            }
        }
    }

    let out = doc.to_string();
    if out == text {
        return Ok(false);
    }
    std::fs::create_dir_all(&cfg_dir)
        .wrap_err_with(|| format!("codegen-system: mkdir {}", cfg_dir.display()))?;
    // issue 0562 — a leaf `.cargo/config.toml` restamp is the expensive one:
    // cargo re-fingerprints the whole leaf behind it.
    crate::atomic_file::atomic_write(&cfg, &out)
        .wrap_err_with(|| format!("codegen-system: write {}", cfg.display()))?;
    Ok(true)
}

#[cfg(test)]
mod executor_capacity_tests {
    //! Issue 0257 — the CLI twin of the `nros::main!` capacity check.
    use ros_launch_manifest_model::{ServiceWiring, SystemModel, TopicWiring};

    use std::collections::BTreeMap;

    use super::check_executor_capacity;
    use crate::orchestration::board_descriptor::PlatformKind;

    /// The two platforms these tests contrast: one whose boards honor the
    /// per-entry sizing and one whose boards drop it. Named as PLATFORMS
    /// because that is what the check takes (issue 1397); they used to be the
    /// strings `"posix"` / `"zephyr"`, which are also block ids and also board
    /// keys, so a test could not tell which reading it was exercising.
    const POSIX: PlatformKind = PlatformKind::Posix;
    const ZEPHYR: PlatformKind = PlatformKind::Zephyr;

    /// The pre-307 world: no sidecars ⇒ the model bound alone.
    fn no_metadata() -> BTreeMap<(String, String), usize> {
        BTreeMap::new()
    }

    /// phase-307 W4 — a node instance the sidecar key `(pkg, exec)` matches.
    fn with_node(mut m: SystemModel, fqn: &str, pkg: &str, exec: &str) -> SystemModel {
        m.structure.nodes.insert(
            fqn.to_string(),
            ros_launch_manifest_model::NodeInstance {
                pkg: Some(pkg.to_string()),
                exec: Some(exec.to_string()),
                ..Default::default()
            },
        );
        m
    }

    fn slots(rows: &[(&str, &str, usize)]) -> BTreeMap<(String, String), usize> {
        rows.iter()
            .map(|(p, e, n)| ((p.to_string(), e.to_string()), *n))
            .collect()
    }

    /// The 0257 hole, closed: a node whose only modelled entity is one
    /// subscription but which ALSO registers timers the model has no entity
    /// for. The model bound says 1 and fits; the recorded count says 6 and
    /// does not — and the bake must fail on the truth, not the bound.
    #[test]
    fn recorded_timers_raise_the_count_past_the_model_bound() {
        let model = with_node(model_with(1), "/listener0", "listener_pkg", "listener");
        check_executor_capacity(&model, ZEPHYR, None, &no_metadata(), None)
            .expect("model bound alone: 2 entities fit the default 4");
        let err = check_executor_capacity(
            &model,
            ZEPHYR,
            None,
            &slots(&[("listener_pkg", "listener", 6)]),
            None,
        )
        .expect_err("6 recorded slots on one node do not fit 4")
        .to_string();
        assert!(err.contains("registers 7 callback entities"), "got: {err}");
    }

    /// Monotone: metadata may only ever RAISE a node's count. A sidecar that
    /// records fewer entities than the wiring (service/action clients are
    /// modelled but not recorded) must not shrink the bake's count.
    #[test]
    fn metadata_never_lowers_the_model_bound() {
        let model = with_node(model_with(8), "/adder", "adder_pkg", "adder");
        let err = check_executor_capacity(
            &model,
            ZEPHYR,
            None,
            &slots(&[("adder_pkg", "adder", 0)]),
            None,
        )
        .expect_err("still 9")
        .to_string();
        assert!(err.contains("registers 9 callback entities"), "got: {err}");
    }

    /// phase-463 W6 -- a current census IS the count: the max of model and
    /// sidecar is not consulted. Both directions, because the max hides each:
    /// a census that records MORE than the model and the sidecar (timers on a
    /// node no probe ran) refuses where the max passed, and one that records
    /// FEWER than the model bound (the wiring names a client the code never
    /// registers on this executor) passes where the max refused.
    #[test]
    fn a_census_count_replaces_the_max_in_both_directions() {
        let model = with_node(model_with(1), "/listener0", "listener_pkg", "listener");
        check_executor_capacity(&model, ZEPHYR, None, &no_metadata(), None)
            .expect("the max (model bound 2) fits the default 4");
        let err = check_executor_capacity(&model, ZEPHYR, None, &no_metadata(), Some(7))
            .expect_err("the census records 7")
            .to_string();
        assert!(err.contains("registers 7 callback entities"), "got: {err}");

        let model = with_node(model_with(8), "/adder", "adder_pkg", "adder");
        let err = check_executor_capacity(&model, ZEPHYR, None, &no_metadata(), None)
            .expect_err("the max (model bound 9) does not fit 4")
            .to_string();
        assert!(err.contains("registers 9 callback entities"), "got: {err}");
        check_executor_capacity(&model, ZEPHYR, None, &no_metadata(), Some(3))
            .expect("the census records 3, and 3 fits 4");
    }

    /// `n` subscribers + one service server = `n + 1` callback entities.
    fn model_with(n: usize) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/chatter".into(),
            TopicWiring {
                msg_type: "std_msgs/msg/String".into(),
                publishers: vec!["/talker/chatter".into()],
                subscribers: (0..n).map(|i| format!("/listener{i}/chatter")).collect(),
                ..Default::default()
            },
        );
        m.structure.services.insert(
            "/add".into(),
            ServiceWiring {
                srv_type: "example_interfaces/srv/AddTwoInts".into(),
                server: vec!["/adder/add".into()],
                client: vec![],
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn wiring_free_model_is_never_checked() {
        // The pre-0257 bake for every in-tree example that authors no
        // `<stem>.contract.yaml` beside its launch file — 109 of 114 on
        // 2026-09-06 (issue 0973).
        check_executor_capacity(&SystemModel::default(), ZEPHYR, None, &no_metadata(), None)
            .expect("nothing to count");
    }

    #[test]
    fn over_capacity_model_on_a_firmware_board_fails_the_bake() {
        let err = check_executor_capacity(&model_with(8), ZEPHYR, None, &no_metadata(), None)
            .expect_err("9 entities do not fit the default 4")
            .to_string();
        assert!(err.contains("registers 9 callback entities"), "got: {err}");
        // Issue 2332 -- the remedy is the system.toml knob.
        assert!(
            err.contains("[image.<id>.knobs.executor] max_cbs = 12"),
            "got: {err}"
        );
        assert!(err.contains("at least 12"), "got: {err}");
        assert!(!err.contains("0257"), "no tracker id in user text: {err}");
    }

    #[test]
    fn declared_max_callbacks_below_the_count_fails_the_bake() {
        let err = check_executor_capacity(&model_with(8), POSIX, Some(4), &no_metadata(), None)
            .expect_err("declared 4 does not fit 9")
            .to_string();
        assert!(err.contains("max_callbacks"), "got: {err}");
        assert!(err.contains("at least 12"), "got: {err}");
    }

    #[test]
    fn declared_max_callbacks_above_the_count_passes() {
        check_executor_capacity(&model_with(8), ZEPHYR, Some(32), &no_metadata(), None)
            .expect("32 fits 9");
    }

    #[test]
    fn sizing_honoring_board_derives_its_way_out() {
        // posix opens via `run_with_deploy_sized`, so the derived size applies
        // and no operator action is needed — mirroring the macro.
        check_executor_capacity(&model_with(8), POSIX, None, &no_metadata(), None)
            .expect("derived sizing covers the count on a hosted board");
    }

    /// Issue 1397, the other half — the string
    /// [`resolve_max_cbs_through_ladder`] resolves with must be a name the
    /// PLATFORMS TREE knows.
    ///
    /// This half is not observable from a bake today and that is the finding,
    /// not a gap in the test: no platform declares `max_cbs`, so the ladder and
    /// the env-only fallback end at the same number and a block id handed to
    /// `PlatformsTree::chain` fails over to exactly the right answer. The first
    /// platform to declare one would have split them silently. So the boundary
    /// is asserted directly: every platform a board can resolve to answers in
    /// the tree, and the block ids that used to be passed instead answer in no
    /// tree at all.
    #[test]
    fn the_ladder_is_handed_a_name_the_platforms_tree_knows() {
        use nros_board_build::platform_config::PlatformsTree;

        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // No `$NROS_PLATFORMS_DIR` root: env is process-global and racy under a
        // parallel runner, and the in-tree answer is the one under test.
        let tree =
            PlatformsTree::load_search_path(&PlatformsTree::default_search_path(&repo, None))
                .expect("in-tree platforms tree");

        // Every platform that ships a `nros-platform.toml`. `esp32` and
        // `stm32` are deliberately absent — they have no tree entry, so
        // they take the documented fallback, which is what tolerance is for.
        for kind in [
            PlatformKind::Posix,
            PlatformKind::Zephyr,
            PlatformKind::Freertos,
            PlatformKind::Nuttx,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
            PlatformKind::BareMetal,
        ] {
            tree.platform_executor_rungs(kind.kebab())
                .unwrap_or_else(|e| {
                    panic!(
                        "platform `{}` must resolve in the platforms tree: {e}",
                        kind.kebab()
                    )
                });
        }

        // And the namespace that used to be passed here. These are block ids
        // from this file's own fixtures and from the in-tree bringups; none is
        // a platform, and the ladder answers `None` for every one of them.
        for block in [
            "rt_host",
            "zephyr_native_sim",
            "robot",
            "fw",
            "zephyr-zenoh",
        ] {
            assert!(
                tree.platform_executor_rungs(block).is_err(),
                "`{block}` is an [image.*] block id — the ladder must \
                 not resolve one as a platform (issue 1397)"
            );
        }

        // The resolver itself, not just the vocabularies: a platform name gets
        // an answer off the ladder and a block id gets the tolerant fallback.
        // Value-free on purpose — `NROS_EXECUTOR_MAX_CBS` is the ladder's top
        // rung and the runner's environment is not ours to pin.
        assert!(
            super::resolve_max_cbs_through_ladder(PlatformKind::Zephyr.kebab()).is_some(),
            "a platform name must reach the ladder"
        );
        assert!(
            super::resolve_max_cbs_through_ladder("zephyr_native_sim").is_none(),
            "a block id reaches no ladder — which is why passing one here was \
             invisible: it fell back to the same default (issue 1397)"
        );
    }

    /// Issue 1397 — "which boards honor per-entry sizing" is ONE fact asked in
    /// two namespaces: the entry board KEYS (`nros::main!` reads
    /// `executor_sizing::board_honors_entry_sizing`) and the board catalog's
    /// platform KINDS (this bake reads `PlatformKind::honors_entry_sizing`).
    /// Both route to `BoardFamily::honors_entry_sizing`; this holds them to it
    /// over every key in the table, because the two crates cannot see each
    /// other (`nros-orchestration-ir` does not dep `nros-entry-lower`) and this
    /// is the one crate that sees both.
    #[test]
    fn the_two_namespaces_agree_about_who_honors_entry_sizing() {
        use nros_orchestration_ir::executor_sizing as sz;
        for (key, family) in nros_entry_lower::BOARD_KEYS {
            assert_eq!(
                sz::board_honors_entry_sizing(key),
                family.honors_entry_sizing(),
                "board key `{key}`"
            );
        }
        // And every catalog platform answers for its family, so a PlatformKind
        // added without choosing shows up here rather than as a wrong verdict.
        for kind in [
            PlatformKind::Posix,
            PlatformKind::Freertos,
            PlatformKind::BareMetal,
            PlatformKind::Nuttx,
            PlatformKind::Zephyr,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
            PlatformKind::Stm32,
        ] {
            assert_eq!(
                kind.honors_entry_sizing(),
                kind.board_family()
                    .is_some_and(nros_entry_lower::BoardFamily::honors_entry_sizing),
                "platform `{}`",
                kind.kebab()
            );
        }
        // The fact itself, stated once so the loops above cannot both be
        // vacuously true: the host honors it, firmware does not.
        assert!(PlatformKind::Posix.honors_entry_sizing());
        assert!(!PlatformKind::Zephyr.honors_entry_sizing());
        assert!(!PlatformKind::BareMetal.honors_entry_sizing());
    }
}

#[cfg(test)]
mod plan_record_tests {
    use ros_launch_manifest_model::{NodeInstance, SystemModel};

    /// Precondition #1 of the launch_synth deletion — a model with a
    /// container + composable child + plain node classifies into the
    /// record's three arrays, and the child links to its container via
    /// `target_container_name` (the shape the planner resolves).
    #[test]
    fn model_record_classifies_container_composable_and_plain() {
        let mut m = SystemModel::default();
        m.structure.nodes.insert(
            "/perc/pipeline_container".into(),
            NodeInstance {
                pkg: Some("rclcpp_components".into()),
                exec: Some("component_container".into()),
                is_container: true,
                ..Default::default()
            },
        );
        m.structure.nodes.insert(
            "/perc/detector".into(),
            NodeInstance {
                pkg: Some("detector_pkg".into()),
                plugin: Some("detector_pkg::Detector".into()),
                container: Some("/perc/pipeline_container".into()),
                ..Default::default()
            },
        );
        m.structure.nodes.insert(
            "/talker".into(),
            NodeInstance {
                pkg: Some("talker_pkg".into()),
                exec: Some("talker".into()),
                ..Default::default()
            },
        );

        let rec = super::plan_record_from_model(&m);
        let arr = |k: &str| rec.get(k).unwrap().as_array().unwrap().clone();
        assert_eq!(arr("node").len(), 1, "one plain node: {rec}");
        assert_eq!(arr("container").len(), 1, "one container: {rec}");
        assert_eq!(arr("load_node").len(), 1, "one composable child: {rec}");
        let c = &arr("container")[0];
        assert_eq!(c["name"], "pipeline_container");
        assert_eq!(c["namespace"], "/perc");
        let l = &arr("load_node")[0];
        assert_eq!(l["plugin"], "detector_pkg::Detector");
        assert_eq!(l["target_container_name"], "/perc/pipeline_container");
        assert_eq!(arr("node")[0]["executable"], "talker");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_to_unknown_sched_task_or_node_fails_loud() {
        use ros_launch_manifest_model::SystemModel;
        let mut system: SystemToml =
            toml::from_str("[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n")
                .expect("minimal system.toml parses");
        let mut model = SystemModel::default();
        model
            .execution
            .bindings
            .insert("/ctrl/ctrl_node".to_string(), "high".to_string());
        let err = apply_model_execution(&mut system, &model, "posix", &BTreeMap::new())
            .unwrap_err()
            .to_string();
        assert!(err.contains("undeclared sched task 'high'"), "got: {err}");
    }

    fn contract_model() -> ros_launch_manifest_model::SystemModel {
        use ros_launch_manifest_model::{
            Contracts, NodeInstance, PathContract, Structure, SystemModel,
        };
        let mut nodes = indexmap::IndexMap::new();
        nodes.insert(
            "/ctrl".to_string(),
            NodeInstance {
                scope: "/".to_string(),
                criticality: Some("high".to_string()),
                ..Default::default()
            },
        );
        let mut node_paths = BTreeMap::new();
        // Periodic 100 Hz control path with a 5 ms deadline. phase-495 W1:
        // the rate is the path's `trigger` (rlm v0.1.37). The `min_rate_hz`
        // promise below is the publisher-monitor row this test is about, not a
        // schedule input: since phase-495 W2 nothing derives a period from it
        // (issue 1372).
        node_paths.insert(
            "/ctrl/loop".to_string(),
            PathContract {
                input: vec![],
                output: vec!["/ctrl/cmd".to_string()],
                trigger: Some(ros_launch_manifest_sched::EffectiveTrigger::Timer {
                    rate_hz: 100.0,
                }),
                max_latency_ms: Some(5.0),
                ..Default::default()
            },
        );
        let mut pub_endpoints = BTreeMap::new();
        pub_endpoints.insert(
            "/ctrl/cmd".to_string(),
            ros_launch_manifest_model::PubContract {
                min_rate_hz: Some(100.0),
                ..Default::default()
            },
        );
        SystemModel {
            structure: Structure {
                nodes,
                ..Default::default()
            },
            contracts: Contracts {
                node_paths,
                pub_endpoints,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn ctrl_groups() -> BTreeMap<String, Vec<CallbackGroupDecl>> {
        let mut groups = BTreeMap::new();
        groups.insert(
            "ctrl".to_string(),
            vec![CallbackGroupDecl {
                id: "main".to_string(),
                r#type: "MutuallyExclusive".to_string(),
                sched_task: "default".to_string(),
            }],
        );
        groups
    }

    #[test]
    fn derives_sched_tasks_from_contracts_when_none_declared() {
        let mut system: SystemToml =
            toml::from_str("[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n").unwrap();
        let model = contract_model();

        let n = derive_execution_from_contracts(&mut system, &model, "zephyr", &ctrl_groups())
            .expect("derivation succeeds");
        assert_eq!(n.0, 1, "one contracted node → one derived sched task");
        // Issue 0259 — a well-formed contracted node with no declared WCETs
        // produces no verdicts: the realizer has nothing to judge. GitHub
        // #6307: the one finding is that nothing states the core count.
        assert_eq!(
            n.1.iter().map(|w| w.dim.as_str()).collect::<Vec<_>>(),
            ["core-count"],
            "unexpected verdicts: {:?}",
            n.1
        );

        let sched_task = system
            .sched_tasks
            .get("derived-ctrl")
            .expect("derived sched task present");
        assert_eq!(
            sched_task.class.as_deref(),
            Some("real_time"),
            "deadline ⇒ real_time"
        );
        assert_eq!(sched_task.deadline_us, Some(5_000));
        assert_eq!(sched_task.period_us, Some(10_000), "100 Hz → 10 ms period");
        let z = sched_task
            .zephyr
            .as_ref()
            .expect("zephyr sub-table on a zephyr bake");
        assert!(
            z.sched_class.is_none(),
            "generic policy carries the semantics"
        );

        // Binding: the node's declared group is reassigned to the derived sched task.
        assert_eq!(system.node_overrides.len(), 1);
        assert_eq!(system.node_overrides[0].name, "ctrl");
        assert_eq!(
            system.node_overrides[0].callback_groups[0].sched_task,
            "derived-ctrl"
        );
    }

    /// A safety image (a path supervises its deadline) with a callback whose
    /// arrivals nothing bounds stops the bake, naming the callback, and
    /// writes nothing into the bringup.
    #[test]
    fn a_safety_image_with_an_unbounded_callback_stops_the_bake() {
        let mut system: SystemToml =
            toml::from_str("[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n").unwrap();
        let mut model = contract_model();
        model.contracts.node_paths.insert(
            "/ctrl/event".to_string(),
            ros_launch_manifest_model::PathContract {
                input: vec![],
                output: vec!["/ctrl/cmd".to_string()],
                trigger: None,
                ..Default::default()
            },
        );
        model
            .contracts
            .node_paths
            .get_mut("/ctrl/loop")
            .unwrap()
            .supervise = Some(ros_launch_manifest_model::SuperviseContract {
            route_deadline_ms: 5.0,
            reaction: "stop".into(),
            mechanism: ros_launch_manifest_model::SuperviseMechanism::Timer,
        });
        let err = derive_execution_from_contracts(&mut system, &model, "zephyr", &ctrl_groups())
            .expect_err("the bake stops")
            .to_string();
        assert!(
            err.starts_with("codegen-system: this image supervises a deadline")
                && err.contains("error[NROS-0047]: /ctrl/event: "),
            "{err}"
        );
        assert!(system.sched_tasks.is_empty());
        assert!(system.node_overrides.is_empty());
    }

    #[test]
    fn groupless_node_stays_on_default_sched_task() {
        let mut system: SystemToml =
            toml::from_str("[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n").unwrap();
        let model = contract_model();
        // No callback groups declared → nothing to bind → no derived sched task.
        let n = derive_execution_from_contracts(&mut system, &model, "zephyr", &BTreeMap::new())
            .expect("derivation succeeds");
        assert_eq!(n.0, 0);
        assert!(system.sched_tasks.is_empty());
    }
}

// issue 1676 — the contract-monitor rows and their Rust rendering moved to
// `nros_orchestration_ir::contract_monitors`, so the `nros::main!` proc-macro
// (which cannot dep this crate) derives the SAME rows the C/C++ emitters and
// this bake read. Re-exported so every CLI call site keeps its path.
pub use nros_orchestration_ir::contract_monitors::{
    AgeRow, HazardRow, MonitorMemberRow, MonitorRow, age_rows, hazard_rows, monitor_rows,
    monitor_rows_with_tick, render_monitor_rs, render_monitor_rs_full,
};

/// phase-462 W2 -- one `on_violation` row: a contracted subscription whose
/// contract says what is owed when its assumption is violated.
///
/// It carries the two things that lowering produces, and nothing else: the
/// OUTAGE window the executor watches the input against (`max_outage_ms`, the
/// same number [`AgeRow`] bakes -- there is no second declaration), and the
/// ACTION the reaction path runs under, which reaches the executor as the
/// sched task's `deadline_policy` string. No new baked table: both halves ride
/// tables the image already carries, which is why this wave adds no bytes to
/// an image that declares nothing.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ViolationRow {
    /// Endpoint ref (`<node FQN>/<endpoint>`) whose assumption this guards.
    pub fqn: String,
    /// The outage window, ms -- the endpoint's `max_outage_ms`.
    pub silence_ms: u32,
    /// The node path ref `on_violation.reaction` names.
    pub reaction: String,
    /// `warn` | `skip` | `fault` -- what the executor does when the reaction's
    /// SchedContext misses its deadline.
    pub action: String,
}

/// Extract the `on_violation` rows: every `sub_endpoints` entry that declares
/// one, joined to the reaction path it names.
///
/// Two refusals, both of a contract that promises a reaction the image cannot
/// run:
///
/// - `reaction` names no node path -- raised by
///   [`nros_orchestration_ir::violation_agreement::node_actions`], which is
///   where the same join is made for the sched task lowering.
/// - the endpoint declares `on_violation` and no `max_outage_ms`, and its
///   requested deadline does not detect it either (GitHub #7573: a
///   `qos.deadline_ms` with `mechanism: qos`, which the executor keeps). Then
///   nothing can DETECT the violation: the outage watchdog has no window, so
///   the declared reaction would never fire and the image would carry the
///   promise with none of the behaviour. The contract must say how long is
///   too long.
pub fn violation_rows(model: &SystemModel) -> Result<Vec<ViolationRow>> {
    use nros_orchestration_ir::violation_agreement::{ViolationAction, node_actions};

    // The join and its refusal live in ONE place; this reads the result per
    // endpoint rather than walking `node_paths` a second time.
    let by_node = node_actions(model).map_err(|e| eyre::eyre!("{e}"))?;
    // GitHub #7573 -- a subscriber whose reaction its requested deadline
    // detects (`qos.deadline_ms`, `mechanism: qos`) has a detector with no
    // outage window: the executor keeps the deadline and runs the reaction.
    let deadline_detected: std::collections::BTreeSet<String> =
        nros_orchestration_ir::ftti_budget::qos_deadline_handlers(model)
            .into_iter()
            .map(|h| h.sub_endpoint)
            .collect();
    let mut rows = Vec::new();
    for (ep_ref, sub) in &model.contracts.sub_endpoints {
        let Some(on_violation) = sub.on_violation.as_ref() else {
            continue;
        };
        if sub.max_outage_ms.is_none() && deadline_detected.contains(ep_ref) {
            continue;
        }
        let Some(outage) = sub.max_outage_ms else {
            bail!(
                "SystemModel: endpoint `{ep_ref}` declares a fault reaction (the contract's \
                 `fault_reaction:`, reaction `{}`) but no `max_outage_ms` -- nothing would \
                 detect the violation the reaction answers, so the image would carry the \
                 promise and never run it. Declare the outage bound the reaction is owed \
                 against (the endpoint's `max_outage`), or a requested deadline that \
                 detects it (`qos.deadline`).",
                on_violation.reaction
            );
        };
        let reaction_node = on_violation
            .reaction
            .rsplit_once('/')
            .map(|(n, _)| n)
            .unwrap_or(on_violation.reaction.as_str());
        let action = by_node
            .get(reaction_node)
            .map(|a| a.action)
            .unwrap_or(ViolationAction::Warn);
        rows.push(ViolationRow {
            fqn: ep_ref.clone(),
            silence_ms: outage.round().max(1.0).min(u32::MAX as f64) as u32,
            reaction: on_violation.reaction.clone(),
            action: action.as_sched_task_str().to_string(),
        });
    }
    rows.sort_by(|a, b| a.fqn.cmp(&b.fqn));
    Ok(rows)
}

#[cfg(test)]
mod monitor_tests {
    use super::*;
    use ros_launch_manifest_model::{PubContract, TopicWiring};

    fn model_with_contract() -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/perception/objects".to_string(),
            TopicWiring {
                msg_type: "std_msgs/msg/String".to_string(),
                publishers: vec!["/perception/detector/objects".to_string()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        m.contracts.pub_endpoints.insert(
            "/perception/detector/objects".to_string(),
            PubContract {
                min_rate_hz: Some(10.0),
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn rows_join_endpoint_to_topic_and_render() {
        let rows = monitor_rows(&model_with_contract()).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].topic, "/perception/objects");
        assert_eq!(rows[0].min_rate_hz_milli, 10_000);
        let rs = render_monitor_rs(&rows, &[]);
        // phase-496 W1 -- the table carries its own bound, naming the knob.
        assert!(
            rs.contains("1 <= ::nros_node::executor::monitor::MAX_MONITORS"),
            "{rs}"
        );
        assert!(rs.contains("raise NROS_EXECUTOR_MAX_MONITORS"), "{rs}");
        assert!(
            !rs.contains("MAX_AGE_MONITORS"),
            "an empty age table needs no bound: {rs}"
        );
        assert!(rs.contains("NROS_MONITOR_CELL_0"));
        assert!(rs.contains("min_rate_hz_milli: 10000u32"));
        assert!(rs.contains("topic: \"/perception/objects\""));
    }

    #[test]
    fn orphan_contract_fails_loud() {
        let mut m = model_with_contract();
        m.structure.topics.clear();
        let err = monitor_rows(&m).unwrap_err().to_string();
        assert!(
            err.contains("no \\\n                 owning topic") || err.contains("no owning topic"),
            "{err}"
        );
    }

    #[test]
    fn empty_contracts_render_empty_table() {
        let rows = monitor_rows(&SystemModel::default()).expect("rows");
        assert!(rows.is_empty());
        let rs = render_monitor_rs(&rows, &[]);
        assert!(rs.contains("NROS_MONITORS: &[MonitorSpec] = &[\n];"));
        assert!(rs.contains("NROS_AGE_MONITORS: &[AgeMonitorSpec] = &[\n];"));
    }

    #[test]
    fn age_rows_join_subscriber_and_render() {
        use ros_launch_manifest_model::SubContract;
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/sensing/scan".to_string(),
            TopicWiring {
                msg_type: "sensor_msgs/msg/LaserScan".to_string(),
                publishers: vec![],
                subscribers: vec!["/perception/detector/scan".to_string()],
                ..Default::default()
            },
        );
        m.contracts.sub_endpoints.insert(
            "/perception/detector/scan".to_string(),
            SubContract {
                max_outage_ms: Some(100.0),
                ..Default::default()
            },
        );
        let ages = age_rows(&m).expect("ages");
        assert_eq!(ages.len(), 1);
        assert_eq!(ages[0].topic, "/sensing/scan");
        assert_eq!(ages[0].max_outage_ms, 100);
        let rs = render_monitor_rs(&[], &ages);
        assert!(rs.contains("NROS_AGE_CELL_0"));
        assert!(rs.contains("max_outage_ms: 100u32"));
        assert!(rs.contains("set_age_table(NROS_AGE_MONITORS)"));

        // Orphan sub contract: fail loud.
        m.structure.topics.clear();
        let err = age_rows(&m).unwrap_err().to_string();
        assert!(
            err.contains("no owning topic") || err.contains("owning topic"),
            "{err}"
        );
    }

    #[test]
    fn node_path_budget_attaches_to_output_endpoint() {
        use ros_launch_manifest_model::PathContract;
        let mut m = model_with_contract();
        m.contracts.node_paths.insert(
            "/perception/detector/proc".to_string(),
            PathContract {
                input: vec!["/perception/detector/scan".to_string()],
                output: vec!["/perception/detector/objects".to_string()],
                max_latency_ms: Some(20.0),
                ..Default::default()
            },
        );
        let rows = monitor_rows(&m).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].max_latency_ms, 20);
        assert_eq!(rows[0].min_rate_hz_milli, 10_000, "rate contract kept");
        let rs = render_monitor_rs(&rows, &[]);
        assert!(rs.contains("max_latency_ms: 20u32"));
    }

    /// phase10-B3 -- an input-triggered path is a route: its outputs' rows
    /// carry the trigger's WIRING topic and the path's budget; the tightest
    /// path naming an output wins; a timer path (no input) and a trigger the
    /// wiring does not place give no route.
    #[test]
    fn an_input_triggered_path_is_a_route_on_its_outputs() {
        use ros_launch_manifest_model::PathContract;
        let mut m = model_with_contract();
        m.structure.topics.insert(
            "/sensing/scan".to_string(),
            TopicWiring {
                msg_type: "std_msgs/msg/String".to_string(),
                publishers: vec![],
                subscribers: vec!["/perception/detector/scan".to_string()],
                ..Default::default()
            },
        );
        let path = |input: &[&str], lat: f64| PathContract {
            input: input.iter().map(|s| s.to_string()).collect(),
            output: vec!["/perception/detector/objects".to_string()],
            max_latency_ms: Some(lat),
            ..Default::default()
        };
        m.contracts
            .node_paths
            .insert("/perception/detector/tick".to_string(), path(&[], 100.0));
        m.contracts.node_paths.insert(
            "/perception/detector/react".to_string(),
            path(&["/perception/detector/scan"], 149.0),
        );
        m.contracts.node_paths.insert(
            "/perception/detector/slow".to_string(),
            path(&["/perception/detector/scan"], 300.0),
        );
        m.contracts.node_paths.insert(
            "/perception/detector/unwired".to_string(),
            path(&["/perception/detector/nowhere"], 50.0),
        );
        let rows = monitor_rows(&m).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].max_latency_ms, 300,
            "the callback budget is unchanged"
        );
        assert_eq!(rows[0].route_trigger, "/sensing/scan");
        assert_eq!(rows[0].route_max_latency_ms, 149, "the tightest route");
        let rs = render_monitor_rs(&rows, &[]);
        assert!(
            rs.contains("route_trigger: \"/sensing/scan\", route_max_latency_ms: 149u32"),
            "{rs}"
        );

        // A timer path alone is no route.
        m.contracts.node_paths.retain(|k, _| k.ends_with("/tick"));
        let rows = monitor_rows(&m).expect("rows");
        assert_eq!(rows[0].route_trigger, "");
        assert_eq!(rows[0].route_max_latency_ms, 0);
    }

    /// phase-503 W5 -- `supervise:` on an input-triggered node path (play_launch
    /// phase 93's lowering) reaches the route row: the deadline, the reaction
    /// path id numbered from 1, the mechanism code; the generated Rust table
    /// carries them. A supervised path with no wired trigger is refused.
    #[test]
    fn a_supervised_path_bakes_its_deadline_reaction_and_mechanism() {
        use ros_launch_manifest_model::{PathContract, SuperviseContract, SuperviseMechanism};
        let mut m = model_with_contract();
        m.structure.topics.insert(
            "/sensing/scan".to_string(),
            TopicWiring {
                msg_type: "std_msgs/msg/String".to_string(),
                publishers: vec![],
                subscribers: vec!["/perception/detector/scan".to_string()],
                ..Default::default()
            },
        );
        let supervised = |input: &str| PathContract {
            input: vec![input.to_string()],
            output: vec!["/perception/detector/objects".to_string()],
            max_latency_ms: Some(149.0),
            supervise: Some(SuperviseContract {
                route_deadline_ms: 149.0,
                reaction: "/perception/detector/brake_now".to_string(),
                mechanism: SuperviseMechanism::Timer,
            }),
            ..Default::default()
        };
        m.contracts.node_paths.insert(
            "/perception/detector/react".to_string(),
            supervised("/perception/detector/scan"),
        );
        let rows = monitor_rows(&m).expect("rows");
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.route_max_latency_ms, 149);
        assert_eq!(r.route_deadline_ms, 149);
        assert_eq!(r.reaction, "/perception/detector/brake_now");
        assert_eq!(r.reaction_id, 1);
        assert_eq!(r.mechanism, 1, "timer");
        let rs = render_monitor_rs(&rows, &[]);
        assert!(
            rs.contains("route_deadline_ms: 149u32, reaction_id: 1u16, mechanism: 1u8"),
            "{rs}"
        );

        // A supervised path whose trigger is on no topic: nothing could watch it.
        m.contracts.node_paths.insert(
            "/perception/detector/unwired".to_string(),
            supervised("/perception/detector/nowhere"),
        );
        let err = monitor_rows(&m).unwrap_err().to_string();
        assert!(err.contains("/perception/detector/unwired"), "{err}");
    }

    /// phase-462 W2 -- a model whose subscription declares `on_violation` and
    /// whose reaction path declares `miss.action`.
    fn model_with_on_violation(
        action: Option<ros_launch_manifest_sched::MapperMissAction>,
        age_ms: Option<f64>,
    ) -> SystemModel {
        use ros_launch_manifest_model::{PathContract, SubContract};
        let mut m = SystemModel::default();
        m.contracts.node_paths.insert(
            "/perception/detector/proc".to_string(),
            PathContract {
                output: vec!["/perception/detector/objects".to_string()],
                max_latency_ms: Some(20.0),
                miss: action.map(|a| ros_launch_manifest_sched::MapperMiss {
                    action: Some(a),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        m.contracts.sub_endpoints.insert(
            "/perception/detector/scan".to_string(),
            SubContract {
                max_outage_ms: age_ms,
                on_violation: Some(ros_launch_manifest_model::OnViolationContract {
                    reaction: "/perception/detector/proc".to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn on_violation_rows_carry_the_lease_and_the_action() {
        let m = model_with_on_violation(
            Some(ros_launch_manifest_sched::MapperMissAction::Abort),
            Some(100.0),
        );
        let rows = violation_rows(&m).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].fqn, "/perception/detector/scan");
        assert_eq!(rows[0].silence_ms, 100, "the window is the declared outage");
        assert_eq!(rows[0].reaction, "/perception/detector/proc");
        assert_eq!(rows[0].action, "fault", "abort lowers to the fault hook");
    }

    /// A reaction with no miss policy still has to be reported.
    #[test]
    fn a_reaction_without_a_miss_policy_is_a_warn_row() {
        let m = model_with_on_violation(None, Some(50.0));
        let rows = violation_rows(&m).expect("rows");
        assert_eq!(rows[0].action, "warn");
        assert_eq!(rows[0].silence_ms, 50);
    }

    /// The negative control: a promise nothing could detect refuses.
    #[test]
    fn on_violation_without_an_age_bound_refuses() {
        let m = model_with_on_violation(
            Some(ros_launch_manifest_sched::MapperMissAction::Abort),
            None,
        );
        let err = violation_rows(&m).unwrap_err().to_string();
        assert!(err.contains("max_outage_ms"), "{err}");
        assert!(err.contains("/perception/detector/scan"), "{err}");
    }

    /// GitHub #7573 -- a requested deadline that detects the omission is the
    /// detector: no outage window needed, and no watchdog row, since the
    /// executor keeps the deadline itself.
    #[test]
    fn a_deadline_detected_reaction_needs_no_outage_bound() {
        let mut m = model_with_on_violation(None, None);
        m.contracts
            .sub_endpoints
            .get_mut("/perception/detector/scan")
            .unwrap()
            .qos = Some(ros_launch_manifest_model::Qos {
            deadline_ms: Some(30.0),
            ..Default::default()
        });
        assert!(violation_rows(&m).expect("rows").is_empty());
    }

    #[test]
    fn a_model_without_on_violation_has_no_rows() {
        assert!(
            violation_rows(&SystemModel::default())
                .expect("rows")
                .is_empty()
        );
        assert!(
            violation_rows(&model_with_contract())
                .expect("rows")
                .is_empty()
        );
    }
}

/// R1-N3 — convert the model's transport declarations into the plan's
/// [`PlanTransport`] shape (the type the board network bake consumes).
/// Unknown `kind` strings are a bake-time error (fail-loud).
/// R-code plan rework — synthesize the play_launch record shape the
/// workspace planner consumes (`{node: [...], container: [], load_node: []}`)
/// from a resolved SystemModel, so `nros plan` can plan from the committed
/// model without parsing launch XML. Params/remaps/env come resolved from
/// the model (post-46 `NodeInstance` carries them all).
pub fn plan_record_from_model(model: &SystemModel) -> serde_json::Value {
    let mut nodes: Vec<serde_json::Value> = Vec::new();
    let mut containers: Vec<serde_json::Value> = Vec::new();
    let mut load_nodes: Vec<serde_json::Value> = Vec::new();
    for (fqn, inst) in &model.structure.nodes {
        let bare = fqn.rsplit('/').next().unwrap_or(fqn).to_string();
        let ns = {
            let ns = &fqn[..fqn.len() - bare.len()];
            let ns = ns.trim_end_matches('/');
            if ns.is_empty() {
                "/".to_string()
            } else {
                ns.to_string()
            }
        };
        // #276 — projected params (files under inline).
        // Issue 2638 -- the device reader's convention: a list as `[a, b]`.
        // Issue 2640 -- through the projection the bakes and the probe share.
        let params: Vec<serde_json::Value> =
            nros_orchestration_ir::launch_param_text::baked_params(inst, fqn)
                .into_iter()
                .map(|(k, v)| serde_json::json!([k, v]))
                .collect();
        let remaps: Vec<serde_json::Value> = inst
            .remaps
            .iter()
            .map(|r| serde_json::json!([r.from, r.to]))
            .collect();
        let env: Vec<serde_json::Value> = inst
            .env
            .iter()
            .map(|e| serde_json::json!([e.name, e.value]))
            .collect();
        // Three-way classification (launch_synth-deletion precondition #1):
        // a container node feeds the record's `container` array, a composable
        // child (plugin + hosting container FQN) feeds `load_node` (linked by
        // `target_container_name`, the parser's shape the planner already
        // resolves), everything else is a plain `node`.
        if inst.is_container {
            containers.push(serde_json::json!({
                "package": inst.pkg.clone().unwrap_or_default(),
                "executable": inst.exec.clone().unwrap_or_default(),
                "name": bare,
                "namespace": ns,
                "params": params,
                "remaps": remaps,
                "env": env,
            }));
        } else if let (Some(plugin), Some(target)) = (&inst.plugin, &inst.container) {
            load_nodes.push(serde_json::json!({
                "package": inst.pkg.clone().unwrap_or_default(),
                "plugin": plugin,
                "target_container_name": target,
                "node_name": bare,
                "namespace": ns,
                "params": params,
                "remaps": remaps,
                "env": env,
            }));
        } else {
            nodes.push(serde_json::json!({
                "package": inst.pkg.clone().unwrap_or_default(),
                "executable": inst
                    .exec
                    .clone()
                    .or_else(|| {
                        inst.plugin
                            .as_deref()
                            .map(|p| p.rsplit("::").next().unwrap_or(p).to_string())
                    })
                    .unwrap_or_default(),
                "name": bare,
                "namespace": ns,
                "params": params,
                "remaps": remaps,
                "env": env,
            }));
        }
    }
    // Phase 434 — the exclusion relation rides the record, because the
    // planner infers callback groups from a record and never sees the model.
    // The KEY is always present when the record came from a model, even when
    // no node declares anything: its presence is what tells the planner the
    // contract's default applies (everything serialises), as opposed to a
    // legacy record where the planner's own inference is all there is.
    let node_concurrency: serde_json::Map<String, serde_json::Value> = model
        .contracts
        .node_concurrency
        .iter()
        .map(|(fqn, c)| (fqn.clone(), serde_json::json!(c.exclusive)))
        .collect();
    serde_json::json!({
        "node": nodes,
        "container": containers,
        "load_node": load_nodes,
        "node_concurrency": node_concurrency,
    })
}

pub fn plan_transports(
    model: &SystemModel,
) -> Result<Vec<crate::orchestration::plan::PlanTransport>> {
    use crate::orchestration::plan::{PlanTransport, TransportKind};
    let mut out = Vec::new();
    for t in &model.execution.transports {
        let kind = match t.kind.as_str() {
            "ethernet" => TransportKind::Ethernet,
            "wifi" => TransportKind::Wifi,
            "serial" => TransportKind::Serial,
            "can" => TransportKind::Can,
            other => bail!(
                "SystemModel transport kind '{other}' is not supported \
                 (ethernet | wifi | serial | can)"
            ),
        };
        // phase-206 W5 — `TransportBlock.interfaces` lives in the UPSTREAM
        // `ros-launch-manifest` schema, which we do not own, so the key can
        // still arrive from a `system.toml`. nano-ros has no NIC vocabulary to
        // lower it into any more; refuse it here rather than dropping it
        // silently, which is strictly worse than the no-op it used to be.
        if !t.interfaces.is_empty() {
            bail!(
                "SystemModel transport '{}': {}",
                t.id.as_deref().unwrap_or(&t.kind),
                crate::orchestration::plan::RETIRED_INTERFACES_REMEDY
            );
        }
        // RFC-0103 D10 (phase-497 W1) — refused, not dropped: the address has
        // one home now, and a value read by nothing is a silent no-op.
        if t.ip.is_some() || t.mac.is_some() || t.gateway.is_some() {
            bail!(
                "SystemModel transport '{}': {}",
                t.id.as_deref().unwrap_or(&t.kind),
                crate::orchestration::plan::RETIRED_TRANSPORT_ADDRESS_REMEDY
            );
        }
        out.push(PlanTransport {
            kind,
            id: t.id.clone(),
            ssid: t.ssid.clone(),
            password: t.password.clone(),
            device: t.device.clone(),
            baudrate: t.baudrate,
            rmw: t.rmw.clone(),
            locator: t.locator.clone(),
            domain: t.domain.map(u32::from),
            properties: Vec::new(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use ros_launch_manifest_model::Transport;

    #[test]
    fn transports_convert_and_unknown_kind_fails() {
        let mut m = SystemModel::default();
        m.execution.transports.push(Transport {
            kind: "ethernet".to_string(),
            id: Some("eth0".to_string()),
            domain: Some(7),
            ..Default::default()
        });
        let pts = plan_transports(&m).expect("converts");
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].domain, Some(7));

        m.execution.transports[0].kind = "carrier-pigeon".to_string();
        assert!(plan_transports(&m).is_err());
    }

    /// RFC-0103 D10 (phase-497 W1) — the upstream schema still has `ip` /
    /// `mac` / `gateway` on a transport, so a model can still carry them; they
    /// are refused naming the image's `net` table, never passed through to a
    /// plan where nothing reads them.
    #[test]
    fn a_transport_address_is_refused_naming_the_image_net_table() {
        for set in [
            |t: &mut Transport| t.ip = Some("10.0.2.50/24".into()),
            |t: &mut Transport| t.mac = Some("02:00:00:00:00:01".into()),
            |t: &mut Transport| t.gateway = Some("10.0.2.2".into()),
        ] {
            let mut m = SystemModel::default();
            let mut t = Transport {
                kind: "ethernet".to_string(),
                ..Default::default()
            };
            set(&mut t);
            m.execution.transports.push(t);
            let e = plan_transports(&m).unwrap_err().to_string();
            assert!(
                e.contains("[image.<id>.net.<if>]") && e.contains("retired"),
                "{e}"
            );
        }
    }

    /// phase-206 W5 — the upstream schema still HAS `interfaces`, so the only
    /// thing under our control is what we do when it arrives. Refuse, naming
    /// the backend config that does own NIC binding; the pre-W5 behaviour was
    /// to copy it into a plan nothing read.
    #[test]
    fn a_transport_naming_interfaces_is_refused_with_the_backend_remedy() {
        let mut m = SystemModel::default();
        m.execution.transports.push(Transport {
            kind: "ethernet".to_string(),
            id: Some("eth0".to_string()),
            interfaces: vec!["eth0".to_string(), "eth1".to_string()],
            ..Default::default()
        });
        let err = plan_transports(&m)
            .expect_err("an `interfaces` list must fail the bake")
            .to_string();
        assert!(err.contains("eth0"), "names the transport: {err}");
        assert!(err.contains("CYCLONEDDS_URI"), "names the remedy: {err}");
    }
}

#[cfg(test)]
mod cyclonedds_type_capacity_tests {
    //! Issue 0284 — model-derived CycloneDDS type-registry sizing (resolve + emit).
    use ros_launch_manifest_model::{ServiceWiring, SystemModel, TopicWiring};

    use super::{
        count_cyclonedds_registered_types, manage_cyclonedds_max_descriptor_types,
        manage_cyclonedds_max_types, resolve_cyclonedds_max_descriptor_types_with,
        resolve_cyclonedds_max_types_with,
    };

    /// A model with `msgs` distinct message topics + `actions` distinct actions.
    /// The tests wrap it with `bare_without_stock`: the stock node interfaces
    /// would add their own `rcl_interfaces` types to every count (phase-556
    /// W13).
    fn model(msgs: usize, actions: usize) -> SystemModel {
        let mut m = SystemModel::default();
        for i in 0..msgs {
            m.structure.topics.insert(
                format!("/t{i}"),
                TopicWiring {
                    msg_type: format!("pkg/msg/M{i}"),
                    publishers: vec![format!("/n/t{i}")],
                    subscribers: vec![],
                    ..Default::default()
                },
            );
        }
        for i in 0..actions {
            m.structure.actions.insert(
                format!("/a{i}"),
                ServiceWiring {
                    srv_type: format!("pkg/action/A{i}"),
                    server: vec![format!("/n/a{i}")],
                    client: vec![],
                    ..Default::default()
                },
            );
        }
        m
    }

    #[test]
    fn empty_and_small_models_emit_nothing() {
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock((SystemModel::default()).clone()),
                None
            )
            .unwrap(),
            None
        );
        // 10 msgs = 10 types <= default 32 → keep default, no emit.
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock((model(10, 0)).clone()),
                None
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn large_model_auto_sizes_to_next_power_of_two() {
        // 40 distinct msgs = 40 types → next_pow2 = 64.
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock((model(40, 0)).clone()),
                None
            )
            .unwrap(),
            Some(64)
        );
        // 4 actions = 4*8 + 3 = 35 types → 64.
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock((model(0, 4)).clone()),
                None
            )
            .unwrap(),
            Some(64)
        );
    }

    #[test]
    fn user_pin_too_small_fails_loud() {
        // 4 actions = 35 types, pinned to 32 → bail naming the derived 64.
        let err = resolve_cyclonedds_max_types_with(
            &crate::entity_inventory::bare_without_stock((model(0, 4)).clone()),
            Some(32),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("35 distinct DDS types"), "{err}");
        assert!(err.contains("64"), "{err}");
        assert!(err.contains("NROS_CYCLONEDDS_MAX_TYPES"), "{err}");
    }

    #[test]
    fn user_pin_large_enough_is_respected_no_emit() {
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock((model(0, 4)).clone()),
                Some(128)
            )
            .unwrap(),
            None
        );
    }

    /// phase-454 W6.c — the acceptance: a workspace past the hand-authored 256
    /// cap sizes `descriptors.cpp`'s table instead of silently dropping types.
    ///
    /// 300 distinct message types. Before this wave nothing derived that knob,
    /// so the image compiled with `Entry g_entries[256]` and `register_descriptor`
    /// discarded 44 registrations from a static constructor that cannot report —
    /// surfacing much later as `publisher_create` UNSUPPORTED for whichever
    /// package happened to be link-order last.
    #[test]
    fn an_over_cap_workspace_emits_a_descriptor_table_that_holds_it() {
        let m = model(300, 0);
        let derived = resolve_cyclonedds_max_descriptor_types_with(
            &crate::entity_inventory::bare_without_stock(m.clone()),
            None,
        )
        .unwrap()
        .expect("past the 256 default, so it must be emitted");
        assert_eq!(derived, 300, "the bare demand, not rounded and not floored");
        assert!(
            derived > 256,
            "the whole point: the silent-drop cap is raised"
        );
    }

    /// Under the default, nothing is emitted — an existing small image keeps
    /// compiling byte-identically to before this wave (RFC-0100 D6).
    #[test]
    fn a_small_model_emits_no_descriptor_table_knob() {
        assert_eq!(
            resolve_cyclonedds_max_descriptor_types_with(
                &crate::entity_inventory::bare_without_stock((model(40, 0)).clone()),
                None
            )
            .unwrap(),
            None
        );
        // And a model that registers nothing says nothing.
        assert_eq!(
            resolve_cyclonedds_max_descriptor_types_with(
                &crate::entity_inventory::bare_without_stock((SystemModel::default()).clone()),
                None
            )
            .unwrap(),
            None
        );
    }

    /// A user pin under the count fails LOUD rather than being overridden.
    ///
    /// Mirrors `user_pin_too_small_fails_loud` for the registry knob, and the
    /// message has to name the consequence: "raise it" is not actionable if the
    /// reader does not know that the alternative is a silent drop.
    #[test]
    fn a_descriptor_table_pin_under_the_count_fails_loud() {
        let err = resolve_cyclonedds_max_descriptor_types_with(
            &crate::entity_inventory::bare_without_stock((model(300, 0)).clone()),
            Some(256),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("300 distinct DDS types"), "{err}");
        assert!(
            err.contains("NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES"),
            "{err}"
        );
        assert!(err.contains("drops registrations"), "{err}");
        // Large enough is respected, with no emit.
        assert_eq!(
            resolve_cyclonedds_max_descriptor_types_with(
                &crate::entity_inventory::bare_without_stock((model(300, 0)).clone()),
                Some(512)
            )
            .unwrap(),
            None
        );
    }

    /// The two knobs read ONE count. A model change moves both or neither.
    #[test]
    fn both_cyclonedds_tables_are_sized_from_the_same_count() {
        use nros_orchestration_ir::type_descriptor_sizing as ty;
        let m = model(300, 0);
        let counted = count_cyclonedds_registered_types(
            &crate::entity_inventory::bare_without_stock(m.clone()),
        );
        assert_eq!(counted, 300);
        assert_eq!(
            resolve_cyclonedds_max_types_with(
                &crate::entity_inventory::bare_without_stock(m.clone()),
                None
            )
            .unwrap(),
            Some(ty::derive_max_types(counted))
        );
        assert_eq!(
            resolve_cyclonedds_max_descriptor_types_with(
                &crate::entity_inventory::bare_without_stock(m.clone()),
                None
            )
            .unwrap(),
            Some(ty::derive_max_descriptor_types(counted))
        );
    }

    /// The generalised writer keeps every rule the single-knob one had, for a
    /// SECOND key — which is the whole reason it was generalised.
    #[test]
    fn the_descriptor_table_knob_shares_the_managed_env_writer() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        assert!(manage_cyclonedds_max_types(ws, Some(64)).unwrap());
        assert!(manage_cyclonedds_max_descriptor_types(ws, Some(300)).unwrap());
        let cfg = std::fs::read_to_string(ws.join(".cargo/config.toml")).unwrap();
        assert!(cfg.contains("NROS_CYCLONEDDS_MAX_TYPES"), "{cfg}");
        assert!(
            cfg.contains("NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES"),
            "{cfg}"
        );
        assert!(cfg.contains("value = \"300\""), "{cfg}");
        assert!(
            cfg.contains("sizes the CycloneDDS descriptor table"),
            "the reason is per key: {cfg}"
        );
        // Removing one leaves the other alone -- the tag is per row.
        assert!(manage_cyclonedds_max_descriptor_types(ws, None).unwrap());
        let cfg = std::fs::read_to_string(ws.join(".cargo/config.toml")).unwrap();
        assert!(
            !cfg.contains("NROS_CYCLONEDDS_MAX_DESCRIPTOR_TYPES"),
            "{cfg}"
        );
        assert!(cfg.contains("NROS_CYCLONEDDS_MAX_TYPES"), "{cfg}");
    }

    #[test]
    fn emit_writes_env_with_force_and_tag_then_removes_idempotently() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();

        // Insert.
        assert!(manage_cyclonedds_max_types(ws, Some(64)).unwrap());
        let cfg = std::fs::read_to_string(ws.join(".cargo/config.toml")).unwrap();
        assert!(cfg.contains("[env]"), "{cfg}");
        assert!(cfg.contains("NROS_CYCLONEDDS_MAX_TYPES"), "{cfg}");
        assert!(cfg.contains("value = \"64\""), "{cfg}");
        assert!(cfg.contains("force = true"), "{cfg}");
        assert!(cfg.contains("nros-managed"), "{cfg}");

        // Idempotent: same value → no change.
        assert!(!manage_cyclonedds_max_types(ws, Some(64)).unwrap());

        // Remove managed line when the model shrinks back under the default.
        assert!(manage_cyclonedds_max_types(ws, None).unwrap());
        let cfg = std::fs::read_to_string(ws.join(".cargo/config.toml")).unwrap();
        assert!(!cfg.contains("NROS_CYCLONEDDS_MAX_TYPES"), "{cfg}");
    }

    #[test]
    fn a_users_unmanaged_env_line_is_never_clobbered() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join(".cargo")).unwrap();
        std::fs::write(
            ws.join(".cargo/config.toml"),
            "[env]\nNROS_CYCLONEDDS_MAX_TYPES = \"256\"\n",
        )
        .unwrap();

        // Emit is skipped (no tag) — the user's value stays authoritative.
        assert!(!manage_cyclonedds_max_types(ws, Some(64)).unwrap());
        let cfg = std::fs::read_to_string(ws.join(".cargo/config.toml")).unwrap();
        assert!(cfg.contains("\"256\""), "{cfg}");
        // Removal also leaves an unmanaged line alone.
        assert!(!manage_cyclonedds_max_types(ws, None).unwrap());
        assert!(
            std::fs::read_to_string(ws.join(".cargo/config.toml"))
                .unwrap()
                .contains("\"256\"")
        );
    }
}

/// GitHub #7683 -- the workspace-scope sidecar readers fold every launch
/// variant of a component whose variants differ in structure.
#[cfg(test)]
mod launch_variant_reader_tests {
    use std::path::Path;

    /// A typed sidecar: `nodes` nodes of `timers` timers, each timer's
    /// callback in `group`.
    fn sidecar(nodes: usize, timers: usize, group: &str) -> serde_json::Value {
        let mut ns = Vec::new();
        let mut cbs = Vec::new();
        for n in 0..nodes {
            let mut ts = Vec::new();
            for t in 0..timers {
                let cb = format!("cb{n}_{t}");
                ts.push(
                    serde_json::json!({"id": format!("t{n}_{t}"), "period_ms": 10, "callback": cb}),
                );
                cbs.push(
                    serde_json::json!({"id": cb, "kind": "timer", "group": group, "effects": [],
                    "source": {"artifact": "src/c.cpp", "line": null, "column": null}}),
                );
            }
            ns.push(serde_json::json!({"id": format!("node{n}"),
                "unresolved_name": {"value": format!("c{n}"), "kind": "relative"},
                "namespace": null, "publishers": [], "subscribers": [], "timers": ts,
                "services": [], "actions": []}));
        }
        serde_json::json!({
            "version": crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION,
            "package": "ctl_pkg", "component": "controller", "language": "cpp",
            "executable": "controller", "exported_symbol": null,
            "nodes": ns, "callbacks": cbs, "parameters": [],
            "trace": {"generator": "t", "package_manifest": "package.xml", "source_artifacts": []}
        })
    }

    fn workspace(dir: &Path, b_present: bool) -> std::path::PathBuf {
        let pkg = dir.join("src/ctl_pkg");
        let md = pkg.join("metadata");
        std::fs::create_dir_all(md.join("controller.variants")).unwrap();
        std::fs::write(
            pkg.join("package.xml"),
            "<?xml version=\"1.0\"?>\n<package format=\"3\"><name>ctl_pkg</name>\
             <version>0.0.0</version><description>t</description>\
             <maintainer email=\"a@b.c\">a</maintainer><license>MIT</license></package>",
        )
        .unwrap();
        // A: one node with three timers (3 slots). B: three nodes with two
        // timers each (6 slots). The component file copies A, not dominating.
        let a = sidecar(1, 3, "a_group");
        let b = sidecar(3, 2, "b_group");
        let mut top = a.clone();
        top["variants"] = serde_json::json!({"ids": ["aaaaaaaaaaaa", "bbbbbbbbbbbb"],
            "copy_of": "aaaaaaaaaaaa", "dominates": false});
        std::fs::write(md.join("controller.json"), top.to_string()).unwrap();
        std::fs::write(
            md.join("controller.variants/aaaaaaaaaaaa.json"),
            a.to_string(),
        )
        .unwrap();
        if b_present {
            std::fs::write(
                md.join("controller.variants/bbbbbbbbbbbb.json"),
                b.to_string(),
            )
            .unwrap();
        }
        md
    }

    /// The capacity check's slot count and the callback groups read every
    /// variant: the slots are B's (the copy states A's 3), the groups both.
    /// A listed variant that is missing refuses the slot count and is said by
    /// the group reader -- never the copy alone.
    #[test]
    fn the_workspace_readers_fold_every_launch_variant() {
        let td = tempfile::tempdir().unwrap();
        workspace(td.path(), true);
        let docs = super::load_workspace_metadata(td.path()).unwrap();
        assert_eq!(docs.len(), 2, "both variants, not the copy");
        let slots = super::metadata_slot_counts(&docs);
        assert_eq!(
            slots.get(&("ctl_pkg".to_string(), "controller".to_string())),
            Some(&6),
            "{slots:?}"
        );
        let groups = crate::orchestration::sched_task_resolver::sidecar_callback_groups(td.path());
        assert_eq!(
            groups[&("ctl_pkg".to_string(), "controller".to_string())],
            ["a_group", "b_group"]
        );

        let td = tempfile::tempdir().unwrap();
        workspace(td.path(), false);
        let err = format!(
            "{:#}",
            super::load_workspace_metadata(td.path()).unwrap_err()
        );
        assert!(err.contains("bbbbbbbbbbbb"), "{err}");
    }
}
