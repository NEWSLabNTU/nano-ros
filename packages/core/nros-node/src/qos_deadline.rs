//! The subscriptions whose requested deadline releases a reaction, as the
//! image's contract states them: a generated entry installs the table before
//! any subscription is created, and the declarative runtime keeps a deadline
//! ([`Executor::register_subscription_deadline`]) for each subscription a row
//! names, whose handler is the row's reaction callback.
//!
//! [`Executor::register_subscription_deadline`]: crate::Executor::register_subscription_deadline
// GitHub #7573. The rows are the contract's `on_violation` reactions detected
// by the QoS deadline (`nros_orchestration_ir::ftti_budget::qos_deadline_handlers`),
// the same rows the analysis charges and analyses, so the runtime keeps a
// deadline exactly where the analysis assumes one.

use core::sync::atomic::{AtomicPtr, Ordering};

/// One subscription whose requested deadline releases a reaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QosDeadlineRow {
    /// The subscriber's node, fully qualified (`/ns/node`).
    pub node_fqn: &'static str,
    /// The topic it subscribes to, fully resolved.
    pub topic: &'static str,
    /// The reaction callback the missed deadline dispatches, by name on the
    /// node (`ctx.deadline_missed()` is `Some` in it).
    pub reaction: &'static str,
    /// The requested deadline, microseconds.
    pub deadline_us: u64,
}

/// The image's deadline-released reactions.
#[derive(Debug)]
pub struct QosDeadlineTable {
    /// One row per subscriber endpoint.
    pub rows: &'static [QosDeadlineRow],
}

static TABLE: AtomicPtr<QosDeadlineTable> = AtomicPtr::new(core::ptr::null_mut());

/// Set the table. Subscriptions created before this call keep no deadline,
/// so call it before creating any.
pub fn set_qos_deadline_table(table: &'static QosDeadlineTable) {
    TABLE.store(
        table as *const QosDeadlineTable as *mut QosDeadlineTable,
        Ordering::Release,
    );
}

/// The row for a subscription of node `node_fqn` on the fully resolved
/// `topic`, if the table names one.
pub fn qos_deadline_row(node_fqn: &str, topic: &str) -> Option<&'static QosDeadlineRow> {
    let p = TABLE.load(Ordering::Acquire);
    if p.is_null() {
        return None;
    }
    // SAFETY: only `set_qos_deadline_table` stores here, and only a `'static`
    // reference.
    let table: &'static QosDeadlineTable = unsafe { &*p };
    table
        .rows
        .iter()
        .find(|r| r.node_fqn == node_fqn && r.topic == topic)
}
