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
//! read by every executor in the process.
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

static TABLE: AtomicPtr<CompanionTable> = AtomicPtr::new(core::ptr::null_mut());

/// Set the companion table. Subscriptions created before this call are not
/// affected, so call it before creating any.
pub fn set_companion_table(table: &'static CompanionTable) {
    TABLE.store(
        table as *const CompanionTable as *mut CompanionTable,
        Ordering::Release,
    );
}

/// The Data ID `topic` (fully resolved) is received with as companion frames,
/// `None` when it is received as itself.
pub fn companion_data_id(topic: &str) -> Option<u16> {
    let p = TABLE.load(Ordering::Acquire);
    if p.is_null() {
        return None;
    }
    // SAFETY: only `set_companion_table` stores here, and only a `'static`
    // reference.
    let table = unsafe { &*p };
    table
        .topics
        .iter()
        .find(|row| row.topic == topic)
        .map(|row| row.data_id)
}

/// The companion message type every companion topic carries.
pub const COMPANION_TYPE_NAME: &str = "std_msgs::msg::dds_::UInt8MultiArray_";

/// Its type hash as a Humble peer states it (Humble has no type hashes).
pub const COMPANION_TYPE_HASH: &str = "TypeHashNotSupported";
