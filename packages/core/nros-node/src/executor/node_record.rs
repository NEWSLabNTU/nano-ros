//! Multi-Node-per-Executor storage.
//!
//! Mirrors the `rclcpp` pattern where a single `Executor` holds N
//! `Node`s via `add_node(...)`. Each Node carries its own
//! name/namespace + a reference to the Session that backs it +
//! a default `SchedContext` handles inherit unless
//! overridden.
//!
//! For now this is the *storage scaffold* + the builder
//! API. Multi-Session-per-Executor dispatch is a follow-up
//! — today every Node in this list resolves to the
//! Executor's primary session, which means `node_builder.rmw(name)`
//! only accepts the same backend the Executor was opened against.
//! Bridge use cases (two RMW backends concurrent in one Executor)
//! light up when 104.C.3 adds the per-Node session ref.

use super::{sched_context::SchedContextId, types::NodeError};

/// Opaque handle returned by `Executor::node_builder(...).build()`.
/// Used in 104.C.3+ to disambiguate handle ownership when multiple
/// Nodes coexist in one Executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub(crate) u8);

impl NodeId {
    /// Reserved id for the implicit "primary" Node that mirrors the
    /// original single-Node Executor identity.
    pub const PRIMARY: NodeId = NodeId(0);

    /// Numeric index into the Executor's node table.
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// Build a `NodeId` from a raw `u8` for
    /// FFI consumers that store the index in their own struct
    /// (`rcl_node_t.node_id`, `nros_cpp_node_t.node_id`). The value
    /// is not validated against the executor's `nodes` table — the
    /// caller is responsible for only constructing ids that
    /// `node_builder(...).build()` previously returned. Out-of-range
    /// ids fail loudly at the next `with_node` / `_on(...)` call.
    pub const fn from_raw(raw: u8) -> NodeId {
        NodeId(raw)
    }

    /// Raw u8 form for FFI persistence.
    pub const fn raw(self) -> u8 {
        self.0
    }
}

/// phase-426 W1 — the parameter store's node key IS this index.
///
/// `nros-params` sits below `nros-node` in the layer graph, so it cannot name
/// `NodeId`; it defines the same one-byte index as
/// [`nros_params::NodeKey`] and this is the one conversion between them. One
/// spelling, so a store lookup can never be keyed on a number derived some
/// other way.
impl From<NodeId> for nros_params::NodeKey {
    fn from(id: NodeId) -> Self {
        nros_params::NodeKey::new(id.raw())
    }
}

/// Per-Node metadata stored inside the Executor.
///
/// The shape is minimal — name, namespace,
/// default SchedContext, optional rmw-name for diagnostics. Future
/// items: per-Node session reference, per-Node liveliness
/// state, per-Node parameter overrides.
pub struct NodeRecord {
    pub name: heapless::String<64>,
    pub namespace: heapless::String<64>,
    /// RMW backend the Node was created against. `None` for the
    /// implicit primary Node populated from `Executor::open`.
    pub rmw_name: Option<heapless::String<32>>,
    /// Per-Node locator override. `None` = use the Executor's
    /// session-level locator.
    pub locator: Option<heapless::String<128>>,
    /// Default `SchedContext` for handles created via this Node.
    /// Handles may override per-call. `SchedContextId::default()` =
    /// the executor's auto-created Fifo slot (slot 0).
    pub default_sched: SchedContextId,
    /// Session-slot index. `0` resolves to the
    /// Executor's primary `session` field; `N >= 1` resolves to
    /// `extra_sessions[N-1]`. Each Node may bind to a different
    /// session, enabling multi-RMW bridges in one Executor.
    pub session_idx: u8,
    /// The node's contract rank, 0 = most
    /// urgent, seeded by `Executor::bind_node_rank` before the node is built.
    /// Every callback the node registers dispatches at it. 0 when unseeded.
    pub rank: u8,
    /// Per-node QoS-override table, in the
    /// SAME primitive `(topic, role, policy, value)` code form the C and C++
    /// ABIs use (`rclc_qos_override_t` / `nros_cpp_qos_override_t`).
    ///
    /// Codes rather than [`nros_rmw::QoSOverride`] because the entry codegen
    /// bakes this through `RuntimeCtx`, and `nros-platform` sits BELOW
    /// `nros-rmw` in the layer graph — a typed field there would invert it.
    /// Decoded at entity-create time by [`decode_qos_override`](nros_rmw::decode_qos_override).
    ///
    /// Empty by default: a system with no overrides pays nothing.
    ///
    /// A table, so the C-ABI rows a C or C++ entry hands a Rust component's
    /// install seam ride here as they are, beside the codes.
    // GitHub #7789.
    pub qos_overrides: nros_rmw::QoSOverrideTable,
    /// phase-556 W13 -- this node's `/rosout` writer, which the executor owns.
    /// Created on the spin after the node is built (see
    /// `Executor::reconcile_rosout`) and dropped with the record, by
    /// `Executor::disable_rosout_on`, or at `close()`.
    #[cfg(feature = "rosout")]
    pub(crate) rosout: RosoutWriter,
    /// Whether this node's publishers may send. A managed node's
    /// lifecycle machine writes it on every transition; every publisher the
    /// node creates reads it. Lives in the record because the node table is
    /// carved from the executor's backing and never moves.
    pub(crate) publish_gate: PublishGate,
}

pub use crate::lifecycle::PublishGate;

/// phase-556 W13 -- the state of one node's runtime-owned `/rosout` writer.
// `Up` holds the backend's publisher inline: 648 bytes with the C-vtable
// backend (`rmw-cffi`), where clippy's `large_enum_variant` fires. Boxing it
// is not available: `rosout` does not require `alloc`, and the node table
// lives in the executor's caller-supplied arena. Nor would it save anything:
// a node's writer is created on the first spin after the node is built, so
// `Up` is the state every record spends its life in, and the dataless
// variants are the short-lived ones.
#[allow(clippy::large_enum_variant)]
#[cfg(feature = "rosout")]
pub(crate) enum RosoutWriter {
    /// Not created yet; the next spin creates it.
    Pending,
    /// Up: the pump routes this node's records here.
    Up(crate::session::RmwPublisher),
    /// Creation failed with an error a retry cannot change; reported once.
    Refused,
    /// Turned off for this node (`Executor::disable_rosout_on`).
    Off,
}

#[cfg(feature = "rosout")]
impl RosoutWriter {
    pub(crate) fn publisher(&self) -> Option<&crate::session::RmwPublisher> {
        match self {
            Self::Up(p) => Some(p),
            _ => None,
        }
    }
}

// issue 0052 / 0303
/// One baked QoS override, re-exported from `nros-rmw`
/// where the single decoder lives. Kept as a name here because `NodeRecord`
/// and the entry bake spell it.
pub use nros_rmw::QoSOverrideCode;

/// Fold a node's baked override codes into `qos` for one `(topic, role)`.
/// Thin alias over [`nros_rmw::QoSProfile::apply_override_codes`], which
/// collapsed four copies of this match into one.
pub fn apply_qos_override_codes(
    qos: nros_rmw::QoSProfile,
    topic: &str,
    role: nros_rmw::QoSOverrideRole,
    codes: &[QoSOverrideCode],
) -> nros_rmw::QoSProfile {
    qos.apply_override_codes(topic, role, codes)
}

impl NodeRecord {
    /// Construct the implicit "primary" NodeRecord that mirrors the
    /// Executor's pre-104.C.2 single-Node identity. Currently unused
    /// (the primary Node is implicit until 104.C.3 wires per-Node
    /// dispatch); kept here for the upcoming migration where every
    /// Executor will have an explicit entry at slot 0.
    #[allow(dead_code)]
    pub(crate) fn new_primary(name: heapless::String<64>, namespace: heapless::String<64>) -> Self {
        Self {
            name,
            namespace,
            rmw_name: None,
            locator: None,
            default_sched: SchedContextId(0),
            session_idx: 0,
            rank: 0,
            qos_overrides: nros_rmw::QoSOverrideTable::EMPTY,
            #[cfg(feature = "rosout")]
            rosout: RosoutWriter::Pending,
            publish_gate: PublishGate::unmanaged(),
        }
    }
}

/// Builder returned by `Executor::node_builder(name)`. Chainable
/// configuration; `.build()` registers the Node with the Executor
/// and returns a [`NodeId`].
///
/// rclcpp-aligned API. Mirrors:
///
/// ```ignore
/// rclcpp::Node::make_shared("my_node",
///     rclcpp::NodeOptions().use_intra_process_comms(true))
/// ```
///
/// Where rclcpp uses a single `NodeOptions` struct, we expose the
/// individual setters directly on the builder — fewer cycles when
/// the user only needs one option.
pub struct NodeBuilder<'a, 'cfg, 's> {
    pub(crate) executor: &'a mut super::spin::Executor<'s>,
    pub(crate) name: &'cfg str,
    pub(crate) namespace: Option<&'cfg str>,
    pub(crate) rmw_name: Option<&'cfg str>,
    pub(crate) locator: Option<&'cfg str>,
    pub(crate) domain_id: Option<u32>,
    pub(crate) sched: Option<SchedContextId>,
    /// Phase 172.K.5 — explicit session slot (index into the sessions opened
    /// by `open_multi`: 0 = primary, N = `extra_sessions[N-1]`). When set,
    /// `build()` binds the Node directly to this session and **bypasses** the
    /// rmw-based `resolve_session_slot` — the planner/generator already knows
    /// which `SESSION_SPECS` slot each node belongs to (e.g. its domain group),
    /// so no rmw/domain inference is needed. `None` ⇒ the legacy rmw-resolved
    /// slot.
    pub(crate) session_idx: Option<u8>,
}

impl<'a, 'cfg, 's> NodeBuilder<'a, 'cfg, 's> {
    /// Select an RMW backend by name. `name` must match a backend
    /// registered via `nros_rmw_cffi_register_named`.
    ///
    /// For now, the name must match the backend
    /// the Executor was opened against — bridge mode lands
    /// when per-Node sessions are wired. Passing a name
    /// that doesn't match the Executor's session returns
    /// `Err(NodeError::BackendMismatch)` from `.build()`.
    pub fn rmw(mut self, name: &'cfg str) -> Self {
        self.rmw_name = Some(name);
        self
    }

    /// Override the locator for this Node's session. Empty / unset =
    /// use the Executor's locator.
    pub fn locator(mut self, locator: &'cfg str) -> Self {
        self.locator = Some(locator);
        self
    }

    /// The domain id for this Node's session.
    ///
    /// Applied only when the Node opens a session of its own. A Node that
    /// joins the executor's primary session is declared on that session's
    /// domain; a different value here is logged as a warning, not applied.
    /// A Node joining an extra session is not compared.
    pub fn domain_id(mut self, domain_id: u32) -> Self {
        self.domain_id = Some(domain_id);
        self
    }

    /// Bind this Node to an explicit session slot (index into
    /// the sessions opened by [`Executor::open_multi`](crate::executor::Executor::open_multi): `0` = primary,
    /// `N` = `extra_sessions[N-1]`). Bypasses the rmw-based session resolution
    /// — the caller (generated multi-domain wiring) already knows the slot.
    pub fn session_idx(mut self, idx: u8) -> Self {
        self.session_idx = Some(idx);
        self
    }

    /// Namespace for handles created via this Node. Empty = "/".
    pub fn namespace(mut self, namespace: &'cfg str) -> Self {
        self.namespace = Some(namespace);
        self
    }

    /// Default [`SchedContext`](super::sched_context::SchedContext) for
    /// handles registered via this Node.
    /// handles inherit this unless they pass their own SchedContext
    /// at registration time.
    pub fn sched(mut self, sched: SchedContextId) -> Self {
        self.sched = Some(sched);
        self
    }

    /// Phase 104.C.3 — pick a session slot for the Node being
    /// built. Returns `0` for the primary session (no rmw override
    /// or rmw matches existing) and `N >= 1` for an extra session
    /// just opened via `CffiRmw::open_with_rmw`.
    #[cfg(feature = "rmw-cffi")]
    fn resolve_session_slot(&mut self) -> Result<u8, NodeError> {
        let Some(rmw) = self.rmw_name else {
            return Ok(0);
        };

        // Phase 156 — check primary FIRST. Executor::open* records
        // the primary's rmw name + locator (`primary_identity`) so we can detect
        // when a `.rmw(name)` matches the primary session and
        // return slot 0 instead of opening a SECOND backend
        // session against the same singleton (which zenoh-pico's
        // global g_session forbids). Locator-None means "inherit
        // primary"; locator-Some must match primary's exactly.
        // An empty rmw name → constructed via
        // `from_session(_ptr)` without `open*` recording — fall
        // through to extras cache + new-session path.
        let (primary_rmw, primary_locator) = &*self.executor.primary_identity;
        if !primary_rmw.is_empty() && primary_rmw.as_str() == rmw {
            let locator_matches = match self.locator {
                None => true,
                Some(loc) => primary_locator.as_str() == loc,
            };
            if locator_matches {
                return Ok(0);
            }
        }

        // Reuse an extra session if one already opened against the
        // same rmw + locator. Slot 0 (primary) handled by the
        // primary-identity check above.
        // Issue 0436 — match the extras' RECORDED identity (rmw + locator). This
        // is what lets a Node bind to a session `open_multi` opened: previously the
        // only signal was a prior NodeRecord bound to that slot, so the FIRST node
        // naming a backend always missed and fell through to opening a SECOND
        // session against it (which fails — the backend's global state is a
        // process singleton).
        for (i, id) in self.executor.extra_session_ids.iter().enumerate() {
            let (sess_rmw, sess_loc) = id;
            if sess_rmw.as_str() == rmw {
                let locator_matches = match self.locator {
                    // No locator requested → inherit whatever this session opened with.
                    None => true,
                    Some(loc) => sess_loc.as_str() == loc,
                };
                if locator_matches {
                    return Ok((i + 1) as u8);
                }
            }
        }

        for (i, sess) in self.executor.extra_sessions.iter().enumerate() {
            let _ = sess;
            // Phase 104.C.3 doesn't yet store rmw-name per session;
            // dedupe by NodeRecord's stored rmw_name + locator.
            if let Some(prev) = self.executor.nodes.iter().find(|n| {
                n.session_idx as usize == i + 1
                    && n.rmw_name.as_deref() == Some(rmw)
                    && n.locator.as_deref() == self.locator
            }) {
                let _ = prev;
                return Ok((i + 1) as u8);
            }
        }

        // First Node naming this rmw → open a new session.
        let mode = nros_rmw::SessionMode::Client;
        let locator = self.locator.unwrap_or("");
        let domain_id = self.domain_id.unwrap_or(0);
        let cfg = nros_rmw::RmwConfig {
            locator,
            mode,
            domain_id,
            node_name: self.name,
            namespace: self.namespace.unwrap_or(""),
            properties: &[],
        };
        let session = nros_rmw_cffi::CffiRmw::open_with_rmw(rmw, &cfg)
            .map_err(crate::executor::types::NodeError::Transport)?;
        self.executor
            .extra_sessions
            .push(session)
            .map_err(|_| NodeError::NodeTableFull)?;
        // Issue 0436 — record identity here too, so the NEXT node naming this
        // backend reuses the session instead of opening another.
        {
            let mut rmw_s = heapless::String::<32>::new();
            let _ = rmw_s.push_str(rmw);
            let mut loc_s = heapless::String::<128>::new();
            let _ = loc_s.push_str(locator);
            let _ = self.executor.extra_session_ids.push((rmw_s, loc_s));
        }
        let idx = self.executor.extra_sessions.len();
        if idx > u8::MAX as usize {
            return Err(NodeError::NodeTableFull);
        }
        // Phase 104.C.6.b — install the shared wake flag on the
        // freshly opened extra session so its backend notifications
        // can short-circuit `spin_once`.
        //
        // BOTH flavours, mirroring the construction path in
        // `Executor::open_in`. Until now only the `std` arm was here, so a
        // no_std build opening an extra session through THIS path (the
        // dynamic one — a node naming a second RMW) never installed the
        // wake callback: arrivals on that session could not short-circuit
        // `spin_once`, and its traffic waited up to the full spin timeout
        // instead of waking on arrival. Silent, latency-only, and no_std-only.
        // The installer already existed; it simply was not called here.
        //
        // phase-359 W10 — one call. These were two arms naming two functions,
        // `install_wake_signal_on_extra` and its `_alloc` mirror; the mirror is
        // gone, so what was left was the same call written twice under
        // complementary gates.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        self.executor.install_wake_signal_on_extra(idx - 1);
        Ok(idx as u8)
    }

    #[cfg(not(feature = "rmw-cffi"))]
    fn resolve_session_slot(&mut self) -> Result<u8, NodeError> {
        // Without `rmw-cffi`, only the primary session exists. An
        // rmw-name override is meaningless; treat as the primary.
        Ok(0)
    }

    /// Register the Node with the Executor and return its
    /// [`NodeId`]. Bumps `Executor.nodes.len()`; fails if the table
    /// is full (`NROS_EXECUTOR_MAX_NODES` reached) or the name is
    /// too long.
    pub fn build(mut self) -> Result<NodeId, NodeError> {
        if self.name.len() > 64 {
            return Err(NodeError::NameTooLong);
        }

        // Phase 104.C.2 — single-session check. rmw mismatch is an
        // error today; 104.C.3 will accept and open a new session
        // via the session cache.
        if let Some(_requested) = self.rmw_name {
            // No accessor for the current session's rmw name yet —
            // the registry first-registered slot drives the
            // singleton. We accept any rmw name in C.2 (no
            // validation) so consumer code is forward-compatible.
            // C.3 adds the mismatch check + session-cache lookup.
        }

        // The identity the code, the launch file or the baked rung STATED.
        // Codegen seeds the sched-context and rank tables under it, so the
        // lookups below key on it even when the environment renames the node.
        let mut name_buf = heapless::String::<64>::new();
        name_buf
            .push_str(self.name)
            .map_err(|_| NodeError::NameTooLong)?;

        let mut ns_buf = heapless::String::<64>::new();
        if let Some(ns) = self.namespace {
            ns_buf.push_str(ns).map_err(|_| NodeError::NameTooLong)?;
        } else {
            ns_buf
                .push_str(self.executor.namespace.as_str())
                .map_err(|_| NodeError::NameTooLong)?;
        }

        let mut rmw_buf = None;
        if let Some(rmw) = self.rmw_name {
            let mut s = heapless::String::<32>::new();
            s.push_str(rmw).map_err(|_| NodeError::NameTooLong)?;
            rmw_buf = Some(s);
        }

        let mut loc_buf = None;
        if let Some(loc) = self.locator {
            let mut s = heapless::String::<128>::new();
            s.push_str(loc).map_err(|_| NodeError::NameTooLong)?;
            loc_buf = Some(s);
        }

        // Phase 172.K.5 — an explicit `.session_idx(n)` binds the Node to a
        // pre-opened `open_multi` session directly (validated against the
        // opened set), bypassing rmw resolution. Otherwise (Phase 104.C.3)
        // resolve by rmw: slot 0 for no/primary-matching rmw, else open/reuse
        // an extra session.
        let session_idx = match self.session_idx {
            Some(idx) => {
                if idx as usize > self.executor.extra_sessions.len() {
                    return Err(NodeError::NodeTableFull);
                }
                idx
            }
            None => self.resolve_session_slot()?,
        };

        // GitHub #7508 -- on the primary session the node's entities are
        // declared on the executor's domain, so a different domain the node
        // asked for is not applied. Say so; the node is still created.
        if let Some((requested, session)) =
            ignored_domain_request(session_idx, self.domain_id, self.executor.domain_id)
        {
            nros_log::log_warn!(
                nros_log::get_logger("nros"),
                "node `{}` asked for ROS domain {} but joins a session on domain {}: its entities are declared on domain {}",
                self.name,
                requested,
                session,
                session
            );
        }

        // Phase 272 (RFC-0047) — resolve default_sched with precedence:
        //   explicit .sched()  >  table lookup  >  SchedContextId(0)
        //
        // The lookup borrows `self.executor` immutably and returns a Copy
        // value, so the borrow ends before the mutable `nodes.push` below.
        let default_sched = match self.sched {
            Some(id) => id,
            None => self
                .executor
                .lookup_node_sched(name_buf.as_str(), ns_buf.as_str())
                .unwrap_or(SchedContextId(0)),
        };

        // phase-509 P2 -- the rank codegen seeded for this node, 0 if none.
        let rank = self
            .executor
            .lookup_node_rank(name_buf.as_str(), ns_buf.as_str());

        // Issue 2739 -- the environment rung, applied to EVERY node here rather
        // than to the executor's default name alone, where it was read and
        // then dropped for any node named in code or by the launch file.
        let (name_buf, ns_buf) = {
            let r = crate::executor::env_identity::apply(name_buf.as_str(), ns_buf.as_str());
            let mut name = heapless::String::<64>::new();
            name.push_str(r.name).map_err(|_| NodeError::NameTooLong)?;
            let mut ns = heapless::String::<64>::new();
            ns.push_str(r.namespace)
                .map_err(|_| NodeError::NameTooLong)?;
            (name, ns)
        };

        let record = NodeRecord {
            name: name_buf,
            namespace: ns_buf,
            rmw_name: rmw_buf,
            locator: loc_buf,
            default_sched,
            session_idx,
            rank,
            // Installed after creation by `Executor::set_node_qos_overrides`
            // (the entry codegen's bake) — a builder never carries them.
            qos_overrides: nros_rmw::QoSOverrideTable::EMPTY,
            #[cfg(feature = "rosout")]
            rosout: RosoutWriter::Pending,
            publish_gate: PublishGate::unmanaged(),
        };

        // Issue 2681 -- the census hears every node this builder creates, the
        // imperative Rust routes included, BEFORE the table answers. Behind the
        // feature only a metadata probe turns on, like every observer.
        #[cfg(feature = "registration-observer")]
        crate::executor::registration_observer::observe_node_create(
            crate::executor::registration_observer::ObservedNodeCreate {
                name: record.name.as_str(),
                namespace: record.namespace.as_str(),
            },
        );
        // GitHub #6877 -- the callback-group tables key a node by its
        // identity hash. Two different nodes with one hash would share their
        // groups' bindings silently, so the second is refused here, where both
        // names are still known.
        if let Some(other) = identity_collision(
            &self.executor.nodes,
            record.name.as_str(),
            record.namespace.as_str(),
            crate::executor::storage::node_identity_hash,
        ) {
            nros_log::log_error!(
                nros_log::get_logger("nros"),
                "node `{}` in namespace `{}` has the same identity hash as node `{}` in \
                 namespace `{}`; rename either node",
                record.name.as_str(),
                record.namespace.as_str(),
                other.name.as_str(),
                other.namespace.as_str()
            );
            return Err(NodeError::NodeIdentityCollision);
        }
        self.executor
            .nodes
            .push(record)
            .map_err(|_| NodeError::NodeTableFull)?;
        let idx = self.executor.nodes.len() - 1;
        if idx > u8::MAX as usize {
            // The carved table's capacity (`ExecutorSizing::nodes`) is far
            // below u8::MAX; defensive only.
            return Err(NodeError::NodeTableFull);
        }
        // phase-556 W13 -- start queueing for `/rosout` as soon as a node
        // exists, so records logged before the first spin (the boot story)
        // are published when that spin creates the node's writer. Idempotent.
        // A sink table that is full is reported by the reconcile, which
        // asks again.
        #[cfg(feature = "rosout")]
        let _ = crate::rosout::enable();
        // RFC-0128 D8 (phase-554 W3 slice B) -- the primary node now exists,
        // so an executor-level entity waiting for it (the `/diagnostics`
        // reporter) opens on it here, before any spin. Its failure is this
        // registration's: the node is taken back out so no half-registered
        // primary is left behind.
        if idx == NodeId::PRIMARY.index() {
            if let Err(e) = self.executor.run_primary_node_hook() {
                // The primary is the only record (`idx == 0`), so this is
                // exactly that one.
                self.executor.nodes.clear();
                return Err(e);
            }
        }
        Ok(NodeId(idx as u8))
    }
}

// GitHub #6877.
/// The node in `nodes` that is a different node from `(name, namespace)` but
/// has the same identity under `hash`. `hash` is a parameter so a test can
/// force a collision; the executor passes `node_identity_hash`.
pub(crate) fn identity_collision<'n>(
    nodes: &'n [NodeRecord],
    name: &str,
    namespace: &str,
    hash: fn(&str, &str) -> u64,
) -> Option<&'n NodeRecord> {
    let key = hash(name, namespace);
    nodes.iter().find(|n| {
        hash(n.name.as_str(), n.namespace.as_str()) == key
            && !(n.name.as_str() == name
                && nros_rmw::same_namespace(n.namespace.as_str(), namespace))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nros_rmw::{
        QoSDurabilityPolicy, QoSHistoryPolicy, QoSOverrideRole, QoSProfile, QoSReliabilityPolicy,
    };

    /// Issue 0052 — the primitive codes decode to the same overrides the C and
    /// C++ ABIs spell, and fold only into the matching `(topic, role)`.
    #[test]
    fn codes_fold_into_the_matching_topic_and_role() {
        const CODES: &[QoSOverrideCode] = &[
            // /chatter publisher reliability = best_effort
            ("/chatter", 0, 0, 0),
            // /chatter subscription depth = 7
            ("/chatter", 1, 3, 7),
            // /other publisher durability = transient_local
            ("/other", 0, 1, 1),
        ];

        let pub_qos = apply_qos_override_codes(
            QoSProfile::default(),
            "/chatter",
            QoSOverrideRole::Publisher,
            CODES,
        );
        assert_eq!(pub_qos.reliability, QoSReliabilityPolicy::BestEffort);
        // The subscription-side depth entry must NOT leak onto the publisher.
        assert_eq!(pub_qos.depth, QoSProfile::default().depth);
        // Nor the other topic's durability.
        assert_eq!(pub_qos.durability, QoSProfile::default().durability);

        let sub_qos = apply_qos_override_codes(
            QoSProfile::default(),
            "/chatter",
            QoSOverrideRole::Subscription,
            CODES,
        );
        assert_eq!(sub_qos.depth, 7);
        assert_eq!(sub_qos.reliability, QoSProfile::default().reliability);

        let other = apply_qos_override_codes(
            QoSProfile::default(),
            "/other",
            QoSOverrideRole::Publisher,
            CODES,
        );
        assert_eq!(other.durability, QoSDurabilityPolicy::TransientLocal);
    }

    /// An unrecognised role or policy code is SKIPPED, never applied as a
    /// silently wrong override.
    #[test]
    fn unknown_codes_are_skipped_not_guessed() {
        const BAD: &[QoSOverrideCode] = &[("/t", 9, 0, 1), ("/t", 0, 9, 1)];
        assert!(nros_rmw::decode_qos_override(&BAD[0]).is_none());
        assert!(nros_rmw::decode_qos_override(&BAD[1]).is_none());
        let qos =
            apply_qos_override_codes(QoSProfile::default(), "/t", QoSOverrideRole::Publisher, BAD);
        assert_eq!(qos, QoSProfile::default());
    }

    /// History `keep_all` and reliability `reliable` are the non-default arms —
    /// pin them so a code-table renumbering cannot pass silently.
    #[test]
    fn history_and_reliability_arms_decode() {
        let qos = apply_qos_override_codes(
            QoSProfile::default(),
            "/t",
            QoSOverrideRole::Subscription,
            &[("/t", 1, 2, 1), ("/t", 1, 0, 1)],
        );
        assert_eq!(qos.history, QoSHistoryPolicy::KeepAll);
        assert_eq!(qos.reliability, QoSReliabilityPolicy::Reliable);
    }

    /// An empty table leaves QoS untouched — the common case pays nothing.
    #[test]
    fn empty_table_is_a_no_op() {
        let qos =
            apply_qos_override_codes(QoSProfile::default(), "/t", QoSOverrideRole::Publisher, &[]);
        assert_eq!(qos, QoSProfile::default());
    }
}

/// The domain a node asked for that its session will not apply:
/// `Some((requested, session))` when the node joins the executor's primary
/// session (slot 0) with a stated domain that differs from the session's.
///
/// A node that opens a session of its own applies its domain to that
/// session, and an extra session's domain is not recorded, so neither is
/// compared.
// GitHub #7508.
pub(crate) fn ignored_domain_request(
    session_idx: u8,
    requested: Option<u32>,
    session_domain: u32,
) -> Option<(u32, u32)> {
    match (session_idx, requested) {
        (0, Some(d)) if d != session_domain => Some((d, session_domain)),
        _ => None,
    }
}

#[cfg(test)]
mod ignored_domain_tests {
    use super::ignored_domain_request;

    /// Only a stated, different domain on the primary session is reported.
    // GitHub #7508.
    #[test]
    fn a_node_domain_the_primary_session_does_not_apply_is_reported() {
        assert_eq!(ignored_domain_request(0, Some(7), 4), Some((7, 4)));
        assert_eq!(
            ignored_domain_request(0, Some(4), 4),
            None,
            "the same domain"
        );
        assert_eq!(ignored_domain_request(0, None, 4), None, "no domain stated");
        assert_eq!(
            ignored_domain_request(1, Some(7), 4),
            None,
            "an extra session is not compared"
        );
    }
}
