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
    /// The reaction's id in the model's reaction table (1-based; 0 = none),
    /// what the reaction hook receives when the subscriber states no
    /// handler of its own (the C/C++ roads).
    pub reaction_id: u32,
}

/// The image's deadline-released reactions.
#[derive(Debug)]
pub struct QosDeadlineTable {
    /// One row per subscriber endpoint.
    pub rows: &'static [QosDeadlineRow],
}

static TABLE: AtomicPtr<QosDeadlineTable> = AtomicPtr::new(core::ptr::null_mut());

// GitHub #7582 -- the rows a C/C++ entry installs: built at boot into the
// entry's own static storage, so there is no `'static` table value to point
// at, only the slice.
static ROWS_PTR: AtomicPtr<QosDeadlineRow> = AtomicPtr::new(core::ptr::null_mut());
static ROWS_LEN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Set the rows, as [`set_qos_deadline_table`] sets a table. A table set
/// either way replaces the other.
pub fn set_qos_deadline_rows(rows: &'static [QosDeadlineRow]) {
    TABLE.store(core::ptr::null_mut(), Ordering::Release);
    ROWS_LEN.store(rows.len(), Ordering::Release);
    ROWS_PTR.store(rows.as_ptr() as *mut QosDeadlineRow, Ordering::Release);
}

/// The installed rows, whichever way they were set.
fn installed_rows() -> &'static [QosDeadlineRow] {
    let p = TABLE.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: only `set_qos_deadline_table` stores here, and only a
        // `'static` reference.
        return unsafe { &*p }.rows;
    }
    let rows = ROWS_PTR.load(Ordering::Acquire);
    if rows.is_null() {
        return &[];
    }
    // SAFETY: only `set_qos_deadline_rows` stores here, from a `'static`
    // slice of `ROWS_LEN` rows.
    unsafe { core::slice::from_raw_parts(rows, ROWS_LEN.load(Ordering::Acquire)) }
}

/// Set the table. Subscriptions created before this call keep no deadline,
/// so call it before creating any.
pub fn set_qos_deadline_table(table: &'static QosDeadlineTable) {
    ROWS_PTR.store(core::ptr::null_mut(), Ordering::Release);
    TABLE.store(
        table as *const QosDeadlineTable as *mut QosDeadlineTable,
        Ordering::Release,
    );
}

/// The row for a subscription of node `node_fqn` on the fully resolved
/// `topic`, if the table names one.
pub fn qos_deadline_row(node_fqn: &str, topic: &str) -> Option<&'static QosDeadlineRow> {
    qos_deadline_row_indexed(node_fqn, topic).map(|(_, r)| r)
}

/// [`qos_deadline_row`] with the row's index in the table.
pub fn qos_deadline_row_indexed(
    node_fqn: &str,
    topic: &str,
) -> Option<(usize, &'static QosDeadlineRow)> {
    installed_rows()
        .iter()
        .enumerate()
        .find(|(_, r)| r.node_fqn == node_fqn && r.topic == topic)
}

// GitHub #7582.
#[cfg(any(has_rmw, test))]
/// The reaction hook a row's expiry reaches when the subscriber states no
/// handler of its own: a C/C++ image's `nros_app_reaction_hook`.
static HOOK: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
#[cfg(any(has_rmw, test))]
static HOOK_CTX: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(core::ptr::null_mut());

#[cfg(any(has_rmw, test))]
/// Set (or, with `None`, clear) the reaction hook rows fall back on. A
/// generated C/C++ entry sets it with the table.
pub fn set_qos_deadline_hook(
    hook: Option<(
        crate::executor::monitor::ReactionHookFn,
        *mut core::ffi::c_void,
    )>,
) {
    let (f, ctx) = hook.map_or((core::ptr::null_mut(), core::ptr::null_mut()), |(f, c)| {
        (f as *mut (), c)
    });
    HOOK_CTX.store(ctx, Ordering::Release);
    HOOK.store(f, Ordering::Release);
}

#[cfg(any(has_rmw, test))]
/// Call the fallback hook, if one is set, for row `row` of the table, whose
/// deadline was missed: `qos-deadline-runtime`, mechanism qos. `silent_us`
/// is how long the subscription has been silent; `now_us` the executor's
/// clock at the expiry.
pub fn fire_qos_deadline_hook(row: usize, r: &QosDeadlineRow, silent_us: u64, now_us: u64) {
    let f = HOOK.load(Ordering::Acquire);
    if f.is_null() {
        return;
    }
    // SAFETY: only `set_qos_deadline_hook` stores here, and only a
    // `ReactionHookFn`.
    let f: crate::executor::monitor::ReactionHookFn = unsafe { core::mem::transmute(f) };
    let ms = |us: u64| u32::try_from(us / 1000).unwrap_or(u32::MAX);
    let event = crate::executor::monitor::ReactionEvent {
        reaction_id: r.reaction_id,
        row: u32::try_from(row).unwrap_or(u32::MAX),
        rule_code: crate::executor::monitor::rule_code("qos-deadline-runtime"),
        measured_ms: ms(silent_us),
        declared_ms: ms(r.deadline_us),
        mechanism: crate::executor::monitor::MECHANISM_QOS,
        fired_at_us: now_us,
    };
    // SAFETY: the hook's contract: it reads `event` for the call's duration.
    unsafe { f(&event, HOOK_CTX.load(Ordering::Acquire)) }
}
