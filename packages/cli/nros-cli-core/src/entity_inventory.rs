//! phase-403 W9 (issue 0965) -- WHICH ENTITIES AN IMAGE CREATES.
//!
//! The bound inventory (`rosidl_codegen::bounds`) prices a TYPE. It cannot say
//! whether an image subscribes to that type, and three consumers need the
//! second question answered: the zenoh payload class boundaries, the executor
//! arena, and `NROS_EXECUTOR_MAX_CBS`. This module is the second source.
//!
//! It follows `bounds.rs`'s shape deliberately -- ONE data model, rendered into
//! the transports the later stages already speak -- rather than inventing a
//! second inventory mechanism:
//!
//! * [`EntityInventory::to_json`] -- canonical, `nros_entity_inventory.json`.
//! * [`EntityInventory::to_cmake`] -- an `include()`able fragment for the
//!   CMake/Kconfig lane, the same projection `nros_message_bounds.cmake` is.
//! * [`EntityInventory::to_env`] -- `KEY=VALUE` lines, the carrier that reaches
//!   a cargo invocation. `bounds.rs` uses a generated crate's `links` key for
//!   this rung; an entity inventory has no generated crate of its own, and the
//!   knob it feeds (`NROS_EXECUTOR_MAX_CBS`) is read from the ENVIRONMENT by
//!   `nros-node/build.rs`. So the env line IS the cargo transport here, and it
//!   is the same one `nros ws entity-facts` already publishes through
//!   `corrosion_set_env_vars` (`cmake/NanoRosEntityFacts.cmake`).
//!
//! # The JOIN KEY (phase-403 step 1)
//!
//! Counting entities answers `NROS_EXECUTOR_MAX_CBS` and nothing else. The two
//! SIZE consumers need which types are received, which is why every transport
//! also carries [`EntityInventory::subscribed_types`] and
//! [`EntityInventory::received_types`].
//!
//! They are two different sets on purpose. `subscribed_types` is what
//! `nros_derive_message_bound_knobs` narrows the zenoh payload classes with,
//! because those pools have exactly one allocation site and it is reached only
//! from `declare_subscriber`. `received_types` is wider -- a service server, a
//! service client and both action roles all carry receive buffers -- and it is
//! what the executor arena needs. Collapsing them would either price a
//! service's request against a pool it never allocates from, or leave the arena
//! blind to four kinds. See [`EntityKind::receives`] for how each was read off
//! the arena entry types rather than off the names.
//!
//! The spellings join because both inventories key on `pkg/msg/Name`. That is
//! true for messages and cannot be true for services and actions:
//! `BoundInventory::record_message` is called for `.msg` files and for nothing
//! else, so `pkg/srv/Name_Request` and `pkg/action/Name_Result` have no bound
//! entry to join against. A consumer that meets one must REFUSE, and the CMake
//! reader does.
//!
//! # Where the declaration comes from, and why it is AUTHOR-STATED
//!
//! RFC-0043/0044 components create their entities in CONSTRUCTORS, at runtime.
//! The registration macros (`NROS_SUBSCRIBE`, `create_publisher`,
//! `NROS_CREATE_WALL_TIMER`) do know the kind and the type `M` -- but anything they
//! emit is a LINK-SECTION fact, and it exists only after linking. The numbers
//! this inventory feeds are `const` sizes compiled INTO `nros-node`, which is
//! built before a single component TU is compiled. A link-section manifest can
//! therefore VERIFY a count and can never SUPPLY one; that is the direction of
//! the build graph, not a gap in the tooling.
//!
//! So the declaration is AUTHORED, and there are exactly two places to author
//! it. `nano_ros_node_register(... ENTITIES ...)` was the first and is RETIRED
//! -- phase-412 made that keyword a `FATAL_ERROR`, and phase-454 W9 removed the
//! last vestige of its metadata key. The two live surfaces are:
//!
//!   * the CONTRACT sidecar beside the launch file
//!     (`<bringup>/launch/<stem>.contract.yaml`), folded into the SystemModel
//!     and read by [`EntityInventory::from_model`] -- the road for an image
//!     that runs from a bringup;
//!   * `system.toml`'s `[[component]] entities` (RFC-0098 D8), read by
//!     `nros_orchestration_ir::leaf_system` -- the road for a standalone leaf,
//!     which reaches no bringup and therefore no contract.
//!
//! The component IDENTITY still travels `nros-metadata.json`; what that channel
//! no longer carries is the entity list.
//!
//! # An under-report can never be silent
//!
//! Three layers, in the order they fire:
//!
//! 1. **Composition refuses on INCOMPLETE data.** If any component in the image
//!    states no `ENTITIES` at all, [`EntityInventory::derive`] refuses for the
//!    WHOLE image and no knob is derived -- the same rule
//!    `NanoRosMessageBounds.cmake` holds when any type in the closure is
//!    unbounded. A component that really creates nothing says so explicitly
//!    (`ENTITIES NONE`), so ABSENCE always means "nobody said", never "zero".
//! 2. **The derived value carries NO headroom.** It is exactly the declared
//!    slot demand. That is deliberate: it makes the running image a CHECKER of
//!    its own manifest.
//! 3. **A short manifest is a named boot failure.** Registration past the table
//!    returns `NodeError::ExecutorFull`, which names the knob, and
//!    `ComponentNode`'s `ok()` flag makes the entry halt boot naming the
//!    failing node. `MAX_CBS` is the right FIRST consumer precisely because its
//!    under-size failure is already loud: an under-sized ARENA halts during
//!    entity creation, before the first spin, which is why issue 0900 W1's
//!    advisory cannot cover it.
//!
//! # A publisher claims no callback slot, and that is MEASURED
//!
//! `NROS_EXECUTOR_MAX_CBS` sizes the executor's callback-entry table. Every
//! registration site that claims one calls `Executor::next_entry_slot()`, and
//! the 24 sites that do are subscriptions, timers, services, service clients,
//! action servers, action clients and guard conditions. `create_publisher` is
//! not among them -- on the C++ path it writes an `RmwPublisher` into
//! caller-owned storage (`nros-cpp/src/publisher.rs`) and on the C path there
//! is no `nros_executor_add_publisher` to increment `handle_count`.
//!
//! This matters because the mr-canhubk344 bring-up recorded "33 handles" for
//! the island and set `MAX_CBS=36` from it. 33 is the ENTITY count; 14 of those
//! are publishers, which claim no slot. Both numbers are in the inventory, and
//! [`EntityKind::callback_slots`] is the only place the difference is spelled.
//!
//! # The infrastructure services are NOT a hidden term, and that was checked
//!
//! The obvious way for this derivation to be short is an entity the executor
//! creates that no component declares. There are two candidates and neither
//! claims a slot: `ParamState` is "stored outside the arena so it doesn't
//! consume `MAX_CBS` slots" (`parameter_services.rs`), and the five REP-2002
//! lifecycle servers go through `create_lc_srv`, which calls
//! `session.create_service` directly and never
//! `Executor::register_service_*`. So the declared application entities are the
//! whole demand -- which is what makes rule 2 above (no headroom) a checkable
//! claim rather than a hopeful one.

use std::collections::BTreeMap;

use nros_sizing_descriptor::Created;

// phase-454 W3 -- the QoS VALUE vocabulary, taken from the module that already
// owned it for `qos_overrides.*`. Parsing `best_effort` a second time here is
// how a second vocabulary starts; see that module's header.
use nros_orchestration_ir::qos_override::{
    QoSDurabilityPolicy, QoSHistoryPolicy, QoSReliabilityPolicy, durability_spelling,
    history_spelling, parse_durability, parse_history, parse_reliability, reliability_spelling,
};

// phase-454 W8 -- `buffer:` and the derivation it selects. NOT in the module
// above: `buffer` never reaches a `qos_overrides.*` parameter, no runtime folds
// it into a `QoSProfile`, and it is not a QoS policy at all (RFC-0100 D9).
use crate::queue_depth::{
    BufferDiagnostic, BufferDiscipline, NoDefault, RateMilliHz, depth_default, diagnose,
};

/// Bumped when the shape of the emitted inventory changes incompatibly.
/// A consumer that does not recognise the version must refuse, never guess.
///
/// **2** (phase-403 step 1): the fragment now also carries WHICH TYPES THE
/// IMAGE RECEIVES -- `NROS_ENTITY_SUBSCRIBED_TYPES` and its wider sibling
/// `NROS_ENTITY_RECEIVED_TYPES`, each with its own status. A version-1 fragment
/// carries neither, and a reader that treated its absence as "no type is
/// received" would derive a payload class over an EMPTY set and publish a
/// number smaller than any real sample. That is an incompatible addition even
/// though nothing moved, so it bumps.
///
/// **3** (phase-403 step 2): the declared QoS DEPTHS --
/// `NROS_ENTITY_DECLARED_DEPTHS` and, load-bearing beside it,
/// `NROS_ENTITY_UNDECLARED_DEPTH_COUNT`. Bumps on the same argument: a
/// version-2 fragment carries no depth at all, and a reader that took the
/// absent list for "every endpoint is depth 0" would size an arena an order of
/// magnitude short. Absence has to be distinguishable from zero here too.
///
/// **4** (phase-454 W2): the depth table SPLIT BY KIND. A publisher's declared
/// depth now travels, in `NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER` beside its own
/// `_COUNT` and `NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER`, and
/// `NROS_ENTITY_DECLARED_DEPTHS` is correspondingly SUBSCRIPTIONS only. Two
/// reasons to bump rather than to add quietly. The second variable is the
/// familiar one: a reader that took its absence from a version-3 fragment for
/// "no publisher in this image declared a depth" would be reading an older
/// CLI's silence as an answer. The first is the narrowing -- a version-3
/// fragment's `NROS_ENTITY_DECLARED_DEPTHS` was defined over every
/// depth-carrying kind, and while no in-tree producer ever put a non-
/// subscription row in one, the variable's DEFINITION changed and a reader
/// cannot tell which definition it is holding without the version.
///
/// **5** (phase-454 W3, issue 1256): the OTHER THREE QoS policies. The contract
/// has been able to state `reliability`, `durability` and `history` per endpoint
/// for four phases; ~~`depth_of`~~ read the depth and dropped them. They now travel
/// as `NROS_ENTITY_DECLARED_{RELIABILITY,DURABILITY,HISTORY}[_PUBLISHER]` with
/// per-kind undeclared counts and their own _QOS_POLICY_STATUS. Bumps for the
/// familiar reason -- absence of a list in a version-4 fragment is an older
/// CLI's silence, not "no endpoint declared" -- and for a second one that is
/// NOT merely additive: `NROS_ENTITY_DECLARED_DEPTH_STATUS` can now read
/// `refused` for a reason a version-4 reader has never seen, `history =
/// keep_all` on some endpoint. A KEEP_ALL queue has no static bound, so a depth
/// stated beside it prices nothing (RFC-0100 D6), and a reader that kept using
/// the old list would size from a number that has stopped meaning what it said.
///
/// **6** (phase-454 W8, RFC-0100 D9): the depth table's rows now have a
/// PROVENANCE, and `NROS_ENTITY_DERIVED_DEPTHS` / `_COUNT` publish it. Bumps for
/// the familiar reason and for one that is, again, not additive.
///
/// The familiar half: an absent `NROS_ENTITY_DERIVED_DEPTHS` in a version-5
/// fragment is an older CLI's silence, not "this image derived no depth", and a
/// reader that took it for the second would report a derived number as stated.
///
/// The half that is not additive: `NROS_ENTITY_DECLARED_DEPTHS`'s DEFINITION
/// moved again. In version 5 every entry in it was a number a contract author
/// wrote; from version 6 an entry may be one this CLI derived from a
/// `buffer: queue` endpoint's publish and drain rates. Same variable, same
/// shape, different warrant -- and a consumer that asserts against the list
/// (rather than sizing from it) must now read the derived subset and exclude
/// it. The in-tree asserting consumer already does, one function over: see
/// [`EntityInventory::to_declared_qos_header`] and [`DepthSource`].
pub const ENTITY_INVENTORY_SCHEMA_VERSION: u32 = 6;

/// Canonical artifact name.
pub const ENTITY_INVENTORY_JSON_NAME: &str = "nros_entity_inventory.json";

/// CMake projection of [`ENTITY_INVENTORY_JSON_NAME`], beside it.
pub const ENTITY_INVENTORY_CMAKE_NAME: &str = "nros_entity_inventory.cmake";

/// A kind of entity a component creates.
///
/// The set is closed on purpose: an unrecognised spelling is a REFUSAL, never a
/// row this module skips. A skipped row is exactly an under-report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntityKind {
    Publisher,
    Subscription,
    Timer,
    ServiceServer,
    ServiceClient,
    ActionServer,
    ActionClient,
    GuardCondition,
    /// A device event source: a job device's completion or a source's frame,
    /// registered with `Executor::register_device`.
    Device,
}

/// Every kind, in emission order. The one list; a second one is how a kind
/// silently stops being counted.
pub const ALL_ENTITY_KINDS: &[EntityKind] = &[
    EntityKind::Publisher,
    EntityKind::Subscription,
    EntityKind::Timer,
    EntityKind::ServiceServer,
    EntityKind::ServiceClient,
    EntityKind::ActionServer,
    EntityKind::ActionClient,
    EntityKind::GuardCondition,
    EntityKind::Device,
];

/// The count the executor arena's model prices for `kind`, read from a
/// derivation's `per_kind` table.
///
/// The arena model has one row per entry SHAPE, not per kind: a device entry
/// (an atomic flag, its slot, its wake reference, a sample bit and the
/// continuation) fits the guard-condition row's fixed allowance, which
/// `nros-node` asserts at compile time. So the guard-condition row carries
/// guards and devices together, and a declared device is never priced at
/// zero. `None` when the table has no row for `kind`.
pub fn arena_priced_count(
    per_kind: &BTreeMap<&'static str, usize>,
    kind: EntityKind,
) -> Option<usize> {
    let n = *per_kind.get(kind.tag())?;
    Some(match kind {
        EntityKind::GuardCondition => {
            n + per_kind.get(EntityKind::Device.tag()).copied().unwrap_or(0)
        }
        _ => n,
    })
}

/// phase-550 W15 (RFC-0126 Q6, amended 2026-11-14) -- where the metadata probe
/// ran AND the bringup also declares a component's `entities`, the two are one
/// fact stated twice, and they must agree: a hand declaration that a probe
/// contradicts is a second source that has already drifted. One line per
/// component that disagrees, naming both counts; empty when they agree.
///
/// The comparison is per KIND count, the unit every pool is sized in. A
/// declared component the probe recorded under no name of that spelling (its
/// `[[component]] name`, else its class) disagrees too: nothing observed it.
/// A component only the probe recorded is not compared, because declaring is
/// optional where the probe runs; nor is a row the probe registered without a
/// statement (`Absent`, `NotLaunched`), which observed nothing.
pub fn declaration_disagreements(
    declared: &[(String, Vec<EntityDecl>)],
    observed: &EntityInventory,
) -> Vec<String> {
    use std::collections::BTreeMap;
    fn counts(rows: &[EntityDecl]) -> BTreeMap<EntityKind, usize> {
        let mut m = BTreeMap::new();
        for e in rows {
            *m.entry(e.kind).or_insert(0) += 1;
        }
        m
    }
    fn render(m: &BTreeMap<EntityKind, usize>) -> String {
        if m.is_empty() {
            return "nothing".to_string();
        }
        m.iter()
            .map(|(k, n)| format!("{} x{n}", k.tag()))
            .collect::<Vec<_>>()
            .join(", ")
    }
    let rows = observed.components();
    let mut out = Vec::new();
    for (name, decls) in declared {
        let Some(row) = rows
            .iter()
            .find(|r| &r.component == name)
            .or_else(|| rows.iter().find(|r| &r.class == name))
        else {
            out.push(format!(
                "`{name}` declares {}, and the probe recorded no component of that name",
                render(&counts(decls))
            ));
            continue;
        };
        // A row the probe registered but made no statement about is not an
        // observation, so there is nothing for the declaration to disagree with.
        if matches!(
            row.declaration,
            Declaration::Absent | Declaration::NotLaunched
        ) {
            continue;
        }
        let want = counts(decls);
        // GitHub #6745 -- a declaration states what the CODE creates, so the
        // rows the runtime created for its own use (each node's `/rosout`
        // writer, a parameter service, `/clock`) are not compared with it.
        // The image's own features size those (GitHub #7032).
        let code: Vec<EntityDecl> = row.declaration.code_entities().cloned().collect();
        let got = counts(&code);
        if want != got {
            out.push(format!(
                "`{name}` declares {}, and the probe recorded {}",
                render(&want),
                render(&got)
            ));
        }
    }
    out
}

impl EntityKind {
    /// The canonical spelling, used on every transport and in the declaration.
    pub fn tag(self) -> &'static str {
        match self {
            EntityKind::Publisher => "publisher",
            EntityKind::Subscription => "subscription",
            EntityKind::Timer => "timer",
            EntityKind::ServiceServer => "service_server",
            EntityKind::ServiceClient => "service_client",
            EntityKind::ActionServer => "action_server",
            EntityKind::ActionClient => "action_client",
            EntityKind::GuardCondition => "guard_condition",
            EntityKind::Device => "device",
        }
    }

    /// How many `NROS_EXECUTOR_MAX_CBS` callback-entry slots ONE entity of this
    /// kind claims.
    ///
    /// MIRROR of the `Executor::next_entry_slot()` call sites in
    /// `packages/core/nros-node/src/executor/{spin,action}.rs`, held to them by
    /// `scripts/check-entity-slot-costs.py`. The CLI cannot depend on
    /// `nros-node` -- that crate is `no_std`, platform-gated and built for the
    /// target, not the host -- so the mapping is restated here AND gated, which
    /// is the difference between this and a comment that drifts.
    ///
    /// A publisher is 0. See the module docs: it is the number the island's
    /// hand-count got wrong, and it is worth 14 slots on that image.
    pub fn callback_slots(self) -> usize {
        match self {
            EntityKind::Publisher => 0,
            EntityKind::Subscription
            | EntityKind::Timer
            | EntityKind::ServiceServer
            | EntityKind::ServiceClient
            | EntityKind::ActionServer
            | EntityKind::ActionClient
            | EntityKind::GuardCondition
            | EntityKind::Device => 1,
        }
    }

    /// Does an entity of this kind RECEIVE a serialized payload?
    ///
    /// Read off the arena entry types in
    /// `packages/core/nros-node/src/executor/arena.rs`, which is where a
    /// receive buffer is actually spelled -- not off the names, which mislead
    /// in both directions (a service CLIENT receives; an action CLIENT receives
    /// three different things).
    ///
    /// * `Subscription` -- the topic sample. `SubBufferedRawCEntry` and its
    ///   siblings.
    /// * `ServiceServer` -- the REQUEST. `SrvRawEntry<REQ_BUF, REPLY_BUF>`
    ///   carries a `req_buffer`.
    /// * `ServiceClient` -- the REPLY. `ServiceClientRawArenaEntry<REPLY_BUF>`
    ///   carries a `reply_buffer`.
    /// * `ActionServer` -- three: the SendGoal request, the GetResult request
    ///   and the CancelGoal request.
    ///   `ActionServerRawArenaEntry<GOAL_BUF, RESULT_BUF, FEEDBACK_BUF, _>`.
    /// * `ActionClient` -- three: the goal RESPONSE, the result RESPONSE and
    ///   the feedback message. `ActionClientRawArenaEntry` has the same three
    ///   const buffers, which is the clearest statement that "client" says
    ///   nothing about direction.
    /// * `Publisher` -- no. It SERIALIZES into a per-call stack array
    ///   (`DEFAULT_TX_BUF` in `executor/types.rs`), which is a transmit buffer
    ///   and a different question.
    /// * `Timer`, `GuardCondition` -- no payload at all.
    /// * `Device` -- none through the executor: a device's result is taken
    ///   from its port, into memory the job named.
    ///
    /// This is the SEMANTIC predicate. It is deliberately wider than
    /// [`Self::receives_topic_sample`], because the two answer different
    /// questions and collapsing them is how a buffer gets sized too small.
    pub fn receives(self) -> bool {
        match self {
            EntityKind::Subscription
            | EntityKind::ServiceServer
            | EntityKind::ServiceClient
            | EntityKind::ActionServer
            | EntityKind::ActionClient => true,
            EntityKind::Publisher
            | EntityKind::Timer
            | EntityKind::GuardCondition
            | EntityKind::Device => false,
        }
    }

    /// Does an entity of this kind draw from the backend's TOPIC PAYLOAD
    /// pools -- the two statically sized classes
    /// `NROS_SUBSCRIBER_BUFFER_BYTES` / `NROS_SUBSCRIBER_LARGE_SIZE` size?
    ///
    /// Only a subscription, and that is MEASURED rather than assumed: in
    /// `packages/rmw/zenoh/nros-rmw-zenoh/src/shim/subscriber.rs` the pools
    /// `SMALL_PAYLOADS` / `LARGE_PAYLOADS` are reached through exactly one
    /// allocation, `alloc_payload_block(rx_buffer_hint)`, and it has exactly
    /// one caller -- the `declare_subscriber` path. A service server's request
    /// buffer and an action client's feedback buffer are real receive buffers
    /// and neither is one of these blocks; they are sized by other knobs.
    ///
    /// So narrowing the payload classes to subscriptions is not an
    /// under-count. Including the other receiving kinds would not make the
    /// number safer -- it would make it describe a pool those entities never
    /// allocate from.
    pub fn receives_topic_sample(self) -> bool {
        matches!(self, EntityKind::Subscription)
    }

    /// Does an entity of this kind have a QoS HISTORY DEPTH at all?
    ///
    /// phase-403 step 2. `@depth=N` is a QoS attribute, and a timer and a guard
    /// condition are not endpoints -- they carry no QoS, so a depth on one is a
    /// statement about nothing. It is REJECTED rather than ignored, for the
    /// reason an unknown kind is: a silently ignored attribute is a declaration
    /// the author believes they made.
    ///
    /// Every other kind does carry one. A publisher's depth sizes no receive
    /// buffer, so nothing reads it yet, but it is a real QoS field and
    /// forbidding it here would make the grammar say something false.
    pub fn carries_qos_depth(self) -> bool {
        !matches!(
            self,
            EntityKind::Timer | EntityKind::GuardCondition | EntityKind::Device
        )
    }

    /// Parse one declared kind.
    ///
    /// Accepts the canonical [`Self::tag`] plus the short spellings a human
    /// writing a CMake argument reaches for. Anything else is an ERROR and not
    /// a skipped row -- see the type docs.
    pub fn parse(s: &str) -> Result<Self, String> {
        let norm = s.trim().to_ascii_lowercase().replace('-', "_");
        Ok(match norm.as_str() {
            "publisher" | "pub" => EntityKind::Publisher,
            "subscription" | "sub" | "subscriber" => EntityKind::Subscription,
            "timer" | "tmr" => EntityKind::Timer,
            "service_server" | "service" | "srv" | "server" => EntityKind::ServiceServer,
            "service_client" | "client" => EntityKind::ServiceClient,
            "action_server" => EntityKind::ActionServer,
            "action_client" => EntityKind::ActionClient,
            "guard_condition" | "guard" => EntityKind::GuardCondition,
            "device" => EntityKind::Device,
            _ => {
                return Err(format!(
                    "unknown entity kind `{s}` -- expected one of: {}",
                    ALL_ENTITY_KINDS
                        .iter()
                        .map(|k| k.tag())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        })
    }
}

/// One declared entity.
///
/// `type_name` is the ROS name the bound inventory prices (`pkg/msg/Name`) --
/// the same spelling `TypeBoundEntry::type_name` uses, so the two inventories
/// join without a second naming convention. It is OPTIONAL because a timer and
/// a guard condition carry no type, and because a count is useful before every
/// call site has been annotated. `name` is the topic / service / action name.
/// `depth` is the QoS HISTORY DEPTH the author declared (phase-403 step 2), and
/// it is `Option` for the reason every other field here is: the arena's
/// per-subscription cost is `(depth + 1) * bound + (depth + 1) * 8`, so a
/// DEFAULT is wrong by up to 10x in either direction -- assuming the ROS
/// default 10 inflates an image that states 1 tenfold, and assuming 1
/// UNDER-sizes one that took the default. `None` means NOBODY SAID, and a
/// consumer that needs a depth must refuse on it. It must never read as 0.
///
/// # The other three policies (phase-454 W3, issue 1256)
///
/// `reliability`, `durability` and `history` ride here for the same reason and
/// under the same rule. Each is `Option` and `None` means NOBODY SAID: an
/// undeclared `reliability` is NOT `best_effort`, and a consumer that needs one
/// -- XRCE's two 64 KiB `*_reliable_buf` are the first -- must refuse rather
/// than assume, on the safe side of its own question.
///
/// They were stated, resolved and dropped for four phases: the contract schema
/// has carried all four since `QosDecl` existed, the resolver's `effective_qos` resolves them
/// per endpoint into the SystemModel, and `from_model` read `qos.depth` and
/// nothing else. The one with a live defect behind it is `history`: a
/// `keep_all` endpoint was priced at whatever `depth` said, which is a silent
/// UNDER-size (RFC-0100 D6) -- see [`EntityInventory::declared_depths`], which
/// refuses on it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityDecl {
    pub kind: EntityKind,
    pub type_name: Option<String>,
    pub name: Option<String>,
    pub depth: Option<u32>,
    /// phase-454 W3 -- `reliable` / `best_effort`, or `None` for "nobody said".
    pub reliability: Option<QoSReliabilityPolicy>,
    /// phase-454 W3 -- `volatile` / `transient_local`, or `None`.
    pub durability: Option<QoSDurabilityPolicy>,
    /// phase-454 W3 -- `keep_last` / `keep_all`, or `None`.
    pub history: Option<QoSHistoryPolicy>,
    /// phase-454 W8 -- `latest` / `queue`, or `None` for "nobody said".
    ///
    /// NOT a QoS policy and not a size (RFC-0100 D9): it is the FAULT MODE the
    /// author declared for a `sampled: true` subscription. `None` must never read
    /// as `Latest` even though `latest` is the schema's default when the key is
    /// absent -- see [`crate::queue_depth::BufferDiscipline`].
    pub buffer: Option<BufferDiscipline>,
    /// phase-454 W8 -- how fast this endpoint's topic is published.
    ///
    /// The numerator of the queue-depth derivation. Read from the model's
    /// `contracts.topics.<topic>.rate_hz`, or failing that from the
    /// `min_rate_hz` the topic's publishers promise.
    pub publish_rate: Option<RateMilliHz>,
    /// phase-454 W8 -- how fast the consuming timer drains it.
    ///
    /// The denominator. Authored as `paths.<p>.trigger: { timer: { rate_hz } }`
    /// and read from exactly there -- `contracts.node_paths.<p>.trigger`, which
    /// the SystemModel has carried since rlm v0.1.37 (issue 1339). A model
    /// older than that carries no trigger, so this is `None` and the endpoint
    /// gets [`crate::queue_depth::NoDefault::NoDrainRate`] rather than a depth
    /// derived from a rate nobody stated.
    pub drain_rate: Option<RateMilliHz>,
    /// phase-519 W3b (RFC-0074) -- a SUBSCRIPTION's declared arrival rate,
    /// from `contracts.sub_endpoints.<ep>.arrival_curve.rate_hz`. `None` for
    /// "nobody declared one", and on every other kind.
    ///
    /// Carried to the registration through the sizing descriptor
    /// ([`nros_sizing_descriptor::Endpoint::arrival_rate_mhz`]), where the
    /// executor hands it to the backend in
    /// `rmw_subscription_options_t::arrival_rate_mhz`. The XRCE backend paces
    /// its data request from it; zenoh enforces the same declaration at the
    /// router instead and ignores the field.
    pub arrival_rate: Option<RateMilliHz>,
    /// phase-454 W12 -- the topic / service name AS THE SOURCE WRITES IT.
    ///
    /// The JOIN KEY between this row and a contract endpoint, and the reason it
    /// is a separate field from [`Self::name`]: on the metadata-probe road
    /// `name` is the entity's `id`, which for a SUBSCRIPTION is the CALLBACK
    /// name (`on_chatter`) and not the topic. The probe records the written
    /// topic separately (`unresolved_topic`), and that is the only spelling
    /// both inventories can be compared on.
    ///
    /// `None` on every producer but the probe: the `ENTITIES` grammar and
    /// `from_model` both put the topic in `name` already, so there is nothing
    /// to carry twice. WRITTEN, not resolved -- a relative or private spelling
    /// arrives here verbatim. On a row the join ATTRIBUTED it is replaced by
    /// the RESOLVED name the row registers on. [`crate::contract_join`]
    /// resolves it once per
    /// node instance that runs the component, against that instance's
    /// namespace, node name and remaps, with the runtime's own rule
    /// (`nros_core::names::resolve_name`).
    pub source_topic: Option<String>,
    /// phase-454 W12 -- why this row carries no contract QoS.
    ///
    /// `Some` only when a contract WAS authored for this image and this row
    /// could not be attributed to one of its endpoints WITH CERTAINTY. `None`
    /// where no contract was authored at all: that is "nobody said"
    /// (`Fact::Absent`), which is a different statement from "I looked and
    /// could not tell" (`Fact::Refused`) -- RFC-0100 D6.
    ///
    /// It is the reason and not a flag because the consumer that reads it (the
    /// sizing descriptor) publishes the prose to whoever sizes a buffer from
    /// this endpoint, rather than to a build log nobody kept.
    pub contract_refusal: Option<String>,
    /// Issue 2927 -- why this subscription carries no REGISTRATION
    /// observation on the model road: the specific reason the contract join
    /// could not attribute the probe's row to it. `None` where the row was
    /// observed, or where no join ran.
    pub observation_refusal: Option<String>,
    /// phase-457 W3 -- can THIS endpoint's registration dispatch out of the
    /// backend's own receive slot? `None` = nobody observed it.
    ///
    /// The per-ENDPOINT half of `registration_path` (RFC-0100 D1, issues
    /// 1319 / 1340). `Some` only on the metadata-PROBE road, and only for a
    /// subscription: the probe runs the registration, and
    /// `Executor::open_subscription` -- the one site in the tree that reads
    /// `supports_process_in_place` -- reports what the call site answered.
    ///
    /// **`None` on every other producer, and that is a REFUSAL.** The `ENTITIES`
    /// grammar and `from_model` describe what an image CREATES; which of the
    /// executor's eleven registration entry points its code calls is a property
    /// of the SOURCE, and no declaration can carry it. Reading `None` as `false`
    /// would state a path nobody measured, and the direction that costs is the
    /// other one: an endpoint credited with in-place dispatch is priced at no
    /// receive region at all.
    pub in_place_capable: Option<bool>,
    /// Issue 1648 -- which BUFFERED registration row this subscription's
    /// registration claimed, as the metadata probe OBSERVED it (sidecar schema
    /// v4, `buffered`).
    ///
    /// The buffered counterpart of [`Self::in_place_capable`], set by the same
    /// observation and `None` under the same rule: NOBODY OBSERVED IT, which is
    /// a refusal and never a default. It is what lets a reader of the row stop
    /// inferring the buffered row from the component's LANGUAGE, which issue
    /// 1319's table shows is a proxy (a C/C++ site with no hint takes `RX_BUF`
    /// exactly like a Rust generic one).
    pub observed_buffered_row: Option<ObservedBufferedRow>,
    /// How many times the contract says the code creates
    /// this endpoint, and when (`count` and `created` on
    /// `contracts.{pub,sub,srv,cli}_endpoints.<ep>`). `None` where nobody
    /// stated either, which every consumer reads as one endpoint created
    /// before the first spin; see [`Self::instances`].
    pub cardinality: Option<DeclaredCardinality>,
    /// GitHub #7556 -- `Some` when the endpoint's topic is carried as E2E
    /// companion frames (the contract's `e2e` row, realized
    /// `carrier: companion`): the bytes a frame carries beyond the declared
    /// type (`nros_rmw::companion_layout`).
    ///
    /// * A SUBSCRIPTION receives each sample wrapped. The payload classes and
    ///   the arena size it at the type's bound plus this, never at the bound
    ///   alone, which is the block the backend refuses at run time.
    /// * A PUBLISHER sends each sample twice: as itself, and as a frame on
    ///   the companion topic, through a second publisher the backend opens
    ///   for it (GitHub #7603 follow-up). Every session pool counts that
    ///   second publisher: a publisher slot, a liveliness token, and a
    ///   transient-local cache when the topic is transient-local.
    pub companion_overhead: Option<usize>,
    /// What the metadata PROBE recorded about this row beyond its name: the
    /// language of the sidecar it came from and the QoS the call site asked
    /// for. `None` on every other producer.
    ///
    /// The endpoint join reads both: the language decides whether the row's
    /// name is the one the source WROTE (and so can be resolved per node
    /// instance), and the QoS is what the contract's declared QoS is checked
    /// against (RFC-0150 S1.R14).
    pub probe: Option<ProbeFacts>,
    /// The deadline, liveliness and lifespan the contract declares for this
    /// endpoint. Every one is absent on a producer that is not the contract.
    pub timing: TimingQos,
    /// A service CLIENT's declared `cli.<e>.timeout`, microseconds, from
    /// `contracts.cli_endpoints.<ep>.timeout_ms`. Absent when nobody stated
    /// one, and on every other kind.
    ///
    /// Carried to the runtime on the node's `[[inventory]]` row
    /// ([`nros_sizing_descriptor::InventoryEntry::call_timeout_us`]), where a
    /// Rust component's call waits exactly this long.
    pub call_timeout_us: nros_sizing_descriptor::Fact<u64>,
}

/// The three time-based QoS policies a contract declares for an endpoint,
/// each a [`nros_sizing_descriptor::Fact`]: stated, refused with the reason
/// the declared value cannot be carried, or absent when nobody declared it.
///
/// Durations are microseconds, so a contract's fractional milliseconds
/// survive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimingQos {
    pub deadline_us: nros_sizing_descriptor::Fact<u64>,
    pub liveliness: nros_sizing_descriptor::Fact<nros_sizing_descriptor::Liveliness>,
    pub liveliness_lease_us: nros_sizing_descriptor::Fact<u64>,
    pub lifespan_us: nros_sizing_descriptor::Fact<u64>,
}

impl Default for TimingQos {
    fn default() -> Self {
        use nros_sizing_descriptor::Fact;
        Self {
            deadline_us: Fact::Absent,
            liveliness: Fact::Absent,
            liveliness_lease_us: Fact::Absent,
            lifespan_us: Fact::Absent,
        }
    }
}

impl TimingQos {
    /// The three policies as the model's `Qos` states them.
    pub fn from_model_qos(q: Option<&ros_launch_manifest_model::Qos>) -> Self {
        use nros_sizing_descriptor::Fact;
        let Some(q) = q else {
            return Self::default();
        };
        let liveliness = match q.liveliness.as_deref() {
            None => Fact::Absent,
            Some(s) => match nros_sizing_descriptor::Liveliness::parse(s) {
                Ok(l) => Fact::Stated(l),
                Err(e) => Fact::Refused(format!("the contract's liveliness: {e}")),
            },
        };
        Self {
            deadline_us: millis_f64_to_us("deadline", q.deadline_ms),
            liveliness,
            liveliness_lease_us: millis_f64_to_us("lease_duration", q.lease_duration_ms),
            lifespan_us: match q.lifespan_ms {
                None => Fact::Absent,
                Some(0) => Fact::Refused(
                    "the contract's lifespan is 0 ms, which is not a duration".to_string(),
                ),
                Some(ms) => match ms.checked_mul(1000) {
                    Some(us) => Fact::Stated(us),
                    None => Fact::Refused(format!(
                        "the contract's lifespan of {ms} ms does not fit in microseconds"
                    )),
                },
            },
        }
    }
}

/// A contract duration in (possibly fractional) milliseconds, as whole
/// microseconds. A value that is not a positive finite duration, or rounds to
/// zero, is refused naming it rather than carried as "no limit".
fn millis_f64_to_us(what: &str, ms: Option<f64>) -> nros_sizing_descriptor::Fact<u64> {
    use nros_sizing_descriptor::Fact;
    let Some(ms) = ms else {
        return Fact::Absent;
    };
    let us = (ms * 1000.0).round();
    if !ms.is_finite() || us < 1.0 || us > u64::MAX as f64 {
        return Fact::Refused(format!(
            "the contract's {what} of {ms} ms is not a positive duration of at least one \
             microsecond"
        ));
    }
    Fact::Stated(us as u64)
}

/// What the metadata probe recorded about one endpoint row, beside its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeFacts {
    /// The sidecar's `language`. `None` when the document did not say.
    pub language: Option<nros_lang::Language>,
    /// The QoS the call site asked for, when the row carried one.
    pub qos: Option<ProbeQos>,
    /// The RUNTIME created this endpoint for its own use (sidecar
    /// `"creator": "runtime"`): a parameter service, `/rosout`, a lifecycle
    /// service, an action's internal endpoint. The endpoint join does not
    /// refuse such a row for being missing from the contract. Recorded by
    /// the creator, never inferred from the name.
    pub runtime_created: bool,
    /// GitHub #7437 -- a service client row the probe recorded with a reply
    /// callback (sidecar `reply_callback`, schema v15). Such a client holds a
    /// request buffer in the executor arena. `false` on every other kind.
    pub reply_callback: bool,
}

/// The QoS one probe row recorded: what the CODE asked for, before any
/// contract had its say.
///
/// `SystemDefault` is a real value here (the call site stated no opinion),
/// unlike in a contract, where no spelling of it is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeQos {
    pub reliability: QoSReliabilityPolicy,
    pub durability: QoSDurabilityPolicy,
    pub depth: u32,
}

/// Issue 1648 -- the buffered registration row a probe observed: the receive
/// slot is a bound the call site stated (`typed_bound`), or the closure buffer
/// `RX_BUF` (`unbounded`). Spelled as the sizing descriptor spells the same two
/// rows, so a reader maps one onto the other without a second vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObservedBufferedRow {
    TypedBound,
    Unbounded,
}

impl ObservedBufferedRow {
    /// Parse the sidecar spelling. An unknown spelling is `None` -- an
    /// observation this reader cannot read is no observation, and `None` is
    /// the refusal every consumer already honours.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "typed_bound" => Some(Self::TypedBound),
            "unbounded" => Some(Self::Unbounded),
            _ => None,
        }
    }
}

/// How many endpoints one declared row stands for, and when the code creates
/// them: `created` is [`Created::Init`] (before the first spin,
/// exactly `count` of them) or [`Created::Deferred`] (later, at most `count`).
///
/// A contract states it on the endpoint entry (`count: 2`) when one node
/// creates the same `(kind, type, topic)` more than once -- Autoware's
/// `control_command_gate` subscribes to its odometry from two helpers. The
/// two creations are ONE endpoint of the contract, so declaring two rows is
/// refused as a duplicate; the count is the only spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclaredCardinality {
    pub created: Created,
    pub count: u32,
}

impl DeclaredCardinality {
    /// The model's two keys as one fact: `None` when neither is stated, else
    /// the stated values with the schema's defaults (`count: 1`,
    /// `created: init`) for the one left out.
    fn from_model(
        count: Option<u32>,
        created: Option<ros_launch_manifest_model::CreatedContract>,
    ) -> Option<Self> {
        if count.is_none() && created.is_none() {
            return None;
        }
        Some(Self {
            created: match created {
                Some(ros_launch_manifest_model::CreatedContract::Deferred) => Created::Deferred,
                Some(ros_launch_manifest_model::CreatedContract::Init) | None => Created::Init,
            },
            count: count.unwrap_or(1),
        })
    }
}

impl EntityDecl {
    /// The topic / service / action name this endpoint REGISTERS on — the one
    /// spelling every topic-keyed view of this row means (issue 1602).
    ///
    /// Not [`Self::name`]: on the metadata-probe road `name` is the entity's
    /// `id`, which for a subscription is the CALLBACK (`on_chatter`), a name
    /// that exists nowhere on the wire. The probe carries the written topic in
    /// [`Self::source_topic`], so that wins where it was stated; every other
    /// producer leaves it `None` and already puts the topic in `name`.
    ///
    /// A row the contract join ATTRIBUTED has `name` and `source_topic` both
    /// rewritten to the RESOLVED name, so the two agree by construction. An
    /// unattributed probe row reports what the source WROTE, which may be
    /// relative: still the endpoint's own name, never the callback's.
    pub fn topic(&self) -> Option<&str> {
        self.source_topic.as_deref().or(self.name.as_deref())
    }

    /// How many endpoints this row stands for: the contract's `count`, or
    /// one where it stated none. Every per-kind total counts a row this many
    /// times, so a subscription created twice is charged two receive slots.
    pub fn instances(&self) -> usize {
        self.cardinality
            .map_or(1, |c| usize::try_from(c.count).unwrap_or(usize::MAX))
    }

    /// A row that states no QoS policy at all.
    ///
    /// Every producer but `from_model` builds one of these -- the `ENTITIES`
    /// grammar models only `@depth=`, and the timer/service rows carry no QoS
    /// by construction. Spelled once so that adding a fifth policy is one
    /// signature change rather than a sweep over thirteen struct literals, and
    /// so that a site which MEANT to state one is the site that does not call
    /// this.
    pub fn bare(kind: EntityKind, type_name: Option<String>, name: Option<String>) -> Self {
        Self {
            kind,
            type_name,
            name,
            depth: None,
            reliability: None,
            durability: None,
            history: None,
            buffer: None,
            publish_rate: None,
            drain_rate: None,
            arrival_rate: None,
            source_topic: None,
            contract_refusal: None,
            observation_refusal: None,
            // phase-457 W3 -- "nobody observed this". Only the probe road sets
            // it, and only for a subscription.
            in_place_capable: None,
            // Issue 1648 -- same rule, same producer.
            observed_buffered_row: None,
            cardinality: None,
            companion_overhead: None,
            probe: None,
            timing: TimingQos::default(),
            call_timeout_us: nros_sizing_descriptor::Fact::Absent,
        }
    }

    /// Parse the declaration spelling:
    /// `<kind>[:<type>[:<name>]][@<attr>=<value>...]`.
    ///
    /// `sub:nav_msgs/msg/Odometry:/localization/kinematic_state@depth=10`,
    /// `timer`, `publisher:autoware_vehicle_msgs/msg/GearCommand`.
    ///
    /// A `*N` suffix on the kind repeats it: `timer*3`. A repeat count is the
    /// one concession to brevity, and it is on the KIND rather than a separate
    /// argument so a row can never lose its multiplier in transit.
    ///
    /// # Why attributes are NAMED and split off FIRST
    ///
    /// The positional part is parsed `splitn(3, ':')`, so the NAME takes the
    /// rest of the spec and a fourth positional field would be ambiguous
    /// against a topic containing a colon. `@depth=10` is therefore a named
    /// attribute, which also leaves room for `@reliability=`, `@history=` and
    /// `@durability=` without another grammar change.
    ///
    /// The `@` split runs BEFORE the `:` split, so an attribute attaches to the
    /// whole declaration rather than to whichever field happens to be last.
    /// That is safe because neither a ROS type name nor a ROS topic name may
    /// contain `@` (REP-144 allows alphanumerics, `_`, `/`, `~`, `{`, `}`), so
    /// the character cannot occur in the positional part.
    ///
    /// An UNKNOWN attribute is an error, never a skipped one, on this module's
    /// standing rule: a silently ignored declaration is one the author believes
    /// they made.
    pub fn parse(spec: &str) -> Result<Vec<Self>, String> {
        let spec = spec.trim();
        if spec.is_empty() {
            return Err("empty entity declaration".to_string());
        }
        let mut fields = spec.split('@');
        let positional = fields.next().unwrap_or("").trim();
        let mut depth: Option<u32> = None;
        for attr in fields {
            let attr = attr.trim();
            if attr.is_empty() {
                return Err(format!(
                    "entity declaration `{spec}`: an empty `@` attribute states nothing. \
                     Write `@depth=<N>` or drop the `@`."
                ));
            }
            let (key, value) = attr.split_once('=').ok_or_else(|| {
                format!(
                    "entity declaration `{spec}`: attribute `@{attr}` has no value. \
                     Attributes are `@<name>=<value>`, e.g. `@depth=10`."
                )
            })?;
            match key.trim() {
                "depth" => {
                    if depth.is_some() {
                        return Err(format!(
                            "entity declaration `{spec}`: `@depth=` is stated twice. \
                             One entity has one depth."
                        ));
                    }
                    let n: u32 = value.trim().parse().map_err(|_| {
                        format!(
                            "entity declaration `{spec}`: `{}` is not a QoS depth. \
                             It is a positive whole number of samples, e.g. `@depth=10`.",
                            value.trim()
                        )
                    })?;
                    if n == 0 {
                        return Err(format!(
                            "entity declaration `{spec}`: a QoS depth of 0 states nothing -- \
                             KEEP_LAST(0) holds no sample. Omit `@depth=` to say \"not \
                             declared\", which is a different claim and the one that makes a \
                             size consumer REFUSE rather than guess."
                        ));
                    }
                    depth = Some(n);
                }
                other => {
                    return Err(format!(
                        "entity declaration `{spec}`: unknown attribute `@{other}=` -- \
                         expected one of: depth"
                    ));
                }
            }
        }

        let mut parts = positional.splitn(3, ':');
        let kind_field = parts.next().unwrap_or("");
        let type_name = parts.next().map(str::trim).filter(|s| !s.is_empty());
        let name = parts.next().map(str::trim).filter(|s| !s.is_empty());

        let (kind_str, repeat) = match kind_field.split_once('*') {
            Some((k, n)) => {
                let n: usize = n.trim().parse().map_err(|_| {
                    format!("entity declaration `{spec}`: `{n}` is not a repeat count")
                })?;
                if n == 0 {
                    return Err(format!(
                        "entity declaration `{spec}`: a repeat count of 0 states nothing. \
                         Omit the row, or declare the component `NONE`."
                    ));
                }
                (k, n)
            }
            None => (kind_field, 1),
        };
        let kind = EntityKind::parse(kind_str).map_err(|e| format!("in `{spec}`: {e}"))?;
        if depth.is_some() && !kind.carries_qos_depth() {
            return Err(format!(
                "entity declaration `{spec}`: a `{}` has no QoS, so `@depth=` says nothing \
                 about it. Drop the attribute.",
                kind.tag()
            ));
        }
        Ok((0..repeat)
            .map(|_| EntityDecl {
                // phase-454 W3 -- the other three policies stay `None` on this
                // road. The grammar models `@depth=` and nothing else, and the
                // contract is the surface that carries the rest (RFC-0100 D3);
                // inventing `@reliability=` here would add a second producer to
                // a grammar phase-454 W9 retires.
                depth,
                ..EntityDecl::bare(
                    kind,
                    type_name.map(str::to_string),
                    name.map(str::to_string),
                )
            })
            .collect())
    }
}

/// What one component said about its entities.
///
/// FOUR-valued for the reason [`rosidl_codegen::bounds::BoundState`] is
/// three-valued: "it creates none", "it did not say", and "this image does not
/// run it" license completely different actions, and collapsing them is exactly
/// the under-report this module exists to make impossible.
///
/// Issue 1402 added the fourth. `Absent` used to carry two meanings — nobody
/// declared this component, AND this image's launch tree does not instantiate
/// it — and [`EntityInventory::derive`] refuses on `Absent`, so a component the
/// image never runs voided the sizing for every component it does. Measured on
/// `examples/workspaces/cpp`: 4 of 6 components scored `Absent` purely because
/// `[image.threadx]` names no `launch` and falls back to `system.launch.xml`,
/// whose tree holds two of the six. The other four are registered, compile in,
/// and are started by nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declaration {
    /// `ENTITIES <spec>...` -- the component named what it creates.
    Stated(Vec<EntityDecl>),
    /// `ENTITIES NONE` -- the component asserts it creates nothing.
    None,
    /// The register call carried no `ENTITIES` at all.
    Absent,
    /// Registered in this image, and absent from the LAUNCH TREE the model
    /// describes -- so nothing starts it and it creates no entities at runtime.
    ///
    /// Only [`EntityInventory::merged_per_kind_max`] produces this, and it runs
    /// ONLY when a model with wiring exists (`cmd::entity_inventory` calls it
    /// under `if let Some(model_inv)`). An image with no launch file reaches no
    /// model, never reaches the merge, and keeps `Absent` — so the refusal
    /// still fires there, which is the case that makes this safe.
    ///
    /// THE ASSUMPTION, stated because it is what this variant rests on: a
    /// component absent from the model of an image that HAS a model is not
    /// started. Searched for a manual start path in `nros-node` and the C++
    /// component header and found none; the refusal text's own wording is "the
    /// launch file that runs it". If such a path exists, this variant would let
    /// a running component's entities go uncounted, which is why every one of
    /// these is NAMED in the derivation's status line rather than passed over.
    NotLaunched,
}

impl Declaration {
    pub fn tag(&self) -> &'static str {
        match self {
            Declaration::Stated(_) => "stated",
            Declaration::None => "none",
            Declaration::Absent => "absent",
            Declaration::NotLaunched => "not-launched",
        }
    }

    /// The entities the component's CODE creates: [`Self::entities`] without
    /// the rows the runtime created for its own use
    /// ([`ProbeFacts::runtime_created`]: each node's `/rosout` writer, the
    /// parameter and lifecycle services, `/clock`).
    ///
    /// GitHub #7032 -- a runtime row is what the PROBE's build created, and the
    /// probe is one host build per workspace on its own features, so it says
    /// nothing about which runtime interfaces an IMAGE builds. The image's own
    /// features say that, through [`InfraServices`] (the descriptor's
    /// `infra_families`), which sizes every runtime family already. Counting
    /// the probe's rows as well sized a `node_interfaces = "none"` image for a
    /// `/rosout` writer it does not build, and every other image for its
    /// runtime endpoints twice.
    pub fn code_entities(&self) -> impl Iterator<Item = &EntityDecl> {
        self.entities()
            .iter()
            .filter(|e| !e.probe.is_some_and(|p| p.runtime_created))
    }

    /// The declared entities; empty for both `None` and `Absent`. Callers must
    /// distinguish those two through [`Declaration::tag`], never through the
    /// length of this slice.
    pub fn entities(&self) -> &[EntityDecl] {
        match self {
            Declaration::Stated(v) => v,
            Declaration::None | Declaration::Absent | Declaration::NotLaunched => &[],
        }
    }
}

/// One component's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentEntities {
    /// ament package the component lives in. A row only the model states
    /// (no registered component behind it) carries the node FQN here instead,
    /// because the model names nodes, not packages.
    pub pkg: String,
    /// On a registration-side row, the `NAME` the register call gave it -- the
    /// launch `exec`. Once composed with a model, a launched component's row is
    /// keyed by the launch NODE name, with the executable in `class` when the
    /// two differ (GitHub #7629, #7699).
    pub component: String,
    /// The qualified C++ class, so a refusal names something a user can grep.
    pub class: String,
    pub declaration: Declaration,
}

/// Every component in ONE image, with what each declared.
///
/// The unit is the IMAGE, not the package: `MAX_CBS` sizes one executor and an
/// image has one. That is the same reason `nros_derive_message_bound_knobs`
/// composes over the whole linked closure rather than per package.
/// How a registered component pairs with a contract row.
enum LaunchPairing<'a> {
    /// The row name to look up.
    Name(&'a str),
    /// GitHub #7629 -- every launch node that runs it, when more than one.
    /// Each is an INSTANCE of the one executable, so the component's
    /// declaration describes every one of them and each node's own contract
    /// row describes that node: it pairs with all of them, one row per node.
    Each(Vec<&'a str>),
}

/// One launch node as a contract row sees it: the row's name (the node name)
/// and the `(package, executable)` the launch tree runs it from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NodeLaunch {
    node: String,
    // GitHub #7699 -- the node's FQN, which `entity_inventory.json` states
    // beside the row so a consumer never re-derives it.
    fqn: String,
    pkg: Option<String>,
    exec: String,
}

impl NodeLaunch {
    /// Every node the model's launch tree starts from a known executable.
    /// GitHub #7699 -- ONE spelling for every road that builds rows from a
    /// model: the contract road and the probe road (an image with no
    /// contract) both state `launch` beside a launched row.
    fn of_model(model: &ros_launch_manifest_model::SystemModel) -> Vec<Self> {
        model
            .structure
            .nodes
            .iter()
            .filter_map(|(fqn, n)| {
                Some(Self {
                    node: fqn.rsplit('/').next().unwrap_or(fqn).to_string(),
                    fqn: fqn.clone(),
                    pkg: n.pkg.clone(),
                    exec: n.exec.clone()?,
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntityInventory {
    /// Where this inventory came from, for the provenance line. Usually the
    /// `nros-metadata.json` path.
    pub source: String,
    components: Vec<ComponentEntities>,
    /// Issue 2871 -- the image STATES that its program creates nothing
    /// (`runs_nano_ros = false` on an owned entry, whose census is then empty
    /// by statement), so no components is the answer and every count derives
    /// as zero demand instead of refusing as "nothing registered".
    stated_empty: bool,
    /// Issue 1270 -- the runtime's own service families, when the bringup
    /// declares them. Default (none) for an inventory built from
    /// `nros-metadata.json` alone, which carries no bringup features.
    infra: InfraServices,
    /// phase-446 W4 -- the contract's `params:`, read from the SystemModel.
    /// Independent of `components`: an image whose entity count refuses can
    /// still have its parameter store sized, and the reverse.
    params: ParamDeclarations,
    /// Issue 1198 -- how many SCHEDULING SCHED TASKS the bringup authors
    /// (`execution.tasks`), which is a different declaration from the entity
    /// one and the only artifact that says anything about scheduling contexts.
    /// Zero for an inventory built from a probe, which sees no model.
    ///
    /// See [`DerivedEntityKnobs::max_sc`] for what it is a term in and why the
    /// node count is the other term.
    sched_tasks: usize,
    /// phase-496 W1 -- the contract-monitor row counts,
    /// `(monitor_rows(model).len(), age_rows(model).len())`: the SAME two
    /// functions the entry emitters bake the tables from, so the executor is
    /// sized for exactly the table it will be handed. `None` for an inventory
    /// that saw no model (a probe): no model means no count, never zero, and
    /// the crate default then stands.
    monitor_rows: Option<(usize, usize)>,
    // Issue 3025.
    /// How many nodes of each package the launch tree starts,
    /// keyed by package. A component class's instance store is per PACKAGE on
    /// both roads that keep one (`nros::node!`'s `ComponentSlotStorage`,
    /// `RCLC_C_COMPONENT`'s table), so this is the count each must hold. `None`
    /// for an inventory that saw no model: no count, and the builtin stands.
    class_instances: Option<std::collections::BTreeMap<String, usize>>,
    /// phase-462 W6b -- the zenoh read-task budget the contract's declared
    /// subscriber ARRIVAL CURVE implies ([`RxTaskBudget::from_model`]). `None` when
    /// no subscriber declares one, or for an inventory that saw no model: no
    /// declaration means no budget, never a guessed one, and the read task
    /// stays unbounded.
    rx_task_budget: Option<RxTaskBudget>,
    /// phase-462 W6c -- every subscriber's declared arrival curve, in contract key
    /// order: what [`Self::rx_task_budget()`] was derived from, kept so a road
    /// that knows the BOARD can re-derive it with the board's per-frame cost
    /// and check the declaration against it ([`Self::check_rx_arrival`]).
    rx_arrival: Vec<DeclaredArrivalCurve>,
    /// phase-462 W6c -- the tightest authored sched task's slack, the second
    /// RFC-0074 constraint's right-hand side. `None` when no sched task states a
    /// deadline or a period.
    tightest_sched_task: Option<SchedTaskSlack>,
    /// phase-462 W6c -- the board's `[board.rx]` fact, set by the road that
    /// knows the board ([`Self::set_board_rx_cost`]). `None` keeps `c = 0`
    /// and the derivation byte-identical to W6b.
    rx_cost: Option<RxFrameCost>,
    /// Issue 1694 -- the components the model's LAUNCH TREE starts
    /// (`structure.nodes`, by node name and by `exec`), whether or not its
    /// contract describes them. `None` for an inventory that saw no model.
    ///
    /// [`Self::merged_per_kind_max`] reclassified a declaration-side row as
    /// [`Declaration::NotLaunched`] whenever the CONTRACT had no row for it,
    /// which is a different question from "does the launch tree start it": a
    /// contract that describes only the talker made a launched listener read
    /// as not launched, and its entities counted zero.
    launched: Option<std::collections::BTreeSet<String>>,
    /// Issue 1701 -- for the inventory of a SHARED runtime (a multi-entry
    /// configure, [`Self::shared_runtime_over`]), each image's OWN view:
    /// `(source, inventory)`. Empty for an inventory that describes one image.
    ///
    /// [`Self::derive`] reduces over these rather than deriving over the
    /// union: each process runs exactly one entry, so the runtime's need is the
    /// LARGEST single image, knob by knob ([`DerivedEntityKnobs::max_over`]).
    /// Everything that is not a count -- the type lists, the declared-QoS
    /// tables, the parameter declarations -- is still read off the union rows.
    image_views: Vec<(String, EntityInventory)>,
    /// phase-517 W5 (RFC-0100 amendment of 2026-10-25) -- who STATED the rows:
    /// a contract, or only the probe sidecars of an image that has none.
    /// Carried to the descriptor's `[meta] basis`, so a consumer that wants
    /// contract-only facts can tell the two apart.
    stated_by: StatedBy,
    /// Issue 2076 -- the bringup's `[[bridge]]`s. Their entities are runtime-
    /// created, so they are not rows; [`Self::derive`] adds them as synthetic
    /// rows ([`Self::with_bridge_rows`]) for every road at once.
    bridges: Vec<nros_orchestration_ir::overlay::OverlayBridge>,
    /// Issue 2076 -- the backends this image's bridges bind, kept when the
    /// bridges are expanded into rows: the image LINKS each of them, which is
    /// what its descriptor's `backend_count` must say.
    bridge_backends: std::collections::BTreeSet<String>,
    /// Issue 2076 -- bridges whose rows could not be expanded (they forward
    /// every declared topic and no runtime config was read). Refuses.
    unresolved_bridges: Vec<String>,
    /// For an inventory built from a model's contract: each launch node's row
    /// name (the node name) with the `(package, executable)` the launch tree
    /// runs it from. A registered component is named by its executable, and the
    /// launch file may give the node another name (`exec="foo_node"` running
    /// `Node("foo")`), so this is how [`Self::merged_per_kind_max`] pairs the
    /// two when the names differ.
    node_launch: Vec<NodeLaunch>,
    /// Issue 2650 -- what the probe saw of the code's parameter descriptions.
    param_prose: ParamProse,
    /// Issue 2768 -- the parameters each launched node's code DECLARED while
    /// the probe watched, keyed by node FQN. `Some` only when every node the
    /// launch tree starts has exactly one fresh sidecar, so a count over it is
    /// a count over the whole image. See [`Self::recorded_params`].
    recorded_params: Option<RecordedParams>,
    /// Issue 2964 -- `true` only when every launched node's sidecar states
    /// that its parameters are the WHOLE declaration set
    /// (`parameter_declarations_watched: true`). Only then is an empty record
    /// a declaration of zero. See [`ParamDeclarations::from_model_observed`].
    recorded_params_whole: bool,
    /// The contract's per-node-instance endpoint INVENTORY, as the sizing
    /// descriptor's `[[inventory]]` rows: what every registration of the image
    /// is held to. `Some` only for an inventory composed from a model whose
    /// contract declares endpoints ([`Self::from_model`]); `None` for a probe,
    /// for a model declaring none, and for a shared runtime's union (the table
    /// belongs to one image).
    declared_inventory: Option<Vec<nros_sizing_descriptor::InventoryEntry>>,
}

/// Issue 2768 -- per launched node FQN, the `(name, type)` of each parameter
/// its code declared, as the metadata probe recorded it.
pub type RecordedParams =
    std::collections::BTreeMap<String, Vec<(String, ros_launch_manifest_model::ParamType)>>;

/// Issue 2650 -- what an inventory knows about the parameter descriptions its
/// code sets, the one input `NROS_PARAMS_MAX_DESCRIPTION_BYTES` is derived from.
///
/// A contract's `params:` rows state a type and no prose, so only the metadata
/// probe can answer, and only when it watched EVERY launched node: a node the
/// watch missed may set the longest description, and sizing below it truncates
/// what `ros2 param describe` shows. So "watched and saw none" and "did not
/// watch" are different facts, and the derivation refuses on the second.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ParamProse {
    /// Nothing consulted the probe for this inventory (a contract-only
    /// inventory). The identity of [`Self::fold`].
    #[default]
    NotConsulted,
    /// The probe was consulted and could not answer for the whole image.
    Unknown(String),
    /// Every launched node's code ran under a probe that watched prose; this is
    /// the longest `description` it set, in bytes, before truncation (0 when
    /// none).
    Watched { description_max_len: usize },
}

impl ParamProse {
    /// Two inventories composed into one image: an unknown side makes the
    /// whole unknown, two watched sides take the longer, and a side that never
    /// consulted the probe adds nothing.
    pub fn fold(&self, other: &ParamProse) -> ParamProse {
        match (self, other) {
            (ParamProse::Unknown(r), _) | (_, ParamProse::Unknown(r)) => {
                ParamProse::Unknown(r.clone())
            }
            (
                ParamProse::Watched {
                    description_max_len: a,
                },
                ParamProse::Watched {
                    description_max_len: b,
                },
            ) => ParamProse::Watched {
                description_max_len: (*a).max(*b),
            },
            (ParamProse::NotConsulted, x) | (x, ParamProse::NotConsulted) => x.clone(),
        }
    }
}

/// Issue 2650 -- what a shared runtime knows about its images' parameter
/// descriptions: watched only when EVERY image's own inventory was watched,
/// then the longest over them; not consulted when none was; otherwise unknown,
/// naming the first image nothing watched.
fn shared_runtime_prose(
    images: &[(String, Option<EntityInventory>, ParamDeclarations)],
) -> ParamProse {
    // No image consulted the probe: the runtime was never asked either, and
    // stays ABSENT rather than refused (a refusal would land in every shared
    // runtime's descriptor that nobody probed).
    let consulted = images.iter().any(|(_, w, _)| {
        w.as_ref()
            .is_some_and(|i| !matches!(i.param_prose(), ParamProse::NotConsulted))
    });
    if !consulted {
        return ParamProse::NotConsulted;
    }
    let mut prose = ParamProse::Watched {
        description_max_len: 0,
    };
    for (src, wiring, _) in images {
        let seen = match wiring.as_ref().map(EntityInventory::param_prose) {
            Some(ParamProse::Watched {
                description_max_len,
            }) => ParamProse::Watched {
                description_max_len: *description_max_len,
            },
            Some(ParamProse::Unknown(r)) => ParamProse::Unknown(format!("image `{src}`: {r}")),
            Some(ParamProse::NotConsulted) => ParamProse::Unknown(format!(
                "image `{src}` was composed without its probe sidecars, so nothing watched its \
                 parameter descriptions"
            )),
            None => ParamProse::Unknown(format!(
                "image `{src}` describes no wiring, so nothing watched its parameter descriptions"
            )),
        };
        prose = prose.fold(&seen);
    }
    prose
}

/// phase-517 W5 -- who stated an inventory's rows (RFC-0100 amendment of
/// 2026-10-25). Ordered: a fold keeps the larger, so one contract anywhere in
/// the composition makes the whole of it a contract's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum StatedBy {
    /// Neither: a metadata or probe inventory before it was composed with a
    /// model, or one no model reached.
    #[default]
    Unstated,
    /// The image authored no contract, and every component its launch tree
    /// starts has a FRESH probe sidecar, so the rows are what the code was
    /// recorded to create ([`crate::orchestration::metadata_refresh::probe_inventory`]).
    Probe,
    /// A contract described the image's wiring ([`EntityInventory::from_model`]).
    Contract,
    /// The bringup's `[[component]] entities` declared the rows, and neither a
    /// contract nor a probe sidecar described the image (phase-550 W6d, the
    /// NuttX make road's fallback). Nothing checked them against the code.
    Declared,
}

/// Issue 2076 -- the bringup's generated `nros-bridge.toml`, reduced to what
/// the runtime creates: its `[[node]]` sessions and, per `[[bridge]]` row, the
/// node it subscribes on and the node it publishes on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BridgeRuntime {
    pub nodes: Vec<String>,
    pub links: Vec<BridgeLink>,
}

/// One `[[bridge]]` row of `nros-bridge.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeLink {
    pub from: String,
    pub topic: String,
    pub to: String,
    pub to_topic: String,
    /// The ROS type (`ros_type`, else read off the DDS-mangled `type`).
    pub ros_type: Option<String>,
}

impl BridgeRuntime {
    /// Parse the file `cmd::ws` writes (`bridge_gen::render_bridge_runtime_config`).
    pub fn parse(text: &str) -> Result<Self, String> {
        let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut rt = Self::default();
        for n in doc
            .get("node")
            .and_then(|n| n.as_array())
            .into_iter()
            .flatten()
        {
            let name = n
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or("a `[[node]]` without a `name`")?;
            rt.nodes.push(name.to_string());
        }
        for b in doc
            .get("bridge")
            .and_then(|n| n.as_array())
            .into_iter()
            .flatten()
        {
            let end = |k: &str| -> Result<(String, String), String> {
                let t = b.get(k).ok_or(format!("a `[[bridge]]` without `{k}`"))?;
                let node = t.get("node").and_then(|v| v.as_str());
                let topic = t.get("topic").and_then(|v| v.as_str());
                match (node, topic) {
                    (Some(n), Some(tp)) => Ok((n.to_string(), tp.to_string())),
                    _ => Err(format!("a `[[bridge]] {k}` without `node` and `topic`")),
                }
            };
            let (from, topic) = end("from")?;
            let (to, to_topic) = end("to")?;
            let ros_type = b
                .get("ros_type")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| {
                    // `std_msgs::msg::dds_::Header_` -> `std_msgs/msg/Header`.
                    let t = b.get("type")?.as_str()?;
                    let mut parts: Vec<&str> = t.split("::").filter(|p| *p != "dds_").collect();
                    let last = parts.pop()?.trim_end_matches('_');
                    parts.push(last);
                    Some(parts.join("/"))
                });
            rt.links.push(BridgeLink {
                from,
                topic,
                to,
                to_topic,
                ros_type,
            });
        }
        Ok(rt)
    }
}

/// Issue 2076 -- the bridges of two compositions, once by name, in order.
fn union_bridges(
    a: &[nros_orchestration_ir::overlay::OverlayBridge],
    b: &[nros_orchestration_ir::overlay::OverlayBridge],
) -> Vec<nros_orchestration_ir::overlay::OverlayBridge> {
    let mut out = a.to_vec();
    for x in b {
        if !out.iter().any(|y| y.name == x.name) {
            out.push(x.clone());
        }
    }
    out
}

// Issue 3025.
/// Launch nodes per package, the instance count each package's
/// component store must hold. Keyed by package because both per-class stores
/// are (`nros::node!` and `RCLC_C_COMPONENT` each key on the package name); a
/// package with several C++ classes over-counts, which is the safe direction,
/// and its C++ classes have per-node storage anyway. A node naming no package
/// is not a component instance.
pub(crate) fn class_instances_of(
    model: &nros_orchestration_ir::overlay::LoadedModel,
) -> std::collections::BTreeMap<String, usize> {
    let mut out = std::collections::BTreeMap::new();
    for n in model.structure.nodes.values() {
        if let Some(pkg) = n.pkg.as_deref() {
            *out.entry(pkg.to_string()).or_insert(0) += 1;
        }
    }
    out
}

/// Issue 1701 -- what an image's MODEL says about the image, apart from the
/// entity rows its contract describes: which components the launch tree
/// starts, the runtime's own service families, the authored sched task count and
/// the contract-monitor tables.
///
/// [`EntityInventory::from_model`] answers `None` for a model that describes no
/// wiring, which loses all of this with the rows. A shared runtime still needs
/// it for such an image -- `examples/workspaces/cpp`'s `linux_robot1`/`2` run
/// `multihost.launch.xml`, which has no contract -- because "which components
/// does this image start" is what bounds that image's own need.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageFrame {
    infra: InfraServices,
    sched_tasks: usize,
    monitor_rows: Option<(usize, usize)>,
    // Issue 3025.
    /// Launch nodes per package ([`class_instances_of`]).
    class_instances: std::collections::BTreeMap<String, usize>,
    rx_task_budget: Option<RxTaskBudget>,
    rx_arrival: Vec<DeclaredArrivalCurve>,
    tightest_sched_task: Option<SchedTaskSlack>,
    launched: std::collections::BTreeSet<String>,
    /// Issue 2076 -- the bringup's `[[bridge]]`s (overlay), whose nodes and
    /// endpoints the runtime creates and no component describes.
    bridges: Vec<nros_orchestration_ir::overlay::OverlayBridge>,
}

/// phase-462 W6b (RFC-0074) -- a frame budget on zenoh-pico's unicast read
/// task, DERIVED from a subscriber's declared arrival curve: at most `frames` frames
/// back to back, then a `rest_us` sleep. The two numbers the W6a knobs
/// `NROS_ZENOH_RX_TASK_BUDGET_FRAMES` / `_REST_US` carry.
///
/// RFC-0074's rule is `FRAMES = burst` and `REST = burst x (10^6/rate_hz -
/// c_us)`, where `c` is the per-frame processing cost on the board.
///
/// phase-462 W6c -- `c` is the board's `[board.rx] frame_cost_us`
/// ([`RxFrameCost`]), handed to the inventory by the road that knows the board
/// ([`EntityInventory::set_board_rx_cost`]). A board that states none, or a
/// road that holds no board, takes `c = 0`: `REST = burst x 10^6 / rate_hz`,
/// byte-identical to W6b. The admitted rate is
/// `frames x 10^6 / (rest + frames x c)`, so at `c = 0` the budget's nominal
/// rate (the declared one) is an UPPER bound of what a real board admits: each
/// burst also costs `frames x c`, the task under-admits by the per-frame cost,
/// and the excess waits in the socket (TCP backpressure), never dropped. With
/// the board's `c` stated, the admitted rate IS the declared one, and the two
/// RFC-0074 constraints are checked ([`check_rx_arrival`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RxTaskBudget {
    pub frames: usize,
    pub rest_us: usize,
}

impl RxTaskBudget {
    /// `CONFIG_NROS_ZENOH_RX_TASK_BUDGET_FRAMES`'s Kconfig ceiling.
    pub const FRAMES_MAX: usize = 65_535;
    /// `CONFIG_NROS_ZENOH_RX_TASK_BUDGET_REST_US`'s Kconfig range.
    pub const REST_US_MIN: usize = 1;
    pub const REST_US_MAX: usize = 1_000_000;

    /// The budget one declared `arrival_curve: { rate_hz, burst }` implies.
    ///
    /// `None` for an arrival curve no budget can express (a non-finite or
    /// non-positive rate, a zero burst -- the contract crate refuses both, so
    /// this is defence, not a second rule). Both numbers are CLAMPED into the
    /// knobs' Kconfig ranges rather than refused: a rest past 1 s
    /// (`burst x 10^6 / rate_hz > 10^6`, i.e. a rate below `burst` Hz) rests
    /// 1 s and admits MORE than declared, which a slow declared source cannot
    /// exploit; a rest below 1 us rests 1 us.
    pub fn from_arrival_curve(rate_hz: f64, burst: u32) -> Option<Self> {
        Self::from_arrival_curve_with_cost(rate_hz, burst, 0)
    }

    /// phase-462 W6c -- [`Self::from_arrival_curve`] on a board whose per-frame
    /// receive cost is `frame_cost_us`: `REST = burst x (10^6/rate_hz - c)`.
    ///
    /// `frame_cost_us = 0` is [`Self::from_arrival_curve`] exactly (the subtraction
    /// of `0.0` is exact). A rate the board cannot admit at all
    /// (`rate_hz > 10^6 / c`) has a negative rest and clamps to the 1 us floor
    /// here; [`check_rx_arrival`] is what REFUSES it, and every road that
    /// states a cost asks it first.
    pub fn from_arrival_curve_with_cost(
        rate_hz: f64,
        burst: u32,
        frame_cost_us: u32,
    ) -> Option<Self> {
        if !rate_hz.is_finite() || rate_hz <= 0.0 || burst == 0 {
            return None;
        }
        let rest = (f64::from(burst) * 1e6 / rate_hz - f64::from(burst) * f64::from(frame_cost_us))
            .round();
        let rest_us = if rest >= Self::REST_US_MAX as f64 {
            Self::REST_US_MAX
        } else {
            (rest as usize).max(Self::REST_US_MIN)
        };
        Some(Self {
            frames: (burst as usize).min(Self::FRAMES_MAX),
            rest_us,
        })
    }

    /// The budget a model's contract implies: from the subscriber whose
    /// declared `rate_hz x burst` is LARGEST (ties keep the first endpoint in
    /// key order). One read task drains every subscriber, so it is sized for
    /// the heaviest declared source. `None` when no subscriber declares
    /// arrival curve -- the image then states nothing and is byte-identical.
    pub fn from_model(model: &ros_launch_manifest_model::SystemModel) -> Option<Self> {
        DeclaredArrivalCurve::heaviest(&DeclaredArrivalCurve::from_model(model))
            .and_then(|i| Self::from_arrival_curve(i.rate_hz, i.burst))
    }

    /// The `rate x burst` this budget implies, with the admitted rate read
    /// back as `frames x 10^6 / rest_us` -- the merge key, since a merged
    /// budget no longer carries the declaration it came from.
    fn implied_load(&self) -> f64 {
        let frames = self.frames as f64;
        frames * frames * 1e6 / self.rest_us as f64
    }

    /// The larger of two budgets by [`Self::implied_load`]; either side's
    /// when only one states one. Keeps the PAIR whole: mixing one image's
    /// frames with another's rest would be a budget nobody declared.
    pub fn larger(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(x), Some(y)) => Some(if y.implied_load() > x.implied_load() {
                y
            } else {
                x
            }),
            (one, other) => one.or(other),
        }
    }
}

/// phase-462 W6c -- one subscriber's declared `arrival_curve: { rate_hz, burst }`,
/// kept beside the budget it implies: the budget is a pair of numbers, and a
/// road that later learns the board's per-frame cost needs the DECLARATION to
/// re-derive it and to check it ([`check_rx_arrival`]).
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredArrivalCurve {
    /// The contract's subscriber key, for refusals.
    pub endpoint: String,
    /// Sustained messages per second. Finite and > 0 (filtered on entry).
    pub rate_hz: f64,
    /// Messages that may arrive back to back. >= 1 (filtered on entry).
    pub burst: u32,
}

// `rate_hz` is finite on every value this module builds (NaN never enters), so
// equality is total and the inventory can stay `Eq`.
impl Eq for DeclaredArrivalCurve {}

impl DeclaredArrivalCurve {
    /// Every subscriber's declared arrival curve, in contract key order. An arrival curve
    /// no budget can express (non-finite or non-positive rate, zero burst) is
    /// skipped -- the contract crate refuses both, so this is defence.
    pub fn from_model(model: &ros_launch_manifest_model::SystemModel) -> Vec<Self> {
        model
            .contracts
            .sub_endpoints
            .iter()
            .filter_map(|(k, c)| c.arrival_curve.map(|i| (k, i)))
            .filter(|(_, i)| i.rate_hz.is_finite() && i.rate_hz > 0.0 && i.burst > 0)
            .map(|(k, i)| Self {
                endpoint: k.clone(),
                rate_hz: i.rate_hz,
                burst: i.burst,
            })
            .collect()
    }

    /// The subscriber whose `rate_hz x burst` is LARGEST (ties keep the first
    /// in key order) -- the ONE rule both [`RxTaskBudget::from_model`] and the
    /// cost-aware [`EntityInventory::rx_task_budget()`] pick by.
    pub fn heaviest(all: &[Self]) -> Option<&Self> {
        all.iter().fold(None::<&Self>, |best, i| match best {
            Some(b) if b.rate_hz * f64::from(b.burst) >= i.rate_hz * f64::from(i.burst) => Some(b),
            _ => Some(i),
        })
    }

    /// The union of two sides' declarations, by endpoint key (the first side
    /// wins a key both state), in key order.
    fn union(a: &[Self], b: &[Self]) -> Vec<Self> {
        let mut out: Vec<Self> = a.to_vec();
        for i in b {
            if !out.iter().any(|o| o.endpoint == i.endpoint) {
                out.push(i.clone());
            }
        }
        out.sort_by(|x, y| x.endpoint.cmp(&y.endpoint));
        out
    }
}

/// phase-462 W6c (RFC-0074) -- a board's per-frame RECEIVE cost, the board
/// fact `[board.rx]` in `nros-board.toml`:
///
/// ```toml
/// [board.rx]
/// frame_cost_us = 940   # c: what one received frame costs the read task
/// floor_us = 11000      # optional: the worst sched task gap at zero frames
/// ```
///
/// A MEASURED fact, never a knob: no compiler sees it. It enters the budget
/// derivation (`REST = burst x (10^6/rate_hz - c)`) and the two resolve-time
/// checks ([`check_rx_arrival`]). RFC-0074 measured worst_gap = 0.940 ms x
/// FRAMES + 11.0 ms on the FreeRTOS mps2-an385 QEMU lane, at ONE payload
/// size; a larger payload almost certainly costs more, so one `c` per board is
/// an approximation the RFC states and this fact inherits.
///
/// Absent: `c = 0`, nothing checked, the image byte-identical to W6b.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RxFrameCost {
    /// `c`, in microseconds. A stated 0 is refused by [`check_rx_arrival`]:
    /// it is the unstated value, written as if it were a measurement.
    pub frame_cost_us: u32,
    /// The empirical floor of the worst sched task gap (RFC-0074's ~11 ms: the
    /// sched task's own work plus scheduler latency, unexplained). Absent is 0,
    /// which makes the slack check WEAKER (it can only under-state the
    /// occupancy) and is said so in the check's statement.
    #[serde(default)]
    pub floor_us: Option<u32>,
}

/// phase-462 W6c -- the tightest authored sched task's slack: the most a burst of
/// the read task may preempt that sched task without making it miss by itself.
///
/// `slack = D - B`, where `D` is the sched task's relative `deadline`, else its
/// `period` (an implicit deadline), and `B` its execution `budget`. A sched task
/// with neither `deadline` nor `period` has no slack to compute and is
/// skipped. A sched task that states no `budget` contributes `D` -- an UPPER bound
/// of its slack -- so a refusal against it is sound (the burst exceeds the
/// sched task's whole deadline) while a pass is only "within the deadline", and the
/// check says which ([`Self::budget_stated`]).
///
/// Only the portable head is read: a platform sub-table may tighten the
/// deadline, and the slack is then over-stated the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedTaskSlack {
    pub sched_task: String,
    /// `D`, in microseconds.
    pub deadline_us: u64,
    /// `B`, in microseconds; `None` when the sched task states no budget.
    pub budget_us: Option<u64>,
    /// `D - B` (saturating), or `D` when no budget is stated.
    pub slack_us: u64,
}

impl SchedTaskSlack {
    /// The tightest authored sched task of a model, `None` when no sched task states a
    /// deadline or a period. Every sched task counts as sharing the read task's
    /// core: the model places no sched task on a core, so this is the stricter
    /// reading.
    pub fn tightest(model: &ros_launch_manifest_model::SystemModel) -> Option<Self> {
        model
            .execution
            .tasks
            .iter()
            .filter_map(|(name, t)| {
                let deadline_us = t.deadline.or(t.period)?.as_micros();
                let budget_us = t.budget.map(|b| b.as_micros());
                Some(Self {
                    sched_task: name.clone(),
                    deadline_us,
                    budget_us,
                    slack_us: deadline_us.saturating_sub(budget_us.unwrap_or(0)),
                })
            })
            .fold(None, |best, t| Self::tighter(best, Some(t)))
    }

    /// The smaller slack of two (the first on a tie).
    fn tighter(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(x), Some(y)) => Some(if y.slack_us < x.slack_us { y } else { x }),
            (one, other) => one.or(other),
        }
    }

    /// Whether [`Self::slack_us`] subtracted a stated budget (exact) or is the
    /// whole deadline (an upper bound).
    pub fn budget_stated(&self) -> bool {
        self.budget_us.is_some()
    }
}

/// phase-462 W6c -- what [`check_rx_arrival`] checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RxArrivalCheck {
    /// The board states no `[board.rx]`: `c = 0`, nothing to check.
    NoBoardCost,
    /// The board states a cost and no subscriber declares an arrival curve: no
    /// budget, nothing to check.
    NoArrivalCurve,
    /// Both constraints were evaluated; the rate check held for every
    /// declared subscriber.
    Checked {
        /// The budget derived with the board's `c`.
        budget: RxTaskBudget,
        /// `FRAMES x c + floor`, in microseconds.
        occupancy_us: u64,
        /// The second constraint's verdict.
        slack: SlackVerdict,
    },
}

/// phase-462 W6c -- the `c x burst + floor <= sched_task slack` verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackVerdict {
    /// The occupancy fits the tightest tier's slack.
    Within(SchedTaskSlack),
    /// The slack is not computable for this image -- STATED, never silent.
    NotChecked(String),
}

impl RxArrivalCheck {
    /// One line a road prints, `None` when there is nothing to say (no board
    /// cost, or no arrival curve). A [`SlackVerdict::NotChecked`] is always said.
    pub fn statement(&self) -> Option<String> {
        let Self::Checked {
            budget,
            occupancy_us,
            slack,
        } = self
        else {
            return None;
        };
        let head = format!(
            "read-task budget FRAMES={} REST_US={} with the board's per-frame cost; a full \
             burst occupies {occupancy_us} us",
            budget.frames, budget.rest_us
        );
        Some(match slack {
            SlackVerdict::Within(t) if t.budget_stated() => format!(
                "{head}, within sched task `{}`'s slack of {} us (deadline {} - budget {})",
                t.sched_task,
                t.slack_us,
                t.deadline_us,
                t.budget_us.unwrap_or(0)
            ),
            SlackVerdict::Within(t) => format!(
                "{head}, within sched task `{}`'s deadline of {} us -- the sched task states no `budget`, \
                 so this is checked against an UPPER bound of its slack",
                t.sched_task, t.deadline_us
            ),
            SlackVerdict::NotChecked(why) => {
                format!("{head}; `c x burst + floor <= sched_task slack` NOT CHECKED: {why}")
            }
        })
    }
}

/// A topic's publish rate as `model` states it: the contract's
/// `topics.<t>.rate`, or else the highest `min_rate` among the endpoints
/// that publish it. `None` when neither is stated.
pub fn topic_publish_rate(
    model: &ros_launch_manifest_model::SystemModel,
    topic: &str,
    wiring: &ros_launch_manifest_model::TopicWiring,
) -> Option<RateMilliHz> {
    if let Some(r) = model
        .contracts
        .topics
        .get(topic)
        .and_then(|t| t.rate_hz)
        .and_then(RateMilliHz::from_hz)
    {
        return Some(r);
    }
    wiring
        .publishers
        .iter()
        .filter_map(|ep| {
            model
                .contracts
                .pub_endpoints
                .get(ep)
                .and_then(|c| c.min_rate_hz)
        })
        .filter_map(RateMilliHz::from_hz)
        .max()
}
/// phase-462 W6c (RFC-0074 "What validates a declaration") -- the two
/// resolve-time constraints, as arithmetic on the declared arrival curve, the
/// board's per-frame cost and the tightest tier's slack.
///
/// 1. **Feasible at all**: `rate_hz <= 10^6 / c` for every declared
///    subscriber. Above it `REST` is negative -- not a policy the board
///    declines, arithmetic it cannot satisfy.
/// 2. **Does not itself miss a deadline**: `FRAMES x c + floor <= slack` of
///    the tightest tier. `FRAMES` is the derived budget's (the heaviest
///    subscriber's burst), because that is the run the read task actually
///    takes back to back.
///
/// `Err` names the inputs and the remedy (RFC-0065 D2). No board cost:
/// [`RxArrivalCheck::NoBoardCost`], and nothing is refused -- the W6b image.
/// No computable slack: constraint 2 is [`SlackVerdict::NotChecked`] with the
/// reason, never a guessed slack.
pub fn check_rx_arrival(
    arrival: &[DeclaredArrivalCurve],
    cost: Option<RxFrameCost>,
    tightest: Option<&SchedTaskSlack>,
) -> Result<RxArrivalCheck, String> {
    let Some(cost) = cost else {
        return Ok(RxArrivalCheck::NoBoardCost);
    };
    let c = cost.frame_cost_us;
    if c == 0 {
        return Err(
            // History: RFC-0074.
            "the board states `[board.rx] frame_cost_us = 0`. Zero is what an UNSTATED cost \
             means, so writing it claims a measurement nobody made: state the board's measured \
             per-frame receive cost (it bounds the worst sched task gap, \
             `gap = c x FRAMES + floor`), or delete `[board.rx]`"
                .to_string(),
        );
    }
    let ceiling_hz = 1e6 / f64::from(c);
    if let Some(i) = arrival.iter().find(|i| i.rate_hz > ceiling_hz) {
        return Err(format!(
            // History: RFC-0074 enforcement point 1.
            "subscriber `{}` declares `arrival_curve: {{ rate_hz: {}, burst: {} }}`, above the \
             {ceiling_hz:.1} msg/s this board can receive at all (`[board.rx] frame_cost_us = \
             {c}`, so 10^6 / c): the read task's rest, REST = burst x (10^6/rate_hz - c), would \
             be negative. Lower the declared `rate_hz` to at most {ceiling_hz:.1}, pace the \
             topic at the router, or re-measure the board's \
             frame cost",
            i.endpoint, i.rate_hz, i.burst
        ));
    }
    let Some(heavy) = DeclaredArrivalCurve::heaviest(arrival) else {
        return Ok(RxArrivalCheck::NoArrivalCurve);
    };
    let budget = RxTaskBudget::from_arrival_curve_with_cost(heavy.rate_hz, heavy.burst, c)
        .expect("a filtered declaration always derives a budget");
    let floor = u64::from(cost.floor_us.unwrap_or(0));
    let occupancy_us = budget.frames as u64 * u64::from(c) + floor;
    let floor_note = if cost.floor_us.is_some() {
        format!("{floor} us floor")
    } else {
        "no floor (`[board.rx] floor_us` unstated, taken as 0)".to_string()
    };
    let slack = match tightest {
        None => SlackVerdict::NotChecked(
            "no sched task in this image's model states a `deadline` or a `period`, so no sched task slack \
             is computable; declare the sched tasks' timing in `[tasks.*]` to have it checked"
                .to_string(),
        ),
        Some(t) if occupancy_us > t.slack_us => {
            let slack_of = match t.budget_us {
                Some(b) => format!(
                    "slack of {} us (deadline {} - budget {b})",
                    t.slack_us, t.deadline_us
                ),
                None => format!(
                    "whole deadline of {} us (it states no `budget`, so even an idle sched task misses)",
                    t.deadline_us
                ),
            };
            let max_burst = t.slack_us.saturating_sub(floor) / u64::from(c);
            let lower = if max_burst >= 1 {
                format!(
                    "lower `burst` to at most {max_burst} on `{}`, ",
                    heavy.endpoint
                )
            } else {
                "no `burst` fits (the floor alone fills the slack), so ".to_string()
            };
            return Err(format!(
                // History: RFC-0074 constraint 2.
                "subscriber `{}` declares `arrival_curve: {{ rate_hz: {}, burst: {} }}`, so the read \
                 task takes {} frames back to back: {} x {c} us (`[board.rx] frame_cost_us`) + \
                 {floor_note} = {occupancy_us} us, above sched task `{}`'s {slack_of}. That burst \
                 misses the sched task's deadline by itself: {lower}pace the \
                 topic at the router, or give sched task `{}` more slack",
                heavy.endpoint,
                heavy.rate_hz,
                heavy.burst,
                budget.frames,
                budget.frames,
                t.sched_task,
                t.sched_task
            ));
        }
        Some(t) => SlackVerdict::Within(t.clone()),
    };
    Ok(RxArrivalCheck::Checked {
        budget,
        occupancy_us,
        slack,
    })
}

impl ImageFrame {
    /// The frame of a resolved model -- the same four facts
    /// [`EntityInventory::from_model`] attaches, by the same code.
    pub fn from_model(model: &nros_orchestration_ir::overlay::LoadedModel) -> Self {
        Self {
            // Issue 1270 -- the families the bringup declares ride along, so
            // the session pools count the servers the runtime creates for them.
            infra: InfraServices::from_model(model),
            // Issue 1198 -- the SCHEDULING declaration. Not an entity fact: the
            // service families are what the runtime creates FOR the image,
            // while this is what the integrator authored about how it runs
            // (RFC-0016 sched tasks, `[tasks.*]` in `system.toml`).
            sched_tasks: model.execution.tasks.len(),
            // phase-496 W1 -- the contract-monitor tables, counted by the
            // functions the entry emitters bake them with. An inconsistent
            // model is the emitters' refusal to make, loudly, at codegen; here
            // it only means "no count".
            monitor_rows: match (
                crate::orchestration::model_ingest::monitor_rows(model),
                crate::orchestration::model_ingest::age_rows(model),
            ) {
                (Ok(rows), Ok(ages)) => Some((rows.len(), ages.len())),
                _ => None,
            },
            // Issue 3025 -- how many launch nodes each package runs.
            class_instances: class_instances_of(model),
            // phase-462 W6b -- the read-task budget, from the subscribers'
            // declared arrival curve; `None` when none declares one.
            rx_task_budget: RxTaskBudget::from_model(model),
            // phase-462 W6c -- what that budget came from, and the slack the
            // second RFC-0074 constraint is checked against.
            rx_arrival: DeclaredArrivalCurve::from_model(model),
            tightest_sched_task: SchedTaskSlack::tightest(model),
            // Issue 1694 -- what the launch tree STARTS, described or not. Both
            // spellings of a node, because the two declaration-side producers
            // key differently: `from_model` and the probe road key by node
            // NAME, and `nano_ros_node_register(NAME ...)` by the launch `exec`
            // (RFC-0057).
            launched: model
                .structure
                .nodes
                .iter()
                .flat_map(|(fqn, n)| {
                    std::iter::once(fqn.rsplit('/').next().unwrap_or(fqn).to_string())
                        .chain(n.exec.clone())
                })
                .collect(),
            // Issue 2076 -- a bridge is a bringup fact (`system.toml`), carried
            // in the overlay beside the model.
            bridges: model.overlay.bridges.clone(),
        }
    }
}

/// Issue 1694 -- ONE kind of ONE component, from the contract's rows (`model`)
/// and the rows the code was recorded or declared to create (`declared`).
///
/// **A contract is a statement about the endpoints it names.** It refines
/// them -- its rows carry the resolved topic and the authored QoS, so they are
/// kept whole and win a tie -- and it never shrinks the count below what the
/// component creates. When the declaration has MORE rows of this kind, the
/// ones the contract does not account for are appended, so the count is
/// `max(contract, declared)` and every contract row survives.
///
/// "Accounts for" is the `(type, topic)` pair, the topic being the probe's
/// written name where it carries one (a probe row's `name` is its callback id).
/// Rows the contract names are passed over first; when that leaves too few --
/// a relative spelling, a remap -- the remainder is taken in declaration order,
/// because the count is the fact this function exists to keep and an
/// attribution is only a refinement.
///
/// This used to be "the LONGER list wins whole", which kept the count but
/// dropped every contract row (and its authored QoS) whenever the code created
/// one more endpoint of a kind than the contract described, and handed a TIE
/// to the declaration -- rows that carry no QoS at all.
/// GitHub #7437 -- a contract row says nothing about the code that created
/// the endpoint, so it carries no [`ProbeFacts`]; the probe row for the same
/// endpoint (same type, same name) does. Without them a service client cannot
/// say whether it was declared with a reply callback, and the async-client
/// count refuses even though the probe saw every client. Each contract row
/// with none takes the facts of the one probe row it matches. A row that
/// matches none (or several) keeps none, and the count refuses as before;
/// a runtime-created probe row is never adopted, since that flag drops a row
/// from the code's own entities.
fn adopt_probe_facts(rows: &mut [EntityDecl], declared: &[EntityDecl]) {
    for row in rows.iter_mut().filter(|r| r.probe.is_none()) {
        let Some(topic) = row.topic() else {
            continue;
        };
        let mut hits = declared.iter().filter(|d| {
            d.type_name == row.type_name
                && d.topic() == Some(topic)
                && d.probe.is_some_and(|p| !p.runtime_created)
        });
        if let (Some(d), None) = (hits.next(), hits.next()) {
            row.probe = d.probe;
        }
    }
}

fn floor_by_declaration(model: &[EntityDecl], declared: &[EntityDecl]) -> Vec<EntityDecl> {
    let mut out: Vec<EntityDecl> = model.to_vec();
    // GitHub #7030 -- the count is of ENDPOINTS, and a contract row stated
    // `count: N` is N of them, while a probe row is one creation. Comparing
    // row counts appended a probe row for an endpoint the counted contract
    // row already charges, so a subscription created twice was sized three
    // times.
    let have: usize = model.iter().map(EntityDecl::instances).sum();
    let want: usize = declared.iter().map(EntityDecl::instances).sum();
    if want <= have {
        return out;
    }
    let mut need = want - have;
    let named = |r: &EntityDecl| {
        let topic = r.source_topic.as_deref().or(r.name.as_deref());
        topic.is_some()
            && model
                .iter()
                .any(|c| c.type_name == r.type_name && c.name.as_deref() == topic)
    };
    let (unnamed, named_rows): (Vec<&EntityDecl>, Vec<&EntityDecl>) =
        declared.iter().partition(|r| !named(r));
    for r in unnamed.into_iter().chain(named_rows) {
        if need == 0 {
            break;
        }
        need = need.saturating_sub(r.instances());
        out.push(r.clone());
    }
    out
}

/// Each row as many times as it stands for endpoints
/// ([`EntityDecl::instances`]). GitHub #7030 -- a contract row stated
/// `count: N` is N endpoints, while a probe records one row per creation, so
/// a walk that TALLIES rows (a count, a per-endpoint table a consumer counts)
/// walks this, and the two roads sum the same. A walk that takes a maximum,
/// a flag or a diagnostic per endpoint walks the rows as they are.
pub fn each_instance<'a>(
    rows: impl IntoIterator<Item = &'a EntityDecl>,
) -> impl Iterator<Item = &'a EntityDecl> {
    rows.into_iter()
        .flat_map(|e| std::iter::repeat_n(e, e.instances()))
}

/// MIRRORS of the action multipliers in
/// `nros_node::executor::action`. The CLI cannot depend on `nros-node`, so
/// these are copies, and `check-infra-queryable-counts` holds each to the
/// creation calls that decide it. (~~`cmd::entity_facts`~~ held a second copy of
/// `ACTION_SERVER_QUERYABLES` until issue 1649 retired the carrier it fed.)
///
/// They exist because a declared action is ONE entity that costs SEVERAL
/// session slots. An author writing `ENTITIES action_server:...` declares one
/// thing; the backend opens three queryables and two publishers for it. A pool
/// sized from the raw per-kind count is short for every image with an action,
/// and short halts the board.
const ACTION_SERVER_QUERYABLES: usize = 3;
const ACTION_SERVER_PUBLISHERS: usize = 2;
const ACTION_CLIENT_SUBSCRIPTIONS: usize = 1;

/// MIRRORS of `nros_node::parameter_services::PARAM_SERVICE_QUERYABLES` and
/// `nros_node::lifecycle_services::LIFECYCLE_SERVICE_QUERYABLES`, held to the
/// creation calls by `check-infra-queryable-counts` exactly as the three above
/// are (issue 1270).
const PARAM_SERVICE_QUERYABLES: usize = 6;
const LIFECYCLE_SERVICE_QUERYABLES: usize = 5;

/// MIRROR of `nros_node::lifecycle_services::LIFECYCLE_SERVICE_PUBLISHERS`,
/// held the same way (issue 1587).
///
/// The REP-2002 family is five service servers AND one publisher,
/// `~/transition_event`. It is VOLATILE — MEASURED against a live humble
/// `lifecycle_talker`, see the constant's own doc — so it is a term in
/// [`DerivedEntityKnobs::max_publishers`] and in the liveliness pool that
/// counts publishers, and in NOTHING else. In particular it adds nothing to
/// `tl_publishers`, the queryable table or the retention pool, and
/// `a_lifecycle_image_pays_one_publisher_and_no_queryable` holds that.
const LIFECYCLE_SERVICE_PUBLISHERS: usize = 1;

/// MIRROR of `nros_node::parameter_services::PARAM_EVENT_PUBLISHERS`, held the
/// same way (issue 2023): the parameter family's `/parameter_events` writer,
/// once per parameter NODE since issue 2493 (as stock). VOLATILE, so — exactly as
/// [`LIFECYCLE_SERVICE_PUBLISHERS`] — a term in
/// [`DerivedEntityKnobs::max_publishers`] and the liveliness pool and nothing
/// else.
const PARAM_EVENT_PUBLISHERS: usize = 1;

/// MIRROR of `nros_node::rosout::ROSOUT_PUBLISHERS`, held the same way
/// (phase-556 W13): the `/rosout` writer the executor creates for EACH node.
/// VOLATILE (the user's ruling, a documented divergence from rclcpp's
/// TRANSIENT_LOCAL), so a term in [`DerivedEntityKnobs::max_publishers`] and
/// the liveliness pool and nothing else.
const ROSOUT_PUBLISHERS: usize = 1;

/// MIRROR of `nros_node::time_source::CLOCK_SUBSCRIPTIONS`, held the same
/// way (phase-556 W11): the `/clock` subscription the `use_sim_time`
/// reconciliation creates, once per EXECUTOR. RESERVED whenever the effective
/// features carry `sim_time`, because the parameter can be set true at any
/// time. Unlike every other runtime family it is an EXECUTOR subscription, so
/// it is a term in [`DerivedEntityKnobs::max_subscribers`], the liveliness
/// pool AND the callback-slot demand ([`DerivedEntityKnobs::max_cbs`]); the
/// arena half is `nros-node`'s build script's, from the descriptor's
/// `infra_families`.
const CLOCK_SUBSCRIPTIONS: usize = 1;

/// MIRROR of `nros_node::executor::action::ACTION_CLIENT_SERVICE_CLIENTS`,
/// held there by `check-infra-queryable-counts`: the three service clients an
/// action client opens, each of which declares a liveliness token.
const ACTION_CLIENT_SERVICE_CLIENTS: usize = 3;

/// phase-412 -- one node token for the session's CONFIGURED name.
///
/// Until phase-554 W3 the zenoh session declared it at open
/// (~~`node_liveliness`~~). RFC-0128 D8 dropped that: a node is announced with
/// its first entity (`ensure_node_liveliness`). The slot stays, because a
/// direct-API image (no declared node) announces its entities under that
/// configured name, and the per-node term below counts components, which such
/// an image may not have. For an image that declares its nodes this errs high
/// by one, which is the safe side.
const PRIMARY_NODE_LIVELINESS_TOKENS: usize = 1;

/// Issue 1270 -- the service servers the RUNTIME creates on an image's behalf.
///
/// No component declares them, and for a while that was read as "this
/// inventory cannot see them". It can: the BRINGUP says so. `[param_services]`
/// and `[lifecycle]` (or `features = [...]`) land in the model's
/// `execution.features` (the overlay since phase-486 W3), the same fact the
/// sizing descriptor states as `[image] infra_families`, and both read it
/// through [`InfraServices::from_model`] so the inventory and the descriptor
/// cannot disagree about whether a family is in the image.
///
/// Counted into the SESSION pool (`max_queryables`) and never into `MAX_CBS`:
/// both families live outside the executor arena (see the module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InfraServices {
    /// The bringup declares `param_services`: six servers on EVERY node
    /// (phase-426 W3), because `ros2 param` addresses nodes.
    pub param_services: bool,
    /// The bringup declares `lifecycle` (a feature switch, or the typed
    /// `[lifecycle]` block): the family is in the image.
    pub lifecycle: bool,
    /// Issue 2553 -- how many MANAGED nodes the model marks (`lifecycle: true`,
    /// from a launch `<lifecycle_node>` or a contract), counted by the same
    /// [`nros_orchestration_ir::overlay::LoadedModel::managed_nodes`] the
    /// generated entry registers its machines from. Each managed node is its
    /// own REP-2002 state machine (RFC-0128 D1): five servers and a
    /// `transition_event` publisher each. See [`Self::lifecycle_machines`].
    pub managed_nodes: usize,
    /// How many nodes the model resolves. [`Self::param_nodes`] takes the
    /// larger of this and the image's component count, floored at one -- the
    /// executor's own rule (`nodes.len().max(1)` sets).
    pub model_nodes: usize,
    /// Issue 1706 -- the launch tree seeds at least one node parameter (a
    /// `<param>` that is not a `qos_overrides.*` entry). Not a service family:
    /// it creates no server and so counts into no pool. It rides here because it
    /// is a fact about the BRINGUP that every road already carries along with
    /// the two families (`from_model`, the shared-runtime frames, `union`), and
    /// what it implies is the parameter STORE (`[params] store`), which the
    /// generated entry fills through the same declare path a `param_services`
    /// image uses (`shared/declare_calls.jinja`).
    pub launch_seeds_params: bool,
    /// phase-461 W6 -- the bringup declares the `params` axis: the parameter
    /// STORE without the six services. Like [`Self::launch_seeds_params`] it
    /// creates no server and counts into no pool; it implies the store
    /// (`[params] store = "params"`). An image declaring both `params` and
    /// `param_services` is a `param_services` image.
    pub param_store: bool,
    /// phase-556 W13 -- the bringup's effective features carry `rosout`: one
    /// `/rosout` publisher ([`ROSOUT_PUBLISHERS`]) per node. A stock node
    /// interface, so `node_interfaces = "stock"` turns it on with the
    /// parameter family.
    pub rosout: bool,
    /// phase-556 W11 -- the effective features carry `sim_time`: the
    /// `/clock` subscription ([`CLOCK_SUBSCRIPTIONS`]) is reserved once per
    /// executor. A stock node interface, like [`Self::rosout`].
    pub sim_time: bool,
}

/// Issue 2768 -- the store type a launch seed's baked text takes on the device
/// (`nros_params::launch_text_type`, the device's own reading), or `None` for a
/// text the device refuses whatever the capacity (an empty or mixed list, a
/// broken quote). Such a seed is not stored, so it takes no slot.
fn launch_seed_type(text: &str) -> Option<ros_launch_manifest_model::ParamType> {
    use nros_params::LaunchTextType as T;
    use ros_launch_manifest_model::ParamType as P;
    Some(match nros_params::launch_text_type(text).ok()? {
        T::Bool => P::Bool,
        T::Integer => P::Integer,
        T::Double => P::Double,
        T::String => P::String,
        T::BoolArray => P::BoolArray,
        T::IntegerArray => P::IntegerArray,
        T::DoubleArray => P::DoubleArray,
        T::StringArray => P::StringArray,
    })
}

/// Issue 1706 -- does any node of `model` have a launch-seeded parameter?
///
/// `qos_overrides.*` entries are excluded: they are lowered into the baked QoS
/// override table (`codegen::entry::qos_overrides_from_params`) and never reach
/// the parameter store, by the same predicate the entry emitter splits on.
pub fn model_seeds_params(model: &ros_launch_manifest_model::SystemModel) -> bool {
    model.structure.nodes.values().any(|n| {
        n.params
            .keys()
            .any(|name| !nros_orchestration_ir::qos_override::is_qos_override(name))
    })
}

/// Issue 1688 -- does any node of `model` carry the typed `[lifecycle]`
/// block's `lifecycle_autostart`? That field is what the entry REGISTERS from,
/// whatever its value: `none` still registers the five services and only skips
/// the boot transitions (`SystemToml::capability_enabled("lifecycle")` is
/// "the block is present", for the same reason).
pub fn model_declares_lifecycle_block(model: &nros_orchestration_ir::overlay::LoadedModel) -> bool {
    // A disagreement still means some node states one; the registration road
    // (`codegen::entry`, `nros::main!`) is where it is refused.
    model
        .lifecycle_autostart()
        .map(|a| a.is_some())
        .unwrap_or(true)
}

impl InfraServices {
    /// What a resolved model declares. An unrecognised feature is not one of
    /// these and is ignored, as the retired ~~`entity_facts`~~ did.
    ///
    /// Issue 1688 -- the lifecycle family has TWO spellings in a model, and
    /// this read one of them. `features = ["lifecycle"]` reaches
    /// `execution.features`; the typed `[lifecycle] autostart = …` block --
    /// the only spelling that can say WHICH boot transition, and the one
    /// `examples/workspaces/features` uses -- reaches every node as
    /// `structure.nodes.*.lifecycle_autostart` and never touches `features`.
    /// The REGISTRATION reads the second (`nros::main!`'s `lifecycle_code`,
    /// `codegen::entry`'s `Plan::lifecycle`), so an image whose bringup used
    /// the block registered five lifecycle servers and a `transition_event`
    /// publisher into pools derived without them: `linux_rust_remap` was
    /// sized `ZPICO_MAX_PUBLISHERS=1`, its own `/remapped_out` took the slot,
    /// and the entry died at boot with `Capability { name: "lifecycle",
    /// reason: "Transport::InvalidConfig" }` before it published once. Either
    /// spelling now turns the family on here, so the pool covers what the
    /// registration will create.
    ///
    /// phase-486 W3 -- the switches come from the nano-ros overlay beside the
    /// model, never from `execution.features`; for the image the model was
    /// loaded for, which adds its own (W2).
    // Issue 2700: the image is a fact of the load (`LoadedModel::image`), not
    // an argument here, so no producer can read the system list by passing
    // nothing.
    pub fn from_model(model: &nros_orchestration_ir::overlay::LoadedModel) -> Self {
        let mut infra = Self::from_features(&model.features(), model.structure.nodes.len());
        infra.lifecycle |= model_declares_lifecycle_block(model);
        // Issue 2553 -- one machine per managed node, from the registration's
        // own list; a marked node turns the family on whatever the switches say.
        infra.managed_nodes = model.managed_nodes().len();
        infra.lifecycle |= infra.managed_nodes > 0;
        infra.launch_seeds_params = model_seeds_params(model);
        infra
    }

    /// Issue 1142 -- the same two names, read from a feature LIST.
    ///
    /// A standalone leaf has no resolved model and states its features in the
    /// SAME key a bringup does (`[system] features`, reaching a model as
    /// `execution.features`). [`Self::from_model`] delegates here so the two
    /// roads cannot come to disagree about which spelling turns a family on.
    pub fn from_features<S: AsRef<str>>(features: &[S], nodes: usize) -> Self {
        let has = |name: &str| features.iter().any(|f| f.as_ref() == name);
        Self {
            param_services: has("param_services"),
            lifecycle: has("lifecycle"),
            // A feature list names no node, so it marks none managed.
            managed_nodes: 0,
            model_nodes: nodes,
            // A feature list has no launch tree to seed from.
            launch_seeds_params: false,
            param_store: has("params"),
            rosout: has("rosout"),
            sim_time: has("sim_time"),
        }
    }

    /// Issue 2904 -- the managed nodes a system DECLARES with
    /// `[lifecycle] managed_nodes`, for a program that makes them managed in
    /// its own code (an owned entry's `main`), which no model marks. Applied
    /// over whatever the model marked: the larger count wins, so a declaration
    /// can only add machines the inventory could not see, never hide one it
    /// did. Turns the lifecycle family on (the declaration requires it).
    #[must_use]
    pub fn with_declared_managed_nodes(mut self, declared: Option<usize>) -> Self {
        if let Some(n) = declared.filter(|&n| n > 0) {
            self.lifecycle = true;
            self.managed_nodes = self.managed_nodes.max(n);
        }
        self
    }

    /// The `[image] infra_families` statement of these four switches -- the
    /// spelling the descriptor carries and both zenoh and XRCE build scripts
    /// parse (it was the ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ carrier's until
    /// phase-486). One place spells the strings: the vocabulary.
    pub fn families(self) -> nros_sizing_descriptor::InfraFamilies {
        nros_sizing_descriptor::InfraFamilies::from_switches(
            self.param_services,
            self.lifecycle,
            self.rosout,
            self.sim_time,
        )
    }

    /// Nodes carrying the parameter family on an image of `components`
    /// components; zero when the family is not declared.
    pub fn param_nodes(self, components: usize) -> usize {
        if self.param_services {
            self.model_nodes.max(components).max(1)
        } else {
            0
        }
    }

    /// Nodes carrying a runtime `/rosout` writer on an image of `components`
    /// components; zero when the family is not declared. Counted as the
    /// parameter family's nodes are: the larger of the components and the
    /// model's nodes, floored at one.
    pub fn rosout_nodes(self, components: usize) -> usize {
        if self.rosout {
            self.model_nodes.max(components).max(1)
        } else {
            0
        }
    }

    /// Issue 2553 -- the REP-2002 state machines the image registers: one per
    /// managed node, and one when the family is on with no node marked (a
    /// feature switch, an owned entry: the pre-2553 price). Zero when off.
    /// The same rule as `nros_sizing_descriptor::infra::lifecycle_machines`,
    /// which the build scripts price the descriptor's facts with.
    pub fn lifecycle_machines(self) -> usize {
        if self.managed_nodes > 0 {
            self.managed_nodes
        } else {
            usize::from(self.lifecycle)
        }
    }

    /// SERVICE SERVERS the two families claim at boot: each has its own
    /// liveliness token, request header and ring.
    pub fn servers(self, components: usize) -> usize {
        // Issue 2553 -- five per state machine, not five per image.
        let lifecycle = LIFECYCLE_SERVICE_QUERYABLES * self.lifecycle_machines();
        PARAM_SERVICE_QUERYABLES * self.param_nodes(components) + lifecycle
    }

    /// Zenoh QUERYABLES the two families declare: one per parameter service,
    /// and ONE per lifecycle machine, shared by its five services
    /// (phase-554 W4, RFC-0128 D7 as amended). The same rule as
    /// `nros_sizing_descriptor::infra::infra_zenoh_queryables_with`.
    pub fn queryables(self, components: usize) -> usize {
        let lifecycle =
            nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES * self.lifecycle_machines();
        PARAM_SERVICE_QUERYABLES * self.param_nodes(components) + lifecycle
    }

    /// PUBLISHERS the two families claim at boot — issue 1587.
    ///
    /// One `~/transition_event` per lifecycle state machine
    /// ([`Self::lifecycle_machines`], issue 2553): each managed node registers
    /// its own machine (RFC-0128 D1), exactly as each claims its own
    /// [`LIFECYCLE_SERVICE_QUERYABLES`] in [`Self::queryables`].
    ///
    /// Counted here rather than conjured below the declaration. The bringup
    /// states the FEATURE, so this inventory can see it — the same argument
    /// issue 1270 makes for the five queryables, and the one `/rosout` met
    /// once it became a declared feature (phase-556 W13).
    ///
    /// Issue 2023 — plus [`PARAM_EVENT_PUBLISHERS`] per parameter node
    /// ([`Self::param_nodes`]) when the bringup declares `param_services`:
    /// every node served that way publishes `/parameter_events` through its
    /// own writer (issue 2493, as stock). Counted per node on every backend;
    /// the zenoh shim backs them with one zenoh publisher per session, so
    /// there the count over-provisions the publisher table, never under.
    ///
    /// phase-556 W13 -- plus [`ROSOUT_PUBLISHERS`] per node
    /// ([`Self::rosout_nodes`]) when the effective features carry `rosout`:
    /// the executor creates each node's `/rosout` writer.
    ///
    /// Issue 2956 -- every one of these is an ON-DEMAND writer: a ROS
    /// publisher in the graph (a liveliness token each, counted in the
    /// liveliness pool) that holds no zenoh publisher. So this count is
    /// TOKENS, and it is not part of `MAX_PUBLISHERS`.
    pub fn publishers(self, components: usize) -> usize {
        // Issue 2553 -- one `transition_event` per state machine.
        let lifecycle = LIFECYCLE_SERVICE_PUBLISHERS * self.lifecycle_machines();
        // Issue 2493 -- `/parameter_events`, once per parameter node.
        let params = PARAM_EVENT_PUBLISHERS * self.param_nodes(components);
        // phase-556 W13 -- `/rosout`, once per node.
        let rosout = ROSOUT_PUBLISHERS * self.rosout_nodes(components);
        lifecycle + params + rosout
    }

    /// SUBSCRIPTIONS the families claim -- phase-556 W11: the `/clock`
    /// subscription, [`CLOCK_SUBSCRIPTIONS`] once per executor, whenever
    /// `sim_time` is on. Reserved, not conditional on `use_sim_time` starting
    /// true: a `ros2 param set` creates it at runtime, and a pool without its
    /// slot refuses the switch.
    pub fn subscribers(self) -> usize {
        if self.sim_time {
            CLOCK_SUBSCRIPTIONS
        } else {
            0
        }
    }

    /// Either source declaring a family declares it: this is a fact about the
    /// bringup, not a count two sources could each get partly right.
    pub fn union(self, other: Self) -> Self {
        Self {
            param_services: self.param_services || other.param_services,
            lifecycle: self.lifecycle || other.lifecycle,
            managed_nodes: self.managed_nodes.max(other.managed_nodes),
            model_nodes: self.model_nodes.max(other.model_nodes),
            launch_seeds_params: self.launch_seeds_params || other.launch_seeds_params,
            param_store: self.param_store || other.param_store,
            rosout: self.rosout || other.rosout,
            sim_time: self.sim_time || other.sim_time,
        }
    }
}

/// Issue 1015 -- the smallest a pool that SIZES A FIXED C ARRAY may be.
///
/// Not a property of the derivation: the demand is whatever the image declares,
/// zero included. It is a property of the STORAGE the knob reaches, so it is
/// applied by the consumer that names the knob -- and only by the consumers
/// whose storage is a C array. `ZPICO_MAX_QUERYABLES` at 0 gave a board that
/// transmitted nothing for 15 s with no diagnostic; `XRCE_MAX_SUBSCRIBERS` at 0
/// is 33,296 bytes of heap an image gets back (issue 1033). The same derived
/// number feeds both, so the floor cannot live where the number is made.
pub const C_ARRAY_POOL_FLOOR: usize = 1;

/// Raise a derived demand to what a fixed C array can actually be sized to.
///
/// ONE spelling for the Rust lane, so a second consumer cannot round up by a
/// slightly different rule. The CMake lane's copy is
/// `_nros_c_array_pool_floor()` in `zephyr/cmake/nros_cargo_build.cmake`, and
/// `check-c-array-pool-floors` holds the two to the set of knobs whose arrays
/// carry the `#if ... < 1 / #error` guard.
pub fn c_array_pool_floor(demand: usize) -> usize {
    demand.max(C_ARRAY_POOL_FLOOR)
}

/// phase-478 D3 -- a derived pool knob's value WITH its arithmetic: the terms
/// the derivation added, each with its count, in the order it added them.
///
/// The island recorded its liveliness pool as a bare 25 that nobody could
/// check, while the formula it did write down was for an earlier image and
/// named a term the code does not have. The derivation always had the terms;
/// it printed them as prose and only the TOTAL as a number. One format, so the
/// fragment, `image-facts` and the configure STATUS line say the same thing,
/// and a test can hold [`Self::total`] equal to the knob it explains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composition {
    /// The `NROS_DERIVED_*` name without its prefix, e.g. `MAX_LIVELINESS`.
    pub knob: &'static str,
    /// `(what, count)`, zero terms included: a 0 is a statement too.
    pub terms: Vec<(&'static str, usize)>,
}

impl Composition {
    /// The sum of the terms -- by construction the knob's derived value.
    pub fn total(&self) -> usize {
        self.terms.iter().map(|(_, n)| n).sum()
    }

    /// `25 = 4 node tokens + 14 publishers + ...`.
    pub fn line(&self) -> String {
        let terms: Vec<String> = self.terms.iter().map(|(w, n)| format!("{n} {w}")).collect();
        format!("{} = {}", self.total(), terms.join(" + "))
    }
}

/// The knobs an entity inventory can answer, plus how it got there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedEntityKnobs {
    /// `NROS_EXECUTOR_MAX_CBS` -- the total callback-entry slot demand.
    pub max_cbs: usize,
    /// `NROS_EXECUTOR_ACTION_CLIENTS` (issue 0900) -- how many of those slots
    /// the arena must budget at the HEAVY entry size rather than the pub/sub
    /// one. At the defaults that is 18,048 bytes against 3,584, and the arena
    /// is inline on the TASK STACK, so budgeting every slot heavy is 74,240
    /// bytes where a talker needs 16,384.
    ///
    /// Counts action SERVERS as well as clients, though the knob is named for
    /// clients. The knob's real meaning is "slots budgeted at the worst case",
    /// and `build.rs` picked the action client as that worst case when nothing
    /// else was measured. It is not the worst case: the arena demonstrably
    /// stores `ActionServerArenaEntry`, so an action-server image occupies
    /// heavy slots too, and counting only clients would advise it into exactly
    /// the `BufferTooSmall` this derivation exists to avoid. Counting both is
    /// conservative in the safe direction.
    pub heavy_slots: usize,
    /// Every declared entity, slot-claiming or not. NOT the knob: kept because
    /// it is the number a human counts, and because the gap between the two is
    /// the finding.
    pub entity_total: usize,
    /// `NROS_ENTITY_MAX_SUBSCRIBERS` / `NROS_RMW_SUBSCRIBER_SLOTS` -- session
    /// subscriber slots. Declared subscriptions PLUS the feedback subscription
    /// each action client opens.
    ///
    /// Verified against the shim rather than assumed: `ZenohSubscriber::new`
    /// has exactly one caller (`create_subscription`), and the two things that
    /// looked like they might share the pool do not -- the graph cache lives in
    /// its own `graph_cache.sub` field and liveliness tokens in
    /// `liveliness[ZPICO_MAX_LIVELINESS]`. So there is no shim addend.
    pub max_subscribers: usize,
    /// `NROS_ENTITY_MAX_PUBLISHERS` -- declared publishers plus the feedback and
    /// status topics each action server publishes.
    ///
    /// INCLUDES the lifecycle family's `~/transition_event` when the bringup
    /// declares `lifecycle` ([`InfraServices::publishers`], issue 1587) --
    /// the same argument issue 1270 makes for the five queryables one field
    /// down: the bringup states the feature, so this is a fact the inventory
    /// can read rather than an entity the runtime conjures below the
    /// declaration. VOLATILE, so it is a term HERE and in
    /// [`Self::max_liveliness`] and in nothing else.
    pub max_publishers: usize,
    /// `NROS_ENTITY_MAX_QUERYABLES` -- a service server IS a queryable, and an action
    /// server is [`ACTION_SERVER_QUERYABLES`] of them.
    ///
    /// INCLUDES the runtime's parameter and lifecycle service families when
    /// the bringup declares them ([`InfraServices`], issue 1270):
    /// [`PARAM_SERVICE_QUERYABLES`] per node and
    /// [`LIFECYCLE_SERVICE_QUERYABLES`] per executor. Before that they were
    /// left out as "a feature this inventory cannot see", so every image
    /// declaring `param_services` derived a pool short by six per node, and a
    /// short queryable pool is a registration failure at boot. Still a
    /// DEFAULT rather than a ceiling: a stated knob wins.
    pub max_queryables: usize,
    /// Issue 1270 -- the part of [`Self::max_queryables`] that is the
    /// runtime's own servers rather than the application's. Provenance.
    pub infra_queryables: usize,
    /// Issue 1270 -- how many nodes carry the six parameter services; zero
    /// when the bringup does not declare `param_services`.
    pub param_service_nodes: usize,
    /// Issue 2780 -- the REP-2002 state machines the image registers
    /// ([`InfraServices::lifecycle_machines`]), each with five servers that own
    /// a buffer pair on the platform heap. Zero when lifecycle is off.
    pub lifecycle_machines: usize,
    /// `NROS_EXECUTOR_MAX_NODES` -- one node per declared component.
    ///
    /// A `ComponentNode` constructor is one `Node::create` is one node NAME,
    /// and the executor keys node slots by name ("a repeated name must reuse
    /// its record"), so two components sharing a name share a slot and this
    /// OVER-counts by one. Over-counting is the safe direction.
    ///
    /// UNDER-counting has exactly one source: `rclc_pubsub_bridge_create`
    /// creates TWO nodes whose names are RUNTIME strings, declared nowhere.
    /// That path now names this knob when the table is full rather than
    /// returning a bare error code, which is what makes deriving it safe -- the
    /// same argument that let `MAX_CBS` derive, where the shortfall surfaces as
    /// `ExecutorFull` naming the knob. An image that bridges states this knob.
    pub max_nodes: usize,
    /// `NROS_ENTITY_MAX_LIVELINESS` / `ZPICO_MAX_LIVELINESS` (phase-412 W2) -- every
    /// liveliness token THIS session declares. Not the peer graph: a remote
    /// node's token lives in the graph cache, and the cache's own liveliness
    /// SUBSCRIBER takes no slot in this array.
    ///
    /// Read off the zenoh shim (`shim/session.rs`), term by term:
    ///
    /// * [`PRIMARY_NODE_LIVELINESS_TOKENS`] -- the configured name's node
    ///   token, which a direct-API image's entities announce under.
    /// * one per node NAME (`ensure_node_liveliness`, deduplicated by name):
    ///   the larger of [`Self::max_nodes`] and the parameter-service node
    ///   count, plus one when the bringup declares `lifecycle`, whose five
    ///   servers register under the EXECUTOR's node name, which need not be a
    ///   component's.
    /// * one per publisher, subscriber, service server and service client --
    ///   `create_publisher` / `create_subscription` / `create_service` /
    ///   `create_client` each call `declare_entity_liveliness` once. That is
    ///   [`Self::max_publishers`] + [`Self::max_subscribers`] +
    ///   [`Self::max_queryables`] (so the action multipliers and the param /
    ///   lifecycle servers of issue 1270 are already in) + the service
    ///   clients, three of them per action client.
    ///
    /// LESS the transient-local cache queryables (issue 1713). A
    /// transient-local publisher declares its cache queryable inside
    /// `ZenohPublisher::new` and declares NO token for it; its one token is
    /// the publisher's own, already counted in [`Self::max_publishers`]. This
    /// term was in the sum until 1713, one over per latched publisher.
    ///
    /// Timers and guard conditions declare nothing. Every term errs HIGH where
    /// the shim is ambiguous (a component sharing the executor's name reuses
    /// one token; this counts two), and exhaustion is NAMED, not silent: the
    /// C arm printks the knob and the Rust arm logs it (phase-412, PR 749).
    /// Short is not a boot failure -- the entity works and is invisible to
    /// `ros2 node list` -- but it is exactly the silent graph outage issue
    /// 0283 exists to prevent, so the derivation does not gamble on it.
    ///
    /// UNDER-counts only for a bridge (two runtime-named nodes and their
    /// entities, declared nowhere) -- the `max_nodes` exception, one pool over.
    pub max_liveliness: usize,
    /// Issue 1713 -- the part of [`Self::max_liveliness`] that is the
    /// APPLICATION's ENTITIES: its publishers (action expansion and contract
    /// reporter included, the lifecycle `~/transition_event` not), its
    /// subscribers, its service servers ([`Self::local_query_servers`]) and its
    /// service clients ([`Self::local_query_clients`]). No node token and no
    /// runtime server.
    ///
    /// The `[image] entity_liveliness_tokens` fact. It is the application half
    /// ONLY for the reason `[image] service_server_queryables` is: the consumer
    /// (`nros-zpico-build`) completes the pool from the `NROS_DECLARED_*` facts
    /// -- node count and parameter/lifecycle families -- which reach it on
    /// roads where no descriptor does, and adding them there means one place
    /// states what they cost. `max_liveliness` = this + the node tokens + the
    /// runtime's servers and publisher.
    pub entity_liveliness_tokens: usize,
    /// Issue 1549 -- the QUERIERS this image's one session opens for its
    /// application: declared service clients, plus
    /// [`ACTION_CLIENT_SERVICE_CLIENTS`] per action client. One side of
    /// [`Self::local_queryable`].
    pub local_query_clients: usize,
    /// Issue 1549 -- the application QUERYABLES a same-image querier could
    /// address: declared service servers, plus [`ACTION_SERVER_QUERYABLES`]
    /// per action server. The runtime's parameter and lifecycle servers are
    /// NOT here: nothing in an image calls its own parameter services, and
    /// counting them would turn the path on for every `param_services` image
    /// that merely has a client.
    pub local_query_servers: usize,
    /// `NROS_RMW_LOCAL_QUERYABLE` / `Z_FEATURE_LOCAL_QUERYABLE` (issue
    /// 1549): TRUE when both sides above are non-zero.
    ///
    /// Every node of an image shares ONE zenoh session, and neither
    /// zenoh-pico nor the router sends a query back to the session it came
    /// from, so a service client and server in the same image never meet
    /// unless zenoh-pico's same-session query path is compiled in. Measured on
    /// the Autoware Safety Island: its handler's `operate` request never
    /// reached its own operator, and the MRM was announced with no braking.
    ///
    /// A presence test, not a match on service names: the inventory counts
    /// entities and does not pair a client with the server it calls. That
    /// errs ON for an image whose client calls a remote server while an
    /// unrelated local server exists, which costs flash and no correctness:
    /// zenoh-pico's `_z_query` still sends the network query and delivers
    /// locally IN ADDITION (`net/primitives.c`). Erring OFF would be the silent
    /// failure this knob exists to remove.
    pub local_queryable: bool,
    /// `NROS_RUNTIME_MAX_CELL_ENTITIES` (issue 1130) -- the per-KIND capacity of
    /// a component cell's registries when its class states no `ENTITY_BOUNDS`.
    ///
    /// The max over components of the max over the five kinds a cell
    /// registers: publishers, service servers, service clients, action
    /// clients, action servers. Subscriptions and timers reach no cell
    /// registry. One number because the knob is one number: every
    /// knob-capped class gets the same capacity per kind, so it must hold the
    /// largest single kind of the largest component.
    ///
    /// ZERO IS LEGAL and is published unfloored: the registries are Rust
    /// arrays, `EntityBounds::exact(0, 1, 0, 0, 0)` is already the in-tree
    /// spelling for "none of this kind", and an image whose components declare
    /// none of the five simply carries empty registries. A short registry is a
    /// `NodeDeclError::CellRegistryFull` at registration, which names this
    /// knob. An explicit `ENTITY_BOUNDS` still wins: it is per CLASS, and the
    /// knob only sizes the classes that state nothing.
    pub max_cell_entities: usize,
    /// `NROS_EXECUTOR_MAX_SC` -- scheduling-context slots (issue 1198).
    ///
    /// NOT an entity count, and that is the finding rather than an obstacle:
    /// an SC is not created by any component, it is created by the image's
    /// SCHEDULE. Measured over the tree, there are exactly two producers, and
    /// they disagree about how many slots a sched task costs:
    ///
    /// * the RUST runtime creates **none**. `apply_sched_task_sched_policy` ends in
    ///   `set_default_sched_context`, which MUTATES slot 0 -- so a sched-task Rust
    ///   boot, which opens one executor per sched task, spends one reserved slot per
    ///   executor and no table entry at all.
    ///   Issue 2018: a level runner (every sched task runner since issue 2016) creates
    ///   **one per level** that declares a policy
    ///   (`set_level_sched_context`, on the core's one executor), on every
    ///   language, which the sched task term below covers.
    /// * the C / C++ entry pack creates **one per sched task**, through
    ///   `nros_cpp_create_sched_context_from_policy` into `__nros_sc_ids[N]`,
    ///   where `N` is the resolved sched task table's length (`LoweredSched::n`).
    ///
    /// So the demand is `1 + <SCs the schedule creates>`: the `1` is slot 0,
    /// which `create_sched_context` reserves for the default Fifo context and
    /// never hands out (it searches `1..MAX_SC`).
    ///
    /// The second term is bounded by `max(authored sched_tasks, nodes)`, not by the
    /// authored sched task count alone, because a bringup that authors NO sched tasks does
    /// not thereby have one: `derive_sched_tasks_from_contracts` synthesises a
    /// `derived-<node>` sched task per schedulable node, so a model with an empty
    /// `[tasks.*]` can still resolve to one sched task per node. Taking the larger
    /// of the two covers both shapes and over-counts for the Rust one, which
    /// is the safe direction.
    ///
    /// UNDER-counting has one source, and it is the same shape as
    /// [`Self::max_nodes`]'s bridge: application code calling
    /// `create_sched_context` (or `rclc_executor_create_sched_context`) by
    /// hand, which no artifact describes. Every such path NAMES this knob when
    /// the table is full -- `NodeError::NoSchedContextSlot` spells it, and the
    /// three FFI wrappers log it rather than returning a bare `RET_FULL` --
    /// which is what makes deriving it safe. An image that hand-creates
    /// scheduling contexts states this knob.
    pub max_sc: usize,
    /// `NROS_EXECUTOR_MAX_MONITORS` -- contract-monitor RATE/LATENCY rows
    /// (phase-496 W1, issue 1471): `monitor_rows(model).len()`, one row per
    /// contracted publisher with `min_rate_hz` plus latency-only rows from node
    /// paths. The WHOLE image's count, so an image whose sched tasks split the table
    /// over several executors over-counts each one, which is the safe
    /// direction.
    ///
    /// `None` when this inventory saw no model: the knob is then not derived
    /// and the crate default (8) stands. Under-counting has no source a
    /// derivation cannot see -- a table built by hand is refused at install,
    /// NAMING this knob (`MonitorTableFull`), and never truncated.
    pub max_monitors: Option<usize>,
    /// `NROS_EXECUTOR_MAX_AGE_MONITORS` -- contract-monitor AGE rows
    /// (`age_rows(model).len()`), on the same terms. A separate knob because
    /// it is a separate table: the Autoware Safety Island carries 14 rate rows
    /// and 0 age rows.
    pub max_age_monitors: Option<usize>,
    /// `NROS_ZENOH_RX_TASK_BUDGET_FRAMES` / `NROS_ZENOH_RX_TASK_BUDGET_REST_US`
    /// -- the zenoh read task's frame budget (phase-462 W6b, RFC-0074), from
    /// the subscriber with the largest declared `rate_hz x burst`. `None` when
    /// no subscriber declares an arrival curve: neither knob is derived and the task
    /// stays unbounded. A DEFAULT like every other derived value -- a stated
    /// knob wins. See [`RxTaskBudget`] for the `c = 0` caveat.
    pub rx_task_budget: Option<RxTaskBudget>,
    /// The TRANSIENT_LOCAL publishers this image declares -- the size of
    /// `nros-rmw-zenoh`'s retention pool (`MAX_TL_PUBLISHERS`), and the same
    /// count [`Self::max_queryables`] already adds one cache queryable per.
    ///
    /// The fact is `nros_sizing_descriptor::transient_local_publishers_over`'s
    /// answer, kept whole: a `Refused` keeps its prose, and the number both
    /// pools size from is [`Self::tl_slots`] (issue 1572). The table and the pool must size
    /// from one answer (issue 1025), and before this the Zephyr resolver road
    /// carried only the table's half: a west entry names no sizing descriptor
    /// to cargo, so the pool fell to its builtin of 2 while the table derived
    /// 5 -- measured on the Autoware Safety Island, whose third latched
    /// publisher then failed `create_publisher` at boot on QEMU and on Renode.
    pub tl_publishers: nros_sizing_descriptor::Fact<usize>,
    /// The transient-local publishers both pools SIZE for: the count when
    /// [`Self::tl_publishers`] states one, its worst case when it refuses
    /// (every publisher that states no durability counted as
    /// transient-local), and 0 when nothing is declared.
    ///
    /// Issue 1572. A refusal used to contribute ZERO cache queryables to
    /// [`Self::max_queryables`], which is the unsafe direction: the latched
    /// publisher the refusal was about then found the table full and failed
    /// `create_publisher` at boot (`Full`, code -3 on the C++ ABI). RFC-0100
    /// D6 is the rule this follows -- worst case when refused.
    pub tl_slots: usize,
    /// GitHub #7437 -- the service clients declared with a reply callback, each
    /// of which holds one receive buffer of request space in the executor
    /// arena. `Refused` when a service-client row cannot say whether it has
    /// one (no probe observed it): a consumer then counts every service client,
    /// the worst case (RFC-0100 D6), and an under-count is the arena-oracle
    /// class of failure (`BufferTooSmall` at registration).
    pub async_service_clients: nros_sizing_descriptor::Fact<usize>,
    /// Per-kind counts across the image, in [`ALL_ENTITY_KINDS`] order.
    pub per_kind: BTreeMap<&'static str, usize>,
    /// Per-component `(pkg, component, entities, slots)`, so the output records
    /// which declaration contributed what.
    pub per_component: Vec<(String, String, usize, usize)>,
    // Issue 3025.
    /// Launch nodes per package (`None` without a model): the
    /// instance count each package's component store must hold. Its max is
    /// [`Self::max_class_instances`].
    pub class_instances: Option<std::collections::BTreeMap<String, usize>>,
    /// phase-478 D3 -- how each summed pool knob was composed. One row per
    /// knob that is a SUM of declared counts; a knob that is one count, a
    /// max, or a flag has no composition to show.
    pub compositions: Vec<Composition>,
}

impl DerivedEntityKnobs {
    // Issue 3025.
    /// The most nodes any one package runs: what a per-class
    /// instance store must hold. `None` without a model (the builtin stands).
    /// An image whose launch tree starts no packaged node states 1 -- a store
    /// is never sized below one slot.
    pub fn max_class_instances(&self) -> Option<usize> {
        self.class_instances
            .as_ref()
            .map(|m| m.values().copied().max().unwrap_or(1).max(1))
    }

    /// The composition of `knob` (an `NROS_DERIVED_` name without the
    /// prefix), when it is one of the summed pools.
    pub fn composition(&self, knob: &str) -> Option<&Composition> {
        self.compositions.iter().find(|c| c.knob == knob)
    }

    /// Issue 1701 -- the knobs ONE runtime needs to serve every image in
    /// `per_image`, when each process runs exactly one of them: the
    /// field-by-field reduction for a shared runtime (RFC-0100 D12, as amended
    /// 2026-10-06).
    ///
    /// * every count is a CAPACITY, so the max over images (a pool sized for
    ///   the largest image holds every smaller one);
    /// * `local_queryable` is "some image has both a same-session client and a
    ///   server", so an OR -- never `max(clients) > 0 && max(servers) > 0`,
    ///   which is true of two images that each have only one of them;
    /// * the two monitor tables are `None` ("no model saw it, the crate default
    ///   stands") if ANY image's is, else the max;
    /// * the transient-local fact keeps the first refusal (RFC-0100 D6: a
    ///   refusal is the worst case, with the image's own reason), else the max
    ///   of what was stated;
    /// * `per_kind` is the max per kind and `per_component` the union of rows,
    ///   the larger kept per component.
    pub fn max_over(per_image: &[DerivedEntityKnobs]) -> DerivedEntityKnobs {
        use nros_sizing_descriptor::Fact;
        let m = |f: fn(&DerivedEntityKnobs) -> usize| per_image.iter().map(f).max().unwrap_or(0);
        let opt_max = |f: fn(&DerivedEntityKnobs) -> Option<usize>| {
            if per_image.is_empty() {
                return None;
            }
            per_image
                .iter()
                .map(f)
                .try_fold(0usize, |acc, v| v.map(|v| acc.max(v)))
        };
        let mut tl: Fact<usize> = Fact::Absent;
        for k in per_image {
            tl = match (tl, &k.tl_publishers) {
                (Fact::Refused(r), _) => Fact::Refused(r),
                (_, Fact::Refused(r)) => Fact::Refused(r.clone()),
                (Fact::Stated(a), Fact::Stated(b)) => Fact::Stated(a.max(*b)),
                (Fact::Absent, Fact::Stated(b)) => Fact::Stated(*b),
                (other, Fact::Absent) => other,
            };
        }
        // GitHub #7437 -- the same reduction as `tl` above.
        let mut async_clients: nros_sizing_descriptor::Fact<usize> =
            nros_sizing_descriptor::Fact::Absent;
        for k in per_image {
            async_clients = match (async_clients, &k.async_service_clients) {
                (Fact::Refused(r), _) => Fact::Refused(r),
                (_, Fact::Refused(r)) => Fact::Refused(r.clone()),
                (Fact::Stated(a), Fact::Stated(b)) => Fact::Stated(a.max(*b)),
                (Fact::Absent, Fact::Stated(b)) => Fact::Stated(*b),
                (other, Fact::Absent) => other,
            };
        }
        let mut per_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut per_component: Vec<(String, String, usize, usize)> = Vec::new();
        for k in per_image {
            for (kind, n) in &k.per_kind {
                let e = per_kind.entry(kind).or_insert(0);
                *e = (*e).max(*n);
            }
            for row in &k.per_component {
                match per_component
                    .iter_mut()
                    .find(|r| r.0 == row.0 && r.1 == row.1)
                {
                    Some(r) => {
                        r.2 = r.2.max(row.2);
                        r.3 = r.3.max(row.3);
                    }
                    None => per_component.push(row.clone()),
                }
            }
        }
        per_component.sort();
        DerivedEntityKnobs {
            max_cbs: m(|k| k.max_cbs),
            heavy_slots: m(|k| k.heavy_slots),
            entity_total: m(|k| k.entity_total),
            max_subscribers: m(|k| k.max_subscribers),
            max_publishers: m(|k| k.max_publishers),
            max_queryables: m(|k| k.max_queryables),
            infra_queryables: m(|k| k.infra_queryables),
            param_service_nodes: m(|k| k.param_service_nodes),
            lifecycle_machines: m(|k| k.lifecycle_machines),
            max_nodes: m(|k| k.max_nodes),
            max_liveliness: m(|k| k.max_liveliness),
            entity_liveliness_tokens: m(|k| k.entity_liveliness_tokens),
            local_query_clients: m(|k| k.local_query_clients),
            local_query_servers: m(|k| k.local_query_servers),
            local_queryable: per_image.iter().any(|k| k.local_queryable),
            max_cell_entities: m(|k| k.max_cell_entities),
            max_sc: m(|k| k.max_sc),
            max_monitors: opt_max(|k| k.max_monitors),
            max_age_monitors: opt_max(|k| k.max_age_monitors),
            // phase-462 W6b -- the heaviest declared budget of any image, kept
            // as a PAIR. Not `None`-if-any like the monitor tables: a shared
            // runtime links ONE zenoh-pico, so the image that declares an
            // arrival curve decides its read task for the images that declare none.
            rx_task_budget: per_image
                .iter()
                .fold(None, |acc, k| RxTaskBudget::larger(acc, k.rx_task_budget)),
            tl_publishers: tl,
            tl_slots: m(|k| k.tl_slots),
            async_service_clients: async_clients,
            per_kind,
            per_component,
            // Issue 3025 -- per package, the most instances any image runs:
            // each process runs one entry against the shared runtime.
            class_instances: per_image.iter().fold(None, |acc, k| {
                match (acc, &k.class_instances) {
                    (None, b) => b.clone(),
                    (a, None) => a,
                    (Some(mut a), Some(b)) => {
                        for (pkg, n) in b {
                            let e = a.entry(pkg.clone()).or_insert(0);
                            *e = (*e).max(*n);
                        }
                        Some(a)
                    }
                }
            }),
            // phase-478 D3 -- per knob, the composition of the image that set
            // the max, so the merged line still sums to the merged value. A
            // per-TERM max would not: it describes no image at all.
            compositions: {
                let mut out: Vec<Composition> = Vec::new();
                for c in per_image.iter().flat_map(|k| k.compositions.iter()) {
                    match out.iter_mut().find(|o| o.knob == c.knob) {
                        Some(o) if c.total() > o.total() => *o = c.clone(),
                        Some(_) => {}
                        None => out.push(c.clone()),
                    }
                }
                out
            },
        }
    }
}

/// The result of composing an image's declarations.
///
/// `Refused` carries prose and NO number: a consumer either reads a value this
/// module derived or reads nothing at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Derivation {
    Derived(Box<DerivedEntityKnobs>),
    Refused { reason: String },
}

impl Derivation {
    pub fn tag(&self) -> &'static str {
        match self {
            Derivation::Derived(_) => "derived",
            Derivation::Refused { .. } => "refused",
        }
    }

    pub fn knobs(&self) -> Option<&DerivedEntityKnobs> {
        match self {
            Derivation::Derived(k) => Some(k),
            Derivation::Refused { .. } => None,
        }
    }
}

// GitHub #7556.
/// The key a received type is counted under when each sample arrives with
/// `overhead` bytes around the message (an E2E companion frame):
/// `<type>+<overhead>`. Every reader splits it with
/// [`split_received_type_key`] and prices `bound(type) + overhead`; the CMake
/// join (`_nros_bounds_join_subscribed`) parses the same spelling. A type name
/// never contains `+`, so a plain type is its own key.
pub fn received_type_key(type_name: &str, overhead: usize) -> String {
    format!("{type_name}+{overhead}")
}

/// [`received_type_key`] read back: the type and the bytes its samples carry
/// beyond it (0 for a plain type).
pub fn split_received_type_key(key: &str) -> (&str, usize) {
    match key.rsplit_once('+') {
        Some((t, k)) => match k.parse() {
            Ok(n) => (t, n),
            Err(_) => (key, 0),
        },
        None => (key, 0),
    }
}

/// Which types an image RECEIVES, and how many entities receive each.
///
/// The count is per ENTITY and not per type, because the consumer that needs
/// it counts blocks: `NROS_ENTITY_MAX_LARGE_SUBSCRIBERS` is how many large payload
/// BLOCKS the backend reserves, and two subscriptions on one large type need
/// two. Deduplicating to a type set would under-reserve by exactly the
/// duplicates.
///
/// `Refused` carries prose and NO list, for the reason [`Derivation`] does: a
/// consumer either reads a set this module resolved or reads nothing. An empty
/// list is a legitimate ANSWER ("this image receives nothing of that shape")
/// and must never be confused with "nobody said".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceivedTypes {
    /// `(type_name, receiving entity count)`, sorted by `type_name` so the
    /// artifact is byte-stable and a write-if-changed keeps mtimes still.
    Resolved(Vec<(String, usize)>),
    Refused {
        reason: String,
    },
}

impl ReceivedTypes {
    pub fn tag(&self) -> &'static str {
        match self {
            ReceivedTypes::Resolved(_) => "resolved",
            ReceivedTypes::Refused { .. } => "refused",
        }
    }

    pub fn types(&self) -> Option<&[(String, usize)]> {
        match self {
            ReceivedTypes::Resolved(v) => Some(v),
            ReceivedTypes::Refused { .. } => None,
        }
    }
}

/// One endpoint that stated a QoS history DEPTH (phase-403 step 2).
///
/// `type_name` is the ROS spelling the declaration used (`pkg/msg/Name`);
/// [`dds_type_name`] is what a C++ TU sees as `M::TYPE_NAME`. Both travel,
/// because the two consumers key differently: the arena joins on the ROS
/// spelling that the bound inventory also uses, and the compile-time check
/// joins on whatever the generated message class actually carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDepth {
    pub kind: EntityKind,
    pub type_name: String,
    pub topic: String,
    pub depth: u32,
    /// Where this number came from -- phase-454 W8.
    pub source: DepthSource,
}

/// Which rung of RFC-0049's ladder a depth row came from -- phase-454 W8.
///
/// # Why a row has to carry this, and what breaks without it
///
/// The depth table has two consumers and they want OPPOSITE things from a
/// derived default:
///
/// * `nros-node/build.rs::subs_arena` SIZES from it. A default is exactly what
///   it wants -- that is the point of deriving one.
/// * [`EntityInventory::to_declared_qos_header`] ASSERTS from it. Every row it
///   emits becomes a `static_assert` that `NROS_SUBSCRIBE`'s own QoS must match,
///   and a row that disagrees fails the BUILD naming the topic and both numbers.
///
/// A derived default reaching the second consumer would turn a default into a
/// REQUIREMENT: an image that never stated a depth would suddenly have to spell
/// this module's arithmetic at every call site or not compile, and raising the
/// margin by one would break every such image. That is the ladder inverted --
/// the derived rung dictating to the code instead of filling in behind it.
///
/// So the header filters to [`DepthSource::Stated`] and the arena does not.
/// One column, two consumers, and the difference is stated rather than implied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthSource {
    /// The contract stated `qos: { depth: N }` on this endpoint.
    Stated,
    /// Nobody stated one, and it was derived from the endpoint's publish and
    /// drain rates because it declared `buffer: queue` (RFC-0100 D9).
    DerivedFromRates,
}

impl DepthSource {
    pub fn tag(self) -> &'static str {
        match self {
            DepthSource::Stated => "stated",
            DepthSource::DerivedFromRates => "derived_from_rates",
        }
    }
}

/// One subscription's queue-depth default and what decided it -- phase-454 W8.
///
/// Carries the INPUTS beside the outcome on purpose. A row saying only "no
/// default" sends an author to read the contract and guess which of three facts
/// was missing; a row that also shows which rates arrived answers it. This is
/// the same rule the `keep_all` refusal follows one view over -- name the
/// endpoints, not the count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueDepthDefault {
    pub topic: String,
    pub type_name: Option<String>,
    pub buffer: Option<BufferDiscipline>,
    pub stated_depth: Option<u32>,
    pub publish_rate: Option<RateMilliHz>,
    pub drain_rate: Option<RateMilliHz>,
    /// `Ok(depth)` when a default was derived; `Err` naming which rung stopped
    /// it -- a stated depth above, a discipline that is not `queue`, or a rate
    /// that never arrived.
    pub outcome: Result<u32, NoDefault>,
}

impl QueueDepthDefault {
    /// One line an author can act on. Names the topic, the outcome and, on a
    /// refusal, the reason [`NoDefault`] gives for it.
    pub fn line(&self) -> String {
        match &self.outcome {
            Ok(depth) => format!(
                "{}: depth {depth} derived from {} in / {} drained ({})",
                self.topic,
                self.publish_rate
                    .map(|r| r.to_string())
                    .unwrap_or_else(|| "?".into()),
                self.drain_rate
                    .map(|r| r.to_string())
                    .unwrap_or_else(|| "?".into()),
                DepthSource::DerivedFromRates.tag(),
            ),
            Err(reason) => format!("{}: no derived depth -- {}", self.topic, reason.reason()),
        }
    }
}

/// Every declared depth in an image, plus how many endpoints did NOT state one.
///
/// The undeclared COUNT is the load-bearing field. `Resolved { rows: [] }` and
/// `Resolved { rows: [...], undeclared: 4 }` are different facts: the first is
/// an image that has not opted in at all, the second one that opted in
/// partially, and a size consumer must refuse on both while a compile-time
/// check must fire on neither. Reporting only the rows would collapse them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredDepths {
    Resolved {
        /// Sorted by `(kind, type_name, topic)` so the artifact is byte-stable.
        /// The kind leads because a publisher and a subscription on one topic
        /// agree on the other two (phase-454 W2), and every consumer of this
        /// table narrows to one kind.
        rows: Vec<DeclaredDepth>,
        /// Endpoints that COULD carry a depth ([`EntityKind::carries_qos_depth`])
        /// and stated none. NOT zero-by-default: this is the number that says
        /// "nobody said" for the rest of the image.
        undeclared: usize,
        /// The same count restricted to SUBSCRIPTIONS -- issue 1227.
        ///
        /// `undeclared` spans every kind that can carry a depth, and a
        /// publisher's depth "sizes no receive buffer, so nothing reads it yet"
        /// ([`EntityKind::carries_qos_depth`] says so itself). A consumer that
        /// sizes only the SUBSCRIPTION term therefore cannot use the broad
        /// count: on the reference island it is 18 -- fourteen publishers and
        /// the service endpoints -- while all eleven subscriptions declare, and
        /// refusing on it keeps that image on the worst case forever for
        /// endpoints the term does not price.
        undeclared_subscriptions: usize,
        /// The same count restricted to PUBLISHERS -- phase-454 W2.
        ///
        /// A publisher's depth now travels (`PubContract::qos.depth`), and the
        /// consumer that will price it -- publisher-side sample retention for
        /// `transient_local` durability -- is a different term from the
        /// subscription arena, over a different set of endpoints. It therefore
        /// needs its own "did EVERY publisher declare?" question, for the exact
        /// reason issue 1227 gave the subscription term one: a count over the
        /// whole image answers neither term, because one unannotated endpoint
        /// of the OTHER kind pins both on the worst case forever.
        undeclared_publishers: usize,
    },
    Refused {
        reason: String,
    },
}

impl DeclaredDepths {
    pub fn tag(&self) -> &'static str {
        match self {
            DeclaredDepths::Resolved { .. } => "resolved",
            DeclaredDepths::Refused { .. } => "refused",
        }
    }

    pub fn rows(&self) -> Option<&[DeclaredDepth]> {
        match self {
            DeclaredDepths::Resolved { rows, .. } => Some(rows),
            DeclaredDepths::Refused { .. } => None,
        }
    }
}

/// The three QoS policies that are NOT a depth -- phase-454 W3, issue 1256.
///
/// One enumerated once, so a consumer that prices only one of them still reads
/// a table with the join key ([`DeclaredDepth`]'s `(kind, type, topic)`) and
/// still has to answer "did every endpoint state it?" for its own policy. The
/// three are separate questions and the counts below are kept separately for
/// exactly that reason: an image where every subscription states `reliability`
/// and none states `durability` can size XRCE's reliable buffers and must
/// refuse a transient-local retention budget, and one count over "any policy"
/// would answer neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QosPolicyKind {
    Reliability,
    Durability,
    History,
}

/// Every policy in [`QosPolicyKind`], for a consumer that walks them.
pub const ALL_QOS_POLICY_KINDS: &[QosPolicyKind] = &[
    QosPolicyKind::Reliability,
    QosPolicyKind::Durability,
    QosPolicyKind::History,
];

impl QosPolicyKind {
    /// The lower-case name, as it is written in a contract and in the JSON.
    pub fn tag(self) -> &'static str {
        match self {
            QosPolicyKind::Reliability => "reliability",
            QosPolicyKind::Durability => "durability",
            QosPolicyKind::History => "history",
        }
    }

    /// The CMake variable INFIX -- `NROS_ENTITY_DECLARED_<INFIX>` and
    /// `NROS_ENTITY_UNDECLARED_<INFIX>_COUNT_<KIND>`.
    pub fn cmake_infix(self) -> &'static str {
        match self {
            QosPolicyKind::Reliability => "RELIABILITY",
            QosPolicyKind::Durability => "DURABILITY",
            QosPolicyKind::History => "HISTORY",
        }
    }
}

/// One endpoint's stated QoS policies, other than the depth.
///
/// Keyed exactly as [`DeclaredDepth`] is, so the two tables join without a
/// second naming convention -- and an endpoint appears here whenever it states
/// ANY of the three, which is not the same set as the endpoints that state a
/// depth. A field is `None` when that policy was not stated; that is the
/// `undeclared` half of the view, per policy and per kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredQosPolicies {
    pub kind: EntityKind,
    pub type_name: String,
    pub topic: String,
    pub reliability: Option<QoSReliabilityPolicy>,
    pub durability: Option<QoSDurabilityPolicy>,
    pub history: Option<QoSHistoryPolicy>,
}

impl DeclaredQosPolicies {
    /// The stated value of one policy, in the contract's own spelling.
    pub fn spelling(&self, policy: QosPolicyKind) -> Option<&'static str> {
        match policy {
            QosPolicyKind::Reliability => self.reliability.map(reliability_spelling),
            QosPolicyKind::Durability => self.durability.map(durability_spelling),
            QosPolicyKind::History => self.history.map(history_spelling),
        }
    }
}

/// Every stated non-depth QoS policy in an image, plus what stayed silent.
///
/// Same three-state discipline as [`DeclaredDepths`], and refused for the same
/// one reason: the inventory itself did not compose, so whole components are
/// missing and a missing row reads as "nobody declared this endpoint".
///
/// It does NOT refuse on `history = keep_all`. That refusal is per-FACT
/// (RFC-0100 D6) and the fact it kills is the DEPTH-derived one: a KEEP_ALL
/// queue has no static bound, so a depth beside it prices nothing. The
/// statement "this endpoint asked for KEEP_ALL" is itself perfectly well
/// declared, and a consumer -- an XRCE `STREAM_HISTORY`, a Cyclone resource
/// limit -- must be able to read it. Degrading it would be the global refusal
/// D6 exists to forbid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredQos {
    Resolved {
        /// Sorted by `(kind, type_name, topic)`, like the depth table.
        rows: Vec<DeclaredQosPolicies>,
        /// Per policy, per kind: endpoints of that kind that COULD have stated
        /// the policy and did not. `[(policy, kind) -> count]`, flattened into
        /// two small maps so the render stays a loop rather than nine fields.
        undeclared_subscriptions: [usize; 3],
        undeclared_publishers: [usize; 3],
    },
    Refused {
        reason: String,
    },
}

impl DeclaredQos {
    pub fn tag(&self) -> &'static str {
        match self {
            DeclaredQos::Resolved { .. } => "resolved",
            DeclaredQos::Refused { .. } => "refused",
        }
    }

    pub fn rows(&self) -> Option<&[DeclaredQosPolicies]> {
        match self {
            DeclaredQos::Resolved { rows, .. } => Some(rows),
            DeclaredQos::Refused { .. } => None,
        }
    }

    /// How many endpoints of `kind` did NOT state `policy`.
    ///
    /// `None` on a refusal, and that is the point: zero and "no answer" are the
    /// two things this view exists to keep apart.
    pub fn undeclared(&self, policy: QosPolicyKind, kind: EntityKind) -> Option<usize> {
        let DeclaredQos::Resolved {
            undeclared_subscriptions,
            undeclared_publishers,
            ..
        } = self
        else {
            return None;
        };
        let i = ALL_QOS_POLICY_KINDS.iter().position(|p| *p == policy)?;
        match kind {
            EntityKind::Subscription => Some(undeclared_subscriptions[i]),
            EntityKind::Publisher => Some(undeclared_publishers[i]),
            // Only the two topic kinds are counted. A service server states no
            // `reliability:` in any contract schema, so a count over it would
            // be a number nothing can ever move off its maximum -- issue 1227's
            // finding, which is why the depth counts are per kind too.
            _ => None,
        }
    }
}

/// One SUBSCRIPTION's row in the compile-time declared-QoS table -- the
/// `nros_declared_qos_generated.h` C and C++ check their call sites against
/// (issue 1256).
///
/// The JOIN of the two declared views for one `(type, topic)`: the STATED depth
/// from [`EntityInventory::declared_depths`] and the reliability and durability
/// from [`EntityInventory::declared_qos`]. Each column is `None` when nobody
/// stated it, and a row exists when ANY column is stated -- the populations of
/// the two views differ (an endpoint can say `reliability: best_effort` and no
/// depth), and a row keyed on one view would silently drop the other's.
///
/// History is NOT a column. KEEP_ALL is refused at build time (RFC-0100 D6), so
/// every declared endpoint that survives is KEEP_LAST and a call site cannot
/// disagree with it in a way the table could catch that the depth column does
/// not already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredQosHeaderRow {
    /// The ROS spelling (`pkg/msg/Name`); the DDS-mangled twin is added at
    /// render time, as it always was.
    pub type_name: String,
    pub topic: String,
    /// STATED depths only (phase-454 W8): a derived default sizes the arena and
    /// must never become an assertion.
    pub depth: Option<u32>,
    /// `reliable` / `best_effort`. `system_default` is not a value a call site
    /// can disagree with -- it says "the middleware chooses" -- so it is `None`.
    pub reliability: Option<QoSReliabilityPolicy>,
    /// `volatile` / `transient_local`, on the same rule.
    pub durability: Option<QoSDurabilityPolicy>,
}

impl DeclaredQosHeaderRow {
    /// The preprocessor token a row carries for its reliability column. Bare
    /// TOKENS, not numbers, because C and C++ number the enum differently
    /// (`RCLC_QOS_RELIABILITY_RELIABLE` is 1 in `nros_generated.h`,
    /// `nros::Reliable` is 0 in `qos.hpp`): each consumer pastes the token onto
    /// a prefix of its own and so reads its OWN language's enumerator, and no
    /// number in this file can be right for one and wrong for the other.
    fn reliability_token(&self) -> &'static str {
        match self.reliability {
            Some(QoSReliabilityPolicy::Reliable) => "NROS_DQ_RELIABLE",
            Some(QoSReliabilityPolicy::BestEffort) => "NROS_DQ_BEST_EFFORT",
            _ => "NROS_DQ_UNDECLARED",
        }
    }

    fn durability_token(&self) -> &'static str {
        match self.durability {
            Some(QoSDurabilityPolicy::Volatile) => "NROS_DQ_VOLATILE",
            Some(QoSDurabilityPolicy::TransientLocal) => "NROS_DQ_TRANSIENT_LOCAL",
            _ => "NROS_DQ_UNDECLARED",
        }
    }

    /// The depth column as C writes it: `-1` is "nobody declared", the value
    /// both `DECLARED_DEPTH_UNDECLARED` spellings carry.
    fn depth_literal(&self) -> String {
        self.depth
            .map(|d| d.to_string())
            .unwrap_or_else(|| "-1".into())
    }
}

/// The compile-time declared-QoS table for one component, before rendering.
///
/// Split out of [`EntityInventory::to_declared_qos_header`] so a configure that
/// resolved SEVERAL SystemModels can build one per model and
/// [`DeclaredQosHeaderTable::union`] them (issue 1564): until then that
/// configure ABSTAINED for every component, which on the native road is every
/// image -- `examples/workspaces/cpp` resolves seven models, and all six of its
/// components compiled with every declared-QoS check off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclaredQosHeaderTable {
    /// No table. The rows would be missing whole components, or two models
    /// state different values for one endpoint of this component.
    Refused { reason: String },
    Resolved {
        /// SUBSCRIPTION rows. Sorted by `(type_name, topic)`, so the artifact
        /// is byte-stable.
        rows: Vec<DeclaredQosHeaderRow>,
        /// Issue 1608 -- PUBLISHER rows, in a list of their own. The table is
        /// keyed `(type, topic)`, and a publisher and a subscription on one
        /// pair are two endpoints with one key, so the kind is the LIST rather
        /// than a column: the subscription rows keep their arity and every
        /// consumer of them reads exactly what it read before.
        pub_rows: Vec<DeclaredQosHeaderRow>,
        /// Depth-carrying endpoints that stated no depth -- informational in
        /// the header (`NROS_DECLARED_QOS_UNDECLARED_COUNT`).
        undeclared: usize,
        /// `Some(reason)` when the DEPTH column is refused and the policy
        /// columns are not: a `history: keep_all` endpoint makes the depth
        /// arithmetic answerless (RFC-0100 D6) while every stated reliability
        /// and durability stays a perfectly good declaration to check against.
        /// A per-FACT refusal, so it never takes the policy rows with it.
        depth_refused: Option<String>,
    },
}

impl DeclaredQosHeaderTable {
    /// The table a configure with several SystemModels compiles into ONE
    /// component library -- issue 1564.
    ///
    /// The component is compiled once per configure and linked into every
    /// image that launches it, so its table must be true of all of them. The
    /// rule is a UNION per `(type, topic)` and per COLUMN:
    ///
    /// * a column one model states and another leaves silent takes the stated
    ///   value. Silence is not a declaration of anything (absence is not zero),
    ///   so it cannot contradict one; and the only thing the table does with a
    ///   value is hold the component's own CODE to it, which is the same code in
    ///   every image.
    /// * a column two models state DIFFERENTLY refuses the whole table, naming
    ///   both models and both values. No single table is true of both images,
    ///   and a table picked from one of them would assert against call sites
    ///   the other one sizes -- the reason the old rule abstained at all.
    /// * a refused input refuses the union. Its rows are not known, and a
    ///   missing row reads as "nobody declared".
    ///
    /// A model that describes no wiring at all never reaches here: the caller
    /// skips it, because it declares nothing rather than refusing anything.
    pub fn union(tables: &[(String, DeclaredQosHeaderTable)]) -> DeclaredQosHeaderTable {
        use std::collections::BTreeMap;
        /// A merged row and, per column (depth, reliability, durability), the
        /// source that stated it -- what a conflict message names.
        type Merged = (DeclaredQosHeaderRow, [Option<String>; 3]);
        // `(type, topic)` -> the merged row, per endpoint KIND (issue 1608):
        // a publisher row folds with publisher rows only, by the same rule.
        let mut merged: BTreeMap<(String, String), Merged> = BTreeMap::new();
        let mut merged_pub: BTreeMap<(String, String), Merged> = BTreeMap::new();
        let mut undeclared = 0usize;
        let mut depth_refused: Option<String> = None;
        let mut conflicts: Vec<String> = Vec::new();

        fn take<T: PartialEq + Copy + core::fmt::Debug>(
            column: &str,
            key: &(String, String),
            have: &mut Option<T>,
            have_src: &mut Option<String>,
            new: Option<T>,
            src: &str,
            conflicts: &mut Vec<String>,
        ) {
            let Some(v) = new else { return };
            match have {
                None => {
                    *have = Some(v);
                    *have_src = Some(src.to_string());
                }
                Some(old) if *old == v => {}
                Some(old) => conflicts.push(format!(
                    "    `{}` on `{}`: {column} {:?} in {} but {:?} in {src}",
                    key.0,
                    key.1,
                    old,
                    have_src.as_deref().unwrap_or("?"),
                    v
                )),
            }
        }

        for (src, t) in tables {
            match t {
                DeclaredQosHeaderTable::Refused { reason } => {
                    return DeclaredQosHeaderTable::Refused {
                        reason: format!("{src}: {reason}"),
                    };
                }
                DeclaredQosHeaderTable::Resolved {
                    rows,
                    pub_rows,
                    undeclared: u,
                    depth_refused: d,
                } => {
                    // Informational only; the max is the one reduction that
                    // never reads as "more of this image declared" than did.
                    undeclared = undeclared.max(*u);
                    if depth_refused.is_none() {
                        depth_refused = d.as_ref().map(|r| format!("{src}: {r}"));
                    }
                    for (list, into, kind) in [
                        (rows, &mut merged, ""),
                        (pub_rows, &mut merged_pub, "publisher "),
                    ] {
                        for r in list {
                            let key = (r.type_name.clone(), r.topic.clone());
                            let entry = into.entry(key.clone()).or_insert_with(|| {
                                (
                                    DeclaredQosHeaderRow {
                                        type_name: r.type_name.clone(),
                                        topic: r.topic.clone(),
                                        depth: None,
                                        reliability: None,
                                        durability: None,
                                    },
                                    [None, None, None],
                                )
                            });
                            let (row, srcs) = entry;
                            let [d_src, r_src, u_src] = srcs;
                            take(
                                &format!("{kind}depth"),
                                &key,
                                &mut row.depth,
                                d_src,
                                r.depth,
                                src,
                                &mut conflicts,
                            );
                            take(
                                &format!("{kind}reliability"),
                                &key,
                                &mut row.reliability,
                                r_src,
                                r.reliability,
                                src,
                                &mut conflicts,
                            );
                            take(
                                &format!("{kind}durability"),
                                &key,
                                &mut row.durability,
                                u_src,
                                r.durability,
                                src,
                                &mut conflicts,
                            );
                        }
                    }
                }
            }
        }
        if !conflicts.is_empty() {
            return DeclaredQosHeaderTable::Refused {
                reason: format!(
                    "the SystemModels this configure resolved state DIFFERENT QoS for one \
                     endpoint of this component, and the component is compiled once for every \
                     image that launches it -- no single table is true of all of them:\n{}\n\
                     Make the contracts agree, or build the images in separate configures.",
                    conflicts.join("\n")
                ),
            };
        }
        let mut rows: Vec<DeclaredQosHeaderRow> = merged.into_values().map(|(r, _)| r).collect();
        let mut pub_rows: Vec<DeclaredQosHeaderRow> =
            merged_pub.into_values().map(|(r, _)| r).collect();
        // A depth column refused in ANY input is refused in the union: that
        // input's depths are unknown, so a depth another model states may be
        // the one it disagrees with.
        if depth_refused.is_some() {
            for list in [&mut rows, &mut pub_rows] {
                for r in list.iter_mut() {
                    r.depth = None;
                }
                list.retain(|r| r.reliability.is_some() || r.durability.is_some());
            }
        }
        DeclaredQosHeaderTable::Resolved {
            rows,
            pub_rows,
            undeclared,
            depth_refused,
        }
    }
}

/// phase-446 W4 -- the parameter every node carries without declaring it.
///
/// `Executor::seed_use_sim_time_default` declares `use_sim_time` on EVERY node
/// (phase-430 W2, as rclcpp does), so it takes a store slot per node whether
/// or not the contract names it. It is the only such name: nano-ros declares
/// no `start_type_description_service`, and it applies `qos_overrides.*` as
/// QoS rather than as parameters, so the other two names play_launch exempts
/// from its launch check claim no slot here. (checked with
/// `git grep -n 'start_type_description_service\|qos_overrides' -- packages/core packages/api`)
pub const SEEDED_PARAMETER: &str = "use_sim_time";

/// One parameter a node's contract declares (`nodes.<n>.params`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredParam {
    /// The node FQN, the key `contracts.node_params` uses.
    pub node: String,
    pub name: String,
    pub ty: ros_launch_manifest_model::ParamType,
}

impl DeclaredParam {
    /// `<node>:<param>:<type>` -- the one-token spelling that crosses into a
    /// build script. A ROS name holds no `:`, so the three fields split back
    /// apart unambiguously, and it has no space or `;` for a cmake list or a
    /// `cmake -E env` argument to mangle.
    pub fn token(&self) -> String {
        format!("{}:{}:{}", self.node, self.name, self.ty.as_str())
    }
}

/// What the contract says about the image's parameters, as a SIZING source.
///
/// Three states, and the first is not "zero parameters": a bringup whose
/// contract has no `params:` anywhere keeps every store knob on its default,
/// exactly as before the contract could say anything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ParamDeclarations {
    /// No node declares `params:`. Nobody said, so nothing is derived.
    #[default]
    Absent,
    /// Some nodes declare and some do not. The store holds every node's
    /// parameters, so a count over the nodes that declared is a count over a
    /// subset of the image -- the under-report `derive` refuses for entities.
    Refused { reason: String },
    /// Every node in the image declares. Sorted by `(node, name)`.
    Declared {
        nodes: Vec<String>,
        params: Vec<DeclaredParam>,
    },
}

/// A per-slot capacity the store needs for some declared type.
///
/// There is no `Derived(n)`: a capacity is a BOARD fact (an MCU and a PC want
/// different string lengths for the same node), so the contract can only say
/// whether one is needed at all. When it is, the board states the number and
/// the build refuses when it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamCapacity {
    /// No declared parameter has a type that uses it.
    Unused,
    /// This declared parameter (the first, in `(node, name)` order) needs it.
    NeededBy(DeclaredParam),
}

/// The parameter-store knobs the declarations answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamStoreSizing {
    /// Parameters the contract declares, across every node.
    pub declared: usize,
    /// `NROS_PARAMS_MAX_PARAMETERS` -- the store's CAPACITY: every node's declared
    /// names plus [`SEEDED_PARAMETER`], counted once per node even when the
    /// contract also names it (the seed steps aside for an application's own
    /// declaration and the two share a slot).
    ///
    /// IMAGE-WIDE, which is why the derivation below SUMS over nodes while its
    /// sibling `max_param_name_len` takes a `.max()`. The two are not
    /// inconsistent: one is a capacity the shared arena must hold all at once,
    /// the other is the longest single name. `nros_params::MAX_PARAMETERS`
    /// carries the canonical statement (issue 1450).
    pub max_parameters: usize,
    /// `NROS_PARAMS_MAX_NAME_BYTES` -- the longest of those names, in bytes.
    pub max_param_name_len: usize,
    /// `NROS_PARAMS_MAX_STRING_VALUE_BYTES` -- `string` and `string_array`.
    pub string_value_len: ParamCapacity,
    /// `NROS_PARAMS_MAX_ARRAY_LEN` -- `bool_array`, `integer_array`, `double_array`.
    pub array_len: ParamCapacity,
    /// `NROS_PARAMS_MAX_STRING_ARRAY_LEN` -- `string_array`'s element count, its own
    /// bound (issue 2647) so a `string` beside a `double_array` does not size
    /// every slot for their product.
    pub string_array_len: ParamCapacity,
    /// `NROS_PARAMS_MAX_BYTE_ARRAY_BYTES` -- `byte_array`.
    pub byte_array_len: ParamCapacity,
}

/// The four capacity knobs, the name each goes by, and which types use it.
/// ONE table, read by the derivation and by every renderer, so a knob cannot
/// be derived under one name and delivered under another.
pub const PARAM_CAPACITY_KNOBS: [&str; 4] = [
    "MAX_STRING_VALUE_LEN",
    "MAX_ARRAY_LEN",
    "MAX_STRING_ARRAY_LEN",
    "MAX_BYTE_ARRAY_LEN",
];

impl ParamStoreSizing {
    /// `(knob suffix, capacity)` in [`PARAM_CAPACITY_KNOBS`] order.
    pub fn capacities(&self) -> [(&'static str, &ParamCapacity); 4] {
        [
            (PARAM_CAPACITY_KNOBS[0], &self.string_value_len),
            (PARAM_CAPACITY_KNOBS[1], &self.array_len),
            (PARAM_CAPACITY_KNOBS[2], &self.string_array_len),
            (PARAM_CAPACITY_KNOBS[3], &self.byte_array_len),
        ]
    }
}

/// phase-446 F3 -- what one node's declared parameters put through the six
/// parameter services, before any capacity is known.
///
/// The service buffer is bounded by the largest message those parameters can
/// produce, and every message is linear in two kinds of number: what the
/// CONTRACT decides (how many names, how long, which types -- this) and what
/// the BOARD decides (how long a string, an array or a description may be).
/// The board's numbers are resolved by `nros-params`' build script, where
/// the environment, Kconfig and `[knobs.params]` rungs meet, and nowhere
/// earlier, so the inventory carries this half and nros-node finishes the
/// bound against the resolved capacities (`param_service_bound` in
/// `parameter_services.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamServiceShape {
    /// Parameters on the node: its declared names plus [`SEEDED_PARAMETER`].
    pub params: usize,
    /// The sum of those names' lengths, in bytes.
    pub name_bytes: usize,
    /// Distinct prefixes `list_parameters` reports: each name up to its last
    /// `.`, deduplicated, as `stream_list_parameters` computes them.
    pub prefixes: usize,
    /// The sum of those prefixes' lengths, in bytes.
    pub prefix_bytes: usize,
    /// `string` parameters.
    pub strings: usize,
    /// `byte_array` parameters.
    pub byte_arrays: usize,
    /// `bool_array` parameters.
    pub bool_arrays: usize,
    /// `integer_array` and `double_array` parameters: both are 8-byte words
    /// on the wire, so they cost the same.
    pub word_arrays: usize,
    /// `string_array` parameters.
    pub string_arrays: usize,
}

impl ParamServiceShape {
    /// `NROS_DECLARED_PARAM_SERVICE_SHAPE` -- one node per `,`, each the nine
    /// counts above joined by `:`, in field order. No space and no `;`, so a
    /// cmake list or a `cmake -E env` argument carries it intact. nros-node's
    /// build script parses exactly this and refuses anything else.
    pub fn token(shapes: &[ParamServiceShape]) -> String {
        shapes
            .iter()
            .map(|s| {
                format!(
                    "{}:{}:{}:{}:{}:{}:{}:{}:{}",
                    s.params,
                    s.name_bytes,
                    s.prefixes,
                    s.prefix_bytes,
                    s.strings,
                    s.byte_arrays,
                    s.bool_arrays,
                    s.word_arrays,
                    s.string_arrays
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    }
}

impl ParamDeclarations {
    pub fn tag(&self) -> &'static str {
        match self {
            ParamDeclarations::Absent => "absent",
            ParamDeclarations::Refused { .. } => "refused",
            ParamDeclarations::Declared { .. } => "declared",
        }
    }

    /// Issue 1600 -- the declarations of SEVERAL images that share one runtime
    /// (a multi-entry configure), as one store must hold them.
    ///
    /// The rule is the single-image rule applied to the union of the images:
    /// a store sized over only the nodes that declared is a count over a
    /// subset, which is what `Refused` exists for. So every image declaring
    /// gives the union of their parameters, every image silent stays `Absent`,
    /// and any mix -- or any image that already refused -- refuses, naming the
    /// sources. A SUM over images over-sizes a store any one image needs, and
    /// that is the safe direction for a capacity.
    pub fn union_over_images(images: &[(String, ParamDeclarations)]) -> Self {
        let mut nodes: Vec<String> = Vec::new();
        let mut params: Vec<DeclaredParam> = Vec::new();
        let mut silent: Vec<String> = Vec::new();
        let mut declared: Vec<String> = Vec::new();
        for (src, p) in images {
            match p {
                ParamDeclarations::Absent => silent.push(image_label(src)),
                ParamDeclarations::Refused { reason } => {
                    return ParamDeclarations::Refused {
                        reason: format!("`{}` refused: {reason}", image_label(src)),
                    };
                }
                ParamDeclarations::Declared {
                    nodes: n,
                    params: ps,
                } => {
                    declared.push(image_label(src));
                    nodes.extend(n.iter().cloned());
                    params.extend(ps.iter().cloned());
                }
            }
        }
        // No image declares a parameter -- including images observed to declare
        // zero ([`Self::for_shared_runtime`]) -- so there is nothing to size a
        // store over and nothing a silent image could be short of.
        if params.is_empty() {
            return ParamDeclarations::Absent;
        }
        if !silent.is_empty() {
            return ParamDeclarations::Refused {
                reason: format!(
                    // issue 1600.
                    "this configure links one runtime for several images, and {} declare \
                     parameters while {} declare none ({}). A store sized over the images that \
                     declared would be short for the ones that did not -- declare `params:` in \
                     every image's contract, or in none",
                    declared.len(),
                    silent.len(),
                    silent.join(", ")
                ),
            };
        }
        nodes.sort();
        nodes.dedup();
        params.sort_by(|a, b| (&a.node, &a.name).cmp(&(&b.node, &b.name)));
        params.dedup();
        ParamDeclarations::Declared { nodes, params }
    }

    /// Issue 2768 -- one image's declarations as an INPUT to
    /// [`Self::union_over_images`], the fold over the images of a shared
    /// runtime.
    ///
    /// [`Self::from_model_with`], except for one case: no contract states
    /// `params:` and the probe WATCHED every node the image launches
    /// (`recorded` is `Some` only then) and saw none declared. Alone, that
    /// image is `Absent` -- nobody said anything, and its store keeps its
    /// configured size, which is the single-image rule and is unchanged. In
    /// the union it is a different fact: `Absent` reads as "unknown", so one
    /// image whose code declares parameters beside sixteen whose code was seen
    /// to declare none refused the whole configure ("1 declare parameters
    /// while 16 declare none"). An image observed to declare nothing is an
    /// image that declares zero, so it enters the union as `Declared` with no
    /// parameters. An image the probe did not watch stays `Absent`, and the
    /// mix still refuses: its count is genuinely unknown.
    pub fn for_shared_runtime(
        model: &ros_launch_manifest_model::SystemModel,
        recorded: Option<&RecordedParams>,
        whole: bool,
    ) -> Self {
        // Issue 2964 -- the single-image rule: a silent record is a zero only
        // when every node's sidecar watched its declarations whole. Before,
        // this read any silent record as zero, which is the unsafe case for a
        // node that allows undeclared parameters.
        Self::from_model_observed(model, recorded, whole)
    }

    // Issue 2964.
    /// [`Self::from_model_with`], reading an image the probe watched WHOLE
    /// that declares nothing as declaring zero.
    ///
    /// `Absent` means "unknown", so it keeps the crate-default store (32
    /// parameters, 64-byte names, 256-byte strings): about 62 KB of executor
    /// backing, which overflowed a 264 KiB board. But `from_model_with`
    /// returns it for two different facts: no record, and a record that
    /// watched every launched node and saw no declaration. The second is a
    /// zero when `whole` says every node's sidecar watched every declaration
    /// route, took every row, and saw no node opt into undeclared parameters.
    /// Then the image enters as `Declared` with no parameters, which sizes the
    /// store for the parameter the runtime seeds, as `params: {}` does.
    pub fn from_model_observed(
        model: &ros_launch_manifest_model::SystemModel,
        recorded: Option<&RecordedParams>,
        whole: bool,
    ) -> Self {
        let own = Self::from_model_with(model, recorded);
        match (&own, recorded) {
            (ParamDeclarations::Absent, Some(rec)) if whole && !rec.is_empty() => {
                ParamDeclarations::Declared {
                    nodes: rec.keys().cloned().collect(),
                    params: Vec::new(),
                }
            }
            _ => own,
        }
    }

    /// Read `contracts.node_params` against the nodes the model runs.
    ///
    /// The contract alone. A road that knows the workspace calls
    /// [`Self::from_model_with`] with the probe's record instead.
    pub fn from_model(model: &ros_launch_manifest_model::SystemModel) -> Self {
        Self::from_model_with(model, None)
    }

    /// [`Self::from_model`], floored by what the code declares.
    ///
    /// Issue 2768 -- the store is image-wide and every declaration takes a
    /// slot, so a count never comes in under what the launched nodes' code
    /// declares: `recorded` (each node's declarations, from the metadata
    /// probe, [`EntityInventory::recorded_params`]) adds every name the
    /// contract does not state, and states the nodes the contract is silent
    /// on. Where both name a parameter, the contract's type stands. The rule
    /// is issue 1694's for entity counts, applied to the parameter store: a
    /// two-node image whose C node declared 41 parameters, with no `params:`
    /// in any contract, kept the default store, and its configure refused
    /// with exit 250 and nothing on the console.
    pub fn from_model_with(
        model: &ros_launch_manifest_model::SystemModel,
        recorded: Option<&RecordedParams>,
    ) -> Self {
        use ros_launch_manifest_model::ParamType;
        // Issue 2768 -- a launch SEED is a declaration too: the image seeds it
        // into the store at boot (`nros_params` `assign_launch_text`), and it
        // takes a slot of its type whether or not the code declares it. A C++
        // component that reads `flags` from its `config/*.param.yaml` declares
        // nothing in code, so a store sized from the code alone refused the
        // seed at boot ("does not fit the parameter store"). Counted only where
        // the probe watched every launched node (`recorded` is `Some`), so the
        // image's code is accounted for too; with no record a seeded node would
        // read as the ONLY declaration and the rest as silent. The seeds are
        // the entry's own projection (`launch_param_text::baked_params`, launch
        // `<param>` over `params_files`), typed by the device's reader. Where
        // the code declares the same name, its type stands.
        let seeds: Vec<(&String, String, ParamType)> = if recorded.is_some() {
            model
                .structure
                .nodes
                .iter()
                .flat_map(|(fqn, inst)| {
                    nros_orchestration_ir::launch_param_text::baked_params(inst, fqn)
                        .into_iter()
                        .filter(|(name, _)| {
                            !nros_orchestration_ir::qos_override::is_qos_override(name)
                        })
                        .filter_map(move |(name, text)| {
                            launch_seed_type(&text).map(|ty| (fqn, name, ty))
                        })
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut declared: std::collections::BTreeMap<
            &String,
            std::collections::BTreeMap<&String, ParamType>,
        > = std::collections::BTreeMap::new();
        if let Some(rec) = recorded {
            for (node, ps) in rec {
                let row = declared.entry(node).or_default();
                for (name, ty) in ps {
                    row.insert(name, *ty);
                }
            }
        }
        for (fqn, name, ty) in &seeds {
            declared.entry(fqn).or_default().entry(name).or_insert(*ty);
        }
        for (node, ps) in &model.contracts.node_params {
            let row = declared.entry(node).or_default();
            for (name, c) in ps {
                row.insert(name, c.ty);
            }
        }
        // Nobody said anything: the contract states no `params:` and the code
        // was not seen to declare one.
        if model.contracts.node_params.is_empty() && declared.values().all(|ps| ps.is_empty()) {
            return ParamDeclarations::Absent;
        }
        let mut nodes: std::collections::BTreeSet<&String> = model.structure.nodes.keys().collect();
        nodes.extend(declared.keys().copied());
        let silent: Vec<&str> = nodes
            .iter()
            .filter(|n| !declared.contains_key(*n))
            .map(|n| n.as_str())
            .collect();
        if !silent.is_empty() {
            return ParamDeclarations::Refused {
                reason: format!(
                    "{} of {} nodes in this image declare no `params:` in their contract: {}. \
                     The parameter store holds every node's parameters, and sizing it from \
                     the nodes that did declare would give the rest no slots. Declare \
                     `params:` on every node, or on none; until then the store knobs keep \
                     their configured values.",
                    silent.len(),
                    nodes.len(),
                    silent.join(", ")
                ),
            };
        }
        let params = declared
            .iter()
            .flat_map(|(node, ps)| {
                ps.iter().map(move |(name, ty)| DeclaredParam {
                    node: (*node).clone(),
                    name: (*name).clone(),
                    ty: *ty,
                })
            })
            .collect();
        ParamDeclarations::Declared {
            nodes: nodes.into_iter().cloned().collect(),
            params,
        }
    }

    /// phase-446 F3 -- each node's [`ParamServiceShape`], in node order, or
    /// `None` when nothing was declared (or refused). Same name set as
    /// [`Self::sizing`]: the declared names plus the seeded `use_sim_time`,
    /// once, typed `bool` unless the contract types it.
    pub fn service_shapes(&self) -> Option<Vec<ParamServiceShape>> {
        use ros_launch_manifest_model::ParamType as T;
        let ParamDeclarations::Declared { nodes, params } = self else {
            return None;
        };
        let shapes = nodes
            .iter()
            .map(|node| {
                let mut names: std::collections::BTreeMap<&str, T> = params
                    .iter()
                    .filter(|p| &p.node == node)
                    .map(|p| (p.name.as_str(), p.ty))
                    .collect();
                names.entry(SEEDED_PARAMETER).or_insert(T::Bool);
                let mut s = ParamServiceShape::default();
                let mut prefixes = std::collections::BTreeSet::new();
                for (name, ty) in &names {
                    s.params += 1;
                    s.name_bytes += name.len();
                    if let Some(dot) = name.rfind('.') {
                        prefixes.insert(&name[..dot]);
                    }
                    match ty {
                        T::String => s.strings += 1,
                        T::ByteArray => s.byte_arrays += 1,
                        T::BoolArray => s.bool_arrays += 1,
                        T::IntegerArray | T::DoubleArray => s.word_arrays += 1,
                        T::StringArray => s.string_arrays += 1,
                        T::Bool | T::Integer | T::Double => {}
                    }
                }
                s.prefixes = prefixes.len();
                s.prefix_bytes = prefixes.iter().map(|p| p.len()).sum();
                s
            })
            .collect();
        Some(shapes)
    }

    /// The store knobs, or `None` when nothing was declared (or refused).
    pub fn sizing(&self) -> Option<ParamStoreSizing> {
        use ros_launch_manifest_model::ParamType as T;
        let ParamDeclarations::Declared { nodes, params } = self else {
            return None;
        };
        let mut max_parameters = 0usize;
        let mut max_param_name_len = SEEDED_PARAMETER.len();
        for node in nodes {
            let names: std::collections::BTreeSet<&str> = params
                .iter()
                .filter(|p| &p.node == node)
                .map(|p| p.name.as_str())
                .chain([SEEDED_PARAMETER])
                .collect();
            max_parameters += names.len();
            for n in names {
                max_param_name_len = max_param_name_len.max(n.len());
            }
        }
        let first = |pred: fn(T) -> bool| -> ParamCapacity {
            params
                .iter()
                .find(|p| pred(p.ty))
                .map_or(ParamCapacity::Unused, |p| {
                    ParamCapacity::NeededBy(p.clone())
                })
        };
        Some(ParamStoreSizing {
            declared: params.len(),
            max_parameters,
            max_param_name_len,
            string_value_len: first(|t| matches!(t, T::String | T::StringArray)),
            array_len: first(|t| matches!(t, T::BoolArray | T::IntegerArray | T::DoubleArray)),
            string_array_len: first(|t| matches!(t, T::StringArray)),
            byte_array_len: first(|t| matches!(t, T::ByteArray)),
        })
    }
}

/// The DDS-mangled spelling a generated C++ message class carries as
/// `static constexpr const char* TYPE_NAME`.
///
/// `nav_msgs/msg/Odometry` -> `nav_msgs::msg::dds_::Odometry_`, which is
/// literally what `packs/cpp/message.hpp.jinja` emits
/// (`{{package_name}}::msg::dds_::{{message_name}}_`). Restated here rather
/// than shared because that emitter is a Tera template in a different crate;
/// `the_dds_spelling_matches_the_cpp_template` holds the two together.
///
/// A spelling that is already mangled (it contains `::`) passes through, so an
/// author who declares the C++ name gets what they wrote. Anything that is not
/// three `/`-separated segments also passes through unchanged: guessing at a
/// mangling for a shape the codegen does not emit would put a key in the table
/// that nothing can ever match, which is worse than no key.
pub fn dds_type_name(ros_name: &str) -> String {
    if ros_name.contains("::") {
        return ros_name.to_string();
    }
    let parts: Vec<&str> = ros_name.split('/').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return ros_name.to_string();
    }
    format!("{}::{}::dds_::{}_", parts[0], parts[1], parts[2])
}

impl EntityInventory {
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            components: Vec::new(),
            stated_empty: false,
            infra: InfraServices::default(),
            params: ParamDeclarations::Absent,
            sched_tasks: 0,
            monitor_rows: None,
            class_instances: None,
            rx_task_budget: None,
            rx_arrival: Vec::new(),
            tightest_sched_task: None,
            rx_cost: None,
            launched: None,
            image_views: Vec::new(),
            stated_by: StatedBy::Unstated,
            bridges: Vec::new(),
            bridge_backends: std::collections::BTreeSet::new(),
            unresolved_bridges: Vec::new(),
            node_launch: Vec::new(),
            param_prose: ParamProse::NotConsulted,
            recorded_params: None,
            recorded_params_whole: false,
            declared_inventory: None,
        }
    }

    /// The contract's per-node-instance endpoint inventory, when this
    /// inventory was composed from a contract that declares endpoints.
    pub fn declared_inventory(&self) -> Option<&[nros_sizing_descriptor::InventoryEntry]> {
        self.declared_inventory.as_deref()
    }

    /// Adopt `model`'s declared inventory: for a road that joins a model onto
    /// a probe row by row ([`crate::contract_join::join`]), whose rows never
    /// saw the contract.
    pub fn adopt_declared_inventory(&mut self, model: &EntityInventory) {
        self.declared_inventory = model.declared_inventory.clone();
    }

    // #6797
    /// Mark each declared `init` row the bringup's `[census.waive]` accepts:
    /// the executor's first spin then takes none of it, as the contract join
    /// does ([`crate::contract_join::join_waived`]).
    pub fn waive_declared_inventory(&mut self, waivers: &crate::contract_join::CensusWaivers) {
        for row in self.declared_inventory.iter_mut().flatten() {
            row.waived = crate::contract_join::row_is_waived(row, waivers);
        }
    }

    /// Issue 2871 -- mark this inventory empty BY STATEMENT: its image's
    /// program creates no entity, so it derives zero demand for every count
    /// rather than refusing for want of a component.
    pub fn set_stated_empty(&mut self) {
        self.stated_empty = true;
    }

    /// phase-517 W5 -- who stated this inventory's rows. See [`StatedBy`].
    pub fn stated_by(&self) -> StatedBy {
        self.stated_by
    }

    /// phase-550 W6d -- a DECLARED inventory placed in its model's frame
    /// (families, sched tasks, monitor tables, launch set), as
    /// [`Self::from_probe`] places a probed one, and stated by
    /// [`StatedBy::Declared`].
    #[must_use]
    pub fn declared_in_model_frame(
        mut self,
        model: &nros_orchestration_ir::overlay::LoadedModel,
    ) -> Self {
        let declared_infra = self.infra;
        self.apply_frame(&ImageFrame::from_model(model));
        // The bringup's own service families, which the declaration read from
        // the same `system.toml`, are never narrowed by the frame.
        self.infra = self.infra.union(declared_infra);
        self.stated_by = StatedBy::Declared;
        self
    }

    /// phase-517 W5 -- record who stated the rows.
    pub fn set_stated_by(&mut self, by: StatedBy) {
        self.stated_by = by;
    }

    /// Issue 1270 -- the runtime's own service families this inventory
    /// counts.
    pub fn infra(&self) -> InfraServices {
        self.infra
    }

    /// Issue 1270 -- state the families directly, for an inventory whose
    /// bringup facts arrive by some road other than [`Self::from_model`].
    pub fn set_infra(&mut self, infra: InfraServices) {
        self.infra = infra;
    }

    /// phase-446 W4 -- attach what the model's contract declares about
    /// parameters. Both composers call this with the same model (`nros build`'s
    /// resolve seed and the configure-time producer), so the fragment's bytes
    /// agree between them (issue 1228).
    pub fn set_param_declarations(&mut self, params: ParamDeclarations) {
        self.params = params;
    }

    /// Issue 1600 -- undo issue 1402's `NotLaunched` reclassification.
    ///
    /// `merged_per_kind_max` marks a registered component the model does not
    /// launch as `NotLaunched`, which is sound for ONE image: that image's
    /// launch tree is the whole population. When several images share the
    /// runtime and one of them is a model that describes no wiring, a
    /// component it runs is invisible to every other model -- calling it "not
    /// launched" would size the shared runtime without it. Returning such rows
    /// to `Absent` makes `derive` refuse, naming them, which is the answer this
    /// configure can actually give.
    pub fn reopen_not_launched(&mut self) {
        for c in &mut self.components {
            if matches!(c.declaration, Declaration::NotLaunched) {
                c.declaration = Declaration::Absent;
            }
        }
    }

    pub fn param_declarations(&self) -> &ParamDeclarations {
        &self.params
    }

    /// Issue 2650 -- see [`ParamProse`].
    pub fn param_prose(&self) -> &ParamProse {
        &self.param_prose
    }

    /// Issue 2650 -- the leaf road states what its probe sidecars watched
    /// (`leaf_entity_env::inventory_for_leaf`).
    pub fn set_param_prose(&mut self, prose: ParamProse) {
        self.param_prose = prose;
    }

    /// Issue 2768 -- what the probe recorded of every launched node's declared
    /// parameters, or `None` when some launched node has no single fresh
    /// sidecar. [`ParamDeclarations::from_model_with`] takes it, so a store is
    /// never sized below what the code declares.
    pub fn recorded_params(&self) -> Option<&RecordedParams> {
        self.recorded_params.as_ref()
    }

    /// Issue 2964 -- whether [`Self::recorded_params`] is every launched
    /// node's WHOLE declaration set (each sidecar said
    /// `parameter_declarations_watched: true`).
    pub fn recorded_params_whole(&self) -> bool {
        self.recorded_params_whole
    }

    // Issue 2964.
    /// What this image's contract and its code declare as parameters, for
    /// sizing the store. An image whose every launched node the probe watched
    /// whole, and which declares nothing, declares zero; otherwise as
    /// [`ParamDeclarations::from_model_with`].
    pub fn observed_param_declarations(
        &self,
        model: &ros_launch_manifest_model::SystemModel,
    ) -> ParamDeclarations {
        ParamDeclarations::from_model_observed(
            model,
            self.recorded_params.as_ref(),
            self.recorded_params_whole,
        )
    }

    /// Issue 1198 -- state the authored sched task count for an inventory whose
    /// bringup facts arrive by some road other than [`Self::from_model`].
    pub fn set_sched_tasks(&mut self, sched_tasks: usize) {
        self.sched_tasks = sched_tasks;
    }

    /// Issue 1198 -- the authored sched task count this inventory was given.
    pub fn sched_tasks(&self) -> usize {
        self.sched_tasks
    }

    /// phase-496 W1 -- state the contract-monitor row counts
    /// `(rate/latency rows, age rows)` for an inventory whose model arrives by
    /// some road other than [`Self::from_model`].
    pub fn set_monitor_rows(&mut self, rows: usize, ages: usize) {
        self.monitor_rows = Some((rows, ages));
    }

    /// phase-496 W1 -- the contract-monitor row counts this inventory was
    /// given, `None` when it saw no model.
    pub fn monitor_rows(&self) -> Option<(usize, usize)> {
        self.monitor_rows
    }

    /// The model's declared subscriber arrival curve, folded onto this inventory:
    /// the read-task budget (the heavier of the two), the declarations behind
    /// it (a union) and the tightest tier's slack the declarations are checked
    /// against (the tighter). The same fold [`Self::merged_per_kind_max`] makes,
    /// for a road that joins a model onto a probe row by row
    /// ([`crate::contract_join::join`]) instead of merging the two.
    ///
    /// Before this, the cargo-leaf road's join replaced the probe's ROWS with
    /// the contract's and kept the probe's frame, which never saw a model, so
    /// a leaf whose `system.contract.yaml` declared an arrival curve was described as
    /// declaring none: no `rx_task_budget_*`, and RFC-0074's board check never
    /// ran.
    pub fn adopt_declared_arrival_curve(&mut self, model: &EntityInventory) {
        self.rx_task_budget = RxTaskBudget::larger(self.rx_task_budget, model.rx_task_budget);
        self.rx_arrival = DeclaredArrivalCurve::union(&self.rx_arrival, &model.rx_arrival);
        // RFC-0074's second check reads the tightest tier's slack beside the
        // declarations, so it travels with them.
        self.tightest_sched_task = SchedTaskSlack::tighter(
            self.tightest_sched_task.clone(),
            model.tightest_sched_task.clone(),
        );
    }

    /// phase-462 W6b -- state the read-task budget for an inventory whose
    /// model arrives by some road other than [`Self::from_model`].
    pub fn set_rx_task_budget(&mut self, budget: Option<RxTaskBudget>) {
        self.rx_task_budget = budget;
    }

    /// phase-462 W6b -- the read-task budget the model's declared arrival curve
    /// implies, `None` when nothing declared one (or no model was seen).
    ///
    /// phase-462 W6c -- with the board's per-frame cost `c` when
    /// [`Self::set_board_rx_cost`] stated one: RFC-0074's
    /// `REST = burst x (10^6/rate_hz - c_us)` over the same heaviest
    /// subscriber. No cost stated: exactly W6b's `c = 0` pair.
    pub fn rx_task_budget(&self) -> Option<RxTaskBudget> {
        match self.rx_cost {
            Some(cost) => DeclaredArrivalCurve::heaviest(&self.rx_arrival)
                .and_then(|i| {
                    RxTaskBudget::from_arrival_curve_with_cost(
                        i.rate_hz,
                        i.burst,
                        cost.frame_cost_us,
                    )
                })
                .or(self.rx_task_budget),
            None => self.rx_task_budget,
        }
    }

    /// phase-462 W6c -- the subscribers' declared arrival curve, in contract key
    /// order. Empty when none declares one (or no model was seen).
    pub fn rx_arrival(&self) -> &[DeclaredArrivalCurve] {
        &self.rx_arrival
    }

    /// phase-462 W6c -- state the BOARD's per-frame receive cost
    /// (`[board.rx]`), for the road that knows the board. Applied to every
    /// per-image view too: a shared runtime runs on one board.
    ///
    /// `None` is "the board states none" and leaves the derivation at W6b's
    /// `c = 0`, byte-identical.
    pub fn set_board_rx_cost(&mut self, cost: Option<RxFrameCost>) {
        self.rx_cost = cost;
        for (_, view) in &mut self.image_views {
            view.set_board_rx_cost(cost);
        }
    }

    /// phase-462 W6c (RFC-0074 "What validates a declaration") -- the two
    /// resolve-time constraints, against the board cost this inventory was
    /// handed. `Err` is a REFUSAL naming the inputs and the remedy (RFC-0065
    /// D2); a road fails on it rather than build an image whose declared
    /// arrival curve the board cannot satisfy. `Ok` says what was checked -- and
    /// what was NOT, which a road prints rather than leaves silent.
    ///
    /// A shared runtime's views are checked too: each image's own declaration
    /// must hold on the board, and the first that does not names its source.
    pub fn check_rx_arrival(&self) -> Result<RxArrivalCheck, String> {
        for (src, view) in &self.image_views {
            view.check_rx_arrival()
                .map_err(|e| format!("image `{src}`: {e}"))?;
        }
        check_rx_arrival(
            &self.rx_arrival,
            self.rx_cost,
            self.tightest_sched_task.as_ref(),
        )
    }

    /// Issue 1676 -- the `/diagnostics` publishers a contracted image's
    /// runtime creates: one per executor that installs a non-empty monitor
    /// table. Each sched task's executor installs its own nodes' rows, so a sched-task
    /// image may arm one per sched task; this counts the WORST CASE (every sched task) --
    /// the safe direction for a pool that fails `Full` at boot when short.
    /// Zero for an uncontracted image (no rows, or rows that could not be
    /// counted, which the emitters refuse loudly at codegen).
    ///
    /// Issue 1729 -- "every sched task" is [`Self::executor_bound`], NOT the
    /// AUTHORED sched task count. This read `self.sched_tasks.max(1)`, and a bringup that
    /// authors no `[tasks.*]` still runs one executor per `derived-<node>`
    /// sched task (`derive_sched_tasks_from_contracts`): `realtime-rust`'s `derived_bringup`
    /// derived ONE reporter for its two derived sched tasks, so the boot sched task's
    /// reporter and `/telem` plus the second sched task's reporter filled the three
    /// publisher slots and `ctrl_pkg`'s `/ctrl` failed
    /// `PublisherCreationFailed` -- sched task `high` never started. Bounded above by
    /// the row count too: a reporter is armed only by an executor that
    /// installs at least one row.
    pub fn contract_reporters(&self) -> usize {
        match self.monitor_rows {
            Some((rows, ages)) if rows + ages > 0 => self.executor_bound().min(rows + ages).max(1),
            _ => 0,
        }
    }

    /// Issue 1729 -- how many EXECUTORS the image's schedule can create, which
    /// is what every per-executor runtime entity (the `/diagnostics` reporter,
    /// a scheduling context) is counted against. ONE spelling: the scheduling
    /// table ([`DerivedEntityKnobs::max_sc`]) already took the larger of the
    /// authored sched task count and the node count, because a bringup that authors
    /// no sched tasks can still resolve one `derived-<node>` sched task per node, while the
    /// reporter count read the authored count alone -- the 0328 shape, one fact
    /// spelled twice, and the second spelling was the one that was wrong.
    /// Over-counts a single-executor single-executor image, which is the safe
    /// direction for a pool that fails at boot when short.
    pub fn executor_bound(&self) -> usize {
        self.sched_tasks.max(self.components().len())
    }

    /// phase-412 -- build the inventory from a resolved SystemModel's wiring
    /// instead of from `ENTITIES`.
    ///
    /// `structure.topics` carries, per topic, its message type and the endpoint
    /// refs on each side (`/node/endpoint`). That is exactly a per-node sub/pub
    /// set with types attached, which is what this inventory holds -- so the
    /// authored contract beside the launch file can replace the `ENTITIES` list
    /// duplicated in every component's `CMakeLists.txt`.
    ///
    /// # What each kind is read from
    ///
    /// | kind | model location |
    /// | --- | --- |
    /// | publisher, subscription | `structure.topics[*].{publishers,subscribers}` |
    /// | service server / client | `structure.services[*].{server,client}` |
    /// | action server / client | `structure.actions[*].{server,client}` |
    /// | timer | `contracts.node_paths[*]` with an EMPTY `input` |
    ///
    /// The timer row is the one that needs explaining. The model has no timer
    /// ENTITY, and for a while that was read as "the model cannot express a
    /// timer" -- it was the stated reason `ENTITIES` had to stay. It is not
    /// true. A node path is a `take -> publish` causal path, and the model's
    /// own definition of `PathContract::input` is "empty = periodic
    /// (timer-driven)", so a path with no inputs IS the periodic callback. The
    /// contract spells it `trigger: { timer: { rate: NHz } }`, which the
    /// resolver flattens to a `node_paths` entry with no `input` key.
    ///
    /// The flattening loses the rest of the taxonomy: `once` and `aperiodic`
    /// triggers also arrive here as an empty `input`, and both are counted as
    /// a timer. That over-counts by one callback slot per such path, which is
    /// the SAFE direction -- an over-sized `MAX_CBS` costs bytes, an
    /// under-sized one halts entity creation at boot with a `BufferTooSmall`
    /// a dozen other paths also return. Recover the distinction by carrying
    /// the trigger onto `PathContract`, not by guessing here.
    ///
    /// Depth comes from `contracts.sub_endpoints[*].qos.depth` when the
    /// contract states one; an endpoint that states none yields `None`, never
    /// `0` -- a depth of zero is a QoS a subscriber cannot have, so it must
    /// never be the way "not declared" is spelled.
    ///
    /// # `name` is the TOPIC, not the endpoint ref (issue 1084)
    ///
    /// A contract addresses an endpoint as `/ns/node/<local name>` and wires it
    /// to an absolute topic under `structure.topics`. Those are two different
    /// strings -- `/mrm_handler/emergency_stop_status` against
    /// `/system/mrm/emergency_stop/status` -- and only the second one is what a
    /// `NROS_SUBSCRIBE` call site writes.
    ///
    /// [`EntityDecl::name`] is documented as "the topic / service / action
    /// name", and every consumer reads it that way: the declared-depth table is
    /// keyed `(type, topic)` and looked up at compile time with the call site's
    /// own literal. Recording the endpoint ref there produced a table that
    /// matched no call site in any image, which is the silent shape this
    /// campaign keeps paying for -- a check that is present, green and vacuous.
    /// The endpoint ref is still what the depth is LOOKED UP by; it is just not
    /// what the row is KEYED by.
    ///
    /// Returns `None` when NOBODY AUTHORED A CONTRACT, so a caller cannot
    /// mistake that for "this image creates nothing". That distinction is the
    /// one this module exists to preserve.
    ///
    /// Issue 1436 -- the predicate used to ask "does this describe WIRING?",
    /// which is a narrower question than the one above and made the two roads
    /// disagree. A contract that declares only `params:` is authored, states a
    /// real fact, and described no wiring, so it answered `None`: on the cmake
    /// road `ParamDeclarations` is attached beside this call and survived,
    /// while on the cargo road it is attached INSIDE the `Some` arm and was
    /// discarded -- and the resolve failed with a message about wiring. The
    /// repo's own canonical parameter fixture
    /// (`tests/fixtures/param_declarations/`) is exactly that shape.
    pub fn from_model(
        source: impl Into<String>,
        model: &nros_orchestration_ir::overlay::LoadedModel,
    ) -> Option<Self> {
        // `node_paths` counts here for the same reason the other three do: a
        // component whose only callback is a timer describes real wiring, and
        // an image made only of such components would otherwise read as "no
        // contract authored" and fall back to nothing.
        //
        // `node_params` counts for that same reason one step further out
        // (issue 1436): a node that declares only parameters creates no
        // endpoint and no callback, and the contract that says so is still a
        // contract somebody wrote. The inventory it yields has zero entity
        // rows, which is the TRUE answer for such an image -- not the absence
        // of an answer.
        if model.structure.topics.is_empty()
            && model.structure.services.is_empty()
            && model.structure.actions.is_empty()
            && model.contracts.node_paths.is_empty()
            && model.contracts.node_params.is_empty()
        {
            return None;
        }

        // Endpoint refs are `/ns/node/endpoint`; the node FQN is everything but
        // the last segment. Group per node so each becomes one component row.
        fn node_of(ep: &str) -> String {
            ep.rsplit_once('/')
                .map(|(n, _)| n)
                .unwrap_or(ep)
                .to_string()
        }

        let mut per_node: std::collections::BTreeMap<String, Vec<EntityDecl>> =
            std::collections::BTreeMap::new();

        // A subscriber endpoint's declared history depth, when the contract
        // states one. `None` is "not declared" and stays `None`; see the note
        // on `EntityDecl::depth` for why it must never become `0`.
        let sub_depth_of = |ep: &str| -> Option<u32> {
            model
                .contracts
                .sub_endpoints
                .get(ep)
                .and_then(|c| c.qos.as_ref())
                .and_then(|q| q.depth)
        };

        // phase-454 W2 -- and the PUBLISHER's, from the other endpoint map.
        //
        // This read did not exist: every publisher row was built with
        // `depth: None`, so a contract stating `pub: { /chatter: { qos: {
        // depth: 8 } } }` reached `PubContract::qos.depth` in the model, was
        // never looked at, and the build saw an image whose publishers had
        // declared nothing. The grammar had already admitted the field --
        // `EntityKind::carries_qos_depth` returns true for a publisher and says
        // why ("it is a real QoS field and forbidding it here would make the
        // grammar say something false") -- so the declaration was legal to
        // write, legal to parse and dropped on the floor, which is the shape
        // this module's own rule calls a declaration the author believes they
        // made.
        let pub_depth_of = |ep: &str| -> Option<u32> {
            model
                .contracts
                .pub_endpoints
                .get(ep)
                .and_then(|c| c.qos.as_ref())
                .and_then(|q| q.depth)
        };

        // phase-454 W3 (issue 1256) -- the OTHER THREE policies, from whichever
        // endpoint map the kind lives in.
        //
        // `Qos` in the model carries `reliability`, `durability` and `history`
        // beside `depth`; this function read the fourth and dropped the other
        // three, which is the whole of issue 1256. They arrive as free-form
        // strings, so each is parsed through the ONE vocabulary
        // (`nros_orchestration_ir::qos_override`) the `qos_overrides.*` lowering
        // already uses.
        //
        // An UNRECOGNISED spelling parses to `None` here, which reads as "not
        // declared" -- and that would be the silent drop this module exists to
        // refuse. It cannot happen on the road a build takes: `nros ws
        // entity-inventory` runs `reject_unknown_qos_values` over the same model
        // BEFORE this, and that is where the error channel is (`from_model`
        // returns `Option` to say "no wiring described", which has no room for
        // "what you wrote is wrong" -- the same split issue 1084 made for
        // `depth: 0`). The refusal is checked, not assumed:
        // `an_unknown_qos_spelling_is_rejected_before_it_can_be_dropped` is the
        // test that binds the two halves.
        let sub_qos = |ep: &str| -> Option<&ros_launch_manifest_model::Qos> {
            model
                .contracts
                .sub_endpoints
                .get(ep)
                .and_then(|c| c.qos.as_ref())
        };
        let pub_qos = |ep: &str| -> Option<&ros_launch_manifest_model::Qos> {
            model
                .contracts
                .pub_endpoints
                .get(ep)
                .and_then(|c| c.qos.as_ref())
        };
        // phase-454 W8 / issue 1339 -- the `buffer:` discipline of a
        // `sampled: true` subscription. ONE translation from the model's
        // vocabulary into this crate's, beside the QoS ones, so the mapping
        // has a single spelling.
        // phase-519 W3b -- the subscription's declared `arrival_curve.rate_hz`, as
        // the registration hands it to the backend. A rate no budget can
        // express (non-finite, non-positive, below one millihertz) is
        // "nobody said", the rule `DeclaredArrivalCurve::from_model` keeps.
        let sub_arrival_rate_of = |ep: &str| -> Option<RateMilliHz> {
            model
                .contracts
                .sub_endpoints
                .get(ep)
                .and_then(|c| c.arrival_curve)
                .and_then(|i| RateMilliHz::from_hz(i.rate_hz))
        };
        // GitHub #7030 -- the creation count the contract states on the
        // endpoint entry. Absent on both keys is `None`, "nobody said".
        let sub_cardinality_of = |ep: &str| -> Option<DeclaredCardinality> {
            let c = model.contracts.sub_endpoints.get(ep)?;
            DeclaredCardinality::from_model(c.count, c.created)
        };
        let pub_cardinality_of = |ep: &str| -> Option<DeclaredCardinality> {
            let c = model.contracts.pub_endpoints.get(ep)?;
            DeclaredCardinality::from_model(c.count, c.created)
        };
        let sub_buffer_of = |ep: &str| -> Option<BufferDiscipline> {
            model
                .contracts
                .sub_endpoints
                .get(ep)
                .and_then(|c| c.buffer)
                .map(|b| match b {
                    ros_launch_manifest_model::BufferContract::Latest => BufferDiscipline::Latest,
                    ros_launch_manifest_model::BufferContract::Queue => BufferDiscipline::Queue,
                })
        };
        fn policies(
            q: Option<&ros_launch_manifest_model::Qos>,
        ) -> (
            Option<QoSReliabilityPolicy>,
            Option<QoSDurabilityPolicy>,
            Option<QoSHistoryPolicy>,
        ) {
            (
                q.and_then(|q| q.reliability.as_deref())
                    .and_then(parse_reliability),
                q.and_then(|q| q.durability.as_deref())
                    .and_then(parse_durability),
                q.and_then(|q| q.history.as_deref()).and_then(parse_history),
            )
        }

        // phase-454 W8 (RFC-0100 D9) -- the two RATES the queue-depth default
        // divides, read from the model's own conventions.
        //
        // PUBLISH rate: the channel's negotiated rate first
        // (`contracts.topics.<t>.rate_hz`), and the strongest promise its
        // publishers make second (`min_rate_hz`). The topic rate leads because
        // it is the CHANNEL's fact -- a topic with three publishers has one
        // arrival rate at the subscriber and three promises upstream -- and
        // `max` over the promises is the safe direction when there is no
        // channel rate: over-stating the arrival rate over-sizes the queue,
        // and under-stating it is the direction that ships a backlog.
        //
        // DRAIN rate: the timer path's OWN rate, read from
        // `contracts.node_paths.<p>.trigger` (issue 1339, closed). Until rlm
        // v0.1.37 the model had no field for it and this reader recovered a
        // substitute from the `min_rate_hz` of whatever the path publishes --
        // which rlm's own doc calls guessing, because it is absent for a timer
        // that publishes nothing and the resolver advises deleting the very
        // promise it reads.
        let publish_rate_of =
            |topic: &str, wiring: &ros_launch_manifest_model::TopicWiring| -> Option<RateMilliHz> {
                topic_publish_rate(model, topic, wiring)
            };
        // GitHub #7556 -- a topic the contract protects and its realization
        // carries as E2E companion frames: each subscription on it receives
        // the declared message wrapped, so it is sized for the wrapper too.
        let companion_overhead_of = |topic: &str| -> Option<usize> {
            model
                .contracts
                .topics
                .get(topic)
                .and_then(|t| t.e2e.as_ref())
                .filter(|e| e.carrier == Some(ros_launch_manifest_model::E2eCarrier::Companion))
                .map(|_| nros_orchestration_ir::e2e_companion::RECEIVE_OVERHEAD_BYTES)
        };
        // A node's DRAIN rate: the rate of the TIMER paths it runs, as the
        // author wrote it.
        //
        // `PathContract::trigger` is the checker's own `effective_trigger()`
        // (an explicit `trigger:` wins, a legacy non-empty `input:` derives
        // `Input`, anything else is `Unclassified`), so a `Timer` here is a
        // timer and nothing else is treated as one. `None` on the wire is a
        // model written before rlm v0.1.37; it reads as `Unclassified` and
        // yields NO drain rate, which is the direction that says
        // `NoDefault::NoDrainRate` loudly rather than deriving a depth from a
        // number nobody stated. That is the whole of issue 1339's consumer
        // half: the old reader took the `min_rate_hz` of what the path
        // PUBLISHES, which is absent for a drain timer that publishes nothing
        // and is the promise the resolver itself advises deleting.
        //
        // `min` over a node's timer paths, and the direction is the opposite of
        // the publish rate above for the same reason: the SLOWEST drain is the
        // one that lets the most backlog accumulate, so it is the conservative
        // denominator. A node with one timer -- which is the shape the contract
        // describes when it says "drained batch-wise by the consuming timer" --
        // has one answer either way.
        //
        // Pairing a node's timer with a node's queue subscription is the layer
        // 2 rule, not an invention here: the resolver's own `queue-drain-rate`
        // check reads "node 'listener' timer path 'drain' rate_hz ... its
        // 'buffer: queue' subscriptions' producer rates".
        let mut drain_rate_by_node: std::collections::BTreeMap<String, RateMilliHz> =
            std::collections::BTreeMap::new();
        for (path_key, path) in &model.contracts.node_paths {
            let Some(ros_launch_manifest_sched::EffectiveTrigger::Timer { rate_hz }) =
                path.trigger.as_ref()
            else {
                continue;
            };
            let Some(rate) = RateMilliHz::from_hz(*rate_hz) else {
                continue;
            };
            drain_rate_by_node
                .entry(node_of(path_key))
                .and_modify(|r| *r = (*r).min(rate))
                .or_insert(rate);
        }

        // Issue 1567 -- an endpoint a contract NAMES on the EXTERNAL side of a
        // topic belongs to a node outside this image, and is not one of its
        // entities.
        //
        // A contract may name who publishes an external topic, because a
        // checker needs the publisher to price a hazard's detection (its
        // period and path latency). The resolver keeps that ref in
        // `structure.topics[*].publishers` beside the image's own, and marks
        // the side in `contracts.externals`. Reading the wiring alone made the
        // named node a COMPONENT of this image: measured on the Autoware
        // Safety Island (Zephyr, west), `/availability_gate/availability` came
        // in as a fifth component with one publisher. Its row states no
        // durability -- nobody writes QoS for a node they do not build -- so
        // the transient-local count was REFUSED, the queryable table derived
        // to the two services alone, and the image's first latched publisher
        // failed `create_publisher_in` at boot (`Full` -> code -3).
        //
        // BOTH conditions, deliberately: the side must be external AND the
        // node must be absent from `structure.nodes`. The node map alone is
        // not a safe test, because its key is not always the ROS name (a
        // `<node>` with no `name=` is keyed by its executable, `-N`), so it
        // could drop an in-image node's endpoint -- an UNDER-count. The
        // external mark alone is not either: it names a side of a TOPIC, and
        // an in-image node may still sit on that side.
        let is_external = |topic: &str, ep: &str, role: ros_launch_manifest_model::ExternalSide| {
            use ros_launch_manifest_model::ExternalSide as S;
            let side_is_external = matches!(
                (model.contracts.externals.get(topic), role),
                (Some(S::Both), _) | (Some(S::Pub), S::Pub) | (Some(S::Sub), S::Sub)
            );
            side_is_external && !model.structure.nodes.contains_key(&node_of(ep))
        };
        // GitHub #6804 -- a launch remap names a stream, not its kind. The
        // resolver infers an UNTYPED topic from a remap by the `~/input` /
        // `~/output` convention, and it skips one only when a contract states
        // that name as a topic, so the remap of a service or an action the
        // contract declares came in as a second, untyped topic endpoint on the
        // same node: a phantom publisher that a node held to its declared
        // inventory refuses at boot. A service or action endpoint on the same
        // node and name is what the remap really names, so the untyped topic
        // endpoint beside it is not an entity. A TYPED topic is a contract's
        // statement and is never dropped.
        let remapped_endpoints: std::collections::BTreeSet<(String, &str)> = model
            .structure
            .services
            .iter()
            .chain(model.structure.actions.iter())
            .flat_map(|(name, w)| {
                w.server
                    .iter()
                    .chain(w.client.iter())
                    .map(move |ep| (node_of(ep), name.as_str()))
            })
            .collect();
        let is_service_remap =
            |topic: &str, wiring: &ros_launch_manifest_model::TopicWiring, ep: &str| {
                wiring.msg_type.is_empty() && remapped_endpoints.contains(&(node_of(ep), topic))
            };
        for (topic, wiring) in &model.structure.topics {
            let publish_rate = publish_rate_of(topic, wiring);
            for ep in &wiring.subscribers {
                if is_service_remap(topic, wiring, ep) {
                    continue;
                }
                if is_external(topic, ep, ros_launch_manifest_model::ExternalSide::Sub) {
                    continue;
                }
                let (reliability, durability, history) = policies(sub_qos(ep));
                per_node.entry(node_of(ep)).or_default().push(EntityDecl {
                    depth: sub_depth_of(ep),
                    reliability,
                    durability,
                    history,
                    // phase-454 W8 / issue 1339 -- the discipline the author
                    // wrote, from `contracts.sub_endpoints.<ep>.buffer`.
                    //
                    // An ABSENT key stays `None` and is NOT defaulted to
                    // `Latest`, even though `latest` is the schema's default
                    // for an absent key: "the author wrote `latest`" and "the
                    // author wrote nothing" license different actions here (see
                    // `queue_depth::BufferDiscipline`), and collapsing them
                    // would make silence print as a statement in every
                    // diagnostic below.
                    buffer: sub_buffer_of(ep),
                    publish_rate,
                    drain_rate: drain_rate_by_node.get(&node_of(ep)).copied(),
                    arrival_rate: sub_arrival_rate_of(ep),
                    timing: TimingQos::from_model_qos(sub_qos(ep)),
                    cardinality: sub_cardinality_of(ep),
                    companion_overhead: companion_overhead_of(topic),
                    ..EntityDecl::bare(
                        EntityKind::Subscription,
                        Some(wiring.msg_type.clone()),
                        Some(topic.clone()),
                    )
                });
            }
            for ep in &wiring.publishers {
                if is_service_remap(topic, wiring, ep) {
                    continue;
                }
                if is_external(topic, ep, ros_launch_manifest_model::ExternalSide::Pub) {
                    continue;
                }
                let (reliability, durability, history) = policies(pub_qos(ep));
                per_node.entry(node_of(ep)).or_default().push(EntityDecl {
                    depth: pub_depth_of(ep),
                    reliability,
                    durability,
                    history,
                    timing: TimingQos::from_model_qos(pub_qos(ep)),
                    cardinality: pub_cardinality_of(ep),
                    // A companion-carried publisher also opens the companion
                    // topic's publisher; the session pools count it.
                    companion_overhead: companion_overhead_of(topic),
                    ..EntityDecl::bare(
                        EntityKind::Publisher,
                        Some(wiring.msg_type.clone()),
                        Some(topic.clone()),
                    )
                });
            }
        }

        // Services and actions carry the same shape as topics -- a type plus
        // the endpoint refs on each side -- so they read the same way. The
        // model uses ONE `ServiceWiring` type for both, and the only thing
        // that distinguishes them is which map they came from.
        for (kinds, wirings) in [
            (
                (EntityKind::ServiceServer, EntityKind::ServiceClient),
                &model.structure.services,
            ),
            (
                (EntityKind::ActionServer, EntityKind::ActionClient),
                &model.structure.actions,
            ),
        ] {
            let (server_kind, client_kind) = kinds;
            for (service, wiring) in wirings {
                for (kind, eps) in [(server_kind, &wiring.server), (client_kind, &wiring.client)] {
                    for ep in eps {
                        // GitHub #7030 -- a service's creation count, from its
                        // server's or client's contract entry. An action's
                        // contract states none.
                        let cardinality = match kind {
                            EntityKind::ServiceServer => model
                                .contracts
                                .srv_endpoints
                                .get(ep.as_str())
                                .and_then(|c| DeclaredCardinality::from_model(c.count, c.created)),
                            EntityKind::ServiceClient => model
                                .contracts
                                .cli_endpoints
                                .get(ep.as_str())
                                .and_then(|c| DeclaredCardinality::from_model(c.count, c.created)),
                            _ => None,
                        };
                        let call_timeout_us = match kind {
                            EntityKind::ServiceClient => millis_f64_to_us(
                                "timeout",
                                model
                                    .contracts
                                    .cli_endpoints
                                    .get(ep.as_str())
                                    .and_then(|c| c.timeout_ms),
                            ),
                            _ => nros_sizing_descriptor::Fact::Absent,
                        };
                        per_node.entry(node_of(ep)).or_default().push(EntityDecl {
                            cardinality,
                            call_timeout_us,
                            ..EntityDecl::bare(
                                kind,
                                Some(wiring.srv_type.clone()),
                                // The SERVICE / ACTION name, for the same reason
                                // the topic is used above: it is the string the
                                // call site writes.
                                Some(service.clone()),
                            )
                        });
                    }
                }
            }
        }

        // Timers. The key is `<node FQN>/<path name>`, so `node_of` splits it
        // the same way an endpoint ref splits -- the path name takes the place
        // of the endpoint name.
        //
        // There is no type and no topic to record: a timer subscribes to
        // nothing. The NAME is kept because it is the only thing that
        // distinguishes two timers on one node, and a consumer rendering the
        // inventory should be able to say which path it is.
        //
        // `input.is_empty()` and NOT `trigger == Timer`, deliberately, even
        // though the trigger is now readable (issue 1339) and the drain rate
        // twenty lines up reads it. This is a COUNT that sizes a pool: a
        // `once`, an `aperiodic` and an `Unclassified` path all land here, so
        // it OVER-counts, which is the safe direction. Narrowing it to
        // `Timer` would shrink the count for exactly those paths -- an
        // UNDER-size if the runtime does create a callback for one -- so it is
        // a change that needs its own measurement rather than a change that
        // falls out of this one.
        for (path_key, path) in &model.contracts.node_paths {
            if !path.input.is_empty() {
                continue;
            }
            per_node
                .entry(node_of(path_key))
                .or_default()
                .push(EntityDecl::bare(
                    EntityKind::Timer,
                    None,
                    Some(path_key.clone()),
                ));
        }

        let mut inv = Self::new(source);
        // Issue 1701 -- the model's facts apart from the rows, ONE spelling for
        // this and for a shared runtime's unwired images.
        inv.apply_frame(&ImageFrame::from_model(model));
        inv.stated_by = StatedBy::Contract;
        inv.node_launch = NodeLaunch::of_model(model);
        for (node_fqn, entities) in per_node {
            let component = node_fqn.rsplit('/').next().unwrap_or(&node_fqn).to_string();
            inv.insert(ComponentEntities {
                // The model names nodes, not ament packages. A node FQN is the
                // stable identity here, and stating it as the package rather
                // than inventing one keeps the provenance line honest about
                // where the row came from.
                pkg: node_fqn.clone(),
                component,
                class: String::new(),
                declaration: Declaration::Stated(entities),
            });
        }
        inv.declared_inventory = crate::contract_join::declared_inventory(&inv, model);
        Some(inv)
    }

    /// Issue 1694 -- what the CODE of every node this model's launch tree
    /// starts was recorded to create, from the workspace's probe sidecars: the
    /// declaration side a workspace image composes its contract with, through
    /// [`Self::merged_per_kind_max`] -- the rule the cmake road already applies
    /// to `nros-metadata.json`.
    ///
    /// One row per `structure.nodes` entry, keyed exactly as
    /// [`Self::from_model`] keys its rows (component = the node name, `pkg` =
    /// the node FQN), so the merge pairs a node's recorded rows with its
    /// contract rows. The sidecar is found by `(package, executable)`, the key
    /// the launch tree names a node by and the one
    /// `nros_orchestration_ir::sidecar_slots` counts on.
    ///
    /// A node with no sidecar, or with more than one, is `Absent`: nothing
    /// recorded what it creates. That is not a zero -- the merge then lets a
    /// contract that DESCRIBES the node stand, and a node the contract does not
    /// describe refuses the derivation, so the image keeps the crate defaults.
    pub fn recorded_for_launch(
        model: &ros_launch_manifest_model::SystemModel,
        probe: &[crate::orchestration::metadata_refresh::ProbeRow],
    ) -> Self {
        let mut inv = Self::new("source-metadata");
        inv.node_launch = NodeLaunch::of_model(model);
        // Issue 2650 -- watched only when EVERY launched node has one sidecar
        // that watched prose; the first node that breaks it names the reason.
        let mut prose = if model.structure.nodes.is_empty() {
            ParamProse::Unknown("the launch tree starts no node".into())
        } else {
            ParamProse::Watched {
                description_max_len: 0,
            }
        };
        let mut recorded: Option<RecordedParams> =
            (!model.structure.nodes.is_empty()).then(RecordedParams::new);
        // Issue 2964 -- and whole only if every node's sidecar says so.
        let mut whole = recorded.is_some();
        for (fqn, node) in &model.structure.nodes {
            let component = fqn.rsplit('/').next().unwrap_or(fqn).to_string();
            let found: Vec<&crate::orchestration::metadata_refresh::ProbeRow> = probe
                .iter()
                .filter(|r| {
                    node.pkg.as_deref() == Some(r.entities.pkg.as_str())
                        && node.exec.is_some()
                        && node.exec == r.executable
                })
                .collect();
            let seen = match found.as_slice() {
                [one] => match one.description_max_len {
                    Some(n) => ParamProse::Watched {
                        description_max_len: n,
                    },
                    None => ParamProse::Unknown(format!(
                        "the probe sidecar for node `{fqn}` does not say how long its \
                         parameter descriptions are (written before the probe watched them; \
                         re-run `nros configure`)"
                    )),
                },
                [] => ParamProse::Unknown(format!(
                    "node `{fqn}` has no fresh probe sidecar, so nothing watched its \
                     parameter descriptions"
                )),
                _ => {
                    ParamProse::Unknown(format!("node `{fqn}` matches more than one probe sidecar"))
                }
            };
            prose = prose.fold(&seen);
            // Issue 2768 -- all or nothing, like the prose: one node with no
            // single sidecar leaves the image's parameters unrecorded.
            recorded = match (recorded, found.as_slice()) {
                (Some(mut all), [one]) => {
                    whole &= one.parameters_watched == Some(true);
                    all.insert(fqn.clone(), one.parameters.clone());
                    Some(all)
                }
                _ => None,
            };
            let (class, declaration) = match found.as_slice() {
                [one] => (one.entities.class.clone(), one.entities.declaration.clone()),
                _ => (String::new(), Declaration::Absent),
            };
            inv.insert(ComponentEntities {
                pkg: fqn.clone(),
                component,
                class,
                declaration,
            });
        }
        inv.param_prose = prose;
        inv.recorded_params_whole = whole && recorded.is_some();
        inv.recorded_params = recorded;
        inv
    }

    /// phase-517 W5 (RFC-0100 amendment of 2026-10-25) -- the declaration of an
    /// image whose model authored NO contract, from the FRESH probe rows of
    /// the nodes its launch tree starts: [`Self::recorded_for_launch`]'s rows
    /// with the model's [`ImageFrame`], stated by [`StatedBy::Probe`].
    ///
    /// All or nothing: `Err` names (by node FQN) every launched node no single
    /// fresh row describes, and the caller then keeps the refusal it had
    /// before. A model that launches nothing is `Err(vec![])`.
    pub fn from_probe(
        source: impl Into<String>,
        model: &nros_orchestration_ir::overlay::LoadedModel,
        probe: &[crate::orchestration::metadata_refresh::ProbeRow],
    ) -> Result<Self, Vec<String>> {
        if model.structure.nodes.is_empty() {
            return Err(Vec::new());
        }
        let recorded = Self::recorded_for_launch(model, probe);
        let unrecorded: Vec<String> = recorded
            .components
            .iter()
            .filter(|c| matches!(c.declaration, Declaration::Absent))
            .map(|c| c.pkg.clone())
            .collect();
        if !unrecorded.is_empty() {
            return Err(unrecorded);
        }
        let mut inv = Self::new(source);
        inv.apply_frame(&ImageFrame::from_model(model));
        inv.param_prose = recorded.param_prose.clone();
        inv.recorded_params = recorded.recorded_params.clone();
        inv.recorded_params_whole = recorded.recorded_params_whole;
        inv.node_launch = recorded.node_launch.clone();
        for c in recorded.components {
            inv.insert(c);
        }
        inv.stated_by = StatedBy::Probe;
        Ok(inv)
    }

    /// Issue 1600 -- the inventory ONE runtime must satisfy when several images
    /// link it: every image a multi-entry configure builds.
    ///
    /// `images` is `(source, wiring, params)` per image, `wiring` being what
    /// [`Self::from_model`] made of its model (`None` = describes no wiring).
    /// See [`Self::shared_runtime_over_framed`]; this spelling knows no frame
    /// for an unwired image, so such an image is treated as able to run
    /// anything (the union, reopened).
    pub fn shared_runtime_over(
        &self,
        images: &[(String, Option<EntityInventory>, ParamDeclarations)],
    ) -> (EntityInventory, Vec<String>) {
        self.shared_runtime_over_framed(images, &vec![None; images.len()])
    }

    /// Issue 1600 / 1701 -- the shared runtime's inventory, with each image's
    /// own view attached.
    ///
    /// **The ROWS are the union.** Each wired image folds in through
    /// [`Self::merged_per_kind_max`], the rule one model already uses, so a
    /// component keeps the larger declaration per kind and a component ANY
    /// image launches is launched. Every view that is not a count reads them:
    /// the subscribed/received type lists (a union, which is what a type list
    /// over several images means), the declared-QoS tables (reconciled per
    /// endpoint by RFC-0100 D12 rule 2, refused on disagreement), and the
    /// parameter declarations ([`ParamDeclarations::union_over_images`]: the
    /// same list feeds the per-component declared-params TABLE, which must hold
    /// every node of every image, so a max over images is not representable
    /// there).
    ///
    /// **The COUNTS are the largest single image** (issue 1701). Each process
    /// runs exactly one entry, so the union -- which SUMS where the need is a
    /// max -- over-sizes every pool: `examples/workspaces/cpp`'s native
    /// configure derived `MAX_CBS` 16 where its largest entry needs 6. So every
    /// image also gets its OWN view, `image_views`, and [`Self::derive`]
    /// reduces knob by knob over those ([`DerivedEntityKnobs::max_over`]). An
    /// image's view is the single-image composition a configure of that one
    /// entry would make -- the metadata folded with its own model -- with one
    /// addition: a component it LAUNCHES that its own model leaves undescribed
    /// takes the statement another image's contract made of that component, if
    /// any, because what a component creates is a property of its code and not
    /// of the launch file that starts it (the rule `merged_per_kind_max` already
    /// states for `Stated` rows). Without that, an image with no contract of its
    /// own would refuse, and a refusal leaves every pool at its crate default.
    ///
    /// `frames[i]` is image `i`'s [`ImageFrame`], used only when its `wiring` is
    /// `None`: it says which components that image starts. An unwired image
    /// with NO frame does not say which components it runs, so every row
    /// another image marked `NotLaunched` goes back to `Absent`, both in the
    /// union and in that image's view, and the derivation refuses, naming them.
    /// Returns the unwired sources so the caller can say so.
    pub fn shared_runtime_over_framed(
        &self,
        images: &[(String, Option<EntityInventory>, ParamDeclarations)],
        frames: &[Option<ImageFrame>],
    ) -> (EntityInventory, Vec<String>) {
        let mut inv = self.clone();
        let mut unwired = Vec::new();
        for (src, wiring, _) in images {
            match wiring {
                Some(model_inv) => inv = inv.merged_per_kind_max(model_inv),
                None => unwired.push(src.clone()),
            }
        }
        // Issue 2650 -- across IMAGES, an image whose code no probe watched is
        // not the fold's identity: its descriptions are unseen, and a sibling's
        // watch must not size them. (Within ONE image, a contract side that
        // never consulted the probe is the identity, which `fold` keeps.)
        inv.param_prose = shared_runtime_prose(images);
        let frame_of = |i: usize| frames.get(i).and_then(Option::as_ref);
        let unframed = images
            .iter()
            .enumerate()
            .any(|(i, (_, w, _))| w.is_none() && frame_of(i).is_none());
        if unframed {
            inv.reopen_not_launched();
        } else {
            // An unwired image that SAYS what it starts reopens only that.
            for (i, (_, w, _)) in images.iter().enumerate() {
                if let (None, Some(f)) = (w, frame_of(i)) {
                    inv.reopen_launched_by(&f.launched);
                    inv.infra = inv.infra.union(f.infra);
                    inv.sched_tasks = inv.sched_tasks.max(f.sched_tasks);
                    inv.bridges = union_bridges(&inv.bridges, &f.bridges);
                    // phase-462 W6c -- its sched tasks share the runtime's one read
                    // task, so the tighter slack binds.
                    inv.tightest_sched_task = SchedTaskSlack::tighter(
                        inv.tightest_sched_task.clone(),
                        f.tightest_sched_task.clone(),
                    );
                }
            }
        }
        let params: Vec<(String, ParamDeclarations)> = images
            .iter()
            .map(|(src, _, p)| (src.clone(), p.clone()))
            .collect();
        inv.set_param_declarations(ParamDeclarations::union_over_images(&params));
        // A runtime shared by several images holds none of their inventories:
        // each belongs to one image, and the fold above kept the last.
        inv.declared_inventory = None;

        let mut views = Vec::with_capacity(images.len());
        for (i, (src, wiring, _)) in images.iter().enumerate() {
            let view = match (wiring, frame_of(i)) {
                (Some(model_inv), _) => self.merged_per_kind_max(model_inv),
                (None, Some(f)) => {
                    let mut v = self.clone();
                    v.apply_frame(f);
                    v.mark_unlaunched_absent_rows();
                    v
                }
                // Says nothing about what it runs: the union, reopened.
                (None, None) => {
                    let mut v = inv.clone();
                    v.reopen_not_launched();
                    v
                }
            };
            views.push((src.clone(), view.filled_from(&inv)));
        }
        inv.image_views = views;
        (inv, unwired)
    }

    /// Issue 1701 -- adopt a model's [`ImageFrame`]: its families, sched tasks,
    /// monitor tables and launch set.
    fn apply_frame(&mut self, f: &ImageFrame) {
        self.infra = f.infra;
        self.sched_tasks = f.sched_tasks;
        self.monitor_rows = f.monitor_rows;
        self.class_instances = Some(f.class_instances.clone());
        self.rx_task_budget = f.rx_task_budget;
        self.rx_arrival = f.rx_arrival.clone();
        self.tightest_sched_task = f.tightest_sched_task.clone();
        self.launched = Some(f.launched.clone());
        self.bridges = f.bridges.clone();
    }

    /// Issue 1402's reclassification for a view built without a fold: an
    /// `Absent` row the launch tree does not start is `NotLaunched`.
    fn mark_unlaunched_absent_rows(&mut self) {
        let Some(launched) = self.launched.clone() else {
            return;
        };
        for c in &mut self.components {
            if matches!(c.declaration, Declaration::Absent) && !launched.contains(&c.component) {
                c.declaration = Declaration::NotLaunched;
            }
        }
    }

    /// Issue 1701 -- `reopen_not_launched`, narrowed to the components an
    /// unwired image is KNOWN to start.
    fn reopen_launched_by(&mut self, launched: &std::collections::BTreeSet<String>) {
        for c in &mut self.components {
            if matches!(c.declaration, Declaration::NotLaunched) && launched.contains(&c.component)
            {
                c.declaration = Declaration::Absent;
            }
        }
    }

    /// Issue 1701 -- a view's undescribed rows for components it LAUNCHES take
    /// the statement the union holds for that component, when the union has
    /// one. See [`Self::shared_runtime_over_framed`] for why that is sound.
    fn filled_from(mut self, union: &EntityInventory) -> EntityInventory {
        let launched = self.launched.clone();
        for c in &mut self.components {
            let runs = launched.as_ref().is_none_or(|l| l.contains(&c.component));
            if !runs || !matches!(c.declaration, Declaration::Absent) {
                continue;
            }
            if let Some(stated) = union.components.iter().find(|u| {
                u.component == c.component && matches!(u.declaration, Declaration::Stated(_))
            }) {
                c.declaration = stated.declaration.clone();
            }
        }
        self
    }

    /// Issue 2076 -- the bringup's `[[bridge]]`s this inventory carries.
    pub fn bridges(&self) -> &[nros_orchestration_ir::overlay::OverlayBridge] {
        &self.bridges
    }

    /// Issue 2076 -- every backend a bridge of this image binds, whether or
    /// not the bridges have been expanded into rows yet.
    pub fn bridge_backends(&self) -> std::collections::BTreeSet<String> {
        let mut out = self.bridge_backends.clone();
        for b in &self.bridges {
            out.extend(b.rmws.iter().cloned());
        }
        out
    }

    /// Issue 2076 -- this inventory with each `[[bridge]]` expanded into the
    /// rows of what the RUNTIME creates for it, so every pool below counts
    /// them by the rule a component's rows use.
    ///
    /// `runtime` is the bringup's generated `nros-bridge.toml`, the file the
    /// runtime itself reads (`nros-bridge`'s `run_from_config_source`): one node
    /// per `[[node]]` session, and per `[[bridge]]` row a raw subscription on
    /// its `from` node and a raw publisher on its `to` node (a bidirectional
    /// bridge is already two rows there). Exact, because it is the same input.
    ///
    /// Without it, a bridge that names its `topics` is charged an upper bound
    /// (a node per side, a sub and a pub per topic, both ways when
    /// bidirectional). A bridge that names none forwards every topic the
    /// workspace's packages DECLARE (the planner's rule), a set this inventory
    /// does not hold, so it is left UNRESOLVED and [`Self::derive`] refuses --
    /// the configured pools stand, never a count short of the bridge.
    ///
    /// Each subscription also takes an executor callback slot although the
    /// bridge polls it: an over-count, the safe direction. The result carries
    /// no bridges, so deriving it does not expand twice.
    #[must_use]
    pub fn with_bridge_rows(&self, runtime: Option<&BridgeRuntime>) -> EntityInventory {
        let mut out = self.clone();
        out.bridge_backends = self.bridge_backends();
        out.bridges.clear();
        if self.bridges.is_empty() {
            return out;
        }
        if let Some(rt) = runtime {
            for node in &rt.nodes {
                let ents: Vec<EntityDecl> = rt
                    .links
                    .iter()
                    .flat_map(|l| {
                        let mut v = Vec::new();
                        if l.from == *node {
                            v.push(EntityDecl::bare(
                                EntityKind::Subscription,
                                l.ros_type.clone(),
                                Some(l.topic.clone()),
                            ));
                        }
                        if l.to == *node {
                            v.push(EntityDecl::bare(
                                EntityKind::Publisher,
                                l.ros_type.clone(),
                                Some(l.to_topic.clone()),
                            ));
                        }
                        v
                    })
                    .collect();
                out.insert_bridge_row(&format!("bridge:{node}"), ents);
            }
            return out;
        }
        for b in &self.bridges {
            if b.topics.is_empty() {
                out.unresolved_bridges.push(b.name.clone());
                continue;
            }
            let side = |fwd: EntityKind, back: EntityKind| -> Vec<EntityDecl> {
                let mut v = Vec::new();
                for t in &b.topics {
                    v.push(EntityDecl::bare(fwd, None, Some(t.clone())));
                    if b.bidirectional {
                        v.push(EntityDecl::bare(back, None, Some(t.clone())));
                    }
                }
                v
            };
            out.insert_bridge_row(
                &format!("bridge:{}:from", b.name),
                side(EntityKind::Subscription, EntityKind::Publisher),
            );
            out.insert_bridge_row(
                &format!("bridge:{}:to", b.name),
                side(EntityKind::Publisher, EntityKind::Subscription),
            );
        }
        out
    }

    fn insert_bridge_row(&mut self, id: &str, ents: Vec<EntityDecl>) {
        self.insert(ComponentEntities {
            pkg: id.to_string(),
            component: id.to_string(),
            class: "nros_bridge".into(),
            declaration: if ents.is_empty() {
                Declaration::None
            } else {
                Declaration::Stated(ents)
            },
        });
    }

    /// Issue 1701 -- the per-image views of a shared runtime's inventory,
    /// `(source, view)`. Empty for a single image's.
    pub fn image_views(&self) -> &[(String, EntityInventory)] {
        &self.image_views
    }

    /// phase-412 -- combine a declaration-derived inventory with a
    /// model-derived one, PER COMPONENT and PER KIND, taking whichever source
    /// says more.
    ///
    /// Neither source is complete, which is why this is a max and not a choice
    /// -- the same rule, for the same reason, that
    /// `model_ingest::count_callbacks_with_metadata` applies one layer up:
    ///
    /// * The MODEL sees a timer only where a contract declares one (a
    ///   `contracts.node_paths` entry with no `input`, read by `from_model`).
    ///   A timer the code creates and the contract omits is invisible to it,
    ///   so a model-only `MAX_CBS` is short by every omitted timer, and short
    ///   halts the board.
    /// * The DECLARATION is hand-written. mrm_handler's said six subscriptions
    ///   where the code creates seven, and nothing compared the two; the model
    ///   gets its seven from an authored contract instead.
    ///
    /// Per KIND rather than per component total, because the two blind spots
    /// are in different kinds: taking a whole-component max would let the
    /// declaration's four timers hide the model's extra subscription, or the
    /// reverse. Per kind, each source can only ever raise the answer.
    ///
    /// UNION would double-count: both sources describe the same subscriptions,
    /// so adding them sizes every pool at twice the truth.
    ///
    /// The join key is the COMPONENT name -- `nano_ros_node_register(NAME ...)`
    /// on one side and the launch `exec` on the other, which RFC-0057 already
    /// requires to be the same string. A component in one source and not the
    /// other is carried through unchanged rather than dropped.
    #[must_use]
    pub fn merged_per_kind_max(&self, model: &EntityInventory) -> EntityInventory {
        use std::collections::BTreeMap;

        let model_rows: BTreeMap<&str, &ComponentEntities> = model
            .components
            .iter()
            .map(|c| (c.component.as_str(), c))
            .collect();

        let mut out = Self::new(format!("{} + {}", self.source, model.source));
        // Issue 1270 -- metadata carries no bringup features, so the model's
        // declaration is what survives; a union, never a max of two counts.
        out.infra = self.infra.union(model.infra);
        // Issue 1198 -- the sched task table is the model's alone (a probe sees no
        // `system.toml`), so this is a max for the same reason `infra` is a
        // union: whichever side saw the declaration is the one that knows.
        out.sched_tasks = self.sched_tasks.max(model.sched_tasks);
        // phase-496 W1 -- the monitor rows are the model's alone too; a probe
        // sees no contract. Per table, the larger of whichever side counted.
        out.monitor_rows = match (self.monitor_rows, model.monitor_rows) {
            (Some((r0, a0)), Some((r1, a1))) => Some((r0.max(r1), a0.max(a1))),
            (one, other) => one.or(other),
        };
        // Issue 3025 -- the launch tree's, so the model's alone too; per
        // package, the larger of whichever side counted.
        out.class_instances = match (&self.class_instances, &model.class_instances) {
            (Some(a), Some(b)) => {
                let mut m = a.clone();
                for (pkg, n) in b {
                    let e = m.entry(pkg.clone()).or_insert(0);
                    *e = (*e).max(*n);
                }
                Some(m)
            }
            (one, other) => one.clone().or_else(|| other.clone()),
        };
        // phase-462 W6b -- the model's alone as well; the heavier of the two
        // when both sides saw one.
        out.rx_task_budget = RxTaskBudget::larger(self.rx_task_budget, model.rx_task_budget);
        // phase-462 W6c -- the declarations behind it, as a union (one read
        // task drains both sides' subscribers), the tighter slack, and the
        // board fact from whichever side was handed one.
        out.rx_arrival = DeclaredArrivalCurve::union(&self.rx_arrival, &model.rx_arrival);
        out.tightest_sched_task = SchedTaskSlack::tighter(
            self.tightest_sched_task.clone(),
            model.tightest_sched_task.clone(),
        );
        out.rx_cost = self.rx_cost.or(model.rx_cost);
        // Issue 1694 -- the launch tree's own answer, from whichever side saw a
        // model (both, in a several-image fold).
        let launched: Option<std::collections::BTreeSet<String>> =
            match (&self.launched, &model.launched) {
                (Some(a), Some(b)) => Some(a.union(b).cloned().collect()),
                (one, other) => one.clone().or_else(|| other.clone()),
            };
        out.launched = launched.clone();
        // phase-517 W5 -- a contract on either side makes the composition a
        // contract's; otherwise a probe-stated side carries through.
        out.stated_by = self.stated_by.max(model.stated_by);
        // The declaration is the model side's; a probe side states none.
        out.declared_inventory = model
            .declared_inventory
            .clone()
            .or_else(|| self.declared_inventory.clone());
        // Issue 2650 -- the probe side's watch, folded with the other side's.
        out.param_prose = self.param_prose.fold(&model.param_prose);
        // Issue 2768 -- the probe side's record; only one side carries one.
        out.recorded_params = self
            .recorded_params
            .clone()
            .or_else(|| model.recorded_params.clone());
        // Issue 2964 -- the flag travels with the record it describes.
        out.recorded_params_whole = if self.recorded_params.is_some() {
            self.recorded_params_whole
        } else {
            model.recorded_params_whole
        };
        // Issue 2076 -- a bridge either side declared, once by name.
        out.bridges = union_bridges(&self.bridges, &model.bridges);
        out.bridge_backends = self
            .bridge_backends
            .union(&model.bridge_backends)
            .cloned()
            .collect();
        out.unresolved_bridges = self.unresolved_bridges.clone();
        for b in &model.unresolved_bridges {
            if !out.unresolved_bridges.contains(b) {
                out.unresolved_bridges.push(b.clone());
            }
        }
        // #7209 -- the launch pairing travels with the contract rows it
        // pairs, so a composition of an already-composed contract side (the
        // model roads floor the contract by the recorded sidecars first) can
        // still pair a registered executable with its launch node.
        out.node_launch = self.node_launch.clone();
        for l in &model.node_launch {
            if !out.node_launch.contains(l) {
                out.node_launch.push(l.clone());
            }
        }
        let mut seen: Vec<&str> = Vec::new();

        for decl_row in &self.components {
            // phase-517 W5 -- a probe-stated model keys its rows by NODE name and
            // records the registered component in `class`; a metadata row for
            // that component (register NAME = launch `exec`, which differs from
            // the node name whenever the launch file renames the node) says
            // nothing the probe row does not, so it is covered, not "launched and
            // undescribed". Only for a probe-stated side: every launched node of
            // it is described (all or nothing), so dropping the row drops no
            // instance.
            if model.stated_by == StatedBy::Probe
                && matches!(decl_row.declaration, Declaration::Absent)
                && !model_rows.contains_key(decl_row.component.as_str())
                && model
                    .components
                    .iter()
                    .any(|m| !m.class.is_empty() && m.class == decl_row.component)
            {
                continue;
            }
            // A registered component is named by its executable; the contract's
            // row by the node name the launch tree gives it. When the names
            // differ, the launch node that runs this executable from this
            // package is the pairing -- if exactly one does.
            let key: &str = match model.launch_node_for(decl_row, &model_rows) {
                LaunchPairing::Name(k) => k,
                // GitHub #7629 -- one executable under N launch names is N
                // instances (the ordinary ROS shape). Each instance's row is
                // its own node's contract row floored by the component's
                // declaration, keyed by the NODE name so the instances stay
                // apart and every pool counts all of them.
                LaunchPairing::Each(nodes) => {
                    for node in nodes {
                        let model_row = model_rows[node];
                        seen.push(node);
                        out.insert(merged_instance(
                            decl_row,
                            model_row,
                            &model_row.component,
                            &decl_row.component,
                        ));
                    }
                    continue;
                }
            };
            let Some(model_row) = model_rows.get(key) else {
                // Issue 1694 -- a component the launch tree STARTS and the
                // contract does not describe is NOT "not launched": it runs,
                // and the contract says nothing about what it creates. Its
                // declaration stands as it is -- a recorded row counts, and
                // `Absent` stays `Absent`, so [`Self::derive`] refuses and every
                // pool keeps the crate default (the worst case), never a zero.
                if launched
                    .as_ref()
                    .is_some_and(|l| l.contains(decl_row.component.as_str()))
                {
                    out.insert(decl_row.clone());
                    continue;
                }
                // Issue 1402 -- no model row means this image's LAUNCH TREE does
                // not instantiate the component. It is registered (it is in
                // `nros-metadata.json`, so it compiles in), but nothing starts
                // it, so it creates no entities and cannot make MAX_CBS short.
                //
                // Only `Absent` is reclassified. A component that STATED its
                // entities keeps that statement even when this image does not
                // run it -- the statement is a property of the component, not
                // of the image, and `derive` takes the max over what it finds.
                // Reclassifying a `Stated` row would silently drop a real
                // declaration, which is the opposite defect.
                //
                // Safe here and nowhere else: this function runs ONLY under
                // `if let Some(model_inv)`, so a model with wiring exists. An
                // image with no launch file never reaches this code and keeps
                // `Absent`, which still refuses.
                let mut row = decl_row.clone();
                if matches!(row.declaration, Declaration::Absent) {
                    row.declaration = Declaration::NotLaunched;
                }
                out.insert(row);
                continue;
            };
            seen.push(key);
            // GitHub #7699 -- a component the launch tree runs under another
            // node name is keyed by that NODE name, with the executable in
            // `class`, exactly as the several-instance arm above keys each
            // instance. Keyed by the executable, its row disagreed with every
            // file that names launch nodes (the priority plan's members, the
            // model), and a consumer joining the two lost the node.
            let (component, class) = if key == decl_row.component {
                (decl_row.component.as_str(), decl_row.class.as_str())
            } else {
                (model_row.component.as_str(), decl_row.component.as_str())
            };
            out.insert(merged_instance(decl_row, model_row, component, class));
        }

        for (name, row) in &model_rows {
            if !seen.contains(name) {
                out.insert((*row).clone());
            }
        }
        // phase-446 W4 -- parameter declarations exist only in the MODEL (a
        // metadata declaration has no way to state one), so the model's
        // answer stands whenever it has one.
        out.params = match &model.params {
            ParamDeclarations::Absent => self.params.clone(),
            p => p.clone(),
        };
        out
    }

    /// The contract row a registered component pairs with. Its own name when
    /// the contract has a row by that name; else the one launch node that runs
    /// its executable from its package; else its own name, which then finds
    /// no row. More than one such launch node is [`LaunchPairing::Each`].
    fn launch_node_for<'a>(
        &'a self,
        decl_row: &'a ComponentEntities,
        model_rows: &std::collections::BTreeMap<&str, &ComponentEntities>,
    ) -> LaunchPairing<'a> {
        let own = decl_row.component.as_str();
        if model_rows.contains_key(own) {
            return LaunchPairing::Name(own);
        }
        let mut via: Vec<&'a str> = self
            .node_launch
            .iter()
            .filter(|l| {
                l.exec == own
                    && l.pkg.as_deref().is_none_or(|p| p == decl_row.pkg)
                    && model_rows.contains_key(l.node.as_str())
            })
            .map(|l| l.node.as_str())
            .collect();
        via.sort_unstable();
        via.dedup();
        match via.as_slice() {
            [] => LaunchPairing::Name(own),
            [one] => LaunchPairing::Name(one),
            _ => LaunchPairing::Each(via),
        }
    }

    /// GitHub #7699 -- the launch node a row describes, when exactly one does:
    /// a launched row is keyed by its node name, and its `pkg` is either the
    /// node FQN (a model-only row) or the ament package the launch node runs
    /// from. `None` for a row no launch node runs (a registered component the
    /// image does not start) and for an inventory that saw no model.
    fn launch_of(&self, c: &ComponentEntities) -> Option<&NodeLaunch> {
        let mut hits = self.node_launch.iter().filter(|l| {
            l.node == c.component && (l.fqn == c.pkg || l.pkg.as_deref().is_none_or(|p| p == c.pkg))
        });
        let one = hits.next()?;
        hits.next().is_none().then_some(one)
    }

    /// phase-454 W12 -- this inventory with its component ROWS replaced.
    ///
    /// Everything that is not a row rides along: the source line, the
    /// infrastructure families, the sched task count and the parameter declarations.
    /// [`crate::contract_join`] needs exactly this -- it rewrites rows and
    /// changes nothing else -- and those four fields are private, deliberately,
    /// so that a caller cannot assemble an inventory that says one thing in its
    /// rows and another in its provenance.
    /// GitHub #7629 -- the rows of `pkg`'s registered component `component`:
    /// its own row when it has one, else every instance a launch tree started
    /// under another node name (each recorded with the component in `class`).
    #[must_use]
    pub fn instances_of(&self, pkg: &str, component: &str) -> Vec<&ComponentEntities> {
        let own: Vec<&ComponentEntities> = self
            .components
            .iter()
            .filter(|c| c.pkg == pkg && c.component == component)
            .collect();
        if !own.is_empty() {
            return own;
        }
        self.components
            .iter()
            .filter(|c| c.pkg == pkg && c.class == component)
            .collect()
    }

    #[must_use]
    pub fn with_components(&self, components: Vec<ComponentEntities>) -> Self {
        Self {
            components,
            ..self.clone()
        }
    }

    /// Record one component. A later record for the same `(pkg, component)`
    /// replaces the earlier one, so a configure that registers a component
    /// twice cannot double-count it.
    pub fn insert(&mut self, row: ComponentEntities) {
        match self
            .components
            .iter_mut()
            .find(|c| c.pkg == row.pkg && c.component == row.component)
        {
            Some(existing) => *existing = row,
            None => self.components.push(row),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    pub fn len(&self) -> usize {
        self.components.len()
    }

    /// Rows in emission order: sorted by `(pkg, component)`, so the artifact is
    /// byte-stable across runs and a write-if-changed keeps mtimes still.
    pub fn components(&self) -> Vec<&ComponentEntities> {
        let mut v: Vec<&ComponentEntities> = self.components.iter().collect();
        v.sort_by(|a, b| (&a.pkg, &a.component).cmp(&(&b.pkg, &b.component)));
        v
    }

    /// Compose the image's declarations into the knobs, or REFUSE.
    ///
    /// Refuses when the image has no components at all, and when ANY component
    /// stated nothing. Partial data never yields a number: an image whose
    /// fourth node has not been annotated would otherwise derive a total three
    /// nodes' worth short, and a short `MAX_CBS` is a failed entity creation on
    /// a board.
    pub fn derive(&self) -> Derivation {
        if self.image_views.is_empty() {
            return self.derive_single();
        }
        // Issue 1701 -- a SHARED runtime: the largest single image, knob by
        // knob. The union must still compose (its refusal names what no image
        // describes), and so must every image's own view.
        let union_refusal = {
            let mut union = self.clone();
            union.image_views.clear();
            match union.derive_single() {
                Derivation::Refused { reason } => Some(reason),
                Derivation::Derived(_) => None,
            }
        };
        if let Some(reason) = union_refusal {
            return Derivation::Refused { reason };
        }
        let mut per_image = Vec::with_capacity(self.image_views.len());
        for (src, view) in &self.image_views {
            match view.derive_single() {
                Derivation::Derived(k) => per_image.push(*k),
                Derivation::Refused { reason } => {
                    return Derivation::Refused {
                        reason: format!(
                            "image `{}` of this shared runtime: {reason}",
                            image_label(src)
                        ),
                    };
                }
            }
        }
        Derivation::Derived(Box::new(DerivedEntityKnobs::max_over(&per_image)))
    }

    /// Compose ONE image's declarations into the knobs, or REFUSE -- the
    /// derivation [`Self::derive`] runs per image of a shared runtime.
    fn derive_single(&self) -> Derivation {
        // Issue 2076 -- a bridge's runtime-created nodes and endpoints, as
        // synthetic rows, so every pool below counts them by the same rule as
        // a component's. Once: the expansion clears `bridges`.
        if !self.bridges.is_empty() {
            return self.with_bridge_rows(None).derive_single();
        }
        if !self.unresolved_bridges.is_empty() {
            return Derivation::Refused {
                reason: format!(
                    // issue 2076.
                    "the `[[bridge]]` {} forwards every topic the workspace declares, and the \
                     bringup's generated `nros-bridge.toml` -- which names them -- was not read \
                     here, so the nodes and endpoints the bridge creates are not known. Run \
                     `nros configure`, or name the bridge's `topics` in `system.toml`.",
                    self.unresolved_bridges.join(", ")
                ),
            };
        }
        // Issue 2871 -- unless the image stated that it creates nothing: then
        // empty is the answer, and every pool below derives zero demand (the
        // floors sit at the pools, see the comment on the demand below).
        if self.components.is_empty() && !self.stated_empty {
            return Derivation::Refused {
                reason: "no components were registered in this image, so there is nothing to \
                         compose. `nano_ros_node_register()` is what puts a component here."
                    .to_string(),
            };
        }

        // Issue 1402 -- `NotLaunched` is deliberately NOT in this filter. It is
        // the half of the old `Absent` that says "this image does not run it",
        // and refusing on it voided the sizing of every component the image DOES
        // run. `Absent` keeps its other half -- registered, launched, and
        // nobody said what it creates -- which is a real gap and still refuses.
        let undeclared: Vec<&ComponentEntities> = self
            .components()
            .into_iter()
            .filter(|c| matches!(c.declaration, Declaration::Absent))
            .collect();
        if !undeclared.is_empty() {
            let block = undeclared
                .iter()
                .map(|c| format!("    {}::{} ({})", c.pkg, c.component, c.class))
                .collect::<Vec<_>>()
                .join("\n");
            return Derivation::Refused {
                reason: format!(
                    // issue 1033 -- this used to say "Add `ENTITIES ...` to each
                    // `nano_ros_node_register()`", which phase-412 turned into a
                    // FATAL_ERROR: the one remedy the refusal named was the one
                    // thing the caller could not do. A diagnostic that survives the
                    // mechanism it describes aims the next reader at a wall, and
                    // this one did it for every standalone image in the tree.
                    // issue 1033.
                    "{} of {} components in this image declare no entities:\n{block}\n\
                     Deriving over only the components that did would publish a slot count \
                     smaller than the image needs, and a short NROS_EXECUTOR_MAX_CBS fails \
                     entity creation at boot. State what each component creates in the \
                     contract sidecar beside the launch file that runs it \
                     (<bringup>/launch/<stem>.contract.yaml), which reaches this through the \
                     SystemModel. An image that runs from no launch file -- a standalone \
                     Zephyr application, say -- reaches no contract, so it keeps its \
                     CONFIGURED pool knobs and must state the ones its RMW session sizes \
.",
                    undeclared.len(),
                    self.components.len()
                ),
            };
        }

        let mut per_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
        for k in ALL_ENTITY_KINDS {
            per_kind.insert(k.tag(), 0);
        }
        let mut per_component = Vec::new();
        let mut max_cbs = 0usize;
        let mut heavy_slots = 0usize;
        let mut entity_total = 0usize;
        // Issue 1130 -- per COMPONENT, per KIND, over the five kinds a cell
        // registers. Counted in this loop, beside the per-kind totals, so the
        // cell bound and every other knob read one pass over one declaration.
        let mut max_cell_entities = 0usize;
        // Issue 1378 -- the rows the transient-local cache-queryable rule reads.
        // Collected rather than counted inline, because the rule is
        // `nros_sizing_descriptor`'s and this loop must not restate it.
        let mut tl_decls: Vec<EntityDecl> = Vec::new();
        // GitHub #7437 -- service clients declared with a reply callback, or
        // the first row that cannot say (refused: no probe observed it).
        let mut async_clients = 0usize;
        let mut async_unknown: Option<String> = None;
        // The second publisher each companion-carried publisher opens (see
        // `EntityDecl::companion_overhead`).
        let mut companion_publishers = 0usize;
        for c in self.components() {
            let mut slots = 0usize;
            let mut count = 0usize;
            let mut cell: BTreeMap<&'static str, usize> = BTreeMap::new();
            // GitHub #7032 -- the code's rows; the runtime's are the families'.
            for e in c.declaration.code_entities() {
                // GitHub #7030 -- a row the contract says is created `count`
                // times is `count` entities: each holds its own slot.
                let k = e.instances();
                *per_kind.entry(e.kind.tag()).or_insert(0) += k;
                slots += e.kind.callback_slots() * k;
                if matches!(e.kind, EntityKind::ActionClient | EntityKind::ActionServer) {
                    heavy_slots += e.kind.callback_slots() * k;
                }
                if matches!(
                    e.kind,
                    EntityKind::Publisher
                        | EntityKind::ServiceServer
                        | EntityKind::ServiceClient
                        | EntityKind::ActionClient
                        | EntityKind::ActionServer
                ) {
                    *cell.entry(e.kind.tag()).or_insert(0) += k;
                }
                count += k;
                if e.kind == EntityKind::Publisher && e.companion_overhead.is_some() {
                    companion_publishers += k;
                }
                if e.kind == EntityKind::ServiceClient {
                    match e.probe {
                        Some(p) if p.reply_callback => async_clients += k,
                        Some(_) => {}
                        None => {
                            async_unknown.get_or_insert_with(|| {
                                format!(
                                    "service client `{}` of component `{}` was not observed by \
                                     the metadata probe, so whether it has a reply callback (and \
                                     a request buffer) is not known; every service client is \
                                     counted",
                                    e.name.as_deref().unwrap_or("?"),
                                    c.component
                                )
                            });
                        }
                    }
                }
                tl_decls.extend(std::iter::repeat_n(e, k).cloned());
            }
            max_cell_entities = max_cell_entities.max(cell.values().copied().max().unwrap_or(0));
            max_cbs += slots;
            entity_total += count;
            per_component.push((c.pkg.clone(), c.component.clone(), count, slots));
        }

        // phase-412 W1. A declared action is ONE entity that costs SEVERAL
        // session slots, so the session pools are the per-kind count PLUS the
        // multipliers held beside the calls that decide them. Reading the raw
        // count would size every action-carrying image short.
        // These three numbers are the image's DEMAND, and they are published
        // unfloored -- a declaration with no subscriptions demands 0. Issue
        // 1015 floored them HERE first, and that was the wrong layer: whether
        // zero is a legal pool size is a property of the CONSUMER's storage,
        // not of the count, and this one derivation feeds two consumers that
        // answer it differently.
        //
        //   zenoh   `queryable_entry_t queryables[ZPICO_MAX_QUERYABLES]` and
        //           its two siblings are fixed C arrays, and a derived 0 gave
        //           a board that transmitted NOTHING in 15 s -- no panic, no
        //           log, core in WFI (issue 1015, measured on the reference
        //           island). Those knobs carry a floor of ONE, applied where
        //           they are named: [`c_array_pool_floor`] on the cargo lane
        //           and `_nros_c_array_pool_floor` in `nros_cargo_build.cmake`
        //           for the CMake one, with `#if ... < 1 / #error` beside the
        //           arrays in `zpico.c` as the backstop that binds a producer
        //           neither of those reaches.
        //
        //   xrce    the same derived numbers reach `NROS_XRCE_MAX_SUBSCRIBERS`
        //           and `NROS_XRCE_MAX_SERVICE_SERVERS`, where ZERO IS THE
        //           ANSWER and is worth 33,296 and 4,384 bytes of heap per
        //           slot (issue 1033, measured from the zephyr cpp listener's
        //           DWARF). Its `build.rs` lowered those minima from 1 to 0 on
        //           purpose; a floor here silently defeated that the day
        //           before it landed, and no gate could see it, because the
        //           number was derived correctly and delivered faithfully.
        //
        // So: demand here, floors at the pools. `check-c-array-pool-floors`
        // holds both ends together.
        let n = |tag: &str| per_kind.get(tag).copied().unwrap_or(0);
        // phase-556 W11 -- the runtime's `/clock` subscription, reserved once
        // per executor whenever `sim_time` is on. An EXECUTOR subscription, so
        // unlike the other runtime families it claims a callback slot too.
        let infra_subscribers = self.infra.subscribers();
        max_cbs += infra_subscribers * EntityKind::Subscription.callback_slots();
        let max_subscribers = n(EntityKind::Subscription.tag())
            + n(EntityKind::ActionClient.tag()) * ACTION_CLIENT_SUBSCRIPTIONS
            + infra_subscribers;
        // Issue 1270 -- plus the servers the runtime creates for the families
        // the bringup declares: six per node for `param_services`, five once
        // for `lifecycle`. Not a guess: the bringup states the feature, and
        // the multipliers are held to the creation calls by
        // check-infra-queryable-counts.
        //
        // #7235 -- counted over the components this image STARTS, when its
        // launch tree names them. A `NotLaunched` row is then registered (it
        // links in) but nothing creates its node, so it takes no node slot and
        // no per-node server; counting it stated a node table twice the census
        // for an image registering four components and launching two. A model
        // whose launch tree names no node says nothing about which registered
        // component runs, so every one still counts (the safe direction).
        let launch_named = self.launched.as_ref().is_some_and(|l| !l.is_empty());
        let components = self
            .components
            .iter()
            .filter(|c| !(launch_named && matches!(c.declaration, Declaration::NotLaunched)))
            .count();
        let infra_queryables = self.infra.queryables(components);
        // phase-554 W4 -- the servers the runtime creates, of which the
        // lifecycle ones beyond the first per machine share their node's
        // queryable: still a liveliness token each, but no queryable slot.
        let infra_servers = self.infra.servers(components);
        let attached_servers = infra_servers - infra_queryables;
        // Issue 1587 -- the lifecycle family is a publisher too. REP-2002's
        // communication interface is the five services AND
        // `~/transition_event`, and `register_lifecycle_services` creates it.
        // VOLATILE (measured against upstream), so it lands here and in the
        // liveliness pool below, and NOT in `tl_queryables`.
        //
        // Issue 2956 -- all three runtime writers (`~/transition_event`,
        // `/parameter_events`, `/rosout`) are created ON DEMAND and publish
        // through `Session::publish_on_demand`. On zenoh, the one backend
        // whose publisher table this knob sizes, such a writer holds no
        // zenoh publisher, so it claims NO publisher slot -- only its
        // liveliness token, which stays in the liveliness pool below.
        let infra_publishers = self.infra.publishers(components);
        // Issue 1676 -- and a CONTRACTED image's `/diagnostics` reporter: one
        // publisher per executor that installs a non-empty monitor table
        // (`nros::contract::DiagSink`, armed by `install_contract_monitors` and
        // `nros_cpp_install_monitors`). Measured: a native Rust talker with one
        // `min_rate_hz` row derived ONE publisher slot, the reporter took it
        // at install, and the talker's own `/chatter` then failed
        // `PublisherCreationFailed`. VOLATILE (`QoSProfile::default()`), so it
        // lands here and in the liveliness pool, not in `tl_queryables`.
        let contract_reporters = self.contract_reporters();
        // A publisher carried as E2E companion frames is two session
        // publishers: the topic's and the companion topic's, which the
        // backend opens beside it. Counted here, so the liveliness pool below
        // (one token per publisher) gets it too.
        let max_publishers = n(EntityKind::Publisher.tag())
            + n(EntityKind::ActionServer.tag()) * ACTION_SERVER_PUBLISHERS
            + companion_publishers
            + contract_reporters;
        let param_service_nodes = self.infra.param_nodes(components);
        let lifecycle_machines = self.infra.lifecycle_machines();
        // Issue 1378 -- plus one cache queryable per TRANSIENT_LOCAL publisher.
        // Such a publisher retains its last sample and declares a queryable on
        // `<keyexpr>/@adv/pub/<zid>/<eid>/_` so a late joiner's history query
        // can reach it, exactly as a service server declares one for requests.
        // An action server owes one whatever it declares: `nros-node` creates
        // its `<action>/_action/status` publisher with
        // `rcl_action_qos_profile_status_default`, which is TRANSIENT_LOCAL, and
        // no contract mentions that topic. Counting the three action SERVICES
        // and not the fourth queryable is what left `ZPICO_MAX_QUERYABLES` one
        // short on every declared action image (issue 1378, measured on
        // `examples/qemu-armv7a-nuttx/c/action-server`).
        //
        // Issue 1572 -- a REFUSAL contributes the WORST CASE, never zero.
        // Zero was the unsafe direction: the refusal is about a publisher whose
        // durability nobody stated, and if it is latched it needs the slot the
        // zero withheld -- `Full` at boot, code -3. RFC-0100 D6: worst case when
        // refused, and the reason is still published beside the number.
        let tl_publishers =
            crate::sizing_descriptor::transient_local_publishers_from_decls(&tl_decls);
        let tl_queryables =
            crate::sizing_descriptor::transient_local_publishers_bound_from_decls(&tl_decls)
                .unwrap_or(0);
        let max_queryables = n(EntityKind::ServiceServer.tag())
            + n(EntityKind::ActionServer.tag()) * ACTION_SERVER_QUERYABLES
            + tl_queryables
            + infra_queryables;
        // RFC-0128 D8 (phase-554 W3 slice B) -- the `/diagnostics` reporter
        // and the lifecycle family live on DECLARED nodes now: the reporter
        // opens on the primary node when it registers
        // (`Executor::open_on_primary_node`), and a generated entry registers
        // each lifecycle machine on its own component's node. So neither
        // claims a node-table slot of its own any more. Issues 1676 and 1740
        // held one spare slot for "the session's own name", which both used
        // to land on; it is dropped. An image with NO component still needs
        // one slot for the configured name its reporter or lifecycle family
        // is announced under, so the floor is one, not a sum.
        let own_name = usize::from(contract_reporters > 0 || self.infra.lifecycle);
        let max_nodes = components.max(own_name);
        // Issue 1198 -- slot 0 is RESERVED for the default Fifo context
        // (`create_sched_context` searches `1..MAX_SC`), so the demand is one
        // plus whatever the schedule creates. See `DerivedEntityKnobs::max_sc`
        // for why the second term is the larger of the authored sched task count and
        // the node count rather than the sched task count alone.
        let max_sc = 1 + self.executor_bound().max(max_nodes);
        // phase-496 W1 -- the two monitor tables, straight from the counts.
        let max_monitors = self.monitor_rows.map(|(rows, _)| rows);
        let max_age_monitors = self.monitor_rows.map(|(_, ages)| ages);
        // phase-462 W6b -- the read-task budget, straight from the contract;
        // W6c -- with the board's per-frame cost when a road stated one.
        let rx_task_budget = self.rx_task_budget();

        // phase-412 W2 -- the liveliness pool. Terms and their call sites are
        // on the field; every one is a count this derivation already made.
        let service_clients = n(EntityKind::ServiceClient.tag())
            + n(EntityKind::ActionClient.tag()) * ACTION_CLIENT_SERVICE_CLIENTS;
        // RFC-0128 D8 -- the named nodes are the node table's: the reporter
        // and the lifecycle family announce under a component's node (or,
        // with no component, the one configured name `max_nodes` floors at),
        // so neither adds a node token of its own. A node TABLE slot is still
        // not a liveliness TOKEN in general (the table is keyed by
        // `claim_node_slot`, the tokens by `ensure_node_liveliness`); they
        // agree here because both count the same names.
        let named_nodes = max_nodes;
        let node_tokens = named_nodes.max(param_service_nodes) + PRIMARY_NODE_LIVELINESS_TOKENS;
        // Issue 1713 -- the TL cache queryables declare no token (see the
        // field), so they are taken back out of the queryable term here.
        let max_liveliness = node_tokens
            + max_publishers
            + infra_publishers
            + max_subscribers
            + (max_queryables - tl_queryables)
            + attached_servers
            + service_clients;

        // Issue 1549 -- same-session queries. The queriers are exactly the
        // clients the liveliness term above counts; the queryables are the
        // application's (the table minus the runtime's own servers and the
        // transient-local cache queryables, which no in-image client calls).
        let local_query_clients = service_clients;
        let local_query_servers = n(EntityKind::ServiceServer.tag())
            + n(EntityKind::ActionServer.tag()) * ACTION_SERVER_QUERYABLES;
        let local_queryable = local_query_clients > 0 && local_query_servers > 0;
        // Issue 1713 -- the application's entities' tokens, which is
        // `max_liveliness` without the node tokens and the runtime's own
        // servers and publisher. Spelled as that difference's terms, not as a
        // subtraction, so a term added to one side cannot silently land in
        // the other.
        let entity_liveliness_tokens = max_publishers
            + (max_subscribers - infra_subscribers)
            + local_query_servers
            + local_query_clients;
        debug_assert_eq!(
            max_liveliness,
            entity_liveliness_tokens
                + node_tokens
                + infra_servers
                + infra_publishers
                + infra_subscribers,
            "the application half plus the node tokens and the runtime's entities \
             must be the whole pool"
        );

        // phase-478 D3 -- the same sums, as terms. Each mirrors its `let`
        // above term for term; `compositions_sum_to_their_knobs` holds the
        // totals equal to the knobs.
        let compositions = vec![
            Composition {
                knob: "MAX_SUBSCRIBERS",
                terms: vec![
                    ("subscriptions", n(EntityKind::Subscription.tag())),
                    (
                        "action-client feedback subscriptions",
                        n(EntityKind::ActionClient.tag()) * ACTION_CLIENT_SUBSCRIPTIONS,
                    ),
                    ("runtime subscriptions", infra_subscribers),
                ],
            },
            Composition {
                knob: "MAX_PUBLISHERS",
                terms: vec![
                    ("publishers", n(EntityKind::Publisher.tag())),
                    (
                        "action-server publishers",
                        n(EntityKind::ActionServer.tag()) * ACTION_SERVER_PUBLISHERS,
                    ),
                    ("contract reporters", contract_reporters),
                ],
            },
            Composition {
                knob: "MAX_QUERYABLES",
                terms: vec![
                    ("service servers", n(EntityKind::ServiceServer.tag())),
                    (
                        "action-server queryables",
                        n(EntityKind::ActionServer.tag()) * ACTION_SERVER_QUERYABLES,
                    ),
                    ("transient-local cache queryables", tl_queryables),
                    ("runtime servers", infra_queryables),
                ],
            },
            Composition {
                knob: "MAX_LIVELINESS",
                terms: vec![
                    ("node tokens", node_tokens),
                    ("publishers", max_publishers),
                    ("runtime on-demand publishers", infra_publishers),
                    ("subscribers", max_subscribers),
                    ("queryables", max_queryables - tl_queryables),
                    ("lifecycle servers sharing a queryable", attached_servers),
                    ("service clients", service_clients),
                ],
            },
        ];

        Derivation::Derived(Box::new(DerivedEntityKnobs {
            max_cbs,
            heavy_slots,
            entity_total,
            max_subscribers,
            max_publishers,
            max_queryables,
            infra_queryables,
            param_service_nodes,
            lifecycle_machines,
            max_nodes,
            max_liveliness,
            entity_liveliness_tokens,
            local_query_clients,
            local_query_servers,
            local_queryable,
            max_cell_entities,
            max_sc,
            max_monitors,
            max_age_monitors,
            rx_task_budget,
            tl_publishers,
            tl_slots: tl_queryables,
            async_service_clients: match async_unknown {
                Some(why) => nros_sizing_descriptor::Fact::Refused(why),
                None => nros_sizing_descriptor::Fact::Stated(async_clients),
            },
            per_kind,
            per_component,
            class_instances: self.class_instances.clone(),
            compositions,
        }))
    }

    /// The types this image receives THROUGH THE TOPIC PAYLOAD POOLS -- the
    /// join key for the zenoh payload classes (phase-403 step 1).
    ///
    /// Filters the declaration to [`EntityKind::receives_topic_sample`], which
    /// is subscriptions, and counts one per ENTITY.
    pub fn subscribed_types(&self) -> ReceivedTypes {
        self.types_received_by(EntityKind::receives_topic_sample, "subscribed")
    }

    /// Every type this image receives, over every receiving kind
    /// ([`EntityKind::receives`]).
    ///
    /// WIDER than [`Self::subscribed_types`] and published beside it because
    /// the two consumers differ: the payload classes size a pool only
    /// subscriptions allocate from, while the executor ARENA charges a receive
    /// buffer for a service server, a service client and both action roles as
    /// well. Emitting only the narrow set would leave the arena's derivation
    /// (step 3) to re-derive it, and a second derivation is how two green
    /// tools come to disagree.
    pub fn received_types(&self) -> ReceivedTypes {
        self.types_received_by(EntityKind::receives, "received")
    }

    /// phase-461 W3 -- the REQUEST types this image's user service endpoints
    /// carry, under the spelling codegen prices them with.
    ///
    /// A service row's declared type is the INTERFACE (`pkg/srv/Name`), and no
    /// such type ever crosses a wire. What a server's inbox slot has to hold is
    /// `pkg/srv/Name_Request`, which is the name
    /// `rosidl_codegen::service_request_type` gives it and the name the bound
    /// inventory has carried since W3 priced services at all. Published as its
    /// own view rather than filtered out of [`Self::received_types`] because
    /// that set is keyed on the interface and the join needs the wire type --
    /// and because the two FAMILIES are priced apart (the action family has its
    /// own view below, and its own inbox since W1).
    pub fn service_request_types(&self) -> ReceivedTypes {
        self.wire_request_types(
            |k| matches!(k, EntityKind::ServiceServer | EntityKind::ServiceClient),
            |t| vec![rosidl_codegen::service_request_type(t)],
            "service request",
        )
    }

    /// phase-461 W3 -- [`Self::service_request_types`] for the ACTION family.
    ///
    /// An action server is three queryables, and phase-457 W1 (issue 1506)
    /// publishes all THREE of their request types rather than SendGoal's alone.
    /// The three draw slots from ONE ring, so the slot must hold the largest of
    /// them — and `action_msgs/srv/CancelGoal_Request` carries a whole
    /// `GoalInfo`, 44 bytes rx against SendGoal's 36 on the in-tree Fibonacci.
    /// A goal smaller than a `GoalInfo` is the ordinary case, so naming SendGoal
    /// alone under-sized the ring on most actions; the carrier takes the maximum
    /// over the list, so widening the list is the whole fix.
    /// `rosidl_codegen::action_received_types` names the three.
    pub fn action_request_types(&self) -> ReceivedTypes {
        self.wire_request_types(
            |k| matches!(k, EntityKind::ActionServer | EntityKind::ActionClient),
            |t| rosidl_codegen::action_received_types(t).to_vec(),
            "action request",
        )
    }

    /// The one implementation behind the two views above: the same composition
    /// rule and the same two refusals as [`Self::types_received_by`], with the
    /// declared interface name mapped to the wire types before they are counted.
    ///
    /// `wire` fans ONE interface out to the types its endpoints receive —
    /// one for a service, three for an action (phase-457 W1). Each carries the
    /// interface's own count, because an action server registers one queryable
    /// per request type, not three on one.
    fn wire_request_types(
        &self,
        matches: fn(EntityKind) -> bool,
        wire: fn(&str) -> Vec<String>,
        what: &str,
    ) -> ReceivedTypes {
        match self.types_received_by(matches, what) {
            ReceivedTypes::Refused { reason } => ReceivedTypes::Refused { reason },
            ReceivedTypes::Resolved(v) => {
                let mut counts: BTreeMap<String, usize> = BTreeMap::new();
                for (t, n) in v {
                    for w in wire(&t) {
                        *counts.entry(w).or_insert(0) += n;
                    }
                }
                ReceivedTypes::Resolved(counts.into_iter().collect())
            }
        }
    }

    /// The one implementation behind the two views above.
    ///
    /// REFUSES in two cases, and both are "the answer would be short":
    ///
    /// 1. The image's own composition refused -- some component declared no
    ///    `ENTITIES` at all. Its subscriptions are then unknown, and a set
    ///    composed over the components that DID answer is a subset of what the
    ///    image receives.
    /// 2. A matching entity carries no `type_name`. A count needs no type and
    ///    `MAX_CBS` derives happily without one, but a SIZE does: an untyped
    ///    receiving entity is a payload of unknown size, and pricing the rest
    ///    would publish a maximum a real sample can exceed.
    fn types_received_by(&self, matches: fn(EntityKind) -> bool, what: &str) -> ReceivedTypes {
        if let Derivation::Refused { reason } = self.derive() {
            return ReceivedTypes::Refused {
                reason: format!(
                    "the entity inventory itself did not compose, so the {what} type set would \
                     be a subset of what this image receives:\n{reason}"
                ),
            };
        }

        let mut untyped: Vec<String> = Vec::new();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for c in self.components() {
            for e in c.declaration.entities() {
                if !matches(e.kind) {
                    continue;
                }
                match &e.type_name {
                    // GitHub #7030 -- one per entity, and a row the contract
                    // says is created `count` times is `count` entities.
                    // GitHub #7556 -- a sample that arrives wrapped is
                    // counted under its type plus the wrapper, so the join
                    // prices the bytes actually received.
                    Some(t) => {
                        let key = match e.companion_overhead {
                            Some(k) => received_type_key(t, k),
                            None => t.clone(),
                        };
                        *counts.entry(key).or_insert(0) += e.instances()
                    }
                    None => untyped.push(format!(
                        "    {}::{} declares a `{}`{} with no type",
                        c.pkg,
                        c.component,
                        e.kind.tag(),
                        match e.topic() {
                            Some(n) => format!(" on `{n}`"),
                            None => String::new(),
                        }
                    )),
                }
            }
        }

        if !untyped.is_empty() {
            untyped.dedup();
            return ReceivedTypes::Refused {
                reason: format!(
                    "{} receiving entities state no type, so the size of what they receive is \
                     unknown:\n{}\nA count does not need the type and NROS_EXECUTOR_MAX_CBS still \
                     derives; a payload SIZE does. Name the type where the endpoint is \
                     declared: in the contract sidecar beside the launch file that runs this \
                     component (<bringup>/launch/<stem>.contract.yaml), or, for a standalone \
                     leaf, as `<kind>:<pkg>/msg/<Name>[:<name>]` in its `system.toml` \
                     `[[component]] entities`.",
                    untyped.len(),
                    untyped.join("\n")
                ),
            };
        }

        ReceivedTypes::Resolved(counts.into_iter().collect())
    }

    /// Every declared QoS history depth in this image (phase-403 step 2).
    ///
    /// REFUSES on exactly one condition -- the image's own composition refused,
    /// because some component declared no `ENTITIES` at all. Its endpoints are
    /// then unknown, so a depth table composed over the components that DID
    /// answer would be missing rows that a compile-time check would then read
    /// as "nobody declared this topic" and let through.
    ///
    /// It does NOT refuse on a missing depth. An endpoint that states none is
    /// counted in `undeclared` and is simply absent from the table: that image
    /// has not opted in, which is not an error. The arena (step 3) refuses on a
    /// non-zero `undeclared` the way W8 refuses on an unbounded type; the
    /// compile-time check sees no row and asserts nothing.
    ///
    /// # …and it DOES refuse on `history = keep_all` (phase-454 W3, RFC-0100 D6)
    ///
    /// This is the one live defect behind that wave, and it is the only trigger
    /// in the whole sizing model that could ship a buffer that is too SMALL
    /// rather than too large.
    ///
    /// `KEEP_LAST(n)` bounds a queue at `n` samples. `KEEP_ALL` bounds it at
    /// nothing -- DDS keeps every sample the resource limits allow, and no
    /// number in a contract says how many that is. A `keep_all` endpoint that
    /// also states `depth: 1` was priced at 1 here: the depth reached the table,
    /// the history did not, and the arena budgeted one sample for a queue with
    /// no bound. That is a silent UNDER-size, and it lands as
    /// `NodeError::BufferTooSmall` at a registration the arena oracle passed.
    ///
    /// So the DEPTH-derived facts refuse, and they refuse whether or not a depth
    /// was stated beside the `keep_all` -- a stated depth is not a cap on a
    /// KEEP_ALL queue, it is a number that has stopped meaning what it says.
    ///
    /// The refusal is PER FACT and stops here. A `keep_all` subscription says
    /// nothing about Cyclone's type table, about the entity counts, or about the
    /// parameter store, and D6 forbids degrading them: *"a `keep_all`
    /// subscription says nothing about Cyclone's type table, and a global
    /// refusal would degrade it anyway."* [`EntityInventory::declared_qos`] keeps
    /// resolving too, including the `keep_all` row itself -- the statement is
    /// well declared, it is only the DEPTH arithmetic that has no answer.
    ///
    /// And it does not fall back to a number. RFC-0100 D6: a refused fact never
    /// silently widens its basis, because *"that publishes the wrong row while
    /// every status still reads 'derived', which is the shape that looks like it
    /// worked."*
    pub fn declared_depths(&self) -> DeclaredDepths {
        if let Derivation::Refused { reason } = self.derive() {
            return DeclaredDepths::Refused {
                reason: format!(
                    "the entity inventory itself did not compose, so the declared-depth table \
                     would be missing whole components -- and a missing row reads as \"nobody \
                     declared this endpoint\", which is the one thing the table must never \
                     say wrongly:\n{reason}"
                ),
            };
        }

        // phase-454 W3 -- KEEP_ALL first, because every number below it would be
        // an answer to a question that has none. Named endpoints, not a count: a
        // refusal a user cannot act on is a refusal they work around.
        let keep_all: Vec<String> = self
            .components()
            .iter()
            .flat_map(|c| {
                c.declaration
                    .entities()
                    .iter()
                    .filter(|e| e.history == Some(QoSHistoryPolicy::KeepAll))
                    .map(move |e| {
                        format!(
                            "    {}::{} declares a `{}` on `{}`{}",
                            c.pkg,
                            c.component,
                            e.kind.tag(),
                            e.topic().unwrap_or("<unnamed>"),
                            match e.depth {
                                Some(d) => format!(" with `depth: {d}` beside it"),
                                None => String::new(),
                            }
                        )
                    })
            })
            .collect();
        if !keep_all.is_empty() {
            return DeclaredDepths::Refused {
                reason: format!(
                    "{} endpoint(s) declare `history: keep_all`, which has NO STATIC BOUND -- \
                     KEEP_ALL keeps every sample the resource limits allow, and no number in a \
                     contract says how many that is:\n{}\nA depth stated beside KEEP_ALL is not \
                     a cap on the queue, so pricing from it would UNDER-size the buffer and ship \
                     `BufferTooSmall` at a registration this table had passed. Declare \
                     `history: keep_last` with the `depth:` you mean, which is the pair every \
                     size consumer here can derive from.",
                    keep_all.len(),
                    keep_all.join("\n")
                ),
            };
        }

        let mut rows: Vec<DeclaredDepth> = Vec::new();
        let mut undeclared = 0usize;
        let mut undeclared_subscriptions = 0usize;
        let mut undeclared_publishers = 0usize;
        for c in self.components() {
            // GitHub #7030 -- a row per endpoint, as the probe road has one.
            for e in each_instance(c.declaration.entities()) {
                if !e.kind.carries_qos_depth() {
                    continue;
                }
                // phase-454 W8 -- RFC-0049's ladder, in order. A STATED depth
                // is taken first and nothing below it runs; only where nobody
                // stated one does the rate derivation get a turn, and only for
                // an endpoint that declared `buffer: queue`. Every other
                // endpoint takes the `None` arm exactly as it did before this
                // wave, which is what makes an image with no queue endpoint
                // byte-identical (`depth_default` returns `NotAQueue` for a
                // `latest` endpoint and for one that stated no discipline).
                //
                // `keep_all` never reaches here: the refusal above returns
                // first, for the whole table. That ordering is the W3 contract
                // this wave has to honour -- a KEEP_ALL queue has no static
                // bound, and deriving a number for one would be the same
                // UNDER-size W3 refuses, arrived at by arithmetic instead of by
                // believing a stated depth.
                let resolved = match e.depth {
                    Some(depth) => Some((depth, DepthSource::Stated)),
                    None => depth_default(e.buffer, None, e.publish_rate, e.drain_rate)
                        .ok()
                        .map(|depth| (depth, DepthSource::DerivedFromRates)),
                };
                match (resolved, &e.type_name, e.topic()) {
                    (Some((depth, source)), Some(t), Some(n)) => rows.push(DeclaredDepth {
                        kind: e.kind,
                        type_name: t.clone(),
                        topic: n.to_string(),
                        depth,
                        source,
                    }),
                    // A depth with no type or no topic cannot be JOINED to
                    // anything -- the table is keyed `(type, topic)` and the
                    // arena charges a buffer per typed endpoint. It counts as
                    // undeclared rather than being dropped silently, so the
                    // count stays the honest "endpoints this image cannot size".
                    (Some(_), _, _) | (None, _, _) => {
                        undeclared += 1;
                        match e.kind {
                            EntityKind::Subscription => undeclared_subscriptions += 1,
                            EntityKind::Publisher => undeclared_publishers += 1,
                            _ => {}
                        }
                    }
                }
            }
        }
        // Sorted by `(kind, type, topic)`, not by `(type, topic)`: a publisher
        // and a subscription on ONE topic are now two rows that agree on both
        // of the old keys, so the old ordering left their relative position to
        // the sort's stability and the component iteration order -- which is a
        // byte-unstable artifact for the two consumers that split the table by
        // kind. The kind leads so each consumer's slice is contiguous.
        rows.sort_by(|a, b| {
            (a.kind.tag(), &a.type_name, &a.topic).cmp(&(b.kind.tag(), &b.type_name, &b.topic))
        });
        DeclaredDepths::Resolved {
            rows,
            undeclared,
            undeclared_subscriptions,
            undeclared_publishers,
        }
    }

    /// Every endpoint's queue-depth default, DERIVED OR NOT -- phase-454 W8.
    ///
    /// Sibling of [`Self::declared_depths`] and deliberately not folded into
    /// it, for the reason [`Self::declared_qos`] is separate: this view's
    /// population is different. The depth table carries the endpoints that HAVE
    /// a depth; this one carries the endpoints that could have been defaulted
    /// and says, for each, what happened -- which is the only place an author
    /// can read WHY an endpoint got no default.
    ///
    /// That "why" is the whole of RFC-0100 D9's acceptance 3. Where either rate
    /// is absent there is no default, and the absence has to be VISIBLE: a
    /// derivation that silently declines is indistinguishable from one that was
    /// never asked, which is the shape this campaign keeps paying for.
    ///
    /// Restricted to SUBSCRIPTIONS. `buffer:` is defined only on a subscriber
    /// endpoint (`parse_buffer` in the manifest is a parse-time error anywhere
    /// else), and a publisher has no queue a timer drains.
    pub fn queue_depth_defaults(&self) -> Vec<QueueDepthDefault> {
        let mut out = Vec::new();
        for c in self.components() {
            for e in c.declaration.entities() {
                if e.kind != EntityKind::Subscription {
                    continue;
                }
                let Some(topic) = e.topic() else {
                    continue;
                };
                out.push(QueueDepthDefault {
                    topic: topic.to_string(),
                    type_name: e.type_name.clone(),
                    buffer: e.buffer,
                    stated_depth: e.depth,
                    publish_rate: e.publish_rate,
                    drain_rate: e.drain_rate,
                    outcome: depth_default(e.buffer, e.depth, e.publish_rate, e.drain_rate),
                });
            }
        }
        out.sort_by(|a, b| a.topic.cmp(&b.topic));
        out
    }

    /// The two `buffer:` diagnostics -- phase-454 W8, RFC-0100 D9.
    ///
    /// WARNINGS, never errors. See [`BufferDiagnostic`]: both shapes are legal
    /// and a legitimate image can want either, so this returns prose for a
    /// caller to print and has no error channel at all. Making either fatal
    /// would be the build deciding an application question.
    ///
    /// Empty for every image that states no `buffer:` -- which is every image
    /// in this tree today: the key now travels (issue 1339), and no shipping
    /// contract writes one. That is why nothing in the warning stream moves and
    /// why the byte-identical proof holds -- it rests on what the contracts say
    /// now, not on what the schema could carry.
    pub fn buffer_diagnostics(&self) -> Vec<BufferDiagnostic> {
        let mut out = Vec::new();
        for c in self.components() {
            for e in c.declaration.entities() {
                if !e.kind.carries_qos_depth() {
                    continue;
                }
                let Some(topic) = e.topic() else {
                    continue;
                };
                if let Some(d) = diagnose(e.kind.tag(), topic, e.buffer, e.depth) {
                    out.push(d);
                }
            }
        }
        out
    }

    /// The other three QoS policies -- phase-454 W3, issue 1256.
    ///
    /// Sibling of [`Self::declared_depths`], and deliberately a SEPARATE view
    /// rather than three more columns on that one. Two reasons:
    ///
    /// 1. **Its population differs.** A depth row exists only where a depth was
    ///    stated; an endpoint can state `reliability: best_effort` and no depth
    ///    at all, and it has to appear somewhere.
    /// 2. **Its status differs, and that is the whole of RFC-0100 D6.** A
    ///    `keep_all` endpoint makes the depth table REFUSE and leaves this one
    ///    resolved, because the policy is well declared and only the depth
    ///    arithmetic has no answer. Folding them into one view would make the
    ///    per-fact refusal impossible to express.
    ///
    /// Refuses on exactly the one condition the depth table refuses on and no
    /// other: the inventory itself did not compose, so whole components are
    /// missing and an absent row would read as "nobody declared this endpoint".
    pub fn declared_qos(&self) -> DeclaredQos {
        if let Derivation::Refused { reason } = self.derive() {
            return DeclaredQos::Refused {
                reason: format!(
                    "the entity inventory itself did not compose, so the declared-QoS table \
                     would be missing whole components -- and a missing row reads as \"nobody \
                     declared this endpoint\", which is the one thing the table must never \
                     say wrongly:\n{reason}"
                ),
            };
        }

        let mut rows: Vec<DeclaredQosPolicies> = Vec::new();
        let mut undeclared_subscriptions = [0usize; 3];
        let mut undeclared_publishers = [0usize; 3];
        for c in self.components() {
            // GitHub #7030 -- per endpoint, as the depth view walks.
            for e in each_instance(c.declaration.entities()) {
                // The same population the depth view walks: a timer and a guard
                // condition carry no QoS at all, so counting them as "did not
                // state a reliability" would pin every consumer on its worst
                // case for endpoints that cannot ever state one.
                if !e.kind.carries_qos_depth() {
                    continue;
                }
                let counts = match e.kind {
                    EntityKind::Subscription => Some(&mut undeclared_subscriptions),
                    EntityKind::Publisher => Some(&mut undeclared_publishers),
                    // Services and actions carry QoS in ROS, but no contract
                    // schema states one for them and `from_model` has no map to
                    // read it from. Counting them would make every count
                    // permanently non-zero -- issue 1227's defect exactly.
                    _ => None,
                };
                if let Some(counts) = counts {
                    for (i, policy) in ALL_QOS_POLICY_KINDS.iter().enumerate() {
                        let stated = match policy {
                            QosPolicyKind::Reliability => e.reliability.is_some(),
                            QosPolicyKind::Durability => e.durability.is_some(),
                            QosPolicyKind::History => e.history.is_some(),
                        };
                        // A policy stated on an endpoint with no type or no
                        // topic cannot be JOINED to anything, so it counts as
                        // undeclared rather than being dropped -- the rule the
                        // depth view applies to the same shape.
                        if !stated || e.type_name.is_none() || e.topic().is_none() {
                            counts[i] += 1;
                        }
                    }
                }
                let (Some(t), Some(n)) = (&e.type_name, e.topic()) else {
                    continue;
                };
                if e.reliability.is_none() && e.durability.is_none() && e.history.is_none() {
                    continue;
                }
                rows.push(DeclaredQosPolicies {
                    kind: e.kind,
                    type_name: t.clone(),
                    topic: n.to_string(),
                    reliability: e.reliability,
                    durability: e.durability,
                    history: e.history,
                });
            }
        }
        rows.sort_by(|a, b| {
            (a.kind.tag(), &a.type_name, &a.topic).cmp(&(b.kind.tag(), &b.type_name, &b.topic))
        });
        DeclaredQos::Resolved {
            rows,
            undeclared_subscriptions,
            undeclared_publishers,
        }
    }

    /// The C and C++ compile-time table: `nros_declared_qos_generated.h`.
    ///
    /// TWO X-macro lists, the same rows in both (phase-454 W10):
    /// `NROS_DECLARED_QOS_ROWS`, read by `rclcpp/detail/declared_qos.hpp`, and
    /// `NROS_DECLARED_QOS_ROWS_Q`, read by `rclc/detail/declared_qos.h`. The second
    /// exists because C has no `constexpr`, so a C lookup is built by the
    /// PREPROCESSOR and the queried `(type, topic)` has to travel through the
    /// list to reach each row -- see the comment beside its emission below.
    ///
    /// SUBSCRIPTIONS only, and that is the scope of the consumer rather than a
    /// shortcut. `NROS_SUBSCRIBE` is the one macro that asserts against this
    /// table, and keying `(type, topic)` means a publisher and a subscription
    /// on the same pair would be two rows with one key. When the publish side
    /// grows a check the row gains a kind column; until then a row nothing can
    /// consult is a row that can silently be wrong.
    ///
    /// Emitted as an X-MACRO rather than a C++ array so the file is pure
    /// preprocessor: it can then be included in any order, from any language
    /// mode, and `rclcpp/detail/declared_qos.hpp` owns the one definition of the table's
    /// TYPE. A generated header that also declared the struct would have to be
    /// included at exactly one point of exactly one header.
    ///
    /// Both spellings of the type are emitted per row -- the ROS
    /// `pkg/msg/Name` the declaration used and the DDS-mangled
    /// `pkg::msg::dds_::Name_` a generated C++ class carries. The lookup is a
    /// compile-time linear scan, so a second row costs nothing at runtime, and
    /// which spelling a message class carries is a property of the CODEGEN that
    /// produced it, not something this file should have to predict.
    ///
    /// # Three columns since issue 1256
    ///
    /// Each row carries the declared DEPTH, RELIABILITY and DURABILITY, so a call
    /// site that states `best_effort` against a contract that says `reliable`
    /// fails the build the way a depth mismatch always did. That disagreement is
    /// an INTEROP failure rather than a sizing one -- an incompatible-QoS match
    /// never delivers -- and before this it was not checked at all. A column
    /// nobody stated is "undeclared" (`-1` / `NROS_DQ_UNDECLARED`) and asserts
    /// nothing.
    pub fn to_declared_qos_header(&self) -> String {
        render_declared_qos_header(&self.source, &self.declared_qos_header_table())
    }

    /// The rows [`Self::to_declared_qos_header`] renders, before rendering --
    /// so a configure with several models can union one per model (issue 1564).
    pub fn declared_qos_header_table(&self) -> DeclaredQosHeaderTable {
        // The policy view refuses on exactly one condition: the inventory did
        // not compose. The depth view refuses on that one AND on `keep_all`,
        // which is a refusal of the DEPTH fact alone (RFC-0100 D6) -- so the
        // policy view decides whether there is a table at all, and the depth
        // view decides only whether the depth column has values.
        let policies = match self.declared_qos() {
            DeclaredQos::Refused { reason } => {
                return DeclaredQosHeaderTable::Refused { reason };
            }
            DeclaredQos::Resolved { rows, .. } => rows,
        };
        let (depth_rows, undeclared, depth_refused) = match self.declared_depths() {
            DeclaredDepths::Refused { reason } => (Vec::new(), 0, Some(reason)),
            DeclaredDepths::Resolved {
                rows, undeclared, ..
            } => (rows, undeclared, None),
        };

        use std::collections::BTreeMap;
        let blank = |t: &str, tp: &str| DeclaredQosHeaderRow {
            type_name: t.to_string(),
            topic: tp.to_string(),
            depth: None,
            reliability: None,
            durability: None,
        };
        // phase-454 W8 -- STATED depths only. A derived default sizes the arena
        // and must never become a `static_assert`: an image that declared no
        // depth would then have to spell this CLI's arithmetic at every
        // `NROS_SUBSCRIBE` or fail to compile, and moving the margin by one slot
        // would break every such image. See [`DepthSource`].
        //
        // One table PER KIND (issue 1608): the table is keyed `(type, topic)`,
        // and a publisher and a subscription on one pair are two endpoints with
        // one key, so each kind is folded into its own list by the same rule.
        let table_for = |kind: EntityKind| {
            let mut merged: BTreeMap<(String, String), DeclaredQosHeaderRow> = BTreeMap::new();
            // GitHub #7629 -- a component's TU table can cover several
            // instances (one executable under several launch names). Their
            // rows may disagree on one `(type, topic)`; a call site compiled
            // once cannot equal both, so a disagreement asserts nothing rather
            // than holding the code to whichever instance came last.
            let mut split: std::collections::BTreeSet<(String, String)> = Default::default();
            for r in depth_rows
                .iter()
                .filter(|r| r.kind == kind)
                .filter(|r| r.source == DepthSource::Stated)
            {
                let key = (r.type_name.clone(), r.topic.clone());
                let row = merged
                    .entry(key.clone())
                    .or_insert_with(|| blank(&r.type_name, &r.topic));
                if row.depth.is_some_and(|d| d != r.depth) {
                    split.insert(key);
                }
                row.depth = Some(r.depth);
            }
            for key in &split {
                if let Some(row) = merged.get_mut(key) {
                    row.depth = None;
                }
            }
            let mut seen_policy: std::collections::BTreeSet<(String, String)> = Default::default();
            for p in policies.iter().filter(|p| p.kind == kind) {
                // `system_default` says "the middleware chooses", which no call
                // site can disagree with -- it is not a column value.
                let reliability = p.reliability.filter(|r| {
                    matches!(
                        r,
                        QoSReliabilityPolicy::Reliable | QoSReliabilityPolicy::BestEffort
                    )
                });
                let durability = p.durability.filter(|d| {
                    matches!(
                        d,
                        QoSDurabilityPolicy::Volatile | QoSDurabilityPolicy::TransientLocal
                    )
                });
                if reliability.is_none() && durability.is_none() {
                    continue;
                }
                let key = (p.type_name.clone(), p.topic.clone());
                let first = !seen_policy.contains(&key);
                seen_policy.insert(key.clone());
                let row = merged
                    .entry(key)
                    .or_insert_with(|| blank(&p.type_name, &p.topic));
                // The same rule as the depth: instances that disagree on a
                // policy leave it undeclared.
                if first {
                    row.reliability = reliability;
                    row.durability = durability;
                } else {
                    if row.reliability != reliability {
                        row.reliability = None;
                    }
                    if row.durability != durability {
                        row.durability = None;
                    }
                }
            }
            merged.into_values().collect::<Vec<_>>()
        };
        DeclaredQosHeaderTable::Resolved {
            rows: table_for(EntityKind::Subscription),
            pub_rows: table_for(EntityKind::Publisher),
            undeclared,
            depth_refused,
        }
    }

    /// The canonical artifact.
    pub fn to_json(&self) -> String {
        let derivation = self.derive();
        let components: Vec<serde_json::Value> = self
            .components()
            .into_iter()
            .map(|c| {
                let mut m = serde_json::Map::new();
                m.insert("pkg".into(), c.pkg.clone().into());
                m.insert("component".into(), c.component.clone().into());
                m.insert("class".into(), c.class.clone().into());
                m.insert("declaration".into(), c.declaration.tag().into());
                if let Some(l) = self.launch_of(c) {
                    let mut launch = serde_json::Map::new();
                    launch.insert("node".into(), l.node.clone().into());
                    launch.insert("fqn".into(), l.fqn.clone().into());
                    if let Some(p) = &l.pkg {
                        launch.insert("pkg".into(), p.clone().into());
                    }
                    launch.insert("exec".into(), l.exec.clone().into());
                    m.insert("launch".into(), launch.into());
                }
                m.insert(
                    "entities".into(),
                    c.declaration
                        .entities()
                        .iter()
                        .map(|e| {
                            let mut r = serde_json::Map::new();
                            r.insert("kind".into(), e.kind.tag().into());
                            r.insert("callback_slots".into(), e.kind.callback_slots().into());
                            if let Some(t) = &e.type_name {
                                r.insert("type_name".into(), t.clone().into());
                            }
                            if let Some(n) = &e.name {
                                r.insert("name".into(), n.clone().into());
                            }
                            // phase-403 step 2 -- present ONLY when declared.
                            // A `"depth": 0` or a `"depth": null` on every row
                            // would make "nobody said" and "said 0" the same
                            // JSON, which is the collapse this whole inventory
                            // is built to avoid.
                            if let Some(d) = e.depth {
                                r.insert("depth".into(), d.into());
                            }
                            // phase-454 W8 -- present ONLY when the endpoint
                            // carries them, for the reason `depth` is: a
                            // `"buffer": null` on every row would make "nobody
                            // said" and "said latest" the same JSON, and
                            // `latest` is the schema's DEFAULT, so that
                            // collapse would read as a statement.
                            if let Some(b) = e.buffer {
                                r.insert(
                                    "buffer".into(),
                                    crate::queue_depth::buffer_spelling(b).into(),
                                );
                            }
                            if let Some(p) = e.publish_rate {
                                r.insert("publish_rate_hz".into(), p.hz().into());
                            }
                            if let Some(d) = e.drain_rate {
                                r.insert("drain_rate_hz".into(), d.hz().into());
                            }
                            serde_json::Value::Object(r)
                        })
                        .collect::<Vec<_>>()
                        .into(),
                );
                serde_json::Value::Object(m)
            })
            .collect();

        let mut doc = serde_json::Map::new();
        doc.insert(
            "schema_version".into(),
            ENTITY_INVENTORY_SCHEMA_VERSION.into(),
        );
        doc.insert("producer".into(), "nros dev image entity-inventory".into());
        doc.insert("source".into(), self.source.clone().into());
        doc.insert("status".into(), derivation.tag().into());
        doc.insert("components".into(), components.into());
        match &derivation {
            Derivation::Derived(k) => {
                doc.insert("entity_total".into(), k.entity_total.into());
                doc.insert("max_cbs".into(), k.max_cbs.into());
                // Issue 1270 -- additive: the session queryable demand and the
                // runtime's share of it.
                doc.insert("max_queryables".into(), k.max_queryables.into());
                doc.insert("infra_queryables".into(), k.infra_queryables.into());
                // phase-412 W2 / issue 1130 -- additive, like the two above.
                doc.insert("max_liveliness".into(), k.max_liveliness.into());
                doc.insert("max_cell_entities".into(), k.max_cell_entities.into());
                // phase-478 D3 -- additive: each summed pool as its terms.
                doc.insert(
                    "compositions".into(),
                    serde_json::Value::Object(
                        k.compositions
                            .iter()
                            .map(|c| (c.knob.to_string(), c.line().into()))
                            .collect(),
                    ),
                );
                doc.insert(
                    "per_kind".into(),
                    serde_json::Value::Object(
                        k.per_kind
                            .iter()
                            .map(|(name, n)| ((*name).to_string(), (*n).into()))
                            .collect(),
                    ),
                );
            }
            Derivation::Refused { reason } => {
                doc.insert("reason".into(), reason.clone().into());
            }
        }
        // The join key, on the canonical transport too. Same three states as
        // the CMake projection: a `status` is always present and the list is
        // present only when it resolved.
        for (key, r) in [
            ("subscribed_types", self.subscribed_types()),
            ("received_types", self.received_types()),
        ] {
            let mut m = serde_json::Map::new();
            m.insert("status".into(), r.tag().into());
            match &r {
                ReceivedTypes::Refused { reason } => {
                    m.insert("reason".into(), reason.clone().into());
                }
                ReceivedTypes::Resolved(v) => {
                    m.insert(
                        "types".into(),
                        serde_json::Value::Object(
                            v.iter().map(|(t, n)| (t.clone(), (*n).into())).collect(),
                        ),
                    );
                    m.insert(
                        "entity_count".into(),
                        v.iter().map(|(_, n)| *n).sum::<usize>().into(),
                    );
                }
            }
            doc.insert(key.into(), serde_json::Value::Object(m));
        }
        // phase-403 step 2 -- the declared depths, as their own view. Same
        // three states as the two above: a `status` is always present, the rows
        // only when it resolved, and `undeclared` says how much of the image
        // stayed silent, which is the number a size consumer refuses on.
        {
            let depths = self.declared_depths();
            let mut m = serde_json::Map::new();
            m.insert("status".into(), depths.tag().into());
            match &depths {
                DeclaredDepths::Refused { reason } => {
                    m.insert("reason".into(), reason.clone().into());
                }
                DeclaredDepths::Resolved {
                    rows,
                    undeclared,
                    undeclared_subscriptions,
                    undeclared_publishers,
                } => {
                    m.insert("undeclared".into(), (*undeclared).into());
                    // Per-kind, because the broad number answers no consumer's
                    // question: each term prices one kind and must refuse on
                    // its own kind's silence (issue 1227 for subscriptions,
                    // phase-454 W2 for publishers).
                    m.insert(
                        "undeclared_subscriptions".into(),
                        (*undeclared_subscriptions).into(),
                    );
                    m.insert(
                        "undeclared_publishers".into(),
                        (*undeclared_publishers).into(),
                    );
                    m.insert(
                        "endpoints".into(),
                        rows.iter()
                            .map(|r| {
                                let mut o = serde_json::Map::new();
                                o.insert("kind".into(), r.kind.tag().into());
                                o.insert("type_name".into(), r.type_name.clone().into());
                                o.insert(
                                    "dds_type_name".into(),
                                    dds_type_name(&r.type_name).into(),
                                );
                                o.insert("name".into(), r.topic.clone().into());
                                o.insert("depth".into(), r.depth.into());
                                serde_json::Value::Object(o)
                            })
                            .collect::<Vec<_>>()
                            .into(),
                    );
                }
            }
            doc.insert("declared_depths".into(), serde_json::Value::Object(m));
        }
        // phase-454 W3 (issue 1256) -- the OTHER THREE policies, as their own
        // view with its own status. Its own, and not three more columns on the
        // block above, because the two statuses genuinely differ: `history:
        // keep_all` REFUSES the depth table and leaves this one resolved
        // (RFC-0100 D6 -- refusal is per fact), and a reader that found the
        // policies inside a refused `declared_depths` would lose the only
        // statement that explains the refusal.
        {
            let qos = self.declared_qos();
            let mut m = serde_json::Map::new();
            m.insert("status".into(), qos.tag().into());
            match &qos {
                DeclaredQos::Refused { reason } => {
                    m.insert("reason".into(), reason.clone().into());
                }
                DeclaredQos::Resolved { rows, .. } => {
                    // Per policy AND per kind. One "undeclared" number over
                    // three independent questions would answer none of them:
                    // an image can state `reliability` on every subscription
                    // and `durability` on none, which lets XRCE size its
                    // reliable buffers and must still refuse a transient-local
                    // retention budget.
                    for policy in ALL_QOS_POLICY_KINDS {
                        for (kind, suffix) in [
                            (EntityKind::Subscription, "subscriptions"),
                            (EntityKind::Publisher, "publishers"),
                        ] {
                            if let Some(n) = qos.undeclared(*policy, kind) {
                                m.insert(format!("undeclared_{}_{suffix}", policy.tag()), n.into());
                            }
                        }
                    }
                    m.insert(
                        "endpoints".into(),
                        rows.iter()
                            .map(|r| {
                                let mut o = serde_json::Map::new();
                                o.insert("kind".into(), r.kind.tag().into());
                                o.insert("type_name".into(), r.type_name.clone().into());
                                o.insert(
                                    "dds_type_name".into(),
                                    dds_type_name(&r.type_name).into(),
                                );
                                o.insert("name".into(), r.topic.clone().into());
                                // A policy this endpoint did not state is
                                // ABSENT from its object, never `null` and
                                // never a default: "nobody said" is the claim,
                                // and a defaulted `"volatile"` here would be
                                // the silent drop this wave exists to end.
                                for policy in ALL_QOS_POLICY_KINDS {
                                    if let Some(v) = r.spelling(*policy) {
                                        o.insert(policy.tag().into(), v.into());
                                    }
                                }
                                serde_json::Value::Object(o)
                            })
                            .collect::<Vec<_>>()
                            .into(),
                    );
                }
            }
            doc.insert("declared_qos".into(), serde_json::Value::Object(m));
        }
        // phase-446 W4 -- the parameter store, same three-state shape: a
        // `status` always, the numbers only when every node declared.
        {
            let mut m = serde_json::Map::new();
            m.insert("status".into(), self.params.tag().into());
            if let ParamDeclarations::Refused { reason } = &self.params {
                m.insert("reason".into(), reason.clone().into());
            }
            if let Some(z) = self.params.sizing() {
                m.insert("declared".into(), z.declared.into());
                m.insert("max_parameters".into(), z.max_parameters.into());
                m.insert("max_param_name_len".into(), z.max_param_name_len.into());
                for (knob, cap) in z.capacities() {
                    let v: serde_json::Value = match cap {
                        ParamCapacity::Unused => 0.into(),
                        ParamCapacity::NeededBy(p) => {
                            format!("board must state it (needed by {})", p.token()).into()
                        }
                    };
                    m.insert(knob.to_ascii_lowercase(), v);
                }
            }
            // phase-446 F3 -- the parameter services' half of the declaration.
            if let Some(shapes) = self.params.service_shapes() {
                m.insert(
                    "service_shape".into(),
                    ParamServiceShape::token(&shapes).into(),
                );
            }
            doc.insert("params".into(), serde_json::Value::Object(m));
        }
        format!(
            "{}\n",
            serde_json::to_string_pretty(&serde_json::Value::Object(doc)).unwrap_or_default()
        )
    }

    /// The CMake/Kconfig projection.
    ///
    /// A REFUSAL sets a status and a reason and NO `NROS_DERIVED_*` variable, so
    /// a consumer that reads a number reads one this module derived or reads
    /// nothing -- the rule `nros_message_bounds.cmake` holds for a type with no
    /// bound.
    pub fn to_cmake(&self) -> String {
        let derivation = self.derive();
        let mut s = String::new();
        s.push_str(
            // History: phase-403 W9, issue 0965.
            "# GENERATED by `nros dev image entity-inventory`.\n",
        );
        s.push_str("# Do not edit.\n#\n");
        s.push_str(
            "# WHICH ENTITIES THIS IMAGE CREATES, composed from the contract sidecar\n\
             # its bringup resolves (and, for a standalone leaf, from `system.toml`'s\n\
             # `[[component]] entities`). The bound inventory\n\
             # (`nros_message_bounds.cmake`) prices a TYPE; this one counts the entities,\n\
             # which is the half `NROS_EXECUTOR_MAX_CBS` needs.\n#\n",
        );
        s.push_str(
            "# The number is a DEFAULT. An environment value or a Kconfig / board `.conf`\n\
             # value states a number and WINS; this only fills in what nobody stated.\n#\n",
        );
        s.push_str(
            "# It carries NO headroom, deliberately: it is exactly the declared slot\n\
             # demand, so a stale declaration makes the image fail entity creation with\n\
             # `ExecutorFull` naming this knob, rather than being absorbed silently.\n",
        );
        s.push_str(&format!(
            "set(NROS_ENTITY_INVENTORY_SCHEMA_VERSION {ENTITY_INVENTORY_SCHEMA_VERSION})\n"
        ));
        // WHERE THE COMPOSITION SOURCE WENT, AND WHY IT IS NOT HERE (issue 1228).
        //
        // These BYTES are hashed. The promise check (`cmake/NanoRosPromise.cmake`)
        // compares this file's content to decide whether the mid-configure
        // producer's answer differs from the one this configure's readers
        // already consumed, and a difference stops the configure.
        //
        // Two renderings here depended on WHICH COMPOSER ran rather than on the
        // image, and MEASURED on `demo_bringup:zephyr` (native_sim/native/64)
        // they were the ENTIRE difference between `nros build`'s stage 3.5 seed
        // and the producer that follows it -- every number identical:
        //
        //   * `self.source`. Stage 3.5 reads the model alone; the producer
        //     reads `nros-metadata.json` merged with the model, so it names
        //     both.
        //   * the per-component provenance line's PACKAGE. A model row's `pkg`
        //     is the node FQN (`/talker`) because the model names nodes, not
        //     ament packages; a merged row keeps the declaration's (`talker_pkg`).
        //
        // Both moved to the two artifacts a byte comparison cannot reach:
        // `nros/entity_inventory.json`'s `"source"` and `"components"` keys,
        // rendered from this same data model by the same call, and
        // `resolved.toml`'s `[provenance]`. The block below is a CONSTANT --
        // identical from either composer -- because a pointer naming the file
        // it came from would be this defect again.
        s.push_str(
            // History: issue 1228.
            "# The composing SOURCE is deliberately NOT a variable here: this fragment's\n\
             # bytes are hashed to decide whether a re-configure is needed, and the source\n\
             # is composer-dependent rather than image-dependent. Read it from\n\
             # `nros/entity_inventory.json` (\"source\"), or from `resolved.toml`'s\n\
             # [provenance] for a build that ran `nros build`'s resolve phase.\n",
        );
        s.push_str(&format!(
            "set(NROS_ENTITY_INVENTORY_STATUS \"{}\")\n",
            derivation.tag()
        ));
        s.push_str(&format!(
            "set(NROS_ENTITY_INVENTORY_COMPONENT_COUNT {})\n",
            self.components.len()
        ));
        // Issue 1402 -- the components this image REGISTERS but does not LAUNCH,
        // named rather than counted. They no longer refuse the derivation, and a
        // number alone would make that invisible: the reader needs to be able to
        // check that each one really is something this image does not start,
        // because that is the assumption `Declaration::NotLaunched` rests on.
        // Empty for the images where the question does not arise, which is every
        // image whose launch tree covers its registrations.
        let not_launched: Vec<&str> = self
            .components()
            .into_iter()
            .filter(|c| matches!(c.declaration, Declaration::NotLaunched))
            .map(|c| c.component.as_str())
            .collect();
        if !not_launched.is_empty() {
            s.push_str(&format!(
                "set(NROS_ENTITY_INVENTORY_NOT_LAUNCHED \"{}\")\n",
                cmake_escape(&not_launched.join(";"))
            ));
        }
        match &derivation {
            Derivation::Refused { reason } => {
                s.push_str(&format!(
                    "set(NROS_ENTITY_INVENTORY_REASON \"{}\")\n",
                    cmake_escape(reason)
                ));
                s.push_str("# No knob is derived. Every one keeps its configured value.\n");
            }
            Derivation::Derived(k) => {
                s.push_str(&format!(
                    "set(NROS_ENTITY_INVENTORY_ENTITY_TOTAL {})\n",
                    k.entity_total
                ));
                for (name, n) in &k.per_kind {
                    // The arena's guard row carries devices too.
                    let n = if *name == EntityKind::GuardCondition.tag() {
                        arena_priced_count(&k.per_kind, EntityKind::GuardCondition).unwrap_or(*n)
                    } else {
                        *n
                    };
                    let key = name.to_ascii_uppercase();
                    s.push_str(&format!("set(NROS_ENTITY_COUNT_{key} {n})\n"));
                }
                // Issue 1228 -- component, NOT `pkg::component`, and SORTED.
                //
                // The package a row belongs to is composer-dependent (a model
                // row's is the node FQN, a merged row's the ament package) and
                // so is the order (the merge lists declaration rows first, the
                // model lists them sorted), and this file's bytes are hashed.
                // The component NAME is the join key `merged_per_kind_max` uses,
                // so it is the half that agrees whenever the counts do. Sorting
                // on the rendered line makes equal content mean equal bytes
                // with no tie-break left to the composer.
                // `entity_inventory.json`'s `components` carries the package.
                //
                // The REFUSAL reasons below still spell `pkg::component`, and
                // deliberately: they are what a human reads to find the
                // declaration to fix, and they cannot cost a configure pass.
                // A refusal reaching this fragment while the seed derived is a
                // DISAGREEMENT ON THE NUMBERS -- case C of
                // `tests/cmake-resolved-seed-tests.sh` -- so the pass is
                // already spent on the count, not on the prose. Both refusing
                // means the seed does not exist: stage 3.5 writes no
                // `resolved.cmake` for an image it could not answer for. The
                // one shape that would matter -- counts agreeing while the
                // TYPE sets refuse in both -- needs an entity with no type,
                // and since phase-412 retired `ENTITIES` every entity in the
                // merged inventory comes from the model, which always carries
                // `wiring.msg_type`.
                s.push_str(
                    // History: issue 1228.
                    "# Where the slots came from -- component = entities/slots. The PACKAGE is\n\
                     # in `nros/entity_inventory.json`; it is composer-dependent, and this\n\
                     # file's bytes decide whether cmake runs again.\n",
                );
                let mut rows: Vec<String> = k
                    .per_component
                    .iter()
                    .map(|(_pkg, comp, count, slots)| {
                        format!("#   {comp} = {count} entities, {slots} slots\n")
                    })
                    .collect();
                rows.sort();
                for row in rows {
                    s.push_str(&row);
                }
                s.push_str(
                    "# A publisher claims NO callback slot (it writes an RmwPublisher into\n\
                     # caller storage and never reaches Executor::next_entry_slot), so the\n\
                     # entity total above is larger than the slot demand below.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_EXECUTOR_MAX_CBS {})\n",
                    k.max_cbs
                ));
                // Issue 0900 -- of those slots, how many the arena must budget
                // at the ACTION entry size (18,048 B at the defaults) rather
                // than the pub/sub one (3,584 B). A talker derives 0 here and
                // stops carrying 74,240 bytes of task stack for an entity it
                // never constructs.
                s.push_str(
                    "# Action clients AND action servers: the knob is named for\n                     # clients because build.rs picked one as the worst case, but\n                     # the arena stores ActionServerArenaEntry too.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_EXECUTOR_ACTION_CLIENTS {})\n",
                    k.heavy_slots
                ));
                // phase-412 W1 -- the SESSION pools. Separate from the slot
                // demand above: a publisher claims no callback slot but does
                // claim a session slot, and a declared action claims several
                // of these for the one entity it declares.
                s.push_str(
                    // History: issue 1270.
                    "# Session pools. A declared action is ONE entity that costs\n                     # SEVERAL session slots: a server opens 3 queryables and 2\n                     # publishers, a client 1 subscription. The multipliers live\n                     # beside the calls that decide them and are held there by\n                     # check-infra-queryable-counts.\n                     # INCLUDED: the parameter family (6 per node)\n                     # and the lifecycle family (5), when the bringup declares\n                     # them -- attributed on the line below the knob. These are\n                     # DEFAULTS and not ceilings: a stated knob wins.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_MAX_SUBSCRIBERS {})\n",
                    k.max_subscribers
                ));
                s.push_str(&format!(
                    "set(NROS_DERIVED_RMW_SUBSCRIBER_SLOTS {})\n",
                    k.max_subscribers
                ));
                s.push_str(&format!(
                    "set(NROS_DERIVED_MAX_PUBLISHERS {})\n",
                    k.max_publishers
                ));
                s.push_str(&format!(
                    "set(NROS_DERIVED_MAX_QUERYABLES {})\n",
                    k.max_queryables
                ));
                // Issue 1270 -- attribute the runtime's share, so a reader can
                // tell the application's servers from the ones created FOR it.
                let param_share = PARAM_SERVICE_QUERYABLES * k.param_service_nodes;
                s.push_str(&format!(
                    "#   of which {} are the runtime's own servers: {} for param_services on \
                     {} node(s), {} for lifecycle.\n",
                    k.infra_queryables,
                    param_share,
                    k.param_service_nodes,
                    k.infra_queryables - param_share
                ));
                // Issue 1485 -- the application's share of the SAME derivation,
                // as a number a consumer can subtract. `nros-rmw-zenoh`
                // partitions the table into the runtime's builtin inbox and the
                // application's, and on the Zephyr resolver road this is the
                // only carrier of the application's half: the CMake road's
                // ~~`NROS_DECLARED_SERVICE_SERVERS`~~ (retired by issue 1649 onto
                // the descriptor) never reached a west build, so the builtin
                // inbox was sized for a family and allocated zero times.
                s.push_str(&format!(
                    "set(NROS_ENTITY_APP_QUERYABLES {})\n",
                    k.max_queryables - k.infra_queryables
                ));
                // Issue 2780 -- the nodes serving the six parameter services,
                // as the count the Zephyr configure prices the platform heap
                // from: each such node owns its own request/reply buffer pair
                // per service, so a heap sized for one node runs dry at boot on
                // four. Not a knob (no `NROS_DERIVED_` prefix): it reaches no
                // compiler, only the configure-time heap derivations that read
                // this fragment (`nros_rtos_service_heap_apply` for FreeRTOS and
                // ThreadX, and Zephyr's heap floor).
                s.push_str(&format!(
                    "set(NROS_ENTITY_PARAM_SERVICE_NODES {})\n",
                    k.param_service_nodes
                ));
                // ... and the lifecycle state machines, priced the same way: five
                // servers each, on the same buffer size.
                s.push_str(&format!(
                    "set(NROS_ENTITY_LIFECYCLE_MACHINES {})\n",
                    k.lifecycle_machines
                ));
                // The transient-local retention pool, from the SAME number the
                // table above counted one cache queryable per. Issue 1572: a
                // REFUSED count publishes its WORST CASE, with the refusal
                // beside it. It used to publish nothing, so the pool kept its
                // builtin of 2 while the table counted zero -- both short of a
                // latched publisher whose durability nobody stated.
                match &k.tl_publishers {
                    nros_sizing_descriptor::Fact::Stated(n) => s.push_str(&format!(
                        "# Transient-local publishers: the retention pool, one slot each,\n\
                         # and one cache queryable each in the table above.\n\
                         set(NROS_DERIVED_TL_PUBLISHERS {n})\n"
                    )),
                    nros_sizing_descriptor::Fact::Refused(why) => s.push_str(&format!(
                        // History: issue 1572.
                        "# NROS_DERIVED_TL_PUBLISHERS is the WORST CASE, not a count: {}.\n\
                         # Every publisher that states no durability is sized as\n\
                         # transient-local; stating it gives the slots back.\n\
                         set(NROS_DERIVED_TL_PUBLISHERS {})\n",
                        why.replace('\n', " "),
                        k.tl_slots
                    )),
                    nros_sizing_descriptor::Fact::Absent => s.push_str(
                        "# NROS_DERIVED_TL_PUBLISHERS is not derived: no endpoint is declared.\n",
                    ),
                }
                s.push_str(
                    "# One node per declared component. Over-counts if two share\n                     # a name (slots are keyed by name); UNDER-counts only for a\n                     # bridge, whose two nodes are runtime strings declared\n                     # nowhere -- that path names this knob when the table fills.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_EXECUTOR_MAX_NODES {})\n",
                    k.max_nodes
                ));
                // phase-412 W2 -- the liveliness pool. Local tokens only.
                s.push_str(
                    "# Liveliness tokens THIS session declares (not the peer graph): one\n                     # for the session's own node, one per node name (plus the executor's\n                     # when lifecycle is declared), and one per publisher, subscriber,\n                     # service server and service client -- the session pools above plus\n                     # three clients per action client. Exhaustion names the knob.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_MAX_LIVELINESS {})\n",
                    k.max_liveliness
                ));
                // phase-478 D3 -- every summed pool, as its arithmetic. Not
                // `NROS_DERIVED_*`: that prefix is the set of FACTS delivered to
                // the compiler (check-knob-delivery), and this is a sentence for
                // the configure's STATUS line (`_nros_resolve_derivable_knob`).
                for c in &k.compositions {
                    s.push_str(&format!(
                        "set(NROS_COMPOSITION_{} \"{}\")\n",
                        c.knob,
                        c.line()
                    ));
                }
                // Issue 1549 -- same-session queries. A presence test over the
                // two sides, with both counts on the line so the provenance of
                // a 0 or a 1 is readable without re-deriving it.
                s.push_str(&format!(
                    "# Same-session queries (Z_FEATURE_LOCAL_QUERYABLE): ON when this image\n\
                     # declares a service client AND a service server, because its one session\n\
                     # never receives its own query back from the router. Here: {} client\n\
                     # querier(s) (three per action client), {} application queryable(s)\n\
                     # (three per action server; the parameter and lifecycle servers excluded).\n",
                    k.local_query_clients, k.local_query_servers
                ));
                s.push_str(&format!(
                    "set(NROS_DERIVED_RMW_LOCAL_QUERYABLE {})\n",
                    u8::from(k.local_queryable)
                ));
                // Issue 1130 -- the knob-capped cell registries.
                s.push_str(
                    "# Per-kind cell registry capacity for a class that states no\n                     # ENTITY_BOUNDS: the largest single kind in any one component, over\n                     # publishers, service servers/clients, action servers/clients.\n                     # Zero is a legal answer; an explicit ENTITY_BOUNDS still wins.\n",
                );
                s.push_str(&format!(
                    "set(NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES {})\n",
                    k.max_cell_entities
                ));
                // Issue 1198 -- the SCHEDULING half. Slot 0 is reserved for the
                // default Fifo context, so the demand is 1 + what the schedule
                // creates; the Rust runtime creates none (it mutates slot 0),
                // the C/C++ entry pack creates one per sched task.
                s.push_str(
                    "# Scheduling-context slots: slot 0 is the reserved default Fifo\n                     # context, plus one per sched task the schedule can create. A bringup\n                     # that authors no sched tasks can still resolve one per node\n                     # (derive_sched_tasks_from_contracts), so the second term is the LARGER\n                     # of the authored sched task count and the node count.\n",
                );
                s.push_str(&format!("set(NROS_DERIVED_EXECUTOR_MAX_SC {})\n", k.max_sc));
                // phase-496 W1 -- the contract-monitor tables, only when a model
                // was seen: absent is "no count", and the crate default stands.
                if let (Some(rows), Some(ages)) = (k.max_monitors, k.max_age_monitors) {
                    s.push_str(
                        "# Contract-monitor rows: one per contracted publisher with\n\
                         # min_rate_hz (plus latency-only node-path outputs), and one\n\
                         # per contracted subscriber with max_latency_ms, max_outage_ms\n\
                         # or an on-target deadline -- the counts the\n\
                         # entry emitters bake the two tables from.\n",
                    );
                    s.push_str(&format!("set(NROS_DERIVED_EXECUTOR_MAX_MONITORS {rows})\n"));
                    s.push_str(&format!(
                        "set(NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS {ages})\n"
                    ));
                }
                // phase-462 W6b -- the read-task budget, only when a subscriber
                // declared arrival curve: absent keeps the task unbounded.
                if let Some(b) = k.rx_task_budget {
                    s.push_str(
                        // History: RFC-0074.
                        "# zenoh read-task budget: FRAMES = burst and\n\
                         # REST_US = burst x (10^6 / rate_hz - c) of the subscriber with\n\
                         # the largest declared rate_hz x burst. c is the board's\n\
                         # `[board.rx] frame_cost_us`, or 0 when none reached this\n\
                         # configure (the task then admits slightly LESS than\n\
                         # declared). Clamped to the Kconfig ranges.\n",
                    );
                    s.push_str(&format!(
                        "set(NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES {})\n",
                        b.frames
                    ));
                    s.push_str(&format!(
                        "set(NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US {})\n",
                        b.rest_us
                    ));
                }
            }
        }

        // phase-403 step 1 -- the JOIN KEY. `nros_derive_message_bound_knobs`
        // prices a type; these two say which types this image RECEIVES, which
        // is the half it cannot know. Emitted in BOTH branches: a refusal here
        // is a fact a reader must act on, and an absent variable would read as
        // "no type is received" -- a payload class derived over an empty set.
        s.push_str(&render_received(
            "SUBSCRIBED",
            "the types SUBSCRIPTIONS receive. These and only these allocate from the\n\
             # backend's two topic payload classes (one `alloc_payload_block` call site,\n\
             # reached only from `declare_subscriber`), so they are the join key for\n\
             # NROS_SUBSCRIBER_BUFFER_BYTES / _LARGE_SIZE / NROS_ENTITY_MAX_LARGE_SUBSCRIBERS.\n\
             # The count is per ENTITY, not per type: two subscriptions on one large type\n\
             # need two blocks.",
            &self.subscribed_types(),
        ));
        s.push_str(&render_received(
            "RECEIVED",
            "every type this image receives, over every receiving kind -- a service\n\
             # SERVER receives requests, a service CLIENT receives replies, and an action\n\
             # server and action client each receive three things. WIDER than the\n\
             # subscribed set above; it is what the executor arena needs, not the payload\n\
             # classes.",
            &self.received_types(),
        ));
        // phase-461 W3 (issue 1352) -- the two INBOX families' join keys, on
        // exactly the terms the two views above are published on. The carrier
        // (`cmake/NanoRosEntityInventory.cmake`) joins each against the
        // registered message-bound fragments and publishes
        // NROS_DERIVED_SERVICE_INBOX_BYTES / NROS_DERIVED_ACTION_INBOX_BYTES.
        //
        // The join is NOT done here, and that is a property of the data model
        // rather than a preference: this inventory counts entities and holds no
        // type bound at all -- the module header's first paragraph says so, and
        // `nros_derive_message_bound_knobs` is the one place the two inventories
        // meet. What belongs here is which types each family receives, which is
        // the half only this inventory can answer.
        //
        // A REFUSAL travels, exactly as it does above: an absent list would read
        // as "this image has no service", and an inbox derived over an empty set
        // is a slot sized for nothing.
        s.push_str(&render_received(
            "SERVICE_REQUEST",
            // History: phase-461 W3.
            "the REQUEST types this image's user service servers and clients carry,
             # under the `pkg/srv/Name_Request` spelling codegen prices.
             # The interface type in NROS_ENTITY_RECEIVED_TYPES never crosses a wire; this
             # one does, and it is what one inbox slot must hold. The parameter and
             # lifecycle families are NOT here -- they bring their own ring (W2).",
            &self.service_request_types(),
        ));
        s.push_str(&render_received(
            "ACTION_REQUEST",
            // History: issue 1506.
            "the same, for the ACTION family: all THREE requests an action server's
             # queryables receive (SendGoal, action_msgs/srv/CancelGoal, GetResult), since
             # the three share one ring and CancelGoal's `GoalInfo` outweighs a small goal
             # struct. A separate family because it keeps depth 4 where a
             # service keeps its own, so one maximum over both would give each the other's
             # worst case.",
            &self.action_request_types(),
        ));
        // phase-403 step 2 -- the QoS DEPTHS. The arena's per-subscription cost
        // is `(depth + 1) * bound + (depth + 1) * 8`, so depth is a MULTIPLIER
        // on the type bound the two views above supply, and no arena can derive
        // without it. Emitted in both branches for the same reason they are: an
        // absent variable would read as "every endpoint is depth 0".
        s.push_str(&render_declared_depths(&self.declared_depths()));
        // phase-454 W3 -- the other three QoS policies. Rendered in both
        // branches for the same reason every view above is: an absent list
        // would read as "no endpoint stated a reliability", which is the claim
        // a refusal must never make on an image's behalf.
        s.push_str(&render_declared_qos(&self.declared_qos()));
        // GitHub #7603 follow-up -- the publishers carried as E2E companion
        // frames, as `type|topic=<frame overhead>`. Each opens a second
        // publisher with its QoS, so the transient-local count above counts a
        // transient-local one twice; the retention-slot readers
        // (`_nros_bounds_tl_retain`, `message_bound_knobs::tl_retain`) match
        // that second slot to its row here and size it for the frame.
        let companions: Vec<String> = self
            .components()
            .iter()
            .flat_map(|c| c.declaration.code_entities())
            .filter(|e| e.kind == EntityKind::Publisher)
            .filter_map(|e| {
                let k = e.companion_overhead?;
                Some(format!("{}|{}={k}", e.type_name.as_deref()?, e.topic()?))
            })
            .collect();
        s.push_str(&format!(
            "set(NROS_ENTITY_COMPANION_PUBLISHERS \"{}\")\n",
            companions.join(";")
        ));
        // phase-446 W4 -- the PARAMETER STORE. Independent of the entity
        // derivation above, so it renders in either branch.
        s.push_str(&render_param_store(&self.params));
        s
    }

    /// The environment projection -- the carrier that reaches a cargo build.
    ///
    /// One `KEY=VALUE` per line, and NOTHING when the derivation refused: an
    /// absent variable leaves `nros-node/build.rs` on its own default, which is
    /// rung 4 of the precedence ladder and the correct outcome for "no answer".
    pub fn to_env(&self) -> String {
        match self.derive() {
            // Issue 0900 -- both, or neither. `NROS_EXECUTOR_ACTION_CLIENTS`
            // is only meaningful against the `MAX_CBS` it is clamped to, and
            // emitting one without the other would size an arena against a
            // slot count from a different rung.
            //
            // Issue 1130 -- the cell bound travels too. It is independent of
            // the pair above and a cargo leaf reads it (`nros/build.rs`).
            // `ZPICO_MAX_LIVELINESS` does NOT: like the queryable count it
            // includes the param/lifecycle servers only when this inventory saw
            // the model, and a bare env carrier cannot say whether it did.
            Derivation::Derived(k) => format!(
                "NROS_EXECUTOR_MAX_CBS={}\nNROS_EXECUTOR_ACTION_CLIENTS={}\n\
                 NROS_RUNTIME_MAX_CELL_ENTITIES={}\n",
                k.max_cbs, k.heavy_slots, k.max_cell_entities
            ),
            Derivation::Refused { .. } => String::new(),
        }
    }
}

/// One received-type view, as CMake.
///
/// `NROS_ENTITY_<WHAT>_TYPES_STATUS` is always set, so a reader can tell
/// "resolved to nothing" from "refused" from "this fragment predates the
/// field" -- three states that license three different actions and that an
/// absent list collapses into one.
fn render_received(what: &str, prose: &str, r: &ReceivedTypes) -> String {
    let mut s = format!("# {prose}\n");
    s.push_str(&format!(
        "set(NROS_ENTITY_{what}_TYPES_STATUS \"{}\")\n",
        r.tag()
    ));
    match r {
        ReceivedTypes::Refused { reason } => {
            s.push_str(&format!(
                "set(NROS_ENTITY_{what}_TYPES_REASON \"{}\")\n",
                cmake_escape(reason)
            ));
            s.push_str(&format!(
                "# No {} type set. A consumer that needs one must REFUSE, never fall back\n\
                 # to a wider set -- a wider set is a different question with a different\n\
                 # answer.\n",
                what.to_ascii_lowercase()
            ));
        }
        ReceivedTypes::Resolved(v) => {
            let names: Vec<&str> = v.iter().map(|(t, _)| t.as_str()).collect();
            s.push_str(&format!(
                "set(NROS_ENTITY_{what}_TYPES \"{}\")\n",
                names.join(";")
            ));
            let pairs: Vec<String> = v.iter().map(|(t, n)| format!("{t}={n}")).collect();
            s.push_str(&format!(
                "set(NROS_ENTITY_{what}_TYPE_COUNTS \"{}\")\n",
                pairs.join(";")
            ));
            let total: usize = v.iter().map(|(_, n)| *n).sum();
            s.push_str(&format!("set(NROS_ENTITY_{what}_ENTITY_COUNT {total})\n"));
        }
    }
    s
}

/// The declared-depth view, as CMake (phase-403 step 2).
///
/// Publishes these, and the counts are the point:
///
///   `NROS_ENTITY_DECLARED_DEPTHS`                   SUBSCRIPTION `type|topic=depth`
///                                                   triples, `;`-joined
///   `NROS_ENTITY_DECLARED_DEPTH_COUNT`              how many subscriptions stated one
///   `NROS_ENTITY_UNDECLARED_DEPTH_COUNT`            how many endpoints of ANY
///                                                   depth-carrying kind could have
///                                                   and did not
///   `NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION`  the same, subscriptions only
///   `NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER`         PUBLISHER triples (phase-454 W2)
///   `NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER`    how many publishers stated one
///   `NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER`  the same, publishers only
///   `NROS_ENTITY_DECLARED_DEPTH_STATUS`             resolved | refused
///
/// A consumer that sizes from depth must read the UNDECLARED count for ITS OWN
/// KIND and refuse when it is non-zero. Reading only the list would size an
/// image from the subset of its endpoints that happened to be annotated, which
/// is the exact under-report `ENTITIES NONE` exists to prevent one level up.
///
/// # Why the publisher list is a SEPARATE VARIABLE (phase-454 W2)
///
/// `NROS_ENTITY_DECLARED_DEPTHS` is not a general depth table; it is the input
/// to ONE term, `nros-node/build.rs::subs_arena`, which refuses to size unless
/// `declared.len() == subs` -- the number of SUBSCRIPTIONS. That equality is
/// how the lane distinguishes "every subscription declared" from "some did",
/// and it is the whole guard: when it fails, every declaring image silently
/// falls back to `subs * pubsub_entry_at_default`, an arena measured at
/// 207,096 bytes against 71,664 on the reference island. Appending publisher
/// triples to the same list would break it for every image that declares both
/// -- not loudly, but as a large silent regression in exactly the images that
/// took the trouble to declare.
///
/// So the split is structural rather than cosmetic, and the legacy name keeps
/// the scope its one consumer already assumed. Two other consumers assumed it
/// too and narrowed BY HAND: `to_declared_qos_header` filters
/// `kind == Subscription` before emitting a row (a publisher and a subscription
/// on one topic would be two rows with one key), and ~~`_nros_qos_depth_env`~~ in
/// `cmake/NanoRosEntityFacts.cmake` took a MAX over the list to bill a
/// subscription's receive region (issue 1655 retired it onto
/// `nros_sizing_descriptor::max_subscription_depth`, which reads subscriptions
/// only). A depth for a kind none of them price
/// belongs in a variable none of them read.
fn render_declared_depths(d: &DeclaredDepths) -> String {
    let mut s = String::from(
        // History: phase-403 step 2.
        "# The DECLARED QoS history depths. Depth is a MULTIPLIER on\n\
         # the type bound above: the arena's per-subscription cost is\n\
         # `(depth + 1) * bound + (depth + 1) * 8`, measured at 86108 bytes for ten\n\
         # subscriptions at the ROS default depth 10 and 24516 at depth 1.\n\
         # A consumer that sizes from these must refuse while\n\
         # NROS_ENTITY_UNDECLARED_DEPTH_COUNT is non-zero: an endpoint that stated no\n\
         # depth has not opted in, and BOTH defaults are wrong -- 10 inflates an image\n\
         # that meant 1 tenfold, and 1 under-sizes one that took the default.\n",
    );
    s.push_str(&format!(
        "set(NROS_ENTITY_DECLARED_DEPTH_STATUS \"{}\")\n",
        d.tag()
    ));
    match d {
        DeclaredDepths::Refused { reason } => {
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_DEPTH_REASON \"{}\")\n",
                cmake_escape(reason)
            ));
            s.push_str(
                "# No depth table. A consumer that needs one must REFUSE -- a partial table\n\
                 # is indistinguishable from an image whose endpoints all took the default.\n",
            );
        }
        DeclaredDepths::Resolved {
            rows,
            undeclared,
            undeclared_subscriptions,
            undeclared_publishers,
        } => {
            let triples = |kind: EntityKind| -> Vec<String> {
                rows.iter()
                    .filter(|r| r.kind == kind)
                    .map(|r| format!("{}|{}={}", r.type_name, r.topic, r.depth))
                    .collect()
            };
            let subs = triples(EntityKind::Subscription);
            // phase-454 W8 -- which of those rows were DERIVED rather than
            // stated. The main list keeps carrying both, because its one
            // consumer (`subs_arena`) wants the size and a default is exactly
            // what a default is for. This is the provenance beside it, so a
            // reader that needs to distinguish them can, and nobody has to
            // recover it by diffing against the contract.
            let derived: Vec<String> = rows
                .iter()
                .filter(|r| r.source == DepthSource::DerivedFromRates)
                .map(|r| format!("{}|{}={}", r.type_name, r.topic, r.depth))
                .collect();
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_DEPTHS \"{}\")\n",
                subs.join(";")
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_DEPTH_COUNT {})\n",
                subs.len()
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT {undeclared})\n"
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION {undeclared_subscriptions})\n"
            ));
            // phase-454 W2 -- the publisher half, in its OWN names. See the
            // function's doc comment for why appending to the list above would
            // be a silent arena regression rather than an extension.
            let publishers = triples(EntityKind::Publisher);
            s.push_str(
                "# The PUBLISHER depths. A separate list because the one\n\
                 # above is the input to a SUBSCRIPTION term whose guard is\n\
                 # `declared.len() == <subscription count>`. Nothing prices these yet;\n\
                 # publisher-side retention for `transient_local` durability is what will.\n",
            );
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER \"{}\")\n",
                publishers.join(";")
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER {})\n",
                publishers.len()
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER {undeclared_publishers})\n"
            ));
            // phase-454 W8 (RFC-0100 D9) -- the DERIVED subset, always emitted.
            //
            // Emitted even when empty, which is every image today: an empty
            // list is the published fact "this image derived none", and leaving
            // the variable out would make it indistinguishable from an older
            // CLI that could not derive any. That distinction is the whole
            // reason the schema version below bumps.
            s.push_str(
                "# Which rows above were DERIVED from a `buffer: queue`\n\
                 # endpoint's publish and drain rates rather than STATED by the contract.\n\
                 # They are in the list above because a default is what the\n\
                 # arena wants; they are NOT in the declared-QoS header, because a default\n\
                 # must never become a `static_assert` a call site has to match.\n",
            );
            s.push_str(&format!(
                "set(NROS_ENTITY_DERIVED_DEPTHS \"{}\")\n",
                derived.join(";")
            ));
            s.push_str(&format!(
                "set(NROS_ENTITY_DERIVED_DEPTH_COUNT {})\n",
                derived.len()
            ));
        }
    }
    s
}

/// The other three QoS policies, as CMake -- phase-454 W3, issue 1256.
///
/// Publishes, per policy P in {RELIABILITY, DURABILITY, HISTORY}:
///
///   `NROS_ENTITY_DECLARED_QOS_STATUS`            resolved | refused
///   `NROS_ENTITY_DECLARED_QOS_REASON`            prose, when refused
///   `NROS_ENTITY_DECLARED_<P>`                   SUBSCRIPTION `type|topic=value`
///   `NROS_ENTITY_DECLARED_<P>_PUBLISHER`         the publisher list
///   `NROS_ENTITY_UNDECLARED_<P>_COUNT_SUBSCRIPTION`
///   `NROS_ENTITY_UNDECLARED_<P>_COUNT_PUBLISHER`
///
/// # Why one list per policy, and per kind
///
/// The grammar is `type|topic=value`, the SAME one the depth lists use, so a
/// consumer already has the parse. Packing three policies into one row would
/// need a second separator inside a field whose separator is already `|`, and
/// a cmake list whose elements contain the list separator is the class of bug
/// that reads as working until one topic is unusual.
///
/// Per KIND for the reason phase-454 W2 split the depth lists and issue 1227
/// split the counts before it: a consumer prices ONE kind, and a count over
/// both means one unannotated endpoint of the other kind pins it on its worst
/// case forever. The first consumer here will be XRCE's, whose two 64 KiB
/// `*_reliable_buf` are a per-SESSION cost gated on whether anything in the
/// image asked for `reliable` -- and that is a question about this image's
/// endpoints, not about a default.
///
/// Nothing reads these yet. They are wave W6's inputs, and W3's job is that the
/// fact stated in the contract reaches the build at all; see the module header
/// on why a declaration that is legal to write and silently dropped is the
/// worst of the three possible outcomes.
fn render_declared_qos(q: &DeclaredQos) -> String {
    let mut s = String::from(
        // History: phase-454 W3, issue 1256, RFC-0100 D6.
        "# The DECLARED QoS policies other than the depth.\n\
         # A contract has been able to state `reliability`, `durability` and `history`\n\
         # per endpoint since the schema had a `qos:` key; nano-ros read `depth` and\n\
         # dropped the rest, so `reliability: best_effort` was legal to write, legal to\n\
         # resolve, and read by nobody.\n\
         #\n\
         # ABSENCE IS NOT A VALUE. An endpoint missing from a list did not state that\n\
         # policy; it did not state `volatile`. A consumer that sizes from one must\n\
         # read the UNDECLARED count for ITS OWN policy and ITS OWN kind, and refuse on\n\
         # the safe side of its own question -- for XRCE's two 64 KiB reliable buffers\n\
         # the safe side is to assume RELIABLE and pay them.\n\
         #\n\
         # `history: keep_all` is NOT refused here. It refuses the DEPTH table above,\n\
         # because a KEEP_ALL queue has no static bound and a depth stated beside it\n\
         # prices nothing. The statement itself is well declared and a consumer that\n\
         # reads history (an XRCE STREAM_HISTORY, a Cyclone resource limit) must see\n\
         # it -- refusal is per fact, never global.\n",
    );
    s.push_str(&format!(
        "set(NROS_ENTITY_DECLARED_QOS_STATUS \"{}\")\n",
        q.tag()
    ));
    match q {
        DeclaredQos::Refused { reason } => {
            s.push_str(&format!(
                "set(NROS_ENTITY_DECLARED_QOS_REASON \"{}\")\n",
                cmake_escape(reason)
            ));
            s.push_str(
                "# No policy table. A consumer that needs one must REFUSE -- a partial table\n\
                 # is indistinguishable from an image whose endpoints all took the default.\n",
            );
        }
        DeclaredQos::Resolved { rows, .. } => {
            for policy in ALL_QOS_POLICY_KINDS {
                let infix = policy.cmake_infix();
                for (kind, suffix) in [
                    (EntityKind::Subscription, ""),
                    (EntityKind::Publisher, "_PUBLISHER"),
                ] {
                    let triples: Vec<String> = rows
                        .iter()
                        .filter(|r| r.kind == kind)
                        .filter_map(|r| {
                            r.spelling(*policy)
                                .map(|v| format!("{}|{}={v}", r.type_name, r.topic))
                        })
                        .collect();
                    s.push_str(&format!(
                        "set(NROS_ENTITY_DECLARED_{infix}{suffix} \"{}\")\n",
                        triples.join(";")
                    ));
                }
                for (kind, suffix) in [
                    (EntityKind::Subscription, "SUBSCRIPTION"),
                    (EntityKind::Publisher, "PUBLISHER"),
                ] {
                    // `undeclared` returns `None` only on a refusal, and this
                    // arm is the resolved one -- so the `unwrap_or` never fires
                    // and a 0 it wrote would be a lie. Spelled as a match so a
                    // future kind cannot silently become "0 undeclared".
                    let n = q
                        .undeclared(*policy, kind)
                        .expect("a resolved table counts both topic kinds");
                    s.push_str(&format!(
                        "set(NROS_ENTITY_UNDECLARED_{infix}_COUNT_{suffix} {n})\n"
                    ));
                }
            }
        }
    }
    s
}

/// A C string literal's body. The table's keys are ROS type and topic names, so
/// in practice nothing here needs escaping -- which is exactly why it is done
/// anyway: an unescaped quote or backslash reaching a generated header is a
/// compile error in a file nobody edits, and the fix would be invisible.
/// phase-446 W4 -- the parameter store, as CMake.
///
/// `NROS_PARAM_DECLARATION_STATUS` is always set. A number is set only when
/// every node declared, and a capacity some declared type needs gets NO
/// number at all: it gets `NROS_PARAM_NEEDS_<knob>` naming the parameter, and
/// the board supplies the number or `nros-params`' build script refuses. That
/// build script is the one place every rung (environment, Kconfig, the
/// `[knobs.params]` board rung) meets, so it is the one place the refusal can
/// be right on every lane.
fn render_param_store(p: &ParamDeclarations) -> String {
    let mut s = String::from(
        // History: phase-446 W4.
        "# The PARAMETER STORE, sized from the contract's `params:` and what the code declares.\n\
         # Every slot is as large as the largest value the limits allow, so a\n\
         # capacity no declared type uses is 0, and a capacity one does use comes\n\
         # from the BOARD -- a contract states names and types, never sizes.\n\
         # `absent` is not zero: an image whose contract declares no parameters\n\
         # keeps every store knob on its configured value.\n",
    );
    s.push_str(&format!(
        "set(NROS_PARAM_DECLARATION_STATUS \"{}\")\n",
        p.tag()
    ));
    if let ParamDeclarations::Refused { reason } = p {
        s.push_str(&format!(
            "set(NROS_PARAM_DECLARATION_REASON \"{}\")\n",
            cmake_escape(reason)
        ));
    }
    let Some(z) = p.sizing() else {
        return s;
    };
    s.push_str(&format!("set(NROS_PARAM_DECLARED_COUNT {})\n", z.declared));
    s.push_str(&format!(
        "# {} declared + one `{SEEDED_PARAMETER}` per node (seeded on every node).\n",
        z.declared
    ));
    s.push_str(&format!(
        "set(NROS_DERIVED_MAX_PARAMETERS {})\n",
        z.max_parameters
    ));
    s.push_str(&format!(
        "set(NROS_DERIVED_MAX_PARAM_NAME_LEN {})\n",
        z.max_param_name_len
    ));
    for (knob, cap) in z.capacities() {
        match cap {
            ParamCapacity::Unused => {
                s.push_str(&format!("set(NROS_DERIVED_{knob} 0)\n"));
            }
            ParamCapacity::NeededBy(d) => {
                // The carrier keeps its suffix; the knob a board states is
                // the registry's (renamed to bytes by phase-581 W5).
                let stated = match knob {
                    "MAX_STRING_VALUE_LEN" => "PARAMS_MAX_STRING_VALUE_BYTES",
                    "MAX_BYTE_ARRAY_LEN" => "PARAMS_MAX_BYTE_ARRAY_BYTES",
                    other => other,
                };
                s.push_str(&format!(
                    "# NROS_{stated}: `{}` on {} is declared `{}`, so the board states it.\n",
                    d.name,
                    d.node,
                    d.ty.as_str()
                ));
                s.push_str(&format!(
                    "set(NROS_PARAM_NEEDS_{knob} \"{}\")\n",
                    cmake_escape(&d.token())
                ));
            }
        }
    }
    // phase-446 F3 -- the parameter SERVICES. Not a buffer size: the size
    // also needs the capacities above, and those are the board's, so what
    // crosses is the part the contract decides. nros-node finishes it.
    if let Some(shapes) = p.service_shapes() {
        s.push_str(
            "# The PARAMETER SERVICES: per node, what the declared\n\
             # names and types put on the wire before any capacity, as\n\
             # params:name_bytes:prefixes:prefix_bytes:strings:byte_arrays:\n\
             # bool_arrays:word_arrays:string_arrays. nros-node bounds its\n\
             # service buffer from these and the store's RESOLVED capacities.\n",
        );
        s.push_str(&format!(
            "set(NROS_PARAM_SERVICE_SHAPE \"{}\")\n",
            ParamServiceShape::token(&shapes)
        ));
    }
    s
}

fn c_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Render one component's declared-QoS table as `nros_declared_qos_generated.h`.
///
/// A free function over a [`DeclaredQosHeaderTable`] rather than a method on the
/// inventory, because a configure with several SystemModels renders the UNION
/// of one table per model (issue 1564), which no single inventory holds.
/// Issue 1608 -- the PUBLISHER rows: the same two X-macro forms as the
/// subscription rows (`NROS_DECLARED_PUB_QOS_ROWS` for C++,
/// `NROS_DECLARED_PUB_QOS_ROWS_Q` for C), with the same columns, written by one
/// loop each so the two forms cannot say different things. Nothing at all when
/// no publisher declared a QoS, so a header for an image without one is
/// byte-identical to what it was.
fn render_declared_pub_qos_rows(s: &mut String, pub_rows: &[DeclaredQosHeaderRow]) {
    if pub_rows.is_empty() {
        return;
    }
    s.push_str(
        // History: Issue 1608.
        "\n/* The PUBLISHER rows, in lists of their own: the table is\n \
         * keyed (type, topic), and a publisher and a subscription on one pair are\n \
         * two endpoints with one key. Same columns and the same two forms as the\n \
         * subscription lists above: `rclcpp/detail/declared_qos.hpp` expands\n \
         * NROS_DECLARED_PUB_QOS_ROWS, `rclc/detail/declared_qos.h` the _Q form. */\n",
    );
    s.push_str("#define NROS_DECLARED_PUB_QOS_ROWS \\\n");
    for r in pub_rows {
        for ty in row_type_spellings(&r.type_name) {
            s.push_str(&format!(
                "    NROS_DECLARED_PUB_QOS_ROW(\"{}\", \"{}\", {}, {}, {}) \\\n",
                c_escape(&ty),
                c_escape(&r.topic),
                r.depth_literal(),
                r.reliability_token(),
                r.durability_token()
            ));
        }
    }
    s.push_str("    /* end */\n");
    s.push_str(
        "#define NROS_DECLARED_PUB_QOS_ROWS_Q(NROS_DECLARED_PUB_QOS_ROW_Q, \\\n        \
         rclc_q_type, rclc_q_topic) \\\n",
    );
    let mut n_rows = 0usize;
    for r in pub_rows {
        for ty in row_type_spellings(&r.type_name) {
            n_rows += 1;
            s.push_str(&format!(
                "    NROS_DECLARED_PUB_QOS_ROW_Q(\"{}\", \"{}\", {}, {}, {}, rclc_q_type, \
                 rclc_q_topic) \\\n",
                c_escape(&ty),
                c_escape(&r.topic),
                r.depth_literal(),
                r.reliability_token(),
                r.durability_token()
            ));
        }
    }
    s.push_str("    /* end */\n");
    s.push_str(&format!(
        "#define NROS_DECLARED_PUB_QOS_ROW_COUNT {n_rows}\n"
    ));
}

pub fn render_declared_qos_header(source: &str, table: &DeclaredQosHeaderTable) -> String {
    let mut s = String::new();
    // Written line by line, NOT as one `\`-continued literal: Rust strips the
    // leading whitespace after a line continuation, which silently ate the ` `
    // before every `*` and produced a comment block no C formatter would accept.
    for line in [
        // History: phase-403 step 2.
        "/* GENERATED by `nros dev image entity-inventory`. Do not edit.",
        " *",
        " * The QoS each subscription was DECLARED with, in the contract sidecar",
        " * beside the launch file that runs it (`sub: { <topic>: { qos: { ... } } }`),",
        " * or in an `EntityDecl` declaration's `@depth=N` attribute: its history",
        // issue 1256.
        " * DEPTH, and its RELIABILITY and DURABILITY.",
        " * `rclcpp/detail/declared_qos.hpp` expands this into a `constexpr` table and",
        " * `NROS_SUBSCRIBE` static_asserts the QoS it is handed against it, so a",
        " * declaration and an implementation that disagree fail the BUILD naming",
        " * the topic and both values. `rclc/detail/declared_qos.h` does the same for C.",
        " *",
        " * An ABSENT row is not depth 0 and not depth 10: it is \"nobody declared",
        " * this endpoint\", and nothing asserts against it. An undeclared COLUMN",
        " * (`-1`, `NROS_DQ_UNDECLARED`) is the same statement about one policy.",
        " *",
    ] {
        s.push_str(line);
        s.push('\n');
    }
    s.push_str(&format!(
        " * Source: {}\n */\n",
        source.replace("*/", "*_/")
    ));
    s.push_str("#ifndef NROS_DECLARED_QOS_GENERATED_H\n");
    s.push_str("#define NROS_DECLARED_QOS_GENERATED_H\n\n");

    match table {
        DeclaredQosHeaderTable::Refused { reason } => {
            // A refusal emits NO rows and says so in the file, on the rule the
            // rest of this module holds: a consumer reads a table this module
            // built or reads nothing. `NROS_DECLARED_QOS_ROWS` stays undefined,
            // so `declared_qos.hpp` compiles an empty table and every call site
            // keeps working unchecked.
            s.push_str("/* NO TABLE. The entity inventory refused to compose:\n *   ");
            s.push_str(&reason.replace('\n', "\n *   ").replace("*/", "*_/"));
            s.push_str("\n */\n");
            s.push_str("#define NROS_DECLARED_QOS_STATUS \"refused\"\n");
        }
        DeclaredQosHeaderTable::Resolved {
            rows,
            pub_rows,
            undeclared,
            depth_refused,
        } => {
            s.push_str("#define NROS_DECLARED_QOS_STATUS \"resolved\"\n");
            s.push_str(&format!(
                "/* {} of this image's depth-carrying endpoints declared no depth. */\n",
                undeclared
            ));
            s.push_str(&format!(
                "#define NROS_DECLARED_QOS_UNDECLARED_COUNT {undeclared}\n\n"
            ));
            if let Some(reason) = depth_refused {
                // RFC-0100 D6 -- a per-FACT refusal. The depth column is empty
                // because its arithmetic has no answer; the reliability and
                // durability columns below are still declarations, and still
                // checked.
                s.push_str("/* The DEPTH column is refused, and only it:\n *   ");
                s.push_str(&reason.replace('\n', "\n *   ").replace("*/", "*_/"));
                s.push_str("\n */\n");
                s.push_str("#define NROS_DECLARED_QOS_DEPTH_STATUS \"refused\"\n\n");
            }
            if rows.is_empty() {
                s.push_str(
                    "/* No subscription in this image declared a QoS, so there is no\n \
                     * table to assert against. NROS_DECLARED_QOS_ROWS stays undefined\n \
                     * -- an empty list and \"nobody said\" must not look alike. */\n",
                );
            } else {
                s.push_str(
                    "/* X-macro. `rclcpp/detail/declared_qos.hpp` defines NROS_DECLARED_QOS_ROW\n \
                     * and expands this; nothing else may. Columns: type, topic, depth\n \
                     * (-1 = undeclared), reliability, durability. The two policy\n \
                     * columns are bare TOKENS each consumer pastes onto a prefix of\n \
                     * its own, because C and C++ number those enums differently. */\n",
                );
                s.push_str("#define NROS_DECLARED_QOS_ROWS \\\n");
                for r in rows {
                    for ty in row_type_spellings(&r.type_name) {
                        s.push_str(&format!(
                            "    NROS_DECLARED_QOS_ROW(\"{}\", \"{}\", {}, {}, {}) \\\n",
                            c_escape(&ty),
                            c_escape(&r.topic),
                            r.depth_literal(),
                            r.reliability_token(),
                            r.durability_token()
                        ));
                    }
                }
                s.push_str("    /* end */\n");
                // phase-454 W10 -- the SAME rows, in the shape a C lookup can
                // consume. Not a second table: one loop below writes both, from
                // `rows`, so they cannot say different things.
                //
                // Why a second SPELLING is unavoidable. C++ reads the form above
                // by defining `NROS_DECLARED_QOS_ROW` and evaluating a
                // `constexpr` search over the array it builds. C has no
                // `constexpr`, so a C lookup has to be built by the
                // PREPROCESSOR -- and a macro parameter of the caller is not
                // substituted inside a separately-defined row macro: `#define
                // ROW(t, tp, d) ... q_type ...` sees `q_type` as an ordinary
                // identifier, never as LOOKUP's argument. Measured on gcc 15
                // and clang 20: `use of undeclared identifier 'q_type'`. The
                // query therefore has to travel THROUGH the list, which means
                // the list takes it.
                s.push_str(
                    // History: phase-454 W10.
                    "\n/* X-macro, QUERY form -- the same rows, with the\n \
                     * row macro AND the queried (type, topic) passed in, so\n \
                     * `rclc/detail/declared_qos.h` can expand the table into ONE constant\n \
                     * expression a C11 `_Static_assert` accepts. C++ reads the form\n \
                     * above; C reads this one. */\n",
                );
                s.push_str(
                    "#define NROS_DECLARED_QOS_ROWS_Q(NROS_DECLARED_QOS_ROW_Q, \\\n        \
                     rclc_q_type, rclc_q_topic) \\\n",
                );
                let mut n_rows = 0usize;
                for r in rows {
                    for ty in row_type_spellings(&r.type_name) {
                        n_rows += 1;
                        s.push_str(&format!(
                            "    NROS_DECLARED_QOS_ROW_Q(\"{}\", \"{}\", {}, {}, {}, rclc_q_type, \
                             rclc_q_topic) \\\n",
                            c_escape(&ty),
                            c_escape(&r.topic),
                            r.depth_literal(),
                            r.reliability_token(),
                            r.durability_token()
                        ));
                    }
                }
                s.push_str("    /* end */\n");
                s.push_str(&format!("#define NROS_DECLARED_QOS_ROW_COUNT {n_rows}\n"));
            }
            render_declared_pub_qos_rows(&mut s, pub_rows);
        }
    }
    s.push_str("\n#endif /* NROS_DECLARED_QOS_GENERATED_H */\n");
    s
}

/// Both spellings of a row's type -- the DDS-mangled `pkg::msg::dds_::Name_` a
/// generated message class carries as `TYPE_NAME`, then the ROS `pkg/msg/Name`
/// the declaration used -- or the one, when they coincide. The lookup is a
/// compile-time linear scan, so the second row costs nothing at runtime, and
/// which spelling a class carries is a property of the CODEGEN that produced it.
fn row_type_spellings(ros: &str) -> Vec<String> {
    let dds = dds_type_name(ros);
    if dds == ros {
        vec![dds]
    } else {
        vec![dds, ros.to_string()]
    }
}

/// CMake `set(... "...")` is quote- and backslash-sensitive, and a refusal
/// reason is multi-line prose.
fn cmake_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Issue 1649 -- how a refusal NAMES one image of a multi-entry runtime.
///
/// The sources are model PATHS, and a refusal reason is prose a sizing
/// descriptor carries: an absolute path there fails the portability check
/// (issue 0320) and took the whole D12 runtime descriptor with it -- measured
/// on `examples/workspaces/cpp` native with `params:` on one image, which
/// wrote NO runtime descriptor, so every consumer fell to its defaults. The
/// bringup directory and the model's file name say which image it is and are
/// the same in every checkout.
fn image_label(src: &str) -> String {
    let p = std::path::Path::new(src);
    match (p.parent().and_then(|d| d.file_name()), p.file_name()) {
        (Some(dir), Some(file)) if p.is_absolute() => {
            format!("{}/{}", dir.to_string_lossy(), file.to_string_lossy())
        }
        _ => src.to_string(),
    }
}

/// phase-556 W13 -- a test model that opts out of the stock node interfaces,
/// for a test about the application's own entities: without it every count
/// would carry the parameter services and the `/rosout` writers the default
/// adds.
/// phase-556 W13 -- the switch a test fixture naming `features` states: an
/// image either carries both stock node interfaces or neither, so a fixture
/// that names neither opts out (its baseline has no family), and one that
/// names either keeps the default, which is both.
#[cfg(test)]
pub(crate) fn stock_unless_named(
    features: &str,
) -> Option<nros_orchestration_ir::node_interfaces::NodeInterfaces> {
    if nros_orchestration_ir::node_interfaces::STOCK
        .iter()
        .any(|s| features.contains(s))
    {
        None
    } else {
        Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::None)
    }
}

#[cfg(test)]
pub(crate) fn bare_without_stock(
    m: ros_launch_manifest_model::SystemModel,
) -> nros_orchestration_ir::overlay::LoadedModel {
    let mut l = nros_orchestration_ir::overlay::LoadedModel::bare(m);
    l.overlay.node_interfaces = Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::None);
    l
}

/// Issue 2926 -- the actions either side of a merge declares, as `(kind,
/// name)` with the name's leading `/` trimmed.
fn declared_actions(a: &Declaration, b: &Declaration) -> Vec<(EntityKind, String)> {
    a.entities()
        .iter()
        .chain(b.entities())
        .filter(|e| matches!(e.kind, EntityKind::ActionServer | EntityKind::ActionClient))
        .filter_map(|e| {
            e.name
                .as_deref()
                .map(|n| (e.kind, n.trim_start_matches('/').to_string()))
        })
        .collect()
}

/// Issue 2926 -- whether `e` is one of the parts a declared action registers:
/// an endpoint under `<action>/_action/` of the role's kinds. A server's parts
/// are its `send_goal`, `cancel_goal` and `get_result` services and its
/// `status` and `feedback` publishers; a client's are the three matching
/// service clients and its `feedback` subscription. An endpoint of another
/// kind under that prefix is not a part and is kept.
fn is_part_of_declared_action(e: &EntityDecl, actions: &[(EntityKind, String)]) -> bool {
    let Some(name) = e.name.as_deref() else {
        return false;
    };
    let name = name.trim_start_matches('/');
    actions.iter().any(|(kind, action)| {
        let parts: &[EntityKind] = match kind {
            EntityKind::ActionServer => &[EntityKind::ServiceServer, EntityKind::Publisher],
            EntityKind::ActionClient => &[EntityKind::ServiceClient, EntityKind::Subscription],
            _ => &[],
        };
        parts.contains(&e.kind)
            && name
                .strip_prefix(action.as_str())
                .is_some_and(|rest| rest.starts_with("/_action/"))
    })
}

/// A declaration's entities by kind, without the parts of an action either
/// side declares whole (issue 2926).
fn by_kind_without_parts(
    d: &Declaration,
    actions: &[(EntityKind, String)],
) -> std::collections::BTreeMap<EntityKind, Vec<EntityDecl>> {
    let mut m: std::collections::BTreeMap<EntityKind, Vec<EntityDecl>> =
        std::collections::BTreeMap::new();
    for e in d.entities() {
        if is_part_of_declared_action(e, actions) {
            continue;
        }
        m.entry(e.kind).or_default().push(e.clone());
    }
    m
}

/// One instance's row: the contract row `model_row` (one launch node) floored
/// by the component's declaration `decl_row`, recorded under `component` with
/// `class`. An instance keyed by its NODE name records the registered
/// component in `class`, the convention a probe-stated model already uses
/// (phase-517 W5), so a per-component consumer can find every instance of it
/// ([`EntityInventory::instances_of`]).
fn merged_instance(
    decl_row: &ComponentEntities,
    model_row: &ComponentEntities,
    component: &str,
    class: &str,
) -> ComponentEntities {
    // A component the declaration says nothing about is NOT a zero, so
    // the model simply stands. `Declaration::None` IS a zero and the
    // max still holds.
    // Issue 2926 -- an action is ONE entity. A C or C++ action
    // registration reaches the probe as its parts (the server's three
    // services and two publishers, the client's three service clients
    // and feedback subscription), while a contract states the action
    // itself. Per kind they never meet, so the max kept both and every
    // pool counted the action twice: measured +8,960 bytes of arena on
    // a server image and +16,036 on a client, with the claim unchanged.
    // Once either side declares the action, its parts are dropped from
    // both, and the action prices them once.
    let actions = declared_actions(&decl_row.declaration, &model_row.declaration);
    let decl_kinds = by_kind_without_parts(&decl_row.declaration, &actions);
    let model_kinds = by_kind_without_parts(&model_row.declaration, &actions);

    let mut merged: Vec<EntityDecl> = Vec::new();
    let mut kinds: Vec<EntityKind> = decl_kinds
        .keys()
        .chain(model_kinds.keys())
        .copied()
        .collect();
    kinds.sort_by_key(|k| k.tag());
    kinds.dedup();
    for k in kinds {
        let d = decl_kinds.get(&k).map(Vec::as_slice).unwrap_or(&[]);
        let m = model_kinds.get(&k).map(Vec::as_slice).unwrap_or(&[]);
        let mut rows = floor_by_declaration(m, d);
        if k == EntityKind::ServiceClient {
            adopt_probe_facts(&mut rows, d);
        }
        merged.extend(rows);
    }

    ComponentEntities {
        pkg: decl_row.pkg.clone(),
        component: component.to_string(),
        class: class.to_string(),
        declaration: if merged.is_empty() {
            decl_row.declaration.clone()
        } else {
            Declaration::Stated(merged)
        },
    }
}

#[cfg(test)]
mod tests {
    /// Issue 2904 -- a declared managed-node count is what the inventory
    /// could not see: it turns the family on, prices that many machines, and
    /// never lowers a count the model already marked.
    #[test]
    fn a_declared_managed_node_count_prices_its_machines() {
        let none = InfraServices::from_features::<&str>(&[], 1);
        assert_eq!(
            none.with_declared_managed_nodes(None).lifecycle_machines(),
            0
        );
        let d = none.with_declared_managed_nodes(Some(2));
        assert!(d.lifecycle);
        assert_eq!(d.lifecycle_machines(), 2);
        assert_eq!(d.servers(1), 2 * LIFECYCLE_SERVICE_QUERYABLES);
        // phase-554 W4: on zenoh a machine's five servers share one queryable.
        assert_eq!(
            d.queryables(1),
            2 * nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES
        );
        let marked = InfraServices {
            managed_nodes: 3,
            lifecycle: true,
            ..InfraServices::default()
        };
        assert_eq!(
            marked
                .with_declared_managed_nodes(Some(2))
                .lifecycle_machines(),
            3
        );
        assert_eq!(
            InfraServices::from_features(&["lifecycle"], 1)
                .with_declared_managed_nodes(Some(0))
                .lifecycle_machines(),
            1,
            "0 is no statement: the family's one machine stands"
        );
    }

    use super::*;

    /// GitHub #7030 -- every tally over entity rows charges a counted row per
    /// creation. One row of each endpoint kind; with that row at `count: 2`
    /// (the rest at 1) each derived total must move by exactly one creation of
    /// that kind, and a total the kind does not feed must not move. The
    /// per-type receive count was the first tally found charging a counted
    /// row once; this table is what finds the next one.
    #[test]
    fn a_counted_row_moves_every_tally_by_one_creation() {
        const MSG: &str = "std_msgs/msg/String";
        const SRV: &str = "example_interfaces/srv/AddTwoInts";
        let rows = |doubled: Option<EntityKind>| -> EntityInventory {
            let row = |kind: EntityKind, ty: &str, name: &str| {
                let mut e = EntityDecl::bare(kind, Some(ty.into()), Some(name.into()));
                e.depth = Some(1);
                e.reliability = Some(QoSReliabilityPolicy::Reliable);
                e.history = Some(QoSHistoryPolicy::KeepLast);
                e.durability = Some(QoSDurabilityPolicy::TransientLocal);
                e.cardinality = Some(DeclaredCardinality {
                    created: Created::Init,
                    count: if doubled == Some(kind) { 2 } else { 1 },
                });
                e
            };
            let mut inv = EntityInventory::new("model");
            inv.insert(ComponentEntities {
                pkg: "demo".into(),
                component: "node".into(),
                class: "node".into(),
                declaration: Declaration::Stated(vec![
                    row(EntityKind::Publisher, MSG, "/out"),
                    row(EntityKind::Subscription, MSG, "/in"),
                    row(EntityKind::ServiceServer, SRV, "/add"),
                    row(EntityKind::ServiceClient, SRV, "/call"),
                ]),
            });
            inv
        };
        // Every tally a counted row can reach, as one comparable row.
        let tallies = |inv: &EntityInventory| -> BTreeMap<&'static str, usize> {
            let Derivation::Derived(k) = inv.derive() else {
                panic!("the fixture derives")
            };
            let sum = |t: ReceivedTypes| -> usize {
                t.types()
                    .expect("every fixture row is typed")
                    .iter()
                    .map(|(_, n)| n)
                    .sum()
            };
            let mut m = BTreeMap::new();
            for (kind, n) in &k.per_kind {
                m.insert(*kind, *n);
            }
            m.insert("max_cbs", k.max_cbs);
            m.insert("entity_total", k.entity_total);
            m.insert("max_subscribers", k.max_subscribers);
            m.insert("max_liveliness", k.max_liveliness);
            m.insert("max_cell_entities", k.max_cell_entities);
            m.insert("tl_publishers", *k.tl_publishers.stated().expect("stated"));
            m.insert("tl_slots", k.tl_slots);
            m.insert("subscribed_types", sum(inv.subscribed_types()));
            m.insert("received_types", sum(inv.received_types()));
            m.insert(
                "declared_depths",
                inv.declared_depths().rows().expect("resolves").len(),
            );
            m.insert(
                "declared_qos",
                inv.declared_qos().rows().expect("resolves").len(),
            );
            m
        };
        let base = tallies(&rows(None));
        for kind in [
            EntityKind::Publisher,
            EntityKind::Subscription,
            EntityKind::ServiceServer,
            EntityKind::ServiceClient,
        ] {
            let got = tallies(&rows(Some(kind)));
            let moved: BTreeMap<&str, usize> = got
                .iter()
                .filter(|(t, n)| base.get(*t) != Some(*n))
                .map(|(t, n)| (*t, n - base[t]))
                .collect();
            let tl = usize::from(kind == EntityKind::Publisher);
            let mut want: BTreeMap<&str, usize> = BTreeMap::from([
                (kind.tag(), 1),
                ("max_cbs", kind.callback_slots()),
                ("entity_total", 1),
                ("declared_depths", 1),
                ("declared_qos", 1),
                ("received_types", usize::from(kind.receives())),
                (
                    "subscribed_types",
                    usize::from(kind.receives_topic_sample()),
                ),
                (
                    "max_subscribers",
                    usize::from(kind == EntityKind::Subscription),
                ),
                ("tl_publishers", tl),
            ]);
            // The terms whose arithmetic is a pool's own, not a plain count:
            // asserted to MOVE, by whatever the pool charges one endpoint.
            for t in ["max_liveliness", "max_cell_entities", "tl_slots"] {
                if let Some(n) = moved.get(t) {
                    want.insert(t, *n);
                }
            }
            want.retain(|_, n| *n != 0);
            assert_eq!(moved, want, "{} at count 2", kind.tag());
            assert!(
                kind == EntityKind::Subscription || moved.contains_key("max_liveliness"),
                "{}: a counted endpoint is a liveliness token per creation: {moved:?}",
                kind.tag()
            );
        }

        // The merge with the probe: two probe rows are the two creations a
        // `count: 2` contract row already charges, so nothing is appended.
        let mut probe = EntityInventory::new("metadata");
        probe.insert(ComponentEntities {
            pkg: "demo".into(),
            component: "node".into(),
            class: "node".into(),
            declaration: Declaration::Stated(vec![
                EntityDecl::bare(EntityKind::Subscription, Some(MSG.into()), Some("a".into())),
                EntityDecl::bare(EntityKind::Subscription, Some(MSG.into()), Some("b".into())),
            ]),
        });
        let merged = probe.merged_per_kind_max(&rows(Some(EntityKind::Subscription)));
        let Derivation::Derived(k) = merged.derive() else {
            panic!("the merge derives")
        };
        assert_eq!(k.per_kind[EntityKind::Subscription.tag()], 2);
    }

    fn stated(pkg: &str, comp: &str, specs: &[&str]) -> ComponentEntities {
        let mut decls = Vec::new();
        for s in specs {
            decls.extend(EntityDecl::parse(s).expect("spec parses"));
        }
        ComponentEntities {
            pkg: pkg.to_string(),
            component: comp.to_string(),
            class: format!("{pkg}::{comp}"),
            declaration: Declaration::Stated(decls),
        }
    }

    /// The whole point: a publisher is declared, counted, and claims no slot.
    /// The two numbers differ and both are reported.
    #[test]
    fn a_publisher_is_inventoried_and_claims_no_callback_slot() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("p", "n", &["pub*3", "sub", "timer"]));
        let d = inv.derive();
        let k = d.knobs().expect("derived");
        assert_eq!(k.entity_total, 5);
        assert_eq!(k.max_cbs, 2, "3 publishers claim no slot; sub + timer do");
        assert_eq!(k.per_kind["publisher"], 3);
    }

    /// The refusal that makes an under-report impossible. One un-annotated
    /// component and the WHOLE image derives nothing -- not a total three
    /// components' worth short.
    #[test]
    fn one_undeclared_component_refuses_the_whole_image() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub", "timer"]));
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::Absent,
        });
        match inv.derive() {
            Derivation::Refused { reason } => {
                assert!(reason.contains("b::two"), "names the component: {reason}");
                // issue 1033 -- the remedy must be one the caller can still
                // perform. This asserted `ENTITIES NONE` for a phase after
                // phase-412 made `ENTITIES` a FATAL_ERROR, so the test held the
                // message to advice that could not be followed.
                assert!(
                    reason.contains("contract.yaml"),
                    "names a remedy that still exists: {reason}"
                );
                assert!(
                    !reason.contains("ENTITIES"),
                    "never names a retired keyword as the remedy: {reason}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        // And no transport may carry a number.
        assert!(!inv.to_cmake().contains("NROS_DERIVED_EXECUTOR_MAX_CBS"));
        assert_eq!(inv.to_env(), "");
    }

    /// phase-496 W1 (issue 1471) -- the contract-monitor tables follow the
    /// CONTRACT, per table, and only a model can say anything about them.
    ///
    /// The Autoware Safety Island's shape: 14 contracted publishers carrying
    /// `min_rate_hz` on one node and no subscriber declaring `max_outage_ms` ->
    /// 14 rate rows and 0 age rows, counted by the functions the entry
    /// emitters bake the tables with, and carried to cmake. A probe-only
    /// inventory states neither, so the crate default stands.
    /// Issue 1676 -- a contracted image's runtime creates a `/diagnostics`
    /// publisher (`nros::contract::DiagSink`) on the session's own node before
    /// any component exists. Both are counted, against the same model with the
    /// contract taken away; measured short by exactly these two on a native
    /// Rust talker, which then failed to create its own publisher.
    #[test]
    fn a_contracted_image_counts_its_diagnostics_reporter() {
        use ros_launch_manifest_model::{PubContract, SystemModel, TopicWiring};
        let mut plain = SystemModel::default();
        plain.structure.topics.insert(
            "/chatter".to_string(),
            TopicWiring {
                msg_type: "std_msgs/msg/Int32".to_string(),
                publishers: vec!["/talker/chatter".to_string()],
                subscribers: vec![],
                ..Default::default()
            },
        );
        let mut contracted = plain.clone();
        contracted.contracts.pub_endpoints.insert(
            "/talker/chatter".to_string(),
            PubContract {
                min_rate_hz: Some(5.0),
                ..Default::default()
            },
        );
        let p = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(plain.clone()),
        )
        .expect("wiring described");
        let c = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(contracted.clone()),
        )
        .expect("wiring described");
        assert_eq!((p.contract_reporters(), c.contract_reporters()), (0, 1));
        let (pd, cd) = (p.derive(), c.derive());
        let (pk, ck) = (pd.knobs().expect("derived"), cd.knobs().expect("derived"));
        assert_eq!(ck.max_publishers, pk.max_publishers + 1, "the reporter");
        // RFC-0128 D8 -- the reporter opens on the primary node, so it
        // claims no node-table slot of its own.
        assert_eq!(ck.max_nodes, pk.max_nodes, "it lives on the primary node");
    }

    /// Issue 1729 -- `realtime-rust`'s `derived_bringup`, measured: two nodes,
    /// each with one `min_rate_hz` publisher, and NO authored `[tasks.*]`.
    /// `nros::main!` derives a `derived-<node>` sched task per node and installs a
    /// monitor table -- and arms a `/diagnostics` reporter -- on EACH sched task's
    /// executor, so the image creates four publishers. The authored-sched-task count
    /// (zero) said one reporter, the pool was sized three, and the second
    /// sched task's `/ctrl` failed `PublisherCreationFailed` at boot.
    #[test]
    fn a_single_executor_multi_node_contract_counts_a_reporter_per_derivable_sched_task() {
        use ros_launch_manifest_model::{PubContract, SystemModel, TopicWiring};
        let mut m = SystemModel::default();
        for (node, topic) in [("control_node", "ctrl"), ("telem_node", "telem")] {
            let ep = format!("/{node}/{topic}");
            m.structure.topics.insert(
                format!("/{topic}"),
                TopicWiring {
                    msg_type: "std_msgs/msg/Int32".to_string(),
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
        }
        let inv = EntityInventory::from_model(
            "img",
            &crate::entity_inventory::bare_without_stock(m.clone()),
        )
        .expect("wiring described");
        assert_eq!(inv.sched_tasks(), 0, "the bringup authors no sched tasks");
        assert_eq!(inv.executor_bound(), 2, "one derivable sched task per node");
        assert_eq!(
            inv.contract_reporters(),
            2,
            "one reporter per sched task executor"
        );
        let d = inv.derive();
        let k = d.knobs().expect("derived");
        assert_eq!(k.max_publishers, 4, "two topics plus two reporters: {k:?}");

        // Bounded by the rows: an executor with no row arms no reporter, so two
        // components and ONE contracted row is one reporter, not two.
        let mut one_row = m.clone();
        one_row.contracts.pub_endpoints.remove("/telem_node/telem");
        let inv = EntityInventory::from_model(
            "img",
            &crate::entity_inventory::bare_without_stock(one_row.clone()),
        )
        .expect("wiring described");
        assert_eq!(inv.contract_reporters(), 1);
    }

    #[test]
    fn the_monitor_tables_follow_the_contract() {
        use ros_launch_manifest_model::{PubContract, SystemModel, TopicWiring};
        let mut m = SystemModel::default();
        for i in 0..14 {
            let ep = format!("/island/mrm/out_{i}");
            m.structure.topics.insert(
                format!("/out_{i}"),
                TopicWiring {
                    msg_type: "std_msgs/msg/String".to_string(),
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
        }
        let inv = EntityInventory::from_model(
            "island",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("wiring described");
        assert_eq!(inv.monitor_rows(), Some((14, 0)));
        let k = inv.derive();
        let k = k.knobs().expect("derived");
        assert_eq!((k.max_monitors, k.max_age_monitors), (Some(14), Some(0)));
        let c = inv.to_cmake();
        assert!(
            c.contains("set(NROS_DERIVED_EXECUTOR_MAX_MONITORS 14)\n"),
            "{c}"
        );
        assert!(
            c.contains("set(NROS_DERIVED_EXECUTOR_MAX_AGE_MONITORS 0)\n"),
            "{c}"
        );

        // Merged with a probe (which saw no contract), the model's count wins.
        let mut probe = EntityInventory::new("probe");
        probe.insert(stated("a", "talker", &["publisher", "timer"]));
        assert_eq!(probe.monitor_rows(), None);
        assert_eq!(
            probe.merged_per_kind_max(&inv).monitor_rows(),
            Some((14, 0))
        );

        // No model, no count: nothing is carried and the crate default stands.
        let pk = probe.derive();
        let pk = pk.knobs().expect("derived");
        assert_eq!((pk.max_monitors, pk.max_age_monitors), (None, None));
        assert!(!probe.to_cmake().contains("EXECUTOR_MAX_MONITORS"));
        let sidecar = crate::leaf_entity_env::render_env_sidecar(
            pk,
            &crate::leaf_payload_classes::PayloadClasses::Refused {
                reason: "test".into(),
            },
            &crate::leaf_take_buffer::TakeBuffer::Refused {
                reason: "test".into(),
            },
            "test",
        );
        assert!(!sidecar.contains("MONITORS"), "{sidecar}");
        // ... and with one, the sidecar road carries both.
        let sidecar = crate::leaf_entity_env::render_env_sidecar(
            k,
            &crate::leaf_payload_classes::PayloadClasses::Refused {
                reason: "test".into(),
            },
            &crate::leaf_take_buffer::TakeBuffer::Refused {
                reason: "test".into(),
            },
            "test",
        );
        assert!(
            sidecar.contains("NROS_EXECUTOR_MAX_MONITORS = \"14\""),
            "{sidecar}"
        );
        assert!(
            sidecar.contains("NROS_EXECUTOR_MAX_AGE_MONITORS = \"0\""),
            "{sidecar}"
        );
    }

    /// phase-519 W3b -- each subscription row carries ITS OWN declared
    /// arrival rate, in millihertz, and a subscription that declares none
    /// carries none.
    #[test]
    fn each_subscription_row_carries_its_own_declared_arrival_curve() {
        let m: ros_launch_manifest_model::SystemModel = serde_yaml_ng::from_str(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /fast:
      type: std_msgs/msg/Int32
      sub: [/listener/fast]
    /plain:
      type: std_msgs/msg/Int32
      sub: [/listener/plain]
contracts:
  sub_endpoints:
    /listener/fast:
      arrival_curve: { rate_hz: 12.5, burst: 4 }
"#,
        )
        .expect("model fixture parses");
        let inv = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("wiring described");
        let rate_of = |topic: &str| {
            inv.components()
                .iter()
                .flat_map(|c| c.declaration.entities())
                .find(|e| e.topic() == Some(topic))
                .unwrap_or_else(|| panic!("no row for {topic}"))
                .arrival_rate
                .map(RateMilliHz::milli_hz)
        };
        assert_eq!(rate_of("/fast"), Some(12_500));
        assert_eq!(rate_of("/plain"), None);
    }

    /// phase-462 W6b -- the zenoh read-task budget is derived from the
    /// subscriber with the largest declared `rate_hz x burst`, and only when
    /// one declares an arrival curve.
    #[test]
    fn the_read_task_budget_follows_the_declared_arrival_curve() {
        let m: ros_launch_manifest_model::SystemModel = serde_yaml_ng::from_str(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /fast:
      type: std_msgs/msg/Int32
      sub: [/listener/fast]
    /bursty:
      type: std_msgs/msg/Int32
      sub: [/listener/bursty]
    /plain:
      type: std_msgs/msg/Int32
      sub: [/listener/plain]
contracts:
  sub_endpoints:
    /listener/fast:
      arrival_curve: { rate_hz: 200, burst: 4 }
    /listener/bursty:
      arrival_curve: { rate_hz: 50, burst: 20 }
"#,
        )
        .expect("model fixture parses");
        let inv = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("wiring described");
        // 200 x 4 = 800 < 50 x 20 = 1000, so the bursty one sizes the task:
        // FRAMES = 20, REST = 20 x 10^6 / 50 = 400000 us.
        let want = RxTaskBudget {
            frames: 20,
            rest_us: 400_000,
        };
        assert_eq!(inv.rx_task_budget(), Some(want));
        let d = inv.derive();
        let k = d.knobs().expect("derived");
        assert_eq!(k.rx_task_budget, Some(want));
        let c = inv.to_cmake();
        assert!(
            c.contains("set(NROS_DERIVED_ZENOH_RX_TASK_BUDGET_FRAMES 20)\n"),
            "{c}"
        );
        assert!(
            c.contains("set(NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US 400000)\n"),
            "{c}"
        );
        let sidecar = crate::leaf_entity_env::render_env_sidecar(
            k,
            &crate::leaf_payload_classes::PayloadClasses::Refused {
                reason: "test".into(),
            },
            &crate::leaf_take_buffer::TakeBuffer::Refused {
                reason: "test".into(),
            },
            "test",
        );
        // NOT a sidecar key: a wire knob's cargo `[env]` row would be the
        // environment rung and outrank a board's stated value. The cargo roads
        // read it off the sizing descriptor instead.
        assert!(!sidecar.contains("RX_TASK_BUDGET"), "{sidecar}");

        // A probe saw no contract; merged with the model, the model's wins.
        let mut probe = EntityInventory::new("probe");
        probe.insert(stated("a", "listener", &["timer"]));
        assert_eq!(probe.rx_task_budget(), None);
        assert_eq!(probe.merged_per_kind_max(&inv).rx_task_budget(), Some(want));

        // No arrival curve declared: nothing derived, nothing rendered.
        let mut bare = m.clone();
        for c in bare.contracts.sub_endpoints.values_mut() {
            c.arrival_curve = None;
        }
        let inv = EntityInventory::from_model(
            "img",
            &nros_orchestration_ir::overlay::LoadedModel::bare(bare),
        )
        .expect("wiring described");
        assert_eq!(inv.rx_task_budget(), None);
        let d = inv.derive();
        assert_eq!(d.knobs().expect("derived").rx_task_budget, None);
        let c = inv.to_cmake();
        assert!(!c.contains("RX_TASK_BUDGET"), "{c}");
    }

    /// phase-462 W6b -- the arithmetic: `REST = burst x 10^6 / rate_hz`,
    /// rounded and clamped into the Kconfig range, and the merge keeps the
    /// heavier PAIR.
    #[test]
    fn the_read_task_budget_rounds_clamps_and_merges_as_a_pair() {
        let b = |frames, rest_us| RxTaskBudget { frames, rest_us };
        assert_eq!(
            RxTaskBudget::from_arrival_curve(200.0, 4),
            Some(b(4, 20_000))
        );
        assert_eq!(
            RxTaskBudget::from_arrival_curve(3.0, 1),
            Some(b(1, 333_333))
        );
        // A rest past 1 s clamps to the Kconfig ceiling.
        assert_eq!(
            RxTaskBudget::from_arrival_curve(0.5, 4),
            Some(b(4, 1_000_000))
        );
        // A rest under 1 us clamps to its floor.
        assert_eq!(RxTaskBudget::from_arrival_curve(1e9, 1), Some(b(1, 1)));
        assert_eq!(RxTaskBudget::from_arrival_curve(0.0, 4), None);
        assert_eq!(RxTaskBudget::from_arrival_curve(f64::NAN, 4), None);
        assert_eq!(RxTaskBudget::from_arrival_curve(10.0, 0), None);
        // 200 Hz x 4 (load 800) against 50 Hz x 20 (load 1000).
        let light = b(4, 20_000);
        let heavy = b(20, 400_000);
        assert_eq!(RxTaskBudget::larger(Some(light), Some(heavy)), Some(heavy));
        assert_eq!(RxTaskBudget::larger(Some(heavy), Some(light)), Some(heavy));
        assert_eq!(RxTaskBudget::larger(None, Some(light)), Some(light));
        assert_eq!(RxTaskBudget::larger(None, None), None);
    }

    /// phase-462 W6c -- a listener with two declared arrival curvees (the bursty one
    /// sizes the task) and, optionally, an authored `execution` block.
    fn arrival_model(execution: &str) -> EntityInventory {
        let m: ros_launch_manifest_model::SystemModel = serde_yaml_ng::from_str(&format!(
            r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /listener:
      {{ scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }}
  topics:
    /fast:
      type: std_msgs/msg/Int32
      sub: [/listener/fast]
    /bursty:
      type: std_msgs/msg/Int32
      sub: [/listener/bursty]
contracts:
  sub_endpoints:
    /listener/fast:
      arrival_curve: {{ rate_hz: 200, burst: 4 }}
    /listener/bursty:
      arrival_curve: {{ rate_hz: 50, burst: 20 }}
{execution}
"#
        ))
        .expect("model fixture parses");
        EntityInventory::from_model("img", &nros_orchestration_ir::overlay::LoadedModel::bare(m))
            .expect("wiring described")
    }

    fn cost(frame_cost_us: u32, floor_us: Option<u32>) -> Option<RxFrameCost> {
        Some(RxFrameCost {
            frame_cost_us,
            floor_us,
        })
    }

    /// phase-462 W6c -- the board's per-frame cost `c` enters the derivation
    /// as RFC-0074 states it, `REST = burst x (10^6/rate_hz - c)`, on every
    /// projection the W6b pair reached; and a board that states none leaves
    /// the pair EXACTLY W6b's.
    #[test]
    fn the_board_frame_cost_shortens_the_rest_and_absent_keeps_it_identical() {
        let w6b = RxTaskBudget {
            frames: 20,
            rest_us: 400_000,
        };
        let mut inv = arrival_model("");
        assert_eq!(inv.rx_task_budget(), Some(w6b));
        let before = inv.to_cmake();
        // `None` is "the board states none": nothing moves, byte for byte.
        inv.set_board_rx_cost(None);
        assert_eq!(inv.rx_task_budget(), Some(w6b));
        assert_eq!(inv.to_cmake(), before);
        assert_eq!(inv.check_rx_arrival(), Ok(RxArrivalCheck::NoBoardCost));
        assert_eq!(RxArrivalCheck::NoBoardCost.statement(), None);

        // c = 940 us (RFC-0074's mps2-an385 lane): 20 x (20000 - 940).
        inv.set_board_rx_cost(cost(940, Some(11_000)));
        let with_c = RxTaskBudget {
            frames: 20,
            rest_us: 381_200,
        };
        assert_eq!(inv.rx_task_budget(), Some(with_c));
        assert_eq!(
            inv.derive().knobs().expect("derived").rx_task_budget,
            Some(with_c)
        );
        let c = inv.to_cmake();
        assert!(
            c.contains("set(NROS_DERIVED_ZENOH_RX_TASK_BUDGET_REST_US 381200)\n"),
            "{c}"
        );
        // The cost rides a merge with a probe that saw no contract.
        let mut probe = EntityInventory::new("probe");
        probe.insert(stated("a", "listener", &["timer"]));
        assert_eq!(
            probe.merged_per_kind_max(&inv).rx_task_budget(),
            Some(with_c)
        );

        // `c = 0` is `from_arrival_curve` exactly, across the clamps.
        for (rate, burst) in [(200.0, 4), (3.0, 1), (0.5, 4), (1e9, 1), (33.3, 7)] {
            assert_eq!(
                RxTaskBudget::from_arrival_curve_with_cost(rate, burst, 0),
                RxTaskBudget::from_arrival_curve(rate, burst),
                "{rate} Hz x {burst}"
            );
        }
    }

    /// phase-462 W6c -- RFC-0074 constraint 1, `rate_hz <= 10^6 / c`, refused
    /// naming the subscriber, its declaration, the board fact and the ceiling;
    /// with its negative control just under the ceiling, and a stated `c = 0`
    /// refused as the unstated value written as a measurement.
    #[test]
    fn a_rate_the_board_cannot_receive_is_refused_naming_the_subscriber() {
        let decl = |rate_hz| {
            vec![DeclaredArrivalCurve {
                endpoint: "/listener/cmd".into(),
                rate_hz,
                burst: 1,
            }]
        };
        // c = 940 us: the board receives at most 10^6 / 940 = 1063.8 msg/s.
        let err = check_rx_arrival(&decl(2000.0), cost(940, None), None)
            .expect_err("2000 Hz is above what a 940 us frame cost admits");
        for want in [
            "/listener/cmd",
            "rate_hz: 2000",
            "1063.8 msg/s",
            "frame_cost_us = 940",
            "pace the topic at the router",
        ] {
            assert!(err.contains(want), "missing `{want}`: {err}");
        }
        // Negative control: 1000 Hz fits under the same ceiling.
        let ok = check_rx_arrival(&decl(1000.0), cost(940, None), None).expect("1000 Hz fits");
        let RxArrivalCheck::Checked { budget, .. } = &ok else {
            panic!("expected a checked declaration, got {ok:?}");
        };
        // 1 x (1000 - 940) = 60 us.
        assert_eq!(budget.rest_us, 60);
        // ...and 2000 Hz is fine on a board that states no cost (W6b).
        assert_eq!(
            check_rx_arrival(&decl(2000.0), None, None),
            Ok(RxArrivalCheck::NoBoardCost)
        );
        // A stated zero is refused, naming the table.
        let zero = check_rx_arrival(&decl(10.0), cost(0, None), None)
            .expect_err("a stated zero cost is refused");
        assert!(zero.contains("`[board.rx] frame_cost_us = 0`"), "{zero}");
        // The board's cost and no arrival curve: nothing to check, nothing said.
        assert_eq!(
            check_rx_arrival(&[], cost(940, None), None),
            Ok(RxArrivalCheck::NoArrivalCurve)
        );
    }

    /// phase-462 W6c -- RFC-0074 constraint 2, `c x FRAMES + floor <= slack`
    /// of the tightest authored sched task, read off the model: refused naming the
    /// sched task, its deadline and budget, the occupancy and the largest burst that
    /// fits -- with its negative control one floor smaller.
    #[test]
    fn a_burst_longer_than_the_tightest_sched_task_slack_is_refused() {
        // `ctrl`: 10 ms period, 2 ms budget, so 8000 us of slack; `slow` is
        // looser and does not bind.
        let sched_tasks = "execution:\n  tasks:\n    ctrl: { period: 10ms, budget: 2ms }\n    \
                     slow: { period: 100ms, budget: 5ms }\n";
        let mut inv = arrival_model(sched_tasks);
        assert_eq!(
            inv.tightest_sched_task,
            Some(SchedTaskSlack {
                sched_task: "ctrl".into(),
                deadline_us: 10_000,
                budget_us: Some(2_000),
                slack_us: 8_000,
            })
        );
        // FRAMES = 20 (the bursty subscriber): 20 x 300 + 3000 = 9000 > 8000.
        inv.set_board_rx_cost(cost(300, Some(3_000)));
        let err = inv
            .check_rx_arrival()
            .expect_err("a 9000 us burst cannot fit an 8000 us slack");
        for want in [
            "/listener/bursty",
            "20 frames back to back",
            "3000 us floor",
            "9000 us",
            "sched task `ctrl`",
            "slack of 8000 us (deadline 10000 - budget 2000)",
            "at most 16",
        ] {
            assert!(err.contains(want), "missing `{want}`: {err}");
        }
        // Negative control: a 1000 us floor fits (20 x 300 + 1000 = 7000).
        inv.set_board_rx_cost(cost(300, Some(1_000)));
        let ok = inv.check_rx_arrival().expect("7000 us fits 8000 us");
        let RxArrivalCheck::Checked {
            occupancy_us,
            slack,
            ..
        } = &ok
        else {
            panic!("expected a checked declaration, got {ok:?}");
        };
        assert_eq!(*occupancy_us, 7_000);
        assert!(matches!(slack, SlackVerdict::Within(t) if t.sched_task == "ctrl"));
        let line = ok.statement().expect("a checked declaration is stated");
        assert!(
            line.contains("within sched task `ctrl`'s slack of 8000 us"),
            "{line}"
        );

        // A sched task with no `budget` is checked against its whole deadline -- an
        // upper bound of its slack, and SAID so.
        let mut loose = arrival_model("execution:\n  tasks:\n    ctrl: { period: 10ms }\n");
        loose.set_board_rx_cost(cost(300, Some(3_000)));
        let line = loose
            .check_rx_arrival()
            .expect("9000 us fits a 10000 us deadline")
            .statement()
            .expect("stated");
        assert!(line.contains("UPPER bound"), "{line}");
    }

    /// phase-462 W6c -- an image whose model states no sched task timing has no
    /// slack to check against. That is STATED (a `NOT CHECKED` line the road
    /// prints), never a guessed slack and never silence; the rate check still
    /// runs.
    #[test]
    fn the_slack_check_is_stated_as_not_checked_without_sched_task_timing() {
        let mut inv = arrival_model("");
        assert_eq!(inv.tightest_sched_task, None);
        inv.set_board_rx_cost(cost(940, Some(11_000)));
        let check = inv.check_rx_arrival().expect("the rates fit 1063.8 msg/s");
        let RxArrivalCheck::Checked {
            occupancy_us,
            slack: SlackVerdict::NotChecked(why),
            ..
        } = &check
        else {
            panic!("expected the slack check to be NOT CHECKED, got {check:?}");
        };
        // 20 x 940 + 11000.
        assert_eq!(*occupancy_us, 29_800);
        assert!(why.contains("no sched task"), "{why}");
        let line = check.statement().expect("stated, never silent");
        assert!(line.contains("NOT CHECKED"), "{line}");
        // A sched task with neither deadline nor period has no slack either.
        let classless = arrival_model("execution:\n  tasks:\n    ctrl: { class: best_effort }\n");
        assert_eq!(classless.tightest_sched_task, None);
    }

    /// Issue 1198 — the executor's two FIXED TABLES follow the declaration.
    ///
    /// Deltas rather than absolutes where it matters: the point is that the
    /// numbers MOVE with what the image says, because the defect was that they
    /// did not — 4 node slots and 8 scheduling-context slots in every image,
    /// identical to the byte across leaves whose declarations differ.
    #[test]
    fn the_fixed_tables_follow_the_declaration() {
        let mut one = EntityInventory::new("test");
        one.insert(stated("a", "talker", &["publisher", "timer"]));
        let k = one.derive();
        let k = k.knobs().expect("derived");
        assert_eq!(k.max_nodes, 1, "one component is one node slot");
        // Slot 0 is RESERVED for the default Fifo context, so a single-node
        // image with no authored sched tasks still needs two.
        assert_eq!(k.max_sc, 2, "the reserved slot 0 plus this image's one");

        let mut three = EntityInventory::new("test");
        three.insert(stated("a", "one", &["timer"]));
        three.insert(stated("b", "two", &["timer"]));
        three.insert(stated("c", "three", &["timer"]));
        let k3 = three.derive();
        let k3 = k3.knobs().expect("derived");
        assert_eq!(k3.max_nodes, 3);
        assert_eq!(k3.max_sc, 4);

        // An AUTHORED sched task table outranks the node count when it is larger:
        // the C/C++ entry pack creates one scheduling context per sched task, and a
        // two-node image on five sched tasks needs five.
        let mut with_sched_tasks = EntityInventory::new("test");
        with_sched_tasks.insert(stated("a", "one", &["timer"]));
        with_sched_tasks.insert(stated("b", "two", &["timer"]));
        with_sched_tasks.set_sched_tasks(5);
        assert_eq!(
            with_sched_tasks.derive().knobs().expect("derived").max_sc,
            6,
            "five sched tasks is five contexts, plus the reserved slot 0"
        );
        // ... and never LOWERS it: a bringup that authors no sched tasks can still
        // resolve one per node (`derive_sched_tasks_from_contracts`).
        assert_eq!(
            with_sched_tasks
                .derive()
                .knobs()
                .expect("derived")
                .max_nodes,
            2,
            "sched tasks do not change the node table"
        );
    }

    /// The other half of issue 1198: the numbers reach the CARRIER a build
    /// reads, not just the struct. `MAX_NODES` was correct on this road's
    /// producer for two phases while nothing carried it, and `MAX_SC` was not
    /// published at all.
    #[test]
    fn the_fixed_tables_reach_both_cargo_roads() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "talker", &["publisher", "timer"]));
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_DERIVED_EXECUTOR_MAX_NODES 1)"), "{c}");
        assert!(c.contains("set(NROS_DERIVED_EXECUTOR_MAX_SC 2)"), "{c}");

        let k = inv.derive();
        let k = k.knobs().expect("derived");
        let sidecar = crate::leaf_entity_env::render_env_sidecar(
            k,
            &crate::leaf_payload_classes::PayloadClasses::Refused {
                reason: "test".into(),
            },
            &crate::leaf_take_buffer::TakeBuffer::Refused {
                reason: "test".into(),
            },
            "test",
        );
        assert!(
            sidecar.contains("NROS_EXECUTOR_MAX_NODES = \"1\""),
            "{sidecar}"
        );
        assert!(
            sidecar.contains("NROS_EXECUTOR_MAX_SC = \"2\""),
            "{sidecar}"
        );
    }

    /// Issue 0900 — the heavy-slot count is what stops a talker carrying an
    /// arena sized for an entity it does not have.
    ///
    /// Asserted through `to_env`, not just the struct field: the env projection
    /// is the only thing a build ever reads, and the derivation was correct for
    /// two phases while nothing lowered it.
    #[test]
    fn only_action_entities_claim_a_heavy_arena_slot() {
        // A talker: publisher (no slot at all) + timer. Nothing heavy.
        let mut talker = EntityInventory::new("test");
        talker.insert(stated("a", "talker", &["publisher", "timer"]));
        assert_eq!(
            talker.to_env(),
            "NROS_EXECUTOR_MAX_CBS=1\nNROS_EXECUTOR_ACTION_CLIENTS=0\n\
             NROS_RUNTIME_MAX_CELL_ENTITIES=1\n",
            "a pub/sub-only image must budget no slot at the action size"
        );

        // An action CLIENT is heavy.
        let mut client = EntityInventory::new("test");
        client.insert(stated("a", "client", &["timer", "action_client"]));
        assert_eq!(client.derive().knobs().expect("derived").heavy_slots, 1);

        // So is an action SERVER, though the knob is named for clients: the
        // arena stores `ActionServerArenaEntry`, so advising a server image to
        // zero the knob would trade the saving for `BufferTooSmall`.
        let mut server = EntityInventory::new("test");
        server.insert(stated("a", "server", &["action_server"]));
        assert_eq!(
            server.derive().knobs().expect("derived").heavy_slots,
            1,
            "an action server occupies a heavy slot too"
        );

        // A service client/server is NOT heavy — the nearest miss, and the one
        // a name-based rule would get wrong.
        let mut svc = EntityInventory::new("test");
        svc.insert(stated("a", "svc", &["service_client", "service_server"]));
        assert_eq!(svc.derive().knobs().expect("derived").heavy_slots, 0);
    }

    /// "Creates nothing" and "did not say" are different claims, and only the
    /// first one lets the image derive.
    #[test]
    fn an_explicit_none_is_an_answer_and_absence_is_not() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub"]));
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::None,
        });
        let d = inv.derive();
        assert_eq!(d.knobs().expect("derived").max_cbs, 1);
    }

    /// An image with no components is a refusal, not a zero. A zero would be a
    /// perfectly plausible `MAX_CBS` and it would fail the first registration.
    #[test]
    fn an_empty_image_refuses_rather_than_deriving_zero() {
        let inv = EntityInventory::new("test");
        assert!(matches!(inv.derive(), Derivation::Refused { .. }));
        assert!(!inv.to_json().contains("\"max_cbs\""));
    }

    /// An unknown kind is an ERROR at parse time, never a skipped row: a
    /// skipped row is exactly an under-report wearing a typo.
    #[test]
    fn an_unknown_kind_is_rejected_rather_than_skipped() {
        let err = EntityDecl::parse("subscribtion:std_msgs/msg/Int32").unwrap_err();
        assert!(err.contains("unknown entity kind"), "{err}");
        assert!(err.contains("subscription"), "names the legal set: {err}");
    }

    #[test]
    fn a_declaration_carries_its_type_and_name() {
        let d = EntityDecl::parse("sub:nav_msgs/msg/Odometry:/localization/kinematic_state")
            .unwrap()
            .remove(0);
        assert_eq!(d.kind, EntityKind::Subscription);
        assert_eq!(d.type_name.as_deref(), Some("nav_msgs/msg/Odometry"));
        assert_eq!(d.name.as_deref(), Some("/localization/kinematic_state"));
    }

    #[test]
    fn a_repeat_count_of_zero_is_rejected() {
        assert!(EntityDecl::parse("timer*0").is_err());
    }

    // -----------------------------------------------------------------
    // phase-403 step 2 -- the QoS DEPTH.
    // -----------------------------------------------------------------

    /// The grammar, in the spelling the design fixed: a NAMED attribute after
    /// the positional fields, so reliability/history/durability can follow
    /// without another grammar change, and so a fourth positional can never be
    /// ambiguous against a topic.
    #[test]
    fn a_depth_attaches_as_a_named_attribute() {
        let d =
            EntityDecl::parse("sub:nav_msgs/msg/Odometry:/localization/kinematic_state@depth=10")
                .unwrap()
                .remove(0);
        assert_eq!(d.kind, EntityKind::Subscription);
        assert_eq!(d.type_name.as_deref(), Some("nav_msgs/msg/Odometry"));
        assert_eq!(
            d.name.as_deref(),
            Some("/localization/kinematic_state"),
            "the attribute must not be left on the end of the topic"
        );
        assert_eq!(d.depth, Some(10));
    }

    /// ABSENCE IS NOT ZERO -- the rule the whole inventory turns on, restated
    /// one level down. `None` means nobody said; a size consumer refuses on it.
    #[test]
    fn an_undeclared_depth_is_none_and_never_zero() {
        let d = EntityDecl::parse("sub:std_msgs/msg/Int32:/t")
            .unwrap()
            .remove(0);
        assert_eq!(d.depth, None);
        // And the spelling that WOULD collapse them is rejected outright: a
        // KEEP_LAST(0) holds no sample, so `@depth=0` is not a smaller queue,
        // it is a typo for "I did not want to say".
        let err = EntityDecl::parse("sub:std_msgs/msg/Int32:/t@depth=0").unwrap_err();
        assert!(err.contains("states nothing"), "{err}");
        assert!(err.contains("REFUSE"), "names what absence buys: {err}");
    }

    /// An unknown attribute is an ERROR, never a skipped one -- the same rule
    /// an unknown KIND follows, and for the same reason: a silently ignored
    /// attribute is a declaration the author believes they made.
    #[test]
    fn an_unknown_attribute_is_rejected_rather_than_ignored() {
        let err = EntityDecl::parse("sub:std_msgs/msg/Int32:/t@dpeth=1").unwrap_err();
        assert!(err.contains("unknown attribute"), "{err}");
        assert!(err.contains("depth"), "names the legal set: {err}");
        // A bare attribute with no value is a typo too, not a flag.
        assert!(EntityDecl::parse("sub:std_msgs/msg/Int32:/t@depth").is_err());
        assert!(EntityDecl::parse("sub:std_msgs/msg/Int32:/t@").is_err());
        assert!(EntityDecl::parse("sub:std_msgs/msg/Int32:/t@depth=ten").is_err());
        // One entity has one depth.
        assert!(EntityDecl::parse("sub:std_msgs/msg/Int32:/t@depth=1@depth=2").is_err());
    }

    /// A declared device is priced on the arena model's guard row, beside the
    /// guards, never at zero.
    #[test]
    fn a_device_is_priced_on_the_guard_row_of_the_arena_model() {
        let mut per_kind = BTreeMap::new();
        for k in ALL_ENTITY_KINDS {
            per_kind.insert(k.tag(), 0usize);
        }
        per_kind.insert(EntityKind::GuardCondition.tag(), 2);
        per_kind.insert(EntityKind::Device.tag(), 3);
        assert_eq!(
            arena_priced_count(&per_kind, EntityKind::GuardCondition),
            Some(5),
            "a declared device must never be priced at zero"
        );
        assert_eq!(arena_priced_count(&per_kind, EntityKind::Device), Some(3));
        assert_eq!(arena_priced_count(&per_kind, EntityKind::Timer), Some(0));
        per_kind.remove(EntityKind::Timer.tag());
        assert_eq!(arena_priced_count(&per_kind, EntityKind::Timer), None);
    }

    /// A timer has no QoS, so a depth on one is a statement about nothing.
    /// Rejected rather than ignored -- an author who wrote it meant something.
    #[test]
    fn a_depth_on_a_kind_with_no_qos_is_rejected() {
        let err = EntityDecl::parse("timer@depth=5").unwrap_err();
        assert!(err.contains("has no QoS"), "{err}");
        assert!(EntityDecl::parse("guard@depth=5").is_err());
        assert!(EntityDecl::parse("device@depth=5").is_err());
        // Every other kind carries one. A publisher's depth sizes no receive
        // buffer today, and forbidding it would make the grammar say something
        // false about the QoS a publisher really has.
        for k in ALL_ENTITY_KINDS {
            assert_eq!(
                k.carries_qos_depth(),
                !matches!(
                    k,
                    EntityKind::Timer | EntityKind::GuardCondition | EntityKind::Device
                ),
                "{} and QoS depth",
                k.tag()
            );
        }
    }

    /// A repeat count multiplies the whole row, depth included -- otherwise
    /// `sub*3:...@depth=1` would declare one sized endpoint and two silent ones.
    #[test]
    fn a_repeat_count_carries_the_depth_to_every_copy() {
        let d = EntityDecl::parse("sub*3:std_msgs/msg/Int32:/t@depth=2").unwrap();
        assert_eq!(d.len(), 3);
        assert!(d.iter().all(|e| e.depth == Some(2)));
    }

    /// The image-wide view, and the field that makes it honest: how many
    /// endpoints COULD have declared a depth and did not. Reporting only the
    /// rows would make a partly-annotated image look fully declared.
    #[test]
    fn the_declared_depth_view_counts_what_stayed_silent() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/t@depth=1",
                "sub:nav_msgs/msg/Odometry:/k@depth=10",
                "sub:std_msgs/msg/Bool:/b",
                "pub:std_msgs/msg/Bool:/p",
                // No QoS at all, so not in the population either way.
                "timer*4",
            ],
        ));
        match inv.declared_depths() {
            DeclaredDepths::Resolved {
                rows, undeclared, ..
            } => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].type_name, "nav_msgs/msg/Odometry", "sorted");
                assert_eq!(rows[0].depth, 10);
                assert_eq!(
                    undeclared, 2,
                    "the untyped-depth subscription and the publisher; the four timers \
                     carry no QoS and are not in the population"
                );
            }
            other => panic!("expected resolved, got {other:?}"),
        }
    }

    /// An incomplete image has NO depth table, for the reason it has no type
    /// set: a missing row reads as "nobody declared this endpoint", and that is
    /// the one thing the table must never say wrongly -- it is what the
    /// compile-time check treats as "assert nothing".
    #[test]
    fn an_incomplete_image_has_no_depth_table() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub:std_msgs/msg/Int32:/t@depth=1"]));
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::Absent,
        });
        assert!(matches!(
            inv.declared_depths(),
            DeclaredDepths::Refused { .. }
        ));
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_ENTITY_DECLARED_DEPTH_STATUS \"refused\")"));
        assert!(
            !c.contains("set(NROS_ENTITY_DECLARED_DEPTHS "),
            "a refusal must publish no depth list at all: {c}"
        );
        // ...and the generated header carries no rows either, so every call
        // site in that image compiles unchecked rather than against a partial
        // table.
        let h = inv.to_declared_qos_header();
        assert!(h.contains("NROS_DECLARED_QOS_STATUS \"refused\""));
        assert!(!h.contains("#define NROS_DECLARED_QOS_ROWS"));
    }

    /// The CMake projection carries the list AND the undeclared count.
    #[test]
    fn the_cmake_projection_carries_the_depths_and_what_stayed_silent() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/t@depth=1",
                "sub:std_msgs/msg/Bool:/b",
            ],
        ));
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_ENTITY_DECLARED_DEPTHS \"std_msgs/msg/Int32|/t=1\")"));
        assert!(c.contains("set(NROS_ENTITY_DECLARED_DEPTH_COUNT 1)"));
        assert!(
            c.contains("set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT 1)"),
            "the count of endpoints that said nothing is what a size consumer \
             refuses on: {c}"
        );
        // The canonical transport carries the same three facts.
        let j = inv.to_json();
        assert!(j.contains("\"declared_depths\""));
        assert!(j.contains("\"undeclared\": 1"));
        assert!(j.contains("\"dds_type_name\": \"std_msgs::msg::dds_::Int32_\""));
        // A row with no depth carries no `depth` key at all -- `"depth": 0` and
        // `"depth": null` would each make "nobody said" look like an answer.
        assert!(!j.contains("\"depth\": 0"));
        assert!(!j.contains("\"depth\": null"));
    }

    /// The C++ table: subscriptions only, both spellings of the type, and NO
    /// `NROS_DECLARED_QOS_ROWS` at all when nothing was declared.
    #[test]
    fn the_generated_header_emits_both_type_spellings_for_subscriptions() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/chatter@depth=1",
                // A PUBLISHER with a declared depth is not in the table: it is
                // keyed `(type, topic)`, and a pub and a sub on one pair would
                // be two rows with one key. Nothing consults it yet either.
                "pub:std_msgs/msg/Int32:/chatter@depth=1",
            ],
        ));
        let h = inv.to_declared_qos_header();
        assert!(h.contains(
            "NROS_DECLARED_QOS_ROW(\"std_msgs::msg::dds_::Int32_\", \"/chatter\", 1, \
             NROS_DQ_UNDECLARED, NROS_DQ_UNDECLARED)"
        ));
        assert!(h.contains(
            "NROS_DECLARED_QOS_ROW(\"std_msgs/msg/Int32\", \"/chatter\", 1, NROS_DQ_UNDECLARED, \
             NROS_DQ_UNDECLARED)"
        ));
        assert!(
            h.contains("#define NROS_DECLARED_QOS_ROW_COUNT 2"),
            "one subscription, two spellings, and the publisher contributes none: {h}"
        );

        // Nothing declared: the macro stays UNDEFINED, so `declared_qos.hpp`
        // compiles an empty table. An empty ROWS list would be a different
        // claim, and C++ has no empty array anyway.
        let mut none = EntityInventory::new("test");
        none.insert(stated("a", "one", &["sub:std_msgs/msg/Int32:/t"]));
        let h = none.to_declared_qos_header();
        assert!(!h.contains("#define NROS_DECLARED_QOS_ROWS"));
        assert!(h.contains("#define NROS_DECLARED_QOS_UNDECLARED_COUNT 1"));
    }

    /// phase-454 W10 — the C list carries the SAME rows as the C++ one.
    ///
    /// Two lists exist because C has no `constexpr` and its lookup has to be
    /// built by the preprocessor, which means the queried `(type, topic)` must
    /// travel through the list to reach each row. What must never differ is
    /// WHICH rows: one loop writes both, and this is the assertion that keeps
    /// it one loop. A C table that carried fewer rows than the C++ one would
    /// leave exactly those endpoints unchecked in C while `just check cpp`
    /// stayed green over them.
    #[test]
    fn the_c_query_list_carries_the_same_rows_as_the_cpp_list() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/chatter@depth=1",
                "sub:std_msgs/msg/Bool:/flag@depth=5",
            ],
        ));
        let h = inv.to_declared_qos_header();

        // The row macro AND the query are parameters, which is the whole
        // reason this list exists: `#define ROW(t, tp, d) ... q_type ...` does
        // not see a caller's `q_type`, so the query has to be passed in.
        assert!(
            h.contains(
                "#define NROS_DECLARED_QOS_ROWS_Q(NROS_DECLARED_QOS_ROW_Q, \\\n        \
                 rclc_q_type, rclc_q_topic)"
            ),
            "the C list must take the row macro and the queried (type, topic): {h}"
        );

        // Same four rows -- two endpoints, two type spellings each.
        for (ty, topic, depth) in [
            ("std_msgs::msg::dds_::Int32_", "/chatter", 1),
            ("std_msgs/msg/Int32", "/chatter", 1),
            ("std_msgs::msg::dds_::Bool_", "/flag", 5),
            ("std_msgs/msg/Bool", "/flag", 5),
        ] {
            assert!(
                h.contains(&format!(
                    "NROS_DECLARED_QOS_ROW(\"{ty}\", \"{topic}\", {depth}, NROS_DQ_UNDECLARED, \
                     NROS_DQ_UNDECLARED)"
                )),
                "the C++ list is missing ({ty}, {topic}, {depth}): {h}"
            );
            assert!(
                h.contains(&format!(
                    "NROS_DECLARED_QOS_ROW_Q(\"{ty}\", \"{topic}\", {depth}, NROS_DQ_UNDECLARED, \
                     NROS_DQ_UNDECLARED, rclc_q_type, rclc_q_topic)"
                )),
                "the C list is missing ({ty}, {topic}, {depth}): {h}"
            );
        }
        assert_eq!(
            h.matches("NROS_DECLARED_QOS_ROW(\"").count(),
            h.matches("NROS_DECLARED_QOS_ROW_Q(\"").count(),
            "the two lists must have the same number of rows, or one language checks \
             endpoints the other does not: {h}"
        );

        // Nothing declared: NEITHER list is defined, so C gets an empty table
        // the same way C++ does and every call site compiles unchecked.
        let mut none = EntityInventory::new("test");
        none.insert(stated("a", "one", &["sub:std_msgs/msg/Int32:/t"]));
        let h = none.to_declared_qos_header();
        assert!(!h.contains("#define NROS_DECLARED_QOS_ROWS_Q"));
    }

    /// [`dds_type_name`] MIRRORS `packs/cpp/message.hpp.jinja`, so it is held
    /// to it. The two live in different crates and the C++ side is a Tera
    /// template, so this is the only thing standing between a mangling change
    /// and a table whose keys match nothing -- which would leave every
    /// `static_assert` in the tree vacuously true.
    #[test]
    fn the_dds_spelling_matches_the_cpp_template() {
        let tpl = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rosidl-codegen/packs/cpp/message.hpp.jinja");
        let text =
            std::fs::read_to_string(&tpl).unwrap_or_else(|e| panic!("read {}: {e}", tpl.display()));
        assert!(
            text.contains(
                "static constexpr const char* TYPE_NAME = \
                 \"{{ package_name }}::msg::dds_::{{ message_name }}_\";"
            ),
            "the C++ codegen no longer emits the TYPE_NAME spelling `dds_type_name` \
             produces. Update BOTH, or the declared-QoS table keys on a name no \
             message class carries and every NROS_SUBSCRIBE assertion silently \
             passes.\n{}",
            tpl.display()
        );
        assert_eq!(
            dds_type_name("std_msgs/msg/Int32"),
            "std_msgs::msg::dds_::Int32_"
        );
        // Already mangled, or not a three-segment ROS name: passed through.
        // Guessing a mangling for a shape the codegen does not emit would put a
        // key in the table that nothing can ever match.
        assert_eq!(
            dds_type_name("std_msgs::msg::dds_::Int32_"),
            "std_msgs::msg::dds_::Int32_"
        );
        assert_eq!(dds_type_name("Weird"), "Weird");
        assert_eq!(dds_type_name("a/b"), "a/b");
    }

    /// The CMake projection is `include()`able and composes: it sets the knob
    /// only when derived, and records the provenance either way.
    #[test]
    fn the_cmake_projection_sets_the_knob_only_when_derived() {
        let mut inv = EntityInventory::new("build/nros-metadata.json");
        inv.insert(stated("a", "one", &["sub*2", "pub*4", "timer"]));
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_ENTITY_INVENTORY_STATUS \"derived\")"));
        assert!(c.contains("set(NROS_DERIVED_EXECUTOR_MAX_CBS 3)"));
        assert!(c.contains("set(NROS_ENTITY_INVENTORY_ENTITY_TOTAL 7)"));
        assert!(c.contains("set(NROS_ENTITY_COUNT_PUBLISHER 4)"));
        // Issue 1228 — the component, WITHOUT its package. The package a row
        // belongs to depends on which composer built the inventory (the model
        // states the node FQN, the merge the ament package), and this file's
        // bytes decide whether cmake configures again; `entity_inventory.json`
        // carries it instead.
        assert!(c.contains("#   one = 7 entities, 3 slots"), "{c}");
        assert!(!c.contains("#   a::one = "), "{c}");
        assert!(
            c.contains(&format!(
                "set(NROS_ENTITY_INVENTORY_SCHEMA_VERSION {ENTITY_INVENTORY_SCHEMA_VERSION})"
            )),
            "a reader must be able to refuse an unrecognised schema"
        );
    }

    /// A refusal reason is multi-line prose from `derive()`; a raw newline
    /// inside `set(... "...")` is legal CMake but unreadable, and a stray quote
    /// would end the string early.
    #[test]
    fn a_refusal_reason_is_escaped_for_cmake() {
        let mut inv = EntityInventory::new("test");
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::\"Two\"".into(),
            declaration: Declaration::Absent,
        });
        let c = inv.to_cmake();
        let reason_line = c
            .lines()
            .find(|l| l.starts_with("set(NROS_ENTITY_INVENTORY_REASON"))
            .expect("a reason is published");
        assert!(!reason_line.contains("\\n\\n"), "no double escaping");
        assert!(
            reason_line.ends_with("\")"),
            "the string closes: {reason_line}"
        );
        assert!(reason_line.contains("\\\""), "the class quote is escaped");
    }

    /// The env transport is the cargo carrier and it is EMPTY on a refusal:
    /// an absent variable leaves `nros-node/build.rs` on its own default, which
    /// is rung 4 of the ladder.
    #[test]
    fn the_env_transport_is_empty_on_a_refusal() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub", "timer", "service_server"]));
        // Issue 0900 — both knobs travel together; none of these three kinds
        // is heavy, so the arena budgets no slot at the action size.
        assert_eq!(
            inv.to_env(),
            "NROS_EXECUTOR_MAX_CBS=3\nNROS_EXECUTOR_ACTION_CLIENTS=0\n\
             NROS_RUNTIME_MAX_CELL_ENTITIES=1\n"
        );
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::Absent,
        });
        assert_eq!(inv.to_env(), "");
    }

    /// phase-412 W2 -- the liveliness pool is every token THIS session
    /// declares, term by term against the zenoh shim (`shim/session.rs`).
    /// phase-478 D3 / I4 -- every composition sums to the knob it explains,
    /// on an image that exercises every term (actions, a latched-by-default
    /// publisher, the parameter and lifecycle families), and the merge across
    /// images keeps a composition that still sums to the merged value.
    #[test]
    fn compositions_sum_to_their_knobs() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "p",
            "n",
            &[
                "publisher",
                "sub",
                "timer",
                "service_server",
                "service_client",
                "action_server",
                "action_client",
            ],
        ));
        let k = inv.derive().knobs().expect("derived").clone();
        let want = [
            ("MAX_SUBSCRIBERS", k.max_subscribers),
            ("MAX_PUBLISHERS", k.max_publishers),
            ("MAX_QUERYABLES", k.max_queryables),
            ("MAX_LIVELINESS", k.max_liveliness),
        ];
        assert_eq!(k.compositions.len(), want.len(), "{:?}", k.compositions);
        for (knob, value) in want {
            let c = k
                .composition(knob)
                .unwrap_or_else(|| panic!("no composition for {knob}"));
            assert_eq!(c.total(), value, "{knob}: {}", c.line());
            assert!(c.line().starts_with(&format!("{value} = ")), "{}", c.line());
        }
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains(&format!(
                "set(NROS_COMPOSITION_MAX_LIVELINESS \"{}\")\n",
                k.composition("MAX_LIVELINESS").unwrap().line()
            )),
            "{cmake}"
        );

        let mut small = EntityInventory::new("test");
        small.insert(stated("p", "m", &["publisher"]));
        let s = small.derive().knobs().expect("derived").clone();
        let merged = DerivedEntityKnobs::max_over(&[s, k.clone()]);
        for (knob, value) in [
            ("MAX_SUBSCRIBERS", merged.max_subscribers),
            ("MAX_PUBLISHERS", merged.max_publishers),
            ("MAX_QUERYABLES", merged.max_queryables),
            ("MAX_LIVELINESS", merged.max_liveliness),
        ] {
            assert_eq!(merged.composition(knob).unwrap().total(), value, "{knob}");
        }
    }

    #[test]
    fn liveliness_demand_counts_every_token_the_session_declares() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "p",
            "n",
            &[
                "publisher",
                "sub",
                "timer",
                "service_server",
                "service_client",
                "action_server",
                "action_client",
            ],
        ));
        let k = inv.derive().knobs().expect("derived").clone();
        let session_node = PRIMARY_NODE_LIVELINESS_TOKENS;
        let node_names = 1;
        let publishers = 1 + ACTION_SERVER_PUBLISHERS; // + feedback, status
        let subscribers = 1 + ACTION_CLIENT_SUBSCRIPTIONS; // + feedback
        let servers = 1 + ACTION_SERVER_QUERYABLES;
        let clients = 1 + ACTION_CLIENT_SERVICE_CLIENTS;
        // Issue 1572 -- the bare `publisher` states no durability, so the
        // transient-local count refuses and the table holds the WORST CASE:
        // that publisher and the action server's `/status`, one cache
        // queryable each. They used to count zero here.
        //
        // Issue 1713 -- those cache queryables take a QUERYABLE slot and NO
        // liveliness token: `ZenohPublisher::new` declares the queryable, and
        // the publisher's one token is the publisher's. They used to be in
        // this sum.
        let tl_cache = 2;
        assert_eq!(k.tl_slots, tl_cache);
        assert_eq!(
            k.max_liveliness,
            session_node + node_names + publishers + subscribers + servers + clients,
            "a timer and a cache queryable declare no token; everything else declares \
             exactly one"
        );
        assert_eq!(k.max_liveliness, 15, "the same sum, spelled as a number");
        // Issue 1713 -- the application half is the entities alone.
        assert_eq!(
            k.entity_liveliness_tokens,
            publishers + subscribers + servers + clients
        );

        // Two components are two node names.
        let mut two = EntityInventory::new("test");
        two.insert(stated("a", "one", &["publisher"]));
        two.insert(stated("b", "two", &["sub"]));
        // (The silent publisher's worst-case cache queryable, issue 1572,
        // takes a queryable slot and no token -- issue 1713.)
        assert_eq!(two.derive().knobs().unwrap().max_liveliness, 1 + 2 + 1 + 1);

        // Never below the session's own token plus the component's node, so a
        // C array fed this value is never zero-length -- the consumer floors
        // anyway (issue 1015), but the demand does not ask it to.
        let mut clock = EntityInventory::new("test");
        clock.insert(stated("a", "clock", &["timer"]));
        assert_eq!(clock.derive().knobs().unwrap().max_liveliness, 2);
        assert!(
            clock
                .to_cmake()
                .contains("set(NROS_DERIVED_MAX_LIVELINESS 2)\n")
        );
        assert!(
            !clock.to_env().contains("LIVELINESS"),
            "the env carrier cannot say whether the model was seen, so it does \
             not carry the liveliness count"
        );
    }

    /// Issue 1549 -- same-session queries are ON exactly when the image holds
    /// both sides of a service, in one component or across two, and an action
    /// counts as the three services it opens.
    #[test]
    fn local_queryable_follows_a_client_and_a_server_in_one_image() {
        let derive = |rows: &[(&str, &[&str])]| {
            let mut inv = EntityInventory::new("test");
            for (comp, specs) in rows {
                inv.insert(stated("p", comp, specs));
            }
            inv
        };

        // The Autoware Safety Island's shape: the caller and the callee are
        // two components of one image.
        let island = derive(&[
            ("handler", &["service_client", "service_client", "sub"]),
            ("operator", &["service_server", "publisher"]),
        ]);
        let k = island.derive().knobs().expect("derived").clone();
        assert_eq!((k.local_query_clients, k.local_query_servers), (2, 1));
        assert!(k.local_queryable);
        let cmake = island.to_cmake();
        assert!(cmake.contains("set(NROS_DERIVED_RMW_LOCAL_QUERYABLE 1)\n"));
        assert!(
            cmake.contains("Here: 2 client\n# querier(s)"),
            "the provenance names the counts:\n{cmake}"
        );

        // One side only: a client of a remote server, or a server for remote
        // clients. Neither can use the path, so neither pays for it.
        for rows in [
            &[("c", &["service_client"][..])][..],
            &[("s", &["service_server"][..])][..],
            &[("t", &["publisher", "sub", "timer"][..])][..],
        ] {
            let inv = derive(rows);
            assert!(!inv.derive().knobs().unwrap().local_queryable);
            assert!(
                inv.to_cmake()
                    .contains("set(NROS_DERIVED_RMW_LOCAL_QUERYABLE 0)\n")
            );
        }

        // An action client and an action server are three clients and three
        // queryables each, so an in-image action pair turns it on.
        let action = derive(&[("a", &["action_client"]), ("b", &["action_server"])]);
        let k = action.derive().knobs().unwrap().clone();
        assert_eq!(
            (k.local_query_clients, k.local_query_servers),
            (ACTION_CLIENT_SERVICE_CLIENTS, ACTION_SERVER_QUERYABLES)
        );
        assert!(k.local_queryable);

        // A refusal derives nothing: the knob keeps zenoh-pico's own default.
        let mut refused = derive(&[("c", &["service_client"])]);
        refused.insert(ComponentEntities {
            pkg: "p".into(),
            component: "undeclared".into(),
            class: "p::Undeclared".into(),
            declaration: Declaration::Absent,
        });
        assert!(
            !refused
                .to_cmake()
                .contains("NROS_DERIVED_RMW_LOCAL_QUERYABLE")
        );
    }

    /// phase-412 W2 -- the runtime's own servers declare tokens too.
    #[test]
    fn liveliness_counts_the_runtime_servers_the_bringup_declares() {
        let knobs = |features: &str| {
            EntityInventory::from_model("t", &(infra_model(features)).clone())
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs("");
        let both = knobs("param_services, lifecycle");
        assert_eq!(
            both.max_liveliness - none.max_liveliness,
            // Every SERVER has a token, including the lifecycle ones that
            // share their node's queryable (phase-554 W4).
            2 * PARAM_SERVICE_QUERYABLES
                + LIFECYCLE_SERVICE_QUERYABLES
                + LIFECYCLE_SERVICE_PUBLISHERS
                + 2 * PARAM_EVENT_PUBLISHERS
                + 2 * ROSOUT_PUBLISHERS
                + CLOCK_SUBSCRIPTIONS,
            "one token per runtime server, one for the `~/transition_event`
             publisher (issue 1587), one per node for `/parameter_events`
             (issues 2023, 2493), one `/rosout` writer per node and the
             `/clock` subscription (the stock set the parameter services come
             with); lifecycle lives on the components' nodes, so no node name
             of its own"
        );
        assert_eq!(
            both.infra_queryables,
            2 * PARAM_SERVICE_QUERYABLES
                + nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES,
            "the lifecycle machine's five services share one queryable"
        );
    }

    /// Issue 1740 held one node-table slot beyond the components for the
    /// lifecycle family, which registered on the EXECUTOR's node name
    /// (`linux_rust_qos` died at boot without it). RFC-0128 D8 (phase-554 W3
    /// slice B): a generated entry registers each machine on its own
    /// component's node, so that slot is dropped.
    #[test]
    fn a_lifecycle_image_claims_no_node_slot_of_its_own() {
        let knobs = |features: &str| {
            EntityInventory::from_model("t", &(infra_model(features)).clone())
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs("");
        let lifecycle = knobs("lifecycle");
        let params = knobs("param_services");
        assert_eq!(
            lifecycle.max_nodes, none.max_nodes,
            "each machine lives on its component's node: no slot of its own"
        );
        assert_eq!(
            params.max_nodes, none.max_nodes,
            "the parameter family registers on each COMPONENT's node: no extra slot"
        );
        // ...and no node token of its own either: the token count moves by
        // the runtime's entities only.
        assert_eq!(
            lifecycle.max_liveliness - none.max_liveliness,
            LIFECYCLE_SERVICE_QUERYABLES + LIFECYCLE_SERVICE_PUBLISHERS
        );
    }

    /// Issue 2023 / 2493 — what `param_services` pays for `/parameter_events`:
    /// one publisher slot and one liveliness token PER NODE that carries the
    /// family (as stock, every node is a publisher of the topic), and NO
    /// queryable (the writer is VOLATILE).
    /// phase-556 W13 -- the parameter services come with `/rosout` (the
    /// stock set), whose one VOLATILE writer per node is a publisher and a
    /// token too, and no queryable.
    #[test]
    fn param_services_pays_one_parameter_events_publisher_per_node_and_no_queryable() {
        let knobs = |features: &str| {
            EntityInventory::from_model("t", &(infra_model(features)).clone())
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs("");
        let params = knobs("param_services");
        assert!(
            params.param_service_nodes > 1,
            "precondition: several nodes carry the family"
        );
        // Issue 2956 -- both writers are on demand: a token each (below),
        // and no zenoh publisher slot.
        assert_eq!(
            params.max_publishers, none.max_publishers,
            "the `/parameter_events` and `/rosout` writers claim no publisher slot"
        );
        assert_eq!(
            params.max_queryables - none.max_queryables,
            PARAM_SERVICE_QUERYABLES * params.param_service_nodes,
            "the writer claims no queryable"
        );
        // Naming `param_services` brings the stock set, whose `/clock`
        // subscription (phase-556 W11) holds a token too.
        assert_eq!(
            params.max_liveliness - none.max_liveliness,
            PARAM_SERVICE_QUERYABLES * params.param_service_nodes
                + PARAM_EVENT_PUBLISHERS * params.param_service_nodes
                + 2 * ROSOUT_PUBLISHERS
                + CLOCK_SUBSCRIPTIONS,
        );
    }

    /// Issue 1587 — what a lifecycle image pays for REP-2002's announcement
    /// channel, and what it does NOT pay.
    ///
    /// phase-467's study priced this row as the most expensive of its
    /// thirteen on the assumption that `~/transition_event` is
    /// TRANSIENT_LOCAL, which would have put a SIXTH slot into every
    /// lifecycle image's queryable table — `ZPICO_MAX_QUERYABLES` defaults to
    /// 8 embedded against the eleven `[param_services]` + `[lifecycle]`
    /// already claim (issues 0460 / 1378). Measured against a live humble
    /// `lifecycle_talker`, the topic is RELIABLE / VOLATILE, so the bill is
    /// one publisher and one liveliness token and nothing else.
    ///
    /// Asserted as a DIFFERENCE between the two images rather than against
    /// absolute numbers, so the test says what the feature costs rather than
    /// re-stating the derivation's arithmetic.
    #[test]
    fn a_lifecycle_image_pays_one_publisher_and_no_queryable() {
        let knobs = |features: &str| {
            EntityInventory::from_model("t", &(infra_model(features)).clone())
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs("");
        let lifecycle = knobs("lifecycle");

        // Issue 2956 -- the announcement writer is on demand: its token is
        // paid, and no zenoh publisher slot.
        assert_eq!(
            lifecycle.max_publishers, none.max_publishers,
            "`~/transition_event` claims no publisher slot"
        );
        assert!(
            lifecycle.max_liveliness - none.max_liveliness >= LIFECYCLE_SERVICE_PUBLISHERS,
            "but its liveliness token is paid"
        );
        assert_eq!(
            lifecycle.max_queryables - none.max_queryables,
            nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES,
            "the five service servers share ONE queryable (phase-554 W4), and \
             there is no cache queryable — the announcement publisher is \
             VOLATILE, so it declares none"
        );
        assert_eq!(
            lifecycle.tl_publishers, none.tl_publishers,
            "and it is not a transient-local publisher, so the retention pool \
             and `transient_local_publishers_over`'s count do not move either"
        );
    }

    /// Issue 2553 -- a managed node is its own REP-2002 state machine
    /// (RFC-0128 D1): two launch-marked managed nodes cost two machines, ten
    /// service servers and two `transition_event` publishers, never one
    /// machine for the image. The count is the model's managed set, the list
    /// the generated entry registers its machines from.
    // Issue 3025.
    /// The per-class instance store is sized from how many
    /// nodes of each PACKAGE the launch tree starts: three nodes of `p` and
    /// one of `q` need three slots, wherever the launch puts them.
    #[test]
    fn the_class_instance_count_is_the_most_nodes_one_package_runs() {
        let yaml = r#"
meta:
  version: 1
structure:
  nodes:
    /a: { scope: s.launch.xml, pkg: p, exec: talker, node_name: a }
    /b: { scope: s.launch.xml, pkg: p, exec: talker, node_name: b }
    /ns/c: { scope: s.launch.xml, pkg: p, exec: talker, node_name: c }
    /d: { scope: s.launch.xml, pkg: q, exec: listener, node_name: d }
  topics:
    /chatter:
      type: std_msgs/msg/String
      pub: [/a/chatter]
"#;
        let model = nros_orchestration_ir::overlay::LoadedModel::from_legacy_yaml(yaml)
            .expect("model fixture parses");
        let k = EntityInventory::from_model("t", &model)
            .expect("model describes wiring")
            .derive()
            .knobs()
            .expect("derived")
            .clone();
        let per_pkg = k.class_instances.clone().expect("a model was seen");
        assert_eq!(per_pkg.get("p"), Some(&3));
        assert_eq!(per_pkg.get("q"), Some(&1));
        assert_eq!(k.max_class_instances(), Some(3));
        // And no model is no count: the builtin stands, never a guessed one.
        assert!(
            EntityInventory::new("probe")
                .derive()
                .knobs()
                .is_none_or(|k| k.max_class_instances().is_none()),
            "an inventory that saw no model states no instance count"
        );
        // The rule both roads size from refuses a stated value below it.
        let knob = "NROS_RUNTIME_MAX_CLASS_INSTANCES";
        assert_eq!(
            nros_sizing_descriptor::class_instances::resolve(None, k.max_class_instances(), knob),
            Ok(3)
        );
        assert!(
            nros_sizing_descriptor::class_instances::resolve(
                Some(2),
                k.max_class_instances(),
                knob
            )
            .is_err(),
            "a stated 2 against three nodes of `p` must refuse"
        );
    }

    #[test]
    fn each_launch_marked_managed_node_is_priced_its_own_machine() {
        let model = |a: &str, b: &str| {
            let yaml = format!(
                r#"
meta:
  version: 1
structure:
  nodes:
    /a: {{ scope: s.launch.xml, pkg: p, exec: a, node_name: a, lifecycle: {a} }}
    /b: {{ scope: s.launch.xml, pkg: p, exec: b, node_name: b, lifecycle: {b} }}
  topics:
    /chatter:
      type: std_msgs/msg/String
      pub: [/b/chatter]
"#
            );
            nros_orchestration_ir::overlay::LoadedModel::from_legacy_yaml(&yaml)
                .expect("model fixture parses")
        };
        let knobs = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs(&model("false", "false"));
        let one = knobs(&model("true", "false"));
        let two = knobs(&model("true", "true"));
        assert_eq!(
            InfraServices::from_model(&model("true", "true")).managed_nodes,
            2
        );
        assert_eq!(
            one.max_queryables - none.max_queryables,
            nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES,
            "one managed node: one machine, one shared queryable"
        );
        assert_eq!(
            two.max_queryables - none.max_queryables,
            2 * nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES,
            "two managed nodes: two machines, not one per image"
        );
        // Issue 2956 -- each `transition_event` is on demand: no publisher
        // slot, one liveliness token per machine.
        assert_eq!(
            two.max_publishers, none.max_publishers,
            "`transition_event` claims no publisher slot"
        );
        assert!(
            two.max_liveliness - one.max_liveliness >= LIFECYCLE_SERVICE_PUBLISHERS,
            "the second machine's `transition_event` still pays its token"
        );
    }

    /// phase-556 W13 -- `/rosout` joins the families: one VOLATILE publisher
    /// PER NODE (a slot, no queryable, no retention; the executor creates each
    /// node's writer), and `node_interfaces = "stock"` on the overlay turns on
    /// the parameter family and `/rosout` together, stated as `param+rosout`
    /// in the descriptor's `infra_families`.
    #[test]
    fn rosout_pays_one_publisher_per_node_and_stock_states_param_plus_rosout() {
        let knobs = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        // An image carries both stock interfaces or neither, so `/rosout`'s
        // share is what the stock set pays beyond the parameter family's.
        let none = knobs(&infra_model(""));
        let stock = knobs(&infra_model("rosout"));
        // The fixture model has two nodes, so two writers of each (issue
        // 2493: `/parameter_events` too is one writer per node).
        // Issue 2956 -- on demand: no slot, a token each.
        assert_eq!(stock.max_publishers, none.max_publishers);
        assert_eq!(
            stock.max_queryables - none.max_queryables,
            PARAM_SERVICE_QUERYABLES * stock.param_service_nodes,
            "`/rosout` claims no queryable"
        );
        assert_eq!(stock.tl_publishers, none.tl_publishers);

        // (a) `none`: the featureless image has no family; no switch (the
        // default) is the stock set.
        let bare = infra_model("");
        assert_eq!(
            InfraServices::from_model(&bare).families(),
            nros_sizing_descriptor::InfraFamilies::None
        );
        let mut default = infra_model("");
        default.overlay.node_interfaces = None;
        assert_eq!(
            InfraServices::from_model(&default).families(),
            nros_sizing_descriptor::InfraFamilies::ParamRosoutClock
        );
        // (b) `stock`: the parameter family, `/rosout` and (phase-556 W11)
        // the `/clock` subscription.
        let mut stock = infra_model("");
        stock.overlay.node_interfaces =
            Some(nros_orchestration_ir::node_interfaces::NodeInterfaces::Stock);
        let infra = InfraServices::from_model(&stock);
        assert_eq!(
            infra.families(),
            nros_sizing_descriptor::InfraFamilies::ParamRosoutClock
        );
        assert_eq!(infra.families().tag(), "param+rosout+clock");
        // The model's two nodes: `/parameter_events` and `/rosout` once per
        // node each (issue 2493), and a third component adds one of each.
        assert_eq!(
            infra.publishers(1),
            2 * (PARAM_EVENT_PUBLISHERS + ROSOUT_PUBLISHERS)
        );
        assert_eq!(
            infra.publishers(3),
            3 * (PARAM_EVENT_PUBLISHERS + ROSOUT_PUBLISHERS)
        );
        // (c) `none` on the image removes what the system declared.
        let mut off = infra_model("param_services");
        off.overlay.node_interfaces = None;
        off.overlay.image_node_interfaces.insert(
            "mcu".into(),
            nros_orchestration_ir::node_interfaces::NodeInterfaces::None,
        );
        assert_eq!(
            InfraServices::from_model(&off.clone().for_image(Some("mcu"))).families(),
            nros_sizing_descriptor::InfraFamilies::None
        );
        assert_eq!(
            InfraServices::from_model(&off).families(),
            nros_sizing_descriptor::InfraFamilies::ParamRosoutClock
        );
    }

    /// Issue #6102 -- `node_interfaces = ["rosout"]` keeps `/rosout` and gives
    /// back what the parameter services and `sim_time` would claim: the six
    /// queryables per node, the `/clock` subscription and its callback slot,
    /// the parameter store, and their liveliness tokens. The zenoh pthread
    /// condvar floor is `subscribers + queryables` plus a constant, so it falls
    /// with them; `/rosout` itself claims no subscriber and no queryable.
    #[test]
    fn a_rosout_only_list_sizes_rosout_and_drops_the_other_stock_axes() {
        use nros_orchestration_ir::node_interfaces::NodeInterfaces;
        let with = |sw: NodeInterfaces| {
            let mut m = infra_model("");
            m.overlay.node_interfaces = Some(sw);
            m
        };
        let knobs = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let rosout_only = with(NodeInterfaces::parse_list(&["rosout"]).unwrap());
        let infra = InfraServices::from_model(&rosout_only);
        assert_eq!(
            infra.families(),
            nros_sizing_descriptor::InfraFamilies::Rosout
        );
        assert!(!infra.param_services && !infra.sim_time && !infra.param_store);
        assert_eq!(infra.rosout_nodes(1), 2);
        assert_eq!(infra.queryables(1), 0);

        let stock = knobs(&with(NodeInterfaces::Stock));
        let rosout = knobs(&rosout_only);
        let none = knobs(&with(NodeInterfaces::None));
        // The parameter services and `/clock` are gone ...
        assert_eq!(
            stock.max_queryables - rosout.max_queryables,
            PARAM_SERVICE_QUERYABLES * stock.param_service_nodes
        );
        assert_eq!(rosout.param_service_nodes, 0);
        assert_eq!(
            stock.max_subscribers - rosout.max_subscribers,
            CLOCK_SUBSCRIPTIONS
        );
        assert!(rosout.max_cbs < stock.max_cbs);
        assert!(rosout.max_liveliness < stock.max_liveliness);
        // ... so the condvar floor (subscribers + queryables) is `none`'s.
        assert_eq!(rosout.max_queryables, none.max_queryables);
        assert_eq!(rosout.max_subscribers, none.max_subscribers);
        assert_eq!(rosout.max_cbs, none.max_cbs);
        // `/rosout` still pays one liveliness token per node (on demand, no
        // publisher slot -- issue 2956).
        assert_eq!(rosout.max_publishers, none.max_publishers);
        assert_eq!(
            rosout.max_liveliness - none.max_liveliness,
            ROSOUT_PUBLISHERS * 2
        );
        // A non-stock axis in `features` is untouched by the list.
        let mut store = infra_model("params");
        store.overlay.node_interfaces = Some(NodeInterfaces::parse_list(&["rosout"]).unwrap());
        let infra = InfraServices::from_model(&store);
        assert!(infra.param_store && infra.rosout && !infra.param_services);
    }

    /// Issue #6102 -- `node_interfaces = ["sim_time"]` beside the `params`
    /// store (a launch override fixes `use_sim_time`, no services served):
    /// the `/clock` subscription is sized, the parameter queryables are not.
    #[test]
    fn a_sim_time_only_list_sizes_the_clock_subscription_and_no_param_services() {
        use nros_orchestration_ir::node_interfaces::NodeInterfaces;
        let knobs = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let mut sim = infra_model("params");
        sim.overlay.node_interfaces = Some(NodeInterfaces::parse_list(&["sim_time"]).unwrap());
        assert_eq!(sim.features(), vec!["params", "sim_time"]);
        let infra = InfraServices::from_model(&sim);
        assert_eq!(
            infra.families(),
            nros_sizing_descriptor::InfraFamilies::Clock
        );
        assert!(infra.sim_time && infra.param_store && !infra.param_services && !infra.rosout);
        let mut none = infra_model("params");
        none.overlay.node_interfaces = Some(NodeInterfaces::None);
        let (sim, none) = (knobs(&sim), knobs(&none));
        assert_eq!(sim.param_service_nodes, 0);
        assert_eq!(sim.max_queryables, none.max_queryables);
        assert_eq!(
            sim.max_subscribers - none.max_subscribers,
            CLOCK_SUBSCRIPTIONS
        );
        assert_eq!(sim.max_cbs - none.max_cbs, CLOCK_SUBSCRIPTIONS);
    }

    /// phase-556 W11 -- `sim_time` reserves the `/clock` subscription ONCE PER
    /// EXECUTOR (the fixture model has two nodes, still one): a subscriber
    /// slot, a callback slot and a liveliness token, no publisher, no
    /// queryable. Reserved whether or not `use_sim_time` starts true.
    #[test]
    fn sim_time_reserves_one_clock_subscription_per_executor() {
        let knobs = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs(&infra_model(""));
        let clock = knobs(&infra_model("sim_time"));
        assert_eq!(
            clock.max_subscribers - none.max_subscribers,
            CLOCK_SUBSCRIPTIONS
        );
        assert_eq!(clock.max_cbs - none.max_cbs, CLOCK_SUBSCRIPTIONS);
        // Since phase-556 W13 naming `sim_time` brings the whole stock set, so
        // the parameter family's and `/rosout`'s shares are counted beside the
        // `/clock` subscription; the subscriber and callback rows above are
        // `/clock`'s alone (the other two families claim neither).
        let params = knobs(&infra_model("param_services"));
        assert_eq!(params.max_subscribers, clock.max_subscribers);
        assert_eq!(
            clock.max_liveliness - none.max_liveliness,
            PARAM_SERVICE_QUERYABLES * params.param_service_nodes
                + PARAM_EVENT_PUBLISHERS * params.param_service_nodes
                + 2 * ROSOUT_PUBLISHERS
                + CLOCK_SUBSCRIPTIONS
        );
        assert_eq!(
            clock.entity_liveliness_tokens, none.entity_liveliness_tokens,
            "a runtime entity, not one of the application's"
        );
        // `/clock` claims no publisher and no queryable: whatever the stock set
        // adds there is the parameter family's and `/rosout`'s.
        assert_eq!(clock.max_publishers, params.max_publishers);
        assert_eq!(clock.max_queryables, params.max_queryables);
        assert_eq!(
            InfraServices::from_model(&infra_model("sim_time"))
                .families()
                .tag(),
            "param+rosout+clock"
        );
    }

    /// Issue 1130 -- the knob-capped cell registry capacity is the largest
    /// single kind in any ONE component, over the five kinds a cell registers.
    #[test]
    fn cell_bound_is_the_largest_single_kind_in_any_one_component() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "talker", &["pub*3", "sub*5", "timer*4"]));
        inv.insert(stated(
            "b",
            "server",
            &["service_server*2", "service_client", "action_server"],
        ));
        let k = inv.derive().knobs().expect("derived").clone();
        assert_eq!(
            k.max_cell_entities, 3,
            "subscriptions and timers reach no cell registry; the largest kind \
             is a::talker's three publishers"
        );

        // Per component, never summed across the image: each cell has its own
        // registries, so two components with two publishers each need 2.
        let mut split = EntityInventory::new("test");
        split.insert(stated("a", "one", &["pub*2"]));
        split.insert(stated("b", "two", &["pub*2"]));
        assert_eq!(split.derive().knobs().unwrap().max_cell_entities, 2);

        // Zero is an ANSWER and travels as one, unfloored.
        let mut listener = EntityInventory::new("test");
        listener.insert(stated("a", "listener", &["sub", "timer"]));
        assert_eq!(listener.derive().knobs().unwrap().max_cell_entities, 0);
        assert!(
            listener
                .to_cmake()
                .contains("set(NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES 0)\n")
        );
        assert!(
            listener
                .to_env()
                .contains("NROS_RUNTIME_MAX_CELL_ENTITIES=0\n")
        );

        // One undeclared component and no transport carries either number.
        listener.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::Absent,
        });
        let cmake = listener.to_cmake();
        assert!(!cmake.contains("NROS_DERIVED_RUNTIME_MAX_CELL_ENTITIES"));
        assert!(!cmake.contains("NROS_DERIVED_MAX_LIVELINESS"));
        assert_eq!(listener.to_env(), "");
    }

    /// Registering the same component twice cannot double-count it: cmake
    /// re-runs `nano_ros_node_register` on every configure, and a workspace
    /// that reaches one package through two `add_subdirectory()` paths is a
    /// shape this tree already has.
    #[test]
    fn a_component_recorded_twice_is_recorded_once() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub*3"]));
        inv.insert(stated("a", "one", &["sub*3"]));
        assert_eq!(inv.len(), 1);
        assert_eq!(inv.derive().knobs().unwrap().max_cbs, 3);
    }

    /// Emission order is stable, so a write-if-changed consumer does not
    /// re-arm a reconfigure on every run.
    #[test]
    fn emission_order_is_stable() {
        let mut a = EntityInventory::new("test");
        a.insert(stated("z", "one", &["sub"]));
        a.insert(stated("a", "two", &["timer"]));
        let mut b = EntityInventory::new("test");
        b.insert(stated("a", "two", &["timer"]));
        b.insert(stated("z", "one", &["sub"]));
        assert_eq!(a.to_cmake(), b.to_cmake());
        assert_eq!(a.to_json(), b.to_json());
    }

    // -----------------------------------------------------------------
    // phase-403 step 1 -- the JOIN KEY.
    // -----------------------------------------------------------------

    /// Which kinds RECEIVE is the decision this step turns on, and the two
    /// predicates are deliberately different sets. Pinning both here is what
    /// stops someone "simplifying" one into the other: widening
    /// `receives_topic_sample` would price a service's request against a pool
    /// it never allocates from, and narrowing `receives` would leave the arena
    /// blind to four kinds that carry receive buffers.
    #[test]
    fn a_client_receives_and_a_publisher_does_not() {
        for k in [
            EntityKind::Subscription,
            EntityKind::ServiceServer,
            EntityKind::ServiceClient,
            EntityKind::ActionServer,
            EntityKind::ActionClient,
        ] {
            assert!(k.receives(), "{} receives a payload", k.tag());
        }
        for k in [
            EntityKind::Publisher,
            EntityKind::Timer,
            EntityKind::GuardCondition,
            EntityKind::Device,
        ] {
            assert!(!k.receives(), "{} receives nothing", k.tag());
        }
        // Only a subscription draws from the topic payload pools -- one
        // `alloc_payload_block` call site, reached only from
        // `declare_subscriber`.
        for k in ALL_ENTITY_KINDS {
            assert_eq!(
                k.receives_topic_sample(),
                *k == EntityKind::Subscription,
                "{} and the payload pools",
                k.tag()
            );
        }
    }

    /// The join key counts ENTITIES, not distinct types. Two subscriptions on
    /// one large type need two large payload BLOCKS, and a deduplicated type
    /// set would reserve one.
    #[test]
    fn the_subscribed_set_counts_entities_per_type() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/a",
                "sub:std_msgs/msg/Int32:/b",
                "sub:nav_msgs/msg/Odometry:/c",
                "pub:sensor_msgs/msg/Image:/d",
                "timer",
            ],
        ));
        let types = inv.subscribed_types();
        assert_eq!(
            types.types().expect("resolved"),
            &[
                ("nav_msgs/msg/Odometry".to_string(), 1),
                ("std_msgs/msg/Int32".to_string(), 2),
            ],
            "two subscriptions on Int32, one on Odometry, and the PUBLISHED \
             Image is not in the set"
        );
    }

    /// phase-461 W3 (issue 1352) -- the two INBOX families' join keys carry the
    /// WIRE type, which is what the bound inventory prices and what one inbox
    /// slot has to hold. The interface spelling in the RECEIVED view crosses no
    /// wire, so a join on it refuses -- which is what it did on every in-tree
    /// image until W3.
    #[test]
    fn the_inbox_families_join_on_the_wire_type_and_are_priced_apart() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/t",
                "service_server:tier4_system_msgs/srv/OperateMrm:/operate_mrm",
                "action_server:example_interfaces/action/Fibonacci:/fib",
            ],
        ));
        let names = |r: ReceivedTypes| -> Vec<String> {
            r.types()
                .expect("resolved")
                .iter()
                .map(|(t, _)| t.clone())
                .collect()
        };
        assert_eq!(
            names(inv.service_request_types()),
            vec!["tier4_system_msgs/srv/OperateMrm_Request".to_string()],
        );
        // phase-457 W1 (issue 1506) -- ALL THREE requests an action server's
        // queryables receive, because the three share one ring. Sorted, so
        // `action_msgs` comes first.
        assert_eq!(
            names(inv.action_request_types()),
            vec![
                "action_msgs/srv/CancelGoal_Request".to_string(),
                "example_interfaces/action/Fibonacci_GetResult_Request".to_string(),
                "example_interfaces/action/Fibonacci_SendGoal_Request".to_string(),
            ],
            "naming SendGoal alone under-sizes the ring: CancelGoal_Request carries a whole \
             GoalInfo and outweighs a small goal struct"
        );
        // Priced APART: a service is in neither of the action family's rows and
        // the reverse, so one family never inherits the other's worst case.
        assert!(
            names(inv.service_request_types())
                .iter()
                .all(|t| !t.contains("/action/"))
        );
        // And the subscription is in neither: it allocates from the payload
        // classes, not from a service inbox.
        for view in [inv.service_request_types(), inv.action_request_types()] {
            assert!(names(view).iter().all(|t| !t.contains("std_msgs")));
        }
        // Both reach the CMake projection, which is what the carrier joins.
        let c = inv.to_cmake();
        assert!(
            c.contains(
                "set(NROS_ENTITY_SERVICE_REQUEST_TYPES \"tier4_system_msgs/srv/OperateMrm_Request\")"
            ),
            "{c}"
        );
        assert!(
            c.contains(
                "set(NROS_ENTITY_ACTION_REQUEST_TYPES \"action_msgs/srv/CancelGoal_Request;example_interfaces/action/Fibonacci_GetResult_Request;example_interfaces/action/Fibonacci_SendGoal_Request\")"
            ),
            "{c}"
        );
    }

    /// A service SERVER receives requests and a service CLIENT receives
    /// replies, so both are in the wider set -- and neither is in the payload
    /// pools' set. The two views are what keep the arena (step 3) from
    /// re-deriving this and disagreeing.
    #[test]
    fn the_received_set_is_wider_than_the_subscribed_one() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:std_msgs/msg/Int32:/t",
                "service_server:demo/srv/Op_Request:/s",
                "service_client:demo/srv/Op_Response:/c",
                "pub:std_msgs/msg/Bool:/p",
            ],
        ));
        let sub: Vec<String> = inv
            .subscribed_types()
            .types()
            .expect("resolved")
            .iter()
            .map(|(t, _)| t.clone())
            .collect();
        assert_eq!(sub, vec!["std_msgs/msg/Int32".to_string()]);
        let recv: Vec<String> = inv
            .received_types()
            .types()
            .expect("resolved")
            .iter()
            .map(|(t, _)| t.clone())
            .collect();
        assert_eq!(
            recv,
            vec![
                "demo/srv/Op_Request".to_string(),
                "demo/srv/Op_Response".to_string(),
                "std_msgs/msg/Int32".to_string(),
            ],
            "a server's request and a client's reply are both received"
        );
        // And the publisher is in neither.
        assert!(!recv.contains(&"std_msgs/msg/Bool".to_string()));
    }

    /// An untyped SUBSCRIPTION refuses the set rather than being skipped. A
    /// skipped row is an under-report, and here it would size a payload class
    /// from the types that happened to be annotated.
    #[test]
    fn an_untyped_subscription_refuses_the_set_but_not_the_slot_count() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub:std_msgs/msg/Int32:/t", "sub"]));
        match inv.subscribed_types() {
            ReceivedTypes::Refused { reason } => {
                assert!(reason.contains("a::one"), "names the component: {reason}");
                assert!(reason.contains("subscription"), "names the kind: {reason}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
        // MAX_CBS does not need the type, so it still derives -- the two
        // questions have different inputs and different answers.
        assert_eq!(inv.derive().knobs().expect("derived").max_cbs, 2);
        // A timer has no type and that is not a refusal.
        let mut ok = EntityInventory::new("test");
        ok.insert(stated(
            "a",
            "one",
            &["sub:std_msgs/msg/Int32:/t", "timer*3"],
        ));
        assert!(ok.subscribed_types().types().is_some());
    }

    /// An image whose composition refused has NO subscribed set either. The
    /// un-annotated component's subscriptions are unknown, so a set composed
    /// over the rest is a subset of what the image receives -- and a payload
    /// class derived from a subset is too small.
    #[test]
    fn an_incomplete_image_has_no_subscribed_set() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["sub:std_msgs/msg/Int32:/t"]));
        inv.insert(ComponentEntities {
            pkg: "b".into(),
            component: "two".into(),
            class: "b::Two".into(),
            declaration: Declaration::Absent,
        });
        assert!(matches!(
            inv.subscribed_types(),
            ReceivedTypes::Refused { .. }
        ));
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_ENTITY_SUBSCRIBED_TYPES_STATUS \"refused\")"));
        assert!(
            !c.contains("set(NROS_ENTITY_SUBSCRIBED_TYPES "),
            "a refusal must publish no set at all: {c}"
        );
    }

    /// An image that declares entities and subscribes to NOTHING resolves to
    /// an EMPTY set, which is an answer and not a refusal: its payload pools
    /// are genuinely unused. The status is what tells the two apart, so the
    /// fragment must always carry one.
    #[test]
    fn a_subscriber_less_image_resolves_to_an_empty_set() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("a", "one", &["pub:std_msgs/msg/Bool:/p", "timer"]));
        assert_eq!(inv.subscribed_types().types().expect("resolved").len(), 0);
        let c = inv.to_cmake();
        assert!(c.contains("set(NROS_ENTITY_SUBSCRIBED_TYPES_STATUS \"resolved\")"));
        assert!(c.contains("set(NROS_ENTITY_SUBSCRIBED_TYPES \"\")"));
        assert!(c.contains("set(NROS_ENTITY_SUBSCRIBED_ENTITY_COUNT 0)"));
    }

    /// The CMake projection carries the join key in the shape
    /// `_nros_bounds_join_subscribed` parses: a `;` list of names and a
    /// parallel `;` list of `type=count`.
    #[test]
    fn the_cmake_projection_carries_the_join_key() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated(
            "a",
            "one",
            &[
                "sub:nav_msgs/msg/Odometry:/k",
                "sub:std_msgs/msg/Int32:/t",
                "sub:std_msgs/msg/Int32:/u",
            ],
        ));
        let c = inv.to_cmake();
        assert!(c.contains(
            "set(NROS_ENTITY_SUBSCRIBED_TYPES \"nav_msgs/msg/Odometry;std_msgs/msg/Int32\")"
        ));
        assert!(c.contains(
            "set(NROS_ENTITY_SUBSCRIBED_TYPE_COUNTS \"nav_msgs/msg/Odometry=1;std_msgs/msg/Int32=2\")"
        ));
        assert!(c.contains("set(NROS_ENTITY_SUBSCRIBED_ENTITY_COUNT 3)"));
    }

    /// The measured island. Its four components, exactly as their ctors read
    /// today, and the two numbers the bring-up conflated.
    ///
    /// 33 entities is what a human counts and what
    /// `docs/roadmap/phase-3-canhubk344-real-silicon.md` recorded; 19 is the
    /// callback-slot demand, because the 14 publishers claim no slot. The board
    /// `.conf` pins 36.
    /// Issue 1270 -- a two-node model with one application service server,
    /// with `features` as the bringup's `execution.features`.
    fn infra_model(features: &str) -> nros_orchestration_ir::overlay::LoadedModel {
        let yaml = format!(
            r#"
meta:
  version: 1
structure:
  nodes:
    /a: {{ scope: s.launch.xml, pkg: p, exec: a, node_name: a }}
    /b: {{ scope: s.launch.xml, pkg: p, exec: b, node_name: b }}
  services:
    /add:
      type: example_interfaces/srv/AddTwoInts
      server: [/a/add]
  topics:
    /chatter:
      type: std_msgs/msg/String
      pub: [/b/chatter]
execution:
  features: [{features}]
"#
        );
        let mut m = nros_orchestration_ir::overlay::LoadedModel::from_legacy_yaml(&yaml)
            .expect("model fixture parses");
        m.overlay.node_interfaces = crate::entity_inventory::stock_unless_named(features);
        m
    }

    /// Issue 1270 -- `param_services` in the bringup is six queryables PER
    /// NODE in the session pool, and `lifecycle` five once. Before this the
    /// inventory left both out, so every image declaring them derived a pool
    /// short by exactly those servers and failed registration at boot.
    #[test]
    fn declared_infrastructure_services_are_counted_into_the_queryable_pool() {
        let knobs = |features: &str| {
            EntityInventory::from_model("t", &(infra_model(features)).clone())
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let none = knobs("");
        // Issue 1572 -- `/b/chatter` states no durability, so its cache
        // queryable is in the table at the worst case: one slot.
        assert_eq!(none.tl_slots, 1);
        let tl = none.tl_slots;
        assert_eq!(none.max_queryables, 1 + tl, "the application's one server");
        assert_eq!(none.infra_queryables, 0);
        assert_eq!(none.param_service_nodes, 0);

        let params = knobs("param_services");
        assert_eq!(params.param_service_nodes, 2, "one set of six per node");
        assert_eq!(params.max_queryables, 1 + tl + 2 * PARAM_SERVICE_QUERYABLES);

        let both = knobs("param_services, lifecycle");
        assert_eq!(
            both.max_queryables,
            1 + tl
                + 2 * PARAM_SERVICE_QUERYABLES
                + nros_sizing_descriptor::infra::ZENOH_LIFECYCLE_QUERYABLES
        );
        assert_eq!(
            both.max_cbs - none.max_cbs,
            CLOCK_SUBSCRIPTIONS,
            "both families live outside the executor arena: no callback slot; \
             the stock `/clock` subscription they come with claims one"
        );

        // phase-461 W6 -- the `params` axis is the store without the
        // services: no queryable, no service node.
        let store = knobs("params");
        assert_eq!(store.max_queryables, none.max_queryables);
        assert_eq!(store.infra_queryables, 0);
        assert_eq!(store.param_service_nodes, 0);
        // And beside `param_services` it changes nothing: that image serves.
        assert_eq!(
            knobs("param_services, params").max_queryables,
            params.max_queryables
        );

        // `safety` is a real feature and not a queryable question.
        assert_eq!(knobs("safety").max_queryables, 1 + tl);
    }

    /// Issue 1688 -- the typed `[lifecycle]` block reaches the model as a
    /// per-node `lifecycle_autostart`, NOT as `execution.features`, and the
    /// entry registers the family from that field. So the block alone must
    /// size the pools exactly as `features = ["lifecycle"]` does: five
    /// queryables and the `transition_event` publisher. Before the fix this
    /// derived `features = []`'s numbers, and `linux_rust_remap` (one
    /// publisher of its own) was built with `ZPICO_MAX_PUBLISHERS=1` and died
    /// at boot registering lifecycle.
    #[test]
    fn the_typed_lifecycle_block_sizes_the_pools_like_the_feature() {
        let derive = |m: &nros_orchestration_ir::overlay::LoadedModel| {
            EntityInventory::from_model("t", m)
                .expect("model describes wiring")
                .derive()
                .knobs()
                .expect("derived")
                .clone()
        };
        let feature = derive(&infra_model("lifecycle"));
        let none = derive(&infra_model(""));
        // Issue 2780 -- the machine count the Zephyr heap floor prices: one
        // machine for the feature switch, none without it.
        assert_eq!(feature.lifecycle_machines, 1);
        assert_eq!(none.lifecycle_machines, 0);

        for autostart in [
            ros_launch_manifest_model::Autostart::Active,
            ros_launch_manifest_model::Autostart::Configure,
            // `none` skips the boot transitions and still registers the five
            // services, so it costs the same.
            ros_launch_manifest_model::Autostart::None,
        ] {
            let mut block = infra_model("");
            block
                .model
                .structure
                .nodes
                .values_mut()
                .for_each(|n| n.lifecycle_autostart = Some(autostart));
            assert!(model_declares_lifecycle_block(&block.clone()));
            assert_eq!(
                InfraServices::from_model(&block.clone()).families().tag(),
                "lifecycle"
            );
            let k = derive(&block);
            assert_eq!(k.max_queryables, feature.max_queryables, "{autostart:?}");
            assert_eq!(k.max_publishers, feature.max_publishers, "{autostart:?}");
            assert_eq!(
                k.max_liveliness, feature.max_liveliness,
                "{autostart:?}: the block must pay for `transition_event`'s token"
            );
            assert!(
                k.max_liveliness > none.max_liveliness,
                "{autostart:?}: the block must pay for `transition_event`'s token"
            );
        }

        // Negative control: no block and no feature is still no family.
        assert!(!model_declares_lifecycle_block(&(infra_model("")).clone()));
        assert_eq!(
            InfraServices::from_model(&infra_model("")).families().tag(),
            "none"
        );
    }

    /// Issue 1378 -- **an action server costs FOUR queryables, not three.**
    ///
    /// The three are `send_goal` / `cancel_goal` / `get_result`. The fourth is
    /// the cache queryable its `<action>/_action/status` publisher declares:
    /// `nros-node` creates that publisher with
    /// `rcl_action_qos_profile_status_default` (TRANSIENT_LOCAL), and on zenoh a
    /// transient-local publisher serves its retained sample from a queryable.
    /// Nothing declares that topic, so the action-server row is the only thing
    /// that can pay for it -- which is why this term is unconditional here and
    /// in `nros_sizing_descriptor::transient_local_publishers`, whose rule this
    /// derivation calls rather than restates.
    ///
    /// Measured before the fix on `examples/qemu-armv7a-nuttx/c/action-server`:
    /// the table was sized to exactly three and the fourth declaration failed
    /// `Full` at boot, taking `rclc_executor_attach_action_server` to -1.
    #[test]
    fn an_action_server_owes_a_fourth_queryable_for_its_status_cache() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("p", "n", &["action_server:example/action/Fib:/fib"]));
        let d = inv.derive();
        let k = d.knobs().expect("derived");
        assert_eq!(
            k.max_queryables,
            ACTION_SERVER_QUERYABLES + 1,
            "three action services plus the /status cache queryable"
        );

        // A SERVICE server owes no cache slot: it has no publisher at all. The
        // two terms must not be folded into one multiplier.
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("p", "n", &["service_server:example/srv/Add:/add"]));
        assert_eq!(inv.derive().knobs().expect("derived").max_queryables, 1);
    }

    /// The transient-local retention pool travels BESIDE the queryable table,
    /// from the same rule, and a refusal travels as a refusal.
    ///
    /// The table counts a refused rule as zero, which is its safe direction;
    /// the pool must not, because a published `0` would size a retention pool
    /// of no slots for an image that may have latched publishers. So the
    /// fragment states a count only when the rule stated one. Measured before
    /// this on the Autoware Safety Island (a Zephyr west entry): the table
    /// derived 31 with five latched publishers in it, the pool never heard of
    /// them and kept its builtin 2, and the third `create_publisher` failed.
    #[test]
    fn the_transient_local_count_is_published_only_when_the_rule_states_it() {
        let mut inv = EntityInventory::new("test");
        inv.insert(stated("p", "n", &["action_server:example/action/Fib:/fib"]));
        let k = inv.derive().knobs().expect("derived").clone();
        assert_eq!(k.tl_publishers, nros_sizing_descriptor::Fact::Stated(1));
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_DERIVED_TL_PUBLISHERS 1)\n"),
            "{cmake}"
        );
        // The refusal half is
        // `a_silent_publisher_sizes_the_transient_local_pools_for_the_worst_case`
        // (issue 1572: a refused count sizes for the worst case, never zero).
    }

    /// Issue 1270 -- the configure's inventory is metadata MERGED with the
    /// model, and metadata carries no bringup features: the model's
    /// declaration must survive the merge and reach the CMake knob.
    #[test]
    fn the_merge_keeps_the_families_the_model_declares() {
        let model_inv =
            EntityInventory::from_model("model", &(infra_model("param_services")).clone())
                .expect("model describes wiring");
        let mut meta = EntityInventory::new("meta");
        meta.insert(stated("p", "a", &["timer"]));
        let merged = meta.merged_per_kind_max(&model_inv);
        let k = merged.derive().knobs().expect("derived").clone();
        assert_eq!(k.infra_queryables, 2 * PARAM_SERVICE_QUERYABLES);
        let cmake = merged.to_cmake();
        assert!(
            cmake.contains(&format!(
                "set(NROS_DERIVED_MAX_QUERYABLES {})\n",
                // + 1: `/b/chatter`'s worst-case cache queryable (issue 1572).
                1 + 1 + 2 * PARAM_SERVICE_QUERYABLES
            )),
            "{cmake}"
        );
        assert!(
            cmake.contains("of which 12 are the runtime's own servers"),
            "the runtime's share is attributed: {cmake}"
        );
        // Issue 1485 -- and the application's share is a NUMBER, the one the
        // zenoh shim subtracts to give the runtime its builtin inbox. The
        // table minus the runtime's twelve: the model's one service server,
        // plus `/b/chatter`'s worst-case cache queryable (issue 1572).
        assert!(
            cmake.contains("set(NROS_ENTITY_APP_QUERYABLES 2)\n"),
            "the application's share is published: {cmake}"
        );
        // Issue 2780 -- and the node count the Zephyr heap floor is priced
        // from: two nodes carry the six servers each (the twelve above).
        assert!(
            cmake.contains("set(NROS_ENTITY_PARAM_SERVICE_NODES 2)\n"),
            "the parameter-service node count is published: {cmake}"
        );
    }

    #[test]
    fn the_island_derives_nineteen_slots_from_thirty_three_entities() {
        let mut inv = EntityInventory::new("island");
        inv.insert(stated(
            "autoware_mrm_handler",
            "mrm_handler",
            &["sub*7", "pub*5", "service_client*2", "timer"],
        ));
        inv.insert(stated(
            "autoware_stop_mode_operator",
            "stop_mode_operator",
            &["pub*4", "sub*3", "timer"],
        ));
        inv.insert(stated(
            "autoware_mrm_comfortable_stop_operator",
            "mrm_comfortable_stop_operator",
            &["service_server", "pub*3", "timer"],
        ));
        inv.insert(stated(
            "autoware_mrm_emergency_stop_operator",
            "mrm_emergency_stop_operator",
            &["sub", "service_server", "pub*2", "timer"],
        ));
        let k = inv.derive().knobs().expect("derived").clone();
        assert_eq!(k.entity_total, 33);
        assert_eq!(k.per_kind["publisher"], 14);
        assert_eq!(k.per_kind["subscription"], 11);
        assert_eq!(k.per_kind["timer"], 4);
        assert_eq!(k.per_kind["service_server"], 2);
        assert_eq!(k.per_kind["service_client"], 2);
        assert_eq!(k.max_cbs, 19);
    }
}

#[cfg(test)]
mod from_model_tests {
    use super::*;
    use ros_launch_manifest_model::{ParamType, SystemModel};

    /// phase-412 -- the island's own resolved model, cut down to the shape that
    /// matters: two nodes, three topics, one of them internal.
    ///
    /// Asserts the counts the pool derivation consumes, not the parse: the
    /// question is whether `structure.topics` yields the same per-node sub/pub
    /// sets the hand-written `ENTITIES` lists did.
    fn model_from_yaml(y: &str) -> SystemModel {
        serde_yaml_ng::from_str(y).expect("model fixture parses")
    }

    /// A model running `nodes`, whose contract declares `params` per node.
    /// A node listed in `nodes` and absent from `params` has no entry (it
    /// said nothing); one listed with no names gets `{}`, the empty entry the
    /// resolver writes for `params: {}` (phase-446 F1).
    fn param_model(nodes: &[&str], params: &[(&str, &[(&str, &str)])]) -> SystemModel {
        let mut y = String::from("meta: { version: 1 }\nstructure:\n  nodes:\n");
        for n in nodes {
            let short = n.rsplit('/').next().unwrap();
            y.push_str(&format!(
                "    {n}: {{ scope: s.launch.xml, pkg: p, exec: {short}, node_name: {short} }}\n"
            ));
        }
        if !params.is_empty() {
            y.push_str("contracts:\n  node_params:\n");
            for (node, ps) in params {
                if ps.is_empty() {
                    y.push_str(&format!("    {node}: {{}}\n"));
                    continue;
                }
                y.push_str(&format!("    {node}:\n"));
                for (name, ty) in *ps {
                    y.push_str(&format!("      {name}: {{ type: {ty} }}\n"));
                }
            }
        }
        model_from_yaml(&y)
    }

    fn recorded(rows: &[(&str, &[(&str, ParamType)])]) -> RecordedParams {
        rows.iter()
            .map(|(node, ps)| {
                (
                    (*node).to_string(),
                    ps.iter().map(|(n, t)| ((*n).to_string(), *t)).collect(),
                )
            })
            .collect()
    }

    /// Issue 2768 -- THE CASE: no contract states `params:`, and the code of
    /// one node declares 41. The store is sized from what the code declares,
    /// not left at its default for configure to overflow.
    #[test]
    fn the_codes_recorded_declarations_size_a_store_no_contract_states() {
        let model = param_model(&["/seeds_c", "/seeds_cpp"], &[]);
        let gains: Vec<String> = (0..40).map(|i| format!("gain_{i:02}")).collect();
        let mut c: Vec<(&str, ParamType)> = vec![("ctrl_period_ms", ParamType::Integer)];
        c.extend(gains.iter().map(|g| (g.as_str(), ParamType::Integer)));
        let rec = recorded(&[
            ("/seeds_c", &c),
            ("/seeds_cpp", &[("ctrl_period_ms", ParamType::Integer)]),
        ]);
        assert_eq!(
            ParamDeclarations::from_model(&model),
            ParamDeclarations::Absent
        );
        let floored = ParamDeclarations::from_model_with(&model, Some(&rec));
        let z = floored
            .sizing()
            .expect("the recorded declarations size the store");
        assert_eq!(z.declared, 42);
        // Every declared name plus each node's seeded `use_sim_time`.
        assert_eq!(z.max_parameters, 44);
    }

    /// Issue 2768 -- the contract and the record UNION by name; where both
    /// name a parameter the contract's type stands, and a node the contract
    /// is silent on is stated by the record instead of refusing.
    #[test]
    fn the_record_adds_what_the_contract_omits_and_the_contract_keeps_its_types() {
        let model = param_model(&["/a", "/b"], &[("/a", &[("x", "string")])]);
        assert!(matches!(
            ParamDeclarations::from_model(&model),
            ParamDeclarations::Refused { .. }
        ));
        let rec = recorded(&[
            ("/a", &[("x", ParamType::Integer), ("y", ParamType::Bool)]),
            ("/b", &[("z", ParamType::Double)]),
        ]);
        let ParamDeclarations::Declared { nodes, params } =
            ParamDeclarations::from_model_with(&model, Some(&rec))
        else {
            panic!("a record covering every node states the store");
        };
        assert_eq!(nodes, vec!["/a".to_string(), "/b".to_string()]);
        let got: Vec<(&str, &str, ParamType)> = params
            .iter()
            .map(|p| (p.node.as_str(), p.name.as_str(), p.ty))
            .collect();
        assert_eq!(
            got,
            vec![
                ("/a", "x", ParamType::String),
                ("/a", "y", ParamType::Bool),
                ("/b", "z", ParamType::Double),
            ]
        );
    }

    /// Issue 2768 -- no record changes nothing, and a record of no
    /// declarations with no contract is still nobody saying anything.
    #[test]
    fn no_record_or_an_empty_one_leaves_the_contracts_answer() {
        let model = param_model(&["/a"], &[("/a", &[("x", "integer")])]);
        assert_eq!(
            ParamDeclarations::from_model_with(&model, None),
            ParamDeclarations::from_model(&model)
        );
        let silent = param_model(&["/a", "/b"], &[]);
        let empty = recorded(&[("/a", &[]), ("/b", &[])]);
        assert_eq!(
            ParamDeclarations::from_model_with(&silent, Some(&empty)),
            ParamDeclarations::Absent
        );
    }

    /// Issue 2768 -- a C++ component that declares nothing in code and reads
    /// parameters its launch file SEEDS (`flags: [true, false]`, `rate: 5`).
    fn seeded_model() -> SystemModel {
        model_from_yaml(
            "meta: { version: 1 }\nstructure:\n  nodes:\n    /talker: { scope: s.launch.xml, pkg: p, \
             exec: talker, node_name: talker, params: { flags: ['true', 'false'], rate: 5 } }\n",
        )
    }

    /// Issue 2768 -- the seeds are declarations: where the probe watched the
    /// node, each seed takes a slot of the type the DEVICE reads it as, so a
    /// store sized from the declarations holds what the image seeds at boot.
    #[test]
    fn a_launch_seed_is_a_declaration_of_the_type_the_device_reads() {
        let model = seeded_model();
        let watched = recorded(&[("/talker", &[])]);
        let ParamDeclarations::Declared { nodes, params } =
            ParamDeclarations::from_model_with(&model, Some(&watched))
        else {
            panic!("a seeded node the probe watched declares its seeds");
        };
        assert_eq!(nodes, vec!["/talker".to_string()]);
        let got: Vec<(&str, ParamType)> = params.iter().map(|p| (p.name.as_str(), p.ty)).collect();
        assert_eq!(
            got,
            vec![
                ("flags", ParamType::BoolArray),
                ("rate", ParamType::Integer)
            ]
        );
        // The code's own declaration of the same name keeps its type.
        let declares = recorded(&[("/talker", &[("rate", ParamType::Double)])]);
        let ParamDeclarations::Declared { params, .. } =
            ParamDeclarations::from_model_with(&model, Some(&declares))
        else {
            panic!("declared");
        };
        assert!(
            params
                .iter()
                .any(|p| p.name == "rate" && p.ty == ParamType::Double)
        );
    }

    /// Issue 2768 -- the negative control: with no probe record the seeds are
    /// NOT counted (a seeded node would read as the only declaration and every
    /// other node as silent), so the answer is exactly what it was.
    #[test]
    fn an_unwatched_seeded_image_keeps_its_answer() {
        let model = seeded_model();
        assert_eq!(
            ParamDeclarations::from_model_with(&model, None),
            ParamDeclarations::from_model(&model)
        );
        assert_eq!(
            ParamDeclarations::from_model(&model),
            ParamDeclarations::Absent
        );
    }

    /// Issue 2768 -- THE CASE: a shared runtime where one image's code declares
    /// parameters and the others' code was watched declaring none. Each silent
    /// image declares zero, so the union is the declaring image's parameters,
    /// not a refusal. `examples/workspaces/features` (17 images) refused here.
    #[test]
    fn an_image_watched_declaring_nothing_declares_zero_in_a_shared_runtime() {
        let declaring = param_model(&["/mixed"], &[]);
        let silent = param_model(&["/a", "/b"], &[]);
        let rec_declaring = recorded(&[("/mixed", &[("gain", ParamType::Double)])]);
        let rec_silent = recorded(&[("/a", &[]), ("/b", &[])]);
        let union = ParamDeclarations::union_over_images(&[
            (
                "mixed_params".into(),
                ParamDeclarations::for_shared_runtime(&declaring, Some(&rec_declaring), true),
            ),
            (
                "listener".into(),
                ParamDeclarations::for_shared_runtime(&silent, Some(&rec_silent), true),
            ),
        ]);
        let ParamDeclarations::Declared { nodes, params } = union else {
            panic!("a watched image declaring nothing must not refuse the union: {union:?}");
        };
        assert_eq!(
            nodes,
            vec!["/a".to_string(), "/b".to_string(), "/mixed".to_string()]
        );
        assert_eq!(params.len(), 1);
        assert_eq!(params[0].name, "gain");
    }

    /// Issue 2768 -- the negative controls. An image the probe did NOT watch is
    /// still unknown, so the mix still refuses; every image watched declaring
    /// nothing is still `Absent`; and ALONE a watched image declaring nothing
    /// keeps the single-image answer (`Absent`, the store at its configured
    /// size), which this issue does not change.
    #[test]
    fn an_unwatched_image_still_refuses_the_mix_and_one_image_is_unchanged() {
        let declaring = param_model(&["/mixed"], &[]);
        let silent = param_model(&["/a"], &[]);
        let rec_declaring = recorded(&[("/mixed", &[("gain", ParamType::Double)])]);
        let rec_silent = recorded(&[("/a", &[])]);
        let unwatched = ParamDeclarations::union_over_images(&[
            (
                "mixed_params".into(),
                ParamDeclarations::for_shared_runtime(&declaring, Some(&rec_declaring), true),
            ),
            (
                "listener".into(),
                ParamDeclarations::for_shared_runtime(&silent, None, true),
            ),
        ]);
        assert!(
            matches!(&unwatched, ParamDeclarations::Refused { reason } if reason.contains("listener")),
            "{unwatched:?}"
        );
        let all_silent = ParamDeclarations::union_over_images(&[
            (
                "a".into(),
                ParamDeclarations::for_shared_runtime(&silent, Some(&rec_silent), true),
            ),
            (
                "b".into(),
                ParamDeclarations::for_shared_runtime(&silent, Some(&rec_silent), true),
            ),
        ]);
        assert_eq!(all_silent, ParamDeclarations::Absent);
        assert_eq!(
            ParamDeclarations::from_model_with(&silent, Some(&rec_silent)),
            ParamDeclarations::Absent
        );
    }

    /// Issue 2964 -- in a shared runtime too, a silent record is a zero only
    /// when its watch held. An image with a node that allows undeclared
    /// parameters (its sidecar says `parameter_declarations_watched: false`)
    /// stays unknown, so beside a declaring image the union refuses and the
    /// store keeps its default, as for an image nobody watched.
    #[test]
    fn a_shared_runtime_image_whose_watch_broke_keeps_the_default() {
        let declaring = param_model(&["/mixed"], &[]);
        let silent = param_model(&["/a"], &[]);
        let rec_declaring = recorded(&[("/mixed", &[("gain", ParamType::Double)])]);
        let rec_silent = recorded(&[("/a", &[])]);
        assert_eq!(
            ParamDeclarations::for_shared_runtime(&silent, Some(&rec_silent), false),
            ParamDeclarations::Absent
        );
        let union = ParamDeclarations::union_over_images(&[
            (
                "mixed_params".into(),
                ParamDeclarations::for_shared_runtime(&declaring, Some(&rec_declaring), true),
            ),
            (
                "listener".into(),
                ParamDeclarations::for_shared_runtime(&silent, Some(&rec_silent), false),
            ),
        ]);
        assert!(
            matches!(&union, ParamDeclarations::Refused { reason } if reason.contains("listener")),
            "{union:?}"
        );
    }

    /// The downstream island in the shape phase-446 W4 was measured on: four
    /// component nodes, 21 scalar parameters, the longest name 35 bytes.
    const ISLAND_NODES: [&str; 4] = [
        "/system/mrm_handler",
        "/system/stop_mode_operator",
        "/system/leader_election",
        "/system/diag_aggregator",
    ];
    const MRM: &[(&str, &str)] = &[
        ("update_rate", "integer"),
        ("timeout_operation_mode_availability", "double"),
        ("use_emergency_holding", "bool"),
        ("turning_hazard_on.emergency", "bool"),
        ("timeout_emergency_recovery", "double"),
        ("use_parking_after_stopped", "bool"),
        ("use_pull_over", "bool"),
    ];
    const STOP: &[(&str, &str)] = &[
        ("stop_hold_acceleration", "double"),
        ("enable_auto_parking", "bool"),
        ("timeout_sec", "double"),
        ("publish_rate", "integer"),
        ("velocity_threshold", "double"),
        ("use_brake", "bool"),
    ];
    const LEADER: &[(&str, &str)] = &[
        ("heartbeat_period", "double"),
        ("election_timeout", "double"),
        ("node_id", "integer"),
        ("peers_count", "integer"),
        ("verbose", "bool"),
    ];
    const DIAG: &[(&str, &str)] = &[
        ("period", "double"),
        ("min_level", "integer"),
        ("use_emergency", "bool"),
    ];

    fn island_params() -> Vec<(&'static str, &'static [(&'static str, &'static str)])> {
        vec![
            (ISLAND_NODES[0], MRM),
            (ISLAND_NODES[1], STOP),
            (ISLAND_NODES[2], LEADER),
            (ISLAND_NODES[3], DIAG),
        ]
    }

    fn with_params(m: &SystemModel) -> EntityInventory {
        let mut inv = EntityInventory::new("test");
        inv.set_param_declarations(ParamDeclarations::from_model(m));
        inv
    }

    /// phase-446 W4 acceptance -- 21 declared scalars on four nodes derive 25
    /// slots (one seeded `use_sim_time` per node), a 35-byte name bound, and
    /// ZERO for every capacity, because no node declares a string or an array.
    /// At those limits `ParameterStorage<25>` measured 4,200 bytes against
    /// 285,440 for the default 32 slots.
    #[test]
    fn four_nodes_and_twenty_one_scalars_size_the_store_to_twenty_five_slots() {
        let m = param_model(&ISLAND_NODES, &island_params());
        let z = ParamDeclarations::from_model(&m)
            .sizing()
            .expect("every node declares, so the store is sized");
        assert_eq!(z.declared, 21);
        assert_eq!(z.max_parameters, 25, "21 declared + 4 seeded use_sim_time");
        assert_eq!(
            z.max_param_name_len, 35,
            "timeout_operation_mode_availability"
        );
        for (knob, cap) in z.capacities() {
            assert_eq!(cap, &ParamCapacity::Unused, "{knob}: no node uses it");
        }
        let c = with_params(&m).to_cmake();
        for line in [
            "set(NROS_PARAM_DECLARATION_STATUS \"declared\")\n",
            "set(NROS_PARAM_DECLARED_COUNT 21)\n",
            "set(NROS_DERIVED_MAX_PARAMETERS 25)\n",
            "set(NROS_DERIVED_MAX_PARAM_NAME_LEN 35)\n",
            "set(NROS_DERIVED_MAX_STRING_VALUE_LEN 0)\n",
            "set(NROS_DERIVED_MAX_ARRAY_LEN 0)\n",
            "set(NROS_DERIVED_MAX_STRING_ARRAY_LEN 0)\n",
            "set(NROS_DERIVED_MAX_BYTE_ARRAY_LEN 0)\n",
        ] {
            assert!(c.contains(line), "missing {line:?} in:\n{c}");
        }
        assert!(!c.contains("NROS_PARAM_NEEDS_"), "{c}");
    }

    /// A declared string gets NO number from the contract: the fragment names
    /// the parameter and the knob, and the board supplies the size or the
    /// `nros-params` build refuses. The other capacities stay independent.
    #[test]
    fn a_declared_string_asks_the_board_and_derives_no_capacity() {
        let mut ps = island_params();
        let extra: &[(&str, &str)] = &[("greeting", "string"), ("rate", "integer")];
        ps[3] = (ISLAND_NODES[3], extra);
        let m = param_model(&ISLAND_NODES, &ps);
        let z = ParamDeclarations::from_model(&m).sizing().unwrap();
        match &z.string_value_len {
            ParamCapacity::NeededBy(p) => {
                assert_eq!(p.token(), "/system/diag_aggregator:greeting:string");
            }
            other => panic!("a string is declared, got {other:?}"),
        }
        assert_eq!(z.array_len, ParamCapacity::Unused);
        assert_eq!(z.byte_array_len, ParamCapacity::Unused);
        let c = with_params(&m).to_cmake();
        assert!(
            c.contains(
                "set(NROS_PARAM_NEEDS_MAX_STRING_VALUE_LEN \
                 \"/system/diag_aggregator:greeting:string\")\n"
            ),
            "{c}"
        );
        assert!(!c.contains("NROS_DERIVED_MAX_STRING_VALUE_LEN"), "{c}");
        assert!(c.contains("set(NROS_DERIVED_MAX_ARRAY_LEN 0)\n"), "{c}");
    }

    /// Each capacity answers to its own types: `string_array` needs a string
    /// length AND its own element count (not `MAX_ARRAY_LEN`, issue 2647),
    /// `byte_array` only the byte-array length.
    #[test]
    fn each_array_type_asks_for_the_capacities_it_uses() {
        let a: &[(&str, &str)] = &[("names", "string_array")];
        let b: &[(&str, &str)] = &[("blob", "byte_array")];
        let m = param_model(&["/a", "/b"], &[("/a", a), ("/b", b)]);
        let z = ParamDeclarations::from_model(&m).sizing().unwrap();
        assert!(matches!(z.string_value_len, ParamCapacity::NeededBy(ref p) if p.name == "names"));
        assert_eq!(z.array_len, ParamCapacity::Unused);
        assert!(matches!(z.string_array_len, ParamCapacity::NeededBy(ref p) if p.name == "names"));
        assert!(matches!(z.byte_array_len, ParamCapacity::NeededBy(ref p) if p.name == "blob"));

        let i: &[(&str, &str)] = &[("gains", "double_array")];
        let m = param_model(&["/a"], &[("/a", i)]);
        let z = ParamDeclarations::from_model(&m).sizing().unwrap();
        assert_eq!(z.string_value_len, ParamCapacity::Unused);
        assert!(matches!(z.array_len, ParamCapacity::NeededBy(_)));
        assert_eq!(z.string_array_len, ParamCapacity::Unused);
        assert_eq!(z.byte_array_len, ParamCapacity::Unused);
    }

    /// Absence is not zero: a contract that declares no parameters leaves
    /// every store knob to its configured value.
    #[test]
    fn a_contract_without_params_derives_nothing() {
        let m = param_model(&ISLAND_NODES, &[]);
        assert_eq!(ParamDeclarations::from_model(&m), ParamDeclarations::Absent);
        let c = with_params(&m).to_cmake();
        assert!(
            c.contains("set(NROS_PARAM_DECLARATION_STATUS \"absent\")\n"),
            "{c}"
        );
        assert!(!c.contains("NROS_DERIVED_MAX_PARAM"), "{c}");
        assert!(!c.contains("NROS_DERIVED_MAX_STRING_VALUE_LEN"), "{c}");
    }

    /// One node that declares nothing makes the whole store unsized: its code
    /// may declare anything, and a count over the other nodes is short.
    #[test]
    fn a_node_that_declares_no_params_refuses_the_store() {
        let ps = island_params();
        let m = param_model(&ISLAND_NODES, &ps[..3]);
        let d = ParamDeclarations::from_model(&m);
        match &d {
            ParamDeclarations::Refused { reason } => {
                assert!(reason.contains("/system/diag_aggregator"), "{reason}");
            }
            other => panic!("a silent node must refuse, got {other:?}"),
        }
        assert_eq!(d.sizing(), None);
        let c = with_params(&m).to_cmake();
        assert!(
            c.contains("set(NROS_PARAM_DECLARATION_STATUS \"refused\")\n"),
            "{c}"
        );
        assert!(!c.contains("NROS_DERIVED_MAX_PARAMETERS"), "{c}");
    }

    /// phase-446 F1 -- an EMPTY entry is a declaration of none, not silence.
    /// The same image with `/system/diag_aggregator: {}` is sized, and that
    /// node gets only its seeded `use_sim_time`; drop the entry and the image
    /// refuses again, naming it. (`tests/param_declarations_resolve.rs` makes
    /// the same pair through the pinned resolver.)
    #[test]
    fn an_empty_params_entry_declares_none_and_a_missing_one_refuses() {
        let none: &[(&str, &str)] = &[];
        let mut ps = island_params();
        ps[3] = (ISLAND_NODES[3], none);
        let m = param_model(&ISLAND_NODES, &ps);
        assert_eq!(
            m.contracts
                .node_params
                .get(ISLAND_NODES[3])
                .map(|p| p.len()),
            Some(0),
            "the fixture carries the empty entry"
        );
        let d = ParamDeclarations::from_model(&m);
        let ParamDeclarations::Declared { nodes, params } = &d else {
            panic!("an empty entry counts as declared, got {d:?}");
        };
        assert!(nodes.iter().any(|n| n == ISLAND_NODES[3]), "{nodes:?}");
        assert!(
            params.iter().all(|p| p.node != ISLAND_NODES[3]),
            "{params:?}"
        );
        let z = d
            .sizing()
            .expect("every node declares, so the store is sized");
        assert_eq!(z.declared, 18, "21 less the three DIAG names");
        assert_eq!(
            z.max_parameters, 22,
            "18 declared + 4 seeded; the empty node's one slot is its seed"
        );
        let c = with_params(&m).to_cmake();
        assert!(
            c.contains("set(NROS_PARAM_DECLARATION_STATUS \"declared\")\n"),
            "{c}"
        );
        assert!(c.contains("set(NROS_DERIVED_MAX_PARAMETERS 22)\n"), "{c}");

        let m = param_model(&ISLAND_NODES, &ps[..3]);
        match ParamDeclarations::from_model(&m) {
            ParamDeclarations::Refused { reason } => {
                assert!(reason.contains(ISLAND_NODES[3]), "{reason}");
                assert!(reason.starts_with("1 of 4 nodes"), "{reason}");
            }
            other => panic!("no entry must refuse, got {other:?}"),
        }
    }

    /// A contract that names `use_sim_time` itself does not get a second
    /// slot: the seed steps aside for the node's own declaration.
    #[test]
    fn a_declared_use_sim_time_shares_the_seeded_slot() {
        let a: &[(&str, &str)] = &[("use_sim_time", "bool"), ("rate", "integer")];
        let m = param_model(&["/a"], &[("/a", a)]);
        let z = ParamDeclarations::from_model(&m).sizing().unwrap();
        assert_eq!(z.declared, 2);
        assert_eq!(z.max_parameters, 2);
        assert_eq!(z.max_param_name_len, "use_sim_time".len());
    }

    /// The model is the only source of parameter declarations, so the merge
    /// with a metadata declaration keeps the model's.
    #[test]
    fn the_merge_keeps_the_models_parameter_declarations() {
        let m = param_model(&ISLAND_NODES, &island_params());
        let model_inv = with_params(&m);
        let merged = EntityInventory::new("metadata").merged_per_kind_max(&model_inv);
        assert_eq!(
            merged
                .param_declarations()
                .sizing()
                .map(|z| z.max_parameters),
            Some(25)
        );
    }

    /// phase-446 F3 -- the parameter services' half of the declaration, one
    /// shape per node in node order. The island fixture is all scalars, so
    /// only the counts, the name bytes and `mrm_handler`'s one dotted prefix
    /// (`turning_hazard_on`) move; `use_sim_time` is counted once per node.
    #[test]
    fn each_node_carries_its_parameter_service_shape() {
        let m = param_model(&ISLAND_NODES, &island_params());
        let d = ParamDeclarations::from_model(&m);
        let shapes = d.service_shapes().expect("every node declares");
        // `/system/diag_aggregator`, `leader_election`, `mrm_handler`,
        // `stop_mode_operator`: 3 + 5 + 7 + 6 declared, each + use_sim_time.
        let token = "4:40:0:0:0:0:0:0:0,6:69:0:0:0:0:0:0:0,8:170:1:17:0:0:0:0:0,\
                     7:103:0:0:0:0:0:0:0";
        assert_eq!(ParamServiceShape::token(&shapes), token);
        let c = with_params(&m).to_cmake();
        assert!(
            c.contains(&format!("set(NROS_PARAM_SERVICE_SHAPE \"{token}\")\n")),
            "{c}"
        );
        assert!(with_params(&m).to_json().contains(token));
    }

    /// Every type lands in its own counter -- integer and double arrays
    /// share one, being the same 8-byte words on the wire -- and a declared
    /// `use_sim_time` is not counted twice.
    #[test]
    fn each_parameter_type_lands_in_its_service_shape_counter() {
        let a: &[(&str, &str)] = &[
            ("names", "string_array"),
            ("blob", "byte_array"),
            ("gains", "double_array"),
            ("ids", "integer_array"),
            ("flags", "bool_array"),
            ("label", "string"),
            ("ctl.kp", "double"),
            ("ctl.ki", "double"),
            ("use_sim_time", "bool"),
        ];
        let m = param_model(&["/a"], &[("/a", a)]);
        let shapes = ParamDeclarations::from_model(&m).service_shapes().unwrap();
        assert_eq!(
            shapes,
            vec![ParamServiceShape {
                params: 9,
                name_bytes: 5 + 4 + 5 + 3 + 5 + 5 + 6 + 6 + 12,
                prefixes: 1,
                prefix_bytes: 3,
                strings: 1,
                byte_arrays: 1,
                bool_arrays: 1,
                word_arrays: 2,
                string_arrays: 1,
            }]
        );
        assert_eq!(ParamServiceShape::token(&shapes), "9:51:1:3:1:1:1:2:1");
    }

    /// Absence is not a shape: no `params:` anywhere, or a node that states
    /// none, carries no service shape, so nros-node keeps its configured size.
    #[test]
    fn no_declaration_carries_no_service_shape() {
        let absent = param_model(&ISLAND_NODES, &[]);
        let refused = param_model(&ISLAND_NODES, &island_params()[..3]);
        for m in [absent, refused] {
            assert_eq!(ParamDeclarations::from_model(&m).service_shapes(), None);
            let c = with_params(&m).to_cmake();
            assert!(!c.contains("NROS_PARAM_SERVICE_SHAPE"), "{c}");
        }
    }

    #[test]
    fn topics_become_per_node_subscriptions_and_publishers() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /mrm_handler:
      { scope: s.launch.xml, pkg: autoware_mrm_handler, exec: mrm_handler,
        node_name: mrm_handler }
    /stop_mode_operator:
      { scope: s.launch.xml, pkg: autoware_stop_mode_operator,
        exec: stop_mode_operator, node_name: stop_mode_operator }
  topics:
    /system/mrm/emergency_stop/status:
      type: tier4_system_msgs/msg/MrmBehaviorStatus
      sub: [/mrm_handler/emergency_stop_status]
    /api/operation_mode/state:
      type: autoware_adapi_v1_msgs/msg/OperationModeState
      sub: [/mrm_handler/operation_mode_state]
    /system/stop_mode/control:
      type: autoware_control_msgs/msg/Control
      pub: [/stop_mode_operator/control]
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &crate::entity_inventory::bare_without_stock(m.clone()),
        )
        .expect("model describes wiring");
        let d = inv.derive();
        let k = d.knobs().expect("wiring yields knobs");
        assert_eq!(k.max_subscribers, 2, "two subscriptions across the image");
        assert_eq!(k.max_publishers, 1, "one publisher");
        // Issue 1572 -- no service server, and ONE queryable anyway: the
        // publisher states no durability, so its cache queryable is sized at
        // the worst case rather than at zero.
        assert_eq!(k.tl_slots, 1);
        assert_eq!(
            k.max_queryables - k.tl_slots,
            0,
            "no service server is declared, so the SERVER demand is zero"
        );
    }

    /// Issues 1015 + 1033 — the derivation publishes DEMAND, and the floor
    /// belongs to whichever consumer's storage cannot be empty.
    ///
    /// A publisher-only image demands zero subscribers and zero queryables.
    /// Flooring that here reaches BOTH consumers of the number: it stopped a
    /// zenoh board transmitting at 0 (1015) and it silently re-charged an XRCE
    /// image 33,296 bytes for a subscriber slot it does not have and 4,384 for
    /// a service-server slot (1033, measured from the listener's DWARF). One of
    /// those two is right at any given moment and the other is wrong, which is
    /// the argument for keeping this number honest and flooring at the pools.
    #[test]
    fn a_publisher_only_image_derives_a_demand_of_zero() {
        let mut inv = EntityInventory::new("test");
        inv.insert(ComponentEntities {
            pkg: "p".into(),
            component: "talker".into(),
            class: "Talker".into(),
            declaration: Declaration::Stated(vec![EntityDecl::bare(
                EntityKind::Publisher,
                Some("std_msgs/msg/String".into()),
                Some("/chatter".into()),
            )]),
        });
        let d = inv.derive();
        let k = d.knobs().expect("a stated declaration derives");
        assert_eq!(k.max_publishers, 1);
        assert_eq!(k.max_subscribers, 0, "declares none, so demands none");
        // Issue 1572 -- no server, but a publisher that states no durability
        // may be latched, so the worst case holds its cache queryable.
        assert_eq!(
            k.max_queryables, 1,
            "no server; one worst-case cache queryable"
        );
        // And the floor a C-array consumer applies to that demand.
        assert_eq!(c_array_pool_floor(k.max_subscribers), 1);
        assert_eq!(c_array_pool_floor(3), 3, "a real demand passes through");
    }

    /// phase-412 -- the merge takes the larger list of each kind, whichever
    /// source it came from.
    ///
    /// The fixture is the island's failure in miniature: a hand-written list
    /// saying one subscription where the contract says two. It also has the
    /// declaration carrying a timer the model row does not, which is what the
    /// per-kind rule protects -- NOT because a contract cannot state a timer
    /// (it can, as a `paths:` entry with a `timer` trigger, which is how
    /// ENTITIES was retired), but because either source may be the one that
    /// knows about a given kind and a whole-component max would let one hide
    /// the other.
    #[test]
    fn the_merge_takes_the_larger_of_each_kind() {
        let mut decl = EntityInventory::new("metadata");
        decl.insert(ComponentEntities {
            pkg: "autoware_mrm_handler".into(),
            component: "mrm_handler".into(),
            class: "MrmHandler".into(),
            declaration: Declaration::Stated(vec![
                EntityDecl::bare(
                    EntityKind::Subscription,
                    Some("a/msg/A".into()),
                    Some("/one".into()),
                ),
                EntityDecl::bare(EntityKind::Timer, None, None),
            ]),
        });

        let mut model = EntityInventory::new("model");
        model.insert(ComponentEntities {
            pkg: "/mrm_handler".into(),
            component: "mrm_handler".into(),
            class: String::new(),
            declaration: Declaration::Stated(vec![
                EntityDecl::bare(
                    EntityKind::Subscription,
                    Some("a/msg/A".into()),
                    Some("/one".into()),
                ),
                EntityDecl::bare(
                    EntityKind::Subscription,
                    Some("b/msg/B".into()),
                    Some("/two".into()),
                ),
            ]),
        });

        let merged = decl.merged_per_kind_max(&model);
        let d = merged.derive();
        let k = d.knobs().expect("merged yields knobs");
        assert_eq!(
            k.max_subscribers, 2,
            "the model's extra subscription survives"
        );
        assert_eq!(
            k.max_cbs, 3,
            "two subscriptions plus the timer only the declaration knows"
        );
    }

    /// Issue 2926 -- a C or C++ action reaches the probe as its parts and the
    /// contract as one action. The merge prices it once: the parts the probe
    /// saw are the action's, so the merged knobs equal the action alone, and an
    /// endpoint under the prefix that is not one of the role's parts is kept.
    #[test]
    fn a_declared_action_subsumes_the_parts_the_probe_saw() {
        let e = |k, ty: &str, n: &str| EntityDecl::bare(k, Some(ty.into()), Some(n.into()));
        let srv = "example_interfaces/srv/X";
        let msg = "example_interfaces/msg/X";
        let act = "example_interfaces/action/Fibonacci";
        let row = |c: &str, d: Vec<EntityDecl>| ComponentEntities {
            pkg: "p".into(),
            component: c.into(),
            class: String::new(),
            declaration: Declaration::Stated(d),
        };
        let mut probe = EntityInventory::new("metadata");
        probe.insert(row(
            "server",
            vec![
                e(
                    EntityKind::ServiceServer,
                    srv,
                    "/fibonacci/_action/send_goal",
                ),
                e(
                    EntityKind::ServiceServer,
                    srv,
                    "/fibonacci/_action/cancel_goal",
                ),
                e(
                    EntityKind::ServiceServer,
                    srv,
                    "/fibonacci/_action/get_result",
                ),
                e(EntityKind::Publisher, msg, "/fibonacci/_action/status"),
                e(EntityKind::Publisher, msg, "/fibonacci/_action/feedback"),
                // Not a server part: a subscription under the prefix stays.
                e(EntityKind::Subscription, msg, "/fibonacci/_action/feedback"),
            ],
        ));
        probe.insert(row(
            "client",
            vec![
                e(
                    EntityKind::ServiceClient,
                    srv,
                    "/fibonacci/_action/send_goal",
                ),
                e(
                    EntityKind::ServiceClient,
                    srv,
                    "/fibonacci/_action/cancel_goal",
                ),
                e(
                    EntityKind::ServiceClient,
                    srv,
                    "/fibonacci/_action/get_result",
                ),
                e(EntityKind::Subscription, msg, "/fibonacci/_action/feedback"),
            ],
        ));
        let mut model = EntityInventory::new("model");
        model.insert(row(
            "server",
            vec![e(EntityKind::ActionServer, act, "/fibonacci")],
        ));
        model.insert(row(
            "client",
            vec![e(EntityKind::ActionClient, act, "fibonacci")],
        ));

        let merged = probe.merged_per_kind_max(&model);
        let kinds = |c: &str| -> Vec<EntityKind> {
            let mut v: Vec<EntityKind> = merged
                .components
                .iter()
                .find(|r| r.component == c)
                .unwrap()
                .declaration
                .entities()
                .iter()
                .map(|e| e.kind)
                .collect();
            v.sort_by_key(|k| k.tag());
            v
        };
        assert_eq!(
            kinds("server"),
            vec![EntityKind::ActionServer, EntityKind::Subscription],
            "the server's five parts fold into its action; the odd subscription stays"
        );
        assert_eq!(
            kinds("client"),
            vec![EntityKind::ActionClient],
            "the client's four parts fold into its action, a relative name included"
        );

        // Without a declared action nothing is folded: the probe's view stands.
        let alone = probe.merged_per_kind_max(&EntityInventory::new("model"));
        assert_eq!(
            alone
                .components
                .iter()
                .map(|r| r.declaration.entities().len())
                .sum::<usize>(),
            10
        );
    }

    /// phase-412 -- services and actions become server/client entities.
    ///
    /// Both live in `structure` under one `ServiceWiring` shape, and the only
    /// thing that tells a service from an action is which map it came from --
    /// so a fixture with one of each is the smallest thing that can catch the
    /// two maps being read into the same kind.
    #[test]
    fn services_and_actions_become_server_and_client_entities() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /add_server:
      { scope: s.launch.xml, pkg: service_server_pkg, exec: add_server,
        node_name: add_server }
    /fib_client:
      { scope: s.launch.xml, pkg: action_client_pkg, exec: fib_client,
        node_name: fib_client }
  services:
    /add_two_ints:
      type: example_interfaces/srv/AddTwoInts
      server: [/add_server/add_two_ints]
  actions:
    /fibonacci:
      type: example_interfaces/action/Fibonacci
      client: [/fib_client/fibonacci]
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let d = inv.derive();
        let k = d.knobs().expect("wiring yields knobs");
        let n = |tag: &str| k.per_kind.get(tag).copied().unwrap_or(0);
        assert_eq!(
            n(EntityKind::ServiceServer.tag()),
            1,
            "the service's server side"
        );
        assert_eq!(
            n(EntityKind::ActionClient.tag()),
            1,
            "the action's client side"
        );
        assert_eq!(
            n(EntityKind::ServiceClient.tag()),
            0,
            "nothing invented on the side the model left empty"
        );
        assert_eq!(
            n(EntityKind::ActionServer.tag()),
            0,
            "same, the other way round"
        );
    }

    /// phase-412 -- a node path with NO INPUT is the periodic callback.
    ///
    /// This is what retired `ENTITIES`: the claim that the model has no timer
    /// entity was wrong. `PathContract::input` is documented as "empty =
    /// periodic (timer-driven)", and a contract's
    /// `trigger: { timer: { rate: NHz } }` resolves to exactly that. A path
    /// WITH inputs is a take-and-publish path, already counted through its
    /// subscriptions, and must not add a slot.
    #[test]
    fn a_node_path_with_no_input_is_a_timer_and_one_with_inputs_is_not() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
contracts:
  node_paths:
    /talker/on_timer:
      output: [/talker/chatter]
    /talker/on_message:
      input: [/talker/inbox]
      output: [/talker/chatter]
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let d = inv.derive();
        let k = d.knobs().expect("wiring yields knobs");
        assert_eq!(
            k.per_kind
                .get(EntityKind::Timer.tag())
                .copied()
                .unwrap_or(0),
            1,
            "only the input-less path is a timer"
        );
    }

    /// phase-412 -- an image whose ONLY wiring is a timer still describes
    /// wiring.
    ///
    /// Before `node_paths` joined the emptiness test, such a model returned
    /// `None` -- "nobody authored a contract" -- and the image silently fell
    /// back to its configured pool sizes. That is the same absent-is-not-zero
    /// collapse this module exists to prevent, one layer up.
    #[test]
    fn a_model_with_only_timers_is_not_mistaken_for_an_unauthored_one() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /ticker:
      { scope: s.launch.xml, pkg: ticker_pkg, exec: ticker, node_name: ticker }
contracts:
  node_paths:
    /ticker/on_timer:
      output: []
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("a timer-only contract still describes wiring");
        let d = inv.derive();
        let k = d.knobs().expect("wiring yields knobs");
        assert_eq!(
            k.per_kind
                .get(EntityKind::Timer.tag())
                .copied()
                .unwrap_or(0),
            1
        );
    }

    /// phase-412 -- a declared history depth rides the model to the inventory,
    /// and an endpoint that declares none yields `None` rather than `0`.
    ///
    /// A depth of zero is a QoS no subscriber can have, so it must never be
    /// how "not declared" is spelled -- a consumer that read it as a number
    /// would size a queue to nothing.
    #[test]
    fn a_declared_depth_reaches_the_inventory_and_an_undeclared_one_stays_absent() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /deep:
      type: std_msgs/msg/Int32
      sub: [/listener/deep]
    /plain:
      type: std_msgs/msg/Int32
      sub: [/listener/plain]
contracts:
  sub_endpoints:
    /listener/deep:
      qos: { depth: 20 }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let row = inv
            .components()
            .into_iter()
            .find(|c| c.component == "listener")
            .expect("the listener row");
        let mut by_name: Vec<(Option<String>, Option<u32>)> = row
            .declaration
            .entities()
            .iter()
            .filter(|e| e.kind == EntityKind::Subscription)
            .map(|e| (e.name.clone(), e.depth))
            .collect();
        by_name.sort();
        // The row is keyed by the TOPIC, not the endpoint ref that carried the
        // depth (issue 1084). `/listener/deep` is how the contract ADDRESSES
        // the endpoint; `/deep` is what the subscribing call site writes, and a
        // table keyed on the former matches nothing a compiler ever sees.
        assert_eq!(
            by_name,
            vec![
                (Some("/deep".to_string()), Some(20)),
                (Some("/plain".to_string()), None),
            ]
        );
    }

    /// GitHub #7603 follow-up -- a model with three publishers: `/latched`
    /// (transient-local), `/state` (volatile) and `/plain` (volatile), the
    /// first two optionally carried as E2E companion frames.
    fn model_with_companion_publishers(companion: bool) -> ros_launch_manifest_model::SystemModel {
        let e2e = if companion {
            r#"
  topics:
    /latched:
      e2e: { data_id: 513, carrier: companion }
    /state:
      e2e: { data_id: 514, carrier: companion }"#
        } else {
            ""
        };
        model_from_yaml(&format!(
            r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /talker:
      {{ scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }}
  topics:
    /latched:
      type: std_msgs/msg/Int32
      pub: [/talker/latched]
    /state:
      type: std_msgs/msg/Int32
      pub: [/talker/state]
    /plain:
      type: std_msgs/msg/Int32
      pub: [/talker/plain]
contracts:{e2e}
  pub_endpoints:
    /talker/latched:
      qos: {{ depth: 1, reliability: reliable, durability: transient_local, history: keep_last }}
    /talker/state:
      qos: {{ depth: 1, reliability: reliable, durability: volatile, history: keep_last }}
    /talker/plain:
      qos: {{ depth: 1, reliability: reliable, durability: volatile, history: keep_last }}
"#
        ))
    }

    /// GitHub #7603 follow-up -- a publisher carried as E2E companion frames
    /// is counted as what the zenoh backend opens for it: its own publisher
    /// AND the companion topic's (`attach_companion`, the same QoS). So each
    /// one adds a publisher slot and a liveliness token, and a transient-local
    /// one adds a cache queryable and a retention slot. Measured on an image
    /// with three companion publishers: it derived 5 publisher slots and
    /// needed 6.
    #[test]
    fn a_companion_publisher_is_counted_as_the_two_publishers_it_opens() {
        let knobs = |companion| {
            EntityInventory::from_model(
                "test",
                &nros_orchestration_ir::overlay::LoadedModel::bare(
                    model_with_companion_publishers(companion),
                ),
            )
            .expect("model describes wiring")
            .derive()
            .knobs()
            .expect("derives")
            .clone()
        };
        let (plain, carried) = (knobs(false), knobs(true));
        assert_eq!(
            carried.max_publishers,
            plain.max_publishers + 2,
            "one more publisher slot per companion publisher"
        );
        assert_eq!(
            carried.max_liveliness,
            plain.max_liveliness + 2,
            "one more liveliness token per companion publisher"
        );
        assert_eq!(
            carried.entity_liveliness_tokens,
            plain.entity_liveliness_tokens + 2
        );
        assert_eq!(
            (carried.tl_slots, carried.max_queryables),
            (plain.tl_slots + 1, plain.max_queryables + 1),
            "the transient-local one opens a second cache; the volatile one none"
        );
        assert_eq!(
            carried.max_subscribers, plain.max_subscribers,
            "a publisher opens no subscriber"
        );
    }

    /// A model whose one topic has a declaring publisher, a declaring
    /// subscriber and a silent one of each -- the shape every depth test below
    /// needs.
    fn model_with_publisher_depths() -> ros_launch_manifest_model::SystemModel {
        model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
    /quiet:
      type: std_msgs/msg/Int32
      pub: [/talker/quiet]
      sub: [/listener/quiet]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos: { depth: 8 }
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 3 }
"#,
        )
    }

    /// phase-454 W2 -- a PUBLISHER's declared depth reaches the inventory.
    ///
    /// `from_model` hardcoded `depth: None` on every publisher row, so a
    /// contract stating `pub: { /chatter: { qos: { depth: 8 } } }` parsed into
    /// `PubContract::qos.depth`, was never read, and the build saw an image
    /// whose publishers had declared nothing. The grammar had admitted the
    /// field since phase-403 step 2 -- `carries_qos_depth` returns true for a
    /// publisher -- so this was a declaration that was legal to write and
    /// silently dropped.
    #[test]
    fn a_publishers_declared_depth_reaches_the_inventory() {
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_publisher_depths()).clone(),
            ),
        )
        .expect("model describes wiring");
        let mut rows: Vec<(&str, Option<String>, Option<u32>)> = inv
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities())
            .filter(|e| e.kind == EntityKind::Publisher)
            .map(|e| (e.kind.tag(), e.name.clone(), e.depth))
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                ("publisher", Some("/chatter".to_string()), Some(8)),
                // Still `None` and never `0`: the publisher that stated nothing
                // has not opted in, which is a different claim from depth 0.
                ("publisher", Some("/quiet".to_string()), None),
            ]
        );
    }

    /// phase-454 W2 -- and it reaches the DECLARED-DEPTH table, tagged.
    ///
    /// The row carries its kind, so the two consumers that price one kind can
    /// narrow. A publisher and a subscription on ONE topic are two rows that
    /// agree on `(type, topic)`, which is why the sort key gained the kind.
    #[test]
    fn the_depth_table_carries_a_publisher_row_beside_the_subscription_row() {
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_publisher_depths()).clone(),
            ),
        )
        .expect("model describes wiring");
        let DeclaredDepths::Resolved {
            rows,
            undeclared,
            undeclared_subscriptions,
            undeclared_publishers,
        } = inv.declared_depths()
        else {
            panic!("a composed inventory resolves its depths");
        };
        assert_eq!(
            rows.iter()
                .map(|r| (r.kind.tag(), r.topic.as_str(), r.depth))
                .collect::<Vec<_>>(),
            vec![
                ("publisher", "/chatter", 8),
                ("subscription", "/chatter", 3),
            ]
        );
        // One silent publisher and one silent subscriber. The broad count is
        // their sum and answers NEITHER term -- each prices one kind.
        assert_eq!(undeclared, 2);
        assert_eq!(undeclared_subscriptions, 1);
        assert_eq!(undeclared_publishers, 1);
    }

    /// phase-454 W2 -- and it does NOT reach `NROS_ENTITY_DECLARED_DEPTHS`.
    ///
    /// THE regression test for this wave. `nros-node/build.rs::subs_arena`
    /// refuses to size unless `declared.len()` equals the SUBSCRIPTION count,
    /// so a publisher triple appended to that list breaks the equality for
    /// every image that declares both kinds -- and the failure is not an error
    /// but a silent fall back to `subs * pubsub_entry_at_default`, measured at
    /// 207,096 bytes of arena against 71,664 on the reference island. The
    /// publisher depth therefore rides its own variable, which nothing that
    /// sizes a subscription reads.
    #[test]
    fn a_publisher_depth_stays_out_of_the_subscription_sizing_list() {
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_publisher_depths()).clone(),
            ),
        )
        .expect("model describes wiring");
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_DEPTHS \"std_msgs/msg/Int32|/chatter=3\")\n"),
            "the legacy list is the SUBSCRIPTION depths and nothing else: {cmake}"
        );
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_DEPTH_COUNT 1)\n"),
            "its count must match its own list, not the whole table: {cmake}"
        );
        assert!(
            cmake.contains(
                "set(NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER \"std_msgs/msg/Int32|/chatter=8\")\n"
            ),
            "the publisher depth travels, in its own name: {cmake}"
        );
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_DEPTH_COUNT_PUBLISHER 1)\n"),
            "{cmake}"
        );
        assert!(
            cmake.contains("set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_PUBLISHER 1)\n"),
            "a publisher-side consumer refuses on its OWN kind's silence: {cmake}"
        );
    }

    /// phase-454 W2 -- the ARENA does not move when a publisher declares.
    ///
    /// The acceptance, measured rather than asserted by construction: take one
    /// image, read every input `nros-node/build.rs::subs_arena` and
    /// ~~`_nros_qos_depth_env`~~ (since retired) used to size the subscription arena, then add a
    /// publisher depth to the SAME image and read them again. Every one of
    /// them must be byte-identical -- the publisher's declaration is invisible
    /// to the subscription terms, which is the whole point of the split.
    ///
    /// The set below is the FULL read set of those two consumers, which is why
    /// the broad `NROS_ENTITY_UNDECLARED_DEPTH_COUNT` is NOT in it: this test
    /// first failed on exactly that line (1 -> 0, because the publisher that
    /// declared stopped being silent), which is a true statement about the
    /// image and would have been a false input to a subscription price.
    /// ~~`_nros_qos_depth_env`~~ was the one consumer still guarding on it and
    /// read `..._SUBSCRIPTION` (until issue 1655 retired it), so no publisher fact
    /// reaches a subscription
    /// number. Adding the broad count back here would re-assert the coupling
    /// this wave removed.
    ///
    /// The reader below is `subs_arena`'s own parse, transcribed: split the
    /// list on `;`/`,`, take the depth after the LAST `=`, and the guard
    /// `declared.len() == subs`. A test that only compared strings would pass
    /// on a list that still parses into the wrong number of entries.
    #[test]
    fn a_publisher_declaration_moves_no_input_the_subscription_arena_reads() {
        /// Every line of the fragment a subscription-sizing consumer reads.
        fn arena_inputs(model: &ros_launch_manifest_model::SystemModel) -> Vec<String> {
            let cmake = EntityInventory::from_model(
                "test",
                &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
            )
            .expect("model describes wiring")
            .to_cmake();
            cmake
                .lines()
                .filter(|l| {
                    l.starts_with("set(NROS_ENTITY_DECLARED_DEPTHS ")
                        || l.starts_with("set(NROS_ENTITY_DECLARED_DEPTH_COUNT ")
                        || l.starts_with("set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION ")
                        || l.starts_with("set(NROS_ENTITY_DECLARED_DEPTH_STATUS ")
                })
                .map(str::to_string)
                .collect()
        }

        let silent_publishers = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 3 }
"#,
        );
        let declaring_publishers = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos: { depth: 8 }
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 3 }
"#,
        );
        let before = arena_inputs(&silent_publishers);
        let after = arena_inputs(&declaring_publishers);
        assert_eq!(
            before, after,
            "a publisher's depth must not move any value a subscription term reads"
        );

        // ...and the guard those inputs feed still holds. One subscription,
        // one parsed triple -- so `subs_arena` sizes from the declaration
        // rather than falling back to the worst case.
        let depths = after
            .iter()
            .find_map(|l| l.strip_prefix("set(NROS_ENTITY_DECLARED_DEPTHS \""))
            .and_then(|l| l.strip_suffix("\")"))
            .expect("the subscription list is published");
        let declared: Vec<(&str, usize)> = depths
            .split([';', ','])
            .filter_map(|t| t.rsplit_once('='))
            .filter_map(|(head, d)| {
                let ty = head.split_once('|').map_or(head, |(ty, _topic)| ty).trim();
                d.trim().parse::<usize>().ok().map(|d| (ty, d))
            })
            .collect();
        assert_eq!(
            declared,
            vec![("std_msgs/msg/Int32", 3)],
            "`declared.len() == subs` is subs_arena's whole guard"
        );
    }

    // -----------------------------------------------------------------
    // phase-454 W3 (issue 1256) -- the other three QoS policies.
    // -----------------------------------------------------------------

    /// One topic, both sides stating all four policies, and a silent pair
    /// beside it.
    fn model_with_four_policies() -> ros_launch_manifest_model::SystemModel {
        model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
    /quiet:
      type: std_msgs/msg/Int32
      pub: [/talker/quiet]
      sub: [/listener/quiet]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos:
        depth: 8
        reliability: reliable
        durability: transient_local
        history: keep_last
  sub_endpoints:
    /listener/chatter:
      qos:
        depth: 3
        reliability: best_effort
        durability: volatile
        history: keep_last
"#,
        )
    }

    /// `/talker/quiet` states no durability, so no transient-local count is
    /// exact. Issue 1572: the pools are then sized for the WORST CASE -- the
    /// silent publisher counted as transient-local -- with the refusal naming
    /// the row beside the number. Before, the table counted ZERO cache
    /// queryables for it and the fragment published no pool size at all, so
    /// a latched `/quiet` failed `create_publisher` at boot.
    #[test]
    fn a_silent_publisher_sizes_the_transient_local_pools_for_the_worst_case() {
        let inv = EntityInventory::from_model(
            "model",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_four_policies()).clone(),
            ),
        )
        .expect("model describes wiring");
        let k = inv.derive().knobs().expect("derived").clone();
        assert!(
            matches!(k.tl_publishers, nros_sizing_descriptor::Fact::Refused(_)),
            "{:?}",
            k.tl_publishers
        );
        // `/talker/chatter` is stated transient-local and `/talker/quiet` is
        // silent: two, never one and never zero.
        assert_eq!(k.tl_slots, 2, "the worst case counts the silent row");
        assert!(
            k.max_queryables >= k.infra_queryables + k.tl_slots,
            "the table holds a cache queryable for every publisher that might \
             be latched: {} < {} + {}",
            k.max_queryables,
            k.infra_queryables,
            k.tl_slots
        );
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_DERIVED_TL_PUBLISHERS 2)\n"),
            "the retention pool gets the worst case too: {cmake}"
        );
        assert!(
            cmake.contains(
                "# NROS_DERIVED_TL_PUBLISHERS is the WORST CASE, not a count: publisher /quiet"
            ),
            "the refusal still names the silent row: {cmake}"
        );
    }

    /// Issue 1567 -- the Autoware Safety Island's shape, reduced: a service
    /// server, a latched publisher, and an EXTERNAL topic whose contract
    /// names the publisher outside the image (`/gate/availability`) so a
    /// hazard's detection can be priced. That named node is not a component,
    /// so it neither adds a row nor refuses the transient-local count, and the
    /// queryable table holds the server PLUS the latched publisher's cache
    /// queryable. Before the fix: 3 components, the count refused naming
    /// `/availability`, and `max_queryables == 1` -- the image's first latched
    /// publisher then failed at boot with the pool `Full`.
    #[test]
    fn a_named_external_publisher_is_not_a_component_of_the_image() {
        let model = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /operator:
      { scope: s.launch.xml, pkg: operator_pkg, exec: operator, node_name: operator }
    /handler:
      { scope: s.launch.xml, pkg: handler_pkg, exec: handler, node_name: handler }
  topics:
    /limit:
      type: std_msgs/msg/Int32
      pub: [/operator/limit]
    /availability:
      type: std_msgs/msg/Int32
      pub: [/gate/availability]
      sub: [/handler/availability]
  services:
    /operate:
      type: std_srvs/srv/Trigger
      server: [/operator/operate]
contracts:
  pub_endpoints:
    /operator/limit:
      qos:
        durability: transient_local
        depth: 1
  externals:
    /availability: pub
    /limit: sub
"#,
        );
        let inv = EntityInventory::from_model(
            "model",
            &crate::entity_inventory::bare_without_stock(model.clone()),
        )
        .expect("model describes wiring");
        let mut pkgs: Vec<&str> = inv.components().iter().map(|c| c.pkg.as_str()).collect();
        pkgs.sort_unstable();
        assert_eq!(
            pkgs,
            ["/handler", "/operator"],
            "the named external node is not a component"
        );
        let components = inv.components();
        let handler = components
            .iter()
            .find(|c| c.pkg == "/handler")
            .expect("handler");
        assert!(
            handler
                .declaration
                .entities()
                .iter()
                .any(|e| e.kind == EntityKind::Subscription
                    && e.name.as_deref() == Some("/availability")),
            "the image's own side of an external topic stays"
        );
        let k = inv.derive().knobs().expect("derived").clone();
        assert_eq!(k.tl_publishers, nros_sizing_descriptor::Fact::Stated(1));
        assert_eq!(k.max_publishers, 1);
        assert_eq!(
            k.max_queryables, 2,
            "one service server + one cache queryable"
        );
    }

    /// Issue 1567 -- the other half of the rule: an external mark does NOT
    /// drop an endpoint whose node this image runs. Keyed on the node map, so
    /// a topic marked `externals: pub` that an in-image node also publishes
    /// still counts that publisher.
    #[test]
    fn an_external_mark_keeps_an_in_image_endpoint() {
        let model = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter, /remote/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos:
        durability: volatile
  externals:
    /chatter: pub
"#,
        );
        let inv = EntityInventory::from_model(
            "model",
            &crate::entity_inventory::bare_without_stock(model.clone()),
        )
        .expect("model describes wiring");
        let pkgs: Vec<&str> = inv.components().iter().map(|c| c.pkg.as_str()).collect();
        assert_eq!(pkgs, ["/talker"]);
        let k = inv.derive().knobs().expect("derived").clone();
        assert_eq!(k.max_publishers, 1);
        assert_eq!(k.tl_publishers, nros_sizing_descriptor::Fact::Stated(0));
    }

    /// One entity row as the acceptance below reads it: `(kind, topic, depth,
    /// reliability, durability, history)` -- the FOUR policies plus what
    /// identifies the endpoint. Every field is `Option` because "nobody said"
    /// is the claim this whole module exists to keep distinguishable from a
    /// value.
    type DeclaredRow = (
        &'static str,
        Option<String>,
        Option<u32>,
        Option<QoSReliabilityPolicy>,
        Option<QoSDurabilityPolicy>,
        Option<QoSHistoryPolicy>,
    );

    /// phase-454 W3 -- all four policies reach the entity rows, and the two
    /// sides keep their OWN profiles.
    ///
    /// `from_model` read `qos.depth` and dropped the other three, so a contract
    /// saying `reliability: best_effort` parsed, resolved, and was read by
    /// nobody -- issue 1256. The two endpoints state different profiles on
    /// purpose: a reader that looked in the wrong endpoint map would pass a
    /// fixture where both sides agree.
    #[test]
    fn all_four_declared_policies_reach_the_inventory() {
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_four_policies()).clone(),
            ),
        )
        .expect("model describes wiring");
        let mut rows: Vec<DeclaredRow> = inv
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities())
            .filter(|e| e.kind == EntityKind::Publisher || e.kind == EntityKind::Subscription)
            .map(|e| {
                (
                    e.kind.tag(),
                    e.name.clone(),
                    e.depth,
                    e.reliability,
                    e.durability,
                    e.history,
                )
            })
            .collect();
        rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        assert_eq!(
            rows,
            vec![
                (
                    "publisher",
                    Some("/chatter".to_string()),
                    Some(8),
                    Some(QoSReliabilityPolicy::Reliable),
                    Some(QoSDurabilityPolicy::TransientLocal),
                    Some(QoSHistoryPolicy::KeepLast),
                ),
                // ABSENCE IS NOT A VALUE. The silent publisher is `None` on
                // every policy, never `Volatile` and never `Reliable`: those
                // are ROS's defaults for an endpoint that did not choose, and
                // recording one here would make "took the default" and "asked
                // for it" the same row.
                (
                    "publisher",
                    Some("/quiet".to_string()),
                    None,
                    None,
                    None,
                    None
                ),
                (
                    "subscription",
                    Some("/chatter".to_string()),
                    Some(3),
                    Some(QoSReliabilityPolicy::BestEffort),
                    Some(QoSDurabilityPolicy::Volatile),
                    Some(QoSHistoryPolicy::KeepLast),
                ),
                (
                    "subscription",
                    Some("/quiet".to_string()),
                    None,
                    None,
                    None,
                    None,
                ),
            ]
        );
    }

    /// phase-454 W3 -- and into the policy VIEW, with a per-policy, per-kind
    /// count of what stayed silent.
    ///
    /// Three counts and not one, for the reason issue 1227 gave the depth
    /// counts one per kind: an image can state `reliability` on every
    /// subscription and `durability` on none, and a single "some policy is
    /// missing" number would pin the reliability consumer on its worst case for
    /// a gap that is not its own.
    #[test]
    fn the_policy_view_counts_what_stayed_silent_per_policy_and_per_kind() {
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (model_with_four_policies()).clone(),
            ),
        )
        .expect("model describes wiring");
        let qos = inv.declared_qos();
        let rows = qos.rows().expect("a composed inventory resolves");
        assert_eq!(
            rows.iter()
                .map(|r| (
                    r.kind.tag(),
                    r.topic.as_str(),
                    r.spelling(QosPolicyKind::Reliability)
                ))
                .collect::<Vec<_>>(),
            vec![
                ("publisher", "/chatter", Some("reliable")),
                ("subscription", "/chatter", Some("best_effort")),
            ],
            "only the endpoints that stated SOMETHING get a row"
        );
        for policy in ALL_QOS_POLICY_KINDS {
            assert_eq!(
                qos.undeclared(*policy, EntityKind::Subscription),
                Some(1),
                "{}",
                policy.tag()
            );
            assert_eq!(
                qos.undeclared(*policy, EntityKind::Publisher),
                Some(1),
                "{}",
                policy.tag()
            );
        }
    }

    /// phase-454 W3 -- a policy declared on only ONE of the three axes leaves
    /// the other two counted as silent.
    ///
    /// The case the three-counts-in-one shape would get wrong, isolated: an
    /// image that states `reliability` everywhere and nothing else can size
    /// XRCE's reliable buffers and must still refuse a transient-local
    /// retention budget.
    #[test]
    fn one_stated_policy_does_not_answer_for_the_other_two() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      sub: [/listener/chatter]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: { reliability: best_effort }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let qos = inv.declared_qos();
        assert_eq!(
            qos.undeclared(QosPolicyKind::Reliability, EntityKind::Subscription),
            Some(0),
            "every subscription stated one, so a reliability consumer may size"
        );
        assert_eq!(
            qos.undeclared(QosPolicyKind::Durability, EntityKind::Subscription),
            Some(1)
        );
        assert_eq!(
            qos.undeclared(QosPolicyKind::History, EntityKind::Subscription),
            Some(1)
        );
        // The row exists because SOMETHING was stated, and it carries only what
        // was: the two absent policies are absent from it, never defaulted.
        let row = &qos.rows().expect("resolved")[0];
        assert_eq!(
            row.spelling(QosPolicyKind::Reliability),
            Some("best_effort")
        );
        assert_eq!(row.spelling(QosPolicyKind::Durability), None);
        assert_eq!(row.spelling(QosPolicyKind::History), None);
        // ...and no depth was stated either, so the depth table still refuses
        // through its own count. Two views, two independent answers.
        let DeclaredDepths::Resolved {
            undeclared_subscriptions,
            ..
        } = inv.declared_depths()
        else {
            panic!("no keep_all here");
        };
        assert_eq!(undeclared_subscriptions, 1);
    }

    /// phase-454 W3 -- `history: keep_all` REFUSES the depth-derived facts, and
    /// the refusal names the endpoint.
    ///
    /// THE defect of this wave. A KEEP_ALL queue has no static bound; the depth
    /// stated beside it was read and the history was not, so the arena budgeted
    /// one sample for a queue DDS will let grow to the resource limits. That is
    /// an UNDER-size, the direction that ships `NodeError::BufferTooSmall` at a
    /// registration the sizing model had passed -- and RFC-0100 D6's only
    /// trigger that can.
    #[test]
    fn a_keep_all_endpoint_refuses_the_depth_table_by_name() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      sub: [/listener/chatter]
    /quiet:
      type: std_msgs/msg/Int32
      sub: [/listener/quiet]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 1, history: keep_all }
    /listener/quiet:
      qos: { depth: 5, history: keep_last }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let DeclaredDepths::Refused { reason } = inv.declared_depths() else {
            panic!("keep_all has no static bound, so the depth table must refuse");
        };
        assert!(reason.contains("/chatter"), "names the endpoint: {reason}");
        assert!(reason.contains("keep_all"), "{reason}");
        assert!(
            reason.contains("depth: 1"),
            "and quotes the number that would have been believed: {reason}"
        );
        assert!(
            reason.contains("keep_last"),
            "and names the remedy (RFC-0065 D2): {reason}"
        );

        // No fallback and no partial table. The OTHER subscription's `depth: 5`
        // is a real declaration and it must not survive alone: a table over the
        // endpoints that happen to be priceable sizes an image from a subset of
        // itself, which is the under-report this module exists to prevent.
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_DEPTH_STATUS \"refused\")\n"),
            "{cmake}"
        );
        assert!(
            !cmake.contains("set(NROS_ENTITY_DECLARED_DEPTHS "),
            "not even an empty list, which reads as \"nobody declared\": {cmake}"
        );
    }

    /// phase-454 W3 -- a `keep_all` with NO depth beside it refuses just the
    /// same.
    ///
    /// The refusal is a property of KEEP_ALL, not of the pair. Without this the
    /// obvious implementation -- "refuse when a depth is stated beside a
    /// keep_all" -- would pass every other test here while leaving the arena to
    /// fall back to the ROS default 10 for an unbounded queue, which is the
    /// same under-size one rung quieter.
    #[test]
    fn a_keep_all_with_no_depth_beside_it_refuses_too() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      sub: [/listener/chatter]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: { history: keep_all }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        assert!(
            matches!(inv.declared_depths(), DeclaredDepths::Refused { .. }),
            "KEEP_ALL has no bound whether or not a depth was written beside it"
        );
    }

    /// phase-454 W3 -- and a PUBLISHER's `keep_all` refuses too.
    ///
    /// Publisher-side history is a real queue with a real cost (it is what
    /// `transient_local` retention is sized from), and W2 made a publisher's
    /// depth travel. A refusal that read only `sub_endpoints` would be issue
    /// 1084's defect one map over, for the third time.
    #[test]
    fn a_publisher_keep_all_refuses_the_depth_table_too() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos: { depth: 4, history: keep_all }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let DeclaredDepths::Refused { reason } = inv.declared_depths() else {
            panic!("a publisher's keep_all queue has no bound either");
        };
        assert!(reason.contains("publisher"), "{reason}");
        assert!(reason.contains("/chatter"), "{reason}");
    }

    /// phase-454 W3 -- the refusal is PER FACT (RFC-0100 D6) and reaches
    /// nothing else.
    ///
    /// D6's own words: *"a `keep_all` subscription says nothing about Cyclone's
    /// type table, and a global refusal would degrade it anyway."* The entity
    /// counts, the subscribed-type set and the POLICY table all keep resolving
    /// -- including the `keep_all` row itself, because the statement is well
    /// declared and a consumer that reads history (an XRCE `STREAM_HISTORY`, a
    /// Cyclone resource limit) must be able to see it. Only the DEPTH
    /// arithmetic has no answer.
    #[test]
    fn the_keep_all_refusal_is_per_fact_and_degrades_nothing_else() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      sub: [/listener/chatter]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 1, history: keep_all, reliability: best_effort }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        assert!(
            matches!(inv.declared_depths(), DeclaredDepths::Refused { .. }),
            "the depth-derived fact refuses"
        );
        assert!(
            inv.derive().knobs().is_some(),
            "an entity COUNT does not depend on a queue depth"
        );
        assert!(
            inv.subscribed_types().types().is_some(),
            "a payload class is a property of the TYPE"
        );
        let qos = inv.declared_qos();
        let row = &qos.rows().expect("the policy table resolves")[0];
        assert_eq!(row.spelling(QosPolicyKind::History), Some("keep_all"));
        assert_eq!(
            row.spelling(QosPolicyKind::Reliability),
            Some("best_effort")
        );
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_QOS_STATUS \"resolved\")\n"),
            "{cmake}"
        );
        assert!(
            cmake.contains(
                "set(NROS_ENTITY_DECLARED_HISTORY \
                            \"std_msgs/msg/Int32|/chatter=keep_all\")\n"
            ),
            "{cmake}"
        );
    }

    /// phase-454 W3 -- THE ARENA IS UNCHANGED for an image that declares only
    /// depths.
    ///
    /// The same acceptance W2 measured, against this wave's addition: take one
    /// image, read every input `nros-node/build.rs::subs_arena` and
    /// ~~`_nros_qos_depth_env`~~ (since retired) used to size the subscription arena, then add the
    /// three policies to the SAME image and read them again. Every line must be
    /// byte-identical.
    ///
    /// Byte-identical is the right bar rather than "the number is the same",
    /// because the two consumers PARSE those lines: `subs_arena` splits the
    /// list on `;`/`,` and takes the depth after the last `=`, and its whole
    /// guard is `declared.len() == subs`. A policy value that leaked into that
    /// list would not change any number here and would silently break the
    /// equality, dropping every declaring image back to
    /// `subs * pubsub_entry_at_default` -- 207,096 bytes of arena against
    /// 71,664 on the reference island.
    ///
    /// The read set below is W2's, unchanged, and deliberately does NOT include
    /// the broad `NROS_ENTITY_UNDECLARED_DEPTH_COUNT`: that is the coupling W2
    /// removed, and re-asserting it here would re-create it.
    #[test]
    fn a_policy_declaration_moves_no_input_the_subscription_arena_reads() {
        fn arena_inputs(model: &ros_launch_manifest_model::SystemModel) -> Vec<String> {
            let cmake = EntityInventory::from_model(
                "test",
                &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
            )
            .expect("model describes wiring")
            .to_cmake();
            cmake
                .lines()
                .filter(|l| {
                    l.starts_with("set(NROS_ENTITY_DECLARED_DEPTHS ")
                        || l.starts_with("set(NROS_ENTITY_DECLARED_DEPTH_COUNT ")
                        || l.starts_with("set(NROS_ENTITY_UNDECLARED_DEPTH_COUNT_SUBSCRIPTION ")
                        || l.starts_with("set(NROS_ENTITY_DECLARED_DEPTH_STATUS ")
                })
                .map(str::to_string)
                .collect()
        }

        let depths_only = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos: { depth: 8 }
  sub_endpoints:
    /listener/chatter:
      qos: { depth: 3 }
"#,
        );
        let with_policies = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos:
        depth: 8
        reliability: reliable
        durability: transient_local
        history: keep_last
  sub_endpoints:
    /listener/chatter:
      qos:
        depth: 3
        reliability: best_effort
        durability: volatile
        history: keep_last
"#,
        );
        let before = arena_inputs(&depths_only);
        let after = arena_inputs(&with_policies);
        assert_eq!(
            before, after,
            "stating reliability/durability/history must not move any value a \
             subscription depth term reads"
        );

        // ...and `subs_arena`'s own parse still finds exactly one triple for
        // the one subscription, which is the guard those inputs feed. Its
        // reader, transcribed: split on `;`/`,`, depth after the LAST `=`.
        let depths = after
            .iter()
            .find_map(|l| l.strip_prefix("set(NROS_ENTITY_DECLARED_DEPTHS \""))
            .and_then(|l| l.strip_suffix("\")"))
            .expect("the subscription list is published");
        let declared: Vec<(&str, usize)> = depths
            .split([';', ','])
            .filter_map(|t| t.rsplit_once('='))
            .filter_map(|(head, d)| {
                let ty = head.split_once('|').map_or(head, |(ty, _topic)| ty).trim();
                d.trim().parse::<usize>().ok().map(|d| (ty, d))
            })
            .collect();
        assert_eq!(
            declared,
            vec![("std_msgs/msg/Int32", 3)],
            "`declared.len() == subs` is subs_arena's whole guard, and a policy \
             value in this list would break it without moving a number"
        );
    }

    /// phase-454 W3 -- and the image that declares NOTHING new is byte-identical
    /// in the WHOLE fragment except for what W3 added.
    ///
    /// The stronger half of the arena acceptance: not "the depth lines agree"
    /// but "nothing else moved either". Every line an existing image's fragment
    /// carried before this wave must still be there, verbatim -- so a build that
    /// reads any of them reads the same bytes, and the only difference is the
    /// new block.
    #[test]
    fn an_image_that_declares_no_policy_gains_only_the_new_block() {
        let m = model_with_publisher_depths();
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let cmake = inv.to_cmake();
        let new_block: Vec<&str> = cmake
            .lines()
            .filter(|l| {
                l.contains("DECLARED_QOS_")
                    || l.contains("DECLARED_RELIABILITY")
                    || l.contains("DECLARED_DURABILITY")
                    || l.contains("DECLARED_HISTORY")
                    || l.contains("UNDECLARED_RELIABILITY")
                    || l.contains("UNDECLARED_DURABILITY")
                    || l.contains("UNDECLARED_HISTORY")
            })
            .collect();
        // Six lists and six counts and one status, all of them EMPTY or the
        // full endpoint count: this image states no policy at all.
        assert_eq!(
            new_block,
            vec![
                "set(NROS_ENTITY_DECLARED_QOS_STATUS \"resolved\")",
                "set(NROS_ENTITY_DECLARED_RELIABILITY \"\")",
                "set(NROS_ENTITY_DECLARED_RELIABILITY_PUBLISHER \"\")",
                "set(NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_SUBSCRIPTION 2)",
                "set(NROS_ENTITY_UNDECLARED_RELIABILITY_COUNT_PUBLISHER 2)",
                "set(NROS_ENTITY_DECLARED_DURABILITY \"\")",
                "set(NROS_ENTITY_DECLARED_DURABILITY_PUBLISHER \"\")",
                "set(NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_SUBSCRIPTION 2)",
                "set(NROS_ENTITY_UNDECLARED_DURABILITY_COUNT_PUBLISHER 2)",
                "set(NROS_ENTITY_DECLARED_HISTORY \"\")",
                "set(NROS_ENTITY_DECLARED_HISTORY_PUBLISHER \"\")",
                "set(NROS_ENTITY_UNDECLARED_HISTORY_COUNT_SUBSCRIPTION 2)",
                "set(NROS_ENTITY_UNDECLARED_HISTORY_COUNT_PUBLISHER 2)",
            ],
            "an empty list is NOT the same claim as a missing one -- it says \
             \"this image stated none\", which is exactly what the counts beside \
             it quantify"
        );
        // And every `set(` line that is NOT in the new block is one the schema
        // version aside, a version-4 fragment carried too.
        let carried: Vec<&str> = cmake
            .lines()
            .filter(|l| l.starts_with("set(") && !new_block.contains(l))
            .collect();
        assert!(
            carried.contains(&"set(NROS_ENTITY_DECLARED_DEPTHS \"std_msgs/msg/Int32|/chatter=3\")"),
            "{carried:?}"
        );
        assert!(
            carried.contains(
                &"set(NROS_ENTITY_DECLARED_DEPTHS_PUBLISHER \"std_msgs/msg/Int32|/chatter=8\")"
            ),
            "{carried:?}"
        );
    }

    /// issue 1084 -- the depth table a contract produces is keyed on the string
    /// a `NROS_SUBSCRIBE` call site writes, all the way through the renderer.
    ///
    /// The end-to-end assertion, because every link between the contract and
    /// the compiler is a place the key can change: the contract says
    /// `/mrm_handler/emergency_stop_status`, the code says
    /// `/system/mrm/emergency_stop/status`, and only the second may reach the
    /// generated header.
    #[test]
    fn the_rendered_header_is_keyed_on_the_topic_a_call_site_writes() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /mrm_handler:
      { scope: s.launch.xml, pkg: autoware_mrm_handler, exec: mrm_handler,
        node_name: mrm_handler }
  topics:
    /system/mrm/emergency_stop/status:
      type: tier4_system_msgs/msg/MrmBehaviorStatus
      sub: [/mrm_handler/emergency_stop_status]
contracts:
  sub_endpoints:
    /mrm_handler/emergency_stop_status:
      qos: { depth: 1 }
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let h = inv.to_declared_qos_header();
        assert!(
            h.contains(
                "NROS_DECLARED_QOS_ROW(\"tier4_system_msgs::msg::dds_::MrmBehaviorStatus_\", \
                 \"/system/mrm/emergency_stop/status\", 1, NROS_DQ_UNDECLARED, \
                 NROS_DQ_UNDECLARED)"
            ),
            "the table must be keyed on the topic the code subscribes to: {h}"
        );
        assert!(
            !h.contains("/mrm_handler/emergency_stop_status"),
            "the endpoint ref is how the contract ADDRESSES the endpoint; a row \
             keyed on it matches no call site: {h}"
        );
    }

    /// A one-subscription model whose contract states `qos` for it.
    fn one_sub_model(qos: &str) -> SystemModel {
        model_from_yaml(&format!(
            r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /listener: {{ scope: s.launch.xml, pkg: demo, exec: listener, node_name: listener }}
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      sub: [/listener/chatter]
contracts:
  sub_endpoints:
    /listener/chatter:
      qos: {qos}
"#
        ))
    }

    fn header_table(qos: &str) -> DeclaredQosHeaderTable {
        EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare((one_sub_model(qos)).clone()),
        )
        .expect("model describes wiring")
        .declared_qos_header_table()
    }

    /// A model with one publisher and one subscription on the SAME
    /// `(type, topic)`, each with a contract `qos` of its own -- the shape
    /// issue 1608 is about: one key, two endpoints.
    fn pub_and_sub_model(pub_qos: &str, sub_qos: &str) -> SystemModel {
        model_from_yaml(&format!(
            r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /talker: {{ scope: s.launch.xml, pkg: demo, exec: talker, node_name: talker }}
    /listener: {{ scope: s.launch.xml, pkg: demo, exec: listener, node_name: listener }}
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      qos: {pub_qos}
  sub_endpoints:
    /listener/chatter:
      qos: {sub_qos}
"#
        ))
    }

    /// Issue 1608 -- a PUBLISHER's declared QoS reaches the compile-time
    /// table, in lists of its own, beside the subscription's row for the same
    /// `(type, topic)` -- which keeps its own values and its arity.
    #[test]
    fn a_publisher_s_declared_qos_reaches_its_own_header_lists() {
        let inv = EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare(pub_and_sub_model(
                "{ depth: 1, durability: transient_local }",
                "{ depth: 5, reliability: best_effort }",
            )),
        )
        .expect("model describes wiring");
        let h = inv.to_declared_qos_header();
        for want in [
            "NROS_DECLARED_PUB_QOS_ROW(\"std_msgs::msg::dds_::Int32_\", \"/chatter\", 1, \
             NROS_DQ_UNDECLARED, NROS_DQ_TRANSIENT_LOCAL)",
            "NROS_DECLARED_PUB_QOS_ROW(\"std_msgs/msg/Int32\", \"/chatter\", 1, \
             NROS_DQ_UNDECLARED, NROS_DQ_TRANSIENT_LOCAL)",
            "NROS_DECLARED_PUB_QOS_ROW_Q(\"std_msgs/msg/Int32\", \"/chatter\", 1, \
             NROS_DQ_UNDECLARED, NROS_DQ_TRANSIENT_LOCAL, rclc_q_type, rclc_q_topic)",
            "#define NROS_DECLARED_PUB_QOS_ROW_COUNT 2",
            // The subscription keeps ITS values: one key, two endpoints.
            "NROS_DECLARED_QOS_ROW(\"std_msgs/msg/Int32\", \"/chatter\", 5, \
             NROS_DQ_BEST_EFFORT, NROS_DQ_UNDECLARED)",
            "#define NROS_DECLARED_QOS_ROW_COUNT 2",
        ] {
            assert!(h.contains(want), "missing `{want}`:\n{h}");
        }
    }

    /// Issue 1608 -- a header for an image whose publishers declare nothing
    /// carries no publisher list at all, so it is byte-identical to before.
    #[test]
    fn no_declared_publisher_qos_renders_no_publisher_list() {
        let h = EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (one_sub_model("{ depth: 1 }")).clone(),
            ),
        )
        .expect("model describes wiring")
        .to_declared_qos_header();
        assert!(!h.contains("NROS_DECLARED_PUB_QOS"), "{h}");
    }

    /// Issue 1608 / RFC-0100 D12 rule 1 -- a PUBLISHER row two models state
    /// differently refuses the per-component union, naming both, exactly as a
    /// subscription row does; one model's silence takes the other's value.
    #[test]
    fn the_union_folds_publisher_rows_by_the_subscription_rule() {
        let t = |pub_qos: &str| {
            EntityInventory::from_model(
                "m",
                &nros_orchestration_ir::overlay::LoadedModel::bare(
                    (pub_and_sub_model(pub_qos, "{ depth: 5 }")).clone(),
                ),
            )
            .expect("wired")
            .declared_qos_header_table()
        };
        let u = DeclaredQosHeaderTable::union(&[
            ("a.yaml".into(), t("{ depth: 1 }")),
            ("b.yaml".into(), t("{ durability: transient_local }")),
        ]);
        let DeclaredQosHeaderTable::Resolved { pub_rows, .. } = &u else {
            panic!("{u:?}");
        };
        assert_eq!(pub_rows.len(), 1, "{u:?}");
        assert_eq!(pub_rows[0].depth, Some(1));
        assert_eq!(
            pub_rows[0].durability,
            Some(QoSDurabilityPolicy::TransientLocal)
        );

        let c = DeclaredQosHeaderTable::union(&[
            ("a.yaml".into(), t("{ depth: 1 }")),
            ("b.yaml".into(), t("{ depth: 2 }")),
        ]);
        let DeclaredQosHeaderTable::Refused { reason } = &c else {
            panic!("two models declaring different publisher depths must refuse: {c:?}");
        };
        assert!(
            reason.contains("publisher depth")
                && reason.contains("a.yaml")
                && reason.contains("b.yaml"),
            "{reason}"
        );
    }

    /// issue 1256 -- the two POLICIES reach the compile-time table, as tokens,
    /// on a row that states no depth (whose depth column is `-1`, never a
    /// number).
    #[test]
    fn a_declared_reliability_and_durability_reach_the_header() {
        let inv = EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (one_sub_model("{ reliability: best_effort, durability: transient_local }"))
                    .clone(),
            ),
        )
        .expect("model describes wiring");
        let h = inv.to_declared_qos_header();
        assert!(
            h.contains(
                "NROS_DECLARED_QOS_ROW(\"std_msgs::msg::dds_::Int32_\", \"/chatter\", -1, \
                 NROS_DQ_BEST_EFFORT, NROS_DQ_TRANSIENT_LOCAL)"
            ),
            "{h}"
        );
        assert!(
            h.contains(
                "NROS_DECLARED_QOS_ROW_Q(\"std_msgs/msg/Int32\", \"/chatter\", -1, \
                 NROS_DQ_BEST_EFFORT, NROS_DQ_TRANSIENT_LOCAL, rclc_q_type, rclc_q_topic)"
            ),
            "the C list carries the same columns: {h}"
        );
        // `system_default` says "the middleware chooses": not a column value,
        // and a row with nothing else stated is no row at all.
        let h = EntityInventory::from_model(
            "m",
            &nros_orchestration_ir::overlay::LoadedModel::bare(
                (one_sub_model("{ reliability: system_default }")).clone(),
            ),
        )
        .expect("wired")
        .to_declared_qos_header();
        assert!(!h.contains("#define NROS_DECLARED_QOS_ROWS"), "{h}");
    }

    /// issue 1256 -- `keep_all` refuses the DEPTH column and nothing else
    /// (RFC-0100 D6, per fact). Before this the whole table went with it, so a
    /// KEEP_ALL endpoint switched off every policy check in its component.
    #[test]
    fn keep_all_refuses_the_depth_column_and_keeps_the_policies() {
        let t = header_table("{ history: keep_all, reliability: best_effort }");
        let DeclaredQosHeaderTable::Resolved {
            rows,
            depth_refused,
            ..
        } = &t
        else {
            panic!("the policy table must still resolve: {t:?}");
        };
        assert!(depth_refused.is_some(), "{t:?}");
        assert_eq!(rows.len(), 1, "{t:?}");
        assert_eq!(rows[0].depth, None);
        assert_eq!(rows[0].reliability, Some(QoSReliabilityPolicy::BestEffort));
        let h = render_declared_qos_header("m", &t);
        assert!(
            h.contains("#define NROS_DECLARED_QOS_DEPTH_STATUS \"refused\""),
            "{h}"
        );
        assert!(h.contains("NROS_DECLARED_QOS_STATUS \"resolved\""), "{h}");
    }

    /// issue 1564 -- the union of several models' tables, per column: silence
    /// takes the other model's declaration, an equal statement is no conflict,
    /// and a DIFFERENT one refuses the whole table naming both models.
    #[test]
    fn the_union_of_several_models_takes_declarations_and_refuses_conflicts() {
        let declared = header_table("{ depth: 1, reliability: best_effort }");
        let silent = header_table("{ durability: volatile }");
        let u = DeclaredQosHeaderTable::union(&[
            ("a.yaml".into(), declared.clone()),
            ("b.yaml".into(), silent.clone()),
        ]);
        let DeclaredQosHeaderTable::Resolved { rows, .. } = &u else {
            panic!("{u:?}");
        };
        assert_eq!(rows.len(), 1, "{u:?}");
        assert_eq!(
            rows[0].depth,
            Some(1),
            "silence in b.yaml takes a.yaml's depth"
        );
        assert_eq!(rows[0].reliability, Some(QoSReliabilityPolicy::BestEffort));
        assert_eq!(
            rows[0].durability,
            Some(QoSDurabilityPolicy::Volatile),
            "and a.yaml's silence takes b.yaml's durability"
        );
        assert_eq!(
            DeclaredQosHeaderTable::union(&[
                ("a.yaml".into(), declared.clone()),
                ("c.yaml".into(), declared.clone()),
            ]),
            DeclaredQosHeaderTable::union(&[("a.yaml".into(), declared.clone())]),
            "two models stating the SAME value are not a conflict"
        );

        let deeper = header_table("{ depth: 2 }");
        let c = DeclaredQosHeaderTable::union(&[
            ("a.yaml".into(), declared.clone()),
            ("d.yaml".into(), deeper),
        ]);
        let DeclaredQosHeaderTable::Refused { reason } = &c else {
            panic!("THE control: depth 1 in one model and 2 in another must refuse: {c:?}");
        };
        assert!(
            reason.contains("a.yaml") && reason.contains("d.yaml"),
            "the refusal names both models: {reason}"
        );

        let refused = DeclaredQosHeaderTable::Refused {
            reason: "inventory did not compose".into(),
        };
        assert!(
            matches!(
                DeclaredQosHeaderTable::union(&[
                    ("a.yaml".into(), declared),
                    ("e.yaml".into(), refused),
                ]),
                DeclaredQosHeaderTable::Refused { .. }
            ),
            "a refused input's rows are unknown, and a missing row reads as \"nobody declared\""
        );
    }

    /// A component the model does not mention keeps its declaration whole.
    #[test]
    fn a_component_absent_from_the_model_is_not_dropped() {
        let mut decl = EntityInventory::new("metadata");
        decl.insert(ComponentEntities {
            pkg: "p".into(),
            component: "only_declared".into(),
            class: "C".into(),
            declaration: Declaration::Stated(vec![EntityDecl::bare(EntityKind::Timer, None, None)]),
        });
        let merged = decl.merged_per_kind_max(&EntityInventory::new("model"));
        assert_eq!(merged.len(), 1);
        let d = merged.derive();
        assert_eq!(d.knobs().expect("knobs").max_cbs, 1);
    }

    /// Issue 1402 -- a component the image REGISTERS but never LAUNCHES stops
    /// voiding the derivation, and is named instead of refused.
    ///
    /// The measured shape: `examples/workspaces/cpp` registers six components
    /// and `[image.threadx]` names no `launch`, so it falls back to a tree
    /// holding two. Before this, the four the image does not start scored
    /// `Absent` and refused the sizing for the two it does.
    #[test]
    fn a_registered_component_the_image_never_launches_does_not_refuse_it() {
        let mut decl = EntityInventory::new("metadata");
        decl.insert(ComponentEntities {
            pkg: "p".into(),
            component: "launched".into(),
            class: "L".into(),
            declaration: Declaration::Stated(vec![EntityDecl::bare(EntityKind::Timer, None, None)]),
        });
        decl.insert(ComponentEntities {
            pkg: "p".into(),
            component: "never_started".into(),
            class: "N".into(),
            declaration: Declaration::Absent,
        });

        // A model with wiring that names only the launched one.
        let mut model = EntityInventory::new("model");
        model.insert(ComponentEntities {
            pkg: "p".into(),
            component: "launched".into(),
            class: "L".into(),
            declaration: Declaration::Stated(vec![EntityDecl::bare(EntityKind::Timer, None, None)]),
        });

        let merged = decl.merged_per_kind_max(&model);
        let row = merged
            .components()
            .into_iter()
            .find(|c| c.component == "never_started")
            .expect("the row is kept, not dropped");
        assert_eq!(
            row.declaration,
            Declaration::NotLaunched,
            "absent + no model row = this image does not run it"
        );

        let d = merged.derive();
        assert_eq!(
            d.knobs()
                .expect("derives over the launched component")
                .max_cbs,
            1,
            "the component the image DOES run is sized; the other claims no slot"
        );

        // NAMED, not silently skipped -- the assumption is visible to a reader.
        let frag = merged.to_cmake();
        assert!(
            frag.contains("NROS_ENTITY_INVENTORY_NOT_LAUNCHED") && frag.contains("never_started"),
            "the not-launched component must be named in the fragment: {frag}"
        );
    }

    /// The control that makes the variant safe: an image with NO launch file
    /// never reaches the merge, so its undeclared components keep `Absent` and
    /// the refusal still fires.
    ///
    /// Without this, issue 1402's fix would turn every standalone image's
    /// missing declaration into "not launched" and derive a slot count of zero
    /// -- the exact boot failure the refusal exists to prevent.
    #[test]
    fn an_image_with_no_model_still_refuses_an_undeclared_component() {
        let mut decl = EntityInventory::new("metadata");
        decl.insert(ComponentEntities {
            pkg: "p".into(),
            component: "undeclared".into(),
            class: "U".into(),
            declaration: Declaration::Absent,
        });
        // No merge: `cmd::entity_inventory` only calls it under
        // `if let Some(model_inv)`, and a standalone image has no model.
        let d = decl.derive();
        assert_eq!(
            d.tag(),
            "refused",
            "an undeclared, launched component still refuses"
        );
    }

    /// A component that STATED its entities keeps the statement even when this
    /// image does not run it. The statement is a property of the component, not
    /// of the image; reclassifying it would drop a real declaration.
    #[test]
    fn a_stated_component_absent_from_the_model_keeps_its_statement() {
        let mut decl = EntityInventory::new("metadata");
        decl.insert(ComponentEntities {
            pkg: "p".into(),
            component: "stated_elsewhere".into(),
            class: "S".into(),
            declaration: Declaration::Stated(vec![EntityDecl::bare(EntityKind::Timer, None, None)]),
        });
        let merged = decl.merged_per_kind_max(&EntityInventory::new("model"));
        let row = merged.components().into_iter().next().expect("kept");
        assert!(
            matches!(row.declaration, Declaration::Stated(_)),
            "a Stated row is never reclassified as NotLaunched"
        );
    }

    /// A model that describes NO wiring must abstain, never report zero.
    ///
    /// Every launch file in this tree without a contract resolves that way, and
    /// reporting 0 would size each pool to the infrastructure alone and exhaust
    /// it the moment a node registers -- a confident wrong number, which is the
    /// failure shape this module exists to prevent.
    #[test]
    fn a_model_without_wiring_abstains() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: demo, exec: talker, node_name: talker }
"#,
        );
        assert!(
            EntityInventory::from_model(
                "test",
                &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone())
            )
            .is_none(),
            "no contract authored means unanswered, not zero"
        );
    }

    // -----------------------------------------------------------------------
    // phase-454 W8 (RFC-0100 D9) -- `buffer:` earns its keep.
    // -----------------------------------------------------------------------

    /// An image of one subscription, stated field by field.
    ///
    /// Built by hand rather than resolved, because these tests are about the
    /// LADDER, the arithmetic and both diagnostics rather than about what a
    /// contract can express: one row per combination is cheaper here than one
    /// resolver run per combination. That a real contract produces such a row
    /// end to end is measured elsewhere, against the real resolver
    /// (`tests/contract_queue_buffer_reaches_the_model.rs`, issue 1339); the
    /// model-read half is
    /// `the_model_supplies_the_discipline_and_both_rates_a_queue_default_divides`
    /// below.
    fn queue_image(
        buffer: Option<BufferDiscipline>,
        depth: Option<u32>,
        publish_hz: Option<f64>,
        drain_hz: Option<f64>,
    ) -> EntityInventory {
        queue_image_with_history(
            buffer,
            depth,
            publish_hz,
            drain_hz,
            QoSHistoryPolicy::KeepLast,
        )
    }

    fn queue_image_with_history(
        buffer: Option<BufferDiscipline>,
        depth: Option<u32>,
        publish_hz: Option<f64>,
        drain_hz: Option<f64>,
        history: QoSHistoryPolicy,
    ) -> EntityInventory {
        let mut inv = EntityInventory::new("test");
        inv.insert(ComponentEntities {
            pkg: "listener_pkg".into(),
            component: "listener".into(),
            class: String::new(),
            declaration: Declaration::Stated(vec![EntityDecl {
                depth,
                history: Some(history),
                buffer,
                publish_rate: publish_hz.and_then(RateMilliHz::from_hz),
                drain_rate: drain_hz.and_then(RateMilliHz::from_hz),
                ..EntityDecl::bare(
                    EntityKind::Subscription,
                    Some("std_msgs/msg/Int32".into()),
                    Some("/chatter".into()),
                )
            }]),
        });
        inv
    }

    fn only_row(inv: &EntityInventory) -> DeclaredDepth {
        inv.declared_depths()
            .rows()
            .expect("the table resolves")
            .first()
            .expect("the image has one depth-carrying row")
            .clone()
    }

    /// Every `set(` line of an image's fragment, for a byte comparison.
    fn set_lines(inv: &EntityInventory) -> Vec<String> {
        inv.to_cmake()
            .lines()
            .filter(|l| l.starts_with("set("))
            .map(str::to_string)
            .collect()
    }

    /// ACCEPTANCE 1 -- a `queue` endpoint with both rates and no stated depth
    /// gets the derived default, and it reaches the DEPTH TABLE the arena
    /// sizes from.
    ///
    /// 50 Hz in, 10 Hz drained: five arrivals a period plus the straggler slot
    /// the unaligned-window bound forces, so 6. The arithmetic is asserted on
    /// the ROW rather than on `derive_queue_depth` alone, because a correct
    /// function nothing calls is the vacuous shape this campaign keeps finding.
    #[test]
    fn a_queue_endpoint_with_both_rates_gets_the_derived_default() {
        let inv = queue_image(Some(BufferDiscipline::Queue), None, Some(50.0), Some(10.0));
        let row = only_row(&inv);
        assert_eq!(row.depth, 6, "ceil(50 / 10) + 1");
        assert_eq!(
            row.source,
            DepthSource::DerivedFromRates,
            "the row must say it was derived, or a consumer that asserts will assert on it"
        );
        // ...and it is NOT counted as undeclared any more: the endpoint has a
        // depth now, which is the point of a default.
        let DeclaredDepths::Resolved {
            undeclared_subscriptions,
            ..
        } = inv.declared_depths()
        else {
            panic!("the table resolves");
        };
        assert_eq!(undeclared_subscriptions, 0);
        let cmake = inv.to_cmake();
        assert!(
            cmake.contains("set(NROS_ENTITY_DECLARED_DEPTHS \"std_msgs/msg/Int32|/chatter=6\")\n"),
            "{cmake}"
        );
        assert!(
            cmake.contains("set(NROS_ENTITY_DERIVED_DEPTHS \"std_msgs/msg/Int32|/chatter=6\")\n"),
            "the provenance is published beside it: {cmake}"
        );
    }

    /// ACCEPTANCE 2 -- a stated depth beats the derived default, ALL THE WAY
    /// THROUGH.
    ///
    /// The unit test in `queue_depth` proves the ladder at the arithmetic; this
    /// one proves nothing downstream undoes it. The rates are the same pair
    /// that derives 6, so a reader that consulted them at all would be visible.
    #[test]
    fn a_stated_depth_beats_the_derived_default_in_the_table() {
        let inv = queue_image(
            Some(BufferDiscipline::Queue),
            Some(3),
            Some(50.0),
            Some(10.0),
        );
        let row = only_row(&inv);
        assert_eq!(row.depth, 3, "the stated 3, not the derived 6");
        assert_eq!(row.source, DepthSource::Stated);
    }

    /// ACCEPTANCE 3 -- either rate absent means NO default, and the reason is
    /// VISIBLE rather than merely true.
    ///
    /// "Visible" is the bar this campaign sets: a derivation that declines
    /// quietly is indistinguishable from one that never ran, which is how a
    /// green vacuous check survives. So the assertion is on the prose a user
    /// reads, not only on the absence of a row.
    #[test]
    fn a_missing_rate_leaves_the_endpoint_undeclared_with_a_readable_reason() {
        for (publish, drain, want) in [
            (None, Some(10.0), NoDefault::NoPublishRate),
            (Some(50.0), None, NoDefault::NoDrainRate),
        ] {
            let inv = queue_image(Some(BufferDiscipline::Queue), None, publish, drain);
            let DeclaredDepths::Resolved {
                rows,
                undeclared_subscriptions,
                ..
            } = inv.declared_depths()
            else {
                panic!("the table resolves");
            };
            assert!(rows.is_empty(), "no default may be invented: {rows:?}");
            assert_eq!(
                undeclared_subscriptions, 1,
                "the endpoint stays counted as undeclared, so a size consumer still refuses"
            );

            let report = inv.queue_depth_defaults();
            let row = report.first().expect("the endpoint is reported");
            assert_eq!(row.outcome, Err(want.clone()));
            let line = row.line();
            assert!(line.contains("/chatter"), "{line}");
            assert!(
                line.contains("no derived depth"),
                "the line must say a default was not produced: {line}"
            );
            assert!(
                line.contains("rate`") || line.contains("rate: NHz"),
                "and name the contract key that would produce one: {line}"
            );
        }
    }

    /// ACCEPTANCE 4 -- both diagnostics fire on their shapes, and both are
    /// WARNINGS: `buffer_diagnostics` has no error channel, and neither shape
    /// changes any number the image sizes from.
    #[test]
    fn both_buffer_diagnostics_fire_and_neither_is_an_error() {
        let queue_at_one = queue_image(Some(BufferDiscipline::Queue), Some(1), None, None);
        let d = queue_at_one.buffer_diagnostics();
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].message().contains("buffer: queue"), "{:?}", d[0]);
        assert!(d[0].message().contains("Not an error"), "{:?}", d[0]);
        // The stated 1 still sizes the image -- a diagnostic is not a refusal.
        assert_eq!(only_row(&queue_at_one).depth, 1);
        assert_eq!(queue_at_one.declared_depths().tag(), "resolved");

        let latest_at_ten = queue_image(Some(BufferDiscipline::Latest), Some(10), None, None);
        let d = latest_at_ten.buffer_diagnostics();
        assert_eq!(d.len(), 1, "{d:?}");
        assert!(d[0].message().contains("buffer: latest"), "{:?}", d[0]);
        assert!(d[0].message().contains("Not an error"), "{:?}", d[0]);
        assert_eq!(only_row(&latest_at_ten).depth, 10);
        assert_eq!(latest_at_ten.declared_depths().tag(), "resolved");

        // The agreeing shapes are silent, which is what keeps the warning
        // stream worth reading.
        for (buffer, depth) in [(BufferDiscipline::Queue, 6), (BufferDiscipline::Latest, 1)] {
            assert!(
                queue_image(Some(buffer), Some(depth), None, None)
                    .buffer_diagnostics()
                    .is_empty(),
                "{buffer:?} at depth {depth} is not a contradiction"
            );
        }
    }

    /// A `keep_all` endpoint gets NO derived depth -- the W3 refusal comes
    /// first, for the whole table.
    ///
    /// The one case where this wave could have re-created the defect W3 fixed,
    /// by a different route. W3 refuses a depth STATED beside `keep_all`
    /// because a KEEP_ALL queue has no static bound; a depth this CLI DERIVED
    /// for one would be the same under-size arrived at by arithmetic, and it
    /// would carry more authority, not less.
    #[test]
    fn a_keep_all_queue_endpoint_is_refused_and_never_derived() {
        let inv = queue_image_with_history(
            Some(BufferDiscipline::Queue),
            None,
            Some(50.0),
            Some(10.0),
            QoSHistoryPolicy::KeepAll,
        );
        let d = inv.declared_depths();
        assert_eq!(d.tag(), "refused", "keep_all refuses the whole depth table");
        assert!(d.rows().is_none(), "and publishes no rows at all");
        let DeclaredDepths::Refused { reason } = d else {
            panic!("refused above");
        };
        assert!(
            reason.contains("keep_all") && reason.contains("NO STATIC BOUND"),
            "the W3 reason, not a W8 one: {reason}"
        );
        // The control: the identical image with `keep_last` DOES derive, so the
        // refusal above is the history and not a missing input.
        assert_eq!(
            only_row(&queue_image(
                Some(BufferDiscipline::Queue),
                None,
                Some(50.0),
                Some(10.0)
            ))
            .depth,
            6
        );
    }

    /// ACCEPTANCE 5 -- an image with NO `queue` endpoint is byte-identical.
    ///
    /// The strong form, on the whole fragment rather than on the depth lines:
    /// every `set(` line the image emitted must agree, and the only variables
    /// that may differ are the two W8 adds. This is W3's own proof shape, which
    /// caught the coupling it existed to rule out.
    ///
    /// The CONTROLS matter more than the base case. An image with no rates is
    /// trivially unchanged; the ones that could regress are the image that HAS
    /// both rates and no `buffer:` -- which is every image in this tree today,
    /// since the model drops the key -- and the image that declared
    /// `buffer: latest`. Both must emit the same bytes as the image with no
    /// rates at all, or a default is leaking into endpoints that never asked.
    #[test]
    fn an_image_with_no_queue_endpoint_is_byte_identical() {
        let base = set_lines(&queue_image(None, Some(3), None, None));
        for (label, inv) in [
            (
                "rates, no discipline",
                queue_image(None, Some(3), Some(50.0), Some(10.0)),
            ),
            (
                "buffer: latest with rates",
                queue_image(
                    Some(BufferDiscipline::Latest),
                    Some(3),
                    Some(50.0),
                    Some(10.0),
                ),
            ),
            (
                "no depth and no discipline, rates present",
                queue_image(None, None, Some(50.0), Some(10.0)),
            ),
        ] {
            if label.starts_with("no depth") {
                // This one legitimately differs from `base` (no depth stated),
                // so it is compared against its own pre-W8 shape instead: the
                // endpoint must stay UNDECLARED, with no row and no derived
                // entry.
                let DeclaredDepths::Resolved {
                    rows,
                    undeclared_subscriptions,
                    ..
                } = inv.declared_depths()
                else {
                    panic!("the table resolves");
                };
                assert!(rows.is_empty(), "{label}: {rows:?}");
                assert_eq!(undeclared_subscriptions, 1, "{label}");
                continue;
            }
            assert_eq!(
                set_lines(&inv),
                base,
                "{label}: an image with no `buffer: queue` endpoint must emit the same bytes"
            );
        }

        // And the new variables are PRESENT and EMPTY on such an image rather
        // than absent: an absent list would be indistinguishable from an older
        // CLI's silence, which is exactly why the schema version bumped.
        assert!(
            base.iter()
                .any(|l| l == "set(NROS_ENTITY_DERIVED_DEPTHS \"\")"),
            "{base:?}"
        );
        assert!(
            base.iter()
                .any(|l| l == "set(NROS_ENTITY_DERIVED_DEPTH_COUNT 0)"),
            "{base:?}"
        );
    }

    /// A DERIVED depth sizes the arena and never reaches the compile-time
    /// assertion table.
    ///
    /// The hazard this wave had to avoid, and it is not hypothetical: every row
    /// `to_declared_qos_header` emits becomes a `static_assert` that
    /// `NROS_SUBSCRIBE`'s own QoS must match. A derived default landing there
    /// would turn a DEFAULT into a REQUIREMENT -- an image that stated no depth
    /// would have to spell this CLI's arithmetic at every call site or fail to
    /// compile, and moving `QUEUE_DEPTH_MARGIN` by one slot would break every
    /// such image at once. The ladder inverted.
    #[test]
    fn a_derived_depth_sizes_but_never_asserts() {
        let derived = queue_image(Some(BufferDiscipline::Queue), None, Some(50.0), Some(10.0));
        assert_eq!(only_row(&derived).depth, 6, "it DID size");
        let h = derived.to_declared_qos_header();
        // `#define`, not the bare name: the "no table" branch's own prose says
        // "NROS_DECLARED_QOS_ROWS stays undefined", and matching that sentence
        // would make this assertion pass on a header that DID define the macro.
        assert!(
            !h.contains("#define NROS_DECLARED_QOS_ROWS"),
            "a derived depth must emit NO assertion row: {h}"
        );
        assert!(
            h.contains("stays undefined"),
            "and it takes the no-table branch, which says so: {h}"
        );
        assert!(
            h.contains("NROS_DECLARED_QOS_STATUS \"resolved\""),
            "the table still resolved -- it is the ROWS that are withheld: {h}"
        );
        // The control: the same image with the depth STATED does emit one, so
        // the assertion above cannot pass merely because the header is broken.
        let h = queue_image(Some(BufferDiscipline::Queue), Some(6), None, None)
            .to_declared_qos_header();
        assert!(h.contains("#define NROS_DECLARED_QOS_ROWS"), "{h}");
        assert!(
            h.contains(", 6, NROS_DQ_UNDECLARED, NROS_DQ_UNDECLARED)"),
            "{h}"
        );
    }

    /// All THREE facts reach the endpoint row from the model -- issue 1339.
    ///
    /// Each from the key the author writes and from no substitute: the
    /// channel's `contracts.topics.<t>.rate_hz` for the publish rate, the
    /// consuming path's `trigger.timer.rate_hz` for the drain rate, and
    /// `sub_endpoints.<ep>.buffer` for the discipline. The drain rate is the
    /// one that MOVED: it used to be recovered from the `min_rate_hz` of what
    /// the timer publishes, which this model deliberately still states so that
    /// the assertion below distinguishes the two sources rather than agreeing
    /// with both.
    #[test]
    fn the_model_supplies_the_discipline_and_both_rates_a_queue_default_divides() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
    /status:
      type: std_msgs/msg/Int32
      pub: [/listener/status]
      sub: []
contracts:
  pub_endpoints:
    /listener/status:
      min_rate_hz: 10.0
  sub_endpoints:
    /listener/chatter:
      state: true
      buffer: queue
  node_paths:
    /listener/drain:
      output: [/listener/status]
      trigger: { kind: timer, value: { rate_hz: 25.0 } }
  topics:
    /chatter:
      rate_hz: 50.0
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let sub = inv
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities())
            .find(|e| e.kind == EntityKind::Subscription)
            .expect("the listener subscribes")
            .clone();
        assert_eq!(
            sub.publish_rate,
            RateMilliHz::from_hz(50.0),
            "the channel rate is the publish rate"
        );
        // 25, not 10: the AUTHORED trigger rate, not the `min_rate_hz` promise
        // on what the path publishes. The model states both, and they disagree
        // on purpose -- this is the assertion that distinguishes the source.
        assert_eq!(
            sub.drain_rate,
            RateMilliHz::from_hz(25.0),
            "the drain rate is the path's own `trigger.timer.rate_hz`, not its output's promise"
        );
        assert_eq!(
            sub.buffer,
            Some(BufferDiscipline::Queue),
            "`sub_endpoints.<ep>.buffer` reaches the row -- issue 1339"
        );
        // ...so all three facts are present and the ladder derives:
        // ceil(50 / 25) + 1 = 3.
        let row = inv
            .queue_depth_defaults()
            .into_iter()
            .find(|r| r.topic == "/chatter")
            .expect("the subscription is reported");
        assert_eq!(row.outcome, Ok(3), "{}", row.line());
    }

    /// The NEGATIVE control for the drain rate's source: a model written before
    /// rlm v0.1.37 carries no `trigger`, and this reader says so instead of
    /// reconstructing one.
    ///
    /// Identical to the model above but for the missing `trigger` -- so the
    /// `min_rate_hz: 10` on the path's output is still there, still the number
    /// the retired convention would have taken, and still not taken. An
    /// `Unclassified` path is not a timer, and a depth derived from a rate
    /// nobody stated is the guess issue 1339 removed.
    #[test]
    fn a_model_older_than_the_trigger_field_yields_no_drain_rate() {
        let m = model_from_yaml(
            r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: s.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: s.launch.xml, pkg: listener_pkg, exec: listener,
        node_name: listener }
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
      sub: [/listener/chatter]
    /status:
      type: std_msgs/msg/Int32
      pub: [/listener/status]
      sub: []
contracts:
  pub_endpoints:
    /listener/status:
      min_rate_hz: 10.0
  sub_endpoints:
    /listener/chatter:
      state: true
      buffer: queue
  node_paths:
    /listener/drain:
      output: [/listener/status]
  topics:
    /chatter:
      rate_hz: 50.0
"#,
        );
        let inv = EntityInventory::from_model(
            "test",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("model describes wiring");
        let sub = inv
            .components()
            .iter()
            .flat_map(|c| c.declaration.entities())
            .find(|e| e.kind == EntityKind::Subscription)
            .expect("the listener subscribes")
            .clone();
        assert_eq!(sub.publish_rate, RateMilliHz::from_hz(50.0));
        assert_eq!(
            sub.drain_rate, None,
            "no trigger means no drain rate, not the output's 10 Hz promise"
        );
        let row = inv
            .queue_depth_defaults()
            .into_iter()
            .find(|r| r.topic == "/chatter")
            .expect("the subscription is reported");
        assert_eq!(
            row.outcome,
            Err(NoDefault::NoDrainRate),
            "the refusal names the fact that is missing: {}",
            row.line()
        );
    }
}

/// Issue 1600 -- several images, one shared runtime.
#[cfg(test)]
mod shared_runtime_tests {
    use super::*;

    fn row(comp: &str, declaration: Declaration) -> ComponentEntities {
        ComponentEntities {
            pkg: "p".into(),
            component: comp.into(),
            class: format!("p::{comp}"),
            declaration,
        }
    }

    fn stated(comp: &str, specs: &[&str]) -> ComponentEntities {
        let mut decls = Vec::new();
        for s in specs {
            decls.extend(EntityDecl::parse(s).expect("spec parses"));
        }
        row(comp, Declaration::Stated(decls))
    }

    /// What `nros-metadata.json` is in a multi-entry configure: every
    /// component registered, none of them stating its entities (issue 1555
    /// retired that reader -- the contract is where they are declared).
    fn registered(comps: &[&str]) -> EntityInventory {
        let mut inv = EntityInventory::new("metadata");
        for c in comps {
            inv.insert(row(c, Declaration::Absent));
        }
        inv
    }

    /// One image's wiring, as `from_model` makes it: the components its
    /// launch tree runs, and what each creates.
    fn image(rows: Vec<ComponentEntities>) -> EntityInventory {
        let mut inv = EntityInventory::new("model");
        for r in rows {
            inv.insert(r);
        }
        inv
    }

    fn max_cbs(inv: &EntityInventory) -> usize {
        inv.derive().knobs().expect("derived").max_cbs
    }

    /// `examples/workspaces/cpp`'s shape, cut down: the heavier image is NOT
    /// the last one. The old composition wrote one fragment per entry and the
    /// last entry's won, so the shared runtime got the service server's one
    /// callback and `linux_entry` (two) died `ExecutorFull` at boot.
    #[test]
    fn the_shared_runtime_holds_every_image_whatever_order_they_come_in() {
        let meta = registered(&["talker", "listener", "server"]);
        let pubsub = image(vec![
            stated(
                "talker",
                &["timer", "publisher:std_msgs/msg/String:/chatter"],
            ),
            stated("listener", &["subscription:std_msgs/msg/String:/chatter"]),
        ]);
        let service = image(vec![stated(
            "server",
            &["service_server:example/srv/Add:/add"],
        )]);

        let alone_pubsub = max_cbs(&meta.merged_per_kind_max(&pubsub));
        let alone_service = max_cbs(&meta.merged_per_kind_max(&service));
        assert!(
            alone_pubsub > alone_service,
            "the fixture must make the LAST image the smaller one ({alone_pubsub} vs {alone_service})"
        );

        let none = ParamDeclarations::Absent;
        let forward = [
            ("pubsub".to_string(), Some(pubsub.clone()), none.clone()),
            ("service".to_string(), Some(service.clone()), none.clone()),
        ];
        let reverse = [forward[1].clone(), forward[0].clone()];
        for images in [&forward[..], &reverse[..]] {
            let (shared, unwired) = meta.shared_runtime_over(images);
            assert!(unwired.is_empty());
            let got = max_cbs(&shared);
            assert!(
                got >= alone_pubsub && got >= alone_service,
                "the shared runtime ({got}) is narrower than one of its images \
                 ({alone_pubsub}, {alone_service})"
            );
        }
    }

    /// phase-583 (RFC-0071 D20) -- several programs of one owned entry link
    /// one runtime: every node of every program has a row, and each count is
    /// the larger program's, never the sum and never the first program's.
    #[test]
    fn several_programs_of_one_entry_fold_to_the_largest_program() {
        let small = image(vec![stated("talker", &["timer", "pub"])]);
        let large = image(vec![
            stated("talker", &["timer", "pub", "srv*2"]),
            stated("extra", &["sub"]),
        ]);
        let alone_large = max_cbs(&EntityInventory::new("t").merged_per_kind_max(&large));
        for order in [
            vec![
                ("prog_a".to_string(), small.clone()),
                ("prog_b".to_string(), large.clone()),
            ],
            vec![
                ("prog_b".to_string(), large.clone()),
                ("prog_a".to_string(), small.clone()),
            ],
        ] {
            let (folded, conflicts) =
                crate::cmd::sizing_descriptor::fold_owned_programs("t", order);
            assert!(conflicts.is_empty(), "{conflicts:?}");
            let names: Vec<&str> = folded
                .components()
                .into_iter()
                .map(|c| c.component.as_str())
                .collect();
            assert!(
                names.contains(&"talker") && names.contains(&"extra"),
                "{names:?}"
            );
            assert!(
                max_cbs(&folded) >= alone_large,
                "the fold ({}) is narrower than the larger program ({alone_large})",
                max_cbs(&folded)
            );
        }
    }

    /// phase-583 -- two programs that state one endpoint's depth differently
    /// leave it UNSTATED in the fold (every consumer keeps its worst case) and
    /// name the conflict, never one program's depth for both (RFC-0100 D12
    /// rule 2, as between two entries).
    #[test]
    fn two_programs_that_disagree_on_a_depth_leave_it_unstated() {
        let a = image(vec![stated(
            "listener",
            &["sub:std_msgs/msg/Int32:/t@depth=1"],
        )]);
        let b = image(vec![stated(
            "listener",
            &["sub:std_msgs/msg/Int32:/t@depth=50"],
        )]);
        let (folded, conflicts) = crate::cmd::sizing_descriptor::fold_owned_programs(
            "t",
            vec![("prog_a".into(), a.clone()), ("prog_b".into(), b)],
        );
        assert!(
            conflicts.iter().any(|c| c.field == "depth"),
            "a depth disagreement must be named: {conflicts:?}"
        );
        for c in folded.components() {
            for d in c.declaration.entities() {
                assert_eq!(d.depth, None, "one program's depth priced both: {d:?}");
            }
        }
        // Negative control: two programs that agree keep the depth.
        let (agreed, none) = crate::cmd::sizing_descriptor::fold_owned_programs(
            "t",
            vec![("prog_a".into(), a.clone()), ("prog_b".into(), a)],
        );
        assert!(none.is_empty());
        assert!(
            agreed
                .components()
                .iter()
                .flat_map(|c| c.declaration.entities())
                .any(|d| d.depth == Some(1))
        );
    }

    /// A component some image launches is launched, even if every OTHER image
    /// marks it `NotLaunched`.
    #[test]
    fn a_component_one_image_runs_is_not_dropped_by_another_that_does_not() {
        let meta = registered(&["a", "b"]);
        let only_a = image(vec![stated("a", &["timer"])]);
        let only_b = image(vec![stated("b", &["timer", "timer"])]);
        let (shared, _) = meta.shared_runtime_over(&[
            ("a".into(), Some(only_a), ParamDeclarations::Absent),
            ("b".into(), Some(only_b), ParamDeclarations::Absent),
        ]);
        for c in shared.components() {
            assert!(
                matches!(c.declaration, Declaration::Stated(_)),
                "{} is launched by one of the images: {:?}",
                c.component,
                c.declaration
            );
        }
    }

    /// An image with no wiring says nothing, including which components it
    /// runs -- so nothing may be ruled out, and the derivation refuses.
    #[test]
    fn an_unwired_image_reopens_what_the_others_ruled_out_and_the_derivation_refuses() {
        let meta = registered(&["a", "only_in_the_silent_image"]);
        let wired = image(vec![stated("a", &["timer"])]);
        let (shared, unwired) = meta.shared_runtime_over(&[
            (
                "wired".into(),
                Some(wired.clone()),
                ParamDeclarations::Absent,
            ),
            ("silent".into(), None, ParamDeclarations::Absent),
        ]);
        assert_eq!(unwired, vec!["silent".to_string()]);
        match shared.derive() {
            Derivation::Refused { reason } => assert!(
                reason.contains("only_in_the_silent_image"),
                "the refusal names the component nobody can rule out: {reason}"
            ),
            Derivation::Derived(k) => panic!(
                "derived MAX_CBS {} over a configure that cannot see one image's components",
                k.max_cbs
            ),
        }
        // Negative control: the same images WITHOUT the silent one derive.
        let (one, _) =
            meta.shared_runtime_over(&[("wired".into(), Some(wired), ParamDeclarations::Absent)]);
        assert!(matches!(one.derive(), Derivation::Derived(_)));
    }

    /// Issue 1701 -- the frame of an image whose model describes no wiring:
    /// only which components its launch tree starts.
    fn frame(launched: &[&str]) -> ImageFrame {
        ImageFrame {
            launched: launched.iter().map(|s| s.to_string()).collect(),
            ..ImageFrame::default()
        }
    }

    /// Issue 1701 -- THE gate: on a configure whose entries differ, every
    /// count the shared runtime gets is the max over the entries' OWN
    /// derivations, and strictly below the union's where the union sums.
    ///
    /// Negative control, in the test: the union (`derive_single` over the
    /// folded rows, which is what the shared runtime was sized from before)
    /// exceeds that max on `max_cbs`, so a reducer that fell back to the union
    /// fails the equality.
    #[test]
    fn a_shared_runtime_is_sized_for_its_largest_image_not_for_the_union() {
        let meta = registered(&["talker", "listener", "server", "client"]);
        let pubsub = image(vec![
            stated(
                "talker",
                &["timer", "publisher:std_msgs/msg/String:/chatter"],
            ),
            stated("listener", &["subscription:std_msgs/msg/String:/chatter"]),
        ]);
        let service = image(vec![
            stated("server", &["service_server:example/srv/Add:/add"]),
            stated("client", &["service_client:example/srv/Add:/add", "timer"]),
        ]);
        let none = ParamDeclarations::Absent;
        let (shared, _) = meta.shared_runtime_over(&[
            ("pubsub".into(), Some(pubsub.clone()), none.clone()),
            ("service".into(), Some(service.clone()), none.clone()),
        ]);
        let own: Vec<DerivedEntityKnobs> = [&pubsub, &service]
            .iter()
            .map(|m| {
                meta.merged_per_kind_max(m)
                    .derive()
                    .knobs()
                    .expect("derived")
                    .clone()
            })
            .collect();
        let got = shared.derive().knobs().expect("derived").clone();
        let max = |f: fn(&DerivedEntityKnobs) -> usize| own.iter().map(f).max().unwrap();
        assert_eq!(got.max_cbs, max(|k| k.max_cbs));
        assert_eq!(got.max_subscribers, max(|k| k.max_subscribers));
        assert_eq!(got.max_publishers, max(|k| k.max_publishers));
        assert_eq!(got.max_queryables, max(|k| k.max_queryables));
        assert_eq!(got.max_liveliness, max(|k| k.max_liveliness));
        assert_eq!(
            got.entity_liveliness_tokens,
            max(|k| k.entity_liveliness_tokens)
        );
        assert_eq!(got.max_cell_entities, max(|k| k.max_cell_entities));
        assert_eq!(got.entity_total, max(|k| k.entity_total));

        let mut union = shared.clone();
        union.image_views.clear();
        let union_cbs = union.derive().knobs().expect("derived").max_cbs;
        assert!(
            union_cbs > got.max_cbs,
            "the fixture must make the union SUM ({union_cbs}) where the need is a max ({})",
            got.max_cbs
        );
    }

    /// Issue 1701 -- one image: the per-image reduction and the union are the
    /// same composition, so they must agree knob for knob.
    #[test]
    fn with_one_image_the_reduction_is_the_union() {
        let meta = registered(&["talker", "listener", "idle"]);
        let pubsub = image(vec![
            stated(
                "talker",
                &["timer", "publisher:std_msgs/msg/String:/chatter"],
            ),
            stated("listener", &["subscription:std_msgs/msg/String:/chatter"]),
        ]);
        let (shared, _) =
            meta.shared_runtime_over(&[("pubsub".into(), Some(pubsub), ParamDeclarations::Absent)]);
        let mut union = shared.clone();
        union.image_views.clear();
        assert_eq!(shared.derive(), union.derive());
    }

    /// Issue 1701 -- `examples/workspaces/cpp`'s `linux_robot1`: an image
    /// whose launch file has no contract, starting components another image's
    /// contract describes. Its own need is those components, taken from that
    /// statement -- not a refusal (every pool at its crate default) and not
    /// the union.
    #[test]
    fn an_unwired_image_with_a_launch_tree_is_sized_from_what_it_starts() {
        let meta = registered(&["talker", "listener", "server"]);
        let system = image(vec![
            stated(
                "talker",
                &["timer", "publisher:std_msgs/msg/String:/chatter"],
            ),
            stated("listener", &["subscription:std_msgs/msg/String:/chatter"]),
        ]);
        let service = image(vec![stated(
            "server",
            &[
                "service_server:example/srv/Add:/add",
                "service_server:example/srv/Add:/add2",
                "service_server:example/srv/Add:/add3",
                "timer",
            ],
        )]);
        let none = ParamDeclarations::Absent;
        let images = [
            ("system".to_string(), Some(system.clone()), none.clone()),
            ("service".to_string(), Some(service.clone()), none.clone()),
            ("robot".to_string(), None, none.clone()),
        ];
        let frames = [None, None, Some(frame(&["talker", "listener"]))];
        let (shared, unwired) = meta.shared_runtime_over_framed(&images, &frames);
        assert_eq!(unwired, vec!["robot".to_string()]);
        let (_, robot_view) = &shared.image_views()[2];
        let robot = robot_view
            .derive()
            .knobs()
            .expect("the robot derives")
            .clone();
        let alone_system = meta
            .merged_per_kind_max(&system)
            .derive()
            .knobs()
            .unwrap()
            .clone();
        assert_eq!(
            robot.max_cbs, alone_system.max_cbs,
            "it runs what `system` runs"
        );
        let got = shared.derive().knobs().expect("derived").clone();
        let alone_service = meta
            .merged_per_kind_max(&service)
            .derive()
            .knobs()
            .unwrap()
            .clone();
        assert_eq!(got.max_cbs, alone_system.max_cbs.max(alone_service.max_cbs));

        // Negative control: with no frame the robot says nothing about what it
        // runs, so it is sized as able to run everything -- the union, which
        // is larger here than any one image.
        let (blind, _) = meta.shared_runtime_over(&images);
        let blind_cbs = blind.derive().knobs().expect("derived").max_cbs;
        assert!(
            blind_cbs > got.max_cbs,
            "an unframed robot must not be sized smaller than the union ({blind_cbs} vs {})",
            got.max_cbs
        );
    }

    /// Issue 1701 -- an unwired image that STARTS a component nobody describes
    /// still refuses, naming it: filling from the union never invents a row.
    #[test]
    fn an_unwired_image_starting_an_undescribed_component_refuses() {
        let meta = registered(&["talker", "mystery"]);
        let system = image(vec![stated("talker", &["timer"])]);
        let none = ParamDeclarations::Absent;
        let (shared, _) = meta.shared_runtime_over_framed(
            &[
                ("system".into(), Some(system), none.clone()),
                ("robot".into(), None, none),
            ],
            &[None, Some(frame(&["talker", "mystery"]))],
        );
        match shared.derive() {
            Derivation::Refused { reason } => assert!(reason.contains("mystery"), "{reason}"),
            Derivation::Derived(k) => panic!(
                "derived MAX_CBS {} over an undescribed component",
                k.max_cbs
            ),
        }
    }

    /// Issue 1701 -- the non-count fields reduce by their own rule.
    #[test]
    fn the_reducer_ors_local_queryable_and_keeps_an_unknown_monitor_table_unknown() {
        let base = |clients, servers, local, monitors| DerivedEntityKnobs {
            max_cbs: 0,
            heavy_slots: 0,
            entity_total: 0,
            max_subscribers: 0,
            max_publishers: 0,
            max_queryables: 0,
            infra_queryables: 0,
            param_service_nodes: 0,
            lifecycle_machines: 0,
            max_nodes: 0,
            max_liveliness: 0,
            entity_liveliness_tokens: 0,
            local_query_clients: clients,
            local_query_servers: servers,
            local_queryable: local,
            max_cell_entities: 0,
            max_sc: 0,
            max_monitors: monitors,
            max_age_monitors: monitors,
            rx_task_budget: None,
            tl_publishers: nros_sizing_descriptor::Fact::Stated(1),
            tl_slots: 1,
            async_service_clients: nros_sizing_descriptor::Fact::Stated(0),
            per_kind: BTreeMap::new(),
            per_component: Vec::new(),
            class_instances: None,
            compositions: Vec::new(),
        };
        // A client-only image and a server-only image: no image queries its
        // own session, so the feature stays off.
        let k =
            DerivedEntityKnobs::max_over(&[base(1, 0, false, Some(3)), base(0, 1, false, Some(5))]);
        assert!(!k.local_queryable);
        assert_eq!((k.local_query_clients, k.local_query_servers), (1, 1));
        assert_eq!(k.max_monitors, Some(5));
        let k = DerivedEntityKnobs::max_over(&[base(1, 1, true, Some(3)), base(0, 0, false, None)]);
        assert!(k.local_queryable);
        assert_eq!(
            k.max_monitors, None,
            "one image no model saw keeps the crate default"
        );
        let mut refused = base(0, 0, false, Some(0));
        refused.tl_publishers = nros_sizing_descriptor::Fact::Refused("unstated".into());
        let k = DerivedEntityKnobs::max_over(&[base(0, 0, false, Some(0)), refused]);
        assert!(matches!(
            k.tl_publishers,
            nros_sizing_descriptor::Fact::Refused(_)
        ));
    }

    fn declared(node: &str, name: &str) -> ParamDeclarations {
        ParamDeclarations::Declared {
            nodes: vec![node.into()],
            params: vec![DeclaredParam {
                node: node.into(),
                name: name.into(),
                ty: ros_launch_manifest_model::ParamType::Integer,
            }],
        }
    }

    #[test]
    fn parameters_union_when_every_image_declares_and_refuse_on_a_mix() {
        let both = ParamDeclarations::union_over_images(&[
            ("a".into(), declared("/a", "rate")),
            ("b".into(), declared("/b", "gain")),
        ]);
        match both {
            ParamDeclarations::Declared { nodes, params } => {
                assert_eq!(nodes, vec!["/a".to_string(), "/b".to_string()]);
                assert_eq!(params.len(), 2);
            }
            other => panic!("expected the union, got {other:?}"),
        }
        assert!(matches!(
            ParamDeclarations::union_over_images(&[
                ("a".into(), ParamDeclarations::Absent),
                ("b".into(), ParamDeclarations::Absent),
            ]),
            ParamDeclarations::Absent
        ));
        let mix = ParamDeclarations::union_over_images(&[
            ("a".into(), declared("/a", "rate")),
            ("silent".into(), ParamDeclarations::Absent),
        ]);
        match mix {
            ParamDeclarations::Refused { reason } => {
                assert!(reason.contains("silent"), "{reason}")
            }
            other => panic!("a store sized over the images that declared is short: {other:?}"),
        }
        // Issue 1649 -- a refusal names a MODEL PATH's image, never the
        // absolute path: the reason lands in a sizing descriptor, and the
        // portability check refuses the whole runtime file over one.
        let abs = ParamDeclarations::union_over_images(&[
            (
                "/ws/build/nros/models/demo_bringup/system_model.yaml".into(),
                declared("/a", "rate"),
            ),
            (
                "/ws/build/nros/models/demo_bringup/robot_model.yaml".into(),
                ParamDeclarations::Absent,
            ),
        ]);
        match abs {
            ParamDeclarations::Refused { reason } => {
                assert!(reason.contains("demo_bringup/robot_model.yaml"), "{reason}");
                assert!(!reason.contains("/ws/"), "{reason}");
                assert!(!reason.contains("  "), "no runs of spaces: {reason}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// Issue 1694 -- a contract that describes SOME of an image's endpoints refines
/// their sizing and never shrinks a count below what the launched nodes' code
/// creates.
#[cfg(test)]
mod partial_contract_tests {
    use super::*;
    use crate::orchestration::metadata_refresh::ProbeRow;
    use ros_launch_manifest_model::SystemModel;

    /// The stock `examples/workspaces/rust` launch -- talker + listener on
    /// `/chatter` -- with a contract that states ONLY the talker's publisher
    /// rate. `extra_contract` continues the publisher's contract entry.
    fn partial_model(extra_contract: &str) -> SystemModel {
        let y = format!(
            r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /talker:
      {{ scope: system.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }}
    /listener:
      {{ scope: system.launch.xml, pkg: listener_pkg, exec: listener, node_name: listener }}
  topics:
    /chatter:
      type: std_msgs/msg/Int32
      pub: [/talker/chatter]
contracts:
  pub_endpoints:
    /talker/chatter:
      min_rate_hz: 0.5
{extra_contract}"#
        );
        serde_yaml_ng::from_str(&y).expect("model fixture parses")
    }

    fn probe(pkg: &str, exec: &str, rows: Vec<EntityDecl>) -> ProbeRow {
        ProbeRow {
            executor: None,
            executable: Some(exec.into()),
            description_max_len: None,
            parameters: Vec::new(),
            parameters_watched: None,
            entities: ComponentEntities {
                pkg: pkg.into(),
                component: exec.into(),
                class: exec.into(),
                declaration: Declaration::Stated(rows),
            },
        }
    }

    /// Issue 2768 -- the record of declared parameters is kept per launched
    /// node, and only when EVERY launched node has its sidecar: one missing
    /// node and a count over the rest would be a count over part of the image.
    #[test]
    fn the_parameter_record_covers_every_launched_node_or_none() {
        use ros_launch_manifest_model::ParamType;
        let model = partial_model("");
        let mut talker = probe("talker_pkg", "talker", vec![]);
        talker.parameters = vec![("rate_hz".into(), ParamType::Integer)];
        let listener = probe("listener_pkg", "listener", vec![]);

        let both = EntityInventory::recorded_for_launch(&model, &[talker.clone(), listener]);
        let rec = both
            .recorded_params()
            .expect("every launched node has a sidecar");
        assert_eq!(
            rec["/talker"],
            vec![("rate_hz".to_string(), ParamType::Integer)]
        );
        assert!(rec["/listener"].is_empty());

        let one = EntityInventory::recorded_for_launch(&model, &[talker]);
        assert_eq!(one.recorded_params(), None);
    }

    /// Issue 2964 -- an image declares ZERO parameters only when every
    /// launched node's sidecar watched its declarations whole and saw none.
    /// One sidecar that did not say so (an older schema, or a producer that
    /// does not watch) leaves the image unknown, and the default store stands.
    #[test]
    fn an_image_watched_whole_that_declares_nothing_declares_zero() {
        let model = partial_model("");
        let watched = |pkg, exec| {
            let mut r = probe(pkg, exec, vec![]);
            r.parameters_watched = Some(true);
            r
        };
        let both = EntityInventory::recorded_for_launch(
            &model,
            &[
                watched("talker_pkg", "talker"),
                watched("listener_pkg", "listener"),
            ],
        );
        match both.observed_param_declarations(&model) {
            ParamDeclarations::Declared { nodes, params } => {
                assert_eq!(nodes, vec!["/listener".to_string(), "/talker".to_string()]);
                assert!(params.is_empty());
            }
            other => panic!("watched whole and silent is a zero, got {other:?}"),
        }

        // One sidecar that does not state the watch: unknown.
        let mut broken = watched("listener_pkg", "listener");
        broken.parameters_watched = Some(false);
        for listener in [probe("listener_pkg", "listener", vec![]), broken] {
            let part = EntityInventory::recorded_for_launch(
                &model,
                &[watched("talker_pkg", "talker"), listener],
            );
            assert!(part.recorded_params().is_some());
            assert_eq!(
                part.observed_param_declarations(&model),
                ParamDeclarations::Absent
            );
        }

        // A missing sidecar: no record, unknown.
        let one = EntityInventory::recorded_for_launch(&model, &[watched("talker_pkg", "talker")]);
        assert_eq!(
            one.observed_param_declarations(&model),
            ParamDeclarations::Absent
        );
    }

    /// Issue 2964 -- the zero reading changes nothing an image already says:
    /// a recorded declaration, or a contract's `params:`, answers as before.
    #[test]
    fn a_declaration_or_a_contract_answers_as_before_when_watched_whole() {
        use ros_launch_manifest_model::ParamType;
        let model = partial_model("");
        let mut talker = probe("talker_pkg", "talker", vec![]);
        talker.parameters = vec![("rate_hz".into(), ParamType::Integer)];
        talker.parameters_watched = Some(true);
        let mut listener = probe("listener_pkg", "listener", vec![]);
        listener.parameters_watched = Some(true);
        let inv = EntityInventory::recorded_for_launch(&model, &[talker, listener]);
        assert_eq!(
            inv.observed_param_declarations(&model),
            ParamDeclarations::from_model_with(&model, inv.recorded_params()),
        );
        assert_ne!(
            inv.observed_param_declarations(&model),
            ParamDeclarations::Absent
        );
    }

    /// What the probe sidecars of the stock workspace record: the talker's
    /// publisher and 1 Hz timer, the listener's subscription. A probe row's
    /// `name` is its CALLBACK id; the written topic rides in `source_topic`.
    fn stock_sidecars() -> Vec<ProbeRow> {
        let topic = |kind, id: &str| EntityDecl {
            source_topic: Some("/chatter".into()),
            ..EntityDecl::bare(kind, Some("std_msgs/msg/Int32".into()), Some(id.into()))
        };
        vec![
            probe(
                "talker_pkg",
                "talker",
                vec![
                    topic(EntityKind::Publisher, "/chatter"),
                    EntityDecl::bare(EntityKind::Timer, None, Some("on_tick".into())),
                ],
            ),
            probe(
                "listener_pkg",
                "listener",
                vec![topic(EntityKind::Subscription, "on_message")],
            ),
        ]
    }

    fn compose(model: &SystemModel, sidecars: &[ProbeRow]) -> EntityInventory {
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(model.clone()),
        )
        .expect("a contract");
        EntityInventory::recorded_for_launch(model, sidecars).merged_per_kind_max(&contract)
    }

    /// Issue 2650 -- the stock sidecars, each stating the longest parameter
    /// description its probe watched (`None` = a sidecar that did not watch).
    fn sidecars_with_prose(talker: Option<usize>, listener: Option<usize>) -> Vec<ProbeRow> {
        let mut rows = stock_sidecars();
        rows[0].description_max_len = talker;
        rows[1].description_max_len = listener;
        rows
    }

    // Issue 2650.
    /// Every launched node watched: the image's answer is the longest
    /// description any of them set, and a node that set none contributes 0.
    #[test]
    fn a_complete_watch_states_the_longest_description() {
        let m = partial_model("");
        assert_eq!(
            compose(&m, &sidecars_with_prose(Some(0), Some(40))).param_prose(),
            &ParamProse::Watched {
                description_max_len: 40
            }
        );
        assert_eq!(
            compose(&m, &sidecars_with_prose(Some(0), Some(0))).param_prose(),
            &ParamProse::Watched {
                description_max_len: 0
            },
            "watched and saw none is a stated zero, not an unknown"
        );
    }

    // Issue 2650.
    /// One launched node the watch did not cover makes the whole image
    /// unknown, whatever the others saw: the missed node may set the longest.
    #[test]
    fn a_node_the_watch_missed_makes_the_description_unknown() {
        let m = partial_model("");
        let talker_only = vec![sidecars_with_prose(Some(12), Some(12)).remove(0)];
        let ParamProse::Unknown(why) = compose(&m, &talker_only).param_prose().clone() else {
            panic!("a node with no sidecar must not yield a watched answer");
        };
        assert!(why.contains("/listener"), "names the node: {why}");

        let ParamProse::Unknown(why) = compose(&m, &sidecars_with_prose(Some(12), None))
            .param_prose()
            .clone()
        else {
            panic!("a sidecar that did not watch must not yield a watched answer");
        };
        assert!(why.contains("/listener"), "names the node: {why}");
    }

    // Issue 2650.
    /// Across a shared runtime's IMAGES an unprobed image is not the identity:
    /// a probed sibling's answer must not size its descriptions. All unprobed
    /// is never-asked; all watched folds to the longest.
    #[test]
    fn a_shared_runtime_answers_only_when_every_image_was_watched() {
        let with = |prose: ParamProse| {
            let mut inv = EntityInventory::new("img");
            inv.param_prose = prose;
            Some(inv)
        };
        let image = |src: &str, w| (src.to_string(), w, ParamDeclarations::Absent);
        let watched = |n| ParamProse::Watched {
            description_max_len: n,
        };

        assert_eq!(
            shared_runtime_prose(&[image("a", with(watched(10))), image("b", with(watched(30)))]),
            watched(30)
        );
        let ParamProse::Unknown(why) = shared_runtime_prose(&[
            image("a", with(watched(10))),
            image("b", with(ParamProse::NotConsulted)),
        ]) else {
            panic!("an unprobed image beside a probed one must be unknown");
        };
        assert!(why.contains("`b`"), "names the image: {why}");
        assert!(matches!(
            shared_runtime_prose(&[image("a", with(watched(10))), image("b", None)]),
            ParamProse::Unknown(_)
        ));
        assert_eq!(
            shared_runtime_prose(&[image("a", with(ParamProse::NotConsulted)), image("b", None)]),
            ParamProse::NotConsulted,
            "nobody probed: never asked, so the descriptor stays absent"
        );
    }

    // Issue 2650.
    /// A contract alone never consulted the probe, and says so.
    #[test]
    fn a_contract_alone_does_not_answer_for_descriptions() {
        let alone = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(partial_model("")),
        )
        .expect("a contract");
        assert_eq!(alone.param_prose(), &ParamProse::NotConsulted);
    }

    #[test]
    fn a_partial_contract_sizes_at_least_what_the_code_registers() {
        let m = partial_model("");

        // BEFORE (the negative control): the contract alone is what the image
        // was sized from, and it sees one publisher and nothing else.
        let alone = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("a contract");
        let d = alone.derive();
        let k = d.knobs().expect("the contract derives");
        // Beyond the stock `/clock` time source (phase-556 W11's `sim_time`,
        // on by default since W13), which every image reserves.
        assert_eq!(
            (k.max_cbs, k.max_subscribers),
            (CLOCK_SUBSCRIPTIONS, CLOCK_SUBSCRIPTIONS),
            "the contract alone counts only what it names -- the issue-1694 shape"
        );
        // The talker's node, plus the `/diagnostics` reporter's (issue 1676);
        // the listener is not in it.
        let alone_nodes = k.max_nodes;

        // AFTER: one endpoint of two named, and every registered count stands.
        let inv = compose(&m, &stock_sidecars());
        let d = inv.derive();
        let k = d.knobs().expect("the composed image derives");
        assert!(
            k.max_cbs >= 2,
            "the talker's timer and the listener's subscription each claim a slot: {k:?}"
        );
        assert!(k.max_subscribers >= 1, "the listener's subscription: {k:?}");
        assert!(k.max_publishers >= 1, "the talker's publisher: {k:?}");
        assert!(
            k.max_nodes > alone_nodes,
            "the listener's node joins the talker's (and the reporter's): {k:?}"
        );
    }

    #[test]
    fn the_contract_rows_survive_and_win_a_tie() {
        // The contract describes the talker's publisher with a depth; the
        // probe records one publisher too. The count is one, and the row the
        // composition keeps is the contract's -- the one that carries QoS.
        let m = partial_model("      qos: { depth: 3 }\n");
        let inv = compose(&m, &stock_sidecars());
        let talker = inv
            .components()
            .into_iter()
            .find(|c| c.component == "talker")
            .expect("talker row");
        let pubs: Vec<&EntityDecl> = talker
            .declaration
            .entities()
            .iter()
            .filter(|e| e.kind == EntityKind::Publisher)
            .collect();
        assert_eq!(pubs.len(), 1, "a tie is one endpoint, not two");
        assert_eq!(
            pubs[0].depth,
            Some(3),
            "the contract's authored depth survives"
        );
        assert!(
            talker
                .declaration
                .entities()
                .iter()
                .any(|e| e.kind == EntityKind::Timer),
            "the timer the contract never named is appended from the code"
        );
    }

    #[test]
    fn a_launched_node_nobody_describes_refuses_rather_than_counting_zero() {
        // The cmake road's shape since phase-412 retired `ENTITIES`:
        // `nros-metadata.json` names the components and states nothing they
        // create. The contract describes only the talker, and the listener --
        // which the launch tree STARTS -- used to be reclassified
        // `NotLaunched` and count zero.
        let m = partial_model("");
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m.clone()),
        )
        .expect("a contract");
        let mut metadata = EntityInventory::new("nros-metadata.json");
        for c in ["talker", "listener"] {
            metadata.insert(ComponentEntities {
                pkg: format!("{c}_pkg"),
                component: c.into(),
                class: c.into(),
                declaration: Declaration::Absent,
            });
        }
        let merged = metadata.merged_per_kind_max(&contract);
        assert!(
            matches!(merged.derive(), Derivation::Refused { .. }),
            "nothing knows what the listener creates, so the pools keep the crate \
             defaults: {:?}",
            merged.derive()
        );

        // And a component the launch tree does NOT start is still not counted.
        let mut metadata = EntityInventory::new("nros-metadata.json");
        metadata.insert(ComponentEntities {
            pkg: "add_server_pkg".into(),
            component: "add_server".into(),
            class: "add_server".into(),
            declaration: Declaration::Absent,
        });
        let merged = metadata.merged_per_kind_max(&contract);
        assert!(
            merged.derive().knobs().is_some(),
            "an unlaunched component stays NotLaunched: {:?}",
            merged.derive()
        );
    }

    /// A launch tree whose nodes are each `(node name, package, executable)`,
    /// every node with one contracted publisher.
    fn renamed_model(nodes: &[(&str, &str, &str)]) -> SystemModel {
        let mut y = String::from("meta: { version: 1 }\nstructure:\n  nodes:\n");
        for (n, pkg, exec) in nodes {
            y.push_str(&format!(
                "    /{n}:\n      {{ scope: system.launch.xml, pkg: {pkg}, exec: {exec}, \
                 node_name: {n} }}\n"
            ));
        }
        y.push_str("  topics:\n");
        for (n, _, _) in nodes {
            y.push_str(&format!(
                "    /{n}_out:\n      type: std_msgs/msg/Int32\n      pub: [/{n}/out]\n"
            ));
        }
        y.push_str("contracts:\n  pub_endpoints:\n");
        for (n, _, _) in nodes {
            y.push_str(&format!("    /{n}/out:\n      min_rate_hz: 0.5\n"));
        }
        serde_yaml_ng::from_str(&y).expect("model fixture parses")
    }

    fn registered(pkg: &str, component: &str) -> EntityInventory {
        let mut metadata = EntityInventory::new("nros-metadata.json");
        metadata.insert(ComponentEntities {
            pkg: pkg.into(),
            component: component.into(),
            class: component.into(),
            declaration: Declaration::Absent,
        });
        metadata
    }

    #[test]
    fn a_component_named_after_its_executable_pairs_with_its_launch_nodes_contract() {
        // The common upstream shape: the executable is `stop_mode_operator_node`,
        // the code calls `Node("stop_mode_operator")`, and the launch file sets
        // no other name. The component registers under the executable's name and
        // the contract describes the node, so the two meet only through the
        // launch node that runs one as the other.
        let m = renamed_model(&[("stop_mode_operator", "op_pkg", "stop_mode_operator_node")]);
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("a contract");
        let merged = registered("op_pkg", "stop_mode_operator_node").merged_per_kind_max(&contract);
        assert!(
            merged.derive().knobs().is_some(),
            "the contract describes the node this component runs as: {:?}",
            merged.derive()
        );
        // GitHub #7699 -- the row is keyed by the NODE name, the name the
        // priority plan's members and the model use, with the executable in
        // `class`; and the executable's name is no row of its own.
        let row = merged
            .components()
            .into_iter()
            .find(|c| c.component == "stop_mode_operator")
            .expect("the registered row, keyed by its launch node");
        assert_eq!(
            (row.pkg.as_str(), row.class.as_str()),
            ("op_pkg", "stop_mode_operator_node"),
            "the ament package and the executable stay on the row: {row:?}"
        );
        assert!(
            merged
                .components()
                .iter()
                .all(|c| c.component != "stop_mode_operator_node"),
            "the executable's name is no row of its own"
        );
        assert_eq!(
            merged
                .instances_of("op_pkg", "stop_mode_operator_node")
                .len(),
            1,
            "the component's instance is still found by its registered name"
        );
        assert!(
            row.declaration
                .entities()
                .iter()
                .any(|e| e.kind == EntityKind::Publisher),
            "its declaration is the contract's: {row:?}"
        );
        // And `entity_inventory.json` states the launch node beside the row.
        let doc: serde_json::Value =
            serde_json::from_str(&merged.to_json()).expect("the inventory is JSON");
        let rows = doc["components"].as_array().expect("components");
        let json_row = rows
            .iter()
            .find(|r| r["component"] == "stop_mode_operator")
            .expect("the JSON row");
        assert_eq!(
            json_row["launch"],
            serde_json::json!({
                "node": "stop_mode_operator",
                "fqn": "/stop_mode_operator",
                "pkg": "op_pkg",
                "exec": "stop_mode_operator_node",
            }),
            "{json_row}"
        );

        // The package is part of the key: the same executable name in another
        // package is a different component, and stays undescribed.
        let merged =
            registered("other_pkg", "stop_mode_operator_node").merged_per_kind_max(&contract);
        assert!(
            matches!(merged.derive(), Derivation::Refused { .. }),
            "{:?}",
            merged.derive()
        );
    }

    #[test]
    fn a_registered_component_the_launch_tree_does_not_start_takes_no_node_slot() {
        // `examples/workspaces/cpp`'s demo_bringup: the image registers four
        // components and its launch file starts two. The node table holds the
        // nodes the image CREATES, and the two it never starts create none, so
        // the stated node count is the launched two -- what its census reads.
        let m = renamed_model(&[("talker", "talker_pkg", "talker")]);
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("a contract");
        let mut metadata = registered("talker_pkg", "talker");
        metadata.insert(ComponentEntities {
            pkg: "clock_board_pkg".into(),
            component: "clock_board".into(),
            class: "clock_board".into(),
            declaration: Declaration::Absent,
        });
        let merged = metadata.merged_per_kind_max(&contract);
        let d = merged.derive();
        let k = d.knobs().unwrap_or_else(|| panic!("derives: {d:?}"));
        assert_eq!(k.max_nodes, 1, "only the launched talker: {k:?}");
    }

    #[test]
    fn the_launch_pairing_survives_a_composed_contract_side() {
        // Every model road composes the contract with the recorded sidecars
        // first (`floor_by_recorded`), and the configure-time producer then
        // composes the registered components with THAT result. The pairing of
        // a registered executable to its launch node has to reach the second
        // composition too, or a renamed component stays undescribed there.
        let m = renamed_model(&[("stop_mode_operator", "op_pkg", "stop_mode_operator_node")]);
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("a contract");
        let floored = EntityInventory::new("recorded").merged_per_kind_max(&contract);
        let merged = registered("op_pkg", "stop_mode_operator_node").merged_per_kind_max(&floored);
        assert!(
            merged.derive().knobs().is_some(),
            "the composed contract still describes the node this component runs as: {:?}",
            merged.derive()
        );
    }

    /// GitHub #7629 -- one executable launched under two node names is two
    /// INSTANCES of it, not a guess between two rows. The component's
    /// declaration describes the binary, so it applies to both; each node's
    /// contract row describes that node only. Here the two rows disagree (the
    /// same subscription at depth 3 on `left` and 9 on `right`) and each
    /// instance must carry its OWN row's depth, never the other's, while the
    /// declaration's 40 timers count once per instance.
    #[test]
    fn a_component_two_launch_nodes_run_is_one_instance_per_node() {
        let y = r#"
meta: { version: 1 }
structure:
  nodes:
    /left:
      { scope: system.launch.xml, pkg: op_pkg, exec: op_node, node_name: left }
    /right:
      { scope: system.launch.xml, pkg: op_pkg, exec: op_node, node_name: right }
  topics:
    /left_in:
      type: std_msgs/msg/Int32
      sub: [/left/in]
    /right_in:
      type: std_msgs/msg/Int32
      sub: [/right/in]
contracts:
  sub_endpoints:
    /left/in:
      qos: { depth: 3 }
    /right/in:
      qos: { depth: 9 }
"#;
        let m: SystemModel = serde_yaml_ng::from_str(y).expect("model fixture parses");
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(m),
        )
        .expect("a contract");
        let mut metadata = EntityInventory::new("nros-metadata.json");
        metadata.insert(ComponentEntities {
            pkg: "op_pkg".into(),
            component: "op_node".into(),
            class: "op_node".into(),
            declaration: Declaration::Stated(EntityDecl::parse("timer*40").expect("spec parses")),
        });
        let merged = metadata.merged_per_kind_max(&contract);
        let Derivation::Derived(k) = merged.derive() else {
            panic!(
                "two instances of one executable derive: {:?}",
                merged.derive()
            )
        };
        assert_eq!(
            (
                k.per_kind[EntityKind::Timer.tag()],
                k.per_kind[EntityKind::Subscription.tag()]
            ),
            (80, 2),
            "every instance's 40 timers and its own subscription are counted"
        );
        assert!(k.max_cbs >= 82, "and each holds a slot: {}", k.max_cbs);

        let depths = |node: &str| -> Vec<Option<u32>> {
            merged
                .components()
                .into_iter()
                .find(|c| c.component == node)
                .unwrap_or_else(|| panic!("an instance row for `{node}`"))
                .declaration
                .entities()
                .iter()
                .filter(|e| e.kind == EntityKind::Subscription)
                .map(|e| e.depth)
                .collect()
        };
        assert_eq!(depths("left"), vec![Some(3)], "left carries its own row");
        assert_eq!(depths("right"), vec![Some(9)], "right carries its own row");
        assert!(
            merged.components().iter().all(|c| c.component != "op_node"),
            "the executable's name is no instance of its own"
        );
    }

    /// GitHub #7629 -- the executable's TU is compiled once for every
    /// instance, so its declared-QoS table is the union of the instances'
    /// rows, found through `instances_of`. Where the instances agree on a
    /// `(type, topic)` the depth is asserted; where they disagree no single
    /// call site can equal both, so the depth asserts nothing.
    #[test]
    fn one_executables_instances_share_a_table_that_asserts_only_what_they_agree_on() {
        let model = |left: u32, right: u32| -> EntityInventory {
            let y = format!(
                r#"
meta: {{ version: 1 }}
structure:
  nodes:
    /left:
      {{ scope: system.launch.xml, pkg: op_pkg, exec: op_node, node_name: left }}
    /right:
      {{ scope: system.launch.xml, pkg: op_pkg, exec: op_node, node_name: right }}
  topics:
    /in:
      type: std_msgs/msg/Int32
      sub: [/left/in, /right/in]
contracts:
  sub_endpoints:
    /left/in:
      qos: {{ depth: {left} }}
    /right/in:
      qos: {{ depth: {right} }}
"#
            );
            let m: SystemModel = serde_yaml_ng::from_str(&y).expect("model fixture parses");
            let contract = EntityInventory::from_model(
                "contract",
                &nros_orchestration_ir::overlay::LoadedModel::bare(m),
            )
            .expect("a contract");
            let mut metadata = EntityInventory::new("nros-metadata.json");
            metadata.insert(ComponentEntities {
                pkg: "op_pkg".into(),
                component: "op_node".into(),
                class: "op_node".into(),
                declaration: Declaration::Absent,
            });
            let merged = metadata.merged_per_kind_max(&contract);
            let instances = merged.instances_of("op_pkg", "op_node");
            assert_eq!(
                instances
                    .iter()
                    .map(|c| c.component.as_str())
                    .collect::<Vec<_>>(),
                vec!["left", "right"],
                "both instances are found from the executable"
            );
            let mut narrowed = EntityInventory::new("narrowed");
            for c in instances {
                narrowed.insert(c.clone());
            }
            narrowed
        };
        let asserted_depth = |inv: &EntityInventory| -> Option<u32> {
            let DeclaredQosHeaderTable::Resolved { rows, .. } = inv.declared_qos_header_table()
            else {
                panic!("the table resolves")
            };
            rows.iter().find(|r| r.topic == "/in").and_then(|r| r.depth)
        };
        assert_eq!(
            asserted_depth(&model(5, 5)),
            Some(5),
            "agreeing instances assert"
        );
        assert_eq!(
            asserted_depth(&model(3, 9)),
            None,
            "disagreeing instances assert nothing"
        );
    }

    #[test]
    fn a_launched_node_with_no_sidecar_refuses_unless_the_contract_describes_it() {
        // No sidecar for either node: the talker the contract describes would
        // stand on the contract, and the listener nobody describes refuses.
        let m = partial_model("");
        assert!(matches!(
            compose(&m, &[]).derive(),
            Derivation::Refused { .. }
        ));
    }

    /// The stock launch with NO contract at all: two nodes, no topics, no
    /// paths -- the shape of the book's first project after `nros sync`.
    fn contract_less_model() -> nros_orchestration_ir::overlay::LoadedModel {
        let y = r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: system.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
    /listener:
      { scope: system.launch.xml, pkg: listener_pkg, exec: listener, node_name: listener }
"#;
        crate::entity_inventory::bare_without_stock(
            serde_yaml_ng::from_str(y).expect("model fixture parses"),
        )
    }

    /// phase-517 W5 (RFC-0100 Amendment 3) -- a contract-less image whose every
    /// launched node has a fresh probe row is STATED by the probe, and derives.
    #[test]
    fn a_contract_less_image_is_stated_by_its_probe_rows() {
        let m = contract_less_model();
        assert!(
            EntityInventory::from_model("contract", &m).is_none(),
            "the control: no contract is authored"
        );
        let inv = EntityInventory::from_probe("probe", &m, &stock_sidecars())
            .expect("every launched node has a row");
        assert_eq!(inv.stated_by(), StatedBy::Probe);
        let d = inv.derive();
        let k = d.knobs().expect("the probe-stated image derives");
        assert_eq!(
            (k.max_cbs, k.max_subscribers, k.max_publishers),
            (2, 1, 1),
            "the talker's timer + the listener's subscription; one publisher: {k:?}"
        );
        assert!(k.max_nodes >= 2, "both nodes: {k:?}");
    }

    /// GitHub #7699 -- a probe-stated row names its launch node too: an image
    /// with no contract is the common shape, and a consumer joining the
    /// inventory to the priority plan reads `launch` on every road.
    #[test]
    fn a_contract_less_images_rows_state_their_launch_node() {
        let inv = EntityInventory::from_probe("probe", &contract_less_model(), &stock_sidecars())
            .expect("every launched node has a row");
        let json: serde_json::Value = serde_json::from_str(&inv.to_json()).expect("json");
        let rows = json["components"].as_array().expect("rows");
        assert_eq!(rows.len(), 2, "{rows:?}");
        for (node, pkg, exec) in [
            ("talker", "talker_pkg", "talker"),
            ("listener", "listener_pkg", "listener"),
        ] {
            let row = rows
                .iter()
                .find(|r| r["component"] == node)
                .unwrap_or_else(|| panic!("a row keyed {node}: {rows:?}"));
            assert_eq!(
                row["launch"],
                serde_json::json!({
                    "node": node,
                    "fqn": format!("/{node}"),
                    "pkg": pkg,
                    "exec": exec,
                }),
                "{row}"
            );
        }
    }

    /// A launched node with no fresh row (a stale sidecar is dropped before
    /// it reaches here) keeps the whole image unstated: all or nothing.
    #[test]
    fn a_contract_less_image_missing_one_probe_row_stays_unstated() {
        let m = contract_less_model();
        let talker_only: Vec<ProbeRow> = stock_sidecars()
            .into_iter()
            .filter(|r| r.entities.pkg == "talker_pkg")
            .collect();
        assert_eq!(
            EntityInventory::from_probe("probe", &m, &talker_only).unwrap_err(),
            vec!["/listener".to_string()]
        );
        // A model that launches nothing is not described either.
        let empty = nros_orchestration_ir::overlay::LoadedModel::bare(
            serde_yaml_ng::from_str("meta: { version: 1 }\nstructure: { nodes: {} }\n")
                .expect("parses"),
        );
        assert_eq!(
            EntityInventory::from_probe("probe", &empty, &stock_sidecars()).unwrap_err(),
            Vec::<String>::new()
        );
    }

    /// A launch file that RENAMES its node (`exec="ctrl" name="ctrl_node"`)
    /// keys the probe row by node name; the cmake road's metadata row for the
    /// same component is keyed by its register NAME (= `exec`). Composed, the
    /// probe row covers it -- measured on `examples/workspaces/realtime-c`,
    /// whose configure refused "2 of 4 components declare no entities" over
    /// exactly these two rows while the resolve phase derived.
    #[test]
    fn a_probe_row_covers_the_metadata_row_of_a_renamed_node() {
        let m = crate::entity_inventory::bare_without_stock(
            serde_yaml_ng::from_str(
                r#"
meta: { version: 1 }
structure:
  nodes:
    /ctrl_node:
      { scope: system.launch.xml, pkg: ctrl_pkg, exec: ctrl, node_name: ctrl_node }
"#,
            )
            .expect("parses"),
        );
        let probe = EntityInventory::from_probe(
            "probe",
            &m,
            &[probe(
                "ctrl_pkg",
                "ctrl",
                vec![
                    EntityDecl::bare(
                        EntityKind::Publisher,
                        Some("std_msgs/msg/Int32".into()),
                        Some("/ctrl".into()),
                    ),
                    EntityDecl::bare(EntityKind::Timer, None, Some("on_tick".into())),
                ],
            )],
        )
        .expect("the one launched node is described");
        let mut metadata = EntityInventory::new("nros-metadata.json");
        metadata.insert(ComponentEntities {
            pkg: "ctrl_pkg".into(),
            component: "ctrl".into(),
            class: "ctrl_pkg::Ctrl".into(),
            declaration: Declaration::Absent,
        });
        let composed = metadata.merged_per_kind_max(&probe);
        let d = composed.derive();
        let k = d.knobs().unwrap_or_else(|| panic!("derives: {d:?}"));
        assert_eq!((k.max_cbs, k.max_publishers), (1, 1), "{k:?}");

        // The cover is the PROBE side's alone: the same metadata row against a
        // contract that describes only the renamed node still refuses, as it
        // did before (that road is issue 1694's, unchanged here).
        // The probe side now records its launch nodes (GitHub #7699), and a
        // launch node pairs the rows by itself (GitHub #7629); clearing them
        // keeps this control about the cover rule alone.
        let mut contract_side = probe.clone();
        contract_side.set_stated_by(StatedBy::Contract);
        contract_side.node_launch.clear();
        assert!(matches!(
            metadata.merged_per_kind_max(&contract_side).derive(),
            Derivation::Refused { .. }
        ));
    }

    /// Issue 2076 -- `examples/workspaces/bridge-cyclonedds`'s shape: one
    /// talker launched, and a `[[bridge]]` that forwards every declared topic.
    fn bridge_model(topics: Vec<String>) -> nros_orchestration_ir::overlay::LoadedModel {
        nros_orchestration_ir::overlay::LoadedModel {
            model: serde_yaml_ng::from_str(
                r#"
meta: { version: 1 }
structure:
  nodes:
    /talker:
      { scope: system.launch.xml, pkg: talker_pkg, exec: talker, node_name: talker }
"#,
            )
            .expect("parses"),
            overlay: nros_orchestration_ir::overlay::Overlay {
                bridges: vec![nros_orchestration_ir::overlay::OverlayBridge {
                    name: "gw".into(),
                    topics,
                    bidirectional: false,
                    rmws: vec!["zenoh".into(), "cyclonedds".into()],
                }],
                ..Default::default()
            },
            image: None,
        }
    }

    fn talker_only() -> Vec<ProbeRow> {
        stock_sidecars()
            .into_iter()
            .filter(|r| r.entities.pkg == "talker_pkg")
            .collect()
    }

    /// The bridge's runtime config, as `nros sync` writes it for that
    /// workspace: two sessions, and `/chatter` + `/header` forwarded s0 -> s1.
    const BRIDGE_RUNTIME: &str = r#"
[[node]]
name = "s0"
rmw = "zenoh"
domain_id = 0

[[node]]
name = "s1"
rmw = "cyclonedds"
domain_id = 5

[[bridge]]
type = "std_msgs::msg::dds_::Int32_"
from = { node = "s0", topic = "/chatter" }
to = { node = "s1", topic = "/chatter" }
ros_type = "std_msgs/msg/Int32"

[[bridge]]
type = "std_msgs::msg::dds_::Header_"
from = { node = "s0", topic = "/header" }
to = { node = "s1", topic = "/header" }
"#;

    /// The bridge's nodes and endpoints, read from the runtime's own config,
    /// are in the derived pools; without them the image booted `NodeTableFull`
    /// (the derivation said `max_nodes 1`). A subscription the bridge creates
    /// for a topic NO component of the image names (`/header`) is counted too,
    /// which is why the rows cannot come from the image's own declarations.
    #[test]
    fn a_bridge_images_derived_pools_include_the_bridge() {
        let model = bridge_model(vec![]);
        let inv = EntityInventory::from_probe("probe", &model, &talker_only()).expect("described");
        assert_eq!(inv.bridges().len(), 1, "the frame carries the bridge");
        let rt = BridgeRuntime::parse(BRIDGE_RUNTIME).expect("parses");
        assert_eq!(
            rt.links[1].ros_type.as_deref(),
            Some("std_msgs/msg/Header"),
            "the type read off the mangled name"
        );

        let expanded = inv.with_bridge_rows(Some(&rt));
        assert!(expanded.bridges().is_empty());
        let k = expanded.derive().knobs().expect("derives").clone();
        assert_eq!(k.max_nodes, 3, "talker + s0 + s1: {k:?}");
        assert_eq!(
            k.max_subscribers,
            2 + CLOCK_SUBSCRIPTIONS,
            "/chatter + /header on s0, and the stock `/clock`: {k:?}"
        );
        assert!(k.max_publishers >= 3, "talker's + two on s1: {k:?}");
        assert!(
            k.max_cbs >= 3,
            "talker's timer + the bridge's two subs: {k:?}"
        );

        // The control: the same image without the bridge sizes for the talker.
        let mut bare = inv.clone();
        bare.bridges.clear();
        let b = bare.derive().knobs().expect("derives").clone();
        assert_eq!(
            (b.max_nodes, b.max_subscribers),
            (1, CLOCK_SUBSCRIPTIONS),
            "{b:?}"
        );
    }

    /// No runtime config: a bridge that names its topics is charged an upper
    /// bound; one that forwards everything cannot be bounded here and refuses,
    /// so the configured pools stand -- never a count short of the bridge.
    #[test]
    fn a_bridge_without_its_runtime_config_is_bounded_or_refused() {
        let named = EntityInventory::from_probe(
            "probe",
            &bridge_model(vec!["/chatter".into()]),
            &talker_only(),
        )
        .expect("described");
        let k = named.derive().knobs().expect("bounded").clone();
        assert_eq!(k.max_nodes, 3, "{k:?}");
        // `/chatter`, and the stock `/clock`.
        assert_eq!(k.max_subscribers, 1 + CLOCK_SUBSCRIPTIONS, "{k:?}");
        assert_eq!(
            named.with_bridge_rows(None).derive().knobs(),
            Some(&k),
            "expanding first counts the same, once"
        );

        let all = EntityInventory::from_probe("probe", &bridge_model(vec![]), &talker_only())
            .expect("described");
        match all.derive() {
            Derivation::Refused { reason } => {
                assert!(
                    reason.contains("gw") && !reason.contains("2076"),
                    "{reason}"
                )
            }
            d => panic!("a forward-all bridge with no runtime config must refuse: {d:?}"),
        }
    }

    /// A contract anywhere in a composition makes it a contract's: the probe
    /// provenance never survives a fold with one, and the contract arm keeps
    /// flooring exactly as issue 1694 left it.
    #[test]
    fn a_contract_still_wins_over_probe_provenance() {
        let composed = compose(&partial_model(""), &stock_sidecars());
        assert_eq!(composed.stated_by(), StatedBy::Contract);
        let probe = EntityInventory::from_probe("probe", &contract_less_model(), &stock_sidecars())
            .expect("rows");
        let contract = EntityInventory::from_model(
            "contract",
            &nros_orchestration_ir::overlay::LoadedModel::bare(partial_model("")),
        )
        .expect("a contract");
        assert_eq!(
            probe.merged_per_kind_max(&contract).stated_by(),
            StatedBy::Contract
        );
        assert_eq!(
            EntityInventory::new("metadata")
                .merged_per_kind_max(&probe)
                .stated_by(),
            StatedBy::Probe,
            "a metadata inventory folding in a probe-stated one stays the probe's"
        );
    }
}

#[cfg(test)]
mod declaration_disagreement_tests {
    use super::*;

    fn decls(specs: &[&str]) -> Vec<EntityDecl> {
        specs
            .iter()
            .flat_map(|s| EntityDecl::parse(s).unwrap())
            .collect()
    }

    fn probed(name: &str, specs: &[&str]) -> EntityInventory {
        let mut inv = EntityInventory::new("probe");
        let d = decls(specs);
        inv.insert(ComponentEntities {
            pkg: "demo".into(),
            component: name.into(),
            class: format!("demo::{name}"),
            declaration: if d.is_empty() {
                Declaration::None
            } else {
                Declaration::Stated(d)
            },
        });
        inv
    }

    #[test]
    fn an_agreeing_declaration_is_accepted() {
        let inv = probed(
            "talker",
            &["publisher:std_msgs/msg/String:/chatter", "timer"],
        );
        let d = vec![(
            "talker".to_string(),
            decls(&["timer", "publisher:std_msgs/msg/String:/chatter"]),
        )];
        assert!(declaration_disagreements(&d, &inv).is_empty());
    }

    #[test]
    fn a_disagreeing_declaration_names_both_counts() {
        let inv = probed(
            "talker",
            &["publisher:std_msgs/msg/String:/chatter", "timer"],
        );
        let d = vec![("talker".to_string(), decls(&["timer"]))];
        let got = declaration_disagreements(&d, &inv);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].contains("declares timer x1")
                && got[0].contains("recorded publisher x1, timer x1"),
            "{got:?}"
        );
    }

    /// GitHub #6745 -- the census records each node's `/rosout` writer, which
    /// the runtime creates. A declaration of the code's own entities agrees
    /// without it, and a disagreement names the code's counts alone.
    #[test]
    fn a_runtime_created_row_is_not_compared_with_the_declaration() {
        let mut d = decls(&["publisher:std_msgs/msg/String:/chatter", "timer"]);
        let mut rosout = EntityDecl::parse("publisher:rcl_interfaces/msg/Log:/rosout")
            .unwrap()
            .remove(0);
        rosout.probe = Some(ProbeFacts {
            language: None,
            qos: None,
            runtime_created: true,
            reply_callback: false,
        });
        d.push(rosout);
        let mut inv = EntityInventory::new("probe");
        inv.insert(ComponentEntities {
            pkg: "demo".into(),
            component: "talker".into(),
            class: "demo::talker".into(),
            declaration: Declaration::Stated(d),
        });
        let agree = vec![(
            "talker".to_string(),
            decls(&["publisher:std_msgs/msg/String:/chatter", "timer"]),
        )];
        assert!(declaration_disagreements(&agree, &inv).is_empty());
        let disagree = vec![("talker".to_string(), decls(&["timer"]))];
        let got = declaration_disagreements(&disagree, &inv);
        assert!(
            got.len() == 1 && got[0].contains("recorded publisher x1, timer x1"),
            "{got:?}"
        );
    }

    #[test]
    fn a_declared_component_the_probe_never_saw_disagrees() {
        let inv = probed("talker", &["timer"]);
        let d = vec![("listener".to_string(), decls(&["subscription"]))];
        let got = declaration_disagreements(&d, &inv);
        assert!(
            got[0].contains("`listener`") && got[0].contains("no component"),
            "{got:?}"
        );
    }

    #[test]
    fn the_class_name_joins_too_and_an_undeclared_probe_row_is_not_compared() {
        let mut inv = probed("talker", &["timer"]);
        inv.insert(ComponentEntities {
            pkg: "demo".into(),
            component: "extra".into(),
            class: "demo::Extra".into(),
            declaration: Declaration::Stated(decls(&["publisher"])),
        });
        let d = vec![("demo::talker".to_string(), decls(&["timer"]))];
        assert!(declaration_disagreements(&d, &inv).is_empty());
    }
}
