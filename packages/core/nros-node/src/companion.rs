//! Which topics this image receives as E2E companion frames, and the Data ID
//! each carries.
//!
//! A stock ROS 2 publisher carries no nano-ros E2E header; a library preloaded
//! into it publishes each message again as a companion frame on
//! `/si/e2e<topic>` (see [`nros_rmw::companion`]). A subscription on a topic
//! named here subscribes to that companion topic instead, and its backend
//! unwraps and verifies each frame and delivers the original message on the
//! original topic: the application's code does not change.
//!
//! The table is set once, before the first subscription is created, and is
//! read by every executor in the process. Receiving companion frames needs the
//! `safety-e2e` feature ([`ENABLED`]); without it, a subscription on a topic
//! the table names is refused, never opened on the original topic.
// GitHub #7325. Fed from the per-topic E2E declaration once its home is
// settled; until then an image sets it in code.

use core::sync::atomic::{AtomicPtr, Ordering};

/// One topic received as companion frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompanionTopic {
    /// The original topic, fully resolved (`/planning/scenario_planning/trajectory`).
    pub topic: &'static str,
    /// The Data ID its frames carry.
    pub data_id: u16,
}

/// The topics an image receives as companion frames.
#[derive(Debug)]
pub struct CompanionTable {
    /// One row per topic.
    pub topics: &'static [CompanionTopic],
}

/// Whether this build can receive companion frames (`safety-e2e`). Code
/// generated from a contract that protects a topic asserts it at compile time.
pub const ENABLED: bool = cfg!(feature = "safety-e2e");

static TABLE: AtomicPtr<CompanionTable> = AtomicPtr::new(core::ptr::null_mut());

/// Set the companion table. Subscriptions created before this call are not
/// affected, so call it before creating any.
pub fn set_companion_table(table: &'static CompanionTable) {
    TABLE.store(
        table as *const CompanionTable as *mut CompanionTable,
        Ordering::Release,
    );
}

/// A companion table held elsewhere, asked by topic: what a C or C++ image
/// registers, over its own static array, so no row is copied.
pub type CompanionLookup = fn(&str) -> Option<u16>;

static LOOKUP: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Set a companion lookup, asked after the table
/// ([`set_companion_table`]) for a topic the table does not name. The same
/// rule applies: set it before creating any subscription.
pub fn set_companion_lookup(lookup: Option<CompanionLookup>) {
    LOOKUP.store(
        lookup.map_or(core::ptr::null_mut(), |f| f as *mut ()),
        Ordering::Release,
    );
}

/// The Data ID `topic` (fully resolved) is received with as companion frames,
/// `None` when it is received as itself.
pub fn companion_data_id(topic: &str) -> Option<u16> {
    let p = TABLE.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: only `set_companion_table` stores here, and only a `'static`
        // reference.
        let table = unsafe { &*p };
        if let Some(row) = table.topics.iter().find(|row| row.topic == topic) {
            return Some(row.data_id);
        }
    }
    let f = LOOKUP.load(Ordering::Acquire);
    if f.is_null() {
        return None;
    }
    // SAFETY: only `set_companion_lookup` stores here, and only a
    // `CompanionLookup` cast to a pointer; a fn pointer round-trips through
    // `*mut ()` on every target this crate builds for.
    let lookup: CompanionLookup = unsafe { core::mem::transmute::<*mut (), CompanionLookup>(f) };
    lookup(topic)
}

/// `name` resolved against namespace `ns` (an absolute name is kept), the key
/// the table is read by. A name past 256 bytes is cut, and so matches no row.
// Read by `open_subscription`, which only exists where an executor has a
// session (a backend, or the test mock).
#[allow(dead_code)]
pub(crate) fn resolved_topic(ns: &str, name: &str) -> heapless::String<256> {
    let mut resolved = heapless::String::<256>::new();
    let _ = if name.starts_with('/') {
        resolved.push_str(name)
    } else {
        core::fmt::write(
            &mut resolved,
            format_args!("{}/{}", ns.trim_end_matches('/'), name),
        )
        .map_err(|_| ())
    };
    resolved
}

/// Refuse a polling subscription on a topic the table names: its handle's
/// buffer is sized for the message, not for a companion frame. Use a
/// callback subscription (the executor's) for a companion topic.
#[allow(dead_code)] // as `resolved_topic`
pub(crate) fn refuse_polling(ns: &str, name: &str) -> Result<(), crate::executor::NodeError> {
    match companion_data_id(&resolved_topic(ns, name)) {
        Some(_) => Err(crate::executor::NodeError::Transport(
            nros_rmw::TransportError::Unsupported,
        )),
        None => Ok(()),
    }
}

/// The companion message type every companion topic carries.
pub const COMPANION_TYPE_NAME: &str = "std_msgs::msg::dds_::UInt8MultiArray_";

/// Its type hash as a Humble peer states it (Humble has no type hashes).
pub const COMPANION_TYPE_HASH: &str = "TypeHashNotSupported";
