//! Issue 0827 — a cargo leaf's pool budgets, derived from what it declares.
//!
//! The pools that dominate static RAM (`ZPICO_MAX_SUBSCRIBERS`,
//! `ZPICO_MAX_QUERYABLES`, `ZPICO_MAX_PUBLISHERS`) are sized in
//! `nros-rmw-zenoh`'s build script. That crate is a DEPENDENCY of the leaf,
//! and the entities are declared in the leaf's own `src/lib.rs`, so the crate
//! that must know the counts compiles BEFORE the crate whose source states
//! them. No build script, proc macro or manifest key can reach backwards
//! across that edge.
//!
//! It does not have to. The probe already ran: `nros sync` writes
//! `<leaf>/metadata/<component>.json` describing what the component creates.
//! This module turns that file into the same [`EntityDecl`] rows a
//! `nano_ros_node_register(... ENTITIES ...)` would have produced, so the
//! COUNTING RULES stay in [`crate::entity_inventory`] where CMake consumers
//! already get them. A second derivation would be a second answer.
//!
//! Both ends are per-host artifacts and neither is committed: the probe output
//! is gitignored (`examples/**/metadata/*.json`), and so is the `[env]` sidecar
//! this renders. A fresh clone has neither and gets both from `nros sync` — the
//! contract `generated/` already has.
//!
//! A leaf whose metadata is `<component>.json.unprobeable` cannot be probed at
//! all — the probe compiles the component for the HOST, and neither a foreign
//! `[build] target` with `[unstable] build-std` nor a board crate with no host
//! build allows that. Issue 1061.
//!
//! **Issue 1265 — check that before declaring.** The common cause is not the
//! board but the leaf's own PACKAGE: cargo builds a lib against the whole of
//! `[dependencies]`, so a board crate, HAL or panic handler named there — which
//! only `main.rs` uses — is compiled for the host too and the probe dies on it
//! (`bkpt` fed to an x86 assembler, esp-hal's `portable-atomic` cfg). Moving
//! those under `[target.'cfg(target_os = "none")'.dependencies]` lets the node
//! lib host-build, and every esp32-c3 and non-RTIC mps2 example now probes
//! instead of declaring.
//!
//! For those, the leaf DECLARES instead, on its `system.toml` `[[component]]`
//! row (RFC-0098 D8):
//!
//! ```toml
//! [[component]]
//! name = "talker"
//! entities = ["publisher:std_msgs/msg/String:/chatter", "timer"]
//! ```
//!
//! Same grammar as `nano_ros_node_register(... ENTITIES ...)`, parsed by the
//! same [`EntityDecl::parse`], because a second spelling of one declaration is
//! how the two drift. Nothing is compiled to read it.
//!
//! **This paragraph used to show `[package.metadata.nros.component] entities`,
//! and had been wrong since phase-445 W5 deleted the manifest fallback** —
//! phase-454 W9 then turned that key into a REFUSAL, so the example this module
//! opened with was a surface the tree rejects. [`declared_entities`] forty
//! lines below already said "ONE surface, since phase-454 W9"; two halves of
//! one file disagreeing is how the next reader gets aimed at the wrong one.
//!
//! **A declaration is CROSS-CHECKED against the probe wherever the probe can
//! run.** That is what keeps a hand-written list from quietly going stale: on a
//! probeable leaf the two must agree, and a mismatch REFUSES rather than
//! picking one. The declaration exists for leaves where there is nothing to
//! check it against; it does not become a way to override what the code says.

use std::{collections::BTreeMap, path::Path};

use eyre::{Result, WrapErr};
use serde::Deserialize;

use crate::entity_inventory::{
    ComponentEntities, Declaration, EntityDecl, EntityInventory, EntityKind,
};

/// The probe's per-node lists, and the [`EntityKind`] each one means.
///
/// One table, so a kind cannot be silently dropped by being handled in one
/// place and forgotten in another. `guard_condition` has no probe key — the
/// Rust node metadata does not describe one — and its absence here is
/// deliberate rather than an oversight.
const NODE_ENTITY_KEYS: &[(&str, EntityKind)] = &[
    ("publishers", EntityKind::Publisher),
    ("subscribers", EntityKind::Subscription),
    ("timers", EntityKind::Timer),
    ("services", EntityKind::ServiceServer),
    ("service_clients", EntityKind::ServiceClient),
    ("actions", EntityKind::ActionServer),
    ("action_clients", EntityKind::ActionClient),
];

#[derive(Debug, Deserialize)]
struct ProbeInterface {
    package: Option<String>,
    name: Option<String>,
}

/// The probe's record of a topic / service name AS THE SOURCE WRITES IT.
///
/// The probe also records a `kind` (`absolute` / `relative` / `private`), and
/// this reader deliberately does NOT take it: the distinction that matters to
/// [`crate::contract_join`] is whether the name reaches the wire unchanged, and
/// that is exactly "does it begin with `/`" in all three spellings. Reading the
/// tag as well would be a second answer to one question, and the two would
/// eventually disagree.
#[derive(Debug, Deserialize)]
struct ProbeUnresolvedName {
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeEntity {
    id: Option<String>,
    interface: Option<ProbeInterface>,
    /// phase-454 W12 -- the written topic, on a publisher or subscription row.
    /// A timer has none, which is why this is an `Option` and not a hard field.
    #[serde(default)]
    unresolved_topic: Option<ProbeUnresolvedName>,
    /// The same field one kind over: a service server/client and an action
    /// server/client spell it `unresolved_name` (MEASURED against the probe
    /// output of `examples/linux/rust/{service,action}-*`, not assumed).
    #[serde(default)]
    unresolved_name: Option<ProbeUnresolvedName>,
    /// phase-457 W3 (sidecar schema v3) -- the CALL SITE's half of this
    /// subscription's registration path, when the probe OBSERVED the
    /// registration.
    ///
    /// **Absent is a refusal, never a `false`.** A probe that declares without
    /// registering -- which is the Rust producer's whole road -- leaves the key
    /// off, and a reader that defaulted it to `false` would state a registration
    /// path nobody measured. `#[serde(default)]` on an `Option<bool>` is exactly
    /// that distinction: `None` for absent, `Some(false)` for an observed
    /// buffering shape.
    #[serde(default)]
    in_place: Option<bool>,
    /// Issue 1648 (sidecar schema v4) -- the BUFFERED row the same
    /// registration claimed (`typed_bound` / `unbounded`). Absent under the
    /// same rule as `in_place`: nobody observed it.
    #[serde(default)]
    buffered: Option<String>,
    /// The QoS the call site asked for (sidecar schema v2 on every endpoint
    /// kind). Read for the endpoint join's QoS check only; the counts above
    /// never depend on it.
    #[serde(default)]
    qos: Option<ProbeEntityQos>,
    /// Sidecar schema v8 -- `"runtime"` when the runtime created this
    /// endpoint for its own use. Absent (or any other spelling) is the
    /// application's, which is the direction that keeps the contract check.
    #[serde(default)]
    creator: Option<String>,
    /// Sidecar schema v15 (GitHub #7437) -- the reply callback a service
    /// client row names, when it was declared with one.
    #[serde(default)]
    reply_callback: Option<String>,
}

/// The QoS fields of a probe row the endpoint join compares with the contract.
/// Lenient on purpose: a spelling this reader does not know leaves the policy
/// as "no opinion", which the declared-QoS rule never refuses on.
#[derive(Debug, Deserialize)]
struct ProbeEntityQos {
    #[serde(default)]
    reliability: Option<String>,
    #[serde(default)]
    durability: Option<String>,
    #[serde(default)]
    depth: Option<u32>,
}

impl ProbeEntityQos {
    fn facts(&self) -> Option<crate::entity_inventory::ProbeQos> {
        use nros_orchestration_ir::qos_override::{
            QoSDurabilityPolicy, QoSReliabilityPolicy, parse_durability, parse_reliability,
        };
        Some(crate::entity_inventory::ProbeQos {
            reliability: self
                .reliability
                .as_deref()
                .and_then(parse_reliability)
                .unwrap_or(QoSReliabilityPolicy::SystemDefault),
            durability: self
                .durability
                .as_deref()
                .and_then(parse_durability)
                .unwrap_or(QoSDurabilityPolicy::SystemDefault),
            depth: self.depth?,
        })
    }
}

impl ProbeEntity {
    /// The topic / service / action name as the SOURCE writes it, whichever of
    /// the two keys this kind carries it under.
    fn source_name(&self) -> Option<String> {
        self.unresolved_topic
            .as_ref()
            .or(self.unresolved_name.as_ref())
            .and_then(|n| n.value.clone())
    }
}

#[derive(Debug, Deserialize)]
struct ProbeNode {
    #[serde(flatten)]
    lists: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ProbeDoc {
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    component: Option<String>,
    /// The language the component is written in (`rust` / `c` / `cpp`).
    #[serde(default)]
    language: Option<nros_lang::Language>,
    #[serde(default)]
    nodes: Vec<ProbeNode>,
}

/// `example_interfaces` + `action/Fibonacci` -> `example_interfaces/action/Fibonacci`.
fn qualified_type(iface: &ProbeInterface) -> Option<String> {
    match (iface.package.as_deref(), iface.name.as_deref()) {
        (Some(p), Some(n)) => Some(format!("{p}/{n}")),
        _ => None,
    }
}

// #6614 -- the C and C++ census records an action through the recording
// backend, which sees only the endpoints the executor creates for it: three
// services (or service clients) and the feedback/status topics under
// `<action>/_action/`, each marked runtime-created. No row names the action
// itself, which is the row a contract's action entry joins against, so since
// #6512 every C/C++ action was refused as declared but never created. The Rust
// recorder writes one action row instead (`nros::node`), and this rebuilds
// that shape from the parts.

/// Fold one node's runtime-created action internals into the action row the
/// Rust recorder would have written.
///
/// An action is recognised by its runtime-created `<base>/_action/send_goal`
/// service (a server) or service client (a client), whose type is the action's
/// `<Action>_SendGoal`. Its runtime-created parts of the same role under
/// `<base>/_action/` are replaced by one `ActionServer` / `ActionClient` row on
/// `<base>`, typed `<pkg>/action/<Action>` and created by the application. A
/// node that already carries an action row for `<base>` in that role is left
/// as it is, and so is anything the application itself created under an
/// `_action/` name: only the recorder's own marking identifies a part.
fn fold_action_parts(node: &mut Vec<EntityDecl>) {
    const SEND_GOAL: &str = "/_action/send_goal";
    let runtime = |d: &EntityDecl| d.probe.is_some_and(|p| p.runtime_created);
    let explicit: std::collections::BTreeSet<(EntityKind, String)> = node
        .iter()
        .filter(|d| matches!(d.kind, EntityKind::ActionServer | EntityKind::ActionClient))
        .filter_map(|d| Some((d.kind, d.source_topic.clone()?)))
        .collect();
    let mut actions = Vec::new();
    for d in node.iter() {
        let role = match d.kind {
            EntityKind::ServiceServer => EntityKind::ActionServer,
            EntityKind::ServiceClient => EntityKind::ActionClient,
            _ => continue,
        };
        if !runtime(d) {
            continue;
        }
        let Some(base) = d
            .source_topic
            .as_deref()
            .and_then(|s| s.strip_suffix(SEND_GOAL))
        else {
            continue;
        };
        if base.is_empty() || explicit.contains(&(role, base.to_string())) {
            continue;
        }
        let type_name = d
            .type_name
            .as_deref()
            .and_then(|t| t.strip_suffix("_SendGoal"))
            .map(str::to_string);
        actions.push((role, base.to_string(), type_name, d.probe));
    }
    for (role, base, type_name, probe) in actions {
        let parts: [EntityKind; 2] = if role == EntityKind::ActionServer {
            [EntityKind::ServiceServer, EntityKind::Publisher]
        } else {
            [EntityKind::ServiceClient, EntityKind::Subscription]
        };
        let prefix = format!("{base}/_action/");
        node.retain(|d| {
            !(parts.contains(&d.kind)
                && runtime(d)
                && d.source_topic
                    .as_deref()
                    .is_some_and(|s| s.starts_with(&prefix)))
        });
        node.push(EntityDecl {
            source_topic: Some(base.clone()),
            // The application created the action; its QoS is the parts', which
            // no contract action entry states.
            probe: probe.map(|p| crate::entity_inventory::ProbeFacts {
                qos: None,
                runtime_created: false,
                ..p
            }),
            ..EntityDecl::bare(role, type_name, Some(base))
        });
    }
}

/// Turn ONE probe document into the rows the inventory counts.
pub fn declaration_from_probe(doc_json: &str) -> Result<(String, String, Declaration)> {
    let doc: ProbeDoc =
        serde_json::from_str(doc_json).wrap_err("leaf metadata is not the probe's JSON shape")?;
    let pkg = doc.package.clone().unwrap_or_else(|| "<unknown>".into());
    let comp = doc.component.clone().unwrap_or_else(|| "<unknown>".into());

    let mut decls: Vec<EntityDecl> = Vec::new();
    for node in &doc.nodes {
        let mut node_decls: Vec<EntityDecl> = Vec::new();
        for (key, kind) in NODE_ENTITY_KEYS {
            let Some(v) = node.lists.get(*key) else {
                continue;
            };
            let Some(arr) = v.as_array() else { continue };
            for item in arr {
                let ent: ProbeEntity = match serde_json::from_value(item.clone()) {
                    Ok(e) => e,
                    // A row this module cannot read is NOT skipped quietly: it
                    // would lower a pool below what the image creates, and short
                    // halts the board. Refuse the whole leaf instead.
                    Err(e) => {
                        return Err(eyre::eyre!(
                            "leaf metadata has a `{key}` entry this module cannot read ({e}); \
                             refusing rather than deriving a budget that is short"
                        ));
                    }
                };
                // No QoS in the row's SIZING columns: the contract file is the
                // QoS surface (RFC-0100 D3), and a row's depth and policies are
                // what the build reserves for. The QoS the call site asked for
                // travels separately, in `probe`, only so the endpoint join can
                // check the declaration against it.
                //
                // phase-454 W12 -- but the WRITTEN TOPIC does travel, beside
                // `id` rather than in it. `id` is the entity's identity as the
                // component spells it, which for a subscription is the CALLBACK
                // name (`on_chatter`); carrying the topic separately is what
                // lets `contract_join` attribute this row to a contract
                // endpoint without either inventory changing what its own
                // fields mean.
                let source_topic = ent.source_name();
                // phase-457 W3 -- and so does the registration fact, for a
                // subscription the probe observed registering. Carried on the ROW
                // rather than folded into an image-wide answer because nine of
                // the executor's eleven registration entry points answer it
                // differently, and two components of one image can differ
                // (issue 1340).
                let in_place_capable = ent.in_place;
                // Issue 1648 -- and which buffered row it claimed.
                let observed_buffered_row = ent
                    .buffered
                    .as_deref()
                    .and_then(crate::entity_inventory::ObservedBufferedRow::parse);
                let probe = Some(crate::entity_inventory::ProbeFacts {
                    language: doc.language,
                    qos: ent.qos.as_ref().and_then(ProbeEntityQos::facts),
                    runtime_created: ent.creator.as_deref() == Some("runtime"),
                    reply_callback: ent.reply_callback.is_some(),
                });
                node_decls.push(EntityDecl {
                    source_topic,
                    in_place_capable,
                    observed_buffered_row,
                    probe,
                    ..EntityDecl::bare(
                        *kind,
                        ent.interface.as_ref().and_then(qualified_type),
                        ent.id,
                    )
                });
            }
        }
        fold_action_parts(&mut node_decls);
        decls.extend(node_decls);
    }

    // `Stated(vec![])` and `None` are the same COUNT and different FACTS: the
    // probe ran and found nothing, versus a component that never declared. The
    // probe running IS a statement, so an empty result is `None` (asserts it
    // creates nothing), never `Absent`.
    let declaration = if decls.is_empty() {
        Declaration::None
    } else {
        Declaration::Stated(decls)
    };
    Ok((pkg, comp, declaration))
}

/// Issue 1061 / RFC-0098 D8 — the entities a leaf DECLARES.
///
/// `entities = [...]` on the leaf's `system.toml` `[[component]]` rows, each
/// string in the [`EntityDecl::parse`] grammar. `Ok(None)` means nothing is
/// declared, which is different from an empty list: an empty list is a leaf
/// asserting it creates nothing.
///
/// **ONE surface, since phase-454 W9.** This sentence used to add "(the
/// retiring `[package.metadata.nros.component] entities` is still read, through
/// the same reader's fallback)", and that had been false since phase-445 W5
/// deleted the fallback — `leaf_system::read` is `system.toml`-only. W9 retired
/// the manifest field to match, so there is no second place to look.
///
/// `image` is the image the build selected (`None`: the leaf's own rule).
/// The census default depends on that image's board (phase-530 W2, M1), so a
/// caller that knows the image passes it.
pub fn declared_entities(leaf: &Path, image: Option<&str>) -> Result<Option<Vec<EntityDecl>>> {
    // Issue 1556 item 4 -- the HOST census build of this leaf reads neither the
    // declaration nor a census: the producer is not sized by what it checks.
    if std::env::var_os(crate::cmd::entity_census::LEAF_CENSUS_HOST_ENV)
        .is_some_and(|v| !v.is_empty())
    {
        return Ok(None);
    }
    // RFC-0120 D4 -- `entities = "census"`, or a C/C++ cross leaf that states
    // nothing (the census is its default). One rule, for the selected image:
    // `leaf_census::read`.
    let Some((decl, source)) = crate::leaf_census::read(leaf, image)? else {
        return Ok(None);
    };
    let origin = decl.origin_path().display().to_string();
    if let Some(why) = source.refusal(leaf) {
        eyre::bail!("{why}");
    }
    if source.is_census() {
        let said = match source {
            crate::leaf_census::EntitySource::Census { explicit: true } => {
                "`entities = \"census\"`"
            }
            _ => "no `entities` (a C/C++ leaf is counted by its census by default)",
        };
        // Issue 1556 -- `entities = "census"`: nothing is authored, and the
        // leaf's own CENSUS (`nros ws entity-census take --leaf`) is the
        // answer -- what the program creates, observed by running it, in
        // place of what a person wrote down about it. It is the ONLY answer:
        // a missing, stale or incomplete census REFUSES, naming the command,
        // because falling back to "nothing declared" would size this image at
        // the hosted defaults (issue 1142's 31 KB on `cpp/action-client`)
        // without anyone having chosen that.
        // Ruling R29 -- NO component is a program the leaf's CMake names
        // (`leaf_census::has_program` let it through); SEVERAL is refused.
        if decl.components.len() > 1 {
            eyre::bail!(
                "{origin}: {said} on a leaf with {} `[[component]]` rows -- a census records \
                 ONE program, and splitting it across components would be inventing an \
                 attribution. Declare each component's `entities` list instead, or write \
                 `entities = \"defaults\"`.",
                decl.components.len()
            );
        }
        return match census_entities(leaf)? {
            Ok(rows) => Ok(Some(rows)),
            Err(why) => Err(eyre::eyre!(
                "{origin}: {said}, and {why}.\n  Take it first: \
                 nros dev image entity-census take --leaf {}",
                leaf.display()
            )),
        };
    }
    let Some(specs) = decl.declared_entities() else {
        // Nothing declared, and no census opt-in: nothing is stated. A census
        // that happens to be on disk is NOT read here -- a leaf whose sizing
        // moves because someone ran `take --leaf` by hand would be a derived
        // size introduced without anyone asking for it (RFC-0100 Amendment 1,
        // ruling 1's corollary).
        return Ok(None);
    };
    // A census on disk is the evidence a declaration is checked against.
    let census = census_entities(leaf)?.ok();
    let mut out = Vec::new();
    for spec in &specs {
        // The SAME parser the CMake path uses. A private grammar here is how a
        // declaration means one thing in a CMakeLists and another in a manifest.
        let decls = EntityDecl::parse(spec)
            .map_err(|e| eyre::eyre!("{origin}: entities entry `{spec}`: {e}"))?;
        out.extend(decls);
    }
    // Issue 1556 item 5 -- an authored declaration WITH a current census is a
    // cross-checked declaration: per-kind counts must agree, the same rule the
    // cargo-leaf probe road holds a declaration to (`reconcile`). A
    // declaration that has gone stale under-size is the failure this exists
    // for (`ExecutorFull` on a board with no console).
    if let Some(observed) = &census {
        reconcile(&origin, &out, observed)?;
    }
    Ok(Some(out))
}

/// Issue 1556 item 5 -- the entities a standalone leaf's census recorded,
/// when the census is current (content-addressed, the same freshness rule a
/// workspace census is held to) and complete. `Ok(Err(why))` otherwise: a
/// missing, stale or incomplete census says nothing, and the caller decides
/// whether that is a refusal (`entities = "census"`) or no evidence (a
/// declaration with nothing to check it against).
fn census_entities(leaf: &Path) -> Result<std::result::Result<Vec<EntityDecl>, String>> {
    let recorded = match census_document(leaf)? {
        Ok(doc) => doc,
        Err(why) => return Ok(Err(why)),
    };
    let (_, _, declaration) = declaration_from_probe(&recorded.to_string())?;
    Ok(Ok(fold_action_constituents(declaration.entities())))
}

/// `(node id, its entities)`, one per node a census recorded.
pub type CensusNodes = Vec<(String, Vec<EntityDecl>)>;

/// Issue 2086 -- the entities a standalone leaf's census recorded, PER NODE:
/// `(node id, its entities)` in the order the program created them.
///
/// The inventory counts one node per component row, and a ported program is
/// often several nodes in one executable (ros2/demos `manual_composition`
/// creates four). Folded into one row, it sized `NROS_EXECUTOR_MAX_NODES` to
/// 1 and the second node's first entity failed `NOT_INIT` at boot. Same
/// freshness rule and the same parser as [`census_entities`]; the flattened
/// rows are identical.
pub fn census_node_entities(leaf: &Path) -> Result<std::result::Result<CensusNodes, String>> {
    census_node_entities_at(&crate::cmd::entity_census::leaf_census_path(leaf), leaf)
}

/// [`census_node_entities`] for the census at `path`, whose recorded inputs
/// resolve against `ws`: a standalone leaf's, or an owned entry's (issue 2433,
/// `entity_census::owned_census_path`, against the owned package).
pub fn census_node_entities_at(
    path: &Path,
    ws: &Path,
) -> Result<std::result::Result<CensusNodes, String>> {
    let recorded = match census_document_at(path, ws)? {
        Ok(doc) => doc,
        Err(why) => return Ok(Err(why)),
    };
    let nodes = recorded
        .get("nodes")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.into_iter().enumerate() {
        let id = node
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| format!("node{i}"), str::to_string);
        let mut one = recorded.clone();
        one["nodes"] = serde_json::Value::Array(vec![node]);
        let (_, _, declaration) = declaration_from_probe(&one.to_string())?;
        out.push((id, fold_action_constituents(declaration.entities())));
    }
    Ok(Ok(out))
}

/// Issue 2086 -- how many parameters a standalone leaf's census recorded, or
/// `None` when it has no current, complete census. The Zephyr road states the
/// parameter store's Kconfig axis from it (`leaf_kconfig::render`), because a
/// store nothing declared gets no heap there.
pub fn census_parameter_count(leaf: &Path) -> Option<usize> {
    let doc = census_document(leaf).ok()?.ok()?;
    doc.get("parameters")?.as_array().map(Vec::len)
}

/// Issue 2650 -- what a standalone leaf's census watched of its code's
/// parameter descriptions. The census runs the leaf's whole program, so its
/// answer is image-wide. Unknown when there is no current, complete census, or
/// it was written before the census watched prose.
pub fn census_description_prose(leaf: &Path) -> crate::entity_inventory::ParamProse {
    match census_document(leaf) {
        Ok(Ok(doc)) => description_prose(&doc.to_string(), "census"),
        Ok(Err(why)) => crate::entity_inventory::ParamProse::Unknown(why),
        Err(e) => crate::entity_inventory::ParamProse::Unknown(e.to_string()),
    }
}

/// The `census` document of a leaf's current, complete census, or why there is
/// none. ONE reader for every fact read off it.
fn census_document(leaf: &Path) -> Result<std::result::Result<serde_json::Value, String>> {
    census_document_at(&crate::cmd::entity_census::leaf_census_path(leaf), leaf)
}

fn census_document_at(
    path: &Path,
    ws: &Path,
) -> Result<std::result::Result<serde_json::Value, String>> {
    use crate::cmd::entity_census::{Freshness, census_freshness, incomplete_reason};
    match census_freshness(path, ws) {
        Freshness::Fresh => {}
        Freshness::Missing(why) => return Ok(Err(format!("its census is missing ({why})"))),
        Freshness::Stale(why) => return Ok(Err(format!("its census is stale ({why})"))),
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| eyre::eyre!("cannot read `{}`: {e}", path.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| eyre::eyre!("`{}` is not JSON: {e}", path.display()))?;
    if let Some(why) = incomplete_reason(&doc) {
        return Ok(Err(format!("its census is INCOMPLETE ({why})")));
    }
    let Some(recorded) = doc.get("census") else {
        return Ok(Err(format!(
            "`{}` holds no `census` document",
            path.display()
        )));
    };
    Ok(Ok(recorded.clone()))
}

/// Issue 1556 item 5 -- a census records an action as the RMW entities it is
/// made of, because the recording backend is the RMW seam: an action server is
/// three service servers (`<name>/_action/{send_goal,cancel_goal,get_result}`)
/// and two publishers (`feedback`, `status`); a client is the three service
/// clients and the `feedback` subscription. A declaration states the action.
/// Folding the constituents back -- keyed on the ROS action naming convention
/// the constituents carry, one action per `<name>/_action/send_goal` row -- is
/// what lets the two be compared kind for kind, and what lets the census feed
/// the same counting rule (`ACTION_SERVER_QUERYABLES` per action server) a
/// declaration does.
fn fold_action_constituents(rows: &[EntityDecl]) -> Vec<EntityDecl> {
    use crate::entity_inventory::EntityKind as K;
    const MARK: &str = "/_action/";
    let base_of = |r: &EntityDecl| -> Option<String> {
        let topic = r.topic()?;
        topic.find(MARK).map(|i| topic[..i].to_string())
    };
    let mut out: Vec<EntityDecl> = Vec::new();
    let mut folded: Vec<(String, bool)> = Vec::new(); // (base, is_server)
    for r in rows {
        if let Some(topic) = r.topic()
            && topic.ends_with("/_action/send_goal")
            && matches!(r.kind, K::ServiceServer | K::ServiceClient)
        {
            let base = base_of(r).unwrap_or_default();
            let server = r.kind == K::ServiceServer;
            let ty = r
                .type_name
                .as_deref()
                .map(|t| t.trim_end_matches("_SendGoal").to_string());
            out.push(EntityDecl::bare(
                if server {
                    K::ActionServer
                } else {
                    K::ActionClient
                },
                ty,
                Some(base.clone()),
            ));
            folded.push((base, server));
        }
    }
    for r in rows {
        let constituent = base_of(r).is_some_and(|b| folded.iter().any(|(fb, _)| *fb == b));
        if !constituent {
            out.push(r.clone());
        }
    }
    out
}

/// Compare a declaration with what the probe found, as multisets of KIND.
///
/// Kind only, deliberately. The probe resolves topic names and interfaces that
/// a hand-written declaration may legitimately state loosely (`timer` carries
/// neither), so comparing the full row would refuse honest declarations. What a
/// budget is computed from is the per-kind COUNT, so that is what has to agree —
/// a mismatch there is a mismatch in the numbers this module exists to produce.
fn kind_counts(decls: &[EntityDecl]) -> BTreeMap<&'static str, usize> {
    let mut m = BTreeMap::new();
    for d in decls {
        *m.entry(d.kind.tag()).or_insert(0) += 1;
    }
    m
}

/// `Err` when a declaration and a successful probe disagree.
pub fn reconcile(component: &str, declared: &[EntityDecl], probed: &[EntityDecl]) -> Result<()> {
    let (d, p) = (kind_counts(declared), kind_counts(probed));
    if d == p {
        return Ok(());
    }
    let fmt = |m: &BTreeMap<&'static str, usize>| {
        if m.is_empty() {
            "nothing".to_string()
        } else {
            m.iter()
                .map(|(k, v)| format!("{k}x{v}"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    Err(eyre::eyre!(
        "{component}: the leaf declares {} but the code creates {}.\n  \
         Refusing rather than choosing one: a budget from the declaration would be \
         wrong for the image, and silently preferring the probe would let the \
         declaration rot until it reaches a leaf where nothing can check it.\n  \
         Fix the `entities` list on the leaf's `system.toml` `[[component]]`, or \
         drop it and let the probe answer.",
        fmt(&d),
        fmt(&p)
    ))
}

/// Every probeable component under `<leaf>/metadata/`, as one image's inventory.
///
/// `.json.unprobeable` files are skipped BY NAME and reported, because their
/// existence is the reason a leaf may get no sidecar at all — a silent skip
/// would render a budget for half an image.
pub fn inventory_for_leaf(leaf: &Path) -> Result<(EntityInventory, Vec<String>)> {
    let dir = leaf.join("metadata");
    let mut inv = EntityInventory::new(dir.display().to_string());
    // Issue 1662 -- and the `metadata/` of every NODE package the leaf reaches
    // by a cargo path dependency inside itself (issue 1603's split: a Zephyr
    // leaf's component host-builds in `<leaf>/node/`, so the probe writes
    // `<leaf>/node/metadata/<component>.json`). The same edge
    // `Workspace::discover` follows to make that package a probe candidate, so
    // the probe's writer and this reader name one set of directories.
    let mut dirs = vec![dir.clone()];
    dirs.extend(
        crate::orchestration::workspace::root_path_dep_packages(leaf)
            .into_iter()
            .map(|p| p.join("metadata")),
    );
    let mut unprobeable = Vec::new();
    // Kept beside the inventory so the reconcile below can read what was probed
    // without `EntityInventory` growing an accessor for one caller.
    let mut probed_rows: Vec<(String, Vec<EntityDecl>)> = Vec::new();
    // Issue 1061 — what the leaf DECLARES, if anything. Read before the probe
    // results so it can serve both roles: the answer where nothing was probed,
    // and the cross-check where something was.
    // A Rust leaf (the probe's road): no census default reaches it, so the
    // image does not change the answer.
    let declared = declared_entities(leaf, None)?;

    let listings: Vec<std::fs::ReadDir> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .collect();
    if listings.is_empty() {
        // No `metadata/` at all. A declaration still answers — that is the whole
        // point for a leaf the probe cannot reach.
        if let Some(d) = declared {
            inv.insert(ComponentEntities {
                pkg: leaf_name(leaf),
                component: leaf_name(leaf),
                class: leaf_name(leaf),
                declaration: if d.is_empty() {
                    Declaration::None
                } else {
                    Declaration::Stated(d)
                },
            });
        }
        return Ok((inv, unprobeable));
    }
    // Issue 2650 -- what the sidecars watched of the code's parameter
    // descriptions, by the model road's rule (`from_model_with`): watched only
    // when EVERY probed component's sidecar watched, else unknown, naming the
    // first that did not. Left `NotConsulted` when nothing was probed.
    let mut prose: Option<crate::entity_inventory::ParamProse> = None;
    let mut entries: Vec<_> = listings
        .into_iter()
        .flat_map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if name.ends_with(".json.unprobeable") {
            unprobeable.push(name.to_string());
            let seen = crate::entity_inventory::ParamProse::Unknown(format!(
                "`{name}`: the probe could not run that component, so nothing watched its \
                 parameter descriptions"
            ));
            prose = Some(prose.map_or(seen.clone(), |p| p.fold(&seen)));
            continue;
        }
        if !name.ends_with(".json") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .wrap_err_with(|| format!("reading {}", path.display()))?;
        // GitHub #7683 -- a component file that does not stand for every
        // launch variant is read as ALL of them, through the rule the macro
        // and every workspace reader share, and folded PER KIND below, so no
        // kind is below any variant's count. A listed variant that cannot be
        // read refuses the leaf: the copy alone may be short.
        let value: serde_json::Value =
            serde_json::from_str(&text).wrap_err_with(|| format!("parsing {}", path.display()))?;
        let docs = nros_orchestration_ir::sidecar_variants::component_documents(&path, value)
            .map_err(|why| eyre::eyre!(why))?;
        let mut folded: Option<EntityInventory> = None;
        for (doc_path, doc) in &docs {
            let doc_text = doc.to_string();
            let (pkg, component, declaration) = declaration_from_probe(&doc_text)
                .wrap_err_with(|| format!("parsing {}", doc_path.display()))?;
            let seen = description_prose(&doc_text, name);
            prose = Some(prose.map_or(seen.clone(), |p| p.fold(&seen)));
            let mut one = EntityInventory::new(doc_path.display().to_string());
            one.insert(ComponentEntities {
                pkg,
                component: component.clone(),
                class: component,
                declaration,
            });
            folded = Some(match folded {
                None => one,
                Some(acc) => acc.merged_per_kind_max(&one),
            });
        }
        let rows: Vec<ComponentEntities> = folded
            .map(|f| f.components().into_iter().cloned().collect())
            .unwrap_or_default();
        for row in rows {
            probed_rows.push((row.component.clone(), row.declaration.entities().to_vec()));
            inv.insert(row);
        }
    }
    // Issue 1061 — reconcile, or stand in.
    match (&declared, inv.is_empty()) {
        // Probed AND declared: they must agree. Checked per component only when
        // there is exactly one, because a multi-component leaf's manifest states
        // one list for the whole package and splitting it across components
        // would be inventing an attribution.
        (Some(d), false) => {
            if let [(component, probed)] = probed_rows.as_slice() {
                reconcile(component, d, probed)?;
            }
        }
        // Declared with nothing probed: the declaration IS the answer. This is
        // the unprobeable leaf, which is what issue 1061 is about.
        (Some(d), true) => {
            inv.insert(ComponentEntities {
                pkg: leaf_name(leaf),
                component: leaf_name(leaf),
                class: leaf_name(leaf),
                declaration: if d.is_empty() {
                    Declaration::None
                } else {
                    Declaration::Stated(d.clone())
                },
            });
        }
        (None, _) => {}
    }
    if let Some(p) = prose {
        inv.set_param_prose(p);
    }
    Ok((inv, unprobeable))
}

/// Issue 2650 -- what one probe sidecar says of its code's parameter
/// descriptions: its top-level `parameter_description_max_len` (schema v6),
/// or unknown when the sidecar was written before the probe watched them.
fn description_prose(doc_json: &str, name: &str) -> crate::entity_inventory::ParamProse {
    use crate::entity_inventory::ParamProse;
    let len = serde_json::from_str::<serde_json::Value>(doc_json)
        .ok()
        .and_then(|v| v.get("parameter_description_max_len")?.as_u64());
    match len {
        Some(n) => ParamProse::Watched {
            description_max_len: usize::try_from(n).unwrap_or(usize::MAX),
        },
        None => ParamProse::Unknown(format!(
            "the probe sidecar `{name}` does not say how long its parameter descriptions are \
             (written before the probe watched them; re-run `nros configure`)"
        )),
    }
}

/// Issue 2768 -- what the leaf's probe sidecars record of each launched
/// node's declared parameters, for [`ParamDeclarations::from_model_with`]:
/// the cargo leaf road's half of the floor every model road applies.
///
/// Read from the same `metadata/` directories [`inventory_for_leaf`] reads.
/// A node is matched to the sidecar whose `package` and `executable` are the
/// node's `pkg` and `exec`; a model starting ONE node, over a leaf with ONE
/// sidecar, is that sidecar's (a synthesised leaf launch names the leaf, not
/// the component). All or nothing: any node with no single sidecar is `None`,
/// so a count over the record is a count over the whole image.
///
/// [`ParamDeclarations::from_model_with`]: crate::entity_inventory::ParamDeclarations::from_model_with
pub fn recorded_params_for_leaf(
    leaf: &Path,
    model: &ros_launch_manifest_model::SystemModel,
) -> Option<crate::entity_inventory::RecordedParams> {
    use crate::orchestration::source_metadata::SourceMetadata;
    let mut dirs = vec![leaf.join("metadata")];
    dirs.extend(
        crate::orchestration::workspace::root_path_dep_packages(leaf)
            .into_iter()
            .map(|p| p.join("metadata")),
    );
    let mut docs: Vec<(std::path::PathBuf, SourceMetadata)> = Vec::new();
    for d in &dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        let mut paths: Vec<_> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let doc = std::fs::read_to_string(&p)
                .ok()
                .and_then(|t| serde_json::from_str::<SourceMetadata>(&t).ok())?;
            docs.push((p, doc));
        }
    }
    let declared = |doc: &SourceMetadata| -> Vec<(String, ros_launch_manifest_model::ParamType)> {
        doc.parameters
            .iter()
            .filter_map(|p| p.declared_type().map(|t| (p.name.clone(), t)))
            .collect()
    };
    // GitHub #7683 -- a node reads the launch variant its own values resolve
    // to; one whose variant sidecar is missing makes the record `None` (all or
    // nothing), never the component file's copy.
    let for_instance = |path: &Path,
                        doc: &SourceMetadata,
                        fqn: &str,
                        node: &ros_launch_manifest_model::NodeInstance|
     -> Option<Vec<(String, ros_launch_manifest_model::ParamType)>> {
        if doc.variants.is_none() {
            return Some(declared(doc));
        }
        let params = nros_orchestration_ir::launch_param_text::baked_params(node, fqn);
        let picked =
            crate::orchestration::source_metadata::sidecar_for_instance_at(path, &params).ok()?;
        let variant = std::fs::read_to_string(&picked)
            .ok()
            .and_then(|t| serde_json::from_str::<SourceMetadata>(&t).ok())?;
        Some(declared(&variant))
    };
    if model.structure.nodes.is_empty() || docs.is_empty() {
        return None;
    }
    let mut out = crate::entity_inventory::RecordedParams::new();
    if let ([(fqn, node)], [(path, doc)]) = (
        model.structure.nodes.iter().collect::<Vec<_>>().as_slice(),
        docs.as_slice(),
    ) {
        out.insert((*fqn).clone(), for_instance(path, doc, fqn, node)?);
        return Some(out);
    }
    for (fqn, node) in &model.structure.nodes {
        let found: Vec<&(std::path::PathBuf, SourceMetadata)> = docs
            .iter()
            .filter(|(_, d)| {
                node.pkg.as_deref() == Some(d.package.as_str())
                    && node.exec.is_some()
                    && node.exec == d.executable
            })
            .collect();
        let [(path, one)] = found.as_slice() else {
            return None;
        };
        out.insert(fqn.clone(), for_instance(path, one, fqn, node)?);
    }
    Some(out)
}

/// The leaf directory's own name, used as pkg/component when a declaration
/// stands in for a probe that never ran and there is no probed name to use.
fn leaf_name(leaf: &Path) -> String {
    leaf.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("<leaf>")
        .to_string()
}

/// The knobs a derived budget sets, and which field answers each.
///
/// Names are the ones the BUILD SCRIPTS read, checked against them rather than
/// guessed: `ZPICO_*` are `zpico-sys`/`nros-zpico-build`, `NROS_RMW_*` is
/// `nros-rmw-cffi`, `NROS_EXECUTOR_*` is `nros-node`.
///
/// # What is deliberately NOT here: the two service-inbox slot sizes
///
/// phase-461 W3 derives `NROS_DERIVED_SERVICE_INBOX_BYTES` and
/// `NROS_DERIVED_ACTION_INBOX_BYTES` from the request types an image's declared
/// service and action endpoints carry. Neither travels this road, and the
/// reason is that A LEAF ANSWERS THIS QUESTION FROM ITS SIZING DESCRIPTOR --
/// `nros-rmw-zenoh/build.rs`'s `declared_service_request_bytes` reads
/// `[[endpoint]] wire_bound_bytes` directly, and a cargo leaf is the one road
/// that HAS a descriptor (phase-455 W5). Carrying the same number a second way
/// here would give one image two derivations of one fact, which is issue 1025.
///
/// The declared road is different and does carry them: a Zephyr west entry
/// wrote a descriptor and named none to cargo until issue 1407, and a
/// multi-entry cmake configure until RFC-0100 D12 (issue 1649; phase-454 W11
/// measured the wider original gap, which W14 narrowed to those roads) -- the
/// gap `NROS_DECLARED_*_INBOX_BYTES` filled, and fills until it retires.
pub const DERIVED_ENV_KEYS: &[&str] = &[
    "NROS_EXECUTOR_ACTION_CLIENTS",
    "NROS_EXECUTOR_MAX_CBS",
    // issue 1233 — the node table, on the leaf road for the first time. Its
    // ceiling failure names the knob (`NodeError::NodeTableFull`), which is the
    // property phase-412 required before deriving it at all, and that property
    // belongs to the failure rather than to the road it travelled.
    "NROS_EXECUTOR_MAX_NODES",
    // issue 1198 — the executor's OTHER fixed table, which travelled on NO
    // road: 8 scheduling-context slots in every image whatever its schedule
    // created, and the Rust runtime creates NONE of them. Same terms as its
    // sibling above: a DEFAULT (cargo `[env]` without `force`, so a stated
    // value still wins), and exhaustion NAMES the knob
    // (`NodeError::NoSchedContextSlot`).
    "NROS_EXECUTOR_MAX_SC",
    "NROS_RMW_SUBSCRIBER_SLOTS",
    // issue 1130 — the per-kind capacity of a knob-capped component cell. An
    // explicit `ENTITY_BOUNDS` on a class still wins: it is per CLASS.
    "NROS_RUNTIME_MAX_CELL_ENTITIES",
    "NROS_ZENOH_MAX_PUBLISHERS",
    "NROS_ZENOH_MAX_SUBSCRIBERS",
];

/// phase-496 W1 (issue 1471) -- the contract-monitor table sizes.
///
/// Kept apart from [`DERIVED_ENV_KEYS`] because they need a MODEL and those
/// keys need only the probe: the counts are `monitor_rows(model).len()` and
/// `age_rows(model).len()`, the functions the entry emitters bake the tables
/// with, so a leaf or workspace image whose model describes no wiring states
/// neither and keeps the crate default of 8. Same terms as the rest when they
/// are stated: a DEFAULT (cargo `[env]` without `force`), and a table past the
/// knob is REFUSED naming it (`MonitorTableFull`), never truncated.
pub const DERIVED_MONITOR_ENV_KEYS: &[&str] = &[
    "NROS_EXECUTOR_MAX_AGE_MONITORS",
    "NROS_EXECUTOR_MAX_MONITORS",
];

// phase-462 W6b (RFC-0074) -- the zenoh read task's frame budget is NOT a
// sidecar key. It is a WIRE knob, and `nros-zpico-build` resolves the wire
// tenant env-first: a cargo `[env]` row here would be the ENVIRONMENT rung and
// outrank a board's `[knobs.zenoh.wire]` value, so a derived default would
// beat a stated one. The read-task budget rides the sizing descriptor instead
// (`[image] rx_task_budget_*`), which `nros-zpico-build` reads as a rung below
// every stated one, on the leaf road and the cmake road alike.

/// Issue 1125 — the PAYLOAD-CLASS keys, which come from a second inventory.
///
/// Kept apart from [`DERIVED_ENV_KEYS`] because they empty independently and
/// for different reasons: the entity budget needs only the probe, while these
/// need the message-bound artifacts too and REFUSE when a subscribed type
/// carries no bound. A leaf can legitimately get one group and not the other,
/// so a single list would have to be "sometimes present", which is what makes
/// an absent key unreadable.
///
/// `ZPICO_SUBSCRIBER_LARGE_SIZE` is here and is emitted only when the large
/// count is non-zero — with zero blocks the pool is zero bytes whatever the
/// size says, and naming a size for a class that does not exist would be
/// inventing a number. Same rule as `_nros_bounds_publish_payload_classes`.
pub const DERIVED_PAYLOAD_ENV_KEYS: &[&str] = &[
    "NROS_SUBSCRIBER_BUFFER_BYTES",
    "NROS_ZENOH_MAX_LARGE_SUBSCRIBERS",
    "NROS_ZENOH_SUBSCRIBER_LARGE_BYTES",
];

/// Issue 1233 — the CLOSURE-basis key, which is a THIRD group for a third
/// reason.
///
/// [`DERIVED_PAYLOAD_ENV_KEYS`] is derived over what the leaf SUBSCRIBES to;
/// this one may not be. `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` is one global `RX_BUF`
/// for every entity and is also `DEFAULT_TX_BUF`, so a type the leaf only
/// PUBLISHES still has to fit — the same rule `NanoRosMessageBounds.cmake`
/// states at the derivation ("BASIS `closure`, always. Narrowing this one is
/// the under-derivation."). It therefore refuses on inputs the payload join
/// accepts, and would be unreadable inside either list above.
pub const DERIVED_CLOSURE_ENV_KEYS: &[&str] = &["NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES"];

/// `ZPICO_MAX_QUERYABLES` is never stated here as a COUNT: the consumer
/// derives it from the FACTS this road carries (RFC-0098 D7, phase-445 W1).
///
/// `nros-zpico-build` sizes the queryable table from the sizing descriptor's
/// `[image] service_server_queryables` + `model_nodes` + `infra_families`,
/// adding the parameter and lifecycle costs defined
/// beside the code that registers them. Carrying the facts rather than the
/// count is issue 0460's rule: a count computed here would have to restate
/// those costs, and a second statement of them is how they drift.
///
/// Until phase-445 W1 this was ~~`NOT_DERIVED_NEEDS_INFRA_COUNT`~~, and the knob
/// was simply withheld: the inventory this road builds comes from the probe or
/// a `[[component]] entities` declaration, which cannot see whether the image
/// carries the parameter and lifecycle service families, so a bare count was
/// SHORT for any image with param services — a registration failure at boot,
/// not a smaller pool. The esp32 leaves hand-set it to 2 to fit DRAM. The
/// facts close that gap ([`leaf_infra`]): the infrastructure half comes from
/// the leaf's resolved model UNIONED with the service features its manifest
/// enables, and the application half from the same inventory every other
/// derived knob here comes from. A leaf with no readable model gets no facts,
/// and the consumer keeps its undeclared budget (8 embedded / 32 hosted) —
/// large, never short.
const QUERYABLES_DERIVED_BY_CONSUMER: &str = "NROS_ZENOH_MAX_QUERYABLES";

/// `ZPICO_MAX_LIVELINESS` is not stated here either -- for the same cause and,
/// since issue 1713, with the same remedy.
///
/// `DerivedEntityKnobs::max_liveliness` is one token per session entity, and
/// every parameter or lifecycle service server is a session entity: it
/// declares a token exactly as an application server does. This road's
/// inventory cannot see those families, so a count from it would be SHORT for
/// any image carrying them.
///
/// Until 1713 nothing completed it either, and the knob kept the zpico default
/// of 16, which this comment called "larger and safe". It was neither:
/// `linux_rust_qos` (two nodes, `param_services` and a `[lifecycle]` block)
/// needs 24, and eight of its parameter services failed `declare failed
/// (Full)` -- working, and invisible to `ros2 service list`. Now
/// `nros-zpico-build` completes the pool from the SAME `NROS_DECLARED_*`
/// facts the queryable table uses (node count, parameter and lifecycle
/// families), plus the descriptor's `[image] entity_liveliness_tokens` where
/// one is named. The Zephyr resolver road states the whole count, from an
/// inventory composed with the model.
const LIVELINESS_DERIVED_BY_CONSUMER: &str = "NROS_ZENOH_MAX_LIVELINESS";

/// Render the gitignored `[env]` sidecar for a derived budget.
pub fn render_env_sidecar(
    knobs: &crate::entity_inventory::DerivedEntityKnobs,
    payload: &crate::leaf_payload_classes::PayloadClasses,
    take: &crate::leaf_take_buffer::TakeBuffer,
    source: &str,
) -> String {
    let mut s = String::new();
    // History: issue 0827 (the generated sidecar). Ids stay in these source
    // comments, not in the file a user opens (issue 2443).
    s.push_str("# GENERATED by `nros configure` — DO NOT EDIT.\n#\n");
    s.push_str(
        "# Pool budgets derived from what this leaf's components DECLARE, read\n\
         # from the metadata probe's output. The counting rules are\n\
         # `nros_cli_core::entity_inventory` — the same ones a CMake image gets,\n\
         # so a cargo leaf and a configured image cannot disagree.\n#\n",
    );
    s.push_str(
        "# NOT committed, and it must not be: it is derived from a probe output\n\
         # that is itself per-host and gitignored. A fresh clone regenerates both\n\
         # with `nros configure`.\n#\n",
    );
    s.push_str(&format!("# source: {source}\n"));
    s.push_str(
        "#\n# An environment value the caller sets WINS over this file: cargo's `[env]`\n\
         # does not override an already-set variable unless `force = true`, which\n\
         # this deliberately does not use. A number a human states beats a number\n\
         # derived on their behalf.\n\n",
    );
    s.push_str(&format!(
        "# `{QUERYABLES_DERIVED_BY_CONSUMER}` is not stated as a count: `nros-zpico-build` sizes\n"
    ));
    s.push_str("# it from this leaf's sizing descriptor (its service servers, node count and\n");
    // issue 0460
    s.push_str("# parameter / lifecycle families), adding those families' costs itself.\n\n");
    // phase-412 W2 / issue 1713 — the liveliness pool, completed by the same
    // consumer from the same facts: every runtime server above also declares
    // a liveliness token, so a count from this road would be short.
    s.push_str(&format!(
        "# `{LIVELINESS_DERIVED_BY_CONSUMER}` is not stated either, for the same reason:\n"
    ));
    s.push_str("# every one of those runtime servers also declares a liveliness token,\n");
    s.push_str("# so `nros-zpico-build` completes it from the same descriptor.\n\n");
    // issue 1015 (the floor), issue 1033 (the XRCE heap cost)
    s.push_str(
        "# The two `NROS_ZENOH_MAX_*` rows are FLOORED AT ONE: they size fixed C arrays in\n\
         # `zpico.c`, where zero is not a smaller pool. The floor is\n\
         # applied here, at the consumer, and not in the derivation -- the same\n\
         # derived counts reach the XRCE pools, where zero IS the answer and is\n\
         # worth 33,296 bytes of heap a slot.\n\n",
    );
    s.push_str("[env]\n");
    let floor = crate::entity_inventory::c_array_pool_floor;
    let vals: BTreeMap<&str, usize> = BTreeMap::from([
        ("NROS_EXECUTOR_ACTION_CLIENTS", knobs.heavy_slots),
        ("NROS_EXECUTOR_MAX_CBS", knobs.max_cbs),
        // issue 1233 — one node per declared component, unfloored like the
        // three counts around it: the floor belongs to the consumer that names
        // the knob, and this one sizes Rust tables where a short count is a
        // named `NodeTableFull`, not a `#error`.
        ("NROS_EXECUTOR_MAX_NODES", knobs.max_nodes),
        // issue 1198 — unfloored for the same reason, and it cannot reach zero
        // anyway: the derivation refuses an image with no components, so
        // `max_sc >= 2` (the reserved slot 0 plus that image's one).
        ("NROS_EXECUTOR_MAX_SC", knobs.max_sc),
        ("NROS_RMW_SUBSCRIBER_SLOTS", knobs.max_subscribers),
        // issue 1130 — unfloored: the cell registries are Rust arrays, and a
        // zero-capacity one is an empty registry, not a `#error`.
        ("NROS_RUNTIME_MAX_CELL_ENTITIES", knobs.max_cell_entities),
        ("NROS_ZENOH_MAX_PUBLISHERS", floor(knobs.max_publishers)),
        ("NROS_ZENOH_MAX_SUBSCRIBERS", floor(knobs.max_subscribers)),
    ]);
    for (k, v) in &vals {
        s.push_str(&format!("{k} = \"{v}\"\n"));
    }
    // phase-496 W1 -- the monitor tables, only when a model was counted.
    // Unfloored: zero rows is an empty inline array, not a `#error`.
    if let (Some(rows), Some(ages)) = (knobs.max_monitors, knobs.max_age_monitors) {
        s.push_str(&format!("NROS_EXECUTOR_MAX_AGE_MONITORS = \"{ages}\"\n"));
        s.push_str(&format!("NROS_EXECUTOR_MAX_MONITORS = \"{rows}\"\n"));
    }
    // Issue 1125 — the payload classes, from the second inventory. Appended to
    // the same `[env]` table rather than given their own: cargo merges nothing
    // across tables, and a leaf reads one environment.
    match payload {
        crate::leaf_payload_classes::PayloadClasses::Derived(p) => {
            s.push('\n');
            // issue 1125; the unfloored class index is phase-403 W4
            s.push_str(&format!(
                "# Payload classes, derived over the {} subscribing entit{} this leaf\n\
                 # declares. `large_count = 0` is an ANSWER -- it says every\n\
                 # type this leaf receives fits the small class, and `LARGE_PAYLOADS`\n\
                 # becomes zero bytes instead of RING_DEPTH x LARGE_SIZE. It is NOT\n\
                 # floored: `alloc_payload_block` bounds-checks the class index before it\n\
                 # subscripts the pool, so a zero-length one is never indexed\n\
                 # (which is why the floor above does not apply here).\n",
                p.subscribed,
                if p.subscribed == 1 { "y" } else { "ies" }
            ));
            s.push_str(&format!(
                "NROS_ZENOH_MAX_LARGE_SUBSCRIBERS = \"{}\"\n",
                p.large_count
            ));
            // The small BLOCK moves with the count, and must: the shim routes
            // on `min(threshold, SUBSCRIBER_BUFFER_SIZE)` (issue 0841), so a
            // count derived against the 2048 split is only sound while the
            // block is sized to hold what that split called small.
            if p.small_max > 0 {
                s.push_str(&format!(
                    "NROS_SUBSCRIBER_BUFFER_BYTES = \"{}\"\n",
                    p.small_max
                ));
            }
            if p.large_count > 0 && p.large_max > 0 {
                s.push_str(&format!(
                    "NROS_ZENOH_SUBSCRIBER_LARGE_BYTES = \"{}\"\n",
                    p.large_max
                ));
            }
        }
        crate::leaf_payload_classes::PayloadClasses::Refused { reason } => {
            s.push_str("\n# Payload classes NOT derived; the crate defaults, which\n");
            s.push_str("# are LARGE rather than wrong, stand. A pool short of what this leaf\n");
            s.push_str("# receives is a SubscriberCreationFailed, not a smaller pool.\n");
            for line in reason.lines() {
                s.push_str(&format!("#   {line}\n"));
            }
        }
    }

    // Issue 1233 — the take buffer, over the linked CLOSURE and not over the
    // subscribed set. Appended to the same `[env]` table for the same reason
    // the payload classes are: cargo merges nothing across tables.
    match take {
        crate::leaf_take_buffer::TakeBuffer::Derived(rx) => {
            s.push_str(
                "\n# The runtime take buffer, derived over every type in this leaf's\n\
                 # `generated/` CLOSURE -- NOT over what it subscribes to.\n\
                 # `RX_BUF` is one global size for every entity and aliases DEFAULT_TX_BUF,\n\
                 # so a type this leaf only PUBLISHES still has to fit. It also feeds\n\
                 # `nros-node`'s arena model, so the arena moves with it.\n",
            );
            s.push_str(&format!(
                "NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES = \"{rx}\"\n"
            ));
        }
        crate::leaf_take_buffer::TakeBuffer::Refused { reason } => {
            s.push_str(
                "\n# The take buffer is NOT derived; the crate default stands.\n\
                 # Refusing keeps the size this leaf already had -- a maximum computed\n\
                 # from a partial closure can be SMALLER than a type the image sends,\n\
                 # which is a runtime `BufferTooSmall` rather than a build error.\n",
            );
            for line in reason.lines() {
                s.push_str(&format!("#   {line}\n"));
            }
        }
    }
    s
}

/// Which runtime service families a leaf's MANIFEST compiles in:
/// `(param_services, lifecycle_services)`.
///
/// A single-package leaf chooses them with cargo features on its own `nros`
/// dependency (`features = ["lifecycle-services"]`), not with `[system]
/// features` — so its model can say `none` about an image that registers five
/// lifecycle queryables at boot. Any feature string in the manifest naming the
/// family counts (`"param-services"`, `"nros/param-services"`), whether in a
/// dependency's `features` or in `[features]`: over-reading one only reserves
/// slots, while missing one is a registration failure at boot.
pub fn manifest_infra(leaf: &Path) -> (bool, bool) {
    let Ok(text) = std::fs::read_to_string(leaf.join("Cargo.toml")) else {
        return (false, false);
    };
    let Ok(doc) = text.parse::<toml::Table>() else {
        return (false, false);
    };
    let mut strings: Vec<String> = Vec::new();
    let push_features = |v: &toml::Value, out: &mut Vec<String>| {
        if let Some(arr) = v.get("features").and_then(|f| f.as_array()) {
            out.extend(arr.iter().filter_map(|s| s.as_str().map(str::to_string)));
        }
    };
    let mut dep_tables: Vec<&toml::Value> = ["dependencies", "build-dependencies"]
        .iter()
        .filter_map(|k| doc.get(*k))
        .collect();
    if let Some(targets) = doc.get("target").and_then(|t| t.as_table()) {
        for t in targets.values() {
            dep_tables.extend(t.get("dependencies"));
        }
    }
    for deps in dep_tables.into_iter().filter_map(|t| t.as_table()) {
        for spec in deps.values() {
            push_features(spec, &mut strings);
        }
    }
    if let Some(features) = doc.get("features").and_then(|f| f.as_table()) {
        for v in features.values().filter_map(|v| v.as_array()) {
            strings.extend(v.iter().filter_map(|s| s.as_str().map(str::to_string)));
        }
    }
    let has = |family: &str| strings.iter().any(|s| s.ends_with(family));
    (has("param-services"), has("lifecycle-services"))
}

/// RFC-0098 D7 / phase-445 W1 -- the runtime service families a cargo LEAF's
/// image builds, from two sources, each for the half it can answer:
///
/// * the leaf's resolved MODEL: the families its `[system] features` declare,
///   and its node count;
/// * its MANIFEST ([`manifest_infra`]), UNIONED in, because a leaf picks those
///   families with cargo features. Same union rule as `InfraServices`: either
///   source declaring a family declares it.
///
/// `None` with no resolved model: nothing says which families the image has,
/// and the consumer keeps its undeclared budget (both assumed), the large
/// direction.
///
/// This rode to the consumers as the ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ carrier
/// until phase-486, which retired it onto the leaf's sizing descriptor
/// (`[image] infra_families`, written from this same function). It is NOT the
/// descriptor's `[params] store` view (`sizing_descriptor::leaf_store_infra`),
/// which keeps `param_services` only where the manifest compiles it in: a spare
/// queryable slot is cheap, a store is not (issue 1706).
pub fn leaf_infra(
    model: Option<&nros_orchestration_ir::overlay::LoadedModel>,
    manifest: (bool, bool),
) -> Option<crate::entity_inventory::InfraServices> {
    model.map(|m| {
        let mut infra = crate::entity_inventory::InfraServices::from_model(m);
        infra.param_services |= manifest.0;
        infra.lifecycle |= manifest.1;
        infra
    })
}

/// The leaf's resolved SystemModel, or `None` when `nros sync` has not
/// resolved one.
///
/// phase-454 W12 split this out of the old ~~`leaf_model_facts`~~: the sizing
/// descriptor needs the MODEL itself (`contract_join` reads its per-endpoint QoS and its
/// per-node remaps), not the `NROS_DECLARED_*` projection of it. Split rather
/// than duplicated — the two callers read the file separately, which is fine,
/// but they must agree about WHICH file and about what an unreadable one means,
/// and a second copy of this resolution is how the facts and the rows would
/// come to describe different resolutions of one bringup.
// Issue 2700 -- read FOR `image`, so every switch reader of it answers for the
// image being built rather than for the system list.
pub fn leaf_model(
    leaf: &Path,
    image: Option<&str>,
) -> Option<nros_orchestration_ir::overlay::LoadedModel> {
    let path = match leaf_model_path(leaf) {
        Ok(Some(p)) => p,
        Ok(None) => return None,
        // phase-460 W1 follow-up -- a refused or stale model states no fact.
        // Said once here; `nros build` refuses the leaf outright
        // (`plan_single_package`).
        Err(r) => {
            eprintln!(
                "warning: {}: {r}\n  The backend keeps its undeclared budgets.",
                leaf.display()
            );
            return None;
        }
    };
    match crate::orchestration::model_ingest::load_model(&path, image) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!(
                "warning: {}: cannot read the resolved model for entity facts ({e}); the \
                 backend keeps its undeclared queryable budget",
                path.display()
            );
            None
        }
    }
}

/// phase-460 W1 follow-up -- the leaf's resolved model, through the gated
/// door (`model_gate::open`): `Ok(None)` when the leaf has no
/// `system.toml` or `nros sync` has written no model, `Err` when sync refused
/// it or its provenance no longer holds. It used to take
/// `resolve_model_path`'s first existing file unchecked.
pub fn leaf_model_path(
    leaf: &Path,
) -> Result<Option<std::path::PathBuf>, crate::model_gate::Refusal> {
    use nros_orchestration_ir::model_location;
    if !leaf
        .join(nros_orchestration_ir::leaf_system::SYSTEM_TOML)
        .is_file()
    {
        return Ok(None);
    }
    let Ok(rel) = model_location::launch_to_model_rel(leaf, None, &[]) else {
        return Ok(None);
    };
    crate::model_gate::open(leaf, &rel)
}

/// What a leaf's derived `[env]` is: the rendered sidecar (for the per-leaf
/// `.cargo/` road W6 deletes) and every row as a map (for the image's
/// `build/<image>/nros-cargo.toml`).
#[derive(Debug, Default)]
pub struct LeafEnv {
    /// The sidecar body, when the inventory derived a budget.
    pub sidecar: Option<String>,
    /// Every `[env]` row: the derived pools and the facts.
    pub env: BTreeMap<String, String>,
}

/// Issue 0827 + phase-445 W1 — a leaf's derived `[env]`, ONE computation for
/// both roads that read it (the sync sidecar and the settings file).
///
/// `who` prefixes the diagnostics (`sync`, `nros build`).
///
/// No sidecar on every path that is not a confident derivation, and the cases
/// are deliberately different from each other:
///
/// * no `metadata/` directory, or no probeable component in it — nothing ran, so
///   there is nothing to say;
/// * the inventory REFUSES (`Derivation::Refused`) — it says why, and a refusal
///   is not a budget;
/// * a parse failure — reported, and then treated as "no sidecar", because a
///   budget derived from a half-read probe can be SHORT, and short halts the
///   board. The leaf keeps the crate defaults, which are large rather than wrong.
///
/// The facts are returned in `env` even then: they come from the model and the
/// manifest, and stand without an inventory.
pub fn leaf_env(leaf: &Path, image: Option<&str>, who: &str) -> LeafEnv {
    use crate::entity_inventory::Derivation;

    let (mut inv, unprobeable) = match inventory_for_leaf(leaf) {
        Ok(v) => v,
        Err(e) => {
            eprintln!(
                "{who}: {}: cannot derive pool budgets ({e}); leaving the crate defaults in place",
                leaf.display()
            );
            return LeafEnv {
                sidecar: None,
                env: BTreeMap::new(),
            };
        }
    };
    if inv.is_empty() {
        // An unprobeable component is why a leaf can have `metadata/` and still
        // get no budget. Say so once rather than leaving it to be inferred from
        // an absent file (issue 1061).
        if !unprobeable.is_empty() {
            eprintln!(
                // issue 1061.
                "{who}: {}: {} component(s) are un-probeable, so pool budgets stay at the crate \
                 defaults: {}",
                leaf.display(),
                unprobeable.len(),
                unprobeable.join(", ")
            );
        }
        return LeafEnv {
            sidecar: None,
            env: BTreeMap::new(),
        };
    }
    with_leaf_frame(leaf, image, &mut inv);
    match inv.derive() {
        Derivation::Derived(knobs) => {
            // Issue 1125 — the payload classes need a SECOND inventory (the
            // per-type bounds `nros sync` has already written into
            // `generated/`), so they are computed here and refuse
            // independently: an entity budget can derive while a subscribed
            // type carries no bound, and the reverse cannot happen.
            let payload = crate::leaf_payload_classes::payload_classes_for_leaf(leaf, &inv);
            if let crate::leaf_payload_classes::PayloadClasses::Refused { reason } = &payload {
                // Issue 2093 -- `LARGE_PAYLOADS` is nros-rmw-zenoh's pool, so
                // naming it to a leaf none of whose images is zenoh points at a
                // knob nothing in that image reads. The refusal itself still
                // applies: the small class is also the executor's receive
                // region (`NROS_SUBSCRIBER_BUFFER_BYTES`), on every backend.
                let kept = if leaf_reports_zenoh_knob(leaf) {
                    "`LARGE_PAYLOADS`"
                } else {
                    "`NROS_SUBSCRIBER_BUFFER_BYTES`"
                };
                crate::build_notes::detail(format!(
                    // issue 1125.
                    "{who}: {}: payload classes not derived, so {kept} keeps the \
                     crate default: {reason}",
                    leaf.display()
                ));
            }
            // Issue 1233 — a THIRD basis: the take buffer is derived over the
            // leaf's whole `generated/` closure, so it refuses on inputs the
            // payload join accepts and accepts inputs it refuses (a leaf that
            // subscribes to nothing still links types it publishes).
            let take = crate::leaf_take_buffer::take_buffer_for_leaf(leaf);
            if let crate::leaf_take_buffer::TakeBuffer::Refused { reason } = &take {
                crate::build_notes::detail(format!(
                    // issue 1233.
                    "{who}: {}: take buffer not derived, so `RX_BUF` keeps the crate \
                     default: {reason}",
                    leaf.display()
                ));
            }
            let body = render_env_sidecar(&knobs, &payload, &take, &inv.source);
            let env = env_rows(&body);
            LeafEnv {
                sidecar: Some(body),
                env,
            }
        }
        other => {
            crate::build_notes::detail(format!(
                "{who}: {}: pool budgets not derived ({}); crate defaults stay",
                leaf.display(),
                other.tag()
            ));
            LeafEnv {
                sidecar: None,
                env: BTreeMap::new(),
            }
        }
    }
}

/// Issue 1743 -- give the leaf's inventory the service families its FACTS
/// declare, before it derives.
///
/// The probe sees the user's entities and never the runtime's, so a leaf
/// inventory derived without this counts neither family -- and the counts this
/// road STATES then come out short of what the registration creates: the
/// lifecycle family's `~/transition_event` publisher is missing from
/// `ZPICO_MAX_PUBLISHERS` (issue 1587's term) and the executor's own node from
/// `NROS_EXECUTOR_MAX_NODES`. The queryable and liveliness pools were never
/// at risk here (their consumer completes them from the same facts), which is
/// why this stayed invisible. The families are the ones the leaf's descriptor
/// states (model UNIONED with the manifest's features, [`leaf_infra`]), so the
/// inventory and the descriptor describe one image. `None`, no change: an
/// undescribed leaf keeps the inventory it always had.
pub fn with_fact_infra(
    inv: &mut EntityInventory,
    infra: Option<crate::entity_inventory::InfraServices>,
) {
    if let Some(infra) = infra {
        let had = inv.infra();
        inv.set_infra(had.union(crate::entity_inventory::InfraServices {
            launch_seeds_params: had.launch_seeds_params,
            ..infra
        }));
    }
}

/// Issue 2364 -- the frame facts a probe cannot see, from the leaf's own
/// model and manifest: the contract-monitor row counts (phase-496 W1), the
/// authored sched task count, and the service families the image builds
/// ([`with_fact_infra`] over [`leaf_infra`], issue 1743).
///
/// ONE spelling for every reader of a leaf's inventory: the cargo `[env]`
/// sidecar ([`leaf_env`]), the Zephyr west fragment
/// (`nros ws west-leaf-sizing`, issue 1662) and the sizing descriptor both
/// roads write (`sizing_descriptor::write_for_leaf`). Each applied its own
/// subset -- the `[env]` road the monitors and families, the west fragment the
/// monitors alone, the descriptor none -- so one declaration gave three
/// answers. A model with no contract says nothing about monitors or sched
/// tasks (the predicate `from_model` applies on the model road too), and a leaf
/// with no model keeps the inventory it always had.
pub fn with_leaf_frame(leaf: &Path, image: Option<&str>, inv: &mut EntityInventory) {
    let model = leaf_model(leaf, image);
    with_model_frame(inv, model.as_ref(), manifest_infra(leaf));
}

/// [`with_leaf_frame`] over an already-read model and the manifest's
/// `(param_services, lifecycle)` features.
pub fn with_model_frame(
    inv: &mut EntityInventory,
    model: Option<&nros_orchestration_ir::overlay::LoadedModel>,
    manifest: (bool, bool),
) {
    if let Some(m) = model.and_then(|m| EntityInventory::from_model("leaf model", m)) {
        if let Some((rows, ages)) = m.monitor_rows() {
            inv.set_monitor_rows(rows, ages);
        }
        inv.set_sched_tasks(inv.sched_tasks().max(m.sched_tasks()));
    }
    with_fact_infra(inv, leaf_infra(model, manifest));
}

/// The string rows of a rendered sidecar's `[env]`, read back rather than
/// re-spelled, so the renderer stays the one place the knob names live.
pub fn env_rows(body: &str) -> BTreeMap<String, String> {
    body.parse::<toml::Value>()
        .ok()
        .and_then(|v| v.get("env").and_then(|e| e.as_table()).cloned())
        .map(|t| {
            t.into_iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// Issue 2093 -- whether a knob that belongs to the ZENOH backend is this
/// leaf's to report on: some image of the leaf resolves to zenoh, or the leaf
/// states nothing readable (an unknown backend keeps the report, because hiding
/// it from the image it DOES apply to is the worse error).
///
/// The cargo-leaf twin of cmake's `nros_image_reports_backend_knob`. Resolved
/// per image through `SystemToml::resolved_rmw`, the same ladder `nros build`
/// uses, so `[image_defaults]` and the `[system] rmw` fallback (itself
/// defaulting to zenoh) answer here exactly as they do for the build.
fn leaf_reports_zenoh_knob(leaf: &Path) -> bool {
    let Ok(raw) = nros_system_include::read_to_string(
        leaf.join(nros_orchestration_ir::leaf_system::SYSTEM_TOML),
    ) else {
        return true;
    };
    match toml::from_str::<crate::orchestration::cargo_metadata_schema::SystemToml>(&raw) {
        Ok(sys) => system_reports_backend_knob(&sys, "zenoh"),
        Err(_) => true,
    }
}

/// The rule behind [`leaf_reports_zenoh_knob`], over a parsed `system.toml`.
fn system_reports_backend_knob(
    sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
    backend: &str,
) -> bool {
    if sys.image.is_empty() {
        return sys.resolved_rmw(None, None) == backend;
    }
    sys.image
        .keys()
        .any(|id| sys.resolved_rmw(Some(id), None) == backend)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub #7683 -- a leaf whose component's launch variants differ in
    /// structure (A: more timers, B: more publishers; the component file
    /// copies A without dominating) is sized PER KIND from both: three timers
    /// AND four publishers. A missing variant refuses the leaf.
    #[test]
    fn a_leaf_folds_every_launch_variant_per_kind() {
        let td = tempfile::tempdir().unwrap();
        let md = td.path().join("metadata");
        std::fs::create_dir_all(md.join("controller.variants")).unwrap();
        let doc = |timers: usize, pubs: usize| {
            let arr = |p: &str, n: usize| {
                (0..n)
                    .map(|i| format!(r#"{{"id":"{p}{i}"}}"#))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            format!(
                r#"{{"package":"ctl_pkg","component":"controller","nodes":[{{
                    "publishers":[{}],"subscribers":[],"timers":[{}]}}]}}"#,
                arr("p", pubs),
                arr("t", timers)
            )
        };
        let (a, b) = (doc(3, 0), doc(1, 4));
        let mut top: serde_json::Value = serde_json::from_str(&a).unwrap();
        top["variants"] = serde_json::json!({"ids": ["aaaaaaaaaaaa", "bbbbbbbbbbbb"],
            "copy_of": "aaaaaaaaaaaa", "dominates": false});
        std::fs::write(md.join("controller.json"), top.to_string()).unwrap();
        std::fs::write(md.join("controller.variants/aaaaaaaaaaaa.json"), &a).unwrap();
        let err = format!("{:#}", inventory_for_leaf(td.path()).unwrap_err());
        assert!(err.contains("bbbbbbbbbbbb"), "{err}");

        std::fs::write(md.join("controller.variants/bbbbbbbbbbbb.json"), &b).unwrap();
        let (inv, _) = inventory_for_leaf(td.path()).unwrap();
        let rows = inv.components();
        assert_eq!(rows.len(), 1, "one component, not one per variant");
        let count = |k: EntityKind| {
            rows[0]
                .declaration
                .entities()
                .iter()
                .filter(|e| e.kind == k)
                .count()
        };
        assert_eq!(count(EntityKind::Timer), 3, "A's timers");
        assert_eq!(count(EntityKind::Publisher), 4, "B's publishers");
    }

    /// #6614 -- the C/C++ recorder's shape for one action: its five
    /// runtime-created parts under `<base>/_action/`, as the probe wrote them
    /// for the services-and-actions tutorial.
    fn action_parts_doc(server: bool, extra: &str) -> String {
        let svc = |n: &str, pkg: &str, ty: &str, kind: &str, i: u32| {
            format!(
                r#"{{"id":"/fibonacci/_action/{n}#{i}","unresolved_name":{{"value":"/fibonacci/_action/{n}","kind":"absolute"}},"interface":{{"package":"{pkg}","name":"{ty}","kind":"{kind}"}},"creator":"runtime"}}"#
            )
        };
        let topic = |n: &str, pkg: &str, ty: &str, i: u32| {
            format!(
                r#"{{"id":"/fibonacci/_action/{n}#{i}","unresolved_topic":{{"value":"/fibonacci/_action/{n}","kind":"absolute"}},"interface":{{"package":"{pkg}","name":"{ty}","kind":"action"}},"creator":"runtime"}}"#
            )
        };
        let services = [
            svc(
                "send_goal",
                "example_interfaces",
                "action/Fibonacci_SendGoal",
                "action",
                1,
            ),
            svc("cancel_goal", "action_msgs", "srv/CancelGoal", "service", 2),
            svc(
                "get_result",
                "example_interfaces",
                "action/Fibonacci_GetResult",
                "action",
                3,
            ),
        ]
        .join(",");
        let feedback = topic(
            "feedback",
            "example_interfaces",
            "action/Fibonacci_FeedbackMessage",
            4,
        );
        let node = if server {
            format!(
                r#""services":[{services}],"publishers":[{feedback},{}]"#,
                topic("status", "action_msgs", "msg/GoalStatusArray", 5)
            )
        } else {
            format!(r#""service_clients":[{services}],"subscribers":[{feedback}]"#)
        };
        format!(r#"{{"package":"p","component":"c","language":"cpp","nodes":[{{{node}{extra}}}]}}"#)
    }

    fn rows(doc: &str) -> Vec<(EntityKind, Option<String>, Option<String>, bool)> {
        let (_, _, d) = declaration_from_probe(doc).unwrap();
        d.entities()
            .iter()
            .map(|e| {
                (
                    e.kind,
                    e.type_name.clone(),
                    e.source_topic.clone(),
                    e.probe.is_some_and(|p| p.runtime_created),
                )
            })
            .collect()
    }

    #[test]
    fn a_c_or_cpp_action_is_read_as_one_action_row() {
        let fib = Some("example_interfaces/action/Fibonacci".to_string());
        let at = Some("/fibonacci".to_string());
        assert_eq!(
            rows(&action_parts_doc(true, "")),
            vec![(EntityKind::ActionServer, fib.clone(), at.clone(), false)],
            "the server's five parts fold into one application-created action server"
        );
        assert_eq!(
            rows(&action_parts_doc(false, "")),
            vec![(EntityKind::ActionClient, fib, at, false)],
            "the client's parts fold into one action client"
        );
    }

    /// A node that already states the action (the Rust recorder's shape) keeps
    /// what it has, and a part the APPLICATION created is never folded: only
    /// the recorder's own marking identifies a part.
    #[test]
    fn only_unstated_runtime_parts_fold() {
        let stated = action_parts_doc(
            true,
            r#","actions":[{"id":"act","unresolved_name":{"value":"/fibonacci","kind":"absolute"},"interface":{"package":"example_interfaces","name":"action/Fibonacci","kind":"action"}}]"#,
        );
        let r = rows(&stated);
        assert_eq!(
            r.iter().filter(|x| x.0 == EntityKind::ActionServer).count(),
            1
        );
        assert_eq!(
            r.len(),
            6,
            "the stated action and its five parts, unchanged: {r:?}"
        );

        let by_app = action_parts_doc(true, "").replace(r#","creator":"runtime""#, "");
        let r = rows(&by_app);
        assert!(
            r.iter().all(|x| x.0 != EntityKind::ActionServer),
            "an application endpoint under an `_action/` name is not an action: {r:?}"
        );
        assert_eq!(r.len(), 5);
    }
    use crate::entity_inventory::Derivation;

    /// Issue 2768 -- the cargo leaf road reads what its sidecars record of
    /// the code's declarations: a read is not a declaration, a node is matched
    /// by its `pkg` + `exec`, and one node with no sidecar records nothing.
    #[test]
    fn a_leafs_sidecars_record_each_nodes_declared_parameters() {
        use ros_launch_manifest_model::ParamType;
        let leaf = tempfile::tempdir().unwrap();
        let md = leaf.path().join("metadata");
        std::fs::create_dir_all(&md).unwrap();
        let sidecar = |component: &str, params: &str| {
            format!(
                r#"{{"version": 4, "package": "demo_pkg", "component": "{component}",
                    "language": "rust", "executable": "{component}", "exported_symbol": null,
                    "nodes": [], "callbacks": [], "parameters": [{params}],
                    "trace": {{"generator": "t", "package_manifest": "package.xml",
                               "source_artifacts": []}}}}"#
            )
        };
        let p = |name: &str, ty: &str, read: bool| {
            format!(
                r#"{{"node": "n", "name": "{name}", "type": "{ty}", "default": 0,
                    "read_only": false, "read": {read},
                    "source": {{"artifact": "src/lib.rs", "line": null, "column": null}}}}"#
            )
        };
        std::fs::write(
            md.join("a.json"),
            sidecar(
                "a",
                &[p("gain", "integer", false), p("seen", "integer", true)].join(","),
            ),
        )
        .unwrap();
        std::fs::write(md.join("b.json"), sidecar("b", &p("rate", "double", false))).unwrap();
        let model = |nodes: &str| -> ros_launch_manifest_model::SystemModel {
            serde_yaml_ng::from_str(&format!(
                "meta: {{ version: 1 }}\nstructure:\n  nodes:\n{nodes}"
            ))
            .unwrap()
        };
        let node = |n: &str| {
            format!(
                "    /{n}: {{ scope: s.launch.xml, pkg: demo_pkg, exec: {n}, node_name: {n} }}\n"
            )
        };
        let both = model(&(node("a") + &node("b")));
        let rec = recorded_params_for_leaf(leaf.path(), &both).expect("both nodes recorded");
        assert_eq!(rec["/a"], vec![("gain".to_string(), ParamType::Integer)]);
        assert_eq!(rec["/b"], vec![("rate".to_string(), ParamType::Double)]);

        let with_c = model(&(node("a") + &node("b") + &node("c")));
        assert_eq!(recorded_params_for_leaf(leaf.path(), &with_c), None);
    }

    /// Issue 2093 -- a zenoh-only knob is reported to a leaf only when one of
    /// its images IS zenoh. Each row is (system.toml, expected).
    #[test]
    fn a_zenoh_knob_is_reported_only_to_a_zenoh_leaf() {
        let rows: &[(&str, bool)] = &[
            // `[system] rmw` only, no images.
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"cyclonedds\"\n",
                false,
            ),
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"xrce\"\n",
                false,
            ),
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"zenoh\"\n",
                true,
            ),
            // An image overrides `[system] rmw`, in both directions.
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"zenoh\"\n\n[image.a]\nrmw = \"cyclonedds\"\n",
                false,
            ),
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"cyclonedds\"\n\n[image.a]\nrmw = \"zenoh\"\n",
                true,
            ),
            // `[image_defaults]` is folded in, as the build folds it.
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"zenoh\"\n\n[image_defaults]\nrmw = \"cyclonedds\"\n\n[image.a]\n",
                false,
            ),
            // One zenoh image among several is enough.
            (
                "[system]\nname = \"p\"\ndomain_id = 0\nrmw = \"cyclonedds\"\n\n[image.a]\nrmw = \"cyclonedds\"\n\n[image.b]\nrmw = \"zenoh\"\n",
                true,
            ),
        ];
        for (body, want) in rows {
            let sys: crate::orchestration::cargo_metadata_schema::SystemToml =
                toml::from_str(body).unwrap_or_else(|e| panic!("{body}: {e}"));
            assert_eq!(
                system_reports_backend_knob(&sys, "zenoh"),
                *want,
                "system.toml:\n{body}"
            );
        }
    }

    /// The take buffer these tests are not about. A REFUSAL rather than a
    /// derived number: it leaves the rendered `[env]` with no
    /// `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` row, so a test asserting on the budget
    /// keys sees exactly what it saw before issue 1233.
    fn refused_take() -> crate::leaf_take_buffer::TakeBuffer {
        crate::leaf_take_buffer::TakeBuffer::Refused {
            reason: "not under test".into(),
        }
    }

    const TALKER: &str = r#"{
      "version": 1, "package": "native_talker", "component": "talker",
      "nodes": [{ "id": "talker",
        "publishers": [{"id": "/chatter",
          "interface": {"package": "std_msgs", "name": "msg/String", "kind": "message"}}],
        "timers": [{"id": "on_tick"}],
        "subscribers": [], "services": [], "actions": [] }]
    }"#;

    #[test]
    fn a_publisher_and_a_timer_become_two_decls() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        assert_eq!((pkg.as_str(), comp.as_str()), ("native_talker", "talker"));
        let ents = d.entities();
        assert_eq!(ents.len(), 2, "{ents:?}");
        assert_eq!(ents[0].kind, EntityKind::Publisher);
        assert_eq!(ents[0].type_name.as_deref(), Some("std_msgs/msg/String"));
        assert_eq!(ents[0].name.as_deref(), Some("/chatter"));
        assert_eq!(ents[1].kind, EntityKind::Timer);
    }

    /// Issue 2364 -- the frame facts only a leaf's model and manifest state
    /// (monitor rows, the authored sched task count, the service families)
    /// reach its inventory through ONE helper, and survive the contract join
    /// the sizing descriptor runs, which keeps the probe's frame.
    #[test]
    fn the_leaf_frame_reaches_the_inventory_and_survives_the_join() {
        use ros_launch_manifest_model::{PubContract, SystemModel, TaskDef, TopicWiring};
        let probed = || {
            let mut inv = EntityInventory::new("t");
            let (pkg, component, declaration) = declaration_from_probe(TALKER).unwrap();
            inv.insert(ComponentEntities {
                pkg,
                class: component.clone(),
                component,
                declaration,
            });
            inv
        };
        let mut m = SystemModel::default();
        let ep = "/talker/chatter".to_string();
        m.structure.topics.insert(
            "/chatter".into(),
            TopicWiring {
                msg_type: "std_msgs/msg/Int32".into(),
                publishers: vec![ep.clone()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        m.contracts.pub_endpoints.insert(
            ep,
            PubContract {
                min_rate_hz: Some(10.0),
                ..Default::default()
            },
        );
        for t in ["hi", "lo", "bg"] {
            m.execution.tasks.insert(t.into(), TaskDef::default());
        }
        let model = crate::entity_inventory::bare_without_stock(m);

        // Negative control: no model and no manifest feature, no change.
        let mut bare = probed();
        with_model_frame(&mut bare, None, (false, false));
        assert_eq!(bare.monitor_rows(), None);
        assert_eq!(bare.sched_tasks(), 0);
        assert_eq!(
            bare.infra(),
            crate::entity_inventory::InfraServices::default()
        );

        let mut inv = probed();
        with_model_frame(&mut inv, Some(&model), (false, true));
        assert_eq!(inv.monitor_rows(), Some((1, 0)));
        assert_eq!(inv.sched_tasks(), 3);
        assert!(inv.infra().lifecycle);
        assert!(!inv.infra().param_services);

        let joined = crate::contract_join::join(&inv, &model).inventory;
        assert_eq!(joined.monitor_rows(), Some((1, 0)));
        assert_eq!(joined.sched_tasks(), 3);
        assert!(joined.infra().lifecycle);

        // And the derived knobs move with them: the monitor table, the
        // `/diagnostics` reporter (the lifecycle publisher is on demand, issue
        // 2956, so it claims a token and no publisher slot), and a
        // scheduling-context table for every authored sched task.
        let (Derivation::Derived(before), Derivation::Derived(after)) =
            (probed().derive(), joined.derive())
        else {
            panic!("both derive");
        };
        assert_eq!(before.max_monitors, None);
        assert_eq!(after.max_monitors, Some(1));
        assert_eq!(after.max_publishers, before.max_publishers + 1, "{after:?}");
        assert_eq!(
            after.max_sc,
            1 + 3,
            "slot 0 plus one per sched task: {after:?}"
        );
    }

    /// Issue 1662 -- a leaf whose component lives in a NODE package it
    /// path-depends on (issue 1603's Zephyr split) is probed at
    /// `<leaf>/node/metadata/`, and the leaf's inventory must read it there.
    /// Before 1662 this read only `<leaf>/metadata/` and the inventory was
    /// empty, so neither west lane had anything to size from.
    #[test]
    fn a_node_package_s_probe_is_the_leaf_s_inventory() {
        let td = tempfile::tempdir().unwrap();
        let leaf = td.path();
        std::fs::write(
            leaf.join("Cargo.toml"),
            "[package]\nname = \"img\"\nversion = \"0.1.0\"\n\n\
             [dependencies]\nimg_node = { path = \"node\" }\n\
             outside = { path = \"../elsewhere\" }\n",
        )
        .unwrap();
        let node = leaf.join("node");
        std::fs::create_dir_all(node.join("metadata")).unwrap();
        std::fs::write(node.join("package.xml"), "<package/>").unwrap();
        std::fs::write(node.join("metadata/talker.json"), TALKER).unwrap();

        let (inv, unprobeable) = inventory_for_leaf(leaf).unwrap();
        assert!(unprobeable.is_empty());
        assert!(!inv.is_empty(), "the node package's sidecar was not read");
        let Derivation::Derived(k) = inv.derive() else {
            panic!("derives: {:?}", inv.derive().tag());
        };
        assert_eq!(k.max_publishers, 1, "{k:?}");

        // Negative control: the same sidecar in a directory the leaf does NOT
        // path-depend on is not the leaf's.
        let td2 = tempfile::tempdir().unwrap();
        let leaf2 = td2.path();
        std::fs::write(
            leaf2.join("Cargo.toml"),
            "[package]\nname = \"img\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(leaf2.join("node/metadata")).unwrap();
        std::fs::write(leaf2.join("node/package.xml"), "<package/>").unwrap();
        std::fs::write(leaf2.join("node/metadata/talker.json"), TALKER).unwrap();
        let (inv2, _) = inventory_for_leaf(leaf2).unwrap();
        assert!(inv2.is_empty(), "an unreferenced package was read");
    }

    /// Issue 2650 -- the cargo-leaf road states the longest parameter
    /// description its sidecars watched, by the model road's rule: watched only
    /// when every sidecar watched; a sidecar from before the watch, or an
    /// unprobeable component, makes it unknown; no sidecar leaves it unconsulted.
    #[test]
    fn a_leaf_states_the_description_length_its_sidecars_watched() {
        use crate::entity_inventory::ParamProse;
        let with_len = |n: u64| {
            TALKER.replacen(
                '{',
                &format!("{{\"parameter_description_max_len\": {n},"),
                1,
            )
        };
        let leaf_with = |files: &[(&str, String)]| {
            let td = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(td.path().join("metadata")).unwrap();
            for (name, body) in files {
                std::fs::write(td.path().join("metadata").join(name), body).unwrap();
            }
            td
        };

        let td = leaf_with(&[("a.json", with_len(40)), ("b.json", with_len(12))]);
        let (inv, _) = inventory_for_leaf(td.path()).unwrap();
        assert_eq!(
            inv.param_prose(),
            &ParamProse::Watched {
                description_max_len: 40
            }
        );

        let td = leaf_with(&[("a.json", with_len(40)), ("old.json", TALKER.to_string())]);
        let (inv, _) = inventory_for_leaf(td.path()).unwrap();
        let ParamProse::Unknown(why) = inv.param_prose() else {
            panic!("{:?}", inv.param_prose());
        };
        assert!(why.contains("old.json"), "{why}");

        let td = leaf_with(&[
            ("a.json", with_len(40)),
            ("c.json.unprobeable", String::new()),
        ]);
        let (inv, _) = inventory_for_leaf(td.path()).unwrap();
        assert!(matches!(inv.param_prose(), ParamProse::Unknown(_)));

        let td = tempfile::tempdir().unwrap();
        let (inv, _) = inventory_for_leaf(td.path()).unwrap();
        assert_eq!(inv.param_prose(), &ParamProse::NotConsulted);
    }

    /// Issue 1648 -- a sidecar row carrying the registration observation
    /// lands BOTH halves on its decl: `in_place` and the buffered row the same
    /// registration claimed. A row with neither carries neither.
    #[test]
    fn an_observed_subscription_carries_its_buffered_row() {
        let doc = r#"{
          "version": 4, "package": "p", "component": "c",
          "nodes": [{ "id": "n",
            "subscribers": [
              {"id": "on_a", "unresolved_topic": {"value": "/a", "kind": "absolute"},
               "interface": {"package": "std_msgs", "name": "msg/String", "kind": "message"},
               "in_place": false, "buffered": "unbounded"},
              {"id": "on_b", "unresolved_topic": {"value": "/b", "kind": "absolute"},
               "interface": {"package": "std_msgs", "name": "msg/String", "kind": "message"},
               "in_place": false, "buffered": "typed_bound"},
              {"id": "on_c", "unresolved_topic": {"value": "/c", "kind": "absolute"},
               "interface": {"package": "std_msgs", "name": "msg/String", "kind": "message"}}
            ] }]
        }"#;
        let (_, _, d) = declaration_from_probe(doc).unwrap();
        let rows: Vec<_> = d
            .entities()
            .iter()
            .map(|e| (e.in_place_capable, e.observed_buffered_row))
            .collect();
        use crate::entity_inventory::ObservedBufferedRow::*;
        assert_eq!(
            rows,
            vec![
                (Some(false), Some(Unbounded)),
                (Some(false), Some(TypedBound)),
                (None, None)
            ]
        );
    }

    /// Issue 1743 -- a lifecycle leaf's stated pools carry the family's
    /// publisher and node. Without the facts the probe-only inventory counted
    /// the talker's one publisher and one node, short by exactly those.
    #[test]
    fn the_declared_families_reach_the_stated_pools() {
        let derive = |infra: Option<crate::entity_inventory::InfraServices>| {
            let mut inv = EntityInventory::new("t");
            let (pkg, component, declaration) = declaration_from_probe(TALKER).unwrap();
            inv.insert(ComponentEntities {
                pkg,
                class: component.clone(),
                component,
                declaration,
            });
            with_fact_infra(&mut inv, infra);
            let Derivation::Derived(k) = inv.derive() else {
                panic!("derives");
            };
            k
        };
        // Negative control: no fact, the inventory the leaf always had.
        let families = |param, lifecycle, nodes| {
            Some(crate::entity_inventory::InfraServices {
                param_services: param,
                lifecycle,
                managed_nodes: 0,
                model_nodes: nodes,
                launch_seeds_params: false,
                param_store: false,
                rosout: false,
                sim_time: false,
            })
        };
        let bare = derive(None);
        let none = derive(families(false, false, 0));
        assert_eq!(bare.max_publishers, none.max_publishers);
        assert_eq!(bare.max_nodes, none.max_nodes);
        let lc = derive(families(false, true, 1));
        // Issue 2956 -- `~/transition_event` is on demand: a token, no slot.
        assert_eq!(lc.max_publishers, bare.max_publishers, "~/transition_event");
        assert!(
            lc.max_liveliness > bare.max_liveliness,
            "~/transition_event's token"
        );
        // RFC-0128 D8 -- the machine lives on the component's node.
        assert_eq!(lc.max_nodes, bare.max_nodes, "no node slot of its own");
    }

    // ---- phase-445 W1: the families on the cargo-leaf road ----------------

    fn leaf_model_with(features: &str) -> nros_orchestration_ir::overlay::LoadedModel {
        nros_orchestration_ir::overlay::LoadedModel::from_legacy_yaml(&format!(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /talker:\n      scope: root\n\
             \n      pkg: demo\n      exec: talker\nexecution:\n  features: [{features}]\n"
        ))
        .map(|mut m| {
            m.overlay.node_interfaces = crate::entity_inventory::stock_unless_named(features);
            m
        })
        .expect("test model parses")
    }

    /// The safety property. A leaf picks the service families with CARGO
    /// features, so a model saying `none` about an image whose manifest enables
    /// `lifecycle-services` would size a table five short — a registration
    /// failure at boot. Either source declaring a family declares it.
    #[test]
    fn a_manifest_enabled_service_family_is_unioned_into_the_model_fact() {
        use nros_sizing_descriptor::InfraFamilies;
        let tag = |m: &nros_orchestration_ir::overlay::LoadedModel, manifest| {
            let i = leaf_infra(Some(m), manifest).expect("a model states the families");
            InfraFamilies::from_switches(i.param_services, i.lifecycle, i.rosout, i.sim_time)
        };
        let none = leaf_model_with("");
        assert_eq!(tag(&none, (false, true)), InfraFamilies::Lifecycle);
        assert_eq!(tag(&none, (true, true)), InfraFamilies::ParamLifecycle);
        assert_eq!(tag(&none, (false, false)), InfraFamilies::None);
        let param = leaf_model_with("param_services");
        // phase-556 W13 -- `param_services` comes with `/rosout` and (W11)
        // the `/clock` time source.
        assert_eq!(
            tag(&param, (false, true)),
            InfraFamilies::ParamLifecycleRosoutClock
        );
        assert_eq!(
            leaf_infra(Some(&param), (false, false))
                .unwrap()
                .model_nodes,
            1,
            "the model's node count rides along"
        );
    }

    /// No model, no families: ABSENT is what the consumer reads as "both
    /// families present", the large direction. Inventing `none` here would be
    /// the short one.
    #[test]
    fn no_model_states_no_infrastructure_fact() {
        assert!(leaf_infra(None, (true, true)).is_none());
    }

    #[test]
    fn manifest_infra_reads_dependency_and_feature_tables() {
        let td = tempfile::tempdir().unwrap();
        write_manifest(
            td.path(),
            r#"
[package]
name = "p"
[features]
default = ["lifecycle"]
lifecycle = ["nros/lifecycle-services"]
[dependencies]
nros = { version = "*", features = ["alloc", "param-services"] }
"#,
        );
        assert_eq!(manifest_infra(td.path()), (true, true));
        write_manifest(
            td.path(),
            "[package]\nname = \"p\"\n# param-services in a comment is not a feature\n\
             [dependencies]\nnros = { version = \"*\", features = [\"std\"] }\n",
        );
        assert_eq!(manifest_infra(td.path()), (false, false));
    }

    /// The sidecar says where `ZPICO_MAX_QUERYABLES` comes from and never
    /// states it as a count (issue 0460), nor carries a `NROS_DECLARED_*` fact:
    /// the node count (phase-486 W9) and the families (phase-486) ride the
    /// leaf's sizing descriptor.
    #[test]
    fn the_sidecar_states_no_queryable_count_and_carries_no_fact() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!()
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Derived(Default::default());
        let out = render_env_sidecar(&k, &payload, &refused_take(), "t");
        let rows = env_rows(&out);
        assert!(
            rows.keys().all(|k| !k.starts_with("NROS_DECLARED_")),
            "no carrier rides the sidecar: {out}"
        );
        assert!(!rows.contains_key("NROS_ZENOH_MAX_QUERYABLES"), "{out}");
    }

    /// The probe running and finding nothing is a STATEMENT, not an absence.
    #[test]
    fn an_empty_probe_is_none_not_absent() {
        let (_, _, d) = declaration_from_probe(
            r#"{"package":"p","component":"c","nodes":[{"id":"n","publishers":[]}]}"#,
        )
        .unwrap();
        assert_eq!(d.tag(), "none");
        assert!(d.entities().is_empty());
    }

    /// Every key in the table reaches a kind. A kind handled here and forgotten
    /// there is how a pool silently goes short.
    #[test]
    fn every_probe_key_maps_to_a_kind() {
        let doc = r#"{"package":"p","component":"c","nodes":[{
          "publishers":[{"id":"a"}], "subscribers":[{"id":"b"}], "timers":[{"id":"c"}],
          "services":[{"id":"d"}], "service_clients":[{"id":"e"}],
          "actions":[{"id":"f"}], "action_clients":[{"id":"g"}] }]}"#;
        let (_, _, d) = declaration_from_probe(doc).unwrap();
        let kinds: Vec<_> = d.entities().iter().map(|e| e.kind).collect();
        for (_, want) in NODE_ENTITY_KEYS {
            assert!(
                kinds.contains(want),
                "{want:?} never produced by {NODE_ENTITY_KEYS:?}"
            );
        }
        assert_eq!(kinds.len(), NODE_ENTITY_KEYS.len());
    }

    /// An unreadable row REFUSES. Deriving a budget from a partial read is how
    /// a pool ends up shorter than the image, and short halts the board.
    #[test]
    fn an_unreadable_entity_row_refuses() {
        let doc = r#"{"package":"p","component":"c","nodes":[{"publishers":[42]}]}"#;
        let err = declaration_from_probe(doc).unwrap_err().to_string();
        assert!(err.contains("cannot read"), "{err}");
    }

    /// The derivation is the SHARED one, not a copy: a talker's publisher
    /// claims no callback slot and its timer does, which is `entity_inventory`'s
    /// rule and not this module's.
    #[test]
    fn counts_flow_through_the_shared_derivation() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!("expected a derivation from a stated declaration");
        };
        assert_eq!(k.entity_total, 2);
        assert_eq!(k.max_publishers, 1);
        // The DEMAND, unfloored: a talker declares no subscription, so it
        // demands none. Issue 1015 floored this in the shared derivation and
        // that reached the XRCE pools too, where a slot costs 33,296 bytes of
        // heap and zero is the measured answer (issue 1033). The floor now
        // lives at the `ZPICO_*` rows of the sidecar — see
        // `the_zpico_rows_are_floored_and_the_others_are_not`.
        assert_eq!(
            k.max_subscribers, 0,
            "the demand is the count, not a pool size"
        );
        assert_eq!(
            k.max_cbs, 1,
            "the timer claims the slot; the publisher does not"
        );
    }

    /// GitHub #7437 -- a service client the probe recorded with a reply
    /// callback holds a request buffer, and the derivation counts it apart:
    /// one with, one without, gives 1 of 2.
    #[test]
    fn a_service_client_with_a_reply_callback_is_counted_apart() {
        let doc = r#"{"package":"p","component":"c","nodes":[{"service_clients":[
          {"id":"plain","unresolved_name":{"value":"/a"}},
          {"id":"asy","unresolved_name":{"value":"/b"},"reply_callback":"on_b"}]}]}"#;
        let (pkg, comp, d) = declaration_from_probe(doc).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!("expected a derivation from a stated declaration");
        };
        assert_eq!(k.per_kind["service_client"], 2);
        assert_eq!(
            k.async_service_clients,
            nros_sizing_descriptor::Fact::Stated(1)
        );
    }

    /// GitHub #7437 -- on the model road the contract's rows win the merge,
    /// and they carry no probe facts; the probe row for the same endpoint
    /// lends them, so the count is stated, not refused.
    #[test]
    fn the_model_road_keeps_the_reply_callback_the_probe_saw() {
        let doc = r#"{"package":"p","component":"c","nodes":[{"service_clients":[
          {"id":"plain","unresolved_name":{"value":"/a"},
           "interface":{"package":"example_interfaces","name":"srv/AddTwoInts"}},
          {"id":"asy","unresolved_name":{"value":"/b"},"reply_callback":"on_b",
           "interface":{"package":"example_interfaces","name":"srv/AddTwoInts"}}]}]}"#;
        let (pkg, comp, d) = declaration_from_probe(doc).unwrap();
        let mut probe = EntityInventory::new("probe");
        probe.insert(ComponentEntities {
            pkg: pkg.clone(),
            component: comp.clone(),
            class: comp.clone(),
            declaration: d,
        });
        let ty = probe.components()[0].declaration.entities()[0]
            .type_name
            .clone();
        let contract_row =
            |name: &str| EntityDecl::bare(EntityKind::ServiceClient, ty.clone(), Some(name.into()));
        let mut model = EntityInventory::new("model");
        model.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: Declaration::Stated(vec![contract_row("/a"), contract_row("/b")]),
        });
        let Derivation::Derived(k) = probe.merged_per_kind_max(&model).derive() else {
            panic!("expected a derivation");
        };
        assert_eq!(k.per_kind["service_client"], 2);
        assert_eq!(
            k.async_service_clients,
            nros_sizing_descriptor::Fact::Stated(1)
        );
    }

    /// GitHub #7437 -- a service client no probe observed cannot say whether
    /// it holds a request buffer, so the count is REFUSED (and the arena
    /// counts every client), never read as zero.
    #[test]
    fn an_unprobed_service_client_refuses_the_async_count() {
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg: "p".into(),
            component: "c".into(),
            class: "c".into(),
            declaration: Declaration::Stated(
                EntityDecl::parse("service_client:example_interfaces/srv/AddTwoInts:/a").unwrap(),
            ),
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!("expected a derivation from a stated declaration");
        };
        assert!(
            matches!(&k.async_service_clients, nros_sizing_descriptor::Fact::Refused(r)
                if r.contains("`/a`") || r.contains("not observed")),
            "{:?}",
            k.async_service_clients
        );
    }

    /// Issue 1015 + issue 1033 — the floor is the CONSUMER's, so it applies to
    /// the two knobs that size C arrays and to nothing else.
    ///
    /// A talker demands zero subscriptions. `ZPICO_MAX_SUBSCRIBERS` sizes
    /// `subscriber_entry_t subscribers[...]` in `zpico.c` and must still be 1;
    /// `NROS_RMW_SUBSCRIBER_SLOTS` sizes a Rust array, where zero is a legal
    /// pool that fails loudly at registration, and must carry the raw 0.
    #[test]
    fn the_zpico_rows_are_floored_and_the_others_are_not() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!("expected a derivation from a stated declaration");
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Derived(Default::default());
        let out = render_env_sidecar(&k, &payload, &refused_take(), "test");
        // Whole rows, matched as text through `contains`, NOT through a local
        // `row(NAME)` helper: `config-knob-census` reads this file as a
        // build-time knob source and refuses an unknown callee taking a knob
        // name, which is how a `knob()` wrapper once took five knobs out of
        // that census. Measured — the helper version failed the gate.
        assert!(
            out.contains("NROS_ZENOH_MAX_SUBSCRIBERS = \"1\"\n"),
            "floored at one (issue 1015), not the raw 0:\n{out}"
        );
        assert!(
            out.contains("NROS_ZENOH_MAX_PUBLISHERS = \"1\"\n"),
            "the talker's one publisher:\n{out}"
        );
        assert!(
            out.contains("NROS_RMW_SUBSCRIBER_SLOTS = \"0\"\n"),
            "a Rust-backed pool takes the demand; only the C arrays are floored:\n{out}"
        );
    }

    // ---- issue 1061: the leaf's declaration ----------------------------
    //
    // Stated on the leaf's `system.toml` `[[component]]` rows (RFC-0098 D8).
    // The manifest spelling (`[package.metadata.nros.component] entities`) was
    // read through a fallback phase-445 W5 deleted.

    /// A leaf whose `system.toml` declares one component with `entities`
    /// (`None` = the key absent).
    /// Just the manifest, with the caller's own body.
    ///
    /// Sibling of [`write_leaf`] and deliberately NOT a parameter on it: that
    /// one writes a FIXED manifest plus the `system.toml` whose `entities` the
    /// entity tests vary, while `manifest_infra` reads the manifest's own
    /// `[features]` / `[dependencies]` and needs no `system.toml` at all.
    /// Folding the two would make every entity test state a manifest it does
    /// not care about.
    fn write_manifest(dir: &std::path::Path, body: &str) {
        std::fs::write(dir.join("Cargo.toml"), body).unwrap();
    }

    fn write_leaf(dir: &std::path::Path, entities: Option<&str>) {
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
        let decl = entities
            .map(|e| format!("entities = {e}\n"))
            .unwrap_or_default();
        std::fs::write(
            dir.join("system.toml"),
            format!(
                "[system]\nname = \"p\"\nrmw = \"zenoh\"\n\n[[component]]\npkg = \"p\"\n{decl}\n\
                 [image.linux]\nboard = \"linux\"\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_manifest_declaration_parses_with_the_shared_grammar() {
        let td = tempfile::tempdir().unwrap();
        write_leaf(
            td.path(),
            Some(r#"["publisher:std_msgs/msg/String:/chatter", "timer", "sub*2"]"#),
        );
        let d = declared_entities(td.path(), None)
            .unwrap()
            .expect("declared");
        // `sub*2` is the repeat suffix -- the SHARED grammar's, not a second one.
        assert_eq!(d.len(), 4, "{d:?}");
        assert_eq!(d[0].kind, EntityKind::Publisher);
        assert_eq!(d[0].name.as_deref(), Some("/chatter"));
        assert_eq!(d[1].kind, EntityKind::Timer);
        assert_eq!(d[2].kind, EntityKind::Subscription);
        assert_eq!(d[3].kind, EntityKind::Subscription);
    }

    /// Absent and empty are DIFFERENT: absent means the leaf said nothing, empty
    /// means it asserted it creates nothing.
    #[test]
    fn an_absent_key_is_none_and_an_empty_list_is_some_empty() {
        let td = tempfile::tempdir().unwrap();
        write_leaf(td.path(), None);
        assert!(declared_entities(td.path(), None).unwrap().is_none());

        write_leaf(td.path(), Some("[]"));
        assert_eq!(declared_entities(td.path(), None).unwrap(), Some(vec![]));
    }

    #[test]
    fn a_malformed_declaration_names_the_entry() {
        let td = tempfile::tempdir().unwrap();
        write_leaf(td.path(), Some("[\"nonsense\"]"));
        let e = declared_entities(td.path(), None).unwrap_err().to_string();
        assert!(e.contains("nonsense"), "{e}");

        write_leaf(td.path(), Some("\"timer\""));
        let e = declared_entities(td.path(), None).unwrap_err().to_string();
        assert!(e.contains("ARRAY"), "{e}");
    }

    /// The safety property: a declaration that disagrees with the code REFUSES.
    /// Without this the manifest becomes a way to state a budget smaller than
    /// the image, and short halts the board.
    #[test]
    fn a_declaration_that_disagrees_with_the_probe_refuses() {
        let probed = EntityDecl::parse("publisher").unwrap();
        let same = EntityDecl::parse("publisher").unwrap();
        assert!(reconcile("c", &same, &probed).is_ok());

        let fewer = EntityDecl::parse("timer").unwrap();
        let e = reconcile("c", &fewer, &probed).unwrap_err().to_string();
        assert!(e.contains("declares") && e.contains("creates"), "{e}");
        assert!(e.contains("timerx1") && e.contains("publisherx1"), "{e}");
    }

    /// Compared by KIND COUNT, not by row: a declaration may legitimately state
    /// a topic loosely, and the budget is computed from counts.
    #[test]
    fn reconcile_compares_counts_not_topic_names() {
        let probed = EntityDecl::parse("sub:std_msgs/msg/String:/chatter").unwrap();
        let declared = EntityDecl::parse("sub").unwrap();
        assert!(reconcile("c", &declared, &probed).is_ok());
    }

    #[test]
    fn the_sidecar_states_every_declared_key() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!()
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Derived(Default::default());
        let out = render_env_sidecar(&k, &payload, &refused_take(), "metadata/talker.json");
        assert!(out.contains("[env]"));
        for key in DERIVED_ENV_KEYS {
            assert!(out.contains(key), "sidecar omits {key}:\n{out}");
        }
        assert!(out.contains("NROS_ZENOH_MAX_SUBSCRIBERS = \"1\""), "{out}");
        assert!(out.contains("NROS_ZENOH_MAX_PUBLISHERS = \"1\""), "{out}");
        // The infra-incomplete knob must NOT be stated as a value.
        assert!(
            !out.lines()
                .any(|l| l.starts_with("NROS_ZENOH_MAX_QUERYABLES")),
            "the sidecar states a queryable count it cannot complete:\n{out}"
        );
        // phase-412 W2 -- and the liveliness count, for the same reason.
        assert!(
            !out.lines()
                .any(|l| l.starts_with("NROS_ZENOH_MAX_LIVELINESS")),
            "the sidecar states a liveliness count it cannot complete:\n{out}"
        );
        // Issue 1130 -- the cell capacity IS stated: this leaf's one component
        // declares one publisher, so its registries need one slot per kind.
        assert!(
            out.contains("NROS_RUNTIME_MAX_CELL_ENTITIES = \"1\""),
            "{out}"
        );
        // No `force = true` KEY: a value the caller states must win. Checked
        // line-wise, because the header prose explains `force` and a substring
        // test would match the explanation rather than a setting.
        assert!(
            !out.lines().any(|l| l.trim_start().starts_with("force")),
            "sidecar sets `force`, so a caller's own value would be overridden:\n{out}"
        );
    }

    /// Issue 1125 — the publisher-only leaf that opened the issue. The count is
    /// stated as ZERO, which is the whole 131,072 B saving; the large SIZE is
    /// not stated at all, because a class with no blocks has no size worth
    /// naming.
    #[test]
    fn a_leaf_with_no_subscription_states_a_zero_large_count_and_no_large_size() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!()
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Derived(Default::default());
        let out = render_env_sidecar(&k, &payload, &refused_take(), "metadata/talker.json");
        assert!(
            out.contains("NROS_ZENOH_MAX_LARGE_SUBSCRIBERS = \"0\""),
            "the derived zero must be STATED, not left to the crate default:\n{out}"
        );
        for k in [
            "NROS_ZENOH_SUBSCRIBER_LARGE_BYTES",
            "NROS_SUBSCRIBER_BUFFER_BYTES",
        ] {
            assert!(
                !out.lines().any(|l| l.starts_with(k)),
                "sidecar names {k} for a class it just declared empty:\n{out}"
            );
        }
    }

    /// A leaf that DOES subscribe large states all three, and the small block
    /// is stated too — the count is only sound while the block holds what the
    /// split called small (issue 0841).
    #[test]
    fn a_large_subscription_states_the_count_the_size_and_the_small_block() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!()
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Derived(
            crate::leaf_payload_classes::DerivedPayloadClasses {
                large_count: 2,
                large_max: 40_000,
                small_max: 1500,
                subscribed: 3,
            },
        );
        let out = render_env_sidecar(&k, &payload, &refused_take(), "metadata/talker.json");
        assert!(
            out.contains("NROS_ZENOH_MAX_LARGE_SUBSCRIBERS = \"2\""),
            "{out}"
        );
        assert!(
            out.contains("NROS_ZENOH_SUBSCRIBER_LARGE_BYTES = \"40000\""),
            "{out}"
        );
        assert!(
            out.contains("NROS_SUBSCRIBER_BUFFER_BYTES = \"1500\""),
            "{out}"
        );
    }

    /// A refusal states NO payload key at all — it explains itself in a comment
    /// and leaves the crate defaults, which are large rather than wrong.
    #[test]
    fn a_refused_payload_join_states_no_payload_key() {
        let (pkg, comp, d) = declaration_from_probe(TALKER).unwrap();
        let mut inv = EntityInventory::new("t");
        inv.insert(ComponentEntities {
            pkg,
            component: comp.clone(),
            class: comp,
            declaration: d,
        });
        let Derivation::Derived(k) = inv.derive() else {
            panic!()
        };
        let payload = crate::leaf_payload_classes::PayloadClasses::Refused {
            reason: "std_msgs/msg/String (unbounded)".into(),
        };
        let out = render_env_sidecar(&k, &payload, &refused_take(), "metadata/talker.json");
        for key in DERIVED_PAYLOAD_ENV_KEYS {
            assert!(
                !out.lines().any(|l| l.starts_with(key)),
                "a refused join states {key}:\n{out}"
            );
        }
        assert!(out.contains("# Payload classes NOT derived"), "{out}");
        // The entity half still lands — the two inventories refuse
        // independently, which is why they are two lists.
        assert!(out.contains("NROS_ZENOH_MAX_SUBSCRIBERS = \"1\""), "{out}");
    }
}
