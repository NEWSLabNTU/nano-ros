//! The ONE entry renderer for every pack whose context is `LoweredEntry`
//! (phase-494 W3/W4, RFC-0091 §6b).
//!
//! There used to be one Rust emitter per entry language — `emit_c.rs` (340
//! non-test lines, 4 view structs) and `emit_cpp.rs` (797, 7) — each building
//! its own projection of the plan. They are gone. What a language contributes
//! now is DATA in its `pack.toml` plus, only if it needs a spelling nobody
//! provides yet, a row in `filters.rs`:
//!
//! 1. **Routing** — which pack renders a language on a board
//!    ([`pack::entry_pack_for`](super::pack::entry_pack_for)).
//! 2. **Admission** — what the pack declares it can do, checked against the
//!    plan BEFORE lowering: the component kinds it constructs, whether it
//!    needs the board's C-ABI runners, whether it renders a probe tail.
//! 3. **Lowering** — [`lower_image`], shared by every pack.
//! 4. **Rendering** — the pack's `entry_template`, with the `LoweredEntry` as
//!    its context.
//!
//! None of the four names a language.

use nros_entry_lower::{ComponentKind, LoweredEntry};

use super::{
    Lang, Plan,
    lower::{LowerOptions, component_kind, lower_image},
    pack::{PackContext, PackManifest, entry_pack_for, manifests},
};
use crate::orchestration::model_ingest::{AgeRow, MonitorRow};

pub use super::lower::ProbeExport;

/// Render `plan` as a typed entry in `language`, through the pack that
/// renders it on the plan's board.
pub fn emit_typed(language: Lang, plan: &Plan) -> Result<String, String> {
    emit(language, plan, &LowerOptions::default())
}

/// [`emit_typed`] plus the contract monitor rows (phase-462 W1).
pub fn emit_typed_monitored(
    language: Lang,
    plan: &Plan,
    monitors: &[MonitorRow],
    ages: &[AgeRow],
) -> Result<String, String> {
    emit_typed_monitored_lowered(
        language,
        plan,
        monitors,
        ages,
        None,
        &[],
        &ModeSchedTask::default(),
    )
    .map(|(src, _)| src)
}

/// [`emit_typed_monitored`], also handing back the [`LoweredEntry`] the TU was
/// rendered from — for a caller that states a fact about the image beside the
/// TU (the `--emit-link-libs` sidecar), so the fact and the TU come from ONE
/// lowering rather than two that could disagree.
pub fn emit_typed_monitored_lowered(
    language: Lang,
    plan: &Plan,
    monitors: &[MonitorRow],
    ages: &[AgeRow],
    hazard_model: Option<&ros_launch_manifest_model::SystemModel>,
    modes: &[(String, Vec<MonitorRow>, Vec<AgeRow>)],
    mode_sched_task: &ModeSchedTask,
) -> Result<(String, LoweredEntry), String> {
    emit_typed_ranked_lowered(
        language,
        plan,
        monitors,
        ages,
        hazard_model,
        modes,
        mode_sched_task,
        &[],
    )
}

/// [`emit_typed_monitored_lowered`], also seeding each ranked node's
/// contract rank (phase-509 P2, RFC-0108 D2): `(node FQN, rank)`, 0 the most
/// urgent, from [`super::EntryDerivation::node_ranks`].
#[allow(clippy::too_many_arguments)]
pub fn emit_typed_ranked_lowered(
    language: Lang,
    plan: &Plan,
    monitors: &[MonitorRow],
    ages: &[AgeRow],
    hazard_model: Option<&ros_launch_manifest_model::SystemModel>,
    modes: &[(String, Vec<MonitorRow>, Vec<AgeRow>)],
    mode_sched_task: &ModeSchedTask,
    node_ranks: &[(String, u8)],
) -> Result<(String, LoweredEntry), String> {
    emit_typed_image_lowered(
        language,
        plan,
        monitors,
        ages,
        hazard_model,
        modes,
        mode_sched_task,
        node_ranks,
        &[],
    )
}

/// [`emit_typed_ranked_lowered`], also baking the image's RMW session
/// properties (RFC-0109 D8, phase-514 W3).
#[allow(clippy::too_many_arguments)]
pub fn emit_typed_image_lowered(
    language: Lang,
    plan: &Plan,
    monitors: &[MonitorRow],
    ages: &[AgeRow],
    hazard_model: Option<&ros_launch_manifest_model::SystemModel>,
    modes: &[(String, Vec<MonitorRow>, Vec<AgeRow>)],
    mode_sched_task: &ModeSchedTask,
    node_ranks: &[(String, u8)],
    session_properties: &[(String, String)],
) -> Result<(String, LoweredEntry), String> {
    emit_typed_image_companions_lowered(
        language,
        plan,
        monitors,
        ages,
        hazard_model,
        modes,
        mode_sched_task,
        node_ranks,
        session_properties,
        &[],
        &[],
    )
}

/// [`emit_typed_image_lowered`], also installing the image's E2E companion
/// table, `(topic, Data ID)` rows, before any entity is created.
// GitHub #7556.
#[allow(clippy::too_many_arguments)]
pub fn emit_typed_image_companions_lowered(
    language: Lang,
    plan: &Plan,
    monitors: &[MonitorRow],
    ages: &[AgeRow],
    hazard_model: Option<&ros_launch_manifest_model::SystemModel>,
    modes: &[(String, Vec<MonitorRow>, Vec<AgeRow>)],
    mode_sched_task: &ModeSchedTask,
    node_ranks: &[(String, u8)],
    session_properties: &[(String, String)],
    companions: &[(String, u16, u8)],
    qos_deadlines: &[(String, String, String, u64, u16)],
) -> Result<(String, LoweredEntry), String> {
    emit_lowered(
        language,
        plan,
        &LowerOptions {
            monitors,
            ages,
            hazard_model,
            modes,
            mode_deadlines: Some(&mode_sched_task.deadlines),
            mode_switch: &mode_sched_task.switch,
            probe: None,
            node_ranks,
            session_properties,
            companions,
            qos_deadlines,
        },
    )
}

/// phase-462 W4c -- what a contract's modes do to the sched tasks: each mode's
/// derived sched task deadlines and its switch budget.
#[derive(Debug, Clone, Default)]
pub struct ModeSchedTask {
    pub deadlines: nros_orchestration_ir::mode_variants::ModeSchedTaskDeadlines,
    pub switch: Vec<(u32, String)>,
}

/// phase-308 W1 — the metadata probe: the same TU an entry would be, with a
/// recording tail. Rendered by THE pack that declares `metadata_probe` (the
/// C++ one today), whatever the component's language, because the probe is a
/// HOST binary that constructs the component through whichever seam it has.
/// Found by its declaration rather than named here, so moving the probe tail
/// to another pack is a manifest edit.
pub fn emit_typed_probe(plan: &Plan, export: &ProbeExport) -> Result<String, String> {
    let all = manifests()?;
    let mut probes = all.iter().filter(|(_, m)| m.metadata_probe);
    let (pack, manifest) = probes
        .next()
        .ok_or("no entry pack declares `metadata_probe`")?;
    if let Some((other, _)) = probes.next() {
        return Err(format!(
            "entry packs `{pack}` and `{other}` both declare `metadata_probe` — the \
             probe would render through whichever sorts first"
        ));
    }
    render_pack(
        pack,
        manifest,
        &all,
        plan,
        &LowerOptions {
            probe: Some(export),
            ..Default::default()
        },
    )
}

/// Route, admit, lower, render.
pub fn emit(language: Lang, plan: &Plan, opts: &LowerOptions<'_>) -> Result<String, String> {
    emit_lowered(language, plan, opts).map(|(src, _)| src)
}

/// [`emit`], keeping the lowered entry.
fn emit_lowered(
    language: Lang,
    plan: &Plan,
    opts: &LowerOptions<'_>,
) -> Result<(String, LoweredEntry), String> {
    let info =
        entry_pack_for(language, &plan.board).map_err(|e| format!("typed entry emit: {e}"))?;
    let all = manifests()?;
    let manifest = all
        .get(info.pack.as_str())
        .ok_or_else(|| format!("no entry pack `{}`", info.pack))?;
    render_pack_lowered(&info.pack, manifest, &all, plan, opts)
}

/// Admit `plan` against `manifest`, lower it, and render the pack's entry
/// template — the whole of what a `LoweredEntry` pack needs from Rust.
///
/// `all` is every pack, for one purpose: a refused component names the packs
/// that WOULD construct it, read from their manifests rather than written here.
pub(crate) fn render_pack(
    pack: &str,
    manifest: &PackManifest,
    all: &std::collections::BTreeMap<&'static str, PackManifest>,
    plan: &Plan,
    opts: &LowerOptions<'_>,
) -> Result<String, String> {
    render_pack_lowered(pack, manifest, all, plan, opts).map(|(src, _)| src)
}

/// [`render_pack`], keeping the lowered entry.
fn render_pack_lowered(
    pack: &str,
    manifest: &PackManifest,
    all: &std::collections::BTreeMap<&'static str, PackManifest>,
    plan: &Plan,
    opts: &LowerOptions<'_>,
) -> Result<(String, LoweredEntry), String> {
    let lowered = admit_and_lower(pack, manifest, all, plan, opts)?;
    let template = manifest
        .entry_template
        .as_deref()
        .ok_or_else(|| format!("entry pack `{pack}` declares no entry_template"))?;
    let src = super::render::render(template, &lowered)?;
    Ok((src, lowered))
}

/// Steps 2 and 3, split out so a pack loaded from outside the bundle (the
/// phase-494 W5 data-only pack) is admitted and lowered by the SAME code.
pub(crate) fn admit_and_lower(
    pack: &str,
    manifest: &PackManifest,
    all: &std::collections::BTreeMap<&'static str, PackManifest>,
    plan: &Plan,
    opts: &LowerOptions<'_>,
) -> Result<LoweredEntry, String> {
    if manifest.context != Some(PackContext::LoweredEntry) {
        return Err(format!(
            "entry pack `{pack}` does not render a LoweredEntry (its context is {:?}), \
             so `nros dev codegen entry` cannot drive it",
            manifest.context
        ));
    }
    let family = crate::orchestration::board_key::board_family(&plan.board)
        .map_err(|e| format!("typed entry emit: {e}"))?;

    // The pack calls the board's C-ABI runners. The routing sends such a
    // language elsewhere on a family that exports none, so this is reached
    // only when a caller names the pack directly — and then it must refuse
    // rather than render a call to a symbol the target does not have (the
    // `c_freertos_one` golden once recorded exactly that).
    if manifest.c_abi_runners && !family.has_c_run_components() {
        return Err(format!(
            "typed entry emit (`{pack}` pack): board `{}` has no C-ABI `run_components` \
             (`BoardFamily::c_abi_runners`), so the `{pack}` pack has no runner to call. \
             `nros dev codegen entry-pack --board {}` reports which pack renders it.",
            plan.board, plan.board,
        ));
    }

    for n in &plan.nodes {
        let kind = component_kind(n);
        if !manifest.components.contains(&kind) {
            return Err(refuse_component(pack, manifest, all, n, kind));
        }
        // Issue 1854 -- every other kind installs the node's QoS override
        // table (the `c` / `configure` arms with `set_qos_overrides`, the
        // `rclcpp` arm on its handle). A `rust` component is installed
        // through `__nros_component_<pkg>_install(node, executor, self, params,
        // n_params)`, which carries launch params (issue 2568) but no QoS table,
        // so rendering it would run the node with the
        // code's QoS while the plan states another -- the silent drop issue
        // 0303 made every QoS producer refuse.
        if kind == ComponentKind::Rust && !n.qos_overrides.is_empty() {
            return Err(format!(
                // issue 1854.
                "typed entry emit (`{pack}` pack): node pkg `{}` exec `{}` is a `rust` \
                 component with {} `qos_overrides.*` parameter(s) (first: `{}`), and the \
                 C-ABI install seam a `{pack}` entry calls carries no QoS override table; \
                 build that component's image with `nros::main!` or drop the override \
",
                n.pkg,
                n.exec,
                n.qos_overrides.len(),
                n.qos_overrides[0].topic,
            ));
        }
    }

    if opts.probe.is_some() && !manifest.metadata_probe {
        return Err(format!(
            "entry pack `{pack}` does not render a metadata-probe tail (`metadata_probe`)"
        ));
    }

    let lowered = lower_image(plan, opts)?;

    if manifest.c_abi_runners
        && lowered.sched_tasks.is_some()
        && lowered
            .boot
            .as_ref()
            .is_some_and(|b| b.runners.run_sched_tasks.is_none())
    {
        return Err(format!(
            "typed entry emit (`{pack}` pack): board `{}` has a C-ABI `run_components` \
             but no C-ABI `run_sched_tasks`, so a sched-task entry has no runner to call",
            plan.board
        ));
    }
    Ok(lowered)
}

/// The refusal for a node the pack cannot construct, naming what can.
fn refuse_component(
    pack: &str,
    manifest: &PackManifest,
    all: &std::collections::BTreeMap<&'static str, PackManifest>,
    n: &super::PlanNode,
    kind: ComponentKind,
) -> String {
    let accepted = manifest
        .components
        .iter()
        .map(|k| format!("`{}`", k.as_str()))
        .collect::<Vec<_>>()
        .join(" or ");
    let others: Vec<String> = all
        .iter()
        .filter(|(name, m)| {
            **name != pack
                && m.context == Some(PackContext::LoweredEntry)
                && m.components.contains(&kind)
        })
        .filter_map(|(_, m)| m.language.map(|l| format!("`--lang {l}`")))
        .collect();
    let hint = if others.is_empty() {
        String::new()
    } else {
        format!(
            " (use {} for a `{}` component)",
            others.join(" or "),
            kind.as_str()
        )
    };
    format!(
        "typed entry emit (`{pack}` pack): node pkg `{}` exec `{}` is lang `{}` (a `{}` \
         component), not {accepted} — the `{pack}` entry pack constructs {accepted} \
         components only{hint}",
        n.pkg,
        n.exec,
        n.lang.map_or("<unset>", Lang::as_str),
        kind.as_str(),
    )
}

/// phase-462 W3b -- a model consistent with the two packs' monitor fixture
/// rows (`/talker/chatter` at 10 Hz, `/listener/chatter` age 150 ms, both on
/// `/chatter`) plus one hazard guarding `/chatter`. Shared by `tests_c` and
/// `tests_cpp` so both packs are asked about ONE model.
#[cfg(test)]
pub(crate) fn hazard_fixture_model() -> ros_launch_manifest_model::SystemModel {
    hazard_fixture_model_reacting(false)
}

/// [`hazard_fixture_model`], optionally with the hazard reacting through
/// `/listener/react`, a path whose `safe_state` emits `/talker/chatter`
/// (phase-462 W3c: the reaction gets id 1, the sink is rate row 0), and one
/// rung ending on `/chatter` whose route play_launch charged 12.5 ms
/// (play_launch phase 96 W4.2: judged on rate row 0, rounded up to 13).
#[cfg(test)]
pub(crate) fn hazard_fixture_model_reacting(
    reacting: bool,
) -> ros_launch_manifest_model::SystemModel {
    let yaml = "meta:\n  version: 1\nstructure:\n  scopes:\n    d.launch.xml:\n      \
                file: d.launch.xml\n  nodes:\n    /talker:\n      scope: d.launch.xml\n      \
                pkg: talker_pkg\n      exec: talker\n      node_name: talker\n      \
                namespace: /\n    /listener:\n      scope: d.launch.xml\n      \
                pkg: listener_pkg\n      exec: listener\n      node_name: listener\n      \
                namespace: /\n  topics:\n    /chatter:\n      type: std_msgs/msg/String\n      \
                pub: [/talker/chatter]\n      sub: [/listener/chatter]\n\
                contracts:\n  pub_endpoints:\n    /talker/chatter:\n      min_rate_hz: 10.0\n  \
                sub_endpoints:\n    /listener/chatter:\n      max_outage_ms: 150.0\n      \
                on_violation:\n        on: [omission]\n        reaction: /listener/react\n  \
                node_paths:\n    /listener/react:\n      input: [/listener/chatter]\n      \
                output: [/talker/chatter]\n  \
                hazards:\n    d.launch.xml/chatter_lost:\n      monitors:\n        \
                - members: [/chatter]\n      ftti_ms: 400.0\n";
    let yaml = if reacting {
        yaml.replace(
            "      ftti_ms: 400.0\n",
            "      ftti_ms: 400.0\n      reaction: /listener/react\n      rungs:\n        \
             - rung: react\n          role: floor\n          route_ms: 12.5\n          \
             starts_at: /listener\n          output: [/chatter]\n",
        )
        .replace(
            "      output: [/talker/chatter]\n  hazards:",
            "      output: [/talker/chatter]\n      safe_state:\n        emits: /talker/chatter\n  \
             hazards:",
        )
    } else {
        yaml.to_string()
    };
    ros_launch_manifest_model::SystemModel::from_yaml_str(&yaml).expect("hazard fixture parses")
}

/// rlm v0.3.13 -- [`hazard_fixture_model`] with the hazard tracing to a
/// requirement, so both packs can be asked whether it reaches the bake.
#[cfg(test)]
pub(crate) fn hazard_fixture_model_with_requirement() -> ros_launch_manifest_model::SystemModel {
    let mut m = hazard_fixture_model();
    for h in m.contracts.hazards.values_mut() {
        h.requirement = Some(ros_launch_manifest_model::RequirementContract {
            id: "SR-7".to_string(),
            source: Some("hara.md".to_string()),
        });
    }
    m
}

#[cfg(test)]
mod tests_c;
#[cfg(test)]
mod tests_cpp;
#[cfg(test)]
mod tests_data_pack;
