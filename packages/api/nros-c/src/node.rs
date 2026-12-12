//! Node API for nros C API.
//!
//! A node is the main entity in ROS 2 that can have publishers, subscribers,
//! services, and other communication primitives.

use core::{ffi::c_char, ptr};

use crate::{
    constants::{MAX_LOCATOR_LEN, MAX_NAME_LEN, MAX_NAMESPACE_LEN, MAX_RMW_NAME_LEN},
    error::*,
    support::{rclc_support_state_t, rclc_support_t},
};
use nros_node::executor::ffi::ExecutorFfi as _;

/// issue 0972 — decode the C ABI `domain_id` byte, ONCE, for every caller.
///
/// `rclc_support_t.domain_id` stores the byte exactly as the C caller passed
/// it, and that byte is not a domain: it is an encoding.
/// `rclc_support_init` already decodes it correctly for the session
/// (`support.rs`, via `baked_domain_from_c_abi`), but the two entity-resolution
/// sites below read the RAW field and compared it against 0, which got both
/// ends wrong:
///
/// * `NROS_DOMAIN_ID_EXPLICIT_ZERO` (255, issue 0227's "I really do mean domain
///   0") is `!= 0`, so it was used AS the domain — 255, which is not even a
///   legal ROS domain (they cap at 232). A caller asking for the default domain
///   got an out-of-range one.
/// * plain `0` means UNSET, and falling back to the session is right — that
///   part was correct and is preserved.
///
/// Keeping the decode in one place is the point: this was the same mistake at
/// two call sites, and a third would have made it three.
fn resolve_domain_from_c_abi(raw: u8, session_domain: u32) -> Option<u32> {
    match nros_node::baked_domain_from_c_abi(raw) {
        None => Some(session_domain),
        // The ROS domain space caps at 232 (`DOMAIN_ID_MAX`). `baked_domain_
        // from_c_abi` deliberately does NOT range-check — its docstring defers
        // that to `ExecutorConfig::try_resolve`, which is right for the boot
        // path but not for here: this resolver feeds entity keyexprs directly
        // and never goes through `try_resolve`, so 233..=254 would be ASSIGNED
        // as a domain. An out-of-spec domain is not a smaller problem than a
        // wrong one — it is unroutable, and silent, because a domain is just
        // the first element of the discovery key (issue 0801).
        Some(d) if d > nros_node::DOMAIN_ID_MAX => {
            // issue 0972
            nros_log::log_error!(
                nros_log::get_logger("nros-c"),
                "domain id {} exceeds the ROS maximum of {}; refusing to create \
                 the entity rather than keying it on an unroutable domain",
                d,
                nros_node::DOMAIN_ID_MAX
            );
            None
        }
        Some(explicit) => Some(explicit),
    }
}

/// Sentinel value for `domain_id_override`. When set, the support context's
/// domain_id is used instead of the per-Node override.
pub const NROS_DOMAIN_ID_INHERIT: u32 = u32::MAX;

/// Node state
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum rclc_node_state_t {
    /// Not initialized
    RCLC_NODE_STATE_UNINITIALIZED = 0,
    /// Initialized and ready
    RCLC_NODE_STATE_INITIALIZED = 1,
    /// Shutdown
    RCLC_NODE_STATE_SHUTDOWN = 2,
}

/// A checkable reference to the node an entity was created on.
///
/// Replaces the `*const rcl_node_t` each entity used to store. That pointer
/// was never dereferenced anywhere in the C API — it was assigned, nulled, and
/// asserted on — so it bought provenance nobody could use while leaving a raw
/// pointer that invites a dereference the platform cannot support:
///
/// * bare metal is safe (no MMU, no relocation, handles in `.bss`), but
/// * an RTOS node declared on a task stack dies with `vTaskDelete`, and
/// * `rcl_node_t a = b;` is legal and silent — C has no move semantics, and we
///   have no allocator to hide an indirection behind.
///
/// rcl's alternative (`rcl_publisher_fini(&pub, &node)`) does not remove that
/// assumption; it relocates it to a caller who cannot check it either.
///
/// So the entity stores an IDENTITY instead: the executor slot the node is
/// bound to, plus the generation that slot carried when the entity was created.
/// `rcl_node_fini` bumps the generation, which makes "finalise an entity after
/// its node" a return code rather than a silent success.
///
/// `generation == 0` is reserved and never issued, so a zeroed struct — the
/// common C mistake — can never resolve.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct rclc_node_ref_t {
    /// Executor node slot (`rcl_node_t::node_id`). 0 = the primary node.
    pub node_id: u8,
    /// Was the node bound to an EXECUTOR (`rclc_executor_node_init`) rather
    /// than initialised on the legacy support path?
    ///
    /// Both carry slot 0 when they are the first node, so `node_id` alone
    /// cannot say whether there is a `NodeRecord` to register under. The
    /// registration paths used `node_id != 0` for that, which sent an
    /// executor's PRIMARY node down the legacy arm: its entities registered on
    /// session 0 even when the node itself lives on another session. This
    /// field occupies what was padding, so the struct's size and alignment are
    /// unchanged, and a zeroed struct reads as "not executor-bound".
    pub executor_bound: bool,
    /// Slot generation when the entity was created. 0 = no node bound.
    pub generation: u32,
}

impl rclc_node_ref_t {
    /// The reference an uninitialised entity carries: bound to nothing.
    pub const fn none() -> Self {
        Self {
            node_id: 0,
            executor_bound: false,
            generation: 0,
        }
    }

    /// Is this reference bound to a node at all?
    pub const fn is_bound(&self) -> bool {
        self.generation != 0
    }
}

/// Per-slot generation counters, bumped when a node is finalised.
///
/// A plain static rather than executor state because the C `rcl_node_t` is
/// CALLER-allocated: there is no runtime-owned place to hang it that every
/// entity can reach without the pointer this type exists to remove.
static NODE_GENERATIONS: [core::sync::atomic::AtomicU32; GENERATION_SLOTS] =
    [const { core::sync::atomic::AtomicU32::new(1) }; GENERATION_SLOTS];

/// How many node slots [`NODE_GENERATIONS`] covers: every slot an executor of
/// this build can bind.
///
/// That is the build's `MAX_NODES`, except in a census build. A census opens
/// its executor at `nros::census_hooks::CENSUS_SIZING`, the executor's own
/// ceilings (64 nodes), not at the contract-derived `MAX_NODES`, so it binds
/// nodes past the end of a table sized by `MAX_NODES`. A slot past the end
/// reads generation 0, which is "bound to nothing", so every entity of the
/// fifth node of a four-node build was refused as unbound and the census
/// stopped before the rest of the image was constructed.
#[cfg(all(feature = "metadata-mode", feature = "rmw-cffi"))]
const GENERATION_SLOTS: usize = {
    let census = nros::census_hooks::CENSUS_SIZING.nodes;
    if census > nros_node::config::MAX_NODES {
        census
    } else {
        nros_node::config::MAX_NODES
    }
};
#[cfg(not(all(feature = "metadata-mode", feature = "rmw-cffi")))]
const GENERATION_SLOTS: usize = nros_node::config::MAX_NODES;

// A slot is a `u8` (`rcl_node_t::node_id`), so no table may be longer.
const _: () = assert!(GENERATION_SLOTS <= u8::MAX as usize + 1);
// Every census slot has a generation (`nros_rmw::census`).
#[cfg(all(feature = "metadata-mode", feature = "rmw-cffi"))]
const _: () = assert!(
    GENERATION_SLOTS >= nros::census_hooks::CENSUS_SIZING.nodes,
    "nros-c's node generation table is smaller than the census executor's node count"
);

/// Mint a reference to `node`'s current binding.
///
/// # Safety
/// `node` must point at an initialised `rcl_node_t` for the duration of the
/// call. The reference outlives the pointer deliberately — that is the point.
pub(crate) unsafe fn node_ref_of(node: *const rcl_node_t) -> rclc_node_ref_t {
    if node.is_null() {
        return rclc_node_ref_t::none();
    }
    let node = unsafe { &*node };
    rclc_node_ref_t {
        node_id: node.node_id,
        executor_bound: node.is_executor_bound(),
        generation: current_generation(node.node_id),
    }
}

/// The generation slot `id` carries now.
pub(crate) fn current_generation(id: u8) -> u32 {
    NODE_GENERATIONS
        .get(id as usize)
        .map(|g| g.load(core::sync::atomic::Ordering::Acquire))
        .unwrap_or(0)
}

/// Retire slot `id`, so every reference minted against it stops resolving.
///
/// Wraps past `u32::MAX` back to 1, never 0 — 0 stays reserved for "unbound".
pub(crate) fn retire_generation(id: u8) {
    if let Some(g) = NODE_GENERATIONS.get(id as usize) {
        let next = g
            .load(core::sync::atomic::Ordering::Acquire)
            .wrapping_add(1);
        g.store(
            if next == 0 { 1 } else { next },
            core::sync::atomic::Ordering::Release,
        );
    }
}

/// Does `r` still name a live binding?
pub(crate) fn node_ref_is_live(r: rclc_node_ref_t) -> bool {
    r.is_bound() && current_generation(r.node_id) == r.generation
}

/// Node structure.
///
/// Represents a ROS 2 node with a name and namespace.
#[repr(C)]
pub struct rcl_node_t {
    /// Current state
    pub state: rclc_node_state_t,
    /// Node name storage
    pub name: [u8; MAX_NAME_LEN],
    /// Node name length
    pub name_len: usize,
    /// Namespace storage
    pub namespace: [u8; MAX_NAMESPACE_LEN],
    /// Namespace length
    pub namespace_len: usize,
    /// Pointer to parent support context
    pub support: *const rclc_support_t,

    // Phase 104.C.8 — multi-RMW + per-Node SchedContext fields. Populated
    // by `rclc_node_init_ex` from `rcl_node_options_t`. Zero values mean
    // "inherit from the support context / executor default" so the legacy
    // `rclc_node_init_default(node, name, ns, support)` entry point keeps its old
    // single-Node behaviour through `rclc_node_init_ex` with default
    // options.
    /// RMW backend name (UTF-8, NUL-terminated within `rmw_name_len`).
    /// Empty (`rmw_name_len == 0`) selects the first-registered backend.
    pub rmw_name: [u8; MAX_RMW_NAME_LEN],
    /// Length of `rmw_name` in bytes (excluding NUL). 0 = inherit.
    pub rmw_name_len: usize,
    /// Per-Node domain ID. `NROS_DOMAIN_ID_INHERIT` (== u32::MAX) means
    /// "use the support context's domain_id".
    pub domain_id_override: u32,
    /// SchedContext slot to inherit on every handle created by this Node.
    /// 0 = inherit the executor's default Fifo context.
    pub sched_context_id: u8,
    /// Reserved for future use (alignment + ABI stability).
    pub _reserved: [u8; 3],
    /// Opaque NodeId slot returned by `Executor::node_builder(...).build()`
    /// when this Node is bound to an Executor. 0 = the PRIMARY slot, which an
    /// executor-bound node gets whenever it is the first one built — it is NOT
    /// a "this node is legacy" marker (the legacy marker is a NULL
    /// `executor`). Internal use only — readers should treat as opaque.
    pub node_id: u8,
    /// Executor pointer for the executor-bound
    /// dispatch path. `rclc_executor_node_init` populates this when
    /// the Node is bound; per-entity `nros_*_init` paths
    /// (`rclc_publisher_init_default`, `rclc_subscription_init`, etc.) branch
    /// on `rcl_node_t::is_executor_bound` — i.e. on this pointer ALONE — to
    /// route through `Executor::node_session_mut(NodeId)` instead of the legacy
    /// support-based dispatch. NULL = legacy single-Node path
    /// (`rclc_node_init_default` / `rclc_node_init_ex`).
    pub executor: *const crate::executor::rclc_executor_t,

    // Phase 211.H (issue 0052) — per-topic QoS overrides the deploy plan
    // lowered from `qos_overrides.<topic>.<role>.<policy>` launch params.
    // Set by `rclc_node_set_qos_overrides`; folded into each entity's QoS at
    // `create_publisher` / `create_subscription` time. Appended at the END of
    // the struct so existing field offsets (hence the C ABI) are unchanged;
    // `null` / `0` means "no overrides" (the legacy behaviour).
    /// Pointer to a `&'static`-lifetime array of `rclc_qos_override_t`, or
    /// null. The caller (a generated entry / a hand-written app) owns the
    /// storage for the node's lifetime.
    pub qos_overrides: *const crate::qos::rclc_qos_override_t,
    /// Number of entries in `qos_overrides`. 0 = none.
    pub qos_overrides_len: usize,
}

impl Default for rcl_node_t {
    fn default() -> Self {
        Self {
            state: rclc_node_state_t::RCLC_NODE_STATE_UNINITIALIZED,
            name: [0u8; MAX_NAME_LEN],
            name_len: 0,
            namespace: [0u8; MAX_NAMESPACE_LEN],
            namespace_len: 0,
            support: ptr::null(),
            rmw_name: [0u8; MAX_RMW_NAME_LEN],
            rmw_name_len: 0,
            domain_id_override: NROS_DOMAIN_ID_INHERIT,
            sched_context_id: 0,
            _reserved: [0u8; 3],
            node_id: 0,
            executor: ptr::null(),
            qos_overrides: ptr::null(),
            qos_overrides_len: 0,
        }
    }
}

// issue 0052
/// Install the per-topic QoS override table the deploy plan lowered from
/// `qos_overrides.<topic>.<role>.<policy>` launch params. Every
/// entity created on `node` afterwards folds the matching `(topic, role)`
/// entries into its QoS before the backend-compat check — the C/C++ mirror of
/// Rust's `NodeHandle::set_qos_overrides`. Call once, after `rclc_node_init_default*`
/// and before creating publishers/subscriptions (a generated entry does this
/// before `configure(node)`).
///
/// `overrides` must outlive the node (a `static` array in the generated entry).
/// Pass `len == 0` (or a null `overrides`) to clear.
///
/// # Safety
/// * `node` must point to an initialised `rcl_node_t`.
/// * `overrides` must be null or point to `len` valid `rclc_qos_override_t`
///   (each `topic` a valid NUL-terminated UTF-8 C string), living at least as
///   long as the node.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_set_qos_overrides(
    node: *mut rcl_node_t,
    overrides: *const crate::qos::rclc_qos_override_t,
    len: usize,
) -> rcl_ret_t {
    let Some(node) = (unsafe { node.as_mut() }) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    node.qos_overrides = overrides;
    node.qos_overrides_len = len;
    RCL_RET_OK
}

/// Extended node-creation options.
///
/// Mirrors the Rust `Executor::node_builder(name).rmw(rmw_name).
/// locator(...).domain_id(...).namespace(...).sched(...)` chain. Pass an
/// instance to [`rclc_node_init_ex`] to bind a Node to a specific RMW
/// backend, locator, domain, and default SchedContext. Zero fields keep
/// the legacy single-Node single-backend behaviour for back-compat
/// callers.
///
/// The struct contains plain inline buffers — no pointer fields — so it
/// is safe to stack-allocate, memcpy, and pass across the FFI.
#[repr(C)]
pub struct rcl_node_options_t {
    /// Namespace storage (UTF-8, NUL-terminated within `namespace_len`).
    pub namespace: [u8; MAX_NAMESPACE_LEN],
    /// Length of `namespace` in bytes (excluding NUL).
    pub namespace_len: usize,
    /// RMW backend name (e.g. "zenoh", "cyclonedds"). Empty selects first-
    /// registered (single-backend convenience).
    pub rmw_name: [u8; MAX_RMW_NAME_LEN],
    /// Length of `rmw_name`.
    pub rmw_name_len: usize,
    /// Optional per-Node locator override (`tcp/...`, `udp/...`, …).
    /// Empty inherits the support context's locator.
    pub locator: [u8; MAX_LOCATOR_LEN],
    /// Length of `locator`.
    pub locator_len: usize,
    /// Per-Node domain ID. `NROS_DOMAIN_ID_INHERIT` = inherit support's.
    pub domain_id_override: u32,
    /// SchedContext slot for handle inheritance. 0 = executor default.
    pub sched_context_id: u8,
    /// Reserved for future use; must be zero.
    pub _reserved: [u8; 3],
}

impl Default for rcl_node_options_t {
    fn default() -> Self {
        Self {
            namespace: [0u8; MAX_NAMESPACE_LEN],
            namespace_len: 0,
            rmw_name: [0u8; MAX_RMW_NAME_LEN],
            rmw_name_len: 0,
            locator: [0u8; MAX_LOCATOR_LEN],
            locator_len: 0,
            domain_id_override: NROS_DOMAIN_ID_INHERIT,
            sched_context_id: 0,
            _reserved: [0u8; 3],
        }
    }
}

/// Get a zero-initialised `rcl_node_options_t`.
///
/// All fields default to "inherit" — `rmw_name_len = 0`, `locator_len = 0`,
/// `domain_id_override = NROS_DOMAIN_ID_INHERIT`, `sched_context_id = 0`.
/// Callers populate only the fields they want to override.
#[unsafe(no_mangle)]
pub extern "C" fn rcl_node_get_default_options() -> rcl_node_options_t {
    rcl_node_options_t::default()
}

/// Get a zero-initialized node.
///
/// # Safety
/// Returns a stack-allocated struct that must be initialized before use.
#[unsafe(no_mangle)]
pub extern "C" fn rcl_get_zero_initialized_node() -> rcl_node_t {
    rcl_node_t::default()
}

/// Initialize a node with default options — rclc's `rclc_node_init_default`,
/// in rclc's argument ORDER.
///
/// **The parameters were REORDERED when the C API took rcl's names.** This is the one
/// entry point in the whole C surface that is a pure PERMUTATION of its
/// upstream counterpart (measured over the surface, not assumed):
///
/// ```text
/// rclc  rclc_node_init_default(node, name, namespace_, support)
/// was   nros_node_init        (node, support, name, namespace_)
/// ```
///
/// The rename and the reorder land TOGETHER, and that is not stylistic.
/// The corrected hazard note: in C an incompatible pointer argument is
/// a **WARNING**, not an error, even under `-Wall -Wextra`, so a reorder alone
/// is silent-by-default for out-of-tree callers who do not build with our
/// flags. Renaming makes a stale call fail on the IDENTIFIER, which C does
/// diagnose fatally, and that is the whole guard now: the
/// ~~`nros_node_init`~~ forwarder is retired, so the old identifier resolves to
/// nothing. While it existed it was a `static inline` naming each parameter
/// and never a macro, because a macro would have forwarded positionally and
/// silently built a node with its name in the support slot.
///
/// Equivalent to building a [`rcl_node_options_t`] via
/// [`rcl_node_get_default_options`], copying `namespace_` into its
/// `namespace` field, and calling [`rclc_node_init_ex`] — which is
/// `rcl_node_init_with_options`'s counterpart and keeps OUR order, because it
/// has no rclc counterpart to match.
///
/// # Parameters
/// * `node` - Pointer to a zero-initialized node
/// * `name` - Node name (null-terminated string)
/// * `namespace_` - Node namespace (null-terminated string, use "/" for root)
/// * `support` - Pointer to an initialized support context
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` if any pointer is NULL or strings are invalid
/// * `RCL_RET_NOT_INIT` if support is not initialized
/// * `RCL_RET_ERROR` on initialization failure
///
/// # Safety
/// * All pointers must be valid
/// * `name` and `namespace_` must be valid null-terminated strings
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_init_default(
    node: *mut rcl_node_t,
    name: *const c_char,
    namespace_: *const c_char,
    support: *const rclc_support_t,
) -> rcl_ret_t {
    if namespace_.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let mut options = rcl_node_options_t::default();
    options.namespace_len = crate::util::copy_cstr_into(namespace_, &mut options.namespace);
    unsafe { rclc_node_init_ex(node, support, name, &options) }
}

/// Initialize a Node with extended options.
///
/// Thin C wrapper over the Rust `Executor::node_builder(name).rmw(...)
/// .locator(...).domain_id(...).namespace(...).sched(...).build()`
/// chain. Options fields with `*_len == 0` (or `domain_id_override ==
/// NROS_DOMAIN_ID_INHERIT`) inherit from the support context, matching
/// the legacy single-Node behaviour `rclc_node_init_default` provides.
///
/// The `rmw_name` selector drives multi-RMW Node binding: a
/// bridge node can be initialised with `options.rmw_name = "cyclonedds"` while
/// the support context's primary backend is `"zenoh"`, and subsequent
/// publishers/subscribers created via this Node route through the named
/// backend's session. (Internal multi-Session dispatch piggy-backs on
/// the executor's `extra_sessions` cache.)
///
/// Currently the inline `node_id` slot stays 0; per-Node multi-RMW
/// dispatch in C lands once the C executor surfaces
/// `Executor::node_builder`. Options fields
/// round-trip into the node struct today so users can write code
/// against the final API surface without waiting for that follow-up.
///
/// # Parameters
/// * `node` - Pointer to a zero-initialized node
/// * `support` - Pointer to an initialized support context
/// * `name` - Node name (null-terminated string)
/// * `options` - Pointer to an [`rcl_node_options_t`] (must be non-NULL)
///
/// # Returns
/// * `RCL_RET_OK` on success
/// * `RCL_RET_INVALID_ARGUMENT` on NULL / invalid strings / overrun buffers
/// * `RCLC_RET_BAD_SEQUENCE` if the node is already initialized
/// * `RCL_RET_NOT_INIT` if support is not initialized
///
/// # Safety
/// * All pointers must be valid
/// * `name` must be a valid NUL-terminated UTF-8 string
/// * `options` fields must satisfy their declared length invariants
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_init_ex(
    node: *mut rcl_node_t,
    support: *const rclc_support_t,
    name: *const c_char,
    options: *const rcl_node_options_t,
) -> rcl_ret_t {
    if node.is_null() || support.is_null() || name.is_null() || options.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let node = &mut *node;
    let support_ref = &*support;
    let opts = &*options;

    if node.state != rclc_node_state_t::RCLC_NODE_STATE_UNINITIALIZED {
        return RCLC_RET_BAD_SEQUENCE;
    }
    if support_ref.state != rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED {
        return RCL_RET_NOT_INIT;
    }

    // Copy name (required — empty rejected).
    node.name_len = crate::util::copy_cstr_into(name, &mut node.name);
    if node.name_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }

    // Validate options length fields against their buffer caps.
    if opts.namespace_len > MAX_NAMESPACE_LEN
        || opts.rmw_name_len > MAX_RMW_NAME_LEN
        || opts.locator_len > MAX_LOCATOR_LEN
    {
        return RCL_RET_INVALID_ARGUMENT;
    }

    // Mirror namespace from options into the node.
    node.namespace[..opts.namespace_len].copy_from_slice(&opts.namespace[..opts.namespace_len]);
    node.namespace_len = opts.namespace_len;

    // Issue 2739 -- this road names its node without `NodeBuilder::build`, so
    // the environment rung is applied here, by the same rule: the namespace
    // always, the name only in an image that states one node. Entities take
    // the identity from this struct, so what is written here is what is
    // announced.
    let rc = apply_env_identity(node);
    if rc != RCL_RET_OK {
        return rc;
    }

    // Mirror multi-RMW + SchedContext metadata.
    node.rmw_name[..opts.rmw_name_len].copy_from_slice(&opts.rmw_name[..opts.rmw_name_len]);
    node.rmw_name_len = opts.rmw_name_len;
    node.domain_id_override = opts.domain_id_override;
    node.sched_context_id = opts.sched_context_id;

    // `node_id` stays 0 for the legacy single-Node path. Future
    // follow-up (Phase 104.C.8.b) will call into the Executor's
    // `node_builder(...).build()` and store the returned NodeId
    // here when the C executor exposes a stable factory entry.

    node.support = support;
    node.state = rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;

    // Issue 1556 item 1 — the legacy rclc-style node (`rclc_node_init_default`
    // forwards here) opens the census cursor too, so a C application's
    // entities attribute to the node it named. An empty namespace is the root,
    // the one spelling every other node entry point reports. No-op unless
    // `metadata-mode` is on.
    // Under `ACTIVE`: the arguments are work (two UTF-8 validations) that an
    // empty hook body does not remove (phase-463 W5 I4).
    if nros::census_hooks::ACTIVE {
        let ns = match core::str::from_utf8(&node.namespace[..node.namespace_len]) {
            Ok(s) if !s.is_empty() => s,
            _ => "/",
        };
        let domain = if node.domain_id_override != NROS_DOMAIN_ID_INHERIT {
            node.domain_id_override
        } else {
            support_ref.domain_id as u32
        };
        nros::census_hooks::on_node_create(
            core::str::from_utf8(&node.name[..node.name_len]).unwrap_or(""),
            ns,
            domain,
        );
    }

    RCL_RET_OK
}

// Issue 2739 -- the environment rung on a legacy C node.
/// `nros_node::executor::env_identity::apply` on a legacy C node's name and
/// namespace, written back in place.
fn apply_env_identity(node: &mut rcl_node_t) -> rcl_ret_t {
    let (Ok(name), Ok(ns)) = (
        core::str::from_utf8(&node.name[..node.name_len]),
        core::str::from_utf8(&node.namespace[..node.namespace_len]),
    ) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let r = nros_node::executor::env_identity::apply(name, ns);
    if r.name == name && r.namespace == ns {
        return RCL_RET_OK;
    }
    if r.name.len() > MAX_NAME_LEN || r.namespace.len() > MAX_NAMESPACE_LEN {
        return RCL_RET_INVALID_ARGUMENT;
    }
    // Copy out before overwriting: `r` may borrow the buffers it replaces.
    let mut name_out = [0u8; MAX_NAME_LEN];
    let mut ns_out = [0u8; MAX_NAMESPACE_LEN];
    name_out[..r.name.len()].copy_from_slice(r.name.as_bytes());
    ns_out[..r.namespace.len()].copy_from_slice(r.namespace.as_bytes());
    let (name_len, ns_len) = (r.name.len(), r.namespace.len());
    node.name = name_out;
    node.name_len = name_len;
    node.namespace = ns_out;
    node.namespace_len = ns_len;
    RCL_RET_OK
}

/// Finalize a node.
///
/// # Parameters
/// * `node` - Pointer to an initialized node
///
/// # Returns
/// * `RCL_RET_OK` on success, AND for a node that was never initialised or is
///   already finalised — `fini` is IDEMPOTENT (the same
///   rule as `rcl_guard_condition_fini`). `rcl/src/rcl/node.c` @ humble says
///   it in words: `if (!node->impl) { // Repeat calls to fini or calling fini
///   on a zero initialized node is ok. return RCL_RET_OK; }`. Ours returned
///   `RCL_RET_NOT_INIT`, so a ported cleanup path that checks the return —
///   `rcl_node_fini` is `RCL_WARN_UNUSED` upstream — reported a shutdown
///   failure that had not happened.
/// * `RCL_RET_INVALID_ARGUMENT` if node is NULL
///
/// # Safety
/// * `node` must be a valid pointer to an initialized rcl_node_t
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_node_fini(node: *mut rcl_node_t) -> rcl_ret_t {
    if node.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let node = &mut *node;

    if node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        // Nothing to retire. Idempotent, per rcl.
        return RCL_RET_OK;
    }

    // phase-379 W4 — retire the slot BEFORE marking shutdown, so any entity
    // still holding a reference to this binding fails its own `_fini` with a
    // stale-node error instead of succeeding silently against a dead node.
    retire_generation(node.node_id);

    node.support = ptr::null();
    node.state = rclc_node_state_t::RCLC_NODE_STATE_SHUTDOWN;

    RCL_RET_OK
}

/// Get the node name.
///
/// # Parameters
/// * `node` - Pointer to an initialized node
///
/// # Returns
/// * Pointer to the node name (null-terminated), or NULL if invalid
///
/// # Safety
/// * `node` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_node_get_name(node: *const rcl_node_t) -> *const c_char {
    if node.is_null() {
        return ptr::null();
    }

    let node = &*node;
    if node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return ptr::null();
    }

    node.name.as_ptr() as *const c_char
}

/// Get the node namespace.
///
/// # Parameters
/// * `node` - Pointer to an initialized node
///
/// # Returns
/// * Pointer to the node namespace (null-terminated), or NULL if invalid
///
/// # Safety
/// * `node` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_node_get_namespace(node: *const rcl_node_t) -> *const c_char {
    if node.is_null() {
        return ptr::null();
    }

    let node = &*node;
    if node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return ptr::null();
    }

    node.namespace.as_ptr() as *const c_char
}

/// Join a node name and namespace into a fully-qualified name.
///
/// `/robot` + `talker` -> `/robot/talker`. The root namespace collapses, so
/// `/` + `talker` is `/talker` and never `//talker`, and a namespace given
/// without a leading `/` is absolutised.
///
/// # Why this exists, and why it takes two strings rather than a handle
///
/// `rclc_executor_get_node_names` hands a visitor the name and namespace of a
/// DISCOVERED node as two borrowed strings; this is the step that makes them
/// one. ROS 2 has no counterpart: `rcl_get_node_names` returns two parallel
/// arrays and leaves the correlation and the join to the caller, and
/// `rcl_node_get_fully_qualified_name` answers only for the caller's OWN node
/// (that one is [`rclc_node_get_fully_qualified_name`]). rclcpp is the only
/// upstream layer that joins for you, and it is not available in C.
///
/// # Parameters
/// * `node_name` - the bare node name, null-terminated
/// * `node_namespace` - the namespace, null-terminated; `""` and `"/"` are root
/// * `buf` - destination for the null-terminated result
/// * `buf_len` - capacity of `buf`, INCLUDING the terminator
/// * `out_len` - receives the length written, excluding the terminator.
///   On `RCLC_RET_FULL` it receives the length that WOULD be written, so a
///   caller can size a second attempt.
///
/// # Returns
/// * `RCL_RET_OK`
/// * `RCL_RET_INVALID_ARGUMENT` — a NULL pointer, a non-UTF-8 input, or a
///   name so long the join cannot be represented
/// * `RCLC_RET_FULL` — `buf_len` is too small; `out_len` says what is needed.
///   `FULL` and not `BUFFER_TOO_SMALL` because `rcl_ret_t` has no such code:
///   that one exists on the RMW ABI (~~`nros_rmw_ret_t`~~). It was CITED by a doc
///   comment on `rclc_publisher_publish_streamed`, which returns
///   `RCLC_RET_PUBLISH_FAILED` instead — corrected since, so this
///   is now the only place the two ABIs' spellings are contrasted. Naming a
///   constant the header does not define would have made that two wrong
///   references rather than one.
///
/// # Safety
/// * `node_name` and `node_namespace` must be valid null-terminated strings
/// * `buf` must be writable for `buf_len` bytes; `out_len` must be valid or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_get_fully_qualified_name(
    node_name: *const c_char,
    node_namespace: *const c_char,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> rcl_ret_t {
    if node_name.is_null() || node_namespace.is_null() || buf.is_null() || buf_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let (Ok(name), Ok(ns)) = (
        core::ffi::CStr::from_ptr(node_name).to_str(),
        core::ffi::CStr::from_ptr(node_namespace).to_str(),
    ) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    write_fqn(name, ns, buf, buf_len, out_len)
}

/// This node's fully-qualified name — `rcl_node_get_fully_qualified_name`.
///
/// A buffer rather than upstream's `const char *`, and the difference is not
/// cosmetic: rcl can hand back a pointer because it STORES the joined string,
/// and storing it here would cost up to `MAX_NAME_LEN + MAX_NAMESPACE_LEN`
/// bytes per node on a target that counts them, to cache something two strings
/// already hold. Same shape as [`rclc_get_fully_qualified_name`], which is the
/// other half of this pair.
///
/// # Returns
/// As [`rclc_get_fully_qualified_name`], plus `RCL_RET_NOT_INIT` when the node
/// is not initialised.
///
/// The composition is NOT written here. It is `nros_node::names::
/// fully_qualified_name`, which is `expand_name` with the private-name source
/// `~` — the same seam every entity name on this node goes through
/// (`Executor::resolve_entity_name_for`), so a node's FQN and its entities'
/// FQNs can never disagree about namespace normalisation. A second
/// `push(namespace); push('/'); push(name)` in the C layer is exactly
/// the thin-wrapper audit's violation class 4, name construction in a wrapper, and it is
/// what the four sibling implementations of this already spelled differently.
///
/// # Safety
/// * `node` must be a valid pointer to an initialised node
/// * `buf` must be writable for `buf_len` bytes; `out_len` must be valid or NULL
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_get_fully_qualified_name(
    node: *const rcl_node_t,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> rcl_ret_t {
    validate_not_null!(node, buf);
    if buf_len == 0 {
        return RCL_RET_INVALID_ARGUMENT;
    }
    let node_ref = &*node;
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    // `inline_str` and not `CStr::from_ptr`: the name is an inline array with a
    // stored length, and a name that fills it need not be NUL-terminated. This
    // half came from the duplicate definition #417 landed (issue 1162) — it was
    // the better read, and keeping it is most of why that collision was worth
    // resolving by hand rather than by deleting one side.
    let name = inline_str(&node_ref.name, node_ref.name_len);
    if name.is_empty() {
        return RCL_RET_NOT_INIT;
    }
    let ns = inline_str(&node_ref.namespace, node_ref.namespace_len);
    write_fqn(name, ns, buf, buf_len, out_len)
}

/// The shared tail of the two entry points above: join, then copy out.
///
/// One function so the two cannot disagree about the terminator, the
/// too-small report, or what `out_len` means — which is the same argument that
/// put the join itself in `nros_node::names`.
unsafe fn write_fqn(
    name: &str,
    ns: &str,
    buf: *mut c_char,
    buf_len: usize,
    out_len: *mut usize,
) -> rcl_ret_t {
    let Ok(fqn) = nros_node::names::fully_qualified_name(name, ns) else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let bytes = fqn.as_bytes();
    if !out_len.is_null() {
        *out_len = bytes.len();
    }
    // `buf_len` counts the terminator, so the text must fit in one less.
    if bytes.len() + 1 > buf_len {
        return RCLC_RET_FULL;
    }
    // `c_char` is `u8` on ARM/aarch64 and `i8` on x86, so `buf as *mut u8` is a
    // no-op on one and a real reinterpret on the other, and
    // `clippy::unnecessary_cast` fires under `-D warnings` on ARM hosts only.
    // `.cast::<u8>()` compiles identically on both and is never linted — the
    // repo idiom, spelled out at `nros-rmw-zenoh/src/shim/service.rs`.
    ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len());
    *buf.cast::<u8>().add(bytes.len()) = 0;
    RCL_RET_OK
}

/// The serialization format the backend behind
/// THIS node speaks, as its cross-image identity string (`"cdr"`, `"uorb"`).
///
/// Resolved through the node's own session, not from an image-wide constant.
/// That distinction is the whole point: a single-backend image could answer
/// from the generated `NROS_SERIALIZATION_FORMAT` macro, but a bridge image
/// links two backends and has no single answer — its two nodes sit on two
/// sessions and this function reports each one's format separately. The macro
/// is the fast path for the common case; this is the correct one always.
///
/// # Parameters
/// * `node` - Pointer to an initialized node
///
/// # Returns
/// * Pointer to a static, null-terminated format name; the caller must not
///   free it and it stays valid for the life of the image.
/// * NULL if `node` is NULL / uninitialised, if its session cannot be
///   resolved, or if the backend does not declare a format. NULL is not a
///   synonym for `"cdr"` — a backend that has not said what it speaks has not
///   said CDR, and guessing on its behalf is exactly the fallback the vtable's
///   sibling identity slot spent two phases wrongly promising.
///
/// # Safety
/// * `node` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_get_serialization_format(
    node: *const rcl_node_t,
) -> *const c_char {
    if node.is_null() {
        return ptr::null();
    }

    let _node = &*node;
    if _node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return ptr::null();
    }

    #[cfg(feature = "rmw-cffi")]
    {
        // The same resolver every entity-creation path uses, so the format
        // reported here is the format of the session a publisher created on
        // this node would actually be built against — both the multi-session
        // (`rclc_executor_node_init`) and legacy single-session shapes.
        match resolve_session_and_domain(_node) {
            Some((session, _domain)) => session.serialization_format_cstr(),
            None => ptr::null(),
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        ptr::null()
    }
}

/// The RMW backend behind THIS node, by name — ROS 2's
/// `rmw_get_implementation_identifier()`, asked per node.
///
/// Resolved through the node's own session, like
/// [`rclc_node_get_serialization_format`]: an image linking two backends has
/// two answers. The string is the nano-ros backend name (`"zenoh"`,
/// `"cyclonedds"`, `"xrce"`, `"uorb"`), never a stock `rmw_*_cpp` name — see
/// the `get_implementation_identifier` slot in `<nros/rmw_vtable.h>`. A backend
/// that states no name answers the name it was registered under.
///
/// # Parameters
/// * `node` - Pointer to an initialized node
///
/// # Returns
/// * Pointer to a static, null-terminated name; the caller must not free it
///   and it stays valid for the life of the image.
/// * NULL if `node` is NULL / uninitialised, or if its session cannot be
///   resolved.
///
/// # Safety
/// * `node` must be a valid pointer
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_get_rmw_implementation_identifier(
    node: *const rcl_node_t,
) -> *const c_char {
    if node.is_null() {
        return ptr::null();
    }

    let _node = &*node;
    if _node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return ptr::null();
    }

    #[cfg(feature = "rmw-cffi")]
    {
        // The resolver every entity-creation path uses, so the name is that
        // of the session a publisher created on this node is built against.
        match resolve_session_and_domain(_node) {
            Some((session, _domain)) => session.implementation_identifier_cstr(),
            None => ptr::null(),
        }
    }

    #[cfg(not(feature = "rmw-cffi"))]
    {
        ptr::null()
    }
}

/// Return the `nros::Logger` keyed on this node's name.
///
/// The returned handle is opaque from the C side; pass it to
/// `RCLC_LOG_INFO(...)` / `RCLC_LOG_WARN(...)` / etc. (declared in
/// `<rclc/log.h>`; ~~`nros_log_info(...)`~~ before). The lifetime is
/// `'static` — loggers live for the process; callers must NOT free the
/// returned pointer.
///
/// # Parameters
/// * `node` - Pointer to an initialized node.
///
/// # Returns
/// * Opaque `rclc_logger_t *` (= `&'static nros_log::Logger`), or NULL
///   if `node` is NULL / uninitialised.
///
/// # Safety
/// * `node` must be a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_get_logger(node: *const rcl_node_t) -> *const core::ffi::c_void {
    if node.is_null() {
        return core::ptr::null();
    }

    let node = &*node;
    if node.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return core::ptr::null();
    }

    // Name lives in `node.name: [u8; N]` as a NUL-terminated C string.
    // Find the NUL + slice to a `&str` before handing to nros-log.
    let name_bytes = &node.name[..];
    let nul = name_bytes.iter().position(|&b| b == 0).unwrap_or(0);
    let name = core::str::from_utf8(&name_bytes[..nul]).unwrap_or("");
    // phase-427 W5 — `resolve_logger`, not `get_logger`. The lookup-only form
    // answered `DEFAULT_LOGGER` for any name nobody registered a `'static`
    // Logger under, so every node in an image emitted under `"nros"` and no
    // record said which node wrote it.
    let logger: &'static nros_log::Logger = nros_log::resolve_node_logger(name);
    (logger as *const nros_log::Logger).cast()
}

// ============================================================================
// phase-417 W5.c — the node accessors filed as `gap`
//
// Every one of these is a FORWARDER. The four rows
// (`c:node_is_valid`, `c:node_get_domain_id`,
// `c:node_get_fully_qualified_name`, `c:node_resolve_name`) were filed as
// gaps because the answer lives somewhere the C node does not: on the
// executor, or behind the ONE name-resolution seam. Reaching through
// `node.executor` for it is a forward, not a second source of truth
// (RFC-0002 — one executor per image; RFC-0019 — Rust implements, C
// delegates). Nothing here adds a field, a cache, or a policy.
// ============================================================================

/// Read the NUL-terminated C string out of one of `rcl_node_t`'s inline
/// buffers as a `&str`, empty on any surprise.
///
/// The three accessors below all need this and the logger accessor above
/// open-codes it; a fourth spelling would be the "second idiom instead of a
/// shared helper" the class rule warns about.
fn inline_str(buf: &[u8], len: usize) -> &str {
    // `*_len` excludes the NUL, but a caller-built struct can disagree with
    // itself, so clamp on the buffer AND stop at the first NUL.
    let end = len.min(buf.len());
    let bytes = &buf[..end];
    let nul = bytes.iter().position(|&b| b == 0).unwrap_or(end);
    core::str::from_utf8(&bytes[..nul]).unwrap_or("")
}

/// Copy `s` (plus a NUL) into a caller-owned buffer.
///
/// `RCLC_RET_FULL` when it does not fit — never a truncated name. A truncated
/// FQN is a name that routes somewhere else, which is the failure mode
/// `Node::new`'s bounded push already refuses one layer down.
///
/// # Safety
/// `out` must be writable for `out_size` bytes.
unsafe fn write_cstr_out(s: &str, out: *mut c_char, out_size: usize) -> rcl_ret_t {
    if out.is_null() {
        return RCL_RET_INVALID_ARGUMENT;
    }
    if s.len() + 1 > out_size {
        return RCLC_RET_FULL;
    }
    // As `u8`, not `c_char`: the latter is `i8` on x86_64/aarch64-linux and
    // `u8` elsewhere, so copying `s.as_bytes()` into it compiles on only one of
    // the two. The bytes written are identical either way.
    let dst = unsafe { core::slice::from_raw_parts_mut(out.cast::<u8>(), s.len() + 1) };
    dst[..s.len()].copy_from_slice(s.as_bytes());
    dst[s.len()] = 0;
    RCL_RET_OK
}

/// Is this node handle usable?
///
/// rcl's `rcl_node_is_valid`. We already had `rclc_node_state_t` and
/// `rclc_support_is_valid` for the support object; the node had no predicate
/// that read its own state, which is the whole of gap `c:node_is_valid`.
///
/// **Upstream names exactly three invalidity conditions**, and they are what
/// this answers — `rcl/rcl/node.h` @ humble, verbatim: "A node is invalid if:
/// the implementation is `NULL` (rcl_node_init not called or failed);
/// rcl_shutdown has been called since the node has been initialized; the node
/// has been finalized with rcl_node_fini." Two of the three are one field
/// here, so the implementation asks TWO questions:
///
/// * the handle's own state is `INITIALIZED` — never initialised leaves it
///   `UNINITIALIZED`, and `rcl_node_fini` sets `SHUTDOWN`, which is rcl's first
///   and third conditions on our one state field; and
/// * the CONTEXT it names is still valid — rcl's second condition, and the
///   whole of what `rcl_node_is_valid_except_context` exists to opt OUT of. We
///   decline that name precisely because this one answers the context question.
///   `rclc_support_fini` drops the inline session, zeroes `_opaque` and marks
///   the SUPPORT shut down while touching no node, so a node still reads
///   `INITIALIZED` over a dead session — the guard passed and the next publish
///   dereferenced the zeroed `_opaque`.
///
/// The context is reached by a different route per node SHAPE, and NEITHER
/// route is skipped now: a legacy (`rclc_node_init_default`) node
/// records its support directly, while `rclc_executor_node_init` leaves
/// `support` NULL on purpose (the multi-Node paths key off `node_id` +
/// executor) and reaches the same support through the
/// executor — `crate::executor::executor_context_is_valid`, which consults
/// [`crate::support::rclc_support_is_valid`] rather than re-deriving it. An
/// executor-bound node had NO context check at all before: the arm that stood
/// there compared the slot's current generation with itself.
///
/// **What this deliberately does NOT claim.** C has no move semantics, so
/// `rcl_node_t copy = original;` is legal and silent, and after
/// `rcl_node_fini(&original)` the copy still reads `INITIALIZED` over a live
/// context. This answers `true` for it — measured — and so does
/// upstream for the analogous `rcl_node_t` copy, because a copy carries no
/// evidence that its original was finalised. The node GENERATION
/// (`rclc_node_ref_t`) is what catches that class, and it can only catch it
/// where a reference was STORED before the fini: an entity's
/// `publisher.node` / `subscription.node` fails its own `_fini` with
/// `RCLC_RET_STALE_NODE`. A reference minted from the node inside this call is
/// the current generation by construction, so comparing it with the current
/// generation is constant true — which is what it was.
///
/// # Safety
/// * `node` must be NULL or point to a valid `rcl_node_t`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_node_is_valid(node: *const rcl_node_t) -> bool {
    if node.is_null() {
        return false;
    }
    let node_ref = &*node;
    if node_ref.state != rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED {
        return false;
    }
    if !node_ref.support.is_null() && !crate::support::rclc_support_is_valid(node_ref.support) {
        return false;
    }
    // NOT the retired ~~`is_multi_session()`~~: that also required `node_id != 0`, and whether
    // a node's context is alive does not depend on how many siblings share its
    // executor. The primary slot is a node like any other (issue 1384 is the
    // same predicate misused one class over).
    if !node_ref.executor.is_null()
        && !crate::executor::executor_context_is_valid(node_ref.executor)
    {
        return false;
    }
    true
}

/// The ROS domain this node's entities are declared on.
///
/// rcl's `rcl_node_get_domain_id(node, size_t *domain_id)`. Gap
/// `c:node_get_domain_id` records why it was missing: the domain is an INPUT
/// to `rclc_support_init` and could not be read back, while on a device the
/// value that actually won came from the boot ladder.
///
/// So this forwards to `resolve_session_and_domain` — the one place the
/// ladder is decoded (per-node override → C-ABI byte → the session's own
/// domain). Re-deriving it here is precisely a known defect: the same
/// decode at a third call site, where `NROS_DOMAIN_ID_EXPLICIT_ZERO` (255)
/// reads as an out-of-range domain and plain `0` reads as domain 0 rather
/// than "unset".
///
/// Out-param + status rather than a bare return, because this genuinely can
/// fail to answer — an uninitialised support context, a node whose slot names
/// no session on its executor, or a domain byte above `DOMAIN_ID_MAX` all have
/// no domain to report, and `0` is a legal domain that must not stand in for
/// any of them. (This used to say "a retired node slot", which is not one
/// of them — `rcl_node_fini` retires the node GENERATION, and nothing
/// on this path reads it. What the executor lookup can fail on is a slot that
/// names no `NodeRecord`.)
///
/// Returns `RCL_RET_UNSUPPORTED` in a build with no RMW (`rmw-cffi` off):
/// there is no session, so there is no resolved domain to read.
///
/// # Safety
/// * `node` must be NULL or point to a valid `rcl_node_t`.
/// * `domain_id` must be NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rcl_node_get_domain_id(
    node: *const rcl_node_t,
    domain_id: *mut usize,
) -> rcl_ret_t {
    validate_not_null!(node, domain_id);
    let node_ref = &*node;
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    #[cfg(feature = "rmw-cffi")]
    {
        match resolve_session_and_domain(node_ref) {
            Some((_session, resolved)) => {
                // rcl's out-type is `size_t` (phase-492 W1.b).
                *domain_id = resolved as usize;
                RCL_RET_OK
            }
            None => RCL_RET_NOT_INIT,
        }
    }
    #[cfg(not(feature = "rmw-cffi"))]
    {
        let _ = node_ref;
        RCL_RET_UNSUPPORTED
    }
}

/// Expand `input_name` against this node's namespace and apply its remap
/// rules — what a topic or service name a caller builds at runtime will
/// actually become on the wire.
///
/// rcl's `rcl_node_resolve_name` without its allocator: the caller supplies
/// the output buffer, hence the distinct `rclc_` name.
/// Gap `c:node_resolve_name` records the
/// reason it was missing: our names are resolved at codegen/launch time,
/// so a C caller constructing one dynamically had no way to ask.
///
/// Forwards to `Executor::resolve_entity_name_for` — the identical call the
/// registration paths in `executor.rs` make for every publisher,
/// subscription, service and action. That is the point: this answers what
/// creating the entity WOULD do, not what a parallel implementation thinks
/// it would do.
///
/// `only_expand` is rcl's own parameter and carries rcl's meaning: `true`
/// applies ROS 2 name expansion (`~`, relative → FQN) and ignores remap
/// rules; `false` also applies them.
///
/// **Remaps live on the executor, so `only_expand == false` needs an
/// executor-bound node** (`rclc_executor_node_init`). On the legacy
/// `rclc_node_init_default` path this returns `RCL_RET_NOT_INIT` rather than
/// quietly expanding without the rules — silently dropping a routing rule is
/// the failure this whole campaign exists to stop, and the caller who wants
/// expansion alone can ask for it by passing `true`.
///
/// **Divergences from rcl, both forced:** no `rcl_allocator_t` (we have no
/// allocator, so the caller owns the buffer and `RCLC_RET_FULL` reports a
/// short one), and no `is_service` (it selects between rcl's topic- and
/// service-name VALIDATORS, which we do not ship; taking the argument and
/// ignoring it would be the inert-parameter defect the
/// adoption rule names).
///
/// # Safety
/// * `node` must be NULL or point to a valid `rcl_node_t`.
/// * `input_name` must be NULL or a valid NUL-terminated C string.
/// * `output_name` must be NULL or writable for `output_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclc_node_resolve_name(
    node: *const rcl_node_t,
    input_name: *const c_char,
    only_expand: bool,
    output_name: *mut c_char,
    output_size: usize,
) -> rcl_ret_t {
    validate_not_null!(node, input_name, output_name);
    let node_ref = &*node;
    validate_state!(node_ref, rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED);

    let Ok(source) = core::ffi::CStr::from_ptr(input_name).to_str() else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    if source.is_empty() {
        return RCL_RET_INVALID_ARGUMENT;
    }

    let name = inline_str(&node_ref.name, node_ref.name_len);
    if name.is_empty() {
        return RCL_RET_NOT_INIT;
    }
    let namespace = inline_str(&node_ref.namespace, node_ref.namespace_len);

    if only_expand {
        return match nros_node::names::expand_name(source, name, namespace) {
            Ok(expanded) => write_cstr_out(expanded.as_str(), output_name, output_size),
            Err(()) => RCL_RET_INVALID_ARGUMENT,
        };
    }

    // Remap rules live in the executor's table. No executor reachable means
    // the rules are unreadable, NOT absent — say so.
    if !node_ref.is_executor_bound() {
        return RCL_RET_NOT_INIT;
    }
    // issue 1386 — this arm used to be `node_ref_is_live(node_ref_of(node))`,
    // which minted a reference from the node and compared it against the same
    // counter: constant true, so the `RCLC_RET_STALE_NODE` it guarded could
    // never be returned. The reachable failure is the one the NEXT line makes
    // load-bearing: `get_executor` reinterprets `_opaque` as a live executor,
    // and `rclc_executor_fini` / `rclc_support_fini` leave it zeroed.
    // `RCL_RET_NOT_INIT` for the same reason the arm above gives it — the
    // remap table is UNREACHABLE from this node, not absent.
    if !crate::executor::executor_context_is_valid(node_ref.executor) {
        return RCL_RET_NOT_INIT;
    }
    let exec_mut = &mut *(node_ref.executor as *mut crate::executor::rclc_executor_t);
    let rust_exec = crate::executor::get_executor(exec_mut);
    match rust_exec.resolve_entity_name_for(name, namespace, source) {
        Ok(resolved) => write_cstr_out(resolved.as_str(), output_name, output_size),
        Err(()) => RCL_RET_INVALID_ARGUMENT,
    }
}

/// Resolve an entity's SOURCE name to the name that goes on the wire, for the
/// C entity-init paths that create their entity EAGERLY.
///
/// **Why this exists.** Most C entities are created at REGISTRATION, not at
/// init: `rclc_subscription_init` only records the request and
/// `rclc_executor_add_subscription_*` builds the entity — and that path resolves
/// the name (`executor.rs`, eight sites, `Executor::resolve_entity_name`).
/// Publishers and polling subscriptions have no registration step, so they
/// create inside `*_init` and never reached that seam. The result was a
/// namespaced node whose publisher and subscription, given the SAME string,
/// landed on DIFFERENT keys and never connected, and a launch
/// `<remap from= to=/>` that moved one and not the other — both returning
/// `RCL_RET_OK`. `TopicInfo::with_namespace` does not close it: the zenoh
/// keyexpr is built from `TopicInfo::name` alone (`keyexpr.rs::to_key`), so a
/// namespace attached beside an unexpanded name reaches nothing.
///
/// It resolves through the SAME two primitives every other path uses —
/// `Executor::resolve_entity_name_for` (expansion + this node's launch remap
/// table) and `nros_node::names::expand_name` — so the answer cannot drift
/// from what registering the entity would have produced. The nros-cpp CFFI
/// layer's `resolve_node_entity_name` is this function one crate over.
///
/// The two arms are a property of the NODE, not a choice:
///
/// * executor-bound node (`rclc_executor_node_init`) → expansion + remaps.
///   Identity comes from the executor's `NodeRecord` when it has one, because
///   that is the identity the remap table is KEYED on; the caller's struct is
///   the fallback, not the preference.
/// * legacy node (`rclc_node_init_default` / ~~`nros_node_init`~~) → expansion
///   only. There is no executor, and `declare_remap` is an executor call, so
///   there are no rules to drop — unlike `rclc_node_resolve_name`, which is
///   ASKED for the rules and must refuse when it cannot read them.
///
/// Returns `None` when the source name cannot be expanded (empty, a `~` with
/// no node name, or a result past `MAX_RESOLVED_NAME_LEN`). Callers surface
/// that as `RCL_RET_INVALID_ARGUMENT`; a name we cannot resolve must never
/// fall back to the raw spelling, which is the bug this closes.
///
/// # Safety
/// `node` must be an initialised `rcl_node_t`, and when it is executor-bound
/// its `executor` pointer must reference a live `rclc_executor_t`.
pub(crate) unsafe fn resolve_entity_name_on_node(
    node: &rcl_node_t,
    source: &str,
) -> Option<nros_node::names::ResolvedName> {
    let struct_name = inline_str(&node.name, node.name_len);
    let struct_ns = inline_str(&node.namespace, node.namespace_len);

    if !node.is_executor_bound() {
        return nros_node::names::expand_name(source, struct_name, struct_ns).ok();
    }

    let exec_mut = &mut *(node.executor as *mut crate::executor::rclc_executor_t);
    let rust_exec = crate::executor::get_executor(exec_mut);
    let id = nros_node::executor::node_record::NodeId::from_raw(node.node_id);
    // Clone out of the record so the immutable borrow ends before the resolve
    // call; `set_executor_node_identity` reads the same two strings for the
    // registration paths, which is why they are read from here and not from
    // the caller's struct.
    let record_identity = rust_exec
        .node(id)
        .map(|rec| (rec.name.clone(), rec.namespace.clone()));
    match record_identity {
        Some((name, ns)) => rust_exec
            .resolve_entity_name_for(name.as_str(), ns.as_str(), source)
            .ok(),
        None => rust_exec
            .resolve_entity_name_for(struct_name, struct_ns, source)
            .ok(),
    }
}

#[cfg(kani)]
mod verification {
    use super::*;
    use crate::error::*;

    #[kani::proof]
    #[kani::unwind(5)]
    fn node_init_null_ptrs() {
        let name = b"test\0";
        let ns = b"/\0";

        // NULL node → INVALID_ARGUMENT
        let mut support = crate::support::rclc_support_get_zero_initialized();
        assert_eq!(
            unsafe {
                rclc_node_init_default(
                    core::ptr::null_mut(),
                    name.as_ptr() as *const core::ffi::c_char,
                    ns.as_ptr() as *const core::ffi::c_char,
                    &support,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL support → INVALID_ARGUMENT
        let mut node = rcl_get_zero_initialized_node();
        assert_eq!(
            unsafe {
                rclc_node_init_default(
                    &mut node,
                    name.as_ptr() as *const core::ffi::c_char,
                    ns.as_ptr() as *const core::ffi::c_char,
                    core::ptr::null(),
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL name → INVALID_ARGUMENT
        assert_eq!(
            unsafe {
                rclc_node_init_default(
                    &mut node,
                    core::ptr::null(),
                    ns.as_ptr() as *const core::ffi::c_char,
                    &support,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );

        // NULL namespace → INVALID_ARGUMENT
        assert_eq!(
            unsafe {
                rclc_node_init_default(
                    &mut node,
                    name.as_ptr() as *const core::ffi::c_char,
                    core::ptr::null(),
                    &support,
                )
            },
            RCL_RET_INVALID_ARGUMENT,
        );
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn node_zero_initialized_state() {
        let node = rcl_get_zero_initialized_node();
        assert_eq!(node.state, rclc_node_state_t::RCLC_NODE_STATE_UNINITIALIZED);
        assert!(node.support.is_null());
    }
}

impl rcl_node_t {
    /// Get the node name as a string slice
    pub(crate) fn get_name_str(&self) -> &str {
        unsafe { core::str::from_utf8_unchecked(&self.name[..self.name_len]) }
    }

    /// Get the namespace as a string slice
    pub(crate) fn get_namespace_str(&self) -> &str {
        unsafe { core::str::from_utf8_unchecked(&self.namespace[..self.namespace_len]) }
    }

    /// Get the support context
    pub(crate) unsafe fn get_support(&self) -> Option<&rclc_support_t> {
        if self.support.is_null() {
            None
        } else {
            Some(&*self.support)
        }
    }

    /// Get the support context mutably
    ///
    /// This returns a mutable reference from an immutable pointer, which is
    /// intentional for C FFI where the node stores a const pointer but the
    /// support may need to be mutated.
    #[allow(clippy::mut_from_ref)]
    pub(crate) unsafe fn get_support_mut(&self) -> Option<&mut rclc_support_t> {
        if self.support.is_null() {
            None
        } else {
            Some(&mut *(self.support as *mut rclc_support_t))
        }
    }

    /// Does this node REACH an executor?
    ///
    /// True on a node bound via `rclc_executor_node_init`, false on one
    /// initialised via `rclc_node_init_default` / `rclc_node_init_ex` (the
    /// legacy support-based path, which reaches no executor at all).
    ///
    /// **This was ~~`is_multi_session`~~, and it also required `node_id != 0`**
    /// (issue 1384). The first node an executor builds takes slot 0 —
    /// `NodeId::PRIMARY`, which `tests/run/executor_param_node_keying.c`
    /// asserts in words — so a node bound through the very call that binds it
    /// read as a legacy node whenever it was the only one, which is the
    /// commonest shape in the tree. The predicate conflated "how many siblings
    /// does this node have" with "does this node reach an executor", and only
    /// the second question is the one its call sites ask: a node's right to
    /// read the remap table, or to reach its session, does not depend on how
    /// many siblings it has. The name went with the body, because nothing
    /// about a second node makes a session "multi" — `rclc_executor_node_init`
    /// leaves `support` NULL and routes through the executor whether there is
    /// one node or eight.
    ///
    /// ONE spelling, on purpose. `rclc_node_create_guard_condition` and
    /// `parameter.rs`'s node_key had each written their own
    /// `executor.is_null()` test beside this one, which is how two of the three
    /// were right while this one was wrong.
    #[inline]
    pub(crate) fn is_executor_bound(&self) -> bool {
        !self.executor.is_null()
    }
}

/// Phase 156 Sub-bug D — resolve the per-Node session + effective
/// domain id for entity-init paths. Branches on
/// `rcl_node_t::is_executor_bound`:
///   * Executor-bound: dereferences `node.executor`, walks the
///     NodeRecord table via [`Executor::node_session_mut`], pulls the
///     domain id from `node.domain_id_override` (or the executor's
///     support when the Node opted to inherit).
///   * Legacy: falls back to `node.get_support_mut` +
///     `support.get_session_mut`, mirrors the pre-Phase-156 dispatch.
///
/// The branch is the severe half of issue 1384. `rclc_executor_node_init`
/// leaves `support` NULL **on purpose**, so sending an executor-bound node down
/// the legacy arm reads a NULL support, answers `None`, and every C entity
/// created EAGERLY rather than at registration — `rclc_publisher_init_default`
/// and its QoS/options siblings, the polling subscription, `rclc_service_init`,
/// ~~`nros_client_init`~~ — failed `RCL_RET_NOT_INIT` before reaching the backend.
/// That is what the old `node_id != 0` term did to every single-node C image.
///
/// Returns `None` when any lookup fails so callers can map to
/// `RCL_RET_NOT_INIT`.
#[cfg(feature = "rmw-cffi")]
pub(crate) unsafe fn resolve_session_and_domain(
    node: &rcl_node_t,
) -> Option<(
    crate::executor::CLocked<'static, nros::internals::RmwSession>,
    u32,
)> {
    if node.is_executor_bound() {
        let exec_mut = &mut *(node.executor as *mut crate::executor::rclc_executor_t);
        let support_ptr = exec_mut.support;
        let mut rust_exec = crate::executor::get_executor(exec_mut);
        let node_id = nros_node::executor::node_record::NodeId::from_raw(node.node_id);
        let session: *mut nros::internals::RmwSession = rust_exec.node_session_mut(node_id)?;
        // SAFETY (phase-509 P9b): the session lives in the executor, used only
        // while the returned `CLocked` keeps `rust_exec`'s lock.
        let session = crate::executor::CLocked::new(session, Some(rust_exec));
        // Inherit from the SESSION when there is no support context. The old
        // `else { 0 }` silently put every entity on domain 0 while the session
        // itself was open on another domain -- the node liveliness token used
        // the configured domain and every publisher, subscriber and their
        // tokens used 0. Since the domain is the first element of every key
        // rmw_zenoh matches on, discovery simply never matched, with no error
        // anywhere (issue 0801).
        let domain_id = if node.domain_id_override != NROS_DOMAIN_ID_INHERIT {
            node.domain_id_override
        } else if !support_ptr.is_null() {
            // issue 0972 — decode, do not read the raw byte.
            resolve_domain_from_c_abi((*support_ptr).domain_id, session.domain_id())?
        } else {
            session.domain_id()
        };
        Some((session, domain_id))
    } else {
        let support_mut = node.get_support_mut()?;
        if support_mut.state != crate::support::rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED
        {
            return None;
        }
        // Prefer the SESSION's domain. `support.domain_id` is resolved from the
        // C ABI argument, where 0 means "unset" and resolves to 0 -- but the
        // session was opened from RmwConfig, which carries CONFIG_NROS_DOMAIN_ID.
        // When a caller leaves the C argument unset the two disagree, and every
        // entity lands on domain 0 while the node liveliness token uses the
        // configured domain. Discovery then never matches and nothing reports an
        // error, because the domain is just the first element of the key
        // (issue 0801).
        let raw_domain = support_mut.domain_id;
        let session: *mut nros::internals::RmwSession = support_mut.get_session_mut()?;
        // SAFETY: the support context's session is outside any executor.
        let session = crate::executor::CLocked::new(session, None);
        // issue 0972 — decode, do not read the raw byte.
        let domain_id = resolve_domain_from_c_abi(raw_domain, session.domain_id())?;
        Some((session, domain_id))
    }
}

#[cfg(test)]
mod fqn_tests {
    use super::*;
    extern crate alloc;
    use alloc::{string::String, vec};

    fn join(name: &[u8], ns: &[u8], cap: usize) -> (rcl_ret_t, String, usize) {
        let mut buf = vec![0u8; cap.max(1)];
        let mut out_len = 0usize;
        let ret = unsafe {
            rclc_get_fully_qualified_name(
                name.as_ptr() as *const c_char,
                ns.as_ptr() as *const c_char,
                buf.as_mut_ptr() as *mut c_char,
                cap,
                &mut out_len,
            )
        };
        let text = String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(0)])
            .into_owned();
        (ret, text, out_len)
    }

    /// The three cases that separate a correct join from a plausible one. The
    /// root collapse is the one a hand-rolled `sprintf("%s/%s")` gets wrong.
    #[test]
    fn joins_the_two_halves_a_visitor_hands_out() {
        for (ns, want) in [
            (&b"/\0"[..], "/talker"),
            (&b"/robot\0"[..], "/robot/talker"),
            // Absolute even when the caller's namespace is not spelled that way.
            (&b"robot/arm\0"[..], "/robot/arm/talker"),
            (&b"\0"[..], "/talker"),
        ] {
            let (ret, text, len) = join(b"talker\0", ns, 64);
            assert_eq!(ret, RCL_RET_OK, "ns={ns:?}");
            assert_eq!(text, want, "ns={ns:?}");
            assert_eq!(len, want.len(), "out_len must exclude the terminator");
        }
    }

    /// A too-small buffer must SAY how much is needed, or a caller cannot
    /// retry without guessing.
    #[test]
    fn a_short_buffer_reports_the_length_it_wanted() {
        let (ret, _, len) = join(b"talker\0", b"/robot\0", 4);
        assert_eq!(ret, RCLC_RET_FULL);
        assert_eq!(len, "/robot/talker".len());
        // And the boundary: exactly the text plus its terminator fits.
        let (ret, text, _) = join(b"talker\0", b"/robot\0", "/robot/talker".len() + 1);
        assert_eq!(ret, RCL_RET_OK);
        assert_eq!(text, "/robot/talker");
        let (ret, _, _) = join(b"talker\0", b"/robot\0", "/robot/talker".len());
        assert_eq!(
            ret, RCLC_RET_FULL,
            "no room for the terminator is still too small"
        );
    }

    #[test]
    fn a_null_argument_is_rejected_rather_than_dereferenced() {
        let mut buf = [0u8; 32];
        let mut n = 0usize;
        let ret = unsafe {
            rclc_get_fully_qualified_name(
                core::ptr::null(),
                c"/".as_ptr(),
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                &mut n,
            )
        };
        assert_eq!(ret, RCL_RET_INVALID_ARGUMENT);
    }
}

#[cfg(test)]
mod node_ref_tests {
    use super::*;

    /// issue 0972 — the C ABI `domain_id` byte is an ENCODING, not a domain.
    ///
    /// Both entity-resolution sites used to read it raw and compare against 0.
    /// The regression that matters is `NROS_DOMAIN_ID_EXPLICIT_ZERO`: it is 255,
    /// so `!= 0` was true and 255 was used AS the domain — not merely the wrong
    /// domain, but one outside the legal ROS range (0..=232). A caller asking
    /// for the default domain got an impossible one, silently, because a domain
    /// is just the first element of the discovery key (issue 0801).
    #[test]
    fn explicit_zero_resolves_to_domain_zero_not_255() {
        // The session is on a different domain, so a fallback would be visible.
        assert_eq!(
            resolve_domain_from_c_abi(crate::support::NROS_DOMAIN_ID_EXPLICIT_ZERO, 7),
            Some(0),
            "explicit-zero must mean domain 0, not the sentinel's own value"
        );
    }

    /// Plain 0 is UNSET and must defer to the session. This half was already
    /// correct; it is pinned so a future simplification cannot collapse the two
    /// meanings back together.
    #[test]
    fn unset_defers_to_the_session_domain() {
        assert_eq!(resolve_domain_from_c_abi(0, 7), Some(7));
        assert_eq!(resolve_domain_from_c_abi(0, 0), Some(0));
    }

    /// An ordinary domain passes through unchanged.
    #[test]
    fn an_explicit_domain_wins_over_the_session() {
        assert_eq!(resolve_domain_from_c_abi(5, 7), Some(5));
        assert_eq!(resolve_domain_from_c_abi(232, 7), Some(232));
    }

    /// issue 0972 follow-up — the ROS domain space caps at 232, so a byte above
    /// it is not a domain and must not become one.
    ///
    /// `baked_domain_from_c_abi` deliberately does not range-check (its
    /// docstring defers that to `ExecutorConfig::try_resolve`), and this
    /// resolver does not go through `try_resolve` — it feeds entity keyexprs
    /// directly. Without this guard 233..=254 were ASSIGNED as domains:
    /// unroutable, and silent, because the domain is just the first element of
    /// the discovery key (issue 0801). Refusing is the loud option available
    /// here; the caller turns `None` into a failed entity creation.
    #[test]
    fn a_domain_above_the_ros_maximum_is_refused_not_assigned() {
        for raw in [233u8, 240, 254] {
            assert_eq!(
                resolve_domain_from_c_abi(raw, 7),
                None,
                "domain {raw} exceeds the ROS maximum and must not be assigned"
            );
        }
        // The boundary itself is legal and must still pass.
        assert_eq!(resolve_domain_from_c_abi(232, 7), Some(232));
        // 255 is the explicit-zero SENTINEL, not an out-of-range domain — it
        // must keep decoding to 0 rather than being caught by the range guard.
        assert_eq!(
            resolve_domain_from_c_abi(crate::support::NROS_DOMAIN_ID_EXPLICIT_ZERO, 7),
            Some(0)
        );
    }

    /// The two meanings of "zero" are distinguishable — which is the whole
    /// point of the sentinel, and what reading the raw byte threw away.
    #[test]
    fn explicit_zero_and_unset_are_not_the_same_input() {
        let session = 9;
        assert_ne!(
            resolve_domain_from_c_abi(crate::support::NROS_DOMAIN_ID_EXPLICIT_ZERO, session),
            resolve_domain_from_c_abi(0, session),
        );
    }

    /// phase-379 W4 — a reference minted before `rcl_node_fini` stops
    /// resolving after it.
    ///
    /// This is the whole behavioural change. Before W4 the entity held a
    /// `*const rcl_node_t` that nothing dereferenced, so "finalise the node,
    /// then finalise its publisher" succeeded silently and the teardown-order
    /// obligation the C API places on the caller was unenforceable.
    #[test]
    fn retiring_a_slot_invalidates_references_minted_against_it() {
        // Slot 3 rather than 0: the primary node is the legacy path and the
        // interesting case is a bound one.
        let id = 3u8;
        let before = rclc_node_ref_t {
            node_id: id,
            executor_bound: true,
            generation: current_generation(id),
        };
        assert!(node_ref_is_live(before), "a fresh reference must resolve");

        retire_generation(id);
        assert!(
            !node_ref_is_live(before),
            "a reference minted before the slot was retired must stop resolving"
        );

        let after = rclc_node_ref_t {
            node_id: id,
            executor_bound: true,
            generation: current_generation(id),
        };
        assert!(node_ref_is_live(after), "the rebound slot issues live refs");
        assert_ne!(
            before.generation, after.generation,
            "retiring must change the generation, or nothing is detectable"
        );
    }

    /// `generation == 0` is reserved, so a zeroed struct never resolves.
    ///
    /// A zeroed handle is the commonest C mistake, and it is exactly the shape
    /// `calloc`, a `static`, and `memset` all produce.
    #[test]
    fn a_zeroed_reference_is_never_live() {
        let zeroed = rclc_node_ref_t {
            node_id: 0,
            executor_bound: false,
            generation: 0,
        };
        assert!(!zeroed.is_bound());
        assert!(!node_ref_is_live(zeroed));
        assert!(!node_ref_is_live(rclc_node_ref_t::none()));
    }

    /// The wrap never lands on 0, because 0 means "unbound".
    #[test]
    fn generation_wrap_skips_the_reserved_value() {
        let id = (nros_node::config::MAX_NODES - 1) as u8;
        NODE_GENERATIONS[id as usize].store(u32::MAX, core::sync::atomic::Ordering::Release);
        retire_generation(id);
        assert_ne!(
            current_generation(id),
            0,
            "wrapping past u32::MAX must skip 0, or a zeroed struct would resolve"
        );
    }
}

// ============================================================================
// phase-417 W5.c tests
// ============================================================================

#[cfg(test)]
mod accessor_tests {
    use super::*;

    /// phase-417 stage 3 — the `fini` idempotence sweep (the reported site was
    /// `rcl_guard_condition_fini`; this is its sibling). `rcl/src/rcl/node.c` @
    /// humble: `if (!node->impl) { // Repeat calls to fini or calling fini on a
    /// zero initialized node is ok. return RCL_RET_OK; }`. Ours returned
    /// `RCL_RET_NOT_INIT`.
    #[test]
    fn node_fini_is_idempotent() {
        unsafe {
            let mut node = rcl_get_zero_initialized_node();
            assert_eq!(
                rcl_node_fini(&mut node),
                RCL_RET_OK,
                "fini on a zero-initialised node is not an error"
            );

            node.state = rclc_node_state_t::RCLC_NODE_STATE_SHUTDOWN;
            assert_eq!(
                rcl_node_fini(&mut node),
                RCL_RET_OK,
                "a repeated fini is not an error"
            );

            assert_eq!(
                rcl_node_fini(ptr::null_mut()),
                RCL_RET_INVALID_ARGUMENT,
                "a NULL pointer is still an argument error, as in rcl"
            );
        }
    }

    /// A node on the legacy (`rclc_node_init_default`) path: initialised, not bound
    /// to an executor.
    fn unbound_node(name: &str, namespace: &str) -> rcl_node_t {
        let mut node = rcl_node_t::default();
        node.name[..name.len()].copy_from_slice(name.as_bytes());
        node.name_len = name.len();
        node.namespace[..namespace.len()].copy_from_slice(namespace.as_bytes());
        node.namespace_len = namespace.len();
        node.state = rclc_node_state_t::RCLC_NODE_STATE_INITIALIZED;
        node
    }

    fn read_out(buf: &[u8]) -> &str {
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        core::str::from_utf8(&buf[..nul]).unwrap()
    }

    #[test]
    fn is_valid_tracks_the_node_state() {
        let mut node = unbound_node("talker", "/");
        assert!(unsafe { rcl_node_is_valid(&node) });

        assert_eq!(unsafe { rcl_node_fini(&mut node) }, RCL_RET_OK);
        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "a finalised node is not usable"
        );

        assert!(!unsafe { rcl_node_is_valid(core::ptr::null()) });
        assert!(!unsafe { rcl_node_is_valid(&rcl_node_t::default()) });
    }

    /// phase-417 stage 3, ledger row `c:node_is_valid` — what separates
    /// `rcl_node_is_valid` from `rcl_node_is_valid_except_context`.
    ///
    /// `rclc_support_fini` drops the inline session, zeroes `_opaque` and marks
    /// the SUPPORT shut down while touching no node. The node keeps reading
    /// `INITIALIZED`, so a predicate that reads only the node's own state says
    /// TRUE over a dropped session — the ported guard passes and the next
    /// publish dereferences the zeroed `_opaque`.
    #[test]
    fn a_node_over_a_finalised_support_is_not_valid() {
        let mut support = crate::support::rclc_support_get_zero_initialized();
        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED;

        let mut node = unbound_node("talker", "/");
        node.support = &support;
        assert!(
            unsafe { rcl_node_is_valid(&node) },
            "a node over a live support is usable"
        );

        // What `rclc_support_fini` leaves behind, without needing an RMW.
        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_SHUTDOWN;
        support._opaque = [0u64; crate::constants::SESSION_OPAQUE_U64S];
        assert!(
            !unsafe { crate::support::rclc_support_is_valid(&support) },
            "precondition: the support predicate must already know"
        );
        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "rcl_node_is_valid is false once the node's CONTEXT is invalid"
        );

        // And an uninitialised context is no context either.
        let never_started = crate::support::rclc_support_get_zero_initialized();
        node.support = &never_started;
        assert!(!unsafe { rcl_node_is_valid(&node) });
    }

    /// A support context that has been opened, with no RMW behind it. Enough
    /// for every predicate that reads STATE rather than `_opaque`.
    fn live_support() -> crate::support::rclc_support_t {
        let mut support = crate::support::rclc_support_get_zero_initialized();
        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED;
        support
    }

    /// An executor over that support, in the state `rclc_executor_init` leaves.
    /// Boxed because the struct carries the inline executor storage.
    fn live_executor(
        support: *const crate::support::rclc_support_t,
    ) -> std::boxed::Box<crate::executor::rclc_executor_t> {
        let mut executor =
            std::boxed::Box::new(crate::executor::rclc_executor_get_zero_initialized_executor());
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
        executor.support = support;
        executor
    }

    /// The shape `rclc_executor_node_init` builds: `support` NULL on purpose,
    /// the context reachable only through the executor.
    fn bound_node(
        name: &str,
        node_id: u8,
        executor: *const crate::executor::rclc_executor_t,
    ) -> rcl_node_t {
        let mut node = unbound_node(name, "/");
        node.support = ptr::null();
        node.node_id = node_id;
        node.executor = executor;
        node
    }

    /// issue 1386 — an EXECUTOR-bound node has a context too, and until this
    /// fix nothing asked about it.
    ///
    /// The arm that stood here was `node_ref_is_live(node_ref_of(node))`: it
    /// minted a reference from the node and compared it against the same
    /// counter, so it was constant true for any in-range slot. Every assertion
    /// below that expects `false` therefore FAILS on the pre-fix tree — this
    /// test is the negative control for the whole change.
    ///
    /// Both halves of the context fail independently, so both are exercised:
    /// `rclc_support_fini` touches neither node nor executor, and
    /// `rclc_executor_fini` touches neither node nor support.
    #[test]
    fn is_valid_reads_an_executor_bound_nodes_context_through_its_executor() {
        let mut support = live_support();
        let mut executor = live_executor(&support);
        let node = bound_node("talker", 1, &*executor);

        assert!(
            unsafe { rcl_node_is_valid(&node) },
            "a bound node over a live executor and a live support is usable"
        );

        // What `rclc_support_fini` leaves behind: the session is dropped and
        // `_opaque` zeroed, while node and executor are untouched.
        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_SHUTDOWN;
        support._opaque = [0u64; crate::constants::SESSION_OPAQUE_U64S];
        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "a bound node over a finalised SUPPORT is not valid — rcl's \
             \"rcl_shutdown has been called since the node has been initialized\""
        );

        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED;
        assert!(
            unsafe { rcl_node_is_valid(&node) },
            "precondition: nothing else is holding the answer down"
        );

        // What `rclc_executor_fini` leaves behind: `_opaque` zeroed, state
        // SHUTDOWN, `support` nulled — the support object itself is still live.
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN;
        executor.support = ptr::null();
        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "a bound node over a finalised EXECUTOR is not valid — that storage \
             is what the next `get_executor` would reinterpret"
        );

        // A SPINNING executor is a live one: a node asked about from inside a
        // callback must not read invalid.
        executor.support = &support;
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_SPINNING;
        assert!(
            unsafe { rcl_node_is_valid(&node) },
            "SPINNING is a usable executor, not a finalised one"
        );
    }

    /// The context question does not depend on how many nodes share the
    /// executor, so the PRIMARY slot is asked it too.
    ///
    /// The pre-fix arm was reached only behind ~~`is_multi_session()`~~, which also
    /// requires `node_id != 0` — that predicate's own defect is issue 1384, and
    /// this fix does not depend on it: `rcl_node_is_valid` no longer reads it.
    #[test]
    fn the_context_question_reaches_the_primary_slot_too() {
        let mut support = live_support();
        let executor = live_executor(&support);
        let node = bound_node("primary", 0, &*executor);

        assert!(unsafe { rcl_node_is_valid(&node) });

        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_SHUTDOWN;
        assert!(
            !unsafe { crate::support::rclc_support_is_valid(&support) },
            "precondition: the support predicate must already know"
        );
        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "slot 0 is a node like any other; its context can die the same way"
        );
    }

    /// issue 1386's own probe, reproduced — and the boundary of what this
    /// predicate claims.
    ///
    /// C has no move semantics: `rcl_node_t copy = original;` is legal and
    /// silent, and after `rcl_node_fini(&original)` the copy still reads
    /// `INITIALIZED` over a live context. `rcl_node_is_valid(&copy)` answers
    /// TRUE — it did before this fix and it does after, because a copy carries
    /// no evidence that its original was finalised and upstream's
    /// `rcl_node_t` copy carries none either. The doc says so now instead of
    /// claiming the generation catches it.
    ///
    /// What DOES catch the class is a reference STORED before the fini, which
    /// is the other half of this test.
    #[test]
    fn a_copy_of_a_finalised_node_reads_valid_and_the_stored_reference_is_what_catches_it() {
        let support = live_support();
        let executor = live_executor(&support);
        // Slot 2: `node_ref_tests` retires slot 3 and the wrap test retires
        // MAX_NODES-1, and `NODE_GENERATIONS` is one process-wide static.
        let mut node = bound_node("second", 2, &*executor);

        // The reference an entity mints when it is created on this node.
        let stored = unsafe { node_ref_of(&node) };
        assert!(
            node_ref_is_live(stored),
            "precondition: a reference minted on a live node resolves"
        );
        assert!(unsafe { rcl_node_is_valid(&node) });

        // What a C caller writes, and what nothing can stop them writing.
        let copy: rcl_node_t = unsafe { ptr::read(&node) };

        assert_eq!(unsafe { rcl_node_fini(&mut node) }, RCL_RET_OK);

        assert!(
            !unsafe { rcl_node_is_valid(&node) },
            "the ORIGINAL knows: its own state field says SHUTDOWN"
        );
        assert!(
            unsafe { rcl_node_is_valid(&copy) },
            "the COPY does not, and this predicate does not pretend to — \
             issue 1386 measured exactly this, and so does upstream rcl"
        );
        assert!(
            !node_ref_is_live(stored),
            "the STORED reference is what catches it: `rcl_node_fini` retired \
             the slot, so every entity holding one fails its own fini"
        );
    }

    /// The FQN is namespace + name, normalised by the SAME seam entity names
    /// go through. The root-namespace collapse is the case a hand-written
    /// `push(ns); push('/'); push(name)` gets wrong: it yields `//talker`.
    #[test]
    fn fully_qualified_name_composes_namespace_and_name() {
        for (ns, expected) in [
            ("/", "/talker"),
            ("", "/talker"),
            ("/sensing", "/sensing/talker"),
            // A namespace written without its leading slash normalises, the
            // same way it does for every topic on this node.
            ("sensing", "/sensing/talker"),
            ("/sensing/", "/sensing/talker"),
        ] {
            let node = unbound_node("talker", ns);
            let mut buf = [0u8; 64];
            let mut out_len = usize::MAX;
            assert_eq!(
                unsafe {
                    rclc_node_get_fully_qualified_name(
                        &node,
                        buf.as_mut_ptr() as *mut c_char,
                        buf.len(),
                        &mut out_len,
                    )
                },
                RCL_RET_OK,
                "namespace {ns:?}"
            );
            assert_eq!(read_out(&buf), expected, "namespace {ns:?}");
            // issue 1169 fixed the arity; `out_len` is the parameter the two
            // definitions had DISAGREED about, so it is the one worth asserting
            // rather than passing. It reports the FQN's length without the
            // terminator.
            assert_eq!(out_len, expected.len(), "out_len for namespace {ns:?}");
        }
    }

    /// A short buffer is an error, never a truncated name. A truncated FQN
    /// names a different node.
    #[test]
    fn fully_qualified_name_refuses_a_short_buffer() {
        let node = unbound_node("talker", "/sensing");
        // "/sensing/talker" is 15 bytes + NUL.
        let mut exact = [0u8; 16];
        let mut out_len = usize::MAX;
        assert_eq!(
            unsafe {
                rclc_node_get_fully_qualified_name(
                    &node,
                    exact.as_mut_ptr() as *mut c_char,
                    exact.len(),
                    &mut out_len,
                )
            },
            RCL_RET_OK
        );
        assert_eq!(read_out(&exact), "/sensing/talker");
        assert_eq!(out_len, 15);

        let mut short = [0xAAu8; 15];
        let mut short_len = usize::MAX;
        assert_eq!(
            unsafe {
                rclc_node_get_fully_qualified_name(
                    &node,
                    short.as_mut_ptr() as *mut c_char,
                    short.len(),
                    &mut short_len,
                )
            },
            RCLC_RET_FULL
        );
        assert!(
            short.iter().all(|&b| b == 0xAA),
            "a refused write must leave the caller's buffer untouched"
        );
        // The FULL path still reports the size, which is the whole point of
        // `out_len`: a caller that gets RCLC_RET_FULL learns how big a buffer to
        // bring back. Returning FULL and leaving `out_len` untouched would make
        // the error unactionable, and nothing else asserts this.
        assert_eq!(
            short_len, 15,
            "RCLC_RET_FULL must still report the length the caller needs"
        );

        // `out_len` is documented optional and the implementation branches on
        // NULL. Issue 1169's fix passes NULL at every site, which makes it
        // compile; keeping one such call here keeps that branch covered now
        // that the other two carry a real out-parameter.
        let mut ok_buf = [0u8; 64];
        assert_eq!(
            unsafe {
                rclc_node_get_fully_qualified_name(
                    &node,
                    ok_buf.as_mut_ptr() as *mut c_char,
                    ok_buf.len(),
                    core::ptr::null_mut(),
                )
            },
            RCL_RET_OK,
            "a NULL out_len is legal and must not be written through"
        );
        assert_eq!(read_out(&ok_buf), "/sensing/talker");
    }

    /// `only_expand` applies ROS 2 name expansion and nothing else, which is
    /// answerable without an executor.
    #[test]
    fn resolve_name_expands_against_the_nodes_namespace() {
        let node = unbound_node("filter", "/sensing");
        for (input, expected) in [
            ("/scan", "/scan"),
            ("scan", "/sensing/scan"),
            ("~/points", "/sensing/filter/points"),
        ] {
            let mut buf = [0u8; 64];
            let input_c = alloc_cstr(input);
            assert_eq!(
                unsafe {
                    rclc_node_resolve_name(
                        &node,
                        input_c.as_ptr() as *const c_char,
                        true,
                        buf.as_mut_ptr() as *mut c_char,
                        buf.len(),
                    )
                },
                RCL_RET_OK,
                "input {input:?}"
            );
            assert_eq!(read_out(&buf), expected, "input {input:?}");
        }
    }

    /// Remap rules live on the executor. Asking for them on a node that is
    /// not executor-bound must FAIL rather than quietly returning the
    /// expansion — a silently dropped routing rule is the failure class this
    /// campaign exists to stop.
    #[test]
    fn resolve_name_refuses_remaps_it_cannot_read() {
        let node = unbound_node("filter", "/sensing");
        let input_c = alloc_cstr("scan");
        let mut buf = [0xAAu8; 64];
        assert_eq!(
            unsafe {
                rclc_node_resolve_name(
                    &node,
                    input_c.as_ptr() as *const c_char,
                    false,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                )
            },
            RCL_RET_NOT_INIT
        );
        assert!(
            buf.iter().all(|&b| b == 0xAA),
            "the refusal must not look like a successful expansion"
        );
    }

    /// issue 1386 — the arm that REPLACED the tautological stale-node check,
    /// and the reason it is not merely cosmetic.
    ///
    /// The next statement after this guard is
    /// `get_executor(executor)`, which reinterprets that storage
    /// as a live `CExecutor`. `rclc_executor_fini` zeroes it. The pre-fix guard
    /// was constant true, so this input walked straight into that
    /// reinterpretation; the fix answers `RCL_RET_NOT_INIT` — the same verdict
    /// the un-bound node above gets, for the same reason: the remap table is
    /// unreachable, not absent.
    #[test]
    fn resolve_name_refuses_a_finalised_executors_remap_table() {
        let support = live_support();
        let mut executor = live_executor(&support);
        let node = bound_node("filter", 1, &*executor);

        // What `rclc_executor_fini` leaves behind.
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_SHUTDOWN;
        executor.support = ptr::null();

        let input_c = alloc_cstr("scan");
        let mut buf = [0xAAu8; 64];
        assert_eq!(
            unsafe {
                rclc_node_resolve_name(
                    &node,
                    input_c.as_ptr() as *const c_char,
                    false,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                )
            },
            RCL_RET_NOT_INIT
        );
        assert!(
            buf.iter().all(|&b| b == 0xAA),
            "the refusal must not look like a successful resolution"
        );
    }

    #[test]
    fn resolve_name_refuses_null_and_empty_input() {
        let node = unbound_node("filter", "/sensing");
        let mut buf = [0u8; 64];
        let empty = alloc_cstr("");
        assert_eq!(
            unsafe {
                rclc_node_resolve_name(
                    &node,
                    core::ptr::null(),
                    true,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                )
            },
            RCL_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            unsafe {
                rclc_node_resolve_name(
                    &node,
                    empty.as_ptr() as *const c_char,
                    true,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len(),
                )
            },
            RCL_RET_INVALID_ARGUMENT
        );
    }

    /// The domain is not readable from a node with no session behind it.
    /// `0` is a legal domain, so it must not stand in for "unknown".
    #[test]
    fn domain_id_on_a_session_less_node_is_reported_not_guessed() {
        let node = unbound_node("talker", "/");
        let mut domain: usize = 0xFFFF;
        let rc = unsafe { rcl_node_get_domain_id(&node, &mut domain) };
        assert_ne!(rc, RCL_RET_OK);
        assert_eq!(domain, 0xFFFF, "a failed read must not write the out-param");

        assert_eq!(
            unsafe { rcl_node_get_domain_id(&node, core::ptr::null_mut()) },
            RCL_RET_INVALID_ARGUMENT
        );
        assert_eq!(
            unsafe { rcl_node_get_domain_id(core::ptr::null(), &mut domain) },
            RCL_RET_INVALID_ARGUMENT
        );
    }

    /// `inline_str` stops at the first NUL AND at the buffer bound, because a
    /// caller-built struct can disagree with itself.
    #[test]
    fn inline_str_is_bounded_by_both_the_length_and_the_nul() {
        let mut buf = [0u8; 8];
        buf[..3].copy_from_slice(b"abc");
        assert_eq!(inline_str(&buf, 3), "abc");
        // A length past the NUL still stops at the NUL.
        assert_eq!(inline_str(&buf, 8), "abc");
        // A length past the buffer is clamped rather than read out of bounds.
        assert_eq!(inline_str(&buf, 999), "abc");
    }

    // ========================================================================
    // issue 1384 — the executor-bound predicate
    // ========================================================================

    /// An executor whose `_opaque` holds a live `CExecutor`, built exactly as
    /// `rclc_executor_init` builds one except that the session pointer is NULL.
    ///
    /// Name resolution never touches the session: `declare_remap`,
    /// `node_builder(..).build()` (which returns slot 0 without consulting a
    /// session when no `.rmw()` override is given) and `resolve_entity_name_for`
    /// are all table work. The eager-entity path DOES touch it, and that half is
    /// asserted from C instead — `tests/run/executor_bound_node.c`, against the
    /// stub RMW backend, because a session is what it is about.
    ///
    /// The executor is never dropped: it is written into a `[u64; N]`, which
    /// carries no destructor. That is the same lifetime the C API gives it.
    fn executor_with_null_session() -> std::boxed::Box<crate::executor::rclc_executor_t> {
        let mut executor =
            std::boxed::Box::new(crate::executor::rclc_executor_get_zero_initialized_executor());
        let sizing = nros_node::ExecutorSizing::DEFAULT;
        unsafe {
            let inline = executor._opaque.as_mut_ptr() as *mut nros_node::ExecutorInlineStorage;
            let backing: &'static mut [core::mem::MaybeUninit<u64>] =
                core::slice::from_raw_parts_mut((*inline).backing.as_mut_ptr(), sizing.u64_len());
            let rust_exec = crate::executor::CExecutor::from_session_ptr_in(
                core::ptr::null_mut(),
                backing,
                sizing,
            );
            core::ptr::write(
                executor._opaque.as_mut_ptr() as *mut crate::executor::CExecutor,
                rust_exec,
            );
        }
        executor.max_handles = 8;
        executor.state = crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED;
        // A real executor always carries a support object, and since issue 1386
        // `rcl_node_is_valid` / `rclc_node_resolve_name` ask it whether the
        // node's CONTEXT is alive (rcl: "rcl_shutdown has been called since the
        // node was initialized"). The session pointer stays NULL — that is what
        // this harness is for — but an executor with no support at all is a
        // shape no image produces, and leaving it so would make these tests
        // measure 1386's refusal instead of 1384's predicate. Leaked: a test
        // fixture that must outlive the executor pointing at it.
        let support = std::boxed::Box::leak(std::boxed::Box::new(crate::support::rclc_support_t {
            state: crate::support::rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED,
            ..Default::default()
        }));
        executor.support = support as *mut crate::support::rclc_support_t;
        executor
    }

    /// Bind a node through the real entry point, so the slot a caller actually
    /// gets is the slot under test.
    fn bind_node(
        executor: &mut crate::executor::rclc_executor_t,
        name: &str,
        namespace: &str,
    ) -> rcl_node_t {
        let mut node = rcl_get_zero_initialized_node();
        let mut opts = rcl_node_options_t::default();
        opts.namespace[..namespace.len()].copy_from_slice(namespace.as_bytes());
        opts.namespace_len = namespace.len();
        let name_c = alloc_cstr(name);
        assert_eq!(
            unsafe {
                crate::executor::rclc_executor_node_init(
                    executor,
                    &mut node,
                    name_c.as_ptr() as *const c_char,
                    &opts,
                )
            },
            RCL_RET_OK,
            "binding {name:?} to the executor"
        );
        node
    }

    fn resolve_name(
        node: &rcl_node_t,
        input: &str,
        only_expand: bool,
    ) -> (rcl_ret_t, std::string::String) {
        let input_c = alloc_cstr(input);
        let mut buf = [0u8; 128];
        let rc = unsafe {
            rclc_node_resolve_name(
                node,
                input_c.as_ptr() as *const c_char,
                only_expand,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
            )
        };
        (rc, std::string::String::from(read_out(&buf)))
    }

    /// Declare the two rules both remap tests read, one per node.
    fn declare_remaps(executor: &mut crate::executor::rclc_executor_t) {
        unsafe {
            let mut rust_exec = crate::executor::get_executor(executor);
            rust_exec
                .declare_remap("filter", "/sensing", "/sensing/scan", "/wire/primary")
                .expect("remap table has room");
            rust_exec
                .declare_remap("shaper", "/sensing", "/sensing/scan", "/wire/second")
                .expect("remap table has room");
        }
    }

    /// The FIRST node an executor builds takes slot 0. The whole issue turns on
    /// that, so it is asserted here as well as in
    /// `tests/run/executor_param_node_keying.c` — a Rust test that ASSUMED it
    /// and a C test that asserts it would drift apart in silence.
    #[test]
    fn the_first_executor_bound_node_takes_slot_zero_and_is_bound() {
        let mut executor = executor_with_null_session();
        let primary = bind_node(&mut executor, "filter", "/sensing");
        let second = bind_node(&mut executor, "shaper", "/sensing");

        assert_eq!(
            primary.node_id, 0,
            "the first node built is the primary slot"
        );
        assert_eq!(second.node_id, 1);
        assert!(
            !primary.executor.is_null() && !second.executor.is_null(),
            "both nodes reach the executor that built them"
        );
        // The predicate is about REACH, not about how many siblings a node has.
        // `node_id != 0` made this false for the primary node, which is the
        // commonest shape in the tree (issue 1384).
        assert!(
            primary.is_executor_bound(),
            "a node bound through rclc_executor_node_init reaches an executor, slot 0 included"
        );
        assert!(second.is_executor_bound());
        // A legacy node reaches none, and must keep answering so.
        assert!(!unbound_node("legacy", "/").is_executor_bound());

        assert!(unsafe { rcl_node_is_valid(&primary) });
        assert!(unsafe { rcl_node_is_valid(&second) });
    }

    /// `rclc_node_resolve_name(only_expand = false)` is ASKED for the remap
    /// rules, so it must read them for every node that reaches an executor. The
    /// primary node answered `RCL_RET_NOT_INIT` — the reported symptom of issue
    /// 1384, and the mildest of its three outcomes.
    #[test]
    fn resolve_name_reads_the_remap_table_for_both_slots() {
        let mut executor = executor_with_null_session();
        let primary = bind_node(&mut executor, "filter", "/sensing");
        let second = bind_node(&mut executor, "shaper", "/sensing");
        declare_remaps(&mut executor);

        // The ANSWER, not just the status: a node whose rules were unreadable
        // could also return OK with the plain expansion, which is the silent
        // half of this defect.
        assert_eq!(
            resolve_name(&primary, "scan", false),
            (RCL_RET_OK, std::string::String::from("/wire/primary")),
            "the primary node's remap rule must be applied, not dropped"
        );
        assert_eq!(
            resolve_name(&second, "scan", false),
            (RCL_RET_OK, std::string::String::from("/wire/second"))
        );

        // `only_expand` is answerable without the table and must not have moved.
        assert_eq!(
            resolve_name(&primary, "scan", true),
            (RCL_RET_OK, std::string::String::from("/sensing/scan"))
        );
    }

    /// The UNMASKING trap (issue 1384's third row). `resolve_entity_name_on_node`
    /// runs BEFORE the session lookup at all four of its call sites, so while the
    /// session predicate was also wrong this silently dropped the primary node's
    /// remap table behind the louder `RCL_RET_NOT_INIT`. Fixing the session arm
    /// ALONE would have turned a loud failure into a publisher and a
    /// subscription, given the same string, landing on different wire names.
    ///
    /// Asserts the RESOLVED NAME, never a return code: an unremapped name is
    /// exactly what "success" looks like when this regresses.
    #[test]
    fn entity_names_carry_the_remap_table_for_both_slots() {
        let mut executor = executor_with_null_session();
        let primary = bind_node(&mut executor, "filter", "/sensing");
        let second = bind_node(&mut executor, "shaper", "/sensing");
        declare_remaps(&mut executor);

        let primary_name = unsafe { resolve_entity_name_on_node(&primary, "scan") }
            .expect("an expandable name resolves");
        assert_eq!(
            primary_name.as_str(),
            "/wire/primary",
            "the primary node's entities must go on the wire REMAPPED; the expansion \
             /sensing/scan is what the dropped-table bug produces"
        );

        let second_name = unsafe { resolve_entity_name_on_node(&second, "scan") }
            .expect("an expandable name resolves");
        assert_eq!(second_name.as_str(), "/wire/second");

        // A legacy node reaches no executor, so there are no rules to drop — it
        // expands, and says nothing about remaps. Unchanged by the fix, and
        // asserted so the fix cannot become "make every node read some table".
        let legacy = unbound_node("filter", "/sensing");
        let legacy_name =
            unsafe { resolve_entity_name_on_node(&legacy, "scan") }.expect("expandable");
        assert_eq!(legacy_name.as_str(), "/sensing/scan");
    }

    /// Test-only NUL-terminated byte buffer. The crate is `no_std` but its
    /// test profile is hosted, so a `Vec` is available here and nowhere in
    /// the shipped code.
    fn alloc_cstr(s: &str) -> std::vec::Vec<u8> {
        let mut v = std::vec::Vec::with_capacity(s.len() + 1);
        v.extend_from_slice(s.as_bytes());
        v.push(0);
        v
    }
}

/// The C route (issue 2739 acceptance): `rclc_node_init_default`, which names
/// its node without `NodeBuilder::build`, carries the environment's identity
/// by the same rule. The rule's globals are process-wide, so these take turns
/// and put the environment back.
#[cfg(test)]
mod env_identity_route_tests {
    extern crate std;
    use super::*;
    use crate::support::{rclc_support_get_zero_initialized, rclc_support_state_t};
    use nros_node::executor::env_identity::{clear_for_tests, set_for_tests};
    use std::{
        string::String,
        sync::{Mutex, MutexGuard},
    };

    /// This thread's key for `set_for_tests`, spelled as nros-node's route
    /// tests spell it: the address of a thread-local.
    fn thread_key() -> usize {
        std::thread_local!(static K: u8 = const { 0 });
        K.with(|k| core::ptr::from_ref(k) as usize)
    }

    /// The view is read only by the thread that set it (issue 3064); these
    /// tests take turns because there is one view.
    static LOCK: Mutex<()> = Mutex::new(());

    struct Env(#[allow(dead_code)] MutexGuard<'static, ()>);
    impl Env {
        fn set(name: Option<&'static str>, ns: Option<&'static str>, count: Option<usize>) -> Self {
            let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            set_for_tests(thread_key, name, ns, count);
            Env(g)
        }
    }
    impl Drop for Env {
        fn drop(&mut self) {
            clear_for_tests();
        }
    }

    /// `(name, namespace)` of a node `rclc_node_init_default` made from the
    /// stated `name` / `ns` (both NUL-terminated).
    fn init(name: &[u8], ns: &[u8]) -> (String, String) {
        let mut support = rclc_support_get_zero_initialized();
        support.state = rclc_support_state_t::RCLC_SUPPORT_STATE_INITIALIZED;
        let mut node = rcl_get_zero_initialized_node();
        let rc = unsafe {
            rclc_node_init_default(
                &mut node,
                name.as_ptr() as *const c_char,
                ns.as_ptr() as *const c_char,
                &support,
            )
        };
        assert_eq!(rc, RCL_RET_OK);
        (
            String::from_utf8_lossy(&node.name[..node.name_len]).into_owned(),
            String::from_utf8_lossy(&node.namespace[..node.namespace_len]).into_owned(),
        )
    }

    #[test]
    fn one_stated_node_takes_the_env_name() {
        let _e = Env::set(Some("w0node"), None, Some(1));
        assert_eq!(init(b"talker\0", b"/\0").0, "w0node");
    }

    #[test]
    fn two_stated_nodes_keep_the_stated_name() {
        let _e = Env::set(Some("w0node"), None, Some(2));
        assert_eq!(init(b"talker\0", b"/\0").0, "talker");
    }

    #[test]
    fn an_unstated_count_keeps_the_stated_name() {
        let _e = Env::set(Some("w0node"), None, None);
        assert_eq!(init(b"talker\0", b"/\0").0, "talker");
    }

    #[test]
    fn the_env_namespace_replaces_the_stated_one() {
        let _e = Env::set(None, Some("/w0ns2"), Some(2));
        assert_eq!(
            init(b"talker\0", b"/fleet\0"),
            ("talker".into(), "/w0ns2".into())
        );
    }

    /// Issue 3064: a C node initialised on another thread while a route test
    /// holds its view keeps its stated identity. The writer's own node proves
    /// the view was live the whole time.
    #[test]
    fn a_route_view_is_invisible_to_a_node_initialised_on_another_thread() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        const ROUNDS: usize = 2000;
        let stop = Arc::new(AtomicBool::new(false));
        let rounds = Arc::new(AtomicUsize::new(0));
        let writer = {
            let (stop, rounds) = (stop.clone(), rounds.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let _e = Env::set(Some("w0node"), Some("/w0ns2"), Some(1));
                    assert_eq!(
                        init(b"talker\0", b"/fleet\0"),
                        ("w0node".into(), "/w0ns2".into())
                    );
                    rounds.fetch_add(1, Ordering::AcqRel);
                }
            })
        };
        let mut built = 0;
        // A writer that panicked stops counting: stop and let `join` report it.
        while (built < ROUNDS || rounds.load(Ordering::Acquire) < ROUNDS) && !writer.is_finished() {
            assert_eq!(
                init(b"talker\0", b"/fleet\0"),
                ("talker".into(), "/fleet".into()),
                "round {built}: another thread's view reached this node"
            );
            built += 1;
        }
        stop.store(true, Ordering::Release);
        writer.join().expect("the writer's own node took the view");
    }
}

// GitHub #6518 -- a census binds nodes past the build's `MAX_NODES`.
#[cfg(all(test, feature = "metadata-mode", feature = "rmw-cffi"))]
mod census_slot_tests {
    use super::*;

    /// Every slot the census executor can bind has a generation, so a node
    /// bound on the first slot past `MAX_NODES` mints a reference that
    /// resolves. Before the fix the table ended at `MAX_NODES` and the
    /// reference read generation 0 ("unbound"), which is how a five-node C
    /// image's census refused its fifth node's action server.
    #[test]
    fn a_census_node_past_max_nodes_mints_a_live_reference() {
        let census_nodes = nros::census_hooks::CENSUS_SIZING.nodes;
        assert!(
            census_nodes > nros_node::config::MAX_NODES,
            "precondition: the census binds more nodes than the build sizes"
        );
        assert_eq!(GENERATION_SLOTS, census_nodes);
        for slot in [nros_node::config::MAX_NODES, census_nodes - 1] {
            let slot = u8::try_from(slot).expect("a slot fits a u8");
            assert_ne!(
                current_generation(slot),
                0,
                "slot {slot} must have a generation the census can bind"
            );
        }
    }
}
