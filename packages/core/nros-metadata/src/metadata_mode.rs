//! The process-global recorder that non-Rust adapters feed.
//!
//! The Rust producer needs no global: `record_node_metadata::<C>` owns a
//! `MetadataRecorder` on the stack and hands it to the component as a
//! `NodeContext` sink. A C++ component cannot be driven that way — its
//! `configure(nros::Node&)` reaches the runtime through the `nros_cpp_*` C ABI,
//! and by then there is no Rust value to thread through. So the C/C++ adapter
//! records into a global instead.
//!
//! **The global is the only thing that is new.** It is the SAME
//! [`MetadataRecorder`] type, filled through the same [`push_node`] /
//! [`push_entity`] calls, and dumped through the same
//! [`to_source_metadata_json`] — which is the point. The recorder, the slot
//! accounting and the schema emitter are one implementation; only the adapter
//! that feeds them is per-language. A second recorder would be a second
//! definition of "what is a callback slot", and the count those sidecars carry
//! is the whole reason they exist.
//!
//! [`push_node`]: MetadataRecorder::push_node
//! [`push_entity`]: MetadataRecorder::push_entity
//! [`to_source_metadata_json`]: MetadataRecorder::to_source_metadata_json
//!
//! # Why a global is safe here
//!
//! This module is compiled only under the `metadata-mode` feature, which exists
//! for the host probe: a single-threaded process that constructs one component,
//! runs its declaration path, writes one file and exits. It never ships in
//! firmware — the feature is not reachable from any board or entry build, and
//! enabling it replaces the RMW with a backend that transports nothing.
//!
//! # Node attribution
//!
//! The RMW seam does NOT carry a node: `create_publisher(session, topic_name,
//! type_name, …)` has no participant argument, because by that layer the
//! entity's owning node is already resolved away. A recording backend alone
//! would therefore produce a sidecar whose entities belong to no node — the
//! total count would still be right, but `nodes[]` would be a fiction for any
//! multi-node component.
//!
//! [`begin_node`] closes that: every node entry point — `nros_cpp_node_create*`,
//! `nros-c`'s `rclc_executor_node_init` / `rclc_node_init_ex`, and the Rust
//! install path's `ExecutorSink::create_node` — calls
//! [`crate::census_hooks::on_node_create`] to open a node and make it current,
//! and every entity recorded afterwards attributes to it.
//! `configure()` declares one node's entities at a time, so a cursor is the
//! correct model — not a heuristic.

use alloc::{string::String, vec::Vec};
// issue 0687 follow-up — the PORTABLE mutex, not `std::sync::Mutex`. This was
// the only thing in the file `alloc` could not supply, and it was keeping
// `metadata-mode` a `std` capability for no reason the code supports: the guard
// beside the feature said "writes a file and exits", but the file write is in
// `nros-cpp`'s `metadata_hooks`, not here.
//
// A spin lock is the right shape rather than a compromise: this module is
// compiled only under `metadata-mode`, whose documented contract (above) is a
// SINGLE-THREADED probe process, so the lock exists to make a global `Sync`,
// not to arbitrate contention that happens. The `spin` edge rides the feature,
// so a build without `metadata-mode` — every firmware image — does not get it.
use nros_rmw::sync::Mutex;

use crate::node_metadata::{
    EntityId, EntityKind, EntityMetadataSpec, MetadataRecorder, NodeId, ParameterDefault,
    SourceMetadataExport, TimerKind, entity_metadata,
};

/// The recorder every non-Rust adapter feeds, plus the current-node cursor.
#[derive(Default)]
struct State {
    recorder: MetadataRecorder,
    /// Node id set by the most recent [`begin_node`]; entities attribute here.
    current_node: Option<String>,
    /// Per-node entity counter, so generated ids are unique and stable.
    seq: usize,
    /// Type names seen so far. The ABI hands them over as borrowed C strings
    /// while `EntityMetadata::type_name` is `&'static str`, so the probe leaks
    /// them deliberately — a process that writes one file and exits.
    leaked: Vec<&'static str>,
    /// The subscription row the registration in progress joined, keyed by the
    /// topic as the executor RESOLVED it and its type (GitHub #7404). The
    /// registration's group placement arrives later in the same registration
    /// naming only the resolved topic, while the row holds the topic as the
    /// code WROTE it, so the placement is attributed through this, not by name.
    joined_subscription: Option<JoinedSubscription>,
    /// The creating call's source location a C or C++ binding staged
    /// ([`SourceScope`]), filed on every row recorded while it is held.
    staged_source: Option<(&'static str, u32)>,
}

/// See [`State::joined_subscription`].
struct JoinedSubscription {
    resolved_topic: String,
    type_name: String,
    row: crate::node_metadata::EntitySlot,
}

fn state() -> &'static Mutex<State> {
    static STATE: Mutex<State> = Mutex::new(State {
        recorder: MetadataRecorder::new(),
        current_node: None,
        seq: 0,
        leaked: Vec::new(),
        joined_subscription: None,
        staged_source: None,
    });
    &STATE
}

fn intern(s: &str) -> &'static str {
    alloc::boxed::Box::leak(String::from(s).into_boxed_str())
}

/// Discard everything recorded so far. For tests; a probe records once.
pub fn reset() {
    // GitHub #7825 -- a fresh recorder is a recording run's.
    nros_node::executor::registration_observer::mark_recording_run();
    state().with(|st| {
        st.recorder = MetadataRecorder::new();
        st.current_node = None;
        st.seq = 0;
        st.joined_subscription = None;
        st.staged_source = None;
    });
}

// GitHub #7731.
/// Where the C or C++ code created the entities recorded while this scope is
/// held: `__FILE__` and `__LINE__` at the creating call, as a language binding
/// captured them. Every row recorded meanwhile, by the recording RMW backend
/// or by an executor hook, gets it as its `source` and its callback's, the
/// fields Rust's `#[track_caller]` fills. So a C or C++ entity points at its
/// line the way a Rust one does.
///
/// A nested scope is refused and the outer one answers: an action's
/// endpoints, or the runtime's own entities a creating call makes, belong to
/// the call that made them. The census runs in one thread (a host probe), so
/// one slot is enough.
#[must_use = "the source location is staged only while the scope is alive"]
pub struct SourceScope {
    owns: bool,
}

impl SourceScope {
    /// Stage `(file, line)`; `None` stages nothing. `file` keeps its tail when
    /// it is longer than a metadata string, as a Rust caller location does.
    pub fn enter(at: Option<(&'static str, u32)>) -> Self {
        let Some(at) = at else {
            return Self { owns: false };
        };
        let owns = state().with(|st| {
            if st.staged_source.is_some() {
                return false;
            }
            st.staged_source = Some(at);
            true
        });
        Self { owns }
    }
}

impl Drop for SourceScope {
    fn drop(&mut self) {
        if self.owns {
            state().with(|st| st.staged_source = None);
        }
    }
}

/// Open a node and make it current. Returns false if the recorder is full —
/// never silently drops, because a dropped node makes every entity after it
/// vanish from the count. A node already open under this name is made current
/// again (a sched-task Rust entry creates each node once per sched task).
///
/// `#[must_use]` because the doc comment above states
/// the consequence of ignoring the answer and `bool` says nothing at a call
/// site that drops it. The adoption rule's fourth row — a difference the compiler
/// does not point at must be made loud by other means.
#[must_use]
pub fn begin_node(name: &str, namespace: &str, domain_id: u32) -> bool {
    // phase-457 W3 — arm the registration observer HERE rather than asking every
    // probe entry point to remember. Opening a node is the first thing any
    // adapter does and no entity can be recorded before it, so this is the
    // earliest point that cannot be skipped; a probe that forgot an explicit
    // call would emit rows with the fact silently missing, which reads exactly
    // like the road that legitimately has none.
    listen_for_registrations();
    state().with(|st| {
        let id = String::from(name);
        // Issue 1419 — a node of this name is already open: make it current
        // again. A sched-task Rust entry runs a component's `register()` once per
        // sched task executor, so the same node is created once per sched task, and each
        // sched task's run declares only the entities its groups admit. Re-opening
        // is what makes the census their union rather than a panic on tier 2.
        if st.recorder.has_node(&id) {
            st.current_node = Some(id);
            return true;
        }
        if st
            .recorder
            .push_node(NodeId::new(&id), name, namespace, domain_id)
            .is_err()
        {
            return false;
        }
        st.current_node = Some(id);
        true
    })
}

/// Is a node open? An executor-side entity the C API
/// allows before any node (`rclc_timer_init_default` needs only a support context)
/// asks this before it records, so it can open the executor scope instead of
/// failing.
pub fn has_current_node() -> bool {
    state().with(|st| st.current_node.is_some())
}

/// Everything an adapter can say about one entity.
///
/// A struct rather than a seventh positional argument: the two adapters (the
/// recording RMW backend and `nros-cpp`'s executor-side hooks) each fill a
/// different subset, and a call site with five adjacent `Option`s is how the
/// QoS was dropped for two phases without anyone noticing.
#[derive(Debug, Clone, Copy)]
pub struct EntityRecord<'a> {
    pub kind: EntityKind,
    /// The name as the code spelled it (the RMW seam hands over the RESOLVED
    /// name; see `nros-rmw-metadata`).
    pub source_name: &'a str,
    pub type_name: &'a str,
    pub callback_id: Option<&'a str>,
    pub period_ms: Option<u64>,
    /// The profile the entity was created with -- AFTER launch overrides,
    /// because that is the one the executor sizes for. `None` records the
    /// default profile, which is only honest for an entity that has no QoS
    /// (a timer, a guard condition).
    pub qos: Option<crate::QoSProfile>,
    /// Which timer entry point the entity came through; ignored for every
    /// kind but [`EntityKind::Timer`].
    pub timer_kind: TimerKind,
    // Issue 2518.
    /// The node the entity was created ON, by name, when the
    /// adapter knows it (the RMW seam's `TopicInfo::node_name` /
    /// `ServiceInfo::node_name`). [`record`] files the entity under that node
    /// when it is open. `None` falls back to the current-node cursor, which is
    /// only right while the owner is the node opened last.
    pub owner: Option<&'a str>,
    /// The RUNTIME created this endpoint for its own use (the RMW seam's
    /// `TopicInfo::runtime_created` / `ServiceInfo::runtime_created`), rather
    /// than the application. Emitted as `"creator": "runtime"`.
    pub runtime_created: bool,
}

impl<'a> EntityRecord<'a> {
    /// A record with only the identifying fields set.
    pub const fn new(kind: EntityKind, source_name: &'a str, type_name: &'a str) -> Self {
        Self {
            kind,
            source_name,
            type_name,
            callback_id: None,
            period_ms: None,
            qos: None,
            timer_kind: TimerKind::Wall,
            owner: None,
            runtime_created: false,
        }
    }
}

/// Record one entity against the current node.
///
/// `callback_id` and `period_ms` are what distinguish a timer from a
/// subscription in the emitted schema; both are `None` for entities that carry
/// neither. Returns false when there is no current node or the recorder is
/// full.
///
/// See [`begin_node`] — a dropped `false` here is an
/// entity missing from the emitted metadata with nothing said about it.
///
/// The positional form, kept for the shape every existing
/// caller and test spells; it records the DEFAULT QoS. An adapter that has a
/// QoS to report (every RMW-bound endpoint) goes through [`record`].
#[must_use]
pub fn record_entity(
    kind: EntityKind,
    source_name: &str,
    type_name: &str,
    callback_id: Option<&str>,
    period_ms: Option<u64>,
) -> bool {
    record(EntityRecord {
        callback_id,
        period_ms,
        ..EntityRecord::new(kind, source_name, type_name)
    })
}

/// Record one entity, with everything the adapter knows about it, against
/// the node that owns it. See [`record_entity`] for the refusal contract.
///
/// By OWNER, not by recency. With [`EntityRecord::owner`] set
/// and that node open, the entity lands on it, so a component that opens a
/// second node and then creates an entity on the first files it under the
/// first. Without an owner (an adapter with no node in scope) it lands on the
/// node opened last, as before. An owner that is not open is not guessed: it
/// also falls back to the cursor.
#[must_use]
pub fn record(rec: EntityRecord<'_>) -> bool {
    record_row(rec).is_some()
}

/// The row a [`record_row`] call wrote, as an opaque handle: an adapter holds
/// it to name that row later ([`mark_runtime_created`]) without learning the
/// recorder's slot arithmetic, which stays in `node_metadata`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedRow(crate::node_metadata::EntitySlot);

/// [`record`], answering WHICH row it wrote: the handle a later
/// [`mark_runtime_created`] names. `None` where [`record`] answers `false`.
#[must_use]
pub fn record_row(rec: EntityRecord<'_>) -> Option<RecordedRow> {
    state().with(|st| {
        let owned = rec
            .owner
            .filter(|n| !n.is_empty() && st.recorder.has_node(n))
            .map(String::from);
        let node_id = owned.or_else(|| st.current_node.clone())?;
        let type_name = intern(rec.type_name);
        st.leaked.push(type_name);
        st.seq += 1;
        let id = alloc::format!("{}#{}", rec.source_name, st.seq);
        let spec = EntityMetadataSpec {
            id: EntityId::new(&id),
            node_id: NodeId::new(&node_id),
            kind: rec.kind,
            source_name: rec.source_name,
            type_name,
            type_hash: "",
            qos: rec.qos.unwrap_or_default(),
        };
        let mut entity = entity_metadata(spec).ok()?;
        entity.period_ms = rec.period_ms;
        entity.timer_kind = rec.timer_kind;
        entity.runtime_created = rec.runtime_created;
        if let Some(cb) = rec.callback_id {
            entity.callback_id = crate::node_metadata::metadata_string(cb).ok();
        }
        if let Some((file, line)) = st.staged_source {
            let at = crate::node_metadata::SourceLocationMetadata::at(file, line);
            entity.callback_source = at.clone();
            entity.source = at;
        }
        let slot = crate::node_metadata::EntitySlot::new(st.recorder.entities().len());
        st.recorder.push_entity(entity).ok()?;
        Some(RecordedRow(slot))
    })
}

/// Mark the row `row` (from [`record_row`]) names as an endpoint the RUNTIME
/// created for its own use. The recording RMW backend calls this when the
/// runtime reports its own entity through the C vtable's
/// `*_mark_runtime_created` slots, right after creating it. `false` when no
/// row is there.
#[must_use]
pub fn mark_runtime_created(row: RecordedRow) -> bool {
    state().with(|st| st.recorder.mark_runtime_created(row.0))
}

/// Record a parameter the current node DECLARED, with the
/// type and default the code passed.
///
/// Fed by `nros-cpp`'s `on_param_declare` hook, which sits on the
/// `nros_cpp_node_declare_param_*` family: C++ has no way to declare a
/// parameter that does not cross that ABI, so what lands here is complete by
/// construction. Before this hook existed `parameters: []` in a C++ sidecar
/// meant "nobody looked", not "this node declares none".
///
/// Same refusal contract as [`record_entity`]: `false` when no node is open or
/// the recorder is full, never a silent drop.
#[must_use]
pub fn record_parameter(name: &str, value: &crate::ParameterValue) -> bool {
    let Ok(default) = ParameterDefault::from_value(value) else {
        state().with(|st| st.recorder.break_parameter_declarations());
        return false;
    };
    state().with(|st| {
        let Some(node_id) = st.current_node.clone() else {
            // Issue 2964 -- a declaration nobody could attribute.
            st.recorder.break_parameter_declarations();
            return false;
        };
        push_parameter(st, node_id, name, value.param_type(), default)
    })
}

// Issue 2670.
/// Record a parameter that Rust code declared through one of
/// `nros-node`'s own routes, on the node the declaration NAMED.
///
/// Those routes name their node by id, not through the current-node cursor,
/// so the row is attributed by name and namespace, and the cursor is left as
/// it was. A node that no hook opened (one built with
/// `Executor::node_builder(..).build()`) is opened here, so the parameter is
/// still counted; it records domain 0, because the node table holds none.
/// With no `value` (the typed builder, observed before any `.default(..)`),
/// the default is the type's zero, which the census does not compare.
#[must_use]
pub fn record_parameter_declared_on(
    node_name: &str,
    node_namespace: &str,
    name: &str,
    value: Option<&crate::ParameterValue>,
    parameter_type: crate::ParameterType,
) -> bool {
    let default = match value {
        Some(v) => ParameterDefault::from_value(v),
        None => ParameterDefault::for_type(parameter_type),
    };
    let Ok(default) = default else {
        state().with(|st| st.recorder.break_parameter_declarations());
        return false;
    };
    let previous = state().with(|st| st.current_node.clone());
    if !begin_node(node_name, node_namespace, 0) {
        state().with(|st| st.recorder.break_parameter_declarations());
        return false;
    }
    state().with(|st| {
        let node_id = String::from(node_name);
        let recorded = push_parameter(st, node_id, name, parameter_type, default);
        st.current_node = previous;
        recorded
    })
}

fn push_parameter(
    st: &mut State,
    node_id: String,
    name: &str,
    parameter_type: crate::ParameterType,
    default: ParameterDefault,
) -> bool {
    {
        st.seq += 1;
        let id = alloc::format!("{}#{}", name, st.seq);
        let spec = EntityMetadataSpec {
            id: EntityId::new(&id),
            node_id: NodeId::new(&node_id),
            kind: EntityKind::Parameter,
            source_name: name,
            type_name: "",
            type_hash: "",
            qos: crate::QoSProfile::default(),
        };
        let Ok(mut entity) = entity_metadata(spec) else {
            st.recorder.break_parameter_declarations();
            return false;
        };
        entity.parameter_type = Some(parameter_type);
        entity.parameter_default = Some(default);
        let taken = st.recorder.push_entity(entity).is_ok();
        if !taken {
            // Issue 2964 -- the list is now short of what the code declared.
            st.recorder.break_parameter_declarations();
        }
        taken
    }
}

// Issue 2589.
/// The current node READ launch parameter `name`
/// (`NodeContext::param`). A read has no type or default; the row says only
/// that the code looks the name up, which is what claims a contract's
/// `params:` row. `false` when no node is current.
pub fn record_parameter_read(name: &str) -> bool {
    state().with(|st| {
        let Some(node_id) = st.current_node.clone() else {
            return false;
        };
        st.seq += 1;
        let id = alloc::format!("{}#{}", name, st.seq);
        let spec = EntityMetadataSpec {
            id: EntityId::new(&id),
            node_id: NodeId::new(&node_id),
            kind: EntityKind::Parameter,
            source_name: name,
            type_name: "",
            type_hash: "",
            qos: crate::QoSProfile::default(),
        };
        let Ok(mut entity) = entity_metadata(spec) else {
            return false;
        };
        entity.parameter_read = true;
        st.recorder.push_entity(entity).is_ok()
    })
}

/// Start hearing what each subscription REGISTRATION says about
/// its own delivery shape.
///
/// Called once by a probe before the component's declaration path runs.
/// Idempotent, and safe to call in a process that registers nothing.
///
/// # Why this is an observation and not a second opinion
///
/// The fact is [`SubscriptionRequest::in_place_capable`][cap] — stated at each
/// of the eleven registration entry points, consumed at the one site that reads
/// `supports_process_in_place`. Nothing outside the executor can derive it: the
/// sizing descriptor used to infer it from the entry's LANGUAGE, which is wrong
/// for nine of the eleven. So the probe RUNS the
/// registration and the registration says.
///
/// A row that nothing observed keeps `None`, and every consumer refuses on it.
/// That is the honest state of the Rust producer's own road, which declares
/// against a recording `NodeContext` and opens no executor at all.
///
/// [cap]: https://docs.rs/nros-node
pub fn listen_for_registrations() {
    // GitHub #7825 -- arming the recorder is what makes this process a
    // recording run; every census funnel and the backend's session open reach
    // here before anything registers.
    nros_node::executor::registration_observer::mark_recording_run();
    #[cfg(feature = "lifecycle-services")]
    listen_for_lifecycle_registrations();
    #[cfg(feature = "param-store")]
    listen_for_parameter_declarations();
    listen_for_descriptor_text();
    listen_for_executor_settings();
    // Issue 2681 -- a node the imperative Rust builder creates opens its row,
    // as `census_hooks::on_node_create` does for every other route. It records
    // domain 0, because the builder holds none (the 2670 rule).
    nros_node::executor::registration_observer::set_node_create_observer(|reg| {
        if !begin_node(reg.name, reg.namespace, 0) && crate::census_hooks::recording_run() {
            nros_log::log_warn!(
                nros_log::get_logger("nros::metadata_mode"),
                "node `{}` (namespace `{}`) could not be recorded: the recorder is full, so \
                 the census under-counts this image's nodes",
                reg.name,
                reg.namespace
            );
        }
    });
    // #5778 -- every timer and guard condition, whichever route created it:
    // the executor's slot primitives report each one here, once. GitHub #7600:
    // device event sources too.
    nros_node::executor::registration_observer::set_callback_slot_observer(|reg| {
        use crate::node_metadata::TimerKind;
        use nros_node::executor::registration_observer::CallbackSlotKind as K;
        let kind = match reg.kind {
            K::GuardCondition => TimerKind::GuardCondition,
            K::Wall => TimerKind::Wall,
            K::Clock => TimerKind::Clock,
            K::Oneshot => TimerKind::Oneshot,
            K::InGroup => TimerKind::InGroup,
            K::Device => TimerKind::Device,
        };
        crate::census_hooks::on_callback_slot(kind, reg.seq, reg.period_ms);
    });
    // GitHub #6693 -- the group the executor placed each subscription and
    // timer in, reported by the registration once the group is recorded.
    //
    // GitHub #7404 -- a placement no row takes is a callback whose group the
    // build cannot state. Nothing downstream could refuse it, because the
    // sidecar would hold no trace of it, so a census run stops HERE, naming
    // the callback (the 2026-12-15 ruling: refuse an unattributable callback).
    // Outside a census run (every host image links `metadata-mode`) no
    // sidecar is written, so a miss changes nothing and is dropped.
    nros_node::executor::registration_observer::set_group_observer(|reg| {
        if !record_group(reg) && crate::census_hooks::recording_run() {
            panic!("nros metadata-mode: {}", unattributed_placement(&reg));
        }
    });
    nros_node::executor::registration_observer::set_observer(|reg| {
        // A dropped `false` here is a fact silently lost, which is the shape
        // every other recorder entry point is `#[must_use]` against. It is NOT
        // fatal: a registration with no recorded row is a subscription the
        // backend did not record (a second executor, a test harness), and the
        // consumer's refusal is the right outcome — so this reports and carries
        // on rather than panicking inside a registration.
        let buffered = if reg.claims_closure_buffer {
            crate::node_metadata::BufferedRow::Unbounded
        } else {
            crate::node_metadata::BufferedRow::TypedBound
        };
        // Issue 1305 — the miss is news only in a CENSUS run. `metadata-mode`
        // is linked into every generated host image (`nros-board-linux/
        // census`, issue 1419) and `begin_node` arms this observer on a normal
        // boot too, where no backend records subscription rows, so the join
        // fails every time: it logged one warning per subscription on every
        // boot of every host image. The join is still attempted (a harness
        // that drives the recorder directly reads its answer).
        // The registration reports the RESOLVED topic; the row the recording
        // backend filed for it carries the name as the code wrote it when the
        // binding staged one (`nros_rmw_cffi::written_name`), so the join keys
        // on that spelling. The observer runs inside the registration, while
        // the spelling is still staged.
        #[cfg(feature = "rmw-cffi")]
        let mut written_buf = [0u8; nros_rmw_cffi::written_name::LOOKUP_LEN];
        #[cfg(feature = "rmw-cffi")]
        let topic =
            nros_rmw_cffi::written_name::lookup(reg.topic, &mut written_buf).unwrap_or(reg.topic);
        #[cfg(not(feature = "rmw-cffi"))]
        let topic = reg.topic;
        if !record_subscription_registration_joined(
            topic,
            reg.topic,
            reg.type_name,
            reg.in_place_capable,
            buffered,
        ) && crate::census_hooks::recording_run()
        {
            nros_log::log_warn!(
                nros_log::get_logger("nros::metadata_mode"),
                "registration of `{}` ({}) matched no recorded subscription row; its \
                 registration path stays refused",
                reg.topic,
                reg.type_name
            );
        }
    });
}

/// RFC-0128 D2 (phase-554 W2.b) -- start hearing which nodes' own code
/// registers a lifecycle state machine. Armed beside
/// [`listen_for_registrations`]'s subscription sink, from the same place.
// Issue 2670.
/// Hear a parameter that Rust code declared through
/// `nros-node`'s own routes, which cannot call `census_hooks::on_param_declare`.
///
/// Same refusal rule as `on_param_declare`: a declaration the recorder could
/// not take is a census that under-counts, so in a census run it is fatal.
/// Outside one (every host image links `metadata-mode`) a miss changes nothing
/// the build reads, so it is dropped.
#[cfg(feature = "param-store")]
fn listen_for_parameter_declarations() {
    // Issue 2964 -- every declaration route this image links now reports:
    // the C, C++ and declarative Rust routes through `on_param_declare`, the
    // imperative Rust routes through the observer below. So the sidecar may
    // say its `parameters` list is whole, until something breaks that.
    state().with(|st| st.recorder.arm_parameter_declarations());
    nros_node::executor::registration_observer::set_undeclared_parameters_observer(|_reg| {
        state().with(|st| st.recorder.break_parameter_declarations());
    });
    nros_node::executor::registration_observer::set_parameter_declare_observer(|reg| {
        if !record_parameter_declared_on(
            reg.node_name,
            reg.node_namespace,
            reg.name,
            reg.value,
            reg.parameter_type,
        ) && crate::census_hooks::recording_run()
        {
            panic!(
                "nros metadata-mode: recorder rejected parameter `{}` of node `{}` \
                 (namespace `{}`) -- a census built from this sidecar would say the \
                 node declares fewer than it does",
                reg.name, reg.node_name, reg.node_namespace
            );
        }
    });
}

// GitHub #6713.
/// Hear what the code sets on its executors -- each open, and each semantics
/// or trigger it sets -- so the sidecar states the facts that decide whether
/// an arrival waits one more pass. Armed as a watch over the components'
/// registration; a census that runs the whole program says so with
/// [`watch_whole_program`].
fn listen_for_executor_settings() {
    state().with(|st| st.recorder.arm_executor_watch(false));
    nros_node::executor::registration_observer::set_executor_setting_observer(|setting| {
        use nros_node::executor::registration_observer::ObservedExecutorSetting as S;
        state().with(|st| match setting {
            S::Opened => st.recorder.observe_executor_opened(),
            S::Semantics {
                logical_execution_time,
            } => st
                .recorder
                .observe_executor_semantics(logical_execution_time),
            S::Trigger { any } => st.recorder.observe_executor_trigger(any),
            S::WakeSource => st.recorder.observe_executor_wake_source(),
        });
    });
}

/// Start the executor watch afresh over the components' registration: what
/// the probe's own setup opened before it is not the code's.
pub fn restart_executor_watch() {
    state().with(|st| {
        st.recorder.clear_executor_watch();
        st.recorder.arm_executor_watch(false);
    });
}

/// What the executor watch saw, or `None` when nothing watched.
pub fn executor_settings_seen() -> Option<crate::node_metadata::ExecutorWatch> {
    state().with(|st| st.recorder.executor_watch())
}

/// This run executes the image's own program (a census), not only its
/// components' registration: the executors the sidecar reports are the
/// image's. Called by each census funnel before the program opens one.
pub fn watch_whole_program() {
    listen_for_executor_settings();
    state().with(|st| st.recorder.arm_executor_watch(true));
}

// Issue 2650.
/// Hear the length of every parameter description and constraints text the
/// code sets, and mark the recorder as watching, so its sidecar states the
/// longest of each (`0` when there is none) instead of saying nothing.
fn listen_for_descriptor_text() {
    state().with(|st| st.recorder.arm_descriptor_text());
    nros_params::descriptor_text_observer::set_descriptor_text_observer(|text, len| {
        let constraints = matches!(
            text,
            nros_params::descriptor_text_observer::DescriptorText::Constraints
        );
        state().with(|st| st.recorder.observe_descriptor_text(constraints, len));
    });
}

#[cfg(feature = "lifecycle-services")]
fn listen_for_lifecycle_registrations() {
    nros_node::executor::registration_observer::set_lifecycle_observer(|reg| {
        // Same reporting rule as a subscription miss: a registration that
        // names no recorded node is news only in a census run.
        if !record_lifecycle_registration(reg.name, reg.namespace)
            && crate::census_hooks::recording_run()
        {
            nros_log::log_warn!(
                nros_log::get_logger("nros::metadata_mode"),
                "lifecycle registration of node `{}` (namespace `{}`) matched no recorded \
                 node; the build will treat it as a plain node",
                reg.name,
                reg.namespace
            );
        }
    });
}

/// Mark the recorded node `name` in `namespace` as code-managed. See
/// [`MetadataRecorder::observe_lifecycle_registration`].
#[must_use]
pub fn record_lifecycle_registration(name: &str, namespace: &str) -> bool {
    state().with(|st| st.recorder.observe_lifecycle_registration(name, namespace))
}

/// Attach one observed registration fact to the subscription row it belongs to.
///
/// See [`MetadataRecorder::observe_subscription_registration`] for the join and
/// its refusal contract.
#[must_use]
pub fn record_subscription_registration(
    source_name: &str,
    type_name: &str,
    in_place_capable: bool,
    buffered_row: crate::node_metadata::BufferedRow,
) -> bool {
    state().with(|st| {
        st.recorder.observe_subscription_registration(
            source_name,
            type_name,
            in_place_capable,
            buffered_row,
        )
    })
}

// GitHub #7404.
/// [`record_subscription_registration`] for the registration in progress:
/// `source_name` is the topic as written (the row's key), `resolved_topic` as
/// the executor resolved it (the key its group placement will carry). The row
/// joined is remembered for that placement, and a miss forgets any earlier one,
/// so a placement never lands on the row of a registration before it.
fn record_subscription_registration_joined(
    source_name: &str,
    resolved_topic: &str,
    type_name: &str,
    in_place_capable: bool,
    buffered_row: crate::node_metadata::BufferedRow,
) -> bool {
    state().with(|st| {
        let row = st.recorder.observe_subscription_registration_row(
            source_name,
            type_name,
            in_place_capable,
            buffered_row,
        );
        st.joined_subscription = row.map(|row| JoinedSubscription {
            resolved_topic: String::from(resolved_topic),
            type_name: String::from(type_name),
            row,
        });
        row.is_some()
    })
}

// GitHub #7404.
/// What a census run says when a group placement matched no row: the node
/// and the callback, which is what the author needs to find the registration.
fn unattributed_placement(
    reg: &nros_node::executor::registration_observer::ObservedGroupMembership<'_>,
) -> String {
    use nros_node::executor::registration_observer::GroupedCallback;
    let callback = match reg.callback {
        GroupedCallback::Subscription { topic, type_name } => {
            alloc::format!("the subscription on `{topic}` ({type_name})")
        }
        GroupedCallback::Timer { seq } => alloc::format!("timer {seq}"),
    };
    alloc::format!(
        "{callback} on node `{}` (namespace `{}`) was placed in group {}, and no recorded \
         row matches it, so the census cannot say which callback group it is in. A build \
         that cannot attribute a callback to its group refuses it",
        reg.name,
        reg.namespace,
        match reg.group {
            Some(g) => alloc::format!("`{g}`"),
            None => String::from("the node's default"),
        },
    )
}

// GitHub #6693.
/// Record one group placement onto its subscription or timer
/// row. `false` when no row matches, or a name does not fit the recorder.
fn record_group(
    reg: nros_node::executor::registration_observer::ObservedGroupMembership<'_>,
) -> bool {
    use crate::node_metadata::{MetadataString, ObservedGroup};
    use nros_node::executor::registration_observer::GroupedCallback;
    let ns = reg.namespace.trim_end_matches('/');
    let fqn = if ns.is_empty() {
        alloc::format!("/{}", reg.name)
    } else if ns.starts_with('/') {
        alloc::format!("{ns}/{}", reg.name)
    } else {
        alloc::format!("/{ns}/{}", reg.name)
    };
    let Ok(node) = MetadataString::try_from(fqn.as_str()) else {
        return false;
    };
    let group = match reg.group {
        Some(g) => match MetadataString::try_from(g) {
            Ok(g) => Some(g),
            Err(_) => return false,
        },
        None => None,
    };
    let observed = ObservedGroup { node, group };
    state().with(|st| match reg.callback {
        // GitHub #7404 -- the row this registration joined, when it is the
        // one the placement is about. Joining by name is the fallback for a
        // route whose join happened elsewhere, and it compares like with like
        // only where the written and resolved names agree.
        GroupedCallback::Subscription { topic, type_name } => match st.joined_subscription.take() {
            Some(j) if j.resolved_topic == topic && j.type_name == type_name => {
                st.recorder.observe_subscription_group_at(j.row, observed)
            }
            _ => st
                .recorder
                .observe_subscription_group(topic, type_name, observed),
        },
        GroupedCallback::Timer { seq } => st
            .recorder
            .observe_timer_group(&alloc::format!("timer{seq}"), observed),
    })
}

// Issue 2650.
/// The longest `description` and `additional_constraints` this
/// module's recorder heard, `None` for one it never watched. Read by
/// `record_node_metadata_watching_prose` (feature `probe-descriptor-text`):
/// opening a node here
/// re-installs this module's observer over that entry's, so in a build with
/// both, this is where the lengths landed.
pub fn descriptor_text_seen() -> (Option<usize>, Option<usize>) {
    state().with(|st| {
        (
            st.recorder.description_max_len(),
            st.recorder.constraints_max_len(),
        )
    })
}

// Issue 2964.
/// The parameter watch as this module's recorder saw it, and how many parameter
/// rows it holds. In a build with both, opening a node re-installs this
/// module's observers over the Rust probe harness's, and every declaration
/// route (the imperative ones included) records here, so this is where the
/// harness learns whether its own rows were the whole set.
pub fn parameter_declarations_seen() -> (Option<bool>, usize) {
    state().with(|st| {
        (
            st.recorder.parameter_declarations_watched(),
            st.recorder.parameter_count(),
        )
    })
}

/// Serialize everything recorded so far, through the one schema emitter.
pub fn to_json(export: &SourceMetadataExport<'_>) -> Result<String, core::fmt::Error> {
    state().with(|st| st.recorder.to_source_metadata_json(export))
}

/// Entities recorded so far — for adapter tests and the probe's own sanity
/// check ("a component that declared nothing is a bug, not an empty sidecar").
pub fn entity_count() -> usize {
    state().with(|st| st.recorder.entities().len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_metadata::EntityKind;

    /// The recorder is process-global by design, so tests that touch it cannot
    /// run concurrently under cargo's thread-per-test harness. Serialize them
    /// rather than making the production type carry a test-only mode.
    // `std::sync::Mutex`, NOT the portable one the module now uses: these tests
    // genuinely contend (cargo runs them on a thread each) and hold the lock
    // across a whole test body, which is exactly the case a spin lock is wrong
    // for. Production never contends — see the module doc.
    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn sidecar() -> String {
        to_json(&crate::node_metadata::SourceMetadataExport::new(
            "pkg", "comp",
        ))
        .unwrap()
    }

    // GitHub #7825.
    /// A production run of an image built with `metadata-mode` (every generated
    /// host image) records nothing, arms nothing, and boots with names the
    /// recorder would refuse; once something arms the recorder, the same hooks
    /// record.
    #[test]
    fn a_production_run_records_nothing_and_a_long_node_name_boots() {
        use crate::census_hooks as hooks;
        use nros_node::executor::registration_observer as obs;
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        obs::clear_recording_run_for_test();
        if cfg!(feature = "env") && hooks::recording_run() {
            panic!("this test needs a process whose $NROS_RMW is not the recorder");
        }
        let long = "n".repeat(crate::node_metadata::METADATA_STRING_CAPACITY + 8);
        // Each of these panicked in a production run before the fix.
        hooks::on_node_create(&long, "/", 0);
        hooks::on_param_declare(&long, &crate::ParameterValue::Bool(true));
        hooks::on_param_read(&long);
        hooks::on_polling_subscription("/chatter", "std_msgs/msg/String", false);
        assert_eq!(entity_count(), 0, "a production run recorded an entity");
        assert!(
            !has_current_node(),
            "a production run opened a recorded node"
        );
        assert!(
            !hooks::recording_run(),
            "a production run armed the recorder (and its registration observers)"
        );
        // Armed, the same hook records.
        listen_for_registrations();
        hooks::on_node_create("talker", "/", 0);
        assert!(has_current_node(), "an armed run did not record its node");
        reset();
    }

    // GitHub #7731.
    /// A staged source location lands on every row recorded under it, as the
    /// row's callback source, which is the one a census emits; the outer of
    /// two nested scopes answers, and a row recorded after the scope keeps the
    /// empty source.
    #[test]
    fn a_staged_source_location_is_the_recorded_callbacks_source() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("ticker", "/", 0));
        {
            let _outer = SourceScope::enter(Some(("src/ticker.c", 42)));
            let _inner = SourceScope::enter(Some(("src/other.c", 7)));
            assert!(record_entity(
                EntityKind::Timer,
                "timer0",
                "",
                Some("timer0"),
                Some(100)
            ));
        }
        assert!(record_entity(
            EntityKind::Timer,
            "timer1",
            "",
            Some("timer1"),
            Some(100)
        ));
        let json = sidecar();
        let callbacks = &json[json.find("\"callbacks\":[").expect("callbacks")..];
        assert!(callbacks.contains(r#""id":"timer0","#), "{callbacks}");
        assert!(
            callbacks.contains(r#""source":{"artifact":"src/ticker.c","line":42,"column":null}"#),
            "the outer scope's location is the timer's: {callbacks}"
        );
        assert!(
            !callbacks.contains("src/other.c"),
            "a nested scope is refused: {callbacks}"
        );
        assert!(
            callbacks.contains(r#""source":{"artifact":"","line":null,"column":null}"#),
            "a row recorded after the scope keeps the empty source: {callbacks}"
        );
        assert!(!SourceScope::enter(None).owns);
        reset();
    }

    // Issue 2650.
    /// The three states of descriptor prose a sidecar can state, which the
    /// knob derivation tells apart: nobody watched (no key, so the knob is
    /// unknown), watched and saw none (`0`), and watched and saw text (the
    /// longest length, before truncation). Description and constraints are
    /// kept apart, because each has its own knob.
    #[test]
    fn descriptor_text_is_stated_only_when_watched() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        // `begin_node` arms the watch, so take a recorder that never did.
        reset();
        assert!(begin_node("n", "/", 0));
        state().with(|st| st.recorder = MetadataRecorder::new());
        let json = sidecar();
        assert!(
            !json.contains("parameter_description_max_len")
                && !json.contains("parameter_constraints_max_len"),
            "an unwatched recorder says nothing about prose: {json}"
        );

        reset();
        listen_for_registrations();
        let json = sidecar();
        assert!(
            json.contains("\"parameter_description_max_len\":0,")
                && json.contains("\"parameter_constraints_max_len\":0,"),
            "watched, none set: {json}"
        );

        let mut d = crate::ParameterDescriptor::new("p", crate::ParameterType::Integer).unwrap();
        d.set_description("eleven char");
        let long = "d".repeat(nros_params::MAX_PARAM_DESCRIPTION_LEN + 3);
        d.set_description(&long);
        d.set_description("short");
        d.set_additional_constraints("0 < x");
        let json = sidecar();
        let want = alloc::format!(
            "\"parameter_description_max_len\":{},",
            nros_params::MAX_PARAM_DESCRIPTION_LEN + 3
        );
        assert!(
            json.contains(&want),
            "the longest description, before truncation: {json}"
        );
        assert!(
            json.contains("\"parameter_constraints_max_len\":5,"),
            "constraints counted on their own: {json}"
        );
        reset();
    }

    /// Issue 1419 -- a sched-task Rust entry runs a component's `register()` once
    /// per sched task executor, so the SAME node is opened once per sched task. Re-opening
    /// makes it current again: one node row, holding the union of what each
    /// sched task declared. Red before (measured): the second `begin_node` returned
    /// false, which the hook turns into a panic on tier 2.
    #[test]
    fn reopening_a_node_makes_it_current_again() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("ctrl", "/", 0));
        assert!(record_entity(
            EntityKind::Timer,
            "t0",
            "",
            Some("t0"),
            Some(10)
        ));
        assert!(begin_node("telem", "/", 0));
        assert!(
            begin_node("ctrl", "/", 0),
            "a re-opened node is not a failure"
        );
        assert!(record_entity(
            EntityKind::Timer,
            "t1",
            "",
            Some("t1"),
            Some(20)
        ));
        let json = to_json(&SourceMetadataExport::new("p", "c")).expect("serialize");
        assert_eq!(
            json.matches("\"source_default_name\":\"ctrl\"").count(),
            1,
            "one node row, not two: {json}"
        );
        let ctrl = &json[json.find("\"source_default_name\":\"ctrl\"").unwrap()
            ..json.find("\"source_default_name\":\"telem\"").unwrap()];
        assert!(
            ctrl.contains("\"period_ms\":10,") && ctrl.contains("\"period_ms\":20,"),
            "both sched tasks' timers on the one node: {ctrl}"
        );
        reset();
    }

    /// Issue 2589 -- a read is a parameter row of its own, attributed to the
    /// current node and marked `"read": true`, so the census can tell it from
    /// a declaration.
    #[test]
    fn a_parameter_read_is_recorded_as_a_read() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(
            !record_parameter_read("period_ms"),
            "no current node, nothing to attribute the read to"
        );
        assert!(begin_node("talker", "/", 0));
        assert!(record_parameter_read("period_ms"));
        let json = to_json(&SourceMetadataExport::new("p", "c")).expect("serialize");
        assert!(
            json.contains("\"name\":\"period_ms\"") && json.contains("\"read\":true"),
            "{json}"
        );
        reset();
    }

    /// Issue 2166 -- Autoware's trajectory follower declares 149 parameters,
    /// 7 subscriptions, 4 publishers and a timer, and every parameter is an
    /// entity row. The recorder held 32 rows, so the probe panicked
    /// (`recorder rejected parameter`) and `nros configure` reported `no
    /// producer`. Under `alloc`, which every probe has, the recorder grows:
    /// 200 parameters, 40 distinct timer callbacks (past the old 32 callback
    /// slots) and two endpoints all record, and the sidecar lists every one.
    #[test]
    fn a_component_past_the_old_32_row_default_records_every_declaration() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("controller", "/", 0));
        assert!(record_entity(
            EntityKind::Subscription,
            "/trajectory",
            "std_msgs/msg/Int32",
            Some("on_trajectory"),
            None
        ));
        assert!(record_entity(
            EntityKind::Publisher,
            "/control_cmd",
            "std_msgs/msg/Int32",
            None,
            None
        ));
        for i in 0..40 {
            assert!(
                record_entity(
                    EntityKind::Timer,
                    &alloc::format!("tick{i}"),
                    "",
                    Some(&alloc::format!("tick{i}")),
                    Some(100)
                ),
                "timer {i} refused"
            );
        }
        for i in 0..200 {
            assert!(
                record_parameter(
                    &alloc::format!("p{i}"),
                    &crate::ParameterValue::from_double(i as f64)
                ),
                "parameter {i} refused: the recorder must not cap a host probe"
            );
        }
        assert_eq!(entity_count(), 242);
        let json = to_json(&SourceMetadataExport::new("p", "c")).expect("serialize");
        for i in [0, 31, 32, 199] {
            assert!(
                json.contains(&alloc::format!("\"p{i}\"")),
                "parameter p{i} missing from the sidecar"
            );
        }
        // Each distinct timer callback gets its own slot, numbered in order:
        // the last of 41 callbacks (on_trajectory + 40 ticks) is slot 40.
        // Before, the slot count stopped at the 32nd distinct callback.
        let timers = &json[json.find("\"timers\":").expect("array")..];
        let timers = &timers[..timers.find(']').unwrap()];
        assert_eq!(timers.matches("\"period_ms\":100").count(), 40, "{timers}");
        assert!(
            json.contains("\"callback_slot\":40"),
            "the 41st distinct callback is slot 40: {json}"
        );
        reset();
    }

    /// The C++ shape that motivates phase-307 and 308 together: one
    /// subscription the SystemModel can see, plus timers it cannot. Recorded
    /// through the shared recorder, emitted by the shared serializer.
    ///
    /// Serialized with `language: "cpp"` — which was a hardcoded `"rust"`
    /// literal until this phase, because Rust was the only producer.
    #[test]
    fn records_a_cpp_component_through_the_shared_serializer() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("cpp_talker", "/", 0));
        assert!(record_entity(
            EntityKind::Subscription,
            "/chatter",
            "std_msgs/msg/Int32",
            Some("on_chatter"),
            None
        ));
        for i in 0..5 {
            assert!(record_entity(
                EntityKind::Timer,
                &alloc::format!("tick{i}"),
                "",
                Some(&alloc::format!("tick{i}")),
                Some(100)
            ));
        }
        assert_eq!(entity_count(), 6);

        let export = SourceMetadataExport::new("talker_pkg", "cpp_talker")
            .executable("cpp_talker")
            .language("cpp");
        let json = to_json(&export).expect("serialize");
        assert!(json.contains("\"language\":\"cpp\""), "got: {json}");
        assert!(json.contains("\"package\":\"talker_pkg\""), "got: {json}");
        assert!(
            json.contains("\"executable\":\"cpp_talker\""),
            "got: {json}"
        );
        // Five timers, one subscription — the counts the sizing bake reads.
        assert_eq!(json.matches("\"period_ms\"").count(), 5, "got: {json}");
        assert!(json.contains("\"subscribers\":[{"), "got: {json}");
        reset();
    }

    /// issue 0900 — the CLIENT halves reach the sidecar.
    ///
    /// `record_entity` has always accepted `ActionClient`/`ServiceClient`, and
    /// the serializer dropped them: a sidecar described only what a component
    /// SERVES. The executor arena is sized from the client count, so the
    /// omission had a size cost (74,240 vs 16,384 bytes) and not merely a
    /// descriptive one. (phase-392 W6: this used to add "on the task stack",
    /// which was inherited from 0900 and false since phase-271 — the arena is
    /// borrowed from caller-supplied backing, a `.bss` static on every entry
    /// path. The size cost is real; the placement claim was not.)
    #[test]
    fn client_entities_reach_the_sidecar() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("client_node", "/", 0));
        assert!(record_entity(
            EntityKind::ActionClient,
            "/fibonacci",
            "example_interfaces/action/Fibonacci",
            None,
            None
        ));
        assert!(record_entity(
            EntityKind::ServiceClient,
            "/add_two_ints",
            "example_interfaces/srv/AddTwoInts",
            None,
            None
        ));
        let export = SourceMetadataExport::new("client_pkg", "client_node").language("rust");
        let json = to_json(&export).expect("serialize");
        assert!(json.contains("\"action_clients\":[{"), "got: {json}");
        assert!(json.contains("\"service_clients\":[{"), "got: {json}");
        // A client registers no callbacks. The server writers emit a
        // `callback`/`goal_callback` field; the client writer must not, which is
        // why it is a separate function rather than a reused one.
        let tail = &json[json.find("\"action_clients\"").expect("array")..];
        let end = tail.find(']').expect("array end");
        assert!(
            !tail[..end].contains("callback"),
            "a client must carry no callback field: {}",
            &tail[..end]
        );
        reset();
    }

    /// phase-463 W1 -- the whole truth reaches the sidecar: the QoS an
    /// endpoint was created with, a timer's kind, a guard condition under its
    /// own kind (still one row of `timers[]`), and a declared parameter with
    /// its type and default.
    ///
    /// Asserted on the SERIALISED form, scoped to the array each fact lives
    /// in, for the reason `client_entities_reach_the_sidecar` gives: the
    /// defects this wave fixes were all in what reached the JSON.
    #[test]
    fn schema_v2_records_qos_timer_kind_guard_and_parameters() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("fixture", "/", 0));
        let depth_one = crate::QoSProfile {
            depth: 1,
            ..crate::QoSProfile::default()
        };
        assert!(record(EntityRecord {
            qos: Some(depth_one),
            callback_id: Some("on_cmd"),
            ..EntityRecord::new(
                EntityKind::Subscription,
                "/control/command/control_cmd",
                "autoware_control_msgs/msg/Control",
            )
        }));
        assert!(record(EntityRecord {
            qos: Some(depth_one),
            ..EntityRecord::new(
                EntityKind::ServiceServer,
                "/system/mrm/operate",
                "tier4_system_msgs/srv/OperateMrm",
            )
        }));
        assert!(record(EntityRecord {
            period_ms: Some(250),
            callback_id: Some("once0"),
            timer_kind: TimerKind::Oneshot,
            ..EntityRecord::new(EntityKind::Timer, "once0", "")
        }));
        assert!(record(EntityRecord {
            callback_id: Some("guard0"),
            timer_kind: TimerKind::GuardCondition,
            ..EntityRecord::new(EntityKind::Timer, "guard0", "")
        }));
        assert!(record_parameter(
            "rate",
            &crate::ParameterValue::from_double(30.0)
        ));
        assert!(record_parameter(
            "use_pull_over",
            &crate::ParameterValue::from_bool(false)
        ));
        // Five entities plus two parameters: parameters are entities in the
        // recorder (one slot of its capacity each) and rows of `parameters[]`
        // in the sidecar, never of a node's entity arrays.
        assert_eq!(entity_count(), 6);

        let export = SourceMetadataExport::new("fixture_pkg", "fixture").language("cpp");
        let json = to_json(&export).expect("serialize");
        // READ, not restated -- phase-457 W3 moved the version to 3 and this
        // literal is what noticed. The schema is ADDITIVE, so a v2 fact reaching
        // the sidecar is a claim about the CURRENT version, not about the number
        // 2; pinning the number here would make every additive bump edit a test
        // whose subject did not move.
        assert!(
            json.contains(&alloc::format!(
                "\"version\":{}",
                crate::node_metadata::SOURCE_METADATA_SCHEMA_VERSION
            )),
            "got: {json}"
        );

        let subs = &json[json.find("\"subscribers\":").expect("array")..];
        let subs = &subs[..subs.find(']').unwrap()];
        assert!(
            subs.contains("\"depth\":1"),
            "the QoS the endpoint was created with must reach the row: {subs}"
        );
        let services = &json[json.find("\"services\":").expect("array")..];
        let services = &services[..services.find(']').unwrap()];
        assert!(
            services.contains("\"qos\":{") && services.contains("\"depth\":1"),
            "v2 carries qos on every endpoint kind: {services}"
        );
        let timers = &json[json.find("\"timers\":").expect("array")..];
        let timers = &timers[..timers.find(']').unwrap()];
        assert!(
            timers.contains("\"kind\":\"oneshot\",\"period_ms\":250"),
            "the timer kind sits beside the period: {timers}"
        );
        assert!(
            timers.contains("\"kind\":\"guard_condition\""),
            "a guard condition is a timers[] row under its own kind: {timers}"
        );
        assert_eq!(
            timers.matches("\"kind\":").count(),
            2,
            "one timer, one guard condition, one slot each: {timers}"
        );
        let params = &json[json.find("\"parameters\":").expect("array")..];
        let params = &params[..params.find(']').unwrap()];
        assert!(
            params.contains("\"name\":\"rate\",\"type\":\"double\",\"default\":30.0"),
            "the declared type and the code default: {params}"
        );
        assert!(
            params.contains("\"name\":\"use_pull_over\",\"type\":\"bool\",\"default\":false"),
            "got: {params}"
        );
        reset();
    }

    /// A parameter recorded with no open node is refused like any entity.
    #[test]
    fn parameters_without_a_node_are_refused() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(!record_parameter(
            "rate",
            &crate::ParameterValue::from_double(30.0)
        ));
        assert_eq!(entity_count(), 0);
        reset();
    }

    /// An entity recorded with no open node is a bug in the adapter, and must
    /// be refused rather than silently attributed or dropped — a dropped entity
    /// is an under-sized executor at boot.
    #[test]
    fn entities_without_a_node_are_refused() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(!record_entity(
            EntityKind::Timer,
            "tick",
            "",
            Some("tick"),
            Some(10)
        ));
        assert_eq!(entity_count(), 0);
        reset();
    }

    /// phase-457 W3 — a subscription nothing observed carries NO registration
    /// fact, and the sidecar says so by omitting the key.
    ///
    /// The whole point: an absent `in_place` is a refusal, and a consumer that
    /// read it as `false` would state a registration path nobody measured. This
    /// is also the state of every row the RUST producer writes, which declares
    /// against a recording `NodeContext` and opens no executor.
    #[test]
    fn an_unobserved_subscription_carries_no_registration_fact() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("fixture", "/", 0));
        assert!(record(EntityRecord {
            callback_id: Some("on_chatter"),
            ..EntityRecord::new(EntityKind::Subscription, "/chatter", "std_msgs/msg/String",)
        }));
        let export = SourceMetadataExport::new("fixture_pkg", "fixture").language("rust");
        let json = to_json(&export).expect("serialize");
        assert!(
            !json.contains("\"in_place\""),
            "an unobserved row must omit the key, not state a false: {json}"
        );
        reset();
    }

    /// Issue 2518 -- an entity lands on the node that OWNS it, not on the node
    /// opened last. The interleaved shape: two nodes open, then an entity on
    /// the FIRST. Without an owner the cursor still decides (the fallback).
    #[test]
    fn an_entity_lands_on_its_owning_node_not_the_last_opened() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("first", "/", 0));
        assert!(begin_node("second", "/", 0));
        assert!(record(EntityRecord {
            owner: Some("first"),
            ..EntityRecord::new(EntityKind::Publisher, "/from_first", "std_msgs/msg/String")
        }));
        assert!(record(EntityRecord::new(
            EntityKind::Publisher,
            "/no_owner",
            "std_msgs/msg/String"
        )));
        // An owner no hook opened is not guessed: the cursor decides.
        assert!(record(EntityRecord {
            owner: Some("never_opened"),
            ..EntityRecord::new(
                EntityKind::Publisher,
                "/unknown_owner",
                "std_msgs/msg/String"
            )
        }));
        let export = SourceMetadataExport::new("fixture_pkg", "fixture").language("cpp");
        let json = to_json(&export).expect("serialize");
        // The node rows, in declaration order: `first` up to `second`, then
        // `second` to the end. Keyed on the node's own row, not any `{"id":`,
        // which entities carry too.
        let at = |id: &str| {
            json.find(&alloc::format!("{{\"id\":\"{id}\",\"declaration_slot\""))
                .unwrap_or_else(|| panic!("no node row {id}: {json}"))
        };
        let (a, b) = (at("first"), at("second"));
        let (first, second) = (&json[a..b], &json[b..]);
        assert!(first.contains("/from_first"), "the owner's row: {json}");
        assert!(
            !second.contains("/from_first"),
            "not the last-opened node's: {json}"
        );
        assert!(second.contains("/no_owner"), "no owner: the cursor: {json}");
        assert!(
            second.contains("/unknown_owner"),
            "unopened owner: the cursor: {json}"
        );
        reset();
    }

    /// The observation lands on the row that registered it, and the two
    /// directions are both carried.
    ///
    /// Two subscriptions of the same type on different topics, one from a
    /// borrowed-bytes delivery shape and one from a shape that needs more — the
    /// exact pair that makes an image-wide answer wrong.
    #[test]
    fn an_observed_registration_lands_on_its_own_row() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("fixture", "/", 0));
        for topic in ["/plain", "/with_info"] {
            assert!(record(EntityRecord {
                callback_id: Some("cb"),
                ..EntityRecord::new(EntityKind::Subscription, topic, "std_msgs/msg/String")
            }));
        }
        assert!(record_subscription_registration(
            "/plain",
            "std_msgs/msg/String",
            true,
            crate::node_metadata::BufferedRow::TypedBound
        ));
        assert!(record_subscription_registration(
            "/with_info",
            "std_msgs/msg/String",
            false,
            crate::node_metadata::BufferedRow::Unbounded
        ));
        let export = SourceMetadataExport::new("fixture_pkg", "fixture").language("cpp");
        let json = to_json(&export).expect("serialize");
        let plain = json.find("/plain").expect("row");
        let info = json.find("/with_info").expect("row");
        assert!(
            json[plain..info].contains("\"in_place\":true"),
            "got: {json}"
        );
        assert!(json[info..].contains("\"in_place\":false"), "got: {json}");
        // Issue 1648 -- the buffered row rides the same observation, on the same
        // row, and is not restated across rows.
        assert!(
            json[plain..info].contains("\"buffered\":\"typed_bound\""),
            "got: {json}"
        );
        assert!(
            json[info..].contains("\"buffered\":\"unbounded\""),
            "got: {json}"
        );
        reset();
    }

    // GitHub #7404.
    /// A placement names the topic as the executor RESOLVED it; the row holds
    /// it as the code WROTE it (`input/cmd`, `~/state`). The placement lands
    /// on the row its own registration joined, and a placement with no row
    /// behind it is still refused.
    #[test]
    fn a_placement_lands_on_the_row_its_registration_joined() {
        use nros_node::executor::registration_observer::{
            GroupedCallback, ObservedGroupMembership,
        };
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("gate", "/control", 0));
        let ty = "std_msgs/msg/String";
        for written in ["input/cmd", "~/state"] {
            assert!(record(EntityRecord {
                callback_id: Some("cb"),
                ..EntityRecord::new(EntityKind::Subscription, written, ty)
            }));
        }
        let place = |topic, group| ObservedGroupMembership {
            name: "gate",
            namespace: "/control",
            callback: GroupedCallback::Subscription {
                topic,
                type_name: ty,
            },
            group,
        };
        for (written, resolved, group) in [
            ("input/cmd", "/control/input/cmd", Some("cmd")),
            ("~/state", "/control/gate/state", None),
        ] {
            assert!(record_subscription_registration_joined(
                written,
                resolved,
                ty,
                true,
                crate::node_metadata::BufferedRow::TypedBound
            ));
            assert!(
                record_group(place(resolved, group)),
                "the placement on `{resolved}` finds the `{written}` row"
            );
        }
        let json =
            to_json(&SourceMetadataExport::new("pkg", "gate").language("cpp")).expect("serialize");
        let cmd = json.find("\"input/cmd\"").expect("row");
        let state = json.find("\"~/state\"").expect("row");
        assert!(
            json[cmd..state]
                .contains(r#""registered_group":{"node":"/control/gate","group":"cmd"}"#),
            "got: {json}"
        );
        assert!(
            json[state..].contains(r#""registered_group":{"node":"/control/gate","group":null}"#),
            "got: {json}"
        );

        // A placement whose registration joined no row: nothing takes it.
        assert!(!record_group(place("/control/input/unrecorded", None)));
        reset();
    }

    // GitHub #7404.
    /// What a census run stops with names the node and the callback, and does
    /// not promise a refusal somewhere later.
    #[test]
    fn an_unattributed_placement_names_its_callback() {
        use nros_node::executor::registration_observer::{
            GroupedCallback, ObservedGroupMembership,
        };
        let sub = unattributed_placement(&ObservedGroupMembership {
            name: "gate",
            namespace: "/control",
            callback: GroupedCallback::Subscription {
                topic: "/control/input/cmd",
                type_name: "std_msgs/msg/String",
            },
            group: Some("cmd"),
        });
        for needle in [
            "the subscription on `/control/input/cmd` (std_msgs/msg/String)",
            "node `gate` (namespace `/control`)",
            "group `cmd`",
        ] {
            assert!(sub.contains(needle), "{needle} missing: {sub}");
        }
        assert!(!sub.contains("will refuse"), "{sub}");
        let timer = unattributed_placement(&ObservedGroupMembership {
            name: "gate",
            namespace: "/control",
            callback: GroupedCallback::Timer { seq: 4 },
            group: None,
        });
        assert!(timer.contains("timer 4"), "{timer}");
        assert!(timer.contains("the node's default"), "{timer}");
    }

    /// A second observation does NOT restate the first: it lands on the next
    /// unset row, and an observation matching no waiting row is REFUSED.
    ///
    /// Two subscriptions indistinguishable at this seam — same topic, same type
    /// — are attributed in registration order, which is the only attribution
    /// available. Overwriting would make two disagreeing rows read as one, and
    /// disagreement is the case the field exists for.
    #[test]
    fn observations_fill_rows_in_order_and_refuse_when_none_waits() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        assert!(begin_node("fixture", "/", 0));
        for _ in 0..2 {
            assert!(record(EntityRecord {
                callback_id: Some("cb"),
                ..EntityRecord::new(EntityKind::Subscription, "/dup", "std_msgs/msg/String")
            }));
        }
        assert!(record_subscription_registration(
            "/dup",
            "std_msgs/msg/String",
            true,
            crate::node_metadata::BufferedRow::TypedBound
        ));
        assert!(record_subscription_registration(
            "/dup",
            "std_msgs/msg/String",
            false,
            crate::node_metadata::BufferedRow::Unbounded
        ));
        // A third has no row left to land on.
        assert!(!record_subscription_registration(
            "/dup",
            "std_msgs/msg/String",
            true,
            crate::node_metadata::BufferedRow::TypedBound
        ));
        // And a topic nobody recorded is refused rather than attributed to a
        // neighbour.
        assert!(!record_subscription_registration(
            "/never",
            "std_msgs/msg/String",
            true,
            crate::node_metadata::BufferedRow::TypedBound
        ));
        let export = SourceMetadataExport::new("fixture_pkg", "fixture").language("cpp");
        let json = to_json(&export).expect("serialize");
        assert!(json.contains("\"in_place\":true"), "got: {json}");
        assert!(json.contains("\"in_place\":false"), "got: {json}");
        reset();
    }
}
