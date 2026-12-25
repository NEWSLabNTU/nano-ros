//! Node source metadata recorded without opening middleware.

use crate::{
    ParameterType, ParameterValue, QoSProfile,
    heapless::{String, Vec},
};
// phase-430 W4 — the ONE clock-source enum, from `nros_node::timer` (ungated:
// see the note on its definition). The declarative layer records which clock a
// declared timer wants and the runtime hands it to
// `Executor::register_timer_entry`; a metadata-local copy of the enum here
// would be the drift 0135/0160 measured one layer down.
use nros_node::timer::TimerClockSource;

#[cfg(feature = "alloc")]
use crate::{QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy};
#[cfg(feature = "alloc")]
// phase-359 W8 — `alloc`, not `std`. These three are the file's ONLY reason for
// a gate, and `alloc::{format, string::String, vec::Vec}` are the same types.
// Gating them as `std` did not just mislabel them, it WITHHELD the source
// metadata JSON API from `no_std + alloc` targets that can run it.
use alloc::{format, string::String as StdString, vec::Vec as StdVec};

/// The source-metadata sidecar schema version this module emits.
///
/// `1 -> 2`. Version 2 is ADDITIVE over version 1 and every
/// reader in the tree defaults the new fields, so a v1 sidecar still parses:
///
/// * every endpoint kind carries `qos` (v1: publishers and subscribers only);
///   the value is the profile the runtime was handed AFTER overrides, which is
///   what the executor sizes for;
/// * a `timers[]` row carries `kind` -- `wall` / `clock` / `oneshot` /
///   `in_group` -- and a guard condition is a row of that array with
///   `kind: "guard_condition"`, so slot consumers that count the array keep
///   counting one slot each while a census can tell the two apart;
/// * a `parameters[]` row carries `type`.
///
/// `2 -> 3`, additive again, and every reader defaults the new
/// field:
///
/// * a `subscribers[]` row may carry `in_place` -- whether THAT registration's
///   delivery shape can dispatch out of the backend's own receive slot
///   ([`EntityMetadata::in_place_capable`]). **An absent key is a refusal**, not
///   a `false`: it is what a probe that declares without registering leaves
///   behind, and a consumer that read it as `false` would state a registration
///   path nobody observed.
///
/// Version 4 is additive again:
///
/// * a `subscribers[]` row may carry `buffered` -- `"typed_bound"` or
///   `"unbounded"`, the BUFFERED row that registration claimed
///   ([`EntityMetadata::buffered_row`]): whether its receive slot is a bound
///   the call site stated or the closure buffer (`RX_BUF`). Written beside
///   `in_place` by the same observation, and absent exactly when it is.
///
/// Version 5 is additive again:
///
/// * a `nodes[]` row may carry `"lifecycle": true` -- the node's OWN code
///   registered a lifecycle state machine while the probe ran it
///   ([`NodeMetadata::code_managed`]). Observed at the executor's lifecycle
///   funnel, never declared. Absent means no registration was observed, and
///   the node is plain, which is the run-time rule too.
///
/// Version 6 is additive again:
///
/// * top-level `"parameter_description_max_len": N` and
///   `"parameter_constraints_max_len": N` -- the longest parameter
///   `description` and `additional_constraints` the code set while the probe
///   watched, in bytes, before any truncation; `0` for one it never set. They
///   size `NROS_PARAMS_MAX_DESCRIPTION_BYTES` and
///   `NROS_PARAMS_MAX_CONSTRAINTS_BYTES` respectively. **An absent key means
///   nobody watched**, never `0`: a producer that cannot observe prose leaves
///   both out, and a consumer must refuse to derive either knob from that
///   sidecar rather than read it as "no text".
///
/// Version 7 is additive again:
///
/// * top-level `"parameter_declarations_watched": true | false` -- whether
///   the `parameters` list is the node's WHOLE declaration set. `true` only
///   when every declaration route the image links was observed, the recorder
///   took every row, and no node opted into undeclared parameters. `false`
///   when the probe watched and one of those failed. **An absent key means
///   nobody watched**: a consumer may read an empty `parameters` list as "this
///   node declares none" only beside `true`.
///
/// Version 8 is additive again:
///
/// * a `publishers[]`, `subscribers[]`, `services[]`, `service_clients[]` or
///   `action_clients[]` row may carry `"creator": "runtime"` -- the RUNTIME
///   created that endpoint for its own use (parameter services,
///   `/parameter_events`, `/rosout`, lifecycle services and
///   `~/transition_event`, an action's internal endpoints)
///   ([`EntityMetadata::runtime_created`]). Absent means the application
///   created it. The version moves although no existing key changed because a
///   v7 sidecar cannot say who created a row, so a consumer that exempts the
///   runtime's endpoints must not read one as "every row is the
///   application's": an older census is stale, and is taken again.
///
/// Version 9 changes no key. A C or C++ row's `unresolved_topic` /
/// `unresolved_name` now holds the name the code WROTE (its `kind` says which
/// form), where a v8 recorder could file the name already resolved against the
/// node's namespace and launch remaps, as `absolute`. The census check resolves
/// a written name through the launch remaps, so it must never read a v8 row:
/// that would remap a name a second time. An older census is stale, and is
/// taken again once.
///
/// Version 10 is additive again:
///
/// * top-level `"executor": {"whole_program": B, "opened": B, "semantics":
///   "standard" | "logical_execution_time", "trigger": "any" | "narrow"}` --
///   what the code set on its executors while the probe watched
///   ([`ExecutorWatch`]): the facts that decide whether an arrival can wait one
///   more pass of its level. `whole_program` is `true` when the probe ran the
///   image's own program (a census), `false` when it ran only the components'
///   registration (whose executor is the probe's own: `opened` there means the
///   component's code opened an executor of its own, so the watch, the worst
///   over every executor it saw, cannot be attributed to the one its nodes
///   run on). `semantics` names logical execution time when any
///   executor was set to it; `trigger` is `narrow` when any was given a trigger
///   other than the any-trigger. **An absent key means nobody watched**, and a
///   consumer must not read it as the defaults.
///
/// Version 11 is additive again:
///
/// * `"executor"` gains `"wake": {"complete": B, "sources": [{"name": S,
///   "on": "boot" | "every", "effect": "turn" | "link" | "session_deadline",
///   "period_us": N, "per_row": "monitor_window" | "route_deadline",
///   "call_site": S}]}`, `period_us` and `per_row` absent when none -- the executor's own statement of its sources
///   of wakes that release no member (`nros_node::executor::wake_sources`),
///   copied as the runtime the probe linked states it. It is the runtime's,
///   not the code's, so it is the same for every component of one nano-ros.
///
/// Version 12 is additive again:
///
/// * a `subscribers[]` or `timers[]` row may carry
///   `"registered_group": {"node": "/ns/name", "group": "g" | null}` -- the
///   callback group the executor placed that callback in, reported by the
///   registration itself ([`EntityMetadata::registered_group`]). `node` is the
///   node whose group table holds it; `null` is that node's default group.
///   **An absent key means nobody observed the registration**, and a consumer
///   that places callbacks by group must refuse the row rather than read it
///   as the default group.
///
/// Version 13 is additive again:
///
/// * `"executor"` gains `"registers_wake_source": B` -- `true` when the code
///   registered a wake source on an executor while the probe watched
///   ([`ExecutorWatch::registers_wake_source`]). Its next-deadline function
///   runs on every pass under the executor's lock, and no timing profile
///   measures it, so the analysis leaves the core's levels a gap.
///
/// Version 14 is additive again:
///
/// * `"executor"` gains `"pass_tail": "per_piece" | "whole_tail"` -- the
///   executor's own statement of how it holds its lock across the tail of a
///   pass (`nros_node::executor::pass_tail`), copied as the runtime the probe
///   linked states it. Like `wake`, it is the runtime's, so it is the same for
///   every component of one nano-ros. Whether a release hands the lock to the
///   waiter is the port's, and is not here.
///
/// Serialised in exactly one place (this module), as the census layer rule
/// requires: the adapters that feed the recorder contain no JSON.
///
/// A key or version change re-blesses the golden sidecar the CLI parses
/// strictly: see `the_golden_probe_sidecar_is_what_the_recorder_writes`.
// Issue 2689. Version 9: GitHub #6246 (written names), #6507 (the remap check).
// Version 10: GitHub #6713 (the executor's pass settings).
// Version 11: GitHub #6832 (the executor's wake sources).
// Version 12: GitHub #6693 (the group each callback was placed in).
// Version 13: GitHub #7140 (`executor.registers_wake_source`).
// Version 14: GitHub #6820 (`executor.pass_tail`).
// Version 15: GitHub #7437 (`service_clients[].reply_callback`).
pub const SOURCE_METADATA_SCHEMA_VERSION: u32 = 16;

/// What a probe saw the code set on its executors (schema v10's `executor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutorWatch {
    /// The probe ran the image's own program, not only its components'
    /// registration.
    pub whole_program: bool,
    /// An executor was opened while the probe watched: over the whole program,
    /// the image's; over a registration, one the component's code opened
    /// itself, apart from the one its nodes run on.
    pub opened: bool,
    /// Some executor was set to logical execution time.
    pub logical_execution_time: bool,
    /// Some executor was given a trigger other than the any-trigger.
    pub narrow_trigger: bool,
    /// The code registered a wake source on some executor: a next-deadline
    /// function the executor calls on every pass, under its lock.
    pub registers_wake_source: bool,
}

/// The BUFFERED registration row a subscription claimed, as the
/// registration funnel observed it.
///
/// The two buffered rows of the sizing descriptor's `registration_path`
/// (the third, `in_place`, is [`EntityMetadata::in_place_capable`]'s).
/// Observed, never inferred from the entry's language: there is
/// a C/C++ registration with no type hint that takes the closure buffer exactly
/// like a Rust generic one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferedRow {
    /// The receive slot is a bound the call site stated (its type's).
    TypedBound,
    /// The receive slot is the closure buffer, `RX_BUF`.
    Unbounded,
}

impl BufferedRow {
    /// The schema spelling, which is also the sizing descriptor's.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TypedBound => "typed_bound",
            Self::Unbounded => "unbounded",
        }
    }
}

// GitHub #6693.
/// Where the executor placed one callback, as its registration reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedGroup {
    /// The node whose group table holds the group, as a fully-qualified
    /// name. A C timer carries no node, so the executor files it under its
    /// primary node, and this says so.
    pub node: MetadataString,
    /// The group, or `None` for that node's default group.
    pub group: Option<MetadataString>,
}

/// Maximum nodes recorded by the built-in metadata recorder WITHOUT `alloc`.
/// With `alloc` the recorder grows; see [`MetadataRecorder`].
pub const DEFAULT_MAX_METADATA_NODES: usize = 8;
/// Maximum entities recorded by the built-in metadata recorder WITHOUT `alloc`.
/// With `alloc` the recorder grows; see [`MetadataRecorder`].
pub const DEFAULT_MAX_METADATA_ENTITIES: usize = 32;
/// Maximum callback/effect records kept by the built-in metadata recorder
/// WITHOUT `alloc`. With `alloc` the recorder grows; see [`MetadataRecorder`].
pub const DEFAULT_MAX_METADATA_CALLBACKS: usize = 32;
/// Maximum bytes in recorded source names and stable IDs.
pub const METADATA_STRING_CAPACITY: usize = 128;

/// Fixed-capacity string used by component metadata records.
pub type MetadataString = String<METADATA_STRING_CAPACITY>;

/// Declaration-order node slot within one extracted component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeSlot(pub usize);

impl NodeSlot {
    /// Create a node slot from its declaration-order index.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Declaration-order index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Declaration-order entity slot within one extracted component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntitySlot(pub usize);

impl EntitySlot {
    /// Create an entity slot from its declaration-order index.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Declaration-order index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Declaration-order callback slot within one extracted component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallbackSlot(pub usize);

impl CallbackSlot {
    /// Create a callback slot from its declaration-order index.
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// Declaration-order index.
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Source location attached to callbacks and parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLocationMetadata {
    pub artifact: MetadataString,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl SourceLocationMetadata {
    /// Empty source location used when caller data is unavailable.
    pub const fn empty() -> Self {
        Self {
            artifact: MetadataString::new(),
            line: None,
            column: None,
        }
    }

    /// A location a language binding captured (`__FILE__` / `__LINE__`). The
    /// file keeps its tail when it is longer than the buffer, as
    /// [`Self::caller`] does; no column is known.
    pub fn at(file: &str, line: u32) -> Self {
        Self {
            artifact: copy_str_keep_tail(file).unwrap_or_else(|_| MetadataString::new()),
            line: Some(line),
            column: None,
        }
    }

    /// Capture the Rust caller location.
    #[track_caller]
    pub fn caller() -> Result<Self, NodeMetadataError> {
        let location = core::panic::Location::caller();
        Ok(Self {
            // issue 0699 — keep the TAIL, never fail on depth.
            //
            // rustc emits `Location::file()` ABSOLUTE whenever the recording
            // crate is compiled as a path dependency from another directory,
            // which is exactly how the metadata harness builds it. So this
            // field carries the user's home directory, and a workspace nested
            // ~100 chars deep overflowed the 128-byte buffer — `nros sync`
            // failed with `Metadata(NameTooLong)` for no reason but where the
            // user keeps their files.
            //
            // Truncating the FRONT is safe precisely here: the CLI's
            // `metadata_build.rs` already rewrites this to be relative to the
            // component package afterwards, so the prefix is discarded either
            // way and the tail is the part that survives. A path is also
            // diagnostic metadata — losing its head degrades a message,
            // whereas erroring loses the whole register.
            artifact: copy_str_keep_tail(location.file())?,
            line: Some(location.line()),
            column: Some(location.column()),
        })
    }
}

/// Parameter default value recorded for source metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterDefault {
    Bool(bool),
    Integer(i64),
    Double(MetadataString),
    String(MetadataString),
    BoolArray,
    IntegerArray,
    DoubleArray,
    StringArray,
}

impl ParameterDefault {
    /// Parameter type implied by this default.
    pub const fn parameter_type(&self) -> ParameterType {
        match self {
            Self::Bool(_) => ParameterType::Bool,
            Self::Integer(_) => ParameterType::Integer,
            Self::Double(_) => ParameterType::Double,
            Self::String(_) => ParameterType::String,
            Self::BoolArray => ParameterType::BoolArray,
            Self::IntegerArray => ParameterType::IntegerArray,
            Self::DoubleArray => ParameterType::DoubleArray,
            Self::StringArray => ParameterType::StringArray,
        }
    }

    /// The default a C/C++ node passed to
    /// `declare_parameter`, as the recorder stores it.
    ///
    /// The ONE conversion from a runtime [`ParameterValue`] to the recorded
    /// shape, so the parameter hook in `nros-cpp` carries a value across and
    /// formats nothing. Array defaults record their KIND and not their
    /// elements, which is what the sidecar has always emitted for them.
    pub fn from_value(value: &ParameterValue) -> Result<Self, NodeMetadataError> {
        use core::fmt::Write as _;
        Ok(match value {
            ParameterValue::Bool(v) => Self::Bool(*v),
            ParameterValue::Integer(v) => Self::Integer(*v),
            ParameterValue::Double(v) => {
                let mut text = MetadataString::new();
                write!(text, "{v:?}").map_err(|_| NodeMetadataError::NameTooLong)?;
                Self::Double(text)
            }
            ParameterValue::String(v) => Self::String(copy_str(v.as_str())?),
            ParameterValue::BoolArray(_) => Self::BoolArray,
            ParameterValue::IntegerArray(_) => Self::IntegerArray,
            ParameterValue::DoubleArray(_) => Self::DoubleArray,
            ParameterValue::StringArray(_) => Self::StringArray,
            ParameterValue::ByteArray(_) | ParameterValue::NotSet => Self::Integer(0),
        })
    }

    /// Default JSON-compatible value for a parameter type.
    pub fn for_type(param_type: ParameterType) -> Result<Self, NodeMetadataError> {
        Ok(match param_type {
            ParameterType::Bool => Self::Bool(false),
            ParameterType::Integer => Self::Integer(0),
            ParameterType::Double => Self::Double(copy_str("0.0")?),
            ParameterType::String => Self::String(copy_str("")?),
            ParameterType::BoolArray => Self::BoolArray,
            ParameterType::IntegerArray => Self::IntegerArray,
            ParameterType::DoubleArray => Self::DoubleArray,
            ParameterType::StringArray => Self::StringArray,
            ParameterType::ByteArray | ParameterType::NotSet => Self::Integer(0),
        })
    }
}

/// Unresolved ROS name category as written by component source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceNameKind {
    /// Starts with `/`.
    Absolute,
    /// Starts with `~`.
    Private,
    /// Any other non-empty source name.
    Relative,
}

impl SourceNameKind {
    /// Classify a source name without resolving launch remaps or namespaces.
    pub const fn from_source_name(name: &str) -> Self {
        let bytes = name.as_bytes();
        if bytes.is_empty() {
            Self::Relative
        } else if bytes[0] == b'/' {
            Self::Absolute
        } else if bytes[0] == b'~' {
            Self::Private
        } else {
            Self::Relative
        }
    }
}

/// The ONE name-resolution seam: ROS 2 source-name
/// expansion (`~`/relative → FQN, ns=`/` collapse) + launch remap substitution
/// (exact-FQN match, first rule wins; no wildcards). Implemented in
/// `nros_node::names` so both the Rust `ExecutorSink` and the C-ABI
/// executor-side remap table share one lowering; re-exported here next to
/// [`SourceNameKind`] as the source-metadata-level entry point.
pub use nros_node::names::{
    MAX_RESOLVED_NAME_LEN, ResolvedName, expand_name, fully_qualified_name, resolve_name,
};

/// Stable source-level identifier required for component-mode declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntityId<'a>(pub &'a str);

impl<'a> EntityId<'a> {
    /// Create a stable entity identifier.
    pub const fn new(id: &'a str) -> Self {
        Self(id)
    }

    /// Borrow the identifier string.
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// Stable node identifier required for component-mode node declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId<'a>(pub &'a str);

impl<'a> NodeId<'a> {
    /// Create a stable node identifier.
    pub const fn new(id: &'a str) -> Self {
        Self(id)
    }

    /// Borrow the identifier string.
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// Stable callback identifier required for component-mode callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallbackId<'a>(pub &'a str);

impl<'a> CallbackId<'a> {
    /// Create a stable callback identifier.
    pub const fn new(id: &'a str) -> Self {
        Self(id)
    }

    /// Borrow the identifier string.
    pub const fn as_str(self) -> &'a str {
        self.0
    }
}

/// Entity role recorded for source metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKind {
    Publisher,
    Subscription,
    Timer,
    ServiceServer,
    ServiceClient,
    ActionServer,
    ActionClient,
    Parameter,
}

/// Which executor-side entry a recorded slot row came through.
///
/// `nros_cpp_timer_create` / `_on_clock` / `_oneshot` / `_in_group` are four
/// entry points with four semantics (a oneshot fires once; a clock timer follows
/// `/clock`), and a contract that says `rate_hz` means a repeating wall timer.
/// The recorder used to fold all four into one `period_ms`, so a census could
/// not see that a "timer" was a one-shot delay -- or that it was a guard
/// condition at all, which the C++ hooks recorded as a timer of period 0.
///
/// A guard condition is [`GuardCondition`](Self::GuardCondition) here rather
/// than a variant of [`EntityKind`], on purpose: it occupies one callback slot
/// exactly like a timer, every sizing consumer counts the `timers[]` array,
/// and the runtime's declarative path matches on `EntityKind` exhaustively.
/// The KIND is what a census reads; the slot is what sizing reads; neither
/// changes for the other. Meaningful only for [`EntityKind::Timer`]; `Wall`
/// for every timer declared through the Rust producer, which has no oneshot,
/// group or guard entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimerKind {
    /// A repeating timer on the platform steady clock.
    #[default]
    Wall,
    /// A repeating timer driven by a caller-supplied clock (`create_timer(node, clock, ...)`).
    Clock,
    /// A timer that fires once after its delay.
    Oneshot,
    /// A repeating wall timer registered into a named callback group.
    InGroup,
    /// A guard condition: one callback slot, no period.
    GuardCondition,
    /// A device event source: one callback slot, no period, like a guard.
    Device,
}

/// Optional callback effect relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackEffectKind {
    Reads,
    Publishes,
    Writes,
}

/// Metadata recorder/runtime error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeMetadataError {
    /// Fixed recorder capacity exhausted.
    Capacity,
    /// Stable ID, node name, namespace, topic, service, action, or parameter name was too long.
    NameTooLong,
    /// Entity references a node ID that has not been declared.
    UnknownNode,
    /// Callback effect references an entity ID that has not been declared.
    UnknownEntity,
    /// Stable ID already exists in the same component metadata.
    DuplicateId,
}

/// Recorded node declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeMetadata {
    pub slot: NodeSlot,
    pub id: MetadataString,
    pub source_default_name: MetadataString,
    pub name: MetadataString,
    pub namespace: MetadataString,
    pub domain_id: u32,
    /// Did this node's OWN code register a
    /// lifecycle state machine while the probe ran it?
    ///
    /// Set only by [`MetadataRecorder::observe_lifecycle_registration`], i.e.
    /// by the executor's lifecycle funnel, never by an adapter declaring it.
    /// `false` is "no registration was observed", which is exactly the run-time
    /// rule: a node with no machine is plain.
    pub code_managed: bool,
}

// GitHub #6839.
/// An action server's unknown-goal reply producer, as recorded metadata.
///
/// It is a function of the action's result type, which the entity's
/// `type_name` and `type_hash` already identify, so two records are equal
/// whatever producer each holds: comparing function addresses means nothing
/// (one function can have several).
#[derive(Clone, Copy)]
pub struct ActionDefaultResponse(pub nros_node::RawDefaultResponse);

impl PartialEq for ActionDefaultResponse {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for ActionDefaultResponse {}

impl core::fmt::Debug for ActionDefaultResponse {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ActionDefaultResponse")
    }
}

/// Recorded entity declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMetadata {
    pub slot: Option<EntitySlot>,
    pub id: MetadataString,
    pub node_slot: Option<NodeSlot>,
    pub node_id: MetadataString,
    pub kind: EntityKind,
    pub source_name: MetadataString,
    pub source_name_kind: SourceNameKind,
    pub type_name: &'static str,
    pub type_hash: &'static str,
    /// The hash each endpoint of an ACTION entity is keyed on
    /// (`None` for every other kind). Set by the typed declarations in
    /// `node.rs`, which know `A`; the runtime replays it into the raw spec.
    /// Not emitted in the metadata JSON.
    pub action_hashes: Option<nros_node::ActionEndpointHashes<'static>>,
    /// An action SERVER's reply to a `get_result` for a goal it does not know
    /// (`None` for every other kind). Set by the typed declaration, which knows
    /// the result type; the runtime replays it into the raw spec. Not emitted
    /// in the metadata JSON.
    pub action_default_response: Option<ActionDefaultResponse>,
    pub qos: QoSProfile,
    pub callback_slot: Option<CallbackSlot>,
    pub callback_id: Option<MetadataString>,
    pub callback_source: SourceLocationMetadata,
    pub callback_group: Option<MetadataString>,
    pub action_cancel_callback_slot: Option<CallbackSlot>,
    pub action_cancel_callback_id: Option<MetadataString>,
    pub action_cancel_source: SourceLocationMetadata,
    pub action_accepted_callback_slot: Option<CallbackSlot>,
    pub action_accepted_callback_id: Option<MetadataString>,
    pub action_accepted_source: SourceLocationMetadata,
    pub period_ms: Option<u64>,
    /// The timer period at the executor's own resolution.
    /// `period_ms` is kept (and still emitted) for consumers of the
    /// metadata JSON, but it truncates: a declared 33.333 ms timer used
    /// to reach the runtime as 33 ms, a 1% permanent rate error, and a
    /// sub-millisecond period reached it as zero.
    pub period_us: Option<u64>,
    /// Which clock advances this timer. `Steady` — the default
    /// and every timer declared before W4 — is the WALL case: the runtime
    /// registers it exactly as it always did. `Ros` makes the timer follow
    /// `/clock`, so a `nros::main!` component can own a simulated-time timer
    /// without reaching for the executor.
    ///
    /// Meaningless for every other entity kind, and deliberately NOT emitted in
    /// the metadata JSON: the runtime reads this struct directly from the
    /// component's `declare()`, so the sidecar schema does not have to move for
    /// the capability to work.
    pub timer_clock: TimerClockSource,
    /// Whether the declared timer starts ARMED (`true`, the
    /// default and every timer declared before 2038) or is registered
    /// cancelled (`false`, rcl's `rcl_timer_init2(..., autostart = false)`),
    /// firing only once something resets it. Read by the runtime with
    /// `timer_clock`, and like it not emitted in the metadata JSON.
    ///
    /// Meaningless for every other entity kind.
    pub timer_autostart: bool,
    /// The ABI entry the timer came through (see [`TimerKind`]).
    /// Emitted as `kind` on the timer row; `Wall` for every other entity kind.
    pub timer_kind: TimerKind,
    pub parameter_type: Option<ParameterType>,
    pub parameter_default: Option<ParameterDefault>,
    pub parameter_read_only: bool,
    // Issue 2589.
    /// A parameter row the code READ (`NodeContext::param`, a
    /// launch value looked up by name) rather than declared. It has no type
    /// and no default, and is emitted as `"read": true`.
    pub parameter_read: bool,
    /// A subscription that opted into E2E message-integrity
    /// validation (`.safety()`): the runtime registers it via
    /// `create_generic_subscription_with_integrity` and surfaces
    /// [`IntegrityStatus`](nros_rmw::IntegrityStatus) through `CallbackCtx::integrity()`.
    /// Ungated (a plain flag) — only the runtime branch that reads it is gated on
    /// `safety-e2e`, so when the capability is off the flag is simply ignored
    /// (the subscription registers as a basic one). `false` for every other entity.
    pub safety: bool,
    /// A subscription that asked for the message's metadata
    /// (`create_subscription_for_callback_name_with_message_info`): the
    /// runtime registers it on the info path and surfaces
    /// [`MessageInfo`](nros_core::MessageInfo) through
    /// `CallbackCtx::message_info()`. `false` for every other entity.
    pub message_info: bool,
    /// Can THIS subscription's registration dispatch out of the
    /// backend's own receive slot?
    ///
    /// The CALL SITE's half of a subscription's `registration_path`,
    /// reported by
    /// `nros_node::executor::registration_observer` from
    /// `Executor::open_subscription` — the one site in the tree that reads it.
    /// **Not** conjoined with the backend's own answer: a probe links the
    /// RECORDING backend, so the conjunction would describe the probe rather
    /// than the image, and the consumer knows the shipped backend from the
    /// image's `rmw` name.
    ///
    /// `None` is **"nobody observed this"** and is a REFUSAL at every consumer,
    /// never a `false`. It is the state of every row on a road whose probe
    /// declares without registering — the Rust producer runs `register()`
    /// against a recording `NodeContext` and opens no executor — and of every
    /// non-subscription row, which claims no receive slot at all.
    pub in_place_capable: Option<bool>,
    /// The BUFFERED row the registration claimed. Set by the
    /// same observation as [`Self::in_place_capable`], so the two are present
    /// together or not at all; `None` is "nobody observed this".
    pub buffered_row: Option<BufferedRow>,
    // GitHub #6693.
    /// The callback group the executor placed this
    /// subscription's or timer's callback in, observed at the registration
    /// itself ([`ObservedGroup`]). `None` is **"nobody observed this"**, which
    /// every consumer refuses, never the default group.
    pub registered_group: Option<ObservedGroup>,
    /// The subscription's message-type bound
    /// (`RosMessage::MAX_SERIALIZED_BOUND`), recorded where the type is
    /// known so the type-erased registration can still hand the backend its
    /// `rx_buffer_hint`. The typed executor path passes the same number
    /// (`rmw_type_registry::subscription_rx_hint`). `None` for an unbounded
    /// type and for every other entity kind: "stated nothing", never zero.
    pub rx_bound: Option<usize>,
    /// The RUNTIME created this endpoint for its own use -- a parameter
    /// service, `/parameter_events`, `/rosout`, a lifecycle service or
    /// `~/transition_event`, or one of the endpoints an action is built
    /// from -- rather than the application. Recorded from what the RMW seam
    /// was told at creation, never inferred from the name: an application
    /// endpoint on one of those names stays `false`.
    ///
    /// Emitted as `"creator": "runtime"` on an endpoint row, and omitted when
    /// `false`. A build-time check of the code against its contract exempts a
    /// runtime endpoint from "the contract does not declare it".
    pub runtime_created: bool,
    pub source: SourceLocationMetadata,
}

impl EntityMetadata {
    /// Which registration entry point this
    /// DECLARED subscription will reach.
    ///
    /// **THE classifier**, in the sense
    /// [`DeclaredSubscriptionShape`](nros_node::executor::declared_shape::DeclaredSubscriptionShape)'s
    /// module docs give it: the declarative registrar
    /// (`node_runtime`'s `EntityKind::Subscription` arm) dispatches on this
    /// answer, and the metadata recorder states
    /// [`in_place_capable`](Self::in_place_capable) from the same answer. Two
    /// readers of one function is not a second opinion; two functions would
    /// be, which is the drift removed from the CLI.
    ///
    /// The `safety-e2e` mask lives HERE and nowhere else. With the capability
    /// off the runtime ignores [`safety`](Self::safety) and registers the
    /// basic path (see that field's doc), so a probe built the same way must
    /// say the same thing — and a second `#[cfg]` at either reader is the
    /// disagreement this function exists to prevent.
    ///
    /// Meaningful only for [`EntityKind::Subscription`]; no other kind reaches
    /// a subscription entry point, and no caller asks.
    pub fn declared_subscription_shape(
        &self,
    ) -> nros_node::executor::declared_shape::DeclaredSubscriptionShape {
        #[cfg(feature = "safety-e2e")]
        let safety = self.safety;
        #[cfg(not(feature = "safety-e2e"))]
        let safety = false;
        nros_node::executor::declared_shape::DeclaredSubscriptionShape::of_declaration(
            safety,
            self.message_info,
        )
    }
}

/// Recorded optional callback effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackEffectMetadata {
    pub callback_id: MetadataString,
    pub callback_slot: Option<CallbackSlot>,
    pub kind: CallbackEffectKind,
    pub entity_id: MetadataString,
    pub entity_slot: Option<EntitySlot>,
}

/// Source metadata document settings used by the std JSON emitter.
#[cfg(feature = "alloc")]
#[derive(Debug, Clone)]
pub struct SourceMetadataExport<'a> {
    pub package: &'a str,
    pub component: &'a str,
    pub executable: Option<&'a str>,
    pub exported_symbol: Option<&'a str>,
    pub package_manifest: &'a str,
    pub source_artifacts: &'a [&'a str],
    /// The source language the sidecar describes (`"rust"`,
    /// `"c"`, `"cpp"`). It was a hardcoded `"rust"` literal in the serializer
    /// while Rust was the only producer; the C/C++ producer reaches this SAME
    /// serializer, so the value has to come from the caller. The consumption
    /// side keys on `(package, executable)` and never branches on it, but the
    /// schema declares it and a wrong value is a lie in the artifact.
    pub language: &'a str,
}

#[cfg(feature = "alloc")]
impl<'a> SourceMetadataExport<'a> {
    /// Create export settings with ROS package and component names.
    pub const fn new(package: &'a str, component: &'a str) -> Self {
        Self {
            package,
            component,
            executable: None,
            exported_symbol: None,
            package_manifest: "package.xml",
            source_artifacts: &[],
            language: "rust",
        }
    }

    /// Set the source language (`"c"` / `"cpp"`; defaults to `"rust"`).
    pub const fn language(mut self, language: &'a str) -> Self {
        self.language = language;
        self
    }

    /// Set executable name.
    pub const fn executable(mut self, executable: &'a str) -> Self {
        self.executable = Some(executable);
        self
    }

    /// Set exported symbol name.
    pub const fn exported_symbol(mut self, exported_symbol: &'a str) -> Self {
        self.exported_symbol = Some(exported_symbol);
        self
    }

    /// Set package manifest path.
    pub const fn package_manifest(mut self, package_manifest: &'a str) -> Self {
        self.package_manifest = package_manifest;
        self
    }

    /// Set source artifact paths.
    pub const fn source_artifacts(mut self, source_artifacts: &'a [&'a str]) -> Self {
        self.source_artifacts = source_artifacts;
        self
    }
}

/// `pub` for metadata-mode adapters (see
/// [`MetadataRecorder::push_node`]); the capacity error is theirs to surface.
pub fn metadata_string(value: &str) -> Result<MetadataString, NodeMetadataError> {
    copy_str(value)
}

/// `copy_str`, but for a value whose TAIL is the informative end — a source
/// path. Keeps the last whole path components that fit, marked with a leading
/// `…/` so a reader can tell it was cut.
///
/// Issue 0699: the only caller is `SourceLocation::caller()`, whose input is
/// `core::panic::Location::file()`. That is an absolute path in the metadata
/// harness, so its length is set by where the USER put the workspace — not by
/// anything this tree controls, and not something a fixed buffer can bound.
pub(crate) fn copy_str_keep_tail(value: &str) -> Result<MetadataString, NodeMetadataError> {
    if value.len() <= METADATA_STRING_CAPACITY {
        return copy_str(value);
    }
    // Room for the marker, then the longest component-aligned tail that fits.
    const MARK: &str = "…/";
    let budget = METADATA_STRING_CAPACITY - MARK.len();
    let tail = value
        .char_indices()
        .find(|(i, _)| value.len() - i <= budget)
        .map(|(i, _)| &value[i..])
        .unwrap_or("");
    // Prefer a component boundary so the result reads as a path.
    let tail = match tail.find('/') {
        Some(cut) => &tail[cut + 1..],
        None => tail,
    };
    let mut out = MetadataString::new();
    out.push_str(MARK)
        .map_err(|_| NodeMetadataError::NameTooLong)?;
    out.push_str(tail)
        .map_err(|_| NodeMetadataError::NameTooLong)?;
    Ok(out)
}

/// Copy `value` into a [`MetadataString`], refusing one that does not fit.
/// Public for `nros::node`, which builds metadata from the crate above.
#[doc(hidden)]
pub fn copy_str(value: &str) -> Result<MetadataString, NodeMetadataError> {
    let mut out = MetadataString::new();
    out.push_str(value)
        .map_err(|_| NodeMetadataError::NameTooLong)?;
    Ok(out)
}

/// The rows of a [`MetadataRecorder`] (issue 2166).
///
/// With `alloc` they GROW: every producer of source metadata is a host
/// process (the C/C++ metadata probe, the Rust metadata binary), and a real
/// component declares far more than a fixed default holds. Autoware's
/// trajectory follower declares 149 parameters, and each one is an entity
/// row, so a 32-row recorder made the probe panic and `nros configure`
/// report `no producer`. Without `alloc` they are a `heapless::Vec<T, N>`, and
/// `N` is the recorder's const parameter, as before.
#[derive(Debug)]
pub(crate) struct Rows<T, const N: usize> {
    #[cfg(feature = "alloc")]
    inner: alloc::vec::Vec<T>,
    #[cfg(not(feature = "alloc"))]
    inner: Vec<T, N>,
}

impl<T, const N: usize> Rows<T, N> {
    pub(crate) const fn new() -> Self {
        Self {
            #[cfg(feature = "alloc")]
            inner: alloc::vec::Vec::new(),
            #[cfg(not(feature = "alloc"))]
            inner: Vec::new(),
        }
    }

    /// Append a row. `Err` only without `alloc`, when the fixed capacity `N`
    /// is spent.
    pub(crate) fn push(&mut self, value: T) -> Result<(), T> {
        #[cfg(feature = "alloc")]
        {
            self.inner.push(value);
            Ok(())
        }
        #[cfg(not(feature = "alloc"))]
        {
            self.inner.push(value)
        }
    }
}

impl<T, const N: usize> core::ops::Deref for Rows<T, N> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.inner
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a Rows<T, N> {
    type Item = &'a T;
    type IntoIter = core::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<T, const N: usize> core::ops::DerefMut for Rows<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.inner
    }
}

/// In-memory metadata sink used by host discovery. It never opens transport.
///
/// With `alloc` (every host producer) it records any number of nodes,
/// entities and callback effects, and the const parameters are unused. Without
/// `alloc` they are fixed capacities, and a full recorder refuses with
/// [`NodeMetadataError::Capacity`].
#[derive(Debug)]
pub struct MetadataRecorder<
    const MAX_NODES: usize = DEFAULT_MAX_METADATA_NODES,
    const MAX_ENTITIES: usize = DEFAULT_MAX_METADATA_ENTITIES,
    const MAX_CALLBACKS: usize = DEFAULT_MAX_METADATA_CALLBACKS,
> {
    nodes: Rows<NodeMetadata, MAX_NODES>,
    entities: Rows<EntityMetadata, MAX_ENTITIES>,
    callback_effects: Rows<CallbackEffectMetadata, MAX_CALLBACKS>,
    /// The longest parameter `description` the code set while the probe
    /// watched, in bytes. `None` when nothing watched (no observer was armed),
    /// which is not the same fact as `Some(0)`: a probe that watched and saw
    /// no text. Serialised only when `Some` (schema v6).
    description_max_len: Option<usize>,
    /// The same for `additional_constraints`, which has its own knob.
    constraints_max_len: Option<usize>,
    // Issue 2964.
    /// Whether `parameters` is the whole declaration set. `None` when nothing
    /// watched; `Some(false)` when the watch was broken (a refused row, or a
    /// node that opted into undeclared parameters). Serialised only when
    /// `Some` (schema v7).
    parameter_declarations_watched: Option<bool>,
    // GitHub #6713.
    /// What the code set on its executors. `None` when nothing watched.
    /// Serialised only when `Some` (schema v10).
    executor_watch: Option<ExecutorWatch>,
}

impl<const MAX_NODES: usize, const MAX_ENTITIES: usize, const MAX_CALLBACKS: usize> Default
    for MetadataRecorder<MAX_NODES, MAX_ENTITIES, MAX_CALLBACKS>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_NODES: usize, const MAX_ENTITIES: usize, const MAX_CALLBACKS: usize>
    MetadataRecorder<MAX_NODES, MAX_ENTITIES, MAX_CALLBACKS>
{
    /// Create an empty metadata recorder.
    pub const fn new() -> Self {
        Self {
            nodes: Rows::new(),
            entities: Rows::new(),
            callback_effects: Rows::new(),
            description_max_len: None,
            constraints_max_len: None,
            parameter_declarations_watched: None,
            executor_watch: None,
        }
    }

    // Issue 2964.
    /// Start watching parameter declarations: from now on the sidecar states
    /// whether its `parameters` list is complete. Idempotent; a broken watch
    /// stays broken.
    pub fn arm_parameter_declarations(&mut self) {
        self.parameter_declarations_watched.get_or_insert(true);
    }

    /// The `parameters` list can no longer be the whole declaration set: a
    /// row was refused, or a node opted into undeclared parameters. Ignored
    /// unless the watch is armed, since an unwatched recorder says nothing.
    pub fn break_parameter_declarations(&mut self) {
        if let Some(watched) = self.parameter_declarations_watched.as_mut() {
            *watched = false;
        }
    }

    /// `Some(true)` when the recorded parameters are the whole declaration
    /// set, `Some(false)` when the watch broke, `None` when nothing watched.
    pub fn parameter_declarations_watched(&self) -> Option<bool> {
        self.parameter_declarations_watched
    }

    /// How many parameter rows are recorded.
    pub fn parameter_count(&self) -> usize {
        self.entities()
            .iter()
            .filter(|entity| entity.kind == EntityKind::Parameter)
            .count()
    }

    /// Start watching what the code sets on its executors. `whole_program`
    /// says whether the probe runs the image's own program or only its
    /// components' registration. Idempotent; keeps what was seen, and a watch
    /// over the whole program stays one.
    pub fn arm_executor_watch(&mut self, whole_program: bool) {
        let w = self
            .executor_watch
            .get_or_insert_with(ExecutorWatch::default);
        w.whole_program |= whole_program;
    }

    /// Forget what the executor watch saw and stop watching: for a probe
    /// whose own setup opened an executor before the code under it ran.
    pub fn clear_executor_watch(&mut self) {
        self.executor_watch = None;
    }

    /// Fold in what another recorder's watch saw. Arms this one first, so a
    /// watch handed over is never lost.
    pub fn absorb_executor_watch(&mut self, seen: ExecutorWatch) {
        self.arm_executor_watch(seen.whole_program);
        if seen.opened {
            self.observe_executor_opened();
        }
        self.observe_executor_semantics(seen.logical_execution_time);
        self.observe_executor_trigger(!seen.narrow_trigger);
        if seen.registers_wake_source {
            self.observe_executor_wake_source();
        }
    }

    /// The code opened an executor. Ignored unless the watch is armed.
    pub fn observe_executor_opened(&mut self) {
        if let Some(w) = self.executor_watch.as_mut() {
            w.opened = true;
        }
    }

    /// The code set an executor's semantics. Ignored unless armed.
    pub fn observe_executor_semantics(&mut self, logical_execution_time: bool) {
        if let Some(w) = self.executor_watch.as_mut() {
            w.logical_execution_time |= logical_execution_time;
        }
    }

    /// The code set an executor's trigger. Ignored unless armed.
    pub fn observe_executor_trigger(&mut self, any: bool) {
        if let Some(w) = self.executor_watch.as_mut() {
            w.narrow_trigger |= !any;
        }
    }

    /// The code registered a wake source on an executor. Ignored unless armed.
    pub fn observe_executor_wake_source(&mut self) {
        if let Some(w) = self.executor_watch.as_mut() {
            w.registers_wake_source = true;
        }
    }

    /// What the code set on its executors, or `None` when nothing watched.
    pub fn executor_watch(&self) -> Option<ExecutorWatch> {
        self.executor_watch
    }

    /// Start watching descriptor prose: from now on the sidecar states the
    /// longest description and constraints text seen, `0` for one never set.
    /// Idempotent; keeps what was seen.
    pub fn arm_descriptor_text(&mut self) {
        self.description_max_len.get_or_insert(0);
        self.constraints_max_len.get_or_insert(0);
    }

    /// The code set a `description` (`constraints == false`) or an
    /// `additional_constraints` text of `len` bytes. Ignored unless
    /// [`arm_descriptor_text`](Self::arm_descriptor_text) ran: an unarmed
    /// recorder states nothing about prose.
    pub fn observe_descriptor_text(&mut self, constraints: bool, len: usize) {
        let slot = if constraints {
            &mut self.constraints_max_len
        } else {
            &mut self.description_max_len
        };
        if let Some(max) = slot.as_mut() {
            *max = (*max).max(len);
        }
    }

    /// The longest `description` seen, or `None` when nothing watched.
    pub fn description_max_len(&self) -> Option<usize> {
        self.description_max_len
    }

    /// The longest `additional_constraints` seen, or `None` when nothing
    /// watched.
    pub fn constraints_max_len(&self) -> Option<usize> {
        self.constraints_max_len
    }

    /// Recorded nodes in declaration order.
    pub fn nodes(&self) -> &[NodeMetadata] {
        &self.nodes
    }

    /// Recorded entities in declaration order.
    pub fn entities(&self) -> &[EntityMetadata] {
        &self.entities
    }

    /// Recorded optional callback effects in declaration order.
    pub fn callback_effects(&self) -> &[CallbackEffectMetadata] {
        &self.callback_effects
    }

    /// Attach an OBSERVED registration fact to the subscription
    /// row that registered it.
    ///
    /// A subscription is recorded when the backend creates it and observed when
    /// the executor registers it, which are two moments in one call — the RMW
    /// seam runs inside `Executor::open_subscription`. So the row exists and the
    /// fact arrives afterwards; this is the join.
    ///
    /// Keyed on `(source_name, type_name)` and taking the LAST unset match,
    /// which is the row that was just created: two subscriptions on one topic of
    /// one type are indistinguishable at this seam, and taking them in order is
    /// the only attribution available. Returns `false` when no such row is
    /// waiting — a caller that drops that has silently lost a fact, which is why
    /// this is `#[must_use]` like every other recorder entry point.
    ///
    /// **Refuses to overwrite.** A row whose fact is already set is not a match,
    /// so a second observation lands on the next unset row rather than
    /// re-stating the first — the difference matters exactly when two rows
    /// disagree, which is the case this whole field exists for.
    /// The join for a lifecycle registration:
    /// mark the recorded node the executor named as code-managed.
    ///
    /// Matched on the final name and on the namespace without its leading and
    /// trailing `/` (the executor's `managed_node_id` rule), so `""`, `/` and
    /// `/` + `/` are one root namespace. Returns `false` when no recorded node
    /// matches: a registration the sidecar cannot attribute is a fact lost, and
    /// the caller must say so rather than drop it.
    #[must_use]
    pub fn observe_lifecycle_registration(&mut self, name: &str, namespace: &str) -> bool {
        let want = namespace.trim_matches('/');
        for node in self.nodes.iter_mut() {
            if node.name.as_str() == name && node.namespace.as_str().trim_matches('/') == want {
                node.code_managed = true;
                return true;
            }
        }
        false
    }

    #[must_use]
    pub fn observe_subscription_registration(
        &mut self,
        source_name: &str,
        type_name: &str,
        in_place_capable: bool,
        buffered_row: BufferedRow,
    ) -> bool {
        self.observe_subscription_registration_row(
            source_name,
            type_name,
            in_place_capable,
            buffered_row,
        )
        .is_some()
    }

    // GitHub #7404.
    /// [`Self::observe_subscription_registration`], answering WHICH row the
    /// registration joined, so a later fact about the same registration (its
    /// group placement) lands on that row and is not joined again by name.
    #[must_use]
    pub fn observe_subscription_registration_row(
        &mut self,
        source_name: &str,
        type_name: &str,
        in_place_capable: bool,
        buffered_row: BufferedRow,
    ) -> Option<EntitySlot> {
        for (index, entity) in self.entities.iter_mut().enumerate() {
            if entity.kind == EntityKind::Subscription
                && entity.in_place_capable.is_none()
                && entity.source_name.as_str() == source_name
                && entity.type_name == type_name
            {
                entity.in_place_capable = Some(in_place_capable);
                entity.buffered_row = Some(buffered_row);
                return Some(EntitySlot::new(index));
            }
        }
        None
    }

    // GitHub #7404.
    /// Record the group the executor placed the subscription at `slot` in:
    /// the row its own registration joined
    /// ([`Self::observe_subscription_registration_row`]). `false` when that
    /// row is not a subscription or already has a placement.
    #[must_use]
    pub fn observe_subscription_group_at(
        &mut self,
        slot: EntitySlot,
        group: ObservedGroup,
    ) -> bool {
        match self.entities.get_mut(slot.index()) {
            Some(entity)
                if entity.kind == EntityKind::Subscription && entity.registered_group.is_none() =>
            {
                entity.registered_group = Some(group);
                true
            }
            _ => false,
        }
    }

    // GitHub #6693.
    /// Record which group the executor placed the
    /// subscription on `source_name` of `type_name` in: the first such row
    /// with no group observed yet, the join `in_place` uses. `false` when no
    /// row matches.
    pub fn observe_subscription_group(
        &mut self,
        source_name: &str,
        type_name: &str,
        group: ObservedGroup,
    ) -> bool {
        for entity in self.entities.iter_mut() {
            if entity.kind == EntityKind::Subscription
                && entity.registered_group.is_none()
                && entity.source_name.as_str() == source_name
                && entity.type_name == type_name
            {
                entity.registered_group = Some(group);
                return true;
            }
        }
        false
    }

    // GitHub #6693.
    /// Record which group the executor placed the timer whose
    /// callback is `callback` (`timer<seq>`, the census's slot name) in.
    /// Matched on the CALLBACK id: the row id carries the recorder's own
    /// suffix (`timer0#1`). `false` when no such row exists.
    pub fn observe_timer_group(&mut self, callback: &str, group: ObservedGroup) -> bool {
        for entity in self.entities.iter_mut() {
            if entity.kind == EntityKind::Timer
                && entity.callback_id.as_ref().map(|c| c.as_str()) == Some(callback)
            {
                entity.registered_group = Some(group);
                return true;
            }
        }
        false
    }

    /// Mark the endpoint row at `slot` as created by the RUNTIME for its own
    /// use ([`EntityMetadata::runtime_created`]). `false` when no row is there.
    ///
    /// By slot, the identity [`Self::push_entity`] gave the row, never by name:
    /// an application endpoint that shares a runtime endpoint's name is
    /// another row.
    pub fn mark_runtime_created(&mut self, slot: EntitySlot) -> bool {
        match self.entities.get_mut(slot.index()) {
            Some(entity) => {
                entity.runtime_created = true;
                true
            }
            None => false,
        }
    }

    /// Emit source metadata JSON ([`SOURCE_METADATA_SCHEMA_VERSION`]) without
    /// opening transport.
    #[cfg(feature = "alloc")]
    pub fn to_source_metadata_json(
        &self,
        export: &SourceMetadataExport<'_>,
    ) -> Result<StdString, core::fmt::Error> {
        let mut out = StdString::new();
        self.write_source_metadata_json(export, &mut out)?;
        Ok(out)
    }

    /// Write source metadata JSON ([`SOURCE_METADATA_SCHEMA_VERSION`]) without
    /// opening transport.
    #[cfg(feature = "alloc")]
    pub fn write_source_metadata_json(
        &self,
        export: &SourceMetadataExport<'_>,
        out: &mut impl core::fmt::Write,
    ) -> core::fmt::Result {
        write!(out, "{{")?;
        write!(out, "\"version\":{},", SOURCE_METADATA_SCHEMA_VERSION)?;
        write_json_field(out, "package", export.package)?;
        out.write_char(',')?;
        write_json_field(out, "component", export.component)?;
        out.write_char(',')?;
        write_json_field(out, "language", export.language)?;
        out.write_char(',')?;
        write_json_opt_field(out, "executable", export.executable)?;
        out.write_char(',')?;
        write_json_opt_field(out, "exported_symbol", export.exported_symbol)?;
        out.write_char(',')?;
        self.write_nodes_json(out)?;
        out.write_char(',')?;
        self.write_callbacks_json(out)?;
        out.write_char(',')?;
        self.write_parameters_json(out)?;
        out.write_char(',')?;
        if let Some(len) = self.description_max_len {
            write!(out, "\"parameter_description_max_len\":{len},")?;
        }
        if let Some(len) = self.constraints_max_len {
            write!(out, "\"parameter_constraints_max_len\":{len},")?;
        }
        if let Some(watched) = self.parameter_declarations_watched {
            write!(out, "\"parameter_declarations_watched\":{watched},")?;
        }
        if let Some(w) = self.executor_watch {
            write!(
                out,
                "\"executor\":{{\"whole_program\":{},\"opened\":{},\"semantics\":\"{}\",\
                 \"trigger\":\"{}\",\"registers_wake_source\":{},",
                w.whole_program,
                w.opened,
                if w.logical_execution_time {
                    "logical_execution_time"
                } else {
                    "standard"
                },
                if w.narrow_trigger { "narrow" } else { "any" },
                w.registers_wake_source,
            )?;
            out.write_str("\"wake\":")?;
            write_wake_json(out)?;
            // GitHub #6820 -- the executor's statement of its pass tail.
            let tail = match nros_node::executor::pass_tail::TAIL_LOCK {
                nros_node::executor::pass_tail::TailLock::PerPiece => "per_piece",
                nros_node::executor::pass_tail::TailLock::WholeTail => "whole_tail",
            };
            write!(out, ",\"pass_tail\":\"{tail}\"")?;
            out.write_str("},")?;
        }
        self.write_trace_json(export, out)?;
        write!(out, "}}")
    }

    /// Record a node.
    ///
    /// `pub` because the recorder is the ONE recorder: the Rust
    /// adapter (a `NodeContext` sink) and the C/C++ adapter (a recording RMW
    /// backend + the timer/guard hooks in `nros-cpp`) both feed it, so there is
    /// one definition of what a slot is and one schema emitter. Only the
    /// adapter is per-language. Not a general-purpose API — it exists for
    /// metadata-mode adapters, and misuse produces a sidecar that lies about
    /// what the component declares.
    pub fn push_node(
        &mut self,
        id: NodeId<'_>,
        name: &str,
        namespace: &str,
        domain_id: u32,
    ) -> Result<(), NodeMetadataError> {
        if self.has_node(id.as_str()) {
            return Err(NodeMetadataError::DuplicateId);
        }

        self.nodes
            .push(NodeMetadata {
                slot: NodeSlot::new(self.nodes.len()),
                id: copy_str(id.as_str())?,
                source_default_name: copy_str(name)?,
                name: copy_str(name)?,
                namespace: copy_str(namespace)?,
                domain_id,
                code_managed: false,
            })
            .map_err(|_| NodeMetadataError::Capacity)
    }

    /// Record an entity against an already-recorded node. See [`push_node`]
    /// for why this is public.
    ///
    /// [`push_node`]: Self::push_node
    pub fn push_entity(&mut self, mut entity: EntityMetadata) -> Result<(), NodeMetadataError> {
        if !self.has_node(&entity.node_id) {
            return Err(NodeMetadataError::UnknownNode);
        }
        if self.has_entity(&entity.id) {
            return Err(NodeMetadataError::DuplicateId);
        }

        entity.slot = Some(EntitySlot::new(self.entities.len()));
        entity.node_slot = self.node_slot_for_id(&entity.node_id);
        let mut current_callbacks = Vec::<MetadataString, 3>::new();
        let mut next_callback_slot = self.callback_slot_count();
        entity.callback_slot = entity.callback_id.as_ref().map(|callback_id| {
            self.callback_slot_for_current_entity(
                callback_id.as_str(),
                &mut current_callbacks,
                &mut next_callback_slot,
            )
        });
        entity.action_cancel_callback_slot =
            entity
                .action_cancel_callback_id
                .as_ref()
                .map(|callback_id| {
                    self.callback_slot_for_current_entity(
                        callback_id.as_str(),
                        &mut current_callbacks,
                        &mut next_callback_slot,
                    )
                });
        entity.action_accepted_callback_slot =
            entity
                .action_accepted_callback_id
                .as_ref()
                .map(|callback_id| {
                    self.callback_slot_for_current_entity(
                        callback_id.as_str(),
                        &mut current_callbacks,
                        &mut next_callback_slot,
                    )
                });

        self.entities
            .push(entity)
            .map_err(|_| NodeMetadataError::Capacity)
    }

    /// Record one callback effect. Public for `nros`'s registration sink
    /// (`nros::node`), which records through this recorder from the crate
    /// above; not an API of its own.
    #[doc(hidden)]
    pub fn push_callback_effect(
        &mut self,
        callback_id: CallbackId<'_>,
        kind: CallbackEffectKind,
        entity_id: EntityId<'_>,
    ) -> Result<(), NodeMetadataError> {
        if !self.has_entity(entity_id.as_str()) {
            return Err(NodeMetadataError::UnknownEntity);
        }

        self.callback_effects
            .push(CallbackEffectMetadata {
                callback_id: copy_str(callback_id.as_str())?,
                callback_slot: self.callback_slot_for_id(callback_id.as_str()),
                kind,
                entity_id: copy_str(entity_id.as_str())?,
                entity_slot: self.entity_slot_for_id(entity_id.as_str()),
            })
            .map_err(|_| NodeMetadataError::Capacity)
    }

    pub(crate) fn has_node(&self, id: &str) -> bool {
        self.nodes.iter().any(|node| node.id.as_str() == id)
    }

    pub(crate) fn has_entity(&self, id: &str) -> bool {
        self.entities.iter().any(|entity| entity.id.as_str() == id)
    }

    fn node_slot_for_id(&self, id: &str) -> Option<NodeSlot> {
        self.nodes
            .iter()
            .find(|node| node.id.as_str() == id)
            .map(|node| node.slot)
    }

    fn entity_slot_for_id(&self, id: &str) -> Option<EntitySlot> {
        self.entities
            .iter()
            .find(|entity| entity.id.as_str() == id)
            .and_then(|entity| entity.slot)
    }

    fn callback_slot_for_current_entity(
        &self,
        id: &str,
        current_callbacks: &mut Vec<MetadataString, 3>,
        next_callback_slot: &mut usize,
    ) -> CallbackSlot {
        if let Some(slot) = self.callback_slot_for_id(id) {
            return slot;
        }
        if let Some((index, _)) = current_callbacks
            .iter()
            .enumerate()
            .find(|(_, callback_id)| callback_id.as_str() == id)
        {
            return CallbackSlot::new(self.callback_slot_count() + index);
        }
        let slot = CallbackSlot::new(*next_callback_slot);
        let _ = current_callbacks
            .push(copy_str(id).expect("callback ID already fits metadata string capacity"));
        *next_callback_slot += 1;
        slot
    }

    fn callback_slot_for_id(&self, id: &str) -> Option<CallbackSlot> {
        // Issue 2166: a `Rows`, so past MAX_CALLBACKS distinct callbacks the
        // slot numbering does not silently stop counting (`let _ = push`).
        let mut seen = Rows::<&str, MAX_CALLBACKS>::new();
        for entity in &self.entities {
            for callback_id in entity_callback_ids(entity) {
                let Some(callback_id) = callback_id else {
                    continue;
                };
                let callback_id = callback_id.as_str();
                if seen.contains(&callback_id) {
                    continue;
                }
                if callback_id == id {
                    return Some(CallbackSlot::new(seen.len()));
                }
                let _ = seen.push(callback_id);
            }
        }
        None
    }

    fn callback_slot_count(&self) -> usize {
        // Issue 2166: a `Rows`, so past MAX_CALLBACKS distinct callbacks the
        // slot numbering does not silently stop counting (`let _ = push`).
        let mut seen = Rows::<&str, MAX_CALLBACKS>::new();
        for entity in &self.entities {
            for callback_id in entity_callback_ids(entity) {
                let Some(callback_id) = callback_id else {
                    continue;
                };
                let callback_id = callback_id.as_str();
                if !seen.contains(&callback_id) {
                    let _ = seen.push(callback_id);
                }
            }
        }
        seen.len()
    }

    #[cfg(feature = "alloc")]
    fn write_nodes_json(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        write!(out, "\"nodes\":[")?;
        for (index, node) in self.nodes.iter().enumerate() {
            if index > 0 {
                out.write_char(',')?;
            }
            write!(out, "{{")?;
            write_json_field(out, "id", node.id.as_str())?;
            out.write_char(',')?;
            write!(out, "\"declaration_slot\":{},", node.slot.index())?;
            write_json_field(
                out,
                "source_default_name",
                node.source_default_name.as_str(),
            )?;
            out.write_char(',')?;
            write!(out, "\"unresolved_name\":")?;
            write_source_name(
                out,
                node.name.as_str(),
                SourceNameKind::from_source_name(&node.name),
            )?;
            out.write_char(',')?;
            if nros_node::canonical_namespace(node.namespace.as_str()) == nros_node::ROOT_NAMESPACE
            {
                write!(out, "\"namespace\":null,")?;
            } else {
                write_json_field(out, "namespace", node.namespace.as_str())?;
                out.write_char(',')?;
            }
            // Schema v5 (phase-554 W2.b): written only when the executor's
            // lifecycle funnel reported this node, so a reader's default
            // (`false`, plain) is the run-time rule for every other node.
            if node.code_managed {
                write!(out, "\"lifecycle\":true,")?;
            }
            self.write_node_entities(out, node.id.as_str())?;
            write!(out, "}}")?;
        }
        write!(out, "]")
    }

    #[cfg(feature = "alloc")]
    fn write_node_entities(
        &self,
        out: &mut impl core::fmt::Write,
        node_id: &str,
    ) -> core::fmt::Result {
        self.write_entity_array(out, "publishers", node_id, EntityKind::Publisher)?;
        out.write_char(',')?;
        self.write_entity_array(out, "subscribers", node_id, EntityKind::Subscription)?;
        out.write_char(',')?;
        // phase-463 W1 -- guard conditions ride in `timers[]` with their own
        // `kind` (see `TimerKind::GuardCondition`), so `sidecar_slots` and the
        // leaf entity env keep counting one slot each.
        self.write_entity_array(out, "timers", node_id, EntityKind::Timer)?;
        out.write_char(',')?;
        self.write_entity_array(out, "services", node_id, EntityKind::ServiceServer)?;
        out.write_char(',')?;
        self.write_entity_array(out, "actions", node_id, EntityKind::ActionServer)?;
        // issue 0900 — the CLIENT halves. `record_entity` has always captured
        // them (`EntityKind::{ActionClient,ServiceClient}`, set in node.rs) and
        // this writer dropped them on the way out, so a sidecar described only
        // what a component SERVES. The executor arena is sized from the client
        // count, which is why the omission had a size cost and not just a
        // descriptive one.
        out.write_char(',')?;
        self.write_entity_array(out, "action_clients", node_id, EntityKind::ActionClient)?;
        out.write_char(',')?;
        self.write_entity_array(out, "service_clients", node_id, EntityKind::ServiceClient)
    }

    #[cfg(feature = "alloc")]
    fn write_entity_array(
        &self,
        out: &mut impl core::fmt::Write,
        field: &str,
        node_id: &str,
        kind: EntityKind,
    ) -> core::fmt::Result {
        write!(out, "\"{}\":[", field)?;
        for (index, entity) in self
            .entities
            .iter()
            .filter(|entity| entity.node_id.as_str() == node_id && entity.kind == kind)
            .enumerate()
        {
            if index > 0 {
                out.write_char(',')?;
            }
            match kind {
                EntityKind::Publisher => write_publisher_json(out, entity)?,
                EntityKind::Subscription => write_subscriber_json(out, entity)?,
                EntityKind::Timer => write_timer_json(out, entity)?,
                EntityKind::ServiceServer => write_service_json(out, entity)?,
                EntityKind::ActionServer => write_action_json(out, entity)?,
                // issue 0900 — a client registers no callbacks, so it needs
                // none of the server writers' callback fields. One writer
                // serves both client kinds.
                EntityKind::ActionClient | EntityKind::ServiceClient => {
                    write_client_json(out, entity)?
                }
                _ => {}
            }
        }
        write!(out, "]")
    }

    #[cfg(feature = "alloc")]
    fn write_callbacks_json(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        let callbacks = self.source_callbacks();
        write!(out, "\"callbacks\":[")?;
        for (index, callback) in callbacks.iter().enumerate() {
            if index > 0 {
                out.write_char(',')?;
            }
            write!(out, "{{")?;
            write_json_field(out, "id", callback.id.as_str())?;
            out.write_char(',')?;
            if let Some(slot) = callback.slot {
                write!(out, "\"declaration_slot\":{},", slot.index())?;
            }
            write_json_field(out, "kind", callback.kind)?;
            out.write_char(',')?;
            if let Some(group) = callback.group.as_ref() {
                write_json_field(out, "group", group)?;
                out.write_char(',')?;
            } else {
                write!(out, "\"group\":null,")?;
            }
            write!(out, "\"effects\":[")?;
            for (effect_index, effect) in self
                .callback_effects
                .iter()
                .filter(|effect| effect.callback_id.as_str() == callback.id)
                .enumerate()
            {
                if effect_index > 0 {
                    out.write_char(',')?;
                }
                write!(out, "{{")?;
                write_json_field(out, "kind", effect_json_kind(effect.kind))?;
                out.write_char(',')?;
                write_json_field(out, "entity", effect.entity_id.as_str())?;
                if let Some(entity_slot) = effect.entity_slot {
                    write!(out, ",\"entity_slot\":{}", entity_slot.index())?;
                }
                write!(out, "}}")?;
            }
            write!(out, "],")?;
            write_source_location(out, &callback.source)?;
            write!(out, "}}")?;
        }
        write!(out, "]")
    }

    #[cfg(feature = "alloc")]
    fn write_parameters_json(&self, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        write!(out, "\"parameters\":[")?;
        for (index, entity) in self
            .entities
            .iter()
            .filter(|entity| entity.kind == EntityKind::Parameter)
            .enumerate()
        {
            if index > 0 {
                out.write_char(',')?;
            }
            write!(out, "{{")?;
            write_json_field(out, "node", entity.node_id.as_str())?;
            out.write_char(',')?;
            if let Some(slot) = entity.slot {
                write!(out, "\"declaration_slot\":{},", slot.index())?;
            }
            write_json_field(out, "name", entity.source_name.as_str())?;
            out.write_char(',')?;
            // phase-463 W1 (schema v2) -- the declared type, so a census can
            // compare it with the contract's without inferring it from the
            // default's JSON shape (an integer default and a double default of
            // `0` are indistinguishable there).
            let parameter_type = entity.parameter_type.unwrap_or_else(|| {
                entity
                    .parameter_default
                    .as_ref()
                    .map(ParameterDefault::parameter_type)
                    .unwrap_or(ParameterType::NotSet)
            });
            write_json_field(out, "type", parameter_type_json(parameter_type))?;
            out.write_char(',')?;
            write!(out, "\"default\":")?;
            write_parameter_default(out, entity.parameter_default.as_ref())?;
            out.write_char(',')?;
            write!(out, "\"read_only\":{},", entity.parameter_read_only)?;
            if entity.parameter_read {
                write!(out, "\"read\":true,")?;
            }
            write_source_location(out, &entity.source)?;
            write!(out, "}}")?;
        }
        write!(out, "]")
    }

    #[cfg(feature = "alloc")]
    fn write_trace_json(
        &self,
        export: &SourceMetadataExport<'_>,
        out: &mut impl core::fmt::Write,
    ) -> core::fmt::Result {
        write!(out, "\"trace\":{{")?;
        write_json_field(out, "generator", "nros-metadata-rust")?;
        out.write_char(',')?;
        write_json_field(out, "package_manifest", export.package_manifest)?;
        out.write_char(',')?;
        write!(out, "\"source_artifacts\":[")?;
        for (index, artifact) in export.source_artifacts.iter().enumerate() {
            if index > 0 {
                out.write_char(',')?;
            }
            write_json_string(out, artifact)?;
        }
        write!(out, "]}}")
    }

    #[cfg(feature = "alloc")]
    fn source_callbacks(&self) -> StdVec<SourceCallbackRef> {
        let mut callbacks = StdVec::new();
        for entity in &self.entities {
            let Some(callback_id) = entity.callback_id.as_ref() else {
                continue;
            };
            let kind = match entity.kind {
                EntityKind::Subscription => "subscription",
                EntityKind::Timer if entity.timer_kind == TimerKind::GuardCondition => {
                    "guard_condition"
                }
                EntityKind::Timer if entity.timer_kind == TimerKind::Device => "device",
                EntityKind::Timer => "timer",
                EntityKind::ServiceServer => "service",
                EntityKind::ActionServer => "action_goal",
                _ => continue,
            };
            if !callbacks
                .iter()
                .any(|callback: &SourceCallbackRef| callback.id == callback_id.as_str())
            {
                callbacks.push(SourceCallbackRef {
                    id: callback_id.as_str().into(),
                    slot: entity.callback_slot,
                    kind,
                    source: entity.callback_source.clone(),
                    group: entity
                        .callback_group
                        .as_ref()
                        .map(|group| group.as_str().into()),
                });
            }
            if entity.kind == EntityKind::ActionServer {
                if let Some(cancel_id) = entity.action_cancel_callback_id.as_ref()
                    && !callbacks
                        .iter()
                        .any(|callback: &SourceCallbackRef| callback.id == cancel_id.as_str())
                {
                    callbacks.push(SourceCallbackRef {
                        id: cancel_id.as_str().into(),
                        slot: entity.action_cancel_callback_slot,
                        kind: "action_cancel",
                        source: entity.action_cancel_source.clone(),
                        group: entity
                            .callback_group
                            .as_ref()
                            .map(|group| group.as_str().into()),
                    });
                }
                if let Some(accepted_id) = entity.action_accepted_callback_id.as_ref()
                    && !callbacks
                        .iter()
                        .any(|callback: &SourceCallbackRef| callback.id == accepted_id.as_str())
                {
                    callbacks.push(SourceCallbackRef {
                        id: accepted_id.as_str().into(),
                        slot: entity.action_accepted_callback_slot,
                        kind: "action_accepted",
                        source: entity.action_accepted_source.clone(),
                        group: entity
                            .callback_group
                            .as_ref()
                            .map(|group| group.as_str().into()),
                    });
                }
            }
        }
        callbacks
    }
}

#[cfg(feature = "alloc")]
struct SourceCallbackRef {
    id: StdString,
    slot: Option<CallbackSlot>,
    kind: &'static str,
    source: SourceLocationMetadata,
    group: Option<StdString>,
}

pub(crate) fn entity_callback_ids(entity: &EntityMetadata) -> [Option<&MetadataString>; 3] {
    [
        entity.callback_id.as_ref(),
        entity.action_cancel_callback_id.as_ref(),
        entity.action_accepted_callback_id.as_ref(),
    ]
}

/// Inputs for [`entity_metadata`]. Collapses the seven positional
/// arguments — three of them adjacent `&str` (`source_name` /
/// `type_name` / `type_hash`) that are trivially transposable at a
/// call site — into one named-field struct.
/// `pub` alongside [`MetadataRecorder::push_entity`]: metadata-mode
/// adapters for other languages build entities through this ONE constructor so
/// the defaults (and therefore the recorded shape) cannot diverge per language.
pub struct EntityMetadataSpec<'a> {
    pub id: EntityId<'a>,
    pub node_id: NodeId<'a>,
    pub kind: EntityKind,
    pub source_name: &'a str,
    pub type_name: &'static str,
    pub type_hash: &'static str,
    pub qos: QoSProfile,
}

/// Build an [`EntityMetadata`] from its identifying fields, defaulting the
/// rest. See [`EntityMetadataSpec`] for why this is public.
pub fn entity_metadata(spec: EntityMetadataSpec<'_>) -> Result<EntityMetadata, NodeMetadataError> {
    let EntityMetadataSpec {
        id,
        node_id,
        kind,
        source_name,
        type_name,
        type_hash,
        qos,
    } = spec;
    Ok(EntityMetadata {
        slot: None,
        id: copy_str(id.as_str())?,
        node_slot: None,
        node_id: copy_str(node_id.as_str())?,
        kind,
        source_name: copy_str(source_name)?,
        source_name_kind: SourceNameKind::from_source_name(source_name),
        type_name,
        type_hash,
        action_hashes: None,
        action_default_response: None,
        qos,
        callback_slot: None,
        callback_id: None,
        callback_source: SourceLocationMetadata::empty(),
        callback_group: None,
        action_cancel_callback_slot: None,
        action_cancel_callback_id: None,
        action_cancel_source: SourceLocationMetadata::empty(),
        action_accepted_callback_slot: None,
        action_accepted_callback_id: None,
        action_accepted_source: SourceLocationMetadata::empty(),
        period_ms: None,
        period_us: None,
        timer_clock: TimerClockSource::Steady,
        timer_autostart: true,
        timer_kind: TimerKind::Wall,
        parameter_type: None,
        parameter_default: None,
        parameter_read_only: false,
        parameter_read: false,
        safety: false,
        message_info: false,
        // phase-457 W3 -- "nobody observed this". Set later, and only for a
        // subscription, by `metadata_mode::record_subscription_registration`.
        in_place_capable: None,
        buffered_row: None,
        // GitHub #6693 -- "nobody observed this", like `in_place_capable`.
        registered_group: None,
        rx_bound: None,
        runtime_created: false,
        source: SourceLocationMetadata::empty(),
    })
}

// GitHub #7731 (schema v16).
/// An endpoint row's `source`: where the code created it, as a callback row
/// and a parameter already carry theirs. Written only when known, so an
/// absent key is "nobody recorded where", never a location; a reader of an
/// older sidecar sees the same absence.
#[cfg(feature = "alloc")]
fn write_endpoint_source(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    if entity.source.artifact.is_empty() && entity.source.line.is_none() {
        return Ok(());
    }
    out.write_char(',')?;
    write_source_location(out, &entity.source)
}

#[cfg(feature = "alloc")]
fn write_publisher_json(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    write!(out, "\"unresolved_topic\":")?;
    write_source_name(out, entity.source_name.as_str(), entity.source_name_kind)?;
    out.write_char(',')?;
    write_interface(out, entity.type_name, "message")?;
    out.write_char(',')?;
    write_qos(out, entity.qos)?;
    write_endpoint_source(out, entity)?;
    write_creator(out, entity)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_subscriber_json(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    write!(out, "\"unresolved_topic\":")?;
    write_source_name(out, entity.source_name.as_str(), entity.source_name_kind)?;
    out.write_char(',')?;
    write_interface(out, entity.type_name, "message")?;
    out.write_char(',')?;
    write_qos(out, entity.qos)?;
    out.write_char(',')?;
    write_json_field(
        out,
        "callback",
        entity
            .callback_id
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or(""),
    )?;
    if let Some(callback_slot) = entity.callback_slot {
        write!(out, ",\"callback_slot\":{}", callback_slot.index())?;
    }
    // phase-457 W3 (schema v3) -- the CALL SITE's half of this subscription's
    // registration path, when something observed it. Written only when known:
    // an absent key is "nobody observed this", which every consumer must read
    // as a refusal rather than as `false` (see `in_place_capable`).
    if let Some(in_place) = entity.in_place_capable {
        write!(out, ",\"in_place\":{in_place}")?;
    }
    // Issue 1648 (schema v4) -- the buffered row the same registration
    // claimed; absent exactly when `in_place` is.
    if let Some(row) = entity.buffered_row {
        write!(out, ",\"buffered\":\"{}\"", row.as_str())?;
    }
    write_registered_group(out, entity)?;
    write_endpoint_source(out, entity)?;
    write_creator(out, entity)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_timer_json(out: &mut impl core::fmt::Write, entity: &EntityMetadata) -> core::fmt::Result {
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    // phase-463 W1 (schema v2) -- the row's kind. A guard condition is a row
    // of this array (one callback slot, like a timer) whose period is
    // meaningless; the kind is what tells a reader so.
    write_json_field(out, "kind", timer_kind_json(entity.timer_kind))?;
    out.write_char(',')?;
    write!(out, "\"period_ms\":{},", entity.period_ms.unwrap_or(0))?;
    write!(out, "\"period_us\":{},", entity.period_us.unwrap_or(0))?;
    write_json_field(
        out,
        "callback",
        entity
            .callback_id
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or(""),
    )?;
    if let Some(callback_slot) = entity.callback_slot {
        write!(out, ",\"callback_slot\":{}", callback_slot.index())?;
    }
    write_registered_group(out, entity)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_service_json(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    write!(out, "\"unresolved_name\":")?;
    write_source_name(out, entity.source_name.as_str(), entity.source_name_kind)?;
    out.write_char(',')?;
    write_interface(out, entity.type_name, "service")?;
    out.write_char(',')?;
    // phase-463 W1 (schema v2) -- every endpoint kind carries its QoS.
    write_qos(out, entity.qos)?;
    out.write_char(',')?;
    write_json_field(
        out,
        "callback",
        entity
            .callback_id
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or(""),
    )?;
    if let Some(callback_slot) = entity.callback_slot {
        write!(out, ",\"callback_slot\":{}", callback_slot.index())?;
    }
    write_endpoint_source(out, entity)?;
    write_creator(out, entity)?;
    write!(out, "}}")
}

/// issue 0900 — a client entity: identity, name and interface, no callbacks.
///
/// Deliberately ONE writer for both `ActionClient` and `ServiceClient`. They
/// differ only in the interface KIND word, and the server-side pair is already
/// two near-identical functions; a third and fourth would be the second
/// spelling this repo keeps paying for.
#[cfg(feature = "alloc")]
fn write_client_json(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    let interface_kind = if entity.kind == EntityKind::ActionClient {
        "action"
    } else {
        "service"
    };
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    write!(out, "\"unresolved_name\":")?;
    write_source_name(out, entity.source_name.as_str(), entity.source_name_kind)?;
    out.write_char(',')?;
    write_interface(out, entity.type_name, interface_kind)?;
    out.write_char(',')?;
    // phase-463 W1 (schema v2) -- every endpoint kind carries its QoS.
    write_qos(out, entity.qos)?;
    // GitHub #7437 (schema v15) -- a service client declared with a reply
    // callback names it. Such a client holds a request buffer in the executor
    // arena, so the census counts these apart from the clients that only
    // call. Absent for a client with none, and for every action client.
    if entity.kind == EntityKind::ServiceClient {
        if let Some(reply) = entity.callback_id.as_ref() {
            out.write_char(',')?;
            write_json_field(out, "reply_callback", reply.as_str())?;
        }
    }
    write_endpoint_source(out, entity)?;
    write_creator(out, entity)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_action_json(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    let goal_callback = entity
        .callback_id
        .as_ref()
        .map(|id| id.as_str())
        .unwrap_or("");
    let cancel_callback = entity
        .action_cancel_callback_id
        .as_ref()
        .map(|id| id.as_str())
        .unwrap_or(goal_callback);
    let accepted_callback = entity
        .action_accepted_callback_id
        .as_ref()
        .map(|id| id.as_str())
        .unwrap_or(goal_callback);
    write!(out, "{{")?;
    write_json_field(out, "id", entity.id.as_str())?;
    out.write_char(',')?;
    if let Some(slot) = entity.slot {
        write!(out, "\"declaration_slot\":{},", slot.index())?;
    }
    write!(out, "\"unresolved_name\":")?;
    write_source_name(out, entity.source_name.as_str(), entity.source_name_kind)?;
    out.write_char(',')?;
    write_interface(out, entity.type_name, "action")?;
    out.write_char(',')?;
    // phase-463 W1 (schema v2) -- every endpoint kind carries its QoS.
    write_qos(out, entity.qos)?;
    out.write_char(',')?;
    write_json_field(out, "goal_callback", goal_callback)?;
    if let Some(callback_slot) = entity.callback_slot {
        write!(out, ",\"goal_callback_slot\":{}", callback_slot.index())?;
    }
    out.write_char(',')?;
    write_json_field(out, "cancel_callback", cancel_callback)?;
    if let Some(callback_slot) = entity.action_cancel_callback_slot {
        write!(out, ",\"cancel_callback_slot\":{}", callback_slot.index())?;
    }
    out.write_char(',')?;
    write_json_field(out, "accepted_callback", accepted_callback)?;
    if let Some(callback_slot) = entity.action_accepted_callback_slot {
        write!(out, ",\"accepted_callback_slot\":{}", callback_slot.index())?;
    }
    write_endpoint_source(out, entity)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_source_name(
    out: &mut impl core::fmt::Write,
    value: &str,
    kind: SourceNameKind,
) -> core::fmt::Result {
    write!(out, "{{")?;
    write_json_field(out, "value", value)?;
    out.write_char(',')?;
    write_json_field(out, "kind", source_name_kind_json(kind))?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_interface(
    out: &mut impl core::fmt::Write,
    type_name: &str,
    fallback_kind: &'static str,
) -> core::fmt::Result {
    let interface = parse_interface(type_name, fallback_kind);
    write!(out, "\"interface\":{{")?;
    write_json_field(out, "package", &interface.package)?;
    out.write_char(',')?;
    write_json_field(out, "name", &interface.name)?;
    out.write_char(',')?;
    write_json_field(out, "kind", interface.kind)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_qos(out: &mut impl core::fmt::Write, qos: QoSProfile) -> core::fmt::Result {
    write!(out, "\"qos\":{{")?;
    write_json_field(out, "reliability", reliability_json(qos.reliability))?;
    out.write_char(',')?;
    write_json_field(out, "durability", durability_json(qos.durability))?;
    out.write_char(',')?;
    write_json_field(out, "history", history_json(qos.history))?;
    out.write_char(',')?;
    write!(out, "\"depth\":{},", qos.depth)?;
    write_optional_ms(out, "deadline_ms", qos.deadline_ms)?;
    out.write_char(',')?;
    write_optional_ms(out, "lifespan_ms", qos.lifespan_ms)?;
    out.write_char(',')?;
    write_json_field(out, "liveliness", liveliness_json(qos.liveliness_kind))?;
    out.write_char(',')?;
    write_optional_ms(out, "liveliness_lease_duration_ms", qos.liveliness_lease_ms)?;
    write!(out, ",\"extensions\":{{}}}}")
}

#[cfg(feature = "alloc")]
fn write_source_location(
    out: &mut impl core::fmt::Write,
    source: &SourceLocationMetadata,
) -> core::fmt::Result {
    write!(out, "\"source\":{{")?;
    write_json_field(out, "artifact", source.artifact.as_str())?;
    out.write_char(',')?;
    write!(out, "\"line\":")?;
    write_optional_u32(out, source.line)?;
    out.write_char(',')?;
    write!(out, "\"column\":")?;
    write_optional_u32(out, source.column)?;
    write!(out, "}}")
}

#[cfg(feature = "alloc")]
fn write_parameter_default(
    out: &mut impl core::fmt::Write,
    default: Option<&ParameterDefault>,
) -> core::fmt::Result {
    match default {
        Some(ParameterDefault::Bool(value)) => write!(out, "{}", value),
        Some(ParameterDefault::Integer(value)) => write!(out, "{}", value),
        // JSON has no literal for infinity or NaN: a bare `inf` (what `{:?}`
        // prints for `f64::INFINITY`) makes the whole sidecar unparseable.
        // A non-finite default is recorded as a string; `type` still says
        // double.
        Some(ParameterDefault::Double(value)) => {
            let text = value.as_str();
            if text.parse::<f64>().is_ok_and(f64::is_finite) {
                write!(out, "{}", text)
            } else {
                write_json_string(out, text)
            }
        }
        Some(ParameterDefault::String(value)) => write_json_string(out, value.as_str()),
        Some(ParameterDefault::BoolArray)
        | Some(ParameterDefault::IntegerArray)
        | Some(ParameterDefault::DoubleArray)
        | Some(ParameterDefault::StringArray)
        | None => write!(out, "[]"),
    }
}

/// `,"creator":"runtime"` on an endpoint the RUNTIME created for its own use
/// ([`EntityMetadata::runtime_created`]); nothing on the application's, so a
/// sidecar with no runtime endpoint is byte-identical to one written before
/// the key existed.
// GitHub #6693 (schema v12).
/// `,"registered_group":{"node":N,"group":G|null}` when the registration was
/// observed. An absent key is "nobody observed this", which every consumer
/// refuses; `"group": null` is the node's default group.
#[cfg(feature = "alloc")]
fn write_registered_group(
    out: &mut impl core::fmt::Write,
    entity: &EntityMetadata,
) -> core::fmt::Result {
    let Some(g) = &entity.registered_group else {
        return Ok(());
    };
    write!(out, ",\"registered_group\":{{")?;
    write_json_field(out, "node", g.node.as_str())?;
    match &g.group {
        Some(group) => {
            out.write_char(',')?;
            write_json_field(out, "group", group.as_str())?;
        }
        None => write!(out, ",\"group\":null")?,
    }
    out.write_char('}')
}

#[cfg(feature = "alloc")]
fn write_creator(out: &mut impl core::fmt::Write, entity: &EntityMetadata) -> core::fmt::Result {
    if entity.runtime_created {
        write!(out, ",\"creator\":\"runtime\"")?;
    }
    Ok(())
}

// GitHub #6832.
/// The executor's wake sources, schema v11's `executor.wake`:
/// `{"complete": B, "sources": [...]}`.
#[cfg(feature = "alloc")]
fn write_wake_json(out: &mut impl core::fmt::Write) -> core::fmt::Result {
    use nros_node::executor::wake_sources::{WAKE_SOURCES, WAKE_SOURCES_COMPLETE};
    out.write_char('{')?;
    write!(out, "\"complete\":{WAKE_SOURCES_COMPLETE},\"sources\":[")?;
    for (i, s) in WAKE_SOURCES.iter().enumerate() {
        if i > 0 {
            out.write_char(',')?;
        }
        write_wake_source_json(out, s)?;
    }
    out.write_str("]}")
}

// GitHub #6832.
/// One wake source of [`write_wake_json`]. `period_us` and `per_row` are
/// absent when none: the reader's own spelling of "none".
#[cfg(feature = "alloc")]
fn write_wake_source_json(
    out: &mut impl core::fmt::Write,
    s: &nros_node::executor::wake_sources::WakeSource,
) -> core::fmt::Result {
    use nros_node::executor::wake_sources::{WakeKind, WakeOn, WakePerRow};
    out.write_char('{')?;
    write_json_field(out, "name", s.name)?;
    out.write_char(',')?;
    let on = match s.on {
        WakeOn::Boot => "boot",
        WakeOn::Every => "every",
    };
    write_json_field(out, "on", on)?;
    out.write_char(',')?;
    let effect = match s.kind {
        WakeKind::Turn => "turn",
        WakeKind::Link => "link",
        WakeKind::SessionDeadline => "session_deadline",
    };
    write_json_field(out, "effect", effect)?;
    if let Some(p) = s.period_us {
        write!(out, ",\"period_us\":{p}")?;
    }
    let per_row = match s.per_row {
        Some(WakePerRow::MonitorWindow) => Some("monitor_window"),
        Some(WakePerRow::RouteDeadline) => Some("route_deadline"),
        None => None,
    };
    if let Some(per_row) = per_row {
        out.write_char(',')?;
        write_json_field(out, "per_row", per_row)?;
    }
    out.write_char(',')?;
    write_json_field(out, "call_site", s.call_site)?;
    out.write_char('}')
}

#[cfg(feature = "alloc")]
fn write_json_field(out: &mut impl core::fmt::Write, name: &str, value: &str) -> core::fmt::Result {
    write_json_string(out, name)?;
    out.write_char(':')?;
    write_json_string(out, value)
}

#[cfg(feature = "alloc")]
fn write_json_opt_field(
    out: &mut impl core::fmt::Write,
    name: &str,
    value: Option<&str>,
) -> core::fmt::Result {
    write_json_string(out, name)?;
    out.write_char(':')?;
    if let Some(value) = value {
        write_json_string(out, value)
    } else {
        write!(out, "null")
    }
}

#[cfg(feature = "alloc")]
fn write_json_string(out: &mut impl core::fmt::Write, value: &str) -> core::fmt::Result {
    out.write_char('"')?;
    for ch in value.chars() {
        match ch {
            '"' => write!(out, "\\\"")?,
            '\\' => write!(out, "\\\\")?,
            '\n' => write!(out, "\\n")?,
            '\r' => write!(out, "\\r")?,
            '\t' => write!(out, "\\t")?,
            ch if ch.is_control() => write!(out, "\\u{:04x}", ch as u32)?,
            ch => out.write_char(ch)?,
        }
    }
    out.write_char('"')
}

#[cfg(feature = "alloc")]
fn write_optional_ms(out: &mut impl core::fmt::Write, name: &str, value: u32) -> core::fmt::Result {
    write_json_string(out, name)?;
    out.write_char(':')?;
    if value == 0 {
        write!(out, "null")
    } else {
        write!(out, "{}", value)
    }
}

#[cfg(feature = "alloc")]
fn write_optional_u32(out: &mut impl core::fmt::Write, value: Option<u32>) -> core::fmt::Result {
    if let Some(value) = value {
        write!(out, "{}", value)
    } else {
        write!(out, "null")
    }
}

#[cfg(feature = "alloc")]
fn source_name_kind_json(kind: SourceNameKind) -> &'static str {
    match kind {
        SourceNameKind::Absolute => "absolute",
        SourceNameKind::Relative => "relative",
        SourceNameKind::Private => "private",
    }
}

#[cfg(feature = "alloc")]
fn timer_kind_json(kind: TimerKind) -> &'static str {
    match kind {
        TimerKind::Wall => "wall",
        TimerKind::Clock => "clock",
        TimerKind::Oneshot => "oneshot",
        TimerKind::InGroup => "in_group",
        TimerKind::GuardCondition => "guard_condition",
        TimerKind::Device => "device",
    }
}

/// phase-463 W1 -- the `type` word on a parameter row. The spellings are the
/// orchestration IR's (`nros-cli-core/src/orchestration/source_metadata.rs`,
/// `SourceParameterType`), snake_case.
#[cfg(feature = "alloc")]
fn parameter_type_json(value: ParameterType) -> &'static str {
    match value {
        ParameterType::NotSet => "not_set",
        ParameterType::Bool => "bool",
        ParameterType::Integer => "integer",
        ParameterType::Double => "double",
        ParameterType::String => "string",
        ParameterType::ByteArray => "byte_array",
        ParameterType::BoolArray => "bool_array",
        ParameterType::IntegerArray => "integer_array",
        ParameterType::DoubleArray => "double_array",
        ParameterType::StringArray => "string_array",
    }
}

#[cfg(feature = "alloc")]
fn effect_json_kind(kind: CallbackEffectKind) -> &'static str {
    match kind {
        CallbackEffectKind::Publishes => "publishes",
        CallbackEffectKind::Reads => "reads_parameter",
        CallbackEffectKind::Writes => "writes_parameter",
    }
}

// issue 0829 — `"system_default"` is the spelling `liveliness_json` below
// already uses for the same sentinel, and the one the orchestration IR emits
// for an unstated policy (`nros-cli-core/src/orchestration/schema.rs:58-88`,
// `planner.rs:1657-1671`). The metadata reports what the node REQUESTED, so a
// sentinel must survive to the JSON: printing the resolved value here would
// claim the node asked for something it left to the backend.
#[cfg(feature = "alloc")]
fn reliability_json(value: QoSReliabilityPolicy) -> &'static str {
    match value {
        QoSReliabilityPolicy::SystemDefault => "system_default",
        QoSReliabilityPolicy::Reliable => "reliable",
        QoSReliabilityPolicy::BestEffort => "best_effort",
        // issue 1437 — a read-back sentinel, which this function's INPUT can
        // never be: the metadata reports what a node REQUESTED and
        // `validate_against` refuses `UNKNOWN` as a request. Spelled out
        // rather than `_` so a new policy value is a decision here.
        QoSReliabilityPolicy::Unknown => "unknown",
        // issue 1973 — a REQUEST, so it is exactly what this reports: the
        // node asked for the graph to decide, and the decision happens at
        // creation on the target, not here. Upstream's own spelling.
        QoSReliabilityPolicy::BestAvailable => "best_available",
    }
}

#[cfg(feature = "alloc")]
fn durability_json(value: QoSDurabilityPolicy) -> &'static str {
    match value {
        QoSDurabilityPolicy::SystemDefault => "system_default",
        QoSDurabilityPolicy::Volatile => "volatile",
        QoSDurabilityPolicy::TransientLocal => "transient_local",
        // See `reliability_json`.
        QoSDurabilityPolicy::Unknown => "unknown",
        QoSDurabilityPolicy::BestAvailable => "best_available",
    }
}

#[cfg(feature = "alloc")]
fn history_json(value: QoSHistoryPolicy) -> &'static str {
    match value {
        QoSHistoryPolicy::SystemDefault => "system_default",
        QoSHistoryPolicy::KeepLast => "keep_last",
        QoSHistoryPolicy::KeepAll => "keep_all",
        // See `reliability_json`.
        QoSHistoryPolicy::Unknown => "unknown",
    }
}

#[cfg(feature = "alloc")]
fn liveliness_json(value: QoSLivelinessPolicy) -> &'static str {
    match value {
        QoSLivelinessPolicy::None => "system_default",
        QoSLivelinessPolicy::Automatic => "automatic",
        QoSLivelinessPolicy::ManualByTopic => "manual_by_topic",
        QoSLivelinessPolicy::ManualByNode => "manual_by_node",
        // See `reliability_json`.
        QoSLivelinessPolicy::Unknown => "unknown",
        QoSLivelinessPolicy::BestAvailable => "best_available",
    }
}

#[cfg(feature = "alloc")]
struct ParsedInterface {
    package: StdString,
    name: StdString,
    kind: &'static str,
}

#[cfg(feature = "alloc")]
fn parse_interface(type_name: &str, fallback_kind: &'static str) -> ParsedInterface {
    let parts: StdVec<&str> = type_name.split("::").collect();
    if parts.len() >= 4 {
        let package = parts[0].into();
        let kind = match parts[1] {
            "msg" => "message",
            "srv" => "service",
            "action" => "action",
            _ => fallback_kind,
        };
        let mut type_leaf = parts[3].trim_end_matches('_');
        if type_leaf.is_empty() {
            type_leaf = parts.last().copied().unwrap_or("");
        }
        return ParsedInterface {
            package,
            name: format!("{}/{}", parts[1], type_leaf),
            kind,
        };
    }

    ParsedInterface {
        package: StdString::new(),
        name: type_name.into(),
        kind: fallback_kind,
    }
}

#[cfg(test)]
mod tests {
    // Issue 2964.
    /// The declaration watch has three states, as descriptor prose does: not
    /// watched (no key), watched whole (`true`), and watched but broken
    /// (`false`). A broken watch stays broken, and an unwatched recorder
    /// ignores a break, so it never claims a watch it did not arm.
    #[cfg(feature = "alloc")]
    #[test]
    fn the_declaration_watch_is_stated_only_when_armed_and_stays_broken() {
        let export = super::SourceMetadataExport::new("p", "c");
        let mut r: super::MetadataRecorder = super::MetadataRecorder::new();
        r.break_parameter_declarations();
        assert_eq!(r.parameter_declarations_watched(), None);
        let json = r.to_source_metadata_json(&export).unwrap();
        assert!(!json.contains("parameter_declarations_watched"), "{json}");

        r.arm_parameter_declarations();
        let json = r.to_source_metadata_json(&export).unwrap();
        assert!(
            json.contains("\"parameter_declarations_watched\":true,"),
            "{json}"
        );

        r.break_parameter_declarations();
        r.arm_parameter_declarations();
        assert_eq!(r.parameter_declarations_watched(), Some(false));
        let json = r.to_source_metadata_json(&export).unwrap();
        assert!(
            json.contains("\"parameter_declarations_watched\":false,"),
            "{json}"
        );
    }

    /// Issue 0699 — a source path longer than the buffer must RECORD, not fail.
    ///
    /// `nros sync` died with `Metadata(NameTooLong)` purely because the user's
    /// workspace sat ~100 chars deep: rustc emits `Location::file()` absolute
    /// for a path dependency, so this field's length is set by where the user
    /// keeps their files. The tail is what the CLI keeps anyway.
    #[test]
    fn a_path_longer_than_the_buffer_keeps_its_tail() {
        // A literal, not `format!`: this crate is `no_std` and the test cfg has
        // no allocator — the same constraint the buffer itself exists under.
        let deep = concat!(
            "/deep/nested/nested/nested/nested/nested/nested/nested/nested/",
            "nested/nested/nested/nested/nested/nested/nested/nested/nested/",
            "ws/build/nros-metadata/metadata-probe/listener/src/lib.rs"
        );
        assert!(deep.len() > super::METADATA_STRING_CAPACITY);

        let got = super::copy_str_keep_tail(deep).expect("must not error on depth");
        assert!(got.len() <= super::METADATA_STRING_CAPACITY);
        assert!(
            got.ends_with("src/lib.rs"),
            "the informative tail must survive, got {got:?}"
        );
        assert!(got.starts_with('…'), "a cut must be visible, got {got:?}");

        // A path that fits is untouched — no marker, no loss.
        let short = "src/lib.rs";
        assert_eq!(super::copy_str_keep_tail(short).unwrap().as_str(), short);
    }

    use super::*;
    use crate::qos;

    /// A non-finite double default (an "unbounded" timeout declared as
    /// `std::numeric_limits<double>::infinity()`) must still produce valid
    /// JSON; a finite one stays a JSON number.
    #[cfg(feature = "alloc")]
    #[test]
    fn a_non_finite_double_default_is_valid_json() {
        let mut out = StdString::new();
        for (value, want) in [
            (f64::INFINITY, "\"inf\""),
            (f64::NEG_INFINITY, "\"-inf\""),
            (f64::NAN, "\"NaN\""),
            (1.5, "1.5"),
        ] {
            out.clear();
            let default = ParameterDefault::from_value(&ParameterValue::Double(value)).unwrap();
            write_parameter_default(&mut out, Some(&default)).unwrap();
            assert_eq!(out, want);
        }
    }

    #[test]
    fn source_name_kind_preserves_unresolved_names() {
        assert_eq!(
            SourceNameKind::from_source_name("/scan"),
            SourceNameKind::Absolute
        );
        assert_eq!(
            SourceNameKind::from_source_name("~/scan"),
            SourceNameKind::Private
        );
        assert_eq!(
            SourceNameKind::from_source_name("scan"),
            SourceNameKind::Relative
        );
    }

    // Phase 305 W3 (issue 0255) — the expansion/remap seam as re-exported here.
    // The exhaustive rule matrix lives with the impl (`nros_node::names`);
    // these pin the metadata-level contract each `SourceNameKind` maps to.
    #[test]
    fn expand_name_covers_each_source_name_kind() {
        // Absolute: unchanged.
        assert_eq!(
            expand_name("/scan", "lidar", "/sensing").unwrap().as_str(),
            "/scan"
        );
        // Private: node-FQN prefixed; ns=/ collapses.
        assert_eq!(
            expand_name("~/scan", "lidar", "/sensing").unwrap().as_str(),
            "/sensing/lidar/scan"
        );
        assert_eq!(
            expand_name("~/scan", "lidar", "/").unwrap().as_str(),
            "/lidar/scan"
        );
        // Relative: namespace prefixed; ns=/ collapses.
        assert_eq!(
            expand_name("scan", "lidar", "/sensing").unwrap().as_str(),
            "/sensing/scan"
        );
        assert_eq!(expand_name("scan", "lidar", "/").unwrap().as_str(), "/scan");
    }

    #[test]
    fn resolve_name_substitutes_first_matching_rule() {
        let remaps = [
            ("~/scan", "/points_raw"),
            ("/sensing/lidar/scan", "/ignored"),
        ];
        assert_eq!(
            resolve_name("~/scan", "lidar", "/sensing", remaps)
                .unwrap()
                .as_str(),
            "/points_raw"
        );
        // No match → the expansion stands.
        assert_eq!(
            resolve_name("other", "lidar", "/sensing", [("/x", "/y")])
                .unwrap()
                .as_str(),
            "/sensing/other"
        );
    }

    #[test]
    fn recorder_rejects_duplicate_stable_ids() {
        let mut recorder = MetadataRecorder::<1, 2, 1>::new();
        recorder
            .push_node(NodeId::new("node"), "talker", "/", 0)
            .unwrap();

        let first = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("pub"),
            node_id: NodeId::new("node"),
            kind: EntityKind::Publisher,
            source_name: "chatter",
            type_name: "std_msgs::msg::dds_::String_",
            type_hash: "hash",
            qos: qos::DEFAULT,
        })
        .unwrap();
        recorder.push_entity(first.clone()).unwrap();

        assert_eq!(
            recorder.push_entity(first),
            Err(NodeMetadataError::DuplicateId)
        );
    }

    #[test]
    fn recorder_rejects_duplicate_nodes_and_unknown_node_entities() {
        let mut recorder = MetadataRecorder::<1, 1, 1>::new();
        recorder
            .push_node(NodeId::new("node"), "talker", "/", 0)
            .unwrap();

        assert_eq!(
            recorder.push_node(NodeId::new("node"), "other", "/", 0),
            Err(NodeMetadataError::DuplicateId)
        );

        let entity = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("pub"),
            node_id: NodeId::new("missing_node"),
            kind: EntityKind::Publisher,
            source_name: "chatter",
            type_name: "std_msgs::msg::dds_::String_",
            type_hash: "hash",
            qos: qos::DEFAULT,
        })
        .unwrap();

        assert_eq!(
            recorder.push_entity(entity),
            Err(NodeMetadataError::UnknownNode)
        );
    }

    #[test]
    fn recorder_assigns_slots_and_source_default_names_by_declaration_order() {
        let mut recorder = MetadataRecorder::<2, 4, 3>::new();
        recorder
            .push_node(NodeId::new("node_alpha"), "talker", "/", 0)
            .unwrap();
        recorder
            .push_node(NodeId::new("node_beta"), "listener", "/demo", 42)
            .unwrap();

        assert_eq!(recorder.nodes()[0].slot, NodeSlot::new(0));
        assert_eq!(recorder.nodes()[0].source_default_name.as_str(), "talker");
        assert_eq!(recorder.nodes()[1].slot, NodeSlot::new(1));
        assert_eq!(recorder.nodes()[1].source_default_name.as_str(), "listener");

        recorder
            .push_entity(
                entity_metadata(EntityMetadataSpec {
                    id: EntityId::new("pub_chatter"),
                    node_id: NodeId::new("node_alpha"),
                    kind: EntityKind::Publisher,
                    source_name: "/chatter",
                    type_name: "std_msgs::msg::dds_::String_",
                    type_hash: "hash",
                    qos: qos::DEFAULT,
                })
                .unwrap(),
            )
            .unwrap();
        let mut subscription = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("sub_chatter"),
            node_id: NodeId::new("node_beta"),
            kind: EntityKind::Subscription,
            source_name: "/chatter",
            type_name: "std_msgs::msg::dds_::String_",
            type_hash: "hash",
            qos: qos::DEFAULT,
        })
        .unwrap();
        subscription.callback_id = Some(copy_str("on_message").unwrap());
        recorder.push_entity(subscription).unwrap();
        let mut timer = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("timer_tick"),
            node_id: NodeId::new("node_alpha"),
            kind: EntityKind::Timer,
            source_name: "",
            type_name: "",
            type_hash: "",
            qos: qos::DEFAULT,
        })
        .unwrap();
        timer.callback_id = Some(copy_str("on_tick").unwrap());
        recorder.push_entity(timer).unwrap();

        assert_eq!(recorder.entities()[0].slot, Some(EntitySlot::new(0)));
        assert_eq!(recorder.entities()[0].node_slot, Some(NodeSlot::new(0)));
        assert_eq!(recorder.entities()[0].callback_slot, None);
        assert_eq!(recorder.entities()[1].slot, Some(EntitySlot::new(1)));
        assert_eq!(recorder.entities()[1].node_slot, Some(NodeSlot::new(1)));
        assert_eq!(
            recorder.entities()[1].callback_slot,
            Some(CallbackSlot::new(0))
        );
        assert_eq!(
            recorder.entities()[2].callback_slot,
            Some(CallbackSlot::new(1))
        );

        recorder
            .push_callback_effect(
                CallbackId::new("on_tick"),
                CallbackEffectKind::Publishes,
                EntityId::new("pub_chatter"),
            )
            .unwrap();
        assert_eq!(
            recorder.callback_effects()[0].callback_slot,
            Some(CallbackSlot::new(1))
        );
        assert_eq!(
            recorder.callback_effects()[0].entity_slot,
            Some(EntitySlot::new(0))
        );
    }

    #[test]
    fn recorder_assigns_distinct_callback_slots_within_one_action_entity() {
        let mut recorder = MetadataRecorder::<1, 1, 3>::new();
        recorder
            .push_node(NodeId::new("node"), "action_node", "/", 0)
            .unwrap();
        let mut action = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("act_count"),
            node_id: NodeId::new("node"),
            kind: EntityKind::ActionServer,
            source_name: "/count",
            type_name: "example_interfaces::action::dds_::Fibonacci_",
            type_hash: "hash",
            qos: qos::DEFAULT,
        })
        .unwrap();
        action.callback_id = Some(copy_str("on_goal").unwrap());
        action.action_cancel_callback_id = Some(copy_str("on_cancel").unwrap());
        action.action_accepted_callback_id = Some(copy_str("on_accepted").unwrap());

        recorder.push_entity(action).unwrap();

        assert_eq!(
            recorder.entities()[0].callback_slot,
            Some(CallbackSlot::new(0))
        );
        assert_eq!(
            recorder.entities()[0].action_cancel_callback_slot,
            Some(CallbackSlot::new(1))
        );
        assert_eq!(
            recorder.entities()[0].action_accepted_callback_slot,
            Some(CallbackSlot::new(2))
        );
    }

    #[cfg(feature = "alloc")]
    #[test]
    fn source_metadata_json_uses_agent_a_schema_shape() {
        // 7 entity slots, not 5: issue 0900 added the two CLIENT kinds to this
        // fixture. The recorder is fixed-capacity by design (`no_std`, static
        // storage), so a new entity here is a deliberate widening.
        let mut recorder = MetadataRecorder::<1, 7, 1>::new();
        recorder
            .push_node(NodeId::new("node_talker"), "talker", "/", 0)
            .unwrap();
        recorder
            .push_entity(
                entity_metadata(EntityMetadataSpec {
                    id: EntityId::new("pub_chatter"),
                    node_id: NodeId::new("node_talker"),
                    kind: EntityKind::Publisher,
                    source_name: "chatter",
                    type_name: "std_msgs::msg::dds_::String_",
                    type_hash: "hash",
                    qos: crate::qos::DEFAULT,
                })
                .unwrap(),
            )
            .unwrap();
        let mut timer = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("timer_publish"),
            node_id: NodeId::new("node_talker"),
            kind: EntityKind::Timer,
            source_name: "",
            type_name: "",
            type_hash: "",
            qos: crate::qos::DEFAULT,
        })
        .unwrap();
        timer.callback_id = Some(copy_str("cb_timer").unwrap());
        timer.callback_source = SourceLocationMetadata {
            artifact: copy_str("src/talker.rs").unwrap(),
            line: Some(42),
            column: Some(5),
        };
        timer.period_ms = Some(100);
        recorder.push_entity(timer).unwrap();
        let mut param = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("param_rate"),
            node_id: NodeId::new("node_talker"),
            kind: EntityKind::Parameter,
            source_name: "rate_hz",
            type_name: "",
            type_hash: "",
            qos: crate::qos::DEFAULT,
        })
        .unwrap();
        param.parameter_type = Some(ParameterType::Integer);
        param.parameter_default = Some(ParameterDefault::Integer(10));
        param.source = SourceLocationMetadata {
            artifact: copy_str("src/talker.rs").unwrap(),
            line: Some(25),
            column: Some(9),
        };
        recorder.push_entity(param).unwrap();
        let mut action = entity_metadata(EntityMetadataSpec {
            id: EntityId::new("act_count"),
            node_id: NodeId::new("node_talker"),
            kind: EntityKind::ActionServer,
            source_name: "~/count",
            type_name: "example_interfaces::action::dds_::Fibonacci_",
            type_hash: "hash",
            qos: crate::qos::DEFAULT,
        })
        .unwrap();
        action.callback_id = Some(copy_str("cb_count_goal").unwrap());
        action.callback_source = SourceLocationMetadata {
            artifact: copy_str("src/talker.rs").unwrap(),
            line: Some(90),
            column: Some(5),
        };
        action.action_cancel_callback_id = Some(copy_str("cb_count_cancel").unwrap());
        action.action_cancel_source = SourceLocationMetadata {
            artifact: copy_str("src/talker.rs").unwrap(),
            line: Some(96),
            column: Some(5),
        };
        action.action_accepted_callback_id = Some(copy_str("cb_count_accepted").unwrap());
        action.action_accepted_source = SourceLocationMetadata {
            artifact: copy_str("src/talker.rs").unwrap(),
            line: Some(104),
            column: Some(5),
        };
        recorder.push_entity(action).unwrap();
        recorder
            .push_callback_effect(
                CallbackId::new("cb_timer"),
                CallbackEffectKind::Publishes,
                EntityId::new("pub_chatter"),
            )
            .unwrap();

        // Issue 0900 — one of each client kind, on the node that also SERVES
        // (it owns the action server above), so this would catch a writer that
        // filtered by node rather than by kind.
        recorder
            .push_entity(
                entity_metadata(EntityMetadataSpec {
                    id: EntityId::new("client_fib"),
                    node_id: NodeId::new("node_talker"),
                    kind: EntityKind::ActionClient,
                    source_name: "/fibonacci",
                    type_name: "example_interfaces::action::dds_::Fibonacci_",
                    type_hash: "hash",
                    qos: crate::qos::DEFAULT,
                })
                .unwrap(),
            )
            .unwrap();
        recorder
            .push_entity(
                entity_metadata(EntityMetadataSpec {
                    id: EntityId::new("client_add"),
                    node_id: NodeId::new("node_talker"),
                    kind: EntityKind::ServiceClient,
                    source_name: "/add_two_ints",
                    type_name: "example_interfaces::srv::dds_::AddTwoInts_",
                    type_hash: "hash",
                    qos: crate::qos::DEFAULT,
                })
                .unwrap(),
            )
            .unwrap();

        let json = recorder
            .to_source_metadata_json(
                &SourceMetadataExport::new("demo_nodes_rs", "talker")
                    .executable("talker")
                    .exported_symbol("nros_node_talker")
                    .source_artifacts(&["src/talker.rs"]),
            )
            .unwrap();

        // READ, not restated: the schema is ADDITIVE, so the shape this asserts
        // is a claim about the CURRENT version. phase-457 W3 moved it to 3 and
        // this literal is what noticed.
        assert!(
            json.contains(&format!("\"version\":{SOURCE_METADATA_SCHEMA_VERSION}")),
            "the current schema version, got {json}"
        );
        assert!(json.contains("\"language\":\"rust\""));
        assert!(json.contains("\"unresolved_name\":{\"value\":\"talker\",\"kind\":\"relative\"}"));
        assert!(json.contains(
            "\"interface\":{\"package\":\"std_msgs\",\"name\":\"msg/String\",\"kind\":\"message\"}"
        ));
        assert!(json.contains("\"kind\":\"publishes\",\"entity\":\"pub_chatter\""));
        assert!(
            json.contains("\"source\":{\"artifact\":\"src/talker.rs\",\"line\":42,\"column\":5}")
        );
        // v2: the declared type sits between the name and the default.
        assert!(
            json.contains(
                "\"name\":\"rate_hz\",\"type\":\"integer\",\"default\":10,\"read_only\":false"
            ),
            "got {json}"
        );
        assert!(json.contains("\"goal_callback\":\"cb_count_goal\""));
        assert!(json.contains("\"cancel_callback\":\"cb_count_cancel\""));
        assert!(json.contains("\"accepted_callback\":\"cb_count_accepted\""));
        assert!(json.contains("\"kind\":\"action_cancel\""));
        assert!(json.contains("\"kind\":\"action_accepted\""));

        // Issue 0900 — the CLIENT halves must reach the JSON, not just the
        // recorder. `record_entity` always captured them and the writer dropped
        // them, so the sidecar described only what a component SERVES. The
        // executor arena is sized from the client count, so the omission cost
        // bytes on a task stack and not merely description.
        //
        // Asserted on the SERIALISED form rather than on `recorder.entities()`:
        // the defect was entirely in the writer, so a test that stops at the
        // recorder passes against the broken tree — the vacuous shape this repo
        // keeps finding.
        assert!(
            json.contains("\"action_clients\":[{"),
            "an action client must reach the sidecar, got {json}"
        );
        assert!(
            json.contains("\"service_clients\":[{"),
            "a service client must reach the sidecar, got {json}"
        );
        // Scoped to the client ARRAYS, not to the whole document. The first
        // version of these asserts searched all of `json` and passed against a
        // broken emitter: this fixture's action SERVER carries the same
        // Fibonacci interface, so "the string appears somewhere" was true
        // whatever `write_client_json` did. A test that cannot fail is the
        // shape `check-no-vacuous-tests` exists to catch.
        let action_clients = &json[json.find("\"action_clients\":").expect("array present")..];
        let action_clients = &action_clients[..action_clients.find(']').unwrap()];
        let service_clients = &json[json.find("\"service_clients\":").expect("array present")..];
        let service_clients = &service_clients[..service_clients.find(']').unwrap()];

        // The interface must be PARSED, not echoed as a Rust path. `write_
        // client_json` shares `write_interface` with the server writers, and
        // `parse_interface` only splits the 4-segment DDS-mangled form — which
        // is what `A::ACTION_NAME` actually supplies. Pinning the parsed shape
        // is what would catch a client writer that bypassed that helper.
        assert!(
            action_clients.contains(
                "\"interface\":{\"package\":\"example_interfaces\",\"name\":\"action/Fibonacci\",\"kind\":\"action\"}"
            ),
            "action client interface must be parsed, got {action_clients}"
        );
        assert!(
            service_clients.contains(
                "\"interface\":{\"package\":\"example_interfaces\",\"name\":\"srv/AddTwoInts\",\"kind\":\"service\"}"
            ),
            "service client interface must be parsed, got {service_clients}"
        );
        // The KIND word is the only thing `write_client_json` branches on, so
        // the two arrays must not agree on it.
        assert!(
            !action_clients.contains("\"kind\":\"service\"")
                && !service_clients.contains("\"kind\":\"action\""),
            "the client kind word is what distinguishes the arrays"
        );
        // A client registers no callbacks, so it must carry none of the server
        // writers' callback fields.
        assert!(
            !action_clients.contains("callback") && !service_clients.contains("callback"),
            "a client registers no callback; emitting one would misdescribe it"
        );
        assert!(json.contains("\"generator\":\"nros-metadata-rust\""));
    }

    /// RFC-0128 D2 (phase-554 W2.b) -- the sidecar states `lifecycle` for
    /// exactly the node whose code registered, in both directions: the
    /// registered node carries it, the plain one does not, and a
    /// registration naming no recorded node is refused rather than dropped.
    #[cfg(feature = "alloc")]
    #[test]
    fn only_the_node_whose_code_registered_a_machine_is_stated_managed() {
        let mut recorder = MetadataRecorder::<2, 1, 1>::new();
        recorder
            .push_node(NodeId::new("plain"), "talker", "/", 0)
            .unwrap();
        recorder
            .push_node(NodeId::new("coded"), "managed", "/demo", 0)
            .unwrap();

        // Nothing observed: no node is stated managed.
        let json = recorder
            .to_source_metadata_json(&SourceMetadataExport::new("p", "c"))
            .unwrap();
        assert!(
            !json.contains("\"lifecycle\""),
            "nothing registered, got {json}"
        );

        // The executor names the namespace as its node table holds it; the
        // join ignores leading/trailing `/` the way `managed_node_id` does.
        assert!(recorder.observe_lifecycle_registration("managed", "/demo/"));
        assert!(
            !recorder.observe_lifecycle_registration("ghost", "/"),
            "a registration naming no recorded node is refused"
        );
        assert!(
            !recorder.observe_lifecycle_registration("managed", "/"),
            "the namespace is part of the key"
        );

        let json = recorder
            .to_source_metadata_json(&SourceMetadataExport::new("p", "c"))
            .unwrap();
        assert_eq!(json.matches("\"lifecycle\":true").count(), 1, "got {json}");
        let coded = json.find("\"id\":\"coded\"").unwrap();
        let mark = json.find("\"lifecycle\":true").unwrap();
        let plain = json.find("\"id\":\"plain\"").unwrap();
        assert!(
            plain < coded && coded < mark,
            "the mark is on the coded node's row, got {json}"
        );
    }

    /// Issue 2689 -- the GOLDEN probe sidecar the CLI parses.
    ///
    /// The producer (this crate) and the reader (`nros-cli-core`'s
    /// `SourceMetadata`, `deny_unknown_fields`) share no cargo workspace, so a
    /// schema bump here was invisible to every test there: issue 2650's v6
    /// keys made every sidecar fail the CLI's parse, and so read as stale on
    /// every configure. The file is the bridge. This test writes it with the
    /// REAL serializer over a recorder holding every row kind and every
    /// optional key the writer can emit, and fails when the output differs;
    /// the CLI's `golden_probe_sidecar_round_trips_through_source_metadata`
    /// parses it strictly. A new key or a changed type on this side fails one
    /// of the two. `NROS_BLESS_PROBE_SIDECAR=1` rewrites the file; commit the
    /// result with the CLI's mirror updated in the same change.
    #[cfg(feature = "alloc")]
    #[test]
    fn the_golden_probe_sidecar_is_what_the_recorder_writes() {
        extern crate std;

        let mut recorder = MetadataRecorder::<2, 14, 2>::new();
        recorder
            .push_node(NodeId::new("node_planner"), "planner", "/demo", 0)
            .unwrap();
        recorder
            .push_node(NodeId::new("node_plain"), "plain", "/", 0)
            .unwrap();
        // v5: a node whose own code registered a lifecycle state machine.
        assert!(recorder.observe_lifecycle_registration("planner", "/demo"));

        let spec = |id: &'static str, kind, source_name, type_name| EntityMetadataSpec {
            id: EntityId::new(id),
            node_id: NodeId::new("node_planner"),
            kind,
            source_name,
            type_name,
            type_hash: "hash",
            qos: crate::qos::DEFAULT,
        };
        let at = |line| SourceLocationMetadata {
            artifact: copy_str("src/planner.cpp").unwrap(),
            line: Some(line),
            column: Some(5),
        };

        recorder
            .push_entity(
                entity_metadata(spec(
                    "pub_path",
                    EntityKind::Publisher,
                    "path",
                    "nav_msgs::msg::dds_::Path_",
                ))
                .map(|mut publisher| {
                    // v16: an endpoint row names where the code created it.
                    publisher.source = at(25);
                    publisher
                })
                .unwrap(),
            )
            .unwrap();

        // v3/v4: a subscription the executor observed registering, with its
        // `in_place` and `buffered` facts, in a named callback group.
        let mut sub = entity_metadata(spec(
            "sub_odom",
            EntityKind::Subscription,
            "/odom",
            "nav_msgs::msg::dds_::Odometry_",
        ))
        .unwrap();
        sub.callback_id = Some(copy_str("cb_odom").unwrap());
        sub.callback_source = at(30);
        sub.source = at(30);
        sub.callback_group = Some(copy_str("sensors").unwrap());
        recorder.push_entity(sub).unwrap();
        assert!(recorder.observe_subscription_registration(
            "/odom",
            "nav_msgs::msg::dds_::Odometry_",
            true,
            BufferedRow::TypedBound,
        ));
        // v12: the group the executor placed it in, named.
        assert!(recorder.observe_subscription_group(
            "/odom",
            "nav_msgs::msg::dds_::Odometry_",
            ObservedGroup {
                node: copy_str("/demo/planner").unwrap(),
                group: Some(copy_str("sensors").unwrap()),
            },
        ));

        let mut timer = entity_metadata(spec("timer_plan", EntityKind::Timer, "", "")).unwrap();
        timer.callback_id = Some(copy_str("cb_plan").unwrap());
        timer.callback_source = at(40);
        timer.period_ms = Some(33);
        timer.period_us = Some(33_333);
        recorder.push_entity(timer).unwrap();
        // v12: a timer the executor placed in its node's default group.
        assert!(recorder.observe_timer_group(
            "cb_plan",
            ObservedGroup {
                node: copy_str("/demo/planner").unwrap(),
                group: None,
            },
        ));

        // v2: a guard condition is a `timers[]` row of its own kind.
        let mut guard = entity_metadata(spec("guard_wake", EntityKind::Timer, "", "")).unwrap();
        guard.callback_id = Some(copy_str("cb_wake").unwrap());
        guard.callback_source = at(45);
        guard.timer_kind = TimerKind::GuardCondition;
        recorder.push_entity(guard).unwrap();

        let mut srv = entity_metadata(spec(
            "srv_reset",
            EntityKind::ServiceServer,
            "~/reset",
            "std_srvs::srv::dds_::Trigger_",
        ))
        .unwrap();
        srv.callback_id = Some(copy_str("cb_reset").unwrap());
        srv.callback_source = at(50);
        srv.source = at(50);
        recorder.push_entity(srv).unwrap();

        let mut action = entity_metadata(spec(
            "act_route",
            EntityKind::ActionServer,
            "route",
            "example_interfaces::action::dds_::Fibonacci_",
        ))
        .unwrap();
        action.callback_id = Some(copy_str("cb_route_goal").unwrap());
        action.callback_source = at(60);
        action.source = at(60);
        action.action_cancel_callback_id = Some(copy_str("cb_route_cancel").unwrap());
        action.action_cancel_source = at(61);
        action.action_accepted_callback_id = Some(copy_str("cb_route_accepted").unwrap());
        action.action_accepted_source = at(62);
        recorder.push_entity(action).unwrap();

        recorder
            .push_entity(
                entity_metadata(spec(
                    "client_fib",
                    EntityKind::ActionClient,
                    "/fibonacci",
                    "example_interfaces::action::dds_::Fibonacci_",
                ))
                .unwrap(),
            )
            .unwrap();
        recorder
            .push_entity(
                entity_metadata(spec(
                    "client_add",
                    EntityKind::ServiceClient,
                    "/add_two_ints",
                    "example_interfaces::srv::dds_::AddTwoInts_",
                ))
                .unwrap(),
            )
            .unwrap();
        // v15: a service client declared with a reply callback names it.
        let mut async_client = entity_metadata(spec(
            "client_sum",
            EntityKind::ServiceClient,
            "/sum",
            "example_interfaces::srv::dds_::AddTwoInts_",
        ))
        .unwrap();
        async_client.callback_id = Some(copy_str("cb_sum").unwrap());
        async_client.source = at(70);
        recorder.push_entity(async_client).unwrap();

        let mut declared =
            entity_metadata(spec("param_rate", EntityKind::Parameter, "rate_hz", "")).unwrap();
        declared.parameter_type = Some(ParameterType::Double);
        declared.parameter_default = Some(ParameterDefault::Double(copy_str("30.0").unwrap()));
        declared.parameter_read_only = true;
        declared.source = at(20);
        recorder.push_entity(declared).unwrap();

        // Issue 2589: a parameter the code READ by name, not declared.
        let mut read =
            entity_metadata(spec("param_period", EntityKind::Parameter, "period_ms", "")).unwrap();
        read.parameter_read = true;
        read.source = at(21);
        recorder.push_entity(read).unwrap();

        recorder
            .push_callback_effect(
                CallbackId::new("cb_plan"),
                CallbackEffectKind::Publishes,
                EntityId::new("pub_path"),
            )
            .unwrap();

        // v6 (issue 2650): the probe watched descriptor prose.
        recorder.arm_descriptor_text();
        recorder.observe_descriptor_text(false, 42);
        recorder.observe_descriptor_text(true, 7);
        // v7 (issue 2964): the probe watched every declaration route.
        recorder.arm_parameter_declarations();
        // v10: a census of the whole program saw its executor opened and
        // given a narrow trigger.
        recorder.arm_executor_watch(true);
        recorder.observe_executor_opened();
        recorder.observe_executor_semantics(false);
        recorder.observe_executor_trigger(false);
        // v13 (GitHub #7140): and saw a wake source registered on it.
        recorder.observe_executor_wake_source();

        // v8: endpoints the runtime created for its own use carry
        // `"creator": "runtime"`; the application's above carry nothing.
        let mut rosout = entity_metadata(spec(
            "pub_rosout",
            EntityKind::Publisher,
            "/rosout",
            "rcl_interfaces::msg::dds_::Log_",
        ))
        .unwrap();
        rosout.runtime_created = true;
        recorder.push_entity(rosout).unwrap();
        let mut get_params = entity_metadata(spec(
            "srv_get_parameters",
            EntityKind::ServiceServer,
            "/demo/planner/get_parameters",
            "rcl_interfaces::srv::dds_::GetParameters_",
        ))
        .unwrap();
        get_params.runtime_created = true;
        recorder.push_entity(get_params).unwrap();

        let json = recorder
            .to_source_metadata_json(
                &SourceMetadataExport::new("demo_planner", "planner")
                    .language("cpp")
                    .executable("planner_node")
                    .exported_symbol("nros_component_planner")
                    .source_artifacts(&["src/planner.cpp"]),
            )
            .unwrap();
        let json = std::format!("{json}\n");

        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cli/nros-cli-core/tests/fixtures/orchestration/probe_sidecar_golden.json");
        if std::env::var_os("NROS_BLESS_PROBE_SIDECAR").is_some() {
            std::fs::write(&golden, &json).unwrap();
        }
        let committed = std::fs::read_to_string(&golden).unwrap_or_else(|e| {
            panic!(
                "{}: {e} -- the golden sidecar moved; update this path",
                golden.display()
            )
        });
        assert_eq!(
            committed,
            json,
            "the recorder's output moved off the golden sidecar {}. Re-run with \
             NROS_BLESS_PROBE_SIDECAR=1, and teach the CLI's SourceMetadata \
             (packages/cli/nros-cli-core/src/orchestration/source_metadata.rs) \
             any new key in the same change (issue 2689)",
            golden.display()
        );
        // Some rows only a set field produces: their VALUES, not just keys.
        for row in [
            "\"lifecycle\":true",
            "\"in_place\":true",
            "\"buffered\":\"typed_bound\"",
            "\"kind\":\"guard_condition\"",
            "\"read\":true",
            "\"action_clients\":[{",
            "\"service_clients\":[{",
            "\"parameter_description_max_len\":42,",
            "\"parameter_constraints_max_len\":7,",
            "\"parameter_declarations_watched\":true,",
        ] {
            assert!(
                json.contains(row),
                "the golden must carry {row}, got {json}"
            );
        }

        // EVERY key the writer can emit is in the golden, derived from the
        // writer's own source text, never a hand list: a key this test's
        // recorder never sets would otherwise be absent from the golden, and
        // the CLI would never see it -- issue 2689's exact shape.
        let keys = writer_keys(include_str!("node_metadata.rs"));
        assert!(
            keys.len() >= 50,
            "the writer scan found only {} keys ({keys:?}); the writer's \
             spelling moved, so teach `writer_keys` it",
            keys.len()
        );
        let missing: std::vec::Vec<&str> = keys
            .iter()
            .map(std::string::String::as_str)
            .filter(|k| !json.contains(&std::format!("\"{k}\":")))
            .collect();
        assert!(
            missing.is_empty(),
            "writer key(s) {missing:?} are absent from the golden sidecar: set \
             them on this test's recorder and re-bless, so the CLI's strict \
             parse sees them (issue 2689)"
        );
    }

    /// Every JSON object key the sidecar writer spells, read from its source
    /// text above `mod tests` (comment lines skipped): an escaped literal
    /// `\"key\":` inside a `write!` format string, or the first string
    /// argument of a `write_*(out, "key", ...)` helper call
    /// (`write_json_field`, `write_json_opt_field`, `write_optional_ms`,
    /// `write_entity_array`, ...). Issue 2689.
    #[cfg(feature = "alloc")]
    fn writer_keys(source: &str) -> std::collections::BTreeSet<std::string::String> {
        extern crate std;
        use std::string::String;

        let writer = &source[..source
            .find("\nmod tests {")
            .expect("the tests module marker")];
        let code: String = writer
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(|l| [l, "\n"])
            .collect();
        let is_key = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        let mut keys = std::collections::BTreeSet::new();

        // `\"key\":` -- the backslash-escaped quotes of a format string.
        let mut rest = code.as_str();
        while let Some(at) = rest.find("\\\"") {
            rest = &rest[at + 2..];
            let end = rest.find(|c: char| !is_key(c)).unwrap_or(rest.len());
            if end > 0 && rest[end..].starts_with("\\\":") {
                keys.insert(String::from(&rest[..end]));
            }
        }

        // `write_<x>(out, "key"` -- whitespace (rustfmt's line breaks) allowed.
        let mut rest = code.as_str();
        while let Some(at) = rest.find("write_") {
            rest = &rest[at + "write_".len()..];
            let name_end = rest.find(|c: char| !is_key(c)).unwrap_or(rest.len());
            let args = rest[name_end..].trim_start();
            let Some(args) = args.strip_prefix('(') else {
                continue;
            };
            let Some(args) = args.trim_start().strip_prefix("out") else {
                continue;
            };
            let Some(args) = args.trim_start().strip_prefix(',') else {
                continue;
            };
            let Some(args) = args.trim_start().strip_prefix('"') else {
                continue;
            };
            let end = args.find(|c: char| !is_key(c)).unwrap_or(args.len());
            if end > 0 && args[end..].starts_with('"') {
                keys.insert(String::from(&args[..end]));
            }
        }
        keys
    }
}
