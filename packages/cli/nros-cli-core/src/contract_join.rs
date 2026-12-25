//! phase-454 W12 (RFC-0100 D3), RFC-0150 S1.R11 to S1.R14 -- the build-time
//! ENDPOINT JOIN between the rows the metadata probe recorded and the
//! endpoints the contract declares, resolved per NODE INSTANCE.
//!
//! # What it joins
//!
//! The two inventories key their rows differently and neither key is the
//! other's:
//!
//! | side | row identity |
//! | --- | --- |
//! | probe | `(kind, type, id)` per COMPONENT -- `id` is the callback name for a subscription, and the topic travels beside it AS THE SOURCE WROTE IT ([`EntityDecl::source_topic`]) |
//! | contract | `(kind, type, RESOLVED topic)` per NODE INSTANCE of the resolved SystemModel |
//!
//! The probe runs a component's code once, with no launch description, so no
//! namespace and no remap reaches it. Resolution is therefore this module's
//! job, and it is done ONCE PER INSTANCE: for every node in the model that runs
//! the component, each row's written name is expanded against that instance's
//! namespace and node name and then put through that instance's remaps, in
//! order, the first whose source matches the expanded name winning
//! ([`nros_core::names::resolve_name`], the runtime's own rule). A row's
//! identity is then `(kind, type, resolved name)`, which is the contract's.
//!
//! # What refuses, and how
//!
//! Where the contract declares endpoints at all, the join is EXACT, in both
//! directions, and a mismatch fails the build (the caller reads
//! [`Joined::refusals`]). Each refusal names the node instance, the contract
//! entry and the probe row:
//!
//! | rule | refused |
//! | --- | --- |
//! | S1.R11 | a probe row no contract entry of its instance declares |
//! | S1.R12 | an `init` entry created a number of times other than its count -- including zero, "declared but never created" |
//! | S1.R13 | a `deferred` entry created more often than its count |
//! | S1.R14 | a row whose QoS the declared-QoS rule refuses against its entry ([`nros_orchestration_ir::qos_override::declared_qos_rule`], the rule the executor applies at registration) |
//! | inventory | a contract that lists one `(kind, type, topic)` twice for one node |
//!
//! A row the join attributes takes its entry's QoS and the RESOLVED name, so
//! with the join exact no accepted row counts toward `undeclared_endpoints`
//! for want of an attribution.
//!
//! # The runtime's own endpoints
//!
//! A row the probe recorded as created BY THE RUNTIME for its own use
//! ([`crate::entity_inventory::ProbeFacts::runtime_created`]: parameter
//! services, `/parameter_events`, `/rosout`, lifecycle services and
//! `~/transition_event`, an action's internal endpoints) is exempt from S1.R11:
//! the application's contract need not declare it. It stays unattributed, with
//! the reason on the row. A contract that does declare one is accepted, with a
//! note, and the declaration is checked like any other. The exemption follows
//! who created the row, never its name or type: an application endpoint on
//! `/rosout` is checked like every other application endpoint.
//!
//! # What it cannot check yet, and leaves soft
//!
//! Some rows cannot be resolved with certainty. They are not attributed: the
//! row keeps its probe values, carries the reason in `contract_refusal`, keeps
//! counting toward `undeclared_endpoints` (so every consumer keeps its worst
//! case), and raises neither S1.R11 nor S1.R12 -- and S1.R12 is not checked for
//! any instance of a component that has one, since the missing endpoint could
//! be among them:
//!
//! * a row with no written name or no type (a declared stand-in, an old
//!   sidecar);
//! * a row of a component no node in the model runs.
//!
//! # And when no contract was authored at all
//!
//! Nothing here runs. `EntityInventory::from_model` returns `None` when the
//! model describes no contract, and this module then hands the probe inventory
//! back untouched -- so a leaf with no contract produces the same rows, the
//! same descriptor and the same image it did before. "Nobody said"
//! (`Fact::Absent`) and "I looked and could not tell" (`Fact::Refused`) are
//! different statements and only the second one is this module's to make. A
//! contract that declares parameters or paths but no endpoint keeps the soft
//! per-row refusals above for every row and refuses nothing.

use std::collections::{BTreeMap, BTreeSet};

use nros_orchestration_ir::qos_override::declared_qos_rule::{
    PolicyVerdict, Role, depth_refused, durability_rank, policy_verdict, reliability_rank,
};

use nros_sizing_descriptor::{Created, InventoryEntry};

use crate::entity_inventory::{
    ComponentEntities, Declaration, EntityDecl, EntityInventory, EntityKind,
};

/// What [`join`] produced.
pub struct Joined {
    /// The probe's rows, with contract QoS attributed where it could be. A
    /// component the model runs as several nodes contributes one component row
    /// PER INSTANCE, each resolved against its own node.
    pub inventory: EntityInventory,
    /// Did the model describe any contract at all -- i.e. was a contract
    /// authored for this image?
    ///
    /// `false` means this join did nothing, which is a different state from
    /// "a contract exists and matched nothing" and the two must not print the
    /// same line.
    pub contract_seen: bool,
    /// One line per row that could not be attributed, and per contract
    /// endpoint the join could not check. For the caller to PRINT: a refusal
    /// the user cannot read is a refusal they work around.
    pub notes: Vec<String>,
    /// RFC-0150 S1.R11 to S1.R14: every disagreement between what the code
    /// creates and what the contract declares. Non-empty fails the build
    /// ([`Joined::check`]).
    pub refusals: Vec<String>,
}

impl Joined {
    /// `Err` naming every refusal, or `Ok` when the join refused nothing.
    pub fn check(&self) -> eyre::Result<()> {
        if self.refusals.is_empty() {
            return Ok(());
        }
        Err(ContractVerdict::of(&self.refusals))
    }
}

// #5599 -- a verdict must stay a verdict across a process boundary. The cmake
// road runs `nros dev image sizing-descriptor` and treated every non-zero exit
// as "no descriptor, keep the defaults", so on the C and C++ roads a refused
// contract built and booted with no declared row at all. The verdict travels
// as this type through the error chain and leaves the process as its own exit
// status, which the cmake callers read.

/// The process exit status of a command that stopped on the contract join's
/// verdict: the endpoints the code creates do not match the contract.
///
/// Every other failure exits 1. A caller that runs `nros` and can carry on
/// without its output (the cmake sizing-descriptor writers keep their default
/// sizes) must stop on this one instead.
pub const EXIT_CONTRACT_VERDICT: i32 = 4;

/// The contract join's verdict, as an error: the refusals, already rendered.
///
/// Raised by [`Joined::check`] and [`WorkspaceObservation::check`]. The `nros`
/// binary exits [`EXIT_CONTRACT_VERDICT`] when one is anywhere in a failed
/// command's error chain ([`is_contract_verdict`]).
#[derive(Debug)]
pub struct ContractVerdict(pub String);

impl std::fmt::Display for ContractVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ContractVerdict {}

impl ContractVerdict {
    fn of(refusals: &[String]) -> eyre::Report {
        eyre::Report::new(ContractVerdict(format!(
            "the endpoints the code creates do not match the contract ({} refusal(s)):\n  - {}",
            refusals.len(),
            refusals.join("\n  - ")
        )))
    }

    /// `e` with `prefix` in front of its text, still a verdict when it was one.
    pub fn prefixed(e: eyre::Report, prefix: &str) -> eyre::Report {
        match e.downcast::<ContractVerdict>() {
            Ok(v) => eyre::Report::new(ContractVerdict(format!("{prefix}{}", v.0))),
            Err(e) => eyre::eyre!("{prefix}{e}"),
        }
    }
}

/// Whether `e` is, or was caused by, the contract join's verdict.
pub fn is_contract_verdict(e: &eyre::Report) -> bool {
    e.chain().any(|c| c.is::<ContractVerdict>())
}

/// The join key: the kind, the ROS type, and the RESOLVED endpoint name.
type Key = (EntityKind, String, String);

/// How many endpoints one contract entry stands for, and when they are made:
/// `created` is [`Created::Init`] (before the executor's first spin, exactly
/// `count` times) or [`Created::Deferred`] (later, for example inside a
/// callback, at most `count` times -- the probe never spins, so it sees at
/// most the ones created at init).
///
/// A OneOf (a choice among several entries, at most `select` of them made)
/// is a GROUP of entries and would sit beside this, checked after the per-entry
/// counts; the contract cannot state one yet, so no entry belongs to a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cardinality {
    created: Created,
    count: usize,
}

impl Cardinality {
    /// What the contract states on the entry (GitHub #7030): its `count` and
    /// `created`, or one endpoint created at init where it states neither.
    fn of(e: &EntityDecl) -> Self {
        e.cardinality.map_or(
            Self {
                created: Created::Init,
                count: 1,
            },
            |c| Self {
                created: c.created,
                count: usize::try_from(c.count).unwrap_or(usize::MAX),
            },
        )
    }
}

/// One endpoint a contract declares for one node instance.
#[derive(Debug, Clone)]
struct Entry {
    key: Key,
    /// The contract's row, with the QoS and rates the join attributes.
    decl: EntityDecl,
    shape: Cardinality,
}

/// One node of the model, as the join resolves names against it.
#[derive(Debug, Clone)]
struct Instance {
    fqn: String,
    namespace: String,
    name: String,
    remaps: Vec<(String, String)>,
    /// The `(resolved topic, role code, policy code)` triples a launch
    /// `qos_overrides.*` parameter sets on this node. The runtime applies an
    /// override in place of the code's value, and `qos_agreement` already
    /// requires it to equal the contract's, so the code's value for that
    /// policy is not compared. `None` when the parameters do not lower: that
    /// is refused where they are lowered, and this node's QoS goes unchecked.
    overrides: Option<BTreeSet<(String, u8, u8)>>,
}

impl Instance {
    fn of(fqn: &str, node: &ros_launch_manifest_model::NodeInstance) -> Self {
        let (ns, name) = fqn.rsplit_once('/').unwrap_or(("", fqn));
        let params: Vec<(String, String)> = node
            .params
            .iter()
            .map(|(k, v)| (k.clone(), v.to_bake_string()))
            .collect();
        let overrides = nros_orchestration_ir::qos_override::lower_all(
            params.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        )
        .ok()
        .map(|all| {
            all.into_iter()
                .map(|o| (o.topic, o.role, o.policy))
                .collect()
        });
        Self {
            fqn: fqn.to_string(),
            namespace: ns.to_string(),
            name: name.to_string(),
            remaps: node
                .remaps
                .iter()
                .map(|r| (r.from.clone(), r.to.clone()))
                .collect(),
            overrides,
        }
    }

    /// The RESOLVED name a written name registers on in this instance: the
    /// runtime's expansion, then this instance's remaps.
    fn resolve(&self, written: &str) -> Result<String, String> {
        nros_core::names::resolve_name(
            written,
            &self.name,
            &self.namespace,
            self.remaps.iter().map(|(f, t)| (f.as_str(), t.as_str())),
        )
        .map(|n| n.as_str().to_string())
        .map_err(|()| {
            format!(
                "`{written}` on node `{}` does not resolve to a ROS name of at most {} bytes",
                self.fqn,
                nros_core::names::MAX_RESOLVED_NAME_LEN
            )
        })
    }

    fn overrides(&self, topic: &str, role: u8, policy: u8) -> bool {
        self.overrides
            .as_ref()
            .is_some_and(|o| o.contains(&(topic.to_string(), role, policy)))
    }
}

// GitHub #7073 -- the trace reduction joins a captured callback name to the
// model the same way, so it resolves through this instance rule rather than a
// second spelling of it.

/// The RESOLVED name the written name `written` registers on for the model's
/// node `fqn`: the runtime's expansion against that node's namespace and name,
/// then its remaps in order. `Err` names why it does not resolve.
pub(crate) fn resolve_on_node(
    fqn: &str,
    node: &ros_launch_manifest_model::NodeInstance,
    written: &str,
) -> Result<String, String> {
    Instance::of(fqn, node).resolve(written)
}

/// Join a contract's per-endpoint declarations onto a probe-derived inventory.
///
/// See the module docs for the resolution and for what refuses. `probe` is
/// returned unchanged when the model describes no contract.
#[must_use]
pub fn join(
    probe: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Joined {
    join_waived(probe, model, &CensusWaivers::new())
}

/// The `[census.waive]` rows of the bringup's `system.toml`: waiver key
/// (`<node>:<kind>:<name>`, the census's [`crate::entity_census::Row::key`])
/// to the reason a person gave.
pub type CensusWaivers = BTreeMap<String, String>;

// #6615 -- an endpoint the code creates only in some parameter-selected modes
// is declared (so a boot in that mode is sized and passes its registration
// check), and the probe's default boot creates it zero times. The census
// already lets a person waive exactly that row, with a reason, in
// `[census.waive]`; the join refused it anyway, so the descriptor was refused
// and the image fell back to default sizes. The join now applies the census's
// rule for that one case, from the same table.

/// The census waiver key for a contract entry, when its kind has one.
fn waiver_key(node: &str, kind: EntityKind, name: &str) -> Option<String> {
    use crate::entity_census::Kind;
    let kind = match kind {
        EntityKind::Subscription => Kind::Sub,
        EntityKind::Publisher => Kind::Pub,
        EntityKind::ServiceServer => Kind::Srv,
        EntityKind::ServiceClient => Kind::Cli,
        EntityKind::ActionServer => Kind::ActionServer,
        EntityKind::ActionClient => Kind::ActionClient,
        _ => return None,
    };
    Some(format!("{node}:{}:{name}", kind.tag()))
}

/// Does a census waiver name this `[[inventory]]` row? Only an `init` row has
/// anything to waive. The key is the one [`join_waived`] looks up, so the
/// build and the executor's first spin accept the same rows.
pub(crate) fn row_is_waived(row: &InventoryEntry, waivers: &CensusWaivers) -> bool {
    use nros_sizing_descriptor::EndpointKind;
    let kind = match row.kind {
        EndpointKind::Publisher => EntityKind::Publisher,
        EndpointKind::Subscription => EntityKind::Subscription,
        EndpointKind::ServiceServer => EntityKind::ServiceServer,
        EndpointKind::ServiceClient => EntityKind::ServiceClient,
        EndpointKind::ActionServer => EntityKind::ActionServer,
        EndpointKind::ActionClient => EntityKind::ActionClient,
    };
    row.created == Created::Init
        && waiver_key(&component_of(&row.node), kind, &row.topic)
            .is_some_and(|k| waivers.contains_key(&k))
}

/// [`join`], with the bringup's census waivers.
///
/// A waiver excuses one thing only: an `init` entry the code creates ZERO
/// times (S1.R12's "declared but never created"), which is the census's
/// waivable `phantom` verdict. It says why that boot does not create the
/// endpoint. It never excuses an over-count, a partial count, a QoS or a type:
/// those are disagreements about a fact, which the census does not waive either.
#[must_use]
pub fn join_waived(
    probe: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    waivers: &CensusWaivers,
) -> Joined {
    let Some(contract) = EntityInventory::from_model("contract", model) else {
        return Joined {
            inventory: probe.clone(),
            contract_seen: false,
            notes: Vec::new(),
            refusals: Vec::new(),
        };
    };

    let mut notes: Vec<String> = Vec::new();
    let mut refusals: Vec<String> = Vec::new();

    // Each component's node instances, keyed by the last segment of the node
    // FQN: the same string `from_model` uses as a component name and the same
    // one `nano_ros_node_register(NAME ...)` gives (RFC-0057 requires them
    // equal).
    let mut instances: BTreeMap<String, Vec<Instance>> = BTreeMap::new();
    for (fqn, node) in &model.structure.nodes {
        instances
            .entry(component_of(fqn))
            .or_default()
            .push(Instance::of(fqn, node));
    }

    let entries = contract_entries(&contract, model, &mut refusals);
    // The exact join applies where the contract declares endpoints at all.
    let exact = entries.values().any(|v| !v.is_empty());
    // Instances whose entries this join checked, or could not check.
    let mut examined: BTreeSet<String> = BTreeSet::new();

    let mut rows_out: Vec<ComponentEntities> = Vec::new();
    for c in probe.components() {
        let rows: &[EntityDecl] = match &c.declaration {
            Declaration::Stated(rows) => rows,
            // The probe ran and found nothing: zero rows is evidence too.
            Declaration::None => &[],
            Declaration::Absent | Declaration::NotLaunched => {
                rows_out.push((*c).clone());
                continue;
            }
        };
        let Some(insts) = instances.get(&c.component).filter(|v| !v.is_empty()) else {
            let joined = rows
                .iter()
                .map(|row| {
                    if !is_endpoint(row.kind) {
                        return row.clone();
                    }
                    refused(
                        row,
                        format!(
                            "no node in the launch description runs component `{}`, so there is \
                             no node instance to resolve this {} against",
                            c.component,
                            row.kind.tag()
                        ),
                        &mut notes,
                    )
                })
                .collect();
            rows_out.push(with_rows(c, joined));
            continue;
        };
        // S1.R12 needs every row resolved: an unattributable one could be the
        // endpoint an entry is missing.
        let complete = rows
            .iter()
            .filter(|r| is_endpoint(r.kind))
            .all(|r| unattributable(r).is_none());
        for inst in insts {
            examined.insert(inst.fqn.clone());
            let empty = Vec::new();
            let joined = join_instance(
                rows,
                inst,
                entries.get(&inst.fqn).unwrap_or(&empty),
                exact,
                complete,
                waivers,
                &mut notes,
                &mut refusals,
            );
            rows_out.push(with_rows(c, joined));
        }
    }

    // Contract endpoints of nodes the probe recorded nothing for. Not a
    // refusal: no row says what that node's code creates.
    for (fqn, list) in &entries {
        if examined.contains(fqn) {
            continue;
        }
        for e in list {
            notes.push(format!(
                "the contract declares {} for node `{fqn}`, and no probe sidecar describes that \
                 node's component, so whether its code creates it is not checked",
                describe_entry(e),
            ));
        }
    }

    // The model's frame facts about arrival curves travel with its rows: a probe
    // never sees a contract, so without this a leaf that declares an arrival curve
    // reads as declaring none (no read-task budget, no RFC-0074 board check).
    let mut inventory = probe.with_components(rows_out);
    inventory.adopt_declared_arrival_curve(&contract);
    // The declaration the executor is held to travels with the joined rows,
    // whatever the probe saw: it is the contract's, not the code's.
    inventory.adopt_declared_inventory(&contract);
    inventory.waive_declared_inventory(waivers);
    let (gap_notes, gap_refusals) = inventory_gaps(&contract, model);
    notes.extend(gap_notes);
    refusals.extend(gap_refusals);
    Joined {
        inventory,
        contract_seen: true,
        notes,
        refusals,
    }
}

/// `c` with its rows replaced, keeping "the probe found nothing" as it was.
fn with_rows(c: &ComponentEntities, rows: Vec<EntityDecl>) -> ComponentEntities {
    let declaration = match (&c.declaration, rows.is_empty()) {
        (Declaration::None, true) => Declaration::None,
        _ => Declaration::Stated(rows),
    };
    ComponentEntities {
        declaration,
        ..c.clone()
    }
}

/// The contract's endpoints, per node instance, keyed by FQN. A node that
/// lists one `(kind, type, topic)` twice is refused here, when the contract is
/// read: every resolved row must match at most one entry.
fn contract_entries(
    contract: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    refusals: &mut Vec<String>,
) -> BTreeMap<String, Vec<Entry>> {
    let mut out: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for c in contract.components() {
        // `from_model` keys a component row by the node FQN in `pkg`.
        if !model.structure.nodes.contains_key(&c.pkg) {
            continue;
        }
        let list = out.entry(c.pkg.clone()).or_default();
        let mut twice: BTreeSet<Key> = BTreeSet::new();
        for e in c.declaration.entities() {
            if !is_endpoint(e.kind) {
                continue;
            }
            let (Some(ty), Some(name)) = (e.type_name.as_deref(), e.name.as_deref()) else {
                continue;
            };
            let key: Key = (e.kind, ty.to_string(), name.to_string());
            if list.iter().any(|x| x.key == key) {
                if twice.insert(key.clone()) {
                    refusals.push(format!(
                        "node `{}`: the contract declares the {} of `{ty}` on `{name}` more than \
                         once; each (kind, type, topic) is one entry, so a resolved endpoint \
                         matches at most one. Merge them into one entry",
                        c.pkg,
                        e.kind.tag()
                    ));
                }
                continue;
            }
            list.push(Entry {
                key,
                decl: e.clone(),
                shape: Cardinality::of(e),
            });
        }
    }
    out
}

/// The entry a resolved row matches: the one with its exact (kind, type,
/// topic), else one on the same kind and topic whose type the declaration
/// left UNSTATED.
///
/// An unstated type is not a declaration of some other type. A launch remap
/// with no contract behind it reaches the model as an endpoint on the remap's
/// target with an empty type, and the remapped node's row is its only
/// instance; refusing it as both "undeclared" and "never created" would read
/// a missing fact as a contradiction. The exact match is tried first, so a
/// typed entry is never shadowed by an untyped one beside it.
fn matching_entry(entries: &[Entry], key: &Key) -> Option<usize> {
    entries.iter().position(|e| &e.key == key).or_else(|| {
        entries
            .iter()
            .position(|e| e.key.1.is_empty() && e.key.0 == key.0 && e.key.2 == key.2)
    })
}

/// The sizing descriptor's `[[inventory]]` rows for `contract`, the
/// inventory [`EntityInventory::from_model`] composed from `model`: one row per
/// endpoint each node instance's contract declares, keyed by the node FQN and
/// the RESOLVED name, with the entry's shape and its declared QoS.
///
/// `None` when the contract declares no endpoint, or lists one
/// `(kind, type, topic)` twice for a node ([`join`] refuses that contract,
/// naming it). The rows are the same entries the join holds the probe to, so
/// the build-time check and the table the executor holds every registration
/// to cannot describe two different declarations.
///
/// Each row carries the `count` and `created` its contract entry states
/// (`count: 1`, `created: init` where it states neither), and is in no choice
/// group: the contract cannot state one yet.
pub fn declared_inventory(
    contract: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Option<Vec<InventoryEntry>> {
    let mut refusals = Vec::new();
    let entries = contract_entries(contract, model, &mut refusals);
    if !refusals.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for (node, list) in &entries {
        // #6461 -- an entry with no type was declared by nobody: it is an edge
        // the launch resolver inferred from a remap (`graph-from-remaps`, "an
        // inference, not a declaration"), and a contract's topic always states
        // its type. It makes no row, so the node is not held to it
        // ([`inventory_gaps`] says so).
        for e in list.iter().filter(|e| !e.key.1.is_empty()) {
            rows.push(inventory_row(node, e)?);
        }
    }
    if rows.is_empty() {
        return None;
    }
    rows.sort_by(|a, b| {
        (&a.node, a.kind, &a.type_name, &a.topic).cmp(&(&b.node, b.kind, &b.type_name, &b.topic))
    });
    Some(rows)
}

/// What the declared inventory cannot say, before anything is built (#6461):
/// `(notes, refusals)`.
///
/// - An entry with no type is an edge the launch resolver inferred from a
///   remap, which nobody declared, and [`declared_inventory`] makes no row of
///   it. On a node with no typed row that is only a NOTE: the node is not
///   held to anything. On a node that HAS typed rows it is a REFUSAL: the node
///   is held to its rows, so the inferred endpoint would be refused at boot.
/// - A contract FILE that states a topic with an empty type is a REFUSAL,
///   naming the file and the topic. Read at the source, because in the model
///   an authored empty type and an inferred edge look the same.
pub fn inventory_gaps(
    contract: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    let mut refusals = Vec::new();
    let mut ignored = Vec::new();
    for (node, list) in contract_entries(contract, model, &mut ignored) {
        let held = list.iter().any(|e| !e.key.1.is_empty());
        for e in list.iter().filter(|e| e.key.1.is_empty()) {
            let (kind, topic) = (e.key.0.tag(), &e.key.2);
            if held {
                refusals.push(format!(
                    "node `{node}` is held to its declared inventory, but {kind} `{topic}` on \
                     it is an edge inferred from a launch remap with no type, so it would be \
                     refused at boot; declare it in the contract (`topics.<name>.type`), or, \
                     if `{topic}` is a service or an action, under `services:` or `actions:` \
                     (a remap names a stream, not its kind)"
                ));
            } else {
                notes.push(format!(
                    "{kind} `{topic}` on `{node}` has no type in the model: an edge inferred \
                     from a launch remap, which declares nothing, so it is not in the declared \
                     inventory and the node is not held to it. Declare it in the launch's \
                     contract (`topics.<name>.type`) to hold the node to it"
                ));
            }
        }
    }
    let mut files: BTreeSet<&str> = BTreeSet::new();
    for scope in model.structure.scopes.values() {
        let Some(path) = scope.manifest.as_deref() else {
            continue;
        };
        if !files.insert(path) {
            continue;
        }
        // The resolver already parsed it to build this model; a file that no
        // longer parses is the resolver's refusal to make, not this one's.
        let Ok(m) = ros_launch_manifest_types::parse_manifest(std::path::Path::new(path)) else {
            continue;
        };
        // Every entry the contract states a type for, with the spelling the
        // type takes (#6551: services and actions too, not only topics).
        let typed = m
            .topics
            .iter()
            .map(|(n, t)| ("topic", n, &t.msg_type, "pkg/msg/Name"))
            .chain(
                m.services
                    .iter()
                    .map(|(n, t)| ("service", n, &t.srv_type, "pkg/srv/Name")),
            )
            .chain(
                m.actions
                    .iter()
                    .map(|(n, t)| ("action", n, &t.action_type, "pkg/action/Name")),
            );
        for (what, name, ty, spelling) in typed {
            if ty.trim().is_empty() {
                refusals.push(format!(
                    "contract `{path}`: {what} `{name}` states an empty type; a contract {what} \
                     names its type (`{spelling}`)"
                ));
            }
        }
    }
    (notes, refusals)
}

/// One contract entry of node `node` as an `[[inventory]]` row. `None` for a
/// kind the descriptor has no row for, which [`contract_entries`] never keeps.
fn inventory_row(node: &str, e: &Entry) -> Option<InventoryEntry> {
    use crate::sizing_descriptor::{endpoint_kind, map_durability, map_history, map_reliability};
    use nros_sizing_descriptor::{Fact, History};
    let (kind, ty, topic) = &e.key;
    let count = u32::try_from(e.shape.count).unwrap_or(u32::MAX);
    let mut row = InventoryEntry::new(
        node,
        endpoint_kind(*kind)?,
        ty,
        topic,
        e.shape.created,
        count,
    );
    let d = &e.decl;
    let history = d.history.and_then(map_history);
    row.set_history(history)
        .set_reliability(d.reliability.and_then(map_reliability))
        .set_durability(d.durability.and_then(map_durability));
    // A KEEP_ALL queue has no depth to state, whatever the contract wrote.
    if history != Some(History::KeepAll) {
        row.set_depth(d.depth);
    }
    let t = &d.timing;
    // Stated carries the value, refused carries the reason, absent stays absent.
    fn duration(row: &mut InventoryEntry, field: &str, fact: &Fact<u64>) {
        match fact {
            Fact::Stated(v) => {
                match field {
                    "deadline_us" => row.set_deadline_us(Some(*v)),
                    "liveliness_lease_us" => row.set_liveliness_lease_us(Some(*v)),
                    "call_timeout_us" => row.set_call_timeout_us(Some(*v)),
                    _ => row.set_lifespan_us(Some(*v)),
                };
            }
            Fact::Refused(why) => {
                row.refuse(field, why.clone());
            }
            Fact::Absent => {}
        }
    }
    duration(&mut row, "deadline_us", &t.deadline_us);
    duration(&mut row, "liveliness_lease_us", &t.liveliness_lease_us);
    duration(&mut row, "lifespan_us", &t.lifespan_us);
    duration(&mut row, "call_timeout_us", &d.call_timeout_us);
    match &t.liveliness {
        Fact::Stated(l) => {
            row.set_liveliness(Some(*l));
        }
        Fact::Refused(why) => {
            row.refuse("liveliness", why.clone());
        }
        Fact::Absent => {}
    }
    Some(row)
}

/// Why a probe row cannot be resolved per instance, or `None` when it can.
fn unattributable(row: &EntityDecl) -> Option<String> {
    if row.kind == EntityKind::Device {
        return Some(
            "a device registration has no topic, and a contract cannot declare one".to_string(),
        );
    }
    if row.source_topic.is_none() {
        return Some(format!(
            "this {} carries no written topic in the leaf's `metadata/` probe, so there is \
             nothing to resolve against the node instances",
            row.kind.tag()
        ));
    }
    if row.type_name.is_none() {
        return Some(format!(
            "this {} carries no type in the leaf's `metadata/` probe",
            row.kind.tag()
        ));
    }
    None
}

/// Join one component's probe rows against ONE node instance's entries.
#[allow(clippy::too_many_arguments)]
fn join_instance(
    rows: &[EntityDecl],
    inst: &Instance,
    entries: &[Entry],
    exact: bool,
    complete: bool,
    waivers: &CensusWaivers,
    notes: &mut Vec<String>,
    refusals: &mut Vec<String>,
) -> Vec<EntityDecl> {
    let mut matched: Vec<Vec<usize>> = vec![Vec::new(); entries.len()];
    let mut out: Vec<EntityDecl> = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        if !is_endpoint(row.kind) {
            out.push(row.clone());
            continue;
        }
        if !exact {
            out.push(refused(
                row,
                format!(
                    "the contract for this image declares no endpoints, so there is no \
                     endpoint to attribute this {} to. Declare it under `nodes.<node>.{}` in \
                     the contract sidecar and wire it in `topics:` / `services:` / `actions:`",
                    row.kind.tag(),
                    contract_block(row.kind),
                ),
                notes,
            ));
            continue;
        }
        if let Some(why) = unattributable(row) {
            out.push(refused(row, why, notes));
            continue;
        }
        let (Some(source), Some(ty)) = (row.source_topic.as_deref(), row.type_name.as_deref())
        else {
            unreachable!("`unattributable` requires both");
        };
        let resolved = match inst.resolve(source) {
            Ok(r) => r,
            Err(why) => {
                refusals.push(format!(
                    "node `{}`: probe row {}: {why}",
                    inst.fqn,
                    row_id(row)
                ));
                out.push(marked(row, why));
                continue;
            }
        };
        let key: Key = (row.kind, ty.to_string(), resolved.clone());
        let runtime_created = row.probe.is_some_and(|p| p.runtime_created);
        let Some(ei) = matching_entry(entries, &key) else {
            if runtime_created {
                // Exempt from S1.R11: the RUNTIME created this endpoint for
                // its own use (parameter services, `/rosout`, lifecycle
                // services, an action's internals), so the application's
                // contract need not declare it. Keyed on who created it, as
                // the probe recorded, never on the name. Left unattributed,
                // so it keeps the code's QoS and its worst case.
                out.push(marked(
                    row,
                    format!(
                        "node `{}`: the runtime creates this {} of `{ty}` on `{resolved}` for                          its own use, and the contract does not declare it, so it keeps the                          runtime's own QoS",
                        inst.fqn,
                        row.kind.tag(),
                    ),
                ));
                continue;
            }
            // RFC-0150 S1.R11: a created endpoint the contract does not declare.
            let why = format!(
                "node `{}` creates a {} of `{ty}` on `{resolved}` (probe row {}), and its \
                 contract declares no such endpoint. The contract declares \
                 for this node: {}",
                inst.fqn,
                row.kind.tag(),
                row_id(row),
                describe_entries(entries),
            );
            refusals.push(why.clone());
            out.push(marked(row, why));
            continue;
        };
        matched[ei].push(i);
        let entry = &entries[ei];
        if runtime_created {
            // Accepted: a contract may declare the runtime's endpoints, and
            // the declaration is then held to them like any other. Said once,
            // because the contract need not have.
            notes.push(format!(
                "node `{}`: the contract declares {}, which the runtime creates for its own                  use (probe row {}); accepted, and checked like any declared endpoint, though                  a contract need not declare the runtime's endpoints",
                inst.fqn,
                describe_entry(entry),
                row_id(row),
            ));
        }
        refusals.extend(qos_refusals(row, entry, inst, &resolved));
        let c = &entry.decl;
        out.push(EntityDecl {
            // The RESOLVED name wins from here on, in both fields: it is the
            // name the registration hands the runtime (a component resolves
            // every name through the same rule before it registers), and so
            // what every topic-keyed consumer of this row means by `topic`.
            name: c.name.clone(),
            source_topic: Some(resolved),
            depth: c.depth,
            reliability: c.reliability,
            durability: c.durability,
            history: c.history,
            buffer: c.buffer,
            publish_rate: c.publish_rate,
            drain_rate: c.drain_rate,
            arrival_rate: c.arrival_rate,
            companion_overhead: c.companion_overhead,
            timing: c.timing.clone(),
            call_timeout_us: c.call_timeout_us.clone(),
            contract_refusal: None,
            ..row.clone()
        });
    }

    for (e, hits) in entries.iter().zip(&matched) {
        let created = hits.len();
        let count = e.shape.count;
        let named = || {
            hits.iter()
                .map(|&i| row_id(&rows[i]))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let refusal = match e.shape.created {
            // Too many is visible whatever else the component created.
            // RFC-0150 S1.R12, the over-count.
            Created::Init if created > count => Some(format!(
                "node `{}`: the contract declares {} created {count} time(s) before the first \
                 spin, and the code creates it {created} time(s): probe rows {}",
                inst.fqn,
                describe_entry(e),
                named(),
            )),
            // Too few needs every row resolved: an unresolved one could be it.
            Created::Init if created < count && !complete => {
                notes.push(format!(
                    "node `{}`: {} -- the probe recorded {created} matching row(s) of {count}, \
                     and the shortfall is not checked because some of this component's rows \
                     could not be resolved",
                    inst.fqn,
                    describe_entry(e)
                ));
                None
            }
            // Declared and never created, and the census waiver for exactly
            // this row says why this boot does not create it (#6615).
            Created::Init
                if created == 0
                    && let Some(reason) =
                        waiver_key(&inst.name, e.key.0, &e.key.2).and_then(|k| waivers.get(&k)) =>
            {
                notes.push(format!(
                    "node `{}`: {} is never created by this boot, which `[census.waive]` in \
                     system.toml accepts: {reason}",
                    inst.fqn,
                    describe_entry(e),
                ));
                None
            }
            // RFC-0150 S1.R12, the under-count (zero: declared, never created).
            Created::Init if created < count => Some(format!(
                "node `{}`: the contract declares {} created {count} time(s) before the first \
                 spin, and the code creates it {created} time(s){}",
                inst.fqn,
                describe_entry(e),
                if hits.is_empty() {
                    ": it is declared but never created".to_string()
                } else {
                    format!(": probe rows {}", named())
                },
            )),
            // RFC-0150 S1.R13.
            Created::Deferred if created > count => Some(format!(
                "node `{}`: the contract declares {} created at most {count} time(s), and the \
                 code creates it {created} time(s) before the first spin alone: probe rows {}",
                inst.fqn,
                describe_entry(e),
                named(),
            )),
            Created::Init | Created::Deferred => None,
        };
        let Some(why) = refusal else { continue };
        // No row of an entry the count refuses takes its declaration: which of
        // them it would govern is exactly what the count leaves open.
        for &i in hits {
            out[i] = marked(&rows[i], why.clone());
        }
        refusals.push(why);
    }
    out
}

/// S1.R14: the declared-QoS rule the executor applies at registration, over
/// the QoS the probe recorded for `row` and the QoS its entry declares. A
/// policy a launch `qos_overrides.*` parameter sets on this instance is not
/// compared: the override, not the code, is what registers.
fn qos_refusals(row: &EntityDecl, entry: &Entry, inst: &Instance, topic: &str) -> Vec<String> {
    use nros_orchestration_ir::qos_override::{
        durability_spelling, policy, reliability_spelling, role,
    };
    let (side, side_code) = match row.kind {
        EntityKind::Publisher => (Role::Publisher, role::PUBLISHER),
        EntityKind::Subscription => (Role::Subscription, role::SUBSCRIPTION),
        _ => return Vec::new(),
    };
    let Some(asked) = row.probe.and_then(|p| p.qos) else {
        return Vec::new();
    };
    let d = &entry.decl;
    let head = || {
        format!(
            "node `{}`: the {} of `{}` on `{topic}` (probe row {})",
            inst.fqn,
            side.noun(),
            entry.key.1,
            row_id(row)
        )
    };
    let mut out = Vec::new();
    if let Some(declared) = d.depth
        && !inst.overrides(topic, side_code, policy::DEPTH)
        && depth_refused(asked.depth, declared)
    {
        out.push(format!(
            "{} asks KEEP_LAST({}) and the contract declares depth {declared}, DEEPER: taking it \
             would widen a queue the code narrowed. Fix the contract entry or \
             the call site",
            head(),
            asked.depth,
        ));
    }
    if let Some(declared) = d.reliability
        && !inst.overrides(topic, side_code, policy::RELIABILITY)
        && policy_verdict(
            side,
            reliability_rank(asked.reliability),
            reliability_rank(declared),
        ) == PolicyVerdict::Refuse
    {
        out.push(format!(
            "{} asks reliability {} and the contract declares {}: taking it would {}. \
             Fix the contract entry or the call site",
            head(),
            reliability_spelling(asked.reliability),
            reliability_spelling(declared),
            side.refusal_reason(),
        ));
    }
    if let Some(declared) = d.durability
        && !inst.overrides(topic, side_code, policy::DURABILITY)
        && policy_verdict(
            side,
            durability_rank(asked.durability),
            durability_rank(declared),
        ) == PolicyVerdict::Refuse
    {
        out.push(format!(
            "{} asks durability {} and the contract declares {}: taking it would {}. \
             Fix the contract entry or the call site",
            head(),
            durability_spelling(asked.durability),
            durability_spelling(declared),
            side.refusal_reason(),
        ));
    }
    out
}

/// `/ns/listener` -> `listener`; the component name both inventories use.
fn component_of(node_fqn: &str) -> String {
    node_fqn.rsplit('/').next().unwrap_or(node_fqn).to_string()
}

/// The join key for a row whose name is already RESOLVED (an attributed row,
/// or a contract row), or `None` when the row cannot carry one.
///
/// `None` for a kind with no endpoint identity (a timer subscribes to nothing),
/// for a row with no type, and for a name that is not ABSOLUTE.
fn key_of(row: &EntityDecl, name: Option<&str>) -> Option<Key> {
    if !is_endpoint(row.kind) {
        return None;
    }
    let ty = row.type_name.as_deref()?;
    let name = name?;
    if !name.starts_with('/') {
        return None;
    }
    Some((row.kind, ty.to_string(), name.to_string()))
}

/// Does this kind name an endpoint a contract can describe?
///
/// `EntityKind::carries_qos_depth` draws the same line for the depth table; a
/// timer and a guard condition carry no type and no name, so they have no
/// identity this join could key on and no QoS to gain.
fn is_endpoint(kind: EntityKind) -> bool {
    !matches!(kind, EntityKind::Timer | EntityKind::GuardCondition)
}

/// The contract key a kind is declared under, for the remedy line.
fn contract_block(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Publisher => "pub",
        EntityKind::Subscription => "sub",
        EntityKind::ServiceServer | EntityKind::ServiceClient => "srv",
        EntityKind::ActionServer | EntityKind::ActionClient => "action",
        EntityKind::Timer | EntityKind::GuardCondition | EntityKind::Device => "<none>",
    }
}

/// A probe row, as a reader finds it in the sidecar: its id and the name the
/// source wrote.
fn row_id(row: &EntityDecl) -> String {
    format!(
        "`{}` (written `{}`)",
        row.name.as_deref().unwrap_or("<unnamed>"),
        row.source_topic.as_deref().unwrap_or("<none>")
    )
}

fn describe_entry(e: &Entry) -> String {
    format!("the {} of `{}` on `{}`", e.key.0.tag(), e.key.1, e.key.2)
}

fn describe_entries(entries: &[Entry]) -> String {
    if entries.is_empty() {
        return "nothing".to_string();
    }
    entries
        .iter()
        .map(|e| format!("{} `{}` on `{}`", e.key.0.tag(), e.key.1, e.key.2))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Mark a row unattributable, recording the reason on the row AND in the notes.
///
/// Both, deliberately: the note reaches the person running the build, and the
/// row's own reason reaches the descriptor, which is where the consumer that
/// would otherwise have defaulted silently reads it.
fn refused(row: &EntityDecl, why: String, notes: &mut Vec<String>) -> EntityDecl {
    notes.push(format!(
        "{} `{}`: {why}",
        row.kind.tag(),
        row.source_topic
            .as_deref()
            .or(row.name.as_deref())
            .unwrap_or("<unnamed>"),
    ));
    marked(row, why)
}

/// [`refused`] without the note: for a row whose refusal is already one of
/// [`Joined::refusals`], which the caller prints.
fn marked(row: &EntityDecl, why: String) -> EntityDecl {
    EntityDecl {
        contract_refusal: Some(why),
        ..row.clone()
    }
}

/// What [`observe_registrations`] produced.
pub struct Observed {
    /// The target inventory, with `in_place_capable` set on every subscription
    /// row an observation could be attributed to.
    pub inventory: EntityInventory,
    /// Subscription rows that received an observation.
    pub observed: usize,
    /// Subscription rows that did not, and so keep refusing their
    /// `registration_path` on an in-place backend.
    pub unobserved: usize,
    /// The join's S1.R11 to S1.R14 refusals ([`Joined::refusals`]). On this
    /// road they are REPORTED, not fatal: the observation is a lender of one
    /// fact, and a failed join must not cost the descriptor every other one.
    pub refusals: Vec<String>,
}

/// Issue 1594 — carry the metadata probe's per-subscription REGISTRATION
/// observation (`in_place`, sidecar schema v3) onto a MODEL-road inventory.
///
/// The model road (`write_for_model`) composes the SystemModel with
/// `nros-metadata.json`, and neither carries how an endpoint registers: the
/// observation lives in the probe's per-component sidecars. The join key is the
/// problem [`join`] already solved for QoS — the sidecar keys a subscription by
/// its CALLBACK id with the WRITTEN topic beside it, the model by the RESOLVED
/// topic — so this runs THAT join, never a second rule: `probe` is attributed to
/// the contract in `model` exactly as the leaf road attributes it (resolved per
/// node instance, matched on `(kind, type, resolved name)`), and only a row the
/// join attributed lends its observation.
///
/// The attributed key then has to pick out exactly one subscription row of the
/// same component in `target`, or nothing is written: `target` may be a
/// composition (`merged_per_kind_max` with the metadata), and an observation
/// copied onto one of two indistinguishable rows is the mis-attribution the
/// whole rule exists to refuse.
///
/// A row nothing observed keeps `None`, which REFUSES its `registration_path`
/// on an in-place backend — today's price, the safe direction. An observation is
/// never inferred from the backend or the language (phase-457 W3): nine of the
/// executor's eleven subscription entry points cannot dispatch in place.
#[must_use]
pub fn observe_registrations(
    target: &EntityInventory,
    probe: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> Observed {
    observe_registrations_waived(target, probe, model, &CensusWaivers::new())
}

/// [`observe_registrations`], with the bringup's census waivers
/// ([`join_waived`]).
pub fn observe_registrations_waived(
    target: &EntityInventory,
    probe: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    waivers: &CensusWaivers,
) -> Observed {
    let joined = join_waived(probe, model, waivers);

    // (component, key) -> what the probe observed, for attributed rows only.
    // `join` already refused every key that is not unique on both sides, so a
    // key appears here at most once per component.
    // Issue 1648 -- the observation is a PAIR now: the in-place half and the
    // buffered row the same registration claimed. They travel together, under
    // the same attribution rule, so a row never carries one without the other.
    let mut seen: BTreeMap<
        (String, Key),
        (bool, Option<crate::entity_inventory::ObservedBufferedRow>),
    > = BTreeMap::new();
    // Issue 2927 -- per component, why each of its probed subscriptions could
    // not be attributed, so a row left unobserved names the cause that fired.
    let mut refusals: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let probed: BTreeSet<String> = joined
        .inventory
        .components()
        .into_iter()
        .map(|c| c.component.clone())
        .collect();
    // GitHub #7001 -- (component, key) of attributed probe rows that carry no
    // registration observation.
    let mut unregistered: BTreeSet<(String, Key)> = BTreeSet::new();
    if joined.contract_seen {
        for c in joined.inventory.components() {
            for r in c.declaration.entities() {
                if r.kind != EntityKind::Subscription {
                    continue;
                }
                if let Some(why) = &r.contract_refusal {
                    refusals
                        .entry(c.component.clone())
                        .or_default()
                        .push(why.clone());
                    continue;
                }
                let Some(k) = key_of(r, r.name.as_deref()) else {
                    continue;
                };
                // GitHub #7001 -- a row the join attributed but no registration
                // observed: the probe DID record the subscription, so the
                // refusal must not say it did not.
                let Some(obs) = r.in_place_capable else {
                    unregistered.insert((c.component.clone(), k));
                    continue;
                };
                seen.insert((c.component.clone(), k), (obs, r.observed_buffered_row));
            }
        }
    }

    let mut observed = 0usize;
    let mut unobserved = 0usize;
    let mut rows_out: Vec<ComponentEntities> = Vec::new();
    for c in target.components() {
        let Declaration::Stated(rows) = &c.declaration else {
            rows_out.push((*c).clone());
            continue;
        };
        let mut per_key: BTreeMap<Key, usize> = BTreeMap::new();
        for r in rows {
            if r.kind == EntityKind::Subscription
                && let Some(k) = key_of(r, r.name.as_deref())
            {
                *per_key.entry(k).or_default() += 1;
            }
        }
        let new_rows: Vec<EntityDecl> = rows
            .iter()
            .map(|r| {
                if r.kind != EntityKind::Subscription {
                    return r.clone();
                }
                if r.in_place_capable.is_some() {
                    observed += 1;
                    return r.clone();
                }
                let key = key_of(r, r.name.as_deref());
                let obs = key
                    .as_ref()
                    .filter(|k| per_key.get(*k) == Some(&1))
                    .and_then(|k| seen.get(&(c.component.clone(), k.clone())).copied());
                match obs {
                    Some((v, buffered)) => {
                        observed += 1;
                        EntityDecl {
                            in_place_capable: Some(v),
                            observed_buffered_row: buffered,
                            ..r.clone()
                        }
                    }
                    None => {
                        unobserved += 1;
                        EntityDecl {
                            observation_refusal: Some(why_unobserved(
                                &c.component,
                                key.as_ref(),
                                &per_key,
                                &probed,
                                refusals.get(&c.component),
                                key.as_ref().is_some_and(|k| {
                                    unregistered.contains(&(c.component.clone(), k.clone()))
                                }),
                            )),
                            ..r.clone()
                        }
                    }
                }
            })
            .collect();
        rows_out.push(ComponentEntities {
            declaration: Declaration::Stated(new_rows),
            ..(*c).clone()
        });
    }

    let mut inventory = target.with_components(rows_out);
    inventory.waive_declared_inventory(waivers);
    Observed {
        inventory,
        observed,
        unobserved,
        refusals: joined.refusals,
    }
}

/// Issue 2927 -- the cause that left one target subscription without a
/// registration observation, in the reader's terms.
fn why_unobserved(
    component: &str,
    key: Option<&Key>,
    per_key: &BTreeMap<Key, usize>,
    probed: &BTreeSet<String>,
    refused: Option<&Vec<String>>,
    // GitHub #7001 -- the probe recorded a subscription under this key, and
    // nothing observed its registration.
    recorded_unregistered: bool,
) -> String {
    let Some(k) = key else {
        return "this row carries no absolute name and type to look an observation up by".into();
    };
    if per_key.get(k).copied().unwrap_or(0) > 1 {
        return format!(
            "{} subscriptions of `{}` on `{}` in component `{component}` share one key, so an \
             observation cannot be given to one of them",
            per_key[k], k.1, k.2
        );
    }
    if !probed.contains(component) {
        return format!(
            "no current probe sidecar describes component `{component}` (none was written, or \
             it is stale)"
        );
    }
    if recorded_unregistered {
        return format!(
            "component `{component}`'s probe records the subscription of `{}` on `{}`, but \
             no registration of it with the executor: it was created through a path that \
             registers no callback, so how it receives is unobserved",
            k.1, k.2
        );
    }
    match refused {
        Some(why) if !why.is_empty() => format!(
            "the contract join did not attribute component `{component}`'s probed \
             subscription(s): {}",
            why.join("; ")
        ),
        _ => format!(
            "component `{component}`'s probe records no subscription of `{}` on `{}`",
            k.1, k.2
        ),
    }
}

/// Issue 1594 — [`observe_registrations`] over a WORKSPACE's fresh probe
/// sidecars: the one composition both model-road producers call (`nros ws
/// sizing-descriptor --from-model --workspace` for a cmake entry, `nros build`
/// for a workspace cargo image), so the two cannot come to read different
/// sidecars.
///
/// Returns the observed inventory, the sidecars consulted (configure inputs,
/// stale ones included -- issue 2361), and the notes to print — one per skipped
/// sidecar plus a one-line tally.
///
/// `Ok` with an inventory means the probe was READ. Whether what it read
/// agrees with the contract is a separate question, answered by
/// [`WorkspaceObservation::check`]: an `Err` here stays the soft "nothing
/// observed" path at every caller, so a join refusal must never travel as one.
pub fn observe_workspace_registrations(
    target: &EntityInventory,
    model: &nros_orchestration_ir::overlay::LoadedModel,
    ws_root: &std::path::Path,
    nano_ros_path: Option<std::path::PathBuf>,
    waivers: &CensusWaivers,
) -> eyre::Result<WorkspaceObservation> {
    // Ruling R45: the root sync stamped the sidecars against.
    let nano_ros =
        crate::orchestration::metadata_refresh::probe_nano_ros_root(ws_root, nano_ros_path);
    // GitHub #7683 -- each component's launch variant for THIS image.
    let (probe, read, mut notes) =
        crate::orchestration::metadata_refresh::fresh_probe_inventory_for(
            ws_root,
            nano_ros.as_deref(),
            Some(&model.model),
        )?;
    let observed = observe_registrations_waived(target, &probe, model, waivers);
    notes.push(format!(
        "registration observed for {} of {} subscription row(s), from {} fresh probe sidecar(s)",
        observed.observed,
        observed.observed + observed.unobserved,
        probe.components().len()
    ));
    Ok(WorkspaceObservation {
        inventory: observed.inventory,
        read,
        notes,
        refusals: observed.refusals,
    })
}

/// What [`observe_workspace_registrations`] read, and what the join refused.
pub struct WorkspaceObservation {
    /// The inventory with each attributed row's observation lent to it.
    pub inventory: EntityInventory,
    /// The sidecars consulted (configure inputs).
    pub read: Vec<std::path::PathBuf>,
    /// One note per skipped sidecar, then a one-line tally (always last).
    pub notes: Vec<String>,
    /// The join's refusals: an endpoint the code creates that the contract
    /// does not declare, a declared one created a different number of times,
    /// or a QoS the declaration would refuse at run time.
    pub refusals: Vec<String>,
}

impl WorkspaceObservation {
    /// Fails when the join refused anything: the same rule the leaf road
    /// applies through [`Joined::check`], so a workspace image and a leaf
    /// image with the same contract and code get the same answer.
    pub fn check(&self) -> eyre::Result<()> {
        if self.refusals.is_empty() {
            return Ok(());
        }
        Err(ContractVerdict::of(&self.refusals))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #5599 -- the verdict survives the ways a caller passes it on, and
    /// nothing else reads as one: the `nros` binary's exit status keys on this.
    #[test]
    fn a_verdict_stays_a_verdict_through_its_callers() {
        let v = ContractVerdict::of(&["node `/a`: refused".to_string()]);
        assert!(is_contract_verdict(&v));
        let p = ContractVerdict::prefixed(v, "leaf: ");
        assert!(is_contract_verdict(&p));
        assert!(
            p.to_string()
                .starts_with("leaf: the endpoints the code creates")
        );
        let wrapped = eyre::WrapErr::wrap_err(Err::<(), _>(p), "building image `x`");
        assert!(is_contract_verdict(&wrapped.unwrap_err()));
        assert!(!is_contract_verdict(&eyre::eyre!(
            "the endpoints the code creates"
        )));
        let other = ContractVerdict::prefixed(eyre::eyre!("boom"), "leaf: ");
        assert!(!is_contract_verdict(&other));
        assert_eq!(other.to_string(), "leaf: boom");
    }
    use nros_orchestration_ir::qos_override::QoSHistoryPolicy;
    use ros_launch_manifest_model::SystemModel;

    const QOS_DEPTH_1: &str = "      qos:\n        history: keep_last\n        depth: 1";

    /// One node, one topic it subscribes to, with a contract QoS on the
    /// subscription.
    ///
    /// Built as YAML and parsed rather than by poking struct fields, so the
    /// test exercises the same shape `nros-launch-resolve` writes.
    fn model_yaml(node: &str, topic: &str, ty: &str, remap: &str) -> SystemModel {
        model_yaml_qos(node, topic, ty, remap, QOS_DEPTH_1)
    }

    /// [`model_yaml`] with the subscription's contract block given.
    fn model_yaml_qos(node: &str, topic: &str, ty: &str, remap: &str, qos: &str) -> SystemModel {
        let text = format!(
            "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /{node}:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: {node}\n\
             \x20     node_name: {node}\n\
             {remap}\
             \x20 topics:\n\
             \x20   {topic}:\n\
             \x20     type: {ty}\n\
             \x20     sub:\n\
             \x20     - /{node}/ep\n\
             contracts:\n\
             \x20 sub_endpoints:\n\
             \x20   /{node}/ep:\n\
             {qos}\n"
        );
        SystemModel::from_yaml_str(&text).expect("fixture model parses")
    }

    fn probe_sub(ty: &str, callback: &str, written: Option<&str>) -> EntityDecl {
        EntityDecl {
            source_topic: written.map(str::to_string),
            ..EntityDecl::bare(
                EntityKind::Subscription,
                Some(ty.into()),
                Some(callback.into()),
            )
        }
    }

    fn probe(component: &str, rows: Vec<EntityDecl>) -> EntityInventory {
        let mut inv = EntityInventory::new("metadata");
        inv.insert(ComponentEntities {
            pkg: "demo".into(),
            component: component.into(),
            class: component.into(),
            declaration: Declaration::Stated(rows),
        });
        inv
    }

    fn rows_of(inv: &EntityInventory) -> Vec<EntityDecl> {
        inv.components()[0].declaration.entities().to_vec()
    }

    /// THE join, on the shape the acceptance measures: the probe knows a
    /// subscription exists and calls it `on_chatter`; the contract knows
    /// `/chatter` keeps one sample.
    #[test]
    fn the_written_topic_joins_a_callback_named_row_to_its_contract_endpoint() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        let j = join(
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        assert!(j.contract_seen);
        let row = &rows_of(&j.inventory)[0];
        assert_eq!(row.depth, Some(1), "the contract's depth reached the row");
        assert_eq!(row.history, Some(QoSHistoryPolicy::KeepLast));
        // And the row's NAME is now the resolved topic, not the callback: the
        // descriptor's column is called `topic` and this is what it means.
        assert_eq!(row.name.as_deref(), Some("/chatter"));
        assert!(row.contract_refusal.is_none());
        assert!(j.notes.is_empty(), "{:?}", j.notes);
    }

    /// A contract's declared arrival curve reaches the joined inventory's FRAME, not
    /// only its row: the read-task budget and the declaration list. The probe
    /// side saw no model, so before the fold both were empty and the cargo
    /// leaf's descriptor refused `rx_task_budget_*` as "no subscriber
    /// declares `arrival_curve`".
    #[test]
    fn a_declared_arrival_curve_reaches_the_joined_frame() {
        let m = model_yaml_qos(
            "listener",
            "/chatter",
            "std_msgs/msg/String",
            "",
            "      qos:\n        history: keep_last\n        depth: 1\n      arrival_curve:\n        rate_hz: 50\n        burst: 4",
        );
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        assert!(
            p.rx_task_budget().is_none(),
            "the probe alone declares nothing"
        );
        let j = join(
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        let b = j.inventory.rx_task_budget().expect("the budget is derived");
        assert_eq!(b.frames, 4);
        assert_eq!(b.rest_us, 80_000, "4 x 10^6 / 50");
        assert_eq!(j.inventory.rx_arrival().len(), 1);
    }

    /// Negative control: a contract with no arrival curve leaves the frame empty.
    #[test]
    fn no_declared_arrival_curve_leaves_the_joined_frame_empty() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        let j = join(
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        assert!(j.inventory.rx_task_budget().is_none());
        assert!(j.inventory.rx_arrival().is_empty());
    }

    fn loaded(m: &SystemModel) -> nros_orchestration_ir::overlay::LoadedModel {
        nros_orchestration_ir::overlay::LoadedModel::bare(m.clone())
    }

    /// A probe row as the Rust probe writes it: a language and the QoS the call
    /// site asked for.
    fn rust_sub(callback: &str, written: &str, qos: ProbeQosAsked) -> EntityDecl {
        with_probe(
            probe_sub("std_msgs/msg/String", callback, Some(written)),
            Some(nros_lang::Language::Rust),
            Some(qos.0),
        )
    }

    fn with_probe(
        row: EntityDecl,
        language: Option<nros_lang::Language>,
        qos: Option<crate::entity_inventory::ProbeQos>,
    ) -> EntityDecl {
        EntityDecl {
            probe: Some(crate::entity_inventory::ProbeFacts {
                language,
                qos,
                runtime_created: false,
                reply_callback: false,
            }),
            ..row
        }
    }

    /// The QoS a call site asked for, by its three compared columns.
    struct ProbeQosAsked(crate::entity_inventory::ProbeQos);

    fn asked(
        reliability: nros_orchestration_ir::qos_override::QoSReliabilityPolicy,
        durability: nros_orchestration_ir::qos_override::QoSDurabilityPolicy,
        depth: u32,
    ) -> ProbeQosAsked {
        ProbeQosAsked(crate::entity_inventory::ProbeQos {
            reliability,
            durability,
            depth,
        })
    }

    /// `QoSProfile::default()`: reliable, volatile, KEEP_LAST(10).
    fn default_qos() -> ProbeQosAsked {
        asked(
            nros_orchestration_ir::qos_override::QoSReliabilityPolicy::Reliable,
            nros_orchestration_ir::qos_override::QoSDurabilityPolicy::Volatile,
            10,
        )
    }

    /// S1.R11, MUTATION CONTROL for the key: a probe row whose resolved topic
    /// is NOT the contract's REFUSES, naming the node, the row and what the
    /// contract does declare, rather than taking the only candidate. The
    /// contract's own `/chatter` is then never created, which is S1.R12.
    #[test]
    fn an_undeclared_row_refuses_the_build_naming_node_row_and_contract() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_status",
                Some("/status"),
            )],
        );
        let j = join(&p, &loaded(&m));
        let row = &rows_of(&j.inventory)[0];
        assert_eq!(row.depth, None, "no depth may be attributed");
        assert!(row.contract_refusal.is_some(), "the row says why");
        let r11 = j
            .refusals
            .iter()
            .find(|r| r.contains("declares no such endpoint"))
            .unwrap_or_else(|| panic!("{:?}", j.refusals));
        for needle in ["`/listener`", "`on_status`", "/status", "/chatter"] {
            assert!(r11.contains(needle), "{needle} in {r11}");
        }
        assert!(
            j.refusals.iter().any(
                |r| r.contains("before the first spin, and the code creates it")
                    && r.contains("never created")
            ),
            "{:?}",
            j.refusals
        );
        assert!(j.check().is_err(), "the build fails");
        // #5599 -- and it fails as a verdict, which `nros` exits 4 for.
        assert!(is_contract_verdict(&j.check().unwrap_err()));
    }

    /// A Rust probe row of `kind` on `written`, created by the runtime or by
    /// the application.
    fn probe_row(
        kind: EntityKind,
        ty: &str,
        id: &str,
        written: &str,
        runtime_created: bool,
    ) -> EntityDecl {
        EntityDecl {
            source_topic: Some(written.into()),
            probe: Some(crate::entity_inventory::ProbeFacts {
                language: Some(nros_lang::Language::Rust),
                qos: None,
                runtime_created,
                reply_callback: false,
            }),
            ..EntityDecl::bare(kind, Some(ty.into()), Some(id.into()))
        }
    }

    /// The listener's own subscription plus two endpoints with runtime names:
    /// a `/rosout` publisher and a `get_parameters` service.
    fn listener_with_runtime_names(runtime_created: bool) -> EntityInventory {
        probe(
            "listener",
            vec![
                rust_sub("on_chatter", "/chatter", default_qos()),
                probe_row(
                    EntityKind::Publisher,
                    "rcl_interfaces/msg/Log",
                    "rosout",
                    "/rosout",
                    runtime_created,
                ),
                probe_row(
                    EntityKind::ServiceServer,
                    "rcl_interfaces/srv/GetParameters",
                    "get_parameters",
                    "~/get_parameters",
                    runtime_created,
                ),
            ],
        )
    }

    /// The runtime's own endpoints are exempt from S1.R11: a contract that
    /// declares only the application's subscription refuses nothing, and the
    /// runtime rows stay unattributed with the reason on the row.
    #[test]
    fn a_runtime_created_row_the_contract_omits_refuses_nothing() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let j = join(&listener_with_runtime_names(true), &loaded(&m));
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        assert!(j.check().is_ok());
        let rows = rows_of(&j.inventory);
        assert_eq!(rows[0].depth, Some(1), "the application row still joins");
        for row in &rows[1..] {
            assert_eq!(row.depth, None, "nothing attributed to {row:?}");
            let why = row.contract_refusal.as_deref().expect("the row says why");
            assert!(why.contains("the runtime creates"), "{why}");
        }
    }

    /// The exemption follows who created the row, never its name: the same
    /// two names created by the APPLICATION are undeclared endpoints.
    #[test]
    fn an_application_row_on_a_runtime_name_still_refuses() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let j = join(&listener_with_runtime_names(false), &loaded(&m));
        let r11: Vec<&String> = j
            .refusals
            .iter()
            .filter(|r| r.contains("declares no such endpoint"))
            .collect();
        assert_eq!(r11.len(), 2, "{:?}", j.refusals);
        assert!(r11.iter().any(|r| r.contains("/rosout")), "{r11:?}");
        assert!(
            r11.iter().any(|r| r.contains("/listener/get_parameters")),
            "{r11:?}"
        );
        assert!(j.check().is_err());
    }

    /// A contract MAY declare a runtime endpoint: the row is accepted and
    /// attributed like any other, and the join says so in a note rather than
    /// refusing.
    #[test]
    fn a_contract_that_declares_a_runtime_row_is_accepted_with_a_note() {
        let text = "meta:\n\
                    \x20 version: 1\n\
                    structure:\n\
                    \x20 nodes:\n\
                    \x20   /listener:\n\
                    \x20     scope: system.launch.xml\n\
                    \x20     pkg: demo\n\
                    \x20     exec: listener\n\
                    \x20     node_name: listener\n\
                    \x20 topics:\n\
                    \x20   /chatter:\n\
                    \x20     type: std_msgs/msg/String\n\
                    \x20     sub:\n\
                    \x20     - /listener/ep\n\
                    \x20   /rosout:\n\
                    \x20     type: rcl_interfaces/msg/Log\n\
                    \x20     pub:\n\
                    \x20     - /listener/log\n";
        let m = SystemModel::from_yaml_str(text).expect("fixture model parses");
        let p = probe(
            "listener",
            vec![
                rust_sub("on_chatter", "/chatter", default_qos()),
                probe_row(
                    EntityKind::Publisher,
                    "rcl_interfaces/msg/Log",
                    "rosout",
                    "/rosout",
                    true,
                ),
            ],
        );
        let j = join(&p, &loaded(&m));
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        let rosout = &rows_of(&j.inventory)[1];
        assert_eq!(rosout.contract_refusal, None, "attributed: {rosout:?}");
        assert_eq!(rosout.source_topic.as_deref(), Some("/rosout"));
        assert!(
            j.notes
                .iter()
                .any(|n| n.contains("which the runtime creates") && n.contains("/rosout")),
            "{:?}",
            j.notes
        );
    }

    /// The listener's census document as the recorder writes it: the
    /// application's subscription and, when `with_rosout`, the node's
    /// `/rosout` writer, which the census creates before it writes and marks
    /// as the runtime's.
    fn listener_census(with_rosout: bool) -> EntityInventory {
        let rosout = if with_rosout {
            r#"{"id":"/rosout#2","declaration_slot":1,
                "unresolved_topic":{"value":"/rosout","kind":"absolute"},
                "interface":{"package":"rcl_interfaces","name":"msg/Log","kind":"message"},
                "creator":"runtime"}"#
        } else {
            ""
        };
        let doc = format!(
            r#"{{"version":8,"package":"demo","component":"listener","language":"rust",
                "nodes":[{{"id":"listener",
                  "subscribers":[{{"id":"on_chatter","declaration_slot":0,
                    "unresolved_topic":{{"value":"/chatter","kind":"absolute"}},
                    "interface":{{"package":"std_msgs","name":"msg/String","kind":"message"}}}}],
                  "publishers":[{rosout}]}}]}}"#
        );
        let (pkg, component, declaration) =
            crate::leaf_entity_env::declaration_from_probe(&doc).expect("the census parses");
        let mut inv = EntityInventory::new("metadata");
        inv.insert(ComponentEntities {
            pkg,
            component: component.clone(),
            class: component,
            declaration,
        });
        inv
    }

    /// The listener's contract declaring its `/chatter` subscription and
    /// the `/rosout` writer.
    fn listener_contract_declaring_rosout() -> SystemModel {
        let text = "meta:\n\
                    \x20 version: 1\n\
                    structure:\n\
                    \x20 nodes:\n\
                    \x20   /listener:\n\
                    \x20     scope: system.launch.xml\n\
                    \x20     pkg: demo\n\
                    \x20     exec: listener\n\
                    \x20     node_name: listener\n\
                    \x20 topics:\n\
                    \x20   /chatter:\n\
                    \x20     type: std_msgs/msg/String\n\
                    \x20     sub:\n\
                    \x20     - /listener/ep\n\
                    \x20   /rosout:\n\
                    \x20     type: rcl_interfaces/msg/Log\n\
                    \x20     pub:\n\
                    \x20     - /listener/log\n";
        SystemModel::from_yaml_str(text).expect("fixture model parses")
    }

    /// A census that records the node's `/rosout` writer as the runtime's:
    /// a contract that declares `/rosout` is accepted, with a note, and one
    /// that leaves it out refuses nothing.
    #[test]
    fn a_census_with_the_runtime_rosout_row_accepts_a_contract_either_way() {
        let declared = join(
            &listener_census(true),
            &loaded(&listener_contract_declaring_rosout()),
        );
        assert!(declared.refusals.is_empty(), "{:?}", declared.refusals);
        assert!(declared.check().is_ok());
        assert!(
            declared
                .notes
                .iter()
                .any(|n| n.contains("which the runtime creates") && n.contains("/rosout")),
            "{:?}",
            declared.notes
        );

        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let omitted = join(&listener_census(true), &loaded(&m));
        assert!(omitted.refusals.is_empty(), "{:?}", omitted.refusals);
        assert!(omitted.check().is_ok());
    }

    /// Without the row (a census taken before the runtime's writer existed),
    /// the same declaration is a contract endpoint nothing creates.
    #[test]
    fn a_census_without_the_rosout_row_refuses_a_declared_rosout() {
        let j = join(
            &listener_census(false),
            &loaded(&listener_contract_declaring_rosout()),
        );
        assert!(
            j.refusals.iter().any(|r| r.contains("/rosout")),
            "{:?}",
            j.refusals
        );
        assert!(j.check().is_err());
    }

    /// The same for the TYPE half of the key.
    #[test]
    fn a_row_of_a_different_type_is_an_undeclared_endpoint() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/Int32",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        let j = join(&p, &loaded(&m));
        assert_eq!(rows_of(&j.inventory)[0].depth, None);
        assert!(
            j.refusals.iter().any(
                |r| r.contains("declares no such endpoint") && r.contains("std_msgs/msg/Int32")
            ),
            "{:?}",
            j.refusals
        );
    }

    /// A relative spelling is resolved against the node's namespace, so
    /// `chatter` in the root namespace joins `/chatter`.
    #[test]
    fn a_relative_topic_resolves_against_its_nodes_namespace() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("chatter"),
            )],
        );
        let j = join(&p, &loaded(&m));
        let row = &rows_of(&j.inventory)[0];
        assert_eq!(row.depth, Some(1), "{:?}", row.contract_refusal);
        assert_eq!(row.name.as_deref(), Some("/chatter"));
        assert_eq!(
            row.topic(),
            Some("/chatter"),
            "the row names what it registers on"
        );
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
    }

    /// The tutorial's shape: node `sensor_node` in `/sensor`, subscription
    /// written `reading`, contract naming `/sensor/reading`. The QoS joins,
    /// and so does the probe's registration observation, which is what the
    /// model row's `registration_path` was missing.
    #[test]
    fn a_namespaced_relative_subscription_joins_and_lends_its_observation() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /sensor/sensor_node:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: sensor_node\n\
             \x20     node_name: sensor_node\n\
             \x20     namespace: /sensor\n\
             \x20 topics:\n\
             \x20   /sensor/reading:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     sub:\n\
             \x20     - /sensor/sensor_node/ep\n\
             contracts:\n\
             \x20 sub_endpoints:\n\
             \x20   /sensor/sensor_node/ep:\n";
        let m = SystemModel::from_yaml_str(&format!("{text}{QOS_DEPTH_1}\n")).expect("parses");
        let loaded = nros_orchestration_ir::overlay::LoadedModel::bare(m);
        let p = probe(
            "sensor_node",
            vec![observed_sub("on_reading", Some("reading"), Some(true))],
        );
        let j = join(&p, &loaded);
        let row = &rows_of(&j.inventory)[0];
        assert_eq!(row.depth, Some(1), "{:?}", row.contract_refusal);
        assert_eq!(row.name.as_deref(), Some("/sensor/reading"));

        let target = EntityInventory::from_model("model", &loaded).unwrap();
        let o = observe_registrations(&target, &p, &loaded);
        assert_eq!(model_row_observation(&o.inventory), Some(true));
        assert_eq!((o.observed, o.unobserved), (1, 0));

        // A private name resolves under the node: `~/reading` is
        // `/sensor/sensor_node/reading`, which this contract does not declare.
        let private = probe(
            "sensor_node",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_reading",
                Some("~/reading"),
            )],
        );
        let j = join(&private, &loaded);
        assert!(
            j.refusals
                .iter()
                .any(|r| r.contains("declares no such endpoint")
                    && r.contains("/sensor/sensor_node/reading")),
            "{:?}",
            j.refusals
        );
    }

    /// Two node instances in different namespaces, each launched by the same
    /// component: `/left/talker` remaps `chatter` to `/left_out`,
    /// `/right/talker` does not. The component's ONE probe row, written
    /// `chatter`, resolves per instance -- through the remap on one and the
    /// namespace on the other -- and joins both instances' contract entries.
    /// MUTATION CONTROL for the per-instance resolution: dropping the remaps
    /// resolves the left row to `/left/chatter`, which no entry declares.
    #[test]
    fn a_declaration_with_no_type_matches_the_row_on_its_name() {
        // The shape of a remap with no contract behind it: the model carries
        // the remap's target with an EMPTY type. The node's private `~/out`
        // resolves onto it.
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /island/remap_talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: remap_talker\n\
             \x20     remaps:\n\
             \x20     - from: ~/out\n\
             \x20       to: /remapped_out\n\
             \x20 topics:\n\
             \x20   /remapped_out:\n\
             \x20     type: ''\n\
             \x20     pub:\n\
             \x20     - /island/remap_talker/out\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let row = |ty: &str| {
            with_probe(
                EntityDecl {
                    source_topic: Some("~/out".into()),
                    ..EntityDecl::bare(EntityKind::Publisher, Some(ty.into()), Some("~/out".into()))
                },
                Some(nros_lang::Language::Rust),
                Some(default_qos().0),
            )
        };
        let j = join(
            &probe("remap_talker", vec![row("std_msgs/msg/Int32")]),
            &loaded(&m),
        );
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        let topics: Vec<String> = j
            .inventory
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities().iter())
            .filter_map(|r| r.source_topic.clone())
            .collect();
        assert_eq!(topics, vec!["/remapped_out".to_string()]);
        // Negative control: two rows on that name are still over its count.
        let j = join(
            &probe(
                "remap_talker",
                vec![row("std_msgs/msg/Int32"), row("std_msgs/msg/String")],
            ),
            &loaded(&m),
        );
        assert!(!j.refusals.is_empty(), "two rows matched one untyped entry");
    }

    #[test]
    fn a_remapped_component_run_as_two_instances_joins_each_instance() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /left/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20     remaps:\n\
             \x20     - from: chatter\n\
             \x20       to: /left_out\n\
             \x20   /right/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20 topics:\n\
             \x20   /left_out:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /left/talker/out\n\
             \x20   /right/chatter:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /right/talker/out\n\
             contracts:\n\
             \x20 pub_endpoints:\n\
             \x20   /left/talker/out:\n\
             \x20     qos:\n\
             \x20       depth: 3\n\
             \x20   /right/talker/out:\n\
             \x20     qos:\n\
             \x20       depth: 4\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let p = probe(
            "talker",
            vec![with_probe(
                EntityDecl {
                    source_topic: Some("chatter".into()),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/String".into()),
                        Some("chatter".into()),
                    )
                },
                Some(nros_lang::Language::Rust),
                Some(default_qos().0),
            )],
        );
        let j = join(&p, &loaded(&m));
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        let by_topic: BTreeMap<String, Option<u32>> = j
            .inventory
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities().iter())
            .map(|r| (r.name.clone().unwrap(), r.depth))
            .collect();
        assert_eq!(
            by_topic,
            BTreeMap::from([
                ("/left_out".to_string(), Some(3)),
                ("/right/chatter".to_string(), Some(4)),
            ]),
            "one row per instance, each with its own entry's QoS"
        );
    }

    /// The `[[inventory]]` rows the descriptor carries: one per node instance
    /// of a remapped component, each with its RESOLVED topic and its own
    /// entry's QoS -- the three time-based policies included -- and every row
    /// `created: init`, `count: 1`, in no choice group until the contract can
    /// say otherwise.
    #[test]
    fn a_remapped_component_run_as_two_instances_writes_two_inventory_rows() {
        use nros_sizing_descriptor::{EndpointKind, EntrySource, Liveliness};
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /left/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20     remaps:\n\
             \x20     - from: chatter\n\
             \x20       to: /left_out\n\
             \x20   /right/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20 topics:\n\
             \x20   /left_out:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /left/talker/out\n\
             \x20   /right/chatter:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /right/talker/out\n\
             contracts:\n\
             \x20 pub_endpoints:\n\
             \x20   /left/talker/out:\n\
             \x20     qos:\n\
             \x20       depth: 3\n\
             \x20       deadline_ms: 12.5\n\
             \x20       liveliness: manual_by_topic\n\
             \x20       lease_duration_ms: 400\n\
             \x20       lifespan_ms: 250\n\
             \x20   /right/talker/out:\n\
             \x20     qos:\n\
             \x20       depth: 4\n\
             \x20       liveliness: manual_by_node\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let p = probe(
            "talker",
            vec![with_probe(
                EntityDecl {
                    source_topic: Some("chatter".into()),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/String".into()),
                        Some("chatter".into()),
                    )
                },
                Some(nros_lang::Language::Rust),
                Some(default_qos().0),
            )],
        );
        let j = join(&p, &loaded(&m));
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        let desc = crate::sizing_descriptor::build(&crate::sizing_descriptor::DescriptorInputs {
            entry: "talker".into(),
            inventory: Some(&j.inventory),
            ..Default::default()
        });
        // Through the writer and the reader, as a build script sees it.
        let desc = nros_sizing_descriptor::parse(
            &nros_sizing_descriptor::render(&desc),
            std::path::Path::new("talker.toml"),
        )
        .expect("the written inventory reads back");
        assert!(desc.states_inventory());
        let rows: Vec<(&str, &str)> = desc
            .inventory
            .iter()
            .map(|r| (r.node.as_str(), r.topic.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("/left/talker", "/left_out"),
                ("/right/talker", "/right/chatter")
            ],
            "one row per node instance, each on its resolved topic"
        );
        for r in &desc.inventory {
            assert_eq!(r.kind, EndpointKind::Publisher);
            assert_eq!(r.type_name, "std_msgs/msg/String");
            assert_eq!(r.created, Created::Init);
            assert_eq!(r.count, 1);
            assert_eq!(r.source, EntrySource::Contract);
            assert_eq!(r.one_of, None);
        }
        let (left, right) = (&desc.inventory[0], &desc.inventory[1]);
        assert_eq!(left.depth().get(), Some(3));
        assert_eq!(left.deadline_us().get(), Some(12_500));
        assert_eq!(left.liveliness().get(), Some(Liveliness::ManualByTopic));
        assert_eq!(left.liveliness_lease_us().get(), Some(400_000));
        assert_eq!(left.lifespan_us().get(), Some(250_000));
        assert_eq!(right.depth().get(), Some(4));
        assert_eq!(right.deadline_us().tag(), "absent");
        // A liveliness kind the descriptor cannot carry is refused naming it,
        // never dropped to "nobody said".
        let why = right.liveliness().refusal().expect("refused").to_string();
        assert!(why.contains("manual_by_node"), "{why}");
    }

    /// A service client's declared `timeout` reaches its own node's
    /// `[[inventory]]` row: two nodes that call one service keep two times, a
    /// client that states none has none, and one that is not a duration is
    /// refused naming it.
    #[test]
    fn a_clients_declared_timeout_reaches_its_nodes_inventory_row() {
        let mut text = String::from("meta:\n  version: 1\nstructure:\n  nodes:\n");
        for n in ["a", "b", "c", "d"] {
            text += &format!(
                "    /{n}:\n      scope: system.launch.xml\n      pkg: demo\n      exec: {n}\n"
            );
        }
        text += "  services:\n    /reset:\n      type: std_srvs/srv/Trigger\n      client:\n";
        for n in ["a", "b", "c", "d"] {
            text += &format!("      - /{n}/reset\n");
        }
        text += "contracts:\n  cli_endpoints:\n\
                 \x20   /a/reset: { timeout_ms: 250.5 }\n\
                 \x20   /b/reset: { timeout_ms: 40 }\n\
                 \x20   /d/reset: { timeout_ms: 0 }\n";
        let m = SystemModel::from_yaml_str(&text).expect("parses");
        let rows = declared_inventory(
            &EntityInventory::from_model("contract", &loaded(&m)).expect("wired"),
            &loaded(&m),
        )
        .expect("an inventory");
        let of = |node: &str| {
            rows.iter()
                .find(|r| r.node == node)
                .unwrap_or_else(|| panic!("no row for {node}"))
                .call_timeout_us()
        };
        assert_eq!(of("/a").get(), Some(250_500));
        assert_eq!(of("/b").get(), Some(40_000));
        assert_eq!(of("/c").tag(), "absent");
        let d = of("/d");
        assert!(
            d.refusal().is_some_and(|w| w.contains("timeout of 0 ms")),
            "{d:?}"
        );
    }

    /// #6461 -- an edge the launch resolver INFERRED from a remap
    /// (`graph-from-remaps`: a topic with an empty type that no contract
    /// declares) is not a declaration. It makes no inventory row, so an image
    /// whose only "contract" is such an edge states no inventory, and a note
    /// names the edge.
    #[test]
    fn an_edge_inferred_from_a_remap_makes_no_inventory_row() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /island/remap_talker:\n\
             \x20     scope: rust_remap.launch.xml\n\
             \x20     pkg: rust_remap_talker_pkg\n\
             \x20     exec: remap_talker\n\
             \x20     node_name: remap_talker\n\
             \x20     remaps:\n\
             \x20     - from: ~/out\n\
             \x20       to: /remapped_out\n\
             \x20 topics:\n\
             \x20   /remapped_out:\n\
             \x20     type: ''\n\
             \x20     pub:\n\
             \x20     - /island/remap_talker/out\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let p = probe(
            "remap_talker",
            vec![with_probe(
                EntityDecl {
                    source_topic: Some("~/out".into()),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/Int32".into()),
                        Some("~/out".into()),
                    )
                },
                Some(nros_lang::Language::Rust),
                Some(default_qos().0),
            )],
        );
        let j = join(&p, &loaded(&m));
        assert!(
            j.inventory.declared_inventory().is_none(),
            "an inferred edge is no declaration: {:?}",
            j.inventory.declared_inventory()
        );
        let desc = crate::sizing_descriptor::build(&crate::sizing_descriptor::DescriptorInputs {
            entry: "remap_talker".into(),
            inventory: Some(&j.inventory),
            ..Default::default()
        });
        assert!(!nros_sizing_descriptor::render(&desc).contains("[[inventory]]"));
        assert!(
            j.notes.iter().any(|n| n.contains("/remapped_out")
                && n.contains("/island/remap_talker")
                && n.contains("inferred")),
            "{:?}",
            j.notes
        );
    }

    /// #6461 (b2) -- a node the inventory holds (it has typed rows) that ALSO
    /// carries an inferred, untyped edge would have that endpoint refused at
    /// boot, so the configure fails naming it.
    #[test]
    fn a_held_node_with_an_inferred_edge_fails_the_configure() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /island/x:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: x\n\
             \x20     node_name: x\n\
             \x20     remaps:\n\
             \x20     - from: ~/out\n\
             \x20       to: /remapped_out\n\
             \x20 topics:\n\
             \x20   /typed:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /island/x/typed\n\
             \x20   /remapped_out:\n\
             \x20     type: ''\n\
             \x20     pub:\n\
             \x20     - /island/x/out\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let lm = loaded(&m);
        let contract = EntityInventory::from_model("contract", &lm).expect("a contract");
        let (notes, refusals) = inventory_gaps(&contract, &lm);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(refusals.len(), 1, "{refusals:?}");
        let r = &refusals[0];
        assert!(
            r.contains("node `/island/x` is held to its declared inventory")
                && r.contains("`/remapped_out`")
                && r.contains("refused at boot"),
            "{r}"
        );
        // The typed row is still the node's inventory.
        let rows = declared_inventory(&contract, &lm).expect("the typed row");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].topic, "/typed");
    }

    /// GitHub #6804 -- a launch remap of a SERVICE is not an untyped topic.
    ///
    /// The resolver infers an untyped topic from every remap the `~/input` /
    /// `~/output` convention gives a direction, and the remaps here name two
    /// services the contracts declare: one whose client and server are in two
    /// contracts of the image, and one whose server is outside it (only the
    /// client side is wired). Both nodes are held to their declared inventory.
    /// Before the fix each remap was a publisher on the client's node and a
    /// subscription on the server's, both untyped, refused at boot.
    #[test]
    fn a_remapped_service_is_its_service_not_an_untyped_topic() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /mrm_handler:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: handler\n\
             \x20     node_name: mrm_handler\n\
             \x20   /mrm_emergency_stop_operator:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: operator\n\
             \x20     node_name: mrm_emergency_stop_operator\n\
             \x20 topics:\n\
             \x20   /system/mrm/emergency_stop/operate:\n\
             \x20     type: ''\n\
             \x20     pub:\n\
             \x20     - /mrm_handler/output_mrm_emergency_stop_operate\n\
             \x20     sub:\n\
             \x20     - /mrm_emergency_stop_operator/input_mrm_emergency_stop_operate\n\
             \x20   /system/mrm/comfortable_stop/operate:\n\
             \x20     type: ''\n\
             \x20     pub:\n\
             \x20     - /mrm_handler/output_mrm_comfortable_stop_operate\n\
             \x20 services:\n\
             \x20   /system/mrm/emergency_stop/operate:\n\
             \x20     type: tier4_system_msgs/srv/OperateMrm\n\
             \x20     server:\n\
             \x20     - /mrm_emergency_stop_operator/operate\n\
             \x20     client:\n\
             \x20     - /mrm_handler/operate_emergency_stop\n\
             \x20   /system/mrm/comfortable_stop/operate:\n\
             \x20     type: tier4_system_msgs/srv/OperateMrm\n\
             \x20     client:\n\
             \x20     - /mrm_handler/operate_comfortable_stop\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let lm = loaded(&m);
        let contract = EntityInventory::from_model("contract", &lm).expect("a contract");
        let (notes, refusals) = inventory_gaps(&contract, &lm);
        assert!(refusals.is_empty(), "{refusals:?}");
        assert!(notes.is_empty(), "{notes:?}");
        let rows = declared_inventory(&contract, &lm).expect("the service rows");
        let mut got: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.node.as_str(), r.topic.as_str()))
            .collect();
        got.sort_unstable();
        assert_eq!(
            got,
            [
                (
                    "/mrm_emergency_stop_operator",
                    "/system/mrm/emergency_stop/operate"
                ),
                ("/mrm_handler", "/system/mrm/comfortable_stop/operate"),
                ("/mrm_handler", "/system/mrm/emergency_stop/operate"),
            ],
            "one row per service endpoint, and no topic row: {rows:?}"
        );
        assert!(
            rows.iter().all(|r| !r.type_name.is_empty()),
            "every row is typed: {rows:?}"
        );
    }

    /// #6461 (b1) -- a contract file that states a topic with an empty type is
    /// refused at the source, naming the file and the topic.
    #[test]
    fn a_contract_topic_with_an_empty_type_is_refused_naming_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("system.contract.yaml");
        std::fs::write(
            &file,
            "version: 1\ntopics:\n  /blank:\n    type: \"  \"\n    pub: [x/out]\n\
             services:\n  /blank_srv:\n    type: \"\"\n    server: [x/srv]\n\
             actions:\n  /blank_act:\n    type: \" \"\n    server: [x/act]\n",
        )
        .unwrap();
        let text = format!(
            "meta:\n  version: 1\nstructure:\n  scopes:\n    system.launch.xml:\n      \
             manifest: {}\n      file: system.launch.xml\n  nodes:\n    /x:\n      scope: \
             system.launch.xml\n      pkg: demo\n      exec: x\n      node_name: x\n  \
             topics:\n    /blank:\n      type: ''\n      pub:\n      - /x/out\n",
            file.display()
        );
        let m = SystemModel::from_yaml_str(&text).expect("parses");
        let lm = loaded(&m);
        let contract = EntityInventory::from_model("contract", &lm).expect("a contract");
        let (_, refusals) = inventory_gaps(&contract, &lm);
        for (what, name) in [
            ("topic", "`/blank`"),
            ("service", "`/blank_srv`"),
            ("action", "`/blank_act`"),
        ] {
            assert!(
                refusals
                    .iter()
                    .any(|r| r.contains(&file.display().to_string())
                        && r.contains(what)
                        && r.contains(name)
                        && r.contains("empty type")),
                "{what} {name}: {refusals:?}"
            );
        }
    }

    /// No contract, no inventory: the descriptor reads as it always did.
    #[test]
    fn no_contract_writes_no_inventory() {
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        let empty = SystemModel::from_yaml_str(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /listener:\n      scope: \
             system.launch.xml\n      pkg: demo\n      exec: listener\n      node_name: \
             listener\n",
        )
        .expect("fixture model parses");
        let j = join(&p, &loaded(&empty));
        assert!(!j.contract_seen);
        assert!(j.inventory.declared_inventory().is_none());
        let desc = crate::sizing_descriptor::build(&crate::sizing_descriptor::DescriptorInputs {
            entry: "listener".into(),
            inventory: Some(&j.inventory),
            ..Default::default()
        });
        assert!(!desc.states_inventory());
        assert!(!nros_sizing_descriptor::render(&desc).contains("[[inventory]]"));
    }

    /// S1.R12, the under-count: an entry the code never creates.
    #[test]
    fn a_declared_entry_never_created_refuses() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let j = join(&probe("listener", vec![]), &loaded(&m));
        let r12 = j
            .refusals
            .iter()
            .find(|r| r.contains("before the first spin, and the code creates it"))
            .unwrap_or_else(|| panic!("{:?}", j.refusals));
        for needle in ["`/listener`", "/chatter", "never created"] {
            assert!(r12.contains(needle), "{needle} in {r12}");
        }
    }

    /// #6615 -- an endpoint only some modes create is declared, and the
    /// census waiver for exactly that row says why this boot does not create
    /// it. The join takes the waiver, says so, and refuses nothing.
    #[test]
    fn a_census_waiver_excuses_a_never_created_entry() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let waivers: CensusWaivers = [(
            "listener:sub:/chatter".to_string(),
            "created only when mode = vp".to_string(),
        )]
        .into();
        let j = join_waived(&probe("listener", vec![]), &loaded(&m), &waivers);
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        assert!(j.check().is_ok());
        let note = j
            .notes
            .iter()
            .find(|n| n.contains("[census.waive]"))
            .unwrap_or_else(|| panic!("the waiver is reported: {:?}", j.notes));
        for needle in ["`/listener`", "/chatter", "created only when mode = vp"] {
            assert!(note.contains(needle), "{needle} in {note}");
        }
    }

    // #6797
    /// The descriptor's `[[inventory]]` row carries the waiver, on the leaf
    /// road and the model road alike, and keeps its full count. Another
    /// topic's waiver marks nothing.
    #[test]
    fn a_census_waiver_reaches_the_inventory_row() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let m = loaded(&m);
        let p = probe("listener", vec![]);
        let target = EntityInventory::from_model("listener", &m).expect("a contract");
        for (key, want) in [
            ("listener:sub:/chatter", true),
            ("listener:sub:/other", false),
        ] {
            let waivers: CensusWaivers = [(key.to_string(), "r".to_string())].into();
            for inv in [
                join_waived(&p, &m, &waivers).inventory,
                observe_registrations_waived(&target, &p, &m, &waivers).inventory,
            ] {
                let rows = inv.declared_inventory().expect("the contract's rows");
                let row = rows
                    .iter()
                    .find(|r| r.topic == "/chatter")
                    .expect("the row");
                assert_eq!((row.waived, row.count), (want, 1), "{key}");
            }
        }
    }

    /// A waiver names one row: another node's, another kind's or another
    /// topic's waiver excuses nothing, and no waiver excuses an over-count.
    #[test]
    fn a_census_waiver_excuses_only_its_own_row_and_only_zero() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        for key in [
            "talker:sub:/chatter",
            "listener:pub:/chatter",
            "listener:sub:/other",
        ] {
            let waivers: CensusWaivers = [(key.to_string(), "r".to_string())].into();
            let j = join_waived(&probe("listener", vec![]), &loaded(&m), &waivers);
            assert!(
                j.refusals.iter().any(|r| r.contains("never created")),
                "{key} must not excuse /listener's subscription: {:?}",
                j.refusals
            );
        }
        let waivers: CensusWaivers =
            [("listener:sub:/chatter".to_string(), "r".to_string())].into();
        let p = probe(
            "listener",
            vec![
                probe_sub("std_msgs/msg/String", "a", Some("/chatter")),
                probe_sub("std_msgs/msg/String", "b", Some("/chatter")),
            ],
        );
        let j = join_waived(&p, &loaded(&m), &waivers);
        assert!(
            j.refusals.iter().any(|r| r.contains("created 1 time(s)")),
            "an over-count still refuses: {:?}",
            j.refusals
        );
    }

    /// S1.R12, the over-count: two registrations of a count-1 entry. Neither
    /// row takes the declaration -- which one it would govern is what the
    /// count leaves open -- and the build fails naming both.
    #[test]
    fn two_rows_for_a_count_one_entry_refuse() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let p = probe(
            "listener",
            vec![
                probe_sub("std_msgs/msg/String", "a", Some("/chatter")),
                probe_sub("std_msgs/msg/String", "b", Some("/chatter")),
            ],
        );
        let j = join(&p, &loaded(&m));
        for r in rows_of(&j.inventory) {
            assert_eq!(r.depth, None, "neither row may claim the declaration");
            assert!(r.contract_refusal.is_some());
        }
        let r12 = j
            .refusals
            .iter()
            .find(|r| r.contains("before the first spin, and the code creates it"))
            .unwrap_or_else(|| panic!("{:?}", j.refusals));
        assert!(
            r12.contains("`a`") && r12.contains("`b`") && r12.contains("2 time(s)"),
            "{r12}"
        );
    }

    /// GitHub #7030: a contract entry states how many times the code creates
    /// it. Autoware's `control_command_gate` subscribes to its odometry from
    /// two helpers, so its contract says `count: 2`; two probe rows then take
    /// the declaration, and the inventory row holds the executor to two. One
    /// row too many for `count: 1` is the over-count, one too few for
    /// `count: 3` the under-count, and both refuse naming the counts.
    #[test]
    fn a_stated_count_admits_exactly_that_many_creations() {
        let twice = || {
            probe(
                "listener",
                vec![
                    probe_sub("std_msgs/msg/String", "a", Some("/chatter")),
                    probe_sub("std_msgs/msg/String", "b", Some("/chatter")),
                ],
            )
        };
        let counted = |n: u32| {
            loaded(&model_yaml_qos(
                "listener",
                "/chatter",
                "std_msgs/msg/String",
                "",
                &format!("{QOS_DEPTH_1}\n      count: {n}"),
            ))
        };

        let j = join(&twice(), &counted(2));
        assert!(
            j.refusals.is_empty(),
            "count 2 takes both: {:?}",
            j.refusals
        );
        for r in rows_of(&j.inventory) {
            assert_eq!(r.depth, Some(1), "each row takes the declaration: {r:?}");
            assert_eq!(r.contract_refusal, None);
        }
        let rows = j
            .inventory
            .declared_inventory()
            .expect("the contract's rows");
        let row = rows
            .iter()
            .find(|r| r.topic == "/chatter")
            .expect("the row");
        assert_eq!((row.created, row.count), (Created::Init, 2));
        // The sizing side charges both: two subscriptions, two receive slots.
        let model_road = EntityInventory::from_model("listener", &counted(2)).expect("a contract");
        let crate::entity_inventory::Derivation::Derived(k) = model_road.derive() else {
            panic!("the model road derives")
        };
        let crate::entity_inventory::Derivation::Derived(one) =
            EntityInventory::from_model("listener", &counted(1))
                .expect("a contract")
                .derive()
        else {
            panic!("the model road derives")
        };
        assert_eq!(k.max_subscribers, one.max_subscribers + 1);
        // And the payload pools: each creation is a subscription that
        // receives the type, so the per-type count is charged per creation.
        let per_type = |inv: &EntityInventory| -> usize {
            inv.subscribed_types()
                .types()
                .expect("the model road's types resolve")
                .iter()
                .map(|(_, n)| n)
                .sum()
        };
        let one_road = EntityInventory::from_model("listener", &counted(1)).expect("a contract");
        assert_eq!(per_type(&model_road), per_type(&one_road) + 1);

        let over = join(&twice(), &counted(1));
        assert!(
            over.refusals
                .iter()
                .any(|r| r.contains("created 1 time(s)") && r.contains("creates it 2 time(s)")),
            "count 1 is the over-count: {:?}",
            over.refusals
        );

        let under = join(&twice(), &counted(3));
        assert!(
            under
                .refusals
                .iter()
                .any(|r| r.contains("created 3 time(s)") && r.contains("creates it 2 time(s)")),
            "count 3 is the under-count: {:?}",
            under.refusals
        );
    }

    /// GitHub #7030: a service server's and client's contract entries carry
    /// the count too, and the model road charges each creation.
    #[test]
    fn a_service_count_is_charged_per_creation() {
        let per_kind = |entries: &str| {
            let text = format!(
                "meta:\n\
                 \x20 version: 1\n\
                 structure:\n\
                 \x20 nodes:\n\
                 \x20   /a:\n\
                 \x20     scope: system.launch.xml\n\
                 \x20     pkg: demo\n\
                 \x20     exec: a\n\
                 \x20     node_name: a\n\
                 \x20 services:\n\
                 \x20   /add:\n\
                 \x20     type: example_interfaces/srv/AddTwoInts\n\
                 \x20     server: [/a/add]\n\
                 \x20     client: [/a/call]\n\
                 contracts:\n\
                 {entries}"
            );
            let m = loaded(&SystemModel::from_yaml_str(&text).expect("fixture model parses"));
            let crate::entity_inventory::Derivation::Derived(k) =
                EntityInventory::from_model("a", &m)
                    .expect("a contract")
                    .derive()
            else {
                panic!("the model road derives")
            };
            (
                k.per_kind[EntityKind::ServiceServer.tag()],
                k.per_kind[EntityKind::ServiceClient.tag()],
            )
        };
        let unstated = per_kind(
            "\x20 srv_endpoints:\n\x20   /a/add: {}\n\x20 cli_endpoints:\n\x20   /a/call: {}\n",
        );
        assert_eq!(unstated, (1, 1));
        let counted = per_kind(
            "\x20 srv_endpoints:\n\x20   /a/add: { count: 2 }\n\
             \x20 cli_endpoints:\n\x20   /a/call: { count: 3, created: deferred }\n",
        );
        assert_eq!(counted, (2, 3));
    }

    /// GitHub #7030: `created: deferred` bounds the count from above only.
    /// The probe never spins, so it sees fewer than `count` and that is not a
    /// refusal; more than `count` at init alone still is.
    #[test]
    fn a_deferred_count_is_an_upper_bound() {
        let rows = |n: usize| {
            probe(
                "listener",
                ["a", "b", "c"][..n]
                    .iter()
                    .map(|cb| probe_sub("std_msgs/msg/String", cb, Some("/chatter")))
                    .collect(),
            )
        };
        let m = loaded(&model_yaml_qos(
            "listener",
            "/chatter",
            "std_msgs/msg/String",
            "",
            &format!("{QOS_DEPTH_1}\n      count: 2\n      created: deferred"),
        ));
        for n in [0, 1, 2] {
            let j = join(&rows(n), &m);
            assert!(j.refusals.is_empty(), "{n} of at most 2: {:?}", j.refusals);
        }
        let j = join(&rows(3), &m);
        assert!(
            j.refusals.iter().any(|r| r.contains("at most 2 time(s)")),
            "{:?}",
            j.refusals
        );
    }

    /// S1.R14: the declared-QoS rule the executor applies at registration,
    /// over the probe's recorded QoS. A subscription the contract declares
    /// DEEPER than the code asks, or `reliable` where the code asked
    /// `best_effort`, is refused; one the contract NARROWS is taken, which is
    /// the executor's rule too.
    #[test]
    fn an_incompatible_qos_refuses_and_a_narrowing_one_is_taken() {
        use nros_orchestration_ir::qos_override::{QoSDurabilityPolicy, QoSReliabilityPolicy};
        let qos = "      qos:\n        depth: 5\n        reliability: reliable";
        let m = model_yaml_qos("listener", "/chatter", "std_msgs/msg/String", "", qos);
        let join_asking = |a: ProbeQosAsked| {
            join(
                &probe("listener", vec![rust_sub("on_chatter", "/chatter", a)]),
                &loaded(&m),
            )
        };

        let j = join_asking(asked(
            QoSReliabilityPolicy::BestEffort,
            QoSDurabilityPolicy::Volatile,
            1,
        ));
        let r14: Vec<&String> = j
            .refusals
            .iter()
            .filter(|r| r.contains("taking it would"))
            .collect();
        assert_eq!(r14.len(), 2, "depth and reliability: {:?}", j.refusals);
        assert!(r14.iter().any(|r| r.contains("KEEP_LAST(1)")), "{r14:?}");
        assert!(r14.iter().any(|r| r.contains("best_effort")), "{r14:?}");
        assert!(r14.iter().all(|r| r.contains("`/listener`")), "{r14:?}");

        // KEEP_LAST(10) reliable against a declared 5, reliable: taken.
        let j = join_asking(default_qos());
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        assert_eq!(rows_of(&j.inventory)[0].depth, Some(5));
    }

    /// A policy a launch `qos_overrides.*` parameter sets on the instance is
    /// what registers, not the code's value, so the code's value is not
    /// compared for it (the override's agreement with the contract is checked
    /// where the overrides are lowered).
    #[test]
    fn a_policy_the_instance_overrides_is_not_compared() {
        use nros_orchestration_ir::qos_override::{QoSDurabilityPolicy, QoSReliabilityPolicy};
        let qos = "      qos:\n        reliability: reliable";
        let params =
            "      params:\n        qos_overrides./chatter.subscription.reliability: reliable\n";
        let m = model_yaml_qos("listener", "/chatter", "std_msgs/msg/String", params, qos);
        let row = rust_sub(
            "on_chatter",
            "/chatter",
            asked(
                QoSReliabilityPolicy::BestEffort,
                QoSDurabilityPolicy::Volatile,
                10,
            ),
        );
        let j = join(&probe("listener", vec![row.clone()]), &loaded(&m));
        assert!(j.refusals.is_empty(), "{:?}", j.refusals);
        // Negative control: the same row on the same contract with no override.
        let bare = model_yaml_qos("listener", "/chatter", "std_msgs/msg/String", "", qos);
        let j = join(&probe("listener", vec![row]), &loaded(&bare));
        assert!(
            j.refusals.iter().any(|r| r.contains("taking it would")),
            "{:?}",
            j.refusals
        );
    }

    /// A contract that lists one `(kind, type, topic)` twice for one node is
    /// refused when it is read: a resolved row must match at most one entry.
    #[test]
    fn a_workspace_observation_with_a_refusal_fails_like_the_leaf_road() {
        let empty = |refusals: Vec<String>| WorkspaceObservation {
            inventory: EntityInventory::default(),
            read: Vec::new(),
            notes: Vec::new(),
            refusals,
        };
        assert!(empty(Vec::new()).check().is_ok());
        let err = empty(vec!["node `/a` creates publisher `/x`".into()])
            .check()
            .expect_err("a refusal must fail the workspace road too");
        assert!(
            format!("{err}").contains("node `/a` creates publisher `/x`"),
            "{err}"
        );
    }

    #[test]
    fn a_duplicate_contract_entry_refuses() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /listener:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: listener\n\
             \x20 topics:\n\
             \x20   /chatter:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     sub:\n\
             \x20     - /listener/a\n\
             \x20     - /listener/b\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let p = probe(
            "listener",
            vec![probe_sub("std_msgs/msg/String", "a", Some("/chatter"))],
        );
        let j = join(&p, &loaded(&m));
        assert!(
            j.refusals
                .iter()
                .any(|r| r.contains("more than once") && r.contains("`/listener`")),
            "{:?}",
            j.refusals
        );
    }

    /// GitHub #6512 -- every language's probe records the name the code WROTE
    /// (recorder schema 9), so a C or C++ row joins exactly as a Rust row does:
    /// the same component through each road gives the same join keys, under a
    /// non-root namespace and a remap, and a contract that no longer describes
    /// the code is refused on every road -- where a C/C++ row used to be left
    /// unattributed, so a stale contract passed the cmake road while the cargo
    /// road refused it.
    #[test]
    fn every_language_joins_the_same_and_refuses_a_stale_contract() {
        let text = "meta:\n\
             \x20 version: 1\n\
             structure:\n\
             \x20 nodes:\n\
             \x20   /left/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20     remaps:\n\
             \x20     - from: chatter\n\
             \x20       to: /left_out\n\
             \x20   /right/talker:\n\
             \x20     scope: system.launch.xml\n\
             \x20     pkg: demo\n\
             \x20     exec: talker\n\
             \x20 topics:\n\
             \x20   /left_out:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /left/talker/out\n\
             \x20   /right/chatter:\n\
             \x20     type: std_msgs/msg/String\n\
             \x20     pub:\n\
             \x20     - /right/talker/out\n";
        let m = SystemModel::from_yaml_str(text).expect("parses");
        let row = |language, written: &str| {
            with_probe(
                EntityDecl {
                    source_topic: Some(written.into()),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/String".into()),
                        Some(written.into()),
                    )
                },
                Some(language),
                Some(default_qos().0),
            )
        };
        let keys = |j: &Joined| -> Vec<String> {
            let mut k: Vec<String> = j
                .inventory
                .components()
                .iter()
                .flat_map(|c| c.declaration.entities().iter())
                .filter_map(|r| r.name.clone())
                .collect();
            k.sort();
            k
        };
        for language in [
            nros_lang::Language::Rust,
            nros_lang::Language::C,
            nros_lang::Language::Cpp,
        ] {
            let j = join(
                &probe("talker", vec![row(language, "chatter")]),
                &loaded(&m),
            );
            assert!(j.refusals.is_empty(), "{language:?}: {:?}", j.refusals);
            assert_eq!(
                keys(&j),
                vec!["/left_out".to_string(), "/right/chatter".to_string()],
                "{language:?}: one key per instance, through the remap and the namespace"
            );

            // The code now writes another topic; the contract was not updated.
            let j = join(
                &probe("talker", vec![row(language, "renamed")]),
                &loaded(&m),
            );
            assert!(
                !j.refusals.is_empty(),
                "{language:?}: a stale contract is refused on every road"
            );
        }
    }

    /// S1.R13 for a `deferred` entry. The contract cannot state `deferred` yet
    /// (its key is not in the manifest), so the entry is built here directly;
    /// what is tested is the rule the entry is checked by. A deferred entry
    /// the probe never saw is not "never created" (the probe does not spin),
    /// one it saw once is within its count, and two over a count of 1 refuse.
    ///
    /// A OneOf pair is not written: a OneOf is a group of entries the contract
    /// cannot express yet, and this join has no group to check.
    #[test]
    fn a_deferred_entry_refuses_only_over_its_count() {
        let inst = Instance {
            fqn: "/talker".into(),
            namespace: String::new(),
            name: "talker".into(),
            remaps: Vec::new(),
            overrides: Some(BTreeSet::new()),
        };
        let decl = EntityDecl::bare(
            EntityKind::Publisher,
            Some("std_msgs/msg/String".into()),
            Some("/late".into()),
        );
        let entry = Entry {
            key: (
                EntityKind::Publisher,
                "std_msgs/msg/String".into(),
                "/late".into(),
            ),
            decl,
            shape: Cardinality {
                created: Created::Deferred,
                count: 1,
            },
        };
        let row = |id: &str| EntityDecl {
            source_topic: Some("/late".into()),
            ..EntityDecl::bare(
                EntityKind::Publisher,
                Some("std_msgs/msg/String".into()),
                Some(id.into()),
            )
        };
        let run = |rows: Vec<EntityDecl>| {
            let (mut notes, mut refusals) = (Vec::new(), Vec::new());
            join_instance(
                &rows,
                &inst,
                std::slice::from_ref(&entry),
                true,
                true,
                &CensusWaivers::new(),
                &mut notes,
                &mut refusals,
            );
            refusals
        };
        assert!(
            run(vec![]).is_empty(),
            "the probe never sees a deferred one"
        );
        assert!(run(vec![row("a")]).is_empty(), "one is within the count");
        let r = run(vec![row("a"), row("b")]);
        assert!(
            r.len() == 1 && r[0].contains("at most 1 time(s)") && r[0].contains("`b`"),
            "{r:?}"
        );
    }

    /// NO CONTRACT: nothing happens, and that is the byte-identity acceptance.
    #[test]
    fn a_model_with_no_wiring_returns_the_probe_inventory_untouched() {
        let m = SystemModel::from_yaml_str(
            "meta:\n  version: 1\nstructure:\n  nodes:\n    /listener:\n      scope: \
             system.launch.xml\n      pkg: demo\n      exec: listener\n      node_name: \
             listener\n",
        )
        .expect("fixture model parses");
        let p = probe(
            "listener",
            vec![probe_sub(
                "std_msgs/msg/String",
                "on_chatter",
                Some("/chatter"),
            )],
        );
        let j = join(&p, &loaded(&m));
        assert!(!j.contract_seen);
        assert_eq!(j.inventory, p, "untouched, row for row");
        assert!(j.notes.is_empty());
        assert!(j.refusals.is_empty());
    }

    /// A TIMER passes straight through: it subscribes to nothing, so it has no
    /// identity to key on and no QoS to gain, and refusing it would report a
    /// problem that does not exist.
    #[test]
    fn a_timer_is_neither_attributed_nor_refused() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let mut rows = vec![EntityDecl::bare(
            EntityKind::Timer,
            None,
            Some("on_tick".into()),
        )];
        rows.push(probe_sub(
            "std_msgs/msg/String",
            "on_chatter",
            Some("/chatter"),
        ));
        let j = join(
            &probe("listener", rows),
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        let out = rows_of(&j.inventory);
        assert_eq!(out[0].kind, EntityKind::Timer);
        assert!(out[0].contract_refusal.is_none());
        assert_eq!(out[1].depth, Some(1), "its neighbour still joined");
    }

    // ---- issue 1594: the registration observation on the MODEL road -------

    fn observed_sub(callback: &str, written: Option<&str>, in_place: Option<bool>) -> EntityDecl {
        EntityDecl {
            in_place_capable: in_place,
            ..probe_sub("std_msgs/msg/String", callback, written)
        }
    }

    fn model_row_observation(target: &EntityInventory) -> Option<bool> {
        rows_of(target)
            .iter()
            .find(|r| r.kind == EntityKind::Subscription)
            .expect("the model has a subscription row")
            .in_place_capable
    }

    /// Issue 1648 -- the BUFFERED row rides the same join as the in-place
    /// half: an observed `in_place: false` row on the model road now says WHICH
    /// buffered row it took, so a reader no longer needs the component's
    /// language for it. Red before (measured): the model row carried
    /// `in_place_capable` and no buffered row at all.
    #[test]
    fn a_model_row_takes_the_probes_buffered_row_with_its_in_place_half() {
        use crate::entity_inventory::ObservedBufferedRow;
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let target = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .unwrap();
        for row in [
            ObservedBufferedRow::TypedBound,
            ObservedBufferedRow::Unbounded,
        ] {
            let p = probe(
                "listener",
                vec![EntityDecl {
                    observed_buffered_row: Some(row),
                    ..observed_sub("on_chatter", Some("/chatter"), Some(false))
                }],
            );
            let o = observe_registrations(
                &target,
                &p,
                &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
            );
            let sub = rows_of(&o.inventory)
                .into_iter()
                .find(|r| r.kind == EntityKind::Subscription)
                .expect("sub row");
            assert_eq!(sub.in_place_capable, Some(false));
            assert_eq!(sub.observed_buffered_row, Some(row), "{sub:?}");
        }
        // A probe row with no observation lends neither half.
        let p = probe(
            "listener",
            vec![observed_sub("on_chatter", Some("/chatter"), None)],
        );
        let o = observe_registrations(
            &target,
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        let sub = rows_of(&o.inventory)
            .into_iter()
            .find(|r| r.kind == EntityKind::Subscription)
            .expect("sub row");
        assert_eq!(sub.observed_buffered_row, None);
    }

    /// THE join: the model's `/chatter` row gains the sidecar's observation of
    /// the callback-named registration that writes `/chatter`. Before issue
    /// 1594 the model road had no way to carry it, so this row was `None`.
    #[test]
    fn a_model_row_takes_the_probes_observation_through_the_contract_join() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let target = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .unwrap();
        assert_eq!(
            model_row_observation(&target),
            None,
            "from_model observes nothing"
        );

        for obs in [true, false] {
            let p = probe(
                "listener",
                vec![observed_sub("on_chatter", Some("/chatter"), Some(obs))],
            );
            let o = observe_registrations(
                &target,
                &p,
                &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
            );
            assert_eq!(model_row_observation(&o.inventory), Some(obs));
            assert_eq!((o.observed, o.unobserved), (1, 0));
        }
    }

    /// The join's refusals carry over: a remapped node, a relative written
    /// name, a different topic, and an unobserved probe row each leave the
    /// model row UNOBSERVED -- which refuses `registration_path`, the safe
    /// direction -- rather than lending it somebody else's observation.
    #[test]
    fn an_unattributable_probe_row_lends_the_model_row_nothing() {
        let plain = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let remapped = model_yaml(
            "listener",
            "/chatter",
            "std_msgs/msg/String",
            "      remaps:\n      - from: /chatter\n        to: /other\n",
        );
        let cases: [(&SystemModel, EntityDecl, &str); 4] = [
            (
                &remapped,
                observed_sub("on_chatter", Some("/chatter"), Some(true)),
                "remapped node",
            ),
            (
                &plain,
                observed_sub("on_status", Some("/status"), Some(true)),
                "a different topic",
            ),
            (
                &plain,
                observed_sub("on_chatter", Some("/chatter"), None),
                "nothing observed",
            ),
            (
                &plain,
                observed_sub("on_chatter", None, Some(true)),
                "no written topic",
            ),
        ];
        for (m, row, why) in cases {
            let target = EntityInventory::from_model(
                "model",
                &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
            )
            .unwrap();
            let o = observe_registrations(
                &target,
                &probe("listener", vec![row]),
                &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
            );
            assert_eq!(model_row_observation(&o.inventory), None, "{why}");
            assert_eq!((o.observed, o.unobserved), (0, 1), "{why}");
            // Issue 2927 -- the row names the cause that fired.
            let reason = rows_of(&o.inventory)
                .into_iter()
                .find(|r| r.kind == EntityKind::Subscription)
                .and_then(|r| r.observation_refusal)
                .unwrap_or_default();
            assert!(!reason.is_empty(), "{why}: no reason carried");
        }
    }

    /// GitHub #7001 -- the refusal names what the join knew, never "the probe
    /// records no subscription" for a subscription the probe did record. L4's
    /// `mrm_handler` read that for all seven of its subscriptions.
    #[test]
    fn an_unobserved_row_says_whether_the_probe_recorded_it() {
        let reason_for = |m: &SystemModel, rows: Vec<EntityDecl>| {
            let loaded = nros_orchestration_ir::overlay::LoadedModel::bare(m.clone());
            let target = EntityInventory::from_model("model", &loaded).unwrap();
            let o = observe_registrations(&target, &probe("listener", rows), &loaded);
            assert_eq!(
                (o.observed, o.unobserved),
                (0, 1),
                "{:?}",
                rows_of(&o.inventory)
            );
            rows_of(&o.inventory)
                .into_iter()
                .find(|r| r.kind == EntityKind::Subscription)
                .and_then(|r| r.observation_refusal)
                .expect("an unobserved row carries its reason")
        };
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");

        // Recorded, attributed, and no registration observed.
        let why = reason_for(&m, vec![observed_sub("on_chatter", Some("/chatter"), None)]);
        assert!(
            why.contains("records the subscription of `std_msgs/msg/String` on `/chatter`")
                && why.contains("no registration"),
            "{why}"
        );

        // Not recorded at all: the probe ran and created no subscription.
        let why = reason_for(&m, vec![]);
        assert!(
            why.contains("records no subscription of `std_msgs/msg/String` on `/chatter`"),
            "{why}"
        );
    }

    /// Two registrations on one topic: the join refuses the pair, so the model
    /// row stays unobserved rather than taking whichever the probe listed
    /// first. MUTATION CONTROL for "unique on both sides".
    #[test]
    fn two_registrations_on_one_topic_observe_nothing() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let target = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .unwrap();
        let p = probe(
            "listener",
            vec![
                observed_sub("a", Some("/chatter"), Some(true)),
                observed_sub("b", Some("/chatter"), Some(false)),
            ],
        );
        let o = observe_registrations(
            &target,
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        assert_eq!(model_row_observation(&o.inventory), None);
    }

    /// A probe component the model does not launch is never matched to a
    /// model component of another name.
    #[test]
    fn another_components_sidecar_observes_nothing_here() {
        let m = model_yaml("listener", "/chatter", "std_msgs/msg/String", "");
        let target = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .unwrap();
        let p = probe(
            "talker",
            vec![observed_sub("on_chatter", Some("/chatter"), Some(true))],
        );
        let o = observe_registrations(
            &target,
            &p,
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        );
        assert_eq!(model_row_observation(&o.inventory), None);
    }
}
