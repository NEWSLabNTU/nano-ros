//! Rust component API shared by metadata discovery and generated runtimes.

// phase-483 W3 — the component API (`Component`, `NodeContext`,
// `DeclarativeNode`) registers into a live executor and exists only with
// `rmw-cffi`. Without it this module still carries the metadata vocabulary the
// C/C++ adapters use, and the declaration helpers the component API calls go
// unused.
#![cfg_attr(not(feature = "rmw-cffi"), allow(unused_imports, dead_code))]

use core::marker::PhantomData;

#[cfg(feature = "param-store")]
use nros_params::ParameterServerOps as _; // phase-515 R10 stage 2

// issue 0413 — the descriptor-registration bound. `MessageForRmw` is
// `RosMessage` alone unless a descriptor-needing backend is linked, in which
// case it also requires `nros_serdes::schema::Message` (the schema the Cyclone
// descriptor builder walks). Generated message crates implement both.
use nros_node::rmw_type_registry::MessageForRmw;

use crate::{
    ActionTag, CallbackId, CancelResponse, EntityId, GoalResponse, GoalStatusCode, GoalUuid,
    ParameterType, QoSProfile, RosAction, RosMessage, RosService, ServiceTag, SubscriptionTag,
    TimerClockSource, TimerDuration,
    heapless::Vec,
    node_metadata::{
        CallbackEffectKind, EntityKind, EntityMetadata, EntityMetadataSpec, MetadataRecorder,
        MetadataString, NodeId, NodeMetadataError, ParameterDefault, SourceLocationMetadata,
        copy_str, entity_metadata,
    },
};

// Phase 212.N.7 step-6 closing sweep — ~~`component_register_symbol`~~
// removed. It built the legacy `__nros_component_<pkg>_register`
// symbol name for the M.5.a BSP baker to look up by literal. step-6
// retired the macro emit + step-4 deleted the FreeRTOS BSP baker
// crate that was the sole live consumer. The Phase 212.N Entry pkg
// path calls `<pkg>::register(runtime)` through the path API, so this
// helper has no live callers.

/// Result type for component declarations.
pub type NodeResult<T = ()> = Result<T, NodeDeclError>;

/// Register `M`'s runtime type descriptor with a descriptor-needing backend
/// (Cyclone DDS), from the DECLARATIVE path — issue 0413.
///
/// The imperative API's typed creators (`Node::create_publisher_with_qos::<M>`
/// in `nros-node`) already call `register_type::<M>()` before asking the cffi
/// vtable for the entity, because Cyclone resolves topic types through a
/// RUNTIME registry and `dds_create_topic` fails without it.
///
/// The declarative Node API does not reach those creators. `NodeContext`
/// records `EntityMetadata` and the sink calls the type-ERASED
/// `create_generic_publisher_with_qos(topic, type_name, type_hash, qos)` —
/// which has a type NAME and no `M`, so it cannot register anything. The
/// descriptor was therefore never built, `find_descriptor` returned null in
/// `publisher.cpp`, and the entity failed with `NROS_RMW_RET_UNSUPPORTED` ->
/// `TransportError::PublisherCreationFailed` -> `NodeDeclError::Runtime` ->
/// `RuntimeError::NodeRegister("<pkg>")`, four collapses away from the cause.
///
/// So it is registered HERE, at the last point that still knows `M`. A no-op
/// unless a descriptor-needing backend installed a registrar
/// (`nros_rmw::register_type_descriptor` returns `Ok` when the slot is empty),
/// so zenoh / XRCE builds are unaffected.
///
/// Why this only surfaced now: every native Rust example was
/// `[package.metadata.nros.application]` (imperative, typed creators) until
/// phase-338 W3 made them Node-class. C and C++ were never affected — they use
/// the static `descriptors.cpp` table, which is why `c/talker` published
/// normally against the same backend while `rust/talker` could not.
#[inline]
fn register_declared_type<M: nros_node::rmw_type_registry::MessageForRmw>() -> NodeResult<()> {
    nros_node::rmw_type_registry::register_type::<M>().map_err(|_| NodeDeclError::Runtime)
}

/// issue 0413, service half — register both payload types of `S`.
///
/// Services reach the same type-erased sink path as publishers, so the
/// descriptor has to be built here too. The bound is a WHERE-CLAUSE on the
/// declarative methods rather than on `RosService` itself: `RosService` lives in
/// `nros-core`, which cannot depend on `nros-node` where `MessageForRmw` is
/// defined. Generated service crates satisfy it (their payloads implement
/// `schema::Message`); a hand-rolled service used only with zenoh/XRCE is
/// unaffected, because `MessageForRmw` collapses to `RosMessage` when no
/// descriptor-needing backend is linked.
#[inline]
fn register_declared_service<S: RosService>() -> NodeResult<()>
where
    S::Request: nros_node::rmw_type_registry::MessageForRmw,
    S::Reply: nros_node::rmw_type_registry::MessageForRmw,
{
    register_declared_type::<S::Request>()?;
    register_declared_type::<S::Reply>()
}

/// Node declaration error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeDeclError {
    /// Metadata recorder rejected the declaration.
    Metadata(NodeMetadataError),
    /// Host/runtime discovery could not find `nros::node!` export.
    MissingExport,
    /// Generated runtime rejected the declaration.
    Runtime,
    /// The executor's fixed callback-entry table is full — a timer /
    /// subscription / service / action could not claim a slot (issue 0095).
    /// Carries the capacity cause through the `NodeError → NodeDeclError`
    /// collapse so the register seam can name `NROS_EXECUTOR_MAX_CBS`.
    ExecutorFull,
    /// A publish named an entity this component has no publisher for — the
    /// LOOKUP failed, nothing was ever handed to the transport.
    ///
    /// issue 0736 — split out of [`Self::Runtime`], which the publish path
    /// returned for BOTH "the transport rejected the sample" and "there is no
    /// such publisher": ~~`lookup_publisher(...).unwrap_or(Err(Runtime))`~~. Those
    /// are different bugs in different layers with different fixes, and from a
    /// serial console they were the same line. Exactly the conflation #572
    /// removed one level out, where discarding the result made "the timer never
    /// fired" and "every publish failed" the same observation.
    UnknownPublisher,
    /// The parameter store refused a declaration and the name is still absent:
    /// the store is full, or it rejected the value. A name already declared is
    /// NOT this — the store answers `false` for that too, but the parameter is
    /// there.
    ///
    /// Split out of [`Self::Runtime`] for the reason [`Self::UnknownPublisher`]
    /// was (issue 0736): a refused parameter and a rejected transport handle are
    /// different faults with different fixes, and one opaque variant made them
    /// the same line on a serial console.
    ParameterRejected,
    /// A component CELL registry is full -- the class creates more entities of
    /// one kind (publishers, service servers/clients, action servers/clients)
    /// than its registry holds.
    ///
    /// issue 1130 -- split out of [`Self::Runtime`] BEFORE that capacity became
    /// derivable. phase-412's rule: a derived count is safe only where
    /// exhaustion NAMES the knob, and a bare "component runtime rejected
    /// declaration" named nothing. The capacity is the class's `ENTITY_BOUNDS`
    /// when it states one, else `NROS_RUNTIME_MAX_CELL_ENTITIES`.
    CellRegistryFull,
    /// Issue 2075 — a `reset_timer` / `cancel_timer` named an entity this
    /// component has no CONTROLLABLE timer for: it declared no such timer,
    /// or its class's [`EntityBounds::timers`] holds fewer timers than it
    /// declares (the timers past the bound still run; they just cannot be
    /// reset or cancelled by id).
    UnknownTimer,
    /// A tick called a service whose server is on the calling component's own
    /// priority level, in an image with several levels. No callback of that
    /// level runs until the call returns, so it could never be answered: it is
    /// refused at once, and nothing is sent. Put the two on different levels, or
    /// send with [`TickCtx::send_request_for_name`], which waits for nothing.
    ServerOnOwnLevel,
    /// A service client was asked to send while its previous
    /// [`TickCtx::send_request_for_name`] still waits for a reply. The call in
    /// flight is untouched and nothing is sent: a client has one call at a time.
    Busy,
    /// [`TickCtx::send_request_for_name`] named a service client declared
    /// without a reply callback, so its reply would reach nobody. Nothing is
    /// sent. Declare the client with
    /// [`DeclarativeNode::create_service_client_with_callback_for_name`].
    NoReplyCallback,
    /// A request sent from a callback ([`CallbackCtx::send_request_for_name`])
    /// is larger than the buffer the client holds for it: the image's receive
    /// buffer size (`NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`, derived from the
    /// largest type the image declares). Nothing is sent. Declaring a client
    /// whose request type can be larger is refused at registration, so this
    /// answers only a request type with no stated bound.
    RequestTooLarge,
    /// An action server or client was declared in an image built without the
    /// action runtime: its sizing descriptor states 0 action servers and 0
    /// action clients, so the runtime is not linked. The image's declared
    /// inventory missed this action; re-run `nros configure` so the metadata probe
    /// sees it.
    ActionsNotBuilt,
    /// A callback name `on_callback` could not tell apart: an empty one handed
    /// to a companion package, or a name a companion's entity (a device stage)
    /// and another entity of the component both use, whichever registered
    /// first.
    InvalidCallbackName,
}

impl NodeDeclError {
    /// Human-readable static message for diagnostics that cross FFI/plugin boundaries.
    pub const fn message(self) -> &'static str {
        match self {
            Self::Metadata(NodeMetadataError::Capacity) => "component metadata capacity exceeded",
            Self::Metadata(NodeMetadataError::NameTooLong) => "component metadata name too long",
            Self::Metadata(NodeMetadataError::UnknownNode) => {
                "component entity references an unknown node"
            }
            Self::Metadata(NodeMetadataError::UnknownEntity) => {
                "component callback effect references an unknown entity"
            }
            Self::Metadata(NodeMetadataError::DuplicateId) => {
                "component metadata contains a duplicate stable ID"
            }
            Self::MissingExport => "package has no exported nros component",
            Self::Runtime => "component runtime rejected declaration",
            Self::UnknownPublisher => "no publisher declared for that entity",
            Self::UnknownTimer => {
                "no controllable timer for that entity — it was not declared, or \
                 the class's ENTITY_BOUNDS.timers (EntityBounds::with_timers) holds \
                 fewer timers than it declares"
            }
            Self::ServerOnOwnLevel => {
                "the service's server is on the calling component's own priority level, \
                 which cannot answer while the call waits; put them on different levels, or \
                 send with `send_request_for_name` and take the reply in a callback"
            }
            Self::Busy => {
                "the service client's previous request is still waiting for its reply; a \
                 client has one call in flight at a time"
            }
            Self::NoReplyCallback => {
                "the service client has no reply callback, so its reply would reach nobody; \
                 declare it with create_service_client_with_callback_for_name"
            }
            Self::ActionsNotBuilt => {
                "an action was declared in an image built without actions: its sizing \
                 descriptor states 0 action servers and 0 action clients; re-run \
                 `nros configure` so the declared inventory counts this action"
            }
            Self::RequestTooLarge => {
                "the request is larger than the buffer the service client holds for a request \
                 sent from a callback (the image's receive buffer size, \
                 NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES)"
            }
            Self::ParameterRejected => {
                "the parameter store refused the declaration (the store is full, or it \
                 rejected the value). A full store is sized by `max_parameters` under \
                 `[knobs.params]` in system.toml, NROS_PARAMS_MAX_PARAMETERS or \
                 CONFIG_NROS_PARAMS_MAX_PARAMETERS; left unstated, declaring every node's \
                 parameters under `params:` in the contract derives it"
            }
            Self::ExecutorFull => {
                "executor callback table full — raise NROS_EXECUTOR_MAX_CBS \
                 (build-time, default 4)"
            }
            Self::InvalidCallbackName => {
                "the callback name is empty, or another entity of this component \
                 already uses it (a companion's entity, such as a device stage, and the \
                 component's own entities may not share a name); give each its own"
            }
            Self::CellRegistryFull => {
                "component cell registry full — raise the class's ENTITY_BOUNDS, \
                 or NROS_RUNTIME_MAX_CELL_ENTITIES (build-time, default 8) for a \
                 class that states none"
            }
        }
    }
}

impl From<NodeMetadataError> for NodeDeclError {
    fn from(value: NodeMetadataError) -> Self {
        Self::Metadata(value)
    }
}

#[cfg(test)]
mod cell_registry_full_tests {
    use super::NodeDeclError;

    /// Issue 1130 -- the precondition for deriving the cell capacity: running
    /// out NAMES both remedies, where it used to read "component runtime
    /// rejected declaration".
    #[test]
    fn a_full_cell_registry_names_the_knob_and_the_class_bound() {
        let m = NodeDeclError::CellRegistryFull.message();
        assert!(m.contains("NROS_RUNTIME_MAX_CELL_ENTITIES"), "{m}");
        assert!(m.contains("ENTITY_BOUNDS"), "{m}");
        assert_ne!(m, NodeDeclError::Runtime.message());
    }

    /// Issue 2075 -- `exact` asks for no timer table (a class that states its
    /// bounds pays for none), `with_timers` adds one, the knob default has
    /// one, and running out names the bound.
    #[test]
    fn timer_bounds_default_to_none_under_exact_and_name_the_bound() {
        use super::EntityBounds;
        let exact = EntityBounds::exact(1, 0, 0, 0, 0);
        assert_eq!(exact.timers, 0);
        assert_eq!(exact.with_timers(2).timers, 2);
        assert_eq!(exact.with_timers(2).publishers, 1);
        assert_eq!(
            EntityBounds::knob_caps().timers,
            crate::config::MAX_CELL_ENTITIES
        );
        let m = NodeDeclError::UnknownTimer.message();
        assert!(m.contains("ENTITY_BOUNDS.timers"), "{m}");
    }
}

/// issue 0413, action half — register every wire payload type of `A`.
///
/// Mirrors the eight `register_type::<A::…>()` calls the IMPERATIVE action
/// creator makes (`nros-node/src/executor/action.rs`); the declarative path
/// reaches the same type-erased sink and would otherwise register none of them.
/// `A::register_protocol_types()` covers the fixed `action_msgs` types the
/// cancel/status plumbing serializes, exactly as the imperative path does.
#[inline]
fn register_declared_action<A: RosAction>() -> NodeResult<()>
where
    A::Goal: nros_node::rmw_type_registry::MessageForRmw,
    A::Result: nros_node::rmw_type_registry::MessageForRmw,
    A::Feedback: nros_node::rmw_type_registry::MessageForRmw,
    A::SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
    A::SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
    A::GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
    A::GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
    A::FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
{
    register_declared_type::<A::Goal>()?;
    register_declared_type::<A::Result>()?;
    register_declared_type::<A::Feedback>()?;
    register_declared_type::<A::SendGoalRequest>()?;
    register_declared_type::<A::SendGoalResponse>()?;
    register_declared_type::<A::GetResultRequest>()?;
    register_declared_type::<A::GetResultResponse>()?;
    register_declared_type::<A::FeedbackMessage>()?;
    A::register_protocol_types().map_err(|()| NodeDeclError::Runtime)
}

/// A component class's declared
/// upper bounds, PER ENTITY KIND, for sizing its cell registries at compile
/// time.
///
/// The runtime's per-class cell storage is static, so its registries pay
/// their CAPACITY whether or not entities fill it — and one publisher slot
/// costs ~1.35 KiB (the loan arena rides inside). The default is the
/// `NROS_RUNTIME_MAX_CELL_ENTITIES` knob per kind, which always works;
/// a class that declares its real bounds pays exactly what it uses.
/// Declaring FEWER than `register()` creates is a loud registration error
/// (registry full), never a silent drop.
///
/// Public and non-generic on purpose (the `ExecutorSizing` rule): the const
/// generics this feeds stay behind the `nros::node!` macro emission, so no
/// other language ever sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntityBounds {
    /// Publishers this class creates (each slot ~1.35 KiB — the big one).
    pub publishers: usize,
    /// Service servers (sizes the trampoline-context slab, not a registry).
    pub service_servers: usize,
    /// Service clients.
    pub service_clients: usize,
    /// Action clients.
    pub action_clients: usize,
    /// Action servers.
    pub action_servers: usize,
    /// Timers the component can START, RESET or CANCEL by id
    /// ([`CallbackCtx::reset_timer`] / [`TickCtx::cancel_timer`]). Sizes a
    /// small id-to-handle table (16 B a row), not the timers themselves: a
    /// timer past this bound still registers and fires, it just cannot be
    /// controlled, and naming it answers [`NodeDeclError::UnknownTimer`].
    pub timers: usize,
    /// Named entries a companion package files for this component, one per
    /// entity it opens (a device stage, say). Sizes a small table (about
    /// 64 B a row). 0 unless the class states it
    /// ([`with_extensions`](Self::with_extensions)), in both
    /// [`knob_caps`](Self::knob_caps) and [`exact`](Self::exact); one past the
    /// bound is a loud registration error.
    pub extensions: usize,
}

impl EntityBounds {
    /// The knob-capped default (`NROS_RUNTIME_MAX_CELL_ENTITIES` per kind).
    pub const fn knob_caps() -> Self {
        Self {
            publishers: crate::config::MAX_CELL_ENTITIES,
            service_servers: crate::config::MAX_CELL_ENTITIES,
            service_clients: crate::config::MAX_CELL_ENTITIES,
            action_clients: crate::config::MAX_CELL_ENTITIES,
            action_servers: crate::config::MAX_CELL_ENTITIES,
            timers: crate::config::MAX_CELL_ENTITIES,
            // A class states its extensions: a table nothing uses would
            // cost every image that never opens a device stage.
            extensions: 0,
        }
    }

    /// Exact bounds, spelled positionally:
    /// `(publishers, service_servers, service_clients, action_clients, action_servers)`.
    ///
    /// Controllable timers default to 0 here, so a class that
    /// states exact bounds pays nothing for the timer table it did not ask
    /// for. Its timers still run; add [`with_timers`](Self::with_timers) to
    /// reset or cancel them by id.
    pub const fn exact(
        publishers: usize,
        service_servers: usize,
        service_clients: usize,
        action_clients: usize,
        action_servers: usize,
    ) -> Self {
        Self {
            publishers,
            service_servers,
            service_clients,
            action_clients,
            action_servers,
            timers: 0,
            extensions: 0,
        }
    }

    /// These bounds with `timers` controllable timers: how many
    /// declared timers the component can start, reset or cancel by id.
    ///
    /// ```ignore
    /// const ENTITY_BOUNDS: nros::EntityBounds =
    ///     nros::EntityBounds::exact(1, 0, 0, 0, 0).with_timers(2);
    /// ```
    pub const fn with_timers(self, timers: usize) -> Self {
        Self { timers, ..self }
    }

    /// These bounds with room for `extensions` companion entries: how many
    /// entities a companion package opens for this component (each device
    /// stage is one). [`exact`](Self::exact) states 0.
    ///
    /// ```ignore
    /// const ENTITY_BOUNDS: nros::EntityBounds =
    ///     nros::EntityBounds::exact(1, 0, 0, 0, 0).with_extensions(1);
    /// ```
    pub const fn with_extensions(self, extensions: usize) -> Self {
        Self { extensions, ..self }
    }
}

/// Rust component entry point.
#[cfg(feature = "rmw-cffi")]
pub trait Component {
    /// Source component name used in metadata and diagnostics.
    const NAME: &'static str;

    /// Phase 216.A.3 — declares which dispatch strategy this Node
    /// requires from the runtime. Defaults to
    /// [`crate::DispatchStrategy::Inline`] so every existing component
    /// keeps compiling without source change; the substrate (Phase
    /// 216.A.2) and `nros check` (Phase 216.D.1) consume it to
    /// pick / validate the board-side dispatch path.
    const DISPATCH: crate::DispatchStrategy = crate::DispatchStrategy::Inline;

    /// phase-391 W5-endgame step 2c — this class's per-kind entity bounds,
    /// sizing its static cell registries. Defaults to the knob caps so every
    /// existing component keeps compiling; declare [`EntityBounds::exact`]
    /// to stop paying for capacity `register()` never fills.
    const ENTITY_BOUNDS: EntityBounds = EntityBounds::knob_caps();

    /// Declare nodes, entities, callbacks, params, and optional effects.
    fn register(context: &mut NodeContext<'_>) -> NodeResult<()>;
}

pub use nros_node::{IntoNodeOptions, NodeOptions};

/// Runtime callback event delivered to an executable Node.
///
/// The value carries the source callback name declared by the component, but
/// does not expose the generated/internal callback ID type to product code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Callback<'a> {
    id: CallbackId<'a>,
}

impl<'a> Callback<'a> {
    /// Borrow the source callback name.
    pub const fn as_str(self) -> &'a str {
        self.id.as_str()
    }

    /// Return true when this callback matches `name`.
    pub fn is_named(self, name: &str) -> bool {
        self.as_str() == name
    }

    /// Build a callback event from the internal/generated callback ID.
    #[doc(hidden)]
    pub const fn __from_id(id: CallbackId<'a>) -> Self {
        Self { id }
    }
}

/// Declaration sink implemented by metadata recorders and generated runtimes.
pub trait NodeRuntime {
    /// Declare a component node.
    fn create_node(&mut self, id: NodeId<'_>, options: NodeOptions<'_>) -> NodeResult<()>;

    /// Declare a publisher, subscription, timer, service, action, or parameter.
    fn create_entity(&mut self, metadata: EntityMetadata) -> NodeResult<()>;

    /// Add optional callback effect metadata.
    fn record_callback_effect(
        &mut self,
        callback_id: CallbackId<'_>,
        kind: CallbackEffectKind,
        entity_id: EntityId<'_>,
    ) -> NodeResult<()>;
}

impl<const MAX_NODES: usize, const MAX_ENTITIES: usize, const MAX_CALLBACKS: usize> NodeRuntime
    for MetadataRecorder<MAX_NODES, MAX_ENTITIES, MAX_CALLBACKS>
{
    fn create_node(&mut self, id: NodeId<'_>, options: NodeOptions<'_>) -> NodeResult<()> {
        self.push_node(id, options.name, options.namespace, options.domain_id)?;
        Ok(())
    }

    fn create_entity(&mut self, mut metadata: EntityMetadata) -> NodeResult<()> {
        // phase-457 W5 (issue 1522) — state this subscription's registration
        // path, because on THIS road nothing will observe it.
        //
        // `Executor::open_subscription` reports `in_place_capable` to
        // `registration_observer`, which is how the C/C++ probes get theirs.
        // The Rust probe (`record_node_metadata::<C>`) runs `register()`
        // against this recorder and opens no executor, so that seam never
        // fires and every Rust endpoint's row refused — leaving every consumer
        // on the receive-region budget for a fact the declaration determines.
        //
        // This is the ONE `NodeRuntime` seam a Rust declaration crosses; the
        // C/C++ adapters reach the recorder through `push_entity` and are
        // untouched, so their observed fact still wins its own way.
        //
        // Not a second opinion: `declared_subscription_shape` is the same call
        // the declarative registrar branches on, and its
        // `in_place_capable()` is the same expression the entry point writes
        // into its `SubscriptionRequest`. Gated by
        // `check-declared-subscription-shape`.
        if metadata.kind == EntityKind::Subscription && metadata.in_place_capable.is_none() {
            let shape = metadata.declared_subscription_shape();
            metadata.in_place_capable = Some(shape.in_place_capable());
            // Issue 2348 -- and the BUFFERED row, which the same observation
            // carries on the C/C++ road (`buffered_row` is "present together
            // with `in_place_capable` or not at all"). Without it the composer
            // fell to the backend's default and priced a Cyclone listener at
            // its type's bound while the runtime claimed `RX_BUF`.
            metadata.buffered_row = Some(if shape.claims_closure_buffer() {
                crate::node_metadata::BufferedRow::Unbounded
            } else {
                crate::node_metadata::BufferedRow::TypedBound
            });
        }
        self.push_entity(metadata)?;
        Ok(())
    }

    fn record_callback_effect(
        &mut self,
        callback_id: CallbackId<'_>,
        kind: CallbackEffectKind,
        entity_id: EntityId<'_>,
    ) -> NodeResult<()> {
        self.push_callback_effect(callback_id, kind, entity_id)?;
        Ok(())
    }
}

/// phase-483 W3 — where a component's declarations go while its `register`
/// runs: the live component runtime (`ExecutorSink`, which owns the
/// component's cell) or the metadata recorder (the host probe). Both receive
/// the executor explicitly, because the [`crate::Node`] a component holds
/// borrows that same executor; a sink that held it too would alias it.
#[cfg(feature = "rmw-cffi")]
pub(crate) trait FrameSink {
    /// Create the executor node a component asked for and return its id.
    fn create_node(
        &mut self,
        executor: &mut crate::Executor<'static>,
        id: NodeId<'_>,
        options: NodeOptions<'_>,
    ) -> NodeResult<nros_node::executor::NodeId>;

    /// Declare one entity.
    fn create_entity(
        &mut self,
        executor: &mut crate::Executor<'static>,
        metadata: &mut EntityMetadata,
    ) -> NodeResult<()>;

    /// Record one callback effect.
    fn record_callback_effect(
        &mut self,
        executor: &mut crate::Executor<'static>,
        callback_id: CallbackId<'_>,
        kind: CallbackEffectKind,
        entity_id: EntityId<'_>,
    ) -> NodeResult<()>;

    /// The component's cell, for the extension seam (`crate::extension`).
    /// `None` for a sink that runs nothing (the metadata probe).
    fn extension_cell(&self) -> Option<&dyn crate::extension::ExtensionView>;

    /// The component's cell for a `Copy` dispatcher, which holds it by
    /// `'static` reference: only a cell placed in static storage has one.
    fn extension_dispatch_cell(&self) -> NodeResult<&'static dyn crate::extension::ExtensionView>;

    /// Declare an entity a companion package's event source stands for (a
    /// device callback slot), for the metadata alone.
    fn declare_extension_entity(&mut self, metadata: &mut EntityMetadata) -> NodeResult<()>;
}

/// The most nodes one component registration may create. A component
/// declares one in every shipped shape.
#[cfg(feature = "rmw-cffi")]
const MAX_FRAME_NODES: usize = 4;

#[cfg(feature = "rmw-cffi")]
struct FrameNode {
    exec_id: nros_node::executor::NodeId,
    stable: MetadataString,
    group: Option<MetadataString>,
}

/// phase-483 W3 — one component registration in progress. Installed on the
/// executor (`Executor::__set_component_frame`) for exactly the lifetime of
/// the [`NodeContext`] that owns it, which is how a [`DeclarativeNode`]
/// method on a plain [`crate::Node`] finds the sink.
#[cfg(feature = "rmw-cffi")]
pub(crate) struct ComponentFrame<'a> {
    pub(crate) sink: &'a mut dyn FrameSink,
    nodes: Vec<FrameNode, MAX_FRAME_NODES>,
    /// Every name an entity of this component declared, one [`NameRow`]
    /// each: its own id and its callback name. The extension seam refuses a
    /// callback name another entity uses.
    names: Vec<NameRow, MAX_FRAME_NAMES>,
    /// More names were declared than `names` holds, so a name check cannot be
    /// answered.
    names_overflowed: bool,
}

/// The most `(entity, name)` pairs one registration remembers for the
/// extension seam's name check: 8 B each, on the stack of every component
/// install for the length of `register`. An entity notes its id and its
/// callback name, so 32 covers 16 entities with a callback name each, or 32
/// whose callback name is their id. Past it, a stage's names cannot be
/// checked and the stage is refused (logged, naming this bound); a component
/// with no stage never asks.
#[cfg(feature = "rmw-cffi")]
pub(crate) const MAX_FRAME_NAMES: usize = 32;

/// A name's 32-bit key for the frame's name check (FNV-1a 64, folded).
#[cfg(feature = "rmw-cffi")]
fn frame_name_key(name: &str) -> u32 {
    let h = crate::node_runtime::timer_key(name);
    (h ^ (h >> 32)) as u32
}

/// One `(owner entity, name, opened by a companion)` row of the frame's name
/// table, packed into a `u64`: the owner's 32-bit key above, the name's key
/// cut to 31 bits, and the companion bit at the bottom.
#[cfg(feature = "rmw-cffi")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct NameRow(u64);

#[cfg(feature = "rmw-cffi")]
impl NameRow {
    const NAME_MASK: u32 = 0x7FFF_FFFF;

    fn new(owner: u32, name: u32, extension: bool) -> Self {
        Self(
            (u64::from(owner) << 32)
                | (u64::from(name & Self::NAME_MASK) << 1)
                | u64::from(extension),
        )
    }

    fn owner(self) -> u32 {
        (self.0 >> 32) as u32
    }

    /// Whether this row's name is `name`'s key (compared on its 31 bits).
    fn names(self, name: u32) -> bool {
        ((self.0 >> 1) as u32 & Self::NAME_MASK) == (name & Self::NAME_MASK)
    }

    fn extension(self) -> bool {
        self.0 & 1 == 1
    }
}

/// The frame could not remember every name, so a check of `entity`'s names
/// cannot be answered: logged, naming the bound, and refused.
#[cfg(feature = "rmw-cffi")]
fn names_full(entity: &str) -> NodeDeclError {
    nros_log::log_error!(
        nros_log::get_logger("nros"),
        "the names of `{}` cannot be checked: this component declared more names than \
         one registration remembers ({} id and callback names). Declare fewer entities \
         in this component, or split it.",
        entity,
        MAX_FRAME_NAMES
    );
    NodeDeclError::Metadata(NodeMetadataError::Capacity)
}

#[cfg(feature = "rmw-cffi")]
impl<'a> ComponentFrame<'a> {
    pub(crate) fn new(sink: &'a mut dyn FrameSink) -> Self {
        Self {
            sink,
            nodes: Vec::new(),
            names: Vec::new(),
            names_overflowed: false,
        }
    }

    /// Remember that the declared entity `id` uses its own id and, when it
    /// has one, `callback` as names.
    pub(crate) fn note_entity(&mut self, id: &str, callback: Option<&str>) {
        self.note(id, callback, false);
    }

    /// [`note_entity`](Self::note_entity) for an entity a companion package
    /// opened through the extension seam, which may name it more than once
    /// (its metadata, then a dispatcher): noting the same `(id, callback)`
    /// again adds no row. All or nothing: refused, naming the bound, unless
    /// every row it would add fits, so a name is never half-noted.
    pub(crate) fn note_extension(&mut self, id: &str, callback: &str) -> NodeResult<()> {
        let rows = self.extension_rows(id, callback)?;
        for row in rows {
            // Cannot overflow: `extension_rows` found room for every row.
            if self.names.push(row).is_err() {
                self.names_overflowed = true;
            }
        }
        Ok(())
    }

    /// Refuse, naming the bound, unless every row
    /// [`note_extension`](Self::note_extension) would add for `id` and
    /// `callback` fits.
    pub(crate) fn extension_fits(&self, id: &str, callback: &str) -> NodeResult<()> {
        self.extension_rows(id, callback).map(|_| ())
    }

    /// The rows noting `(id, callback)` for a companion's entity adds: those
    /// not noted already. `Err` when they do not all fit.
    fn extension_rows(&self, id: &str, callback: &str) -> NodeResult<Vec<NameRow, 2>> {
        let owner = frame_name_key(id);
        let mut rows: Vec<NameRow, 2> = Vec::new();
        for name in [id, callback] {
            let row = NameRow::new(owner, frame_name_key(name), true);
            if !self.names.contains(&row) && !rows.contains(&row) {
                // At most two rows, into room for two.
                let _ = rows.push(row);
            }
        }
        if self.names_overflowed || self.names.len() + rows.len() > MAX_FRAME_NAMES {
            return Err(names_full(id));
        }
        Ok(rows)
    }

    fn note(&mut self, id: &str, callback: Option<&str>, extension: bool) {
        let owner = frame_name_key(id);
        for name in core::iter::once(id).chain(callback) {
            let row = NameRow::new(owner, frame_name_key(name), extension);
            if !self.names.contains(&row) && self.names.push(row).is_err() {
                self.names_overflowed = true;
            }
        }
    }

    /// Whether `id` names an entity the component declared itself, which a
    /// companion's entity may not reuse. `Err` when the frame could not
    /// remember every name, which a check must not guess at.
    pub(crate) fn entity_declared(&self, id: &str) -> NodeResult<bool> {
        if self.names_overflowed {
            return Err(names_full(id));
        }
        let key = frame_name_key(id);
        Ok(self
            .names
            .iter()
            .any(|&r| r.owner() == key && r.names(key) && !r.extension()))
    }

    /// Refuse a component entity whose id or callback name a companion's
    /// entity already claimed through the extension seam, so the check holds
    /// whichever of the two registers first.
    pub(crate) fn admit_entity(&self, id: &str, callback: Option<&str>) -> NodeResult<()> {
        let claimed = |name: &str| {
            let key = frame_name_key(name);
            self.names.iter().any(|&r| r.extension() && r.names(key))
        };
        if claimed(id) || callback.is_some_and(claimed) {
            return Err(NodeDeclError::InvalidCallbackName);
        }
        Ok(())
    }

    /// Whether an entity other than `owner` uses `name`. `Err` as
    /// [`entity_declared`](Self::entity_declared).
    pub(crate) fn name_used_by_other(&self, owner: &str, name: &str) -> NodeResult<bool> {
        if self.names_overflowed {
            return Err(names_full(owner));
        }
        let (owner, name) = (frame_name_key(owner), frame_name_key(name));
        Ok(self
            .names
            .iter()
            .any(|&r| r.names(name) && r.owner() != owner))
    }

    /// The stable id of the node this registration created last.
    pub(crate) fn last_node_id(&self) -> NodeResult<MetadataString> {
        self.nodes
            .last()
            .map(|n| n.stable.clone())
            .ok_or(NodeDeclError::Metadata(NodeMetadataError::UnknownNode))
    }

    pub(crate) fn push(
        &mut self,
        exec_id: nros_node::executor::NodeId,
        stable: &str,
    ) -> NodeResult<()> {
        self.nodes
            .push(FrameNode {
                exec_id,
                stable: copy_str(stable)?,
                group: None,
            })
            .map_err(|_| NodeDeclError::Metadata(NodeMetadataError::Capacity))
    }

    fn node(&self, exec_id: nros_node::executor::NodeId) -> NodeResult<&FrameNode> {
        self.nodes
            .iter()
            .find(|n| n.exec_id == exec_id)
            .ok_or(NodeDeclError::Metadata(NodeMetadataError::UnknownNode))
    }

    fn stable_id_of(&self, exec_id: nros_node::executor::NodeId) -> NodeResult<NodeId<'_>> {
        Ok(NodeId::new(self.node(exec_id)?.stable.as_str()))
    }

    fn group_of(&self, exec_id: nros_node::executor::NodeId) -> Option<MetadataString> {
        self.node(exec_id).ok().and_then(|n| n.group.clone())
    }

    fn set_group(&mut self, stable: &str, group: Option<MetadataString>) -> NodeResult<()> {
        let node = self
            .nodes
            .iter_mut()
            .find(|n| n.stable.as_str() == stable)
            .ok_or(NodeDeclError::Metadata(NodeMetadataError::UnknownNode))?;
        node.group = group;
        Ok(())
    }
}

/// The registration frame installed on `executor`, or `Runtime` when no
/// component registration is in progress.
///
/// The `'static` is a lie told to the borrow checker and kept honest by
/// [`NodeContext`]: the frame is installed when the context is built and
/// cleared when it drops, and every caller here runs inside that window and
/// drops the reference before returning.
#[cfg(feature = "rmw-cffi")]
fn frame_mut(
    executor: &crate::Executor<'static>,
) -> NodeResult<&'static mut ComponentFrame<'static>> {
    let ptr = executor.__component_frame().ok_or(NodeDeclError::Runtime)?;
    // SAFETY: installed by `NodeContext::new` from a `&mut ComponentFrame`
    // that outlives the context, and cleared by its `Drop`; the frame is
    // separate memory from the executor, so this does not alias the
    // executor borrow the caller also holds.
    Ok(unsafe { &mut *ptr.cast::<ComponentFrame<'static>>().as_ptr() })
}

/// The metadata recorder as a registration sink — the host probe's road.
///
/// It records every declaration and ALSO creates the node on the executor
/// the probe opened on the `metadata` backend, so the component's `register`
/// gets a real [`crate::Node`] exactly as it does on a board.
#[cfg(feature = "rmw-cffi")]
pub(crate) struct RecordSink<'r> {
    pub(crate) recorder: &'r mut dyn NodeRuntime,
    // phase-566 W4.
    /// The launch values the probe seeds the component's first node with,
    /// under a board entry's rule (`ExecutorSink`). Empty when no launch
    /// names it.
    #[cfg_attr(not(feature = "param-store"), allow(dead_code))]
    pub(crate) launch_params: LaunchParams<'r>,
    /// Whether that first node was built (and seeded) yet.
    #[cfg_attr(not(feature = "param-store"), allow(dead_code))]
    pub(crate) seeded: bool,
}

#[cfg(feature = "rmw-cffi")]
impl FrameSink for RecordSink<'_> {
    fn create_node(
        &mut self,
        executor: &mut crate::Executor<'static>,
        id: NodeId<'_>,
        options: NodeOptions<'_>,
    ) -> NodeResult<nros_node::executor::NodeId> {
        self.recorder.create_node(id, options)?;
        let mut builder = executor
            .node_builder(options.name)
            .namespace(options.namespace);
        // GitHub #7508 -- 0 is "unset", as in `Executor::create_node`.
        if options.domain_id != 0 {
            builder = builder.domain_id(options.domain_id);
        }
        let node_id = builder.build().map_err(|_| NodeDeclError::Runtime)?;
        // phase-566 W4 -- the launch values go on the component's launch
        // node, the first one it builds, before it declares anything, under
        // the board's rule exactly (`ExecutorSink::create_node`): only into a
        // store that already exists. The probe never makes one here. A store
        // made for the seeds would hold every launch name before the code
        // declares it, and the typed `declare_parameter::<T>` refuses a name
        // the store already holds (`AlreadyDeclared`, issue 2969), so the probe would
        // fail where an image with no `[param_services]` boots.
        // `ctx.param` carries the values either way.
        #[cfg(feature = "param-store")]
        if !self.seeded {
            self.seeded = true;
            if executor.params().is_some() {
                crate::node_runtime::seed_launch_params_on(executor, node_id, self.launch_params)?;
            }
        }
        Ok(node_id)
    }

    fn create_entity(
        &mut self,
        _executor: &mut crate::Executor<'static>,
        metadata: &mut EntityMetadata,
    ) -> NodeResult<()> {
        // The host probe's recorder keeps its own copy; `NodeRuntime` is public
        // and takes the value.
        self.recorder.create_entity(metadata.clone())
    }

    fn record_callback_effect(
        &mut self,
        _executor: &mut crate::Executor<'static>,
        callback_id: CallbackId<'_>,
        kind: CallbackEffectKind,
        entity_id: EntityId<'_>,
    ) -> NodeResult<()> {
        self.recorder
            .record_callback_effect(callback_id, kind, entity_id)
    }

    fn extension_cell(&self) -> Option<&dyn crate::extension::ExtensionView> {
        None
    }

    fn extension_dispatch_cell(&self) -> NodeResult<&'static dyn crate::extension::ExtensionView> {
        Err(NodeDeclError::Runtime)
    }

    fn declare_extension_entity(&mut self, metadata: &mut EntityMetadata) -> NodeResult<()> {
        self.recorder.create_entity(metadata.clone())
    }
}

/// The fourteen graph queries as inherent methods of a component context,
/// each forwarded to `self.$graph()`: a method yielding
/// `Result<&mut dyn GraphQuery, NodeError>`. One spelling for `TickCtx` and
/// `NodeContext`, so the two surfaces cannot drift apart.
macro_rules! graph_query_forwarders {
    ($graph:ident) => {
        /// Every node on the graph: `visit(name, namespace)`, stop on `false`.
        /// What has been DISCOVERED, never blocking: empty means "not seen
        /// yet".
        pub fn get_node_names(
            &mut self,
            visit: &mut dyn FnMut(&str, &str) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?.get_node_names(visit)
        }
        /// Every node with its enclave: `visit(name, namespace, enclave)`.
        pub fn get_node_names_with_enclaves(
            &mut self,
            visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?.get_node_names_with_enclaves(visit)
        }
        /// Every topic with its types: `visit(topic, types)` once per topic.
        pub fn get_topic_names_and_types(
            &mut self,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?.get_topic_names_and_types(visit)
        }
        /// Every service with its types: `visit(service, types)`.
        pub fn get_service_names_and_types(
            &mut self,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?.get_service_names_and_types(visit)
        }
        /// The graph's publisher count on `topic_name` (not this node's).
        pub fn count_publishers(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
            self.$graph()?.count_publishers(topic_name)
        }
        /// The graph's subscription count on `topic_name`.
        pub fn count_subscriptions(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
            self.$graph()?.count_subscriptions(topic_name)
        }
        /// The graph's client count on `service_name`.
        pub fn count_clients(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
            self.$graph()?.count_clients(service_name)
        }
        /// The graph's server count on `service_name`.
        pub fn count_services(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
            self.$graph()?.count_services(service_name)
        }
        /// The topics a node publishes: `visit(topic, types)`.
        pub fn get_publisher_names_and_types_by_node(
            &mut self,
            node_name: &str,
            node_namespace: &str,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?
                .get_publisher_names_and_types_by_node(node_name, node_namespace, visit)
        }
        /// The topics a node subscribes to: `visit(topic, types)`.
        pub fn get_subscription_names_and_types_by_node(
            &mut self,
            node_name: &str,
            node_namespace: &str,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?.get_subscription_names_and_types_by_node(
                node_name,
                node_namespace,
                visit,
            )
        }
        /// The services a node serves: `visit(service, types)`.
        pub fn get_service_names_and_types_by_node(
            &mut self,
            node_name: &str,
            node_namespace: &str,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?
                .get_service_names_and_types_by_node(node_name, node_namespace, visit)
        }
        /// The services a node is a client of: `visit(service, types)`.
        pub fn get_client_names_and_types_by_node(
            &mut self,
            node_name: &str,
            node_namespace: &str,
            visit: &mut dyn FnMut(&str, &[&str]) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?
                .get_client_names_and_types_by_node(node_name, node_namespace, visit)
        }
        /// The publishers on `topic_name`, one visit each.
        pub fn get_publishers_info_by_topic(
            &mut self,
            topic_name: &str,
            visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?
                .get_publishers_info_by_topic(topic_name, visit)
        }
        /// The subscriptions on `topic_name`, one visit each.
        pub fn get_subscriptions_info_by_topic(
            &mut self,
            topic_name: &str,
            visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
        ) -> Result<(), crate::NodeError> {
            self.$graph()?
                .get_subscriptions_info_by_topic(topic_name, visit)
        }
    };
}

/// Node declaration context — what a component's
/// [`register`](Component::register) receives.
///
/// It creates REAL nodes. [`create_node`](Self::create_node)
/// returns a [`crate::Node`], the same type `Executor::create_node` gives a
/// standalone program, so a component's node code and a program's node code
/// are one code. The component-only declarations are the
/// [`DeclarativeNode`] methods on that node.
#[cfg(feature = "rmw-cffi")]
pub struct NodeContext<'a> {
    component_name: &'static str,
    executor: &'a mut crate::Executor<'static>,
    /// Phase 264 W4a — this node instance's parameters, the COMPILE-BAKED initial
    /// values from the launch `<param name=… value=…/>` entries (`nros::main!`
    /// bakes them + threads them through `install_node_typed_with_params`). Empty
    /// for the metadata-recorder / no-launch paths. A node reads them in
    /// `register()` via [`param`](Self::param) and stashes the typed value on its
    /// `State` (RFC-0004 §10 — baked initials; runtime reconfig is W4b).
    params: LaunchParams<'a>,
    // Issue 2589.
    /// Launch parameters read before this context created its
    /// node. `register()` usually reads them first, when the census has no
    /// node to attribute them to, so they are held here and recorded against
    /// the node once it exists.
    #[cfg(feature = "metadata-mode")]
    pending_reads: core::cell::RefCell<alloc::vec::Vec<alloc::string::String>>,
    /// Whether this context has created its node yet.
    #[cfg(feature = "metadata-mode")]
    node_created: core::cell::Cell<bool>,
}

/// The launch `<param>` initials one component install carries, in either of
/// the two shapes an entry can hand them over.
///
/// A Rust entry (`nros::main!`) bakes a `&[(&str, &str)]`. A C or C++ entry
/// cannot name that type, so it passes a flat `const char*` array through the
/// component's C-ABI install seam: `[key0, value0, key1, value1, ...]`.
/// Reading that array in place, rather than copying it into a bounded buffer,
/// keeps the install free of a heap and of a per-node parameter cap; the array
/// only has to outlive the install call, because every reader runs inside it.
// issue 2568 -- the C++ entry's Rust arm used to carry no params at all, so
// `ctx.param()` answered the default whatever the launch file said.
#[cfg(feature = "rmw-cffi")]
#[derive(Clone, Copy)]
pub(crate) enum LaunchParams<'a> {
    /// Baked by a Rust entry.
    Pairs(&'a [(&'a str, &'a str)]),
    /// A validated flat C-string array (see [`LaunchParams::from_c_pairs`]).
    Flat(&'a [*const core::ffi::c_char]),
}

#[cfg(feature = "rmw-cffi")]
impl<'a> LaunchParams<'a> {
    /// No launch params.
    pub(crate) const EMPTY: Self = Self::Pairs(&[]);

    /// Wrap a flat `[key, value, ...]` C-string array of `n_pairs` pairs.
    ///
    /// Every pointer is checked non-null and every string valid UTF-8 HERE,
    /// once, so the readers borrow the bytes without re-checking. `None` when
    /// a check fails, or when `kv` is null with a non-zero count.
    ///
    /// # Safety
    /// When `n_pairs > 0`, `kv` must point to `2 * n_pairs` readable pointers,
    /// each null or a NUL-terminated string, all valid for `'a`.
    pub(crate) unsafe fn from_c_pairs(
        kv: *const *const core::ffi::c_char,
        n_pairs: usize,
    ) -> Option<Self> {
        if n_pairs == 0 {
            return Some(Self::EMPTY);
        }
        if kv.is_null() {
            return None;
        }
        let len = n_pairs.checked_mul(2)?;
        // SAFETY: per this fn's contract, `kv` holds `2 * n_pairs` pointers.
        let flat: &'a [*const core::ffi::c_char] = unsafe { core::slice::from_raw_parts(kv, len) };
        for &p in flat {
            if p.is_null() {
                return None;
            }
            // SAFETY: non-null and NUL-terminated per the contract.
            let bytes = unsafe { core::ffi::CStr::from_ptr(p) }.to_bytes();
            if core::str::from_utf8(bytes).is_err() {
                return None;
            }
        }
        Some(Self::Flat(flat))
    }

    /// Every `(name, value)` pair, in launch order.
    pub(crate) fn iter(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let (pairs, flat): (&'a [(&'a str, &'a str)], &'a [*const core::ffi::c_char]) = match self {
            Self::Pairs(p) => (p, &[]),
            Self::Flat(f) => (&[], f),
        };
        pairs.iter().copied().chain(flat.chunks_exact(2).map(|kv| {
            // SAFETY: `from_c_pairs` checked both pointers non-null and both
            // strings UTF-8, and its contract keeps them alive for `'a`.
            unsafe { (flat_str(kv[0]), flat_str(kv[1])) }
        }))
    }

    /// The value of launch parameter `name`, if the launch set one.
    pub(crate) fn get(self, name: &str) -> Option<&'a str> {
        self.iter().find(|(k, _)| *k == name).map(|(_, v)| v)
    }
}

/// # Safety
/// `p` must be a non-null, NUL-terminated, valid UTF-8 string alive for `'a`.
#[cfg(feature = "rmw-cffi")]
unsafe fn flat_str<'a>(p: *const core::ffi::c_char) -> &'a str {
    // SAFETY: per this fn's contract.
    unsafe { core::str::from_utf8_unchecked(core::ffi::CStr::from_ptr(p).to_bytes()) }
}

#[cfg(feature = "rmw-cffi")]
impl<'a> NodeContext<'a> {
    /// Build a context over `executor`, installing `frame` on it until this
    /// context drops.
    pub(crate) fn new(
        component_name: &'static str,
        executor: &'a mut crate::Executor<'static>,
        frame: &'a mut ComponentFrame<'_>,
    ) -> Self {
        executor.__set_component_frame(Some(core::ptr::NonNull::from(frame).cast()));
        Self {
            component_name,
            executor,
            params: LaunchParams::EMPTY,
            #[cfg(feature = "metadata-mode")]
            pending_reads: core::cell::RefCell::new(alloc::vec::Vec::new()),
            #[cfg(feature = "metadata-mode")]
            node_created: core::cell::Cell::new(false),
        }
    }

    /// Seed this node instance's baked launch parameters (called by
    /// `install_node_typed_with_params` before `Component::register`).
    pub fn set_params(&mut self, params: &'a [(&'a str, &'a str)]) {
        self.params = LaunchParams::Pairs(params);
    }

    /// Seed the launch parameters in either shape an entry hands them over.
    pub(crate) fn set_launch_params(&mut self, params: LaunchParams<'a>) {
        self.params = params;
    }

    /// The baked initial value of launch parameter `name`, or
    /// `None` if the launch declared no `<param name="…"/>` for this node
    /// instance. Read in `register()` and parse/stash on `State`.
    pub fn param(&self, name: &str) -> Option<&'a str> {
        // Issue 2589: the census sees the read, so a contract row for it is
        // not called a phantom.
        // GitHub #7825 -- a production run holds no reads for a census.
        #[cfg(feature = "metadata-mode")]
        if crate::census_hooks::recording_run() {
            if self.node_created.get() {
                crate::census_hooks::on_param_read(name);
            } else {
                self.pending_reads.borrow_mut().push(name.into());
            }
        }
        self.params.get(name)
    }

    /// Source component name.
    pub const fn component_name(&self) -> &'static str {
        self.component_name
    }

    /// Create a node with an explicit stable node ID.
    ///
    /// Generated/internal form; product code should use
    /// [`create_node`](Self::create_node).
    #[doc(hidden)]
    pub fn create_node_with_id(
        &mut self,
        id: NodeId<'_>,
        options: NodeOptions<'_>,
    ) -> NodeResult<crate::Node<'_, 'static>> {
        let frame = frame_mut(self.executor)?;
        let exec_id = frame.sink.create_node(self.executor, id, options)?;
        frame.push(exec_id, id.as_str())?;
        #[cfg(feature = "metadata-mode")]
        if !self.node_created.replace(true) {
            for name in self.pending_reads.take() {
                crate::census_hooks::on_param_read(&name);
            }
        }
        Ok(self.executor.node_mut(exec_id))
    }

    /// Create this component's node — rclrs's `executor.create_node(options)`.
    ///
    /// The node's name is the launch file's when it names one, otherwise
    /// `options.name`, which is also the component-stable node id the
    /// declarations are keyed on.
    ///
    /// Takes rclrs's `impl IntoNodeOptions`, so
    /// `context.create_node("talker")` reads as rclrs does. Unlike the
    /// executor's, a component's options are applied as written.
    pub fn create_node<'o>(
        &mut self,
        options: impl IntoNodeOptions<'o>,
    ) -> NodeResult<crate::Node<'_, 'static>> {
        let options = options.into_node_options();
        self.create_node_with_id(NodeId::new(options.name), options)
    }

    /// Record optional effects for a callback not tied to a node.
    #[doc(hidden)]
    pub fn callback<'id>(&mut self, id: CallbackId<'id>) -> CallbackEffects<'_, 'id> {
        CallbackEffects {
            executor: self.executor,
            id,
        }
    }

    /// The registration side of the one seam for companion packages
    /// (`nros::extension`), not a user API and not a general escape hatch.
    #[doc(hidden)]
    pub fn __extension(&mut self) -> crate::extension::Registrar<'_> {
        match frame_mut(self.executor) {
            Ok(frame) => crate::extension::Registrar::from_frame(Some(&mut *self.executor), frame),
            Err(_) => crate::extension::Registrar::none(Some(&mut *self.executor)),
        }
    }
}

/// phase-572 W2 -- the graph queries at registration. The context holds the
/// executor for the whole of `register()`, so each query is that executor's
/// own call. At boot the graph is mostly not discovered yet: an early answer
/// is partial, never an error.
#[cfg(feature = "rmw-cffi")]
impl NodeContext<'_> {
    fn graph_query(&mut self) -> Result<&mut dyn GraphQuery, crate::NodeError> {
        Ok(&mut *self.executor)
    }

    graph_query_forwarders!(graph_query);
}

#[cfg(feature = "rmw-cffi")]
impl Drop for NodeContext<'_> {
    fn drop(&mut self) {
        self.executor.__set_component_frame(None);
    }
}

/// Build one entity's metadata and declare it, in a frame of its own (issue 2968).
///
/// An [`EntityMetadata`] is about 1.8 KiB. Every typed declaration on
/// [`DeclarativeNode`] is generic, so it inlines into the component's
/// `register`, and `register` inlines into the install seam. When each site
/// built its metadata itself and handed it on by value, the install frame
/// carried two copies of it and its string temporaries (7.5 to 9.1 KB on
/// 32-bit targets). Here the value is built once, out of line, and travels on
/// by reference, so the caller's frame holds only the spec.
///
/// `fill` sets the fields the site adds after the spec's defaults. `source` is
/// the declaration's call site: this function is `#[track_caller]`, as every
/// declaration is, so it names the user's line. It is also stored as the
/// entity's `source`.
#[cfg(feature = "rmw-cffi")]
#[track_caller]
#[inline(never)]
fn declare_in_place<N: DeclarativeNode + ?Sized>(
    node: &mut N,
    spec: EntityMetadataSpec<'_>,
    fill: impl FnOnce(&mut EntityMetadata, &SourceLocationMetadata) -> NodeResult<()>,
) -> NodeResult<()> {
    // The metadata is used where `entity_metadata` returned it, inside the
    // `Result`: `entity_metadata(spec)?` would move it out into a second
    // local of the same size, and this frame would hold two of them (#6349).
    let mut built = entity_metadata(spec);
    let metadata = match &mut built {
        Ok(metadata) => metadata,
        Err(e) => return Err((*e).into()),
    };
    let source = SourceLocationMetadata::caller()?;
    fill(metadata, &source)?;
    metadata.source = source;
    node.__declare_entity(metadata)
}

/// The DECLARATIVE entity constructors, on the one node type.
///
/// A component's `register` creates its node with
/// [`NodeContext::create_node`] and gets a [`crate::Node`], the same type a
/// standalone program gets from `Executor::create_node`. Everything rclrs's
/// node has is an inherent method there. The constructors here are the RTOS
/// extension a component adds on top: each one DECLARES an entity — a stable
/// id, a callback NAME, effects — to the component runtime, which owns the
/// entity in the component's static cell and dispatches its callback by name
/// to [`ExecutableNode::on_callback`]. That is what framework dispatch
/// (RTIC/Embassy) and the metadata probe need, and what a closure cannot give
/// them.
///
/// Only callable inside a component's `register`: outside one there is no
/// component to declare into, and every method answers
/// [`NodeDeclError::Runtime`].
///
/// The explicit-id forms that would collide with an rclrs-named inherent
/// method on `Node` are spelled `declare_*` (`declare_publisher`,
/// `declare_subscription`, `declare_timer`, …).
#[cfg(feature = "rmw-cffi")]
pub trait DeclarativeNode {
    /// The component-stable id of this node. Not a user API.
    #[doc(hidden)]
    fn __node_id(&mut self) -> NodeResult<NodeId<'static>>;

    /// Hand one entity declaration to the component runtime. Not a user API.
    #[doc(hidden)]
    fn __declare_entity(&mut self, metadata: &mut EntityMetadata) -> NodeResult<()>;

    /// The executor the node borrows. Not a user API.
    #[doc(hidden)]
    fn __executor_mut(&mut self) -> &mut crate::Executor<'static>;

    /// Set the sticky callback-group label applied to every entity
    /// declared after this call (until changed again). The group is the
    /// symbolic name the node author exposes; `system.toml` maps it to a
    /// scheduling sched task (RFC-0015). Entities declared while no group is set
    /// remain unlabeled (wildcard-eligible).
    #[track_caller]
    fn callback_group(&mut self, group: &str) -> NodeResult<&mut Self>
    where
        Self: Sized,
    {
        let group = copy_str(group)?;
        let executor = self.__executor_mut() as *mut crate::Executor<'static>;
        // SAFETY: `executor` is the node's own borrow, live for this call.
        let frame = frame_mut(unsafe { &*executor })?;
        let node = self.__node_id()?;
        frame.set_group(node.as_str(), Some(group))?;
        Ok(self)
    }

    /// Declare a publisher with default QoS. Stable publisher ID is required.
    #[track_caller]
    #[doc(hidden)]
    fn declare_publisher<'entity, M: MessageForRmw>(
        &mut self,
        id: EntityId<'entity>,
        topic: &str,
    ) -> NodeResult<NodePublisher<'entity, M>> {
        self.declare_publisher_with_qos::<M>(id, topic, QoSProfile::default())
    }

    /// Declare a publisher using `topic` as the stable entity ID.
    ///
    /// Use the explicit [`declare_publisher`](Self::declare_publisher) form when
    /// a node declares more than one publisher on the same topic or needs a
    /// stable metadata ID that differs from the ROS topic name.
    #[track_caller]
    fn create_publisher_for_topic<'entity, M: MessageForRmw>(
        &mut self,
        topic: &'entity str,
    ) -> NodeResult<NodePublisher<'entity, M>> {
        self.create_publisher_for_topic_with_qos::<M>(topic, QoSProfile::default())
    }

    /// Declare a publisher with explicit QoS, using `topic` as the stable entity ID.
    #[track_caller]
    fn create_publisher_for_topic_with_qos<'entity, M: MessageForRmw>(
        &mut self,
        topic: &'entity str,
        qos: QoSProfile,
    ) -> NodeResult<NodePublisher<'entity, M>> {
        self.declare_publisher_with_qos::<M>(EntityId::new(topic), topic, qos)
    }

    /// Declare a publisher with explicit QoS.
    #[track_caller]
    #[doc(hidden)]
    fn declare_publisher_with_qos<'entity, M: MessageForRmw>(
        &mut self,
        id: EntityId<'entity>,
        topic: &str,
        qos: QoSProfile,
    ) -> NodeResult<NodePublisher<'entity, M>> {
        register_declared_type::<M>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Publisher,
                source_name: topic,
                // issue 0413 — `MessageForRmw` can pull `schema::Message` into scope,
                // which also has a `TYPE_NAME`; disambiguate to the ROS-facing one.
                type_name: <M as RosMessage>::TYPE_NAME,
                type_hash: <M as RosMessage>::TYPE_HASH,
                qos,
            },
            |_, _| Ok(()),
        )?;
        Ok(NodePublisher::new(id))
    }

    /// Declare a subscription. Stable subscription and callback IDs are required.
    #[track_caller]
    #[doc(hidden)]
    fn declare_subscription<'entity, 'callback, M: MessageForRmw>(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        topic: &str,
    ) -> NodeResult<NodeSubscription<'entity, M>> {
        self.declare_subscription_with_qos::<M>(id, callback_id, topic, QoSProfile::default())
    }

    /// Declare a subscription using `callback_id` as the stable entity ID.
    ///
    /// Generated/internal form; product code should use
    /// [`create_subscription_for_callback_name`](Self::create_subscription_for_callback_name).
    #[track_caller]
    #[doc(hidden)]
    fn create_subscription_for_callback<'callback, M: MessageForRmw>(
        &mut self,
        callback_id: CallbackId<'callback>,
        topic: &str,
    ) -> NodeResult<NodeSubscription<'callback, M>> {
        self.create_subscription_for_callback_with_qos::<M>(
            callback_id,
            topic,
            QoSProfile::default(),
        )
    }

    /// Declare a subscription using `callback_name` as the source callback
    /// name and synthesized entity ID.
    #[track_caller]
    fn create_subscription_for_callback_name<'callback, M: MessageForRmw>(
        &mut self,
        callback_name: &'callback str,
        topic: &str,
    ) -> NodeResult<NodeSubscription<'callback, M>> {
        self.create_subscription_for_callback::<M>(CallbackId::new(callback_name), topic)
    }

    /// Phase 250 (Wave 2b) — declare a subscription with E2E message-integrity
    /// validation enabled (the declarative `.safety()` opt-in). Identical to
    /// [`create_subscription_for_callback_name`](Self::create_subscription_for_callback_name)
    /// but flags the entity so the runtime registers it via
    /// `create_generic_subscription_with_integrity`; the callback then reads
    /// [`CallbackCtx::integrity`](CallbackCtx::integrity) alongside the message.
    /// The config-driven `[safety]` axis (Wave 4 codegen) emits this call; it is
    /// also usable by hand. Ungated — when `safety-e2e` is off the flag is simply
    /// ignored and the subscription registers as a basic one.
    #[track_caller]
    fn create_subscription_for_callback_name_with_safety<'callback, M: MessageForRmw>(
        &mut self,
        callback_name: &'callback str,
        topic: &str,
    ) -> NodeResult<NodeSubscription<'callback, M>> {
        let callback_id = CallbackId::new(callback_name);
        let id = EntityId::new(callback_id.as_str());
        register_declared_type::<M>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Subscription,
                source_name: topic,
                // issue 0413 — `MessageForRmw` can pull `schema::Message` into scope,
                // which also has a `TYPE_NAME`; disambiguate to the ROS-facing one.
                type_name: <M as RosMessage>::TYPE_NAME,
                type_hash: <M as RosMessage>::TYPE_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                metadata.safety = true;
                // Issue 2208 -- the backend's `rx_buffer_hint`, from the type.
                metadata.rx_bound = <M as RosMessage>::MAX_SERIALIZED_BOUND;
                Ok(())
            },
        )?;
        Ok(NodeSubscription::new(id))
    }

    /// Declare a subscription whose callback can read the message's metadata
    /// through [`CallbackCtx::message_info`](CallbackCtx::message_info): its
    /// timestamps, publisher GID and sequence number. Otherwise identical to
    /// [`create_subscription_for_callback_name`](Self::create_subscription_for_callback_name).
    ///
    /// Opt-in because it has a cost: the metadata is staged beside the
    /// payload, so this subscription cannot dispatch in place and claims a
    /// receive region (the build sizes it so). A plain declaration pays
    /// nothing.
    #[track_caller]
    fn create_subscription_for_callback_name_with_message_info<'callback, M: MessageForRmw>(
        &mut self,
        callback_name: &'callback str,
        topic: &str,
    ) -> NodeResult<NodeSubscription<'callback, M>> {
        let callback_id = CallbackId::new(callback_name);
        let id = EntityId::new(callback_id.as_str());
        register_declared_type::<M>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Subscription,
                source_name: topic,
                // issue 0413 — `MessageForRmw` can pull `schema::Message` into scope,
                // which also has a `TYPE_NAME`; disambiguate to the ROS-facing one.
                type_name: <M as RosMessage>::TYPE_NAME,
                type_hash: <M as RosMessage>::TYPE_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                metadata.message_info = true;
                // Issue 2208 -- the backend's `rx_buffer_hint`, from the type.
                metadata.rx_bound = <M as RosMessage>::MAX_SERIALIZED_BOUND;
                Ok(())
            },
        )?;
        Ok(NodeSubscription::new(id))
    }

    /// Declare a subscription with explicit QoS, using `callback_id` as the stable entity ID.
    #[track_caller]
    #[doc(hidden)]
    fn create_subscription_for_callback_with_qos<'callback, M: MessageForRmw>(
        &mut self,
        callback_id: CallbackId<'callback>,
        topic: &str,
        qos: QoSProfile,
    ) -> NodeResult<NodeSubscription<'callback, M>> {
        self.declare_subscription_with_qos::<M>(
            EntityId::new(callback_id.as_str()),
            callback_id,
            topic,
            qos,
        )
    }

    /// Declare a subscription using `topic` as both the stable entity ID and callback ID.
    #[track_caller]
    fn create_subscription_for_topic<'entity, M: MessageForRmw>(
        &mut self,
        topic: &'entity str,
    ) -> NodeResult<NodeSubscription<'entity, M>> {
        self.create_subscription_for_topic_with_qos::<M>(topic, QoSProfile::default())
    }

    /// Declare a subscription with explicit QoS, using `topic` as both IDs.
    #[track_caller]
    fn create_subscription_for_topic_with_qos<'entity, M: MessageForRmw>(
        &mut self,
        topic: &'entity str,
        qos: QoSProfile,
    ) -> NodeResult<NodeSubscription<'entity, M>> {
        self.declare_subscription_with_qos::<M>(
            EntityId::new(topic),
            CallbackId::new(topic),
            topic,
            qos,
        )
    }

    /// Declare a subscription with explicit QoS.
    #[track_caller]
    #[doc(hidden)]
    fn declare_subscription_with_qos<'entity, 'callback, M: MessageForRmw>(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        topic: &str,
        qos: QoSProfile,
    ) -> NodeResult<NodeSubscription<'entity, M>> {
        // Phase 380 W4 — a subscription whose receive buffer provably cannot
        // hold its own message type fails the BUILD, not the field.
        //
        // Without this the sample is received, ACKed, and then dropped, and
        // `report_dropped_take` can only say "raise the knob" because nothing
        // knows what value would have worked (issues 0757, 0776). The number is
        // known at compile time for any BOUNDED type, so the check costs
        // nothing at runtime and cannot be forgotten at a call site.
        //
        // `bound_fits`, not `buffer_fits`: an UNBOUNDED type passes, because
        // there is nothing to prove and no finite buffer fits a `String` — the
        // other predicate would refuse the most common message in ROS. Both
        // encodings are checked and the larger taken; the peer chooses the
        // encoding at runtime, so sizing from XCDR1 alone is a trap.
        // Only where `MessageForRmw` guarantees a schema. The other arm accepts a
        // hand-written `RosMessage` with none (see `rmw_type_registry`), and
        // requiring one there would make codegen mandatory for a user's own
        // message type — too large a price for a build assertion. Backends that
        // register type descriptors already demand the schema, so this is free
        // there and absent elsewhere; `size::bound_fits` stays public so a
        // caller can assert it explicitly.
        const {
            assert!(
                subscription_buffer_checked::<M>(),
                "this message type's maximum serialized size exceeds \
                 NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES — every sample would be received, \
                 ACKed and then DROPPED. Raise the knob to at least the type's \
                 bound (`<M as nros_serdes::schema::Message>::MAX_SERIALIZED_SIZE_XCDR2`)."
            )
        }
        register_declared_type::<M>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Subscription,
                source_name: topic,
                // issue 0413 — `MessageForRmw` can pull `schema::Message` into scope,
                // which also has a `TYPE_NAME`; disambiguate to the ROS-facing one.
                type_name: <M as RosMessage>::TYPE_NAME,
                type_hash: <M as RosMessage>::TYPE_HASH,
                qos,
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                // Issue 2208 -- the backend's `rx_buffer_hint`, from the type. The
                // runtime registers this subscription type-erased, so this is the
                // last place `M` is known.
                metadata.rx_bound = <M as RosMessage>::MAX_SERIALIZED_BOUND;
                Ok(())
            },
        )?;
        Ok(NodeSubscription::new(id))
    }

    /// Declare a subscription whose stable entity and callback IDs are
    /// both synthesized from the topic literal, returning a
    /// [`SubscriptionTag`] the Node author stores on `Self::State` and
    /// matches against the `Callback<'_>` delivered to
    /// [`ExecutableNode::on_callback`].
    ///
    /// Use this on the Phase 216.A Deferred Node path where the Node
    /// author does not need to invent a separate stable entity ID — the
    /// topic literal becomes both the entity ID and the callback ID,
    /// and the returned tag preserves that identifier for compile-time
    /// `state.sub_chatter == cb` matches in `on_callback`.
    #[track_caller]
    fn create_subscription_static<M: MessageForRmw>(
        &mut self,
        topic: &'static str,
    ) -> NodeResult<SubscriptionTag> {
        let id = EntityId::new(topic);
        let callback_id = CallbackId::new(topic);
        register_declared_type::<M>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Subscription,
                source_name: topic,
                // issue 0413 — `MessageForRmw` can pull `schema::Message` into scope,
                // which also has a `TYPE_NAME`; disambiguate to the ROS-facing one.
                type_name: <M as RosMessage>::TYPE_NAME,
                type_hash: <M as RosMessage>::TYPE_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                // Issue 2208 -- the backend's `rx_buffer_hint`, from the type.
                metadata.rx_bound = <M as RosMessage>::MAX_SERIALIZED_BOUND;
                Ok(())
            },
        )?;
        Ok(SubscriptionTag::new(topic))
    }

    /// Declare a timer. Stable timer and callback IDs are required.
    #[track_caller]
    #[doc(hidden)]
    fn declare_timer<'entity, 'callback>(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        period: TimerDuration,
    ) -> NodeResult<NodeTimer<'entity>> {
        // phase-430 W4 — the wall spelling IS the `Steady` clock, so it is the
        // same declaration with the axis defaulted rather than a second body.
        // `#[track_caller]` on both hops keeps `SourceLocationMetadata::caller`
        // pointing at the component, not at this line.
        self.declare_timer_on_clock(id, callback_id, period, TimerClockSource::Steady)
    }

    /// Declare a timer using `callback_id` as the stable timer entity ID.
    #[track_caller]
    #[doc(hidden)]
    fn create_timer_for_callback<'callback>(
        &mut self,
        callback_id: CallbackId<'callback>,
        period: TimerDuration,
    ) -> NodeResult<NodeTimer<'callback>> {
        self.declare_timer(EntityId::new(callback_id.as_str()), callback_id, period)
    }

    /// Declare a timer using `callback_name` as the source callback name and
    /// synthesized entity ID.
    #[track_caller]
    fn create_timer_for_callback_name<'callback>(
        &mut self,
        callback_name: &'callback str,
        period: TimerDuration,
    ) -> NodeResult<NodeTimer<'callback>> {
        self.create_timer_for_callback(CallbackId::new(callback_name), period)
    }

    /// Declare a timer on a chosen CLOCK — phase-430 W4, the declarative
    /// spelling of [`Executor::register_timer_on_clock`](crate::Executor::register_timer_on_clock)
    /// and the counterpart of C++'s `create_timer(clock, period, cb)`.
    ///
    /// [`create_timer`](Self::create_timer) is this with
    /// [`TimerClockSource::Steady`], which is the WALL case and is what every
    /// timer declared before W4 gets: the runtime registers it exactly as it
    /// always did. A [`TimerClockSource::Ros`] timer instead follows `/clock` —
    /// it stops while the simulator is paused and tracks a bag's replay rate —
    /// and with no `/clock` source installed it reads system time, the same
    /// fallback `rclcpp::Clock` has.
    #[track_caller]
    #[doc(hidden)]
    fn declare_timer_on_clock<'entity, 'callback>(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        period: TimerDuration,
        clock: TimerClockSource,
    ) -> NodeResult<NodeTimer<'entity>> {
        self.declare_timer_with_autostart(id, callback_id, period, clock, true)
    }

    /// The ONE timer declaration — issue 2038. Every other timer verb on this
    /// trait is this with `autostart = true` (and, for the wall spellings,
    /// [`TimerClockSource::Steady`]).
    ///
    /// `autostart == false` declares the timer STOPPED: the runtime registers
    /// it cancelled (rcl's `rcl_timer_init2(..., autostart = false)`, the same
    /// executor call `Node::create_timer_with_info` makes), so it does not fire
    /// until it is reset.
    #[track_caller]
    #[doc(hidden)]
    fn declare_timer_with_autostart<'entity, 'callback>(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        period: TimerDuration,
        clock: TimerClockSource,
        autostart: bool,
    ) -> NodeResult<NodeTimer<'entity>> {
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Timer,
                source_name: "",
                type_name: "",
                type_hash: "",
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                metadata.period_ms = Some(period.as_millis());
                metadata.period_us = Some(period.as_micros());
                metadata.timer_clock = clock;
                metadata.timer_autostart = autostart;
                Ok(())
            },
        )?;
        Ok(NodeTimer::new(id))
    }

    /// [`declare_timer_on_clock`](Self::declare_timer_on_clock) using
    /// `callback_id` as the stable timer entity ID.
    #[track_caller]
    #[doc(hidden)]
    fn create_timer_for_callback_on_clock<'callback>(
        &mut self,
        callback_id: CallbackId<'callback>,
        period: TimerDuration,
        clock: TimerClockSource,
    ) -> NodeResult<NodeTimer<'callback>> {
        self.declare_timer_on_clock(
            EntityId::new(callback_id.as_str()),
            callback_id,
            period,
            clock,
        )
    }

    /// [`declare_timer_on_clock`](Self::declare_timer_on_clock) using
    /// `callback_name` as the source callback name and synthesized entity ID —
    /// the spelling a `nros::main!` component writes:
    ///
    /// ```ignore
    /// node.create_timer_for_callback_name_on_clock(
    ///     "on_tick",
    ///     TimerDuration::from_millis(100),
    ///     TimerClockSource::Ros,
    /// )?;
    /// ```
    #[track_caller]
    fn create_timer_for_callback_name_on_clock<'callback>(
        &mut self,
        callback_name: &'callback str,
        period: TimerDuration,
        clock: TimerClockSource,
    ) -> NodeResult<NodeTimer<'callback>> {
        self.create_timer_for_callback_on_clock(CallbackId::new(callback_name), period, clock)
    }

    /// [`create_timer_for_callback_name_on_clock`](Self::create_timer_for_callback_name_on_clock)
    /// with rcl's `autostart` flag — issue 2038, the declarative spelling of
    /// [`Node::create_timer_with_info`](crate::Node::create_timer_with_info)'s
    /// flag and of C++'s `create_wall_timer(period, cb, group, autostart)`.
    ///
    /// `autostart == false` declares the timer STOPPED: it is registered
    /// cancelled and does not fire until it is reset. Like every declared timer,
    /// its callback can read the activation's call info with
    /// [`CallbackCtx::timer_info`].
    ///
    /// ```ignore
    /// node.create_timer_for_callback_name_with_autostart(
    ///     "on_tick",
    ///     TimerDuration::from_millis(100),
    ///     TimerClockSource::Steady,
    ///     false,
    /// )?;
    /// ```
    #[track_caller]
    fn create_timer_for_callback_name_with_autostart<'callback>(
        &mut self,
        callback_name: &'callback str,
        period: TimerDuration,
        clock: TimerClockSource,
        autostart: bool,
    ) -> NodeResult<NodeTimer<'callback>> {
        self.declare_timer_with_autostart(
            EntityId::new(callback_name),
            CallbackId::new(callback_name),
            period,
            clock,
            autostart,
        )
    }

    /// Declare a service server. Stable service and callback IDs are required.
    #[track_caller]
    #[doc(hidden)]
    fn create_service_server<
        'entity,
        'callback,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        service_name: &str,
    ) -> NodeResult<NodeServiceServer<'entity, S>> {
        register_declared_service::<S>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::ServiceServer,
                source_name: service_name,
                type_name: S::SERVICE_NAME,
                type_hash: S::SERVICE_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(callback_id.as_str())?);
                metadata.callback_source = source.clone();
                Ok(())
            },
        )?;
        Ok(NodeServiceServer::new(id))
    }

    /// Declare a service server using `name` as both the stable entity ID
    /// and callback ID.
    #[track_caller]
    fn create_service_server_for_name<
        'entity,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
    ) -> NodeResult<NodeServiceServer<'entity, S>> {
        self.create_service_server::<S>(EntityId::new(name), CallbackId::new(name), name)
    }

    /// Declare a service server using `name` as the stable entity ID and
    /// `callback_name` as the source callback name.
    #[track_caller]
    fn create_service_server_for_name_with_callback<
        'entity,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
        callback_name: &str,
    ) -> NodeResult<NodeServiceServer<'entity, S>> {
        self.create_service_server::<S>(EntityId::new(name), CallbackId::new(callback_name), name)
    }

    /// Declare a service server whose stable entity and callback IDs are
    /// both synthesized from the service-name literal, returning a
    /// [`ServiceTag`] the Node author stores on `Self::State` and matches
    /// against the `Callback<'_>` delivered to
    /// [`ExecutableNode::on_callback`].
    ///
    /// Tag-only registration is restricted to the SERVER side: clients
    /// need a USABLE handle (`NodeServiceClient`) to issue requests, so
    /// use the existing
    /// [`create_service_client_for_name`](Self::create_service_client_for_name) builder
    /// for the client side.
    #[track_caller]
    fn create_service_static<
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'static str,
    ) -> NodeResult<ServiceTag> {
        self.create_service_server_for_name::<S>(name)?;
        Ok(ServiceTag::new(name))
    }

    /// Declare a service client. Stable service client ID is required.
    #[track_caller]
    #[doc(hidden)]
    fn create_service_client<
        'entity,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        id: EntityId<'entity>,
        service_name: &str,
    ) -> NodeResult<NodeServiceClient<'entity, S>> {
        register_declared_service::<S>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::ServiceClient,
                source_name: service_name,
                type_name: S::SERVICE_NAME,
                type_hash: S::SERVICE_HASH,
                qos: QoSProfile::default(),
            },
            |_, _| Ok(()),
        )?;
        Ok(NodeServiceClient::new(id))
    }

    /// Declare a service client using `name` as the stable entity ID.
    #[track_caller]
    fn create_service_client_for_name<
        'entity,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
    ) -> NodeResult<NodeServiceClient<'entity, S>> {
        self.create_service_client::<S>(EntityId::new(name), name)
    }

    /// Declare a service client whose replies arrive in a callback, using
    /// `name` as the stable entity ID.
    ///
    /// Send with [`TickCtx::send_request_for_name`] or, from a callback,
    /// [`CallbackCtx::send_request_for_name`]; both return at once. The
    /// reply is dispatched during spin to `ExecutableNode::on_callback` as
    /// `reply_callback_name`, like any other callback of the component: read it
    /// with `CallbackCtx::message::<S::Reply>()`. Nothing waits, so the
    /// component keeps ticking and taking its other callbacks meanwhile, and
    /// the server may be on the component's own priority level.
    ///
    /// When no reply comes within the client's declared timeout (contract
    /// `cli.<endpoint>.timeout`), the same callback runs once with an empty
    /// payload and [`CallbackCtx::reply_timed_out`] true, and a late reply is
    /// dropped. A retry is the component's own next send. With no declared
    /// timeout the call waits for as long as the RMW backend keeps it.
    ///
    /// ```ignore
    /// node.create_service_client_with_callback_for_name::<AddTwoInts>("/add", "on_sum")?;
    /// // in `tick`:
    /// ctx.send_request_for_name::<AddTwoIntsRequest, 64>("/add", &request)?;
    /// // in `on_callback`, for "on_sum":
    /// if ctx.reply_timed_out() { /* no reply */ } else { let r = ctx.message::<AddTwoIntsResponse>()?; }
    /// ```
    #[track_caller]
    fn create_service_client_with_callback_for_name<
        'entity,
        S: RosService<
                Request: nros_node::rmw_type_registry::MessageForRmw,
                Reply: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
        reply_callback_name: &str,
    ) -> NodeResult<NodeServiceClient<'entity, S>> {
        // #7437 -- the client holds one receive buffer for a request queued in
        // a callback. A request type that can outgrow it is refused here, at
        // declaration, rather than as `RequestTooLarge` at some later send.
        if let Some(bound) = <S::Request as RosMessage>::MAX_SERIALIZED_BOUND
            && bound > nros_node::config::DEFAULT_RX_BUF_SIZE
        {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "nros: service client `{}`: its request type `{}` can be {} bytes, past the {} \
                 the client holds for a request sent from a callback; state \
                 NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES={} or more",
                name,
                S::SERVICE_NAME,
                bound,
                nros_node::config::DEFAULT_RX_BUF_SIZE,
                bound
            );
            return Err(NodeDeclError::RequestTooLarge);
        }
        // An unbounded request type (a string or sequence with no bound) has no
        // size to check here; a request too big for the buffer then answers
        // `RequestTooLarge` at the send.
        if <S::Request as RosMessage>::MAX_SERIALIZED_BOUND.is_none() {
            nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "nros: service client `{}`: its request type `{}` is unbounded, so a request \
                 sent from a callback that is larger than {} bytes is refused at the send \
                 (`RequestTooLarge`)",
                name,
                S::SERVICE_NAME,
                nros_node::config::DEFAULT_RX_BUF_SIZE
            );
        }
        register_declared_service::<S>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id: EntityId::new(name),
                node_id,
                kind: EntityKind::ServiceClient,
                source_name: name,
                type_name: S::SERVICE_NAME,
                type_hash: S::SERVICE_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.callback_id = Some(copy_str(reply_callback_name)?);
                metadata.callback_source = source.clone();
                Ok(())
            },
        )?;
        Ok(NodeServiceClient::new(EntityId::new(name)))
    }

    /// Declare an action server. Stable action and callback IDs are required.
    #[track_caller]
    #[doc(hidden)]
    fn declare_action_server<
        'entity,
        'callback,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        id: EntityId<'entity>,
        callback_id: CallbackId<'callback>,
        action_name: &str,
    ) -> NodeResult<NodeActionServer<'entity, A>> {
        self.create_action_server_with_callbacks::<A>(
            id,
            callback_id,
            callback_id,
            callback_id,
            action_name,
        )
    }

    /// Declare an action server with distinct goal/cancel/accepted callbacks.
    #[track_caller]
    #[doc(hidden)]
    fn create_action_server_with_callbacks<
        'entity,
        'goal,
        'cancel,
        'accepted,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        id: EntityId<'entity>,
        goal_callback_id: CallbackId<'goal>,
        cancel_callback_id: CallbackId<'cancel>,
        accepted_callback_id: CallbackId<'accepted>,
        action_name: &str,
    ) -> NodeResult<NodeActionServer<'entity, A>> {
        register_declared_action::<A>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::ActionServer,
                source_name: action_name,
                type_name: A::ACTION_NAME,
                type_hash: A::ACTION_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.action_hashes = Some(nros_node::ActionEndpointHashes::of::<A>());
                // GitHub #6839 -- what the server answers a goal it does not know.
                metadata.action_default_response =
                    Some(crate::node_metadata::ActionDefaultResponse(
                        nros_node::default_response_of::<A::Result>,
                    ));
                metadata.callback_id = Some(copy_str(goal_callback_id.as_str())?);
                metadata.callback_source = source.clone();
                metadata.action_cancel_callback_id = Some(copy_str(cancel_callback_id.as_str())?);
                metadata.action_cancel_source = metadata.callback_source.clone();
                metadata.action_accepted_callback_id =
                    Some(copy_str(accepted_callback_id.as_str())?);
                metadata.action_accepted_source = metadata.callback_source.clone();
                Ok(())
            },
        )?;
        Ok(NodeActionServer::new(id))
    }

    /// Declare an action server using `name` as the stable entity ID and
    /// default goal/cancel/accepted callback ID.
    #[track_caller]
    fn create_action_server_for_name<
        'entity,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
    ) -> NodeResult<NodeActionServer<'entity, A>> {
        self.declare_action_server::<A>(EntityId::new(name), CallbackId::new(name), name)
    }

    /// Declare an action server using `name` as the stable entity ID and
    /// explicit source callback names for goal, cancel, and accepted events.
    #[track_caller]
    fn create_action_server_for_name_with_callbacks<
        'entity,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
        goal_callback_name: &str,
        cancel_callback_name: &str,
        accepted_callback_name: &str,
    ) -> NodeResult<NodeActionServer<'entity, A>> {
        self.create_action_server_with_callbacks::<A>(
            EntityId::new(name),
            CallbackId::new(goal_callback_name),
            CallbackId::new(cancel_callback_name),
            CallbackId::new(accepted_callback_name),
            name,
        )
    }

    /// Declare an action server whose stable entity and callback IDs are
    /// both synthesized from the action-name literal, returning an
    /// [`ActionTag`] the Node author stores on `Self::State` and matches
    /// against the `Callback<'_>` delivered to
    /// [`ExecutableNode::on_callback`].
    ///
    /// The synthesized callback ID is shared by the goal / cancel /
    /// accepted callbacks (matching the default behavior of
    /// [`declare_action_server`](Self::declare_action_server)).
    ///
    /// Tag-only registration is restricted to the SERVER side: clients
    /// need a USABLE handle (`NodeActionClient`) to dispatch goals, so
    /// use the existing
    /// [`create_action_client_for_name`](Self::create_action_client_for_name) builder
    /// for the client side.
    #[track_caller]
    fn create_action_static<
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'static str,
    ) -> NodeResult<ActionTag> {
        self.create_action_server_for_name::<A>(name)?;
        Ok(ActionTag::new(name))
    }

    /// Declare an action client. Stable action client ID is required.
    #[track_caller]
    #[doc(hidden)]
    fn declare_action_client<
        'entity,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        id: EntityId<'entity>,
        action_name: &str,
    ) -> NodeResult<NodeActionClient<'entity, A>> {
        register_declared_action::<A>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::ActionClient,
                source_name: action_name,
                type_name: A::ACTION_NAME,
                type_hash: A::ACTION_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, _source| {
                metadata.action_hashes = Some(nros_node::ActionEndpointHashes::of::<A>());
                Ok(())
            },
        )?;
        Ok(NodeActionClient::new(id))
    }

    /// Declare an action client using `name` as the stable entity ID.
    #[track_caller]
    fn create_action_client_for_name<
        'entity,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
    ) -> NodeResult<NodeActionClient<'entity, A>> {
        self.declare_action_client::<A>(EntityId::new(name), name)
    }

    /// Declare an action client that delivers the goal RESULT + FEEDBACK to
    /// named callbacks (Phase 212.M-F.23). `name` is the stable entity ID. The
    /// executor auto-drives accept → feedback stream → result during spin and
    /// dispatches `ExecutableNode::on_callback` with `result_callback_name`
    /// (payload = result CDR) on completion, and with `feedback_callback_name`
    /// (payload = feedback CDR) per feedback message. Read either with
    /// `CallbackCtx::message::<A::Result>()` / `::<A::Feedback>()`. Without
    /// these the client can only `send_goal`; result + feedback are dropped.
    ///
    /// (Layout note: the action-client variant reuses the server-side
    /// `action_accepted_callback_id` metadata slot for the feedback callback —
    /// that field is unused on a client, so no new schema field is needed.)
    #[track_caller]
    fn create_action_client_with_callbacks_for_name<
        'entity,
        A: RosAction<
                Goal: nros_node::rmw_type_registry::MessageForRmw,
                Result: nros_node::rmw_type_registry::MessageForRmw,
                Feedback: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalRequest: nros_node::rmw_type_registry::MessageForRmw,
                SendGoalResponse: nros_node::rmw_type_registry::MessageForRmw,
                GetResultRequest: nros_node::rmw_type_registry::MessageForRmw,
                GetResultResponse: nros_node::rmw_type_registry::MessageForRmw,
                FeedbackMessage: nros_node::rmw_type_registry::MessageForRmw,
            >,
    >(
        &mut self,
        name: &'entity str,
        result_callback_name: &str,
        feedback_callback_name: &str,
    ) -> NodeResult<NodeActionClient<'entity, A>> {
        register_declared_action::<A>()?;
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id: EntityId::new(name),
                node_id,
                kind: EntityKind::ActionClient,
                source_name: name,
                type_name: A::ACTION_NAME,
                type_hash: A::ACTION_HASH,
                qos: QoSProfile::default(),
            },
            |metadata, source| {
                metadata.action_hashes = Some(nros_node::ActionEndpointHashes::of::<A>());
                metadata.callback_id = Some(copy_str(result_callback_name)?);
                metadata.action_accepted_callback_id = Some(copy_str(feedback_callback_name)?);
                metadata.callback_source = source.clone();
                Ok(())
            },
        )?;
        Ok(NodeActionClient::new(EntityId::new(name)))
    }

    /// Declare a parameter. Stable parameter ID is required.
    ///
    /// phase-515 R10: spelled `declare_parameter` until `Node` gained rclrs's
    /// inherent `declare_parameter::<T>(name)`, which an inherent method wins
    /// over a trait one with.
    #[track_caller]
    #[doc(hidden)]
    fn declare_parameter_with_id<'entity>(
        &mut self,
        id: EntityId<'entity>,
        name: &str,
        parameter_type: ParameterType,
    ) -> NodeResult<NodeParameter<'entity>> {
        self.declare_parameter_with_default(id, name, ParameterDefault::for_type(parameter_type)?)
    }

    /// Declare a parameter with a concrete source default.
    #[track_caller]
    #[doc(hidden)]
    fn declare_parameter_with_default<'entity>(
        &mut self,
        id: EntityId<'entity>,
        name: &str,
        default: ParameterDefault,
    ) -> NodeResult<NodeParameter<'entity>> {
        let node_id = self.__node_id()?;
        declare_in_place(
            self,
            EntityMetadataSpec {
                id,
                node_id,
                kind: EntityKind::Parameter,
                source_name: name,
                type_name: "",
                type_hash: "",
                qos: QoSProfile::default(),
            },
            |metadata, _source| {
                metadata.parameter_type = Some(default.parameter_type());
                metadata.parameter_default = Some(default);
                Ok(())
            },
        )?;
        Ok(NodeParameter::new(id))
    }

    /// Declare a parameter using `name` as the generated stable entity ID.
    #[track_caller]
    fn declare_parameter_for_name<'entity>(
        &mut self,
        name: &'entity str,
        parameter_type: ParameterType,
    ) -> NodeResult<NodeParameter<'entity>> {
        self.declare_parameter_with_id(EntityId::new(name), name, parameter_type)
    }

    /// Declare a parameter with a concrete source default, using `name` as
    /// the generated stable entity ID.
    #[track_caller]
    fn declare_parameter_for_name_with_default<'entity>(
        &mut self,
        name: &'entity str,
        default: ParameterDefault,
    ) -> NodeResult<NodeParameter<'entity>> {
        self.declare_parameter_with_default(EntityId::new(name), name, default)
    }

    /// Record optional effects for a callback.
    #[doc(hidden)]
    fn callback<'callback>(&mut self, id: CallbackId<'callback>) -> CallbackEffects<'_, 'callback> {
        CallbackEffects {
            executor: self.__executor_mut(),
            id,
        }
    }

    /// Record optional effects for a named callback without exposing
    /// `CallbackId` at the declaration site.
    fn callback_for_name<'callback>(
        &mut self,
        name: &'callback str,
    ) -> CallbackEffects<'_, 'callback> {
        self.callback(CallbackId::new(name))
    }
}

#[cfg(feature = "rmw-cffi")]
impl DeclarativeNode for crate::Node<'_, 'static> {
    fn __node_id(&mut self) -> NodeResult<NodeId<'static>> {
        let exec_id = self.id();
        frame_mut(self.__executor())?.stable_id_of(exec_id)
    }

    fn __declare_entity(&mut self, metadata: &mut EntityMetadata) -> NodeResult<()> {
        let exec_id = self.id();
        let executor = self.__executor();
        let frame = frame_mut(executor)?;
        if metadata.callback_group.is_none() {
            metadata.callback_group = frame.group_of(exec_id);
        }
        frame.admit_entity(
            metadata.id.as_str(),
            metadata.callback_id.as_ref().map(|c| c.as_str()),
        )?;
        frame.sink.create_entity(executor, metadata)?;
        frame.note_entity(
            metadata.id.as_str(),
            metadata.callback_id.as_ref().map(|c| c.as_str()),
        );
        Ok(())
    }

    fn __executor_mut(&mut self) -> &mut crate::Executor<'static> {
        self.__executor()
    }
}

/// Builder for optional callback effect metadata.
#[cfg(feature = "rmw-cffi")]
pub struct CallbackEffects<'ctx, 'id> {
    executor: &'ctx mut crate::Executor<'static>,
    id: CallbackId<'id>,
}

#[cfg(feature = "rmw-cffi")]
impl<'ctx, 'id> CallbackEffects<'ctx, 'id> {
    /// Record that callback reads from an entity.
    #[doc(hidden)]
    pub fn reads(self, entity_id: EntityId<'_>) -> NodeResult<Self> {
        let frame = frame_mut(self.executor)?;
        frame.sink.record_callback_effect(
            self.executor,
            self.id,
            CallbackEffectKind::Reads,
            entity_id,
        )?;
        Ok(self)
    }

    /// Record that callback reads from a declared entity handle.
    pub fn reads_entity(self, entity: &impl DeclaredEntity) -> NodeResult<Self> {
        self.reads(entity.entity_id())
    }

    /// Record that callback publishes via an entity.
    #[doc(hidden)]
    pub fn publishes(self, entity_id: EntityId<'_>) -> NodeResult<Self> {
        let frame = frame_mut(self.executor)?;
        frame.sink.record_callback_effect(
            self.executor,
            self.id,
            CallbackEffectKind::Publishes,
            entity_id,
        )?;
        Ok(self)
    }

    /// Record that callback publishes via a declared entity handle.
    pub fn publishes_entity(self, entity: &impl DeclaredEntity) -> NodeResult<Self> {
        self.publishes(entity.entity_id())
    }

    /// Record that callback writes to an entity or parameter.
    #[doc(hidden)]
    pub fn writes(self, entity_id: EntityId<'_>) -> NodeResult<Self> {
        let frame = frame_mut(self.executor)?;
        frame.sink.record_callback_effect(
            self.executor,
            self.id,
            CallbackEffectKind::Writes,
            entity_id,
        )?;
        Ok(self)
    }

    /// Record that callback writes to a declared entity handle.
    pub fn writes_entity(self, entity: &impl DeclaredEntity) -> NodeResult<Self> {
        self.writes(entity.entity_id())
    }
}

/// A declared source-level entity handle that can be referenced by callback effects.
#[doc(hidden)]
pub trait DeclaredEntity {
    /// Stable entity ID for metadata and generated runtime lookup.
    fn entity_id(&self) -> EntityId<'_>;
}

macro_rules! component_handle {
    ($name:ident $(, $type_param:ident)?) => {
        /// Source-level component entity handle.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name<'id $(, $type_param)?> {
            id: EntityId<'id>,
            _marker: PhantomData<($($type_param,)?)>,
        }

        impl<'id $(, $type_param)?> $name<'id $(, $type_param)?> {
            const fn new(id: EntityId<'id>) -> Self {
                Self {
                    id,
                    _marker: PhantomData,
                }
            }

            /// Stable entity ID.
            #[doc(hidden)]
            pub const fn id(&self) -> EntityId<'id> {
                self.id
            }
        }

        impl<'id $(, $type_param)?> DeclaredEntity for $name<'id $(, $type_param)?> {
            fn entity_id(&self) -> EntityId<'_> {
                self.id
            }
        }
    };
}

component_handle!(NodePublisher, M);
component_handle!(NodeSubscription, M);
component_handle!(NodeServiceServer, S);
component_handle!(NodeServiceClient, S);
component_handle!(NodeActionServer, A);
component_handle!(NodeActionClient, A);
component_handle!(NodeTimer);
component_handle!(NodeParameter);

// ============================================================================
// Phase 172 W.5.1 — executable component layer (callback bodies)
// ============================================================================
//
// The declarative `Node::register` above stays the planning/metadata SSOT.
// This layer binds *runnable* bodies: the generated runtime builds the
// component `State` once, then routes each fired callback to `on_callback` with
// a `CallbackCtx` that exposes the triggering payload + an immediate publish
// path. Publishers are self-contained transport handles
// (`EmbeddedRawPublisher::publish_raw(&self)`), so a body publishes immediately
// mid-spin with no executor re-entrancy and no deferred queue (causality
// preserved). Shared state across a component's callbacks is `&mut State`
// behind the generated runtime's `'static` storage — `no_std`, no `alloc`.

/// Resolves a component publisher by its stable [`EntityId`] for the
/// callback-body publish path (W.5.1).
///
/// The generated runtime implements this over its owned `'static` publishers;
/// metadata/discovery mode never constructs a [`CallbackCtx`], so it need not
/// implement this.
pub trait PublisherResolver {
    /// Publish raw CDR bytes through the publisher with this stable entity id.
    /// `Err(NodeDeclError::Runtime)` if no such publisher is registered or the
    /// transport rejects the write.
    fn publish_raw(&self, entity_id: &str, data: &[u8]) -> NodeResult<()>;

    /// Issue 2075 — request that the declared timer `entity_id` be reset
    /// (started, or restarted on a fresh period) or cancelled. The component
    /// runtime records it and applies it at the component's next tick, where
    /// the executor is free. The default answers
    /// [`NodeDeclError::UnknownTimer`]: a resolver with no timer table controls
    /// nothing.
    #[doc(hidden)]
    fn request_timer(&self, entity_id: &str, op: TimerOp) -> NodeResult<()> {
        let _ = (entity_id, op);
        Err(NodeDeclError::UnknownTimer)
    }

    /// #7437 -- queue CDR `request_cdr` on the service client `entity_id`, to
    /// be sent once the callback has returned, as timer ops are. `Busy`,
    /// `NoReplyCallback` and `RequestTooLarge` answer here, at the call. The
    /// default answers `Runtime`: a resolver with no client table sends
    /// nothing.
    #[doc(hidden)]
    fn queue_request(&self, entity_id: &str, request_cdr: &[u8]) -> NodeResult<()> {
        let _ = (entity_id, request_cdr);
        Err(NodeDeclError::Runtime)
    }

    /// The component cell, for the extension seam (`nros::extension`). The
    /// default answers `None`: a resolver that is not a component cell has
    /// no entries and runs no extension dispatch.
    #[cfg(feature = "rmw-cffi")]
    #[doc(hidden)]
    fn __extension(&self) -> Option<crate::extension::CellRef<'_>> {
        None
    }
}

/// Why a service client's reply callback runs with no reply.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoReply {
    /// The declared timeout passed, or the RMW backend gave the call up.
    TimedOut,
    /// A request queued from a callback could not be sent.
    SendFailed,
}

/// What [`CallbackCtx::reset_timer`] / [`CallbackCtx::cancel_timer`]
/// (and their [`TickCtx`] twins) ask of a declared timer.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimerOp {
    /// rcl's `rcl_timer_reset`: clear the cancelled state and start a fresh
    /// period. Starts a timer declared with `autostart = false`.
    Reset,
    /// rcl's `rcl_timer_cancel`: the timer stops firing until reset.
    Cancel,
}

/// Where a service / action-result callback body writes its reply (W.5.3): the
/// generated trampoline lends a `buf`; the body fills it via
/// [`CallbackCtx::reply`] and the trampoline reads `*written` back out.
struct ReplySink<'a> {
    buf: &'a mut [u8],
    written: &'a mut usize,
}

/// Where an action goal / cancel-decision callback writes its accept/reject
/// (W.5.3): the generated trampoline lends the out-slot, the body fills it via
/// [`CallbackCtx::set_goal_response`] / [`set_cancel_response`](CallbackCtx::set_cancel_response),
/// and the trampoline returns it. Decisions need no executor — unlike feedback /
/// result, which do (see the action-execution note in Phase 172 W.5.3).
enum DecisionSink<'a> {
    Goal(&'a mut GoalResponse),
    Cancel(&'a mut CancelResponse),
}

/// Why a protected subscription refused a frame: the frame's
/// [`FrameFault`](nros_rmw::companion::FrameFault).
#[cfg(feature = "safety-e2e")]
pub use nros_rmw::companion::FrameFault as RefusalReason;

/// A frame a protected subscription refused before it yielded a message, read
/// with [`CallbackCtx::refusal`].
// GitHub #7383.
#[cfg(feature = "safety-e2e")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal<'a> {
    topic: &'a str,
    reason: RefusalReason,
    refused: u32,
}

#[cfg(feature = "safety-e2e")]
impl<'a> Refusal<'a> {
    /// A refusal of a frame on `topic`, the subscription's `refused`-th.
    pub const fn new(topic: &'a str, reason: RefusalReason, refused: u32) -> Self {
        Self {
            topic,
            reason,
            refused,
        }
    }

    /// The subscription's topic, as declared.
    pub const fn topic(&self) -> &'a str {
        self.topic
    }

    /// Why the frame was refused.
    pub const fn reason(&self) -> RefusalReason {
        self.reason
    }

    /// Frames the subscription has refused so far, this one included.
    pub const fn refused_so_far(&self) -> u32 {
        self.refused
    }
}

/// Context handed to an executable component callback body (W.5.1).
///
/// Carries the triggering payload (raw CDR — empty for timers) plus the
/// publisher resolver, so a body can read its message and publish immediately.
/// Service / action-result callbacks additionally carry a `ReplySink` the body
/// fills via [`reply`](Self::reply); action goal / cancel callbacks carry a
/// `DecisionSink` the body fills via
/// [`set_goal_response`](Self::set_goal_response) /
/// [`set_cancel_response`](Self::set_cancel_response) (W.5.3).
/// issue 0461 — bytes of `unique_identifier_msgs/UUID` that precede the goal
/// fields in a SendGoal request. A fixed `uint8[16]` array: no length prefix.
const GOAL_UUID_LEN: usize = 16;

pub struct CallbackCtx<'a> {
    payload: &'a [u8],
    publishers: &'a dyn PublisherResolver,
    reply: Option<ReplySink<'a>>,
    decision: Option<DecisionSink<'a>>,
    /// Phase 250 (Wave 2) — E2E message-integrity status for a subscription that
    /// opted in via `.safety()`; `None` for every other callback (timers,
    /// services, non-safety subscriptions). Read with
    /// [`integrity`](Self::integrity). Gated with the capability so it is
    /// zero-cost when `safety-e2e` is off.
    #[cfg(feature = "safety-e2e")]
    integrity: Option<&'a crate::IntegrityStatus>,
    /// A frame this protected subscription refused before it yielded a
    /// message, for a dispatch that carries one instead of a message; `None`
    /// for every other dispatch. Read with [`refusal`](Self::refusal).
    // GitHub #7383.
    #[cfg(feature = "safety-e2e")]
    refusal: Option<&'a Refusal<'a>>,
    /// Phase 264 W4c — the executor's volatile parameter store, threaded by the dispatch
    /// site from the component cell (`None` until `[param_services]` registers the store).
    /// Read with [`parameter`](Self::parameter). Gated so it is zero-cost when
    /// `param-services` is off.
    #[cfg(feature = "param-store")]
    params: Option<&'a crate::ParameterServer<'a>>,
    /// phase-426 W3 — WHICH node's parameters `parameter()` reads.
    ///
    /// One set of six parameter services is registered per node and the store
    /// is keyed the same way, so a context that carries the store without the
    /// key can only ever answer for one node — which is how every component on
    /// a multi-node executor came to read the primary's values.
    #[cfg(feature = "param-store")]
    param_node: nros_params::NodeKey,
    /// Issue 2038 — the activation's call info, for a TIMER callback the
    /// runtime dispatched (`None` for every other callback). Read with
    /// [`timer_info`](Self::timer_info).
    timer_info: Option<crate::TimerCallInfo>,
    /// The requested deadline the dispatched subscription missed, for the
    /// reaction a missed deadline releases (`None` for every other callback).
    /// Read with [`deadline_missed`](Self::deadline_missed).
    // GitHub #7573.
    deadline_missed: Option<nros_rmw::CountStatus>,
    // GitHub #6840 -- the payload is an action GetResult reply, a whole
    // `GetResult_Response`, so `message::<M>()` decodes the result from it.
    // GitHub #7821 -- `Some` carries the status the server gave that result.
    action_result: Option<nros_core::GoalStatusCode>,
    /// Why no reply came for the request this callback answers, when none
    /// did. Read with [`reply_timed_out`](Self::reply_timed_out) and
    /// [`send_failed`](Self::send_failed).
    no_reply: Option<NoReply>,
    /// The metadata of the message being dispatched, for a subscription
    /// declared with
    /// [`create_subscription_for_callback_name_with_message_info`](DeclarativeNode::create_subscription_for_callback_name_with_message_info)
    /// (`None` for every other callback). Read with
    /// [`message_info`](Self::message_info). A reference, so a context that
    /// carries none costs one pointer.
    message_info: Option<&'a crate::MessageInfo>,
    /// The opaque value an extension dispatch carries (`nros::extension`);
    /// `None` for every other callback.
    #[cfg(feature = "rmw-cffi")]
    extension_payload: Option<crate::extension::Payload>,
    /// Whether the callback read `extension_payload`.
    #[cfg(feature = "rmw-cffi")]
    extension_read: core::cell::Cell<bool>,
}

impl<'a> CallbackCtx<'a> {
    /// The callback side of the one seam for companion packages
    /// (`nros::extension`), not a user API and not a general escape hatch.
    #[cfg(feature = "rmw-cffi")]
    #[doc(hidden)]
    pub fn __extension(&mut self) -> crate::extension::Call<'_> {
        crate::extension::Call::new(
            self.publishers.__extension(),
            self.extension_payload,
            Some(&self.extension_read),
        )
    }

    /// Attach an extension dispatch's payload, unread.
    #[cfg(feature = "rmw-cffi")]
    pub(crate) fn set_extension_payload(&mut self, payload: crate::extension::Payload) {
        self.extension_payload = Some(payload);
        self.extension_read.set(false);
    }

    /// Whether the callback read the extension payload.
    #[cfg(feature = "rmw-cffi")]
    pub(crate) fn extension_payload_read(&self) -> bool {
        self.extension_read.get()
    }

    /// Build a callback context with no reply sink (timer / subscription).
    /// `payload` is the entity's raw CDR (empty slice for timers).
    pub fn new(payload: &'a [u8], publishers: &'a dyn PublisherResolver) -> Self {
        Self {
            payload,
            publishers,
            reply: None,
            decision: None,
            #[cfg(feature = "safety-e2e")]
            integrity: None,
            #[cfg(feature = "safety-e2e")]
            refusal: None,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            no_reply: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
        }
    }

    // GitHub #6840.
    /// Mark this context's payload as an action result reply: a serialized
    /// `GetResult_Response`, decoded by [`message`](Self::message) as one stream.
    #[cfg_attr(not(nros_actions), allow(dead_code))]
    pub(crate) fn mark_action_result(&mut self, status: nros_core::GoalStatusCode) {
        self.action_result = Some(status);
    }

    /// How the goal behind this action client result callback ended:
    /// `Succeeded`, `Canceled` or `Aborted`, as the server reported it, or
    /// `Unknown` when the server REJECTED the goal, in which case there is no
    /// result and [`message`](Self::message) fails. That `Unknown` is this
    /// runtime's report of a rejection, not a status read off the wire: ROS
    /// has no rejected status, and a server's own UNKNOWN reply is never
    /// delivered here. `None` for every callback that is not an action
    /// client's result.
    ///
    /// A result whose status is not `Succeeded` still decodes with
    /// [`message`](Self::message), but holds whatever the server filled in for
    /// a goal that did not finish, so read this before treating it as the
    /// answer.
    pub fn goal_status(&self) -> Option<nros_core::GoalStatusCode> {
        self.action_result
    }

    /// Build a subscription context carrying E2E
    /// [`IntegrityStatus`](crate::IntegrityStatus) (the declarative `.safety()`
    /// path). The body reads both the message ([`message`](Self::message)) and
    /// the status ([`integrity`](Self::integrity)) in one callback, mirroring the
    /// imperative `FnMut(&M, &IntegrityStatus)` shape.
    #[cfg(feature = "safety-e2e")]
    pub fn new_with_integrity(
        payload: &'a [u8],
        publishers: &'a dyn PublisherResolver,
        integrity: &'a crate::IntegrityStatus,
    ) -> Self {
        Self {
            payload,
            publishers,
            reply: None,
            decision: None,
            integrity: Some(integrity),
            refusal: None,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            no_reply: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
        }
    }

    /// Build the context of a protected subscription's dispatch for a frame
    /// it refused: no message ([`message`](Self::message) is `Err`), no
    /// [`integrity`](Self::integrity), and the [`refusal`](Self::refusal).
    // GitHub #7383.
    #[cfg(feature = "safety-e2e")]
    pub fn new_with_refusal(
        publishers: &'a dyn PublisherResolver,
        refusal: &'a Refusal<'a>,
    ) -> Self {
        Self {
            payload: &[],
            publishers,
            reply: None,
            decision: None,
            integrity: None,
            refusal: Some(refusal),
            #[cfg(feature = "param-store")]
            params: None,
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
            no_reply: None,
        }
    }

    /// Build a callback context with a reply sink (service / action-result;
    /// W.5.3). The body fills `reply_buf` via [`reply`](Self::reply); the
    /// generated trampoline reads `*reply_written` back as the response length.
    pub fn with_reply(
        payload: &'a [u8],
        publishers: &'a dyn PublisherResolver,
        reply_buf: &'a mut [u8],
        reply_written: &'a mut usize,
    ) -> Self {
        *reply_written = 0;
        Self {
            payload,
            publishers,
            reply: Some(ReplySink {
                buf: reply_buf,
                written: reply_written,
            }),
            decision: None,
            #[cfg(feature = "safety-e2e")]
            integrity: None,
            #[cfg(feature = "safety-e2e")]
            refusal: None,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            no_reply: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
        }
    }

    /// Build a context for an action **goal** callback (W.5.3): the body decides
    /// accept/reject via [`set_goal_response`](Self::set_goal_response); the
    /// generated trampoline returns `*out`. `payload` is the goal CDR.
    pub fn with_goal_decision(
        payload: &'a [u8],
        publishers: &'a dyn PublisherResolver,
        out: &'a mut GoalResponse,
    ) -> Self {
        Self {
            payload,
            publishers,
            reply: None,
            decision: Some(DecisionSink::Goal(out)),
            #[cfg(feature = "safety-e2e")]
            integrity: None,
            #[cfg(feature = "safety-e2e")]
            refusal: None,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            no_reply: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
        }
    }

    /// Build a context for an action **cancel** callback (W.5.3): the body decides
    /// accept/reject via [`set_cancel_response`](Self::set_cancel_response).
    pub fn with_cancel_decision(
        payload: &'a [u8],
        publishers: &'a dyn PublisherResolver,
        out: &'a mut CancelResponse,
    ) -> Self {
        Self {
            payload,
            publishers,
            reply: None,
            decision: Some(DecisionSink::Cancel(out)),
            #[cfg(feature = "safety-e2e")]
            integrity: None,
            #[cfg(feature = "safety-e2e")]
            refusal: None,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            timer_info: None,
            deadline_missed: None,
            action_result: None,
            no_reply: None,
            message_info: None,
            #[cfg(feature = "rmw-cffi")]
            extension_payload: None,
            #[cfg(feature = "rmw-cffi")]
            extension_read: core::cell::Cell::new(false),
        }
    }

    /// Thread the executor's volatile parameter store into this context.
    /// The dispatch site calls this after construction (the store reaches the callback via
    /// the component cell, not the constructor args). No-op-equivalent when `None`.
    #[cfg(feature = "param-store")]
    pub fn set_param_server(
        &mut self,
        params: Option<&'a crate::ParameterServer<'a>>,
        node: nros_params::NodeKey,
    ) {
        self.params = params;
        self.param_node = node;
    }

    /// Read this node's parameter `name` as `T`, or `None` if the
    /// parameter is undeclared, the wrong type, or `[param_services]` is not enabled.
    /// Returns the **live** value — the launch-baked initial, or whatever a `ros2 param
    /// set` last wrote (values are volatile, lost at the next boot).
    #[cfg(feature = "param-store")]
    pub fn parameter<T: crate::ParameterVariant>(&self, name: &str) -> Option<T> {
        self.params
            // phase-426 W3 — the store is keyed by node, and the key is the
            // component's OWN node, threaded in beside the store by the
            // dispatch site. Reading PRIMARY here (which is what this did
            // until W3) makes the second node on an executor read its
            // sibling's values.
            .and_then(|server| server.get(self.param_node, name))
            .and_then(T::from_parameter_value)
    }

    /// Set the action goal-callback's accept/reject decision (W.5.3). `Err` when
    /// the callback is not a goal decision.
    pub fn set_goal_response(&mut self, response: GoalResponse) -> NodeResult<()> {
        match &mut self.decision {
            Some(DecisionSink::Goal(slot)) => {
                **slot = response;
                Ok(())
            }
            _ => Err(NodeDeclError::Runtime),
        }
    }

    /// Set the action cancel-callback's accept/reject decision (W.5.3). `Err` when
    /// the callback is not a cancel decision.
    ///
    /// `CancelResponse` here is the PER-GOAL decision
    /// (`Reject` / `Accept`), the twin of [`GoalResponse`] and the same two
    /// values C's `rclc_cancel_response_t` and C++'s `nros::CancelResponse`
    /// carry. It used to be the `action_msgs/srv/CancelGoal` RPC return code
    /// (now `nros_core::CancelResponseCode`), so answering "cancel this goal"
    /// was spelled `CancelResponse::Ok` — a whole-request status code used to
    /// decide one goal.
    pub fn set_cancel_response(&mut self, response: CancelResponse) -> NodeResult<()> {
        match &mut self.decision {
            Some(DecisionSink::Cancel(slot)) => {
                **slot = response;
                Ok(())
            }
            _ => Err(NodeDeclError::Runtime),
        }
    }

    /// Write the service / action reply as raw CDR bytes (W.5.3). `Err` when the
    /// callback has no reply sink (timer / subscription) or the reply exceeds the
    /// lent buffer.
    pub fn reply_raw(&mut self, data: &[u8]) -> NodeResult<()> {
        let sink = self.reply.as_mut().ok_or(NodeDeclError::Runtime)?;
        if data.len() > sink.buf.len() {
            return Err(NodeDeclError::Runtime);
        }
        sink.buf[..data.len()].copy_from_slice(data);
        *sink.written = data.len();
        Ok(())
    }

    /// Serialize `msg` and write it as the service / action reply (W.5.3).
    pub fn reply<M: RosMessage, const N: usize>(&mut self, msg: &M) -> NodeResult<()> {
        let mut buf = [0u8; N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut buf).map_err(|_| NodeDeclError::Runtime)?;
        msg.serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.reply_raw(&buf[..len])
    }

    /// Raw CDR payload of the triggering message / request. Empty for timers.
    pub fn payload(&self) -> &[u8] {
        self.payload
    }

    /// Whether this is a service client's reply callback running because NO
    /// reply came: the client's declared timeout passed (contract
    /// `cli.<endpoint>.timeout`), or none is declared and the RMW backend gave
    /// the call up. The payload is empty then. `false` for a reply, and in
    /// every other callback. See
    /// [`create_service_client_with_callback_for_name`](DeclarativeNode::create_service_client_with_callback_for_name).
    pub fn reply_timed_out(&self) -> bool {
        self.no_reply == Some(NoReply::TimedOut)
    }

    /// Whether this is a service client's reply callback running because a
    /// request sent from a callback ([`send_request_for_name`](Self::send_request_for_name))
    /// could not be sent once that callback returned. The payload is empty
    /// then, and [`reply_timed_out`](Self::reply_timed_out) is `false`.
    ///
    /// The reply callback is the one place a component hears what became of
    /// a request, whichever context sent it: a reply (neither flag), a
    /// timeout (`reply_timed_out`), or a send that failed (`send_failed`).
    pub fn send_failed(&self) -> bool {
        self.no_reply == Some(NoReply::SendFailed)
    }

    /// Mark this context as a service call that got no reply, and why.
    pub(crate) fn mark_no_reply(&mut self, why: NoReply) {
        self.no_reply = Some(why);
    }

    /// The call info of the timer activation being dispatched:
    /// when it was due (`expected_call_time`) and when the executor ran it
    /// (`actual_call_time`), in nanoseconds on the timer's clock. `Some` only
    /// in a declared TIMER's callback; `None` for subscriptions, services and
    /// actions. The same two numbers `Node::create_timer_with_info` and C++'s
    /// `rclcpp::TimerInfo` receive — one producer, the executor's dispatcher.
    pub fn timer_info(&self) -> Option<&crate::TimerCallInfo> {
        self.timer_info.as_ref()
    }

    /// The subscription's requested deadline was missed: this callback is the
    /// reaction the contract releases when the subscription takes no message
    /// for its `qos.deadline_ms` (`on_violation` with `mechanism: qos`). The
    /// count says how many deadline periods passed in total and since the
    /// last such call. `Some` only in that dispatch, which carries no message;
    /// `None` for every other callback.
    ///
    /// The executor keeps the deadline: it expires one deadline after the
    /// dispatch that took the subscription's last message, and this callback
    /// runs as a job at the subscription's own level, once per silent period.
    // GitHub #7573.
    pub fn deadline_missed(&self) -> Option<nros_rmw::CountStatus> {
        self.deadline_missed
    }

    /// The metadata of the message being dispatched: its source and
    /// received timestamps, its publisher GID and its sequence number (the
    /// stock ROS `MessageInfo`). `Some` only in the callback of a subscription
    /// declared with
    /// [`create_subscription_for_callback_name_with_message_info`](DeclarativeNode::create_subscription_for_callback_name_with_message_info);
    /// `None` for every other callback, and from a backend that reports no
    /// metadata. A field the backend does not fill reads its default, as
    /// `MessageInfo` documents.
    ///
    /// Asking costs the subscription its in-place dispatch: the metadata has
    /// to be staged beside the payload, so the subscription claims a receive
    /// region where a plain one would not. That is why it is opt-in.
    pub fn message_info(&self) -> Option<&crate::MessageInfo> {
        self.message_info
    }

    /// Attach the dispatched message's metadata. The runtime's
    /// subscription dispatch calls this after construction, as it does
    /// `set_timer_info`.
    #[doc(hidden)]
    pub fn set_message_info(&mut self, info: &'a crate::MessageInfo) {
        self.message_info = Some(info);
    }

    /// Attach a timer activation's call info. The runtime's
    /// timer dispatch calls this after construction, as it does
    /// `set_param_server`.
    #[doc(hidden)]
    pub fn set_timer_info(&mut self, info: crate::TimerCallInfo) {
        self.timer_info = Some(info);
    }

    /// Attach the deadline a subscription missed. The runtime's deadline
    /// dispatch calls this after construction.
    // GitHub #7573.
    #[doc(hidden)]
    pub fn set_deadline_missed(&mut self, status: nros_rmw::CountStatus) {
        self.deadline_missed = Some(status);
    }

    /// Reset the declared timer `timer`: rclcpp's
    /// `TimerBase::reset()`. Starts a timer declared with `autostart = false`
    /// ([`DeclarativeNode::create_timer_for_callback_name_with_autostart`]),
    /// and restarts a running one on a fresh period.
    ///
    /// The request is applied at this component's next tick, in the same
    /// spin, once the callbacks of the pass have run: a callback does not hold
    /// the executor. `timer` is the timer's entity id, which for the
    /// `..._for_callback_name` verbs is the callback name. Answers
    /// [`NodeDeclError::UnknownTimer`] when this component has no controllable
    /// timer by that id (see [`EntityBounds::timers`]).
    ///
    /// ```ignore
    /// ctx.reset_timer(nros::EntityId::new("on_tick"))?;
    /// ```
    pub fn reset_timer(&self, timer: EntityId<'_>) -> NodeResult<()> {
        self.publishers
            .request_timer(timer.as_str(), TimerOp::Reset)
    }

    /// Cancel the declared timer `timer`: rclcpp's
    /// `TimerBase::cancel()`. It stops firing until [`reset_timer`](Self::reset_timer).
    /// Applied at the next tick, like `reset_timer`.
    pub fn cancel_timer(&self, timer: EntityId<'_>) -> NodeResult<()> {
        self.publishers
            .request_timer(timer.as_str(), TimerOp::Cancel)
    }

    /// E2E message-integrity status (CRC + sequence gap/dup)
    /// for this dispatch. `Some` only when the firing subscription opted in via
    /// `.safety()`; `None` for timers, services, and non-safety subscriptions.
    /// Read it alongside [`message`](Self::message) — the status describes the
    /// message you just received.
    ///
    /// Check `crc_valid` before reading any field: a nano-ros frame whose CRC
    /// failed is still delivered, with `crc_valid == Some(false)`, and
    /// `crc_valid == None` means nothing checked it. Such a message may still
    /// deserialize, and must not be trusted.
    ///
    /// The fields mean the same for nano-ros frames and for E2E companion
    /// frames from a stock ROS 2 publisher:
    ///
    /// | Field               | Meaning                                                  |
    /// | :------------------ | :------------------------------------------------------- |
    /// | `crc_valid`         | `Some(true)` checked and intact                          |
    /// | `gap`               | frames lost just before this one (0 = none)              |
    /// | `duplicate`         | repeated or out of order: not past the last one          |
    /// | `publisher_changed` | first message from another publisher; counting restarts  |
    /// | `age_ms`            | publish to take, `None` when it cannot be judged         |
    /// | `late`              | over the stated latency bound, or its age is unknown     |
    ///
    /// A frame refused before it yielded a message arrives as its own dispatch
    /// instead; see [`refusal`](Self::refusal).
    #[cfg(feature = "safety-e2e")]
    pub fn integrity(&self) -> Option<&crate::IntegrityStatus> {
        self.integrity
    }

    /// The frame this dispatch reports instead of a message: `Some` when a
    /// protected subscription refused a frame before it yielded one, `None`
    /// for every other dispatch. On such a dispatch
    /// [`message`](Self::message) is `Err` and [`integrity`](Self::integrity)
    /// is `None`.
    ///
    /// A protected subscription (declared `.._with_safety`) receives every
    /// refusal, in arrival order, between the messages that arrived before and
    /// after it, on the same thread. Only E2E companion frames are refused: a
    /// nano-ros frame whose CRC fails arrives as a message whose
    /// `integrity().crc_valid` is `Some(false)`. That message may still
    /// deserialize, and must not be trusted.
    // GitHub #7383.
    #[cfg(feature = "safety-e2e")]
    pub fn refusal(&self) -> Option<&Refusal<'a>> {
        self.refusal
    }

    /// Deserialize the triggering payload as `M` (subscription / service-request
    /// bodies). `Err` if the payload is malformed for `M`.
    pub fn message<M: RosMessage>(&self) -> NodeResult<M> {
        // GitHub #7383 -- a refused frame has no message.
        #[cfg(feature = "safety-e2e")]
        if self.refusal.is_some() {
            return Err(NodeDeclError::Runtime);
        }
        let mut reader =
            crate::CdrReader::new_with_header(self.payload).map_err(|_| NodeDeclError::Runtime)?;
        // issue 0461 — an action GOAL callback's payload is the whole SendGoal
        // request, `[CDR header][goal_id uuid][goal fields]`. Without this skip
        // the reader is sitting on the uuid and a goal type decodes its first
        // four bytes — the goal counter, so every goal looked like `order = 1`.
        //
        // The goal_id reaches the callback by other means (the server's
        // `for_each_active_goal_for_name`), so it is framing here, not data.
        // Same shape as the typed `try_accept_goal` path, which has always
        // skipped it and has always decoded correctly.
        if matches!(self.decision, Some(DecisionSink::Goal(_))) {
            for _ in 0..GOAL_UUID_LEN {
                let _ = reader.read_u8();
            }
        }
        // GitHub #6840 -- an action result callback's payload is the whole
        // GetResult reply, ONE stream `{int8 status; Result result}`: the
        // result's first member is aligned by its own type right after the
        // status, so it is decoded in that stream, never cut out of it.
        if self.action_result.is_some() {
            return nros_core::decode_get_result_response::<M>(&mut reader)
                .map(|(_status, result)| result)
                .map_err(|_| NodeDeclError::Runtime);
        }
        M::deserialize(&mut reader).map_err(|_| NodeDeclError::Runtime)
    }

    /// Send a raw-CDR service request from this callback; see
    /// [`Self::send_request_for_name`].
    #[doc(hidden)]
    pub fn send_request_raw(&self, service: EntityId<'_>, request_cdr: &[u8]) -> NodeResult<()> {
        self.publishers.queue_request(service.as_str(), request_cdr)
    }

    /// [`Self::send_request_for_name`] with a request already serialized as CDR
    /// (encapsulation header included).
    pub fn send_request_raw_for_name(&self, name: &str, request_cdr: &[u8]) -> NodeResult<()> {
        self.send_request_raw(EntityId::new(name), request_cdr)
    }

    /// Send a typed service request from this callback; see
    /// [`Self::send_request_for_name`].
    #[doc(hidden)]
    pub fn send_request<Req: RosMessage, const N: usize>(
        &self,
        service: EntityId<'_>,
        request: &Req,
    ) -> NodeResult<()> {
        let mut buf = [0u8; N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut buf).map_err(|_| NodeDeclError::Runtime)?;
        request
            .serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.send_request_raw(service, &buf[..len])
    }

    /// Send a typed request through the service client synthesized from `name`,
    /// from a callback: the twin of [`TickCtx::send_request_for_name`] for a
    /// component that decides to send while handling a message, and has no
    /// `tick` to send from. `N` stack-sizes the request's CDR buffer.
    ///
    /// The request is kept in a buffer the client holds and sent once this
    /// callback has returned, in the same spin, as timer ops are: a callback
    /// does not hold the executor. Its reply, timeout or failed send runs the
    /// client's reply callback, like a request sent from `tick`.
    ///
    /// Answered at the call, with nothing sent: [`NodeDeclError::Busy`] while
    /// the client's previous request is queued or waits for its reply,
    /// [`NodeDeclError::NoReplyCallback`] for a client declared without one,
    /// and [`NodeDeclError::RequestTooLarge`] for a request past the client's
    /// buffer. That buffer is one receive buffer of the image
    /// (`NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`, derived from the largest
    /// type the image declares; 1,024 bytes when a type states no bound), and
    /// every client declared with a reply callback holds one in the executor
    /// arena.
    ///
    /// ```ignore
    /// // in `on_callback`, for "on_stop":
    /// ctx.send_request_for_name::<TriggerRequest, 64>("/safe_stop", &TriggerRequest {})?;
    /// ```
    pub fn send_request_for_name<Req: RosMessage, const N: usize>(
        &self,
        name: &str,
        request: &Req,
    ) -> NodeResult<()> {
        self.send_request::<Req, N>(EntityId::new(name), request)
    }

    /// Publish raw CDR bytes through the named publisher entity (immediate).
    #[doc(hidden)]
    pub fn publish_raw(&self, publisher: EntityId<'_>, data: &[u8]) -> NodeResult<()> {
        self.publishers.publish_raw(publisher.as_str(), data)
    }

    /// Serialize `msg` into an `N`-byte stack buffer and publish it (immediate).
    /// `N` must be ≥ the CDR-encoded size of `msg`; the generated runtime picks
    /// it from the message type.
    #[doc(hidden)]
    pub fn publish<M: RosMessage, const N: usize>(
        &self,
        publisher: EntityId<'_>,
        msg: &M,
    ) -> NodeResult<()> {
        let mut buf = [0u8; N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut buf).map_err(|_| NodeDeclError::Runtime)?;
        msg.serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.publish_raw(publisher, &buf[..len])
    }

    /// Serialize `msg` and publish through the entity synthesized from `topic`.
    ///
    /// This pairs with
    /// [`DeclarativeNode::create_publisher_for_topic`], allowing simple callback
    /// bodies to use the ROS topic literal instead of restating an unrelated
    /// stable entity ID.
    pub fn publish_to_topic<M: RosMessage, const N: usize>(
        &self,
        topic: &str,
        msg: &M,
    ) -> NodeResult<()> {
        self.publish::<M, N>(EntityId::new(topic), msg)
    }
}

/// The executable counterpart of [`Component`] (W.5.1).
///
/// `register` (declarative) stays the planning SSOT; this binds runnable
/// bodies. The generated runtime builds [`State`](ExecutableNode::State) once via
/// [`init`](ExecutableNode::init), then routes every fired callback to
/// [`on_callback`](ExecutableNode::on_callback). Trait-dispatch (no boxed `dyn`, no
/// `alloc`) keeps it `no_std`.
/// Executor-backed action operations a [`TickCtx`] drives (W.5.6).
///
/// Action result/feedback need `&mut Executor` (`complete_goal_raw` /
/// `publish_feedback_raw`), which a mid-spin *callback* can't hold (the executor
/// is borrowed) — so they run from [`ExecutableNode::tick`], between spins.
/// The generated runtime implements this over the real executor + the action
/// servers' handles (resolved by stable action entity id); the component never
/// sees the executor directly. Kept as a trait so [`TickCtx`] stays `no_std` +
/// free of the `rmw-cffi`-gated `Executor` type.
pub trait ActionExecutor {
    /// Complete the goal `goal_id` on action `action_entity` with raw CDR result.
    fn complete_goal_raw(
        &mut self,
        action_entity: &str,
        goal_id: &GoalUuid,
        status: GoalStatusCode,
        result: &[u8],
    ) -> NodeResult<()>;

    /// Publish raw CDR feedback for `goal_id` on action `action_entity`.
    fn publish_feedback_raw(
        &mut self,
        action_entity: &str,
        goal_id: &GoalUuid,
        feedback: &[u8],
    ) -> NodeResult<()>;

    /// Visit every goal on `action_entity` that has been accepted but not yet
    /// completed, with its id + current status. The execution seam: a `tick` body
    /// has no other way to learn an accepted goal's id (the goal-decision callback
    /// doesn't surface it), so it iterates here to drive feedback / completion.
    fn for_each_active_goal(
        &self,
        action_entity: &str,
        visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
    );
}

/// Executor-backed CLIENT operations a [`TickCtx`] drives.
///
/// Service-client `call` + action-client `send_goal` need `&mut Executor`
/// (the W.5.6 client handles live on the executor), which a mid-spin
/// callback can't hold. They run from [`ExecutableNode::tick`], between
/// spins. The generated runtime impls this over the real executor + the
/// service/action client handles (resolved by stable client entity id); the
/// component never sees the executor directly. Kept as a trait so [`TickCtx`]
/// stays `no_std` + free of the `rmw-cffi`-gated `Executor` type.
///
/// Mirrors the sibling [`ActionExecutor`] (server-side ops). Splitting
/// client vs server keeps each trait small + lets an implementor (the
/// single-node runtime's tick-side client dispatch; once the codegen-side
/// ~~`GenClientDispatch`~~) resolve client handles independently from
/// server handles.
pub trait ClientDispatch {
    /// Issue a service-client request on `service_entity` carrying CDR
    /// `request_cdr`; block on the reply, write the response CDR into
    /// `response_buf`, return the response length in bytes.
    ///
    /// The synchronous block is built on the executor-driven
    /// `send_request_raw` + `take_response_raw` pair (phase-301: the
    /// RMW layer has no blocking call) — the tick hook drives the
    /// executor between callback dispatch, so a blocked `call_raw`
    /// does not starve other callbacks (each tick yields back to the
    /// runtime after returning).
    fn call_raw(
        &mut self,
        service_entity: &str,
        request_cdr: &[u8],
        response_buf: &mut [u8],
    ) -> NodeResult<usize>;

    /// Send CDR `request_cdr` through the service client `service_entity` and
    /// return at once. The reply, or its timeout, arrives in the client's
    /// declared reply callback.
    ///
    /// Default `Err(NodeDeclError::Runtime)`, for an implementor with no
    /// callback dispatch.
    fn send_request_raw(&mut self, service_entity: &str, request_cdr: &[u8]) -> NodeResult<()> {
        let _ = (service_entity, request_cdr);
        Err(NodeDeclError::Runtime)
    }

    /// Send an action-client goal request on `action_entity` carrying
    /// CDR `goal_cdr`; return the assigned [`GoalUuid`] (server-stamped on
    /// the goal-accept response). Result + feedback streams arrive via
    /// callback dispatch — not this method.
    fn send_goal_raw(&mut self, action_entity: &str, goal_cdr: &[u8]) -> NodeResult<GoalUuid>;

    /// Whether a server for the service client `service_entity` is CURRENTLY
    /// discoverable — `rclcpp::ClientBase::service_is_ready`, for a tick.
    ///
    /// phase-428 W13. Three answers: `Ok(true)`, `Ok(false)`, or `Err` when
    /// the backend cannot say (no discovery channel, or the entity is
    /// unknown). A tick that gates its first `call_raw` on `Ok(true)` and
    /// treats `Err` as "call anyway" keeps the request-is-the-probe behaviour
    /// on backends without discovery and stops sending into the void on the
    /// ones with it.
    ///
    /// Default `Err(NodeDeclError::Runtime)` — "cannot say" — so an
    /// implementor that predates this method (the orchestration codegen's
    /// dispatch) keeps its shape.
    fn service_is_ready(&self, service_entity: &str) -> NodeResult<bool> {
        let _ = service_entity;
        Err(NodeDeclError::Runtime)
    }

    /// Whether a server for the action client `action_entity` is CURRENTLY
    /// discoverable — `rclcpp_action::Client::action_server_is_ready`, for a
    /// tick. Same three answers as [`Self::service_is_ready`], read off the
    /// action's `send_goal` service (issue 1918): a goal sent before the server
    /// has declared it is answered by nobody, and the declarative client sends
    /// ONCE.
    fn action_server_is_ready(&self, action_entity: &str) -> NodeResult<bool> {
        let _ = action_entity;
        Err(NodeDeclError::Runtime)
    }
}

// phase-572 W2.
/// The ROS graph queries a component context forwards: the
/// fourteen the executor's [`Node`](crate::Node) has, which are rclrs's names,
/// with the executor's visitor signatures. Object-safe, so a context holds it
/// as `&mut dyn GraphQuery`.
///
/// Every answer is what has been DISCOVERED and never blocks: an empty visit
/// or a low count is "not seen yet", never proof of absence, and
/// `Err(Transport(Unsupported))` from a backend with no graph is a different
/// answer from empty.
///
/// An implementor reaches the executor's session for the length of ONE call
/// and keeps nothing: no session pointer outlives the query.
pub trait GraphQuery {
    /// `visit(name, namespace)` per node on the graph.
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// `visit(name, namespace, enclave)`; `enclave` is `None` where the
    /// backend does not track one.
    fn get_node_names_with_enclaves(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// `visit(topic, types)` once per distinct topic.
    fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// `visit(service, types)` once per distinct service.
    fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// Publishers visible on `topic_name`.
    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, crate::NodeError>;
    /// Subscriptions visible on `topic_name`.
    fn count_subscriptions(&mut self, topic_name: &str) -> Result<usize, crate::NodeError>;
    /// Clients visible on `service_name`.
    fn count_clients(&mut self, service_name: &str) -> Result<usize, crate::NodeError>;
    /// Servers visible on `service_name`.
    fn count_services(&mut self, service_name: &str) -> Result<usize, crate::NodeError>;
    /// The topics node `node_name` in `node_namespace` publishes.
    fn get_publisher_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// The topics node `node_name` in `node_namespace` subscribes to.
    fn get_subscription_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// The services node `node_name` in `node_namespace` serves.
    fn get_service_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// The services node `node_name` in `node_namespace` is a client of.
    fn get_client_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// The publishers on `topic_name`, one visit each.
    fn get_publishers_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError>;
    /// The subscriptions on `topic_name`, one visit each.
    fn get_subscriptions_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError>;
}

/// The executor answers each query with its own graph method: the same
/// session path its [`Node`](crate::Node) uses, never a second implementation.
#[cfg(feature = "rmw-cffi")]
impl GraphQuery for crate::Executor<'_> {
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_node_names(self, &mut |name, ns, _enclave| visit(name, ns))
    }
    fn get_node_names_with_enclaves(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_node_names(self, visit)
    }
    fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_topic_names_and_types(self, visit)
    }
    fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_service_names_and_types(self, visit)
    }
    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
        crate::Executor::count_publishers(self, topic_name)
    }
    fn count_subscriptions(&mut self, topic_name: &str) -> Result<usize, crate::NodeError> {
        crate::Executor::count_subscribers(self, topic_name)
    }
    fn count_clients(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
        crate::Executor::count_clients(self, service_name)
    }
    fn count_services(&mut self, service_name: &str) -> Result<usize, crate::NodeError> {
        crate::Executor::count_services(self, service_name)
    }
    fn get_publisher_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_publisher_names_and_types_by_node(
            self,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_subscription_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_subscription_names_and_types_by_node(
            self,
            node_name,
            node_namespace,
            visit,
        )
    }
    fn get_service_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_service_names_and_types_by_node(self, node_name, node_namespace, visit)
    }
    fn get_client_names_and_types_by_node(
        &mut self,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_client_names_and_types_by_node(self, node_name, node_namespace, visit)
    }
    fn get_publishers_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_publishers_info_by_topic(self, topic_name, visit)
    }
    fn get_subscriptions_info_by_topic(
        &mut self,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), crate::NodeError> {
        crate::Executor::get_subscriptions_info_by_topic(self, topic_name, visit)
    }
}

/// Context handed to [`ExecutableNode::tick`] (W.5.6 + M-F.4): the per-spin
/// hook that runs *between* callback dispatch, where the executor is free.
/// Exposes the immediate publish path (like `CallbackCtx`) plus executor-backed
/// action-server ops (complete goal / publish feedback) AND executor-backed
/// client-side ops (service `call` / action-client `send_goal`). Callbacks
/// can't perform any of these since they don't hold the executor.
pub struct TickCtx<'a> {
    publishers: &'a dyn PublisherResolver,
    actions: &'a mut dyn ActionExecutor,
    clients: &'a mut dyn ClientDispatch,
    /// Phase 264 W4c — the executor's volatile parameter store, threaded by the tick
    /// driver (`tick_one_cell` already holds the executor). `None` until
    /// `[param_services]` registers the store. Read with [`parameter`](Self::parameter).
    #[cfg(feature = "param-store")]
    params: Option<&'a crate::ParameterServer<'a>>,
    /// phase-426 W3 — WHICH node's parameters `parameter()` reads.
    ///
    /// One set of six parameter services is registered per node and the store
    /// is keyed the same way, so a context that carries the store without the
    /// key can only ever answer for one node — which is how every component on
    /// a multi-node executor came to read the primary's values.
    #[cfg(feature = "param-store")]
    param_node: nros_params::NodeKey,
    /// phase-572 W2 -- the graph queries, threaded by the tick driver
    /// (`set_graph`). `None` until then, and each query then answers
    /// `NotInitialized`.
    graph: Option<&'a mut dyn GraphQuery>,
}

impl<'a> TickCtx<'a> {
    /// Build a tick context (called by the generated runtime each spin).
    pub fn new(
        publishers: &'a dyn PublisherResolver,
        actions: &'a mut dyn ActionExecutor,
        clients: &'a mut dyn ClientDispatch,
    ) -> Self {
        Self {
            publishers,
            actions,
            clients,
            #[cfg(feature = "param-store")]
            params: None,
            // phase-426 W3 — the store is keyed by node and this context does
            // not know which one until the dispatch site says so
            // (`set_param_server`). PRIMARY until then, which is the executor's
            // first node and what a single-node image means.
            #[cfg(feature = "param-store")]
            param_node: nros_params::NodeKey::PRIMARY,
            graph: None,
        }
    }

    /// Thread the graph queries in: the tick driver's own [`GraphQuery`],
    /// which reaches the executor for the length of each call.
    pub fn set_graph(&mut self, graph: &'a mut dyn GraphQuery) {
        self.graph = Some(graph);
    }

    fn graph_query(&mut self) -> Result<&mut dyn GraphQuery, crate::NodeError> {
        match self.graph.as_deref_mut() {
            Some(g) => Ok(g),
            None => Err(crate::NodeError::NotInitialized),
        }
    }

    graph_query_forwarders!(graph_query);

    /// The tick side of the one seam for companion packages
    /// (`nros::extension`), not a user API and not a general escape hatch. A
    /// tick carries no payload.
    #[cfg(feature = "rmw-cffi")]
    #[doc(hidden)]
    pub fn __extension(&mut self) -> crate::extension::Call<'_> {
        crate::extension::Call::new(self.publishers.__extension(), None, None)
    }

    /// Thread the executor's volatile parameter store in (the tick
    /// driver holds the executor directly). No-op-equivalent when `None`.
    #[cfg(feature = "param-store")]
    pub fn set_param_server(
        &mut self,
        params: Option<&'a crate::ParameterServer<'a>>,
        node: nros_params::NodeKey,
    ) {
        self.params = params;
        self.param_node = node;
    }

    /// Read this node's parameter `name` as `T` during `tick`, or `None`
    /// if undeclared, the wrong type, or `[param_services]` is off. Returns the live
    /// value (baked initial or last `ros2 param set`; volatile, lost at the next boot).
    #[cfg(feature = "param-store")]
    pub fn parameter<T: crate::ParameterVariant>(&self, name: &str) -> Option<T> {
        self.params
            // phase-426 W3 — the store is keyed by node, and the key is the
            // component's OWN node, threaded in beside the store by the
            // dispatch site. Reading PRIMARY here (which is what this did
            // until W3) makes the second node on an executor read its
            // sibling's values.
            .and_then(|server| server.get(self.param_node, name))
            .and_then(T::from_parameter_value)
    }

    /// Reset the declared timer `timer` from `tick`: rclcpp's
    /// `TimerBase::reset()`. See [`CallbackCtx::reset_timer`]; from a tick the
    /// request is applied as soon as `tick` returns.
    pub fn reset_timer(&self, timer: EntityId<'_>) -> NodeResult<()> {
        self.publishers
            .request_timer(timer.as_str(), TimerOp::Reset)
    }

    /// Cancel the declared timer `timer` from `tick`: rclcpp's
    /// `TimerBase::cancel()`. See [`CallbackCtx::cancel_timer`].
    pub fn cancel_timer(&self, timer: EntityId<'_>) -> NodeResult<()> {
        self.publishers
            .request_timer(timer.as_str(), TimerOp::Cancel)
    }

    /// Publish raw CDR bytes through the named publisher entity (immediate).
    #[doc(hidden)]
    pub fn publish_raw(&self, publisher: EntityId<'_>, data: &[u8]) -> NodeResult<()> {
        self.publishers.publish_raw(publisher.as_str(), data)
    }

    /// Serialize `msg` into an `N`-byte stack buffer and publish it (immediate).
    #[doc(hidden)]
    pub fn publish<M: RosMessage, const N: usize>(
        &self,
        publisher: EntityId<'_>,
        msg: &M,
    ) -> NodeResult<()> {
        let mut buf = [0u8; N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut buf).map_err(|_| NodeDeclError::Runtime)?;
        msg.serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.publish_raw(publisher, &buf[..len])
    }

    /// Serialize `msg` and publish through the entity synthesized from `topic`.
    ///
    /// This pairs with [`DeclarativeNode::create_publisher_for_topic`] for
    /// executable tick hooks.
    pub fn publish_to_topic<M: RosMessage, const N: usize>(
        &self,
        topic: &str,
        msg: &M,
    ) -> NodeResult<()> {
        self.publish::<M, N>(EntityId::new(topic), msg)
    }

    /// Complete an action goal with a typed result (W.5.6 — needs the executor,
    /// hence tick-only).
    #[doc(hidden)]
    pub fn complete_goal<R: RosMessage, const N: usize>(
        &mut self,
        action: EntityId<'_>,
        goal_id: &GoalUuid,
        status: GoalStatusCode,
        result: &R,
    ) -> NodeResult<()> {
        // RFC-0069 / issue 0418 — NO inner encapsulation header. ROS 2's
        // `<Action>_GetResult_Response` is ONE CDR message: `[header][status][result
        // fields]`. This used to write a second header inside the envelope, which
        // made the payload `[outer][status][pad][INNER][fields]` — self-consistent
        // with nano-ros's own raw consumer and undecodable by any `rcl_action` peer
        // or by nano-ros's TYPED path.
        //
        // The issue-0035 corruption that motivated the old header ("the reader eats
        // the first data word … `sequence` deserialized to len 0") is now prevented
        // on the READ side instead: the executor splices the envelope's encap onto
        // the body before the callback sees it, so `CallbackCtx::message` still
        // receives a well-formed CDR message. Producer and consumer changed
        // together — either alone reproduces #35.
        //
        // GitHub #6840 -- and the result is serialized INSIDE that one message,
        // after the status, never on its own: a result whose first member is
        // narrower than 4 bytes, or that holds an 8-byte member under XCDR1,
        // is aligned differently there. `N` holds the whole response.
        let mut buf = [0u8; N];
        let len = nros_node::encode_get_result_response(&mut buf, result)
            .map_err(|_| NodeDeclError::Runtime)?;
        self.actions
            .complete_goal_raw(action.as_str(), goal_id, status, &buf[..len])
    }

    /// Complete an action goal on the action entity synthesized from `name`.
    ///
    /// This pairs with
    /// [`DeclarativeNode::create_action_server_for_name`] and
    /// [`DeclarativeNode::create_action_server_for_name_with_callbacks`].
    pub fn complete_goal_for_name<R: RosMessage, const N: usize>(
        &mut self,
        name: &str,
        goal_id: &GoalUuid,
        status: GoalStatusCode,
        result: &R,
    ) -> NodeResult<()> {
        self.complete_goal::<R, N>(EntityId::new(name), goal_id, status, result)
    }

    /// Visit each active (accepted, not yet completed) goal on `action` with its
    /// id + status — how a `tick` body discovers goals to feed / complete. Collect
    /// the ids you want to act on, then call [`Self::publish_feedback`] /
    /// [`Self::complete_goal`] after the visit returns (those borrow `self`
    /// mutably, so they can't run inside `visit`).
    #[doc(hidden)]
    pub fn for_each_active_goal(
        &self,
        action: EntityId<'_>,
        visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
    ) {
        self.actions.for_each_active_goal(action.as_str(), visit);
    }

    /// Visit active goals on the action entity synthesized from `name`.
    pub fn for_each_active_goal_for_name(
        &self,
        name: &str,
        visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
    ) {
        self.for_each_active_goal(EntityId::new(name), visit);
    }

    /// Publish typed feedback for an active action goal (W.5.6 — tick-only).
    #[doc(hidden)]
    pub fn publish_feedback<F: RosMessage, const N: usize>(
        &mut self,
        action: EntityId<'_>,
        goal_id: &GoalUuid,
        feedback: &F,
    ) -> NodeResult<()> {
        // RFC-0069 / issue 0418 — NO inner encapsulation header; see
        // `complete_goal` above. ROS 2's `<Action>_FeedbackMessage` is ONE CDR
        // message: `[header][goal_id][feedback fields]`. The executor frames
        // `[header][goal_id]` and this payload is the fields alone.
        let mut buf = [0u8; N];
        let mut writer = crate::CdrWriter::new(&mut buf);
        feedback
            .serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.actions
            .publish_feedback_raw(action.as_str(), goal_id, &buf[..len])
    }

    /// Publish feedback on the action entity synthesized from `name`.
    pub fn publish_feedback_for_name<F: RosMessage, const N: usize>(
        &mut self,
        name: &str,
        goal_id: &GoalUuid,
        feedback: &F,
    ) -> NodeResult<()> {
        self.publish_feedback::<F, N>(EntityId::new(name), goal_id, feedback)
    }

    /// Send a raw-CDR service request and return at once; see
    /// [`Self::send_request_for_name`].
    #[doc(hidden)]
    pub fn send_request_raw(
        &mut self,
        service: EntityId<'_>,
        request_cdr: &[u8],
    ) -> NodeResult<()> {
        self.clients.send_request_raw(service.as_str(), request_cdr)
    }

    /// [`Self::send_request_for_name`] with a request already serialized as CDR
    /// (encapsulation header included).
    pub fn send_request_raw_for_name(&mut self, name: &str, request_cdr: &[u8]) -> NodeResult<()> {
        self.send_request_raw(EntityId::new(name), request_cdr)
    }

    /// Send a typed service request and return at once; see
    /// [`Self::send_request_for_name`].
    #[doc(hidden)]
    pub fn send_request<Req: RosMessage, const N: usize>(
        &mut self,
        service: EntityId<'_>,
        request: &Req,
    ) -> NodeResult<()> {
        let mut buf = [0u8; N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut buf).map_err(|_| NodeDeclError::Runtime)?;
        request
            .serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.send_request_raw(service, &buf[..len])
    }

    /// Send a typed request through the service client synthesized from `name`
    /// and return at once: the non-blocking counterpart of
    /// [`Self::call_for_name`]. `N` stack-sizes the request's CDR buffer.
    ///
    /// The client must be declared with
    /// [`DeclarativeNode::create_service_client_with_callback_for_name`]
    /// ([`NodeDeclError::NoReplyCallback`] otherwise): the reply, or the
    /// declared timeout, runs that callback. A client has one call in flight,
    /// so a second send before that answers [`NodeDeclError::Busy`] and leaves
    /// the first call as it is.
    pub fn send_request_for_name<Req: RosMessage, const N: usize>(
        &mut self,
        name: &str,
        request: &Req,
    ) -> NodeResult<()> {
        self.send_request::<Req, N>(EntityId::new(name), request)
    }

    /// Issue a service-client raw-CDR request and block on the reply
    /// (M-F.4 — tick-only). Writes the response CDR into `response_buf`
    /// and returns the response length in bytes. Waits for the client's
    /// declared timeout (contract `cli.<endpoint>.timeout`), or 2 s when none
    /// is declared; [`Self::send_request_for_name`] does not wait.
    #[doc(hidden)]
    pub fn call_raw(
        &mut self,
        service: EntityId<'_>,
        request_cdr: &[u8],
        response_buf: &mut [u8],
    ) -> NodeResult<usize> {
        self.clients
            .call_raw(service.as_str(), request_cdr, response_buf)
    }

    /// Whether a server for the service client `service` is CURRENTLY
    /// discoverable (M-F.4 — tick-only). Mirrors
    /// `rclcpp::ClientBase::service_is_ready`; see
    /// [`ClientDispatch::service_is_ready`] for the three answers. There is no
    /// blocking `wait_for_service` here because a tick must not block the
    /// executor that drives it — check once per tick and return, which is the
    /// rclcpp `while (!wait_for_service(1s)) { "waiting again..." }` idiom
    /// with the timer as the cadence.
    #[doc(hidden)]
    pub fn service_is_ready(&self, service: EntityId<'_>) -> NodeResult<bool> {
        self.clients.service_is_ready(service.as_str())
    }

    /// [`Self::service_is_ready`] through the entity synthesized from `name`.
    pub fn service_is_ready_for_name(&self, name: &str) -> NodeResult<bool> {
        self.service_is_ready(EntityId::new(name))
    }

    /// Whether a server for the action client `action` is CURRENTLY
    /// discoverable (tick-only) — `rclcpp_action::Client::action_server_is_ready`.
    /// Gate a goal on `Ok(true)` and treat `Err` ("the backend cannot say") as
    /// "send anyway": a goal sent to a server nobody has declared yet is lost,
    /// because the send is not retried. Check once per tick, the
    /// way [`Self::service_is_ready`] documents.
    #[doc(hidden)]
    pub fn action_server_is_ready(&self, action: EntityId<'_>) -> NodeResult<bool> {
        self.clients.action_server_is_ready(action.as_str())
    }

    /// [`Self::action_server_is_ready`] through the entity synthesized from `name`.
    pub fn action_server_is_ready_for_name(&self, name: &str) -> NodeResult<bool> {
        self.action_server_is_ready(EntityId::new(name))
    }

    /// Issue a raw service-client request through the entity synthesized
    /// from `name`.
    pub fn call_raw_for_name(
        &mut self,
        name: &str,
        request_cdr: &[u8],
        response_buf: &mut [u8],
    ) -> NodeResult<usize> {
        self.call_raw(EntityId::new(name), request_cdr, response_buf)
    }

    /// Issue a typed service-client request and decode the reply
    /// (M-F.4 — tick-only). `REQ_N` / `RESP_N` stack-size the request /
    /// response CDR buffers; size them via
    /// `<<Req as RosMessage>::SerializedSize as nros::SerializedSize>::SIZE`.
    #[doc(hidden)]
    pub fn call<Req: RosMessage, Resp: RosMessage, const REQ_N: usize, const RESP_N: usize>(
        &mut self,
        service: EntityId<'_>,
        request: &Req,
    ) -> NodeResult<Resp> {
        let mut req_buf = [0u8; REQ_N];
        let mut writer =
            crate::CdrWriter::new_with_header(&mut req_buf).map_err(|_| NodeDeclError::Runtime)?;
        request
            .serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let req_len = writer.position();

        let mut resp_buf = [0u8; RESP_N];
        let resp_len =
            self.clients
                .call_raw(service.as_str(), &req_buf[..req_len], &mut resp_buf)?;

        let mut reader = crate::CdrReader::new_with_header(&resp_buf[..resp_len])
            .map_err(|_| NodeDeclError::Runtime)?;
        Resp::deserialize(&mut reader).map_err(|_| NodeDeclError::Runtime)
    }

    /// Issue a typed service-client request through the entity synthesized
    /// from `name`.
    pub fn call_for_name<
        Req: RosMessage,
        Resp: RosMessage,
        const REQ_N: usize,
        const RESP_N: usize,
    >(
        &mut self,
        name: &str,
        request: &Req,
    ) -> NodeResult<Resp> {
        self.call::<Req, Resp, REQ_N, RESP_N>(EntityId::new(name), request)
    }

    /// Send a raw-CDR action-client goal and return the assigned
    /// [`GoalUuid`] (M-F.4 — tick-only). Result + feedback streams arrive
    /// via callback dispatch; this method only kicks off the request.
    #[doc(hidden)]
    pub fn send_goal_raw(&mut self, action: EntityId<'_>, goal_cdr: &[u8]) -> NodeResult<GoalUuid> {
        self.clients.send_goal_raw(action.as_str(), goal_cdr)
    }

    /// Send a raw-CDR action-client goal through the entity synthesized
    /// from `name`.
    pub fn send_goal_raw_for_name(&mut self, name: &str, goal_cdr: &[u8]) -> NodeResult<GoalUuid> {
        self.send_goal_raw(EntityId::new(name), goal_cdr)
    }

    /// Send a typed action-client goal and return the assigned
    /// [`GoalUuid`] (M-F.4 — tick-only). `N` stack-sizes the goal CDR
    /// buffer.
    #[doc(hidden)]
    pub fn send_goal<G: RosMessage, const N: usize>(
        &mut self,
        action: EntityId<'_>,
        goal: &G,
    ) -> NodeResult<GoalUuid> {
        // RFC-0069 / issue 0418 — NO inner encapsulation header, same rule as
        // `publish_feedback` / `complete_goal`. ROS 2's `<Action>_SendGoal_Request`
        // is ONE CDR message: `[header][goal_id][goal fields]`. `send_goal_raw`
        // frames `[header][goal_id]`, so this payload is the fields alone.
        //
        // Issue 0448: this path used `new_with_header` and shipped a SECOND
        // encapsulation (`header|uuid|header|fields`) — 4 bytes over the ROS 2
        // layout. Fast-DDS sizes its reader history from the type and drops the
        // sample outright ("Change payload size of '28' bytes is larger than the
        // history payload size of '27'"), so the goal never reached the server
        // and the client saw a zeroed default result. nros-c / nros-cpp already
        // stripped the header; only this Rust path was missed.
        //
        // Confirmed independently while root-causing issue 0461: the extra
        // header also made every SERVER decode the wrong offset over zenoh
        // (C/C++ read the inner header as the first field, so an order of 10
        // arrived as 256). Same defect, a second symptom.
        let mut buf = [0u8; N];
        let mut writer = crate::CdrWriter::new(&mut buf);
        goal.serialize(&mut writer)
            .map_err(|_| NodeDeclError::Runtime)?;
        let len = writer.position();
        self.clients.send_goal_raw(action.as_str(), &buf[..len])
    }

    /// Send a typed action-client goal through the entity synthesized
    /// from `name`.
    pub fn send_goal_for_name<G: RosMessage, const N: usize>(
        &mut self,
        name: &str,
        goal: &G,
    ) -> NodeResult<GoalUuid> {
        self.send_goal::<G, N>(EntityId::new(name), goal)
    }
}

#[cfg(feature = "rmw-cffi")]
pub trait ExecutableNode: Component {
    /// Per-instance mutable state shared across the component's callbacks.
    type State;

    /// Build the initial state (called once by the generated runtime).
    fn init() -> Self::State;

    /// Run the body for `callback`. `ctx` exposes the triggering payload + the
    /// immediate publish path. Bodies match on the source callback name declared
    /// by `create_*_for_callback_name` and related helpers.
    fn on_callback(state: &mut Self::State, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>);

    /// Per-spin execution hook (W.5.6), run *between* callback dispatch by the
    /// generated runtime — where the executor is free, so this is the only place
    /// a component can complete action goals / publish feedback (via `ctx`) or do
    /// periodic work. Default: no-op (timer/sub/service-only components).
    fn tick(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {}

    /// phase-521 W6 (RFC-0113 D2) — whether [`tick`](Self::tick) does any
    /// work. A tick runs once per spin, so while any registered component
    /// ticks the entry keeps a 10 ms spin cadence; once none does, the entry
    /// parks until its next deadline or arrival. Defaults to `true`, the safe
    /// reading for a component that overrides `tick`. A component with no
    /// tick says `false`.
    const HAS_TICK: bool = true;

    /// Run once when the executor shuts down cleanly, before its session
    /// closes. Default: no-op.
    ///
    /// The session and every entity still work here, so this is where a node
    /// publishes a final status, logs a summary or flushes counters through
    /// `ctx`, exactly as from [`tick`](Self::tick). It runs on whichever task
    /// closes or drops the executor, after the executor's own pre-shutdown
    /// hooks, and it takes no slot of the executor's shutdown-callback table.
    ///
    /// A clean stop only: a reset, a hard fault or a panic does not come
    /// through here. And it runs outside steady state, so it is not a
    /// callback: the metadata probe records nothing for it and response-time
    /// analysis does not include it. Keep it short; nothing schedules around
    /// it.
    fn on_shutdown(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {}
}

/// Emit a no-op [`ExecutableNode`] impl for a declarative-only component
/// (W.5.1). The generated runtime calls `on_callback` unconditionally, so a
/// component instantiated into a generated binary must impl `ExecutableNode`;
/// components without callback bodies use this to satisfy that contract:
///
/// ```ignore
/// pub struct Node;
/// impl nros::Component for Node { /* register(...) */ }
/// nros::declarative_component!(Node);
/// ```
#[macro_export]
macro_rules! declarative_component {
    ($ty:ty) => {
        impl $crate::ExecutableNode for $ty {
            type State = ();
            const HAS_TICK: bool = false;
            fn init() -> Self::State {}
            fn on_callback(
                _state: &mut Self::State,
                _callback: $crate::Callback<'_>,
                _ctx: &mut $crate::CallbackCtx<'_>,
            ) {
            }
        }
    };
}

/// Run component registration against a metadata recorder, on `executor`.
///
/// Registration creates real nodes, so it needs an executor even
/// on the probe's road — open one on the `metadata` backend
/// (`ExecutorConfig::new("").rmw("metadata")`). The recorder receives every
/// declaration exactly as it did when it was the whole runtime.
#[cfg(feature = "rmw-cffi")]
pub fn register_node<C: Component>(
    recorder: &mut dyn NodeRuntime,
    executor: &mut crate::Executor<'static>,
) -> NodeResult<()> {
    register_node_seeded::<C>(recorder, executor, &[])
}

// phase-566 W4.
/// [`register_node`] with the launch values `seeds` (`(name, baked text)`
/// pairs): `ctx.param()` reads them, and the component's first node holds
/// them before it declares anything when the executor already has a
/// parameter store, as on a board.
// GitHub #7825.
/// The recorder entry points below are the metadata probe's: mark this process
/// a recording run, so code that behaves differently for the recorder (the
/// executor's deadline refusal) knows it is one. A production run never
/// reaches them.
#[cfg(feature = "rmw-cffi")]
#[inline]
fn mark_probe_run() {
    #[cfg(any(feature = "metadata-mode", feature = "probe-param-watch"))]
    nros_node::executor::registration_observer::mark_recording_run();
}

#[cfg(feature = "rmw-cffi")]
pub(crate) fn register_node_seeded<C: Component>(
    recorder: &mut dyn NodeRuntime,
    executor: &mut crate::Executor<'static>,
    seeds: &[(&str, &str)],
) -> NodeResult<()> {
    mark_probe_run();
    let mut sink = RecordSink {
        recorder,
        launch_params: LaunchParams::Pairs(seeds),
        seeded: false,
    };
    let mut frame = ComponentFrame::new(&mut sink);
    let mut context = NodeContext::new(C::NAME, executor, &mut frame);
    context.set_launch_params(LaunchParams::Pairs(seeds));
    C::register(&mut context)
}

/// Run `f` against a [`NodeContext`] whose declarations go to `recorder`,
/// on `executor` (opened on the `metadata` backend). The tests of the
/// declarative surface use it; the probe uses [`record_node_metadata`].
#[cfg(feature = "rmw-cffi")]
#[doc(hidden)]
pub fn __record_with_context<T>(
    component_name: &'static str,
    recorder: &mut dyn NodeRuntime,
    executor: &mut crate::Executor<'static>,
    f: impl FnOnce(&mut NodeContext<'_>) -> T,
) -> T {
    mark_probe_run();
    let mut sink = RecordSink {
        recorder,
        launch_params: LaunchParams::EMPTY,
        seeded: false,
    };
    let mut frame = ComponentFrame::new(&mut sink);
    let mut context = NodeContext::new(component_name, executor, &mut frame);
    f(&mut context)
}

/// Run component registration against an in-memory metadata recorder, on an
/// executor the caller opened on the `metadata` backend.
#[cfg(feature = "rmw-cffi")]
pub fn record_node_metadata<C: Component>(
    recorder: &mut dyn NodeRuntime,
    executor: &mut crate::Executor<'static>,
) -> NodeResult<()> {
    register_node::<C>(recorder, executor)
}

// Issue 2650.
/// [`record_node_metadata`], also watching the parameter prose the component's
/// code sets, so the sidecar states the longest `description` and
/// `additional_constraints` (`0` when none) instead of saying nothing.
///
/// Those lengths size `NROS_PARAMS_MAX_DESCRIPTION_BYTES` and
/// `NROS_PARAMS_MAX_CONSTRAINTS_BYTES`, and a sidecar that does not state them
/// leaves every image the probe ran at the 256-byte default. The only observer
/// used to be `metadata_mode`'s, which writes to that module's global recorder,
/// so the Rust harness, which records into its own, never stated them.
#[cfg(all(feature = "rmw-cffi", feature = "probe-descriptor-text"))]
pub fn record_node_metadata_watching_prose<C: Component>(
    recorder: &mut MetadataRecorder,
    executor: &mut crate::Executor<'static>,
) -> NodeResult<()> {
    record_node_metadata_seeded_watching_prose::<C>(recorder, executor, &[])
}

// phase-566 W4.
/// [`record_node_metadata_watching_prose`], with the component constructed on
/// its launch values: `seeds` is `(name, baked text)` pairs, the text a
/// board's entry bakes (`launch_param_text`). The Rust probe's harness calls
/// this, so a declaration with no default reads its launch value, not `T()`.
#[cfg(all(feature = "rmw-cffi", feature = "probe-descriptor-text"))]
pub fn record_node_metadata_seeded_watching_prose<C: Component>(
    recorder: &mut MetadataRecorder,
    executor: &mut crate::Executor<'static>,
    seeds: &[(&str, &str)],
) -> NodeResult<()> {
    use core::sync::atomic::{AtomicUsize, Ordering};
    use nros_params::descriptor_text_observer::{
        DescriptorText, clear_descriptor_text_observer, set_descriptor_text_observer,
    };
    // The observer is a plain `fn`, so the lengths travel through statics; the
    // harness records one component per process.
    static DESCRIPTION: AtomicUsize = AtomicUsize::new(0);
    static CONSTRAINTS: AtomicUsize = AtomicUsize::new(0);
    DESCRIPTION.store(0, Ordering::Relaxed);
    CONSTRAINTS.store(0, Ordering::Relaxed);
    set_descriptor_text_observer(|text, len| {
        let slot = match text {
            DescriptorText::Description => &DESCRIPTION,
            DescriptorText::Constraints => &CONSTRAINTS,
        };
        slot.fetch_max(len, Ordering::Relaxed);
    });
    // Issue 2964 -- the parameter watch, the harness's half of what
    // `metadata_mode::listen_for_parameter_declarations` does for C/C++: the
    // sidecar may say its `parameters` list is whole, unless a node opted into
    // undeclared parameters, or the code declared through an imperative route
    // (`Node::declare_parameter::<T>` and kin), whose rows reach no recorder of
    // this harness. A launch seed is not a declaration (issue 2969): the
    // seeds go into a store that already exists and are never rows here.
    // Without `param-store` no observer is needed: every route that could make
    // the list short (`allow_undeclared_parameters`, `use_undeclared_parameters`,
    // the imperative `declare_parameter`) exists only under nros-node's
    // `param-store`, and a component that calls one enables it, which feature
    // unification carries into the harness.
    #[cfg(all(feature = "probe-param-watch", feature = "param-store"))]
    static UNSTATED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    #[cfg(all(feature = "probe-param-watch", feature = "param-store"))]
    {
        use nros_node::executor::registration_observer as obs;
        UNSTATED.store(false, Ordering::Relaxed);
        obs::set_undeclared_parameters_observer(|_| UNSTATED.store(true, Ordering::Relaxed));
        obs::set_parameter_declare_observer(|_| UNSTATED.store(true, Ordering::Relaxed));
    }
    // GitHub #6713 -- what the component's registration sets on the
    // executor. The harness opened that executor itself, so the watch starts
    // after it and states nothing about an open; the image's own entry is
    // never run here.
    //
    // GitHub #7220: the probe harness the CLI generates takes
    // `probe-param-watch`, never `metadata-mode`, so the watch is on under
    // either; gated on `metadata-mode` alone it was compiled out of every
    // probe, and no Rust sidecar stated `executor`.
    #[cfg(any(feature = "metadata-mode", feature = "probe-param-watch"))]
    nros_metadata::metadata_mode::restart_executor_watch();
    let result = register_node_seeded::<C>(recorder, executor, seeds);
    // An open seen here is the component's own (the watch started after the
    // harness's): the sidecar says so, and the build then attributes none of
    // the component's executor settings, since the watch is the worst over
    // every executor it saw.
    #[cfg(any(feature = "metadata-mode", feature = "probe-param-watch"))]
    if let Some(seen) = nros_metadata::metadata_mode::executor_settings_seen() {
        recorder.absorb_executor_watch(seen);
    }
    #[cfg(feature = "probe-param-watch")]
    {
        recorder.arm_parameter_declarations();
        // A refused row fails the registration, so a failed one is no proof.
        if result.is_err() {
            recorder.break_parameter_declarations();
        }
        #[cfg(feature = "param-store")]
        {
            use nros_node::executor::registration_observer as obs;
            obs::clear_undeclared_parameters_observer();
            obs::clear_parameter_declare_observer();
            if UNSTATED.load(Ordering::Relaxed) {
                recorder.break_parameter_declarations();
            }
        }
        // With `metadata-mode` also compiled in, opening a node re-installs
        // that module's observers over the ones above, and every route records
        // there: its watch, and its count against these rows, decide.
        #[cfg(feature = "metadata-mode")]
        {
            let (watched, count) = crate::metadata_mode::parameter_declarations_seen();
            if watched == Some(false) || count > recorder.parameter_count() {
                recorder.break_parameter_declarations();
            }
        }
    }
    clear_descriptor_text_observer();
    recorder.arm_descriptor_text();
    recorder.observe_descriptor_text(false, DESCRIPTION.load(Ordering::Relaxed));
    recorder.observe_descriptor_text(true, CONSTRAINTS.load(Ordering::Relaxed));
    // With `metadata-mode` also compiled in, opening a node re-installs that
    // module's observer over the one above, so the lengths land in its
    // recorder: take them from there too.
    #[cfg(feature = "metadata-mode")]
    {
        let (d, c) = crate::metadata_mode::descriptor_text_seen();
        recorder.observe_descriptor_text(false, d.unwrap_or(0));
        recorder.observe_descriptor_text(true, c.unwrap_or(0));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CdrReader, CdrWriter, DeserError, SerError};

    /// Every component install builds a frame on the stack, stage or not:
    /// the name table it carries for the extension seam stays small.
    #[cfg(feature = "rmw-cffi")]
    #[test]
    fn a_component_frame_stays_small() {
        let frame = core::mem::size_of::<ComponentFrame<'static>>();
        let nodes = core::mem::size_of::<Vec<FrameNode, MAX_FRAME_NODES>>();
        let names = frame - nodes;
        assert!(
            names <= 8 * MAX_FRAME_NAMES + 48,
            "the frame's name table costs {names} B (frame {frame} B): a row should be one u64"
        );
        const { assert!(MAX_FRAME_NAMES <= 32, "at most 32 rows") };
    }

    #[derive(Debug, Clone, Copy, Default)]
    struct TestMsg;

    impl crate::Serialize for TestMsg {
        fn serialize(&self, _writer: &mut CdrWriter) -> Result<(), SerError> {
            Ok(())
        }
    }

    impl crate::Deserialize for TestMsg {
        fn deserialize(_reader: &mut CdrReader) -> Result<Self, DeserError> {
            Ok(Self)
        }
    }

    impl RosMessage for TestMsg {
        const TYPE_NAME: &'static str = "test_msgs::msg::dds_::Test_";
        const TYPE_HASH: &'static str = "test_hash";
    }

    // Phase 380 W4 — `MessageForRmw` now also requires a field schema, because
    // that is where a subscription's size bound comes from. `TestMsg` is an
    // empty struct, so its schema is the empty slice and its bound is just the
    // encapsulation header — which is exactly what the build assertion should
    // see for it.
    impl nros_serdes::schema::Message for TestMsg {
        const TYPE_NAME: &'static str = "test_msgs/msg/Test";
        const FIELDS: &'static [nros_serdes::schema::Field] = &[];
    }

    #[cfg(feature = "rmw-cffi")]
    struct TalkerComponent;

    #[cfg(feature = "rmw-cffi")]
    impl Component for TalkerComponent {
        const NAME: &'static str = "talker_component";

        fn register(context: &mut NodeContext<'_>) -> NodeResult<()> {
            let mut node =
                context.create_node_with_id(NodeId::new("node"), NodeOptions::new("talker"))?;
            let _publisher =
                node.declare_publisher::<TestMsg>(EntityId::new("pub_chatter"), "chatter")?;
            let _subscription = node.declare_subscription::<TestMsg>(
                EntityId::new("sub_cmd"),
                CallbackId::new("on_cmd"),
                "~/cmd",
            )?;
            let _timer = node.declare_timer(
                EntityId::new("timer_tick"),
                CallbackId::new("on_tick"),
                TimerDuration::from_millis(10),
            )?;
            let _parameter = node.declare_parameter_with_id(
                EntityId::new("param_gain"),
                "gain",
                ParameterType::Double,
            )?;
            node.callback(CallbackId::new("on_tick"))
                .publishes(EntityId::new("pub_chatter"))?
                .writes(EntityId::new("param_gain"))?;
            Ok(())
        }
    }

    #[test]
    fn component_missing_export_error_message_is_clear() {
        assert_eq!(
            NodeDeclError::MissingExport.message(),
            "package has no exported nros component"
        );
    }

    // W.5.1 — an executable component callback runs its body: mutates state +
    // publishes immediately through the resolver (the substrate the generator
    // will wire). `TalkerComponent` already impls `Node` (declarative);
    // here it also impls `ExecutableNode`.
    #[cfg(feature = "rmw-cffi")]
    impl ExecutableNode for TalkerComponent {
        type State = u32;

        fn init() -> u32 {
            0
        }

        fn on_callback(state: &mut u32, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
            if callback.as_str() == "on_tick" {
                *state += 1;
                // Publish through the declared publisher entity.
                let _ = ctx.publish::<TestMsg, 64>(EntityId::new("pub_chatter"), &TestMsg);
            }
        }
    }

    #[cfg(feature = "rmw-cffi")]
    #[test]
    fn executable_component_callback_publishes_and_mutates_state() {
        use core::cell::RefCell;

        struct RecordingResolver {
            last: RefCell<Option<(MetadataString, usize)>>,
        }
        impl PublisherResolver for RecordingResolver {
            fn publish_raw(&self, entity_id: &str, data: &[u8]) -> NodeResult<()> {
                *self.last.borrow_mut() = Some((copy_str(entity_id)?, data.len()));
                Ok(())
            }
        }

        let resolver = RecordingResolver {
            last: RefCell::new(None),
        };
        let mut state = TalkerComponent::init();
        let mut ctx = CallbackCtx::new(&[], &resolver);

        // An unrelated callback id does nothing.
        TalkerComponent::on_callback(
            &mut state,
            Callback::__from_id(CallbackId::new("other")),
            &mut ctx,
        );
        assert_eq!(state, 0);
        assert!(resolver.last.borrow().is_none());

        // The bound callback bumps state + publishes through "pub_chatter".
        TalkerComponent::on_callback(
            &mut state,
            Callback::__from_id(CallbackId::new("on_tick")),
            &mut ctx,
        );
        assert_eq!(state, 1);
        let last = resolver.last.borrow();
        let (entity, len) = last.as_ref().expect("a publish was recorded");
        assert_eq!(entity.as_str(), "pub_chatter");
        // Empty TestMsg ⇒ just the 4-byte CDR header.
        assert_eq!(*len, 4);
    }

    // issue 2568 -- the flat `[name, value, ...]` array a C/C++ entry hands a
    // Rust component's install reads back as the same pairs a Rust entry bakes.
    #[cfg(feature = "rmw-cffi")]
    #[test]
    fn flat_c_launch_params_read_back_by_name() {
        let kv: [*const core::ffi::c_char; 4] = [
            c"speed".as_ptr(),
            c"2.5".as_ptr(),
            c"frame".as_ptr(),
            c"map".as_ptr(),
        ];
        let p = unsafe { LaunchParams::from_c_pairs(kv.as_ptr(), 2) }.expect("valid array");
        assert_eq!(p.get("speed"), Some("2.5"));
        assert_eq!(p.get("frame"), Some("map"));
        assert_eq!(p.get("absent"), None);
        assert_eq!(p.iter().count(), 2);
    }

    #[cfg(feature = "rmw-cffi")]
    #[test]
    fn flat_c_launch_params_refuse_a_malformed_array() {
        // No params: null with a zero count is the empty set.
        let none = unsafe { LaunchParams::from_c_pairs(core::ptr::null(), 0) }.expect("empty");
        assert_eq!(none.iter().count(), 0);
        // A null array with a count, a null entry, or non-UTF-8 bytes.
        assert!(unsafe { LaunchParams::from_c_pairs(core::ptr::null(), 1) }.is_none());
        let with_null: [*const core::ffi::c_char; 2] = [c"k".as_ptr(), core::ptr::null()];
        assert!(unsafe { LaunchParams::from_c_pairs(with_null.as_ptr(), 1) }.is_none());
        let bad = [0xffu8, 0];
        let not_utf8: [*const core::ffi::c_char; 2] = [c"k".as_ptr(), bad.as_ptr().cast()];
        assert!(unsafe { LaunchParams::from_c_pairs(not_utf8.as_ptr(), 1) }.is_none());
    }

    // W.5.3 — a service-style body writes its reply through the CallbackCtx
    // reply sink; the trampoline reads `*written` back. A timer/sub ctx (no
    // sink) rejects a reply.
    #[test]
    fn callback_ctx_reply_sink_roundtrips() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;
        let mut reply_buf = [0u8; 64];
        let mut written = 0usize;
        {
            let mut ctx = CallbackCtx::with_reply(&[], &resolver, &mut reply_buf, &mut written);
            ctx.reply::<TestMsg, 64>(&TestMsg).unwrap();
        }
        // Empty TestMsg ⇒ just the 4-byte CDR header.
        assert_eq!(written, 4);

        // A reply-less ctx (timer / subscription) rejects a reply.
        let mut ctx2 = CallbackCtx::new(&[], &resolver);
        assert!(ctx2.reply_raw(&[1, 2, 3]).is_err());
    }

    // Issue 2038 — a context carries a timer's call info only when the
    // dispatch site attached one; every constructor starts without.
    #[test]
    fn callback_ctx_timer_info_is_attached_by_the_dispatch_site() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;
        let mut ctx = CallbackCtx::new(&[], &resolver);
        assert!(ctx.timer_info().is_none());
        let info = crate::TimerCallInfo {
            expected_call_time: 1_000,
            actual_call_time: 1_250,
            clock: crate::TimerClockSource::Ros,
            ..Default::default()
        };
        ctx.set_timer_info(info);
        assert_eq!(ctx.timer_info(), Some(&info));
        assert_eq!(ctx.timer_info().map(|i| i.lateness_ns()), Some(250));
    }

    // Phase 264 W4c — a callback reads the live parameter value through
    // `CallbackCtx::parameter::<T>` once the dispatch site threads the store in.
    #[cfg(feature = "param-store")]
    #[test]
    fn callback_ctx_reads_param() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;

        // No store threaded ⇒ every read is None (param-services off / not registered).
        let ctx_none = CallbackCtx::new(&[], &resolver);
        assert_eq!(ctx_none.parameter::<i64>("speed"), None);

        // Seed a store with the typed value a `ros2 param set speed 7` would land on.
        // phase-382 W2' — the slots are the caller's; a local `ParameterStorage`
        // is the shape a test wants, sized for what it actually declares rather
        // than the build-time `MAX_PARAMETERS` default.
        // phase-426 W1/W3 — every store call names the node it is about.
        // `talker` is the executor's first node, `listener` its second.
        let talker = nros_params::NodeKey::PRIMARY;
        let listener = nros_params::NodeKey::new(1);
        let mut storage = crate::ParameterStorage::<4>::new();
        let mut server = crate::ParameterServer::new_in(storage.as_table());
        assert!(server.declare(talker, "speed", crate::ParameterValue::Integer(7)));
        assert!(server.declare(listener, "speed", crate::ParameterValue::Integer(99)));

        let mut ctx = CallbackCtx::new(&[], &resolver);
        ctx.set_param_server(Some(&server), talker);
        assert_eq!(ctx.parameter::<i64>("speed"), Some(7));
        // Wrong type ⇒ None, not a panic.
        assert_eq!(ctx.parameter::<bool>("speed"), None);
        // Undeclared ⇒ None.
        assert_eq!(ctx.parameter::<i64>("missing"), None);

        // phase-426 W3 — the SIBLING's identically-named parameter is a
        // different parameter, and the context reads the node it was given.
        // Before W3 this ctx was pinned to PRIMARY, so a listener component
        // read the talker's 7.
        let mut sibling = CallbackCtx::new(&[], &resolver);
        sibling.set_param_server(Some(&server), listener);
        assert_eq!(sibling.parameter::<i64>("speed"), Some(99));
    }

    // Phase 250 Wave 2 — the declarative `.safety()` surface: a normal ctx has
    // no integrity status; one built with `new_with_integrity` exposes it, read
    // alongside the message in the same callback (Shape A).
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn callback_ctx_integrity_surface() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;

        // Non-safety dispatch (timer / plain sub) → None.
        let ctx = CallbackCtx::new(&[], &resolver);
        assert!(ctx.integrity().is_none());

        // Safety dispatch → the status rides alongside the payload.
        let status = crate::IntegrityStatus {
            gap: 2,
            duplicate: false,
            crc_valid: Some(true),
            publisher_changed: false,
            age_ms: None,
            ahead_ms: 0,
            late: false,
        };
        let ctx = CallbackCtx::new_with_integrity(&[], &resolver, &status);
        let got = ctx.integrity().expect("safety ctx carries status");
        assert_eq!(got.gap, 2);
        assert!(!got.duplicate);
        assert_eq!(got.crc_valid, Some(true));
        assert!(
            ctx.refusal().is_none(),
            "a message dispatch carries no refusal"
        );
    }

    // GitHub #7383 -- a refused frame's dispatch: the refusal, no message, no
    // integrity status.
    #[cfg(feature = "safety-e2e")]
    #[test]
    fn callback_ctx_refusal_surface() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;
        assert!(CallbackCtx::new(&[], &resolver).refusal().is_none());

        let refusal = Refusal::new("/s2/objects", RefusalReason::CrcMismatch, 3);
        let ctx = CallbackCtx::new_with_refusal(&resolver, &refusal);
        let got = ctx.refusal().expect("a refusal dispatch carries it");
        assert_eq!(got.topic(), "/s2/objects");
        assert_eq!(got.reason(), RefusalReason::CrcMismatch);
        assert_eq!(got.refused_so_far(), 3);
        assert!(ctx.integrity().is_none());
        assert!(
            ctx.message::<TestMsg>().is_err(),
            "a refused frame has no message"
        );
    }

    // Issue 2349.
    #[test]
    fn callback_ctx_message_info_surface() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;

        // A plain dispatch carries none.
        let ctx = CallbackCtx::new(&[], &resolver);
        assert!(ctx.message_info().is_none());

        // The metadata dispatch attaches it, unchanged.
        let info =
            crate::MessageInfo::with_timestamps(crate::Time::new(5, 0), crate::Time::new(6, 0));
        let mut ctx = CallbackCtx::new(&[], &resolver);
        ctx.set_message_info(&info);
        assert_eq!(ctx.message_info(), Some(&info));
    }

    // W.5.3 — an action goal / cancel body sets its accept/reject decision
    // through the CallbackCtx decision sink; the trampoline returns `*out`. A
    // wrong-kind setter (or a sink-less ctx) errors.
    #[test]
    fn callback_ctx_decision_sink() {
        struct NoopResolver;
        impl PublisherResolver for NoopResolver {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                Ok(())
            }
        }
        let resolver = NoopResolver;

        let mut gr = GoalResponse::Reject;
        {
            let mut ctx = CallbackCtx::with_goal_decision(&[], &resolver, &mut gr);
            ctx.set_goal_response(GoalResponse::AcceptAndExecute)
                .unwrap();
            // Wrong-kind setter on a goal ctx errors.
            assert!(ctx.set_cancel_response(CancelResponse::Accept).is_err());
        }
        assert!(matches!(gr, GoalResponse::AcceptAndExecute));

        let mut cr = CancelResponse::Reject;
        {
            let mut ctx = CallbackCtx::with_cancel_decision(&[], &resolver, &mut cr);
            ctx.set_cancel_response(CancelResponse::Accept).unwrap();
        }
        assert!(matches!(cr, CancelResponse::Accept));

        // A timer/sub ctx (no decision sink) rejects both.
        let mut ctx3 = CallbackCtx::new(&[], &resolver);
        assert!(ctx3.set_goal_response(GoalResponse::Reject).is_err());
        assert!(ctx3.set_cancel_response(CancelResponse::Accept).is_err());
    }

    // W.5.6 — the tick hook publishes (immediate) + drives executor-backed action
    // ops (complete goal / publish feedback) through the ActionExecutor seam.
    #[test]
    fn tick_ctx_publish_and_action_ops() {
        use core::cell::Cell;
        struct RecPub {
            published: Cell<bool>,
        }
        impl PublisherResolver for RecPub {
            fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
                self.published.set(true);
                Ok(())
            }
        }
        struct RecAct {
            completed: bool,
            fed: bool,
            visited: usize,
        }
        impl ActionExecutor for RecAct {
            fn complete_goal_raw(
                &mut self,
                _action_entity: &str,
                _goal_id: &GoalUuid,
                _status: GoalStatusCode,
                _result: &[u8],
            ) -> NodeResult<()> {
                self.completed = true;
                Ok(())
            }
            fn publish_feedback_raw(
                &mut self,
                _action_entity: &str,
                _goal_id: &GoalUuid,
                _feedback: &[u8],
            ) -> NodeResult<()> {
                self.fed = true;
                Ok(())
            }
            fn for_each_active_goal(
                &self,
                _action_entity: &str,
                visit: &mut dyn FnMut(&GoalUuid, GoalStatusCode),
            ) {
                // One pretend-active goal, so the tick body has something to drive.
                visit(&GoalUuid::zero(), GoalStatusCode::Executing);
            }
        }

        struct RecClients;
        impl ClientDispatch for RecClients {
            fn call_raw(
                &mut self,
                _service: &str,
                _req: &[u8],
                _resp: &mut [u8],
            ) -> NodeResult<usize> {
                Err(NodeDeclError::Runtime)
            }
            fn send_goal_raw(&mut self, _action: &str, _goal: &[u8]) -> NodeResult<GoalUuid> {
                Err(NodeDeclError::Runtime)
            }
        }

        let pubs = RecPub {
            published: Cell::new(false),
        };
        let mut acts = RecAct {
            completed: false,
            fed: false,
            visited: 0,
        };
        let mut clients = RecClients;
        let goal = GoalUuid::zero();
        let mut seen = 0usize;
        {
            let mut ctx = TickCtx::new(&pubs, &mut acts, &mut clients);
            ctx.publish::<TestMsg, 64>(EntityId::new("pub_x"), &TestMsg)
                .unwrap();
            // Discover the active goal the way a real tick body does, then act on it.
            ctx.for_each_active_goal(EntityId::new("act"), &mut |_id, _status| seen += 1);
            ctx.publish_feedback::<TestMsg, 64>(EntityId::new("act"), &goal, &TestMsg)
                .unwrap();
            ctx.complete_goal::<TestMsg, 64>(
                EntityId::new("act"),
                &goal,
                GoalStatusCode::Succeeded,
                &TestMsg,
            )
            .unwrap();
        }
        acts.visited = seen;
        assert!(pubs.published.get());
        assert!(acts.completed);
        assert!(acts.fed);
        assert_eq!(acts.visited, 1);
    }

    /// Phase 216.A.3 — `Node::DISPATCH` defaults to
    /// `DispatchStrategy::Inline` so every pre-216 `impl Node`
    /// keeps compiling unchanged.
    #[cfg(feature = "rmw-cffi")]
    #[test]
    fn node_dispatch_default_is_inline() {
        struct Dummy;
        impl Component for Dummy {
            const NAME: &'static str = "dummy";
            fn register(_: &mut NodeContext<'_>) -> NodeResult<()> {
                Ok(())
            }
        }
        assert_eq!(Dummy::DISPATCH, crate::DispatchStrategy::Inline);
    }

    // Phase 216.A.5 — `nros::node!()` emits the
    // `__nros_node_<pkg>_dispatch_strategy()` ABI export. We invoke the
    // macro on a dummy Node + ExecutableNode pair in a private sub-module
    // here so the macro expansion lives inside the `nros` crate itself;
    // the emitted `#[unsafe(no_mangle)] extern "C"` symbol is global, so
    // the test below re-declares + calls it. If the macro stopped
    // emitting the symbol (or renamed it) this would link-fail.
    //
    // `<pkg>` resolves to `CARGO_PKG_NAME` after
    // `sanitize_pkg_name_for_symbol`. The `nros` crate's pkg name is
    // literal `nros`, so the expected symbol is
    // `__nros_node_nros_dispatch_strategy`.
    // Phase 216 final wave — the macro emit now references
    // `::nros::Executor` (rmw-cffi-gated) in addition to the existing
    // alloc-gated `__private_node_state_into_raw`. Gate the test on
    // both features so the macro invocation only attempts to expand
    // when every referenced symbol is present.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi", feature = "macros"))]
    mod dispatch_probe_macro_test {
        // `extern crate self as nros;` at the crate root (in `lib.rs`,
        // `cfg(test)`-gated) lets the `::nros::*` paths the macro emits
        // resolve in-crate.
        use super::*;

        pub struct DispatchProbe;

        impl Component for DispatchProbe {
            const NAME: &'static str = "dispatch_probe";
            // Default `DISPATCH = Inline` ⇒ discriminant 0.
            fn register(_: &mut NodeContext<'_>) -> NodeResult<()> {
                Ok(())
            }
        }

        impl ExecutableNode for DispatchProbe {
            type State = ();
            fn init() -> Self::State {}
            fn on_callback(
                _state: &mut Self::State,
                _callback: Callback<'_>,
                _ctx: &mut CallbackCtx<'_>,
            ) {
            }
        }

        // Emits both the per-pkg `register` wrapper AND the new
        // `__nros_node_nros_dispatch_strategy` ABI symbol.
        // Waives the crate-root rule: a probe in a test module, never called
        // by an entry.
        nros_macros::node!(__nros_in_module, DispatchProbe);
    }

    // Also `macros`: this asserts the ABI symbol the `node!` invocation above
    // emits, so without the macro there is nothing to assert and the extern
    // would not resolve.
    #[cfg(all(feature = "alloc", feature = "rmw-cffi", feature = "macros"))]
    #[test]
    fn node_macro_emits_dispatch_strategy_symbol() {
        // Re-declare the ABI export the macro just emitted. If the macro
        // elides the symbol (or renames it) this fails to link — exactly
        // the regression the test is meant to catch.
        unsafe extern "C" {
            fn __nros_node_nros_dispatch_strategy() -> u8;
        }
        let strategy = unsafe { __nros_node_nros_dispatch_strategy() };
        // The probe Node uses the default `DISPATCH = Inline`
        // (discriminant 0) — confirms the macro is splicing
        // `<Type as Component>::DISPATCH as u8`, not a hard-coded zero.
        assert_eq!(strategy, crate::DispatchStrategy::Inline as u8);
        assert_eq!(strategy, 0);
    }
}

/// The build-time receive-buffer check a subscription makes, as the IMAGE
/// build sees it.
///
/// Issue 2942 -- the metadata probe compiles each component with the crate's
/// default `NROS_EXECUTOR_SUBSCRIPTION_BUFFER_BYTES`, before the image's
/// closure-derived value exists, so a bounded message over the default failed
/// the probe although the image would have been sized for it. The probe
/// never receives a sample; the image build (which gets the derived buffer)
/// keeps the check. Keyed on `probe-descriptor-text`, the feature only the
/// probe harness names: a host image also has `metadata-mode` (its census
/// producer), so that one would silence the check in real images.
#[cfg(not(feature = "probe-descriptor-text"))]
const fn subscription_buffer_checked<M: MessageForRmw>() -> bool {
    nros_node::rmw_type_registry::subscription_buffer_ok::<M>()
}

/// See the image-build twin: the probe build does not check the buffer.
// `M` is unused here on purpose: the signature must match the twin's, which
// the one call site names with `::<M>`.
#[cfg(feature = "probe-descriptor-text")]
#[allow(clippy::extra_unused_type_parameters)]
const fn subscription_buffer_checked<M: MessageForRmw>() -> bool {
    true
}
