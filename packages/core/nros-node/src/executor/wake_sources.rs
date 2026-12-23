// GitHub #6832 -- RFC-0150 P-wake: the executor states every source of wakes
// that release no member, so the analysis can count the passes they run. The
// metadata probe copies this table into its sidecar.
//! The executor's sources of wakes that release none of its members.
//!
//! A level's worker parks until something ends the park: a member's release
//! (a message, a request, a reply, a timer, a guard condition) or one of the
//! sources below. A **drain** drives the RMW sessions and parks again; a
//! **turn** runs a pass with nothing released. [`WAKE_SOURCES`] lists each
//! source with the level it wakes and what the wake does there.
//! `classify` maps every park source the spin attributes
//! ([`WakeSourceId`]) to its row, and its `match` is exhaustive, so a new
//! park source cannot be added without saying what it is.
//!
//! Left out, because each ends the analysed scope:
//!
//! - `Executor::cancel`: it halts the spin.
//! - `Executor::wake_all_workers`: its
//!   callers are the runners' stop paths, the C++ entry's
//!   `native_wake_all_levels` and the levels runtime's `wake_all`, which the
//!   Linux board calls when it stops its levels. A caller that wakes the
//!   levels in steady state would make it a source.
//! - A termination signal: it posts the wake object, and the spin's stop
//!   query ends the spin.

#[cfg(any(has_rmw, test))]
use super::spin::WakeSourceId;
use super::types::ENTRY_POLL_BUDGET;

/// The levels a source wakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeOn {
    /// The boot level: the least urgent level's worker, which drives the
    /// sessions and runs the contract-monitor check.
    Boot,
    /// Each level of the executor.
    Every,
}

/// What a wake does on the level it wakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeKind {
    /// A pass runs with nothing released.
    Turn,
    /// Traffic on a session's link: a drain when the backend accepts the link
    /// callback, a turn when it does not.
    Link,
    /// A session's own deadline (a keep-alive, a heartbeat): a drain, at the
    /// rate the backend states.
    SessionDeadline,
}

/// The contract rows a source fires for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakePerRow {
    /// A contract-monitor window closing: a rate row's, or an age row's.
    MonitorWindow,
    /// A supervised route's deadline.
    RouteDeadline,
}

/// One source of wakes that release no member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakeSource {
    pub name: &'static str,
    pub on: WakeOn,
    pub kind: WakeKind,
    /// The least distance between two of its wakes, µs; `None` when the
    /// executor cannot state it.
    pub period_us: Option<u64>,
    /// It fires once per window of each such contract row of its node.
    pub per_row: Option<WakePerRow>,
    /// Where it is raised, for a reader who would state its rate.
    pub call_site: &'static str,
}

const fn source(
    name: &'static str,
    on: WakeOn,
    kind: WakeKind,
    period_us: Option<u64>,
    per_row: Option<WakePerRow>,
    call_site: &'static str,
) -> WakeSource {
    WakeSource {
        name,
        on,
        kind,
        period_us,
        per_row,
        call_site,
    }
}

/// The spin caller's budget running out: a turn. An entry asks for at least
/// [`ENTRY_POLL_BUDGET`], its budget while some source of work cannot end its
/// wait, and up to a minute when every source can, so the shorter one bounds
/// how often it ends a park. That is pessimistic for an entry that parks for a
/// minute: rating each entry by the budget it actually uses would be tighter.
pub const CALLER_BUDGET: WakeSource = source(
    "caller budget",
    WakeOn::Every,
    WakeKind::Turn,
    Some(ENTRY_POLL_BUDGET.as_micros() as u64),
    None,
    "`Executor::spin_once`: a park bounded by `WakeSourceId::CallerBudget`",
);

/// A session's own deadline: a drive of the sessions, and no turn.
pub const SESSION_DEADLINE: WakeSource = source(
    "session deadline",
    WakeOn::Boot,
    WakeKind::SessionDeadline,
    None,
    None,
    "`Executor::spin_once`: a park bounded by `WakeSourceId::Session`",
);

/// A deadline a port registered (a `k_poll` event set, a network stack's
/// timer): a turn, at a rate the port does not state.
pub const PLATFORM: WakeSource = source(
    "platform wake source",
    WakeOn::Boot,
    WakeKind::Turn,
    None,
    None,
    "`Executor::register_wake_source`: a park bounded by `WakeSourceId::Platform`",
);

/// A supervised route's deadline: a turn, once per take of its trigger.
pub const ROUTE_DEADLINE: WakeSource = source(
    "route deadline",
    WakeOn::Boot,
    WakeKind::Turn,
    None,
    Some(WakePerRow::RouteDeadline),
    "`Executor::spin_once`: a park bounded by `WakeSourceId::RouteDeadline`",
);

/// A contract-monitor window closing: a turn, at most once per window.
pub const MONITOR_WINDOW: WakeSource = source(
    "monitor window",
    WakeOn::Boot,
    WakeKind::Turn,
    None,
    Some(WakePerRow::MonitorWindow),
    "`Executor::spin_once`: a park bounded by `WakeSourceId::MonitorWindow`",
);

/// Traffic on a session's link that carries nothing for a callback.
pub const LINK: WakeSource = source(
    "link traffic",
    WakeOn::Boot,
    WakeKind::Link,
    None,
    None,
    "`Executor::spin_once`: a park ended by the session's link callback or handle",
);

/// A park that returns with nothing that explains it: the first is let by as
/// a drain, the second in a row runs a turn.
pub const UNEXPLAINED_RETURN: WakeSource = source(
    "unexplained park return",
    WakeOn::Every,
    WakeKind::Turn,
    None,
    None,
    "port park returns early twice in a row",
);

/// `Executor::wake`, from another thread or an
/// interrupt: a turn, at the caller's rate.
pub const WAKE_CALL: WakeSource = source(
    "Executor::wake",
    WakeOn::Boot,
    WakeKind::Turn,
    None,
    None,
    "`Executor::wake`",
);

/// Every source of wakes that release no member.
pub const WAKE_SOURCES: &[WakeSource] = &[
    CALLER_BUDGET,
    SESSION_DEADLINE,
    PLATFORM,
    ROUTE_DEADLINE,
    MONITOR_WINDOW,
    LINK,
    UNEXPLAINED_RETURN,
    WAKE_CALL,
];

/// The executor names every source of wakes that release no member.
pub const WAKE_SOURCES_COMPLETE: bool = true;

/// The source a park bounded by `id` belongs to; `None` for a member's
/// release (a timer).
#[cfg(any(has_rmw, test))]
#[must_use]
pub const fn classify(id: WakeSourceId) -> Option<&'static WakeSource> {
    match id {
        WakeSourceId::CallerBudget => Some(&CALLER_BUDGET),
        WakeSourceId::Timer => None,
        WakeSourceId::Session => Some(&SESSION_DEADLINE),
        WakeSourceId::Platform(_) => Some(&PLATFORM),
        WakeSourceId::RouteDeadline => Some(&ROUTE_DEADLINE),
        WakeSourceId::MonitorWindow => Some(&MONITOR_WINDOW),
        // #7437 -- a call's timeout releases the client's reply callback.
        WakeSourceId::CallDeadline => None,
        // GitHub #7573 -- a deadline's expiry releases its handler.
        WakeSourceId::SubscriptionDeadline => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_park_source_is_a_member_release_or_a_listed_source() {
        let ids = [
            WakeSourceId::CallerBudget,
            WakeSourceId::Timer,
            WakeSourceId::Session,
            WakeSourceId::Platform(0),
            WakeSourceId::RouteDeadline,
            WakeSourceId::MonitorWindow,
            WakeSourceId::CallDeadline,
            WakeSourceId::SubscriptionDeadline,
        ];
        for id in ids {
            if let Some(s) = classify(id) {
                assert!(WAKE_SOURCES.contains(s), "{id:?} -> {} unlisted", s.name);
            }
        }
        assert_eq!(classify(WakeSourceId::Timer), None, "a timer is a member");
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in WAKE_SOURCES.iter().enumerate() {
            for b in &WAKE_SOURCES[i + 1..] {
                assert_ne!(a.name, b.name);
            }
        }
    }

    #[test]
    fn the_caller_budget_is_the_entry_poll_budget() {
        assert_eq!(CALLER_BUDGET.period_us, Some(10_000));
    }
}
