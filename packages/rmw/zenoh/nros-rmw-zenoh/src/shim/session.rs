//! ZenohSession implementation

use nros_rmw::{
    QoSProfile, ServiceInfo, Session, SessionMode, TopicInfo, TransportConfig, TransportError,
};

use crate::zpico::ZPICO_MAX_SESSIONS;

use super::{
    CONFIG_PROPERTY_SIZE, Context, EntityKind, LOCATOR_BUFFER_SIZE,
    LivelinessEntity as Ros2LivelinessEntity, LivelinessToken, MAX_SESSION_PROPERTIES,
    Ros2Liveliness, ZenohId,
    publisher::ZenohPublisher,
    service::{ZenohServiceClient, ZenohServiceServer},
    subscriber::ZenohSubscriber,
};

/// Normalize an incoming locator to "supplied" vs "absent".
///
/// RMW-agnostic layers no longer carry a zenoh default; they hand this
/// backend either `None` or the empty string when the user supplied
/// nothing (the C/C++ ABI edges cannot express `None`, so `""` is the
/// wire form of "absent" — `NROS_ENTRY_LOCATOR` defaults to `""`, and
/// `ExecutorConfig::try_resolve`'s bottom rung yields `""`).
///
/// Both spellings collapse to `None` here. That matters: `zpico_init_with_config`
/// (`zpico-sys/c/zpico/zpico.c`) inserts whatever non-NULL locator it is given
/// as the zenoh CONNECT endpoint, so a bare `""` would be configured as a real
/// (broken) endpoint rather than meaning "no endpoint".
pub fn normalize_locator(locator: Option<&str>) -> Option<&str> {
    match locator {
        Some(l) if !l.is_empty() => Some(l),
        _ => None,
    }
}

/// The client-mode locator this backend will actually dial:
/// the caller's value when they supplied one, else [`crate::DEFAULT_LOCATOR`]
/// on HOSTED builds, else nothing.
///
/// This is the ONLY place the zenoh default is applied. Agnostic layers must
/// not pre-substitute it.
///
/// The default is deliberately HOSTED-only. Every layer it replaced was hosted
/// too — `nros-node`'s old `DEFAULT_LOCATOR` was `#[cfg(feature = "std")]`,
/// and `node.hpp`'s rung sat behind `NROS_CPP_STD || __STDC_HOSTED__`. On an
/// embedded image `tcp/127.0.0.1:7447` is the board's own loopback and dialling
/// it is strictly worse than the established no-locator behaviour: no connect
/// endpoint, so zenoh-pico falls back to multicast scouting. Returning `None`
/// here is what preserves that.
///
/// The gate is NOT `feature = "std"` — this crate leaves that off even on
/// hosted builds (`--features platform-posix` alone), so a `std` gate would
/// have silently disabled the default everywhere.
///
/// It is also NOT `target_os = "none"` alone, which is what it said until
/// it was fixed. "Is this hosted?" and "does `target_os` have a value?" are
/// different questions, and NuttX is the counterexample that proves it:
/// `armv7a-nuttx-eabihf` reports `target_os = "nuttx"` and
/// `target_family = "unix"`, so `not(target_os = "none")` classified an RTOS as
/// hosted. 1028 measured that same predicate one crate over handing NuttX the
/// 32-slot Linux queryable budget (106,752 B of `.bss`); here it hands a NuttX
/// image the host loopback the paragraph above says an embedded image must
/// never dial. Latent in-tree only because every `examples/qemu-armv7a-nuttx`
/// entry supplies an explicit locator, so this arm is not reached today.
///
/// The RTOS `target_os` values are the ones `nros-zpico-build`'s
/// `RTOS_TARGET_OS` names; the spelling here is held to the reachable subset by
/// `check-rtos-target-os`, so a new named-RTOS target cannot land with only one
/// of the two sites updated.
pub fn effective_client_locator(locator: Option<&str>) -> Option<&str> {
    match normalize_locator(locator) {
        Some(l) => Some(l),
        #[cfg(not(any(target_os = "none", target_os = "nuttx")))]
        None => Some(crate::DEFAULT_LOCATOR),
        #[cfg(any(target_os = "none", target_os = "nuttx"))]
        None => None,
    }
}

// ============================================================================
// ZenohSession
// ============================================================================

/// Maximum number of distinct per-node NN liveliness tokens the session will
/// hold.  Derived from `NROS_EXECUTOR_MAX_NODES` (build.rs) so it tracks the
/// executor's per-process node cap — one session hosts at most that many graph
/// nodes, so a token is never silently dropped on overflow at the default cap.
use crate::config::MAX_PER_NODE_LIVELINESS;

/// Zenoh session wrapping nros-rmw-zenoh Context
///
/// This session requires manual polling via `spin_once()` or `poll()`.
/// There are no background threads.
pub struct ZenohSession {
    context: Context,
    /// Phase 268 W2 — one NN liveliness token per distinct node name seen
    /// via entity creation, so each launch component appears as its own node
    /// in `ros2 node list`.  Bounded; held for the session lifetime (dropping
    /// a token undeclares it).
    per_node_liveliness:
        heapless::Vec<(heapless::String<64>, LivelinessToken), MAX_PER_NODE_LIVELINESS>,
    /// phase-521 W6 (RFC-0113 D4) — the link's network stack reports arrivals
    /// on its TCP socket (`zpico_set_link_rx_notify`, ThreadX CALLER mode over
    /// NetX Duo), probed once at open. Then `set_wake_callback` installs the
    /// executor's wake callback there too, and the session states `Notify`.
    link_rx_notify: bool,
    /// Issue #0292 — monotonic per-session entity id for the `<node_id>/<id>`
    /// field of an entity liveliness token. rmw_zenoh keys graph entities by
    /// `(zid, node_id, entity_id)`; a hardcoded id made every entity collide, so
    /// an action server's five entities (3 services + feedback/status pubs)
    /// deduped to ONE and the action never assembled (`ros2 action list` empty).
    /// Starts at 1 (0 is the node's own id, `PROTO_VERSION_NODE = "0/0"`).
    ///
    /// `portable_atomic::AtomicU32`, not `core`'s — riscv32imc (esp32-c3) has no
    /// atomic-CAS ISA, so `core::sync::atomic::AtomicU32` lacks `fetch_add`;
    /// portable-atomic supplies it (single-core fallback on the esp32 build,
    /// native atomics everywhere else).
    entity_counter: portable_atomic::AtomicU32,
    /// phase-381 W3 — the domain, kept so a graph query can be built later.
    /// Construction used `config.domain_id` and dropped it; enumeration needs
    /// it every call.
    domain_id: u32,
    /// phase-381 / issue 0903 — the ONE standing query, and which shape it is
    /// currently asking for.
    ///
    /// **At most one liveliness get may be in flight.** Measured against a live
    /// `rmw_zenoh_cpp` talker: with a node query standing, the entity query got
    /// `arrived=0` across 99 sweeps; skipping the node phase made the same
    /// entity query work immediately. Symmetric — once the entity query also
    /// ran, node enumeration went to zero. Two concurrent
    /// `z_liveliness_get`s do not both receive replies.
    ///
    /// Collapsing them into one `**` query was tried and is WORSE: `**`
    /// delivered two tokens and no node token at all.
    ///
    /// So they are SERIALIZED. A caller wanting the shape that is not currently
    /// in flight gets an empty answer and starts its own once this sweep
    /// finishes — which is exactly the warm-up the whole family already
    /// documents, so it costs no new contract.
    /// phase-381 W3 — the standing ENTITY-enumeration query.
    ///
    /// Separate from `graph_query` because node tokens and entity tokens are
    /// different SHAPES (9 chunks vs 13), so one wildcard cannot match both.
    /// One query serves all four entity kinds — the kind chunk is wildcarded —
    /// rather than one query per slot, which would put four sweeps on the wire
    /// to answer four questions about the same graph.
    /// Whether the standing liveliness subscriber has been declared.
    graph_cache_started: bool,
    /// Graph discovery is compiled OUT of this image (`ZPICO_GRAPH_DISCOVERY=0`,
    /// Kconfig `NROS_ZENOH_GRAPH_DISCOVERY=n`): the C shim answered
    /// `ZPICO_ERR_CONFIG` to the first start, so no later call asks again.
    ///
    /// Latched from the shim's answer rather than read from a second copy of
    /// the knob: the cache lives entirely in `zpico.c`, and a Rust-side flag
    /// would be a second consumer that can disagree with the one that decides.
    graph_discovery_off: bool,
    /// Issue 2493 -- which data key each live zenoh publisher handle of this
    /// session publishes on, indexed by handle, so a second VOLATILE ROS
    /// publisher on a key this session already publishes on shares that zenoh
    /// publisher (`share_data_publisher`) instead of declaring another.
    ///
    /// Overwritten whenever a handle is declared, so an entry never names a
    /// key its handle has stopped publishing on; and a share is granted only
    /// while the handle still has a holder (`Context::share_publisher`), so an
    /// entry left behind by a dropped publisher is inert.
    data_keys: [Option<DataKey>; crate::zpico::ZPICO_MAX_PUBLISHERS],
}

/// Issue 2493 -- one row of [`ZenohSession::data_keys`]: the data keyexpr (as
/// its XXH3-128, the hash the gids are made with, so a row is 18 bytes
/// rather than a keyexpr buffer) and the two declare-time options a share
/// must agree on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DataKey {
    key: [u8; 16],
    reliable: bool,
    express: bool,
}

/// Issue 2493 -- the topics on which `create_publisher` shares one zenoh
/// publisher between the ROS publishers of several nodes: the writers the
/// runtime creates for every node itself. Absolute names, as `TopicInfo`
/// carries them.
pub(super) const STOCK_SHARED_TOPICS: [&str; 2] = ["/parameter_events", "/rosout"];

/// Whether a publisher on `name` may share a zenoh publisher implicitly.
pub(super) fn shares_stock_writer(name: &str) -> bool {
    STOCK_SHARED_TOPICS.contains(&name)
}

impl DataKey {
    fn of(topic: &TopicInfo, qos: &QoSProfile) -> Self {
        use crate::keyexpr::TopicKeyExpr as _;
        let key: heapless::String<{ super::KEYEXPR_STRING_SIZE }> = topic.to_key();
        Self {
            key: super::entity_gid::entity_gid(key.as_str()),
            reliable: qos.reliability == nros_rmw::QoSReliabilityPolicy::Reliable,
            express: topic.tx_express,
        }
    }
}

// ============================================================================
// phase-467 Row 8 — the graph-CHANGE edge
// ============================================================================
//
// The C shim's `zpico_graph_change_fn` carries only the session's pool index,
// the same shape `zpico_set_reply_waker` uses and for the same reason: an
// embedded build has no heap to put a boxed context in, and a per-session
// index is the one identifier both sides already agree on. So the
// `(rmw_event_callback_t, user_data)` pair the runtime installs lives HERE,
// in a table the trampoline indexes.
//
// Not a single process-global, for the reason `RUNTIME_WAKE` is not one
// either (issue 1929): an edge belongs to ONE session's executor. Delivering a
// graph-change edge to another session's guard condition is a false positive
// nobody could attribute; a single wake slot was worse, since the session that
// did not own it was never woken by its own arrivals at all.

/// The `rmw_event_callback_t` installed for session index `i`, or NULL.
static GRAPH_CHANGE_CB: [portable_atomic::AtomicPtr<()>; ZPICO_MAX_SESSIONS] =
    [const { portable_atomic::AtomicPtr::new(core::ptr::null_mut()) }; ZPICO_MAX_SESSIONS];
/// Its `user_data` — the executor-owned `GuardCondition` box (issue 1385).
static GRAPH_CHANGE_CTX: [portable_atomic::AtomicPtr<core::ffi::c_void>; ZPICO_MAX_SESSIONS] =
    [const { portable_atomic::AtomicPtr::new(core::ptr::null_mut()) }; ZPICO_MAX_SESSIONS];

/// Called from `graph_cache_sample_handler` (C) when the cached token set
/// actually CHANGED — never for a duplicate PUT or an absent DELETE.
///
/// # Safety
///
/// Called from zenoh-pico's read task with a valid pool index. The pointer
/// pair it loads was installed by `set_graph_change_callback` and is retired
/// by the executor BEFORE the storage it names is freed.
unsafe extern "C" fn graph_change_trampoline(session_index: i32) {
    use portable_atomic::Ordering;
    if session_index < 0 || (session_index as usize) >= ZPICO_MAX_SESSIONS {
        return;
    }
    let i = session_index as usize;
    let cb = GRAPH_CHANGE_CB[i].load(Ordering::Acquire);
    if cb.is_null() {
        return;
    }
    let ctx = GRAPH_CHANGE_CTX[i].load(Ordering::Acquire);
    // SAFETY: `cb` was stored from an `rmw_event_callback_t`, and the CTX is
    // published BEFORE the CB on install and cleared AFTER it on teardown, so
    // a non-null `cb` read here is always paired with its own context.
    let f: unsafe extern "C" fn(*const core::ffi::c_void, usize) =
        unsafe { core::mem::transmute(cb) };
    // One change, one edge. The runtime's target is a guard condition, which
    // is a LEVEL — several edges before the next spin collapse to one
    // dispatch — so the count is informational and always 1 here.
    unsafe { f(ctx, 1) };
}

/// phase-428 W13 — walk the session's graph cache, parsed. THE one walk.
///
/// `for_each_entity` (the ten graph vtable slots) and
/// `ZenohServiceClient::service_is_ready` (the matched-server set) read the
/// same cache; a client holds only a `Context` pointer, not the session, so the
/// walk is a free function over the raw handle rather than a method. Two walks
/// would be the second spelling this codebase keeps paying for.
///
/// Returns how many tokens the cache DROPPED for lack of room. A caller
/// answering "is X present?" must treat a non-zero count as "cannot say",
/// because the token it is looking for may be among the dropped — a graph
/// answer that quietly omits entries is the plausible-wrong-answer failure
/// phase-381 exists to avoid. `Err(Unsupported)` when the cache is not
/// running (the C shim refused the subscriber, or the platform stubs it).
///
/// `f` returns `false` to stop early. `label` only names the caller in the
/// opt-in `NROS_GRAPH_DUMP` diagnostics.
pub(super) fn graph_cache_for_each(
    handle: *mut zpico_sys::zpico_session_t,
    label: &'static str,
    f: &mut dyn FnMut(&Ros2LivelinessEntity<'_>) -> bool,
) -> Result<u32, TransportError> {
    #[cfg(not(feature = "std"))]
    let _ = label;
    let mut dropped: u32 = 0;
    let count = unsafe { zpico_sys::zpico_graph_entry_count(handle, &mut dropped) };
    if count < 0 {
        return Err(TransportError::Unsupported);
    }
    let count = count as u32;

    // Opt-in wire diagnostic (issue 0903). Committed rather than patched in
    // when needed: the first time this was wanted it lived in the distrobox
    // tree and a re-sync destroyed it, so the next person re-derived it.
    // `NROS_GRAPH_DUMP=1` prints what the wire ACTUALLY carries and what the
    // parser made of it — the two questions any "the graph is empty" report
    // has to separate.
    #[cfg(feature = "std")]
    let dump = nros_env::is_on(&nros_env::NROS_GRAPH_DUMP);
    #[cfg(not(feature = "std"))]
    let dump = false;
    if dump {
        #[cfg(feature = "std")]
        log::warn!("GRAPH_COUNTS[{label}] cached={count} dropped={dropped}");
    }

    for index in 0..count {
        let mut key = [0i8; GRAPH_KEYEXPR_MAX];
        let n = unsafe {
            zpico_sys::zpico_graph_entry_at(
                handle,
                index,
                key.as_mut_ptr() as *mut core::ffi::c_char,
                key.len(),
            )
        };
        if n <= 0 {
            // ZPICO_ERR_BUFFER for an entry longer than this stack buffer.
            // Skipped rather than truncated: a partial keyexpr names a
            // different, plausible entity.
            continue;
        }
        // SAFETY: the C side wrote `n` bytes plus a NUL.
        let bytes = unsafe { core::slice::from_raw_parts(key.as_ptr() as *const u8, n as usize) };
        let Ok(text) = core::str::from_utf8(bytes) else {
            continue;
        };
        if dump {
            #[cfg(feature = "std")]
            log::warn!("GRAPH_RAW[{label}] {text}");
        }
        // `parse` refuses anything it does not recognise, so an unknown shape
        // is dropped here rather than reported as a plausible entity.
        let Some(entity) = Ros2Liveliness::parse(text) else {
            if dump {
                #[cfg(feature = "std")]
                log::warn!("GRAPH_REFUSED[{label}] {text}");
            }
            continue;
        };
        if !f(&entity) {
            break;
        }
    }
    Ok(dropped)
}

/// Declare the session's standing graph-cache subscriber on
/// `@ros2_lv/<domain>/**` — THE one spelling of that key and that call.
///
/// Returns the C shim's code: `0` started (or already running — the C side is
/// idempotent), `ZPICO_ERR_CONFIG` when graph discovery is compiled out, any
/// other negative when the declaration failed. Free rather than a session
/// method because an ENTITY that needs the cache (issue 1972's matched
/// events) holds only the raw session handle, as `service_is_ready` does.
pub(super) fn start_graph_cache(
    handle: *mut zpico_sys::zpico_session_t,
    domain_id: u32,
) -> Result<i32, TransportError> {
    let key = Ros2Liveliness::graph_keyexpr_wildcard::<256>(domain_id);
    #[cfg(feature = "std")]
    if nros_env::is_on(&nros_env::NROS_GRAPH_DUMP) {
        log::warn!("GRAPH_CACHE_START {}", key.as_str());
    }
    let mut buf = [0u8; 257];
    let bytes = key.as_bytes();
    if bytes.len() >= buf.len() {
        return Err(TransportError::InvalidArgument);
    }
    buf[..bytes.len()].copy_from_slice(bytes);
    buf[bytes.len()] = 0;
    Ok(unsafe {
        zpico_sys::zpico_graph_cache_start(handle, buf.as_ptr() as *const core::ffi::c_char)
    })
}

/// Which standing query a drain is reading — phase-381 W3.
#[derive(Copy, Clone, PartialEq, Eq)]
enum GraphQuery {
    /// `NN` tokens: the nodes themselves.
    Nodes,
    /// `MP` / `MS` / `SS` / `SC` tokens: everything a node declares.
    Entities,
}

/// Which standing query a diagnostic line came from (issue 0903).
fn which_label(which: GraphQuery) -> &'static str {
    match which {
        GraphQuery::Nodes => "nodes",
        GraphQuery::Entities => "entities",
    }
}

/// Does this entity belong to the named node? `None` means "any node".
///
/// The namespace arrives MANGLED on both sides — the caller's was mangled once
/// before the sweep — so this is a string compare and not a demangle per token.
/// phase-381 W3 — group a graph's entities by NAME, reporting each name once
/// with its distinct types.
///
/// `for_each` walks the (already filtered) entities as `(mangled topic,
/// type)` pairs and stops early when its callback returns `false`; it may be
/// called many times. The wire is one token per entity, so the same topic
/// arrives once per publisher, and there is no allocator here to build a map.
///
/// Names are reported in ascending byte order. Each outer step finds the
/// smallest name above the last one reported (one pass), then collects that
/// name's types (a second pass). That makes the dedup exact with no table of
/// names already seen: the only owned storage is the last name, the next
/// candidate and one name's types. Issue 2360: the table this replaced held
/// 64 names of 256 bytes, and made this the largest frame a Rust Zephyr image
/// put on main's stack (19,620 B on thumbv7em). Ascending order is also what
/// `rmw_zenoh_cpp` and `rmw_cyclonedds_cpp` return, since both build the
/// answer in a `std::map`.
///
/// A name longer than [`GRAPH_NAME_MAX`] is skipped, never truncated (a
/// truncated name is a different, plausible topic). A name whose type list
/// overflows [`GRAPH_TYPES_MAX`] is reported with the types that fit rather
/// than dropped: the contract says `types_count` may be short on a partial
/// graph, and a topic reported with one of its two types is still true.
pub(super) fn group_names_and_types<E>(
    mut for_each: impl FnMut(&mut dyn FnMut(&str, Option<&str>) -> bool) -> Result<(), E>,
    visit: &mut dyn FnMut(&str, &[&str]) -> bool,
) -> Result<(), E> {
    let mut last: Option<heapless::String<GRAPH_NAME_MAX>> = None;
    loop {
        // Pass 1 — the smallest name above the last one reported.
        let mut next: Option<heapless::String<GRAPH_NAME_MAX>> = None;
        for_each(&mut |topic, _| {
            if last.as_ref().is_some_and(|l| topic <= l.as_str())
                || next.as_ref().is_some_and(|n| topic >= n.as_str())
            {
                return true;
            }
            if let Ok(name) = heapless::String::try_from(topic) {
                next = Some(name);
            }
            true
        })?;
        let Some(name) = next else { break };

        // Pass 2 — that name's types. Pointers into the parse buffers are not
        // valid past `for_each`, so the strings are COPIED here; this is the
        // one place that costs storage, and it is bounded.
        let mut types: heapless::Vec<heapless::String<GRAPH_NAME_MAX>, GRAPH_TYPES_MAX> =
            heapless::Vec::new();
        // Issue 2775 -- each type in its ROS form, as the topic name is below
        // and as `rmw_zenoh_cpp` reports it; a type whose ROS form does not
        // fit stays in the wire form rather than being cut.
        for_each(&mut |topic, ty| {
            if topic == name.as_str()
                && let Some(t) = ty
                && let Some(ty) = Ros2Liveliness::demangle_type_name::<GRAPH_NAME_MAX>(t)
                    .or_else(|| heapless::String::try_from(t).ok())
                && !types.contains(&ty)
            {
                let _ = types.push(ty);
            }
            true
        })?;

        let demangled = Ros2Liveliness::demangle_topic_name::<GRAPH_NAME_MAX>(name.as_str());
        let refs: heapless::Vec<&str, GRAPH_TYPES_MAX> = types.iter().map(|t| t.as_str()).collect();
        if !visit(demangled.as_str(), refs.as_slice()) {
            break;
        }
        last = Some(name);
    }
    Ok(())
}

fn entity_on_node(e: &Ros2LivelinessEntity<'_>, node: Option<(&str, &str)>) -> bool {
    match node {
        None => true,
        Some((name, ns_mangled)) => e.node_name == name && e.namespace == ns_mangled,
    }
}

/// phase-381 W3 — how long a standing graph query waits for replies.
///
/// Not a caller budget: `get_node_names` never blocks. This is the zenoh
/// dropper's window, i.e. how long the slot keeps accepting replies before it
/// is finished and restarted.
/// Bytes of the graph-cache snapshot a drain copies out of the C side.
///
/// Longest liveliness keyexpr this enumeration will read.
///
/// A stack buffer, so it is bounded by construction. An entry longer than this
/// is SKIPPED, never truncated — a partial keyexpr parses as a different,
/// plausible node.
const GRAPH_KEYEXPR_MAX: usize = 512;

/// Longest topic / service / type name a graph query reports.
const GRAPH_NAME_MAX: usize = 256;

/// Most types reported for ONE name. Overflow reports the types that fit
/// rather than dropping the name: the contract allows a short `types_count` on
/// a partial graph, and a topic with one of its two types is still true.
const GRAPH_TYPES_MAX: usize = 8;

/// RFC-0109 D6a — `$ZENOH_SESSION_CONFIG_URI`, lowered: `None` when unset.
/// The value is a path (or a `file://` URL), as `rmw_zenoh` takes it. A file
/// that cannot be read, or holds a key zenoh-pico cannot take, refuses the
/// session rather than opening one the caller did not ask for.
///
/// Read through the C library, not `std`: a hosted C/C++ image links this
/// crate without `std` (phase-359 W10), and a `std::env` reader left the
/// variable silently unread there — the talker dialled the default router.
#[cfg(all(feature = "session-config-uri", feature = "alloc"))]
fn session_config_uri_properties()
-> Result<Option<alloc::vec::Vec<(alloc::string::String, alloc::string::String)>>, TransportError> {
    use core::ffi::{c_char, c_void};
    unsafe extern "C" {
        fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void;
        fn fread(ptr: *mut c_void, size: usize, n: usize, f: *mut c_void) -> usize;
        fn ferror(f: *mut c_void) -> i32;
        fn fclose(f: *mut c_void) -> i32;
    }
    let refuse = |why: &dyn core::fmt::Display| {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "ZENOH_SESSION_CONFIG_URI: {}",
            why
        );
        TransportError::InvalidArgument
    };
    // RFC-0140 D11 -- through the one reader (`nros_env`), which reads the C
    // library's environment on a hosted image, `std` or not.
    let row = &crate::env_rows::ENV_ROW_ZENOH_SESSION_CONFIG_URI;
    let Some(uri) = nros_env::get(row) else {
        return Ok(None);
    };
    if uri.is_empty() {
        return Ok(None);
    }
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    let mut cpath = alloc::vec::Vec::with_capacity(path.len() + 1);
    cpath.extend_from_slice(path.as_bytes());
    cpath.push(0);
    // SAFETY: both strings are NUL-terminated (`path` came from a C string, so
    // it holds no NUL); `f` is checked before use and closed exactly once;
    // `fread` writes at most `chunk.len()` bytes.
    let bytes = unsafe {
        let f = fopen(cpath.as_ptr().cast(), c"rb".as_ptr());
        if f.is_null() {
            return Err(refuse(&format_args!("{path}: cannot be opened")));
        }
        let mut out = alloc::vec::Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = fread(chunk.as_mut_ptr().cast(), 1, chunk.len(), f);
            out.extend_from_slice(&chunk[..n]);
            if n < chunk.len() {
                break;
            }
        }
        let failed = ferror(f) != 0;
        fclose(f);
        if failed {
            return Err(refuse(&format_args!("{path}: cannot be read")));
        }
        out
    };
    let Ok(text) = core::str::from_utf8(&bytes) else {
        return Err(refuse(&format_args!("{path}: is not UTF-8")));
    };
    nros_zenoh_session_config::lower(text)
        .map(Some)
        .map_err(|e| refuse(&format_args!("{path}: {e}")))
}

/// RFC-0140 D9 (phase-581 W13) -- the session's properties after the
/// environment: `$ZENOH_SESSION_CONFIG_URI` replaces the image's baked table
/// whole, and `$ZENOH_CONFIG_OVERRIDE` is lowered by the same reader and
/// applied over the result, key by key, as `rmw_zenoh` applies it. `None` when
/// neither is set (the baked table stands). Each warns once per process when
/// the image baked a file: the URI that it replaces it, the override (over
/// the baked file, not over a URI file) which of the file's keys it changes.
#[cfg(all(feature = "session-config-uri", feature = "alloc"))]
fn environment_properties(
    baked: &[(&str, &str)],
) -> Result<Option<alloc::vec::Vec<(alloc::string::String, alloc::string::String)>>, TransportError>
{
    use alloc::{string::ToString, vec::Vec};
    let uri_row = &crate::env_rows::ENV_ROW_ZENOH_SESSION_CONFIG_URI;
    let ovr_row = &crate::env_rows::ENV_ROW_ZENOH_CONFIG_OVERRIDE;
    let uri = session_config_uri_properties()?;
    if let Some(u) = nros_env::get(uri_row).filter(|_| uri.is_some())
        && !baked.is_empty()
    {
        nros_env::warn_once(
            uri_row,
            format_args!(
                "{}={} replaces the image's baked session file (rmw_config) whole",
                uri_row.name, u
            ),
        );
    }
    let over = nros_env::get(ovr_row).filter(|v| !v.trim().is_empty());
    let Some(over) = over else {
        return Ok(uri);
    };
    let entries = nros_zenoh_session_config::lower_override(over).map_err(|e| {
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "{}: {}",
            ovr_row.name,
            e
        );
        TransportError::InvalidArgument
    })?;
    // The warning is about a statement the image made: a key of its BAKED
    // file. Over a `$ZENOH_SESSION_CONFIG_URI` file, both are the
    // environment's, and nothing the image stated is overridden.
    let over_baked = uri.is_none();
    let mut props: Vec<(alloc::string::String, alloc::string::String)> = match uri {
        Some(p) => p,
        None => baked
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    };
    let replaced = nros_zenoh_session_config::apply_override(&mut props, &entries);
    // Ruled 2026-11-21: the override WINS over `$NROS_SESSION_MODE` (as
    // `rmw_zenoh` applies `ZENOH_CONFIG_OVERRIDE` last, over everything; a
    // `mode` property is read after the session's mode argument), and when
    // both are set and disagree it says so once, naming both.
    let sm_row = &nros_env::NROS_SESSION_MODE;
    if let (Some(sm), Some(over_mode)) = (
        nros_env::get(sm_row).filter(|v| !v.trim().is_empty()),
        entries
            .iter()
            .flat_map(|e| e.properties.iter())
            .rfind(|(k, _)| k == "mode")
            .map(|(_, v)| v.as_str()),
    ) {
        // `NROS_SESSION_MODE`'s reading: `peer`, else client.
        let env_mode = if sm.trim() == "peer" {
            "peer"
        } else {
            "client"
        };
        if env_mode != over_mode {
            nros_env::warn_once_keyed(
                "ZENOH_CONFIG_OVERRIDE:mode",
                format_args!(
                    "{}'s mode={} overrides {}={}",
                    ovr_row.name, over_mode, sm_row.name, sm
                ),
            );
        }
    }
    if over_baked && !replaced.is_empty() {
        let mut keys = alloc::string::String::new();
        for (k, v) in &replaced {
            if !keys.is_empty() {
                keys.push_str(", ");
            }
            keys.push_str(k);
            keys.push('=');
            keys.push_str(v);
        }
        nros_env::warn_once(
            ovr_row,
            format_args!(
                "{} overrides the image's baked session file's {}",
                ovr_row.name, keys
            ),
        );
    }
    Ok(Some(props))
}

impl ZenohSession {
    /// Give `publisher` the companion publisher it sends every sample through
    /// as an E2E frame of Data ID `data_id`: a publisher of
    /// `std_msgs/msg/UInt8MultiArray` on the companion topic
    /// ([`nros_rmw::companion::TOPIC_PREFIX`] then the resolved topic),
    /// created through this same path with the original topic's profile, so
    /// it has its own graph identity. Refused without `safety-e2e` (the
    /// sender) and `alloc` (the staging buffer), and for an on-demand
    /// publisher, which holds no writer to follow.
    // GitHub #7382.
    fn attach_companion(
        &mut self,
        _publisher: &mut ZenohPublisher,
        topic: &TopicInfo,
        _qos: QoSProfile,
        _data_id: u16,
    ) -> Result<(), TransportError> {
        if topic.on_demand {
            return Err(TransportError::Unsupported);
        }
        #[cfg(not(all(feature = "safety-e2e", feature = "alloc")))]
        {
            Err(TransportError::Unsupported)
        }
        #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
        {
            let mut name = heapless::String::<256>::new();
            let ok = if topic.name.starts_with('/') {
                core::fmt::write(
                    &mut name,
                    format_args!("{}{}", nros_rmw::companion::TOPIC_PREFIX, topic.name),
                )
            } else {
                core::fmt::write(
                    &mut name,
                    format_args!(
                        "{}{}/{}",
                        nros_rmw::companion::TOPIC_PREFIX,
                        topic.namespace.trim_end_matches('/'),
                        topic.name
                    ),
                )
            };
            ok.map_err(|_| TransportError::InvalidArgument)?;
            let companion_topic = companion_publisher_topic(&name, topic);
            let inner = nros_rmw::Session::create_publisher(self, &companion_topic, _qos)?;
            _publisher.set_companion(super::publisher::CompanionTx::new(inner, _data_id));
            Ok(())
        }
    }
}

/// The companion publisher beside the publisher of `topic`: the companion
/// type on the companion topic `name`, as a stock subscriber of this build's
/// edition keys it, with the original's QoS-relevant fields.
#[cfg(all(feature = "safety-e2e", feature = "alloc"))]
fn companion_publisher_topic<'a>(name: &'a str, topic: &TopicInfo<'a>) -> TopicInfo<'a> {
    TopicInfo {
        name,
        type_name: nros_rmw::companion::TYPE_NAME,
        // Every key this backend writes states the edition's hash for it
        // (`keyexpr::wire_type_hash`).
        type_hash: nros_rmw::type_hash::PLACEHOLDER,
        source_name: None,
        companion_data_id: None,
        companion_max_latency_ms: None,
        companion_plain: false,
        // Its frames carry the original topic's companion Data ID.
        data_id: 0,
        ..topic.clone()
    }
}

impl ZenohSession {
    /// Create a new shim session with the given configuration
    ///
    /// # Arguments
    ///
    /// * `config` - Transport configuration with locator and mode
    ///
    /// # Returns
    ///
    /// A new session or error if connection fails
    pub fn new(config: &TransportConfig) -> Result<Self, TransportError> {
        // RFC-0140 D4/D11 (phase-581 W13) — this package's own variables,
        // swept where its session opens: a retired spelling (the six
        // `ZENOH_*` nano-ros invented, Decision 4) REFUSES the start, naming
        // the `ZENOH_CONFIG_OVERRIDE` key that replaces it. On a target with
        // no environment every row reads unset.
        nros_env::sweep(crate::env_rows::NROS_ENV_ROWS)
            .map_err(|_| TransportError::InvalidArgument)?;
        // RFC-0109 D6a (phase-514 W3) — on a hosted image `$ZENOH_SESSION_CONFIG_URI`
        // names a whole session config, as it does for `rmw_zenoh`: it REPLACES
        // the properties the image baked from its bringup's `rmw/zenoh.json5`
        // (the environment overrides the build), lowered by the same code;
        // `$ZENOH_CONFIG_OVERRIDE` then overrides keys of whichever stands.
        #[cfg(all(feature = "session-config-uri", feature = "alloc"))]
        let uri_props = environment_properties(config.properties)?;
        #[cfg(all(feature = "session-config-uri", feature = "alloc"))]
        let uri_refs: Option<alloc::vec::Vec<(&str, &str)>> = uri_props
            .as_ref()
            .map(|v| v.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect());
        #[cfg(all(feature = "session-config-uri", feature = "alloc"))]
        let properties: &[(&str, &str)] = uri_refs.as_deref().unwrap_or(config.properties);
        #[cfg(not(all(feature = "session-config-uri", feature = "alloc")))]
        let properties: &[(&str, &str)] = config.properties;
        // A session config's own `mode` and `connect` decide what is dialed:
        // `mode: "peer"` is a peer whatever the API's mode said (zpico inserts
        // the property after the argument), and a `connect` list replaces the
        // backend's default router, so nothing else is dialed beside it.
        // A `mode` property decides either way, as in zpico, which inserts it
        // after the mode argument: a file's (or a `ZENOH_CONFIG_OVERRIDE`'s)
        // `mode: "client"` makes a client even when the argument said peer
        // (phase-581 W13, ruled 2026-11-21: the override wins).
        let prop_mode = properties
            .iter()
            .rev()
            .find(|(k, _)| *k == "mode")
            .map(|(_, v)| *v);
        let prop_connect = properties.iter().any(|(k, _)| *k == "connect");
        let peer = match prop_mode {
            Some(m) => m == "peer",
            None => matches!(config.mode, SessionMode::Peer),
        };

        // Issue 0682 — peer mode rests on zenoh-pico's multicast transport and
        // scouting, and this shim is compiled WITHOUT them (a size decision, see
        // `nros_zpico_build::MULTICAST_TRANSPORT`). Refuse here, where the reason
        // is still known.
        //
        // Without this the request went all the way to `z_open`, which had no
        // multicast link to bring up and returned the same `ConnectionFailed`
        // that a wrong locator or a dead router produces — so the one error the
        // build could have explained exactly was the one it explained least.
        // `NROS_SESSION_MODE=peer` is a documented value; a documented value
        // that cannot work has to say so rather than look like a network fault.
        // RFC-0134 D1 -- the one exception: a peer session whose every
        // endpoint is on a link that joins two endpoints, in a build that
        // compiled unicast peer mode for it. That session has one remote end
        // and needs neither multicast nor an accept loop.
        let point_to_point = crate::zpico::ZPICO_POINT_TO_POINT_PEER_SUPPORTED
            && endpoints_are_point_to_point(properties);
        if peer && !crate::zpico::ZPICO_PEER_MODE_SUPPORTED && !point_to_point {
            // Kept under nros-log's 256-byte buffer: a message that overflows is
            // replaced by "…", and a diagnostic nobody can read is the failure
            // this guard exists to prevent.
            // issue 0682, issue 0711
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "peer mode unsupported: no multicast transport/scouting in this build, \
                 and not every listen/connect endpoint is on a point-to-point link (ivc/). \
                 Use client mode with a router, or NROS_ZENOH_MULTICAST_TRANSPORT=1."
            );
            return Err(TransportError::Unsupported);
        }

        // Issue 0330 — `None` and `""` both mean "caller supplied nothing";
        // the backend (not any agnostic layer) owns the default.
        let supplied_locator = normalize_locator(config.locator);

        // Build the locator string with null terminator
        // `None` here means "dial nothing" — peer mode, or a no_std client with
        // no locator supplied (multicast scouting).
        let dial: Option<&str> = if peer || (supplied_locator.is_none() && prop_connect) {
            None
        } else {
            effective_client_locator(supplied_locator)
        };

        let locator = match dial {
            Some(loc) => {
                // Create null-terminated locator
                let mut buf = [0u8; LOCATOR_BUFFER_SIZE];
                let bytes = loc.as_bytes();
                if bytes.len() >= buf.len() {
                    return Err(TransportError::InvalidArgument);
                }
                buf[..bytes.len()].copy_from_slice(bytes);
                buf[bytes.len()] = 0; // Null terminator
                buf
            }
            None => [0u8; LOCATOR_BUFFER_SIZE],
        };

        // Build mode string
        let mode: &[u8] = match config.mode {
            SessionMode::Client => b"client\0",
            SessionMode::Peer => b"peer\0",
        };

        // Build null-terminated property strings on the stack
        // Each key/value is at most 64 bytes
        let mut key_bufs = [[0u8; CONFIG_PROPERTY_SIZE]; MAX_SESSION_PROPERTIES];
        let mut val_bufs = [[0u8; CONFIG_PROPERTY_SIZE]; MAX_SESSION_PROPERTIES];
        let mut c_props: [crate::zpico::zpico_property_t; MAX_SESSION_PROPERTIES] =
            unsafe { core::mem::zeroed() };

        let mut prop_count = 0usize;

        // Copy explicit properties from config.
        //
        // phase-206 W3 — both of the drops that used to live here are errors
        // now. The loop bound was `.min(MAX_SESSION_PROPERTIES)`, so a ninth
        // property vanished, and an over-long key or value `continue`d. Either
        // way the session opened and reported success while running a
        // configuration the caller never asked for — which is the whole class
        // this work item is about: a configuration line that is silently
        // dropped is indistinguishable from one that took effect, so the next
        // person debugs the transport rather than the input.
        if properties.len() > MAX_SESSION_PROPERTIES {
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "session config: {} properties supplied, this build carries at most {} \
                 (raise MAX_SESSION_PROPERTIES in nros-rmw-zenoh's shim; it is a stack \
                 array, so the embedded cap is deliberately small)",
                properties.len(),
                MAX_SESSION_PROPERTIES
            );
            return Err(TransportError::InvalidArgument);
        }
        for &(key, value) in properties {
            let key_bytes = key.as_bytes();
            let val_bytes = value.as_bytes();
            if key_bytes.len() >= CONFIG_PROPERTY_SIZE || val_bytes.len() >= CONFIG_PROPERTY_SIZE {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "session config: property '{}' does not fit this build's {}-byte \
                     key/value buffer",
                    key,
                    CONFIG_PROPERTY_SIZE
                );
                return Err(TransportError::InvalidArgument);
            }
            key_bufs[prop_count][..key_bytes.len()].copy_from_slice(key_bytes);
            key_bufs[prop_count][key_bytes.len()] = 0;
            val_bufs[prop_count][..val_bytes.len()].copy_from_slice(val_bytes);
            val_bufs[prop_count][val_bytes.len()] = 0;
            c_props[prop_count] = crate::zpico::zpico_property_t {
                key: key_bufs[prop_count].as_ptr().cast(),
                value: val_bufs[prop_count].as_ptr().cast(),
            };
            prop_count += 1;
        }

        // Issue 0330 — nothing to dial (peer mode, or a no_std client that
        // supplied no locator) must pass NO endpoint, never a bare `""`, which
        // zpico would install as a real, broken CONNECT endpoint.
        let locator_opt = dial.map(|_| locator.as_slice());

        let context = Context::with_config(locator_opt, mode, &c_props[..prop_count])
            .map_err(TransportError::from)?;

        // Register the reply waker callback for async service client support
        super::service::register_reply_waker(context.handle());

        // SAFETY: the session handle is live; a NULL callback installs nothing
        // and answers whether the link's stack has the hook.
        let link_rx_notify = unsafe {
            zpico_sys::zpico_set_link_rx_notify(context.handle(), None, core::ptr::null_mut())
        } == 0;
        let session = Self {
            context,
            per_node_liveliness: heapless::Vec::new(),
            link_rx_notify,
            entity_counter: portable_atomic::AtomicU32::new(1),
            domain_id: config.domain_id,
            graph_cache_started: false,
            graph_discovery_off: false,
            data_keys: [None; crate::zpico::ZPICO_MAX_PUBLISHERS],
        };

        // RFC-0128 D8 (phase-554 W3) -- no node is announced at session open.
        // The session's name is a label, not a node: a node is announced with
        // its first entity (`ensure_node_liveliness`), as Cyclone already does
        // (issue 1269). A direct-API image's entities carry the configured
        // name, so that image still shows its one node once it creates one.
        Ok(session)
    }

    /// Check if the session is open
    pub fn is_open(&self) -> bool {
        self.context.is_open()
    }

    /// Check if this backend requires polling
    ///
    /// For shim transport, this always returns true - manual polling is required.
    pub fn uses_polling(&self) -> bool {
        self.context.uses_polling()
    }

    /// Combined poll and keepalive operation
    ///
    /// This is the recommended way to drive the session. Call this
    /// periodically (e.g., every 10ms) from your main loop or RTIC task.
    ///
    /// # Arguments
    ///
    /// * `timeout_ms` - Maximum time to wait (0 = non-blocking)
    ///
    /// # Returns
    ///
    /// Number of events processed, or error
    pub fn spin_once(&self, timeout_ms: u32) -> Result<i32, TransportError> {
        self.context
            .spin_once(timeout_ms)
            .map_err(TransportError::from)
    }

    /// Get a reference to the underlying Context
    pub fn inner(&self) -> &Context {
        &self.context
    }

    /// Get the session's Zenoh ID
    ///
    /// The Zenoh ID uniquely identifies this session in the Zenoh network.
    /// It is used in liveliness token key expressions for ROS 2 discovery.
    pub fn zid(&self) -> Result<ZenohId, TransportError> {
        self.context.zid().map_err(TransportError::from)
    }

    /// Declare a liveliness token for ROS 2 discovery
    ///
    /// This creates a liveliness token at the given key expression,
    /// allowing ROS 2 nodes using rmw_zenoh to discover this entity.
    ///
    /// The key expression should be null-terminated.
    pub fn declare_liveliness(&self, keyexpr: &[u8]) -> Result<LivelinessToken, TransportError> {
        self.context
            .declare_liveliness(keyexpr)
            .map_err(TransportError::from)
    }

    /// Declare a node liveliness token for ROS 2 participant discovery
    ///
    /// Creates an NN liveliness token so ROS 2 tools (`ros2 node list`)
    /// can discover this node. The token is kept alive for the session lifetime.
    pub fn declare_node_liveliness(
        &self,
        domain_id: u32,
        namespace: &str,
        node_name: &str,
    ) -> Option<LivelinessToken> {
        if !self.should_declare_liveliness() {
            return None;
        }

        self.declare_entity_liveliness(|zid, _entity_id| {
            Ros2Liveliness::node_keyexpr::<256>(domain_id, zid, namespace, node_name)
        })
    }

    #[inline]
    fn should_declare_liveliness(&self) -> bool {
        // issue 0283 — liveliness is ON everywhere. It used to be disabled
        // wholesale on FreeRTOS (phase-127.B, 6866903ab) to dodge a
        // declaration that could block once a second peer joined; that
        // blocking path was the pre-0269 declare stack (slot exhaustion +
        // the short-write `_z_send_tcp`), both fixed. A ROS 2 graph that
        // no tool can see is not an acceptable steady state for hardware —
        // `ros2 node list` is how an integrator confirms a safety MCU
        // joined the system.
        //
        // Deliberate opt-out for peer-to-peer fixtures that want the wire
        // quiet: the `no-liveliness` cargo feature.
        !cfg!(feature = "no-liveliness")
    }

    /// Helper: build a liveliness keyexpr using a closure and declare it. The
    /// closure receives a freshly-allocated per-session entity id (issue #0292)
    /// for the `<node_id>/<id>` token field; entity builders embed it so each
    /// entity is graph-distinct, while the node builder ignores it (nodes use the
    /// fixed `0/0`).
    fn declare_entity_liveliness(
        &self,
        build_keyexpr: impl FnOnce(&ZenohId, u32) -> heapless::String<256>,
    ) -> Option<LivelinessToken> {
        let zid = self.zid_or_log()?;
        let entity_id = self.next_entity_id();
        let keyexpr = build_keyexpr(&zid, entity_id);
        self.declare_keyexpr(&keyexpr)
    }

    /// Issue 1495 — an entity's token AND its gid, from ONE keyexpr.
    ///
    /// `rmw_zenoh_cpp` derives an entity's gid by hashing that entity's
    /// liveliness keyexpr (`entity_gid`), so the attachment gid a stock peer
    /// reads off our samples, the gid `get_gid_for_publisher` reports, and the
    /// gid a stock graph query prints for our token are one value only if all
    /// three come from the keyexpr this function builds. That is why the gid is
    /// derived HERE, beside the declaration, rather than in the entity's
    /// constructor: the constructor never sees the keyexpr.
    ///
    /// The keyexpr is built whether or not a token is DECLARED. The
    /// `no-liveliness` opt-out quiets the wire; it does not make an entity
    /// anonymous, and a publisher still stamps a gid into every sample.
    ///
    /// An entity with no node (a transport-level publisher created without
    /// `TopicInfo::node_name`) has no keyexpr any peer could parse, so no
    /// token. Its gid is then the same hash over what DOES identify it — the
    /// session id and the entity id — which keeps it unique and deterministic
    /// without pretending to be a token a peer could rebuild.
    fn entity_identity(
        &self,
        node_name: Option<&str>,
        build_keyexpr: impl FnOnce(&ZenohId, u32, &str) -> heapless::String<256>,
    ) -> (Option<LivelinessToken>, [u8; super::RMW_GID_SIZE]) {
        // A zid failure is logged by `zid_or_log`; the entity still needs a
        // gid, and an all-zero session id plus the entity id is the least
        // wrong one available (the session is not open, so nothing will be
        // published under it anyway).
        let zid = self
            .zid_or_log()
            .unwrap_or_else(|| ZenohId::from_bytes([0u8; 16]));
        let entity_id = self.next_entity_id();
        match node_name {
            Some(node_name) => {
                let keyexpr = build_keyexpr(&zid, entity_id, node_name);
                let gid = super::entity_gid::entity_gid(keyexpr.as_str());
                let token = if self.should_declare_liveliness() {
                    self.declare_keyexpr(&keyexpr)
                } else {
                    None
                };
                (token, gid)
            }
            None => {
                let mut zid_hex = [0u8; super::ZID_HEX_SIZE];
                zid.to_hex_bytes(&mut zid_hex);
                let mut key: heapless::String<64> = heapless::String::new();
                let _ = core::fmt::write(
                    &mut key,
                    format_args!(
                        "{}/0/{}",
                        core::str::from_utf8(&zid_hex).unwrap_or(""),
                        entity_id
                    ),
                );
                (None, super::entity_gid::entity_gid(key.as_str()))
            }
        }
    }

    fn next_entity_id(&self) -> u32 {
        self.entity_counter
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
    }

    fn zid_or_log(&self) -> Option<ZenohId> {
        // phase-412 — every arm below SAYS why it produced `None`.
        //
        // This helper returned `Option`, and `.ok()` on the declare erased the
        // error type at the boundary, so no caller could recover it even in
        // principle. Six creation paths inherited that: a token that failed
        // because `ZPICO_MAX_LIVELINESS` was exhausted, one that failed on a
        // zid, one whose keyexpr overran 256 bytes, and the deliberate
        // feature opt-out all arrived as the same `None`, and every one of them
        // still returned `Ok(entity)`. The entity works and is invisible to
        // `ros2 node list` for the life of the process.
        //
        // Issue 0870 spent its investigation blocked on exactly this — "whether
        // the other five also failed is currently unknowable, and that
        // distinction is the diagnosis" — and ruled this function out as a
        // suspect *because* it swallows, which is not the same as innocent.
        //
        // The shape is `acquire_session_slot`'s (`zpico.rs`): name the knob,
        // say what was exceeded, and log through `nros_log` rather than
        // `cfg(feature = "std")`. Issue 0697 is why the gate matters — a
        // std-gated arm leaves the pool mute on firmware, and firmware is where
        // a fixed-size pool actually fills. Issue 0589 is why it is `nros_log`
        // and not `println!`.
        //
        // Still `Option`: the six callers treat "no token" as non-fatal by
        // design (RFC — a graph outage is not a data outage), and issue 0283
        // settled that a missing token must be ANNOUNCED, not fatal. What
        // changes is that it is no longer silent.
        match self.context.zid() {
            Ok(zid) => Some(zid),
            Err(_e) => {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "liveliness: no zenoh id, so no token was declared — this \
                     entity will not appear in `ros2 node list`."
                );
                None
            }
        }
    }

    fn declare_keyexpr(&self, keyexpr: &heapless::String<256>) -> Option<LivelinessToken> {
        #[cfg(feature = "std")]
        log::debug!("liveliness keyexpr: {}", keyexpr.as_str());

        let mut buf = [0u8; 257];
        let bytes = keyexpr.as_bytes();
        if bytes.len() < buf.len() {
            buf[..bytes.len()].copy_from_slice(bytes);
            buf[bytes.len()] = 0;
            match self.context.declare_liveliness(&buf[..=bytes.len()]) {
                Ok(token) => Some(token),
                Err(e) => {
                    // `Full` is the one a reader can act on, and it names a
                    // DIFFERENT knob from every other pool in this crate. The C
                    // side already distinguishes exhaustion (-6) from a genuine
                    // declare failure (-1); that distinction died at the `.ok()`
                    // and is preserved here.
                    nros_log::log_error!(
                        nros_log::get_logger("nros_rmw_zenoh"),
                        "liveliness: declare failed ({:?}) for a {}-byte keyexpr \
                         — this entity is created and WORKING but invisible to \
                         `ros2 node list` / `ros2 topic info`. If this is \
                         `Full`, the image exceeded NROS_ZENOH_MAX_LIVELINESS: every \
                         node takes one token and every publisher, subscriber, \
                         service server and client takes one more.",
                        e,
                        bytes.len()
                    );
                    // Issue 1828 — the KEY is what says which segment is
                    // malformed, and an embedded image has no other output. A
                    // log record holds ~64 bytes (`nros_log` BUFFER_SIZE), so a
                    // key that fit in the line above was cut at its first
                    // words; it follows here in chunks that each fit.
                    log_keyexpr_chunks(keyexpr.as_str());
                    None
                }
            }
        } else {
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "liveliness: keyexpr is {} bytes and the buffer holds {} — no \
                 token declared, so this entity is invisible to ROS 2 tooling.",
                bytes.len(),
                buf.len() - 1
            );
            None
        }
    }

    /// Phase 268 W2 — lazily declare a per-node NN liveliness token the first
    /// time an entity for `node_name` is created.
    ///
    /// Subsequent calls for the same name are no-ops (dedup).  The token is
    /// held in `per_node_liveliness` for the session lifetime; dropping it
    /// would undeclare the node in `ros2 node list`.
    // Issue 0143 — the #129-era Zephyr gate here is LIFTED: the "deadlock"
    // this declare hit was the #139 socket-timeout starvation (5 s recv
    // window serializing every tx), fixed at the root. Per-node tokens are
    // back on every platform, restoring per-component `ros2 node list`
    // fidelity on Zephyr.
    /// phase-381 W3 — drain a standing liveliness query, parsed.
    ///
    /// The one place the graph is read. Ten vtable slots differ only in which
    /// entities they keep and what they report, so the drain, the parse, the
    /// skip-never-truncate rule and the warm-up policy live here rather than in
    /// ten copies — the second spelling is what this codebase keeps paying for.
    ///
    /// `f` returns `false` to stop early, which is the visitor contract's way
    /// for a caller with a bound to stop paying for the rest.
    ///
    /// **Never blocks.** The slot contract forbids it and takes no timeout, so
    /// this reports what has ALREADY arrived: it drains the standing query and
    /// starts the next once this one has finished. A first call therefore sees
    /// a partial graph and later calls see more — the warm-up Design note 3
    /// describes. Blocking here would stall the executor's only thread inside
    /// an introspection call.
    fn for_each_entity(
        &mut self,
        which: GraphQuery,
        f: &mut dyn FnMut(&Ros2LivelinessEntity<'_>) -> bool,
    ) -> Result<(), TransportError> {
        // Used only to label the diagnostics below; the cache is shape-agnostic.
        let _ = which;
        // One standing cache serves every caller and every shape (issue 0903).
        // `which` no longer selects a query — a node token and an entity token
        // arrive through the same subscriber, and callers already filter by
        // `EntityKind`. It survives only to label the diagnostics.
        self.ensure_graph_cache()?;
        graph_cache_for_each(self.context.handle(), which_label(which), f).map(|_dropped| ())
    }

    /// Declare the standing liveliness subscriber, once.
    ///
    /// `**` covers both token shapes — a node token is 9 chunks and an entity
    /// token 13 — which a single-`*` pattern cannot. That width failed for the
    /// GET form, where the router tags replies per interest; it is the natural
    /// fit for a subscriber, which simply matches.
    fn ensure_graph_cache(&mut self) -> Result<(), TransportError> {
        if self.graph_cache_started {
            return Ok(());
        }
        if self.graph_discovery_off {
            return Err(TransportError::Unsupported);
        }
        let rc = start_graph_cache(self.context.handle(), self.domain_id)?;
        if rc == crate::zpico::ZPICO_ERR_CONFIG {
            // D9 (graph discovery off): this image declares its own tokens and
            // asks nothing about anyone else's. Said ONCE, at INFO, because it
            // is a configuration and not a fault -- but a graph query that
            // answers `Unsupported` with no word about why is the silent
            // outage issue 0283 forbids.
            self.graph_discovery_off = true;
            nros_log::log_info!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "graph discovery is compiled out (NROS_ZENOH_GRAPH_DISCOVERY=0): no \
                 liveliness subscriber and no graph cache. This image's own \
                 tokens are still declared; graph queries answer Unsupported and \
                 service clients call by key expression."
            );
            return Err(TransportError::Unsupported);
        }
        if rc < 0 {
            return Err(TransportError::Unsupported);
        }
        self.graph_cache_started = true;
        Ok(())
    }

    /// Retire a FINISHED sweep so the next public call starts a fresh one.
    ///
    /// Called once per public entry point, after every drain that call needs.
    /// Refresh the graph view before a public entry point reads it.
    ///
    /// With the sweep gone there is nothing to retire: the subscriber keeps the
    /// cache current on its own, so this only guarantees the subscriber EXISTS
    /// before the first read. Kept as a named step because the call sites read
    /// better for it, and because the ordering it used to protect — refresh once
    /// per entry point, never inside a drain — is still the rule.
    fn refresh_query(&mut self, _which: GraphQuery) {
        let _ = self.ensure_graph_cache();
    }

    /// Count the entities of one kind on a topic — phase-381 W3.
    ///
    /// `count_publishers` / `count_subscribers` differ only by kind, and so
    /// (issue 1978) do `count_clients` / `count_services`.
    fn count_entities_on_topic(
        &mut self,
        kind: EntityKind,
        topic_name: &str,
    ) -> Result<usize, TransportError> {
        let mangled = Ros2Liveliness::mangle_topic_name_pub::<256>(topic_name);
        let mut n = 0usize;
        self.for_each_entity(GraphQuery::Entities, &mut |e| {
            if e.kind == kind && e.topic == Some(mangled.as_str()) {
                n += 1;
            }
            true
        })?;
        Ok(n)
    }

    /// phase-381 W3 — group entities by NAME and report each name once.
    ///
    /// The visitor contract is "a name and the types on it", but the wire is one
    /// token per entity, so the same topic arrives once per publisher. Grouping
    /// needs dedup, and there is no allocator here.
    ///
    /// So: one pass to find the next name not yet reported, a second to collect
    /// that name's types. Quadratic in the number of distinct names, which is
    /// the right trade at this size — the alternative is a heap map, and the
    /// bound is the reply buffer, not the graph. Everything is BORROWED; the
    /// only owned storage is a fixed array of type pointers.
    ///
    /// A name whose type list overflows `GRAPH_TYPES_MAX` is reported with the
    /// types that fit rather than dropped: the contract says `types_count` may
    /// be short on a partial graph, and a topic reported with one of its two
    /// types is still true, where dropping the topic is not.
    fn names_and_types(
        &mut self,
        kinds: &[EntityKind],
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), TransportError> {
        self.names_and_types_filtered(kinds, None, visit)
    }

    /// phase-381 W3 — the grouping, optionally narrowed to ONE node.
    ///
    /// `node` is `(name, MANGLED namespace)`. The whole-graph forms pass `None`
    /// and the `*_by_node` forms pass `Some`, so the dedup exists once: four
    /// per-node slots plus two whole-graph ones would otherwise be six copies
    /// of one two-pass algorithm. The grouping itself is
    /// [`group_names_and_types`]; this method supplies the filtered entities.
    fn names_and_types_filtered(
        &mut self,
        kinds: &[EntityKind],
        node: Option<(&str, &str)>,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), TransportError> {
        let r = group_names_and_types(
            |f| {
                self.for_each_entity(GraphQuery::Entities, &mut |e| {
                    if !kinds.contains(&e.kind) || !entity_on_node(e, node) {
                        return true;
                    }
                    match e.topic {
                        Some(topic) => f(topic, e.type_name),
                        None => true,
                    }
                })
            },
            visit,
        );
        // One refresh for the WHOLE grouping, after every pass it needed.
        self.refresh_query(GraphQuery::Entities);
        r
    }

    fn ensure_node_liveliness(&mut self, domain_id: u32, namespace: &str, node_name: &str) {
        if node_name.is_empty() {
            return;
        }
        // Dedup: already declared for this name.
        if self
            .per_node_liveliness
            .iter()
            .any(|(n, _)| n.as_str() == node_name)
        {
            return;
        }
        // Treat empty namespace as root "/" — same as the #104 primary path.
        let ns = nros_rmw::canonical_namespace(namespace);
        let Some(tok) = self.declare_node_liveliness(domain_id, ns, node_name) else {
            // phase-412 — this was an `if let Some` with no `else`. The reason
            // is logged one frame down in `declare_entity_liveliness`; what
            // this arm adds is WHICH NODE was lost, which that frame cannot
            // know.
            nros_log::log_error!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "liveliness: node `{}` declared no token (reason logged above) \
                 — it will not appear in `ros2 node list`.",
                node_name
            );
            return;
        };
        let mut key: heapless::String<64> = heapless::String::new();
        {
            // phase-412 — a node name past 64 bytes was truncated to EMPTY
            // here, which then makes the dedup check above miss and re-declare
            // the node on every entity creation, burning a
            // ZPICO_MAX_LIVELINESS slot each time. A feeder for the exhaustion
            // this sweep is about, so it says so.
            if key.push_str(node_name).is_err() {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "liveliness: node name `{}` exceeds the {}-byte dedup key, \
                     so this node will be RE-DECLARED on every entity it \
                     creates and will exhaust NROS_ZENOH_MAX_LIVELINESS.",
                    node_name,
                    key.capacity()
                );
            }
        }
        {
            // phase-412 — the push was `let _ =` with the overflow admitted in
            // a trailing comment. Losing here is worse than it looks: `tok` is
            // moved into the discarded `Err` and dropped immediately, which
            // UNDECLARES the token that was just declared on the wire. The
            // ceiling is MAX_PER_NODE_LIVELINESS, a different number from
            // ZPICO_MAX_LIVELINESS, so the two can disagree.
            if self.per_node_liveliness.push((key, tok)).is_err() {
                nros_log::log_error!(
                    nros_log::get_logger("nros_rmw_zenoh"),
                    "liveliness: node `{}` was declared and then immediately \
                     UNDECLARED — the per-node table holds {} and is full. \
                     Raise NROS_EXECUTOR_MAX_NODES, which is what sizes it.",
                    node_name,
                    MAX_PER_NODE_LIVELINESS
                );
            }
        }
    }
}

/// issue 0829 — what THIS backend resolves `rmw_qos_profile_system_default`
/// to, applied at every create entry via `QoSProfile::resolve_system_default`.
///
/// The three policies mirror `rmw_zenoh_cpp`'s `QoS::QoS()`
/// (`RMW_ZENOH_DEFAULT_RELIABILITY` RELIABLE, `_DURABILITY` VOLATILE,
/// `_HISTORY` KEEP_LAST), which is also what `rmw_cyclonedds_cpp` folds the
/// same sentinels to — the two reference RMWs agree on everything except the
/// depth.
///
/// The depth deliberately does NOT mirror upstream's 42. That number is
/// `rmw_zenoh_cpp`'s figure for its own buffers; ours is
/// `SUBSCRIBER_RING_DEPTH`, the statically-allocated per-subscriber ring the
/// shim actually enforces (`shim/subscriber.rs:51-57`, overflow drops at
/// `:1538`; build-time `ZPICO_SUBSCRIBER_RING_DEPTH`, default 4). Advertising
/// a depth we cannot honour is the lie issue 0829 is about, and the depth
/// reaches a peer only through the liveliness-token keyexpr, where history and
/// depth are not RxO policies and so do not gate matching.
const ZENOH_SYSTEM_DEFAULTS: nros_rmw::QoSSystemDefaults = nros_rmw::QoSSystemDefaults {
    reliability: nros_rmw::QoSReliabilityPolicy::Reliable,
    durability: nros_rmw::QoSDurabilityPolicy::Volatile,
    history: nros_rmw::QoSHistoryPolicy::KeepLast,
    depth: crate::config::SUBSCRIBER_RING_DEPTH as u32,
};

impl ZenohSession {
    /// Issue 2493 -- a counted holder of the zenoh publisher this session
    /// already has on `topic`'s data key with the same declare-time options,
    /// or `None` (nothing to share, the holder is gone, or `qos` is
    /// TRANSIENT_LOCAL, whose retention is per publisher).
    pub(super) fn share_data_publisher(
        &self,
        topic: &TopicInfo,
        qos: &QoSProfile,
    ) -> Option<crate::zpico::Publisher<'static>> {
        if qos.durability == nros_rmw::QoSDurabilityPolicy::TransientLocal {
            return None;
        }
        let want = DataKey::of(topic, qos);
        self.data_keys
            .iter()
            .enumerate()
            .filter(|(_, k)| **k == Some(want))
            .find_map(|(h, _)| self.context.share_publisher(i32::try_from(h).ok()?))
    }

    /// Issue 2493 -- record that zenoh publisher `handle` publishes on
    /// `topic`'s data key. A TRANSIENT_LOCAL publisher is recorded as
    /// unshareable (its row is cleared), so a later VOLATILE one declares its
    /// own.
    pub(super) fn note_data_publisher(&mut self, handle: i32, topic: &TopicInfo, qos: &QoSProfile) {
        let Some(row) = usize::try_from(handle)
            .ok()
            .and_then(|h| self.data_keys.get_mut(h))
        else {
            return;
        };
        *row = (qos.durability != nros_rmw::QoSDurabilityPolicy::TransientLocal)
            .then(|| DataKey::of(topic, qos));
    }

    // Issue 2493.
    /// Declare a node's writer on `topic`'s data key: one ROS
    /// publisher in the graph (a publisher liveliness token under
    /// `topic.node_name`, its own gid and sequence number) that puts through
    /// the zenoh publisher this session holds on the key, declaring one only
    /// when it holds none. Several nodes may share one data key this way;
    /// see [`super::NodeTopicWriter`].
    ///
    /// `&mut self`, not `&self`: announcing the writer's node
    /// (`ensure_node_liveliness`) and recording the data key are writes to
    /// the session, as they are for `create_publisher`.
    ///
    /// # Errors
    ///
    /// [`TransportError::InvalidArgument`] when `topic.node_name` is absent
    /// or empty (the writer exists to be listed under a node);
    /// [`TransportError::Backend`] for a TRANSIENT_LOCAL `qos` (VOLATILE
    /// only); otherwise what the publisher declaration answers.
    pub fn declare_node_topic_writer(
        &mut self,
        topic: &TopicInfo<'_>,
        qos: &QoSProfile,
    ) -> Result<super::NodeTopicWriter, TransportError> {
        let Some(node_name) = topic.node_name.filter(|n| !n.is_empty()) else {
            return Err(TransportError::InvalidArgument);
        };
        if qos.durability == nros_rmw::QoSDurabilityPolicy::TransientLocal {
            return Err(TransportError::Backend(
                "a node topic writer is VOLATILE only: TRANSIENT_LOCAL needs a \
                 retention cache of its own, which is a publisher's; create a \
                 publisher instead",
            ));
        }
        // The same resolution `create_publisher` applies, in its order, so
        // the token carries what this backend does.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Publisher,
            topic.name,
            *qos,
        );
        let qos = qos.resolve_system_default(&ZENOH_SYSTEM_DEFAULTS);
        let qos = super::qos::admit(super::qos::EntityKind::Publisher, topic.name, &qos)?;
        let data_key = match self.share_data_publisher(topic, &qos) {
            Some(p) => p,
            None => super::publisher::declare_data_publisher(
                &self.context,
                &super::publisher::DataKeyexpr::of(topic)?,
                topic,
                &qos,
            )?,
        };
        self.note_data_publisher(data_key.handle(), topic, &qos);
        self.ensure_node_liveliness(topic.domain_id, topic.namespace, node_name);
        let (token, gid) = self.entity_identity(Some(node_name), |zid, entity_id, node_name| {
            Ros2Liveliness::publisher_keyexpr::<256>(
                topic.domain_id,
                zid,
                entity_id,
                topic.namespace,
                node_name,
                topic,
                &qos,
            )
        });
        Ok(super::NodeTopicWriter::new(data_key, token, gid))
    }

    /// Issue 2493 -- the session's zenoh session handle, so a
    /// [`super::NodeTopicWriter`] can refuse a put on a session it was not
    /// declared on.
    pub(super) fn zenoh_session(&self) -> *mut zpico_sys::zpico_session_t {
        self.context.handle()
    }
}

impl Session for ZenohSession {
    /// The name this backend registers under (`nros_rmw_zenoh_register`),
    /// NOT `rmw_zenoh_cpp`: this is zenoh-pico speaking `rmw_zenoh_cpp`'s wire,
    /// and the identifier names the implementation, not the wire it speaks
    /// (`rmw_vtable.h`, `get_implementation_identifier`).
    const IMPLEMENTATION_IDENTIFIER: Option<&'static str> = Some("zenoh");

    type Error = TransportError;
    type PublisherHandle = ZenohPublisher;
    type SubscriptionHandle = ZenohSubscriber;
    type ServiceHandle = ZenohServiceServer;
    type ClientHandle = ZenohServiceClient;

    fn create_publisher(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<Self::PublisherHandle, Self::Error> {
        // GitHub #7382 -- a publisher that also sends E2E companion frames needs
        // the companion publisher beside it, asked with the same profile.
        let requested_qos = qos;
        // issue 0829 — resolve the SYSTEM_DEFAULT sentinel FIRST, before
        // anything is derived from the profile. The liveliness-token keyexpr
        // below serialises this QoS in upstream's numbering for a ROS
        // `rmw_zenoh_cpp` peer to parse out of the graph; upstream resolves in
        // `best_available_qos` before the token exists, so its tokens never
        // carry a sentinel and neither may ours.
        // issue 1973 — and BEST_AVAILABLE before either, against this
        // session's own graph cache, through the one shared rule. Normally
        // `nros-rmw-cffi` has already resolved it (the runtime reaches this
        // backend through `CffiSession`), so this is a no-op there; it is what
        // keeps a caller holding a `ZenohSession` directly from putting a
        // request value in the token. A cache that is not running yet answers
        // "nothing discovered", upstream's documented default — the race with
        // discovery upstream warns about, not a guess of ours.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Publisher,
            topic.name,
            qos,
        );
        let qos = qos.resolve_system_default(&ZENOH_SYSTEM_DEFAULTS);
        // phase-428 W9 — and the GRANT before the keyexpr, for the same reason
        // the resolve comes first: the token must carry what this backend does,
        // not what it was asked to do.
        let qos = super::qos::admit(super::qos::EntityKind::Publisher, topic.name, &qos)?;
        // Issue 2493 -- a VOLATILE publisher on one of the runtime's stock
        // topics, on a data key this session already publishes on, shares
        // that zenoh publisher: one data key, a liveliness token and gid per
        // ROS publisher. That is how every node of an image is a
        // `/parameter_events` (and `/rosout`) publisher without a zenoh
        // publisher slot each. Any other publisher keeps a zenoh publisher of
        // its own, exactly as before: sharing is not something a user
        // publisher asked for, and `declare_node_topic_writer` is the explicit
        // way to opt in.
        // Issue 2956 -- an on-demand publisher shares nothing and declares
        // nothing: it puts on its own key per call (`publish_on_demand`).
        let shared =
            if topic.on_demand && qos.durability != nros_rmw::QoSDurabilityPolicy::TransientLocal {
                None
            } else if shares_stock_writer(topic.name) {
                self.share_data_publisher(topic, &qos)
            } else {
                None
            };
        let mut publisher = ZenohPublisher::new_on(&self.context, topic, None, &qos, shared)?;
        self.note_data_publisher(publisher.zenoh_handle(), topic, &qos);
        // Phase 268 W2 — ensure a per-node NN token for this publisher's node.
        if let Some(node_name) = topic.node_name {
            self.ensure_node_liveliness(topic.domain_id, topic.namespace, node_name);
        }
        let (liveliness_token, gid) =
            self.entity_identity(topic.node_name, |zid, entity_id, node_name| {
                Ros2Liveliness::publisher_keyexpr::<256>(
                    topic.domain_id,
                    zid,
                    entity_id,
                    topic.namespace,
                    node_name,
                    topic,
                    &qos,
                )
            });
        publisher.set_liveliness(liveliness_token);
        publisher.set_gid(gid);
        if let Some(data_id) = topic.companion_data_id {
            self.attach_companion(&mut publisher, topic, requested_qos, data_id)?;
        }
        Ok(publisher)
    }

    /// Issue 2956 -- an on-demand publisher holds no zenoh publisher, so its
    /// sample is a bare `z_put` on the topic's data key, built here on the
    /// stack from `topic`; nothing of the key is held after the call. A
    /// publisher that holds one (every other publisher) publishes through it.
    fn publish_on_demand(
        &self,
        publisher: &Self::PublisherHandle,
        topic: &TopicInfo<'_>,
        data: &[u8],
    ) -> Result<(), Self::Error> {
        if !publisher.is_on_demand() {
            return nros_rmw::Publisher::publish_raw(publisher, data);
        }
        let key = super::publisher::DataKeyexpr::of(topic)?;
        publisher.put_on(&self.context, &key, data, topic.tx_express)
    }

    fn create_subscription(
        &mut self,
        topic: &TopicInfo,
        qos: QoSProfile,
    ) -> Result<Self::SubscriptionHandle, Self::Error> {
        // issue 0829 / 1973 — see `create_publisher`: resolve before the keyexpr.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Subscription,
            topic.name,
            qos,
        );
        let qos = qos.resolve_system_default(&ZENOH_SYSTEM_DEFAULTS);
        // phase-428 W9 — see `create_publisher`. This is the entity whose ring
        // a depth actually meets.
        let qos = super::qos::admit(super::qos::EntityKind::Subscription, topic.name, &qos)?;
        let mut subscriber = ZenohSubscriber::new(&self.context, topic, None, &qos)?;
        // Phase 268 W2 — ensure a per-node NN token for this subscriber's node.
        if let Some(node_name) = topic.node_name {
            self.ensure_node_liveliness(topic.domain_id, topic.namespace, node_name);
        }
        // `_gid`: a subscriber/server sends no attachment of its own, so it has
        // nowhere to put a gid; the entity id it consumes is what matters.
        let (liveliness_token, _gid) =
            self.entity_identity(topic.node_name, |zid, entity_id, node_name| {
                Ros2Liveliness::subscriber_keyexpr::<256>(
                    topic.domain_id,
                    zid,
                    entity_id,
                    topic.namespace,
                    node_name,
                    topic,
                    &qos,
                )
            });
        subscriber.set_liveliness(liveliness_token);
        Ok(subscriber)
    }

    fn create_service(
        &mut self,
        service: &ServiceInfo,
        qos: QoSProfile,
    ) -> Result<Self::ServiceHandle, Self::Error> {
        // phase-428 W9 — this was `let _ = qos;` under a TODO(193.1b), and a
        // discarded argument is a silent lie about what was honoured. What is
        // true is narrower than "cannot be applied": zenoh-pico has no
        // per-endpoint QoS slot on a queryable, so nothing reaches the WIRE —
        // but the request ring is ours, the refusals are ours, and the graph
        // declaration is ours. All three are applied here, and the token below
        // now carries the caller's granted profile instead of a hardcoded
        // `QoSProfile::services_default()` that had nothing to do with what
        // was asked for.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Service,
            service.name,
            qos,
        );
        let qos = qos.resolve_system_default(&ZENOH_SYSTEM_DEFAULTS);
        let qos = super::qos::admit(super::qos::EntityKind::Service, service.name, &qos)?;
        let mut server = ZenohServiceServer::new(&self.context, service, None)?;
        // Phase 268 W2 — ensure a per-node NN token for this server's node.
        if let Some(node_name) = service.node_name {
            self.ensure_node_liveliness(service.domain_id, service.namespace, node_name);
        }
        // `_gid`: a subscriber/server sends no attachment of its own, so it has
        // nowhere to put a gid; the entity id it consumes is what matters.
        let (liveliness_token, _gid) =
            self.entity_identity(service.node_name, |zid, entity_id, node_name| {
                Ros2Liveliness::service_server_keyexpr::<256>(
                    service.domain_id,
                    zid,
                    entity_id,
                    service.namespace,
                    node_name,
                    service,
                    &qos,
                )
            });
        server.set_liveliness(liveliness_token);
        server.set_granted_qos(qos);
        Ok(server)
    }

    fn create_client(
        &mut self,
        service: &ServiceInfo,
        qos: QoSProfile,
    ) -> Result<Self::ClientHandle, Self::Error> {
        // phase-428 W9 — see `create_service`: applied where it is ours to
        // apply (refusals, request ring, graph declaration), not discarded.
        let qos = nros_rmw::resolve_best_available_on(
            self,
            nros_rmw::BestAvailableRole::Service,
            service.name,
            qos,
        );
        let qos = qos.resolve_system_default(&ZENOH_SYSTEM_DEFAULTS);
        let qos = super::qos::admit(super::qos::EntityKind::Client, service.name, &qos)?;
        // Phase 268 W2 — ensure a per-node NN token for this client's node.
        if let Some(node_name) = service.node_name {
            self.ensure_node_liveliness(service.domain_id, service.namespace, node_name);
        }
        let (liveliness_token, gid) =
            self.entity_identity(service.node_name, |zid, entity_id, node_name| {
                Ros2Liveliness::service_client_keyexpr::<256>(
                    service.domain_id,
                    zid,
                    entity_id,
                    service.namespace,
                    node_name,
                    service,
                    &qos,
                )
            });
        // phase-428 W13 — the matched-server set `service_is_ready` answers
        // from IS the graph cache, so it must be running before the first
        // question. Started here, once per session (idempotent), rather than
        // per client: one standing liveliness subscriber feeds every client.
        // A refusal is not fatal to the client — `service_is_ready` then
        // reports `Err(Unsupported)`, which every wait loop reads as "cannot
        // say" and waits on, rather than as "no".
        //
        // With graph discovery compiled out (`ZPICO_GRAPH_DISCOVERY=0`) this is
        // the ONLY thing that changes for a client: the call itself was never a
        // graph lookup. `send_request` is a `z_get` on the service key
        // expression, which the router matches against the queryables it knows,
        // so a caller that does not gate on `service_is_ready` works unchanged.
        if let Err(_e) = self.ensure_graph_cache() {
            #[cfg(feature = "std")]
            log::warn!("graph cache unavailable; service_is_ready will report Unsupported: {_e:?}");
        }
        let mut client = ZenohServiceClient::new(&self.context, service, liveliness_token)?;
        client.set_gid(gid);
        client.set_granted_qos(qos);
        Ok(client)
    }

    fn close(&mut self) -> Result<(), Self::Error> {
        // Context is closed on drop
        Ok(())
    }

    fn drive_io(&mut self, timeout_ms: i32) -> Result<(), Self::Error> {
        // Idle deadline expiry is the transport's normal quiet state, not an
        // I/O failure. The polled shim branches (ThreadX, single-threaded
        // select) report "no inbound data before the timeout" as
        // ZPICO_ERR_TIMEOUT, while the condvar/semaphore branches return 0 —
        // without this mapping the executor's session-death counter (issue
        // 0355) grows on every quiet tick, and the C spin wrappers bail at
        // SPIN_ERROR_TOLERANCE: a quiet ThreadX C talker died after
        // 16×period (issue 0387; the Rust entry loops never read the
        // counter, which is why only the C arms fell over).
        let res = match self.spin_once(timeout_ms as u32) {
            Err(TransportError::Timeout) => Ok(0),
            r => r,
        };
        // issue 0589 — was a bare `std::eprintln!("DBG …")`, which is a
        // leftover debug print on the executor's hot path AND fatal on Zephyr
        // native_sim (std stdio recurses in `zvfs_write` until the stack is
        // gone). `trace` is the level a per-spin line belongs at; the sink
        // drops it unless someone asked.
        if let Err(ref e) = res {
            nros_log::nros_trace!(
                nros_log::get_logger("nros_rmw_zenoh"),
                "drive_io error: {e:?}"
            );
        }
        // GitHub #7298 -- a sample the drive just dropped in reassembly
        // returned success, so say so once.
        announce_defrag_drops();
        // GitHub #6832 -- no wake for "the drive did something". A message it
        // delivered has already woken whoever it is for, or the session when
        // nobody claims it (`WakeCell::wake_or_session`). What is left is link
        // traffic with nothing in it for a callback, at a rate the peer
        // decides, and the executor must not run a turn for it.
        res.map(|_| ())
    }

    unsafe fn set_wake_callback(
        &mut self,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) {
        // Issue #0317 — into this session's row of the wake table, where the
        // arrival hooks (`WakeCell::wake_or_session`) find it, on the read task or
        // inside a drive. Keyed by session, not process-global (issue 1929).
        super::set_runtime_wake_cb(super::session_wake_index(self.context.handle()), cb, ctx);
        // phase-521 W6 (RFC-0113 D4) — in CALLER mode nothing reads the link
        // between spins, so the arrival that ends the park is the network
        // stack's: the same callback becomes the link socket's receive
        // notification. Removed the same way (`cb == None`).
        if self.link_rx_notify {
            // SAFETY: the handle is live; `ctx` outlives the installation
            // (the runtime removes the callback before freeing it).
            let _ = unsafe { zpico_sys::zpico_set_link_rx_notify(self.context.handle(), cb, ctx) };
        }
    }

    unsafe fn set_link_callback(
        &mut self,
        cb: Option<unsafe extern "C" fn(ctx: *mut core::ffi::c_void)>,
        ctx: *mut core::ffi::c_void,
    ) -> bool {
        // The one place this backend sees bytes and no message: the socket's
        // receive notification, which `set_wake_callback` just gave its own
        // callback to. Same `ctx`, so a notification between the two calls
        // reaches a live context either way.
        if self.link_rx_notify {
            // SAFETY: as in `set_wake_callback`.
            let _ = unsafe { zpico_sys::zpico_set_link_rx_notify(self.context.handle(), cb, ctx) };
        }
        true
    }

    /// phase-467 Row 8 — the graph-CHANGE edge.
    ///
    /// **The signal already arrived; only the discrimination was thrown
    /// away.** `zpico_graph_cache_start` declares a standing
    /// `z_liveliness_declare_subscriber` with `history = true`, so the initial
    /// burst and every later token land in `graph_cache_sample_handler`, which
    /// calls `zpico_graph_set_apply` — a function that has always returned
    /// whether the token set CHANGED, and whose return the handler discarded
    /// with a `(void)`. Installing this is what reads it.
    ///
    /// A duplicate PUT, a DELETE of an absent key and a PUT that did not fit
    /// all return 0, so a no-op never becomes an edge. A DROPPED token
    /// (cache full) is deliberately NOT an edge either: the cache did not
    /// change, and firing there would say the graph moved when what moved is
    /// our ability to see it — `graph_cache_for_each`'s `dropped` counter is
    /// where that is reported, and it is a different question.
    unsafe fn set_graph_change_callback(
        &mut self,
        callback: Option<unsafe extern "C" fn(user_data: *const core::ffi::c_void, count: usize)>,
        user_data: *const core::ffi::c_void,
    ) -> Result<(), TransportError> {
        use portable_atomic::Ordering;
        let handle = self.context.handle();
        let idx = unsafe { zpico_sys::zpico_session_index(handle) };
        if idx < 0 || (idx as usize) >= ZPICO_MAX_SESSIONS {
            return Err(TransportError::Unsupported);
        }
        let i = idx as usize;
        let Some(f) = callback else {
            // Clear. The C side FIRST, so no sample can be in flight toward a
            // table row this is about to null — the reverse order is the
            // window a clear exists to close.
            unsafe { zpico_sys::zpico_set_graph_change_cb(handle, None) };
            GRAPH_CHANGE_CB[i].store(core::ptr::null_mut(), Ordering::Release);
            GRAPH_CHANGE_CTX[i].store(core::ptr::null_mut(), Ordering::Release);
            // `Ok` on a clear is the CAPABILITY answer the runtime probes
            // with: this backend has a graph. Whether the subscriber can be
            // declared on this build is the install's question, below.
            return Ok(());
        };
        // No subscriber, no edge. `ensure_graph_cache` is idempotent and is
        // what every graph query already calls, so installing a listener
        // before the first query is legal and warms the cache exactly once.
        self.ensure_graph_cache()?;
        // CTX before CB: the trampoline reads CB first and returns on NULL, so
        // publishing the context first means a fired callback never sees a
        // stale one.
        GRAPH_CHANGE_CTX[i].store(user_data as *mut core::ffi::c_void, Ordering::Release);
        GRAPH_CHANGE_CB[i].store(f as *mut (), Ordering::Release);
        unsafe { zpico_sys::zpico_set_graph_change_cb(handle, Some(graph_change_trampoline)) };
        Ok(())
    }

    /// phase-521 W6 (RFC-0113 D4) — which readiness this session really has.
    ///
    /// In THREAD mode zenoh-pico's own executor thread reads the link and the
    /// arrival hook fires the wake callback installed above, so an arrival
    /// ends the executor's park: `Notify`.
    ///
    /// In CALLER mode (ThreadX, bare metal) nothing reads the link outside
    /// `zpico_spin_once`, and the wake callback fires only from `drive_io`.
    /// The park still ends on an arrival when the board's platform park is
    /// woken by the link's receive interrupt, which a board states with
    /// [`set_caller_rx_wakes_park`] (phase-521 W5: mps2-an385's LAN9118 and
    /// UART0 lines), or when the link's network stack calls the wake callback
    /// on a receive (ThreadX over NetX Duo, phase-521 W6). Then the drive
    /// after the park reads the frame, and the session states `Notify`. Otherwise a park would wait out its whole
    /// bound with data on the link, so the session states `None` and the
    /// executor keeps draining it from `drive_io`.
    ///
    /// zenoh reaches the runtime through `RustBackendAdapter`, which always
    /// fills the `readiness_source` slot from this method.
    fn readiness_source(&self) -> nros_rmw::ReadinessSource {
        // SAFETY: no arguments; reads a build-time constant.
        if unsafe { zpico_sys::zpico_drives_on_thread() }
            || caller_rx_wakes_park()
            || self.link_rx_notify
        {
            nros_rmw::ReadinessSource::Notify
        } else {
            // RFC-0151 D18 (#6456): a single-thread build on a POSIX host has a
            // descriptor the executor can park on, so the park ends on an
            // arrival and the drive after it reads the frame.
            // SAFETY: the handle is this open session's.
            match unsafe { zpico_sys::zpico_link_fd(self.context.handle()) } {
                -1 => nros_rmw::ReadinessSource::None,
                fd => nros_rmw::ReadinessSource::Waitable(fd),
            }
        }
    }

    /// RFC-0113 D6 — a deadline only when the executor has work at it.
    ///
    /// In RFC-0110 THREAD mode zenoh-pico's own executor thread runs the
    /// lease, keep-alive, query timeout and reconnect, so this session owes
    /// the executor nothing and reports `None`. The constant it used to report
    /// (phase 110.0) woke every idle tier every 3.3 s for no work.
    ///
    /// In single-thread CALLER mode (bare metal) those futures run only
    /// inside `zpico_spin_once`, and zenoh-pico says when the soonest is due
    /// (`zpico_next_wake_ms`, phase-521 W5): the session reports exactly that,
    /// and `None` when nothing is scheduled. The link read future is not
    /// counted, because it only polls: its 1 ms idle wake is what the board's
    /// receive interrupt replaces, and a session whose board has none states
    /// `None` readiness and is drained by `drive_io` instead of parked.
    ///
    /// ThreadX's CALLER mode runs a multi-thread zenoh-pico build, read under
    /// the executor's lock (phase-521 W6). A build that cannot answer keeps
    /// one keep-alive interval (`Z_TRANSPORT_LEASE /
    /// Z_TRANSPORT_LEASE_EXPIRE_FACTOR`, ~3.3 s).
    fn next_deadline_ms(&self) -> Option<u32> {
        // Z_TRANSPORT_LEASE = 10000 ms, Z_TRANSPORT_LEASE_EXPIRE_FACTOR = 3
        const ZENOH_KEEPALIVE_INTERVAL_MS: u32 = 10_000 / 3;
        // SAFETY: no arguments; reads a build-time constant.
        if unsafe { zpico_sys::zpico_drives_on_thread() } {
            return None;
        }
        let mut ms = 0u64;
        // SAFETY: the session handle is live for `&self`; `ms` is a valid out-pointer.
        match unsafe { zpico_sys::zpico_next_wake_ms(self.context.handle(), &mut ms) } {
            1 => Some(u32::try_from(ms).unwrap_or(u32::MAX)),
            0 => None,
            _ => Some(ZENOH_KEEPALIVE_INTERVAL_MS),
        }
    }

    fn ping_session(&mut self, _timeout_ms: i32) -> Result<(), Self::Error> {
        // Phase 124.F.2 — zenoh-pico's closest match to a true ping
        // is `zp_send_keep_alive`. Fire one frame; success means the
        // transport accepted it (TCP / serial / shm send returned OK,
        // i.e. the link is still alive from the local side). Failure
        // surfaces as `Timeout` per the 124.F.1 semantics so callers
        // can tear down + re-open the session on a dead link.
        //
        // The `timeout_ms` argument is ignored — the underlying call
        // is synchronous and non-blocking. We don't honour the budget
        // because the call returns within microseconds either way.
        // True round-trip ping would need a `z_send_ping` API that
        // zenoh-pico hasn't yet exposed; deferred to a follow-up
        // when upstream lands one.
        let rc = unsafe { zpico_sys::zpico_send_keep_alive(self.context.handle()) };
        if rc == 0 {
            Ok(())
        } else {
            Err(TransportError::Timeout)
        }
    }

    /// phase-381 W3 — enumerate nodes from the standing liveliness query.
    ///
    /// Thin over `for_each_entity` (private); the drain, the parse and the
    /// warm-up policy live there because ten slots share them.
    fn get_node_names(
        &mut self,
        visit: &mut dyn FnMut(&str, &str, Option<&str>) -> bool,
    ) -> Result<(), Self::Error> {
        let r = self.for_each_entity(GraphQuery::Nodes, &mut |e| {
            if e.kind != EntityKind::Node {
                return true;
            }
            let ns = Ros2Liveliness::demangle_topic_name::<128>(e.namespace);
            // `enclave` is None: the token carries one, but ours is always the
            // root, and reporting a value we do not track would be worse than
            // saying we do not.
            visit(e.node_name, ns.as_str(), None)
        });
        self.refresh_query(GraphQuery::Nodes);
        r
    }

    fn count_publishers(&mut self, topic_name: &str) -> Result<usize, Self::Error> {
        self.count_entities_on_topic(EntityKind::Publisher, topic_name)
    }

    fn count_subscribers(&mut self, topic_name: &str) -> Result<usize, Self::Error> {
        self.count_entities_on_topic(EntityKind::Subscriber, topic_name)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_count_clients`, from the same graph
    /// cache as `count_publishers`. A service token carries the service name
    /// mangled exactly as a topic name, so the one counting body serves both.
    fn count_clients(&mut self, service_name: &str) -> Result<usize, Self::Error> {
        self.count_entities_on_topic(EntityKind::ServiceClient, service_name)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_count_services`. See
    /// [`Self::count_clients`].
    fn count_services(&mut self, service_name: &str) -> Result<usize, Self::Error> {
        self.count_entities_on_topic(EntityKind::ServiceServer, service_name)
    }

    /// Issue 1978 — upstream (Jazzy) `rmw_event_type_is_supported`, from the
    /// one kind table the entities' `supports_event` also read.
    fn event_type_is_supported(kind: nros_rmw::EventKind) -> bool {
        super::events::event_type_is_supported(kind)
    }

    fn get_topic_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), Self::Error> {
        self.names_and_types(&[EntityKind::Publisher, EntityKind::Subscriber], visit)
    }

    fn get_service_names_and_types(
        &mut self,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), Self::Error> {
        self.names_and_types(
            &[EntityKind::ServiceServer, EntityKind::ServiceClient],
            visit,
        )
    }

    fn get_names_and_types_by_node(
        &mut self,
        kind: nros_rmw::GraphEntityKind,
        node_name: &str,
        node_namespace: &str,
        visit: &mut dyn FnMut(&str, &[&str]) -> bool,
    ) -> Result<(), Self::Error> {
        let want = match kind {
            nros_rmw::GraphEntityKind::Publisher => EntityKind::Publisher,
            nros_rmw::GraphEntityKind::Subscriber => EntityKind::Subscriber,
            nros_rmw::GraphEntityKind::Service => EntityKind::ServiceServer,
            nros_rmw::GraphEntityKind::Client => EntityKind::ServiceClient,
        };
        // The wire carries the namespace MANGLED (`/demo` -> `%demo`), so the
        // caller's ROS name is mangled once here rather than demangling every
        // token — the comparison happens per entity and the mangle does not.
        let ns_mangled = Ros2Liveliness::mangle_topic_name_pub::<GRAPH_NAME_MAX>(node_namespace);
        self.names_and_types_filtered(&[want], Some((node_name, ns_mangled.as_str())), visit)
    }

    fn get_endpoint_info_by_topic(
        &mut self,
        publishers: bool,
        topic_name: &str,
        visit: &mut dyn FnMut(&nros_rmw::GraphEndpointInfo<'_>) -> bool,
    ) -> Result<(), Self::Error> {
        let want = if publishers {
            EntityKind::Publisher
        } else {
            EntityKind::Subscriber
        };
        let mangled = Ros2Liveliness::mangle_topic_name_pub::<GRAPH_NAME_MAX>(topic_name);
        let r = self.for_each_entity(GraphQuery::Entities, &mut |e| {
            if e.kind != want || e.topic != Some(mangled.as_str()) {
                return true;
            }
            let ns = Ros2Liveliness::demangle_topic_name::<GRAPH_NAME_MAX>(e.namespace);
            // Issue 2775 -- the ROS form, as the names-and-types queries give it.
            let raw_type = e.type_name.unwrap_or("");
            let ros_type = Ros2Liveliness::demangle_type_name::<GRAPH_NAME_MAX>(raw_type);
            let info = nros_rmw::GraphEndpointInfo {
                node_name: e.node_name,
                node_namespace: ns.as_str(),
                topic_type: ros_type.as_deref().unwrap_or(raw_type),
                is_publisher: publishers,
                // Issue 1495 — the token carries no gid FIELD, but it carries
                // everything `rmw_zenoh_cpp` derives one from: an entity's gid
                // is XXH3-128 of its whole keyexpr. So this is the gid that
                // entity stamps into its own attachments and reports from its
                // own `get_gid_for_publisher` — ours or a stock peer's — not a
                // synthesised one. (This used to be all-zero, on the reading
                // that a token has no gid to report.)
                endpoint_gid: nros_rmw::pad_publisher_gid(&super::entity_gid::entity_gid(
                    e.keyexpr,
                )),
                // Issue 1973 — the token's QoS chunk, decoded by upstream's
                // own grammar. It is what the endpoint does (ours is written
                // from the GRANT; a stock peer writes its resolved profile),
                // and the best-available resolution folds it. A missing or
                // malformed chunk reads as `QOS_PROFILE_UNKNOWN`.
                qos: e
                    .qos
                    .map(crate::keyexpr::qos_from_keyexpr)
                    .unwrap_or(QoSProfile::QOS_PROFILE_UNKNOWN),
            };
            visit(&info)
        });
        self.refresh_query(GraphQuery::Entities);
        r
    }

    /// phase-428 W9 — DERIVED. Every bit below is backed by a
    /// `nros-qos-honours:` claim sited on the code that honours it, and
    /// `check-qos-mask-derivation` re-measures them on every push; a claim
    /// whose code is deleted takes the bit with it.
    ///
    /// What the comment here used to say, and what W9 measured:
    ///
    /// * *"Reliability maps to zenoh congestion-control"* — it did not.
    ///   the field reached no publisher option. `shim/qos.rs` reads it now
    ///   and, since issue 1687, grants it as asked: BEST_EFFORT is served by
    ///   any delivery, and `zpico.c` uses zenoh-pico's default DROP unless
    ///   `ZPICO_TX_BATCH` asks for BLOCK. (W9 recorded BLOCK as
    ///   unconditional and granted RELIABLE for every request, which put a
    ///   profile nobody declared into the graph token.)
    /// * *"Durability VOLATILE / History / Depth honoured at the subscriber
    ///   buffer level"* — none of the three were read outside the discovery
    ///   keyexpr. The ring is KEEP_LAST at a build-time depth whatever was
    ///   asked. `shim/qos.rs` refuses KEEP_ALL, grants the depth the ring can
    ///   hold, and puts the GRANT in the token. (TRANSIENT_LOCAL was refused
    ///   with them until phase-455 W5 — see the bit below.)
    /// * `LIVELINESS_MANUAL_BY_NODE` is **withdrawn**. It was advertised here
    ///   and folded onto MANUAL_BY_TOPIC — cyclonedds folds the same value in
    ///   `qos.cpp`, and xrce drops liveliness entirely, so the policy was
    ///   advertised by every backend in the tree and implemented by none
    ///   (issue 1328). Asserting per publisher where the caller asked for per
    ///   node expires publishers the application believed it had kept alive.
    ///
    /// * `DURABILITY_TRANSIENT_LOCAL` is **added** by phase-455 W5 (issue
    ///   1341) for publishers, which serve it by query-on-match
    ///   (`shim/publisher.rs::transient_local`), and phase-473 W2 extends it to
    ///   subscriptions, which issue the `<keyexpr>/@adv/**` history query at
    ///   creation (`shim/subscriber.rs`). `shim/qos.rs::admit` still refuses it
    ///   for a service or a client, which have no history; the mask has no
    ///   per-kind spelling, so the bit states what the topic entities serve.
    ///
    /// AVOID_ROS_NAMESPACE_CONVENTIONS stays absent: key generation always
    /// applies the ROS conventions and nothing reads the flag.
    fn supported_qos_policies(&self) -> nros_rmw::QoSPolicyMask {
        use nros_rmw::QoSPolicyMask;
        QoSPolicyMask::CORE
            | QoSPolicyMask::DURABILITY_TRANSIENT_LOCAL
            | QoSPolicyMask::DEADLINE
            | QoSPolicyMask::LIFESPAN
            | QoSPolicyMask::LIVELINESS_AUTOMATIC
            | QoSPolicyMask::LIVELINESS_MANUAL_BY_TOPIC
            | QoSPolicyMask::LIVELINESS_LEASE
    }
}

/// Issue 1828 — log `key` in pieces short enough that no `nros_log` record
/// truncates one, each piece prefixed with its byte offset so a reader can
/// join them back. Splits on char boundaries (a keyexpr is ASCII in practice,
/// but a slice must never panic on one that is not).
fn log_keyexpr_chunks(key: &str) {
    const CHUNK: usize = 40;
    let mut start = 0;
    while start < key.len() {
        let mut end = (start + CHUNK).min(key.len());
        while !key.is_char_boundary(end) {
            end -= 1;
        }
        nros_log::log_error!(
            nros_log::get_logger("nros_rmw_zenoh"),
            "liveliness key @{}: {}",
            start,
            &key[start..end]
        );
        start = end;
    }
}

/// phase-521 W5 (RFC-0113 D4) — set by a board whose platform park is ended by
/// the zenoh link's receive interrupt.
static CALLER_RX_WAKES_PARK: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// State that this board's platform park ends
/// when the zenoh link receives data.
///
/// For a CALLER-mode build (bare metal): nothing reads the link outside
/// `zpico_spin_once`, so an arrival can end the executor's park only through
/// the platform's own wait, the receive interrupt waking it. A board that
/// wires that (mps2-an385: LAN9118 or UART0 RX interrupt plus a one-shot
/// timer, behind its port's wake object) calls this before `Executor::open`,
/// and its sessions then state `Notify` readiness, so the executor parks
/// instead of draining the link from `drive_io`. Never call it on a board
/// whose park a frame cannot end: the park would wait out its whole bound
/// with data on the link.
pub fn set_caller_rx_wakes_park(on: bool) {
    CALLER_RX_WAKES_PARK.store(on, core::sync::atomic::Ordering::Release);
}

fn caller_rx_wakes_park() -> bool {
    CALLER_RX_WAKES_PARK.load(core::sync::atomic::Ordering::Acquire)
}

/// The endpoint schemes of links that join exactly two endpoints, on which a
/// peer session has one remote end (RFC-0134 D2). Serial is deliberately
/// absent, see `point_to_point_peer_derived`.
const POINT_TO_POINT_SCHEMES: &[&str] = &["ivc/", "rpmsg/"];

/// Whether a session's `listen`/`connect` endpoints are all on a
/// point-to-point link, with at least one stated. A TCP endpoint beside an IVC
/// one is a multi-peer session, which this build cannot open.
fn endpoints_are_point_to_point(properties: &[(&str, &str)]) -> bool {
    let mut any = false;
    for (key, value) in properties {
        if *key != "listen" && *key != "connect" {
            continue;
        }
        for endpoint in value
            .split([';', ','])
            .map(str::trim)
            .filter(|e| !e.is_empty())
        {
            if !POINT_TO_POINT_SCHEMES
                .iter()
                .any(|scheme| endpoint.starts_with(scheme))
            {
                return false;
            }
            any = true;
        }
    }
    any
}

/// GitHub #7298 -- one line on the image's own console, the first time the
/// transport drops a fragmented sample in reassembly.
///
/// zenoh-pico frees a sample whose fragments overflow its reassembly buffer
/// on a success return, so the subscriber it was for simply never sees it and
/// nothing else reports it. [`crate::defrag_drops_total`] counts every such
/// drop; this names the first one and the knob that decides it, once per
/// process, so a loss nobody polls for still reaches a log. `nros_log`, never
/// `println!` (issue 0589).
fn announce_defrag_drops() {
    use portable_atomic::{AtomicBool, Ordering};
    static ANNOUNCED: AtomicBool = AtomicBool::new(false);
    if ANNOUNCED.load(Ordering::Relaxed) {
        return;
    }
    let dropped = crate::zpico::defrag_drops_total();
    if dropped == 0 || ANNOUNCED.swap(true, Ordering::Relaxed) {
        return;
    }
    nros_log::log_warn!(
        nros_log::get_logger("nros_rmw_zenoh"),
        "the transport dropped {} fragmented sample(s) it could not reassemble: a sample \
         larger than the reassembly buffer (NROS_ZENOH_FRAG_MAX_BYTES) reaches no \
         subscriber and returns no error. Raise the buffer to the largest sample this image \
         receives; `nros_rmw_zenoh::defrag_drops_total()` counts every drop",
        dropped
    );
}

#[cfg(test)]
mod point_to_point_tests {
    use super::endpoints_are_point_to_point;

    #[test]
    fn only_sessions_wholly_on_a_point_to_point_link_qualify() {
        assert!(endpoints_are_point_to_point(&[
            ("mode", "peer"),
            ("listen", "ivc/2")
        ]));
        assert!(endpoints_are_point_to_point(&[("connect", "ivc/3")]));
        assert!(endpoints_are_point_to_point(&[("listen", "rpmsg/nros")]));
        assert!(!endpoints_are_point_to_point(&[("mode", "peer")]));
        assert!(!endpoints_are_point_to_point(&[(
            "listen",
            "tcp/0.0.0.0:7447"
        )]));
        assert!(!endpoints_are_point_to_point(&[
            ("listen", "ivc/2"),
            ("connect", "tcp/10.0.2.2:7800")
        ]));
        assert!(!endpoints_are_point_to_point(&[(
            "connect",
            "ivc/2;tcp/10.0.2.2:7800"
        )]));
    }
}

#[cfg(test)]
mod data_key_tests {
    use super::DataKey;
    use nros_rmw::{QoSProfile, QoSReliabilityPolicy, TopicInfo};

    fn topic<'a>(name: &'a str, node: &'a str) -> TopicInfo<'a> {
        TopicInfo::new(
            name,
            "rcl_interfaces::msg::dds_::ParameterEvent_",
            "RIHS01_00",
        )
        .with_node_name(node)
    }

    /// Issue 2493 -- every node's `/parameter_events` names ONE data key:
    /// the node is in the liveliness token, never in the data keyexpr, so
    /// the rows of two nodes match and their writers share a publisher.
    #[test]
    fn two_nodes_on_one_topic_name_one_data_key() {
        let qos = QoSProfile::parameter_events_default();
        assert!(
            DataKey::of(&topic("/parameter_events", "alpha"), &qos)
                == DataKey::of(&topic("/parameter_events", "beta"), &qos)
        );
    }

    /// A different topic, or a different declare-time option, is a
    /// different row: sharing never crosses a reliability or express choice.
    #[test]
    fn another_topic_or_option_is_another_data_key() {
        let qos = QoSProfile::parameter_events_default();
        let base = DataKey::of(&topic("/parameter_events", "alpha"), &qos);
        assert!(base != DataKey::of(&topic("/rosout", "alpha"), &qos));
        let mut best_effort = qos;
        best_effort.reliability = QoSReliabilityPolicy::BestEffort;
        assert!(base != DataKey::of(&topic("/parameter_events", "alpha"), &best_effort));
        let mut express = topic("/parameter_events", "alpha");
        express.tx_express = true;
        assert!(base != DataKey::of(&express, &qos));
    }
}

// GitHub #7350 / #7703 -- every key and graph token states the type hash a
// stock peer of this build's edition keys with. A subscription matches its
// data by a wildcard on the hash, so a wrong hash there shows only in the
// graph token; a publisher's or service's key is exact, and a stock Jazzy
// peer keyed on the real hash never met one stating Humble's placeholder.
#[cfg(test)]
mod edition_hash_tests {
    use crate::keyexpr::{ServiceKeyExpr, TopicKeyExpr};
    use nros_rmw::{ServiceInfo, TopicInfo, type_hash::PLACEHOLDER};

    /// What a stock peer of this build's edition keys `type_name` with.
    fn edition(type_name: &str) -> &'static str {
        #[cfg(any(feature = "ros-iron", feature = "ros-jazzy"))]
        {
            nros_rmw::type_hash::runtime_rihs01(type_name).expect("a runtime type")
        }
        #[cfg(not(any(feature = "ros-iron", feature = "ros-jazzy")))]
        {
            let _ = type_name;
            PLACEHOLDER
        }
    }

    fn hash_of(key: &str) -> &str {
        key.rsplit('/').next().unwrap()
    }

    #[test]
    fn rosout_keys_the_editions_hash() {
        let log = TopicInfo::new("/rosout", "rcl_interfaces::msg::dds_::Log_", PLACEHOLDER);
        let key: heapless::String<256> = log.to_key();
        assert_eq!(hash_of(&key), edition("rcl_interfaces/msg/Log"), "{key}");
    }

    #[test]
    fn a_parameter_service_keys_the_editions_hash() {
        let srv = ServiceInfo::new(
            "/node/get_parameters",
            "rcl_interfaces::srv::dds_::GetParameters_",
            PLACEHOLDER,
        );
        let key: heapless::String<256> = srv.to_key();
        assert_eq!(
            hash_of(&key),
            edition("rcl_interfaces/srv/GetParameters"),
            "{key}"
        );
    }

    #[test]
    fn a_graph_token_states_the_editions_hash() {
        let event = TopicInfo::new(
            "/parameter_events",
            "rcl_interfaces::msg::dds_::ParameterEvent_",
            PLACEHOLDER,
        );
        let token: heapless::String<512> = super::super::Ros2Liveliness::subscriber_keyexpr(
            0,
            &super::super::ZenohId::from_bytes([1; 16]),
            1,
            "/",
            "node",
            &event,
            &nros_rmw::QoSProfile::default(),
        );
        let hash = edition("rcl_interfaces/msg/ParameterEvent");
        let segment = token.split('/').any(|part| part == hash);
        assert!(segment, "{token}");
    }

    #[cfg(all(feature = "safety-e2e", feature = "alloc"))]
    #[test]
    fn a_companion_publisher_keys_the_editions_hash() {
        let original = TopicInfo::new("/a/b", "pkg::msg::dds_::T_", "RIHS01_original");
        let companion = super::companion_publisher_topic("/si/e2e/a/b", &original);
        let key: heapless::String<256> = companion.to_key();
        let prefix = "0/si/e2e/a/b/std_msgs::msg::dds_::UInt8MultiArray_/";
        assert_eq!(
            key.strip_prefix(prefix),
            Some(edition("std_msgs/msg/UInt8MultiArray")),
            "{key}"
        );
    }

    #[test]
    fn a_user_types_stated_hash_is_kept() {
        let user = TopicInfo::new("/chatter", "std_msgs::msg::dds_::Int32_", "RIHS01_user");
        let key: heapless::String<256> = user.to_key();
        #[cfg(any(feature = "ros-iron", feature = "ros-jazzy"))]
        assert_eq!(hash_of(&key), "RIHS01_user");
        #[cfg(not(any(feature = "ros-iron", feature = "ros-jazzy")))]
        assert_eq!(hash_of(&key), PLACEHOLDER);
    }
}
