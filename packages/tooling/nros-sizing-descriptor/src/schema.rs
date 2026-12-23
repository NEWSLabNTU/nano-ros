//! The descriptor's typed shape — RFC-0100 D4.
//!
//! # How per-field status is spelled on the wire
//!
//! A section holds its values as ordinary TOML keys and its refusals in one
//! sub-table beside them:
//!
//! ```toml
//! [[endpoint]]
//! kind = "subscription"
//! type = "sensor_msgs/msg/Image"
//! topic = "/image"
//! history = "keep_all"
//! wire_bound_bytes = 1170
//!
//! [endpoint.refused]
//! depth = "history = keep_all on subscription /image: a KEEP_ALL queue has no static bound"
//! storage_bytes = "depends on `depth`, which is refused above"
//! ```
//!
//! So the common case — a fully derived image — reads exactly like the D4 sketch
//! and costs nothing, while a refusal carries its prose to the consumer that
//! needs it instead of to a build log nobody kept.
//!
//! Three rules make the encoding safe, and all three are enforced at PARSE:
//!
//! * a key in both the value slot and `refused` is a CONTRADICTION and an
//!   error. It is exactly the shape that reads as derived and is not;
//! * a `refused` key naming a field the section does not have is an error. A
//!   refusal nobody can read is worse than no refusal — the consumer defaults
//!   silently and the producer believes it warned;
//! * an unknown key anywhere is an error (`deny_unknown_fields`), so a field
//!   added by a newer writer is a loud refusal to read rather than a number
//!   silently missing.
//!
//! # What is a fact and what is identity
//!
//! `kind`, `type` and `topic` are the join key every consumer of the entity and
//! bound inventories already uses (`DeclaredDepth`, `DeclaredQosPolicies`, both
//! sorted by `(kind, type_name, topic)`). They are REQUIRED: a row without them
//! is not an endpoint that refused something, it is a row nothing can join, and
//! the inventories that produce these rows carry all three unconditionally.
//! Everything else is a [`Fact`].

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::{
    fact::Fact,
    vocabulary::{
        Basis, CapacityNeed, Created, Durability, EndpointKind, EntrySource, History,
        InfraFamilies, Liveliness, ParamStore, RegistrationPath, Reliability, Status,
    },
};

/// Resolve one field to its [`Fact`]: refused beats absent, and a value that is
/// present is stated.
///
/// The contradiction (present AND refused) cannot reach here — [`validate`]
/// rejects it at parse — so this is a total function over the states that exist.
fn fact<T: Clone>(value: &Option<T>, key: &str, refused: &BTreeMap<String, String>) -> Fact<T> {
    match (value, refused.get(key)) {
        (Some(v), None) => Fact::Stated(v.clone()),
        (None, Some(r)) => Fact::Refused(r.clone()),
        (None, None) => Fact::Absent,
        // Unreachable after `validate`; spelled as a refusal rather than a
        // panic so a hand-edited file cannot take a build script down.
        (Some(_), Some(r)) => Fact::Refused(r.clone()),
    }
}

/// Reject a `refused` table naming something this section does not have.
fn known_refusals(
    section: &str,
    refused: &BTreeMap<String, String>,
    fields: &[&str],
    present: &[(&str, bool)],
) -> Result<(), String> {
    for key in refused.keys() {
        if !fields.contains(&key.as_str()) {
            return Err(format!(
                "[{section}] refuses `{key}`, which is not a field of this section \
                 -- expected one of: {}",
                fields.join(", ")
            ));
        }
    }
    for (key, is_present) in present {
        if *is_present && refused.contains_key(*key) {
            return Err(format!(
                // RFC-0100 D6
                "[{section}] both states and refuses `{key}` -- a field that carries a \
                 value and a refusal reads as derived to every consumer that checks \
                 only one of them"
            ));
        }
    }
    Ok(())
}

/// A TOML basic string, escaped exactly as the writer escapes every other
/// string it emits.
///
/// The vocabulary tags need none of this — they are closed sets of bare words —
/// but a `service_shape` token and a [`CapacityNeed`]'s node and parameter names
/// are producer-supplied text, and an unescaped quote in one would not break the
/// file: it would produce a DIFFERENT file that still parses, which is the
/// failure mode `escape` exists for.
fn quoted(s: &str) -> String {
    format!("\"{}\"", crate::render::escape(s))
}

/// `[meta]` — what this descriptor is and how far it got.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    /// The entry this descriptor describes — the file's own stem, restated
    /// inside it so a copied file still says what it is about.
    pub entry: String,
    /// A SUMMARY of the per-field statuses. Never a substitute for reading the
    /// field a consumer needs.
    pub status: Status,
    /// What the numbers describe. D6 forbids widening it silently.
    pub basis: Basis,
    /// RFC-0100 D12 (issue 1649) — the entries this descriptor was COMPOSED
    /// over, when it sizes a RUNTIME shared by several of them.
    ///
    /// Empty for an entry's own descriptor, which is every descriptor where
    /// entries and runtime builds are 1:1. Non-empty only for the one
    /// descriptor a multi-entry cmake configure names to cargo: there
    /// [`Self::entry`] names the runtime and this list says which images it
    /// is the envelope of — the reason `[meta] entry` exists at all ("a copied
    /// file still says what it is about"), held for a file that is about
    /// several.
    #[serde(default)]
    composed_entries: Vec<String>,
    undeclared_endpoints: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Meta {
    pub(crate) const FIELDS: &'static [&'static str] = &["undeclared_endpoints"];

    /// Endpoints that could carry a per-endpoint fact and stated none.
    ///
    /// The load-bearing number, for the reason `DeclaredDepths::undeclared` is:
    /// `endpoints = []` and `endpoints = [...]` with `undeclared_endpoints = 4`
    /// are different facts, and a consumer that attributes per endpoint must
    /// refuse on both while one that counts must refuse on neither. **Absence is
    /// not zero**, which is why this is a [`Fact`] and not a `usize` that
    /// defaults: an inventory that could not compose knows nothing about how
    /// many endpoints stayed silent, and reporting 0 there would read as "every
    /// endpoint declared".
    pub fn undeclared_endpoints(&self) -> Fact<usize> {
        fact(
            &self.undeclared_endpoints,
            "undeclared_endpoints",
            &self.refused,
        )
    }

    pub fn set_undeclared_endpoints(&mut self, v: Option<usize>) -> &mut Self {
        self.undeclared_endpoints = v;
        self
    }

    /// RFC-0100 D12 — the entries a RUNTIME descriptor composed; empty for an
    /// entry's own. Identity, not a fact: it is never refused.
    pub fn composed_entries(&self) -> &[String] {
        &self.composed_entries
    }

    /// Record the entries this descriptor composed, sorted and de-duplicated so
    /// the artifact is byte-stable whatever order a configure declared them in.
    pub fn set_composed_entries(&mut self, mut entries: Vec<String>) -> &mut Self {
        entries.sort();
        entries.dedup();
        self.composed_entries = entries;
        self
    }

    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [meta] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        match field {
            "undeclared_endpoints" => self.undeclared_endpoints.map(|v| v.to_string()),
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "meta",
            &self.refused,
            Self::FIELDS,
            &[("undeclared_endpoints", self.undeclared_endpoints.is_some())],
        )
    }
}

/// `[target]` — the board's facts, never the host's.
///
/// RFC-0100 D1 and the reason this section exists at all:
///
/// > Target facts are separate because **build scripts run for the host**
/// > (phase-118-E), so `DEP_NROS_NODE_*` carry host sizes on a cross build.
/// > Storage capacity is the target-ABI-dependent size; it cannot be inferred
/// > where it is computed today.
///
/// The live instance of that: `nros-node/build.rs` prices an `SpscRing`'s
/// per-slot length array at a hard `RING_LEN_BYTES = 8`, whose own comment says
/// *"taken at its 64-bit width. A 32-bit target spends 4, so this over-states
/// there"*. The over-statement is deliberate and safe; it is also a number the
/// board knows exactly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pointer_bytes: Option<usize>,
    max_align: Option<usize>,
    heap_budget_bytes: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Target {
    pub(crate) const FIELDS: &'static [&'static str] =
        &["pointer_bytes", "max_align", "heap_budget_bytes"];

    /// `size_of::<usize>()` on the TARGET.
    pub fn pointer_bytes(&self) -> Fact<usize> {
        fact(&self.pointer_bytes, "pointer_bytes", &self.refused)
    }

    /// The largest fundamental alignment a pool on this target must satisfy.
    pub fn max_align(&self) -> Fact<usize> {
        fact(&self.max_align, "max_align", &self.refused)
    }

    /// The heap this image is configured with — D11's Cyclone budget, and the
    /// number an image asserts at boot.
    pub fn heap_budget_bytes(&self) -> Fact<usize> {
        fact(&self.heap_budget_bytes, "heap_budget_bytes", &self.refused)
    }

    /// Build one. `None` on a field the caller could not answer leaves it
    /// ABSENT; use [`Self::refuse`] to say why instead.
    pub fn new(
        pointer_bytes: Option<usize>,
        max_align: Option<usize>,
        heap_budget_bytes: Option<usize>,
    ) -> Self {
        Self {
            pointer_bytes,
            max_align,
            heap_budget_bytes,
            refused: BTreeMap::new(),
        }
    }

    /// Record that `field` could not be derived, and why.
    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [target] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        match field {
            "pointer_bytes" => self.pointer_bytes.map(|v| v.to_string()),
            "max_align" => self.max_align.map(|v| v.to_string()),
            "heap_budget_bytes" => self.heap_budget_bytes.map(|v| v.to_string()),
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "target",
            &self.refused,
            Self::FIELDS,
            &[
                ("pointer_bytes", self.pointer_bytes.is_some()),
                ("max_align", self.max_align.is_some()),
                ("heap_budget_bytes", self.heap_budget_bytes.is_some()),
            ],
        )
    }
}

/// `[[endpoint]]` — one endpoint, keyed the way both inventories key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub kind: EndpointKind,
    /// ROS `pkg/msg/Name` — the spelling the bound inventory prices and the
    /// entity inventory declares, so the two join with no second convention.
    #[serde(rename = "type")]
    pub type_name: String,
    /// Topic, service or action name.
    pub topic: String,
    history: Option<History>,
    depth: Option<u32>,
    reliability: Option<Reliability>,
    durability: Option<Durability>,
    registration_path: Option<RegistrationPath>,
    storage_bytes: Option<usize>,
    wire_bound_bytes: Option<usize>,
    reply_bound_bytes: Option<usize>,
    arrival_rate_mhz: Option<u32>,
    companion_frame_bytes: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Endpoint {
    pub(crate) const FIELDS: &'static [&'static str] = &[
        "history",
        "depth",
        "reliability",
        "durability",
        "registration_path",
        "storage_bytes",
        "wire_bound_bytes",
        "reply_bound_bytes",
        "arrival_rate_mhz",
        "companion_frame_bytes",
    ];

    /// A row that states nothing but its identity.
    pub fn new(kind: EndpointKind, type_name: impl Into<String>, topic: impl Into<String>) -> Self {
        Self {
            kind,
            type_name: type_name.into(),
            topic: topic.into(),
            history: None,
            depth: None,
            reliability: None,
            durability: None,
            registration_path: None,
            storage_bytes: None,
            wire_bound_bytes: None,
            reply_bound_bytes: None,
            arrival_rate_mhz: None,
            companion_frame_bytes: None,
            refused: BTreeMap::new(),
        }
    }

    pub fn history(&self) -> Fact<History> {
        fact(&self.history, "history", &self.refused)
    }

    /// The QoS history depth. **Refused, never defaulted, on `keep_all`.**
    pub fn depth(&self) -> Fact<u32> {
        fact(&self.depth, "depth", &self.refused)
    }

    pub fn reliability(&self) -> Fact<Reliability> {
        fact(&self.reliability, "reliability", &self.refused)
    }

    pub fn durability(&self) -> Fact<Durability> {
        fact(&self.durability, "durability", &self.refused)
    }

    /// Which of issue 1319's registration paths this endpoint takes — three
    /// since phase-456 W8.
    pub fn registration_path(&self) -> Fact<RegistrationPath> {
        fact(&self.registration_path, "registration_path", &self.refused)
    }

    /// **Issue 1319's table, applied to this row** — the bytes ONE receive slot
    /// actually claims at registration.
    ///
    /// [`storage_bytes`](Self::storage_bytes) is the whole region priced at the
    /// TYPE'S bound, which is the right number for two of the three registration
    /// paths and 1,848 bytes per subscription too small for the third. This
    /// is the per-slot half, and it is the half that turns on the path:
    ///
    /// | path | slot |
    /// | --- | --- |
    /// | `in_place` | the type's own bound — an over-statement (issue 1340) |
    /// | `typed_bound` | the type's own `_RX` / `min(framed(bound), RX_BUF)` |
    /// | `unbounded` | `closure_buffer_bytes` |
    ///
    /// `closure_buffer_bytes` is the consumer's `RX_BUF` — `DEFAULT_RX_BUF_SIZE`
    /// in the executor, `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES` on the wire. It is not a
    /// descriptor fact and cannot be: it is derived over the whole LINK CLOSURE
    /// by the lane that builds the image, and a type this image only publishes
    /// still has to fit it. So the caller supplies it.
    ///
    /// `unpriced_type_fallback` stands in for a row whose `wire_bound_bytes` the
    /// producer could not state — the image-wide subscribed class, which is an
    /// upper bound over every type this image subscribes to and therefore over
    /// this one. **Absence is not zero**, at either level.
    ///
    /// # Why a refused path yields no number
    ///
    /// The two `closure_buffer_bytes` rows are an UNDER-size, which is the
    /// direction that ships `NodeError::BufferTooSmall` at a registration the
    /// arena oracle passed. A reader that guessed here would guess in that
    /// direction half the time, so this refuses and hands the refusal's prose to
    /// the caller — which then picks the safe direction LOUDLY, the way
    /// [`Fact::or_report`] is written for.
    ///
    /// `Fact::Absent` for any kind that receives no topic sample: a publisher
    /// serializes into a per-call transmit buffer and claims no slot at all, so
    /// there is nothing here to refuse.
    pub fn claimed_slot_bytes(
        &self,
        closure_buffer_bytes: usize,
        unpriced_type_fallback: usize,
    ) -> Fact<usize> {
        if !self.kind.receives_topic_sample() {
            return Fact::Absent;
        }
        match self.registration_path() {
            Fact::Stated(p) if p.claims_closure_buffer() => Fact::Stated(closure_buffer_bytes),
            Fact::Stated(_) => Fact::Stated(
                self.wire_bound_bytes()
                    .get()
                    .unwrap_or(unpriced_type_fallback),
            ),
            Fact::Refused(r) => Fact::Refused(r),
            Fact::Absent => Fact::Absent,
        }
    }

    /// Does this row's registration claim NO receive region at all?
    ///
    /// **phase-457 W3, taking issue 1340's saving.** The `in_place` row means the
    /// backend hands the sample to the callback out of its own ring:
    /// `Executor::open_subscription` tests the capability BEFORE it computes a
    /// slot size and returns through an entry with no trailing region, so the
    /// registration claims the entry struct and nothing else — measured at 672
    /// bytes on `contract-monitor-sub` against a 9,768-byte budgeted region.
    ///
    /// So a caller that sums receive regions asks THIS first, and only then
    /// [`claimed_slot_bytes`](Self::claimed_slot_bytes). The two are not
    /// redundant: the slot size is what a region WOULD cost, and this says
    /// whether one is allocated.
    ///
    /// `true` only for a STATED `in_place`, which since W3 requires a per-endpoint
    /// OBSERVATION of the registration — a refused or absent path is `false`, so
    /// the region is budgeted. That asymmetry is the whole safety argument: this
    /// is the one predicate here whose `true` REMOVES bytes, and it is reachable
    /// only from a fact somebody measured.
    pub fn claims_no_receive_region(&self) -> bool {
        self.kind.receives_topic_sample()
            && matches!(
                self.registration_path(),
                Fact::Stated(RegistrationPath::InPlace)
            )
    }

    /// Can this row's registration claim the CLOSURE buffer?
    ///
    /// `true` for the two paths that do — and for a path this row does not
    /// state, because "I cannot tell" and "it does" call for the same price.
    /// The asymmetry is issue 1319's: over-stating a slot costs bytes, and
    /// under-stating one costs the registration.
    ///
    /// `false` for a kind that claims no slot.
    pub fn may_claim_closure_buffer(&self) -> bool {
        self.kind.receives_topic_sample()
            && match self.registration_path() {
                Fact::Stated(p) => p.claims_closure_buffer(),
                Fact::Refused(_) | Fact::Absent => true,
            }
    }

    /// Bytes this endpoint's receive region claims in the executor arena.
    ///
    /// Target-ABI-dependent, so it is refused whenever `[target]` is — D6's
    /// fifth trigger, and the one that keeps a host build script from answering
    /// a cross build's question.
    pub fn storage_bytes(&self) -> Fact<usize> {
        fact(&self.storage_bytes, "storage_bytes", &self.refused)
    }

    /// The type's transport-framed serialized-size bound.
    pub fn wire_bound_bytes(&self) -> Fact<usize> {
        fact(&self.wire_bound_bytes, "wire_bound_bytes", &self.refused)
    }

    /// Issue 1808 -- the largest REPLY a client row receives, framed like
    /// [`wire_bound_bytes`](Self::wire_bound_bytes).
    ///
    /// A client's `wire_bound_bytes` prices what it SENDS (its `_Request`, the
    /// join a server row shares), so it bounds nothing a client's reply slot
    /// holds. This is the other half: `pkg/srv/Name_Response` for a service
    /// client, and the largest of the three responses (SendGoal, CancelGoal,
    /// GetResult) for an action client. `Fact::Absent` on every other kind,
    /// which receives no reply.
    ///
    /// ADDITIVE, like `[params]` (issue 1408): a file written before it has no
    /// such key and reads `Absent`, which is the true answer, so the schema
    /// version did not move.
    pub fn reply_bound_bytes(&self) -> Fact<usize> {
        fact(&self.reply_bound_bytes, "reply_bound_bytes", &self.refused)
    }

    /// phase-519 W3b (RFC-0074) -- the subscription's declared arrival rate,
    /// in millihertz (`rate_hz x 1000`, rounded), from the contract's
    /// `sub.<endpoint>.ingress.rate_hz`. `Fact::Absent` where nobody declared
    /// one, which is every endpoint that is not a subscription.
    ///
    /// The registration hands it to the backend in
    /// `rmw_subscription_options_t::arrival_rate_mhz`; the XRCE backend paces
    /// its data request from it. ADDITIVE, like `reply_bound_bytes`: a file
    /// written before it has no such key and reads `Absent`, which is the true
    /// answer, so the schema version did not move.
    pub fn arrival_rate_mhz(&self) -> Fact<u32> {
        fact(&self.arrival_rate_mhz, "arrival_rate_mhz", &self.refused)
    }

    /// The wire bound of one E2E companion frame of this PUBLISHER's topic,
    /// when the topic is carried as companion frames: the backend then opens
    /// a second publisher, with this row's QoS, on the companion topic, and
    /// sends every sample there as a frame of this many bytes at most.
    /// `Fact::Absent` for every endpoint that sends no companion frames; a
    /// refusal still marks a companion publisher, whose frame size nothing
    /// could bound.
    ///
    /// ADDITIVE, like `reply_bound_bytes`: a file written before it has no
    /// such key and reads `Absent`, the true answer for every image that
    /// could not yet carry a companion topic, so the schema version did not
    /// move.
    // GitHub #7603 follow-up.
    pub fn companion_frame_bytes(&self) -> Fact<usize> {
        fact(
            &self.companion_frame_bytes,
            "companion_frame_bytes",
            &self.refused,
        )
    }

    /// Whether the backend opens a companion publisher beside this one (see
    /// [`companion_frame_bytes`](Self::companion_frame_bytes)): stated or
    /// refused, never absent.
    pub fn opens_companion_publisher(&self) -> bool {
        self.kind == EndpointKind::Publisher
            && !matches!(self.companion_frame_bytes(), Fact::Absent)
    }

    /// Builder setters. Each takes `Option` so a caller that has no answer
    /// leaves the field absent by writing what it actually knows.
    pub fn set_history(&mut self, v: Option<History>) -> &mut Self {
        self.history = v;
        self
    }
    pub fn set_depth(&mut self, v: Option<u32>) -> &mut Self {
        self.depth = v;
        self
    }
    pub fn set_reliability(&mut self, v: Option<Reliability>) -> &mut Self {
        self.reliability = v;
        self
    }
    pub fn set_durability(&mut self, v: Option<Durability>) -> &mut Self {
        self.durability = v;
        self
    }
    pub fn set_registration_path(&mut self, v: Option<RegistrationPath>) -> &mut Self {
        self.registration_path = v;
        self
    }
    pub fn set_storage_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.storage_bytes = v;
        self
    }
    pub fn set_wire_bound_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.wire_bound_bytes = v;
        self
    }
    pub fn set_reply_bound_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.reply_bound_bytes = v;
        self
    }
    pub fn set_arrival_rate_mhz(&mut self, v: Option<u32>) -> &mut Self {
        self.arrival_rate_mhz = v;
        self
    }
    pub fn set_companion_frame_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.companion_frame_bytes = v;
        self
    }

    /// Record that `field` could not be derived, and why.
    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [[endpoint]] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "history" => format!("\"{}\"", self.history?.tag()),
            "depth" => self.depth?.to_string(),
            "reliability" => format!("\"{}\"", self.reliability?.tag()),
            "durability" => format!("\"{}\"", self.durability?.tag()),
            "registration_path" => format!("\"{}\"", self.registration_path?.tag()),
            "storage_bytes" => self.storage_bytes?.to_string(),
            "wire_bound_bytes" => self.wire_bound_bytes?.to_string(),
            "reply_bound_bytes" => self.reply_bound_bytes?.to_string(),
            "arrival_rate_mhz" => self.arrival_rate_mhz?.to_string(),
            "companion_frame_bytes" => self.companion_frame_bytes?.to_string(),
            _ => return None,
        })
    }

    fn validate(&self) -> Result<(), String> {
        let section = format!("endpoint {} {}", self.kind.tag(), self.topic);
        known_refusals(
            &section,
            &self.refused,
            Self::FIELDS,
            &[
                ("history", self.history.is_some()),
                ("depth", self.depth.is_some()),
                ("reliability", self.reliability.is_some()),
                ("durability", self.durability.is_some()),
                ("registration_path", self.registration_path.is_some()),
                ("storage_bytes", self.storage_bytes.is_some()),
                ("wire_bound_bytes", self.wire_bound_bytes.is_some()),
                ("reply_bound_bytes", self.reply_bound_bytes.is_some()),
                ("arrival_rate_mhz", self.arrival_rate_mhz.is_some()),
                (
                    "companion_frame_bytes",
                    self.companion_frame_bytes.is_some(),
                ),
            ],
        )
    }
}

/// `[[inventory]]` -- one endpoint a node instance's contract DECLARES: the
/// table the executor holds every registration to.
///
/// Not the `[[endpoint]]` table. Those rows are keyed image-wide on
/// `(kind, type, topic)` and size buffers; these are keyed per NODE INSTANCE
/// and say what may exist at all: which endpoints, created when, how many, and
/// with which QoS.
///
/// ```toml
/// [[inventory]]
/// node = "/robot/camera"
/// kind = "subscription"
/// type = "sensor_msgs/msg/Image"
/// topic = "/robot/image_raw"
/// created = "init"
/// count = 1
/// source = "contract"
/// one_of = "transport"
/// select = 1
/// reliability = "best_effort"
/// deadline_us = 100000
/// ```
///
/// # Identity, shape and facts
///
/// `node`, `kind`, `type` and `topic` are the row's identity, and no node lists
/// one `(kind, type, topic)` twice: a resolved registration matches at most one
/// row. `topic` is the RESOLVED name, after the node's namespace and remaps,
/// so it is absolute.
///
/// `created`, `count`, `one_of` and `select` are the row's SHAPE. They are
/// always stated: a row whose shape nobody knows is not a declaration.
/// `count` is at least 1. A `one_of` row is a member of a choice the code makes
/// at run time: at most `select` members of the node's group of that name are
/// created, `select` is stated on every member and agrees across them, and
/// `1 <= select <= members`.
///
/// `waived = true` marks an `init` row the bringup's `[census.waive]` accepts
/// as one this boot may not create: at the first spin it has none, or exactly
/// `count`. `count` stays the maximum the image is sized for. Written only
/// when true, and refused on a row that is not `init`.
///
/// Every QoS policy is a [`Fact`]: stated, refused with a reason, or absent.
/// The three durations are microseconds, so a contract's fractional
/// milliseconds survive.
///
/// # When the table is stated
///
/// Only when the image's contract declares endpoints. An empty table is "no
/// inventory": the image claims nothing, and nothing is checked against it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryEntry {
    /// The node instance's fully qualified name, `/ns/name`.
    pub node: String,
    pub kind: EndpointKind,
    /// ROS `pkg/msg/Name`, the spelling `[[endpoint]]` uses.
    #[serde(rename = "type")]
    pub type_name: String,
    /// The RESOLVED topic, service or action name.
    pub topic: String,
    pub created: Created,
    /// The most instances the node creates; exactly this many for `init`,
    /// or none when [`Self::waived`].
    pub count: u32,
    /// The bringup waives this `init` row: a boot may create none of it.
    #[serde(default)]
    pub waived: bool,
    /// Who declared the row.
    #[serde(default)]
    pub source: EntrySource,
    /// The node's choice group this row is a member of, if any.
    #[serde(default)]
    pub one_of: Option<String>,
    /// How many members of [`Self::one_of`]'s group may be created.
    #[serde(default)]
    pub select: Option<u32>,
    history: Option<History>,
    depth: Option<u32>,
    reliability: Option<Reliability>,
    durability: Option<Durability>,
    deadline_us: Option<u64>,
    liveliness: Option<Liveliness>,
    liveliness_lease_us: Option<u64>,
    lifespan_us: Option<u64>,
    call_timeout_us: Option<u64>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl InventoryEntry {
    pub(crate) const FIELDS: &'static [&'static str] = &[
        "history",
        "depth",
        "reliability",
        "durability",
        "deadline_us",
        "liveliness",
        "liveliness_lease_us",
        "lifespan_us",
        "call_timeout_us",
    ];

    /// A row stating its identity and shape, in no choice group, with no QoS.
    pub fn new(
        node: impl Into<String>,
        kind: EndpointKind,
        type_name: impl Into<String>,
        topic: impl Into<String>,
        created: Created,
        count: u32,
    ) -> Self {
        Self {
            node: node.into(),
            kind,
            type_name: type_name.into(),
            topic: topic.into(),
            created,
            count,
            waived: false,
            source: EntrySource::Contract,
            one_of: None,
            select: None,
            history: None,
            depth: None,
            reliability: None,
            durability: None,
            deadline_us: None,
            liveliness: None,
            liveliness_lease_us: None,
            lifespan_us: None,
            call_timeout_us: None,
            refused: BTreeMap::new(),
        }
    }

    /// Make this row a member of the node's choice group `group`, of which at
    /// most `select` members are created.
    pub fn set_one_of(&mut self, group: impl Into<String>, select: u32) -> &mut Self {
        self.one_of = Some(group.into());
        self.select = Some(select);
        self
    }

    pub fn history(&self) -> Fact<History> {
        fact(&self.history, "history", &self.refused)
    }
    /// The KEEP_LAST depth. Never stated beside `history = keep_all`.
    pub fn depth(&self) -> Fact<u32> {
        fact(&self.depth, "depth", &self.refused)
    }
    pub fn reliability(&self) -> Fact<Reliability> {
        fact(&self.reliability, "reliability", &self.refused)
    }
    pub fn durability(&self) -> Fact<Durability> {
        fact(&self.durability, "durability", &self.refused)
    }
    /// The QoS deadline, microseconds.
    pub fn deadline_us(&self) -> Fact<u64> {
        fact(&self.deadline_us, "deadline_us", &self.refused)
    }
    pub fn liveliness(&self) -> Fact<Liveliness> {
        fact(&self.liveliness, "liveliness", &self.refused)
    }
    /// The liveliness lease, microseconds.
    pub fn liveliness_lease_us(&self) -> Fact<u64> {
        fact(
            &self.liveliness_lease_us,
            "liveliness_lease_us",
            &self.refused,
        )
    }
    /// The sample lifespan, microseconds.
    pub fn lifespan_us(&self) -> Fact<u64> {
        fact(&self.lifespan_us, "lifespan_us", &self.refused)
    }
    /// A SERVICE CLIENT's declared `timeout`, microseconds: how long its code
    /// waits for the reply before it gives up. `Fact::Absent` where nobody
    /// declared one, and on every other kind.
    ///
    /// Here and not on `[[endpoint]]` because it is a fact about one node's
    /// code: two nodes may call one service and wait for different times.
    /// ADDITIVE: a file written before it has no such key and reads `Absent`,
    /// so the schema version did not move.
    pub fn call_timeout_us(&self) -> Fact<u64> {
        fact(&self.call_timeout_us, "call_timeout_us", &self.refused)
    }

    pub fn set_history(&mut self, v: Option<History>) -> &mut Self {
        self.history = v;
        self
    }
    pub fn set_depth(&mut self, v: Option<u32>) -> &mut Self {
        self.depth = v;
        self
    }
    pub fn set_reliability(&mut self, v: Option<Reliability>) -> &mut Self {
        self.reliability = v;
        self
    }
    pub fn set_durability(&mut self, v: Option<Durability>) -> &mut Self {
        self.durability = v;
        self
    }
    pub fn set_deadline_us(&mut self, v: Option<u64>) -> &mut Self {
        self.deadline_us = v;
        self
    }
    pub fn set_liveliness(&mut self, v: Option<Liveliness>) -> &mut Self {
        self.liveliness = v;
        self
    }
    pub fn set_liveliness_lease_us(&mut self, v: Option<u64>) -> &mut Self {
        self.liveliness_lease_us = v;
        self
    }
    pub fn set_lifespan_us(&mut self, v: Option<u64>) -> &mut Self {
        self.lifespan_us = v;
        self
    }
    pub fn set_call_timeout_us(&mut self, v: Option<u64>) -> &mut Self {
        self.call_timeout_us = v;
        self
    }

    /// Record that `field` could not be stated, and why.
    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [[inventory]] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "history" => format!("\"{}\"", self.history?.tag()),
            "depth" => self.depth?.to_string(),
            "reliability" => format!("\"{}\"", self.reliability?.tag()),
            "durability" => format!("\"{}\"", self.durability?.tag()),
            "deadline_us" => self.deadline_us?.to_string(),
            "liveliness" => format!("\"{}\"", self.liveliness?.tag()),
            "liveliness_lease_us" => self.liveliness_lease_us?.to_string(),
            "lifespan_us" => self.lifespan_us?.to_string(),
            "call_timeout_us" => self.call_timeout_us?.to_string(),
            _ => return None,
        })
    }

    /// The canonical order: node, then the `[[endpoint]]` key.
    fn sort_key(&self) -> (&str, EndpointKind, &str, &str) {
        (&self.node, self.kind, &self.type_name, &self.topic)
    }

    /// The rules one row can check alone.
    fn validate(&self) -> Result<(), String> {
        let section = format!(
            "inventory {} {} {} on node {}",
            self.kind.tag(),
            self.type_name,
            self.topic,
            self.node
        );
        if !self.node.starts_with('/') {
            return Err(format!(
                "[{section}] names node `{}`, which is not a fully qualified node name \
                 (`/ns/name`)",
                self.node
            ));
        }
        if !self.topic.starts_with('/') {
            return Err(format!(
                "[{section}] names topic `{}`, which is not resolved: an inventory row holds \
                 the absolute name the registration resolves to",
                self.topic
            ));
        }
        if self.count == 0 {
            return Err(format!(
                "[{section}] declares count = 0: an entry stands for at least one endpoint. \
                 Remove the entry instead"
            ));
        }
        if self.waived && self.created != Created::Init {
            return Err(format!(
                "[{section}] states waived = true and created = \"{}\": a waiver accepts an \
                 `init` endpoint that the boot does not create, and no other row requires one",
                self.created.tag()
            ));
        }
        match (&self.one_of, self.select) {
            (Some(_), None) => {
                return Err(format!(
                    "[{section}] is a member of a choice group and states no `select`"
                ));
            }
            (None, Some(_)) => {
                return Err(format!(
                    "[{section}] states `select` and is in no choice group (`one_of`)"
                ));
            }
            _ => {}
        }
        if self.call_timeout_us.is_some() && self.kind != EndpointKind::ServiceClient {
            return Err(format!(
                "[{section}] states call_timeout_us, which only a service client has"
            ));
        }
        if self.history == Some(History::KeepAll) && self.depth.is_some() {
            return Err(format!(
                "[{section}] states a depth beside history = keep_all, which bounds nothing"
            ));
        }
        known_refusals(
            &section,
            &self.refused,
            Self::FIELDS,
            &[
                ("history", self.history.is_some()),
                ("depth", self.depth.is_some()),
                ("reliability", self.reliability.is_some()),
                ("durability", self.durability.is_some()),
                ("deadline_us", self.deadline_us.is_some()),
                ("liveliness", self.liveliness.is_some()),
                ("liveliness_lease_us", self.liveliness_lease_us.is_some()),
                ("lifespan_us", self.lifespan_us.is_some()),
                ("call_timeout_us", self.call_timeout_us.is_some()),
            ],
        )
    }
}

/// The rules that span rows: no duplicate identity per node, and each choice
/// group's `select` agreeing across its members and within `1..=members`.
fn validate_inventory(rows: &[InventoryEntry]) -> Result<(), String> {
    let mut seen: BTreeSet<(&str, EndpointKind, &str, &str)> = BTreeSet::new();
    // (node, group) -> (select, members)
    let mut groups: BTreeMap<(&str, &str), (u32, u32)> = BTreeMap::new();
    for row in rows {
        row.validate()?;
        if !seen.insert(row.sort_key()) {
            return Err(format!(
                "[inventory] node {} lists the {} of `{}` on `{}` twice: each (kind, type, \
                 topic) is one entry of a node, so a registration matches at most one",
                row.node,
                row.kind.tag(),
                row.type_name,
                row.topic
            ));
        }
        if let (Some(group), Some(select)) = (row.one_of.as_deref(), row.select) {
            let g = groups.entry((&row.node, group)).or_insert((select, 0));
            if g.0 != select {
                return Err(format!(
                    "[inventory] node {} choice group `{group}` states select = {} on one \
                     member and {select} on another",
                    row.node, g.0
                ));
            }
            g.1 += 1;
        }
    }
    for ((node, group), (select, members)) in groups {
        if select == 0 || select > members {
            return Err(format!(
                "[inventory] node {node} choice group `{group}` states select = {select} over \
                 {members} member(s): select must be between 1 and the number of members"
            ));
        }
    }
    Ok(())
}

/// `[image]` — the counts that are properties of the IMAGE and of no endpoint.
///
/// RFC-0100 D1 lists "entity counts by kind" as an image fact, and the endpoint
/// rows carry most of them: a consumer that wants subscriptions counts rows with
/// `kind = "subscription"`. Three counts have no row to be read off, and this is
/// where they live.
///
/// D5's cffi row names all three:
///
/// > cffi | reads: subscription count; node count; backend count | computes:
/// > `RMW_SUBSCRIBER_SLOTS`, `MAX_NODES`, `MAX_BACKENDS`
///
/// [`Self::subscriber_count`] is in here rather than left to a row count for a
/// reason that is measured rather than stylistic — see its own doc. Nothing else
/// a consumer can count itself belongs here; the rows are the surface, and a
/// second spelling of a count the rows already carry is how two green tools come
/// to disagree.
///
/// The five `*_entities` counts (issue 1577) are the other exception, and for a
/// reason of the same kind: **the rows cannot carry them.** A timer has no row
/// at all (no type, no topic), and the other four are rows only where a row
/// could be written — a component whose declarations are not stated contributes
/// none, nor does an entity missing its type or topic. A consumer counting rows
/// would UNDER-count exactly there, and the executor arena these size is a
/// registration failure when short. The derivation that states them is the one
/// the cmake road already carries as `NROS_ENTITY_COUNT_*`, so this is that
/// fact's descriptor home, not a new number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    node_count: Option<usize>,
    backend_count: Option<usize>,
    subscriber_count: Option<usize>,
    subscription_entities: Option<usize>,
    timer_entities: Option<usize>,
    service_server_entities: Option<usize>,
    action_client_entities: Option<usize>,
    action_server_entities: Option<usize>,
    service_client_entities: Option<usize>,
    async_service_client_entities: Option<usize>,
    guard_condition_entities: Option<usize>,
    callback_slots: Option<usize>,
    action_client_slots: Option<usize>,
    publisher_count: Option<usize>,
    sched_context_count: Option<usize>,
    monitor_rows: Option<usize>,
    age_monitor_rows: Option<usize>,
    rx_task_budget_frames: Option<usize>,
    rx_task_budget_rest_us: Option<usize>,
    cell_entities: Option<usize>,
    class_instances: Option<usize>,
    service_server_queryables: Option<usize>,
    entity_liveliness_tokens: Option<usize>,
    model_nodes: Option<usize>,
    lifecycle_nodes: Option<usize>,
    param_service_nodes: Option<usize>,
    spawned_sched_task_stack_bytes: Option<usize>,
    spawned_sched_tasks_on_app_stack: Option<usize>,
    infra_families: Option<InfraFamilies>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Image {
    pub(crate) const FIELDS: &'static [&'static str] = &[
        "node_count",
        "backend_count",
        "subscriber_count",
        "subscription_entities",
        "timer_entities",
        "service_server_entities",
        "action_client_entities",
        "action_server_entities",
        "service_client_entities",
        "async_service_client_entities",
        "guard_condition_entities",
        "callback_slots",
        "action_client_slots",
        "publisher_count",
        "sched_context_count",
        "monitor_rows",
        "age_monitor_rows",
        "rx_task_budget_frames",
        "rx_task_budget_rest_us",
        "cell_entities",
        "class_instances",
        "service_server_queryables",
        "entity_liveliness_tokens",
        "model_nodes",
        "lifecycle_nodes",
        "param_service_nodes",
        "spawned_sched_task_stack_bytes",
        "spawned_sched_tasks_on_app_stack",
        "infra_families",
    ];

    /// Distinct `(name, namespace)` nodes the image registers — one per declared
    /// component.
    ///
    /// Sizes the executor's node table and the cffi shim's, which are two tables
    /// over one count. Exhaustion of either NAMES its knob
    /// (`NodeError::NodeTableFull`), which is the property phase-412 required
    /// before deriving a count at all.
    pub fn node_count(&self) -> Fact<usize> {
        fact(&self.node_count, "node_count", &self.refused)
    }

    /// Distinct RMW backends this image links and registers.
    ///
    /// Sizes `nros_rmw_cffi`'s backend registry. The registry is a fixed array
    /// and a short one is a REGISTRATION FAILURE rather than a silent
    /// truncation, so the number has to describe the image and not a guess.
    pub fn backend_count(&self) -> Fact<usize> {
        fact(&self.backend_count, "backend_count", &self.refused)
    }

    /// Subscriber slots one session opens: declared subscriptions PLUS the
    /// feedback subscription each action client opens.
    ///
    /// **This is why it is a fact and not a row count.** An action is ONE
    /// declared entity that costs SEVERAL session slots, and the multipliers
    /// that say how many live beside the calls that make them
    /// (`nros_node::executor::action`, held there by
    /// `check-infra-queryable-counts`). A consumer counting
    /// `kind = "action_client"` rows and multiplying would be a new mirror of a
    /// number that already has two, in a build script no gate scans. So the
    /// producer — which already owns a checked mirror — states the total.
    pub fn subscriber_count(&self) -> Fact<usize> {
        fact(&self.subscriber_count, "subscriber_count", &self.refused)
    }

    /// Declared subscriptions — ENTITIES, not session slots.
    ///
    /// Not [`Self::subscriber_count`], which adds each action client's feedback
    /// subscription because that is what a SESSION opens. The executor arena
    /// prices an action client's entry separately, so it wants the declared
    /// subscriptions alone; reading the slot count there would price every
    /// action client twice. Issue 1577.
    pub fn subscription_entities(&self) -> Fact<usize> {
        fact(
            &self.subscription_entities,
            "subscription_entities",
            &self.refused,
        )
    }

    /// Declared timers. The one entity kind with no `[[endpoint]]` row.
    pub fn timer_entities(&self) -> Fact<usize> {
        fact(&self.timer_entities, "timer_entities", &self.refused)
    }

    /// Declared service servers, as the entity inventory counts them — the
    /// same number the cmake road carries as `NROS_ENTITY_COUNT_SERVICE_SERVER`.
    pub fn service_server_entities(&self) -> Fact<usize> {
        fact(
            &self.service_server_entities,
            "service_server_entities",
            &self.refused,
        )
    }

    /// Declared action clients.
    pub fn action_client_entities(&self) -> Fact<usize> {
        fact(
            &self.action_client_entities,
            "action_client_entities",
            &self.refused,
        )
    }

    /// Declared action servers.
    pub fn action_server_entities(&self) -> Fact<usize> {
        fact(
            &self.action_server_entities,
            "action_server_entities",
            &self.refused,
        )
    }

    /// Declared service clients. Issue 0810 — the arena prices one entry per
    /// service client (a reply buffer and an RMW handle), so a model that
    /// summed five kinds and called the other three free was SHORT by every
    /// service client an image declared.
    pub fn service_client_entities(&self) -> Fact<usize> {
        fact(
            &self.service_client_entities,
            "service_client_entities",
            &self.refused,
        )
    }

    /// GitHub #7437 — the declared service clients that have a reply
    /// callback, a subset of [`Self::service_client_entities`]. Each holds a
    /// request buffer in the executor arena beside its entry (one receive
    /// buffer, `DEFAULT_RX_BUF_SIZE`), for a request a callback queued.
    /// Refused when a service-client row cannot say whether it has one (no
    /// probe observed it); a consumer then counts every service client.
    pub fn async_service_client_entities(&self) -> Fact<usize> {
        fact(
            &self.async_service_client_entities,
            "async_service_client_entities",
            &self.refused,
        )
    }

    /// Declared guard conditions. Issue 0810 — one small arena entry each.
    pub fn guard_condition_entities(&self) -> Fact<usize> {
        fact(
            &self.guard_condition_entities,
            "guard_condition_entities",
            &self.refused,
        )
    }

    /// Issue 1655 — Executor callback slots — `EntityInventory::derive`'s `max_cbs`.
    ///
    /// Summed over EVERY entity kind's `callback_slots()`, timers and guard
    /// conditions included, which have no `[[endpoint]]` row: a consumer
    /// counting rows would be short by exactly those.
    pub fn callback_slots(&self) -> Fact<usize> {
        fact(&self.callback_slots, "callback_slots", &self.refused)
    }

    /// Issue 1655 — Callback slots priced at the ACTION entry size — `heavy_slots`.
    ///
    /// An action client's entry is the heavy one; multiplying rows by a
    /// per-kind constant in a consumer is the third mirror RFC-0100 D4
    /// refuses, so the producer states the count.
    pub fn action_client_slots(&self) -> Fact<usize> {
        fact(
            &self.action_client_slots,
            "action_client_slots",
            &self.refused,
        )
    }

    /// Issue 1655 — Publisher slots one session opens — `max_publishers`, the action
    /// expansion included (a server's status/feedback publishers), for the same
    /// reason [`Self::subscriber_count`] is a fact.
    pub fn publisher_count(&self) -> Fact<usize> {
        fact(&self.publisher_count, "publisher_count", &self.refused)
    }

    /// Issue 1655 — Scheduling contexts the executor creates — `max_sc`: slot 0 plus the
    /// larger of the authored sched task count and the node count. The SCHEDULE
    /// (`execution.tasks`) is an input no endpoint row carries.
    pub fn sched_context_count(&self) -> Fact<usize> {
        fact(
            &self.sched_context_count,
            "sched_context_count",
            &self.refused,
        )
    }

    /// Issue 1655 — Contract-monitor rate/latency rows — `max_monitors`: contract rows
    /// carrying `min_rate_hz` or `max_latency_ms`, which are not endpoints.
    pub fn monitor_rows(&self) -> Fact<usize> {
        fact(&self.monitor_rows, "monitor_rows", &self.refused)
    }

    /// Issue 1655 — Contract-monitor age rows — `max_age_monitors`: contract rows carrying
    /// `max_latency_ms`, `max_outage_ms` or an on-target `deadline`.
    pub fn age_monitor_rows(&self) -> Fact<usize> {
        fact(&self.age_monitor_rows, "age_monitor_rows", &self.refused)
    }

    /// phase-462 W6b (RFC-0074) — the zenoh read task's frame budget,
    /// `NROS_ZENOH_RX_TASK_BUDGET_FRAMES`: the `burst` of the subscriber whose
    /// declared `arrival_curve` has the largest `rate_hz x burst`. Stated only with
    /// [`Self::rx_task_budget_rest_us`]; refused when no subscriber declares
    /// ingress, which every consumer reads as "no budget" -- an unbounded read
    /// task, the same answer as no descriptor at all.
    pub fn rx_task_budget_frames(&self) -> Fact<usize> {
        fact(
            &self.rx_task_budget_frames,
            "rx_task_budget_frames",
            &self.refused,
        )
    }

    /// phase-462 W6b — the rest after a full frame budget, in us,
    /// `NROS_ZENOH_RX_TASK_BUDGET_REST_US`: `burst x 10^6 / rate_hz` of the
    /// same subscriber (RFC-0074 with the per-frame board cost taken as 0),
    /// clamped to `1..=1_000_000`. Meaningful only beside its frame count.
    pub fn rx_task_budget_rest_us(&self) -> Fact<usize> {
        fact(
            &self.rx_task_budget_rest_us,
            "rx_task_budget_rest_us",
            &self.refused,
        )
    }

    /// Issue 1655 — The largest per-component entity count — `max_cell_entities`. A max
    /// over COMPONENTS, and `[[endpoint]]` rows carry no component, so no
    /// consumer can recompute it from the table.
    pub fn cell_entities(&self) -> Fact<usize> {
        fact(&self.cell_entities, "cell_entities", &self.refused)
    }

    // Issue 3025.
    /// The most nodes any one package's component runs in this
    /// image: what a per-class instance store must hold (Rust's
    /// `NROS_RUNTIME_MAX_CLASS_INSTANCES`). Counted from the launch tree, so
    /// refused for an image whose descriptor saw no model.
    pub fn class_instances(&self) -> Fact<usize> {
        fact(&self.class_instances, "class_instances", &self.refused)
    }

    /// Issue 1655 — the APPLICATION's queryables a service server claims:
    /// declared service servers plus three per action server (its
    /// `send_goal` / `cancel_goal` / `get_result` channels) — `local_query_servers` in the entity derivation, the
    /// number ~~`NROS_DECLARED_SERVICE_SERVERS`~~ carried until issue 1649 retired
    /// it onto this field.
    ///
    /// A field, not a sum a consumer computes from `service_server_entities`
    /// and `action_server_entities`: the action expansion is the producer's
    /// (the third-mirror rule D4 refuses). The runtime's own parameter and
    /// lifecycle servers and the transient-local cache queryables are NOT in
    /// it; each consumer adds those terms from their own facts.
    pub fn service_server_queryables(&self) -> Fact<usize> {
        fact(
            &self.service_server_queryables,
            "service_server_queryables",
            &self.refused,
        )
    }

    /// Issue 1713 — the zenoh liveliness tokens the APPLICATION's entities
    /// declare: one per publisher (action expansion and a contract's
    /// `/diagnostics` reporter included), subscriber, service server and
    /// service client — `entity_liveliness_tokens` in the entity derivation.
    ///
    /// The application half only, by the rule [`Self::service_server_queryables`]
    /// states: the node tokens and the runtime's parameter and lifecycle
    /// entities are NOT in it, because `nros-zpico-build` adds them from
    /// [`Self::model_nodes`] and [`Self::infra_families`] (the facts its two
    /// retired `NROS_DECLARED_*` carriers sent). A transient-local cache
    /// queryable is not in it either: it declares no token.
    pub fn entity_liveliness_tokens(&self) -> Fact<usize> {
        fact(
            &self.entity_liveliness_tokens,
            "entity_liveliness_tokens",
            &self.refused,
        )
    }

    /// How many nodes the image's MODEL resolves -- `structure.nodes` (a
    /// standalone leaf's `[[component]]` rows), the MAX over a shared
    /// runtime's models.
    ///
    /// Not [`Self::node_count`], which is the node TABLE and holds a slot for
    /// the lifecycle family's executor node as well (issue 1740). This is the
    /// count the ROS parameter services are registered over, once PER NODE
    /// (phase-426 W3), so the zenoh queryable table, the zenoh liveliness pool
    /// and XRCE's service-server slots multiply by it
    /// (`nros_sizing_descriptor::infra::infra_service_servers`).
    ///
    /// The ~~`NROS_DECLARED_NODES`~~ carrier's descriptor home (phase-486 W9). A
    /// model-only fact, so it is stated by an image with no wiring too, which
    /// is what lets the carrier retire: under RFC-0100's 2026-10-10 ruling a
    /// stated fact earns a file whatever it came from.
    pub fn model_nodes(&self) -> Fact<usize> {
        fact(&self.model_nodes, "model_nodes", &self.refused)
    }

    /// Issue 2553 -- how many MANAGED nodes the image runs: the nodes the
    /// model marks `lifecycle` (a launch `<lifecycle_node>`, a contract's
    /// `lifecycle: true`). The runtime gives each its own REP-2002 state
    /// machine (RFC-0128 D1): five service servers and a `transition_event`
    /// publisher PER node, so the lifecycle family is priced per managed node
    /// ([`crate::infra::lifecycle_machines`]), never once per image. Absent
    /// reads as one machine, the pre-2553 price.
    pub fn lifecycle_nodes(&self) -> Fact<usize> {
        fact(&self.lifecycle_nodes, "lifecycle_nodes", &self.refused)
    }

    /// Issue 2812 -- how many nodes serve the six PARAMETER services: every
    /// node of an image that declares the family (the CLI's
    /// `InfraServices::param_nodes`, the count the queryable pool is sized
    /// over). Each such node's servers own a request/reply buffer pair on the
    /// platform heap, so a port whose heap was measured on one node adds a
    /// per-node term from this. Absent when the family is off or nothing was
    /// counted, which every consumer reads as no per-node term.
    pub fn param_service_nodes(&self) -> Fact<usize> {
        fact(
            &self.param_service_nodes,
            "param_service_nodes",
            &self.refused,
        )
    }

    /// Issue 2732 -- the stack bytes the image's entry allocates for its
    /// SPAWNED sched tasks that state a stack (authored, or derived from a
    /// level's members by `nros_orchestration_ir::derive_level_stacks_for`,
    /// the rule `nros::main!` runs). The boot task runs on the app thread,
    /// whose stack the port already counts, so it is never in this sum.
    /// A port that allocates task stacks from one allocator (ThreadX's byte
    /// pool) sizes that allocator from this and
    /// [`spawned_sched_tasks_on_app_stack`](Self::spawned_sched_tasks_on_app_stack).
    /// `0` is stated: the image spawns no task that states a stack. Absent when
    /// the producer could not see the entry's table (an owned entry, a road
    /// that runs no sched tasks).
    pub fn spawned_sched_task_stack_bytes(&self) -> Fact<usize> {
        fact(
            &self.spawned_sched_task_stack_bytes,
            "spawned_sched_task_stack_bytes",
            &self.refused,
        )
    }

    /// Issue 2732 -- how many SPAWNED sched tasks state no stack, so the port
    /// gives each its app thread's stack (ThreadX: `nros_threadx_create_task`
    /// with `stack_bytes == 0`). The allocator's consumer multiplies by its own
    /// app stack, which only it knows. `0` is stated; absent as above.
    pub fn spawned_sched_tasks_on_app_stack(&self) -> Fact<usize> {
        fact(
            &self.spawned_sched_tasks_on_app_stack,
            "spawned_sched_tasks_on_app_stack",
            &self.refused,
        )
    }

    /// Which of the runtime's own service families the image builds (see
    /// [`InfraFamilies`]). The ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ carrier's
    /// descriptor home: a MODEL fact (the bringup's `features`, plus, on a
    /// cargo leaf, the service features its own `nros` dependency enables), so
    /// an image with no wiring states it too.
    ///
    /// ABSENT keeps its old meaning, the carrier's absence: nobody said, so a
    /// consumer that SIZES assumes both families and one that REFUSES on a
    /// floor does not check.
    pub fn infra_families(&self) -> Fact<InfraFamilies> {
        fact(&self.infra_families, "infra_families", &self.refused)
    }

    pub fn new(
        node_count: Option<usize>,
        backend_count: Option<usize>,
        subscriber_count: Option<usize>,
    ) -> Self {
        Self {
            node_count,
            backend_count,
            subscriber_count,
            ..Self::default()
        }
    }

    /// Builder setters. Each takes `Option` so a producer that has one count and
    /// not another writes what it actually knows, leaving the rest ABSENT (or
    /// refusing it with [`Self::refuse`], which is the louder and usually right
    /// answer).
    pub fn set_node_count(&mut self, v: Option<usize>) -> &mut Self {
        self.node_count = v;
        self
    }
    pub fn set_backend_count(&mut self, v: Option<usize>) -> &mut Self {
        self.backend_count = v;
        self
    }
    pub fn set_subscriber_count(&mut self, v: Option<usize>) -> &mut Self {
        self.subscriber_count = v;
        self
    }
    pub fn set_subscription_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.subscription_entities = v;
        self
    }
    pub fn set_timer_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.timer_entities = v;
        self
    }
    pub fn set_service_server_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.service_server_entities = v;
        self
    }
    pub fn set_action_client_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.action_client_entities = v;
        self
    }
    pub fn set_action_server_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.action_server_entities = v;
        self
    }
    pub fn set_service_client_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.service_client_entities = v;
        self
    }
    pub fn set_async_service_client_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.async_service_client_entities = v;
        self
    }
    pub fn set_guard_condition_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.guard_condition_entities = v;
        self
    }
    pub fn set_callback_slots(&mut self, v: Option<usize>) -> &mut Self {
        self.callback_slots = v;
        self
    }
    pub fn set_action_client_slots(&mut self, v: Option<usize>) -> &mut Self {
        self.action_client_slots = v;
        self
    }
    pub fn set_publisher_count(&mut self, v: Option<usize>) -> &mut Self {
        self.publisher_count = v;
        self
    }
    pub fn set_sched_context_count(&mut self, v: Option<usize>) -> &mut Self {
        self.sched_context_count = v;
        self
    }
    pub fn set_monitor_rows(&mut self, v: Option<usize>) -> &mut Self {
        self.monitor_rows = v;
        self
    }
    pub fn set_age_monitor_rows(&mut self, v: Option<usize>) -> &mut Self {
        self.age_monitor_rows = v;
        self
    }
    pub fn set_rx_task_budget(&mut self, frames: usize, rest_us: usize) -> &mut Self {
        self.rx_task_budget_frames = Some(frames);
        self.rx_task_budget_rest_us = Some(rest_us);
        self
    }
    pub fn set_cell_entities(&mut self, v: Option<usize>) -> &mut Self {
        self.cell_entities = v;
        self
    }
    pub fn set_class_instances(&mut self, v: Option<usize>) -> &mut Self {
        self.class_instances = v;
        self
    }
    pub fn set_service_server_queryables(&mut self, v: Option<usize>) -> &mut Self {
        self.service_server_queryables = v;
        self
    }
    pub fn set_entity_liveliness_tokens(&mut self, v: Option<usize>) -> &mut Self {
        self.entity_liveliness_tokens = v;
        self
    }
    pub fn set_model_nodes(&mut self, v: Option<usize>) -> &mut Self {
        self.model_nodes = v;
        self
    }
    pub fn set_lifecycle_nodes(&mut self, v: Option<usize>) -> &mut Self {
        self.lifecycle_nodes = v;
        self
    }
    pub fn set_param_service_nodes(&mut self, v: Option<usize>) -> &mut Self {
        self.param_service_nodes = v;
        self
    }
    pub fn set_spawned_sched_task_stack_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.spawned_sched_task_stack_bytes = v;
        self
    }
    pub fn set_spawned_sched_tasks_on_app_stack(&mut self, v: Option<usize>) -> &mut Self {
        self.spawned_sched_tasks_on_app_stack = v;
        self
    }
    pub fn set_infra_families(&mut self, v: Option<InfraFamilies>) -> &mut Self {
        self.infra_families = v;
        self
    }

    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [image] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "node_count" => self.node_count?.to_string(),
            "backend_count" => self.backend_count?.to_string(),
            "subscriber_count" => self.subscriber_count?.to_string(),
            "subscription_entities" => self.subscription_entities?.to_string(),
            "timer_entities" => self.timer_entities?.to_string(),
            "service_server_entities" => self.service_server_entities?.to_string(),
            "action_client_entities" => self.action_client_entities?.to_string(),
            "action_server_entities" => self.action_server_entities?.to_string(),
            "service_client_entities" => self.service_client_entities?.to_string(),
            "async_service_client_entities" => self.async_service_client_entities?.to_string(),
            "guard_condition_entities" => self.guard_condition_entities?.to_string(),
            "callback_slots" => self.callback_slots?.to_string(),
            "action_client_slots" => self.action_client_slots?.to_string(),
            "publisher_count" => self.publisher_count?.to_string(),
            "sched_context_count" => self.sched_context_count?.to_string(),
            "monitor_rows" => self.monitor_rows?.to_string(),
            "age_monitor_rows" => self.age_monitor_rows?.to_string(),
            "rx_task_budget_frames" => self.rx_task_budget_frames?.to_string(),
            "rx_task_budget_rest_us" => self.rx_task_budget_rest_us?.to_string(),
            "cell_entities" => self.cell_entities?.to_string(),
            "class_instances" => self.class_instances?.to_string(),
            "service_server_queryables" => self.service_server_queryables?.to_string(),
            "entity_liveliness_tokens" => self.entity_liveliness_tokens?.to_string(),
            "model_nodes" => self.model_nodes?.to_string(),
            "lifecycle_nodes" => self.lifecycle_nodes?.to_string(),
            "param_service_nodes" => self.param_service_nodes?.to_string(),
            "spawned_sched_task_stack_bytes" => self.spawned_sched_task_stack_bytes?.to_string(),
            "spawned_sched_tasks_on_app_stack" => {
                self.spawned_sched_tasks_on_app_stack?.to_string()
            }
            "infra_families" => quoted(self.infra_families?.tag()),
            _ => return None,
        })
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "image",
            &self.refused,
            Self::FIELDS,
            &[
                ("node_count", self.node_count.is_some()),
                ("backend_count", self.backend_count.is_some()),
                ("subscriber_count", self.subscriber_count.is_some()),
                (
                    "subscription_entities",
                    self.subscription_entities.is_some(),
                ),
                ("timer_entities", self.timer_entities.is_some()),
                (
                    "service_server_entities",
                    self.service_server_entities.is_some(),
                ),
                (
                    "action_client_entities",
                    self.action_client_entities.is_some(),
                ),
                (
                    "action_server_entities",
                    self.action_server_entities.is_some(),
                ),
                (
                    "service_client_entities",
                    self.service_client_entities.is_some(),
                ),
                (
                    "async_service_client_entities",
                    self.async_service_client_entities.is_some(),
                ),
                (
                    "guard_condition_entities",
                    self.guard_condition_entities.is_some(),
                ),
                ("callback_slots", self.callback_slots.is_some()),
                ("action_client_slots", self.action_client_slots.is_some()),
                ("publisher_count", self.publisher_count.is_some()),
                ("sched_context_count", self.sched_context_count.is_some()),
                ("monitor_rows", self.monitor_rows.is_some()),
                ("age_monitor_rows", self.age_monitor_rows.is_some()),
                (
                    "rx_task_budget_frames",
                    self.rx_task_budget_frames.is_some(),
                ),
                (
                    "rx_task_budget_rest_us",
                    self.rx_task_budget_rest_us.is_some(),
                ),
                ("cell_entities", self.cell_entities.is_some()),
                ("class_instances", self.class_instances.is_some()),
                (
                    "service_server_queryables",
                    self.service_server_queryables.is_some(),
                ),
                (
                    "entity_liveliness_tokens",
                    self.entity_liveliness_tokens.is_some(),
                ),
                ("model_nodes", self.model_nodes.is_some()),
                ("lifecycle_nodes", self.lifecycle_nodes.is_some()),
                ("param_service_nodes", self.param_service_nodes.is_some()),
                ("infra_families", self.infra_families.is_some()),
            ],
        )
    }
}

/// `[types]` — Cyclone's whole appetite (RFC-0100 D5).
///
/// > Cyclone: reads `[types]`, `[target].heap_budget_bytes`. **Nothing else**.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Types {
    distinct_count: Option<usize>,
    max_fields: Option<usize>,
    max_kinds: Option<usize>,
    max_nested_depth: Option<usize>,
    max_wire_bound_bytes: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Types {
    pub(crate) const FIELDS: &'static [&'static str] = &[
        "distinct_count",
        "max_fields",
        "max_kinds",
        "max_nested_depth",
        "max_wire_bound_bytes",
    ];

    pub fn distinct_count(&self) -> Fact<usize> {
        fact(&self.distinct_count, "distinct_count", &self.refused)
    }
    pub fn max_fields(&self) -> Fact<usize> {
        fact(&self.max_fields, "max_fields", &self.refused)
    }
    pub fn max_kinds(&self) -> Fact<usize> {
        fact(&self.max_kinds, "max_kinds", &self.refused)
    }
    pub fn max_nested_depth(&self) -> Fact<usize> {
        fact(&self.max_nested_depth, "max_nested_depth", &self.refused)
    }

    /// Issue 1595 (RFC-0100 Amendment 1, "D4 extended") — the largest wire
    /// bound over EVERY type the image's interface closure registered.
    ///
    /// A CLOSURE fact, which is why it is here and not on an `[[endpoint]]`
    /// row: `RX_BUF` is one global size for every entity and `DEFAULT_TX_BUF`
    /// aliases it, so it must hold any type the image could receive OR
    /// publish — and an undeclared endpoint's type is in the closure and in no
    /// row. Refused, naming the type, when one registered type is unbounded or
    /// unpriced; refused, naming the table, when a registered table is absent.
    /// A maximum over the types that DID answer is the under-size D6 forbids.
    pub fn max_wire_bound_bytes(&self) -> Fact<usize> {
        fact(
            &self.max_wire_bound_bytes,
            "max_wire_bound_bytes",
            &self.refused,
        )
    }

    pub fn set_max_wire_bound_bytes(&mut self, v: Option<usize>) -> &mut Self {
        self.max_wire_bound_bytes = v;
        self
    }

    pub fn new(
        distinct_count: Option<usize>,
        max_fields: Option<usize>,
        max_kinds: Option<usize>,
        max_nested_depth: Option<usize>,
    ) -> Self {
        Self {
            distinct_count,
            max_fields,
            max_kinds,
            max_nested_depth,
            max_wire_bound_bytes: None,
            refused: BTreeMap::new(),
        }
    }

    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [types] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "distinct_count" => self.distinct_count?.to_string(),
            "max_fields" => self.max_fields?.to_string(),
            "max_kinds" => self.max_kinds?.to_string(),
            "max_nested_depth" => self.max_nested_depth?.to_string(),
            "max_wire_bound_bytes" => self.max_wire_bound_bytes?.to_string(),
            _ => return None,
        })
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "types",
            &self.refused,
            Self::FIELDS,
            &[
                ("distinct_count", self.distinct_count.is_some()),
                ("max_fields", self.max_fields.is_some()),
                ("max_kinds", self.max_kinds.is_some()),
                ("max_nested_depth", self.max_nested_depth.is_some()),
                ("max_wire_bound_bytes", self.max_wire_bound_bytes.is_some()),
            ],
        )
    }
}

/// `[params]` — the parameter store's appetite (issue 1408, RFC-0100 D4).
///
/// # Why PER IMAGE and not per node
///
/// The store holds EVERY node's parameters, and `ParamDeclarations::from_model`
/// refuses outright unless every node in the image declares `params:` — sizing
/// from the nodes that did declare gives the rest no slots, which is the
/// under-report the entity derivation refuses for the same reason. So there is
/// no partial per-node state to model: either the whole image answers or
/// nothing does. A per-node table would be a shape the producer can never
/// populate half of, and a consumer would have to re-derive the maximum anyway.
///
/// [`Self::max_parameters`] and [`Self::max_param_name_len`] are, like
/// [`Self::declared`], IMAGE-WIDE. `nros_params::MAX_PARAMETERS` carries the
/// canonical statement and the reason: `ParameterStorage` is ONE flat array
/// for the whole image, so a capacity bounds every node's parameters taken
/// together.
///
/// This said PER NODE, "because the store is per node", for as long as the
/// section existed. No such store exists (issue 1450).
///
/// # What is deliberately NOT here
///
/// The three BOARD capacities — `MAX_STRING_VALUE_LEN`, `MAX_ARRAY_LEN`,
/// `MAX_BYTE_ARRAY_LEN` — do not appear in this section, and a future reader
/// will want to add them. They are RFC-0100 D1 **target** facts, owned by the
/// board descriptor's `[knobs.params]`: an MCU and a PC want different
/// string lengths for the same node, so a contract cannot name the number. The
/// image states only whether it NEEDS each capacity and who needs it — see
/// [`CapacityNeed`], whose `Unused` arm is a STATEMENT and not an absence.
///
/// # The nine carriers this replaces
///
/// Issue 1408's table: eight `NROS_DECLARED_*` variables read by
/// `nros-params/build.rs` and one (`NROS_DECLARED_PARAM_SERVICE_SHAPE`) read by
/// `nros-node/build.rs`. Five of those eight are the capacities above, of which
/// three are the needs stated here and two — the resolved numbers — belong to
/// the board. Retiring a carrier is the consumer's move, not this crate's; what
/// this section does is give the fact a descriptor spelling, which it had none
/// of on ANY road.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Params {
    declared: Option<usize>,
    max_parameters: Option<usize>,
    max_param_name_len: Option<usize>,
    needs_max_string_value_len: Option<CapacityNeed>,
    needs_max_array_len: Option<CapacityNeed>,
    needs_max_string_array_len: Option<CapacityNeed>,
    needs_max_byte_array_len: Option<CapacityNeed>,
    service_shape: Option<String>,
    store: Option<ParamStore>,
    max_param_description_len: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Params {
    pub(crate) const FIELDS: &'static [&'static str] = &[
        "declared",
        "max_parameters",
        "max_param_name_len",
        "needs_max_string_value_len",
        "needs_max_array_len",
        "needs_max_string_array_len",
        "needs_max_byte_array_len",
        "service_shape",
        "store",
        "max_param_description_len",
    ];

    /// Parameters the contract declares, across EVERY node in the image.
    ///
    /// Not a capacity: it is what was declared, and it is the number a human
    /// reads to see whether declaring more would buy anything. Zero is a
    /// legitimate demand and survives unfloored (D7).
    pub fn declared(&self) -> Fact<usize> {
        fact(&self.declared, "declared", &self.refused)
    }

    /// `NROS_PARAMS_MAX_PARAMETERS` — the store's CAPACITY: every node's declared
    /// names plus the seeded `use_sim_time`, counted once per node even when
    /// the contract also names it (the seed steps aside for an application's
    /// own declaration and the two share a slot).
    ///
    /// IMAGE-WIDE, so the producer SUMS over the image's nodes. See
    /// `nros_params::MAX_PARAMETERS` for why: the arena is shared, so a
    /// capacity has to hold every node's parameters at once. `max` names the
    /// capacity, not a maximum taken over nodes.
    ///
    /// It differs from [`Self::declared`] only by the per-node seed, which is
    /// a real slot and is why the two numbers are not the same.
    pub fn max_parameters(&self) -> Fact<usize> {
        fact(&self.max_parameters, "max_parameters", &self.refused)
    }

    /// `NROS_PARAMS_MAX_DESCRIPTION_BYTES` — the room each store slot keeps for
    /// a descriptor's `description`, in BYTES (issue 2650).
    ///
    /// Not a contract fact: a `params:` row states a type and no prose. It
    /// comes from the metadata probe, which watched every launched node's
    /// code set its descriptions, so it is stated only when that watch was
    /// COMPLETE (every launched node has one fresh sidecar that watched).
    /// Then it is the longest description seen, floored above zero and
    /// capped at the 256 bytes a describe reply carries. A watch that missed a
    /// node refuses, an image nobody probed leaves it absent, and either way
    /// the consumer keeps its default: a missed description must never be
    /// sized short.
    pub fn max_param_description_len(&self) -> Fact<usize> {
        fact(
            &self.max_param_description_len,
            "max_param_description_len",
            &self.refused,
        )
    }

    /// `NROS_PARAMS_MAX_NAME_BYTES` — the longest declared name, in BYTES.
    pub fn max_param_name_len(&self) -> Fact<usize> {
        fact(
            &self.max_param_name_len,
            "max_param_name_len",
            &self.refused,
        )
    }

    /// Does any declared parameter need `MAX_STRING_VALUE_LEN` (`string` and
    /// `string_array`), and which one?
    ///
    /// The CAPACITY is the board's — see [`Params`]'s own doc. This is the
    /// need, and [`CapacityNeed::Unused`] is a stated answer rather than an
    /// absent one.
    pub fn needs_max_string_value_len(&self) -> Fact<CapacityNeed> {
        fact(
            &self.needs_max_string_value_len,
            "needs_max_string_value_len",
            &self.refused,
        )
    }

    /// Does any declared parameter need `MAX_ARRAY_LEN` (every array type
    /// except `byte_array`), and which one?
    pub fn needs_max_array_len(&self) -> Fact<CapacityNeed> {
        fact(
            &self.needs_max_array_len,
            "needs_max_array_len",
            &self.refused,
        )
    }

    /// Does any declared parameter need `MAX_STRING_ARRAY_LEN`
    /// (`string_array`), and which one? Issue 2647: a string array's element
    /// count is its own bound, so a `string` beside a `double_array` does not
    /// size every slot for their product.
    pub fn needs_max_string_array_len(&self) -> Fact<CapacityNeed> {
        fact(
            &self.needs_max_string_array_len,
            "needs_max_string_array_len",
            &self.refused,
        )
    }

    /// Does any declared parameter need `MAX_BYTE_ARRAY_LEN` (`byte_array`),
    /// and which one?
    pub fn needs_max_byte_array_len(&self) -> Fact<CapacityNeed> {
        fact(
            &self.needs_max_byte_array_len,
            "needs_max_byte_array_len",
            &self.refused,
        )
    }

    /// `NROS_DECLARED_PARAM_SERVICE_SHAPE` — one node per `,`, each the nine
    /// counts of `ParamServiceShape` joined by `:`, in field order.
    ///
    /// A STRING and not a table, deliberately. It is the token the producer
    /// already composes and `nros-node/build.rs` already parses; re-spelling it
    /// as TOML here would make this crate the second definition of a shape it
    /// does not own, which is issue 1025's defect — one number, two
    /// derivations, agreeing until the day they do not. The descriptor's job is
    /// to CARRY the fact, and the token is what the fact is.
    ///
    /// This crate deliberately does not validate the token's inner structure:
    /// it is a leaf by construction (see the manifest), the grammar belongs to
    /// the two crates that write and read it, and a half-validation here would
    /// be a third opinion.
    pub fn service_shape(&self) -> Fact<String> {
        fact(&self.service_shape, "service_shape", &self.refused)
    }

    /// Does this image BUILD a parameter store, and which declaration says so
    /// (issue 1706). See [`ParamStore`] for why this is not [`Self::declared`].
    ///
    /// Stated wherever the producer read the bringup -- `none` included -- and
    /// ABSENT from a descriptor written before the field existed, which a
    /// consumer reads exactly as it read such a file before: from `declared`.
    pub fn store(&self) -> Fact<ParamStore> {
        fact(&self.store, "store", &self.refused)
    }

    /// Does this section say the image builds a parameter store? The ONE
    /// reading of it (`nros-params/build.rs` sizes the executor's carved
    /// region from this, phase-382 W3').
    ///
    /// [`Self::store`] when STATED. A file written before that field existed
    /// states it ABSENT, and is then read exactly as it was: `declared > 0`. A
    /// REFUSED store answers `false` -- the image is not known to build one,
    /// so nothing is carved and the runtime's heap path (with its named
    /// refusal) stays the fallback, never a guess in the other direction.
    pub fn implies_store(&self) -> bool {
        match self.store() {
            Fact::Stated(s) => s.is_built(),
            Fact::Refused(_) => false,
            Fact::Absent => self.declared().get().is_some_and(|n| n > 0),
        }
    }

    /// Builder setters. Each takes `Option` so a producer that has one fact and
    /// not another writes what it actually knows, leaving the rest ABSENT — or
    /// refuses it with [`Self::refuse`], which is the louder and usually right
    /// answer.
    pub fn set_declared(&mut self, v: Option<usize>) -> &mut Self {
        self.declared = v;
        self
    }
    pub fn set_max_parameters(&mut self, v: Option<usize>) -> &mut Self {
        self.max_parameters = v;
        self
    }
    pub fn set_max_param_name_len(&mut self, v: Option<usize>) -> &mut Self {
        self.max_param_name_len = v;
        self
    }
    pub fn set_needs_max_string_value_len(&mut self, v: Option<CapacityNeed>) -> &mut Self {
        self.needs_max_string_value_len = v;
        self
    }
    pub fn set_needs_max_array_len(&mut self, v: Option<CapacityNeed>) -> &mut Self {
        self.needs_max_array_len = v;
        self
    }
    pub fn set_needs_max_string_array_len(&mut self, v: Option<CapacityNeed>) -> &mut Self {
        self.needs_max_string_array_len = v;
        self
    }
    pub fn set_needs_max_byte_array_len(&mut self, v: Option<CapacityNeed>) -> &mut Self {
        self.needs_max_byte_array_len = v;
        self
    }
    pub fn set_service_shape(&mut self, v: Option<String>) -> &mut Self {
        self.service_shape = v;
        self
    }
    pub fn set_store(&mut self, v: Option<ParamStore>) -> &mut Self {
        self.store = v;
        self
    }
    pub fn set_max_param_description_len(&mut self, v: Option<usize>) -> &mut Self {
        self.max_param_description_len = v;
        self
    }

    /// Record that `field` could not be derived, and why.
    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [params] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "declared" => self.declared?.to_string(),
            "max_parameters" => self.max_parameters?.to_string(),
            "max_param_name_len" => self.max_param_name_len?.to_string(),
            "needs_max_string_value_len" => {
                quoted(&self.needs_max_string_value_len.as_ref()?.token())
            }
            "needs_max_array_len" => quoted(&self.needs_max_array_len.as_ref()?.token()),
            "needs_max_string_array_len" => {
                quoted(&self.needs_max_string_array_len.as_ref()?.token())
            }
            "needs_max_byte_array_len" => quoted(&self.needs_max_byte_array_len.as_ref()?.token()),
            "service_shape" => quoted(self.service_shape.as_ref()?),
            "store" => quoted(self.store?.tag()),
            "max_param_description_len" => self.max_param_description_len?.to_string(),
            _ => return None,
        })
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "params",
            &self.refused,
            Self::FIELDS,
            &[
                ("declared", self.declared.is_some()),
                ("max_parameters", self.max_parameters.is_some()),
                ("max_param_name_len", self.max_param_name_len.is_some()),
                (
                    "needs_max_string_value_len",
                    self.needs_max_string_value_len.is_some(),
                ),
                ("needs_max_array_len", self.needs_max_array_len.is_some()),
                (
                    "needs_max_string_array_len",
                    self.needs_max_string_array_len.is_some(),
                ),
                (
                    "needs_max_byte_array_len",
                    self.needs_max_byte_array_len.is_some(),
                ),
                ("service_shape", self.service_shape.is_some()),
                ("store", self.store.is_some()),
                (
                    "max_param_description_len",
                    self.max_param_description_len.is_some(),
                ),
            ],
        )
    }
}

/// `[policy]` — the facts nobody can derive (RFC-0100 D1).
///
/// > Policy is its own kind because the tree already argues it correctly and
/// > would otherwise lose the argument. […] a policy fact is *stated*, and a
/// > derived fact may supply its default.
///
/// So a number here is STATED, and a consumer that finds one absent falls back to
/// its own default rather than to a derivation — the rung order is RFC-0049's and
/// is not re-litigated by this file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    graph_max_entities: Option<usize>,
    transport_mtu: Option<usize>,
    sessions: Option<usize>,
    #[serde(default)]
    refused: BTreeMap<String, String>,
}

impl Policy {
    pub(crate) const FIELDS: &'static [&'static str] =
        &["graph_max_entities", "transport_mtu", "sessions"];

    pub fn graph_max_entities(&self) -> Fact<usize> {
        fact(
            &self.graph_max_entities,
            "graph_max_entities",
            &self.refused,
        )
    }
    pub fn transport_mtu(&self) -> Fact<usize> {
        fact(&self.transport_mtu, "transport_mtu", &self.refused)
    }
    pub fn sessions(&self) -> Fact<usize> {
        fact(&self.sessions, "sessions", &self.refused)
    }

    pub fn new(
        graph_max_entities: Option<usize>,
        transport_mtu: Option<usize>,
        sessions: Option<usize>,
    ) -> Self {
        Self {
            graph_max_entities,
            transport_mtu,
            sessions,
            refused: BTreeMap::new(),
        }
    }

    pub fn refuse(&mut self, field: &str, reason: impl Into<String>) -> &mut Self {
        debug_assert!(
            Self::FIELDS.contains(&field),
            "unknown [policy] field {field}"
        );
        self.refused.insert(field.to_string(), reason.into());
        self
    }

    pub(crate) fn refusals(&self) -> &BTreeMap<String, String> {
        &self.refused
    }

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        Some(match field {
            "graph_max_entities" => self.graph_max_entities?.to_string(),
            "transport_mtu" => self.transport_mtu?.to_string(),
            "sessions" => self.sessions?.to_string(),
            _ => return None,
        })
    }

    fn validate(&self) -> Result<(), String> {
        known_refusals(
            "policy",
            &self.refused,
            Self::FIELDS,
            &[
                ("graph_max_entities", self.graph_max_entities.is_some()),
                ("transport_mtu", self.transport_mtu.is_some()),
                ("sessions", self.sessions.is_some()),
            ],
        )
    }
}

/// One entry's sizing descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SizingDescriptor {
    /// Refused rather than assumed when it is not [`crate::SCHEMA_VERSION`] —
    /// a reader that kept going on a version it does not know would size from
    /// numbers whose meaning has moved, which is what bumped the entity
    /// inventory's own version to 5.
    pub schema_version: u32,
    pub meta: Meta,
    #[serde(default)]
    pub target: Target,
    /// Sorted by `(kind, type, topic)` — the same order both inventories use,
    /// and what makes the artifact byte-stable so a write-if-changed keeps
    /// mtimes still.
    #[serde(default, rename = "endpoint")]
    pub endpoints: Vec<Endpoint>,
    /// `[[inventory]]`: what each node instance's contract declares, per
    /// [`InventoryEntry`]. Empty when the contract declares no endpoints, or
    /// there is no contract: then the image states no inventory. Sorted by
    /// `(node, kind, type, topic)`.
    ///
    /// ADDITIVE like `[params]` ([`crate::SCHEMA_VERSION`] stays): a
    /// descriptor written before it has no such rows and states no inventory,
    /// which is the true answer.
    #[serde(default, rename = "inventory")]
    pub inventory: Vec<InventoryEntry>,
    #[serde(default)]
    pub image: Image,
    #[serde(default)]
    pub types: Types,
    /// Issue 1408 — purely ADDITIVE, so [`crate::SCHEMA_VERSION`] stays 1: a
    /// descriptor written before this section parses unchanged and every
    /// accessor on it answers [`Fact::Absent`], which is the true answer.
    #[serde(default)]
    pub params: Params,
    #[serde(default)]
    pub policy: Policy,
    /// Issue 1970 -- `[[sched_task]]`: one row per executor sched task of a sched-task entry,
    /// each stating its OWN members' facts, so a sched task's executor is sized for
    /// what it hosts rather than for the image. ADDITIVE like `[params]`
    /// ([`crate::SCHEMA_VERSION`] stays): a descriptor without the section
    /// parses unchanged and states no sched task, which every consumer reads as "the
    /// image's one executor size", the answer it had before.
    #[serde(default, rename = "sched_task")]
    pub sched_tasks: Vec<SchedTask>,
}

/// Issue 1970 -- `[[sched_task]]`, one executor sched task of the entry.
///
/// A row is written only when every fact a sched task's executor is sized from
/// composed for it; a sched task the producer could not describe is left out, and
/// a consumer that finds no row for a sched task sizes it as the image (the inline
/// executor). There is no per-field refusal here: a sched task sized from part of
/// its facts would be the short executor this section exists to avoid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedTask {
    /// The sched task's name, as the resolved sched task table and the entry spell it.
    pub name: String,
    /// The node names the sched task hosts (sorted).
    #[serde(default)]
    pub nodes: Vec<String>,
    /// The topics of the subscriptions those nodes register (sorted), which
    /// select the sched task's rows out of `[[endpoint]]` for the arena's receive
    /// regions.
    #[serde(default)]
    pub subscription_topics: Vec<String>,
    /// Parameters the sched task's nodes declare: the sched task executor's store slots.
    pub param_slots: Option<usize>,
    /// The sched task's own `[image]` counts, composed by the same derivation as
    /// the image's over the sched task's members only.
    #[serde(default)]
    pub image: Image,
}

impl SchedTask {
    pub(crate) const FIELDS: &'static [&'static str] = &["param_slots"];

    pub(crate) fn raw_value(&self, field: &str) -> Option<String> {
        match field {
            "param_slots" => self.param_slots.map(|v| v.to_string()),
            _ => None,
        }
    }
}

impl SizingDescriptor {
    /// A descriptor stating only what it is.
    pub fn new(entry: impl Into<String>, status: Status, basis: Basis) -> Self {
        Self {
            schema_version: crate::SCHEMA_VERSION,
            meta: Meta {
                entry: entry.into(),
                status,
                basis,
                composed_entries: Vec::new(),
                undeclared_endpoints: None,
                refused: BTreeMap::new(),
            },
            target: Target::default(),
            endpoints: Vec::new(),
            inventory: Vec::new(),
            image: Image::default(),
            types: Types::default(),
            params: Params::default(),
            policy: Policy::default(),
            sched_tasks: Vec::new(),
        }
    }

    /// Put the endpoint rows in the one canonical order.
    ///
    /// Called by the writer; a caller building a descriptor by hand does not
    /// have to sort. Byte-stability is a property of the ARTIFACT, so it is the
    /// artifact's writer that owes it.
    pub fn sort_endpoints(&mut self) {
        self.endpoints.sort_by(|a, b| {
            (a.kind, &a.type_name, &a.topic).cmp(&(b.kind, &b.type_name, &b.topic))
        });
    }

    /// Put the inventory rows in the one canonical order,
    /// `(node, kind, type, topic)`. Called by the writer, like
    /// [`Self::sort_endpoints`].
    pub fn sort_inventory(&mut self) {
        self.inventory
            .sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    }

    /// Does this descriptor state an inventory -- a table every registration
    /// of the image can be held to? `false` when the contract declared no
    /// endpoints, or there was none.
    pub fn states_inventory(&self) -> bool {
        !self.inventory.is_empty()
    }

    /// Every rule the wire format has, checked in one place.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.schema_version != crate::SCHEMA_VERSION {
            return Err(format!(
                "sizing descriptor schema_version {} -- this reader understands {}. \
                 Re-run `nros configure` to regenerate it.",
                self.schema_version,
                crate::SCHEMA_VERSION
            ));
        }
        self.meta.validate()?;
        self.target.validate()?;
        for ep in &self.endpoints {
            ep.validate()?;
        }
        validate_inventory(&self.inventory)?;
        self.image.validate()?;
        self.types.validate()?;
        self.params.validate()?;
        self.policy.validate()?;
        for t in &self.sched_tasks {
            t.image.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod slot_table_tests {
    use super::*;

    /// `RX_BUF` and the image-wide subscribed class, as the reference island
    /// measures them: 1,496 over the whole link closure, 880 over the types it
    /// subscribes to. The 616-byte difference is what issue 1319 is about.
    const CLOSURE: usize = 1496;
    const SUBSCRIBED_CLASS: usize = 880;

    fn sub(path: Option<RegistrationPath>, bound: Option<usize>) -> Endpoint {
        let mut ep = Endpoint::new(
            EndpointKind::Subscription,
            "std_msgs/msg/String",
            "/chatter",
        );
        ep.set_registration_path(path).set_wire_bound_bytes(bound);
        ep
    }

    /// The whole of issue 1319, as a table. Two rows take the type's bound and
    /// one takes the closure buffer; nothing else decides it. (Four rows before
    /// phase-456 W8 — the two that collapsed differed only in who called.)
    #[test]
    fn each_registration_path_claims_what_issue_1319_measured() {
        let bound = 700;
        for (path, expected) in [
            (RegistrationPath::TypedBound, bound),
            (RegistrationPath::InPlace, bound),
            (RegistrationPath::Unbounded, CLOSURE),
        ] {
            let ep = sub(Some(path), Some(bound));
            assert_eq!(
                ep.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS).stated(),
                Some(&expected),
                "{} claims the wrong slot",
                path.tag()
            );
            assert_eq!(
                ep.may_claim_closure_buffer(),
                expected == CLOSURE,
                "{} disagrees with its own slot size",
                path.tag()
            );
        }
    }

    /// phase-457 W3 / **issue 1340** — which rows claim NO receive region, and
    /// the asymmetry that makes taking the saving safe.
    ///
    /// Only a STATED `in_place` does. A refused path and an absent one both
    /// budget the region, so the one predicate here whose `true` REMOVES bytes is
    /// reachable only from a fact somebody measured — and since W3 that fact is a
    /// per-endpoint observation of the registration, not an inference from the
    /// backend.
    #[test]
    fn only_a_stated_in_place_row_claims_no_receive_region() {
        for (path, expected) in [
            (Some(RegistrationPath::InPlace), true),
            (Some(RegistrationPath::TypedBound), false),
            (Some(RegistrationPath::Unbounded), false),
        ] {
            let ep = sub(path, Some(700));
            assert_eq!(
                ep.claims_no_receive_region(),
                expected,
                "{path:?} claims the wrong region"
            );
        }
        // A REFUSED path budgets the region. This is the direction that cannot
        // ship `NodeError::BufferTooSmall`, and it is the negative control for
        // the whole saving.
        let mut refused = sub(None, Some(700));
        refused.refuse("registration_path", "nothing observed this endpoint");
        assert!(
            !refused.claims_no_receive_region(),
            "a refused path must budget the region"
        );
        // And so does an ABSENT one.
        assert!(!sub(None, Some(700)).claims_no_receive_region());
        // A kind that takes no topic sample claims no region either -- and never
        // could have had one, which is a different statement the caller does not
        // have to distinguish here.
        let mut pubr = Endpoint::new(EndpointKind::Publisher, "std_msgs/msg/String", "/t");
        pubr.set_registration_path(Some(RegistrationPath::InPlace));
        assert!(!pubr.claims_no_receive_region());
    }

    /// The gap, priced. An unbounded row and a bound-stating row over the SAME
    /// type differ by exactly what the issue measured, and the model used to
    /// charge both the smaller one.
    #[test]
    fn the_unbounded_row_is_the_measured_gap_above_the_type_bound() {
        let typed = sub(Some(RegistrationPath::TypedBound), Some(SUBSCRIBED_CLASS));
        let schemaless = sub(Some(RegistrationPath::Unbounded), Some(SUBSCRIBED_CLASS));
        let typed = typed.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS).get();
        let schemaless = schemaless
            .claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS)
            .get();
        assert_eq!(typed, Some(SUBSCRIBED_CLASS));
        assert_eq!(schemaless, Some(CLOSURE));
        // 3 slots at depth 1 -> 1,848 bytes per subscription, which is the
        // number issue 1319 reports.
        assert_eq!(3 * (schemaless.unwrap() - typed.unwrap()), 1848);
    }

    /// A row whose type the bound inventory could not price keeps the
    /// image-wide subscribed class -- the same "absence is not zero" rule
    /// `nros-node/build.rs` applies to `NROS_SUBSCRIBED_TYPE_BOUNDS`.
    #[test]
    fn an_unpriced_type_keeps_the_image_wide_class_rather_than_zero() {
        let mut ep = sub(Some(RegistrationPath::TypedBound), None);
        ep.refuse("wire_bound_bytes", "`demo_msgs/msg/Mystery` was not priced");
        assert_eq!(
            ep.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS).stated(),
            Some(&SUBSCRIBED_CLASS)
        );
    }

    /// The negative control for the whole fix: a path nobody could state yields
    /// NO number, so the caller has to choose the direction in the open.
    #[test]
    fn a_refused_path_yields_no_number_and_carries_its_prose() {
        let mut ep = sub(None, Some(700));
        ep.refuse(
            "registration_path",
            "cannot tell which registration path this endpoint takes -- issue 1319",
        );
        let slot = ep.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS);
        assert!(slot.stated().is_none());
        assert!(slot.refusal().unwrap().contains("1319"));
        assert!(ep.may_claim_closure_buffer());
        // And the loud fallback a build script writes is the SAFE direction.
        let (v, why) = slot.or_report("endpoint.registration_path", CLOSURE);
        assert_eq!(v, CLOSURE);
        assert!(why.unwrap().contains("1319"));
    }

    /// An absent path is not a refused one, and neither is a number.
    #[test]
    fn an_absent_path_is_distinguishable_from_a_refused_one() {
        let ep = sub(None, Some(700));
        let slot = ep.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS);
        assert_eq!(slot.tag(), "absent");
        assert!(slot.refusal().is_none());
        assert!(ep.may_claim_closure_buffer());
    }

    /// A publisher claims no receive slot at all, so there is nothing here to
    /// refuse -- and nothing for a consumer to charge it for.
    #[test]
    fn a_kind_that_receives_no_topic_sample_claims_no_slot() {
        let mut ep = Endpoint::new(EndpointKind::Publisher, "std_msgs/msg/String", "/chatter");
        ep.set_registration_path(Some(RegistrationPath::Unbounded))
            .set_wire_bound_bytes(Some(700));
        assert_eq!(
            ep.claimed_slot_bytes(CLOSURE, SUBSCRIBED_CLASS).tag(),
            "absent"
        );
        assert!(!ep.may_claim_closure_buffer());
    }
}

#[cfg(test)]
mod inventory_tests {
    use std::path::Path;

    use super::*;

    /// Two instances of one remapped component, a deferred client, and a
    /// choice group: every shape the table must carry.
    fn inventory() -> SizingDescriptor {
        let mut d = SizingDescriptor::new("inv", Status::Derived, Basis::Contract);
        for node in ["/left/camera", "/right/camera"] {
            let side = &node[1..node.rfind('/').unwrap()];
            let mut sub = InventoryEntry::new(
                node,
                EndpointKind::Subscription,
                "sensor_msgs/msg/Image",
                format!("/{side}/image_raw"),
                Created::Init,
                1,
            );
            sub.set_history(Some(History::KeepLast))
                .set_depth(Some(5))
                .set_reliability(Some(Reliability::BestEffort))
                .set_durability(Some(Durability::Volatile))
                .set_deadline_us(Some(33_334))
                .set_liveliness(Some(Liveliness::Automatic))
                .set_liveliness_lease_us(Some(1_000_000))
                .set_lifespan_us(Some(500_000));
            d.inventory.push(sub);
        }
        let mut client = InventoryEntry::new(
            "/left/camera",
            EndpointKind::ServiceClient,
            "std_srvs/srv/Trigger",
            "/left/reset",
            Created::Deferred,
            2,
        );
        client.refuse("deadline_us", "the contract's deadline is not a duration");
        client.set_call_timeout_us(Some(250_000));
        d.inventory.push(client);
        for (ty, topic) in [
            ("sensor_msgs/msg/Image", "/left/image"),
            ("sensor_msgs/msg/CompressedImage", "/left/image/compressed"),
        ] {
            let mut m = InventoryEntry::new(
                "/left/camera",
                EndpointKind::Subscription,
                ty,
                topic,
                Created::Deferred,
                1,
            );
            m.set_one_of("transport", 1);
            d.inventory.push(m);
        }
        d.sort_inventory();
        d
    }

    fn parse_err(text: &str) -> String {
        crate::parse(text, Path::new("inv.toml"))
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn an_inventory_round_trips_with_every_shape_and_policy() {
        let d = inventory();
        let text = crate::render(&d);
        assert!(text.contains("created = \"deferred\""), "{text}");
        assert!(text.contains("one_of = \"transport\""), "{text}");
        assert!(text.contains("[inventory.refused]"), "{text}");
        let back = crate::parse(&text, Path::new("inv.toml")).unwrap();
        assert_eq!(back, d);
        assert!(back.states_inventory());
        let sub = back
            .inventory
            .iter()
            .find(|r| r.topic == "/right/image_raw")
            .unwrap();
        assert_eq!(sub.node, "/right/camera");
        assert_eq!(sub.deadline_us().get(), Some(33_334));
        assert_eq!(sub.liveliness().get(), Some(Liveliness::Automatic));
        assert_eq!(sub.liveliness_lease_us().get(), Some(1_000_000));
        assert_eq!(sub.lifespan_us().get(), Some(500_000));
        assert_eq!(sub.source, EntrySource::Contract);
        let client = back
            .inventory
            .iter()
            .find(|r| r.kind == EndpointKind::ServiceClient)
            .unwrap();
        assert_eq!(client.created, Created::Deferred);
        assert_eq!(client.count, 2);
        assert!(client.deadline_us().refusal().is_some());
        assert_eq!(client.lifespan_us(), Fact::Absent);
    }

    /// No rows, no section: a descriptor without an inventory renders
    /// exactly as it did before the table existed, and states none.
    #[test]
    fn no_inventory_renders_nothing_and_states_none() {
        let d = SizingDescriptor::new("bare", Status::Derived, Basis::Contract);
        let text = crate::render(&d);
        assert!(!text.contains("[[inventory]]"), "{text}");
        assert!(
            !crate::parse(&text, Path::new("b.toml"))
                .unwrap()
                .states_inventory()
        );
    }

    /// `source` defaults to `contract` when a hand-written row leaves it out.
    #[test]
    fn an_absent_source_reads_as_contract() {
        let text = crate::render(&inventory()).replace("source = \"contract\"\n", "");
        let back = crate::parse(&text, Path::new("inv.toml")).unwrap();
        assert!(
            back.inventory
                .iter()
                .all(|r| r.source == EntrySource::Contract)
        );
    }

    #[test]
    fn an_unknown_created_spelling_refuses() {
        let text =
            crate::render(&inventory()).replacen("created = \"init\"", "created = \"later\"", 1);
        let msg = parse_err(&text);
        assert!(msg.contains("later"), "{msg}");
        assert!(msg.contains("init, deferred"), "{msg}");
    }

    #[test]
    fn a_row_without_created_refuses() {
        let text = crate::render(&inventory()).replacen("created = \"init\"\n", "", 1);
        let msg = parse_err(&text);
        assert!(msg.contains("created"), "{msg}");
    }

    /// A waived `init` row round-trips, an unwaived one does not mention it,
    /// and no other row may state it.
    #[test]
    fn waived_is_stated_only_on_an_init_row() {
        let plain = crate::render(&inventory());
        assert!(!plain.contains("waived"), "{plain}");
        let text = plain.replacen(
            "created = \"init\"\n",
            "created = \"init\"\nwaived = true\n",
            1,
        );
        let back = crate::parse(&text, Path::new("inv.toml")).unwrap();
        assert_eq!(back.inventory.iter().filter(|r| r.waived).count(), 1);
        let again = crate::parse(&crate::render(&back), Path::new("inv.toml")).unwrap();
        assert_eq!(again, back);
        let msg = parse_err(&plain.replacen(
            "created = \"deferred\"\n",
            "created = \"deferred\"\nwaived = true\n",
            1,
        ));
        assert!(msg.contains("waived = true"), "{msg}");
        assert!(msg.contains("deferred"), "{msg}");
    }

    #[test]
    fn count_zero_refuses() {
        let text = crate::render(&inventory()).replacen("count = 1\n", "count = 0\n", 1);
        let msg = parse_err(&text);
        assert!(msg.contains("count = 0"), "{msg}");
    }

    #[test]
    fn select_out_of_range_refuses() {
        // Two members: 2 is the most a group of two can select, 3 is over it.
        for bad in [0u32, 3] {
            let text =
                crate::render(&inventory()).replace("select = 1\n", &format!("select = {bad}\n"));
            let msg = parse_err(&text);
            assert!(msg.contains(&format!("select = {bad} over 2")), "{msg}");
        }
        let two = crate::render(&inventory()).replace("select = 1\n", "select = 2\n");
        crate::parse(&two, Path::new("inv.toml")).unwrap();
    }

    #[test]
    fn members_disagreeing_on_select_refuse() {
        let text = crate::render(&inventory()).replacen("select = 1\n", "select = 2\n", 1);
        let msg = parse_err(&text);
        assert!(msg.contains("on one member"), "{msg}");
    }

    #[test]
    fn a_group_without_select_and_a_select_without_group_refuse() {
        let text = crate::render(&inventory()).replace("select = 1\n", "");
        assert!(parse_err(&text).contains("states no `select`"));
        let text = crate::render(&inventory()).replace("one_of = \"transport\"\n", "");
        assert!(parse_err(&text).contains("in no choice group"));
    }

    #[test]
    fn a_duplicate_node_kind_type_topic_refuses() {
        let mut d = inventory();
        let dup = d.inventory[0].clone();
        d.inventory.push(dup);
        let msg = parse_err(&crate::render(&d));
        assert!(msg.contains("twice"), "{msg}");
        // The same (kind, type, topic) on ANOTHER node is two entries.
        let mut d = inventory();
        let mut other = d.inventory[0].clone();
        other.node = "/third/camera".into();
        d.inventory.push(other);
        crate::parse(&crate::render(&d), Path::new("inv.toml")).unwrap();
    }

    #[test]
    fn an_unresolved_topic_refuses() {
        let mut d = inventory();
        d.inventory[0].topic = "image_raw".into();
        assert!(parse_err(&crate::render(&d)).contains("not resolved"));
    }

    #[test]
    fn a_policy_both_stated_and_refused_is_a_contradiction() {
        let mut d = inventory();
        let i = d
            .inventory
            .iter()
            .position(|r| r.deadline_us().is_stated())
            .unwrap();
        d.inventory[i].refuse("deadline_us", "also refused");
        assert!(parse_err(&crate::render(&d)).contains("both states and refuses"));
    }
}
