use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::schema::{InterfaceRef, ParameterValue, QosProfile, SourceLocation, SourceName};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMetadata {
    pub version: u32,
    pub package: String,
    pub component: String,
    pub language: ComponentLanguage,
    pub executable: Option<String>,
    pub exported_symbol: Option<String>,
    pub nodes: Vec<SourceNode>,
    pub callbacks: Vec<SourceCallback>,
    pub parameters: Vec<SourceParameter>,
    /// Issue 2650 (schema v6) -- the longest parameter `description` the code
    /// set while the probe watched, in bytes, before truncation. `None` when
    /// the key is absent, which means nobody watched (a pre-v6 producer, or
    /// one that cannot observe prose) and is NOT the same fact as `Some(0)`.
    ///
    /// Issue 2689 -- declared here because this struct is
    /// `deny_unknown_fields`: without it every v6 sidecar failed to parse,
    /// so every sidecar read as stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_description_max_len: Option<u64>,
    /// Issue 2650 (schema v6) -- the longest `additional_constraints` text,
    /// with the same absent-versus-`0` rule as
    /// [`Self::parameter_description_max_len`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_constraints_max_len: Option<u64>,
    /// Issue 2964 (schema v7) -- whether `parameters` is the node's WHOLE
    /// declaration set: `Some(true)` only when the probe watched every
    /// declaration route, took every row, and no node opted into undeclared
    /// parameters. Absent means nobody watched, so an empty `parameters` is
    /// then no evidence of zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_declarations_watched: Option<bool>,
    // GitHub #6713 (schema v10).
    /// What the code set on its executors while the probe watched: the facts
    /// that decide whether an arrival waits one more pass. Absent means nobody
    /// watched, never the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<ExecutorSettings>,
    pub trace: SourceMetadataTrace,
    /// phase-307 W2 — how this sidecar was produced and from what.
    ///
    /// Absent on a raw harness emission and on the hand-written test fixtures;
    /// the refresh step stamps it. A consumer reads it to tell a sidecar that
    /// describes the current source from museum data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<SourceMetadataProvenance>,
    /// Issue 2640 (phase-566 D4) -- the launch values the probe constructed
    /// the component with (`seeds`), or why it ran on its declaration defaults
    /// although launch instances name it (`unseeded`). Stamped CLI-side beside
    /// [`Self::provenance`]; absent when no launch instance names the
    /// component. The Rust harness writes it too (phase-566 W4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<super::probe_seeds::ProbeSeedRecord>,
    /// GitHub #7683 (design D2) -- set on `<component>.json` only when the
    /// component's launch instances resolve to two or more value sets, each
    /// probed into `<component>.variants/<id>.json`. Absent otherwise, so a
    /// component with one variant keeps the sidecar it had before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variants: Option<SidecarVariants>,
}

/// GitHub #7683 -- what `<component>.json` says about the variant sidecars
/// beside it (`<component>.variants/<id>.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SidecarVariants {
    /// Every variant's id, sorted.
    pub ids: Vec<String>,
    /// The variant whose probe this file is a copy of.
    pub copy_of: String,
    /// `copy_of` is at least as large as every other variant in every entity
    /// kind, so this file is their per-kind maximum. When `false` no variant
    /// dominates (they differ in structure): the file still serves readers
    /// that see the whole workspace, and every per-image reader REFUSES it
    /// (ruling on GitHub #7683, open point 1).
    pub dominates: bool,
}

/// GitHub #7683 -- the directory holding `top`'s variant sidecars:
/// `<dir>/<component>.variants/`. Its name has no `.json` extension, so no
/// `metadata/*.json` glob lists it or anything in it.
pub fn variants_dir(top: &Path) -> PathBuf {
    nros_orchestration_ir::sidecar_variants::variants_dir(top)
}

/// GitHub #7683 -- the sidecar of launch variant `id` of the component whose
/// sidecar is `top` (`nros_orchestration_ir::sidecar_variants`, the rule the
/// `nros::main!` macro reads them by).
pub fn variant_sidecar_path(top: &Path, id: &str) -> PathBuf {
    nros_orchestration_ir::sidecar_variants::variant_sidecar_path(top, id)
}

/// GitHub #7683 (design D4) -- the sidecar a per-image reader reads for one
/// instance of `decl`, whose launch values are `params` (the plan record's,
/// or `launch_param_text::baked_params`; `qos_overrides.*` are ignored).
pub fn sidecar_for_instance(
    decl: &super::workspace::ComponentDeclaration,
    params: &[(String, String)],
) -> Result<PathBuf, String> {
    sidecar_for_instance_at(&decl.source_metadata_path(), params)
}

/// [`sidecar_for_instance`] for the component whose sidecar is `top`.
///
/// The instance's variant sidecar when it exists; else `top`, unless `top`
/// says the component has variants -- then the instance's is missing (a stale
/// probe directory), which is refused naming the component and the id, never
/// answered from another variant. A `top` that does not parse, or does not
/// exist, is returned as is: its reader reports it as it always has.
pub fn sidecar_for_instance_at(top: &Path, params: &[(String, String)]) -> Result<PathBuf, String> {
    let id = super::probe_seeds::variant_id(params);
    let variant = variant_sidecar_path(top, &id);
    if variant.is_file() {
        return Ok(variant);
    }
    match read_variants(top) {
        Some(v) => Err(format!(
            "{}: the component has {} launch variants ({}) and none is the probe of this              instance's launch values (variant `{id}`, expected at {}); re-run `nros configure`              so its probe runs",
            top.display(),
            v.ids.len(),
            v.ids.join(", "),
            variant.display()
        )),
        None => Ok(top.to_path_buf()),
    }
}

/// GitHub #7683 -- refuse `top` for a per-image reader that cannot name an
/// instance's variant, when it is not the per-kind maximum of its variants.
/// `Ok` for a component with one variant, or none.
pub fn check_top_serves_an_image(top: &Path) -> Result<(), String> {
    match read_variants(top) {
        Some(v) if !v.dominates => Err(format!(
            "{}: its launch variants ({}) differ in structure and none is at least as              large as the others in every entity kind, so this file cannot size one              image; a per-image reader must read the instance's own variant sidecar",
            top.display(),
            v.ids.join(", ")
        )),
        _ => Ok(()),
    }
}

/// The `variants` field of the sidecar at `path`, read leniently (a reader
/// that only routes to a file need not hold the whole schema).
pub fn read_variants(path: &Path) -> Option<SidecarVariants> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    serde_json::from_value(v.get("variants")?.clone()).ok()
}

/// GitHub #7683 -- how many entities of each kind a sidecar records: every
/// array under its `nodes[*]` summed by key, plus its `callbacks` and
/// `parameters`. What "per-kind maximum" ranges over.
pub fn entity_kind_counts(doc: &serde_json::Value) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    for node in doc
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(obj) = node.as_object() {
            for (k, v) in obj {
                if let Some(a) = v.as_array() {
                    *out.entry(format!("nodes.{k}")).or_insert(0) += a.len();
                }
            }
        }
    }
    for k in ["callbacks", "parameters", "nodes"] {
        if let Some(a) = doc.get(k).and_then(serde_json::Value::as_array) {
            *out.entry(k.to_string()).or_insert(0) += a.len();
        }
    }
    out
}

/// GitHub #7683 -- the index of the variant that is at least as large as
/// every other in every kind ([`entity_kind_counts`]), or `None`.
pub fn dominating_variant(docs: &[serde_json::Value]) -> Option<usize> {
    let counts: Vec<_> = docs.iter().map(entity_kind_counts).collect();
    (0..counts.len()).find(|&i| {
        counts.iter().all(|other| {
            other
                .iter()
                .all(|(k, n)| counts[i].get(k).copied().unwrap_or(0) >= *n)
        })
    })
}

/// A sidecar's `executor` (schema v10): what the code set on its executors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorSettings {
    /// The probe ran the image's own program (a census), so the executors it
    /// saw are the image's; `false` when it ran only the components'
    /// registration, on an executor of its own.
    pub whole_program: bool,
    /// An executor was opened while the probe watched.
    pub opened: bool,
    pub semantics: ExecutorSemanticsSeen,
    pub trigger: ExecutorTriggerSeen,
    // GitHub #7140 (schema v13).
    /// The code registered a wake source on an executor, whose next-deadline
    /// function runs on every pass under the executor's lock. Absent from an
    /// older probe, which did not watch for one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub registers_wake_source: bool,
    // GitHub #6832 (schema v11).
    /// The executor's own statement of its sources of wakes that release no
    /// member, as the runtime the probe linked states it. Absent from an older
    /// probe, which states nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<SourceWake>,
    // GitHub #6820 (schema v14).
    /// The executor's own statement of how it holds its lock across the tail
    /// of a pass, as the runtime the probe linked states it. Absent from an
    /// older probe, which states nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_tail: Option<nros_orchestration_ir::rta::TailLock>,
}

// GitHub #6832 (schema v11).
/// A sidecar's `executor.wake`: the executor's sources of wakes that release
/// no member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceWake {
    /// The executor names every such source.
    pub complete: bool,
    pub sources: Vec<SourceWakeSource>,
}

/// One source of [`SourceWake`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceWakeSource {
    pub name: String,
    pub on: nros_orchestration_ir::rta::WakeLevel,
    pub effect: nros_orchestration_ir::rta::WakeEffect,
    /// The least distance between two of its wakes, µs; absent when the
    /// executor cannot state it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_us: Option<u64>,
    /// It fires once per contract row of this kind of its node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_row: Option<nros_orchestration_ir::rta::PerRow>,
    pub call_site: String,
}

impl SourceWake {
    /// The statement the analysis reads.
    #[must_use]
    pub fn pass_wake(&self) -> nros_orchestration_ir::rta::PassWake {
        nros_orchestration_ir::rta::PassWake {
            complete: self.complete,
            unattributed: Vec::new(),
            sources: self
                .sources
                .iter()
                .map(|s| nros_orchestration_ir::rta::WakeSource {
                    name: s.name.clone(),
                    on: s.on,
                    effect: s.effect,
                    period_us: s.period_us,
                    call_site: Some(s.call_site.clone()),
                    per_row: s.per_row,
                    trigger: None,
                })
                .collect(),
        }
    }
}

/// The semantics the code set, the worst over its executors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorSemanticsSeen {
    /// Every callback sees the latest data when it runs (the default).
    Standard,
    /// Inputs are sampled at the start of a pass.
    LogicalExecutionTime,
}

/// The trigger the code set, the worst over its executors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorTriggerSeen {
    /// A pass runs when any handle is ready (the default).
    Any,
    /// A trigger that can hold a ready callback back.
    Narrow,
}

/// phase-307 W2 — sidecar provenance stamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMetadataProvenance {
    /// Content digest of the component sources the sidecar was derived from.
    /// Content-addressed, NOT mtime-based — see `metadata_refresh`.
    pub inputs_digest: String,
    /// Producer identity + version (`nros 0.5.0`).
    pub generator: String,
}

/// The language a component is written in, as recorded in source metadata.
///
/// phase-432 W2.1 — an ALIAS for the one enumeration. The serde repr is
/// unchanged (`snake_case`: `rust` / `c` / `cpp`), which matters because this
/// field is written to metadata files on users' disks;
/// `nros_lang`'s `serde_repr_is_the_on_disk_contract` pins those spellings.
pub type ComponentLanguage = nros_lang::Language;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_default_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
    pub unresolved_name: SourceName,
    pub namespace: Option<String>,
    /// RFC-0128 D2 (phase-554 W2.b, schema v5) -- this node's own code
    /// registered a lifecycle state machine while the probe ran it.
    ///
    /// Observed at the executor's lifecycle funnel, never declared, and
    /// written only when true: `false` (absent) is a plain node, which is the
    /// run-time rule as well. Declared here for the `deny_unknown_fields`
    /// reason `in_place` is (issue 0518).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lifecycle: bool,
    pub publishers: Vec<SourcePublisher>,
    pub subscribers: Vec<SourceSubscriber>,
    pub timers: Vec<SourceTimer>,
    pub services: Vec<SourceService>,
    pub actions: Vec<SourceAction>,
    /// issue 0900 — the CLIENT halves, which size the executor arena.
    ///
    /// `#[serde(default)]` because this struct is `deny_unknown_fields` and a
    /// sidecar emitted before these existed must still parse. An empty vector
    /// from an OLD sidecar is indistinguishable from a component that genuinely
    /// has no clients, which is why its consumer (the retired
    /// ~~`entity_facts`~~) keyed on the sidecar's presence rather than on the
    /// count being zero.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_clients: Vec<SourceClient>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_clients: Vec<SourceClient>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePublisher {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub unresolved_topic: SourceName,
    pub interface: InterfaceRef,
    pub qos: QosProfile,
    /// Schema v8 -- `runtime` when the RUNTIME created this endpoint for its
    /// own use (parameter services, `/rosout`, lifecycle services, an action's
    /// internal endpoints); absent when the application did. Declared here
    /// for the `deny_unknown_fields` reason `in_place` is (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<EndpointCreator>,
    /// Schema v16 (GitHub #7731) -- where the code created this endpoint.
    /// Absent when nobody recorded it, and in every older sidecar: `None`
    /// reads as "unknown", never as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSubscriber {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub unresolved_topic: SourceName,
    pub interface: InterfaceRef,
    pub qos: QosProfile,
    pub callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_slot: Option<u32>,
    /// phase-457 W3 (schema v3) — the CALL SITE's half of this subscription's
    /// `registration_path`, when something observed the registration.
    ///
    /// This reader does not USE it; `leaf_entity_env` is what carries it into
    /// `EntityDecl::in_place_capable`. It is declared here because the struct
    /// is `deny_unknown_fields`, which is the trap issue 0518 records for
    /// `period_us` one field over: a key added to the emitter and to ONE
    /// reader makes every source-metadata parse fail outright, four frames
    /// from the writer.
    ///
    /// W3 added the emitter and `leaf_entity_env` and not this, and nothing
    /// caught it, because no producer that reaches this reader emitted the
    /// key — the Rust probe observes no registration at all, which is issue
    /// 1522. Making the Rust road STATE the row is what first sent an
    /// `in_place` through here, as `unknown field 'in_place'` on an ordinary
    /// `nros build` of `examples/linux/rust/listener`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_place: Option<bool>,
    /// Issue 1648 (schema v4) -- the BUFFERED row the same registration
    /// claimed. Declared here for the `deny_unknown_fields` reason `in_place`
    /// is (issue 0518): a key the emitter writes and this struct does not name
    /// makes every source-metadata parse fail outright.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffered: Option<String>,
    // GitHub #6693.
    /// Schema v12 -- the callback group the executor placed
    /// this callback in, observed at the registration. Absent means nobody
    /// observed it, which a consumer placing callbacks by group refuses.
    /// Declared here for the `deny_unknown_fields` reason `in_place` is
    /// (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_group: Option<RegisteredGroup>,
    /// Schema v8 -- `runtime` when the RUNTIME created this endpoint for its
    /// own use (parameter services, `/rosout`, lifecycle services, an action's
    /// internal endpoints); absent when the application did. Declared here
    /// for the `deny_unknown_fields` reason `in_place` is (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<EndpointCreator>,
    /// Schema v16 (GitHub #7731) -- where the code created this endpoint.
    /// Absent when nobody recorded it, and in every older sidecar: `None`
    /// reads as "unknown", never as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
}

// GitHub #6693.
/// Schema v12 -- where the executor placed one callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisteredGroup {
    /// The node whose group table holds the group, fully qualified.
    pub node: String,
    /// The group; `None` (`null`) is that node's default group.
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceTimer {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    /// Truncating. Kept because every committed plan fixture and the planner's
    /// JSON path read it, and #505 deliberately kept emitting it.
    pub period_ms: u64,
    /// Issue 0505 — the same period at the executor's own resolution.
    ///
    /// ADDITIVE: `write_timer_json` emits both, so this is `Option` and
    /// defaulted rather than replacing `period_ms`. It is optional for one more
    /// reason — the hand-written fixtures under `tests/fixtures/orchestration/`
    /// predate #505 and legitimately carry only the millisecond field.
    ///
    /// This struct is `deny_unknown_fields`, which is why the addition was not
    /// merely ignored: every source-metadata parse failed outright with
    /// `unknown field 'period_us'` until this line existed (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_us: Option<u64>,
    /// phase-463 W1 (sidecar schema v2) -- which timer entry the row came
    /// through, or `guard_condition` for a guard condition, which shares this
    /// array because it occupies one callback slot like a timer. `None` on a
    /// v1 sidecar, where every row was a timer as far as anyone could tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SourceTimerKind>,
    pub callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_slot: Option<u32>,
    // GitHub #6693.
    /// Schema v12 -- the callback group the executor placed
    /// this callback in, observed at the registration. Absent means nobody
    /// observed it, which a consumer placing callbacks by group refuses.
    /// Declared here for the `deny_unknown_fields` reason `in_place` is
    /// (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_group: Option<RegisteredGroup>,
}

/// Schema v8 -- who created an endpoint row, when it was not the
/// application. The spelling is `nros::node_metadata`'s, which is the one
/// emitter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndpointCreator {
    /// The runtime made it for its own use.
    Runtime,
}

/// phase-463 W1 -- the `kind` of a `timers[]` row (schema v2). The spellings
/// are `nros::node_metadata`'s, which is the one emitter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceTimerKind {
    Wall,
    Clock,
    Oneshot,
    InGroup,
    GuardCondition,
    /// A device event source: one callback slot and no period, like a guard.
    Device,
}

/// phase-463 W1 -- the declared `type` of a `parameters[]` row (schema v2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceParameterType {
    NotSet,
    Bool,
    Integer,
    Double,
    String,
    ByteArray,
    BoolArray,
    IntegerArray,
    DoubleArray,
    StringArray,
}

impl SourceTimer {
    /// The declared period in MICROSECONDS — `period_us` when the harness
    /// supplied it, else the truncated `period_ms` widened.
    ///
    /// Issue 0505 exists because `period_ms` truncates: a declared 33.333 ms
    /// timer reached the runtime as 33 ms (a permanent 1 % rate error) and a
    /// sub-millisecond period reached it as ZERO. Read the period through this
    /// method rather than the field, so the preference is stated once instead
    /// of at each call site — a site that forgets is not a compile error, it is
    /// a silent return of the bug #505 fixed.
    pub fn period_us(&self) -> u64 {
        self.period_us
            .unwrap_or(self.period_ms.saturating_mul(1_000))
    }
}

/// The same precedence for the JSON-map path, where the planner works with
/// `serde_json::Value` rather than [`SourceTimer`]. Kept beside its twin so the
/// two cannot drift.
pub fn timer_period_us_from_json(entity: &serde_json::Value) -> u64 {
    entity
        .get("period_us")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| {
            entity
                .get("period_ms")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
                .saturating_mul(1_000)
        })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceService {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub unresolved_name: SourceName,
    pub interface: InterfaceRef,
    /// phase-463 W1 (schema v2) -- every endpoint kind carries its QoS;
    /// `None` on a v1 sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<QosProfile>,
    pub callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callback_slot: Option<u32>,
    /// Schema v8 -- `runtime` when the RUNTIME created this endpoint for its
    /// own use (parameter services, `/rosout`, lifecycle services, an action's
    /// internal endpoints); absent when the application did. Declared here
    /// for the `deny_unknown_fields` reason `in_place` is (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<EndpointCreator>,
    /// Schema v16 (GitHub #7731) -- where the code created this endpoint.
    /// Absent when nobody recorded it, and in every older sidecar: `None`
    /// reads as "unknown", never as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
}

/// issue 0900 — an action or service CLIENT.
///
/// One struct for both: a client registers no callbacks, so unlike the server
/// pair (`SourceService` carries a `callback`, `SourceAction` carries three)
/// they differ in nothing but which array they arrive in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceClient {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub unresolved_name: SourceName,
    pub interface: InterfaceRef,
    /// phase-463 W1 (schema v2); `None` on a v1 sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<QosProfile>,
    /// Schema v15 (GitHub #7437) -- the reply callback a SERVICE client was
    /// declared with; absent for a client with none and for every action
    /// client. Such a client holds a request buffer in the executor arena.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_callback: Option<String>,
    /// Schema v8 -- `runtime` when the RUNTIME created this endpoint for its
    /// own use (parameter services, `/rosout`, lifecycle services, an action's
    /// internal endpoints); absent when the application did. Declared here
    /// for the `deny_unknown_fields` reason `in_place` is (issue 0518).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<EndpointCreator>,
    /// Schema v16 (GitHub #7731) -- where the code created this endpoint.
    /// Absent when nobody recorded it, and in every older sidecar: `None`
    /// reads as "unknown", never as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceAction {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub unresolved_name: SourceName,
    pub interface: InterfaceRef,
    /// phase-463 W1 (schema v2); `None` on a v1 sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qos: Option<QosProfile>,
    pub goal_callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_callback_slot: Option<u32>,
    pub cancel_callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_callback_slot: Option<u32>,
    pub accepted_callback: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_callback_slot: Option<u32>,
    /// Schema v16 (GitHub #7731) -- where the code created this endpoint.
    /// Absent when nobody recorded it, and in every older sidecar: `None`
    /// reads as "unknown", never as an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCallback {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub kind: CallbackKind,
    pub group: Option<String>,
    pub effects: Vec<CallbackEffect>,
    pub source: SourceLocation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallbackKind {
    Timer,
    Subscription,
    Service,
    ActionGoal,
    ActionCancel,
    ActionAccepted,
    /// phase-463 W1 (schema v2) -- a guard condition's callback. A v1
    /// recorder spelled it `timer`.
    GuardCondition,
    /// A device event source's continuation (phase 579 W3a): the kind of the
    /// `timers[]` row the executor's device registration reports.
    Device,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallbackEffect {
    pub kind: CallbackEffectKind,
    /// Source entity ID affected by the callback.
    pub entity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_slot: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallbackEffectKind {
    Publishes,
    ReadsParameter,
    WritesParameter,
    SendsServiceRequest,
    SendsServiceReply,
    SendsActionGoal,
    SendsActionFeedback,
    SendsActionResult,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceParameter {
    pub node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration_slot: Option<u32>,
    pub name: String,
    /// phase-463 W1 (schema v2) -- the type the code declared. `None` on a
    /// v1 sidecar, where only the default's JSON shape hinted at it.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub parameter_type: Option<SourceParameterType>,
    pub default: ParameterValue,
    pub read_only: bool,
    // Issue 2589.
    /// The code READ this launch parameter by name
    /// (`NodeContext::param`) rather than declaring it. A read has no type and
    /// no default; the census lets it claim a contract row, and nothing sizes a
    /// store from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read: bool,
    pub source: SourceLocation,
}

impl SourceParameter {
    /// The contract type this declaration claims a store slot as, or `None`
    /// for a READ ([`Self::read`]), which claims none.
    ///
    /// The declared `type` when the sidecar states one, else the default's
    /// shape (a v1 sidecar). A `not_set` declaration still takes a slot; it
    /// holds no value the probe could price, so it is counted as a scalar,
    /// which asks the board for no string or array capacity.
    // Issue 2768.
    pub fn declared_type(&self) -> Option<ros_launch_manifest_model::ParamType> {
        use ros_launch_manifest_model::ParamType as T;
        if self.read {
            return None;
        }
        Some(match self.parameter_type {
            Some(SourceParameterType::Bool) => T::Bool,
            Some(SourceParameterType::Integer) => T::Integer,
            Some(SourceParameterType::Double) => T::Double,
            Some(SourceParameterType::String) => T::String,
            Some(SourceParameterType::ByteArray) => T::ByteArray,
            Some(SourceParameterType::BoolArray) => T::BoolArray,
            Some(SourceParameterType::IntegerArray) => T::IntegerArray,
            Some(SourceParameterType::DoubleArray) => T::DoubleArray,
            Some(SourceParameterType::StringArray) => T::StringArray,
            Some(SourceParameterType::NotSet) => T::Bool,
            None => match &self.default {
                ParameterValue::Bool(_) => T::Bool,
                ParameterValue::Integer(_) => T::Integer,
                ParameterValue::Float(_) => T::Double,
                ParameterValue::String(_) => T::String,
                ParameterValue::BoolArray(_) => T::BoolArray,
                ParameterValue::IntegerArray(_) => T::IntegerArray,
                ParameterValue::FloatArray(_) => T::DoubleArray,
                ParameterValue::StringArray(_) => T::StringArray,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMetadataTrace {
    pub generator: String,
    pub package_manifest: String,
    pub source_artifacts: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// phase-463 W1 -- a schema v2 row parses with its new fields, and a v1
    /// row (none of them) still parses. Every struct here is
    /// `deny_unknown_fields`, so without the additions a v2 sidecar would fail
    /// every `nros sync` outright (issue 0518's shape).
    /// A device registration's rows, exactly as the metadata probe wrote them
    /// for a C component that calls `nros_executor_register_device`. The
    /// `timers[]` row's kind parsed already; the `callbacks[]` row's did not,
    /// and every struct here is `deny_unknown_fields`, so one registered
    /// device failed the image's configure ("unknown variant `device`").
    #[test]
    fn a_device_registration_parses_in_both_rows_the_probe_writes() {
        let timer: SourceTimer = serde_json::from_str(
            r#"{"id":"device0#1","declaration_slot":0,"kind":"device","period_ms":0,
                "period_us":0,"callback":"device0","callback_slot":0}"#,
        )
        .expect("a device's timers[] row");
        assert_eq!(timer.kind, Some(SourceTimerKind::Device));
        let callback: SourceCallback = serde_json::from_str(
            r#"{"id":"device0","declaration_slot":0,"kind":"device","group":null,"effects":[],
                "source":{"artifact":"","line":null,"column":null}}"#,
        )
        .expect("a device's callbacks[] row");
        assert_eq!(callback.kind, CallbackKind::Device);
    }

    #[test]
    fn schema_v2_fields_are_additive() {
        let v2: SourceTimer = serde_json::from_str(
            r#"{"id":"guard0#3","kind":"guard_condition","period_ms":0,"period_us":0,"callback":"guard0"}"#,
        )
        .expect("v2 timer row");
        assert_eq!(v2.kind, Some(SourceTimerKind::GuardCondition));
        let v1: SourceTimer =
            serde_json::from_str(r#"{"id":"timer0#5","period_ms":100,"callback":"timer0"}"#)
                .expect("v1 timer row");
        assert_eq!(v1.kind, None);

        let param: SourceParameter = serde_json::from_str(
            r#"{"node":"n","name":"rate","type":"double","default":30.0,"read_only":false,
                "source":{"artifact":"","line":null,"column":null}}"#,
        )
        .expect("v2 parameter row");
        assert_eq!(param.parameter_type, Some(SourceParameterType::Double));
        assert!(!param.read);

        // Issue 2589 -- a READ row, exactly as the recorder writes it.
        let read: SourceParameter = serde_json::from_str(
            r#"{"node":"n","declaration_slot":0,"name":"period_ms","type":"not_set",
                "default":[],"read_only":false,"read":true,
                "source":{"artifact":"","line":null,"column":null}}"#,
        )
        .expect("a parameter read row");
        assert!(read.read);

        let client: SourceClient = serde_json::from_str(
            r#"{"id":"c","unresolved_name":{"value":"/add","kind":"absolute"},
                "interface":{"package":"p","name":"srv/Add","kind":"service"},
                "qos":{"reliability":"reliable","durability":"volatile","history":"keep_last",
                       "depth":1,"deadline_ms":null,"lifespan_ms":null,"liveliness":"system_default",
                       "liveliness_lease_duration_ms":null,"extensions":{}}}"#,
        )
        .expect("v2 client row");
        assert_eq!(client.qos.map(|q| q.depth), Some(1));
        // GitHub #7731 -- a row from before schema v16 names no source, and
        // reads as "unknown", never as an error.
        assert_eq!(client.source, None);

        let publisher: SourcePublisher = serde_json::from_str(
            r#"{"id":"p","unresolved_topic":{"value":"chatter","kind":"relative"},
                "interface":{"package":"std_msgs","name":"msg/String","kind":"message"},
                "qos":{"reliability":"reliable","durability":"volatile","history":"keep_last",
                       "depth":1,"deadline_ms":null,"lifespan_ms":null,"liveliness":"system_default",
                       "liveliness_lease_duration_ms":null,"extensions":{}},
                "source":{"artifact":"src/talker.rs","line":12,"column":9}}"#,
        )
        .expect("v16 publisher row");
        let at = publisher
            .source
            .expect("a v16 endpoint row names its source");
        assert_eq!((at.artifact.as_str(), at.line), ("src/talker.rs", Some(12)));
    }

    /// Issue 2689 -- the GOLDEN probe sidecar, written by the REAL producer
    /// (`nros::node_metadata`'s `the_golden_probe_sidecar_is_what_the_recorder_writes`
    /// compares its serializer's output to this file), parses STRICTLY here
    /// and survives a round trip with no key lost or changed.
    ///
    /// The producer and this reader share no cargo workspace, so the file is
    /// the bridge. Issue 2650's schema v6 keys were missing here, so every
    /// sidecar failed this struct's `deny_unknown_fields`, and every sidecar
    /// read as stale on every configure. A key the producer gains (it must
    /// re-bless the golden) now fails this test until the mirror learns it.
    #[test]
    fn golden_probe_sidecar_round_trips_through_source_metadata() {
        let raw = include_str!("../../tests/fixtures/orchestration/probe_sidecar_golden.json");
        let parsed: SourceMetadata = serde_json::from_str(raw)
            .unwrap_or_else(|e| panic!("the golden probe sidecar must parse strictly: {e}"));

        // Pinned against the producer's own header, not restated.
        assert_eq!(
            parsed.version,
            crate::orchestration::metadata_refresh::RECORDER_SCHEMA_VERSION,
            "the golden is the current recorder schema"
        );
        // v6: present and distinct from absent.
        assert_eq!(parsed.parameter_description_max_len, Some(42));
        assert_eq!(parsed.parameter_constraints_max_len, Some(7));
        // v7: the declaration set is stated whole.
        assert_eq!(parsed.parameter_declarations_watched, Some(true));
        // v8: the runtime's endpoints say who created them; the
        // application's say nothing.
        let planner = &parsed.nodes[0];
        let creator = |id: &str| {
            planner
                .publishers
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.creator)
                .or_else(|| {
                    planner
                        .services
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.creator)
                })
                .unwrap_or_else(|| panic!("{id} in the golden"))
        };
        assert_eq!(creator("pub_rosout"), Some(EndpointCreator::Runtime));
        assert_eq!(
            creator("srv_get_parameters"),
            Some(EndpointCreator::Runtime)
        );
        assert_eq!(creator("pub_path"), None);
        assert_eq!(creator("srv_reset"), None);

        // Nothing the producer wrote is dropped or reshaped on the way back.
        // An EMPTY array is the one tolerated difference: the client lists
        // are `#[serde(default, skip_serializing_if = "Vec::is_empty")]`, so
        // `[]` and an absent key are the same fact on this side.
        fn without_empty_arrays(v: serde_json::Value) -> serde_json::Value {
            use serde_json::Value;
            match v {
                Value::Object(map) => Value::Object(
                    map.into_iter()
                        .filter(|(_, v)| !matches!(v, Value::Array(a) if a.is_empty()))
                        .map(|(k, v)| (k, without_empty_arrays(v)))
                        .collect(),
                ),
                Value::Array(a) => Value::Array(a.into_iter().map(without_empty_arrays).collect()),
                other => other,
            }
        }
        let original: serde_json::Value = serde_json::from_str(raw).unwrap();
        let again = serde_json::to_value(&parsed).unwrap();
        assert_eq!(
            without_empty_arrays(again),
            without_empty_arrays(original),
            "SourceMetadata must re-serialize the golden sidecar unchanged"
        );
        // And the typed value is a fixed point.
        let reparsed: SourceMetadata =
            serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
        assert_eq!(reparsed, parsed);
    }

    /// Issue 2650's rule, kept by the mirror: an ABSENT v6 key (nobody
    /// watched) is `None`, never `Some(0)`, and is not written back.
    #[test]
    fn an_absent_descriptor_text_key_stays_absent() {
        let raw = include_str!("../../tests/fixtures/orchestration/probe_sidecar_golden.json")
            .replace("\"parameter_description_max_len\":42,", "")
            .replace("\"parameter_constraints_max_len\":7,", "");
        let parsed: SourceMetadata = serde_json::from_str(&raw).expect("a pre-v6 sidecar parses");
        assert_eq!(parsed.parameter_description_max_len, None);
        assert_eq!(parsed.parameter_constraints_max_len, None);
        let out = serde_json::to_string(&parsed).unwrap();
        assert!(!out.contains("parameter_description_max_len"), "got {out}");
        assert!(!out.contains("parameter_constraints_max_len"), "got {out}");
    }
}
