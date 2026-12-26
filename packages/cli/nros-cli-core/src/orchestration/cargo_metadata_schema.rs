//! Phase 212.B — `[workspace.metadata.nros]` + `[package.metadata.nros]` +
//! `[package.metadata.ament]` + `<bringup>/system.toml` data contracts.
//!
//! These are the *user-authored* TOML surfaces introduced by Phase 212. They
//! live in standard cargo manifest tables (`[workspace.metadata.…]` /
//! `[package.metadata.…]`) so that cargo treats them as opaque user data and
//! pure-cargo workflows (no CLI build wrapper) keep working. The
//! `<bringup>/system.toml` is the per-system declarative file owned by the
//! `<system>_bringup` package.
//!
//! Vocabulary discipline (per the Phase 212 doc): every field name is a strict
//! subset of names that already appear in `nros-sdk-index.toml`,
//! `app_config.h`, or the existing planner schema. No second TOML dialect.
//!
//! Every struct here uses `#[serde(deny_unknown_fields)]` so typos surface as
//! parse errors at the user's terminal instead of being silently dropped.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

// Phase 228.E — the per-sched-task schema types live in the shared
// `nros-orchestration-ir` crate (single source of truth, also consumed by the
// `nros::main!()` proc-macro). Re-exported here so the rest of the CLI keeps
// referencing them through `cargo_metadata_schema::` unchanged.
pub use nros_orchestration_ir::{
    CallbackGroupDecl, CallbackGroupOverride, NodeOverride, SchedTaskDef, SchedTaskRtosSpec,
};

/// RFC-0078 — re-exported so a `system.toml` reader sees one vocabulary.
// GitHub #6791 -- `[timing]` and its selection live beside the profile, so the
// `nros::main!` road reads an image's tick by the same rule.
pub use nros_orchestration_ir::timing_profile::{
    SystemTiming, TimingError, TimingProfile, TimingSelectionError, TimingSource,
};
pub use nros_orchestration_ir::wcet::{BoundaryWcet, WcetError, WcetProfile, is_host_wcet_profile};

use super::schema::RemapRule;

// ---------------------------------------------------------------------------
// Workspace-root metadata: `[workspace.metadata.nros]`
// ---------------------------------------------------------------------------

/// `[workspace.metadata.nros]` in a workspace-root `Cargo.toml`.
///
/// Thin pointer (see `docs/design/0024-multi-node-workspace-layout.md` §5). The
/// authoritative system spec lives in `<bringup>/system.toml`; this table
/// only disambiguates which bringup the workspace defaults to plus a small
/// set of rarely-used workspace-wide overrides.
///
/// Per the Phase 212.L.7 redesign, `default_system` may name EITHER a
/// bringup package (`<system>_bringup`) OR a Node/Entry pkg that eats its
/// own Entry role (single-pkg `cargo run` dev loop). The launcher walks
/// the workspace and resolves the pointer against either category.
///
/// All fields are optional; an absent `[workspace.metadata.nros]` table
/// parses as `WorkspaceMetadataNros::default()`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceMetadataNros {
    /// Bringup package name (`<system>_bringup`) OR Entry pkg name
    /// (Phase 212.L.7 self-entry shape). `nros plan` /
    /// `nros codegen-system` with no `--bringup` hint resolves the
    /// system via this pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_system: Option<String>,
    /// Optional workspace-wide RMW override — rare, intended for
    /// `nros plan --override` workflows. Values are `"zenoh"` /
    /// `"xrce"` / `"cyclonedds"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rmw_override: Option<String>,
    /// Optional workspace-wide `ROS_DOMAIN_ID` override. When present,
    /// `nros plan` / `nros codegen-system` propagate it into the
    /// generated `system_config.h` instead of the per-deploy /
    /// `[system].domain_id` value. Rare — used for one-off bring-ups
    /// against a shared ROS 2 graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_id_override: Option<u32>,
}

// ---------------------------------------------------------------------------
// Per-package metadata: `[package.metadata.nros]`
// ---------------------------------------------------------------------------

/// `[package.metadata.nros]` in a component / application package's
/// `Cargo.toml`.
///
/// Three top-level shapes (mutually exclusive):
///
/// * Single-node crate — `[package.metadata.nros.node]` describes the
///   one node the crate exposes. (The Phase 212.N.12 rename made
///   `node` the canonical key; `[package.metadata.nros.component]`
///   remains accepted as a deprecated alias — declaring both is a
///   hard error. See `nros_config::parse_package_metadata_nros`.)
/// * Multi-component crate — `[package.metadata.nros.components.<Name>]`
///   table-of-tables enumerates each.
/// * Application crate — `[package.metadata.nros.application]` describes a
///   native-only application pkg (per Phase 212.L.2).
///
/// The per-target `[package.metadata.nros.deploy.<target>]` table is retired
/// (phase-531 W7 step 1, RFC-0121 D3): a node package names no deployment, the
/// bringup's `[image.<id>]` does. The field survives only to refuse the key by
/// name.
///
/// At most one of `component` / `components` / `application` may be present;
/// the loader validates this after deserialization (a serde untagged enum
/// would lose the precise `deny_unknown_fields` error, so we keep the fields
/// flat and reject conflicts in [`PackageMetadataNros::validate`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageMetadataNros {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<ComponentMetadata>,
    /// Phase 212.N.12 (in-flight) — `node` is the forward-looking spelling of
    /// the `component` shape. The reader accepts BOTH spellings during the
    /// in-flight rename (Phase 212.B.2 task spec). Mutually exclusive with
    /// `component` / `components` / `nodes` / `application` (validated below).
    /// The shape is identical to [`ComponentMetadata`] so codegen can treat
    /// the two interchangeably until N.12 retires the `component` spelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<ComponentMetadata>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, ComponentMetadata>,
    /// Phase 212.N.12 in-flight — `nodes` is the forward-looking spelling
    /// of the `components` (multi-shape) table. Same shape, accepted as an
    /// alias during the rename. Mutually exclusive with `components`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<String, ComponentMetadata>,
    /// Phase 212.L.2 — `[package.metadata.nros.application]`. Application
    /// pkgs are native-only orchestration roots; they MUST NOT name an RTOS
    /// in their `deploy = […]` allow-list. (The `nros check` lint enforces
    /// the no-RTOS rule; the schema only accepts the field.)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<ApplicationMetadata>,
    /// Phase 212.N.7 — `[package.metadata.nros.entry]`. Optional build facts
    /// an entry's `nros::main!` reads (`node_pkgs`, `max_callbacks`,
    /// `max_sched_contexts`). NOT what makes a package an entry: since issue
    /// 1289 that is the image that claims it (`leaf_system::claiming_image`),
    /// and no in-tree manifest carries the table. Strict schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<EntryMetadata>,
    /// `[package.metadata.nros.deploy.<target>]` — RETIRED (phase-531 W7
    /// step 1, RFC-0121 D3). It once made a node package its own one-node
    /// bringup (Phase 212.L.7). Present only so the schema refuses it BY NAME,
    /// pointing at the bringup's `[image.<id>]`, instead of serde's generic
    /// "unknown field". Never holds a value.
    #[serde(
        default,
        rename = "deploy",
        deserialize_with = "refuse_manifest_deploy",
        skip_serializing
    )]
    pub retired_deploy: RetiredTable,
    /// Phase 212.B.2 stub (`[package.metadata.nros.domain]`) — opaque
    /// pass-through during the schema in-flight window. The full typed shape
    /// lands with system.toml's F.4 work. Captured as `toml::Value` so
    /// `deny_unknown_fields` still surfaces typos elsewhere while letting
    /// users author the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<toml::Value>,
    /// Phase 212.B.2 stub (`[package.metadata.nros.bridge]`) — opaque
    /// pass-through, same rationale as `domain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge: Option<toml::Value>,
    /// Phase 212.B.2 stub (`[package.metadata.nros.embedded]`) — opaque
    /// pass-through. Will eventually hold board-specific embedded knobs
    /// (`linker_script` / `stack_size` / …); kept opaque so the reader
    /// doesn't break the moment a board author authors the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded: Option<toml::Value>,
    /// Issue 0391 / phase-333 — generated message crates carry a constant
    /// cargo `version = "0.0.0"`; the UPSTREAM interface version
    /// (`4.9.2`, …) moved here. Emitted by the msg codegen into every
    /// generated crate's manifest; this reader must accept it or any
    /// workspace containing a generated tree fails metadata parsing
    /// (codegen-system died on `unknown field ament_version` — the emitter
    /// landed without extending this schema).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ament_version: Option<String>,
}

impl PackageMetadataNros {
    /// Reject manifests that combine more than one of `component` /
    /// `node` / `components` / `nodes` / `application` — the shapes are
    /// mutually exclusive per the Phase 212.L design doc plus the Phase
    /// 212.N.12 rename (the `node` / `nodes` spellings are aliases of
    /// `component` / `components`, not new categories).
    pub fn validate(&self) -> Result<(), String> {
        let has_component = self.component.is_some();
        let has_node = self.node.is_some();
        let has_components = !self.components.is_empty();
        let has_nodes = !self.nodes.is_empty();
        let has_application = self.application.is_some();
        let count = [
            has_component,
            has_node,
            has_components,
            has_nodes,
            has_application,
        ]
        .into_iter()
        .filter(|b| *b)
        .count();
        if count > 1 {
            // History: Phase 212.L.2 / L.7, the N.12 rename.
            return Err("`[package.metadata.nros]` carries more than one of \
                 `component` / `node` / `components` / `nodes` / `application` — pick exactly \
                 one shape (`node` / `nodes` are the current spellings of `component` / \
                 `components`)"
                .to_string());
        }
        Ok(())
    }

    /// Phase 212.N.12 in-flight rename — `component` and `node` are aliases.
    /// Returns the present shape, preferring `node` (the forward spelling)
    /// over `component`. Callers reading the per-pkg shape go through this
    /// accessor so the N.12 sweep can later flip the storage field without
    /// touching every read site.
    pub fn node_or_component(&self) -> Option<&ComponentMetadata> {
        self.node.as_ref().or(self.component.as_ref())
    }

    /// Phase 212.N.12 in-flight rename — multi-shape accessor. Returns
    /// `nodes` when present, else `components`. Empty if neither populated.
    pub fn nodes_or_components(&self) -> &BTreeMap<String, ComponentMetadata> {
        if !self.nodes.is_empty() {
            &self.nodes
        } else {
            &self.components
        }
    }
}

/// `[package.metadata.nros.entry]` — Phase 212.N.7.
///
/// Once the marker that made a package an Entry pkg; issue 1289 retired that
/// role — an entry is the package an image CLAIMS (`leaf_system::
/// claiming_image`), and an empty table states nothing. What survives is a
/// home for build facts that are not deployment and that `nros::main!` reads
/// from the entry's own manifest: `node_pkgs` (an RTIC entry that
/// registers a node package OTHER than itself — absent, it registers itself),
/// `max_callbacks`, `max_sched_contexts`. No in-tree manifest needs any of
/// them, so none carries the table (`check-leaf-deployment-spelling`); the
/// schema keeps accepting it for out-of-tree entries. Strict
/// (`deny_unknown_fields`) so a typo surfaces immediately.
///
/// `deploy` retired with RFC-0098 D5 (phase-445 W5): accepted by the schema
/// only so the reader can REFUSE it by name (`retired_deployment_keys`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryMetadata {
    /// Board / deploy-target key (e.g. `"freertos"`, `"zephyr"`) — the
    /// retiring spelling; empty when the leaf's `system.toml` names the board.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub deploy: String,
    /// phase-271 (issue 0110) — per-entry executor callback-table size. The
    /// `nros::main!` macro reads this to open the executor sized to the entry's
    /// OWN declared topology (`Executor::open_sized`) instead of the
    /// workspace-global `NROS_EXECUTOR_MAX_CBS`. Absent → build default. The CLI
    /// only needs to ACCEPT the key here (so `deny_unknown_fields` doesn't reject
    /// the entry); the macro is what consumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_callbacks: Option<usize>,
    /// Companion to [`max_callbacks`](Self::max_callbacks) — scheduling-context
    /// slots. Absent / `0` → build default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_sched_contexts: Option<usize>,
    /// Node packages this entry links and boots. Consumed by the `nros::main!`
    /// bake; accepted here so discovery does not reject the entry (issue 0100's
    /// self-contained standalone examples all declare it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_pkgs: Vec<String>,
}

/// `[package.metadata.nros.node]` (single shape, canonical post Phase
/// 212.N.12) — or `[package.metadata.nros.component]` (deprecated alias)
/// — or `[package.metadata.nros.components.<Name>]` (multi shape).
///
/// Pure deployment intent — no build-system knobs (Cargo + CMake own those).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentMetadata {
    /// Phase 212.L.4 — fully-qualified class name (`<pkg-dir>::<UserClass>`).
    /// Lint-enforced by `nros check` to match the host pkg name; codegen
    /// uses it to land at the right Rust type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Short component instance name (used as the planner / codegen
    /// instance identifier when the pkg is its own self-bringup, per
    /// Phase 212.L.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Default namespace the component is mounted at. Absent → `/`.
    ///
    /// Issue 1289 — still ACCEPTED (an out-of-tree manifest may carry it, and
    /// `deny_unknown_fields` would otherwise refuse the whole table), but
    /// nothing in-tree writes it: a namespace is the launch file's to give, as
    /// it is for a C/C++ node, whose `nros_components_register_node` has no such
    /// argument. No reader consumes the value either — it reaches only the
    /// synthetic metadata JSON's `default_namespace` key, which no planner or
    /// codegen path reads — so absent and `"/"` produce the same plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_namespace: Option<String>,
    /// Phase 216.A.5 — `"inline" | "deferred" | "from_isr"`.
    ///
    /// Accepted here but VALIDATED in `cmd::check_workspace`, which owns the
    /// (framework × strategy) matrix and its own parse of this same table.
    /// Two parsers, one TOML table: this field existing only in the other one
    /// meant `Workspace::discover` returned a hard "unknown field `dispatch`"
    /// error for every standalone example that declares it — 15 of them,
    /// across stm32f4 / esp32 / nuttx — so `nros metadata` and every other
    /// `Workspace::discover` caller simply could not read those packages.
    /// phase-307 W5's coverage gate is what surfaced it. Keep the two parsers
    /// in sync; the gate re-checks the whole tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<String>,
    /// Raw ROS parameter declarations. Values stay as `toml::Value` here so
    /// the planner can do its own type-aware lowering (mirrors the existing
    /// `params::ParameterTable` resolution path).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, toml::Value>,
    /// `from` → `to` topic / service remaps, mirroring rclpy / rclcpp.
    /// Aliased to [`RemapRule`] (already `{from, to}`-shaped in
    /// `super::schema`) to avoid creating a duplicate type.
    ///
    /// TODO(issue 0255): component-default remaps are parsed but not yet
    /// routed into entry codegen — phase-306 W3 wired the launch/model remap
    /// inputs (`NodeSpec.remaps` / `NodeInstance.remaps`) into
    /// `PlanNode.remaps`; threading THIS metadata source through the planner
    /// into the same field (launch rules win over component defaults) is the
    /// remaining input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remaps: Vec<RemapRule>,
    /// `callback_groups = [{ id, tier }]` — RETIRED. Phase 228.A put the
    /// group → sched task binding here; phase-273 W2 (RFC-0047) moved it to
    /// `system.toml`'s `[[component]] group_tasks`, and the manifest form was
    /// honoured with a `[WARN]` for one release by a fallback rung in
    /// `sched_task_resolver::collect_callback_groups`. That rung is gone, so the key
    /// is accepted by the schema only so the reader can REFUSE it by name
    /// (`refuse_retired_callback_groups`) — on every typed reader of this
    /// table, since each reaches it through this struct — rather than serde's
    /// generic "unknown field". Never holds a value.
    #[serde(
        default,
        rename = "callback_groups",
        deserialize_with = "refuse_retired_callback_groups",
        skip_serializing
    )]
    pub retired_callback_groups: RetiredTable,
    /// phase-267 W1c/C3a — topics this node PUBLISHES, declared by the node
    /// author (`[[package.metadata.nros.node.publishes]] topic=… type=…`). Read
    /// as SYNTHETIC metadata (pre-build, no sidecar) so the planner can resolve a
    /// `[[bridge]]`'s topic NAMES to their ROS types without building. Empty ⇒ the
    /// node declares no publishers in metadata (entity resolution falls back to
    /// the post-build sidecar, as before).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub publishes: Vec<TopicDecl>,
    /// phase-267 W1c/C3a — topics this node SUBSCRIBES to. Same shape + role as
    /// [`publishes`](Self::publishes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subscribes: Vec<TopicDecl>,
    // phase-454 W9 — `entities` is RETIRED from this struct, and it is the one
    // carrier of this campaign that retired because it had ALREADY stopped
    // resolving rather than because something replaced it.
    //
    // Issue 1061 put it here so a leaf that cannot be host-probed could state
    // its slot demand in the `nano_ros_node_register(... ENTITIES ...)`
    // grammar. Both halves of that sentence have since moved: the cmake
    // producer of the grammar became a `FATAL_ERROR` (phase-412,
    // `cmake/NanoRosNodeRegister.cmake`), and the DECLARATION moved to
    // `system.toml`'s `[[component]] entities` (RFC-0098 D8, phase-445 W3),
    // whose one reader is `nros_orchestration_ir::leaf_system::read`.
    //
    // It was PARSED AND DROPPED. `leaf_system::read` has had no manifest
    // fallback since phase-445 W5, so between that wave and this one nothing
    // in the tree read this field — measured at W9: zero readers, and zero
    // leaves declaring it. `examples/esp32-c3-baremetal/rust/{talker,listener}`,
    // the two the retirement plan named, state theirs in `system.toml` and say
    // so in their manifests.
    //
    // A parsed-and-dropped declaration surface is worse than an absent one: it
    // accepts what a user writes and sizes nothing from it. Registered in
    // `scripts/check/check-knob-single-reader.py` so it cannot come back as a
    // second surface nobody joins to the first.
}

/// phase-267 W1c/C3a — one declared topic endpoint in node Cargo metadata:
/// `{ topic = "/chatter", type = "std_msgs/Int32" }`. The `type` is the ROS type
/// name (`<pkg>/<Msg>` or `<pkg>/msg/<Msg>`); the planner resolves a bridge's
/// topic name to it pre-build.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopicDecl {
    pub topic: String,
    #[serde(rename = "type")]
    pub type_name: String,
}

/// `[package.metadata.nros.application]` — Phase 212.L.2.
///
/// Application pkgs are native-only orchestration roots: they wire several
/// component pkgs together but MUST NOT name an RTOS target in their
/// `deploy = […]` allow-list. The allow-list semantics are enforced by
/// `nros check`; the schema only accepts the field.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationMetadata {
    /// Allow-list of deploy targets, by name. Must not include an RTOS target
    /// name (lint-enforced by `nros check`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deploy: Vec<String>,
    /// Optional short app name; falls back to the Cargo `[package].name`
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Convenience alias: spec calls these `RemapEntry`. The existing
/// `RemapRule` already has the right shape, so we expose both names.
pub type RemapEntry = RemapRule;

// ---------------------------------------------------------------------------
// Per-package metadata: `[package.metadata.ament]`
// ---------------------------------------------------------------------------

/// `[package.metadata.ament]` — the source of truth for `nros emit
/// package-xml` (Phase 212.G). Mirrors ament/colcon's `package.xml`
/// vocabulary 1-to-1.
///
/// Vocabulary (Phase 212.B.4):
///
/// * `description` / `license` — passthrough to `<description>` /
///   `<license>` in the emitted `package.xml`. When absent the emitter
///   falls back to a synthesised description + `"Apache-2.0"`.
/// * `maintainer = { name, email }` — populates the single
///   `<maintainer email="…">…</maintainer>` row. Multiple maintainers
///   are not modelled yet — ROS allows several `<maintainer>` rows,
///   but every in-tree fixture authors at most one.
/// * `build_depend` / `exec_depend` / `test_depend` /
///   `buildtool_depend` — each row emits a corresponding `<*_depend>`
///   entry. Sorted + deduped at emit time so list ordering doesn't
///   drift between edits.
/// * `build_type` — `<export><build_type>…</build_type></export>`.
///   Defaults differ between component pkgs (`ament_cargo`) and
///   bringup pkgs (`ament_cmake`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageMetadataAment {
    /// `<description>` body. Absent → emitter synthesises a generic
    /// "`nano-ros component package <name>`" line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `<license>` body (SPDX identifier). Absent → `"Apache-2.0"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// `<maintainer email="…">name</maintainer>` row. Absent →
    /// emitter falls back to a placeholder `Developer <dev@example.com>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintainer: Option<AmentMaintainer>,
    /// `<build_depend>` rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub build_depend: Vec<String>,
    /// `<buildtool_depend>` rows (e.g. `"ament_cargo"`, `"ament_cmake"`).
    /// Phase 212.B.4: explicit dependency category so users opting in
    /// to colcon interop can author `buildtool_depend = ["ament_cmake"]`
    /// without polluting `<build_depend>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buildtool_depend: Vec<String>,
    /// `<exec_depend>` rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exec_depend: Vec<String>,
    /// `<test_depend>` rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test_depend: Vec<String>,
    /// `<export><build_type>…</build_type></export>` body. Component
    /// pkgs default to `"ament_cargo"`; bringup pkgs default to
    /// `"ament_cmake"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_type: Option<String>,
}

/// `maintainer = { name = "…", email = "…" }` — Phase 212.B.4.
///
/// Modelled as a strict struct so a stray `affiliation = "…"` or
/// `github = "…"` typo surfaces as `unknown field` at parse time.
/// Both `name` and `email` are mandatory when the table is present;
/// `package.xml` requires the email attribute and a non-empty body,
/// so we mirror that policy verbatim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AmentMaintainer {
    pub name: String,
    pub email: String,
}

// ---------------------------------------------------------------------------
// Per-bringup file: `<bringup>/system.toml`
// ---------------------------------------------------------------------------

/// `<bringup>/system.toml` — the authoritative system spec.
///
/// Sections (see `docs/design/0121-workspace-first-project-layout.md` D2 and
/// `0024-multi-node-workspace-layout.md` §4):
///
/// * `[system]` — name, RMW, domain, optional locator.
/// * `[[component]]` — one entry per node/component.
/// * `[image.<id>]` — what gets BUILT; `[host.<name>]` — where nodes run.
///   (`[deploy.<target>]` held both and is refused since phase-486 W8.)
/// * `[[domain]]` — optional per-system domain routing.
/// * `[[bridge]]` — optional cross-RMW bridges.
/// * `[[model]]` — phase-330 W4.0: a model this bringup produces from a launch
///   file plus argument bindings (see
///   [`nros_orchestration_ir::system_launch::ModelDecl`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemToml {
    pub system: SystemHeader,
    /// `[lints]` (RFC-0151 D4): lint name to level, the shape of Cargo's
    /// `[lints]`, for every image this file declares. The real-time driver
    /// checks the names and levels (`nros_rt_driver::lint_table`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lints: BTreeMap<String, String>,
    #[serde(default, rename = "component", skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<SystemComponentEntry>,
    /// `[deploy.<target>]` — RETIRED (phase-486 W8). Present only so the
    /// strict schema refuses it BY NAME, pointing at `[image.*]` (the build
    /// half) and `[host.*]` (the placement half), instead of serde's generic
    /// "unknown field". Never holds a value.
    #[serde(
        default,
        rename = "deploy",
        deserialize_with = "refuse_retired_deploy",
        skip_serializing
    )]
    pub retired_deploy: RetiredTable,
    /// `[host.<name>]` — the machines, and the only thing that partitions
    /// nodes (issue 0951).
    ///
    /// The placement half of the retired `[deploy.*]`, on its own terms. A
    /// host says WHERE a node runs; `[image.*]` says WHAT gets built.
    ///
    /// Re-exported from rlm, so there is one definition of the schema rather
    /// than a mirror that drifts.
    #[serde(default)]
    pub host: BTreeMap<String, HostTarget>,
    /// `[image.<id>]` — the buildable images (RFC-0065 D6, phase-383 W1).
    ///
    /// A nano-ros-owned table, independent of `[host.*]` (an embedded image is
    /// no placement; a machine running stock ROS 2 nodes is no image). See
    /// [`super::image`] for the full argument.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub image: BTreeMap<String, ImageBlock>,
    /// `[image_defaults]` — keys shared by every `[image.<id>]` (RFC-0065 D5.1).
    ///
    /// **Why a separate table rather than a bare `[image]` header.** TOML would
    /// happily accept `[image]` carrying both scalars and `[image.<id>]`
    /// sub-tables, but serde cannot model that alongside `deny_unknown_fields`
    /// — `flatten` and `deny_unknown_fields` do not compose — and dropping the
    /// deny is not on the table: a silently ignored `board` key is a build for
    /// the wrong target that reports success. PlatformIO avoids the same
    /// collision with `[env]` / `[env:NAME]`, where `:` keeps the namespaces
    /// apart; `_defaults` is the same trick in TOML's grammar.
    ///
    /// `rmw` and `ros_edition` may be stated here too, and rank between the
    /// image's own value and [`SystemHeader`]'s (RFC-0031's ladder;
    /// [`Self::image_ros_edition`] for the edition, issue 1305).
    ///
    /// `[image_defaults.test]` is refused here: a test is
    /// about one image's output.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "image_defaults_without_test"
    )]
    pub image_defaults: Option<ImageBlock>,
    /// `[image_alternatives]` -- `<group> = ["<image>", ...]` (RFC-0136 D1):
    /// images that are ONE host built different ways and never run together.
    /// Two images of one group may share a static address and a MAC on a
    /// network ([`crate::orchestration::image_net::check_collisions`]);
    /// nothing else may. Exclusivity is declared here, never inferred.
    ///
    /// A top-level table and not a per-image key, so it cannot be folded over
    /// `[image_defaults]` and one line states the whole set. Checked by
    /// [`Self::validate_image_alternatives`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub image_alternatives: BTreeMap<String, Vec<String>>,
    /// `[network.<name>]` — RETIRED (RFC-0109 D6, phase-514 W4): a network is
    /// a layer-1 fact and lives in the board network file an image's
    /// `os_config` names. Present only so the schema refuses it BY NAME.
    #[serde(
        default,
        rename = "network",
        deserialize_with = "refuse_retired_network",
        skip_serializing
    )]
    pub retired_network: RetiredTable,
    /// `[[transport]]` — RETIRED (RFC-0109 D6): a session is a `[[domain]]`.
    #[serde(
        default,
        rename = "transport",
        deserialize_with = "refuse_retired_transport",
        skip_serializing
    )]
    pub retired_transport: RetiredTable,
    /// `[board_config.<board>]` — the SITE half of a board (RFC-0072 §5,
    /// issue 0951).
    ///
    /// Keyed by BOARD, not by image or deploy name, because that is what the
    /// fact is about. It was authored as `[deploy.<name>.nros]` until the 30
    /// blocks in this tree were measured: they held exactly THREE distinct
    /// value-sets over five boards, and the 25 duplicates existed only because
    /// the deploy key was sometimes the friendly name (`freertos`) and
    /// sometimes the board spelling (`mps2-an385-freertos`) — two keys for one
    /// board, which is two places for one fact to drift.
    ///
    /// Keying by board also makes "two blocks disagree about one board"
    /// unrepresentable rather than merely detected: `board_facts` used to
    /// compare candidates and refuse a conflict, and that check now has
    /// nothing to catch.
    ///
    /// The key is matched through the same `BoardCatalog::resolve_deploy`
    /// rule every other board spelling uses (issue 0606), so an alias resolves
    /// here exactly as it does everywhere else.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub board_config: BTreeMap<String, toml::Value>,
    /// `[sources]` — `<source-row> = "<path>"`, PROJECT-relative (RFC-0103 D3
    /// rung 3, phase-484 W3). Where THIS project keeps a `[source.*]` tree
    /// instead of the store or the checkout: a vendor fork it maintains, an SDK
    /// it cannot redistribute. Read by the one ladder
    /// (`nros_build_paths::locate`), never by a consumer: below an explicit
    /// argument and the row's env override, above a local edit and the store.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
    /// `[tools]` — `<tool> = "<prefix>"`, PROJECT-relative: the `[tool.*]`
    /// twin of [`Self::sources`] (RFC-0103 D3 rung 3). `nros sdk-path <tool>`
    /// answers it before the store's pinned prefix, so every bridge that asks
    /// (cmake, `just`, shell) gets the project's toolchain.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, String>,
    /// `[overrides]` — `<provider name> = "<package path>"`, WORKSPACE-relative
    /// (RFC-0119 D4). Read ONLY from the root `system.toml` of a single-package
    /// leaf that has no `nros.toml`; a workspace declares overrides in
    /// `nros.toml [workspace.overrides]`, and a `src/*/system.toml` carrying
    /// this table is refused, so a vendored package cannot grant itself an
    /// override. Parsed here so the table is not an unknown key; read by
    /// [`crate::provider_overrides`], applied by
    /// `cargo_nano_ros::provider_overrides`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, String>,
    #[serde(default, rename = "domain", skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<SystemDomainEntry>,
    #[serde(default, rename = "bridge", skip_serializing_if = "Vec::is_empty")]
    pub bridges: Vec<SystemBridgeEntry>,
    /// phase-330 W4.0 (RFC-0063) — `[[model]]`: a SystemModel this bringup
    /// produces from a launch file plus ARGUMENT BINDINGS.
    ///
    /// Plain models need no entry: `nros sync` derives one per launch file that
    /// is neither the default nor `<include>`d by another. Bindings are the
    /// case that cannot be derived — `multihost.launch.xml host:=robot1` is a
    /// different system from `host:=robot2`, and nothing in the launch tree
    /// says which bindings matter. That fact used to live only in the committed
    /// model's own `meta.args`, i.e. inside the artifact the model is supposed
    /// to be regenerated from; declaring it here moves it into the inputs.
    ///
    /// The row type is `nros_orchestration_ir::system_launch::ModelDecl`, the
    /// one the readers use (issue 1895): it is stated once, below this crate,
    /// so this schema and `model_location` cannot read a row two ways.
    #[serde(default, rename = "model", skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<nros_orchestration_ir::system_launch::ModelDecl>,
    /// Phase 228.A (RFC-0015 §4.2) — `[tasks.<name>]` scheduling tasks.
    /// The system owner maps the symbolic task names a node's callback groups
    /// reference to per-RTOS task knobs. Empty → the single-task degenerate case.
    ///
    /// Phase 536 W3 (rlm v0.3.11): the key is `[tasks.*]`. The pre-rename
    /// `[tiers.*]` is refused, as rlm refuses it, naming the new key and
    /// `nros configure --migrate` ([`Self::retired_tiers`]).
    #[serde(default, rename = "tasks", skip_serializing_if = "BTreeMap::is_empty")]
    pub sched_tasks: BTreeMap<String, SchedTaskDef>,
    /// `[tiers.*]`, refused since rlm v0.3.11: present only to name its
    /// replacement instead of `deny_unknown_fields`' generic "unknown field".
    #[serde(
        default,
        rename = "tiers",
        deserialize_with = "refuse_retired_tiers",
        skip_serializing
    )]
    pub retired_tiers: RetiredTable,
    /// Phase 228.A — `[[node_overrides]]` deployment-time sched task reassignment of a
    /// node's callback groups (RFC-0015 §4.2), without touching the node package.
    #[serde(
        default,
        rename = "node_overrides",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub node_overrides: Vec<NodeOverride>,
    /// RFC-0078 — `[wcet]`: declared execution-time bounds, keyed per named
    /// measurement profile, plus which profile each deploy target selects.
    ///
    /// Selection lives HERE, keyed by image id, rather than on the image
    /// block: keying the selection map by target name keeps "a board selects a
    /// profile" one table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wcet: Option<SystemWcet>,
    /// `[timing]`: each board's timing facts (its kernel tick), keyed per
    /// named profile like `[wcet]`, plus which profile each image selects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SystemTiming>,
    /// Phase 254 — declared capability axes (RFC-0031 §Generalization), the
    /// single typed home read by BOTH codegen paths (the Rust planner + the
    /// C/C++ bake). Supersedes the transitional per-package `nros.toml`
    /// capability overlays. `[safety]` — E2E message-integrity (CRC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety: Option<SystemSafety>,
    /// `[param_services]` — RETIRED (phase-486 W8). It was sugar for
    /// `[system] features = ["param_services"]`; present only so the strict
    /// schema refuses it by name. Never holds a value.
    #[serde(
        default,
        rename = "param_services",
        deserialize_with = "refuse_retired_param_services",
        skip_serializing
    )]
    pub retired_param_services: RetiredTable,
    /// Phase 256 Wave 1 — `[lifecycle]`: the managed-node boot autostart state,
    /// the typed home superseding the per-package `nros.toml` `[lifecycle]`
    /// overlay. Read by the planner (`PlanLifecycle`). Absent ⇒ no lifecycle
    /// block (node stays a plain node).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<SystemLifecycle>,
    /// phase-463 W3 -- `[census]`: how this system answers the census check.
    ///
    /// It is HERE and not in the contract because the contract is a statement
    /// about the code, and a waiver is a statement about a statement. rlm owns
    /// the contract's schema and its parser rejects a key it does not know, so
    /// `[census.waive]` in a `*.contract.yaml` is a parse error rather than a
    /// silently ignored block -- which is the property that makes this the one
    /// home rather than the preferred one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub census: Option<SystemCensus>,
    // `[param_persistence]` has no typed field, so `deny_unknown_fields` REJECTS
    // such a block. Not "until the backends land" — issue 0080 ruled on-device
    // parameter persistence a NON-GOAL (2026-07-10; launch-baked defaults are
    // the model), and phase-359 W10 deleted the dormant seam it was waiting on.
    // The rejection is now permanent rather than provisional.
}

/// `[census]` -- phase-463 W3, how this system answers the census check.
///
/// Two halves: the per-row waivers W3 introduced, and the two POLICY keys
/// phase-463 W4 added beside them for the configure-time gate.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCensus {
    /// `[census.waive."<node>:<kind>:<name>"]` -- one entry per waived ROW.
    ///
    /// The key is the row key the check prints with every waivable refusal, so
    /// an entry is copied rather than reconstructed. A waiver that names no
    /// row waives nothing: there is no wildcard and no per-node form, because
    /// the whole value of a waiver is that a person looked at one row.
    ///
    /// Only the OVER direction is waivable (`phantom`, `param-phantom`): the
    /// contract claims something the code does not have. The UNDER direction
    /// ships an image that dies at boot and has no waiver at all, so a key
    /// naming one of those rows is inert and the check says so rather than
    /// appearing to honour it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub waive: BTreeMap<String, CensusWaiver>,

    /// phase-463 W4 -- `[census] on_missing`: what a configure that requires a
    /// fresh census does when there is NO census for this entry.
    ///
    /// The phase landed with `warn` so that no consumer broke on the day it
    /// merged. Issue 1419 flipped the default to `refuse` once the in-tree
    /// unattended builds take the census first; `warn` is now an opt-out.
    #[serde(default, skip_serializing_if = "CensusPolicy::is_default")]
    pub on_missing: CensusPolicy,

    /// phase-463 W4 -- `[census] on_stale`: the same decision for a census
    /// that EXISTS and no longer describes the code.
    ///
    /// Separate from [`Self::on_missing`] because they are different
    /// statements. "No census yet" is a workspace that has not run the
    /// producer; "stale" is a census that would be BELIEVED, and a system may
    /// reasonably refuse the second while tolerating the first.
    #[serde(default, skip_serializing_if = "CensusPolicy::is_default")]
    pub on_stale: CensusPolicy,
}

/// What a configure does about a census it cannot believe (phase-463 W4).
///
/// Two values and no third. There is no `ignore`: a census that is absent or
/// stale is a fact about this build, and the cheapest honest answer is to say
/// so. `warn` says it and proceeds; `refuse` says it and stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CensusPolicy {
    /// Print the reason and let the configure proceed. The landing default
    /// until issue 1419 flipped it; now an explicit opt-out.
    Warn,
    /// Fail the configure, naming the command that produces a fresh census.
    ///
    /// The default since issue 1419 (2026-10-03). It was `warn` while nothing
    /// that builds cross images unattended took a census first, so `refuse`
    /// would have failed `build-test-fixtures` for a reason the build could
    /// not fix. `scripts/build/census-prepass.sh` takes every census a lane's
    /// cross configures check before they configure, and `nros ws
    /// entity-census take --image <q>` is the one command a person runs.
    #[default]
    Refuse,
}

impl CensusPolicy {
    /// `true` for the default, so a `system.toml` that never mentions the key
    /// round-trips without gaining one.
    pub fn is_default(&self) -> bool {
        *self == CensusPolicy::Refuse
    }

    /// `refuse` spelled the way a message says it.
    pub fn refuses(self) -> bool {
        self == CensusPolicy::Refuse
    }

    /// The word this policy is written as in `system.toml`.
    pub fn tag(self) -> &'static str {
        match self {
            CensusPolicy::Warn => "warn",
            CensusPolicy::Refuse => "refuse",
        }
    }
}

/// One `[census.waive."<row>"]` entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CensusWaiver {
    /// Why this row is acceptable. Required: a waiver with no reason is a
    /// silenced check, and the reason is what a later reader has to judge.
    pub reason: String,
}

impl SystemCensus {
    /// The waivers as the check wants them: row key to reason.
    pub fn waivers(&self) -> BTreeMap<String, String> {
        self.waive
            .iter()
            .map(|(row, w)| (row.clone(), w.reason.clone()))
            .collect()
    }
}

/// `[wcet]` — RFC-0078 declared execution-time bounds.
///
/// Two halves: the profiles themselves, and which one each deploy target
/// selects. A target with no entry gets NO bounds, which is the default and is
/// not an error — absent stays representable all the way up.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemWcet {
    /// `[wcet.profiles.<name>]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, WcetProfile>,
    /// `[wcet.select]` — deploy-target name to profile name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub select: BTreeMap<String, String>,
}

/// Why a `[wcet]` section could not be resolved for a target.
///
/// Both variants are HARD errors rather than a silent `None`. A selection that
/// quietly resolves to nothing puts the scheduling model straight back to
/// counting every boundary as zero — issue 0259 with the evidence removed — and
/// the whole point of RFC-0078 is that absent must be loud.
#[derive(Clone, Debug, PartialEq)]
pub enum WcetSelectionError {
    /// `[wcet.select]` names a profile that `[wcet.profiles]` does not define.
    /// Almost always a typo, and a typo must not read as "this board has no
    /// measurements".
    UnknownProfile { target: String, profile: String },
    /// The selected profile exists and cannot be believed.
    InvalidProfile {
        target: String,
        profile: String,
        errors: Vec<WcetError>,
    },
    /// phase-463 W7 / RFC-0078 amendment 2026-10-07 — an image that is NOT the
    /// native host selects a HOST profile (`host-<arch>-<profile>`). A host
    /// high-water mark is a fact about an x86-64 (or aarch64) host, never about
    /// the RTOS image's CPU, so a board selecting one would launder a host
    /// number into a target's schedule. Refused, by name.
    HostProfileOnTarget {
        target: String,
        profile: String,
        platform: String,
    },
}

impl std::fmt::Display for WcetSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownProfile { target, profile } => write!(
                f,
                "[wcet.select] {target} = \"{profile}\" names no profile under \
                 [wcet.profiles]; a typo here would silently mean \"no bounds for \
                 this board\""
            ),
            Self::InvalidProfile {
                target,
                profile,
                errors,
            } => {
                write!(
                    f,
                    "[wcet.profiles.{profile}] (selected by {target}) cannot be believed:"
                )?;
                for e in errors {
                    write!(f, "\n  - {e}")?;
                }
                Ok(())
            }
            Self::HostProfileOnTarget {
                target,
                profile,
                platform,
            } => write!(
                f,
                // History: phase-463 W7, RFC-0078.
                "[wcet.select] {target} = \"{profile}\" selects a HOST profile for a \
                 `{platform}` image. A host profile holds high-water marks measured on the \
                 build host (`$NROS_PROFILE_OUT`); they are not a fact of this \
                 image's CPU, and only the native image may select one. Measure on the \
                 target and declare a profile named for it."
            ),
        }
    }
}

impl SystemToml {
    /// The timing profile `image` selects, validated against the image's
    /// `board` ([`SystemTiming::profile_for_image`]). `Ok(None)`: no `[timing]`
    /// section, or no `[timing.select]` entry for the image.
    pub fn timing_profile_for_image(
        &self,
        image: &str,
        board: &str,
    ) -> Result<Option<&TimingProfile>, TimingSelectionError> {
        match self.timing.as_ref() {
            Some(t) => t.profile_for_image(image, board),
            None => Ok(None),
        }
    }

    /// The measurement profile this deploy target selects, validated.
    ///
    /// `Ok(None)` means no bounds are declared for this target — no `[wcet]`
    /// section, or no `[wcet.select]` entry. That is the default and stays
    /// silent. Everything else is an error, because the alternative is a
    /// declaration that exists and does nothing.
    pub fn wcet_profile_for(
        &self,
        target: &str,
    ) -> Result<Option<&WcetProfile>, WcetSelectionError> {
        let Some(wcet) = self.wcet.as_ref() else {
            return Ok(None);
        };
        let Some(name) = wcet.select.get(target) else {
            return Ok(None);
        };
        let profile =
            wcet.profiles
                .get(name)
                .ok_or_else(|| WcetSelectionError::UnknownProfile {
                    target: target.to_string(),
                    profile: name.clone(),
                })?;
        let mut errors = profile.validate();
        // A host profile states `clock_hz = 0` BY CONVENTION (unknown by
        // design, RFC-0078 amendment 2026-10-07); `exec_ms` already yields
        // nothing for it, which is the right answer, so the rate check that
        // guards a target profile's arithmetic does not apply.
        if is_host_wcet_profile(name) {
            errors.retain(|e| *e != WcetError::ClockRateZero);
        }
        if !errors.is_empty() {
            return Err(WcetSelectionError::InvalidProfile {
                target: target.to_string(),
                profile: name.clone(),
                errors,
            });
        }
        Ok(Some(profile))
    }

    /// [`wcet_profile_for`](Self::wcet_profile_for) for an IMAGE, which also
    /// knows whether that image is the native host: a non-native image whose
    /// selection names a host profile is refused
    /// ([`WcetSelectionError::HostProfileOnTarget`]). `platform` is the image
    /// board's platform (`posix` for the native board).
    pub fn wcet_profile_for_image(
        &self,
        image_id: &str,
        platform: &str,
    ) -> Result<Option<&WcetProfile>, WcetSelectionError> {
        if platform != "posix"
            && let Some(name) = self.wcet.as_ref().and_then(|w| w.select.get(image_id))
            && is_host_wcet_profile(name)
        {
            return Err(WcetSelectionError::HostProfileOnTarget {
                target: image_id.to_string(),
                profile: name.clone(),
                platform: platform.to_string(),
            });
        }
        self.wcet_profile_for(image_id)
    }
}

/// Phase 256 Wave 1 — `[lifecycle]` in `system.toml`. `autostart` ∈
/// `none` | `configure` | `active` (the `LifecycleAutostart` plan enum);
/// defaults to `none` (services registered, externally driven).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemLifecycle {
    #[serde(default = "default_autostart")]
    pub autostart: String,
    /// Issue 2904 -- how many nodes the program makes managed in its own code
    /// (an owned entry's `main`), which no model shows the inventory. Each is
    /// a REP-2002 state machine the sizing counts. Validated, and carried to
    /// the sizing, by `nros_orchestration_ir::leaf_system`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_nodes: Option<u64>,
}

fn default_autostart() -> String {
    "none".to_string()
}

/// Phase 254 — `[safety]` in `system.toml`: E2E message-integrity (CRC + sequence
/// gap/dup). Mirrors the `PlanSafety` shape; `enabled = false` opts out even when
/// the block is present.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemSafety {
    #[serde(default = "default_true_cap")]
    pub enabled: bool,
    #[serde(default = "default_true_cap")]
    pub crc: bool,
}

/// phase-486 W8 — the value slot of a RETIRED `system.toml` table.
///
/// A field of this type parses only when the key is ABSENT; present, its
/// `deserialize_with` refuses with [`nros_orchestration_ir::retired_tables`]'s
/// message — the one every other nano-ros reader of a `system.toml` gives. The
/// strict schema keeps `deny_unknown_fields`, and a retired key is named
/// rather than reported as an unknown field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetiredTable;

fn refuse_retired<'de, D: serde::Deserializer<'de>>(key: &str) -> Result<RetiredTable, D::Error> {
    Err(serde::de::Error::custom(
        nros_orchestration_ir::retired_tables::retired_table_message(key)
            .unwrap_or_else(|| format!("`[{key}]` is retired")),
    ))
}

// RFC-0146 D1.
/// `[image_defaults]`, refusing a `test` table in it.
fn image_defaults_without_test<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ImageBlock>, D::Error> {
    let block = Option::<ImageBlock>::deserialize(d)?;
    if block.as_ref().is_some_and(|b| b.test.is_some()) {
        return Err(serde::de::Error::custom(
            nros_orchestration_ir::image_test::defaults_test_message(),
        ));
    }
    Ok(block)
}

fn refuse_retired_network<'de, D: serde::Deserializer<'de>>(
    _: D,
) -> Result<RetiredTable, D::Error> {
    refuse_retired::<D>("network")
}

fn refuse_retired_transport<'de, D: serde::Deserializer<'de>>(
    _: D,
) -> Result<RetiredTable, D::Error> {
    refuse_retired::<D>("transport")
}

fn refuse_retired_tiers<'de, D: serde::Deserializer<'de>>(_: D) -> Result<RetiredTable, D::Error> {
    refuse_retired::<D>("tiers")
}

fn refuse_retired_group_tiers<'de, D: serde::Deserializer<'de>>(
    _: D,
) -> Result<RetiredTable, D::Error> {
    Err(serde::de::Error::custom(
        nros_orchestration_ir::retired_tables::RETIRED_GROUP_TIERS,
    ))
}

fn refuse_retired_deploy<'de, D: serde::Deserializer<'de>>(_: D) -> Result<RetiredTable, D::Error> {
    refuse_retired::<D>("deploy")
}

/// The refusal for a node package's `[package.metadata.nros.deploy.<target>]`
/// (phase-531 W7 step 1, RFC-0121 D3). Public so the message has one spelling.
pub const RETIRED_MANIFEST_DEPLOY: &str = "`[package.metadata.nros.deploy.<target>]` is RETIRED: \
     a node package names no deployment, and nothing turns a \
     package into its own bringup any more. State the deployment in the workspace's bringup \
     package (`package.xml` + `system.toml`, no build file): `[image.<id>] board = \"<board>\"` \
     (+ `rmw`, `serdes`) for what is built, and `[system] domain_id` / `locator` (or one \
     `[host.<name>]` per machine) for the session. `nros new --image <id> --board <board>` \
     writes that layout. Delete the table.";

fn refuse_manifest_deploy<'de, D: serde::Deserializer<'de>>(
    _: D,
) -> Result<RetiredTable, D::Error> {
    Err(serde::de::Error::custom(RETIRED_MANIFEST_DEPLOY))
}

fn refuse_retired_param_services<'de, D: serde::Deserializer<'de>>(
    _: D,
) -> Result<RetiredTable, D::Error> {
    refuse_retired::<D>("param_services")
}

/// The refusal message for a manifest `callback_groups` (see
/// [`ComponentMetadata::retired_callback_groups`]). `decls` is what the key
/// held, when it parsed as `{ id, tier }` rows: the message then spells the
/// exact `group_tasks` line to write instead of a template.
pub fn retired_callback_groups_message(decls: Option<&[CallbackGroupDecl]>) -> String {
    let binding = match decls {
        Some(d) if !d.is_empty() => d
            .iter()
            .map(|g| format!("{} = \"{}\"", g.id, g.sched_task))
            .collect::<Vec<_>>()
            .join(", "),
        _ => "<id> = \"<task>\"".to_string(),
    };
    // History: RFC-0047, phase-273 W2.
    format!(
        "`callback_groups` in a node package's `[package.metadata.nros]` is RETIRED: \
         nothing reads it any more, so the sched task binding it states \
         would be dropped. Move each `{{ id, tier }}` to the component's entry in the \
         bringup's `system.toml`:\n\n    [[component]]\n    group_tasks = {{ {binding} }}\n\n\
         and delete the manifest key."
    )
}

fn refuse_retired_callback_groups<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<RetiredTable, D::Error> {
    let decls = Vec::<CallbackGroupDecl>::deserialize(d).ok();
    Err(serde::de::Error::custom(retired_callback_groups_message(
        decls.as_deref(),
    )))
}

fn default_true_cap() -> bool {
    true
}

/// Phase 261 W4 — shared capability validation for both codegen paths (planner +
/// bake): reject an unknown `[system].features` entry (typo guard, hard error) and
/// warn once per deprecated typed capability block (`[safety]`), steering authors
/// to `features = [...]`. (`[param_services]` is refused at parse, phase-486 W8.)
pub fn validate_and_warn_capabilities(sys: &SystemToml) -> eyre::Result<()> {
    let unknown = sys.unknown_features();
    if !unknown.is_empty() {
        let known: Vec<&str> = cargo_nano_ros::capability_resolver::CAPABILITIES
            .iter()
            .map(|c| c.declared)
            .collect();
        eyre::bail!(
            "unknown capability in [system].features or an [image.*] features: {} (known axes: {})",
            unknown.join(", "),
            known.join(", ")
        );
    }
    for blk in sys.deprecated_typed_capability_blocks() {
        eprintln!(
            // History: phase-261.
            "warning: the typed `[{blk}]` block is deprecated; declare \
             `features = [\"{blk}\"]` under `[system]` instead"
        );
    }
    Ok(())
}

impl SystemToml {
    /// The ROS edition image `image_id` builds for (RFC-0056, issue 1305):
    /// `[image.<id>] ros_edition` > `[image_defaults] ros_edition` >
    /// `[system] ros_edition` > `humble` — the same ladder RFC-0031 gives the
    /// RMW, so one leaf can build a humble image and a jazzy one.
    ///
    /// `None`, or an id no `[image.*]` declares, answers for the system alone:
    /// a hand-written entry no image claims keeps `[system] ros_edition`, as
    /// before. An unknown edition at any rung is a HARD error naming the table
    /// it was written in — the typo guard [`SystemHeader::ros_edition`] keeps,
    /// because a wrong edition bakes the wrong type hash and keyexpr silently.
    ///
    /// ONE resolver: the adapter writer (`facade::derive`, through
    /// `write_facade`) and the leaf's message
    /// codegen (`nros sync`) both ask here, so the baked type hash and the
    /// runtime keyexpr feature cannot name different editions.
    pub fn image_ros_edition(
        &self,
        image_id: Option<&str>,
    ) -> eyre::Result<rosidl_codegen::RosEdition> {
        let image = image_id.and_then(|id| self.image.get(id).map(|b| (id, b)));
        let defaults = self.image_defaults.as_ref();
        let (table, value) = match (image, defaults) {
            (Some((id, b)), _) if b.ros_edition.is_some() => {
                (format!("[image.{id}]"), b.ros_edition.clone())
            }
            (Some(_), Some(d)) if d.ros_edition.is_some() => {
                ("[image_defaults]".to_string(), d.ros_edition.clone())
            }
            _ => return self.system.ros_edition(),
        };
        let s = value.unwrap_or_default();
        rosidl_codegen::RosEdition::parse(&s).ok_or_else(|| {
            eyre::eyre!(
                "{table} ros_edition = '{s}' is not a known ROS edition (humble | iron | jazzy)"
            )
        })
    }

    /// Phase 261 — is the declared capability axis (`capability_resolver::Capability
    /// .declared`, e.g. `"safety"` / `"param_services"`) enabled in this system?
    /// Maps the registry's language-neutral axis name onto the typed `[block]
    /// enabled` field, so the bake/generate can drive the C/C++ `#define` + Rust
    /// feature lowering from a registry loop instead of hardcoded per-axis branches.
    /// Unknown axis ⇒ `false`.
    pub fn capability_enabled(&self, declared: &str) -> bool {
        // Phase 261 W4 — the generic `[system].features = [...]` surface enables an
        // axis by declared name, equivalently to the typed `[<name>] enabled = true`
        // block. Either source flips the axis on.
        //
        // phase-556 W13 -- through the node-interface switch, the one decision
        // of which stock interfaces the image gets.
        if self.effective_features().iter().any(|f| f == declared) {
            return true;
        }
        match declared {
            "safety" => self.safety.as_ref().is_some_and(|s| s.enabled),
            // Phase 269 W2 — `[lifecycle]` present and autostart != "none" (or omit check:
            // the section being present is sufficient — even "none" registers the services).
            "lifecycle" => self.lifecycle.is_some(),
            _ => false,
        }
    }

    /// phase-556 W13 -- `[system].features` through `[system] node_interfaces`
    /// (or, on the system [`Self::with_image_features`] returns, the image's
    /// resolved switch): the capability axes this system is built with.
    #[must_use]
    pub fn effective_features(&self) -> Vec<String> {
        nros_orchestration_ir::node_interfaces::effective_features(
            &self.system.features,
            self.system.node_interfaces,
        )
    }

    /// Phase 261 W4 — validate `[system].features`: every entry must name a known
    /// capability axis (`capability_resolver::capability`), else a hard error (typo
    /// guard). Returns the unknown names; empty ⇒ all valid.
    pub fn unknown_features(&self) -> Vec<String> {
        // Issue 2423 — an image's own `features` are capability axes too, and
        // the facade lowers them, so a typo there is the same error.
        let image_ids: Vec<&String> = self.image.keys().collect();
        let mut unknown: Vec<String> = self
            .system
            .features
            .iter()
            .chain(
                image_ids
                    .iter()
                    .filter_map(|id| self.image_for(id))
                    .flat_map(|img| img.features)
                    .collect::<Vec<_>>()
                    .iter(),
            )
            .filter(|f| cargo_nano_ros::capability_resolver::capability(f).is_none())
            .cloned()
            .collect();
        unknown.sort();
        unknown.dedup();
        unknown
    }

    /// Phase 261 W4 — the typed capability blocks (`[safety]`) present in this
    /// system. Deprecated in favour of `[system].features = [...]`; callers
    /// warn so authors migrate. Returns the declared axis names.
    /// `[param_services]` was the other one; phase-486 W8 refuses it at parse.
    pub fn deprecated_typed_capability_blocks(&self) -> Vec<&'static str> {
        let mut blocks = Vec::new();
        if self.safety.is_some() {
            blocks.push("safety");
        }
        blocks
    }

    /// Which IMAGE a caller that was given no image resolves values against:
    /// `cli` (`--image`, alias `--target`) → the sole image
    /// [`select_default_images`] picks → `None` (the sole-`[deploy.<t>]` rung
    /// retired with the table, phase-486 W8).
    ///
    /// Phase 256 / issue 0951. It was ~~`resolve_target`~~ until the name was the
    /// last thing here still asserting the retired concept: what it returns is
    /// an image id, `[system].default_target` no longer decides anything, and
    /// `--target` survives only as an alias. A function whose name says
    /// "target" and whose body says "image" is how the two came to be read as
    /// synonyms, which is what issue 0938 cost — `nros build` resolving RMW
    /// from `[image.*]` while `plan` read `[deploy.<t>]`. The tree already
    /// spelled it `selected_image` / `cli_image` in `build.rs` and `image.rs`;
    /// this is the last holdout adopting the vocabulary its callers use.
    ///
    /// The image rung DELEGATES to `select_default_images` rather than
    /// reimplementing "explicit list, else the only one". That function is what
    /// a bare `nros build` already uses to decide which images to build, so
    /// routing this through it means `nros plan` and `nros build` cannot
    /// disagree about which image a bringup means by default — the drift issue
    /// 0938 fixed for `rmw`, applied to selection itself. It also inherits the
    /// rule that a `default_images` entry naming no declared image is an ERROR,
    /// not a silent skip.
    ///
    /// Only a selection of exactly ONE image answers here. Several is not an
    /// ambiguity to break by picking: a bringup that builds eight images has no
    /// single "the" target, and `None` makes the caller fall back to its own
    /// defaults rather than resolve half a workspace against one arbitrary
    /// member.
    ///
    /// `[system].default_target` no longer decides. It is authored NOWHERE in
    /// this tree and named the deploy era's concept; `default_images` is its
    /// replacement. The FIELD still parses — `SystemToml` is
    /// `deny_unknown_fields`, so deleting it would turn an unused key into a
    /// hard parse error for an out-of-tree user — and
    /// [`Self::deprecated_default_target_warning`] is what tells them.
    pub fn resolve_image(&self, cli: Option<&str>) -> Option<String> {
        if let Some(c) = cli {
            return Some(c.to_string());
        }
        if let Ok(super::image::ImageSelection::Images(picked)) =
            super::image::select_default_images(&self.image, &self.system.default_images)
            && let [only] = picked.as_slice()
        {
            return Some(only.clone());
        }
        // The sole-`[deploy.*]` rung that stood here retired with the table
        // (phase-486 W8): the schema refuses `[deploy.*]`.
        None
    }

    /// `default_images` names only declared images, or say which it does not.
    ///
    /// [`Self::resolve_image`] must return an `Option`, so it can only IGNORE
    /// a bad `default_images` — and ignoring it means a typo silently
    /// downgrades a plan to image-agnostic instead of failing. Callers with an
    /// error channel call this first; `select_default_images` is the one
    /// implementation of the rule, so this cannot drift from what
    /// `nros build` enforces.
    /// RFC-0109 D4 — every image's address, checked against its networks
    /// (inside the subnet, not the gateway, a network that exists) and its
    /// `[image.<id>.run]`. The board-free half:
    /// `nros_orchestration_ir::system_net::check_image_interfaces`, the check
    /// the leaf road runs too, so a workspace image and a leaf cannot be held
    /// to two rules. The board's half is
    /// [`crate::orchestration::image_net::resolve_system`]. Call after
    /// [`Self::fold_os_config`].
    pub fn validate_image_networks(&self) -> Result<(), String> {
        for (id, img) in self.resolved_images() {
            nros_orchestration_ir::system_net::check_image_interfaces(
                &id,
                &img.networks,
                &img.net,
            )?;
            img.run.validate(&id)?;
            if let Some(t) = &img.test {
                t.validate(&id)?;
            }
            img.can.validate(&format!("[image.{id}.can]"))?;
            if let Some(f) = &img.flash {
                f.validate(&format!("[image.{id}.flash]"), false)?;
            }
            if let Some(c) = &img.console {
                c.validate(&format!("[image.{id}.console]"), false)?;
            }
        }
        Ok(())
    }

    /// RFC-0109 D4 (phase-514 W2) — read every image's board network files
    /// (the `.toml` entries of its `os_config`, over `[image_defaults]`'s,
    /// relative to `dir`, the directory holding this `system.toml`) into its
    /// `net` and `networks`. Call once after parsing, before anything reads an
    /// image's interfaces. A table stating both `conf` and the `os_config` it
    /// is an alias of is refused (RFC-0109 D6).
    pub fn fold_os_config(&mut self, dir: &std::path::Path) -> Result<(), String> {
        let both = |at: &str, img: &ImageBlock| {
            if img.conf.is_empty() || img.os_config.is_empty() {
                return Ok(());
            }
            Err(format!(
                "`[{at}]` states both `conf` and `os_config`; `conf` is the Zephyr-only \
                 spelling of `os_config` — move its entries into `os_config`"
            ))
        };
        let base = self.image_defaults.clone().unwrap_or_default();
        both("image_defaults", &base)?;
        for (id, img) in &mut self.image {
            let at = format!("image.{id}");
            both(&at, img)?;
            let files = nros_orchestration_ir::system_net::fold_board_net_files(
                dir,
                &img.with_base(&base).os_config_files(),
                &at,
            )?;
            img.net = files.interfaces;
            img.networks = files.networks;
            img.can_tables = files.can;
        }
        self.check_rmw_files(dir)
    }

    /// RFC-0109 D8/D9 (phase-514 W3) — every image's RMW file (layer 2, the
    /// file its backend's descriptor names beside this `system.toml`), checked
    /// by the one rule every road runs (`crate::orchestration::rmw_config`):
    /// a retired file, a locator stated beside a file, an XML domain the image
    /// never joins, and a session key the target cannot take are refused here,
    /// at sync, naming the image. Run by [`Self::fold_os_config`].
    pub fn check_rmw_files(&self, dir: &std::path::Path) -> Result<(), String> {
        for d in &self.domains {
            // A `[[domain]]` is a session a `[[bridge]]` opens; the image's
            // default session is spelled in `[system]` / `[image.<id>]`
            // (RFC-0109 D6 amendment, phase-514 W3b). A domain nothing opens
            // is read by nothing — not its file, and not its `rmw`, `id` or
            // `locator` either (issue 2124) — which reads exactly like one
            // that applied, so every such domain is refused.
            let opened = self.bridges.iter().any(|b| {
                [&b.from, &b.to]
                    .iter()
                    .any(|e| e.rsplit(':').next() == Some(d.name.as_str()))
            });
            if !opened {
                let what = match (&d.config, &d.locator) {
                    (Some(c), _) => format!("names `config = \"{c}\"`"),
                    (None, Some(l)) => format!("names `locator = \"{l}\"`"),
                    (None, None) => format!("declares `rmw = \"{}\"`, `id = {}`", d.rmw, d.id),
                };
                return Err(format!(
                    // History: RFC-0109 D6.
                    "`[[domain]]` `{}` {what}, but no `[[bridge]]` opens that domain, so \
                     nothing would read it — a `[[domain]]` is a bridged session; a \
                     single-session image's session is `[system] rmw`, `[system] domain_id` \
                     and `[system] rmw_config` (or `[system] locator`), each overridable per \
                     `[image.<id>]`",
                    d.name,
                ));
            }
            self.domain_file(dir, &d.name, None)?;
        }
        for (id, img) in self.resolved_images() {
            self.rmw_file_for(dir, &id)?;
            if let Some(super::image::RmwConfigSel::PerDomain(m)) = &img.rmw_config {
                for name in m.keys() {
                    if !self.domains.iter().any(|d| &d.name == name) {
                        let known: Vec<&str> =
                            self.domains.iter().map(|d| d.name.as_str()).collect();
                        return Err(format!(
                            "`[image.{id}] rmw_config` names domain `{name}`, which no \
                             `[[domain]]` declares (declared: {known:?}) — a per-domain file \
                             overrides a `[[domain]]`'s `config`; the default session's file \
                             is `rmw_config = \"<file>\"`"
                        ));
                    }
                    self.domain_file(dir, name, Some(&id))?;
                }
                // Delivered through the image's own bridge configuration,
                // `nros-bridge.<id>.toml`, which `nros sync` plans with this
                // image and `nros::main!` prefers over the bringup's (issue
                // 2062).
            }
        }
        Ok(())
    }

    /// `[[domain]]` `name`'s RMW file (RFC-0109 D6, phase-514 W3b): image
    /// `image`'s `rmw_config.<name>` override when it states one, else the
    /// domain's own `config`, checked against that domain's backend and id.
    /// `None`: no such domain, or neither names a file — a named domain has
    /// no conventional file, because its backend's convention is the default
    /// session's.
    pub fn domain_file(
        &self,
        dir: &std::path::Path,
        name: &str,
        image: Option<&str>,
    ) -> Result<Option<crate::orchestration::rmw_config::RmwFile>, String> {
        let Some(d) = self.domains.iter().find(|d| d.name == name) else {
            return Ok(None);
        };
        let over = image.and_then(|id| {
            self.resolved_images()
                .into_iter()
                .find(|(i, _)| i == id)
                .and_then(|(_, img)| img.rmw_config)
        });
        let (explicit, at) = match over.as_ref().and_then(|o| o.domain_file(name)) {
            Some(f) => (Some(f), format!("image.{}", image.unwrap_or_default())),
            None => (d.config.as_deref(), format!("domain.{name}")),
        };
        let Some(explicit) = explicit else {
            return Ok(None);
        };
        crate::orchestration::rmw_config::resolve(
            dir,
            Some(d.rmw.as_str()),
            Some(explicit),
            d.locator.as_deref(),
            d.id,
            &at,
        )
    }

    /// Image `id`'s RMW file, found through its backend's descriptor beside
    /// this `system.toml` (in `dir`) and checked — the one answer the check
    /// above and every road that bakes the file read. `None`: the bringup
    /// ships none for that backend, or there is no such image.
    pub fn rmw_file_for(
        &self,
        dir: &std::path::Path,
        id: &str,
    ) -> Result<Option<crate::orchestration::rmw_config::RmwFile>, String> {
        let Some((_, img)) = self.resolved_images().into_iter().find(|(i, _)| i == id) else {
            return Ok(None);
        };
        // RFC-0109 D10 — the project-wide default endpoint is wiring too.
        // (`resolve` refuses the image's own.)
        if let Some(loc) = self.system.locator.as_deref() {
            nros_zenoh_session_config::refuse_device_facts(loc)
                .map_err(|e| format!("`[system]`: {e}"))?;
        }
        let rmw = self.rmw_for_image(id)?;
        // The image's own file, else the bringup's (`[system] rmw_config`),
        // else the backend's conventional one.
        let explicit = img
            .rmw_config
            .as_ref()
            .and_then(super::image::RmwConfigSel::default_file)
            .or(self.system.rmw_config.as_deref());
        crate::orchestration::rmw_config::resolve(
            dir,
            Some(rmw.as_str()),
            explicit,
            img.locator.as_deref(),
            img.domain_id.unwrap_or(self.system.domain_id),
            &format!("image.{id}"),
        )
    }

    /// The UDP ports image `id` receives DDS on, when its RMW file fixes
    /// them: a CycloneDDS XML ([`Self::rmw_file_for`]) whose
    /// `<ParticipantIndex>` is a number gives the participant's two unicast
    /// ports on the image's domain. Empty when the image has no such file, or
    /// its file leaves the index to run time (then no one outside the image
    /// can know the ports). `nros run` forwards these to a QEMU user-mode
    /// guest, which has no multicast and which the host cannot otherwise dial.
    ///
    /// # Errors
    ///
    /// The file is refused ([`Self::rmw_file_for`]) or cannot be read.
    // GitHub #7116.
    pub fn dds_guest_ports(&self, dir: &std::path::Path, id: &str) -> Result<Vec<u32>, String> {
        let domain = self
            .resolved_images()
            .into_iter()
            .find(|(i, _)| i == id)
            .and_then(|(_, img)| img.domain_id)
            .unwrap_or(self.system.domain_id);
        crate::orchestration::rmw_config::guest_ports_of(
            self.rmw_file_for(dir, id)?.as_ref(),
            domain,
        )
    }

    /// Every image folded over `[image_defaults]` ([`ImageBlock::with_base`]).
    #[must_use]
    pub fn resolved_images(&self) -> Vec<(String, ImageBlock)> {
        let base = self.image_defaults.clone().unwrap_or_default();
        self.image
            .iter()
            .map(|(id, img)| (id.clone(), img.with_base(&base)))
            .collect()
    }

    pub fn validate_default_images(&self) -> Result<(), String> {
        super::image::select_default_images(&self.image, &self.system.default_images).map(|_| ())
    }

    /// RFC-0136 D2 -- `[image_alternatives]` names only declared images, each
    /// group lists two or more distinct images, and no image is in two groups
    /// (so "in one group" is an equivalence and the collision check never
    /// reasons about overlapping sets).
    pub fn validate_image_alternatives(&self) -> Result<(), String> {
        let mut group_of: BTreeMap<&str, &str> = BTreeMap::new();
        for (group, members) in &self.image_alternatives {
            if members.len() < 2 {
                return Err(format!(
                    "[image_alternatives] `{group}` lists {} image(s); a group needs two or more",
                    members.len()
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for id in members {
                if !self.image.contains_key(id) {
                    return Err(format!(
                        "[image_alternatives] `{group}` names image `{id}`, which no \
                         `[image.{id}]` declares"
                    ));
                }
                if !seen.insert(id.as_str()) {
                    return Err(format!(
                        "[image_alternatives] `{group}` lists image `{id}` twice"
                    ));
                }
                if let Some(first) = group_of.insert(id, group) {
                    return Err(format!(
                        "image `{id}` is in two `[image_alternatives]` groups, `{first}` and \
                         `{group}`; an image has one set of alternatives -- merge the groups"
                    ));
                }
            }
        }
        Ok(())
    }

    /// RFC-0136 D3 -- each grouped image's `[image_alternatives]` group.
    #[must_use]
    pub fn image_alternative_groups(&self) -> crate::orchestration::image_net::ImageAlternatives {
        self.image_alternatives
            .iter()
            .flat_map(|(g, ids)| ids.iter().map(move |id| (id.clone(), g.clone())))
            .collect()
    }

    /// Issue 0951 — `[system].default_target` is set but no longer consulted.
    ///
    /// A key that silently stopped working is worse than one that was deleted,
    /// so the retirement says so out loud. `None` when unset, which is every
    /// bringup in this tree.
    #[must_use]
    pub fn deprecated_default_target_warning(&self) -> Option<String> {
        let t = self.system.default_target.as_deref()?;
        Some(format!(
            "[system].default_target = \"{t}\" is retired and no longer selects \
             anything — it named the `[deploy.*]` era's concept. Use \
             `default_images = [\"{t}\"]`, which is also what a bare `nros build` \
             reads."
        ))
    }

    /// The `[host.<name>]` an image runs on, if it names one.
    ///
    /// Issue 0951 — `domain_id` and `locator` are a MACHINE's runtime facts, so
    /// they live on `[host.*]`. But the id a caller resolves is an IMAGE id, and
    /// the two are not the same name: `examples/workspaces/rust` builds images
    /// `linux_robot1` / `linux_robot2` for hosts `robot1` / `robot2`. The link
    /// is the image's `args` — the launch-argument bindings that are already
    /// "how an image selects a MACHINE" (see [`super::image::ImageBlock::args`]).
    ///
    /// Matched by VALUE, not by a hardcoded `host` argument name. Every in-tree
    /// binding happens to spell it `host`, but the name belongs to the
    /// workspace's launch file, and a workspace spelling it `machine` would
    /// silently get no host — the silent-skip shape. An argument whose value
    /// names a declared host IS the binding, whatever the argument is called.
    ///
    /// Ambiguity is refused rather than guessed: two arguments naming two
    /// different hosts is not a question this can answer, and picking the first
    /// would depend on map order.
    #[must_use]
    pub fn host_for_image(&self, image_id: &str) -> Option<&HostTarget> {
        let img = self.image_for(image_id)?;
        let mut named = img
            .args
            .values()
            .filter_map(|v| self.host.get_key_value(v.as_str()));
        match (named.next(), named.next()) {
            (Some((_, h)), None) => Some(h),
            _ => None,
        }
    }

    /// Phase 256 Wave 8 / issue 0951 — the ROS domain id for `target`:
    /// the bound `[host.<name>].domain_id`, then `[system].domain_id`
    /// (the `[deploy.<target>]` rung retired with the table, phase-486 W8). The RFC-0004
    /// §3.1 ladder (a CLI flag is a future rung). Both codegen paths resolve
    /// through this.
    ///
    /// The host rung is what makes the deprecation lint's own advice true: it
    /// tells users to move `domain_id` to `[host.*]`, and before this nothing
    /// read it there — `SystemToml::host` had no production reader at all, so
    /// following the advice silently baked the `[system]` default into
    /// firmware.
    pub fn resolved_domain_id(&self, target: Option<&str>) -> u32 {
        target
            .and_then(|t| self.host_for_image(t).and_then(|h| h.domain_id))
            .unwrap_or(self.system.domain_id)
    }

    /// Phase 256 Wave 8 / issue 0951 — the locator for `target`: the bound
    /// `[host.<name>].locator`, then `[system].locator` (`None` when none set
    /// it). The `[deploy.<target>]` rung retired with the table (phase-486 W8).
    pub fn resolved_locator(&self, target: Option<&str>) -> Option<String> {
        target
            .and_then(|t| self.host_for_image(t).and_then(|h| h.locator.clone()))
            .or_else(|| self.system.locator.clone())
    }

    /// `[image.<id>].rmw` with `[image_defaults]` as the base — the RFC-0065
    /// answer to "what does this image link".
    ///
    /// Deliberately the same merge `facade::image_rmw` performs, reached from
    /// the id rather than from an entry package name, so `nros plan` and
    /// `nros build` cannot drift apart on the same workspace (issue 0938).
    #[must_use]
    pub fn image_rmw_for(&self, id: &str) -> Option<String> {
        self.image_for(id).and_then(|img| img.rmw)
    }

    /// The backend image `id` links: its own `rmw` (over `[image_defaults]`),
    /// else `[system] rmw`. `Err` names the image when neither states one —
    /// the one refusal every reader shares, so no road invents a default.
    pub fn rmw_for_image(&self, id: &str) -> Result<String, String> {
        self.image_rmw_for(id)
            .or_else(|| self.system.stated_rmw().map(str::to_string))
            .ok_or_else(|| {
                format!(
                    "image `{id}` names no backend: state `rmw` in `[image.{id}]` (or \
                     `[image_defaults]`), or a default in `[system] rmw`"
                )
            })
    }

    /// `[system] rmw`, else the one backend every image states, else `None`
    /// (no system default and the images disagree, or there are none). For a
    /// reader with no image in hand that wants the system's backend.
    #[must_use]
    pub fn system_or_common_rmw(&self) -> Option<String> {
        if let Some(r) = self.system.stated_rmw() {
            return Some(r.to_string());
        }
        let mut rmws = self.resolved_images().into_iter().map(|(_, img)| img.rmw);
        let first = rmws.next()??;
        rmws.all(|r| r.as_deref() == Some(first.as_str()))
            .then_some(first)
    }

    /// `[image.<id>]` folded over `[image_defaults]` — the one place that
    /// performs the merge.
    ///
    /// Every per-image reader goes through this rather than reaching into
    /// `self.image` directly, because forgetting the base is a silent wrong
    /// answer: the block parses, the field is `None`, and the caller falls
    /// through to a default the author already overrode workspace-wide.
    /// `image_rmw_for` was the only image reader on this type and it hardcoded
    /// one field; this is that function with the field removed.
    #[must_use]
    pub fn image_for(&self, id: &str) -> Option<ImageBlock> {
        let base = self.image_defaults.clone().unwrap_or_default();
        self.image.get(id).map(|img| img.with_base(&base))
    }

    /// This system as image `id` sees its capability axes: `[system].features`
    /// followed by the image's own `features` (over `[image_defaults]`), so
    /// [`Self::capability_enabled`] answers for THAT image. `None`, or an id
    /// no `[image.*]` names, is the system unchanged.
    ///
    /// Issue 2423 — `ImageBlock::features` is documented as "capability axes
    /// for this image, over the system's own list", but only the plan recorded
    /// it: the facade derived every image's capability features from
    /// `[system].features` alone, so `[image.<id>] features = ["link-tls"]`
    /// reached no crate.
    #[must_use]
    pub fn with_image_features(&self, id: Option<&str>) -> std::borrow::Cow<'_, Self> {
        let img = id.and_then(|i| self.image_for(i));
        let Some((features, switch)) = self.image_features_over(img.as_ref()) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut owned = self.clone();
        owned.system.features = features;
        owned.system.node_interfaces = switch;
        std::borrow::Cow::Owned(owned)
    }

    /// The capability axes and `node_interfaces` switch `img` (already over
    /// `[image_defaults]`) is built with, or `None` when they are the
    /// system's own: the one composition [`Self::with_image_features`] and a
    /// cmake configure's key (issue 2702) share.
    #[must_use]
    pub fn image_features_over(
        &self,
        img: Option<&ImageBlock>,
    ) -> Option<(
        Vec<String>,
        Option<nros_orchestration_ir::node_interfaces::NodeInterfaces>,
    )> {
        // phase-556 W13 -- the image's `node_interfaces` (already over
        // `[image_defaults]`) wins over the system's.
        let declared: Vec<&String> = self
            .system
            .features
            .iter()
            .chain(img.map(|i| i.features.as_slice()).unwrap_or_default())
            .collect();
        let switch = nros_orchestration_ir::node_interfaces::resolve(
            img.as_ref().and_then(|i| i.node_interfaces),
            None,
            self.system.node_interfaces,
            // Issue 2772 -- with no table stating a switch, the entry decides.
            nros_orchestration_ir::node_interfaces::entry_default(
                img.as_ref().and_then(|i| i.framework.as_deref()),
                &declared,
            ),
        );
        // A compact-format image gets the stock set without `/rosout`.
        let switch = nros_orchestration_ir::node_interfaces::compact_log_default(
            switch,
            &declared,
            img.is_some_and(|i| {
                nros_orchestration_ir::node_interfaces::states_compact_log(&i.knobs.0)
            }),
        );
        // Issue 2700 -- composed by the ONE function every road shares; the
        // result is already through the switch, and applying the same switch
        // again (`effective_features`) changes nothing.
        let features = nros_orchestration_ir::node_interfaces::image_features(
            &self.system.features,
            img.map(|img| img.features.as_slice()).unwrap_or_default(),
            switch,
        );
        if features == self.system.features && switch == self.system.node_interfaces {
            return None;
        }
        Some((features, switch))
    }

    /// The RMW backend name for `target`: the CLI `--rmw` flag, then
    /// `[image.<target>].rmw` (over `[image_defaults]`), then `[system].rmw`,
    /// then `"zenoh"`.
    ///
    /// Issue 0938 — the image rung is new and is what removes a real duality.
    /// `nros build` has resolved an image's RMW from `[image.*]` since RFC-0065
    /// while this helper — used by `nros plan` and `nros codegen-system`, the
    /// latter baking the answer into `#define NROS_SYSTEM_RMW` — read only
    /// `[deploy.<t>].rmw`. A workspace setting both therefore BUILT one backend
    /// and BAKED another, with no diagnostic. This comment's previous version
    /// promised exactly what was missing: "so a given target gets exactly one
    /// RMW — no duality".
    ///
    /// The `[deploy.<target>].rmw` rung that sat below the image one retired
    /// with the table (phase-486 W8), so `target` is an image id, full stop.
    pub fn resolved_rmw(&self, target: Option<&str>, cli: Option<&str>) -> String {
        if let Some(c) = cli {
            return c.to_string();
        }
        if let Some(t) = target
            && let Some(r) = self.image_rmw_for(t)
        {
            return r;
        }
        // `[system] rmw`, else the backend every image states (a system that
        // keeps `[system]` target-neutral, GitHub #7693), else the built-in
        // default for a system that names none at all.
        self.system_or_common_rmw()
            .unwrap_or_else(|| "zenoh".to_string())
    }

    /// The serialization format for `target`, by provider name — phase-421 W4,
    /// RFC-0088 D6.
    ///
    /// **The ladder mirrors [`Self::resolved_rmw`]'s, rung for rung**, because
    /// serdes is the same kind of fact: one declared, language-agnostic value
    /// that decides what gets compiled. CLI flag, then `[image.<target>].serdes`
    /// (folded over `[image_defaults]`), then `[system].serdes`, then `"cdr"`.
    ///
    /// The default is `cdr` and not, say, the first provider found: a build
    /// that declares no format must behave exactly as it does today.
    #[must_use]
    pub fn resolved_serdes(&self, target: Option<&str>, cli: Option<&str>) -> String {
        if let Some(c) = cli {
            return c.to_string();
        }
        if let Some(t) = target
            && let Some(s) = self.image_for(t).and_then(|img| img.serdes)
        {
            return s;
        }
        self.system
            .serdes
            .clone()
            .unwrap_or_else(|| cargo_nano_ros::serdes_descriptor::DEFAULT_SERDES_NAME.to_string())
    }

    /// Phase 255 Wave 5 — the multi-RMW link set a single binary needs when it
    /// hosts cross-RMW `[[bridge]]`s. A single binary must link the **union** of
    /// every bridged session's RMW so it can speak both sides. Returned in
    /// declaration order, deduped, and always seeded with the system default
    /// (`resolved_rmw(None, None)`) so the local side links too.
    ///
    /// Each `[[bridge]]` names two endpoints (`from`/`to`). An endpoint is an
    /// `<rmw>:<domain>` session selector (e.g. `cyclone:default`) — the RMW is
    /// the prefix before `:`. A bare endpoint with no `:` is read as a
    /// `[[domain]]` name and resolved to that domain's `rmw`. Unresolvable bare
    /// endpoints are skipped (the `nros check` provenance pass flags them; issue
    /// 0076 §A).
    ///
    /// Empty `[[bridge]]` set ⇒ a single-element vec (just the default) ⇒ the
    /// build is byte-identical to a non-bridged single-RMW system.
    pub fn bridged_rmws(&self) -> Vec<String> {
        let mut set: Vec<String> = vec![self.resolved_rmw(None, None)];
        let domain_rmw = |name: &str| -> Option<String> {
            self.domains
                .iter()
                .find(|d| d.name == name)
                .map(|d| d.rmw.clone())
        };
        for bridge in &self.bridges {
            for endpoint in [&bridge.from, &bridge.to] {
                // `<rmw>:<domain>` → the RMW is the prefix; a bare name is a
                // `[[domain]]` reference resolved to its `rmw`.
                let rmw = match endpoint.split_once(':') {
                    Some((rmw, _domain)) => Some(rmw.to_string()),
                    None => domain_rmw(endpoint),
                };
                if let Some(rmw) = rmw
                    && !rmw.is_empty()
                    && !set.contains(&rmw)
                {
                    set.push(rmw);
                }
            }
        }
        set
    }
}

/// `[system]` table inside `<bringup>/system.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemHeader {
    pub name: String,
    /// The backend every image that states none of its own links. Optional
    /// when every `[image.<id>]` (over `[image_defaults]`) states `rmw`, so a
    /// multi-target system keeps `[system]` target-neutral; read it through
    /// [`SystemToml::rmw_for_image`], which refuses an image left with no
    /// backend, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rmw: Option<String>,
    pub domain_id: u32,
    /// Target ROS 2 edition (`humble` | `iron` | `jazzy`) — the
    /// RFC-0056 axis, declared ONCE here and lowered (phase-304 W2) to the
    /// message-gen `--ros-edition` (baked type hash), the `ros-<edition>` cargo
    /// feature (runtime keyexpr format), and the `generated/<edition>/`
    /// interface dir — so the baked hash and the runtime format can never
    /// disagree. Absent ⇒ `humble` (the current default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ros_edition: Option<String>,
    /// Optional default locator. Per-deploy blocks can override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    /// RFC-0109 D6 (phase-514 W3b) — the default session's RMW file, relative
    /// to this `system.toml`, for every image that names none of its own
    /// (`[image.<id>] rmw_config`). Absent ⇒ the file the backend's
    /// descriptor names by convention (`rmw/zenoh.json5`, …), if shipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rmw_config: Option<String>,
    /// Optional default launch filename — RELATIVE to `<bringup>/launch/`
    /// (per docs/system-toml-schema-v0.1.md §3.1, design-doc §11.3
    /// 2026-06-03). Names the launch file picked when neither CLI flag nor
    /// macro arg nor per-deploy `launch` override selects one. When absent,
    /// the resolver falls back to the literal `"system.launch.xml"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_launch: Option<String>,
    /// RETIRED in meaning (issue 0951): it named a `[deploy.<target>]` block
    /// key, and selects nothing now — [`Self::deprecated_default_target_warning`]
    /// says so. `default_images` replaced it. Phase 212.J.2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target: Option<String>,
    /// `default_images` — which `[image.<id>]` a bare `nros build` builds
    /// (RFC-0065 D1, phase-383 W1.c).
    ///
    /// Absent, and with more than one image declared, `nros build` LISTS them
    /// and fails rather than guessing. PlatformIO's `default_envs` is the
    /// model; the divergence is deliberate — `pio run` builds every
    /// environment when none is named, and `examples/workspaces/rust` declares
    /// eight images across three cross toolchains, so an accidental bare
    /// invocation would be an expensive way to learn the default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_images: Vec<String>,
    /// System-wide serialization format, by PROVIDER NAME (phase-421 W4,
    /// RFC-0088 D6). Absent ⇒ `cdr`, which is what every image builds today.
    ///
    /// Optional where [`Self::rmw`] is mandatory, deliberately: making it
    /// mandatory would mean editing every `system.toml` in the tree to restate
    /// the value they already have, and RFC-0088's rule is that a build
    /// declaring no format behaves exactly as it does now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serdes: Option<String>,
    /// Phase 261 W4 — generic capability axes by declared name, e.g.
    /// `features = ["safety", "param_services"]`. Each entry must resolve via
    /// `capability_resolver::capability(name)` (unknown ⇒ hard error, typo guard);
    /// it lowers identically to the typed `[<name>] enabled = true` block on every
    /// language. The thin user surface that replaces the per-axis typed blocks (now
    /// deprecated). Absent ⇒ empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// phase-556 W13 -- `node_interfaces = "stock" | "none" | [<axis>, ...]`, the switch every
    /// image without its own falls back to. Read only through
    /// [`SystemToml::capability_enabled`], which applies it with
    /// `nros_orchestration_ir::node_interfaces::effective_features`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_interfaces: Option<nros_orchestration_ir::node_interfaces::NodeInterfaces>,
    /// phase-530 W2 (Ruling R29) -- `entities = "defaults"`: the census
    /// opt-out for a program with no `[[component]]` to write it on; or
    /// `entities = "census"` (user ruling 2026-12-02): the opt-in that sizes
    /// a HOST image's owned entry by its census. `leaf_system` reads the same
    /// key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<SystemEntities>,
}

impl SystemHeader {
    /// `[system] rmw` when it names a backend. Absent and `rmw = ""` both
    /// read as "not stated" (the empty spelling predates the field being
    /// optional).
    #[must_use]
    pub fn stated_rmw(&self) -> Option<&str> {
        self.rmw.as_deref().filter(|r| !r.is_empty())
    }
}

/// `[system] entities`: the words a system table takes, or the empty list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SystemEntitiesSpelling", into = "SystemEntitiesSpelling")]
pub enum SystemEntities {
    /// The crate defaults, written down (Ruling R29).
    Defaults,
    /// `entities = []`: the image's program registers no ROS entity at all,
    /// so every count is zero by statement, and no census is taken. Only an
    /// OWNED entry in a bringup with no `[[component]]` can say it; a
    /// component that creates nothing writes `entities = []` on its own row.
    // GitHub #7847.
    None,
    /// User ruling 2026-12-02 -- a host image whose program is the bringup's
    /// OWNED entry, and whose bringup declares no `[[component]]`, is sized by
    /// that entry's census (issue 2433's road), as a cross image is. Without
    /// it a host image is the census's producer and is sized only by what its
    /// bringup declares (issue 2904). A cross image's owned entry is counted
    /// by its census either way.
    Census,
}

/// How `[system] entities` is written: a word, or a list (which must be
/// empty there).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum SystemEntitiesSpelling {
    Word(SystemEntitiesWord),
    List(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SystemEntitiesWord {
    Defaults,
    Census,
}

impl TryFrom<SystemEntitiesSpelling> for SystemEntities {
    type Error = String;
    fn try_from(s: SystemEntitiesSpelling) -> Result<Self, String> {
        match s {
            SystemEntitiesSpelling::Word(SystemEntitiesWord::Defaults) => Ok(Self::Defaults),
            SystemEntitiesSpelling::Word(SystemEntitiesWord::Census) => Ok(Self::Census),
            SystemEntitiesSpelling::List(l) if l.is_empty() => Ok(Self::None),
            SystemEntitiesSpelling::List(_) => Err(
                "`[system] entities` takes \"defaults\", \"census\" or the empty list `[]` \
                 (the program registers no ROS entity); a list of entities goes on the \
                 `[[component]]` that creates them"
                    .to_string(),
            ),
        }
    }
}

impl From<SystemEntities> for SystemEntitiesSpelling {
    fn from(e: SystemEntities) -> Self {
        match e {
            SystemEntities::Defaults => Self::Word(SystemEntitiesWord::Defaults),
            SystemEntities::Census => Self::Word(SystemEntitiesWord::Census),
            SystemEntities::None => Self::List(Vec::new()),
        }
    }
}

impl SystemHeader {
    /// phase-304 W2 (RFC-0056) — resolve the declared `[system].ros_edition`
    /// into a [`RosEdition`]. Absent ⇒ `Humble` (the default). An unknown string
    /// is a HARD error (typo guard), never a silent fallback to humble — a wrong
    /// edition silently bakes the wrong type hash / keyexpr format.
    pub fn ros_edition(&self) -> eyre::Result<rosidl_codegen::RosEdition> {
        match &self.ros_edition {
            // phase-405 W3 — derived, not a second literal.
            None => Ok(rosidl_codegen::RosEdition::default()),
            Some(s) => rosidl_codegen::RosEdition::parse(s).ok_or_else(|| {
                eyre::eyre!(
                    "[system].ros_edition = '{s}' is not a known ROS edition \
                     (humble | iron | jazzy)"
                )
            }),
        }
    }
}

/// `[[component]] entities` -- an authored list, or where the list comes from
/// instead (issue 1556).
///
/// Untagged: a TOML array is [`Self::Declared`], the string `"census"` or
/// `"defaults"` is [`Self::Source`]. Any other string is refused by [`EntitySource`]'s own
/// variant set, so a typo is a parse error rather than a silent "declared".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ComponentEntitiesSpec {
    /// The `EntityDecl::parse` rows a person wrote.
    Declared(Vec<String>),
    /// Not authored: read from somewhere the build produces.
    Source(EntitySource),
}

/// Where an unauthored `entities` comes from (issue 1556).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntitySource {
    /// The leaf's own census: its program, built for the host and run with
    /// `$NROS_CENSUS_OUT` (`nros ws entity-census take --leaf`).
    Census,
    /// RFC-0120 D4 (phase-530 W2) -- the crate defaults, written down: the
    /// opt-out of the census a C/C++ leaf gets when it states nothing.
    Defaults,
}

/// `[[component]]` row.
///
/// `Eq` is deliberately absent: `params` holds `toml::Value`, which is only
/// `PartialEq` (floats). Nothing needs `Eq` here — the parent `SystemToml` is
/// `PartialEq` too — and a parameter's value type is worth more than a trait
/// no caller uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemComponentEntry {
    pub pkg: String,
    pub class: String,
    pub name: String,
    /// Phase 273 (RFC-0047 W2) — callback-group → sched task assignment for this component,
    /// keyed by the code-declared group name. Deployment policy (workspace-owned),
    /// replacing the package manifest's `callback_groups` sched task binding (now
    /// refused at parse). A group with no entry runs on the default sched task. Empty ⇒
    /// a cmake component's `CALLBACK_GROUPS` keyword, if any, at the default sched task
    /// (`sched_task_resolver::collect_callback_groups`).
    ///
    /// Phase 536 W3 (rlm v0.3.11): the key is `group_tasks`; the pre-rename
    /// `group_tiers` is refused naming it ([`Self::retired_group_tiers`]).
    #[serde(
        default,
        rename = "group_tasks",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub group_tasks: BTreeMap<String, String>,
    /// `group_tiers`, refused since rlm v0.3.11 (see
    /// [`SystemToml::retired_tiers`]).
    #[serde(
        default,
        rename = "group_tiers",
        deserialize_with = "refuse_retired_group_tiers",
        skip_serializing
    )]
    pub retired_group_tiers: RetiredTable,
    /// phase-330 W4 — deployment-time parameter values for this component's
    /// node, equivalent to an inline `<param>` in the launch file.
    ///
    /// nano-ros does not consume these directly: the RESOLVER projects them
    /// onto `structure.nodes` (`apply_params_to_nodes`, rlm v0.1.1). They are
    /// declared here so this parser, which denies unknown fields, does not
    /// reject a bringup that uses them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, toml::Value>,
    /// phase-330 W4 — parameter FILE contents for this component's node, same
    /// shape as a `<param from=…>` launch entry. Resolver-consumed, as `params`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params_files: Vec<String>,
    /// RFC-0098 D8 (phase-445 W3) — the entities this component creates, in
    /// `EntityDecl::parse` grammar (`"publisher:std_msgs/msg/String:/chatter"`,
    /// `"timer"`, `"sub*2"`), for a board whose component cannot be host-probed
    /// (issue 1265 retired the esp32-c3 / mps2 cases by making their node libs
    /// host-buildable; what still declares is listed in issues 1556 and 1603).
    /// Cross-checked against the probe wherever the probe runs
    /// (`leaf_entity_env::reconcile`).
    ///
    /// `None` = not declared (the probe is the source); `Some([])` = declared to
    /// create nothing. It REPLACED `[package.metadata.nros.component] entities`,
    /// whose manifest fallback phase-445 W5 deleted and whose struct field
    /// phase-454 W9 retired — so this is now the ONLY declaration surface, not
    /// the preferred one of two. The resolver's own `[[component]]` reader is
    /// lenient, so this key costs it nothing.
    ///
    /// Issue 1556 -- or the word `"census"`: this component's entities are what
    /// the leaf's own program CREATES, observed by running it on the host
    /// (`nros ws entity-census take --leaf <dir>`), and no list is authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<ComponentEntitiesSpec>,
    /// Issue 1278 (phase-445 W3b) — the component's dispatch strategy,
    /// `"inline"` | `"deferred"` | `"from_isr"` (phase-216 A.5), replacing
    /// `[package.metadata.nros.node] dispatch`. Its reader is `nros check`'s
    /// framework × dispatch lint (`check_workspace::read_node_dispatch_strategy`),
    /// through `nros_orchestration_ir::leaf_system`. `None` = the trait default
    /// (`Inline`), exactly as an absent manifest key was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<String>,
    /// Issue 2019 -- the stack this component's callbacks need, in bytes. A
    /// level's derived stack is its largest member's plus the port's worker
    /// frame (`NROS_LEVEL_STACK_BYTES(member)`), so stating it here tightens
    /// (or widens) the level the component lands on. `None` = the port's
    /// per-callback default. Carried to the entry in the nano-ros overlay
    /// (`nros.toml`, `[component.<name>] stack_bytes`); an authored sched task
    /// `stack_bytes` still overrides the derivation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_bytes: Option<u32>,
}

/// `[host.<name>]` — a machine (issue 0951). Re-exported, not redeclared: the
/// schema has one definition, upstream (the lesson issue 0293 recorded when a
/// redeclared deploy block drifted from rlm's). phase-486 W8 retired
/// `[deploy.*]` and with it the `DeployTarget` re-export of rlm's `DeployBlock`.
pub use ros_launch_manifest_model::system_config::HostBlock as HostTarget;

pub use super::image::ImageBlock;

/// `[[domain]]` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDomainEntry {
    pub name: String,
    pub rmw: String,
    #[serde(default)]
    pub id: u32,
    /// phase-267 (xrce variant) — explicit locator for this domain's session.
    /// Required for agent-based backends (xrce: the Micro-XRCE-DDS Agent address,
    /// e.g. `udp/127.0.0.1:8888`) which can't be discovered by DDS domain id. For
    /// DDS/multicast backends (cyclonedds) it stays `None` (domain-discovered).
    #[serde(default)]
    pub locator: Option<String>,
    /// RFC-0109 D6 (phase-514 W3b) — this domain's RMW file (layer 2, the
    /// middleware's own language), relative to the `system.toml`. Exclusive
    /// with [`Self::locator`]: the file is the session's wiring. An image may
    /// override it (`[image.<id>] rmw_config = { <name> = "<file>" }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
}

/// `[[bridge]]` row.
///
/// phase-267 W1c — a bridge forwards declared `topics` (by name; `nros sync`
/// resolves each to its `type_name` + `type_hash` from the publishing
/// component's metadata, so the user never writes the opaque RIHS hash). Empty
/// `topics` ⇒ forward every declared topic (resolve-from-interfaces). Direction
/// is `from`→`to`; `bidirectional` adds the reverse relay (echo-suppressed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemBridgeEntry {
    pub name: String,
    pub from: String,
    pub to: String,
    /// Forwarded topic NAMES (e.g. `["/chatter"]`). Empty ⇒ forward all declared
    /// topics. Types/hashes are resolved by `nros sync`, not written here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<String>,
    /// `true` ⇒ also relay `to`→`from` (echo-suppressed). Default one-way.
    #[serde(default, skip_serializing_if = "is_false")]
    pub bidirectional: bool,
}

/// serde `skip_serializing_if` helper — omit a `false` flag so a one-way bridge
/// round-trips byte-identically to a pre-W1c `[[bridge]]`.
fn is_false(b: &bool) -> bool {
    !*b
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// Issue 1766 -- the leaf road's axis table (`nros_orchestration_ir::
    /// leaf_capabilities`, which a Form-1 `nros::main!()` reads) and the
    /// lowering registry the workspace road reads are the SAME set of axes,
    /// lowering to the same `nros` feature, in both directions; and every
    /// `compiled_flag` the macro asserts is the `nros::__macro_support` const
    /// that reports exactly that feature.
    #[test]
    fn leaf_capability_axes_match_the_capability_registry() {
        use cargo_nano_ros::capability_resolver::CAPABILITIES;
        use nros_orchestration_ir::leaf_capabilities::LEAF_CAPABILITY_AXES;

        // A backend-only axis (issue 2423) has no `nros` half, so no leaf
        // `nros::main!()` axis to match.
        let registry: Vec<(&str, &str)> = CAPABILITIES
            .iter()
            .filter_map(|c| Some((c.declared, c.nros_feature?)))
            .collect();
        let leaf: Vec<(&str, &str)> = LEAF_CAPABILITY_AXES
            .iter()
            .map(|a| (a.declared, a.nros_feature))
            .collect();
        for r in &registry {
            assert!(
                leaf.contains(r),
                "registry axis {r:?} missing from LEAF_CAPABILITY_AXES"
            );
        }
        for l in &leaf {
            assert!(
                registry.contains(l),
                "leaf axis {l:?} is not in CAPABILITIES"
            );
        }

        let nros_lib =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../api/nros/src/lib.rs");
        let src = std::fs::read_to_string(&nros_lib).expect("read nros/src/lib.rs");
        for a in LEAF_CAPABILITY_AXES {
            let decl = format!(
                "pub const {}: bool = cfg!(feature = \"{}\");",
                a.compiled_flag, a.nros_feature
            );
            assert!(
                src.contains(&decl),
                "{}: `__macro_support` must declare `{decl}`",
                nros_lib.display()
            );
        }
    }

    /// phase-536 W3 -- the strict reader refuses rlm v0.3.11's retired keys
    /// as rlm does, naming the new key and `nros configure --migrate` (one case per
    /// key); the new spelling reads.
    #[test]
    fn the_retired_tiers_keys_are_refused_naming_tasks_and_migrate() {
        use super::SystemToml;
        let head = "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n";
        let tiers = format!("{head}[tiers.mrm]\nspin_period = \"1ms\"\n");
        let e = toml::from_str::<SystemToml>(&tiers)
            .unwrap_err()
            .to_string();
        assert!(e.contains("`[tiers]` is retired"), "{e}");
        assert!(e.contains("`[tasks.<name>]`"), "{e}");
        assert!(e.contains("nros configure --migrate"), "{e}");

        let group = format!(
            "{head}[[component]]\npkg = \"p\"\nclass = \"p::C\"\nname = \"n\"\n\
             group_tiers = {{ main = \"mrm\" }}\n[tasks.mrm]\n"
        );
        let e = toml::from_str::<SystemToml>(&group)
            .unwrap_err()
            .to_string();
        assert!(e.contains("`[[component]] group_tiers` is retired"), "{e}");
        assert!(e.contains("`group_tasks`"), "{e}");
        assert!(e.contains("nros configure --migrate"), "{e}");

        // Negative control: the same file in the new spelling reads.
        let ok = group.replace("group_tiers", "group_tasks");
        let sys = toml::from_str::<SystemToml>(&ok).expect("the new spelling reads");
        assert_eq!(sys.sched_tasks.keys().collect::<Vec<_>>(), ["mrm"]);
        assert_eq!(sys.components[0].group_tasks["main"], "mrm");
    }

    /// phase-463 W4 -- `[census] on_missing` / `on_stale`, the two policy keys
    /// a configure reads, and the landing default when neither is written.
    #[test]
    fn the_census_policy_keys_default_to_refuse_and_reject_a_third_word() {
        use super::{CensusPolicy, SystemCensus, SystemToml};

        let silent: SystemToml =
            toml::from_str("[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n[census]\n")
                .expect("an empty [census] parses");
        let census = silent.census.expect("[census] is present");
        assert_eq!(
            census.on_missing,
            CensusPolicy::Refuse,
            "issue 1419: `refuse` is the default once unattended builds take the census first"
        );
        assert_eq!(census.on_stale, CensusPolicy::Refuse);
        // And with no `[census]` table at all -- the shape every in-tree
        // bringup has -- which is what `check_census` falls back to.
        assert_eq!(SystemCensus::default().on_missing, CensusPolicy::Refuse);
        assert_eq!(SystemCensus::default().on_stale, CensusPolicy::Refuse);

        let opted_out: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n[census]\non_missing = \"warn\"\n",
        )
        .expect("warn still parses");
        assert!(
            !opted_out.census.expect("[census]").on_missing.refuses(),
            "`warn` is the explicit opt-out"
        );

        let strict: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n[census]\non_missing = \"warn\"\non_stale = \"refuse\"\n",
        )
        .expect("both keys parse");
        let census = strict.census.expect("[census] is present");
        assert!(!census.on_missing.refuses());
        assert!(
            census.on_stale.refuses(),
            "a system may refuse a census that would be BELIEVED while tolerating none at all"
        );
        assert_eq!(census.on_stale.tag(), "refuse");

        // No third value. `ignore` would be a way to keep a stale census and
        // say nothing, which is the state issue 1419 is about.
        let err = toml::from_str::<SystemToml>("[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n[census]\non_stale = \"ignore\"\n")
            .expect_err("`ignore` is not a policy")
            .to_string();
        assert!(err.contains("on_stale") || err.contains("ignore"), "{err}");
    }

    /// Issue 1556 -- `[[component]] entities` is a list, or the word
    /// `"census"`, and nothing else: the typed schema `nros sync` reads every
    /// `system.toml` through must accept the opt-in and refuse a typo.
    #[test]
    fn component_entities_is_a_list_or_the_census_opt_in() {
        let doc = |entities: &str| {
            format!(
                "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\n[[component]]\n\
                 pkg = \"p\"\nclass = \"p::C\"\nname = \"c\"\nentities = {entities}\n"
            )
        };
        let parsed = toml::from_str::<SystemToml>(&doc("\"census\"")).expect("the opt-in parses");
        assert_eq!(
            parsed.components[0].entities,
            Some(ComponentEntitiesSpec::Source(EntitySource::Census))
        );
        let parsed = toml::from_str::<SystemToml>(&doc("[\"timer\"]")).expect("a list parses");
        assert_eq!(
            parsed.components[0].entities,
            Some(ComponentEntitiesSpec::Declared(vec!["timer".into()]))
        );
        let parsed =
            toml::from_str::<SystemToml>(&doc("\"defaults\"")).expect("the opt-out parses");
        assert_eq!(
            parsed.components[0].entities,
            Some(ComponentEntitiesSpec::Source(EntitySource::Defaults))
        );
        toml::from_str::<SystemToml>(&doc("\"timer\""))
            .expect_err("a bare string other than `census`/`defaults` is neither shape");
    }

    use super::*;

    /// RFC-0136 D2 -- `[image_alternatives]` validation, each refusal with its
    /// exact text; a valid table yields one group per member.
    #[test]
    fn image_alternatives_are_validated_with_exact_refusals() {
        let sys = |table: &str| {
            toml::from_str::<SystemToml>(&format!(
                "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                 [image.a]\nboard = \"x\"\n[image.b]\nboard = \"x\"\n\
                 [image.c]\nboard = \"x\"\n\n[image_alternatives]\n{table}"
            ))
            .unwrap()
        };
        let ok = sys("g = [\"a\", \"b\"]\n");
        ok.validate_image_alternatives().unwrap();
        let groups = ok.image_alternative_groups();
        assert_eq!(groups.get("a").map(String::as_str), Some("g"));
        assert_eq!(groups.get("b").map(String::as_str), Some("g"));
        assert!(!groups.contains_key("c"));

        let err = |table: &str| sys(table).validate_image_alternatives().unwrap_err();
        assert_eq!(
            err("g = [\"a\", \"zz\"]\n"),
            "[image_alternatives] `g` names image `zz`, which no `[image.zz]` declares"
        );
        assert_eq!(
            err("g1 = [\"a\", \"b\"]\ng2 = [\"a\", \"c\"]\n"),
            "image `a` is in two `[image_alternatives]` groups, `g1` and `g2`; an image has \
             one set of alternatives -- merge the groups"
        );
        assert_eq!(
            err("g = [\"a\"]\n"),
            "[image_alternatives] `g` lists 1 image(s); a group needs two or more"
        );
        assert_eq!(
            err("g = []\n"),
            "[image_alternatives] `g` lists 0 image(s); a group needs two or more"
        );
        assert_eq!(
            err("g = [\"a\", \"b\", \"a\"]\n"),
            "[image_alternatives] `g` lists image `a` twice"
        );
        // Absent: nothing to check.
        toml::from_str::<SystemToml>("[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n")
            .unwrap()
            .validate_image_alternatives()
            .unwrap();
    }

    /// phase-304 W2 — `[system].ros_edition` resolves to a `RosEdition`; absent
    /// ⇒ humble; an unknown string is a HARD error (typo guard).
    #[test]
    fn ros_edition_resolves_with_humble_default_and_typo_guard() {
        use rosidl_codegen::RosEdition;
        let hdr = |ed: &str| {
            toml::from_str::<SystemHeader>(&format!(
                "name = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\nros_edition = \"{ed}\"\n"
            ))
            .unwrap()
        };
        assert_eq!(hdr("jazzy").ros_edition().unwrap(), RosEdition::Jazzy);
        assert_eq!(hdr("Iron").ros_edition().unwrap(), RosEdition::Iron);
        // Absent → humble default.
        let bare: SystemHeader =
            toml::from_str("name = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n").unwrap();
        assert_eq!(bare.ros_edition().unwrap(), RosEdition::Humble);
        // Unknown → loud error, never a silent humble fallback.
        let err = hdr("foxy").ros_edition().unwrap_err().to_string();
        assert!(err.contains("not a known ROS edition"), "got: {err}");
    }

    // RFC-0146 D1/D2.
    /// `[image.<id>.test]` belongs to its image: read,
    /// not inherited by another image, checked with the other per-image
    /// tables, and refused in `[image_defaults]`.
    #[test]
    fn an_image_test_table_is_per_image_and_refused_in_the_defaults() {
        let head = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n";
        let s: SystemToml = toml::from_str(&format!(
            "{head}[image_defaults]\nrmw = \"zenoh\"\n\
             [image.a]\nboard = \"linux\"\n[image.a.test]\nexpect = [\"Publishing:\"]\n\
             [image.b]\nboard = \"linux\"\n"
        ))
        .unwrap();
        s.validate_image_networks().unwrap();
        let a = s.image_for("a").unwrap().test.expect("a's test");
        assert_eq!(a.expect, ["Publishing:"]);
        assert_eq!(s.image_for("b").unwrap().test, None);

        let e = toml::from_str::<SystemToml>(&format!(
            "{head}[image_defaults.test]\nexpect = [\"x\"]\n[image.a]\nboard = \"linux\"\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(
            e.contains("[image_defaults.test]") && e.contains("[image.<id>.test]"),
            "{e}"
        );

        let s: SystemToml = toml::from_str(&format!(
            "{head}[image.a]\nboard = \"linux\"\n[image.a.test]\nforbid = [\"x\"]\n"
        ))
        .unwrap();
        let e = s.validate_image_networks().unwrap_err();
        assert!(
            e.contains("[image.a.test]") && e.contains("could never fail"),
            "{e}"
        );
    }

    /// Issue 1305 — an image's edition: `[image.<id>]` > `[image_defaults]` >
    /// `[system]` > humble, RFC-0031's ladder; a typo at any rung is a HARD
    /// error naming the table it is in.
    #[test]
    fn image_ros_edition_follows_the_rmw_ladder() {
        use rosidl_codegen::RosEdition;
        let sys = |text: &str| -> SystemToml { toml::from_str(text).unwrap() };
        let head = "[system]\nname = \"t\"\nrmw = \"zenoh\"\ndomain_id = 0\n";
        // Nothing stated anywhere: humble.
        let bare = sys(&format!("{head}[image.a]\nboard = \"linux\"\n"));
        assert_eq!(
            bare.image_ros_edition(Some("a")).unwrap(),
            RosEdition::Humble
        );
        // System only.
        let s = sys(&format!(
            "{head}ros_edition = \"iron\"\n[image.a]\nboard = \"linux\"\n"
        ));
        assert_eq!(s.image_ros_edition(Some("a")).unwrap(), RosEdition::Iron);
        // Defaults over system; the image over both.
        let s = sys(&format!(
            "{head}ros_edition = \"iron\"\n[image_defaults]\nros_edition = \"jazzy\"\n\
             [image.a]\nboard = \"linux\"\n\
             [image.b]\nboard = \"linux\"\nros_edition = \"humble\"\n"
        ));
        assert_eq!(s.image_ros_edition(Some("a")).unwrap(), RosEdition::Jazzy);
        assert_eq!(s.image_ros_edition(Some("b")).unwrap(), RosEdition::Humble);
        // No image (a hand-written entry), or an undeclared id: the system's.
        assert_eq!(s.image_ros_edition(None).unwrap(), RosEdition::Iron);
        assert_eq!(s.image_ros_edition(Some("zz")).unwrap(), RosEdition::Iron);
        // A typo is refused, naming where it was written.
        let t = sys(&format!(
            "{head}[image.a]\nboard = \"linux\"\nros_edition = \"jazy\"\n"
        ));
        let e = t.image_ros_edition(Some("a")).unwrap_err().to_string();
        assert!(e.contains("[image.a]") && e.contains("jazy"), "{e}");
        let t = sys(&format!(
            "{head}[image_defaults]\nros_edition = \"foxy\"\n[image.a]\nboard = \"linux\"\n"
        ));
        let e = t.image_ros_edition(Some("a")).unwrap_err().to_string();
        assert!(e.contains("[image_defaults]") && e.contains("foxy"), "{e}");
    }

    /// phase-267 W1c/C3a — a node declares its published topics+types in
    /// `[package.metadata.nros.node]`; the planner reads them pre-build to
    /// resolve a bridge's topic names.
    #[test]
    fn node_metadata_parses_publishes_and_subscribes() {
        let raw = r#"
[node]
class = "talker_pkg::Talker"
name = "talker"
[[node.publishes]]
topic = "/chatter"
type = "std_msgs/Int32"
[[node.subscribes]]
topic = "/cmd"
type = "std_msgs/Bool"
"#;
        let m: PackageMetadataNros = toml::from_str(raw).expect("parse node metadata");
        let node = m.node.expect("node table");
        assert_eq!(node.publishes.len(), 1);
        assert_eq!(node.publishes[0].topic, "/chatter");
        assert_eq!(node.publishes[0].type_name, "std_msgs/Int32");
        assert_eq!(node.subscribes[0].topic, "/cmd");
        assert_eq!(node.subscribes[0].type_name, "std_msgs/Bool");

        // Back-compat: a node WITHOUT publishes/subscribes still parses.
        let plain: PackageMetadataNros =
            toml::from_str("[node]\nclass=\"p::T\"\nname=\"t\"\n").expect("plain node");
        assert!(plain.node.unwrap().publishes.is_empty());
    }

    /// Round-trip a `[workspace.metadata.nros]` golden through parse +
    /// serialize + reparse and compare structs.
    #[test]
    fn workspace_metadata_round_trip() {
        let raw = r#"
default_system = "demo_bringup"
rmw_override = "cyclonedds"
"#;
        let v1: WorkspaceMetadataNros = toml::from_str(raw).expect("parse golden");
        assert_eq!(v1.default_system.as_deref(), Some("demo_bringup"));
        assert_eq!(v1.rmw_override.as_deref(), Some("cyclonedds"));

        let reserialized = toml::to_string(&v1).expect("serialize");
        let v2: WorkspaceMetadataNros = toml::from_str(&reserialized).expect("reparse");
        assert_eq!(v1, v2);
    }

    /// Minimal workspace-metadata table (only `default_system`) parses; the
    /// optional `rmw_override` defaults to `None`.
    #[test]
    fn workspace_metadata_minimal_parses() {
        let raw = r#"default_system = "demo_bringup""#;
        let v: WorkspaceMetadataNros = toml::from_str(raw).expect("parse");
        assert_eq!(v.default_system.as_deref(), Some("demo_bringup"));
        assert!(v.rmw_override.is_none());
    }

    /// Empty workspace-metadata is also valid (workspace may declare the
    /// table without populating it yet).
    #[test]
    fn workspace_metadata_empty_parses() {
        let v: WorkspaceMetadataNros = toml::from_str("").expect("parse empty");
        assert_eq!(v, WorkspaceMetadataNros::default());
    }

    /// `[package.metadata.nros.component]` single-shape round-trip.
    #[test]
    fn package_metadata_single_component_round_trip() {
        let raw = r#"
[component]
default_namespace = "/demo"

[component.parameters]
rate_hz = 10
greeting = "hello"

[[component.remaps]]
from = "chatter"
to = "topic/chatter"
"#;
        let v1: PackageMetadataNros = toml::from_str(raw).expect("parse");
        v1.validate().expect("single-shape is valid");
        let component = v1.component.as_ref().expect("component present");
        assert_eq!(component.default_namespace.as_deref(), Some("/demo"));
        assert_eq!(component.parameters.len(), 2);
        assert_eq!(component.remaps.len(), 1);
        assert_eq!(component.remaps[0].from, "chatter");
        assert_eq!(component.remaps[0].to, "topic/chatter");
        assert!(v1.components.is_empty());

        let reserialized = toml::to_string(&v1).expect("serialize");
        let v2: PackageMetadataNros = toml::from_str(&reserialized).expect("reparse");
        assert_eq!(v1, v2);
    }

    /// `[package.metadata.nros.components.<Name>]` multi-shape round-trip.
    #[test]
    fn package_metadata_multi_component_round_trip() {
        let raw = r#"
[components.Talker]
default_namespace = "/demo"

[components.Talker.parameters]
rate_hz = 10

[components.Listener]
default_namespace = "/demo"
"#;
        let v1: PackageMetadataNros = toml::from_str(raw).expect("parse");
        v1.validate().expect("multi-shape is valid");
        assert!(v1.component.is_none());
        assert_eq!(v1.components.len(), 2);
        // BTreeMap ⇒ keys are sorted.
        let names: Vec<&str> = v1.components.keys().map(String::as_str).collect();
        assert_eq!(names, ["Listener", "Talker"]);

        let reserialized = toml::to_string(&v1).expect("serialize");
        let v2: PackageMetadataNros = toml::from_str(&reserialized).expect("reparse");
        assert_eq!(v1, v2);
    }

    /// Declaring both `component` and `components` is a hard error (loader
    /// must call `validate`).
    #[test]
    fn package_metadata_rejects_both_shapes() {
        let raw = r#"
[component]
default_namespace = "/a"

[components.Other]
default_namespace = "/b"
"#;
        let v: PackageMetadataNros = toml::from_str(raw).expect("parse");
        let err = v.validate().expect_err("conflicting shapes must error");
        assert!(
            err.contains("component"),
            "diagnostic mentions field: {err}"
        );
    }

    /// `deny_unknown_fields` rejects typos on the component table.
    #[test]
    fn rejects_unknown_field_in_strict_mode() {
        let raw = r#"
[component]
default_namespace = "/demo"
unknown_typo = true
"#;
        let err =
            toml::from_str::<PackageMetadataNros>(raw).expect_err("unknown field must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("unknown_typo") || msg.contains("unknown field"),
            "diagnostic should name the typo: {msg}"
        );
    }

    /// Same strictness for the workspace table.
    #[test]
    fn rejects_unknown_field_on_workspace_metadata() {
        let raw = r#"
default_system = "demo_bringup"
not_a_field = 42
"#;
        let err = toml::from_str::<WorkspaceMetadataNros>(raw)
            .expect_err("unknown field must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("not_a_field") || msg.contains("unknown field"),
            "diagnostic: {msg}"
        );
    }

    /// Phase 212.B.4 — extended `[package.metadata.ament]` carries
    /// `description` / `maintainer = { name, email }` / `license` /
    /// `buildtool_depend` alongside the dependency lists.
    #[test]
    fn parses_ament_metadata_basic() {
        let raw = r#"
description = "A talker that publishes std_msgs/String at 10 Hz."
license = "Apache-2.0"
maintainer = { name = "Ada Lovelace", email = "ada@example.com" }
buildtool_depend = ["ament_cargo"]
exec_depend = ["std_msgs", "rcl_interfaces"]
build_depend = ["std_msgs"]
test_depend = []
"#;
        let v: PackageMetadataAment = toml::from_str(raw).expect("parse");
        assert_eq!(
            v.description.as_deref(),
            Some("A talker that publishes std_msgs/String at 10 Hz.")
        );
        assert_eq!(v.license.as_deref(), Some("Apache-2.0"));
        let m = v.maintainer.as_ref().expect("maintainer present");
        assert_eq!(m.name, "Ada Lovelace");
        assert_eq!(m.email, "ada@example.com");
        assert_eq!(v.buildtool_depend, vec!["ament_cargo"]);
        assert_eq!(v.exec_depend, vec!["std_msgs", "rcl_interfaces"]);
        assert_eq!(v.build_depend, vec!["std_msgs"]);
        assert!(v.test_depend.is_empty());

        // Round-trip cleanly.
        let reser = toml::to_string(&v).expect("ser");
        let v2: PackageMetadataAment = toml::from_str(&reser).expect("reparse");
        assert_eq!(v, v2);
    }

    /// `deny_unknown_fields` rejects typos on the extended ament table.
    #[test]
    fn rejects_unknown_field_in_ament_metadata() {
        let raw = r#"
description = "x"
license = "Apache-2.0"
not_a_field = true
"#;
        let err = toml::from_str::<PackageMetadataAment>(raw)
            .expect_err("unknown field must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("not_a_field") || msg.contains("unknown field"),
            "diagnostic: {msg}"
        );
    }

    /// `maintainer = { name, email }` is strict: a stray
    /// `affiliation = …` field fails at parse time.
    #[test]
    fn rejects_unknown_field_in_ament_maintainer() {
        let raw = r#"
maintainer = { name = "Ada", email = "a@b.c", affiliation = "ACME" }
"#;
        let err = toml::from_str::<PackageMetadataAment>(raw)
            .expect_err("unknown field on maintainer must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("affiliation") || msg.contains("unknown field"),
            "diagnostic: {msg}"
        );
    }

    /// Phase 212.L.7 — `[workspace.metadata.nros] default_system = "..."`
    /// + `rmw_override` + `domain_id_override` round-trips.
    #[test]
    fn loads_workspace_metadata_default_system() {
        let raw = r#"
default_system = "demo_bringup"
rmw_override = "cyclonedds"
domain_id_override = 7
"#;
        let v: WorkspaceMetadataNros = toml::from_str(raw).expect("parse");
        assert_eq!(v.default_system.as_deref(), Some("demo_bringup"));
        assert_eq!(v.rmw_override.as_deref(), Some("cyclonedds"));
        assert_eq!(v.domain_id_override, Some(7));

        let reser = toml::to_string(&v).expect("ser");
        let v2: WorkspaceMetadataNros = toml::from_str(&reser).expect("reparse");
        assert_eq!(v, v2);
    }

    /// `[package.metadata.ament]` round-trip (legacy fields only).
    #[test]
    fn ament_metadata_round_trip() {
        let raw = r#"
build_depend = ["rosidl_default_generators"]
exec_depend = ["rosidl_default_runtime", "std_msgs"]
test_depend = ["ament_lint_auto"]
build_type = "ament_cargo"
"#;
        let v1: PackageMetadataAment = toml::from_str(raw).expect("parse");
        assert_eq!(v1.build_depend, vec!["rosidl_default_generators"]);
        assert_eq!(v1.exec_depend, vec!["rosidl_default_runtime", "std_msgs"]);
        assert_eq!(v1.test_depend, vec!["ament_lint_auto"]);
        assert_eq!(v1.build_type.as_deref(), Some("ament_cargo"));

        let reserialized = toml::to_string(&v1).expect("serialize");
        let v2: PackageMetadataAment = toml::from_str(&reserialized).expect("reparse");
        assert_eq!(v1, v2);
    }

    /// Minimal `[package.metadata.ament]` (only `exec_depend`) parses.
    #[test]
    fn ament_metadata_minimal_parses() {
        let raw = r#"exec_depend = ["std_msgs"]"#;
        let v: PackageMetadataAment = toml::from_str(raw).expect("parse");
        assert_eq!(v.exec_depend, vec!["std_msgs"]);
        assert!(v.build_depend.is_empty());
        assert!(v.test_depend.is_empty());
        assert!(v.build_type.is_none());
    }

    /// Full `<bringup>/system.toml` golden round-trip.
    #[test]
    fn system_toml_round_trip() {
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0
locator = "tcp/127.0.0.1:7447"

[[component]]
pkg = "talker_pkg"
class = "talker_pkg::TalkerNode"
name = "talker"

[[component]]
pkg = "listener_pkg"
class = "listener_pkg::ListenerNode"
name = "listener"

[host.native]
launch = "launch/system.launch.xml"

[image.mps2-an385-baremetal]
board = "mps2-an385"

[[domain]]
name = "default"
rmw = "zenoh"
id = 0

[[bridge]]
name = "cyclone_to_zenoh"
from = "cyclone:default"
to = "zenoh:default"
"#;
        let v1: SystemToml = toml::from_str(raw).expect("parse system.toml");
        assert_eq!(v1.system.name, "demo");
        assert_eq!(v1.system.rmw.as_deref(), Some("zenoh"));
        assert_eq!(v1.system.domain_id, 0);
        assert_eq!(v1.system.locator.as_deref(), Some("tcp/127.0.0.1:7447"));
        assert_eq!(v1.components.len(), 2);
        assert_eq!(v1.components[0].name, "talker");
        assert_eq!(v1.components[1].name, "listener");
        let native = v1.host.get("native").expect("native host present");
        assert_eq!(native.launch.as_deref(), Some("launch/system.launch.xml"));
        let qemu = v1
            .image
            .get("mps2-an385-baremetal")
            .expect("qemu image present");
        assert_eq!(qemu.board.as_deref(), Some("mps2-an385"));
        assert_eq!(v1.domains.len(), 1);
        assert_eq!(v1.bridges.len(), 1);

        let reserialized = toml::to_string(&v1).expect("serialize");
        let v2: SystemToml = toml::from_str(&reserialized).expect("reparse");
        assert_eq!(v1, v2);
    }

    /// Phase 255 Wave 5 — `bridged_rmws` returns the union of the system default
    /// plus every cross-RMW `[[bridge]]` endpoint's RMW (the `<rmw>:<domain>`
    /// prefix, or a bare `[[domain]]` name resolved to its rmw). No bridges ⇒
    /// just the default (single-RMW, byte-identical build).
    #[test]
    fn bridged_rmws_unions_bridge_endpoints() {
        // `<rmw>:<domain>` selectors — the prefix is the RMW.
        let prefixed: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [[domain]]\nname=\"default\"\nrmw=\"zenoh\"\nid=0\n\
             [[bridge]]\nname=\"b\"\nfrom=\"cyclonedds:default\"\nto=\"zenoh:default\"\n",
        )
        .unwrap();
        assert_eq!(prefixed.bridged_rmws(), vec!["zenoh", "cyclonedds"]);

        // Bare endpoint names resolve through `[[domain]]`.
        let by_domain: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [[domain]]\nname=\"cloud\"\nrmw=\"cyclonedds\"\nid=1\n\
             [[bridge]]\nname=\"b\"\nfrom=\"cloud\"\nto=\"local\"\n",
        )
        .unwrap();
        // `cloud` → cyclonedds; `local` is undeclared → skipped.
        assert_eq!(by_domain.bridged_rmws(), vec!["zenoh", "cyclonedds"]);

        // No bridges ⇒ just the system default.
        let plain: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"xrce\"\ndomain_id=0\n").unwrap();
        assert_eq!(plain.bridged_rmws(), vec!["xrce"]);
    }

    /// Phase 254 — the `[safety]` capability axis parses as a typed
    /// `system.toml` table, with defaults + round-trip. Absent ⇒ `None`
    /// (byte-identical to pre-254). Its `[param_services]` twin is refused
    /// since phase-486 W8 (`retired_tables_are_refused_by_name` below).
    #[test]
    fn parses_system_toml_capability_axes() {
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[safety]
crc = false
"#;
        let v: SystemToml = toml::from_str(raw).expect("parse system.toml with capabilities");
        let safety = v.safety.as_ref().expect("[safety] present");
        assert!(safety.enabled, "enabled defaults true");
        assert!(!safety.crc, "crc = false round-trips");

        // Round-trip.
        let v2: SystemToml =
            toml::from_str(&toml::to_string(&v).expect("serialize")).expect("reparse");
        assert_eq!(v, v2);

        // Absent → None.
        let bare: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n").expect("bare");
        assert!(bare.safety.is_none());

        // enabled = false opts out.
        let off: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n[safety]\nenabled=false\n",
        )
        .expect("parse");
        assert!(!off.safety.as_ref().unwrap().enabled);
    }

    /// phase-486 W8 — `[deploy.*]` and `[param_services]` are refused BY NAME by
    /// the strict schema, with the replacement in the message — never serde's
    /// generic "unknown field", and never a silent drop. A retired table never
    /// round-trips back out either (`skip_serializing`).
    #[test]
    fn retired_tables_are_refused_by_name() {
        let head = "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n";
        for (body, key, names) in [
            (
                "[deploy.native]\nkind=\"self\"\n",
                "deploy",
                "[host.<name>]",
            ),
            ("[deploy.fw]\nboard=\"zephyr\"\n", "deploy", "[image.<id>]"),
            (
                "[param_services]\n",
                "param_services",
                "features = [\"param_services\"]",
            ),
            (
                "[param_services]\nenabled = false\n",
                "param_services",
                "features =",
            ),
        ] {
            let e = toml::from_str::<SystemToml>(&format!("{head}{body}"))
                .expect_err(body)
                .to_string();
            assert!(e.contains(&format!("`[{key}]` is retired")), "{e}");
            assert!(e.contains(names), "{e}");
            assert!(!e.contains("unknown field"), "named, not generic: {e}");
        }
        let ok: SystemToml = toml::from_str(head).expect("absent parses");
        let out = toml::to_string(&ok).expect("serialize");
        assert!(
            !out.contains("deploy") && !out.contains("param_services"),
            "{out}"
        );
    }

    /// Phase 255 — `resolved_rmw` applies the RFC-0031 precedence:
    /// `--rmw` > `[image.<t>].rmw` > `[system].rmw` > `zenoh`.
    #[test]
    fn system_entities_takes_defaults_and_census() {
        let parse = |word: &str| {
            toml::from_str::<SystemToml>(&format!(
                "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\nentities = \"{word}\"\n"
            ))
        };
        assert_eq!(
            parse("defaults").unwrap().system.entities,
            Some(SystemEntities::Defaults)
        );
        assert_eq!(
            parse("census").unwrap().system.entities,
            Some(SystemEntities::Census)
        );
        assert!(parse("everything").is_err());
        // GitHub #7847 -- the empty list states no entity; a non-empty one
        // belongs on a component.
        let list = |items: &str| {
            toml::from_str::<SystemToml>(&format!(
                "[system]\nname = \"s\"\nrmw = \"local\"\ndomain_id = 0\nentities = [{items}]\n"
            ))
        };
        let none = list("").unwrap();
        assert_eq!(none.system.entities, Some(SystemEntities::None));
        assert!(toml::to_string(&none).unwrap().contains("entities = []"));
        let err = list("\"timer\"").unwrap_err().to_string();
        assert!(err.contains("[[component]]"), "{err}");
    }

    #[test]
    fn resolved_rmw_precedence_ladder() {
        let sys: SystemToml = toml::from_str(
            r#"
[system]
name = "d"
rmw = "zenoh"
domain_id = 0

[image.linux]
board = "linux"
rmw = "cyclonedds"

[image.qemu]
board = "mps2-an385-baremetal"
"#,
        )
        .unwrap();

        // CLI flag wins over everything.
        assert_eq!(sys.resolved_rmw(Some("linux"), Some("xrce")), "xrce");
        // [image.<t>].rmw overrides [system].rmw — issue 0938: `nros build`
        // and `codegen-system` read the same rung.
        assert_eq!(sys.resolved_rmw(Some("linux"), None), "cyclonedds");
        // And `[image_defaults]` is the base, exactly as `facade::image_rmw`
        // merges it — one answer for `nros build` and `nros plan`.
        let defaults: SystemToml = toml::from_str(
            r#"
[system]
name = "d"
rmw = "zenoh"
domain_id = 0

[image_defaults]
rmw = "cyclonedds"

[image.gw]
board = "linux"
"#,
        )
        .unwrap();
        assert_eq!(defaults.resolved_rmw(Some("gw"), None), "cyclonedds");
        // image without rmw → falls to [system].rmw.
        assert_eq!(sys.resolved_rmw(Some("qemu"), None), "zenoh");
        // unknown / no target → [system].rmw.
        assert_eq!(sys.resolved_rmw(Some("nope"), None), "zenoh");
        assert_eq!(sys.resolved_rmw(None, None), "zenoh");

        // Empty [system].rmw → the built-in "zenoh" default.
        let bare: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"\"\ndomain_id=0\n").unwrap();
        assert_eq!(bare.resolved_rmw(None, None), "zenoh");
    }

    // GitHub #7693 -- `[system] rmw` is a default: a system whose every
    // image states `rmw` parses without it, and only an image left with no
    // backend at all is refused, by name.
    #[test]
    fn system_rmw_is_optional_when_every_image_states_one() {
        let parse = |body: &str| -> SystemToml {
            toml::from_str(&format!("[system]\nname = \"s\"\ndomain_id = 0\n{body}"))
                .expect("parses without [system] rmw")
        };

        // Every image states its own: no refusal, each keeps its backend.
        let split = parse(
            "[image.a]\nboard = \"linux\"\nrmw = \"zenoh\"\n\
             [image.b]\nboard = \"linux\"\nrmw = \"cyclonedds\"\n",
        );
        assert_eq!(split.system.rmw, None);
        assert_eq!(split.rmw_for_image("a").unwrap(), "zenoh");
        assert_eq!(split.rmw_for_image("b").unwrap(), "cyclonedds");
        assert_eq!(split.resolved_rmw(Some("b"), None), "cyclonedds");
        // The images disagree, so there is no one system backend.
        assert_eq!(split.system_or_common_rmw(), None);

        // One backend on every image is the system's backend too.
        let same = parse("[image.spike]\nboard = \"linux\"\nrmw = \"xrce\"\n");
        assert_eq!(same.system_or_common_rmw().as_deref(), Some("xrce"));
        assert_eq!(same.resolved_rmw(None, None), "xrce");

        // `[image_defaults] rmw` states it for an image that does not.
        let defaults = parse("[image_defaults]\nrmw = \"zenoh\"\n[image.a]\nboard = \"linux\"\n");
        assert_eq!(defaults.rmw_for_image("a").unwrap(), "zenoh");

        // An image with no backend and no system default: refused, by name.
        let gap = parse(
            "[image.a]\nboard = \"linux\"\nrmw = \"zenoh\"\n\
             [image.lonely]\nboard = \"linux\"\n",
        );
        let e = gap.rmw_for_image("lonely").unwrap_err();
        assert!(
            e.contains("image `lonely`")
                && e.contains("[image.lonely]")
                && e.contains("[system] rmw"),
            "{e}"
        );
        assert!(
            gap.rmw_for_image("a").is_ok(),
            "the image that states one builds"
        );

        // A system default covers that image.
        let covered = parse("[image.lonely]\nboard = \"linux\"\n");
        let mut covered = covered;
        covered.system.rmw = Some("cyclonedds".to_string());
        assert_eq!(covered.rmw_for_image("lonely").unwrap(), "cyclonedds");

        // `rmw = ""` reads as not stated, as it always did.
        let empty: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"\"\ndomain_id = 0\n[image.a]\nboard = \"linux\"\n",
        )
        .unwrap();
        assert!(empty.rmw_for_image("a").is_err());
    }

    /// phase-421 W4 — `resolved_serdes` mirrors `resolved_rmw`'s ladder:
    /// `--serdes` > `[image.<t>].serdes` (over `[image_defaults]`) >
    /// `[system].serdes` > `cdr`.
    #[test]
    fn resolved_serdes_precedence_ladder() {
        let sys: SystemToml = toml::from_str(
            r#"
[system]
name = "d"
rmw = "zenoh"
domain_id = 0
serdes = "uorb"

[image.gw]
board = "linux"
serdes = "flatbuf"

[image.plain]
board = "linux"
"#,
        )
        .unwrap();

        assert_eq!(sys.resolved_serdes(Some("gw"), Some("cdr")), "cdr");
        assert_eq!(sys.resolved_serdes(Some("gw"), None), "flatbuf");
        assert_eq!(sys.resolved_serdes(Some("plain"), None), "uorb");
        assert_eq!(sys.resolved_serdes(Some("nope"), None), "uorb");
        assert_eq!(sys.resolved_serdes(None, None), "uorb");

        // `[image_defaults]` is the base, exactly as it is for rmw.
        let defaults: SystemToml = toml::from_str(
            r#"
[system]
name = "d"
rmw = "zenoh"
domain_id = 0

[image_defaults]
serdes = "flatbuf"

[image.gw]
board = "linux"
"#,
        )
        .unwrap();
        assert_eq!(defaults.resolved_serdes(Some("gw"), None), "flatbuf");
    }

    /// A system.toml that never mentions a serialization format must resolve to
    /// CDR — RFC-0088's rule that declaring nothing changes nothing.
    #[test]
    fn a_system_declaring_no_serdes_is_cdr_everywhere() {
        let bare: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n[image.gw]\nboard=\"linux\"\n",
        )
        .unwrap();
        assert_eq!(bare.resolved_serdes(None, None), "cdr");
        assert_eq!(bare.resolved_serdes(Some("gw"), None), "cdr");
        // And the answer is a name the resolver can actually lower.
        assert!(
            cargo_nano_ros::serdes_resolver::resolve_serdes(&bare.resolved_serdes(None, None))
                .is_ok(),
            "the default must be a provider this checkout ships"
        );
    }

    /// Phase 256 / issue 0951 — `resolve_image`: `--image` → the sole image
    /// `default_images` picks → `None`.
    #[test]
    fn resolve_image_precedence() {
        // CLI flag wins.
        let two: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             default_images=[\"linux\"]\n\
             [image.linux]\nboard=\"linux\"\n[image.qemu]\nboard=\"linux\"\n",
        )
        .unwrap();
        assert_eq!(two.resolve_image(Some("qemu")).as_deref(), Some("qemu"));
        // No flag → the one image `default_images` names.
        assert_eq!(two.resolve_image(None).as_deref(), Some("linux"));

        // `default_images` naming SEVERAL is not an answer to "which one".
        // A bringup that builds three images has no single "the" target, and
        // picking a member arbitrarily would resolve the whole workspace
        // against it.
        let many: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             default_images=[\"a\",\"b\"]\n\
             [image.a]\nboard=\"linux\"\n[image.b]\nboard=\"linux\"\n",
        )
        .unwrap();
        assert_eq!(many.resolve_image(None), None);

        // `[system].default_target` is RETIRED — it named the deploy era's
        // concept. The field still parses (deleting it from a
        // `deny_unknown_fields` struct would be a hard error for an
        // out-of-tree user), but it decides nothing, and the warning is what
        // says so.
        let retired: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\ndefault_target=\"a\"\n\
             [image.a]\nboard=\"linux\"\n[image.b]\nboard=\"linux\"\n",
        )
        .unwrap();
        assert_eq!(retired.resolve_image(None), None, "it must not decide");
        let w = retired
            .deprecated_default_target_warning()
            .expect("set, so warned");
        assert!(w.contains("default_images"), "{w}");
        assert!(
            toml::from_str::<SystemToml>("[system]\nname=\"d\"\nrmw=\"z\"\ndomain_id=0\n")
                .unwrap()
                .deprecated_default_target_warning()
                .is_none(),
            "unset must not warn"
        );

        // A host is a machine, not a build: it never answers "which image".
        let host_only: SystemToml =
            toml::from_str("[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n[host.only]\n")
                .unwrap();
        assert_eq!(host_only.resolve_image(None), None);

        // Issue 0951 — the sole IMAGE resolves, so a workspace with one image
        // has a target. Without this rung the plan quietly falls back to the
        // x86_64 / native / debug defaults.
        let sole_image: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [image.firmware]\nboard=\"mps2-an385-freertos\"\n",
        )
        .unwrap();
        assert_eq!(sole_image.resolve_image(None).as_deref(), Some("firmware"));

        // Two images are ambiguous.
        let two_images: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [image.a]\nboard=\"linux\"\n[image.b]\nboard=\"linux\"\n",
        )
        .unwrap();
        assert_eq!(two_images.resolve_image(None), None);
    }

    #[test]
    fn a_compact_image_drops_the_stock_rosout_but_not_a_named_one() {
        let sys = |extra: &str| -> SystemToml {
            toml::from_str(&format!(
                "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n{extra}\
                 [image.a]\nboard=\"linux\"\n[image.a.knobs.log]\nformat=\"compact\"\n\
                 [image.b]\nboard=\"linux\"\n"
            ))
            .unwrap()
        };
        let s = sys("");
        let a = s.with_image_features(Some("a"));
        assert_eq!(a.effective_features(), vec!["param_services", "sim_time"]);
        assert!(!a.capability_enabled("rosout"));
        assert!(a.capability_enabled("param_services"));
        assert!(
            s.with_image_features(Some("b"))
                .capability_enabled("rosout")
        );
        let named = sys("features=[\"rosout\"]\n");
        assert!(
            named
                .with_image_features(Some("a"))
                .capability_enabled("rosout")
        );
    }

    /// `image_for` folds `[image_defaults]` under the block. Forgetting the
    /// base is a silent wrong answer — the field reads `None` and the caller
    /// falls through to a default the author already overrode workspace-wide.
    #[test]
    fn image_for_folds_the_defaults_table() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\n\
             [image_defaults]\nrmw=\"cyclonedds\"\nprofile=\"release\"\n\
             [image.a]\nboard=\"linux\"\n\
             [image.b]\nboard=\"linux\"\nprofile=\"debug\"\n",
        )
        .unwrap();
        let a = sys.image_for("a").expect("declared");
        assert_eq!(a.rmw.as_deref(), Some("cyclonedds"), "inherited");
        assert_eq!(a.profile.as_deref(), Some("release"), "inherited");
        let b = sys.image_for("b").expect("declared");
        assert_eq!(b.profile.as_deref(), Some("debug"), "the block wins");
        assert_eq!(b.rmw.as_deref(), Some("cyclonedds"), "still inherited");
        assert!(sys.image_for("nope").is_none());
    }

    /// Issue 0951 — `domain_id` / `locator` come from the `[host.*]` the image
    /// is bound to. The deprecation lint has told users to move them there
    /// since the `[deploy.*]` retirement began, and nothing read them there:
    /// following the advice silently baked the `[system]` default instead.
    #[test]
    fn runtime_values_resolve_through_the_bound_host() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=1\nlocator=\"tcp/sys:7447\"\n\
             [host.robot1]\ndomain_id=7\nlocator=\"tcp/r1:7447\"\n\
             [host.robot2]\n\
             [image.linux_robot1]\nboard=\"linux\"\nargs={ host = \"robot1\" }\n\
             [image.linux_robot2]\nboard=\"linux\"\nargs={ host = \"robot2\" }\n\
             [image.plain]\nboard=\"linux\"\n",
        )
        .unwrap();

        // The image names its machine through `args`; the machine states the
        // runtime facts.
        assert_eq!(sys.resolved_domain_id(Some("linux_robot1")), 7);
        assert_eq!(
            sys.resolved_locator(Some("linux_robot1")).as_deref(),
            Some("tcp/r1:7447")
        );
        // A host that overrides nothing falls to `[system]` — not to the other
        // host's values.
        assert_eq!(sys.resolved_domain_id(Some("linux_robot2")), 1);
        assert_eq!(
            sys.resolved_locator(Some("linux_robot2")).as_deref(),
            Some("tcp/sys:7447")
        );
        // An image bound to no host is a system-level answer.
        assert_eq!(sys.resolved_domain_id(Some("plain")), 1);
        assert_eq!(sys.resolved_domain_id(None), 1);
    }

    /// The binding is matched by VALUE, so the launch argument may be called
    /// anything. Hardcoding `host` would silently place nothing for a workspace
    /// that spells it `machine`.
    #[test]
    fn the_binding_argument_may_be_named_anything() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=1\n\
             [host.robot1]\ndomain_id=7\n\
             [image.a]\nboard=\"linux\"\nargs={ machine = \"robot1\" }\n",
        )
        .unwrap();
        assert_eq!(sys.resolved_domain_id(Some("a")), 7);
    }

    /// Two arguments naming two different hosts is not a question this can
    /// answer, and picking the first would depend on map order.
    #[test]
    fn two_bound_hosts_are_refused_rather_than_guessed() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=1\n\
             [host.a]\ndomain_id=7\n[host.b]\ndomain_id=9\n\
             [image.i]\nboard=\"linux\"\nargs={ x = \"a\", y = \"b\" }\n",
        )
        .unwrap();
        assert!(sys.host_for_image("i").is_none());
        assert_eq!(sys.resolved_domain_id(Some("i")), 1, "falls to [system]");
    }

    /// Phase 256 Wave 8 — a target's session overrides the `[system]`
    /// defaults; absent → the system value. The override was
    /// `[deploy.<t>].domain_id`/`.locator`; since phase-486 W8 it is the
    /// `[host.*]` the image binds.
    #[test]
    fn resolved_domain_and_locator_honour_the_host_override() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname=\"d\"\nrmw=\"zenoh\"\ndomain_id=0\nlocator=\"tcp/sys:7447\"\n\
             [host.robot]\ndomain_id=7\nlocator=\"tcp/robot:7450\"\n\
             [image.robot]\nboard=\"linux\"\nargs={ host = \"robot\" }\n\
             [image.linux]\nboard=\"linux\"\n",
        )
        .unwrap();

        // robot overrides both.
        assert_eq!(sys.resolved_domain_id(Some("robot")), 7);
        assert_eq!(
            sys.resolved_locator(Some("robot")).as_deref(),
            Some("tcp/robot:7450")
        );
        // linux overrides neither → [system] defaults.
        assert_eq!(sys.resolved_domain_id(Some("linux")), 0);
        assert_eq!(
            sys.resolved_locator(Some("linux")).as_deref(),
            Some("tcp/sys:7447")
        );
        // no target → [system] defaults.
        assert_eq!(sys.resolved_domain_id(None), 0);
    }

    /// Minimal `<bringup>/system.toml` — only `[system]` + one
    /// `[[component]]`, optional sections absent.
    #[test]
    fn system_toml_minimal_parses() {
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "talker_pkg"
class = "talker_pkg::TalkerNode"
name = "talker"
"#;
        let v: SystemToml = toml::from_str(raw).expect("parse minimal");
        assert_eq!(v.system.name, "demo");
        assert!(v.system.locator.is_none());
        assert_eq!(v.components.len(), 1);
        assert!(v.domains.is_empty());
        assert!(v.bridges.is_empty());
        // Phase 228.A — sched task surface defaults empty (backward compat).
        assert!(v.sched_tasks.is_empty());
        assert!(v.node_overrides.is_empty());
    }

    #[test]
    fn system_toml_parses_sched_tasks_and_overrides() {
        // Phase 228.A (RFC-0015 §4.2) — sched task + override schema.
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0

[[component]]
pkg = "ctrl_pkg"
class = "ctrl_pkg::Control"
name = "control_node"

[tasks.high]
spin_period = "1000us"
[tasks.high.freertos]
priority = 5
stack_bytes = 8192
[tasks.high.zephyr]
priority = -1
[tasks.high.posix]
priority = 80
sched_class = "SCHED_FIFO"

[tasks.low.freertos]
priority = 1

[[node_overrides]]
name = "control_node"
callback_groups = [{ id = "telemetry", task = "low" }]
"#;
        let v: SystemToml = toml::from_str(raw).expect("parse sched task schema");

        let high = v.sched_tasks.get("high").expect("high sched task");
        assert_eq!(high.spin_period_us, Some(1000));
        assert_eq!(high.freertos.as_ref().unwrap().priority, 5);
        assert_eq!(high.freertos.as_ref().unwrap().stack_bytes, Some(8192));
        assert_eq!(high.zephyr.as_ref().unwrap().priority, -1);
        assert_eq!(
            high.posix.as_ref().unwrap().sched_class.as_deref(),
            Some("SCHED_FIFO")
        );
        assert_eq!(
            v.sched_tasks
                .get("low")
                .unwrap()
                .freertos
                .as_ref()
                .unwrap()
                .priority,
            1
        );

        let ov = &v.node_overrides[0];
        assert_eq!(ov.name, "control_node");
        assert_eq!(ov.callback_groups[0].sched_task, "low");

        // Round-trips through serde.
        let s = toml::to_string(&v).expect("serialize");
        let v2: SystemToml = toml::from_str(&s).expect("reparse");
        assert_eq!(v, v2);
    }

    // -----------------------------------------------------------------
    // Phase 212.L — class / name / application / deploy schema additions
    // -----------------------------------------------------------------

    /// `[package.metadata.nros.component]` round-trip carries the new
    /// `class` + `name` fields.
    #[test]
    fn loads_component_with_class_and_name() {
        let raw = r#"
[component]
class = "alpha_pkg::Node"
name = "alpha"
default_namespace = "/demo"

[component.parameters]
rate_hz = 5
"#;
        let v: PackageMetadataNros = toml::from_str(raw).expect("parse");
        v.validate().expect("single-shape ok");
        let c = v.component.as_ref().expect("component present");
        assert_eq!(c.class.as_deref(), Some("alpha_pkg::Node"));
        assert_eq!(c.name.as_deref(), Some("alpha"));
        assert_eq!(c.default_namespace.as_deref(), Some("/demo"));
        assert_eq!(c.parameters.len(), 1);

        // Round-trip.
        let reser = toml::to_string(&v).expect("ser");
        let v2: PackageMetadataNros = toml::from_str(&reser).expect("reparse");
        assert_eq!(v, v2);
    }

    /// `[package.metadata.nros.application]` accepts a `deploy = […]`
    /// allow-list and an optional `name`.
    #[test]
    fn loads_application_with_deploy_targets() {
        let raw = r#"
[application]
name = "demo_app"
deploy = ["linux", "mps2-an385-baremetal"]
"#;
        let v: PackageMetadataNros = toml::from_str(raw).expect("parse");
        v.validate().expect("application-shape ok");
        let app = v.application.as_ref().expect("application present");
        assert_eq!(app.name.as_deref(), Some("demo_app"));
        assert_eq!(app.deploy, vec!["linux", "mps2-an385-baremetal"]);
        assert!(v.component.is_none());
        assert!(v.components.is_empty());

        let reser = toml::to_string(&v).expect("ser");
        let v2: PackageMetadataNros = toml::from_str(&reser).expect("reparse");
        assert_eq!(v, v2);
    }

    /// phase-531 W7 step 1 — a node package's `[deploy.<target>]` table is
    /// refused BY NAME, naming the bringup `[image.<id>]` that replaces it.
    #[test]
    fn a_manifest_deploy_table_is_refused_by_name() {
        let raw = r#"
[component]
class = "alpha_pkg::Node"
name = "alpha"

[deploy.native]
board = "linux"
rmw = "zenoh"
"#;
        let err = toml::from_str::<PackageMetadataNros>(raw)
            .expect_err("a retired deploy table must not parse");
        let s = err.to_string();
        assert!(s.contains("RETIRED") && s.contains("[image.<id>]"), "{s}");
        assert!(!s.contains("unknown field"), "{s}");
    }

    /// `deny_unknown_fields` rejects typos on `[component]` w/ the new
    /// `class` + `name` siblings.
    #[test]
    fn rejects_unknown_field_in_component() {
        let raw = r#"
[component]
class = "alpha_pkg::Node"
name = "alpha"
bogus = true
"#;
        let err =
            toml::from_str::<PackageMetadataNros>(raw).expect_err("unknown field must reject");
        let s = err.to_string();
        assert!(s.contains("bogus") || s.contains("unknown field"), "{s}");
    }

    /// RFC-0047 — the retired manifest `callback_groups` tier binding is
    /// refused BY NAME in every shape a node table can take, and the refusal
    /// spells the `group_tasks` line that replaces it. Removing the
    /// `deserialize_with` makes this fail twice over: the key would either
    /// parse silently (field kept) or reach serde's generic "unknown field".
    #[test]
    fn a_manifest_callback_groups_binding_is_refused_naming_group_tiers() {
        for table in ["node", "component", "nodes.A", "components.A"] {
            let raw = format!(
                "[{table}]\nclass = \"ctrl_pkg::Control\"\n\
                 callback_groups = [{{ id = \"ctrl\", tier = \"high\" }}, \
                 {{ id = \"telem\", tier = \"low\" }}]\n"
            );
            let err = toml::from_str::<PackageMetadataNros>(&raw)
                .expect_err("a retired binding must not parse");
            let s = err.to_string();
            assert!(
                s.contains("RETIRED") && s.contains("nothing reads it any more"),
                "{table}: {s}"
            );
            assert!(
                s.contains("[[component]]")
                    && s.contains("group_tasks = { ctrl = \"high\", telem = \"low\" }"),
                "{table}: the refusal must spell the replacement: {s}"
            );
            assert!(!s.contains("unknown field"), "{table}: {s}");
        }
    }

    /// A value that is not `{ id, tier }` rows is refused all the same, with
    /// a template in place of the binding it could not read.
    #[test]
    fn a_malformed_manifest_callback_groups_is_still_refused_by_name() {
        let raw = "[node]\ncallback_groups = \"ctrl\"\n";
        let err = toml::from_str::<PackageMetadataNros>(raw).expect_err("must not parse");
        let s = err.to_string();
        assert!(
            s.contains("RETIRED") && s.contains("group_tasks = { <id> = \"<task>\" }"),
            "{s}"
        );
    }

    /// `deny_unknown_fields` on `[application]`.
    #[test]
    fn rejects_unknown_field_in_application() {
        let raw = r#"
[application]
deploy = ["linux"]
oops = 1
"#;
        let err = toml::from_str::<PackageMetadataNros>(raw)
            .expect_err("unknown field on application must reject");
        let s = err.to_string();
        assert!(s.contains("oops") || s.contains("unknown field"), "{s}");
    }

    #[test]
    fn rejects_component_and_application_in_same_pkg() {
        let raw = r#"
[component]
class = "alpha_pkg::Node"
name = "alpha"

[application]
deploy = ["linux"]
"#;
        let v: PackageMetadataNros = toml::from_str(raw).expect("parse");
        let err = v.validate().expect_err("mutex must trip");
        assert!(
            err.contains("application") || err.contains("component"),
            "{err}"
        );
    }

    /// `[system].default_launch` is accepted by `SystemHeader` per
    /// docs/system-toml-schema-v0.1.md §3.1 (resolves the 2026-06-03 §11.3
    /// design lock — F.4 §12 known gap #1).
    #[test]
    fn parses_system_toml_with_default_launch() {
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0
default_launch = "talker_only.launch.xml"

[[component]]
pkg = "talker_pkg"
class = "talker_pkg::TalkerNode"
name = "talker"
"#;
        let v: SystemToml = toml::from_str(raw).expect("parse with default_launch");
        assert_eq!(
            v.system.default_launch.as_deref(),
            Some("talker_only.launch.xml")
        );
        // Absence keeps the field None — resolver supplies the literal
        // "system.launch.xml" fallback.
        let raw_minimal = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0
"#;
        let v_min: SystemToml = toml::from_str(raw_minimal).expect("parse minimal");
        assert!(v_min.system.default_launch.is_none());
    }

    /// Phase 212.M-F.17 — synthesis subset round-trip. The α-bridge in
    /// `workspace.rs::synthetic_metadata_artifacts` reads `class` /
    /// `name` / `default_namespace` out of `[component]` and the
    /// `[components.<Name>]` table-of-tables, then mints fresh JSON for
    /// the planner. Lock in the shape of those reads here so a future
    /// schema tweak that drops one of them surfaces at the cargo
    /// metadata schema boundary (closest to the user-facing TOML)
    /// instead of as a planner-level mystery.
    #[test]
    fn synthesis_subset_round_trip_single_and_multi() {
        // Single-shape `[component]` carrying every M-F.17 field.
        let raw_single = r#"
[component]
class = "talker_pkg::Talker"
name = "talker"
default_namespace = "/demo"
"#;
        let v: PackageMetadataNros = toml::from_str(raw_single).expect("parse single");
        v.validate().expect("single-shape valid");
        let c = v.component.as_ref().expect("component present");
        assert_eq!(c.class.as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(c.name.as_deref(), Some("talker"));
        assert_eq!(c.default_namespace.as_deref(), Some("/demo"));

        // Multi-shape `[components.<Name>]` — same subset on a per-entry
        // basis. Bridge uses `<Name>` as the component-name fallback
        // when `metadata.name` is absent on the entry.
        let raw_multi = r#"
[components.Talker]
class = "talker_pkg::Talker"
default_namespace = "/demo"

[components.Listener]
class = "listener_pkg::Listener"
"#;
        let v: PackageMetadataNros = toml::from_str(raw_multi).expect("parse multi");
        v.validate().expect("multi-shape valid");
        assert_eq!(v.components.len(), 2);
        let talker = v.components.get("Talker").expect("Talker entry");
        assert_eq!(talker.class.as_deref(), Some("talker_pkg::Talker"));
        assert_eq!(talker.default_namespace.as_deref(), Some("/demo"));
        // Multi-shape entries inherit their component name from the
        // table key when `metadata.name` is absent — the bridge layer
        // checks both, but the schema records only what's authored.
        assert!(talker.name.is_none());

        // Round-trip the multi-shape so a schema edit that breaks
        // serialisation of one of the synth subset fields fails here.
        let reser = toml::to_string(&v).expect("ser");
        let v2: PackageMetadataNros = toml::from_str(&reser).expect("reparse");
        assert_eq!(v, v2);
    }

    /// `deny_unknown_fields` on `[system]` catches typos at the bringup
    /// surface.
    /// RFC-0109 D4/D6 (phase-514 W4) — the workspace road reads `system.toml`
    /// through this schema, so it must hold the same network rules the leaf
    /// road's `leaf_system` holds: the address and its networks come from the
    /// board network file `os_config` names and are checked there, and the
    /// spellings they replaced are refused naming the new home.
    #[test]
    fn system_toml_networks_and_image_addresses_follow_rfc_0109() {
        let head = "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n";
        let dir = std::env::temp_dir().join(format!("nros-schema-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("lab.toml"),
            "[eth0]\nnetwork = \"lab\"\nhost = 20\n\
             [network.lab]\nsubnet = \"192.168.50.0/24\"\ngateway = \"192.168.50.1\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("gw.toml"),
            "[eth0]\nnetwork = \"qemu\"\nhost = 2\n",
        )
        .unwrap();
        let mut ok = toml::from_str::<SystemToml>(&format!(
            "{head}[image.a]\nboard = \"mps2-an385-baremetal\"\nos_config = [\"lab.toml\"]\n\
             [image.a.run]\nnic = {{ bridge = \"qemu-br\" }}\n"
        ))
        .expect("an image naming a board network file parses");
        ok.fold_os_config(&dir).unwrap();
        assert_eq!(
            ok.image["a"].networks["lab"].gateway.as_deref(),
            Some("192.168.50.1")
        );
        assert!(ok.image["a"].run.nic.is_some());
        ok.validate_image_networks()
            .expect("the address is in the lab subnet");

        let mut off = toml::from_str::<SystemToml>(&format!(
            "{head}[image.a]\nboard = \"b\"\nos_config = [\"gw.toml\"]\n"
        ))
        .unwrap();
        off.fold_os_config(&dir).unwrap();
        assert!(
            off.validate_image_networks()
                .unwrap_err()
                .contains("gateway")
        );

        for (body, want) in [
            (
                "[network.lab]\nsubnet = \"10.0.2.0/24\"\n",
                "`[network]` is retired (board network files",
            ),
            ("[[transport]]\nname = \"t\"\n", "`[transport]` is retired"),
            (
                "[image.a]\nboard = \"b\"\nnet = { eth0 = { host = 20 } }\n",
                "`[image.<id>] net` is retired",
            ),
            (
                "[image.a]\nboard = \"b\"\n[image.a.run]\nnic = \"tap\"\n",
                "the bare value is \"slirp\"",
            ),
            (
                "[image.a]\nboard = \"b\"\nip = \"10.0.2.50\"\n",
                "which is retired",
            ),
            (
                "[image_defaults]\nnetmask = \"255.255.255.0\"\n",
                "which is retired",
            ),
        ] {
            let parsed = toml::from_str::<SystemToml>(&format!("{head}{body}"));
            let e = match parsed {
                Err(e) => e.to_string(),
                Ok(s) => s.validate_image_networks().unwrap_err(),
            };
            assert!(e.contains(want), "{body}\n-> {e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// phase-529 W1 (RFC-0118 D4/D5) — the workspace road reads
    /// `[image.<id>.flash]` / `[image.<id>.console]` into the same typed tables
    /// the leaf road does, and refuses what the leaf road refuses.
    #[test]
    fn system_toml_image_flash_and_console_are_typed_and_checked() {
        let head = "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
                    [image.a]\nboard = \"nucleo-f767zi-zephyr\"\n";
        let ok = toml::from_str::<SystemToml>(&format!(
            "{head}[image.a.flash]\ncommand = \"pyocd flash -t stm32f767zi {{hex}}\"\n\
             prepare = [{{ say = \"Set BOOT0 to 1\", wait_for = \"usb:0483:df11\" }}]\n\
             [image.a.console]\nkind = \"serial\"\nbaud = 921600\n"
        ))
        .expect("parses");
        ok.validate_image_networks().expect("valid");
        let img = &ok.image["a"];
        assert!(img.flash.as_ref().unwrap().command.is_some());
        assert_eq!(img.console.as_ref().unwrap().baud, Some(921600));
        for (body, want) in [
            (
                "[image.a.flash]\nmethod = \"w\"\ncommand = \"x {hex}\"\n",
                "alternatives",
            ),
            (
                "[image.a.flash]\ncommand = \"x {kernel}\"\n",
                "unknown placeholder",
            ),
            (
                "[image.a.flash]\nprepare = [{ wait_for = \"gpio:1\" }]\n",
                "unknown event kind",
            ),
            (
                "[image.a.console]\nkind = \"rtt\"\nbaud = 9600\n",
                "serial console",
            ),
            ("[image.a.console]\nspeed = 9600\n", "unknown field"),
        ] {
            let e = match toml::from_str::<SystemToml>(&format!("{head}{body}")) {
                Err(e) => e.to_string(),
                Ok(s) => s.validate_image_networks().unwrap_err(),
            };
            assert!(e.contains(want), "{body}\n-> {e}");
        }
    }

    #[test]
    fn system_toml_rejects_unknown_field() {
        let raw = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0
mystery_knob = "no"
"#;
        let err = toml::from_str::<SystemToml>(raw)
            .expect_err("unknown field on [system] must be rejected");
        let msg = err.to_string();
        assert!(
            msg.contains("mystery_knob") || msg.contains("unknown field"),
            "diagnostic: {msg}"
        );
    }
}

#[cfg(test)]
mod wcet_authoring_tests {
    use super::*;

    fn parse(toml_src: &str) -> SystemToml {
        toml::from_str(toml_src).expect("system.toml must parse")
    }

    const HEADER: &str = r#"
[system]
name = "demo"
rmw = "zenoh"
domain_id = 0
"#;

    fn with_profile(extra: &str) -> String {
        format!(
            r#"{HEADER}
[wcet.profiles.stm32f4-168mhz-release]
cpu = "cortex-m4f"
clock_hz = 168000000
profile = "release"
measured_at_commit = "a1b2c3d4e5f6"
counter_valid = true
source = "nros.wcet.measurements/1"
margin_percent = 20.0

[wcet.profiles.stm32f4-168mhz-release.boundaries]
"/perception/on_scan" = {{ min_observed_cycles = 41120, max_observed_cycles = 68940, iterations = 1000 }}
{extra}
"#
        )
    }

    /// The section parses at all — `SystemToml` carries `deny_unknown_fields`,
    /// so before this field existed a `[wcet]` block was a hard parse error and
    /// the authoring path could not exist.
    #[test]
    fn a_wcet_section_parses_and_resolves_for_the_selecting_target() {
        let sys = parse(&with_profile(
            "\n[wcet.select]\nflash-stm32f4-disco = \"stm32f4-168mhz-release\"",
        ));
        let profile = sys
            .wcet_profile_for("flash-stm32f4-disco")
            .expect("valid selection")
            .expect("a profile is selected");
        assert_eq!(profile.cpu, "cortex-m4f");
        // 68_940 * 1.20 = 82_728 cycles at 168 MHz
        let ms = profile.exec_ms("/perception/on_scan").expect("convertible");
        assert!((ms - 0.492_428_571).abs() < 1e-6, "got {ms}");
    }

    /// A target nobody selected for gets nothing, silently. Absent is the
    /// default and must not be an error.
    #[test]
    fn a_target_with_no_selection_gets_no_bounds_and_no_error() {
        let sys = parse(&with_profile(
            "\n[wcet.select]\nflash-stm32f4-disco = \"stm32f4-168mhz-release\"",
        ));
        assert_eq!(sys.wcet_profile_for("native").unwrap(), None);
    }

    #[test]
    fn no_wcet_section_at_all_is_not_an_error() {
        let sys = parse(HEADER);
        assert_eq!(sys.wcet_profile_for("native").unwrap(), None);
    }

    /// The failure this resolver exists for: a typo must NOT read as "this
    /// board has no measurements".
    #[test]
    fn a_selection_naming_an_unknown_profile_is_a_hard_error() {
        let sys = parse(&with_profile(
            "\n[wcet.select]\nflash-stm32f4-disco = \"stm32f4-168mhz-relase\"",
        ));
        match sys.wcet_profile_for("flash-stm32f4-disco") {
            Err(WcetSelectionError::UnknownProfile { target, profile }) => {
                assert_eq!(target, "flash-stm32f4-disco");
                assert_eq!(profile, "stm32f4-168mhz-relase");
            }
            other => panic!("a typo must be an error, got {other:?}"),
        }
    }

    /// A profile that exists and cannot be believed stops the build rather than
    /// evaporating into `None`.
    #[test]
    fn a_selected_profile_that_fails_validation_is_a_hard_error() {
        let src = with_profile("\n[wcet.select]\nflash-stm32f4-disco = \"stm32f4-168mhz-release\"")
            .replace("counter_valid = true", "counter_valid = false");
        let sys = parse(&src);
        match sys.wcet_profile_for("flash-stm32f4-disco") {
            Err(WcetSelectionError::InvalidProfile { errors, .. }) => {
                assert!(errors.contains(&WcetError::CounterNotValid), "{errors:?}");
            }
            other => panic!("an unbelievable profile must be an error, got {other:?}"),
        }
    }

    fn with_host_profile(select: &str) -> String {
        format!(
            r#"{HEADER}
[wcet.profiles.host-x86_64-release]
cpu = "x86_64"
clock_hz = 0
profile = "release"
measured_at_commit = "a1b2c3d4e5f6"
counter_valid = true
source = "nros.wcet.measurements/1"
coverage = "60 s live run"

[wcet.profiles.host-x86_64-release.boundaries]
"/talker/on_timer" = {{ min_observed_cycles = 900, max_observed_cycles = 4800, iterations = 60 }}

[wcet.select]
{select}
"#
        )
    }

    /// phase-463 W7 — the native image MAY select the host profile, and its
    /// `clock_hz = 0` is the convention rather than a rate error; it converts
    /// to nothing (no `exec_ms`), which is what a host number must do.
    #[test]
    fn the_native_image_may_select_a_host_profile_and_it_converts_to_nothing() {
        let sys = parse(&with_host_profile("native = \"host-x86_64-release\""));
        let p = sys
            .wcet_profile_for_image("native", "posix")
            .expect("native may select a host profile")
            .expect("selected");
        assert_eq!(p.exec_ms("/talker/on_timer"), None);
    }

    /// phase-463 W7 — the Zephyr bake REFUSES a host profile. Without the rule
    /// the selection resolved like any other (the negative control below).
    #[test]
    fn a_zephyr_image_selecting_a_host_profile_is_refused() {
        let sys = parse(&with_host_profile("zephyr = \"host-x86_64-release\""));
        match sys.wcet_profile_for_image("zephyr", "zephyr") {
            Err(WcetSelectionError::HostProfileOnTarget {
                target,
                profile,
                platform,
            }) => {
                assert_eq!(
                    (target.as_str(), profile.as_str()),
                    ("zephyr", "host-x86_64-release")
                );
                assert_eq!(platform, "zephyr");
            }
            other => panic!("a host profile on a Zephyr image must be refused, got {other:?}"),
        }
        // Negative control: the image-blind resolver accepts the same text, so
        // the refusal is the image rule's and nothing else's.
        assert!(sys.wcet_profile_for("zephyr").expect("valid").is_some());
    }

    /// An observation with no margin and no explicit bound parses, validates,
    /// and yields NO exec_ms — RFC-0078's central refusal, reachable from
    /// authored TOML rather than only from Rust.
    #[test]
    fn an_authored_observation_without_a_bound_yields_no_exec_ms() {
        let src = with_profile("\n[wcet.select]\nflash-stm32f4-disco = \"stm32f4-168mhz-release\"")
            .replace("margin_percent = 20.0\n", "");
        let sys = parse(&src);
        let profile = sys
            .wcet_profile_for("flash-stm32f4-disco")
            .expect("still valid")
            .expect("still selected");
        assert_eq!(
            profile.exec_ms("/perception/on_scan"),
            None,
            "a high-water mark with no declared bound must not reach the scheduler"
        );
    }
}
