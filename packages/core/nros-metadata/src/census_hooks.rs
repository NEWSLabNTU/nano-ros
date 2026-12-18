//! The census hooks — the executor-side entities the recording RMW backend
//! cannot see, for EVERY language's node API.
//!
//! Publishers, subscriptions, services and clients reach the RMW session, so
//! `nros-rmw-metadata` records them with no help from here. **Timers and guard
//! conditions never touch the RMW** — they register directly on the executor —
//! so a backend cannot observe them at all, and they are precisely the entities
//! a SystemModel also cannot see. And the RMW's `create_publisher`
//! carries no node — by that layer the owning node is resolved away — so a
//! backend alone yields a census whose entities belong to no node.
//!
//! These close that: [`on_node_create`] opens a node and makes it current
//! (`configure()` / `register()` declares one node's entities at a time, so a
//! cursor is exact, not a guess); a timer or guard condition, a callback slot
//! the backend never sees, is reported by the executor primitive that writes
//! the slot and recorded by `on_callback_slot`;
//! [`on_param_declare`] records a parameter as the code declared it.
//!
//! # Why the hooks live HERE
//!
//! They were born in `nros-cpp`, which made the
//! census a C++-only instrument: a Rust node's `create_node` / timers /
//! parameters never crossed them, and a C node that opens its own node through
//! `nros-c` reached the recording backend with no node attribution and its
//! timers not at all. `nros` is the crate every language's node API sits on —
//! `nros-c` and `nros-cpp` both depend on it, and a Rust node's `register()`
//! runs through its `node_runtime` — so ONE hook layer here serves all three.
//! A copy per API crate would be the second spelling this repository keeps
//! paying for.
//!
//! # Cost
//!
//! The CALLS are unconditional, in every shipping path; the BODIES exist only
//! under `metadata-mode`, a host-only feature no RTOS board can reach
//! (`check-rtos-feature-set-excludes-analysis`). Without it every hook is an
//! empty `#[inline]` function and compiles to nothing.
//!
//! # Layer rule
//!
//! These are ADAPTERS. No JSON, no schema struct, no slot arithmetic — those
//! live once in [`crate::node_metadata`] and `crate::metadata_mode` (plain
//! text, not a link: that module exists only under `metadata-mode`).
//! `check-census-hooks-complete` holds both the rule and every entry point's
//! call.

/// The census executor's sizing, independent of the contract it
/// checks. ONE spelling for every hosted census funnel (`nros-cpp`'s and
/// `nros-board-linux`'s).
///
/// A native image's callback table, node table and arena are DERIVED from the
/// contract (`nros ws entity-inventory`), with no headroom on
/// purpose, and the census producer is that same image. So a contract one
/// entity short sized its own census run one slot short: setup stopped at
/// `ExecutorFull` before the recorder saw the entity that did not fit. A census
/// opens its executor at the executor's own ceilings instead: every callback slot
/// its masks can name (`nros_node::config::CALLBACK_SLOT_CAPACITY`), 64 nodes,
/// and 16 MiB of `MaybeUninit` arena
/// (address space, not resident memory). Census-only: the backing is leaked
/// from the heap of a host process that writes one file and exits, and none of
/// it exists on the RTOS road, where `metadata-mode` is not compiled.
#[cfg(all(feature = "metadata-mode", feature = "rmw-cffi"))]
pub const CENSUS_SIZING: nros_node::ExecutorSizing = {
    let d = nros_node::ExecutorSizing::DEFAULT;
    nros_node::ExecutorSizing {
        cbs: nros_node::config::CALLBACK_SLOT_CAPACITY,
        sc: d.sc,
        nodes: if d.nodes > nros_rmw::census::MAX_NODES {
            d.nodes
        } else {
            nros_rmw::census::MAX_NODES
        },
        arena: if d.arena > (16 << 20) {
            d.arena
        } else {
            16 << 20
        },
        // phase-382 W3' — the census declares nothing, so the store (if the
        // build implies one) is carved exactly as the image would carve it.
        params: d.params,
        // Issue 1971 -- the image's runtime remap table, as for `params`.
        remaps: d.remaps,
        // Issue 2845 -- whether a slot is carved is the opener's fact
        // (`open_sized` carves it; a C++ owner keeps it in its context).
        session: d.session,
    }
};

// GitHub #6518 -- every table a census reaches by node slot holds the census
// executor's nodes. A table sized by the build's node count alone ends early,
// and the census refuses every later node as unbound. See `nros_rmw::census`.
#[cfg(all(feature = "metadata-mode", feature = "rmw-cffi"))]
const _: () = assert!(
    nros_rmw_cffi::NODE_TABLE_SLOTS >= CENSUS_SIZING.nodes,
    "nros-rmw-cffi's node table is smaller than the census executor's node count"
);

/// A node was created — make it current so subsequent entities attribute to
/// it.
///
/// Re-opening a node of the same name makes it current again rather than
/// failing: a sched-task Rust entry runs a component's `register()` once per sched task
/// executor, and each sched task's run creates the same node.
/// `true` iff the hook bodies exist (`metadata-mode`).
///
/// An empty `#[inline]` body costs nothing, but its ARGUMENTS still do: a
/// namespace read back from the executor, a `from_utf8` over the node name.
/// LLVM keeps those, because it cannot prove a lookup or a validation loop is
/// free of effects -- measured: 48 bytes of `rclc_node_init_ex` in every
/// NuttX C image with the hook "off". A call site whose arguments do work
/// computes them under `if ACTIVE`, a constant, so the whole block folds away
/// and the call is still there for `check-census-hooks-complete` to see.
pub const ACTIVE: bool = cfg!(any(feature = "metadata-mode", feature = "profile-mode"));

/// phase-463 W7 — the host profile is fed through THESE hooks too, so its rows
/// carry the census's node and the census's ids and the two files join one to
/// one. `profile-mode` exists only with an RMW seam (`nros-node`'s executor).
#[cfg(all(feature = "profile-mode", feature = "rmw-cffi"))]
use nros_node::executor::profile;

/// The name the recording backend (`nros-rmw-metadata`) registers under, and
/// the `$NROS_RMW` value every census funnel selects it with — `nros-cpp`'s,
/// `nros-c`'s and `nros-board-linux`'s. One spelling, because
/// [`recording_run`] keys on it.
pub const RECORDER_RMW: &str = "metadata";

/// Is THIS process a census run, i.e. is the recording backend
/// the RMW it selected?
///
/// A census run constructs components, writes what the recorder saw and exits
/// where a boot would spin, so anything the RUNTIME creates for itself rather
/// than for a component has no business there. The `/diagnostics` reporter is
/// the case that forced the question: it is created before the first node, so
/// the recorder had no node to attribute it to, refused it, and a C/C++ entry's
/// monitor install turned that refusal into a failed setup — the census of every
/// contracted C++ entry recorded nothing. It is runtime infrastructure the
/// inventory already counts (`EntityInventory::contract_reporters`), and a run
/// that never spins can never publish a violation through it.
///
/// Keyed on the selector because that is how every census funnel picks the
/// recorder (they set `$NROS_RMW` to [`RECORDER_RMW`] before the executor
/// opens), so the answer is the same on every road. `false` in any build
/// without `metadata-mode` (no recorder is linked, so no run can be one) or
/// without `env` (no census funnel exists there).
#[inline]
pub fn recording_run() -> bool {
    #[cfg(all(feature = "metadata-mode", feature = "env"))]
    {
        nros_env::get(&nros_env::NROS_RMW).is_some_and(|s| s == RECORDER_RMW)
    }
    #[cfg(not(all(feature = "metadata-mode", feature = "env")))]
    {
        false
    }
}

#[inline]
pub fn on_node_create(_name: &str, _namespace: &str, _domain_id: u32) {
    #[cfg(all(feature = "profile-mode", feature = "rmw-cffi"))]
    profile::set_current_node(&node_fqn(_name, _namespace));
    #[cfg(feature = "metadata-mode")]
    {
        // A refused begin would silently drop every entity after it, so say so
        // rather than produce a census that under-counts. The recorder grows
        // under `alloc` (issue 2166) and a repeated node is re-opened (issue
        // 1419), so the one refusal left is a name over METADATA_STRING_CAPACITY.
        if !crate::metadata_mode::begin_node(_name, _namespace, _domain_id) {
            panic!(
                "nros metadata-mode: recorder rejected node `{_name}` (namespace \
                 `{_namespace}`): a recorded name is at most {} bytes",
                crate::node_metadata::METADATA_STRING_CAPACITY
            );
        }
    }
}

/// A timer or guard condition took a callback slot: one `timers[]` row.
///
/// Not called by any node API (#5778). The two `nros-node` executor primitives
/// that write a timer or guard-condition slot report it through
/// `registration_observer::observe_callback_slot`, and
/// [`metadata_mode::listen_for_registrations`](crate::metadata_mode::listen_for_registrations)
/// routes that report here, so the C, C++, declarative and imperative Rust
/// routes, and a Rust caller of the public `Executor::register_*` forms, are
/// counted once, in one place.
///
/// Timers carry no name at the C and C++ ABIs (they are bound by function
/// identity), so the row id is synthetic: `timer<seq>` / `guard<seq>`, from the
/// executor's slot sequence, which the host profile labels its row with too.
/// A guard condition is `TimerKind::GuardCondition`, so the census does not
/// read it as a timer of period 0.
#[cfg(feature = "metadata-mode")]
pub(crate) fn on_callback_slot(
    kind: crate::node_metadata::TimerKind,
    seq: usize,
    period_ms: Option<u64>,
) {
    let prefix = if matches!(kind, crate::node_metadata::TimerKind::GuardCondition) {
        "guard"
    } else {
        "timer"
    };
    record(
        crate::node_metadata::EntityKind::Timer,
        kind,
        &alloc::format!("{prefix}{seq}"),
        period_ms,
    );
}

/// A device event source was registered on the executor. One callback slot,
/// as a guard condition.
///
/// Recorded as `TimerKind::Device`: a `timers[]` row (which every sizing
/// consumer counts as one slot) with `kind: "device"`, so a census does not
/// read it as a timer of period 0. Called by the C layer-1 registration, which
/// the companion package's C and C++ routes reach; a Rust route registering on
/// the executor directly calls it itself.
#[inline]
pub fn on_device_create() {
    #[cfg(any(
        feature = "metadata-mode",
        all(feature = "profile-mode", feature = "rmw-cffi")
    ))]
    {
        let id = synthetic_id("device");
        #[cfg(feature = "metadata-mode")]
        record(
            crate::node_metadata::EntityKind::Timer,
            crate::node_metadata::TimerKind::Device,
            &id,
            None,
        );
        #[cfg(all(feature = "profile-mode", feature = "rmw-cffi"))]
        profile::label_last(&id);
    }
}

// GitHub #7001 -- Autoware's polling subscribers had no registration fact, so
// the sizing descriptor refused their `registration_path` and fell back to the
// receive-region budget.
/// A subscription created for POLLING: its owner reads it with `take()`, and
/// nothing registers it with the executor.
///
/// Its registration fact is stated here because nothing else will observe it.
/// The executor's registration funnel (`Executor::open_subscription`) is where
/// every DISPATCHED subscription reports how it receives, and a polling create
/// never reaches it. So the C and C++ polling creates report the same fact
/// themselves, once the backend has recorded the row:
///
/// - `in_place` is `false`: a take copies the sample out of the backend's slot
///   into the caller's message, so no sample is ever dispatched in place;
/// - the buffered row is `typed_bound` when the create stated a receive bound
///   for its type, and `unbounded` when it stated none and
///   the backend sized the slot from the image default.
///
/// `written_name` is the topic as the code wrote it (`~/input/x`), the key the
/// recorded row carries; `type_name` is the type the create passed.
#[inline]
pub fn on_polling_subscription(_written_name: &str, _type_name: &str, _rx_bound_stated: bool) {
    #[cfg(feature = "metadata-mode")]
    {
        let buffered = if _rx_bound_stated {
            crate::node_metadata::BufferedRow::TypedBound
        } else {
            crate::node_metadata::BufferedRow::Unbounded
        };
        // A miss is news only in a census run, as for the executor's
        // registrations: every host image links `metadata-mode`, and a normal
        // boot records no subscription rows to join onto.
        if !crate::metadata_mode::record_subscription_registration(
            _written_name,
            _type_name,
            false,
            buffered,
        ) && recording_run()
        {
            nros_log::log_warn!(
                nros_log::get_logger("nros::census_hooks"),
                "polling subscription `{}` ({}) matched no recorded subscription row; its \
                 registration path stays refused",
                _written_name,
                _type_name
            );
        }
    }
}

/// A node declared a parameter, with the type and default the code passed.
///
/// Called BEFORE the store answers: an adopted launch seed is still a
/// declaration the code makes, and a full store is a boot failure the census
/// should still describe. Attributed to the current node through the cursor,
/// like every other entity.
#[inline]
pub fn on_param_declare(_name: &str, _value: &crate::ParameterValue) {
    #[cfg(feature = "metadata-mode")]
    {
        ensure_scope();
        if !crate::metadata_mode::record_parameter(_name, _value) {
            panic!(
                "nros metadata-mode: recorder rejected parameter `{_name}` -- a census \
                 built from this sidecar would say the node declares fewer than it does"
            );
        }
    }
}

/// A node READ launch parameter `name` (`NodeContext::param`). Attributed to
/// the current node; `NodeContext` holds a read made before its node exists
/// and calls this once the node is created.
#[inline]
pub fn on_param_read(_name: &str) {
    #[cfg(feature = "metadata-mode")]
    {
        ensure_scope();
        if !crate::metadata_mode::record_parameter_read(_name) {
            panic!(
                "nros metadata-mode: recorder rejected the read of parameter `{_name}` -- a \
                 census built from this sidecar would call its contract row a phantom"
            );
        }
    }
}

/// The node an executor-side entity is attributed to when the code created it
/// before ANY node — legal in C (`rclc_timer_init_default` takes only a support
/// context, and `nros-c`'s own `timer_clock_source.c` run test does exactly
/// that). Recording it under a named scope keeps the slot in the count and
/// makes the census say plainly that no node owns it; failing would turn a
/// legal program into a panic in every native image that links the recorder.
#[cfg(feature = "metadata-mode")]
pub const EXECUTOR_SCOPE: &str = "__executor__";

#[cfg(feature = "metadata-mode")]
fn ensure_scope() {
    if !crate::metadata_mode::has_current_node() {
        on_node_create(EXECUTOR_SCOPE, "/", 0);
    }
}

/// The synthetic id of a device event source (`device<n>`): ONE sequence shared
/// by the census and the profile, so a profile run and a census run of the same
/// image name every device identically (phase-463 W7). A timer or guard
/// condition takes its id from the executor's slot sequence instead (#5778).
#[cfg(any(
    feature = "metadata-mode",
    all(feature = "profile-mode", feature = "rmw-cffi")
))]
fn synthetic_id(prefix: &str) -> alloc::string::String {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    alloc::format!("{prefix}{n}")
}

/// A node's fully-qualified name, as the profile attributes rows to it.
#[cfg(all(feature = "profile-mode", feature = "rmw-cffi"))]
fn node_fqn(name: &str, namespace: &str) -> alloc::string::String {
    let ns = namespace.trim_end_matches('/');
    if ns.is_empty() {
        alloc::format!("/{name}")
    } else if ns.starts_with('/') {
        alloc::format!("{ns}/{name}")
    } else {
        alloc::format!("/{ns}/{name}")
    }
}

#[cfg(feature = "metadata-mode")]
fn record(
    kind: crate::node_metadata::EntityKind,
    timer_kind: crate::node_metadata::TimerKind,
    id: &str,
    period_ms: Option<u64>,
) {
    ensure_scope();
    let id = alloc::string::String::from(id);
    let rec = crate::metadata_mode::EntityRecord {
        callback_id: Some(&id),
        period_ms,
        timer_kind,
        ..crate::metadata_mode::EntityRecord::new(kind, &id, "")
    };
    if !crate::metadata_mode::record(rec) {
        panic!(
            "nros metadata-mode: recorder rejected `{id}` — an executor sized from \
             this census would be too small"
        );
    }
}
