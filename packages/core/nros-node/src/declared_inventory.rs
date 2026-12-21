//! The endpoint INVENTORY this image's contract declares, per node instance.
//!
//! Each row is one endpoint a node declares: its node, kind, type and
//! RESOLVED topic, when it is created (`init`, before the executor's first
//! spin, or `deferred`, later), how many of it exist (`count`), the choice
//! group it belongs to (at most `select` members of a group are created),
//! and the QoS the contract declares for it -- depth, reliability and
//! durability, and also deadline, liveliness and lifespan.
//!
//! `nros-node/build.rs` renders the table from the sizing descriptor's
//! `[[inventory]]` rows. It is `&'static` data, so it costs nothing in an
//! image that never reads it, and an image without a contract carries an
//! empty table and `complete() == false`.
//!
//! [`complete()`](fn@crate::declared_inventory::complete) is `true` ONLY when the descriptor
//! states an inventory. A table that is not complete says nothing about which endpoints may exist,
//! so a reader must not treat a registration missing from it as undeclared.
//!
//! # Held at run time: publishers and subscriptions
//!
//! When the inventory is complete, every publisher and subscription the
//! APPLICATION registers is held to it (`admit`), and each executor's first
//! spin checks that its nodes' `init` rows were all created (`seal`):
//!
//!   * a registration no row of its node declares (node, kind, type and
//!     resolved topic) is refused;
//!   * so is an `init` row's registration after its node's executor has
//!     spun once, one past a row's `count`, and a member of a choice group
//!     whose `select` other members are already created;
//!   * the first spin fails when an `init` row has fewer registrations than
//!     its `count`.
//!
//! An endpoint the RUNTIME creates for itself (parameter services,
//! `/parameter_events`, `/rosout`, the `/clock` subscription, lifecycle and
//! action endpoints) is never held to it and never counted. That is decided
//! by who created it (`TopicInfo::runtime_created`), never by its name: an
//! application publisher on `/rosout` is held like any other.
//!
//! The QoS a row states is compared by [`crate::declared_qos`], not here.
//!
//! Registrations are counted, not live instances: destroying an endpoint
//! does not give its count back.

use crate::executor::NodeError;
use nros_rmw::{
    QoSDurabilityPolicy, QoSHistoryPolicy, QoSLivelinessPolicy, QoSReliabilityPolicy, TopicInfo,
};
use portable_atomic::{AtomicU32, Ordering};

/// The kind of endpoint an inventory row declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryKind {
    Publisher,
    Subscription,
    ServiceServer,
    ServiceClient,
    ActionServer,
    ActionClient,
}

/// When a declared endpoint is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// Before the executor's first spin: exactly `count` of them exist once
    /// the first spin starts.
    Init,
    /// Later, for example inside a callback: at most `count` of them.
    Deferred,
}

/// Who declared an inventory row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySource {
    /// The image's contract.
    Contract,
}

/// The choice group a row is a member of: at most `select` of the node's
/// members of `group` are created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneOf {
    pub group: &'static str,
    pub select: u32,
}

/// One endpoint a node instance's contract declares.
///
/// Every QoS column is `None` where the contract stated nothing for it.
/// Durations are microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryEntry {
    /// The node instance's fully qualified name, `/ns/name`.
    pub node: &'static str,
    pub kind: InventoryKind,
    /// The ROS type spelling, `pkg/msg/Name`.
    pub type_name: &'static str,
    /// The same type in the DDS spelling, `pkg::msg::dds_::Name_`, which is
    /// what a generated message class may carry instead.
    pub type_name_dds: &'static str,
    /// The resolved topic, service or action name.
    pub topic: &'static str,
    pub created: Created,
    /// The most instances the node creates; exactly this many for
    /// [`Created::Init`], or none when [`waived`](Self::waived).
    pub count: u32,
    /// The bringup waives this `init` row: a boot may create none of it, and
    /// the first spin then accepts zero registrations. A partial count still
    /// fails, and so does creating it after the first spin.
    pub waived: bool,
    pub source: EntrySource,
    pub one_of: Option<OneOf>,
    pub history: Option<QoSHistoryPolicy>,
    pub depth: Option<u32>,
    pub reliability: Option<QoSReliabilityPolicy>,
    pub durability: Option<QoSDurabilityPolicy>,
    pub deadline_us: Option<u64>,
    pub liveliness: Option<QoSLivelinessPolicy>,
    pub liveliness_lease_us: Option<u64>,
    pub lifespan_us: Option<u64>,
    /// A service client's declared `timeout`: how long its code waits for a
    /// reply. `None` where the contract states none, and on every other kind.
    pub call_timeout_us: Option<u64>,
}

include!(concat!(env!("OUT_DIR"), "/nros_declared_inventory.rs"));

/// Does this image state a complete endpoint inventory?
///
/// `true` only when its sizing descriptor carries an `[[inventory]]` table.
/// A subscription-depth table delivered by any other road never sets it.
pub const fn complete() -> bool {
    DECLARED_INVENTORY_COMPLETE
}

/// The declared inventory, when the image states one; `None` otherwise, and
/// then nothing may be concluded from a registration's absence from it.
pub fn declared_inventory() -> Option<&'static [InventoryEntry]> {
    if complete() {
        Some(DECLARED_INVENTORY)
    } else {
        None
    }
}

// ============================================================================
// Run time: holding registrations to the inventory
// ============================================================================

/// One registration counter per inventory row: the low 31 bits count the
/// registrations of that row, and [`SEALED`] says the row's node has had its
/// first spin.
///
/// A fixed array sized by the generated row count, so it is static storage
/// with no allocation, zero bytes in an image without an inventory, and one
/// word per row otherwise. Per ROW and process-wide rather than per executor:
/// a C or C++ publisher is created on its node without any executor, and a
/// node FQN names one node in the image, so the row is the one place both
/// roads can count against.
static COUNTS: [AtomicU32; DECLARED_INVENTORY_LEN] =
    [const { AtomicU32::new(0) }; DECLARED_INVENTORY_LEN];

/// The row's node has spun: an `init` row takes no more registrations.
const SEALED: u32 = 1 << 31;

/// The inventory and its counters this registration is held to, or `None`
/// when the image states no inventory (then nothing is checked).
#[cfg(not(test))]
fn active() -> Option<(&'static [InventoryEntry], &'static [AtomicU32])> {
    if complete() {
        Some((DECLARED_INVENTORY, &COUNTS))
    } else {
        None
    }
}

// A test injects its own table per thread, so executor tests can register
// against an inventory without a descriptor build; with none injected the
// generated static is read, exactly as in an image.
#[cfg(test)]
std::thread_local! {
    static TEST_TABLE: core::cell::Cell<
        Option<(&'static [InventoryEntry], &'static [AtomicU32])>,
    > = const { core::cell::Cell::new(None) };
}

#[cfg(test)]
fn active() -> Option<(&'static [InventoryEntry], &'static [AtomicU32])> {
    TEST_TABLE.with(|t| t.get()).or_else(|| {
        if complete() {
            Some((DECLARED_INVENTORY, &COUNTS))
        } else {
            None
        }
    })
}

/// Hold this thread's registrations to `table` (fresh counters) until the
/// returned guard drops. Tests only.
#[cfg(test)]
pub(crate) fn inject_for_test(table: &'static [InventoryEntry]) -> TestInventoryGuard {
    let counts: &'static [AtomicU32] = std::boxed::Box::leak(
        (0..table.len())
            .map(|_| AtomicU32::new(0))
            .collect::<std::vec::Vec<_>>()
            .into_boxed_slice(),
    );
    TEST_TABLE.with(|t| t.set(Some((table, counts))));
    TestInventoryGuard(())
}

/// Ends [`inject_for_test`]'s injection.
#[cfg(test)]
pub(crate) struct TestInventoryGuard(());

#[cfg(test)]
impl Drop for TestInventoryGuard {
    fn drop(&mut self) {
        TEST_TABLE.with(|t| t.set(None));
    }
}

/// An inventory row, as a refusal names it: an index into the table, so a
/// [`NodeError`] stays small. [`entry`](Self::entry) reads the row back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryEntryRef(pub(crate) u16);

impl InventoryEntryRef {
    /// The row this names, in the table registrations are held to.
    pub fn entry(self) -> Option<&'static InventoryEntry> {
        active().and_then(|(t, _)| t.get(usize::from(self.0)))
    }
}

/// Why a registration was refused, or a first spin failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InventoryRefusal {
    /// No row of the registering node declares this kind, type and topic.
    Undeclared(InventoryKind),
    /// The row is `init` and its node's executor has already spun.
    InitAfterFirstSpin,
    /// The row's `count` registrations already exist.
    CountExceeded,
    /// The row is a member of a choice group whose `select` other members
    /// already exist.
    SelectExceeded,
    /// At the first spin, the `init` row has fewer registrations than its
    /// `count`.
    InitMissing,
}

impl InventoryKind {
    /// How a refusal spells this kind.
    pub const fn spelling(self) -> &'static str {
        match self {
            InventoryKind::Publisher => "publisher",
            InventoryKind::Subscription => "subscription",
            InventoryKind::ServiceServer => "service server",
            InventoryKind::ServiceClient => "service client",
            InventoryKind::ActionServer => "action server",
            InventoryKind::ActionClient => "action client",
        }
    }
}

/// Render an inventory refusal, reading the row through the table.
pub(crate) fn fmt_refusal(
    f: &mut core::fmt::Formatter<'_>,
    entry: Option<InventoryEntryRef>,
    reason: InventoryRefusal,
) -> core::fmt::Result {
    let row = entry.and_then(InventoryEntryRef::entry);
    match (reason, row) {
        (InventoryRefusal::Undeclared(kind), _) => write!(
            f,
            "refused: this {} is not in its node's declared endpoint inventory (no row of \
             that node declares its type and resolved topic); the log line above names it",
            kind.spelling()
        ),
        (reason, Some(r)) => {
            write!(
                f,
                "{} {} {} ({}) of node {}: ",
                if matches!(reason, InventoryRefusal::InitMissing) {
                    "first spin failed:"
                } else {
                    "refused:"
                },
                r.kind.spelling(),
                r.topic,
                r.type_name,
                r.node
            )?;
            match (reason, r.one_of) {
                (InventoryRefusal::InitAfterFirstSpin, _) => f.write_str(
                    "it is declared to be created before the first spin, and its executor \
                     has already spun",
                ),
                (InventoryRefusal::CountExceeded, _) => {
                    write!(f, "the contract declares at most {} of it", r.count)
                }
                (InventoryRefusal::SelectExceeded, Some(g)) => write!(
                    f,
                    "choice group `{}` allows {} member(s), and that many already exist",
                    g.group, g.select
                ),
                (InventoryRefusal::SelectExceeded, None) => {
                    f.write_str("its choice group is already full")
                }
                (InventoryRefusal::InitMissing, _) => write!(
                    f,
                    "the contract declares {} created before the first spin, and fewer were",
                    r.count
                ),
                (InventoryRefusal::Undeclared(_), _) => Ok(()),
            }
        }
        (_, None) => f.write_str("refused by the declared endpoint inventory"),
    }
}

/// Strip a node's namespace from the front of a resolved name, the way
/// `nros_core::names::expand_name` would have joined it: a leading `/`
/// guaranteed, a trailing `/` dropped, the root namespace contributing
/// nothing. Compares in place, with no buffer.
fn strip_namespace<'a>(resolved: &'a str, namespace: &str) -> Option<&'a str> {
    let ns = namespace.trim_end_matches('/');
    if ns.is_empty() {
        return Some(resolved);
    }
    let rest = if ns.starts_with('/') {
        resolved
    } else {
        resolved.strip_prefix('/')?
    };
    rest.strip_prefix(ns)
}

/// Is `fqn` the node `name` in `namespace`?
pub(crate) fn node_is(fqn: &str, name: &str, namespace: &str) -> bool {
    strip_namespace(fqn, namespace)
        .and_then(|r| r.strip_prefix('/'))
        .is_some_and(|r| r == name)
}

/// Does the row's WRITTEN topic `source` name the endpoint registered as
/// `registered`? Both in resolved form: `registered` is the registration's
/// name expanded (a road hands either the remapped, fully-qualified name or
/// the name as written, and expansion leaves the first unchanged), and the
/// row is resolved by `resolve`, the very resolver -- expansion plus both
/// remap tiers, in their precedence -- the registering road resolved its own
/// name through. A name either side cannot resolve (empty, over-long, a bad
/// private name) matches nothing: never a text comparison.
fn topic_is(
    source: &str,
    registered: Option<&str>,
    resolve: &impl Fn(&str) -> Result<crate::names::ResolvedName, ()>,
) -> bool {
    let Some(registered) = registered else {
        return false;
    };
    resolve(source).is_ok_and(|r| &*r == registered)
}

/// The `timeout` the contract declares for one node's client of a service, or
/// `None` when it declares none (or the image states no inventory).
///
/// `registered` is the client's resolved service name, and `resolve` the
/// registering road's own name resolver, as [`admit`] takes it, so a remapped
/// client reads the row that names it as written.
pub fn declared_client_timeout(
    node_name: &str,
    namespace: &str,
    type_name: &str,
    registered: &str,
    resolve: impl Fn(&str) -> Result<crate::names::ResolvedName, ()>,
) -> Option<core::time::Duration> {
    let (table, _) = active()?;
    table
        .iter()
        .find(|r| {
            r.kind == InventoryKind::ServiceClient
                && node_is(r.node, node_name, namespace)
                && (r.type_name == type_name || r.type_name_dds == type_name)
                && topic_is(r.topic, Some(registered), &resolve)
        })?
        .call_timeout_us
        .map(core::time::Duration::from_micros)
}

/// A registration's place in the inventory: it gives the count back if the
/// registration fails after `admit`, and keeps it once [`keep`](Self::keep)
/// says the endpoint exists.
#[must_use = "a claim gives its count back when dropped; call `keep` once the endpoint exists"]
pub struct InventoryClaim(Option<&'static AtomicU32>);

impl InventoryClaim {
    /// The endpoint exists: its registration stays counted.
    pub fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for InventoryClaim {
    fn drop(&mut self) {
        if let Some(c) = self.0 {
            c.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Hold one publisher or subscription registration to the declared
/// inventory, before the endpoint is created.
///
/// `Ok` with nothing counted when the image states no inventory, and for an
/// endpoint the runtime creates for itself (`topic.runtime_created`).
/// A node with no row at all is not held to anything (nobody declared it).
/// Otherwise the registering node (`topic.node_name` in `topic.namespace`)
/// must have a row of this kind whose type (either spelling) and resolved
/// topic match, and the row must take one more registration; see the module
/// docs for the rules. A refusal is logged with the registration's node,
/// kind, type and topic before it is returned.
///
/// `resolve` is the registering road's own name resolver (the node's
/// expansion and its launch and `--ros-args` remap tiers): each row's written
/// topic is resolved through it and compared with the registration's name in
/// resolved form, so a remapped endpoint matches the row that names it as
/// written.
pub fn admit(
    kind: InventoryKind,
    topic: &TopicInfo<'_>,
    resolve: impl Fn(&str) -> Result<crate::names::ResolvedName, ()>,
) -> Result<InventoryClaim, NodeError> {
    if topic.runtime_created {
        return Ok(InventoryClaim(None));
    }
    let Some((table, counts)) = active() else {
        return Ok(InventoryClaim(None));
    };
    let name = topic.node_name.unwrap_or("");
    let ns = topic.namespace;
    // #6461 -- the inventory is a statement about the nodes somebody declared
    // (RFC-0100 D6: nobody said is Absent, not refused). A node with no row at
    // all has no statement, so its registrations pass uncounted, as in an image
    // with no inventory; a node with rows is held to exactly those.
    if !table.iter().any(|r| node_is(r.node, name, ns)) {
        // #6551 -- said, not silent: a DECLARED node renamed at run time
        // (`__node` / `__ns`) lands here too, and the boot log is where that
        // escape shows.
        nros_log::log_info!(
            nros_log::get_logger("nros_node"),
            "declared inventory: node `{}` in namespace `{}` is not in the declared \
             inventory; its {} `{}` is not held to it",
            name,
            ns,
            kind.spelling(),
            topic.name
        );
        return Ok(InventoryClaim(None));
    }
    let registered = crate::names::expand_name(topic.name, name, ns).ok();
    let refuse = |entry: Option<usize>, reason: InventoryRefusal| {
        nros_log::log_error!(
            nros_log::get_logger("nros_node"),
            "declared inventory: node `{}` in namespace `{}` registers {} `{}` ({}): refused \
             ({:?})",
            name,
            ns,
            kind.spelling(),
            topic.name,
            topic.type_name,
            reason
        );
        NodeError::InventoryRefused {
            entry: entry.map(|i| InventoryEntryRef(i as u16)),
            reason,
        }
    };
    let Some(i) = table.iter().position(|r| {
        r.kind == kind
            && (r.type_name == topic.type_name || r.type_name_dds == topic.type_name)
            && node_is(r.node, name, ns)
            && topic_is(r.topic, registered.as_deref(), &resolve)
    }) else {
        return Err(refuse(None, InventoryRefusal::Undeclared(kind)));
    };
    let row = &table[i];
    let counter = &counts[i];
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        let n = cur & !SEALED;
        if row.created == Created::Init && cur & SEALED != 0 {
            return Err(refuse(Some(i), InventoryRefusal::InitAfterFirstSpin));
        }
        if n >= row.count {
            return Err(refuse(Some(i), InventoryRefusal::CountExceeded));
        }
        if n == 0
            && let Some(g) = row.one_of
            && group_members_created(table, counts, row.node, g.group, Some(i)) >= g.select
        {
            return Err(refuse(Some(i), InventoryRefusal::SelectExceeded));
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Ok(InventoryClaim(Some(counter))),
            Err(now) => cur = now,
        }
    }
}

/// How many members of `node`'s choice group `group` have at least one
/// registration, not counting row `except`.
fn group_members_created(
    table: &[InventoryEntry],
    counts: &[AtomicU32],
    node: &str,
    group: &str,
    except: Option<usize>,
) -> u32 {
    table
        .iter()
        .zip(counts)
        .enumerate()
        .filter(|(j, (r, c))| {
            Some(*j) != except
                && r.node == node
                && r.one_of.is_some_and(|g| g.group == group)
                && c.load(Ordering::Acquire) & !SEALED != 0
        })
        .count() as u32
}

/// An executor's first spin: seal every row whose node `owns` says is one of
/// that executor's, so their `init` rows take no more registrations, and
/// return the first `init` publisher or subscription row with fewer
/// registrations than its `count`. A waived row with none is not missing.
///
/// Services and actions are not counted yet, so their rows are sealed but
/// never reported missing. An `init` member of a choice group is not missing
/// while its group already has `select` members.
#[cfg(any(has_rmw, test))]
pub(crate) fn seal(owns: impl Fn(&str) -> bool) -> Option<InventoryEntryRef> {
    let (table, counts) = active()?;
    let mut missing = None;
    for (i, (row, counter)) in table.iter().zip(counts).enumerate() {
        if !owns(row.node) {
            continue;
        }
        let n = counter.fetch_or(SEALED, Ordering::AcqRel) & !SEALED;
        let counted = matches!(
            row.kind,
            InventoryKind::Publisher | InventoryKind::Subscription
        );
        if !counted || row.created != Created::Init || n >= row.count || missing.is_some() {
            continue;
        }
        if row.waived && n == 0 {
            continue;
        }
        if let Some(g) = row.one_of
            && group_members_created(table, counts, row.node, g.group, Some(i)) >= g.select
        {
            continue;
        }
        missing = Some(InventoryEntryRef(i as u16));
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker and the table agree on every build: an inventory is
    /// complete exactly when rows were rendered, and the cfg the
    /// declared-image tests hang on says the same thing.
    #[test]
    fn complete_is_exactly_whether_a_table_was_rendered() {
        assert_eq!(complete(), !DECLARED_INVENTORY.is_empty());
        assert_eq!(complete(), cfg!(nros_declared_inventory));
        assert_eq!(declared_inventory().is_some(), complete());
    }

    /// The resolver of a node with no remap rule: expansion alone.
    fn plain(
        node: &'static str,
        ns: &'static str,
    ) -> impl Fn(&str) -> Result<crate::names::ResolvedName, ()> {
        move |s| crate::names::resolve_name(s, node, ns, core::iter::empty())
    }

    #[test]
    fn names_resolve_by_the_ros_expansion_rules() {
        assert!(node_is("/left/listener", "listener", "/left"));
        assert!(node_is("/left/listener", "listener", "left/"));
        assert!(node_is("/talker", "talker", "/"));
        assert!(node_is("/talker", "talker", ""));
        assert!(!node_is("/left/listener", "listener", "/right"));
        assert!(!node_is("/leftover/listener", "listener", "/left"));

        let listener = plain("listener", "/left");
        assert!(topic_is("chatter", Some("/left/chatter"), &listener));
        assert!(topic_is("/left/chatter", Some("/left/chatter"), &listener));
        assert!(!topic_is("/chatter", Some("/left/chatter"), &listener));
        assert!(topic_is("chatter", Some("/chatter"), &plain("talker", "/")));
        assert!(topic_is("~/reset", Some("/left/listener/reset"), &listener));
        assert!(topic_is("~", Some("/left/listener"), &listener));
        assert!(!topic_is(
            "~/other",
            Some("/left/listener/reset"),
            &listener
        ));
        // A name that does not resolve matches nothing, on either side.
        assert!(!topic_is("", Some("/left/chatter"), &listener));
        assert!(!topic_is("chatter", None, &listener));
    }

    fn publisher_row(node: &'static str, topic: &'static str) -> InventoryEntry {
        InventoryEntry {
            node,
            kind: InventoryKind::Publisher,
            type_name: "pkg/msg/T",
            type_name_dds: "pkg::msg::dds_::T_",
            topic,
            created: Created::Deferred,
            count: 4,
            waived: false,
            source: EntrySource::Contract,
            one_of: None,
            history: None,
            depth: None,
            reliability: None,
            durability: None,
            deadline_us: None,
            liveliness: None,
            liveliness_lease_us: None,
            lifespan_us: None,
            call_timeout_us: None,
        }
    }

    /// Two nodes that call one service wait for their own declared times, and
    /// a client with no declared timeout, another node, type or service, reads
    /// none.
    #[test]
    fn a_clients_declared_timeout_is_read_per_node() {
        const fn client(node: &'static str, us: Option<u64>) -> InventoryEntry {
            InventoryEntry {
                node,
                kind: InventoryKind::ServiceClient,
                type_name: "pkg/srv/S",
                type_name_dds: "pkg::srv::dds_::S_",
                topic: "/reset",
                created: Created::Init,
                count: 1,
                waived: false,
                source: EntrySource::Contract,
                one_of: None,
                history: None,
                depth: None,
                reliability: None,
                durability: None,
                deadline_us: None,
                liveliness: None,
                liveliness_lease_us: None,
                lifespan_us: None,
                call_timeout_us: us,
            }
        }
        static T: [InventoryEntry; 3] = [
            client("/a", Some(250_000)),
            client("/b", Some(1_500)),
            client("/c", None),
        ];
        let _g = inject_for_test(&T);
        let ask = |node: &'static str, ty: &str, name: &str| {
            declared_client_timeout(node, "/", ty, name, plain(node, "/"))
        };
        let us = core::time::Duration::from_micros;
        assert_eq!(ask("a", "pkg::srv::dds_::S_", "/reset"), Some(us(250_000)));
        assert_eq!(ask("a", "pkg/srv/S", "/reset"), Some(us(250_000)));
        assert_eq!(ask("b", "pkg/srv/S", "/reset"), Some(us(1_500)));
        assert_eq!(ask("c", "pkg/srv/S", "/reset"), None);
        assert_eq!(ask("d", "pkg/srv/S", "/reset"), None);
        assert_eq!(ask("a", "pkg/srv/Other", "/reset"), None);
        assert_eq!(ask("a", "pkg/srv/S", "/other"), None);
    }

    /// #6461 -- a registration hands `admit` the name its road RESOLVED,
    /// remaps applied; the row names the endpoint as written. A launch remap
    /// `out` -> `/remapped_out` is admitted against the row `out`, and the
    /// same registration with no such rule is not.
    #[test]
    fn a_remapped_endpoint_matches_the_row_that_names_it_as_written() {
        static T: std::sync::OnceLock<[InventoryEntry; 1]> = std::sync::OnceLock::new();
        let _inv = inject_for_test(T.get_or_init(|| [publisher_row("/app", "out")]));
        // As `NodeHandle` hands it: the rule's fully-qualified target.
        let topic = TopicInfo::new("/remapped_out", "pkg/msg/T", "h")
            .with_node_name("app")
            .with_namespace("/");
        let launch = [("out", "/remapped_out")];
        let remapped = |s: &str| {
            crate::names::resolve_name_layered(s, "app", "/", launch, core::iter::empty())
        };
        admit(InventoryKind::Publisher, &topic, remapped)
            .expect("the remapped endpoint is the row's")
            .keep();
        // The same registration where no rule sends `out` there.
        assert!(matches!(
            admit(InventoryKind::Publisher, &topic, plain("app", "/")),
            Err(NodeError::InventoryRefused {
                entry: None,
                reason: InventoryRefusal::Undeclared(InventoryKind::Publisher),
            })
        ));
        // And a road that hands the name as written, with no rule matching,
        // still matches its row.
        let written = TopicInfo::new("out", "pkg/msg/T", "h")
            .with_node_name("app")
            .with_namespace("/");
        admit(InventoryKind::Publisher, &written, plain("app", "/"))
            .expect("unremapped, written as the row is")
            .keep();
    }

    /// #6461 -- the inventory holds the nodes it names, and only those: node B,
    /// which no row names, registers freely; node A is held to its rows, and an
    /// endpoint beyond them is refused.
    #[test]
    fn only_a_node_the_inventory_names_is_held_to_it() {
        static T: std::sync::OnceLock<[InventoryEntry; 1]> = std::sync::OnceLock::new();
        let _inv = inject_for_test(T.get_or_init(|| [publisher_row("/a", "/out")]));
        let on = |node: &'static str, topic: &'static str| {
            TopicInfo::new(topic, "pkg/msg/T", "h")
                .with_node_name(node)
                .with_namespace("/")
        };
        let b = admit(
            InventoryKind::Publisher,
            &on("b", "/anything"),
            plain("b", "/"),
        )
        .expect("a node nobody declared is not held to anything");
        b.keep();
        admit(InventoryKind::Publisher, &on("a", "/out"), plain("a", "/"))
            .expect("node a's declared endpoint")
            .keep();
        assert!(matches!(
            admit(
                InventoryKind::Publisher,
                &on("a", "/extra"),
                plain("a", "/")
            ),
            Err(NodeError::InventoryRefused {
                entry: None,
                reason: InventoryRefusal::Undeclared(InventoryKind::Publisher),
            })
        ));
    }

    /// A private name under a namespace, with a remap on the private name.
    #[test]
    fn a_remapped_private_name_under_a_namespace_matches() {
        static T: std::sync::OnceLock<[InventoryEntry; 1]> = std::sync::OnceLock::new();
        let _inv = inject_for_test(T.get_or_init(|| [publisher_row("/island/app", "~/x")]));
        let launch = [("~/x", "/elsewhere/x")];
        let remapped = |s: &str| {
            crate::names::resolve_name_layered(s, "app", "/island", launch, core::iter::empty())
        };
        let topic = TopicInfo::new("/elsewhere/x", "pkg/msg/T", "h")
            .with_node_name("app")
            .with_namespace("/island");
        admit(InventoryKind::Publisher, &topic, remapped)
            .expect("the private name's remap target is the row's")
            .keep();
        // Without the rule the private name is `/island/app/x`, not this.
        assert!(admit(InventoryKind::Publisher, &topic, plain("app", "/island")).is_err());
        let unmapped = TopicInfo::new("/island/app/x", "pkg/msg/T", "h")
            .with_node_name("app")
            .with_namespace("/island");
        admit(InventoryKind::Publisher, &unmapped, plain("app", "/island"))
            .expect("the private name, expanded")
            .keep();
    }

    #[test]
    fn a_dropped_claim_gives_its_count_back() {
        static T: [InventoryEntry; 1] = [InventoryEntry {
            node: "/app",
            kind: InventoryKind::Publisher,
            type_name: "pkg/msg/T",
            type_name_dds: "pkg::msg::dds_::T_",
            topic: "/out",
            created: Created::Deferred,
            count: 1,
            waived: false,
            source: EntrySource::Contract,
            one_of: None,
            history: None,
            depth: None,
            reliability: None,
            durability: None,
            deadline_us: None,
            liveliness: None,
            liveliness_lease_us: None,
            lifespan_us: None,
            call_timeout_us: None,
        }];
        let _inv = inject_for_test(&T);
        let topic = TopicInfo::new("/out", "pkg::msg::dds_::T_", "h")
            .with_node_name("app")
            .with_namespace("/");
        // A registration that fails after admission is not counted ...
        drop(admit(InventoryKind::Publisher, &topic, plain("app", "/")).expect("admitted"));
        // ... so the row's one instance is still available, and once kept it
        // is used up.
        admit(InventoryKind::Publisher, &topic, plain("app", "/"))
            .expect("admitted")
            .keep();
        assert!(matches!(
            admit(InventoryKind::Publisher, &topic, plain("app", "/")),
            Err(NodeError::InventoryRefused {
                reason: InventoryRefusal::CountExceeded,
                ..
            })
        ));
    }

    /// Built against the descriptor fixture
    /// `tests/fixtures/declared-qos-descriptor.toml`, which carries an
    /// `[[inventory]]` table. `just check declared-qos-registration` builds
    /// the crate with it and with the depth-only variable and with neither,
    /// and asserts these tests exist only in the first.
    #[cfg(nros_declared_inventory)]
    mod declared_image {
        use super::*;

        fn row(node: &str, topic: &str) -> &'static InventoryEntry {
            declared_inventory()
                .expect("the cfg says this build rendered a table")
                .iter()
                .find(|r| r.node == node && r.topic == topic)
                .unwrap_or_else(|| panic!("no inventory row for {node} {topic}"))
        }

        #[test]
        fn two_instances_of_one_component_are_two_nodes_with_resolved_topics() {
            let left = row("/left/listener", "/left/chatter");
            let right = row("/right/listener", "/right/chatter");
            for r in [left, right] {
                assert_eq!(r.kind, InventoryKind::Subscription);
                assert_eq!(r.type_name, "std_msgs/msg/Int32");
                assert_eq!(r.type_name_dds, "std_msgs::msg::dds_::Int32_");
                assert_eq!(r.created, Created::Init);
                assert_eq!(r.count, 1);
                assert_eq!(r.source, EntrySource::Contract);
                assert_eq!(r.one_of, None);
            }
        }

        #[test]
        fn every_declared_policy_reaches_the_table() {
            let r = row("/left/listener", "/left/chatter");
            assert_eq!(r.history, Some(QoSHistoryPolicy::KeepLast));
            assert_eq!(r.depth, Some(1));
            assert_eq!(r.reliability, Some(QoSReliabilityPolicy::Reliable));
            assert_eq!(r.durability, Some(QoSDurabilityPolicy::Volatile));
            assert_eq!(r.deadline_us, Some(100_000));
            assert_eq!(r.liveliness, Some(QoSLivelinessPolicy::Automatic));
            assert_eq!(r.liveliness_lease_us, Some(1_000_000));
            assert_eq!(r.lifespan_us, Some(250_500));
            // A policy the descriptor refused, and one it never stated, are
            // both `None`: no value is invented for either.
            let other = row("/right/listener", "/right/chatter");
            assert_eq!(other.deadline_us, None);
            assert_eq!(other.liveliness, None);
        }

        /// The generated table, not an injected one, is what a registration
        /// is held to in an image that states an inventory.
        #[test]
        fn the_generated_table_holds_registrations() {
            let topic = TopicInfo::new("chatter", "std_msgs/msg/Int32", "h")
                .with_node_name("listener")
                .with_namespace("/right");
            assert!(matches!(
                admit(
                    InventoryKind::Publisher,
                    &topic,
                    plain("listener", "/right")
                ),
                Err(NodeError::InventoryRefused {
                    entry: None,
                    reason: InventoryRefusal::Undeclared(InventoryKind::Publisher),
                })
            ));
            admit(
                InventoryKind::Subscription,
                &topic,
                plain("listener", "/right"),
            )
            .expect("the declared subscription")
            .keep();
            let e = admit(
                InventoryKind::Subscription,
                &topic,
                plain("listener", "/right"),
            )
            .err()
            .expect("count 1");
            assert!(
                std::format!("{e}").contains("/right/chatter"),
                "the refusal names the row: {e}"
            );
        }

        /// `waived = true` reaches the table on its own row, with the full
        /// count, and no other row reads as waived.
        #[test]
        fn a_waived_row_keeps_its_count() {
            let optional = row("/left/listener", "/left/optional");
            assert_eq!(optional.created, Created::Init);
            assert_eq!((optional.waived, optional.count), (true, 2));
            assert!(!row("/left/listener", "/left/chatter").waived);
            assert!(!row("/left/listener", "/left/reset").waived);
        }

        #[test]
        fn a_deferred_choice_group_keeps_its_shape() {
            let raw = row("/left/listener", "/left/image");
            let compressed = row("/left/listener", "/left/image/compressed");
            for r in [raw, compressed] {
                assert_eq!(r.created, Created::Deferred);
                assert_eq!(
                    r.one_of,
                    Some(OneOf {
                        group: "transport",
                        select: 1
                    })
                );
            }
            let client = row("/left/listener", "/left/reset");
            assert_eq!(client.kind, InventoryKind::ServiceClient);
            assert_eq!(client.created, Created::Deferred);
            assert_eq!(client.count, 2);
        }
    }
}
