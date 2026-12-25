//! On-target contract monitors.
//!
//! The baked shape mirrors the per-node `qos_overrides` table: codegen emits a
//! `&'static [MonitorSpec]` table (plus one `static PubMonitorCell` per
//! contracted publisher) from the SystemModel's contract layer; the entry
//! installs it on the executor before entity creation. An uncontracted
//! image bakes an empty table — every path below dead-code-eliminates.
//!
//! Publish counting is an atomic bump on the publisher handle (no clock,
//! no lock on the hot path). The executor stamps a publish at the end of the
//! dispatch that made it, judges each gap between publishes against the
//! row's `min_rate` gap bound, judges the silence after the last one on spin
//! ticks, and pushes violations into a small ring the entry glue drains into
//! the `nros-diagnostics` reporter.
//!
//! W3b.5 adds three more rules on the same drain:
//! - `late-take-runtime` — a subscriber's take later than its contract
//!   `max_latency` (rlm 4.3, one hop, publish to take: epoch_now -
//!   header.stamp peeked from the raw CDR buffer at `RosMessage::STAMP_OFFSET`,
//!   recorded into a [`SubMonitorCell`] on the take path). Judged only where
//!   the stamp and the receive clock are comparable; a late take counts as
//!   lost.
//! - `max-latency-runtime` — node-path (take → publish) latency: the
//!   dispatch elapsed time is attributed to every monitored publisher
//!   whose counter advanced during that dispatch (an upper bound on
//!   take → publish, measured on the executor's monotonic clock). The span
//!   is callback entry to exit, for every dispatch kind: a timer callback
//!   is timed whether it fires in the drains or in the trigger-miss sweep,
//!   and a service call it makes is inside the span. The
//!   timer's release jitter (a late start) is not part of it; that is
//!   `release-jitter-runtime`.
//! - `deadline-miss-runtime` — a job's RESPONSE (its dispatch end less its
//!   release) exceeded its bound SchedContext's `deadline_us`; what ELSE
//!   happens is the sched task's
//!   [`DeadlineAction`](super::sched_context::DeadlineAction). The release is
//!   a steady-clock timer's due instant, exactly; for every other kind it is
//!   the instant the executor first found the callback ready, so the response
//!   judged is a lower bound and a miss reported is a real one (see
//!   [`CallbackCounters`](super::CallbackCounters)). It is judged in every
//!   dispatch path: the drain, the trigger-miss timer sweep and the deferred
//!   drain; `Skip`'s containment applies in the drain.
//!
//! The route rule sits beside it:
//! - `route-latency-runtime` -- a node path whose trigger is an INPUT is
//!   budgeted from the TAKE of that input to its output, and on a node that
//!   reads its input on a timer tick that span includes the wait for the next
//!   tick. `max-latency-runtime` times one dispatch and cannot see the wait,
//!   so a route made of a long tick wait and a slow dispatch could exceed its
//!   budget while every callback passed. The executor stamps the dispatch that
//!   takes the trigger input (the earliest take not yet answered) and, at the
//!   end of a dispatch that published one of the path's outputs, judges
//!   take-to-dispatch-end against the path's `max_latency_ms`
//!   (`route_take`, `route_judge`). Record only: the rule has no action.
//!
//! One more rule runs on the same drain, and it is the other half of
//! what the contract's `fault_reaction` lowers to:
//! - `silence-runtime` -- the `max_outage` watchdog (rlm contract-semantics 4.3):
//!   a contracted subscription that has had no ON-TIME take for longer than
//!   its `max_outage_ms`, on the executor's monotonic clock, from the
//!   subscription's creation (`check_outage`). It fires with no take at all.
//!   A violation is either "the callback ran too long", which is the deadline
//!   action, or "the input stopped coming", which is this; the four rules
//!   above can only see the first kind.
//!
//! A weakly-hard callback is watched over its jobs, not one job at a time:
//! - `miss-window-runtime` / `miss-consecutive-runtime` -- the callback's
//!   misses among its last `K` jobs exceeded its contract's `m`, or a run of
//!   misses exceeded its `c` ([`MissWindowSpec`], `miss_window_judge`). A job
//!   is judged on the same response the deadline rule judges, against the
//!   callback's own deadline. Record only: the rules have no action.

use core::sync::atomic::Ordering;
// portable-atomic: RMW ops (fetch_add/fetch_max/swap) exist even on
// riscv32imc / Cortex-M0+ that lack native CAS (same choice as
// `SporadicState` / `AtomicSporadicState` in sched_context.rs).
use portable_atomic::{AtomicBool, AtomicU32};

/// One contracted publisher's counters. Baked as a `static` by codegen
/// (or declared by the fixture); the publisher handle bumps `count` on
/// every publish, the executor reads deltas on spin ticks.
#[derive(Debug, Default)]
pub struct PubMonitorCell {
    pub count: AtomicU32,
    /// W3b.5 — max observed take→publish latency (µs) in the current
    /// check window. Written by the dispatch loop (fetch_max), drained
    /// (swap 0) by the latency check.
    pub max_latency_us: AtomicU32,
    /// Age of the stamp this publisher last put ON THE WIRE, in
    /// microseconds: epoch_now - outgoing header.stamp.
    ///
    /// Distinct from `max_latency_us`, which times this node's own
    /// take→publish work. This says how old the DATA is that the node just
    /// published, which is the quantity a chain is made of.
    ///
    /// It exists to answer a question `late-take-runtime` cannot. That rule
    /// measures epoch_now - stamp on the TAKE path, so if every node in a
    /// chain propagates the original stamp -- the usual ROS convention, each
    /// node copying its input's stamp to its output -- the age at the final
    /// consumer already IS the end-to-end latency. If any node re-stamps
    /// with `now`, the clock silently resets and the same number becomes
    /// single-hop age instead. Same units, same magnitude, no warning.
    ///
    /// A publish age near zero on a node that consumes input is the
    /// signature of re-stamping. Recording it here is what lets a chain's
    /// provenance be checked at all, rather than assumed.
    ///
    /// `0` = never observed, matching the other cells: the type has no
    /// `STAMP_OFFSET`, or no epoch source is installed.
    pub last_publish_stamp_age_us: AtomicU32,
    /// The route rule's state for this output
    /// ([`MonitorSpec::route_trigger`]): the trigger subscription's executor
    /// slot + 1 in the low 16 bits (0 = no subscription bound, set when the
    /// subscription registers), [`ROUTE_VIOLATED`] and [`ROUTE_PENDING`] above.
    pub route: AtomicU32,
    /// When the earliest take not yet answered by a publish of
    /// this output happened, executor clock in microseconds (wrapping). Valid
    /// while [`ROUTE_PENDING`] is set in `route`.
    pub route_take_us: AtomicU32,
}

/// `PubMonitorCell::route`: a take of the trigger input is
/// waiting for this output.
pub const ROUTE_PENDING: u32 = 1 << 31;
/// `PubMonitorCell::route`: the last judged route was over its
/// budget (report once until one is within it, as the latency rule does).
pub const ROUTE_VIOLATED: u32 = 1 << 30;
/// `PubMonitorCell::route`: the bound slot + 1.
pub const ROUTE_SLOT_MASK: u32 = 0xffff;

impl PubMonitorCell {
    pub const fn new() -> Self {
        Self {
            count: AtomicU32::new(0),
            max_latency_us: AtomicU32::new(0),
            last_publish_stamp_age_us: AtomicU32::new(0),
            route: AtomicU32::new(0),
            route_take_us: AtomicU32::new(0),
        }
    }
}

/// One contracted subscriber's take accumulator. The take path records
/// each take's publish-to-take latency (the epoch clock minus `header.stamp`,
/// fetch_max) and counts the takes that were ON TIME; the outage check drains
/// both (swap 0) per check.
///
/// rlm contract-semantics 4.3 `sub.max_latency` / `sub.max_outage`
/// (v0.3.48): a take later than `max_latency` counts as lost,
/// so it is no evidence against an outage.
#[derive(Debug, Default)]
pub struct SubMonitorCell {
    /// Max observed publish-to-take latency (ms) since the last check.
    pub max_latency_ms: AtomicU32,
    /// ON-TIME takes recorded since the last check, drained (swap 0) by
    /// `check_outage`: the outage rule's evidence. The latency alone cannot
    /// answer "did anything arrive": a check with no take and a check whose
    /// only take was perfectly fresh both leave `max_latency_ms` at 0.
    pub takes: AtomicU32,
    /// The latency bound (ms) the take path judges "on time" against: the
    /// installed row's `max_latency_ms`, written when a table is installed
    /// or a mode entered (`publish_latency_bounds`). 0 = every take is on
    /// time (no bound stated, or the link's clocks are not comparable).
    pub latency_bound_ms: AtomicU32,
    /// The monotonic ms at which the subscription this cell feeds was
    /// created, valid when [`Self::created`] is set. `max_outage`'s clock
    /// starts there, not at the first check, so a first sample that never
    /// comes is charged from creation.
    pub created_ms: AtomicU32,
    /// [`Self::created_ms`] holds a creation instant.
    pub created: AtomicBool,
    /// The executor slot + 1 whose readiness is this
    /// endpoint's arrival evidence, set when the contract's `deadline` is
    /// judged here rather than by the backend ([`admit_contract_deadline`]).
    /// 0 = not armed: the backend judges the deadline, or none is declared.
    pub deadline_slot: AtomicU32,
    /// Spins on which the armed slot had data, drained by
    /// `check_outage`. Counted for ANY message type, stamped or not, because a
    /// deadline is a promise about arrival and says nothing about stamps.
    pub arrivals: AtomicU32,
}

impl SubMonitorCell {
    pub const fn new() -> Self {
        Self {
            max_latency_ms: AtomicU32::new(0),
            takes: AtomicU32::new(0),
            latency_bound_ms: AtomicU32::new(0),
            created_ms: AtomicU32::new(0),
            created: AtomicBool::new(false),
            deadline_slot: AtomicU32::new(0),
            arrivals: AtomicU32::new(0),
        }
    }

    /// Take-path hook: record one stamped take. `stamp_us` is the peeked
    /// `header.stamp` as µs since the UNIX epoch, `epoch_now_us` the
    /// receive-side wall clock, so their difference is the publish-to-take
    /// latency. A stamp from the future clamps to 0.
    ///
    /// The take is ON TIME, and so evidence against an outage, when no
    /// latency bound is installed or the latency is within it. A late take
    /// counts as lost: it is recorded for `late-take-runtime` and does not
    /// reset the outage clock.
    pub fn observe(&self, stamp_us: u64, epoch_now_us: u64) {
        let latency_ms =
            (epoch_now_us.saturating_sub(stamp_us) / 1_000).min(u32::MAX as u64) as u32;
        self.max_latency_ms.fetch_max(latency_ms, Ordering::Relaxed);
        let bound = self.latency_bound_ms.load(Ordering::Relaxed);
        if bound == 0 || latency_ms <= bound {
            self.takes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A take whose latency cannot be judged: the type carries no stamp,
    /// the stamp is not a real time, or the image has no epoch source on
    /// the stamp's clock. Where publish and take are not comparable every
    /// take is on time (rlm 4.3 `sub.max_latency`), so it is the outage
    /// rule's evidence and `max_latency_ms` is left alone.
    pub fn observe_untimed(&self) {
        self.takes.fetch_add(1, Ordering::Relaxed);
    }

    /// Note the instant (monotonic ms) the subscription this cell feeds was
    /// created: the start of its first outage interval.
    pub fn mark_created(&self, now_ms: u32) {
        self.created_ms.store(now_ms, Ordering::Relaxed);
        self.created.store(true, Ordering::Relaxed);
    }

    /// The creation instant, if one was noted.
    fn creation_ms(&self) -> Option<u32> {
        self.created
            .load(Ordering::Relaxed)
            .then(|| self.created_ms.load(Ordering::Relaxed))
    }
}

/// Write each row's `max_latency_ms` into its cell, where the take path reads
/// it to tell an on-time take from a late one. Called when a table is
/// installed and when a mode is entered, so the bound a take is judged by is
/// always the CURRENT mode's.
pub(crate) fn publish_latency_bounds(table: &[AgeMonitorSpec]) {
    for spec in table {
        spec.cell
            .latency_bound_ms
            .store(spec.max_latency_ms, Ordering::Relaxed);
    }
}

/// Peek `Time { i32 sec; u32 nanosec }` little-endian at `offset` in a
/// raw CDR receive buffer (encapsulation header included) and return µs
/// since the UNIX epoch. `None` when the buffer is too short or the
/// stamp is pre-epoch/zero (unstamped messages never fire age monitors).
/// Record the age of the stamp a publisher just put on the wire.
///
/// Called from the publish path with the encoded CDR still in hand, using the
/// same `STAMP_OFFSET` peek the take path uses. A no-op when the type carries
/// no stamp, when no epoch source is installed, or when the publisher is
/// uncontracted -- the same three ways `observe_age` folds away.
///
/// Stores rather than accumulates: this is "how old was the last thing
/// published", a state, not a window maximum. A chain check wants the current
/// value, and a max would be pinned forever by one stale message at startup.
#[inline]
pub fn observe_publish_stamp(cell: &PubMonitorCell, raw: &[u8], offset: usize, now_us: u64) {
    if let Some(stamp_us) = peek_stamp_us(raw, offset) {
        let age = now_us.saturating_sub(stamp_us).min(u32::MAX as u64) as u32;
        cell.last_publish_stamp_age_us.store(age, Ordering::Relaxed);
    }
}

pub fn peek_stamp_us(raw: &[u8], offset: usize) -> Option<u64> {
    let sec_b = raw.get(offset..offset + 4)?;
    let nsec_b = raw.get(offset + 4..offset + 8)?;
    let sec = i32::from_le_bytes([sec_b[0], sec_b[1], sec_b[2], sec_b[3]]);
    let nsec = u32::from_le_bytes([nsec_b[0], nsec_b[1], nsec_b[2], nsec_b[3]]);
    if sec <= 0 {
        return None;
    }
    Some(sec as u64 * 1_000_000 + nsec as u64 / 1_000)
}

/// One monitored publisher endpoint.
#[derive(Debug, Clone, Copy)]
pub struct MonitorSpec {
    /// Topic name EXACTLY as the node passes it to `create_publisher`
    /// (the SystemModel's wiring carries the same resolved name).
    pub topic: &'static str,
    /// Endpoint ref for violation reports (`<node FQN>/<endpoint>` — the
    /// SystemModel contract key).
    pub fqn: &'static str,
    /// Declared publisher guarantee, in milli-Hz (fixed point: Hz × 1000).
    /// 0 = no rate contract on this endpoint.
    pub min_rate_hz_milli: u32,
    /// The rate's tolerance, µs: the release jitter of the timer that
    /// produces this endpoint, on this target. The bound is `1 / min_rate`
    /// plus it, judged on every gap and on silence. `None` when no fact
    /// states it: the rate is then unverified and never judged, rather than
    /// judged with a default.
    // rlm contract-semantics 4.3 `min_rate`, register K14 (#6636).
    pub min_rate_tolerance_us: Option<u32>,
    /// W3b.5 — node-path budget (ms) for paths whose OUTPUT is this
    /// endpoint (`contracts.node_paths[..].max_latency_ms`). 0 = no
    /// latency contract.
    pub max_latency_ms: u32,
    /// The topic of the INPUT that triggers a node path whose
    /// output is this endpoint (`contracts.node_paths[..].input`, resolved to
    /// its wiring topic EXACTLY as the node passes it to
    /// `create_subscription`), or `""` for none. A subscription on this topic
    /// registered on the same executor is the route's trigger.
    pub route_trigger: &'static str,
    /// That path's budget (ms), from the take of the trigger to
    /// this output (`route-latency-runtime`). 0 = no route contract.
    pub route_max_latency_ms: u32,
    /// The route's SUPERVISED deadline (ms) from the take of the
    /// trigger: a take still unanswered at `take + route_deadline_ms` is
    /// reported (`route-deadline-runtime`) and the executor's reaction hook is
    /// called, without waiting for an output that may never come. 0 = the
    /// route is not supervised (only the completion verdict above judges it).
    /// Needs `route_trigger`; ignored without it.
    pub route_deadline_ms: u32,
    /// The reaction the hook is asked to start when the deadline
    /// passes: an id codegen assigns to the contract's `reaction` path
    /// (1-based; [`REACTION_NONE`] = none named). Opaque to the executor.
    pub reaction_id: u16,
    /// Which mechanism the contract chose to supervise this
    /// route: [`MECHANISM_EXECUTOR`] (this check, in the spin loop) or
    /// [`MECHANISM_TIMER`] (an independent timer the port arms from
    /// `Executor::route_next_due_us`). The executor checks the deadline either
    /// way and passes the mechanism to the hook.
    pub mechanism: u8,
    /// The endpoint's counter cell.
    pub cell: &'static PubMonitorCell,
}

/// [`MonitorSpec::reaction_id`]: no reaction named.
pub const REACTION_NONE: u16 = 0;
/// [`MonitorSpec::mechanism`]: checked in the executor's spin
/// loop. Catches a slow route, not a callback that never returns.
pub const MECHANISM_EXECUTOR: u8 = 0;
/// [`MonitorSpec::mechanism`]: an independent timer outside the
/// executor (the port's), which also catches a stuck callback.
pub const MECHANISM_TIMER: u8 = 1;
/// [`ReactionEvent::mechanism`] of a subscription's requested deadline that
/// the executor keeps (`qos-deadline-runtime`): the contract's `mechanism:
/// qos`.
// GitHub #7582.
pub const MECHANISM_QOS: u8 = 2;

/// What the reaction hook receives when a supervised route
/// passes its deadline. `repr(C)`: the C ABI hands the same struct through.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReactionEvent {
    /// [`MonitorSpec::reaction_id`] of the row (or, for `hazard-detected`,
    /// [`HazardSpec::reaction_id`] of the hazard).
    pub reaction_id: u32,
    /// Index of the row in the installed monitor table (for
    /// `hazard-detected`, of the hazard in the installed hazard table).
    pub row: u32,
    /// [`rule_code`] of the verdict (`route-deadline-runtime`).
    pub rule_code: u32,
    /// Time from the take to the check, ms.
    pub measured_ms: u32,
    /// The deadline, ms.
    pub declared_ms: u32,
    /// [`MonitorSpec::mechanism`] of the row.
    pub mechanism: u8,
    /// The executor's monotonic µs when the
    /// verdict fired (for `hazard-detected`, the detection tick: where the
    /// hazard's rung routes start, so a hook can time its own reaction from
    /// the same instant). 0 when the executor has no clock.
    pub fired_at_us: u64,
}

/// The reaction hook: called on the spin thread, inside
/// `spin_once`, once per missed route deadline. It must not block; it starts
/// the fallback (or hands it to another thread) and returns. `ctx` is what
/// was registered with the hook.
pub type ReactionHookFn =
    unsafe extern "C" fn(event: *const ReactionEvent, ctx: *mut core::ffi::c_void);

/// One monitored subscriber endpoint (rlm 4.3 `sub.max_latency` /
/// `sub.max_outage`, plus an armed contract `deadline`). Separate table from
/// [`MonitorSpec`] — sub contracts key different endpoints and need no
/// publish counter.
#[derive(Debug, Clone, Copy)]
pub struct AgeMonitorSpec {
    /// Topic name EXACTLY as the node passes it to `create_subscription`.
    pub topic: &'static str,
    /// Endpoint ref for violation reports (the SystemModel contract key).
    pub fqn: &'static str,
    /// Declared one-hop latency bound, publish to take (ms). A take later
    /// than it counts as lost (`late-take-runtime`, and no evidence against
    /// an outage). 0 = not judged at run time: none declared, or the link's
    /// clocks are not comparable, where every take counts as on time.
    pub max_latency_ms: u32,
    /// Declared outage bound (ms): the longest interval, on this executor's
    /// monotonic clock, with no on-time take. Judged WITHOUT a take
    /// (`silence-runtime`), from the subscription's creation. 0 = none.
    pub max_outage_ms: u32,
    /// The target's discovery allowance (ms), added to the FIRST outage
    /// interval only (creation to the first on-time take). 0 = the first
    /// interval is judged strictly from creation.
    pub discovery_allowance_ms: u32,
    /// The contract's `deadline` for this endpoint, in the
    /// wire's milliseconds. 0 = none declared. Judged HERE only when the
    /// subscription's backend cannot judge it (see
    /// [`admit_contract_deadline`]); otherwise the backend's own deadline
    /// event is the detector and this row carries the number unread.
    pub deadline_ms: u32,
    /// The endpoint's take accumulator.
    pub cell: &'static SubMonitorCell,
}

/// What a subscription's creation does about its contract
/// `deadline`, decided from the backend's OWN answer
/// (`Session::supported_qos_policies`) at the moment it is created.
///
/// The served set is a run-time fact -- a C backend answers through the
/// vtable -- so it is asked here rather than restated in a build
/// table that could disagree with it. Three outcomes:
///
/// * the backend honours `DEADLINE` and the profile carries the deadline: the
///   backend judges it, nothing is armed;
/// * the backend does not honour `DEADLINE`: a profile deadline EQUAL to the
///   contract's is stripped (it came from the contract, and refusing it at
///   create would turn a judgeable promise into a boot failure), and the row
///   is armed so the silence rule judges it;
/// * the profile never carried the deadline (a registration path that does
///   not fold the launch overrides): the backend cannot judge what it was
///   never told, so the row is armed too.
///
/// A profile deadline that DIFFERS from the contract's is the caller's own
/// request and is left alone, so a backend that cannot serve it still refuses
/// it by name. Returns the profile to create with and the row to arm.
pub fn admit_contract_deadline(
    mut qos: nros_rmw::QoSProfile,
    served: nros_rmw::QoSPolicyMask,
    ages: &'static [AgeMonitorSpec],
    topic: &str,
) -> (nros_rmw::QoSProfile, Option<&'static AgeMonitorSpec>) {
    let Some(spec) = ages.iter().find(|a| a.topic == topic && a.deadline_ms > 0) else {
        return (qos, None);
    };
    let serves = served.0 & nros_rmw::QoSPolicyMask::DEADLINE.0 != 0;
    if serves && qos.deadline_ms != 0 {
        return (qos, None);
    }
    if !serves && qos.deadline_ms == spec.deadline_ms {
        qos.deadline_ms = 0;
    }
    (qos, Some(spec))
}

/// phase-462 W5b -- a released subscription's slot stops being any row's
/// arrival evidence; its slot may be claimed by an unrelated entry next.
pub(crate) fn deadline_unbind(ages: &[AgeMonitorSpec], slot: usize) {
    for spec in ages {
        let _ = spec.cell.deadline_slot.compare_exchange(
            slot as u32 + 1,
            0,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }
}

/// phase-462 W5b -- credit one arrival to every armed row whose slot is in
/// `ready` (the executor's readiness bits for this spin).
///
/// Readiness, not dispatch, is the evidence, because it is the one point every
/// entry passes on the spin thread: an os-priority entry is dispatched on a
/// worker thread that holds no executor state, and a cooperative one only when
/// its trigger passes.
pub(crate) fn credit_arrivals(ages: &[AgeMonitorSpec], ready: super::slot_mask::SlotMask) {
    for spec in ages {
        let slot = spec.cell.deadline_slot.load(Ordering::Relaxed);
        if slot != 0 && ready.test(slot as usize - 1) {
            spec.cell.arrivals.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// phase-436 E4 — how often the stack-headroom rule may query the port, in µs.
///
/// On a painted Zephyr stack the query walks every UNUSED byte from the stack
/// base (`z_stack_space_get`), so querying on every spin put that scan inside
/// the control loop. The high-water mark only grows, so a throttled check sees
/// the same low mark and only sees it later. Since E5 the query is also capped
/// at the declared minimum (`stack_unused_bytes_upto`), so it reads at most
/// that many bytes.
pub(crate) const STACK_HEADROOM_CHECK_INTERVAL_US: u64 = 1_000_000;

/// The same limit for a build with no clock: once per this many spins.
pub(crate) const STACK_HEADROOM_CHECK_SPIN_STRIDE: u32 = 1_000;

/// Whether the stack-headroom query is due.
///
/// `last_check_us` is `None` until the first check, which is immediate, so a
/// bound set at boot is checked on the first spin. After that a clocked build
/// waits one full interval and a clockless build one full stride of spins.
pub(crate) fn stack_headroom_check_due(
    now_us: Option<u64>,
    last_check_us: Option<u64>,
    spins_since_check: u32,
) -> bool {
    match (last_check_us, now_us) {
        (None, _) => true,
        (Some(last), Some(now)) => now.saturating_sub(last) >= STACK_HEADROOM_CHECK_INTERVAL_US,
        (Some(_), None) => spins_since_check >= STACK_HEADROOM_CHECK_SPIN_STRIDE,
    }
}

/// The `alive` rule's window (µs, `check_alive`). The `min_rate` rule used
/// it too until it became a gap bound.
// The gap bound is #6636.
pub const RATE_CHECK_INTERVAL_US: u64 = 5_000_000;

/// Max RATE/LATENCY-monitored endpoints per executor (inline table, no_std).
///
/// Generated, not a literal: the
/// `NROS_EXECUTOR_MAX_MONITORS` knob, whose derived rung is the image's own
/// `monitor_rows` count (the sizing descriptor's `[image] monitor_rows`), 8 when nothing
/// states or derives it. A table longer than this is REFUSED at install
/// ([`check_table_capacity`]), never truncated: the spin loop inspects only the
/// first `MAX_MONITORS` specs, so a truncating install would boot with the rest
/// of the contract silently unwatched.
pub const MAX_MONITORS: usize = crate::config::MAX_MONITORS;
/// Max AGE-monitored subscriptions per executor -- the second table, on its
/// own knob (`NROS_EXECUTOR_MAX_AGE_MONITORS`, derived from `age_rows`) so an
/// image with rate contracts and no age contracts pays for one table only.
pub const MAX_AGE_MONITORS: usize = crate::config::MAX_AGE_MONITORS;

/// A monitor table longer than the executor can watch.
///
/// Its `Display` NAMES THE KNOB to raise (refuse and name the
/// remedy), so every installer that refuses reports the same words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorTableFull {
    /// `"NROS_EXECUTOR_MAX_MONITORS"` or `"NROS_EXECUTOR_MAX_AGE_MONITORS"`.
    pub knob: &'static str,
    /// Rows the table carries.
    pub rows: usize,
    /// Rows this build can watch (the knob's resolved value).
    pub capacity: usize,
}

impl core::fmt::Display for MonitorTableFull {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "monitor table has {} rows but this executor watches {}; raise {} \
             (it derives from the contract's row count when nothing states it)",
            self.rows, self.capacity, self.knob
        )
    }
}

/// A mode's variant table is not the base table's length,
/// refused by [`super::Executor::set_mode_tables`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeTablesMismatch {
    /// The mode id whose tables differ.
    pub mode: u16,
    /// `(the mode's, the base's)` rate/latency row count.
    pub monitors: (usize, usize),
    /// `(the mode's, the base's)` age row count.
    pub ages: (usize, usize),
    /// A deadline row naming a SchedContext this executor
    /// does not have.
    pub missing_sc: Option<u8>,
}

impl core::fmt::Display for ModeTablesMismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if let Some(sc) = self.missing_sc {
            return write!(
                f,
                "mode {} moves the deadline of sched context {sc}, which this executor does \
                 not have: install the mode tables after the sched contexts (re-run the bake)",
                self.mode
            );
        }
        write!(
            f,
            "mode {} bakes {} rate/latency and {} age rows where the base has {} and {}: a \
             mode is a variant of the base tables, row for row (re-run the bake)",
            self.mode, self.monitors.0, self.ages.0, self.monitors.1, self.ages.1
        )
    }
}

/// Whether a table of `n_rows` rate/latency rows and `n_ages` age rows fits
/// this build's executor. The rate table is judged first.
pub fn check_table_capacity(n_rows: usize, n_ages: usize) -> Result<(), MonitorTableFull> {
    check_capacity_against(n_rows, n_ages, MAX_MONITORS, MAX_AGE_MONITORS)
}

/// [`check_table_capacity`] against explicit capacities, so the refusal is
/// testable at any knob value without rebuilding the crate.
pub fn check_capacity_against(
    n_rows: usize,
    n_ages: usize,
    max_rows: usize,
    max_ages: usize,
) -> Result<(), MonitorTableFull> {
    if n_rows > max_rows {
        return Err(MonitorTableFull {
            knob: "NROS_EXECUTOR_MAX_MONITORS",
            rows: n_rows,
            capacity: max_rows,
        });
    }
    if n_ages > max_ages {
        return Err(MonitorTableFull {
            knob: "NROS_EXECUTOR_MAX_AGE_MONITORS",
            rows: n_ages,
            capacity: max_ages,
        });
    }
    Ok(())
}
/// Violation ring depth, per executor, and the slot count of the image-wide
/// SWD record ([`ViolationRecord`]).
///
/// `NROS_EXECUTOR_MAX_VIOLATIONS` (Zephyr:
/// `CONFIG_NROS_EXECUTOR_MAX_VIOLATIONS`), default 8. The ring keeps the
/// LATEST this-many verdicts, so the depth bounds how much recent history a
/// reader sees and never whether a late violation is kept at all.
pub const MAX_VIOLATIONS: usize = crate::config::MAX_VIOLATIONS;

/// A detected contract violation, in the play_launch rule-id vocabulary.
#[derive(Debug, Clone)]
pub struct Violation {
    /// `"rate-hierarchy-runtime"` | `"late-take-runtime"` |
    /// `"max-latency-runtime"` | `"deadline-miss-runtime"` |
    /// `"stack-headroom-runtime"` | `"alive-supervision-runtime"` |
    /// `"silence-runtime"` | `"route-latency-runtime"` |
    /// `"route-deadline-runtime"` |
    /// `"hazard-route-runtime"` |
    /// `"hazard-level-runtime"` | `"qos-deadline-runtime"` |
    /// `"miss-window-runtime"` | `"miss-consecutive-runtime"`.
    pub rule: &'static str,
    /// Violating endpoint ref (from the spec's `fqn`; the SC name for
    /// deadline misses).
    pub fqn: &'static str,
    /// Measured value. Unit is per-rule: milli-Hz for the rate rule, ms
    /// for take latency/latency, µs for deadline misses, dropped activations for
    /// the timer-overrun rule.
    pub measured: u32,
    /// Declared bound, same unit as `measured`.
    pub declared: u32,
    /// The NAME of the fallback level a
    /// `hazard-level-runtime` report is about, as the model spells it (the
    /// mode key / `degradation_levels[].level`); `""` for every other rule.
    ///
    /// A field, and not a lookup at rendering time, because everything that
    /// renders a verdict for a person -- the log line, the drain-and-report
    /// line, the `/diagnostics` message and the C/C++ drain -- receives the
    /// `Violation` alone, and none of them holds the hazard table that would
    /// resolve `measured` (the level's index) back to a name. The text is a
    /// `'static` borrow of the baked `RungSpec::level`, so it costs a pointer
    /// and a length and copies nothing. The trace markers and the SWD record
    /// do NOT carry it: they keep their four words and seven-word slots, and a
    /// reader resolves the index through the model, as it already resolves
    /// `fqn` through its hash.
    pub level: &'static str,
}

/// Every rule id the executor reports, in WIRE ORDER: a rule's
/// numeric code is its index here plus one, and 0 means "not a rule this table
/// knows".
///
/// The code is what a trace marker and the SWD record carry, because neither
/// can carry a string. Append only: a capture or a RAM dump taken before a
/// reorder would silently decode as the wrong rule, which is the class the
/// callback-trace marker ids are frozen against (`callback_trace.rs`).
pub const RULE_IDS: [&str; 20] = [
    "rate-hierarchy-runtime",
    // Code 2 was the take-age rule until rlm v0.3.48 retired the `max_age`
    // key (nano-ros #6880); its successor judges the same quantity (receive
    // clock minus the stamp) against `max_latency`, so it keeps the code.
    "late-take-runtime",
    "max-latency-runtime",
    "deadline-miss-runtime",
    "stack-headroom-runtime",
    "alive-supervision-runtime",
    "silence-runtime",
    "timer-overrun-runtime",
    "release-jitter-runtime",
    // phase10-B3.
    "route-latency-runtime",
    // phase-503.
    "route-deadline-runtime",
    // phase-462 W3b -- the hazard observer, in play_launch's spelling (no
    // `-runtime` suffix) so one log reader serves both sides of a bridge.
    "hazard-detected",
    "hazard-reaction",
    "hazard-recovered",
    // phase-462 W4c.
    "mode-switch-runtime",
    // play_launch phase 96 W4.2 (phase 85 D4) -- a hazard's rung route.
    "hazard-route-runtime",
    // phase-560 W8 (play_launch phase 102 M5 E7) -- the fallback level a
    // hazard's ladder is on, at detection and on every fall.
    "hazard-level-runtime",
    // GitHub #7582 -- a subscription's requested deadline the executor keeps
    // expired with no handler of the subscriber's own to run.
    "qos-deadline-runtime",
    // GitHub #7749 -- a weakly-hard callback's misses past its contract's
    // `miss: { max: m, in: K }`, and past its `max_consecutive: c`.
    "miss-window-runtime",
    "miss-consecutive-runtime",
];

/// The wire code of `rule` ([`RULE_IDS`] index + 1), or 0 for a rule the
/// table does not know.
pub fn rule_code(rule: &str) -> u32 {
    RULE_IDS
        .iter()
        .position(|r| *r == rule)
        .map(|i| i as u32 + 1)
        .unwrap_or(0)
}

/// The rule a wire code names, or `None` for 0 / an unknown code.
pub fn rule_name(code: u32) -> Option<&'static str> {
    RULE_IDS.get((code as usize).checked_sub(1)?).copied()
}

/// 32-bit FNV-1a of an endpoint ref -- the identity a trace marker and the SWD
/// record carry for `Violation::fqn` (a string neither can hold).
///
/// FNV-1a because a decoder can recompute it in one line from the model's
/// endpoint list (`scripts/read-violation-record.py` does), with no table
/// baked into the image.
pub const fn fqn_hash(fqn: &str) -> u32 {
    let b = fqn.as_bytes();
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

/// Trace marker: a stored violation, `seq << 8 | rule code`.
/// The id block continues `callback_trace`'s 16-20; ids 1-7 are the
/// application's and are never used here.
pub const MARKER_VIOLATION: u32 = 21;
/// Trace marker: the endpoint ref's [`fqn_hash`].
pub const MARKER_VIOLATION_FQN: u32 = 22;
/// Trace marker: `measured`.
pub const MARKER_VIOLATION_MEASURED: u32 = 23;
/// Trace marker: `declared`.
pub const MARKER_VIOLATION_DECLARED: u32 = 24;

/// The four `(marker_id, arg)` events one stored violation
/// becomes in a trace (`callback_trace` emits them, in this order, when the
/// `trace-callbacks` feature is on and a sink is installed). `seq` is the
/// executor's sequence number; its low 24 bits ride in the first event.
pub fn violation_marker_words(seq: u32, v: &Violation) -> [(u32, u32); 4] {
    [
        (
            MARKER_VIOLATION,
            ((seq & 0x00ff_ffff) << 8) | (rule_code(v.rule) & 0xff),
        ),
        (MARKER_VIOLATION_FQN, fqn_hash(v.fqn)),
        (MARKER_VIOLATION_MEASURED, v.measured),
        (MARKER_VIOLATION_DECLARED, v.declared),
    ]
}

/// `"NRVR"` -- nano-ros violation record.
pub const RECORD_MAGIC: u32 = 0x4e52_5652;
/// [`ViolationRecord`] layout version. Bump on any field change; a reader
/// refuses a version it does not know (`scripts/read-violation-record.py`).
pub const RECORD_VERSION: u32 = 1;
/// `u32` words in one [`ViolationSlot`].
pub const RECORD_SLOT_WORDS: u32 = 7;
/// `u32` words in the [`ViolationRecord`] header, before the first slot.
pub const RECORD_HEADER_WORDS: u32 = 10;

/// One slot of the SWD record. Every field is a `u32` on every target, so the
/// layout is the same on a 32-bit board and a 64-bit host.
#[repr(C)]
#[derive(Debug)]
pub struct ViolationSlot {
    /// 1-based sequence number of the violation in this slot, 0 = empty.
    /// Written LAST (zeroed first), so a reader that sees a non-zero `seq`
    /// twice around a read of the other words has a whole entry.
    pub seq: AtomicU32,
    /// [`rule_code`].
    pub rule: AtomicU32,
    /// [`fqn_hash`] of the endpoint ref.
    pub fqn_hash: AtomicU32,
    pub measured: AtomicU32,
    pub declared: AtomicU32,
    /// Address of the endpoint ref's bytes (exact on a 32-bit target, the low
    /// half of it on a 64-bit host) and its length: the text is in the
    /// image's rodata, so a reader with the ELF can print the name.
    pub fqn_addr: AtomicU32,
    pub fqn_len: AtomicU32,
}

impl ViolationSlot {
    pub const fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            rule: AtomicU32::new(0),
            fqn_hash: AtomicU32::new(0),
            measured: AtomicU32::new(0),
            declared: AtomicU32::new(0),
            fqn_addr: AtomicU32::new(0),
            fqn_len: AtomicU32::new(0),
        }
    }
}

impl Default for ViolationSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// The image-wide violation record a debugger reads by NAME,
/// for a board whose console reaches nobody.
///
/// The executor's ring is carved out of executor storage (no symbol, and a
/// drain empties it), so on one reference image it could only be found
/// by scanning RAM for rule-id string pointers, and it held the FIRST eight
/// verdicts since boot. This record is the black box beside it: a `#[repr(C)]`
/// static, every word a `u32`, never drained, keeping the LATEST
/// [`MAX_VIOLATIONS`] stored violations of every executor in the image, with
/// the running total.
///
/// Layout (version [`RECORD_VERSION`], little-endian `u32` words):
///
/// | word | field | meaning |
/// | --- | --- | --- |
/// | 0 | `magic` | [`RECORD_MAGIC`] (`"NRVR"`) |
/// | 1 | `version` | [`RECORD_VERSION`] |
/// | 2 | `capacity` | slots (`NROS_EXECUTOR_MAX_VIOLATIONS`) |
/// | 3 | `slot_words` | [`RECORD_SLOT_WORDS`] |
/// | 4 | `total` | violations stored since boot (the last `seq`) |
/// | 5 | `head` | slot the NEXT violation takes (`total % capacity`) |
/// | 6 | `dropped` | entries overwritten (`total - capacity`, saturating) |
/// | 7 | `suppressed_before_arm` | verdicts before the monitors armed, all executors |
/// | 8 | `armed` | executors whose monitors armed (counted as each arms; at its first spin by default) |
/// | 9 | `reserved` | 0 |
/// | 10.. | `slots` | `capacity` x [`ViolationSlot`] |
///
/// The newest entry is in slot `(head + capacity - 1) % capacity`; reading
/// `capacity` slots backwards from there gives newest to oldest, and a slot
/// whose `seq` is 0 was never written.
///
/// Present only when the image asked for the boot report
/// (`NROS_BOOT_REPORT=1`, Zephyr `CONFIG_NROS_BOOT_REPORT=y`) -- the same
/// opt-in as the SWD boot record it sits beside, so an image that does not
/// opt in is unchanged. Read it with `scripts/read-violation-record.py`.
#[repr(C)]
#[derive(Debug)]
pub struct ViolationRecord<const N: usize> {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    pub capacity: AtomicU32,
    pub slot_words: AtomicU32,
    pub total: AtomicU32,
    pub head: AtomicU32,
    pub dropped: AtomicU32,
    pub suppressed_before_arm: AtomicU32,
    pub armed: AtomicU32,
    pub reserved: AtomicU32,
    pub slots: [ViolationSlot; N],
}

impl<const N: usize> ViolationRecord<N> {
    /// A valid, empty record: the header is written at compile time, so a
    /// record with `total == 0` reads as "no violation since boot" rather than
    /// as uninitialised RAM.
    pub const fn new() -> Self {
        Self {
            magic: AtomicU32::new(RECORD_MAGIC),
            version: AtomicU32::new(RECORD_VERSION),
            capacity: AtomicU32::new(N as u32),
            slot_words: AtomicU32::new(RECORD_SLOT_WORDS),
            total: AtomicU32::new(0),
            head: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
            suppressed_before_arm: AtomicU32::new(0),
            armed: AtomicU32::new(0),
            reserved: AtomicU32::new(0),
            slots: [const { ViolationSlot::new() }; N],
        }
    }

    /// Store one violation, overwriting the oldest when full. Returns its
    /// 1-based sequence number.
    ///
    /// Lock-free and callable from any executor thread: the slot is claimed by
    /// a `fetch_add` on `total`, so two executors never write one slot unless
    /// `N` more violations land during one write.
    pub fn store(&self, v: &Violation) -> u32 {
        let seq = self.total.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        if N == 0 {
            return seq;
        }
        let slot = &self.slots[(seq as usize - 1) % N];
        slot.seq.store(0, Ordering::Release);
        slot.rule.store(rule_code(v.rule), Ordering::Relaxed);
        slot.fqn_hash.store(fqn_hash(v.fqn), Ordering::Relaxed);
        slot.measured.store(v.measured, Ordering::Relaxed);
        slot.declared.store(v.declared, Ordering::Relaxed);
        slot.fqn_addr
            .store(v.fqn.as_ptr() as usize as u32, Ordering::Relaxed);
        slot.fqn_len.store(v.fqn.len() as u32, Ordering::Relaxed);
        slot.seq.store(seq, Ordering::Release);
        self.head.store(seq % N as u32, Ordering::Relaxed);
        self.dropped
            .store(seq.saturating_sub(N as u32), Ordering::Relaxed);
        seq
    }

    /// The stored entries, newest first, as `(seq, rule code, fqn hash,
    /// measured, declared)`. For tests and on-target self-checks; a debugger
    /// reads the words directly.
    pub fn newest_first(&self, mut f: impl FnMut(u32, u32, u32, u32, u32)) {
        let total = self.total.load(Ordering::Acquire);
        let n = (total as usize).min(N);
        for k in 0..n {
            let seq = total - k as u32;
            let slot = &self.slots[(seq as usize - 1) % N];
            if slot.seq.load(Ordering::Acquire) != seq {
                continue; // overwritten or mid-write
            }
            f(
                seq,
                slot.rule.load(Ordering::Relaxed),
                slot.fqn_hash.load(Ordering::Relaxed),
                slot.measured.load(Ordering::Relaxed),
                slot.declared.load(Ordering::Relaxed),
            );
        }
    }
}

impl<const N: usize> Default for ViolationRecord<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// THE record, by name: `nm zephyr.elf | grep
/// NROS_VIOLATION_RECORD`. See [`ViolationRecord`] for the layout.
#[cfg(nros_boot_report)]
#[unsafe(no_mangle)]
pub static NROS_VIOLATION_RECORD: ViolationRecord<MAX_VIOLATIONS> = ViolationRecord::new();

/// phase-474 I2 -- application arm requests, image-wide. Each call of
/// [`request_monitor_arming`] bumps it; an executor waiting for the
/// application arms when it sees a value other than the one it was opened
/// with, so a request made before an executor existed does not arm it.
static ARM_REQUESTS: AtomicU32 = AtomicU32::new(0);

/// The application says its start-up is over: arm the
/// contract monitors of every executor in the image that waits for this
/// (`NROS_MONITOR_ARM_ON_CALL`, or [`Executor::set_monitor_arming`]).
///
/// Callable from anywhere -- a node's callback, another thread -- because it
/// only bumps an atomic; each executor arms at its next spin. On an executor
/// that is already armed (the default: armed at the first spin) it does
/// nothing. C: `rclc_monitors_arm()`; C++: `nros::arm_monitors()`.
///
/// [`Executor::set_monitor_arming`]: super::Executor::set_monitor_arming
pub fn request_monitor_arming() {
    ARM_REQUESTS.fetch_add(1, Ordering::AcqRel);
}

/// One contract MODE's variant of an executor's two monitor
/// tables: the base tables' rows in the base's order, sharing the base's
/// cells, with the mode's numbers.
///
/// Because the rows and cells are the base's, a publisher or subscription
/// keeps the cell it bound at creation, and a hazard's guard keeps the row
/// index it names; only the requirement each row is judged against changes.
/// The bake guarantees that shape (`nros_orchestration_ir::mode_variants`);
/// [`super::Executor::set_mode_tables`] refuses a table of another length.
#[derive(Debug, Clone, Copy)]
pub struct ModeTables {
    /// The rate/latency table in this mode.
    pub monitors: &'static [MonitorSpec],
    /// The age table in this mode.
    pub ages: &'static [AgeMonitorSpec],
    /// The SchedContext deadlines this mode moves. Every
    /// mode's table, the base's included, lists the SAME contexts, so entering
    /// any mode leaves every moved deadline at that mode's value.
    pub deadlines: &'static [ModeDeadline],
    /// How long ENTERING this mode may take, ms: its reaction
    /// path's `max_latency`. 0 = the contract states none.
    pub switch_budget_ms: u32,
    /// That reaction path's key, the `mode-switch-runtime`
    /// report's endpoint ref ("" when there is none).
    pub reaction: &'static str,
}

/// One SchedContext's deadline in one mode.
///
/// The deadline is the one sched task fact a switch can apply: the executor reads
/// `SchedContext::deadline_us` each time it judges a dispatch. A priority is a
/// thread's and a reservation is armed at boot, so the bake lists a mode that
/// moves either instead of baking it.
///
/// `repr(C)`: the C ABI's `nros_cpp_mode_deadline_t` is the same two fields.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeDeadline {
    /// The SchedContext's id on this executor.
    pub sc: u8,
    /// The deadline in this mode, µs; 0 = none.
    pub deadline_us: u32,
}

/// phase-462 W4c -- the `mode-switch-runtime` verdict for entering `t`: how
/// long the request could have waited, against the mode's budget.
///
/// An executor enters a requested mode at its next spin, so a request
/// waited at most the gap since the previous spin's check -- the measured
/// value is that gap, an upper bound on the switch's own latency. `None` when
/// the mode states no budget, the gap is within it, or there is no clock.
pub(crate) fn check_mode_switch(t: &ModeTables, waited_ms: Option<u32>) -> Option<Violation> {
    let waited = waited_ms?;
    (t.switch_budget_ms != 0 && waited > t.switch_budget_ms).then_some(Violation {
        rule: "mode-switch-runtime",
        fqn: t.reaction,
        measured: waited,
        declared: t.switch_budget_ms,
        level: "",
    })
}

/// phase-462 W4 -- the mode the application asked for. A STATE, not an
/// event: an executor opened after the request enters it at its first spin.
static MODE_REQUEST: AtomicU32 = AtomicU32::new(0);

/// Ask every executor to judge by mode `id`'s tables.
///
/// `id` is the baked mode id (`0` = the base contract, `1..` the contract's
/// modes in key order; the entry names each as a constant). Like
/// [`request_monitor_arming`] this only stores an atomic: each executor
/// swaps its own tables at its next spin, so the switch is bounded by the
/// slowest executor's spin period and never races a rule mid-judgement. An
/// id an executor has no table for leaves it on the tables it has, and it
/// says so once.
pub fn request_mode(id: u16) {
    MODE_REQUEST.store(u32::from(id), Ordering::Release);
}

/// The mode last asked for with [`request_mode`] (0 when never asked).
#[must_use]
pub fn requested_mode() -> u16 {
    MODE_REQUEST.load(Ordering::Acquire) as u16
}

/// The current arm-request count (for an executor to remember at open).
pub(crate) fn arm_requests() -> u32 {
    ARM_REQUESTS.load(Ordering::Acquire)
}

/// When an executor's contract monitors start judging.
///
/// A verdict reached before arming is COUNTED
/// ([`Executor::violations_suppressed_before_arm`], and the SWD record's
/// `suppressed_before_arm`) but not stored, logged, sunk or traced: start-up
/// -- registration, the first join, inputs that have not started yet -- looks
/// like overruns, jitter and silence, and judging it as steady state filled
/// the island's ring with eight start-up entries before any act ran.
///
/// The default is read from Kconfig / the build environment only
/// (`NROS_MONITOR_ARM_ON_CALL`, `NROS_MONITOR_ARM_GRACE_MS`); the contract
/// carries no key for it.
///
/// [`Executor::violations_suppressed_before_arm`]: super::Executor::violations_suppressed_before_arm
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorArming {
    /// Wait for [`request_monitor_arming`] / `Executor::arm_monitors`.
    /// `false` (the default) arms at the first spin, today's behaviour.
    pub on_call: bool,
    /// Arm anyway this many ms after the first spin; 0 = no deadline. With
    /// `on_call` it is the backstop for an application that never calls; on
    /// its own it is a grace period for an application with no lifecycle.
    pub grace_ms: u32,
}

impl MonitorArming {
    /// The build's default (`NROS_MONITOR_ARM_ON_CALL`,
    /// `NROS_MONITOR_ARM_GRACE_MS`).
    pub const DEFAULT: Self = Self {
        on_call: crate::config::MONITOR_ARM_ON_CALL,
        grace_ms: crate::config::MONITOR_ARM_GRACE_MS,
    };

    /// Armed from the start: no wait for a call and no grace period.
    pub const fn armed_at_first_spin(self) -> bool {
        !self.on_call && self.grace_ms == 0
    }
}

/// Where an executor hands its violations when the image asked
/// it to (`Executor::set_violation_sink`).
///
/// A function and an opaque context rather than a closure, because the
/// executor is not generic and the reporter it reaches lives in a crate above
/// this one (`nros-cpp` publishes on `/diagnostics` through
/// `nros-diagnostics`). Called from inside the executor's spin (never from
/// inside a user callback) -- so the sink may publish.
///
/// Called OFF the judged dispatch, not at detection: a stored
/// verdict is queued ([`REPORT_QUEUE`] deep) and the queue is handed over at
/// the end of a spin whose next timer is further away than the last report
/// cost (or once a verdict has waited [`REPORT_DEFER_MAX_US`]). The sink gets
/// every pending verdict, oldest first, and returns how many of them it took
/// -- a PREFIX, so it may coalesce as many as fit one message and leave the
/// rest for the next slot. Returning 0 is a failure the sink has counted;
/// the executor then drops the oldest pending verdict so a report that can
/// never be sent cannot stall the queue (it stays in the ring and the record).
///
/// On one reference image the report at detection cost 15-20 ms of spin per
/// verdict over a 921,600-baud serial link, inside the tick being judged, and
/// that cost tripped `release-jitter-runtime` and `timer-overrun-runtime`:
/// one verdict bred more.
///
/// # Safety
/// The sink is called with the `ctx` it was installed with; whoever installs it
/// guarantees `ctx` is valid for every call until the sink is replaced or the
/// executor is dropped.
pub type ViolationSink = unsafe fn(ctx: *mut core::ffi::c_void, pending: &[Violation]) -> usize;

/// How many stored verdicts wait for the sink. A verdict
/// stored while the queue is full evicts the oldest pending one, which is
/// counted (`ReportQueue::overflowed`); both stay in the ring and the SWD
/// record. Four is the `DiagnosticArray` status capacity of the generated
/// type, so one coalesced report never needs more.
pub const REPORT_QUEUE: usize = 4;

/// The longest a pending verdict waits for a slot with slack
/// before it is reported anyway, in microseconds. Bounds the deferral on an
/// executor whose timers never leave a gap as long as the report costs.
pub const REPORT_DEFER_MAX_US: u64 = 1_000_000;

/// phase-474 I7 -- verdicts stored but not yet handed to the sink, and what
/// the hand-over has cost. One struct so the executor size test can name it.
#[derive(Debug, Default)]
pub(crate) struct ReportQueue {
    /// Oldest first.
    pub(crate) pending: heapless::Vec<Violation, REPORT_QUEUE>,
    /// Monotonic us at which the oldest pending verdict was first seen by a
    /// flush, for [`REPORT_DEFER_MAX_US`].
    pub(crate) since_us: Option<u64>,
    /// What the last hand-over took, and the worst one, in us.
    pub(crate) last_cost_us: u32,
    pub(crate) max_cost_us: u32,
    /// Pending verdicts evicted by a newer one before any slot came (saturating).
    pub(crate) overflowed: u32,
    /// Verdicts the sink was handed and could not send (saturating).
    pub(crate) failed: u32,
    /// The reporter's own spin time since the last release-jitter sample: it
    /// is the monitor's cost, stated by `max_cost_us`, not lateness of the
    /// application's release, so the jitter rule does not charge it.
    pub(crate) debt_us: u64,
}

/// phase-474 I1 -- everything an executor does with a detected violation, in
/// one place: the switches, the sink, the ring and its counters.
///
/// The ring keeps the LATEST [`MAX_VIOLATIONS`] verdicts: a push into a full
/// ring evicts the oldest and counts it in `dropped`. It used to refuse the
/// push instead, so a board whose start-up filled the ring stored nothing
/// after it (the Autoware Safety Island's W31 bring-up: 8 of 8 slots, all
/// start-up). `total` counts every verdict stored since boot, so
/// `total - dropped - ring.len()` is how many a drain has already taken.
pub(crate) struct ViolationChannel<'s> {
    /// Issue 0514 -- log each violation at detection.
    pub(crate) report: bool,
    /// phase-474 I1 -- drain the ring at the end of every spin and report each
    /// entry with its sequence number and the counters
    /// ([`Executor::set_violation_drain_report`]). Replaces the log at
    /// detection while on, so one verdict is one line.
    ///
    /// [`Executor::set_violation_drain_report`]: super::Executor::set_violation_drain_report
    pub(crate) drain_report: bool,
    /// Issue 1635 -- the image's reporter. The context is a `usize` so the
    /// executor keeps its auto traits; it is the installer's pointer.
    /// phase-474 I7 -- fed from `reports`, off the judged dispatch.
    pub(crate) sink: Option<(ViolationSink, usize)>,
    /// phase-474 I7 -- what waits for the sink.
    pub(crate) reports: ReportQueue,
    /// phase-409 -- CARVED, at `MAX_VIOLATIONS` (no `ExecutorSizing` knob:
    /// the build-time depth is the capability).
    pub(crate) ring: super::storage::CarvedVec<'s, Violation>,
    /// phase-474 I1/I2 -- the counters and the arming state.
    pub(crate) counts: ViolationCounts,
}

// GitHub #6731, #5774.
/// How many verdicts of each rule ([`rule_code`]) reached the log floor, for
/// [`log_due`]: one count per rule for the image, not per executor. It used
/// to be a field of every [`ViolationChannel`], so 72 bytes of every
/// `Executor` value, which a board's boot holds on its stack; that took the
/// MPS2-AN385 bare-metal `entry::boot` frame past the 4 KiB cap. Counting per
/// image also thins the console the way the flood is seen: one noisy rule
/// floods one console, whichever executor judged it.
static LOGGED: [AtomicU32; RULE_IDS.len() + 1] = [const { AtomicU32::new(0) }; RULE_IDS.len() + 1];

// GitHub #6731.
/// Whether the `n`th verdict of a rule (counting from 1) is logged at
/// detection: the 1st, 2nd, 4th, 8th, ... A rule that fires several times a
/// second (a timer dropping activations on a loaded target: ASI's AN536 log
/// showed 5 to 6 a second) would otherwise flood the console of a safety
/// image with one line each. The ring, the sink, the trace marker and the SWD
/// record still get every verdict; only the log floor thins, and each line
/// after the first says which occurrence it is. A counter, no clock and no
/// lock: one atomic add, so the check path stays non-waiting
/// (`check_never_waits`). The count wraps after `u32::MAX` verdicts of one
/// rule, which restarts the 1st, 2nd, 4th, ... floor.
pub(crate) fn log_due(logged: &[AtomicU32], rule: &str) -> Option<u32> {
    let slot = logged.get(rule_code(rule) as usize)?;
    let n = slot.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    n.is_power_of_two().then_some(n)
}

/// The names a rule's two numbers go by in a log line. `measured` and
/// `declared` fit a rule that compares an observation with a declared bound;
/// `timer-overrun-runtime` counts dropped activations against how many are
/// tolerated, and `declared=0` there read as "a budget of 0" (GitHub #6731).
pub(crate) fn quantity_names(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "timer-overrun-runtime" => ("dropped", "tolerated"),
        "miss-window-runtime" | "miss-consecutive-runtime" => ("missed", "tolerated"),
        _ => ("measured", "declared"),
    }
}

/// phase-474 I1/I2 -- the scalars of a [`ViolationChannel`]: its counters and
/// its arming state. One struct so `the_executor_value_does_not_scale_with_the_knobs`
/// can name what they cost; none of them scales with a knob.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ViolationCounts {
    /// Violations this executor stored since boot (wrapping). It is also the
    /// sequence number of the newest entry in `ring`: every stored verdict is
    /// pushed, so the ring holds `total - len + 1 ..= total`.
    pub(crate) total: u32,
    /// Issue 0514 / phase-474 I1 -- entries evicted from the full ring before
    /// any drain took them (saturating).
    pub(crate) dropped: u32,
    /// phase-474 I2 -- whether verdicts are stored. Until then they are only
    /// counted in `suppressed_before_arm`.
    pub(crate) armed: bool,
    /// phase-474 I2 -- verdicts reached before arming (saturating).
    pub(crate) suppressed_before_arm: u32,
    /// phase-474 I2 -- the arming policy ([`MonitorArming`]), kept as its two
    /// fields so the flags pack beside the ones above.
    pub(crate) arm_on_call: bool,
    pub(crate) arm_grace_ms: u32,
    /// phase-474 I2 -- whether the executor has spun, and the monotonic ms
    /// (wrapping `u32`) of its first spin, which the grace deadline counts
    /// from.
    pub(crate) spun: bool,
    pub(crate) first_spin_ms: u32,
    /// phase-474 I2 -- [`arm_requests`] when the executor opened; a different
    /// value later is the application's call.
    pub(crate) arm_requests_seen: u32,
}

impl<'s> ViolationChannel<'s> {
    pub(crate) fn new(ring: super::storage::CarvedVec<'s, Violation>) -> Self {
        Self {
            report: true,
            drain_report: crate::config::VIOLATION_DRAIN_REPORT,
            sink: None,
            reports: ReportQueue::default(),
            ring,
            counts: ViolationCounts {
                total: 0,
                dropped: 0,
                armed: MonitorArming::DEFAULT.armed_at_first_spin(),
                suppressed_before_arm: 0,
                arm_on_call: MonitorArming::DEFAULT.on_call,
                arm_grace_ms: MonitorArming::DEFAULT.grace_ms,
                spun: false,
                first_spin_ms: 0,
                arm_requests_seen: arm_requests(),
            },
        }
    }

    /// Issue 1635 / phase-474 I1 -- THE one place a detected violation goes:
    /// the log floor (issue 0514) unless the drain hook reports instead, the
    /// image's sink's queue when one is installed (sent later, phase-474 I7),
    /// the trace marker when callback
    /// tracing is compiled in, the SWD record when the image keeps one, and
    /// the ring [`drain_violations`] reads.
    ///
    /// [`drain_violations`]: super::Executor::drain_violations
    pub(crate) fn record(&mut self, v: Violation) {
        if !self.counts.armed {
            // phase-474 I2 -- start-up: counted, never stored.
            self.counts.suppressed_before_arm = self.counts.suppressed_before_arm.saturating_add(1);
            #[cfg(nros_boot_report)]
            NROS_VIOLATION_RECORD
                .suppressed_before_arm
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        if self.report
            && !self.drain_report
            && let Some(n) = log_due(&LOGGED, v.rule)
        {
            log_violation(&v, n);
        }
        if self.sink.is_some() {
            // phase-474 I7 -- queued, not sent: the report leaves at the end of
            // a spin with slack (`Executor::flush_violation_reports`), so it
            // never costs the dispatch being judged.
            if self.reports.pending.is_full() {
                self.reports.pending.remove(0);
                self.reports.overflowed = self.reports.overflowed.saturating_add(1);
            }
            let _ = self.reports.pending.push(v.clone());
        }
        // `total` is this executor's sequence number for the verdict: the log
        // line and the trace marker carry it, so the two name one verdict by
        // one number. The SWD record numbers across every executor in the
        // image; on a single-executor image the two coincide.
        self.counts.total = self.counts.total.wrapping_add(1);
        #[cfg(nros_boot_report)]
        NROS_VIOLATION_RECORD.store(&v);
        #[cfg(feature = "trace-callbacks")]
        super::callback_trace::violation(self.counts.total, &v);
        if self.ring.capacity() == 0 {
            self.counts.dropped = self.counts.dropped.saturating_add(1);
            return;
        }
        if self.ring.len() == self.ring.capacity() {
            self.ring.pop_front();
            self.counts.dropped = self.counts.dropped.saturating_add(1);
        }
        // Cannot fail: a slot was just made if the ring was full.
        let _ = self.ring.push(v);
    }

    /// Hand every entry still in the ring to `f`, oldest first, with its
    /// sequence number, and empty the ring.
    pub(crate) fn drain(&mut self, mut f: impl FnMut(u32, &Violation)) {
        let n = self.ring.len() as u32;
        let first = self.counts.total.wrapping_sub(n).wrapping_add(1);
        for (k, v) in self.ring.iter().enumerate() {
            f(first.wrapping_add(k as u32), v);
        }
        self.ring.clear();
    }

    /// phase-474 I1 -- the drain-and-report hook: one log line per entry with
    /// its sequence number and the counters, so a reader of the log knows how
    /// many it missed. Called at the end of a spin when `drain_report` is on.
    pub(crate) fn drain_and_report(&mut self) {
        if !self.drain_report || self.ring.is_empty() {
            return;
        }
        let (total, dropped) = (self.counts.total, self.counts.dropped);
        self.drain(|seq, v| log_drained_violation(seq, total, dropped, v));
    }
}

/// Per-spec accounting state (parallel to the spec table).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MonitorState {
    /// `count_seen` holds a real reading of the publish counter (a plain bool,
    /// not a 0-sentinel: a counter legitimately reads 0).
    pub(crate) opened: bool,
    /// The publish counter as the rate rule last accounted for it.
    pub(crate) count_seen: u32,
    /// A publish has been seen since the row opened; until then no gap is
    /// judged (the bound runs from the first event).
    pub(crate) has_publish: bool,
    /// When the last publish was seen, on the executor's monotonic clock.
    pub(crate) last_publish_us: u64,
    /// The rate row is in violation: the gap now open (or the one that just
    /// closed) passed the bound and was reported. Cleared by the next publish
    /// that closes a gap within the bound. The hazard observer reads it.
    pub(crate) violated_last_window: bool,
    /// W3b.5 — separate dedup for the latency rule on the same spec row.
    pub(crate) latency_violated_last_window: bool,
}

/// The `min_rate` gap bound of `spec`, µs: `1 / min_rate` plus the producing
/// timer's release jitter on this target. `None` when the row has no rate
/// promise or no tolerance is stated (unverified, never judged with a
/// default).
// rlm contract-semantics 4.3 `min_rate`, register K14 (#6636).
pub(crate) fn rate_gap_bound_us(spec: &MonitorSpec) -> Option<u64> {
    if spec.min_rate_hz_milli == 0 {
        return None;
    }
    let tol = spec.min_rate_tolerance_us?;
    // 1 / (milli / 1000) s = 1e9 / milli µs.
    Some(1_000_000_000 / u64::from(spec.min_rate_hz_milli) + u64::from(tol))
}

/// Time from now to the moment the open gap of a `min_rate` row passes its
/// bound, in microseconds (0 when one is already past), or `None` when no row
/// has a gap open to judge. A stream that stopped wakes nothing, so the bound
/// must end the park itself (#6586, the twin of [`silence_next_due_us`]). A
/// row already reported waits for the next publish, which wakes the loop by
/// itself.
pub(crate) fn rate_next_due_us(
    table: &[MonitorSpec],
    states: &[MonitorState],
    now_us: u64,
) -> Option<u64> {
    table
        .iter()
        .take(MAX_MONITORS)
        .zip(states)
        .filter(|(_, st)| st.has_publish && !st.violated_last_window)
        .filter_map(|(spec, st)| {
            let bound = rate_gap_bound_us(spec)?;
            Some((st.last_publish_us + bound).saturating_sub(now_us))
        })
        .min()
}

/// The verdict on one gap of `gap_us` against `spec`'s rate: measured is the
/// rate that gap is worth, in milli-Hz, against the declared minimum.
fn rate_violation(spec: &MonitorSpec, gap_us: u64) -> Violation {
    Violation {
        rule: "rate-hierarchy-runtime",
        fqn: spec.fqn,
        measured: (1_000_000_000 / gap_us.max(1)).min(u32::MAX as u64) as u32,
        declared: spec.min_rate_hz_milli,
        level: "",
    }
}

/// Account for a publish of `spec` seen at `at_us` (counter now `count`):
/// the gap it closes is judged against the bound, then a new gap opens.
/// Returns the violation when that gap passed the bound and the silence rule
/// has not already reported it.
fn note_publish(
    spec: &MonitorSpec,
    state: &mut MonitorState,
    count: u32,
    at_us: u64,
) -> Option<Violation> {
    let bound = rate_gap_bound_us(spec);
    let gap = state
        .has_publish
        .then(|| at_us.saturating_sub(state.last_publish_us));
    let already = state.violated_last_window;
    state.opened = true;
    state.count_seen = count;
    state.has_publish = true;
    state.last_publish_us = at_us;
    match (gap, bound) {
        (Some(g), Some(b)) if g > b => {
            state.violated_last_window = true;
            (!already).then(|| rate_violation(spec, g))
        }
        _ => {
            state.violated_last_window = false;
            None
        }
    }
}

/// Stamp the publishes a dispatch made, at its end (`end_us`), on every row
/// whose counter moved since the rate rule last accounted for it. The rule
/// is judged per publish (K14), and the dispatch end is the closest instant
/// the executor has to the publish: the callback published within it. A
/// publish made outside a dispatch (another thread) is stamped by the next
/// [`check_rate`] instead. Rows with no gap bound are left to the check.
pub(crate) fn stamp_publishes(
    table: &[MonitorSpec],
    states: &mut [MonitorState],
    end_us: u64,
    mut report: impl FnMut(Violation),
) {
    for (spec, state) in table.iter().take(MAX_MONITORS).zip(states.iter_mut()) {
        if rate_gap_bound_us(spec).is_none() {
            continue;
        }
        let count = spec.cell.count.load(Ordering::Relaxed);
        if state.opened && count == state.count_seen {
            continue;
        }
        if let Some(v) = note_publish(spec, state, count, end_us) {
            report(v);
        }
    }
}

/// The `min_rate` rule on one tick (rlm contract-semantics 4.3, register
/// K14): once the first publish is seen, every gap between publishes, and the
/// silence from the last one to now, is at most `1 / min_rate` plus the
/// producing timer's release jitter on this target. A row with no stated
/// jitter is unverified and never judged.
///
/// It used to count publishes over a 5 s window and fire when fewer than the
/// mean rate needs arrived, which accepts any gap the rest of the window
/// makes up for: a 400 ms stall between on-time 20 Hz publishes passed a
/// 10 Hz bound.
///
/// A gap is reported once, either while it is still open (silence past the
/// bound) or when the publish that closes it is seen, never both.
pub(crate) fn check_rate(
    spec: &MonitorSpec,
    state: &mut MonitorState,
    now_us: u64,
) -> Option<Violation> {
    let bound = rate_gap_bound_us(spec)?;
    let count = spec.cell.count.load(Ordering::Relaxed);
    if !state.opened {
        // First observation: take the counter as it stands. A publish before
        // this has no instant the rule can judge from.
        state.opened = true;
        state.count_seen = count;
        return None;
    }
    if count != state.count_seen {
        // A publish no dispatch stamped.
        return note_publish(spec, state, count, now_us);
    }
    if !state.has_publish || state.violated_last_window {
        return None;
    }
    let gap = now_us.saturating_sub(state.last_publish_us);
    if gap > bound {
        state.violated_last_window = true;
        return Some(rate_violation(spec, gap));
    }
    None
}

/// Pure latency check: drains the spec cell's window-max take→publish
/// latency and fires when it exceeds the declared node-path budget.
/// Same report-once-until-recovery semantics as the rate rule; runs on
/// every monitor tick (the cell accumulates between ticks, so no window
/// bookkeeping is needed — draining IS the window roll).
pub(crate) fn check_latency(spec: &MonitorSpec, state: &mut MonitorState) -> Option<Violation> {
    if spec.max_latency_ms == 0 {
        return None;
    }
    let max_us = spec.cell.max_latency_us.swap(0, Ordering::Relaxed);
    let max_ms = max_us / 1_000;
    if max_ms > spec.max_latency_ms {
        if state.latency_violated_last_window {
            return None;
        }
        state.latency_violated_last_window = true;
        Some(Violation {
            rule: "max-latency-runtime",
            fqn: spec.fqn,
            measured: max_ms,
            declared: spec.max_latency_ms,
            level: "",
        })
    } else {
        // A quiet window (no dispatch attributed) also counts as clean —
        // recovery resets the dedup like the rate rule's clean window.
        state.latency_violated_last_window = false;
        None
    }
}

/// phase10-B3 -- bind a subscription slot as the route trigger of every row
/// whose [`MonitorSpec::route_trigger`] is `topic`. Called once per
/// registration; the first subscription on the topic keeps the binding.
pub(crate) fn route_bind(table: &[MonitorSpec], topic: &str, slot: usize) {
    if slot >= ROUTE_SLOT_MASK as usize {
        return;
    }
    for spec in table.iter().take(MAX_MONITORS) {
        if spec.route_max_latency_ms == 0 || spec.route_trigger != topic {
            continue;
        }
        let w = spec.cell.route.load(Ordering::Relaxed);
        if w & ROUTE_SLOT_MASK == 0 {
            spec.cell.route.store(
                (w & !ROUTE_SLOT_MASK) | (slot as u32 + 1),
                Ordering::Relaxed,
            );
        }
    }
}

/// phase10-B3 -- forget a released slot's route bindings and any take it left
/// waiting.
pub(crate) fn route_unbind(table: &[MonitorSpec], slot: usize) {
    for spec in table.iter().take(MAX_MONITORS) {
        let w = spec.cell.route.load(Ordering::Relaxed);
        if w & ROUTE_SLOT_MASK == slot as u32 + 1 {
            spec.cell.route.store(0, Ordering::Relaxed);
        }
    }
}

/// phase10-B3 -- the dispatch in `slot` took a sample at `take_us`: every
/// route whose trigger is that slot starts its clock, unless an earlier take
/// is still waiting for the output (the route is judged from the EARLIEST
/// unanswered take: a take that arrives just after a tick waits for the whole
/// next period, and that is the wait the budget has to hold).
pub(crate) fn route_take(table: &[MonitorSpec], slot: usize, take_us: u64) {
    let bound = slot as u32 + 1;
    for spec in table.iter().take(MAX_MONITORS) {
        let w = spec.cell.route.load(Ordering::Relaxed);
        if w & ROUTE_SLOT_MASK != bound || w & ROUTE_PENDING != 0 {
            continue;
        }
        spec.cell
            .route_take_us
            .store(take_us as u32, Ordering::Relaxed);
        // Release: a `RouteWatch` on another thread that sees the route
        // pending sees this take with it.
        spec.cell.route.store(w | ROUTE_PENDING, Ordering::Release);
    }
}

/// phase10-B3 -- a dispatch ended at `end_us`. Every route output whose
/// counter advanced during it (`counts_before`, as the latency rule reads it)
/// and that has a take waiting is judged: take to dispatch end, an upper bound
/// on take to that publish, against the path's budget. Over budget is
/// reported once until a route is within it again.
///
/// phase-503 -- a SUPERVISED route ([`MonitorSpec::route_deadline_ms`])
/// answered at or after its deadline is also overdue: it is reported as
/// `route-deadline-runtime` and its reaction requested, as `route_overdue`
/// would have done had it run in time. Under `MECHANISM_EXECUTOR` this is the
/// only detection a single long callback gets: the callback that holds the
/// spin thread past the deadline publishes the output before the executor's
/// overdue check can run, so the miss is caught here, at completion -- late
/// by the callback's overrun. A route whose deadline was already caught
/// (`route_overdue` dropped its take) is not pending any more and is not
/// judged again, so each take gets at most one deadline verdict.
///
/// `report(row, violation, record, react)`: `record` is `false` while the
/// route is still marked violated from an earlier verdict (report once until
/// a route is within its budget again); `react` asks the caller to call the
/// reaction hook, on every late supervised take as `route_overdue` does.
pub(crate) fn route_judge(
    table: &[MonitorSpec],
    counts_before: &[u32; MAX_MONITORS],
    end_us: u64,
    mut report: impl FnMut(usize, Violation, bool, bool),
) {
    for (k, spec) in table.iter().take(MAX_MONITORS).enumerate() {
        if spec.route_max_latency_ms == 0 {
            continue;
        }
        let w = spec.cell.route.load(Ordering::Relaxed);
        if w & ROUTE_PENDING == 0 || spec.cell.count.load(Ordering::Relaxed) == counts_before[k] {
            continue;
        }
        let took_us = (end_us as u32).wrapping_sub(spec.cell.route_take_us.load(Ordering::Relaxed));
        let measured_ms = took_us / 1_000;
        let first = w & ROUTE_VIOLATED == 0;
        let late = measured_ms > spec.route_max_latency_ms;
        let overdue =
            route_supervised(spec) && took_us >= spec.route_deadline_ms.saturating_mul(1_000);
        let mut next = w & !ROUTE_PENDING;
        if late && first {
            report(
                k,
                Violation {
                    rule: "route-latency-runtime",
                    fqn: spec.fqn,
                    measured: measured_ms,
                    declared: spec.route_max_latency_ms,
                    level: "",
                },
                true,
                false,
            );
        }
        if overdue {
            report(
                k,
                Violation {
                    rule: "route-deadline-runtime",
                    fqn: spec.fqn,
                    measured: measured_ms,
                    declared: spec.route_deadline_ms,
                    level: "",
                },
                first,
                true,
            );
        }
        if late || overdue {
            next |= ROUTE_VIOLATED;
        } else {
            next &= !ROUTE_VIOLATED;
        }
        spec.cell.route.store(next, Ordering::Relaxed);
    }
}

/// phase-503 -- whether a pending route of `spec` has a supervised deadline.
#[inline]
fn route_supervised(spec: &MonitorSpec) -> bool {
    spec.route_deadline_ms > 0 && spec.route_max_latency_ms > 0
}

/// Time from now to the earliest deadline of a pending supervised
/// route, in microseconds (0 when one is already due), or `None` when no
/// supervised route is waiting. This is the executor's wake source for the
/// rule, and what a port's independent timer (`MECHANISM_TIMER`) arms on.
///
/// The due time is `take + route_deadline_ms`, derived from the stored take
/// rather than kept in a second cell: both are the clock's low 32 bits, so the
/// difference is exact across a wrap as long as a route waits less than ~71
/// minutes, and a supervised one is reported long before that.
pub fn route_next_due_us(table: &[MonitorSpec], now_us: u64) -> Option<u64> {
    route_next_due(table, || now_us)
}

/// [`route_next_due_us`] with the clock read AFTER each pending row's take is
/// loaded, so a take stored by another thread between the two reads can never
/// look older than now (which would read as a due already passed).
fn route_next_due(table: &[MonitorSpec], now_us: impl Fn() -> u64) -> Option<u64> {
    let mut best: Option<u64> = None;
    for spec in table.iter().take(MAX_MONITORS) {
        if !route_supervised(spec) {
            continue;
        }
        let w = spec.cell.route.load(Ordering::Acquire);
        if w & ROUTE_PENDING == 0 {
            continue;
        }
        let take_us = spec.cell.route_take_us.load(Ordering::Relaxed);
        let waited_us = (now_us() as u32).wrapping_sub(take_us);
        let deadline_us = spec.route_deadline_ms.saturating_mul(1_000);
        let left = deadline_us.saturating_sub(waited_us) as u64;
        best = Some(best.map_or(left, |b| b.min(left)));
        if left == 0 {
            break;
        }
    }
    best
}

/// An executor's supervised routes, read from OUTSIDE it: from
/// a port's timer expiry, a reaction thread or an interrupt, while the spin
/// thread is anywhere, including inside a dispatch.
///
/// A route is answered when the dispatch that publishes its output ends:
/// `route_judge` clears [`ROUTE_PENDING`] right there, on the executor's
/// clock, in the row's atomic cell. Until this type, a port's independent timer
/// (`MECHANISM_TIMER`) learned that only from `Executor::route_next_due_us`
/// after the spin that answered it RETURNED, so a callback that answered
/// before the due inside a spin that ran past it looked like a miss at the
/// timer's expiry (a false safe state on a board). [`Self::next_due_us`] reads
/// the cells at the moment of the call instead: `Some(0)` only when a take is
/// still unanswered at or after its deadline -- the executor's own verdict
/// (`route_overdue`, `route_judge`: an answer exactly at the deadline is a
/// miss).
///
/// It never touches the executor: the table and the clock it holds are fixed
/// once the monitors are installed (take it after `set_monitor_table` and any
/// clock change). Reading takes no lock and allocates nothing.
#[derive(Debug, Clone, Copy)]
pub struct RouteWatch {
    table: &'static [MonitorSpec],
    clock_us: fn() -> u64,
}

impl RouteWatch {
    /// A watch over `table` on `clock_us` (microseconds, the clock the
    /// executor stamps takes with).
    pub const fn new(table: &'static [MonitorSpec], clock_us: fn() -> u64) -> Self {
        Self { table, clock_us }
    }

    /// The watched table.
    pub const fn table(&self) -> &'static [MonitorSpec] {
        self.table
    }

    /// The clock the watch reads.
    pub const fn clock_us(&self) -> fn() -> u64 {
        self.clock_us
    }

    /// Microseconds from now to the earliest deadline of a pending supervised
    /// route; `Some(0)` when one has passed with no answer; `None` when none
    /// is waiting (every take answered, or none taken).
    pub fn next_due_us(&self) -> Option<u64> {
        route_next_due(self.table, self.clock_us)
    }
}

/// phase-503 -- judge every pending supervised route at `now_us`: a take still
/// unanswered at or after `take + route_deadline_ms` is OVERDUE. Its waiting
/// take is dropped (the route stops pending, so the next take starts a new
/// one) and the route is marked [`ROUTE_VIOLATED`], as `route_judge` marks an
/// over-budget route.
///
/// `react(row, violation, first)` is called for every overdue route: `first`
/// is `false` while the route is still marked violated from an earlier verdict
/// (report once until a route is within its budget again, the latency rule's
/// rule), and the caller records the violation only when it is `true`. The
/// reaction is requested every time, since each overdue take is a missed
/// deadline the fallback has to cover.
pub(crate) fn route_overdue(
    table: &[MonitorSpec],
    now_us: u64,
    mut react: impl FnMut(usize, Violation, bool),
) {
    for (k, spec) in table.iter().take(MAX_MONITORS).enumerate() {
        if !route_supervised(spec) {
            continue;
        }
        let w = spec.cell.route.load(Ordering::Relaxed);
        if w & ROUTE_PENDING == 0 {
            continue;
        }
        let waited_us =
            (now_us as u32).wrapping_sub(spec.cell.route_take_us.load(Ordering::Relaxed));
        if waited_us < spec.route_deadline_ms.saturating_mul(1_000) {
            continue;
        }
        spec.cell
            .route
            .store((w & !ROUTE_PENDING) | ROUTE_VIOLATED, Ordering::Relaxed);
        react(
            k,
            Violation {
                rule: "route-deadline-runtime",
                fqn: spec.fqn,
                measured: waited_us / 1_000,
                declared: spec.route_deadline_ms,
                level: "",
            },
            w & ROUTE_VIOLATED == 0,
        );
    }
}

/// phase-503 -- whether any row carries a supervised route deadline.
pub(crate) fn route_deadline_active(table: &[MonitorSpec]) -> bool {
    table.iter().any(route_supervised)
}

/// phase10-B3 -- whether any row carries a route contract.
pub(crate) fn route_active(table: &[MonitorSpec]) -> bool {
    table.iter().any(|m| m.route_max_latency_ms > 0)
}

/// phase10-B3 -- drop every waiting take and the report-once state (arming:
/// a take from start-up is not a route of RUN's).
pub(crate) fn route_reset(table: &[MonitorSpec]) {
    for spec in table.iter() {
        let w = spec.cell.route.load(Ordering::Relaxed);
        spec.cell
            .route
            .store(w & ROUTE_SLOT_MASK, Ordering::Relaxed);
    }
}

// GitHub #7749 -- the on-target half of a weakly-hard verdict: the analysis
// admits a callback whose misses stay within its contract's
// `miss: { max: m, in: K, max_consecutive: c }`; this counts them while the
// image runs. Containment is report only (the issue's recorded decision); no
// reaction is started.

/// The longest window, in jobs, a [`MissWindowSpec`] may state: the window is
/// one 64-bit word of job outcomes.
pub const MAX_MISS_WINDOW: u32 = 64;

/// How a [`MissWindowSpec`] finds its callback among the executor's
/// registrations. The first registration that matches binds the row; a second
/// match makes the binding ambiguous and the row is never judged, because
/// judging the wrong callback would report misses that are not the
/// contract's, or hide ones that are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissTrigger {
    /// A subscription created on this topic, EXACTLY as the node passes it to
    /// `create_subscription`.
    Topic(&'static str),
    /// A timer with this period, in µs.
    TimerPeriodUs(u64),
}

/// One weakly-hard callback's miss window: at most `m` misses in any `K`
/// consecutive jobs, and at most `c` misses in a row.
///
/// Each job the callback runs is judged MET or MISSED by comparing its
/// response (the one the deadline rule and the callback counters record) with
/// [`Self::deadline_us`], the callback's own deadline. That response is a
/// lower bound on the real one (see
/// [`CallbackCounters`](super::CallbackCounters)), and a job with no response
/// measured (no clock) counts as met, so a reported window is a real excess
/// and a quiet one proves nothing: the monitor can miss an excess, never
/// invent one.
#[derive(Debug, Clone, Copy)]
pub struct MissWindowSpec {
    /// The callback's ref, as the model names it; the reports' endpoint.
    pub callback: &'static str,
    /// The registration this row judges.
    pub trigger: MissTrigger,
    /// The deadline a job is judged against, µs, measured from its release.
    pub deadline_us: u32,
    /// `(m, K)`: at most `m` misses in any `K` consecutive jobs
    /// (`miss-window-runtime`). `K` is at most [`MAX_MISS_WINDOW`].
    pub in_window: Option<(u32, u32)>,
    /// `c`: at most this many consecutive misses (`miss-consecutive-runtime`).
    pub consecutive: Option<u32>,
    /// The row's window state.
    pub cell: &'static MissWindowCell,
}

/// A [`MissWindowSpec`] the executor cannot judge, refused by
/// [`super::Executor::set_miss_window_table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissWindowRefused {
    /// The row's [`MissWindowSpec::callback`].
    pub callback: &'static str,
    /// What is wrong with it.
    pub reason: &'static str,
}

impl core::fmt::Display for MissWindowRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "miss window of `{}` refused: {}",
            self.callback, self.reason
        )
    }
}

/// Whether the executor can judge `spec`: a deadline to judge against, at
/// least one rule, and a window of 1 to [`MAX_MISS_WINDOW`] jobs.
pub fn check_miss_window(spec: &MissWindowSpec) -> Result<(), MissWindowRefused> {
    let refuse = |reason| {
        Err(MissWindowRefused {
            callback: spec.callback,
            reason,
        })
    };
    if spec.deadline_us == 0 {
        return refuse("it states no deadline, so no job can be judged missed");
    }
    match spec.in_window {
        None if spec.consecutive.is_none() => {
            refuse("it states neither a window nor a consecutive bound")
        }
        Some((_, k)) if k == 0 || k > MAX_MISS_WINDOW => refuse("its window must be 1 to 64 jobs"),
        _ => Ok(()),
    }
}

/// The state of one [`MissWindowSpec`]. Written only by the spin thread that
/// judges the row's callback; atomics because the table is a shared `static`.
#[derive(Debug, Default)]
pub struct MissWindowCell {
    /// 0 = unbound, [`MISS_AMBIGUOUS`] = matched twice, else the slot + 1.
    binding: AtomicU32,
    /// The last jobs' outcomes, newest in bit 0, 1 = missed: low and high
    /// words of the 64-job window.
    window: [AtomicU32; 2],
    /// The current run of consecutive misses (saturating).
    run: AtomicU32,
    /// [`MISS_WINDOW_REPORTED`] | [`MISS_RUN_REPORTED`].
    reported: AtomicU32,
}

/// [`MissWindowCell::binding`]: a second registration matched the row.
const MISS_AMBIGUOUS: u32 = u32::MAX;
/// The window rule fired and the window has not come back within `m` since.
const MISS_WINDOW_REPORTED: u32 = 1;
/// The consecutive rule fired for the current run.
const MISS_RUN_REPORTED: u32 = 2;

/// Where a [`MissWindowSpec`] stands with the executor's registrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissBinding {
    /// No registration has matched it yet.
    Unbound,
    /// Judging the callback in this slot.
    Slot(usize),
    /// Two registrations matched it; it is never judged.
    Ambiguous,
}

impl MissWindowCell {
    pub const fn new() -> Self {
        Self {
            binding: AtomicU32::new(0),
            window: [AtomicU32::new(0), AtomicU32::new(0)],
            run: AtomicU32::new(0),
            reported: AtomicU32::new(0),
        }
    }

    /// Where the row stands with the executor's registrations.
    pub fn binding(&self) -> MissBinding {
        match self.binding.load(Ordering::Relaxed) {
            0 => MissBinding::Unbound,
            MISS_AMBIGUOUS => MissBinding::Ambiguous,
            s => MissBinding::Slot(s as usize - 1),
        }
    }

    /// Forget every job outcome and report.
    fn clear(&self) {
        for w in &self.window {
            w.store(0, Ordering::Relaxed);
        }
        self.run.store(0, Ordering::Relaxed);
        self.reported.store(0, Ordering::Relaxed);
    }

    /// Shift one job outcome into the window; returns the misses among the
    /// last `k` jobs and the current run of consecutive misses.
    fn push(&self, missed: bool, k: u32) -> (u32, u32) {
        let lo = self.window[0].load(Ordering::Relaxed);
        let hi = self.window[1].load(Ordering::Relaxed);
        let word = ((((hi as u64) << 32) | lo as u64) << 1) | missed as u64;
        let word = if k >= 64 {
            word
        } else {
            word & ((1u64 << k) - 1)
        };
        self.window[0].store(word as u32, Ordering::Relaxed);
        self.window[1].store((word >> 32) as u32, Ordering::Relaxed);
        let run = if missed {
            self.run.load(Ordering::Relaxed).saturating_add(1)
        } else {
            0
        };
        self.run.store(run, Ordering::Relaxed);
        (word.count_ones(), run)
    }
}

/// A new registration, as [`miss_window_bind`] matches it against
/// [`MissTrigger`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum MissRegistration<'a> {
    /// A subscription on this topic.
    Topic(&'a str),
    /// A timer with this period, µs.
    Timer(u64),
}

impl MissTrigger {
    fn matches(&self, r: MissRegistration<'_>) -> bool {
        match (*self, r) {
            (Self::Topic(t), MissRegistration::Topic(topic)) => t == topic,
            (Self::TimerPeriodUs(p), MissRegistration::Timer(period)) => p == period,
            _ => false,
        }
    }
}

/// Bind the slot a new registration took to every row it matches. Called once
/// per registration; the table is installed before any node exists.
pub(crate) fn miss_window_bind(table: &[MissWindowSpec], r: MissRegistration<'_>, slot: usize) {
    for spec in table {
        if !spec.trigger.matches(r) {
            continue;
        }
        let next = match spec.cell.binding.load(Ordering::Relaxed) {
            0 => slot as u32 + 1,
            _ => MISS_AMBIGUOUS,
        };
        spec.cell.binding.store(next, Ordering::Relaxed);
        spec.cell.clear();
    }
}

/// A released slot stops being any row's callback. An ambiguous row stays
/// ambiguous: which registration it meant is still unknown.
pub(crate) fn miss_window_unbind(table: &[MissWindowSpec], slot: usize) {
    for spec in table {
        if spec.cell.binding.load(Ordering::Relaxed) == slot as u32 + 1 {
            spec.cell.binding.store(0, Ordering::Relaxed);
            spec.cell.clear();
        }
    }
}

/// Forget every row's job outcomes (arming: a miss from start-up is not one of
/// the run's).
pub(crate) fn miss_window_reset(table: &[MissWindowSpec]) {
    for spec in table {
        spec.cell.clear();
    }
}

/// The rows no registration watches, with why: `(callback, reason)`. A row
/// whose callback never registered, or matched twice, judges nothing, and a
/// monitor that watches nothing must say so rather than read as quiet.
///
/// The route rule leaves an unbound row silent (`route_bind` binds, and an
/// unbound row is skipped by every check); this one is said once at arming
/// ([`log_unwatched_miss_windows`]), not reported as a violation, since no
/// job was judged.
pub(crate) fn miss_window_unwatched(
    table: &[MissWindowSpec],
) -> impl Iterator<Item = (&'static str, &'static str)> + '_ {
    table.iter().filter_map(|spec| {
        let why = match (spec.cell.binding(), spec.trigger) {
            (MissBinding::Slot(_), _) => return None,
            (MissBinding::Ambiguous, _) => "two registrations match",
            (MissBinding::Unbound, MissTrigger::TimerPeriodUs(_)) => {
                "no matching timer period registered"
            }
            (MissBinding::Unbound, MissTrigger::Topic(_)) => {
                "no matching subscription topic registered"
            }
        };
        Some((spec.callback, why))
    })
}

/// Log each row [`miss_window_unwatched`] names, once, when the monitors arm.
pub(crate) fn log_unwatched_miss_windows(table: &[MissWindowSpec]) {
    for (callback, why) in miss_window_unwatched(table) {
        nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract monitor: miss window for {} is not watched: {}",
            callback,
            why
        );
    }
}

/// One job of the callback in `slot` ended with `response_us` (`None` when no
/// response was measured, which counts as met). Every row bound to the slot
/// shifts the outcome into its window and reports:
///
/// - `miss-window-runtime` when the misses among its last `K` jobs first
///   exceed `m` (measured: those misses, declared: `m`), once until the window
///   is back within `m`;
/// - `miss-consecutive-runtime` when a run of misses first exceeds `c`
///   (measured: the run, declared: `c`), once per run.
///
/// Both are judged on the job that crosses the bound, so the report is never
/// later than that job.
pub(crate) fn miss_window_judge(
    table: &[MissWindowSpec],
    slot: usize,
    response_us: Option<u32>,
    mut report: impl FnMut(Violation),
) {
    for spec in table {
        if spec.cell.binding.load(Ordering::Relaxed) != slot as u32 + 1 {
            continue;
        }
        let missed = response_us.is_some_and(|r| r > spec.deadline_us);
        let k = spec.in_window.map_or(1, |(_, k)| k);
        let (in_window, run) = spec.cell.push(missed, k);
        let mut reported = spec.cell.reported.load(Ordering::Relaxed);
        if let Some((m, _)) = spec.in_window {
            if in_window <= m {
                reported &= !MISS_WINDOW_REPORTED;
            } else if reported & MISS_WINDOW_REPORTED == 0 {
                reported |= MISS_WINDOW_REPORTED;
                report(Violation {
                    rule: "miss-window-runtime",
                    fqn: spec.callback,
                    measured: in_window,
                    declared: m,
                    level: "",
                });
            }
        }
        if let Some(c) = spec.consecutive {
            if run <= c {
                reported &= !MISS_RUN_REPORTED;
            } else if reported & MISS_RUN_REPORTED == 0 {
                reported |= MISS_RUN_REPORTED;
                report(Violation {
                    rule: "miss-consecutive-runtime",
                    fqn: spec.callback,
                    measured: run,
                    declared: c,
                    level: "",
                });
            }
        }
        spec.cell.reported.store(reported, Ordering::Relaxed);
    }
}

/// Per-sub-row state: the outage clock and the report-once flags.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AgeState {
    /// `late-take-runtime` fired on the previous check (report once until a
    /// check sees no late take).
    pub(crate) violated_last_window: bool,
    /// phase-462 W2 -- the outage clock is running. A plain bool for
    /// the same reason [`MonitorState`]'s is: `now_us == 0` is a legitimate
    /// first sample.
    pub(crate) silence_opened: bool,
    /// Report-once-until-recovery, matching every other rule here.
    pub(crate) silence_reported: bool,
    /// The current interval is the FIRST one (from creation, or from the
    /// clock's opening, to the first on-time take): the row's
    /// `discovery_allowance_ms` is added to it.
    pub(crate) first_interval: bool,
    /// Monotonic MILLISECONDS of the last on-time take (or of the interval's
    /// start: the subscription's creation, else the first check).
    ///
    /// Milliseconds and `u32`, not the uss the clock hands out, because this
    /// array is INLINE in the `Executor` value (`[AgeState; MAX_AGE_MONITORS]`) and
    /// that value has a byte budget a knob-scaled table must not blow (issue
    /// 0961 / `storage.rs`'s `the_executor_value_does_not_scale_with_the_knobs`
    /// -- a `u64` here costs 8 rows x 16 B and fails it). The unit is the
    /// contract's own (`max_outage_ms`), the comparison is a wrapping delta, so
    /// the 49-day rollover is not a discontinuity, and an outage window is
    /// never shorter than a millisecond.
    pub(crate) last_take_ms: u32,
}

/// The outage watchdog (rlm contract-semantics 4.3 `sub.max_outage`, nano-ros
/// #6880; `silence-runtime`): a contracted subscription that has had NO
/// on-time take for longer than its window.
///
/// It needs no take to fire, and that is the point: an input that stops
/// entirely produces no message to judge, so a check made at take time stays
/// silent forever -- the omission `max_outage` exists to catch. The clock
/// starts when the subscription was created ([`SubMonitorCell::mark_created`]),
/// or at the first check when the cell noted no creation, and the first
/// interval gets `allowance_ms` on top. A late take (past `max_latency`)
/// counts as lost, so the take path does not count it in `took`.
///
/// `now_us` is the executor's monotonic clock, `None` on a build with no clock
/// at all. Then nothing is judged: a clock that never moves is a window that
/// never elapses, and guessing a window from spin counts would put a tolerance
/// nobody declared into a safety rule.
///
/// phase-462 W5b -- `window_ms` is [`silence_window`]'s: the outage bound, or
/// the contract's `deadline` when the row is armed for one and it is shorter.
fn check_silence(
    window_ms: u32,
    allowance_ms: u32,
    state: &mut AgeState,
    took: u32,
    now_us: u64,
    created_ms: Option<u32>,
) -> bool {
    let now_ms = (now_us / 1_000) as u32;
    if !state.silence_opened {
        state.silence_opened = true;
        state.first_interval = true;
        state.last_take_ms = created_ms.unwrap_or(now_ms);
    }
    if took > 0 {
        state.last_take_ms = now_ms;
        state.silence_reported = false;
        state.first_interval = false;
        return false;
    }
    let limit = if state.first_interval {
        window_ms.saturating_add(allowance_ms)
    } else {
        window_ms
    };
    // Judged in whole milliseconds, so a window that has run its full length
    // counts as breached: the clock's own granularity, never a tolerance.
    if now_ms.wrapping_sub(state.last_take_ms) < limit {
        return false;
    }
    if state.silence_reported {
        return false; // still in the outage -- already reported
    }
    state.silence_reported = true;
    true
}

/// phase-462 W5b -- the outage window and its evidence for one row:
/// `(window_ms, evidence)`, or `None` when the row judges no outage at all.
///
/// A `max_outage` row counts on-time takes; an armed deadline shortens the
/// window when it is the tighter bound. A row armed for a deadline ALONE
/// counts arrivals, since a deadline promises arrival and nothing about
/// stamps. Both counters are drained either way, so neither carries a stale
/// window into the next check.
fn silence_window(spec: &AgeMonitorSpec) -> Option<(u32, u32)> {
    let took = spec.cell.takes.swap(0, Ordering::Relaxed);
    let arrived = spec.cell.arrivals.swap(0, Ordering::Relaxed);
    let window = silence_window_ms(spec)?;
    Some((
        window,
        if spec.max_outage_ms == 0 {
            arrived
        } else {
            took
        },
    ))
}

/// The discovery allowance a row's first interval gets: only an outage row's
/// (a deadline is a promise about arrivals between samples, and starts at the
/// first one).
fn first_allowance_ms(spec: &AgeMonitorSpec) -> u32 {
    if spec.max_outage_ms == 0 {
        0
    } else {
        spec.discovery_allowance_ms
    }
}

/// Credit the outage evidence this pass's dispatch produced, at the end of
/// the pass (#6586). The check runs at the START of a pass, before
/// dispatch, so a take in pass k would otherwise be credited at pass k+1,
/// and with the stream stopped that is the park ending at the OLD window's
/// close: the window restarted there and a stopped stream was reported two
/// windows after its last take. Crediting here restarts the window within
/// one pass of the take. It only credits: a verdict stays the start-of-pass
/// check's, so the rule's order (check before dispatch) is unchanged.
pub(crate) fn credit_silence_evidence(
    table: &[AgeMonitorSpec],
    states: &mut [AgeState],
    now_us: u64,
) {
    let now_ms = (now_us / 1_000) as u32;
    for (spec, st) in table.iter().take(MAX_AGE_MONITORS).zip(states.iter_mut()) {
        // A window the check has not opened yet opens there.
        if !st.silence_opened {
            continue;
        }
        if let Some((_, took)) = silence_window(spec)
            && took > 0
        {
            st.last_take_ms = now_ms;
            st.silence_reported = false;
            st.first_interval = false;
        }
    }
}

/// The outage window of one row, ms, or `None` when the row judges no
/// outage: its `max_outage`, or the armed contract `deadline` when it is the
/// tighter one. Reads no counter, so the park can ask it as often as it
/// likes; [`silence_window`] (the judging side) reads the same window here.
///
/// Every `max_outage` row is judged, whether or not its subscriber states a
/// `fault_reaction`: the bound is a silence bound by definition, so a breach
/// is always a finding (rlm 4.3, register K16 as amended in v0.3.48). What a
/// breach STARTS is the hazard table's business, and only a reacting
/// subscriber is a hazard's detector there.
fn silence_window_ms(spec: &AgeMonitorSpec) -> Option<u32> {
    let armed = spec.deadline_ms > 0 && spec.cell.deadline_slot.load(Ordering::Relaxed) != 0;
    match (spec.max_outage_ms, armed) {
        (0, false) => None,
        (0, true) => Some(spec.deadline_ms),
        (outage, false) => Some(outage),
        (outage, true) => Some(outage.min(spec.deadline_ms)),
    }
}

/// Time from now to the earliest close of an open outage window, in
/// microseconds (0 when one is already due), or `None` when no row has a
/// window waiting to be judged. This is the executor's wake source for the
/// outage rule (#6586), the twin of [`route_next_due_us`]: without it a
/// silent input on an executor with no timer was judged only when something
/// else woke the loop, up to the entry's idle budget later.
///
/// It covers every sub row, an armed `deadline` and a `max_outage_ms` alike,
/// because both judge silence over [`silence_window_ms`]. A row whose window
/// has not opened yet (no check has run) opens on the next check, which the
/// first spin is; a row already reported waits for a take, which wakes the
/// loop by itself. A take since the last check makes this early, never late:
/// the check it causes re-arms the window.
pub(crate) fn silence_next_due_us(
    table: &[AgeMonitorSpec],
    states: &[AgeState],
    now_us: u64,
) -> Option<u64> {
    let now_ms = (now_us / 1_000) as u32;
    let mut best: Option<u64> = None;
    for (spec, st) in table.iter().take(MAX_AGE_MONITORS).zip(states) {
        if !st.silence_opened || st.silence_reported {
            continue;
        }
        let Some(window) = silence_window_ms(spec) else {
            continue;
        };
        let limit = if st.first_interval {
            window.saturating_add(first_allowance_ms(spec))
        } else {
            window
        };
        // The same wrapping delta `check_silence` judges by.
        let elapsed = now_ms.wrapping_sub(st.last_take_ms);
        let due_us = u64::from(limit.saturating_sub(elapsed)) * 1_000;
        best = Some(best.map_or(due_us, |b| b.min(due_us)));
    }
    best
}

/// phase-462 W4 / #6880 -- entering a mode: a row on which outage starts to
/// accrue (no window in the mode left, one in the mode entered) starts its
/// clock NOW, since nothing accrued while no path published the topic; a row
/// on which it stops accruing forgets its clock. Rows judged in both keep
/// theirs.
pub(crate) fn enter_mode_ages(
    old: &[AgeMonitorSpec],
    new: &[AgeMonitorSpec],
    states: &mut [AgeState],
    now_us: Option<u64>,
) {
    for (i, st) in states.iter_mut().enumerate().take(new.len()) {
        let before = old.get(i).is_some_and(|s| s.max_outage_ms != 0);
        let after = new[i].max_outage_ms != 0;
        match (before, after) {
            (false, true) => {
                *st = AgeState::default();
                if let Some(now_us) = now_us {
                    st.silence_opened = true;
                    st.last_take_ms = (now_us / 1_000) as u32;
                }
            }
            (true, false) => *st = AgeState::default(),
            _ => {}
        }
    }
}

/// One check of a sub row: the outage watchdog first, then the latency of
/// what was taken since the last check. They read ONE observation (what this
/// endpoint took since the last check), so a drain by one cannot hide the
/// other's evidence.
pub(crate) fn check_outage(
    spec: &AgeMonitorSpec,
    state: &mut AgeState,
    now_us: Option<u64>,
) -> Option<Violation> {
    if let Some((window_ms, took)) = silence_window(spec)
        && let Some(now_us) = now_us
        && check_silence(
            window_ms,
            first_allowance_ms(spec),
            state,
            took,
            now_us,
            spec.cell.creation_ms(),
        )
    {
        return Some(Violation {
            rule: "silence-runtime",
            fqn: spec.fqn,
            // On-time takes in the window, against the window the contract
            // declares.
            measured: 0,
            declared: window_ms,
            level: "",
        });
    }
    let max_ms = spec.cell.max_latency_ms.swap(0, Ordering::Relaxed);
    if spec.max_latency_ms == 0 {
        return None;
    }
    if max_ms > spec.max_latency_ms {
        if state.violated_last_window {
            return None;
        }
        state.violated_last_window = true;
        Some(Violation {
            rule: "late-take-runtime",
            fqn: spec.fqn,
            measured: max_ms,
            declared: spec.max_latency_ms,
            level: "",
        })
    } else {
        state.violated_last_window = false;
        None
    }
}

// ---------------------------------------------------------------------------
// phase-462 W3b -- the hazard observer.
// ---------------------------------------------------------------------------

/// One guard member: which monitor row's verdict says this topic has faulted.
///
/// The observer adds no detector of its own. A guard topic has faulted when
/// the row the image already bakes for it says so: an age row whose
/// `silence-runtime` lease is reported, or a rate row whose last window was
/// short (`min-rate-runtime`). Reading the rows' state rather than their
/// violations keeps the two in step by construction -- a hazard cannot be
/// detected by a rule that did not fire, nor stay detected after it recovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HazardMonitorRef {
    /// Row index into the executor's age table.
    Age(u16),
    /// Row index into the executor's rate/latency table.
    Rate(u16),
}

/// One fault a hazard covers: a topic, or a redundant set of topics.
#[derive(Debug, Clone, Copy)]
pub struct HazardMonitorSpec {
    /// `true`: the guard faults only when EVERY member has (a redundant
    /// set). `false`: when any member has.
    pub all_of: bool,
    /// The guard's members.
    pub members: &'static [HazardMonitorRef],
}

/// [`HazardSpec::sink`] when the hazard's reaction states no `safe_state`
/// publisher this image monitors: the observer reports detection and
/// recovery, and no reaction.
pub const NO_SINK: u16 = u16::MAX;

/// One hazard's observer state. Baked as a `static` beside the spec, the way
/// [`PubMonitorCell`] is, so the observer adds a slice to the `Executor`
/// value and nothing per hazard.
#[derive(Debug, Default)]
pub struct HazardCell {
    /// 0 clear, 1 detected, 2 detected and reacted.
    state: AtomicU32,
    /// Monotonic ms the fault began: the faulting age row's last take, or the
    /// tick that first saw a rate guard short.
    fault_ms: AtomicU32,
    /// The sink publisher's count when the fault was detected.
    sink_count: AtomicU32,
    /// Index into [`HazardSpec::rungs`] of the rung being judged.
    rung_active: AtomicU32,
    /// Monotonic ms the active rung became active: the detection tick (the
    /// fire), or the tick that saw the ladder fall to it.
    rung_armed_ms: AtomicU32,
    /// Monotonic ms the active rung's route clock started: its `starts_at`
    /// node's detection when this executor observes that node, else
    /// [`Self::rung_armed_ms`].
    rung_clock_ms: AtomicU32,
    /// The active rung's output publisher count when its clock started.
    rung_count: AtomicU32,
    /// [`RUNG_IDLE`], [`RUNG_ARMED`], [`RUNG_WATCHING`] or [`RUNG_JUDGED`].
    rung_state: AtomicU32,
}

impl HazardCell {
    /// A cleared cell, for a `static`.
    pub const fn new() -> Self {
        Self {
            state: AtomicU32::new(0),
            fault_ms: AtomicU32::new(0),
            sink_count: AtomicU32::new(0),
            rung_active: AtomicU32::new(0),
            rung_armed_ms: AtomicU32::new(0),
            rung_clock_ms: AtomicU32::new(0),
            rung_count: AtomicU32::new(0),
            rung_state: AtomicU32::new(RUNG_IDLE),
        }
    }
}

/// No rung route being watched.
const RUNG_IDLE: u32 = 0;
/// A rung is active; its route clock waits for its `starts_at` detection.
const RUNG_ARMED: u32 = 1;
/// The route clock runs; waiting for the rung's first output.
const RUNG_WATCHING: u32 = 2;
/// The active rung was judged (answered, or reported overdue).
const RUNG_JUDGED: u32 = 3;

/// [`RungSpec::mode`] for a rung that is not a contract mode (a reaction that
/// is a single path has one rung, named after the path).
pub const NO_MODE: u16 = u16::MAX;

/// [`RungSpec::role`] values, in rlm's `LevelRole` order (~~`RungRole`~~ before rlm v0.3.3).
pub const RUNG_ROLE_RUNG: u8 = 0;
/// A `window:` rung: lasts at least its window; the rung below takes over
/// when the window passes.
pub const RUNG_ROLE_WINDOW: u8 = 1;
/// The ladder's last rung.
pub const RUNG_ROLE_FLOOR: u8 = 2;

/// One rung of a hazard's ladder
/// (`contracts.hazards.<h>.rungs[]`, top first), lowered by the bake.
#[derive(Debug, Clone, Copy)]
pub struct RungSpec {
    /// The baked mode id the rung IS (the id `request_mode` takes), or
    /// [`NO_MODE`]. While the executor is in this mode, the ladder has fallen
    /// to this rung.
    pub mode: u16,
    /// Rate-table row of a publisher on one of the rung's `output` topics, or
    /// [`NO_SINK`] when this executor does not observe one.
    pub output_row: u16,
    /// The rung's ROUTE as play_launch's checker charged it (`route_ms`,
    /// rounded up): from its `starts_at` node's detection to the rung's first
    /// output, excluding the detection time, any window and the settle. 0 = no
    /// route, so the rung is tracked but not judged.
    pub route_ms: u32,
    /// [`RUNG_ROLE_RUNG`], [`RUNG_ROLE_WINDOW`] or [`RUNG_ROLE_FLOOR`].
    pub role: u8,
    /// The level's name as the model spells it (the mode key,
    /// `degradation_levels[].level`): what `hazard-level-runtime` reports in
    /// [`Violation::level`] when the ladder is on this rung.
    pub level: &'static str,
    /// The hazard's guard members that belong to the rung's `starts_at` node:
    /// the route clock starts when one of them reports faulted. Empty when
    /// this executor does not observe that node as a detector (a rung below a
    /// window starts at the window owner, which is not a guard), and then the
    /// clock starts when the rung becomes active.
    pub starts_at: &'static [HazardMonitorRef],
}

/// One contracted hazard (`contracts.hazards`), lowered by the bake.
#[derive(Debug, Clone, Copy)]
pub struct HazardSpec {
    /// The hazard's contract key (`<scope>/<name>`), the report key.
    pub key: &'static str,
    /// Declared `ftti_ms`; 0 = none declared.
    pub ftti_ms: u32,
    /// The reacting path's `safe_state.settle_ms`, added to the reaction
    /// time as play_launch adds it; 0 = none.
    pub settle_ms: u32,
    /// The faults the hazard covers; any one of them is the hazard.
    pub monitors: &'static [HazardMonitorSpec],
    /// Rate-table row of the `safe_state.emits` publisher, or [`NO_SINK`].
    pub sink: u16,
    /// The id the reaction hook receives when this hazard is
    /// DETECTED (the reacting path's, in the model's one reaction id space
    /// shared with supervised routes); 0 = no safe-state entry to start.
    pub reaction_id: u16,
    /// The hazard's ladder, top
    /// rung first. Empty: no rung route is monitored.
    pub rungs: &'static [RungSpec],
    /// The observer's state.
    pub cell: &'static HazardCell,
}

const HAZARD_CLEAR: u32 = 0;
const HAZARD_DETECTED: u32 = 1;
const HAZARD_REACTED: u32 = 2;

/// Whether `member` has faulted, and since when (ms) when the row knows.
fn member_fault(
    member: HazardMonitorRef,
    monitor_states: &[MonitorState],
    age_states: &[AgeState],
) -> Option<Option<u32>> {
    match member {
        HazardMonitorRef::Age(i) => {
            let s = age_states.get(i as usize)?;
            s.silence_reported.then_some(Some(s.last_take_ms))
        }
        HazardMonitorRef::Rate(i) => {
            let s = monitor_states.get(i as usize)?;
            s.violated_last_window.then_some(None)
        }
    }
}

/// Whether any guard of `spec` has faulted, and the earliest fault start the
/// faulting rows know.
fn hazard_fault(
    spec: &HazardSpec,
    monitor_states: &[MonitorState],
    age_states: &[AgeState],
) -> Option<Option<u32>> {
    let mut faulted = false;
    let mut since: Option<u32> = None;
    for g in spec.monitors {
        let mut seen = 0usize;
        let mut g_since: Option<u32> = None;
        for m in g.members {
            if let Some(at) = member_fault(*m, monitor_states, age_states) {
                seen += 1;
                if let Some(at) = at {
                    g_since = Some(g_since.map_or(at, |s: u32| s.min(at)));
                }
            }
        }
        let guard_faulted = if g.all_of {
            !g.members.is_empty() && seen == g.members.len()
        } else {
            seen > 0
        };
        if guard_faulted {
            faulted = true;
            if let Some(at) = g_since {
                since = Some(since.map_or(at, |s| s.min(at)));
            }
        }
    }
    faulted.then_some(since)
}

/// phase-462 W3b -- one tick of a hazard's observer, after the monitor rows
/// have run. Emits, in play_launch's vocabulary so one log reader serves both
/// sides of a bridge:
///
/// - `hazard-detected` when a guard first faults: measured is the ms since
///   the fault began, declared the FTTI;
/// - `hazard-reaction` when the `safe_state` publisher publishes after that:
///   measured is fault-to-reaction plus `settle_ms`, declared the FTTI;
/// - `hazard-recovered` when no guard is faulted any more: measured is the
///   ms the hazard lasted;
/// - `hazard-route-runtime` (play_launch phase 96 W4.2) when the ACTIVE
///   rung's ROUTE overran: measured is the ms from the rung's route clock
///   start to the first publish on its output, or, when none came, to the
///   tick that saw the route pass; declared is the rung's `route_ms`. A rung
///   that answers within its route reports nothing. Each rung that becomes
///   active is judged at most once;
/// - `hazard-level-runtime` (phase-560 W8, play_launch phase 102 M5 E7)
///   whenever a rung becomes active: at detection, right after
///   `hazard-detected`, and on every fall. measured is the level's 0-based
///   index in the ladder, declared the ladder's length, and
///   [`Violation::level`] the level's name -- the report play_launch's
///   observer makes as `mode-availability`, keyed here by the hazard. A
///   ladder that stays on one level reports it once.
///
/// Which rung is active comes from `mode`, the mode the executor judges by:
/// at detection it is the rung whose mode the executor is already in (the
/// ladder fell before this fault), else the top rung; while the hazard holds,
/// the executor entering a LOWER rung's mode is a fall, and that rung becomes
/// active. A rung's clock starts at its `starts_at` node's detection when this
/// executor observes that node among the guard's detectors, else when the
/// rung becomes active.
///
/// `fqn` is the hazard's key on all of them.
pub(crate) fn check_hazard(
    spec: &HazardSpec,
    monitor_table: &[MonitorSpec],
    monitor_states: &[MonitorState],
    age_states: &[AgeState],
    mode: u16,
    now_ms: u32,
    mut emit: impl FnMut(Violation),
) {
    let cell = spec.cell;
    let state = cell.state.load(Ordering::Relaxed);
    let sink_count = monitor_table
        .get(spec.sink as usize)
        .map(|m| m.cell.count.load(Ordering::Relaxed));
    let fault = hazard_fault(spec, monitor_states, age_states);
    let v = |rule, measured: u32| Violation {
        rule,
        fqn: spec.key,
        measured,
        declared: spec.ftti_ms,
        level: "",
    };
    match (state, fault) {
        (HAZARD_CLEAR, Some(since)) => {
            let at = since.unwrap_or(now_ms);
            cell.fault_ms.store(at, Ordering::Relaxed);
            cell.sink_count
                .store(sink_count.unwrap_or(0), Ordering::Relaxed);
            cell.state.store(HAZARD_DETECTED, Ordering::Relaxed);
            let active = spec
                .rungs
                .iter()
                .position(|r| r.mode != NO_MODE && r.mode == mode)
                .unwrap_or(0);
            emit(v("hazard-detected", now_ms.wrapping_sub(at)));
            arm_rung(spec, active, now_ms, &mut emit);
        }
        (HAZARD_DETECTED, Some(_)) => {
            if let Some(count) = sink_count
                && count != cell.sink_count.load(Ordering::Relaxed)
            {
                cell.state.store(HAZARD_REACTED, Ordering::Relaxed);
                let since = now_ms.wrapping_sub(cell.fault_ms.load(Ordering::Relaxed));
                emit(v("hazard-reaction", since.saturating_add(spec.settle_ms)));
            }
        }
        (HAZARD_DETECTED | HAZARD_REACTED, None) => {
            cell.state.store(HAZARD_CLEAR, Ordering::Relaxed);
            cell.rung_state.store(RUNG_IDLE, Ordering::Relaxed);
            let lasted = now_ms.wrapping_sub(cell.fault_ms.load(Ordering::Relaxed));
            emit(v("hazard-recovered", lasted));
        }
        _ => {}
    }
    if fault.is_some() {
        check_rung(
            spec,
            monitor_table,
            monitor_states,
            age_states,
            mode,
            now_ms,
            &mut emit,
        );
    }
}

/// Make rung `active` the one being judged, from `now_ms`, and report the
/// level the ladder is now on (`hazard-level-runtime`).
fn arm_rung(spec: &HazardSpec, active: usize, now_ms: u32, emit: &mut impl FnMut(Violation)) {
    let cell = spec.cell;
    let Some(rung) = spec.rungs.get(active) else {
        cell.rung_state.store(RUNG_IDLE, Ordering::Relaxed);
        return;
    };
    cell.rung_active.store(active as u32, Ordering::Relaxed);
    cell.rung_armed_ms.store(now_ms, Ordering::Relaxed);
    cell.rung_state.store(RUNG_ARMED, Ordering::Relaxed);
    emit(Violation {
        rule: "hazard-level-runtime",
        fqn: spec.key,
        measured: active as u32,
        declared: spec.rungs.len() as u32,
        level: rung.level,
    });
}

/// play_launch phase 96 W4.2 -- while the hazard holds: follow a fall to a
/// lower rung, start the active rung's route clock at its `starts_at`
/// detection, and judge the rung once, at its first output or when its route
/// passes with none.
fn check_rung(
    spec: &HazardSpec,
    monitor_table: &[MonitorSpec],
    monitor_states: &[MonitorState],
    age_states: &[AgeState],
    mode: u16,
    now_ms: u32,
    emit: &mut impl FnMut(Violation),
) {
    let cell = spec.cell;
    if cell.rung_state.load(Ordering::Relaxed) == RUNG_IDLE {
        return;
    }
    // A fall: the executor entered the mode of a rung below the active one.
    let active = cell.rung_active.load(Ordering::Relaxed) as usize;
    if let Some(lower) = spec
        .rungs
        .iter()
        .enumerate()
        .skip(active + 1)
        .find(|(_, r)| r.mode != NO_MODE && r.mode == mode)
        .map(|(i, _)| i)
    {
        arm_rung(spec, lower, now_ms, emit);
    }
    let active = cell.rung_active.load(Ordering::Relaxed) as usize;
    let Some(rung) = spec.rungs.get(active) else {
        return;
    };
    if rung.route_ms == 0 {
        return;
    }
    let Some(count) = monitor_table
        .get(rung.output_row as usize)
        .map(|m| m.cell.count.load(Ordering::Relaxed))
    else {
        return;
    };
    match cell.rung_state.load(Ordering::Relaxed) {
        RUNG_ARMED => {
            let started = rung.starts_at.is_empty()
                || rung
                    .starts_at
                    .iter()
                    .any(|m| member_fault(*m, monitor_states, age_states).is_some());
            if !started {
                return;
            }
            let clock = if rung.starts_at.is_empty() {
                cell.rung_armed_ms.load(Ordering::Relaxed)
            } else {
                now_ms
            };
            cell.rung_clock_ms.store(clock, Ordering::Relaxed);
            cell.rung_count.store(count, Ordering::Relaxed);
            cell.rung_state.store(RUNG_WATCHING, Ordering::Relaxed);
        }
        RUNG_WATCHING => {
            let elapsed = now_ms.wrapping_sub(cell.rung_clock_ms.load(Ordering::Relaxed));
            let answered = count != cell.rung_count.load(Ordering::Relaxed);
            if !answered && elapsed <= rung.route_ms {
                return;
            }
            cell.rung_state.store(RUNG_JUDGED, Ordering::Relaxed);
            if elapsed > rung.route_ms {
                emit(Violation {
                    rule: "hazard-route-runtime",
                    fqn: spec.key,
                    measured: elapsed,
                    declared: rung.route_ms,
                    level: "",
                });
            }
        }
        _ => {}
    }
}

// GitHub #6713 -- the response-time analysis states the contract-monitor
// check's suspension as none, on the strength of the code the check runs:
// the spin's `run_contract_monitors` and `check_route_deadlines`, and this
// module (the per-rule checks, and the violation ring they record into),
// which are atomic loads and stores and a push into a fixed ring. This keeps
// that claim true. Two things are outside it: the board's clock hook
// (`clock_us_fn`), whose never waiting is the board's premise, not our code's;
// and the application's reaction hook (`call_route_reaction`,
// `call_hazard_reaction`), whose run the analysis charges from its own WCET
// entry, with its stated wait (GitHub #6714, #6820 R6).
#[cfg(test)]
mod check_never_waits {
    extern crate std;
    use std::format;

    /// Calls that would make the check wait mid-run: a lock, a condition
    /// variable, a sleep, a socket, a blocking read, a yield.
    const WAITS: &[&str] = &[
        "Mutex",
        "RwLock",
        ".lock(",
        "Condvar",
        "condvar",
        "sleep",
        "socket",
        "recv(",
        "block_on",
        ".wait(",
        "yield_now",
        "nros_platform_",
    ];

    /// The reaction hook's calls: the application's code, charged elsewhere.
    const EXEMPT: &[&str] = &["call_route_reaction(", "call_hazard_reaction("];

    /// The first line of `code` that calls something in [`WAITS`], comments
    /// and the [`EXEMPT`] calls aside.
    fn first_wait(code: &str) -> Option<(usize, &'static str)> {
        code.lines().enumerate().find_map(|(n, line)| {
            let line = line.split("//").next().unwrap_or("");
            if EXEMPT.iter().any(|e| line.contains(e)) {
                return None;
            }
            WAITS
                .iter()
                .find(|w| line.contains(**w))
                .map(|w| (n + 1, *w))
        })
    }

    /// The body of `fn name(` in `src`, braces matched from its first `{`.
    fn body<'a>(src: &'a str, name: &str) -> &'a str {
        let at = src
            .find(&format!("fn {name}("))
            .unwrap_or_else(|| panic!("`fn {name}` moved: scan the code the check runs now"));
        let open = at + src[at..].find('{').expect("a body");
        let mut depth = 0usize;
        for (i, c) in src[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &src[open..=open + i];
                    }
                }
                _ => {}
            }
        }
        panic!("`fn {name}` has no closing brace")
    }

    #[test]
    fn the_monitor_check_takes_no_lock_and_never_waits() {
        let monitor = include_str!("monitor.rs");
        let monitor = &monitor[..monitor
            .find("// GitHub #6713 -- the response-time")
            .unwrap()];
        let spin = include_str!("spin.rs");
        let scanned = [
            ("monitor.rs", monitor),
            (
                "spin.rs: run_contract_monitors",
                body(spin, "run_contract_monitors"),
            ),
            (
                "spin.rs: check_route_deadlines",
                body(spin, "check_route_deadlines"),
            ),
        ];
        for (what, code) in scanned {
            if let Some((line, w)) = first_wait(code) {
                panic!(
                    "{what}, line {line} of the scanned code, calls `{w}`: the contract-monitor \
                     check would wait mid-run, and the analysis states that it never does \
                     (`check_response` in nros-orchestration-ir's rta)"
                );
            }
        }
    }

    /// The scan finds a planted lock, and lets the reaction hook's call pass.
    #[test]
    fn the_scan_catches_a_planted_lock() {
        let planted = "fn run_contract_monitors(&mut self) {\n    let g = self.m.lock();\n}\n";
        assert_eq!(
            first_wait(body(planted, "run_contract_monitors")),
            Some((2, ".lock("))
        );
        assert_eq!(
            first_wait("call_route_reaction(hook, t, r, &v, now); // sleep"),
            None
        );
    }
}

#[cfg(test)]
mod hazard_tests {
    use super::*;

    static PUB_CELL: PubMonitorCell = PubMonitorCell::new();
    static SUB_CELL: SubMonitorCell = SubMonitorCell::new();
    static SINK_CELL: PubMonitorCell = PubMonitorCell::new();

    static RATE_ROWS: [MonitorSpec; 2] = [
        MonitorSpec {
            topic: "/scan",
            fqn: "/sensor/scan",
            min_rate_hz_milli: 10_000,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &PUB_CELL,
        },
        MonitorSpec {
            topic: "/stop",
            fqn: "/handler/stop",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &SINK_CELL,
        },
    ];
    #[allow(dead_code)]
    static AGE_ROW: AgeMonitorSpec = AgeMonitorSpec {
        topic: "/scan",
        fqn: "/handler/scan",
        max_latency_ms: 0,
        max_outage_ms: 100,
        discovery_allowance_ms: 0,
        deadline_ms: 0,
        cell: &SUB_CELL,
    };

    fn run(
        spec: &HazardSpec,
        mon: &[MonitorState],
        age: &[AgeState],
        now: u32,
    ) -> std::vec::Vec<Violation> {
        let mut out = std::vec::Vec::new();
        check_hazard(spec, &RATE_ROWS, mon, age, 0, now, |v| out.push(v));
        out
    }

    /// detected -> reaction -> recovered, each once, on a silence guard, with
    /// times measured from the guard's last take.
    #[test]
    fn a_silence_guard_detects_reacts_and_recovers_once_each() {
        static CELL: HazardCell = HazardCell::new();
        static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Age(0)],
        }];
        let spec = HazardSpec {
            key: "demo.launch.xml/scan_lost",
            ftti_ms: 500,
            settle_ms: 30,
            monitors: &MONITORS,
            sink: 1,
            reaction_id: 0,
            rungs: &[],
            cell: &CELL,
        };
        let mon = [MonitorState::default(); 2];
        let mut age = [AgeState::default(); 1];
        assert!(run(&spec, &mon, &age, 1_000).is_empty(), "clear: nothing");

        age[0].silence_reported = true;
        age[0].last_take_ms = 900;
        let v = run(&spec, &mon, &age, 1_000);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].rule, v[0].fqn), ("hazard-detected", spec.key));
        assert_eq!((v[0].measured, v[0].declared), (100, 500));
        assert!(run(&spec, &mon, &age, 1_010).is_empty(), "detected once");

        SINK_CELL.count.fetch_add(1, Ordering::Relaxed);
        let v = run(&spec, &mon, &age, 1_050);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].rule, "hazard-reaction");
        assert_eq!(v[0].measured, 150 + 30, "fault-to-reaction plus settle");
        SINK_CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(run(&spec, &mon, &age, 1_060).is_empty(), "reacted once");

        age[0].silence_reported = false;
        let v = run(&spec, &mon, &age, 1_200);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].rule, v[0].measured), ("hazard-recovered", 300));
        assert!(run(&spec, &mon, &age, 1_210).is_empty(), "recovered once");
    }

    /// A redundant set faults only when every member has.
    #[test]
    fn an_all_of_guard_waits_for_every_member() {
        static CELL: HazardCell = HazardCell::new();
        static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: true,
            members: &[HazardMonitorRef::Age(0), HazardMonitorRef::Rate(0)],
        }];
        let spec = HazardSpec {
            key: "demo.launch.xml/both_lost",
            ftti_ms: 0,
            settle_ms: 0,
            monitors: &MONITORS,
            sink: NO_SINK,
            reaction_id: 0,
            rungs: &[],
            cell: &CELL,
        };
        let mut mon = [MonitorState::default(); 2];
        let mut age = [AgeState::default(); 1];
        age[0].silence_reported = true;
        assert!(
            run(&spec, &mon, &age, 10).is_empty(),
            "one of two: no hazard"
        );
        mon[0].violated_last_window = true;
        let v = run(&spec, &mon, &age, 20);
        assert_eq!(v[0].rule, "hazard-detected");
        assert_eq!(v[0].declared, 0, "no FTTI declared");
    }

    /// phase-462 W4 -- the text `mode_variants::render_mode_tables_rs` emits
    /// after the base tables for a one-row model with one mode (its
    /// `the_variant_tables_render_over_the_base_cells` fixture), verbatim but
    /// for the crate root, so the generated shape compiles against the real
    /// types. phase-462 W4c -- with the deadline rows and switch budget of its
    /// `the_variant_tables_render_deadlines_and_the_switch_budget` fixture.
    #[allow(dead_code, non_upper_case_globals)]
    mod rendered_modes {
        use crate::executor::monitor::{AgeMonitorSpec, MonitorSpec, PubMonitorCell};

        static NROS_MONITOR_CELL_0: PubMonitorCell = PubMonitorCell::new();
        pub static NROS_MONITORS: &[MonitorSpec] = &[MonitorSpec {
            topic: "/cmd",
            fqn: "/talker/cmd",
            min_rate_hz_milli: 10000u32,
            min_rate_tolerance_us: None,
            max_latency_ms: 20u32,
            route_trigger: "",
            route_max_latency_ms: 0u32,
            route_deadline_ms: 0u32,
            reaction_id: 0u16,
            mechanism: 0u8,
            cell: &NROS_MONITOR_CELL_0,
        }];
        pub static NROS_AGE_MONITORS: &[AgeMonitorSpec] = &[];

        // phase-462 W4 -- the contract's modes: the base rows, the base cells, the
        // mode's numbers.
        pub static NROS_MODE_MONITORS_1: &[MonitorSpec] = &[MonitorSpec {
            topic: "/cmd",
            fqn: "/talker/cmd",
            min_rate_hz_milli: 5000u32,
            min_rate_tolerance_us: None,
            max_latency_ms: 20u32,
            route_trigger: "",
            route_max_latency_ms: 0u32,
            route_deadline_ms: 0u32,
            reaction_id: 0u16,
            mechanism: 0u8,
            cell: &NROS_MONITOR_CELL_0,
        }];
        pub static NROS_MODE_AGE_MONITORS_1: &[AgeMonitorSpec] = &[];
        pub static NROS_MODE_DEADLINES_0: &[crate::executor::monitor::ModeDeadline] =
            &[crate::executor::monitor::ModeDeadline {
                sc: 0u8,
                deadline_us: 5000u32,
            }];
        pub static NROS_MODE_DEADLINES_1: &[crate::executor::monitor::ModeDeadline] =
            &[crate::executor::monitor::ModeDeadline {
                sc: 0u8,
                deadline_us: 2000u32,
            }];
        pub static NROS_MODE_TABLES: &[crate::executor::monitor::ModeTables] = &[
            crate::executor::monitor::ModeTables {
                monitors: NROS_MONITORS,
                ages: NROS_AGE_MONITORS,
                deadlines: NROS_MODE_DEADLINES_0,
                switch_budget_ms: 0u32,
                reaction: "",
            },
            crate::executor::monitor::ModeTables {
                monitors: NROS_MODE_MONITORS_1,
                ages: NROS_MODE_AGE_MONITORS_1,
                deadlines: NROS_MODE_DEADLINES_1,
                switch_budget_ms: 50u32,
                reaction: "//enter_safe",
            },
        ];

        /// Install the mode variants AFTER `nros_install_monitors`; then
        /// `request_mode(id)` switches this executor at its next spin.
        pub fn nros_install_mode_tables(
            executor: &mut crate::executor::Executor<'_>,
        ) -> ::core::result::Result<(), crate::executor::monitor::ModeTablesMismatch> {
            executor.set_mode_tables(NROS_MODE_TABLES)
        }
    }

    /// The text `contract_monitors::render_monitor_rs_full` emits for the
    /// W3a/W3b fixture (one sensor, one handler, one hazard), verbatim but for
    /// the crate root. It is here so the GENERATED shape is compiled against
    /// the real types: a renderer change that stops compiling has to change
    /// this copy too, in plain sight.
    #[allow(dead_code, non_upper_case_globals)]
    mod rendered {
        use crate::executor::monitor::{
            AgeMonitorSpec, MonitorSpec, PubMonitorCell, SubMonitorCell,
        };

        static NROS_MONITOR_CELL_0: PubMonitorCell = PubMonitorCell::new();
        static NROS_MONITOR_CELL_1: PubMonitorCell = PubMonitorCell::new();
        static NROS_AGE_CELL_0: SubMonitorCell = SubMonitorCell::new();

        pub static NROS_MONITORS: &[MonitorSpec] = &[
            MonitorSpec {
                topic: "/stop",
                fqn: "/handler/stop",
                min_rate_hz_milli: 0u32,
                min_rate_tolerance_us: None,
                max_latency_ms: 20u32,
                route_trigger: "/scan",
                route_max_latency_ms: 20u32,
                route_deadline_ms: 0u32,
                reaction_id: 0u16,
                mechanism: 0u8,
                cell: &NROS_MONITOR_CELL_0,
            },
            MonitorSpec {
                topic: "/scan",
                fqn: "/sensor/scan",
                min_rate_hz_milli: 10000u32,
                min_rate_tolerance_us: None,
                max_latency_ms: 0u32,
                route_trigger: "",
                route_max_latency_ms: 0u32,
                route_deadline_ms: 0u32,
                reaction_id: 0u16,
                mechanism: 0u8,
                cell: &NROS_MONITOR_CELL_1,
            },
        ];

        pub static NROS_AGE_MONITORS: &[AgeMonitorSpec] = &[AgeMonitorSpec {
            topic: "/scan",
            fqn: "/handler/scan",
            max_latency_ms: 0,
            max_outage_ms: 100,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &NROS_AGE_CELL_0,
        }];

        use crate::executor::monitor::{
            HazardCell, HazardMonitorRef, HazardMonitorSpec, HazardSpec,
        };

        static NROS_HAZARD_CELL_0: HazardCell = HazardCell::new();
        const NROS_HAZARD_MONITORS_0: &[HazardMonitorSpec] = &[HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Age(0u16), HazardMonitorRef::Rate(1u16)],
        }];

        pub static NROS_HAZARDS: &[HazardSpec] = &[HazardSpec {
            key: "demo.launch.xml/scan_lost",
            ftti_ms: 0u32,
            settle_ms: 30u32,
            monitors: NROS_HAZARD_MONITORS_0,
            sink: 0u16,
            reaction_id: 1u16,
            rungs: &[crate::executor::monitor::RungSpec {
                mode: crate::executor::monitor::NO_MODE,
                output_row: 0u16,
                route_ms: 25u32,
                role: 2u8,
                level: "stop",
                starts_at: &[HazardMonitorRef::Age(0u16)],
            }],
            cell: &NROS_HAZARD_CELL_0,
        }];
    }

    /// The rendered tables drive the observer: the age row's silence is the
    /// hazard, and the sink row the renderer chose is the one it watches.
    #[test]
    fn the_rendered_include_drives_the_observer() {
        let spec = &rendered::NROS_HAZARDS[0];
        let mon = [MonitorState::default(); 2];
        let mut age = [AgeState::default(); 1];
        age[0].silence_reported = true;
        age[0].last_take_ms = 40;
        let mut out = std::vec::Vec::new();
        check_hazard(spec, rendered::NROS_MONITORS, &mon, &age, 0, 100, |v| {
            out.push(v)
        });
        assert_eq!((out[0].rule, out[0].measured), ("hazard-detected", 60));
        assert_eq!(
            rendered::NROS_MONITORS[spec.sink as usize].fqn,
            "/handler/stop"
        );
    }

    /// play_launch phase 96 W4.2 -- a rung's route runs from the detection
    /// tick (the fire), not from the fault: a rung that answers within
    /// `route_ms` reports nothing, one that answers late reports the elapsed
    /// time, one that never answers is reported once when its route passes,
    /// and each detection is judged once.
    #[test]
    fn a_rung_route_is_judged_from_the_fire_once_per_detection() {
        static CELL: HazardCell = HazardCell::new();
        static RUNG_CELL: PubMonitorCell = PubMonitorCell::new();
        static ROWS: [MonitorSpec; 1] = [MonitorSpec {
            topic: "/brake",
            fqn: "/handler/brake",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &RUNG_CELL,
        }];
        static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Age(0)],
        }];
        let spec = HazardSpec {
            key: "demo.launch.xml/scan_lost",
            ftti_ms: 500,
            settle_ms: 0,
            monitors: &MONITORS,
            sink: NO_SINK,
            reaction_id: 0,
            rungs: &[RungSpec {
                mode: NO_MODE,
                output_row: 0,
                route_ms: 20,
                role: RUNG_ROLE_FLOOR,
                level: "brake",
                starts_at: &[],
            }],
            cell: &CELL,
        };
        let mon = [MonitorState::default(); 1];
        let mut age = [AgeState::default(); 1];
        let tick = |age: &[AgeState], now: u32| {
            let mut out = std::vec::Vec::new();
            check_hazard(&spec, &ROWS, &mon, age, 0, now, |v| out.push(v));
            out
        };
        let routes = |v: &[Violation]| -> std::vec::Vec<(u32, u32)> {
            v.iter()
                .filter(|v| v.rule == "hazard-route-runtime")
                .map(|v| (v.measured, v.declared))
                .collect()
        };
        let detect = |age: &mut [AgeState], now: u32| {
            age[0].silence_reported = true;
            age[0].last_take_ms = now - 150; // the fault began long before
            let v = tick(age, now);
            assert_eq!(v[0].rule, "hazard-detected");
            assert!(routes(&v).is_empty(), "nothing is judged at the fire");
        };
        let recover = |age: &mut [AgeState], now: u32| {
            age[0].silence_reported = false;
            let v = tick(age, now);
            assert_eq!(v[0].rule, "hazard-recovered");
        };

        // Within: a publish 15 ms after the fire, route 20 ms.
        detect(&mut age, 1_000);
        assert!(routes(&tick(&age, 1_010)).is_empty(), "still within");
        RUNG_CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(routes(&tick(&age, 1_015)).is_empty(), "answered in time");
        RUNG_CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(routes(&tick(&age, 1_100)).is_empty(), "judged once");
        recover(&mut age, 1_200);

        // Late: the first publish is seen at the tick 30 ms after the fire,
        // and 30 > 20. (The monitor has tick resolution, like
        // `hazard-reaction`.)
        detect(&mut age, 2_000);
        RUNG_CELL.count.fetch_add(1, Ordering::Relaxed);
        let v = tick(&age, 2_030);
        assert_eq!(routes(&v), [(30, 20)], "late: measured from the fire");
        RUNG_CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(routes(&tick(&age, 2_040)).is_empty(), "judged once");
        recover(&mut age, 2_100);

        // Never: no publish; reported at the first tick past the route.
        detect(&mut age, 3_000);
        assert!(routes(&tick(&age, 3_020)).is_empty(), "20 is not past 20");
        assert_eq!(routes(&tick(&age, 3_021)), [(21, 20)], "overdue");
        assert!(routes(&tick(&age, 3_500)).is_empty(), "reported once");
        RUNG_CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(
            routes(&tick(&age, 3_510)).is_empty(),
            "a late answer after the overdue report is not a second verdict"
        );
        recover(&mut age, 3_600);

        // A recovery before the rung answers ends the watch silently.
        detect(&mut age, 4_000);
        recover(&mut age, 4_005);
        assert!(
            routes(&tick(&age, 4_100)).is_empty(),
            "nothing after recovery"
        );
    }

    /// A rung with no route (`route_ms` 0) never reports one, whatever
    /// `output_row` names: row 0 is a real row.
    #[test]
    fn no_route_no_route_verdict() {
        static CELL: HazardCell = HazardCell::new();
        static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Rate(0)],
        }];
        let spec = HazardSpec {
            key: "k",
            ftti_ms: 100,
            settle_ms: 0,
            monitors: &MONITORS,
            sink: NO_SINK,
            reaction_id: 0,
            rungs: &[RungSpec {
                mode: NO_MODE,
                output_row: 0,
                route_ms: 0,
                role: RUNG_ROLE_FLOOR,
                level: "k",
                starts_at: &[],
            }],
            cell: &CELL,
        };
        let mut mon = [MonitorState::default(); 2];
        mon[0].violated_last_window = true;
        assert_eq!(run(&spec, &mon, &[], 50)[0].rule, "hazard-detected");
        assert!(run(&spec, &mon, &[], 5_000).is_empty());
    }

    /// A three-rung ladder -- a `window:` rung (mode 1), a rung (mode 2) and
    /// the floor (mode 3) -- each on its own output row, with distinct routes
    /// so a verdict names the rung it judged.
    ///
    /// Each test builds its OWN output cells and hazard cell: `cargo test`
    /// runs tests on parallel threads, and one shared `static` row let a
    /// `publish(0)` in one test answer the top rung in another, which then
    /// reported no route violation (seen as an intermittent failure of
    /// `a_fault_at_the_top_is_judged_against_the_top_rung`).
    mod ladder {
        use super::*;

        const fn row(topic: &'static str, cell: &'static PubMonitorCell) -> MonitorSpec {
            MonitorSpec {
                topic,
                fqn: topic,
                min_rate_hz_milli: 0,
                min_rate_tolerance_us: None,
                max_latency_ms: 0,
                route_trigger: "",
                route_max_latency_ms: 0,
                route_deadline_ms: 0,
                reaction_id: 0,
                mechanism: 0,
                cell,
            }
        }
        pub static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Age(0), HazardMonitorRef::Age(1)],
        }];
        /// The top rung starts at the detector the guard's age row 0 belongs
        /// to; the two below start at the window owner, which is not a guard
        /// detector here, so their clocks start when the ladder falls.
        pub static RUNGS: [RungSpec; 3] = [
            RungSpec {
                mode: 1,
                output_row: 0,
                route_ms: 10,
                role: RUNG_ROLE_WINDOW,
                level: "slow",
                starts_at: &[HazardMonitorRef::Age(0)],
            },
            RungSpec {
                mode: 2,
                output_row: 1,
                route_ms: 20,
                role: RUNG_ROLE_RUNG,
                level: "stop",
                starts_at: &[],
            },
            RungSpec {
                mode: 3,
                output_row: 2,
                route_ms: 30,
                role: RUNG_ROLE_FLOOR,
                level: "estop",
                starts_at: &[],
            },
        ];
        fn spec(cell: &'static HazardCell) -> HazardSpec {
            HazardSpec {
                key: "demo.launch.xml/scan_lost",
                ftti_ms: 0,
                settle_ms: 0,
                monitors: &MONITORS,
                sink: NO_SINK,
                reaction_id: 0,
                rungs: &RUNGS,
                cell,
            }
        }
        /// One test's ladder: its own output rows and hazard cell, leaked so
        /// they are `'static` like the generated tables they stand in for.
        pub struct Ladder {
            out: &'static [PubMonitorCell; 3],
            rows: &'static [MonitorSpec; 3],
            spec: HazardSpec,
        }
        impl Ladder {
            pub fn new() -> Self {
                let out: &'static [PubMonitorCell; 3] =
                    std::boxed::Box::leak(std::boxed::Box::new([
                        PubMonitorCell::new(),
                        PubMonitorCell::new(),
                        PubMonitorCell::new(),
                    ]));
                let rows: &'static [MonitorSpec; 3] =
                    std::boxed::Box::leak(std::boxed::Box::new([
                        row("/slow", &out[0]),
                        row("/stop", &out[1]),
                        row("/estop", &out[2]),
                    ]));
                let cell: &'static HazardCell =
                    std::boxed::Box::leak(std::boxed::Box::new(HazardCell::new()));
                Ladder {
                    out,
                    rows,
                    spec: spec(cell),
                }
            }
            pub fn tick(&self, age: &[AgeState], mode: u16, now: u32) -> std::vec::Vec<(u32, u32)> {
                self.verdicts(age, mode, now)
                    .iter()
                    .filter(|v| v.rule == "hazard-route-runtime")
                    .map(|v| (v.measured, v.declared))
                    .collect()
            }
            /// Every verdict of one tick, in emission order.
            pub fn verdicts(
                &self,
                age: &[AgeState],
                mode: u16,
                now: u32,
            ) -> std::vec::Vec<Violation> {
                let mon = [MonitorState::default(); 3];
                let mut out = std::vec::Vec::new();
                check_hazard(&self.spec, self.rows, &mon, age, mode, now, |v| out.push(v));
                out
            }
            /// The `hazard-level-runtime` reports of one tick,
            /// as `(level, index, ladder length)`.
            pub fn levels(
                &self,
                age: &[AgeState],
                mode: u16,
                now: u32,
            ) -> std::vec::Vec<(&'static str, u32, u32)> {
                self.verdicts(age, mode, now)
                    .iter()
                    .filter(|v| v.rule == "hazard-level-runtime")
                    .map(|v| (v.level, v.measured, v.declared))
                    .collect()
            }
            pub fn publish(&self, i: usize) {
                self.out[i].count.fetch_add(1, Ordering::Relaxed);
            }
        }
        pub fn faulted(silent: [bool; 2]) -> [AgeState; 2] {
            let mut age = [AgeState::default(); 2];
            for (a, s) in age.iter_mut().zip(silent) {
                a.silence_reported = s;
            }
            age
        }
    }

    /// phase-560 W8 -- a detection in the base mode reports the TOP level,
    /// index 0 of 3, right after `hazard-detected`, keyed by the hazard.
    #[test]
    fn a_detection_reports_the_top_level() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        let v = rig.verdicts(&age, 0, 1_000);
        let rules: std::vec::Vec<&str> = v.iter().map(|v| v.rule).collect();
        assert_eq!(rules, ["hazard-detected", "hazard-level-runtime"]);
        assert_eq!(v[1].fqn, "demo.launch.xml/scan_lost");
        assert_eq!((v[1].level, v[1].measured, v[1].declared), ("slow", 0, 3));
        assert!(v[0].level.is_empty(), "only the level report names a level");
    }

    /// phase-560 W8 -- a detection while the executor is already in a lower
    /// rung's mode reports THAT level, not the top.
    #[test]
    fn a_detection_after_a_fall_reports_the_level_the_ladder_is_on() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert_eq!(rig.levels(&age, 2, 2_000), [("stop", 1, 3)]);
    }

    /// phase-560 W8 -- a fall reports the lower level, once; a tick on the
    /// same level, a rise, and a mode that is no rung report nothing.
    #[test]
    fn a_fall_reports_the_lower_level_once() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert_eq!(rig.levels(&age, 0, 1_000), [("slow", 0, 3)]);
        assert!(rig.levels(&age, 0, 1_010).is_empty(), "level unchanged");
        assert!(rig.levels(&age, 1, 1_020).is_empty(), "still the top level");
        assert_eq!(rig.levels(&age, 2, 1_500), [("stop", 1, 3)], "the fall");
        assert!(rig.levels(&age, 2, 1_510).is_empty(), "level unchanged");
        assert!(rig.levels(&age, 1, 1_520).is_empty(), "a rise is no fall");
        assert_eq!(rig.levels(&age, 3, 1_600), [("estop", 2, 3)], "the floor");
        assert!(rig.levels(&age, 3, 1_700).is_empty(), "level unchanged");
        // A recovery and a fresh detection report the level again.
        rig.verdicts(&ladder::faulted([false, false]), 0, 1_800);
        assert_eq!(rig.levels(&age, 0, 1_900), [("slow", 0, 3)]);
    }

    /// A fault in the base mode is judged against the TOP rung: its output
    /// and its route, from its `starts_at` detection.
    #[test]
    fn a_fault_at_the_top_is_judged_against_the_top_rung() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert!(rig.tick(&age, 0, 1_000).is_empty());
        // The floor publishing is not the top rung answering.
        rig.publish(2);
        assert!(rig.tick(&age, 0, 1_005).is_empty());
        assert_eq!(rig.tick(&age, 0, 1_011), [(11, 10)], "top route 10");
    }

    /// A fault arriving after the ladder has fallen -- the executor is already
    /// in the rung's mode -- is judged against THAT rung.
    #[test]
    fn a_fault_after_a_fall_is_judged_against_the_lower_rung() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert!(rig.tick(&age, 2, 2_000).is_empty());
        // Only the active rung's output answers it.
        rig.publish(0);
        assert!(rig.tick(&age, 2, 2_015).is_empty(), "within 20");
        assert_eq!(rig.tick(&age, 2, 2_021), [(21, 20)], "rung route 20");
        // And it answered within its route on a second fault.
        let clear = ladder::faulted([false, false]);
        rig.tick(&clear, 2, 2_100);
        assert!(rig.tick(&age, 2, 3_000).is_empty());
        rig.publish(1);
        assert!(rig.tick(&age, 2, 3_019).is_empty(), "answered at 19");
        assert!(rig.tick(&age, 2, 3_500).is_empty(), "judged once");
    }

    /// The window rung answers, its window passes and the ladder falls to the
    /// rung below: that rung's clock starts at the FALL (its `starts_at` is
    /// the window owner, not a detector here), and it is judged on its own
    /// output and route.
    #[test]
    fn a_fall_from_the_window_rung_starts_the_rung_below_at_the_fall() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert!(rig.tick(&age, 0, 1_000).is_empty());
        rig.publish(0);
        assert!(rig.tick(&age, 1, 1_004).is_empty(), "window rung in time");
        // The window passes; the executor enters the rung below at 1_500.
        assert!(rig.tick(&age, 2, 1_500).is_empty(), "nothing at the fall");
        assert_eq!(
            rig.tick(&age, 2, 1_521),
            [(21, 20)],
            "measured from the fall, not the fire"
        );
    }

    /// The floor: a fall straight to it starts its clock, and a floor that
    /// never publishes is reported once when its route passes. A rise back up
    /// the ladder is not a fall.
    #[test]
    fn a_fall_to_the_floor_is_judged_against_the_floor() {
        let rig = ladder::Ladder::new();
        let age = ladder::faulted([true, false]);
        assert!(rig.tick(&age, 0, 1_000).is_empty());
        assert_eq!(rig.tick(&age, 0, 1_011), [(11, 10)], "top overdue");
        assert!(rig.tick(&age, 3, 1_100).is_empty(), "fall to the floor");
        assert!(rig.tick(&age, 1, 1_110).is_empty(), "not a fall");
        assert!(rig.tick(&age, 3, 1_130).is_empty(), "30 is not past 30");
        assert_eq!(rig.tick(&age, 3, 1_131), [(31, 30)], "floor route 30");
        assert!(rig.tick(&age, 3, 1_500).is_empty(), "reported once");
    }

    /// The top rung's clock starts at ITS `starts_at` detector, not at the
    /// first guard member to fault: here member 1 detects first and member 0
    /// (the top rung's `starts_at`) only later.
    #[test]
    fn the_route_clock_starts_at_the_starts_at_detection() {
        let rig = ladder::Ladder::new();
        assert!(
            rig.tick(&ladder::faulted([false, true]), 0, 1_000)
                .is_empty()
        );
        let both = ladder::faulted([true, true]);
        assert!(
            rig.tick(&both, 0, 1_050).is_empty(),
            "50 ms after the fire, but the clock starts now"
        );
        assert!(rig.tick(&both, 0, 1_060).is_empty(), "10 is not past 10");
        assert_eq!(rig.tick(&both, 0, 1_061), [(11, 10)]);
    }

    /// With no sink the observer never claims a reaction it cannot see.
    #[test]
    fn no_sink_no_reaction() {
        static CELL: HazardCell = HazardCell::new();
        static MONITORS: [HazardMonitorSpec; 1] = [HazardMonitorSpec {
            all_of: false,
            members: &[HazardMonitorRef::Rate(0)],
        }];
        let spec = HazardSpec {
            key: "k",
            ftti_ms: 100,
            settle_ms: 0,
            monitors: &MONITORS,
            sink: NO_SINK,
            reaction_id: 0,
            rungs: &[],
            cell: &CELL,
        };
        let mut mon = [MonitorState::default(); 2];
        mon[0].violated_last_window = true;
        let v = run(&spec, &mon, &[], 50);
        assert_eq!((v[0].rule, v[0].measured), ("hazard-detected", 0));
        PUB_CELL.count.fetch_add(5, Ordering::Relaxed);
        assert!(run(&spec, &mon, &[], 60).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CELL: PubMonitorCell = PubMonitorCell::new();

    /// phase-496 W1 -- the Autoware Safety Island's shape: 14 rate rows and
    /// no age rows fit an executor sized 14/0, and a 15th rate row is refused
    /// with the knob to raise NAMED, not truncated.
    #[test]
    fn a_table_past_the_knob_is_refused_and_names_it() {
        assert_eq!(check_capacity_against(14, 0, 14, 0), Ok(()));
        let full = check_capacity_against(15, 0, 14, 0).expect_err("15 > 14 must refuse");
        assert_eq!(full.knob, "NROS_EXECUTOR_MAX_MONITORS");
        assert_eq!((full.rows, full.capacity), (15, 14));
        let said = std::format!("{full}");
        assert!(
            said.contains("raise NROS_EXECUTOR_MAX_MONITORS"),
            "the refusal must name the knob: {said}"
        );
        let age = check_capacity_against(0, 1, 14, 0).expect_err("an age row past 0 must refuse");
        assert_eq!(age.knob, "NROS_EXECUTOR_MAX_AGE_MONITORS");
        // The two tables are separate knobs: a full age table does not borrow
        // from the rate one.
        assert!(check_capacity_against(3, 9, 14, 8).is_err());
    }

    /// The generated consts ARE the public ones, so the installers and the
    /// spin loop read one number.
    #[test]
    fn the_public_bounds_are_the_generated_config() {
        assert_eq!(MAX_MONITORS, crate::config::MAX_MONITORS);
        assert_eq!(MAX_AGE_MONITORS, crate::config::MAX_AGE_MONITORS);
        assert_eq!(check_table_capacity(MAX_MONITORS, MAX_AGE_MONITORS), Ok(()));
        assert!(check_table_capacity(MAX_MONITORS + 1, 0).is_err());
    }

    fn spec(min_milli: u32) -> MonitorSpec {
        MonitorSpec {
            topic: "/chatter",
            fqn: "/demo/talker/chatter",
            min_rate_hz_milli: min_milli,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &CELL,
        }
    }

    /// A 10 Hz row with a 5 ms jitter fact: the bound is 105 ms.
    fn gap_spec(cell: &'static PubMonitorCell, tol_us: Option<u32>) -> MonitorSpec {
        MonitorSpec {
            min_rate_tolerance_us: tol_us,
            cell,
            ..spec(10_000)
        }
    }

    /// Publish once at `at_us` (the dispatch end that made it) and return what
    /// the gap rule reported.
    fn publish(s: &MonitorSpec, st: &mut MonitorState, at_us: u64) -> Option<Violation> {
        s.cell.count.fetch_add(1, Ordering::Relaxed);
        let mut got = None;
        stamp_publishes(
            core::slice::from_ref(s),
            core::slice::from_mut(st),
            at_us,
            |v| got = Some(v),
        );
        got
    }

    /// K14 (#6636): `min_rate` is a gap bound, 1 / min_rate plus the
    /// producing timer's jitter, judged on every gap. A 400 ms stall between
    /// on-time 20 Hz publishes is a violation, although the mean rate over
    /// any 5 s window holds. Reported once, when the closing publish is seen;
    /// the next on-time gap recovers.
    #[test]
    fn a_gap_past_the_bound_fires_once_and_recovers() {
        static C: PubMonitorCell = PubMonitorCell::new();
        let s = gap_spec(&C, Some(5_000));
        assert_eq!(rate_gap_bound_us(&s), Some(105_000));
        let mut st = MonitorState::default();
        assert!(check_rate(&s, &mut st, 0).is_none());
        for t in (0..=2_450_000u64).step_by(50_000) {
            assert!(publish(&s, &mut st, t).is_none(), "on time at {t}");
        }
        let v = publish(&s, &mut st, 2_850_000).expect("the 400 ms gap fires");
        assert_eq!(v.rule, "rate-hierarchy-runtime");
        assert_eq!(
            (v.measured, v.declared),
            (2_500, 10_000),
            "400 ms is 2.5 Hz"
        );
        assert!(st.violated_last_window, "the hazard observer sees it");
        assert!(publish(&s, &mut st, 2_900_000).is_none());
        assert!(!st.violated_last_window, "an on-time gap recovers");
        // Exactly at the bound holds; one microsecond past it does not.
        assert!(publish(&s, &mut st, 3_005_000).is_none());
        assert!(publish(&s, &mut st, 3_110_001).is_some());
    }

    /// K14: the silence after the last publish is judged on the tick, before
    /// any closing publish, and the gap is reported once: not again by the
    /// publish that finally closes it.
    #[test]
    fn silence_past_the_bound_fires_once_while_open() {
        static C: PubMonitorCell = PubMonitorCell::new();
        let s = gap_spec(&C, Some(5_000));
        let mut st = MonitorState::default();
        assert!(check_rate(&s, &mut st, 0).is_none());
        assert!(publish(&s, &mut st, 1_000_000).is_none());
        assert!(check_rate(&s, &mut st, 1_105_000).is_none(), "at the bound");
        let v = check_rate(&s, &mut st, 1_105_001).expect("silence past the bound fires");
        assert_eq!(v.declared, 10_000);
        assert!(
            check_rate(&s, &mut st, 5_000_000).is_none(),
            "reported once"
        );
        assert!(
            publish(&s, &mut st, 6_000_000).is_none(),
            "not again on close"
        );
        assert!(publish(&s, &mut st, 6_100_000).is_none());
    }

    /// K14: the bound runs from the first publish. Before it, nothing is
    /// judged, however long; a publish no dispatch stamped (another thread)
    /// is stamped by the next check instead.
    #[test]
    fn the_bound_runs_from_the_first_publish() {
        static C: PubMonitorCell = PubMonitorCell::new();
        let s = gap_spec(&C, Some(0));
        let mut st = MonitorState::default();
        assert!(check_rate(&s, &mut st, 0).is_none());
        assert!(
            check_rate(&s, &mut st, 60_000_000).is_none(),
            "no first event yet"
        );
        assert_eq!(
            rate_next_due_us(core::slice::from_ref(&s), core::slice::from_ref(&st), 0),
            None
        );
        C.count.fetch_add(1, Ordering::Relaxed);
        assert!(
            check_rate(&s, &mut st, 61_000_000).is_none(),
            "stamped on the tick"
        );
        assert_eq!(
            rate_next_due_us(
                core::slice::from_ref(&s),
                core::slice::from_ref(&st),
                61_040_000
            ),
            Some(60_000),
            "the park ends where the gap passes the 100 ms bound"
        );
        assert!(check_rate(&s, &mut st, 61_100_001).is_some());
    }

    /// K14 (#6636): rlm's run-time conformance cases for `pub.min_rate`
    /// (`conformance/k9-*`) run through this monitor, which must give the
    /// verdict rlm's definition gives on each trace. A case's publishes are
    /// stamped as dispatch ends, and the silence to the trace's end is judged
    /// on a tick there. `Unverified` is a row with no gap bound: the monitor
    /// never judges it.
    // GitHub #6791.
    /// A 50 Hz rate whose tolerance is J 2.5 ms plus a 1 ms kernel tick (the
    /// 3.5 ms the build derives for a ticked image): a gap of exactly
    /// T + J + tick, which the analysis allows, raises no alarm, and one
    /// microsecond more does.
    #[test]
    fn a_gap_of_period_jitter_and_tick_is_within_the_rate_tolerance() {
        let judge = |gap_us: u64| {
            let cell: &'static PubMonitorCell =
                std::boxed::Box::leak(std::boxed::Box::new(PubMonitorCell::new()));
            let s = MonitorSpec {
                min_rate_hz_milli: 50_000,
                min_rate_tolerance_us: Some(3_500),
                cell,
                ..spec(0)
            };
            let mut st = MonitorState::default();
            assert!(publish(&s, &mut st, 1_000).is_none());
            publish(&s, &mut st, 1_000 + gap_us).is_some()
        };
        assert!(!judge(20_000 + 3_500), "T + J + tick is allowed");
        assert!(judge(20_000 + 3_501), "just beyond it alarms");
    }

    #[test]
    fn rlm_min_rate_trace_cases_give_rlms_verdicts() {
        use ros_launch_manifest_check::conformance::{TraceCheck, Verdict, trace_cases};
        let mut ran = 0;
        for case in trace_cases().expect("rlm's conformance suite loads") {
            let TraceCheck::MinRate {
                min_rate_hz,
                tolerance_ms,
                publish_at_ms,
                end_ms,
                ..
            } = &case.check
            else {
                continue;
            };
            // A leaked cell per case: a spec holds a `'static` one.
            let cell: &'static PubMonitorCell =
                std::boxed::Box::leak(std::boxed::Box::new(PubMonitorCell::new()));
            let s = MonitorSpec {
                min_rate_hz_milli: (min_rate_hz * 1000.0).round() as u32,
                min_rate_tolerance_us: tolerance_ms.map(|ms| (ms * 1000.0).round() as u32),
                cell,
                ..spec(0)
            };
            let mut st = MonitorState::default();
            let mut fired = false;
            assert!(check_rate(&s, &mut st, 0).is_none());
            for at in publish_at_ms {
                fired |= publish(&s, &mut st, at * 1000).is_some();
            }
            fired |= check_rate(&s, &mut st, end_ms * 1000).is_some();
            let got = if rate_gap_bound_us(&s).is_none() {
                Verdict::Unverified
            } else if fired {
                Verdict::Violated
            } else {
                Verdict::Holds
            };
            assert_eq!(
                got,
                case.verdict,
                "{} ({})",
                case.dir.display(),
                case.register
            );
            ran += 1;
        }
        assert!(ran >= 5, "the k9-* min_rate cases ran: {ran}");
    }

    /// K14: with no jitter fact for the producing timer the bound is
    /// unverified (rlm 2.3 rule 3): never judged, never a violation, and
    /// never a wake.
    #[test]
    fn an_unverified_rate_is_never_judged() {
        static C: PubMonitorCell = PubMonitorCell::new();
        let s = gap_spec(&C, None);
        assert_eq!(rate_gap_bound_us(&s), None);
        let mut st = MonitorState::default();
        assert!(check_rate(&s, &mut st, 0).is_none());
        assert!(publish(&s, &mut st, 0).is_none());
        assert!(publish(&s, &mut st, 10_000_000).is_none());
        assert!(check_rate(&s, &mut st, 100_000_000).is_none());
        assert_eq!(
            rate_next_due_us(core::slice::from_ref(&s), core::slice::from_ref(&st), 0),
            None
        );
        // No rate promise at all: no bound either.
        assert_eq!(
            rate_gap_bound_us(&MonitorSpec {
                min_rate_tolerance_us: Some(0),
                ..spec(0)
            }),
            None
        );
    }

    #[test]
    fn compliant_and_uncontracted_stay_silent() {
        static C2: PubMonitorCell = PubMonitorCell::new();
        let s = MonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            min_rate_hz_milli: 500, // 0.5 Hz
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &C2,
        };
        let mut st = MonitorState::default();
        assert!(check_rate(&s, &mut st, 0).is_none());
        C2.count.store(5, Ordering::Relaxed); // 1 Hz measured ≥ 0.5 Hz declared
        assert!(check_rate(&s, &mut st, RATE_CHECK_INTERVAL_US).is_none());

        // min_rate 0 = uncontracted: never fires, no state.
        let s0 = MonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &C2,
        };
        let mut st0 = MonitorState::default();
        assert!(check_rate(&s0, &mut st0, 10 * RATE_CHECK_INTERVAL_US).is_none());
    }

    #[test]
    fn a_late_take_fires_once_until_recovery() {
        static SC: SubMonitorCell = SubMonitorCell::new();
        let s = AgeMonitorSpec {
            topic: "/scan",
            fqn: "/perc/detector/scan",
            max_latency_ms: 100,
            max_outage_ms: 0,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &SC,
        };
        publish_latency_bounds(core::slice::from_ref(&s));
        let mut st = AgeState::default();

        // On time: stamped 5 ms ago -- silent.
        SC.observe(1_000_000_000, 1_000_005_000);
        assert!(check_outage(&s, &mut st, Some(0)).is_none());
        // Late: 250 ms publish to take -- fires with the measured latency.
        SC.observe(1_000_000_000, 1_000_250_000);
        let v = check_outage(&s, &mut st, Some(1_000)).expect("fires");
        assert_eq!(v.rule, "late-take-runtime");
        assert_eq!(v.fqn, "/perc/detector/scan");
        assert_eq!(v.measured, 250);
        assert_eq!(v.declared, 100);
        // Still late next check -- suppressed.
        SC.observe(1_000_000_000, 1_000_300_000);
        assert!(check_outage(&s, &mut st, Some(2_000)).is_none());
        // Recovers -- an on-time check resets; late again refires.
        SC.observe(1_000_000_000, 1_000_010_000);
        assert!(check_outage(&s, &mut st, Some(3_000)).is_none());
        SC.observe(1_000_000_000, 1_000_999_000);
        assert!(check_outage(&s, &mut st, Some(4_000)).is_some());
    }

    /// rlm 4.3 (#6880): a take later than `max_latency` counts as lost, so it
    /// is no evidence against an outage -- a stream of late samples is an
    /// outage, and it is reported as one.
    #[test]
    fn a_late_take_does_not_reset_the_outage_clock() {
        static SC: SubMonitorCell = SubMonitorCell::new();
        let s = AgeMonitorSpec {
            topic: "/scan",
            fqn: "/perc/detector/scan",
            max_latency_ms: 20,
            max_outage_ms: 100,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &SC,
        };
        publish_latency_bounds(core::slice::from_ref(&s));
        let mut st = AgeState::default();
        // An on-time take opens the clock at t=0.
        SC.observe(1_000_000_000, 1_000_005_000);
        assert!(check_outage(&s, &mut st, Some(0)).is_none());
        // Late takes only: the first check reports the lateness ...
        SC.observe(1_000_000_000, 1_000_050_000);
        let v = check_outage(&s, &mut st, Some(50_000)).expect("late take");
        assert_eq!(v.rule, "late-take-runtime");
        // ... and the outage clock kept running through them.
        SC.observe(1_000_000_000, 1_000_050_000);
        let v = check_outage(&s, &mut st, Some(101_000)).expect("outage");
        assert_eq!(v.rule, "silence-runtime");
        assert_eq!(v.declared, 100);
    }

    /// The outage watchdog judges the time since the last on-time take.
    #[test]
    fn a_silent_subscription_fires_once_until_it_is_fed() {
        static SC2: SubMonitorCell = SubMonitorCell::new();
        let s = AgeMonitorSpec {
            topic: "/scan",
            fqn: "/perc/detector/scan",
            max_latency_ms: 0,
            max_outage_ms: 100,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &SC2,
        };
        let mut st = AgeState::default();

        // A take at t=0 restarts the clock there.
        SC2.observe(1_000_000_000, 1_000_005_000);
        assert!(check_outage(&s, &mut st, Some(0)).is_none());
        // 50 ms of nothing, inside the declared 100 ms window.
        assert!(check_outage(&s, &mut st, Some(50_000)).is_none());
        // 120 ms of nothing: the outage is past its bound.
        let v = check_outage(&s, &mut st, Some(120_000)).expect("outage fires");
        assert_eq!(v.rule, "silence-runtime");
        assert_eq!(v.fqn, "/perc/detector/scan");
        assert_eq!(v.measured, 0, "nothing was taken");
        assert_eq!(v.declared, 100, "the window the contract declares");
        // Still silent -- one fault, not one per tick.
        assert!(check_outage(&s, &mut st, Some(500_000)).is_none());
        // Fed again: the clock restarts and a later outage reports afresh.
        SC2.observe(1_000_000_000, 1_000_005_000);
        assert!(check_outage(&s, &mut st, Some(600_000)).is_none());
        assert!(check_outage(&s, &mut st, Some(650_000)).is_none());
        assert!(check_outage(&s, &mut st, Some(800_000)).is_some());
    }

    /// #6880 -- the outage watchdog fires with NO take at all: its clock
    /// starts at the subscription's creation, so a first sample that never
    /// comes is charged, and the discovery allowance stretches only that
    /// first interval.
    #[test]
    fn the_outage_watchdog_fires_with_no_take_at_all() {
        static NEVER: SubMonitorCell = SubMonitorCell::new();
        let s = AgeMonitorSpec {
            topic: "/scan",
            fqn: "/perc/detector/scan",
            max_latency_ms: 0,
            max_outage_ms: 100,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &NEVER,
        };
        // Created at t=10 ms; the first check is well after it, and nothing
        // was ever taken.
        NEVER.mark_created(10);
        let mut st = AgeState::default();
        assert!(check_outage(&s, &mut st, Some(60_000)).is_none());
        assert_eq!(
            silence_next_due_us(
                core::slice::from_ref(&s),
                core::slice::from_ref(&st),
                60_000
            ),
            Some(50_000),
            "the park ends at creation + max_outage"
        );
        let v = check_outage(&s, &mut st, Some(111_000)).expect("no take ever: an outage");
        assert_eq!(v.rule, "silence-runtime");
        assert_eq!(v.declared, 100);

        // With a discovery allowance the FIRST interval is longer ...
        static LATE_PEER: SubMonitorCell = SubMonitorCell::new();
        let a = AgeMonitorSpec {
            discovery_allowance_ms: 400,
            cell: &LATE_PEER,
            ..s
        };
        LATE_PEER.mark_created(0);
        let mut st = AgeState::default();
        assert!(check_outage(&a, &mut st, Some(450_000)).is_none());
        assert!(check_outage(&a, &mut st, Some(501_000)).is_some());
        // ... and only the first: once fed, the bound is max_outage alone.
        LATE_PEER.observe_untimed();
        assert!(check_outage(&a, &mut st, Some(600_000)).is_none());
        assert!(check_outage(&a, &mut st, Some(701_000)).is_some());
    }

    /// The negative control for the same rule, in three parts: an
    /// uncontracted endpoint, a fed endpoint, and a build with no clock.
    #[test]
    fn silence_needs_a_contract_a_gap_and_a_clock() {
        static SC3: SubMonitorCell = SubMonitorCell::new();
        // No outage bound: nothing is promised, so nothing is judged, and no
        // window is opened for the executor to wake on.
        let uncontracted = AgeMonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            max_latency_ms: 0,
            max_outage_ms: 0,
            discovery_allowance_ms: 0,
            deadline_ms: 0,
            cell: &SC3,
        };
        let mut st = AgeState::default();
        assert!(check_outage(&uncontracted, &mut st, Some(0)).is_none());
        assert!(check_outage(&uncontracted, &mut st, Some(10_000_000)).is_none());
        assert_eq!(
            silence_next_due_us(
                core::slice::from_ref(&uncontracted),
                core::slice::from_ref(&st),
                0
            ),
            None
        );

        // Contracted and fed on every tick: silent rule, silent drain.
        let s = AgeMonitorSpec {
            max_outage_ms: 100,
            ..uncontracted
        };
        let mut st = AgeState::default();
        for tick in 0..10u64 {
            SC3.observe(1_000_000_000, 1_000_001_000);
            assert!(
                check_outage(&s, &mut st, Some(tick * 1_000_000)).is_none(),
                "a fed endpoint never reports an outage"
            );
        }

        // No clock: degrade, never guess. A window measured in spins would be
        // a tolerance nobody declared.
        let mut st = AgeState::default();
        assert!(check_outage(&s, &mut st, None).is_none());
        assert!(check_outage(&s, &mut st, None).is_none());
    }

    #[test]
    fn peek_stamp_reads_le_time_and_rejects_unstamped() {
        // Encapsulation header (4B) + sec=100 nsec=5000 at offset 4.
        let mut raw = [0u8; 12];
        raw[4..8].copy_from_slice(&100i32.to_le_bytes());
        raw[8..12].copy_from_slice(&5_000u32.to_le_bytes());
        assert_eq!(peek_stamp_us(&raw, 4), Some(100_000_005));
        // Zero / negative sec = unstamped: no age sample.
        assert_eq!(peek_stamp_us(&[0u8; 12], 4), None);
        // Short buffer: no panic, no sample.
        assert_eq!(peek_stamp_us(&raw[..8], 4), None);
    }

    #[test]
    fn slow_path_fires_latency_once_until_recovery() {
        static C3: PubMonitorCell = PubMonitorCell::new();
        let s = MonitorSpec {
            topic: "/cmd",
            fqn: "/ctrl/control/cmd",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 10,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &C3,
        };
        let mut st = MonitorState::default();
        // 4 ms dispatch — within budget.
        C3.max_latency_us.store(4_000, Ordering::Relaxed);
        assert!(check_latency(&s, &mut st).is_none());
        assert_eq!(C3.max_latency_us.load(Ordering::Relaxed), 0, "drained");
        // 25 ms dispatch — fires.
        C3.max_latency_us.store(25_000, Ordering::Relaxed);
        let v = check_latency(&s, &mut st).expect("fires");
        assert_eq!(v.rule, "max-latency-runtime");
        assert_eq!(v.measured, 25);
        assert_eq!(v.declared, 10);
        // Still slow — suppressed; recovery resets.
        C3.max_latency_us.store(30_000, Ordering::Relaxed);
        assert!(check_latency(&s, &mut st).is_none());
        C3.max_latency_us.store(1_000, Ordering::Relaxed);
        assert!(check_latency(&s, &mut st).is_none());
        C3.max_latency_us.store(30_000, Ordering::Relaxed);
        assert!(check_latency(&s, &mut st).is_some());
    }
}

/// Issue 0514 — emit one violation to the log.
///
/// A log line is deliberately the floor rather than a `/diagnostics`
/// publication: it needs no publisher, no topic wiring, and no contract
/// on the reporting path itself, so it works on a bare RTOS image and
/// during boot. Publishing the same verdicts as `DiagnosticArray`
/// belongs on top of this, not instead of it.
///
/// Free function rather than an `Executor` method because every call
/// site sits inside a loop that already borrows the executor's spec
/// tables.
///
/// `nth` is which verdict of its rule this is ([`log_due`]): the first line
/// is as it always was, and a later one ends `(#<nth> of this rule)`.
pub(crate) fn log_violation(v: &Violation, nth: u32) {
    let (m, d) = quantity_names(v.rule);
    // phase-560 W8 -- a level report names its level; every other line is
    // unchanged (log readers match the prefix).
    match (v.level.is_empty(), nth > 1) {
        (true, false) => nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation: {} {} {}={} {}={}",
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared
        ),
        (true, true) => nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation: {} {} {}={} {}={} (#{} of this rule)",
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared,
            nth
        ),
        (false, false) => nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation: {} {} {}={} {}={} level={}",
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared,
            v.level
        ),
        (false, true) => nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation: {} {} {}={} {}={} level={} (#{} of this rule)",
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared,
            v.level,
            nth
        ),
    }
}

/// phase-474 I1 -- the drain-and-report hook's line: the issue-0514 line plus
/// the verdict's sequence number and the counters, so a reader who sees line
/// `#12` after `#9` knows two were missed, and `dropped` says whether the ring
/// lost any before this drain.
fn log_drained_violation(seq: u32, total: u32, dropped: u32, v: &Violation) {
    let (m, d) = quantity_names(v.rule);
    if v.level.is_empty() {
        nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation #{}: {} {} {}={} {}={} (total={} dropped={})",
            seq,
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared,
            total,
            dropped
        );
    } else {
        nros_log::log_warn!(
            nros_log::get_logger("nros"),
            "contract violation #{}: {} {} {}={} {}={} level={} (total={} dropped={})",
            seq,
            v.rule,
            v.fqn,
            m,
            v.measured,
            d,
            v.declared,
            v.level,
            total,
            dropped
        );
    }
}

/// Issue 0505 — periodic activations a timer dropped because its
/// executor was blocked past the period boundary.
///
/// This rule exists because `check_rate` cannot see an isolated stall:
/// it samples publish counts over a ~5 s window, so 20 missed
/// activations of a 100 Hz loop are a 0.4% rate deficit — under any
/// sane declared minimum, silence. (And under
/// [`TimerOverrunPolicy::CatchUp`](super::arena::TimerOverrunPolicy)
/// the replayed activations refill the window entirely, so the rate
/// rule reports a HEALTHY loop while the tier is stalling.) The
/// overrun counter is exact, needs no window, and does not depend on
/// clock resolution.
///
/// `overruns` is the timer's monotonic saturating counter;
/// `last_reported` is the value at the previous check, so the verdict
/// is on the delta. Returns a violation when more than `tolerated`
/// activations were dropped since the last check.
pub(crate) fn check_timer_overrun(
    overruns: u32,
    last_reported: &mut u32,
    tolerated: u32,
) -> Option<Violation> {
    let dropped = overruns.saturating_sub(*last_reported);
    *last_reported = overruns;
    if dropped <= tolerated {
        return None;
    }
    Some(Violation {
        rule: "timer-overrun-runtime",
        // Timer entries carry no name at this altitude; same stand-in
        // as `deadline-miss-runtime`.
        fqn: "timer",
        measured: dropped,
        declared: tolerated,
        level: "",
    })
}

/// Issue 0515 — report a spin wake that arrived so late the cadence it
/// claims cannot have been met.
///
/// Like `check_timer_overrun` and unlike the rate/age/latency rules, this
/// needs no baked spec table. The bound is the spin period ITSELF: the
/// caller passes it to `spin_once` as the pacing quantum, it is what
/// `system.toml` declares as `spin_period_us`, and a wake later than a full
/// period past its predecessor means an activation's worth of cadence was
/// lost. That is a contract failure for any declared period, so there is
/// nothing further to declare.
///
/// The tolerance is one whole period rather than zero, and deliberately so.
/// Sub-period lateness is ordinary scheduling noise -- on the measured FVP
/// lane the executor is late on a large fraction of wakes while still
/// holding its rate -- and a rule that fired on each one would report a
/// healthy system as broken thousands of times a second. What is NOT
/// ordinary is being a full period late, because by then the wake that
/// should have happened in between never did.
///
/// phase-474 I11 -- for a `spin_once(period)` loop with no declared cadence
/// the lateness is release minus scheduled release on the executor's release
/// grid (a dropped release counts its age when dropped), not entry-to-entry
/// minus the period; see `Executor::record_release_jitter`.
///
/// `max_jitter_us` is the executor's high-water since the last check and
/// `last_reported` the value at the previous one, so the verdict is on the
/// delta -- the same shape as the overrun counter, and for the same reason:
/// a maximum that has not moved is not a new fault.
pub(crate) fn check_release_jitter(
    max_jitter_us: u64,
    last_reported: &mut u64,
    period_us: u64,
) -> Option<Violation> {
    if period_us == 0 || max_jitter_us <= *last_reported {
        return None;
    }
    *last_reported = max_jitter_us;
    if max_jitter_us < period_us {
        return None;
    }
    Some(Violation {
        rule: "release-jitter-runtime",
        // Same stand-in as the timer and deadline rules: the spin loop is
        // not an endpoint and carries no fqn at this altitude.
        fqn: "spin",
        measured: max_jitter_us.min(u32::MAX as u64) as u32,
        declared: period_us.min(u32::MAX as u64) as u32,
        level: "",
    })
}

/// Report a spin thread whose stack has come closer to its end than the
/// declared minimum.
///
/// Unlike every other rule here the bound CANNOT be derived from something
/// already declared, and that is worth stating rather than papering over.
/// `check_timer_overrun` and `check_release_jitter` both judge against a
/// period the caller already passes in; there is no equivalent for a stack.
/// The executor never sees `stack_bytes` -- it lives in the spawn attr and
/// goes no further -- and the total is not portably queryable either:
/// FreeRTOS exposes the high-water mark and not the size it was taken
/// against, so even a percentage cannot be computed. A minimum headroom is
/// therefore a real declaration, and `min_bytes == 0` means the caller has
/// not made one, which disables the rule.
///
/// Reports on the WORST case, not on each crossing: `worst_reported` holds
/// the lowest headroom already reported, so a stack hovering just under the
/// bound says so once and then only when it gets worse. The same delta
/// discipline as the overrun and jitter rules, inverted because for headroom
/// smaller is worse.
pub(crate) fn check_stack_headroom(
    unused_bytes: usize,
    min_bytes: usize,
    worst_reported: &mut usize,
) -> Option<Violation> {
    if min_bytes == 0 || unused_bytes >= min_bytes {
        return None;
    }
    // `usize::MAX` is the "nothing reported yet" sentinel: any real headroom
    // is below it, so the first breach always reports.
    if *worst_reported != usize::MAX && unused_bytes >= *worst_reported {
        return None;
    }
    *worst_reported = unused_bytes;
    Some(Violation {
        rule: "stack-headroom-runtime",
        // The spin thread is not an endpoint; same stand-in as the timer,
        // deadline and jitter rules.
        fqn: "stack",
        measured: unused_bytes.min(u32::MAX as usize) as u32,
        declared: min_bytes.min(u32::MAX as usize) as u32,
        level: "",
    })
}

#[cfg(test)]
mod stack_headroom_rule_tests {
    use super::*;

    /// No declared minimum means no claim to breach.
    #[test]
    fn a_zero_minimum_disables_the_rule() {
        let mut worst = usize::MAX;
        assert!(check_stack_headroom(8, 0, &mut worst).is_none());
    }

    #[test]
    fn headroom_at_the_bound_is_not_a_breach() {
        let mut worst = usize::MAX;
        assert!(check_stack_headroom(1024, 1024, &mut worst).is_none());
        assert!(check_stack_headroom(2048, 1024, &mut worst).is_none());
    }

    #[test]
    fn reports_the_first_breach_with_both_numbers() {
        let mut worst = usize::MAX;
        let v = check_stack_headroom(512, 1024, &mut worst).expect("under the bound reports");
        assert_eq!(v.rule, "stack-headroom-runtime");
        assert_eq!(v.measured, 512);
        assert_eq!(v.declared, 1024);
    }

    /// Smaller is worse for headroom, so the delta runs the other way.
    #[test]
    fn only_a_new_low_is_a_new_fault() {
        let mut worst = usize::MAX;
        assert!(check_stack_headroom(512, 1024, &mut worst).is_some());
        assert!(check_stack_headroom(512, 1024, &mut worst).is_none());
        assert!(check_stack_headroom(600, 1024, &mut worst).is_none());
        let v = check_stack_headroom(100, 1024, &mut worst).expect("a new low reports");
        assert_eq!(v.measured, 100);
    }
}

#[cfg(test)]
mod publish_stamp_tests {
    use super::*;

    /// CDR: 4-byte encapsulation header, then `Time { i32 sec; u32 nanosec }`
    /// little-endian, so `sec` sits at byte 4 — the layout `STAMP_OFFSET`
    /// encodes.
    fn cdr_with_stamp(sec: i32, nanosec: u32) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[4..8].copy_from_slice(&sec.to_le_bytes());
        b[8..12].copy_from_slice(&nanosec.to_le_bytes());
        b
    }

    #[test]
    fn records_the_age_of_what_was_published() {
        let cell = PubMonitorCell::new();
        let raw = cdr_with_stamp(10, 0); // stamped at 10_000_000 us
        observe_publish_stamp(&cell, &raw, 4, 10_500_000);
        assert_eq!(
            cell.last_publish_stamp_age_us.load(Ordering::Relaxed),
            500_000,
            "published data was half a second old"
        );
    }

    /// The signature of a node that RE-STAMPED: it publishes data whose
    /// stamp is now, so downstream age is single-hop, not end-to-end.
    #[test]
    fn a_restamping_node_shows_near_zero_age() {
        let cell = PubMonitorCell::new();
        let raw = cdr_with_stamp(10, 0);
        observe_publish_stamp(&cell, &raw, 4, 10_000_000);
        assert_eq!(cell.last_publish_stamp_age_us.load(Ordering::Relaxed), 0);
    }

    /// A state, not a window maximum: one stale message at startup must not
    /// pin the value for the life of the process.
    #[test]
    fn the_latest_publish_replaces_the_previous() {
        let cell = PubMonitorCell::new();
        observe_publish_stamp(&cell, &cdr_with_stamp(10, 0), 4, 12_000_000);
        assert_eq!(
            cell.last_publish_stamp_age_us.load(Ordering::Relaxed),
            2_000_000
        );
        observe_publish_stamp(&cell, &cdr_with_stamp(20, 0), 4, 20_100_000);
        assert_eq!(
            cell.last_publish_stamp_age_us.load(Ordering::Relaxed),
            100_000,
            "a fresh publish replaces the old age rather than maxing with it"
        );
    }

    /// An unset stamp is not an age of `now`. `peek_stamp_us` rejects
    /// `sec <= 0`, so a zeroed header records nothing at all.
    #[test]
    fn an_unstamped_message_records_nothing() {
        let cell = PubMonitorCell::new();
        observe_publish_stamp(&cell, &cdr_with_stamp(0, 0), 4, 5_000_000);
        assert_eq!(
            cell.last_publish_stamp_age_us.load(Ordering::Relaxed),
            0,
            "no stamp means no observation, not an enormous age"
        );
    }
}

/// Per-SchedContext liveness accounting, one per SC slot.
///
/// `Default` is DERIVED, not hand-written: every field's default is its type's
/// own (`false`, `0`), so a manual impl restates four of them and is one edit
/// away from disagreeing with the struct — `clippy::derivable_impls` is a
/// `-D warnings` error in the embedded lane, which is where this was caught.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AliveState {
    pub opened: bool,
    pub window_start_us: u64,
    pub count_at_window_start: u32,
    /// Report-once-until-recovery, matching the rate rule.
    pub violated_last_window: bool,
}

/// One SchedContext's alive-supervision record: the counter the dispatch
/// path bumps and the window state the monitor tick reads.
///
/// A region of the carved backing (`storage::carve`), one per SC the
/// executor was sized for — NOT an inline `[_; MAX_SC]` in the header.
/// `MAX_SC` is a sizing knob, so an inline table grows the `Executor` value
/// with it, which is the regression issue 0961 exists to prevent.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AliveSlot {
    pub dispatches: u32,
    pub state: AliveState,
}

/// Report a SchedContext that has not dispatched AT ALL over a full window
/// while declaring a period that says it should have.
///
/// AUTOSAR's Watchdog Manager separates ALIVE supervision -- did it run at
/// all, at roughly the right rate -- from DEADLINE supervision, did it finish
/// in time. Every rule here is the second kind or a variant of it: they fire
/// when something happens and is wrong. Nothing fires when a callback stops
/// happening altogether.
///
/// `rate-hierarchy-runtime` does not cover it. That rule counts PUBLISHES on
/// a contracted publisher, so a timer callback that silently stops firing
/// while its topic is published from elsewhere -- another tier, a bridge, a
/// republisher -- leaves it satisfied. The gap is a callback, not an
/// endpoint.
///
/// The bound needs no declaration: `period_us` is already on the SC, and a
/// context claiming a period that produced no activation in a window many
/// times longer than it is a contract failure for any period. `period_us ==
/// 0` declares no cadence, so nothing is judged.
///
/// ZERO, not a fraction. A throttled-but-alive context is a different fault
/// with different evidence -- `SporadicState` already counts window skips and
/// dispatches for exactly that -- and picking a percentage here would invent
/// a tolerance nobody declared. Zero activations against a declared period is
/// unambiguous.
pub(crate) fn check_alive(
    period_us: u64,
    dispatches: u32,
    state: &mut AliveState,
    now_us: u64,
) -> Option<Violation> {
    if period_us == 0 {
        return None;
    }
    if !state.opened {
        state.opened = true;
        state.window_start_us = now_us;
        state.count_at_window_start = dispatches;
        return None;
    }
    let window_us = now_us.saturating_sub(state.window_start_us);
    if window_us < RATE_CHECK_INTERVAL_US {
        return None;
    }
    let fired = dispatches.wrapping_sub(state.count_at_window_start);
    state.window_start_us = now_us;
    state.count_at_window_start = dispatches;

    // Only judge a window long enough to have contained an activation. A
    // period longer than the check interval is not late merely for not having
    // fired yet.
    if window_us < period_us {
        return None;
    }
    if fired > 0 {
        state.violated_last_window = false;
        return None;
    }
    if state.violated_last_window {
        return None; // still silent — already reported
    }
    state.violated_last_window = true;
    Some(Violation {
        rule: "alive-supervision-runtime",
        // SCs carry no name at this altitude; same stand-in as the deadline
        // rule, which reports against the SC too.
        fqn: "sched-context",
        measured: 0,
        declared: (window_us / period_us).min(u32::MAX as u64) as u32,
        level: "",
    })
}

#[cfg(test)]
mod alive_supervision_tests {
    use super::*;

    const W: u64 = RATE_CHECK_INTERVAL_US;

    #[test]
    fn a_zero_period_declares_no_cadence() {
        let mut st = AliveState::default();
        assert!(check_alive(0, 0, &mut st, 0).is_none());
        assert!(check_alive(0, 0, &mut st, W * 4).is_none());
    }

    /// The first observation opens the window; there is no verdict yet.
    #[test]
    fn the_first_window_only_opens() {
        let mut st = AliveState::default();
        assert!(check_alive(1_000, 0, &mut st, 0).is_none());
        assert!(st.opened);
    }

    #[test]
    fn silence_across_a_full_window_reports() {
        let mut st = AliveState::default();
        check_alive(1_000, 0, &mut st, 0);
        let v = check_alive(1_000, 0, &mut st, W).expect("no dispatch in a full window");
        assert_eq!(v.rule, "alive-supervision-runtime");
        assert_eq!(v.measured, 0);
        assert_eq!(v.declared, (W / 1_000) as u32);
    }

    /// Any activation at all clears it -- this rule asks whether the context
    /// is alive, not whether it is keeping up.
    #[test]
    fn a_single_dispatch_is_enough() {
        let mut st = AliveState::default();
        check_alive(1_000, 0, &mut st, 0);
        assert!(check_alive(1_000, 1, &mut st, W).is_none());
    }

    /// Report once, then stay quiet until it recovers, like the rate rule.
    #[test]
    fn continued_silence_is_not_a_new_fault() {
        let mut st = AliveState::default();
        check_alive(1_000, 0, &mut st, 0);
        assert!(check_alive(1_000, 0, &mut st, W).is_some());
        assert!(check_alive(1_000, 0, &mut st, W * 2).is_none());
        // Recovery, then silence again, reports afresh.
        assert!(check_alive(1_000, 5, &mut st, W * 3).is_none());
        assert!(check_alive(1_000, 5, &mut st, W * 4).is_some());
    }

    /// A period longer than the window has not had its chance yet.
    #[test]
    fn a_period_longer_than_the_window_is_not_judged() {
        let mut st = AliveState::default();
        check_alive(W * 10, 0, &mut st, 0);
        assert!(check_alive(W * 10, 0, &mut st, W).is_none());
    }
}

#[cfg(test)]
mod release_jitter_rule_tests {
    use super::*;

    /// Sub-period lateness is noise, not a violation -- otherwise a
    /// healthy-but-jittery loop reports thousands of faults a second.
    #[test]
    fn tolerates_lateness_within_one_period() {
        let mut last = 0;
        assert!(check_release_jitter(4_000, &mut last, 5_000).is_none());
        assert_eq!(last, 4_000, "still recorded, so the next delta is honest");
    }

    /// A full period late means the wake that belonged in between never
    /// happened.
    #[test]
    fn reports_a_wake_a_whole_period_late() {
        let mut last = 0;
        let v = check_release_jitter(5_000, &mut last, 5_000).expect("one period late reports");
        assert_eq!(v.rule, "release-jitter-runtime");
        assert_eq!(v.measured, 5_000);
        assert_eq!(v.declared, 5_000);
    }

    /// The verdict is on the DELTA. A high-water that has not moved is the
    /// same fault already reported, not a new one.
    #[test]
    fn an_unchanged_maximum_is_not_a_new_fault() {
        let mut last = 0;
        assert!(check_release_jitter(9_000, &mut last, 5_000).is_some());
        assert!(check_release_jitter(9_000, &mut last, 5_000).is_none());
        assert!(check_release_jitter(12_000, &mut last, 5_000).is_some());
    }

    /// No declared period means no cadence to be late for.
    #[test]
    fn a_zero_period_declares_nothing() {
        let mut last = 0;
        assert!(check_release_jitter(1_000_000, &mut last, 0).is_none());
    }
}

#[cfg(test)]
mod timer_overrun_rule_tests {
    use super::*;

    #[test]
    fn reports_the_delta_not_the_total() {
        let mut last = 0;
        let v = check_timer_overrun(19, &mut last, 0).expect("first drop reports");
        assert_eq!(v.rule, "timer-overrun-runtime");
        assert_eq!(v.measured, 19);
        // Same total on the next check is not a new fault.
        assert!(check_timer_overrun(19, &mut last, 0).is_none());
        // Only the newly dropped activations are reported.
        assert_eq!(check_timer_overrun(25, &mut last, 0).unwrap().measured, 6);
    }

    #[test]
    fn a_clean_timer_never_reports() {
        let mut last = 0;
        for _ in 0..10 {
            assert!(check_timer_overrun(0, &mut last, 0).is_none());
        }
    }

    #[test]
    fn tolerance_suppresses_small_drops() {
        let mut last = 0;
        assert!(check_timer_overrun(2, &mut last, 2).is_none());
        assert_eq!(check_timer_overrun(6, &mut last, 2).unwrap().measured, 4);
    }
}

// phase-436 E4 — when the stack-headroom query is due. The decision is pure so
// the three cases are pinned without a clock or a port.
#[cfg(test)]
mod stack_headroom_throttle_tests {
    use super::*;

    #[test]
    fn the_first_check_is_immediate_with_or_without_a_clock() {
        assert!(stack_headroom_check_due(Some(5), None, 0));
        assert!(stack_headroom_check_due(None, None, 0));
    }

    #[test]
    fn a_clocked_check_waits_one_full_interval() {
        let i = STACK_HEADROOM_CHECK_INTERVAL_US;
        assert!(!stack_headroom_check_due(
            Some(1_000 + i - 1),
            Some(1_000),
            0
        ));
        assert!(stack_headroom_check_due(Some(1_000 + i), Some(1_000), 0));
    }

    #[test]
    fn a_clockless_build_checks_once_per_stride_of_spins() {
        let s = STACK_HEADROOM_CHECK_SPIN_STRIDE;
        assert!(!stack_headroom_check_due(None, Some(0), s - 1));
        assert!(stack_headroom_check_due(None, Some(0), s));
    }
}

/// phase-474 I1 -- the wire vocabulary and the SWD record.
#[cfg(test)]
mod ring_record_tests {
    use super::*;

    fn v(rule: &'static str, fqn: &'static str, measured: u32) -> Violation {
        Violation {
            rule,
            fqn,
            measured,
            declared: 10,
            level: "",
        }
    }

    #[test]
    fn every_rule_the_executor_reports_has_a_stable_code() {
        // The order is the wire format: a capture or a RAM dump decodes by it.
        assert_eq!(rule_code("rate-hierarchy-runtime"), 1);
        assert_eq!(rule_code("max-latency-runtime"), 3);
        assert_eq!(rule_code("release-jitter-runtime"), 9);
        assert_eq!(rule_code("no-such-rule"), 0);
        for (i, r) in RULE_IDS.iter().enumerate() {
            assert_eq!(rule_name(rule_code(r)), Some(*r), "code {}", i + 1);
        }
        assert_eq!(rule_name(0), None);
        assert_eq!(rule_name(RULE_IDS.len() as u32 + 1), None);
    }

    #[test]
    fn fqn_hash_is_fnv1a_32() {
        // Reference values of 32-bit FNV-1a, so a Python decoder can match.
        assert_eq!(fqn_hash(""), 0x811c_9dc5);
        assert_eq!(fqn_hash("a"), 0xe40c_292c);
        assert_eq!(fqn_hash("foobar"), 0xbf9c_f968);
    }

    #[test]
    fn a_violation_is_four_marker_events() {
        let w = violation_marker_words(5, &v("max-latency-runtime", "/n/out", 25));
        assert_eq!(w[0], (MARKER_VIOLATION, (5 << 8) | 3));
        assert_eq!(w[1], (MARKER_VIOLATION_FQN, fqn_hash("/n/out")));
        assert_eq!(w[2], (MARKER_VIOLATION_MEASURED, 25));
        assert_eq!(w[3], (MARKER_VIOLATION_DECLARED, 10));
        // The sequence number keeps its low 24 bits; the rule its low 8.
        let w = violation_marker_words(0x0100_0007, &v("silence-runtime", "/x", 0));
        assert_eq!(w[0].1, (7 << 8) | 7);
    }

    #[test]
    fn the_record_keeps_the_latest_and_counts_what_it_overwrote() {
        let r: ViolationRecord<3> = ViolationRecord::new();
        assert_eq!(r.magic.load(Ordering::Relaxed), RECORD_MAGIC);
        assert_eq!(r.capacity.load(Ordering::Relaxed), 3);
        for m in 1..=5 {
            assert_eq!(r.store(&v("timer-overrun-runtime", "timer", m)), m);
        }
        assert_eq!(r.total.load(Ordering::Relaxed), 5);
        assert_eq!(r.dropped.load(Ordering::Relaxed), 2);
        assert_eq!(r.head.load(Ordering::Relaxed), 5 % 3);
        let mut seen = std::vec::Vec::new();
        r.newest_first(|seq, rule, fqn, measured, declared| {
            assert_eq!(rule, rule_code("timer-overrun-runtime"));
            assert_eq!(fqn, fqn_hash("timer"));
            assert_eq!(declared, 10);
            seen.push((seq, measured));
        });
        assert_eq!(seen, [(5, 5), (4, 4), (3, 3)], "newest first, oldest gone");
    }

    /// The layout a debugger decodes: `u32` words only, header then slots, the
    /// same size on every target. `scripts/read-violation-record.py` reads it
    /// by these numbers.
    #[test]
    fn the_record_is_packed_u32_words() {
        use core::mem::{offset_of, size_of};
        assert_eq!(size_of::<ViolationSlot>(), RECORD_SLOT_WORDS as usize * 4);
        assert_eq!(
            offset_of!(ViolationRecord<4>, slots),
            RECORD_HEADER_WORDS as usize * 4
        );
        assert_eq!(
            size_of::<ViolationRecord<4>>(),
            (RECORD_HEADER_WORDS + 4 * RECORD_SLOT_WORDS) as usize * 4
        );
        assert_eq!(offset_of!(ViolationRecord<4>, total), 16);
        assert_eq!(offset_of!(ViolationRecord<4>, head), 20);
        assert_eq!(offset_of!(ViolationRecord<4>, dropped), 24);
        assert_eq!(offset_of!(ViolationRecord<4>, suppressed_before_arm), 28);
        assert_eq!(offset_of!(ViolationRecord<4>, armed), 32);
        assert_eq!(offset_of!(ViolationSlot, fqn_addr), 20);
    }
}

/// phase10-B3 -- the route rule's pure half: binding, the earliest unanswered
/// take, judging only on a publish of the output, report once until clean.
#[cfg(test)]
mod route_tests {
    use super::*;

    static CELL: PubMonitorCell = PubMonitorCell::new();
    static OTHER: PubMonitorCell = PubMonitorCell::new();
    static TABLE: [MonitorSpec; 2] = [
        MonitorSpec {
            topic: "/out",
            fqn: "/n/out",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "/in",
            route_max_latency_ms: 149,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &CELL,
        },
        MonitorSpec {
            topic: "/other",
            fqn: "/n/other",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "",
            route_max_latency_ms: 0,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &OTHER,
        },
    ];

    fn snapshot() -> [u32; MAX_MONITORS] {
        let mut c = [0u32; MAX_MONITORS];
        for (k, s) in TABLE.iter().enumerate() {
            c[k] = s.cell.count.load(Ordering::Relaxed);
        }
        c
    }

    fn judge(end_us: u64, before: &[u32; MAX_MONITORS]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        route_judge(&TABLE, before, end_us, |_, v, record, react| {
            assert!(record && !react, "an unsupervised route only records");
            assert_eq!(v.rule, "route-latency-runtime");
            assert_eq!(v.fqn, "/n/out");
            out.push((v.measured, v.declared));
        });
        out
    }

    extern crate alloc;
    use alloc::vec::Vec;

    #[test]
    fn route_rule() {
        assert!(route_active(&TABLE));
        route_bind(&TABLE, "/elsewhere", 1);
        assert_eq!(
            CELL.route.load(Ordering::Relaxed),
            0,
            "wrong topic binds nothing"
        );
        route_bind(&TABLE, "/in", 3);
        route_bind(&TABLE, "/in", 5);
        assert_eq!(
            CELL.route.load(Ordering::Relaxed),
            4,
            "first subscription keeps it"
        );
        assert_eq!(OTHER.route.load(Ordering::Relaxed), 0);

        // A take on another slot starts nothing; two takes keep the earliest.
        route_take(&TABLE, 5, 1_000);
        assert_eq!(CELL.route.load(Ordering::Relaxed) & ROUTE_PENDING, 0);
        route_take(&TABLE, 3, 10_000);
        route_take(&TABLE, 3, 90_000);
        // A dispatch that publishes nothing judges nothing.
        let b = snapshot();
        assert!(judge(400_000, &b).is_empty());
        assert_ne!(CELL.route.load(Ordering::Relaxed) & ROUTE_PENDING, 0);
        // The output published: 10 ms -> 160 ms is 150 ms, over 149.
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert_eq!(judge(160_000, &b), [(150, 149)]);
        assert_eq!(
            CELL.route.load(Ordering::Relaxed) & ROUTE_PENDING,
            0,
            "answered"
        );
        // Over again: reported once until a route is within the budget.
        route_take(&TABLE, 3, 200_000);
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(
            judge(400_000, &b).is_empty(),
            "still over: not reported twice"
        );
        route_take(&TABLE, 3, 500_000);
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(judge(600_000, &b).is_empty(), "100 ms: within");
        assert_eq!(CELL.route.load(Ordering::Relaxed) & ROUTE_VIOLATED, 0);
        route_take(&TABLE, 3, 700_000);
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            judge(1_000_000, &b),
            [(300, 149)],
            "over after clean: reported"
        );
        // A publish with no waiting take is not a route.
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(judge(9_000_000, &b).is_empty());
        // Arming drops a waiting take and the report-once state, keeps the
        // binding; a release unbinds.
        route_take(&TABLE, 3, 9_100_000);
        route_reset(&TABLE);
        assert_eq!(CELL.route.load(Ordering::Relaxed), 4);
        route_unbind(&TABLE, 3);
        assert_eq!(CELL.route.load(Ordering::Relaxed), 0);
        // Wrapping: the stamp is the clock's low 32 bits.
        route_bind(&TABLE, "/in", 3);
        route_take(&TABLE, 3, u32::MAX as u64 - 9_999);
        let b = snapshot();
        CELL.count.fetch_add(1, Ordering::Relaxed);
        assert!(
            judge(u32::MAX as u64 + 90_001, &b).is_empty(),
            "100 ms across the wrap"
        );
    }

    #[test]
    fn route_rule_code_is_appended() {
        assert_eq!(rule_code("route-latency-runtime"), 10);
        assert_eq!(rule_code("release-jitter-runtime"), 9);
        assert_eq!(rule_code("route-deadline-runtime"), 11);
    }

    static DL_CELL: PubMonitorCell = PubMonitorCell::new();
    static DL_PLAIN: PubMonitorCell = PubMonitorCell::new();
    static DL_TABLE: [MonitorSpec; 2] = [
        // A route with the budget only: judged on completion, never overdue.
        MonitorSpec {
            topic: "/plain",
            fqn: "/n/plain",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "/in",
            route_max_latency_ms: 149,
            route_deadline_ms: 0,
            reaction_id: 0,
            mechanism: 0,
            cell: &DL_PLAIN,
        },
        // phase-503 -- the same route, supervised.
        MonitorSpec {
            topic: "/out",
            fqn: "/n/out",
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            max_latency_ms: 0,
            route_trigger: "/in",
            route_max_latency_ms: 149,
            route_deadline_ms: 149,
            reaction_id: 3,
            mechanism: MECHANISM_TIMER,
            cell: &DL_CELL,
        },
    ];

    fn overdue(now_us: u64) -> Vec<(usize, u32, u32, bool)> {
        let mut out = Vec::new();
        route_overdue(&DL_TABLE, now_us, |row, v, first| {
            assert_eq!(v.rule, "route-deadline-runtime");
            assert_eq!(v.fqn, "/n/out");
            out.push((row, v.measured, v.declared, first));
        });
        out
    }

    /// phase-503 -- an output that never comes is judged at its deadline, not
    /// never: the wake source names the due time, the check at due reports it
    /// once with the row the hook is called for, and the next take starts a
    /// fresh route.
    #[test]
    fn route_deadline_rule() {
        assert!(route_deadline_active(&DL_TABLE));
        assert!(
            !route_deadline_active(&TABLE),
            "phase10-B3 rows stay unsupervised"
        );
        assert_eq!(route_next_due_us(&DL_TABLE, 0), None, "nothing pending");
        route_bind(&DL_TABLE, "/in", 2);
        route_take(&DL_TABLE, 2, 1_000_000);
        // The wake source: 149 ms after the take, then counting down.
        assert_eq!(route_next_due_us(&DL_TABLE, 1_000_000), Some(149_000));
        assert_eq!(route_next_due_us(&DL_TABLE, 1_100_000), Some(49_000));
        // One microsecond early: not overdue, still pending.
        assert!(overdue(1_148_999).is_empty());
        assert_ne!(DL_CELL.route.load(Ordering::Relaxed) & ROUTE_PENDING, 0);
        assert_eq!(route_next_due_us(&DL_TABLE, 1_148_999), Some(1));
        // At the deadline plus one 1 ms tick: reported for row 1, first.
        assert_eq!(overdue(1_150_000), [(1, 150, 149, true)]);
        let w = DL_CELL.route.load(Ordering::Relaxed);
        assert_eq!(w & ROUTE_PENDING, 0, "the take is dropped");
        assert_ne!(w & ROUTE_VIOLATED, 0);
        // The unsupervised row keeps its take for the completion verdict.
        assert_ne!(DL_PLAIN.route.load(Ordering::Relaxed) & ROUTE_PENDING, 0);
        assert_eq!(route_next_due_us(&DL_TABLE, 1_150_000), None);
        assert!(overdue(5_000_000).is_empty(), "judged once per take");
        // Still never answered: the next take misses too. The reaction is
        // requested again, the violation is not recorded twice.
        route_take(&DL_TABLE, 2, 6_000_000);
        assert_eq!(overdue(6_200_000), [(1, 200, 149, false)]);
        // A take answered in time clears the mark (route_judge's recovery).
        route_take(&DL_TABLE, 2, 7_000_000);
        let mut before = [0u32; MAX_MONITORS];
        for (k, s) in DL_TABLE.iter().enumerate() {
            before[k] = s.cell.count.load(Ordering::Relaxed);
        }
        DL_CELL.count.fetch_add(1, Ordering::Relaxed);
        let mut judged = Vec::new();
        route_judge(&DL_TABLE, &before, 7_010_000, |_, v, _, _| {
            judged.push(v.measured)
        });
        assert!(judged.is_empty(), "10 ms: within");
        assert_eq!(DL_CELL.route.load(Ordering::Relaxed) & ROUTE_VIOLATED, 0);
        // Over again after recovery: first again.
        route_take(&DL_TABLE, 2, 8_000_000);
        assert_eq!(overdue(8_149_000), [(1, 149, 149, true)]);
        // Across the clock's 32-bit wrap.
        route_take(&DL_TABLE, 2, u32::MAX as u64 - 9_999);
        assert_eq!(
            route_next_due_us(&DL_TABLE, u32::MAX as u64 + 1),
            Some(139_000)
        );
        assert!(overdue(u32::MAX as u64 + 139_000).is_empty());
        assert_eq!(overdue(u32::MAX as u64 + 139_001).len(), 1);
    }

    static LC_CELL: PubMonitorCell = PubMonitorCell::new();
    static LC_TABLE: [MonitorSpec; 1] = [MonitorSpec {
        topic: "/out",
        fqn: "/n/late",
        min_rate_hz_milli: 0,
        min_rate_tolerance_us: None,
        max_latency_ms: 0,
        route_trigger: "/in",
        route_max_latency_ms: 149,
        route_deadline_ms: 149,
        reaction_id: 5,
        mechanism: MECHANISM_EXECUTOR,
        cell: &LC_CELL,
    }];

    /// `(row, rule, measured, declared, record, react)` of one `route_judge`
    /// call after the output was published once.
    #[allow(clippy::type_complexity)]
    fn complete(end_us: u64) -> Vec<(usize, &'static str, u32, u32, bool, bool)> {
        let mut before = [0u32; MAX_MONITORS];
        before[0] = LC_CELL.count.load(Ordering::Relaxed);
        LC_CELL.count.fetch_add(1, Ordering::Relaxed);
        let mut out = Vec::new();
        route_judge(&LC_TABLE, &before, end_us, |row, v, record, react| {
            assert_eq!(v.fqn, "/n/late");
            out.push((row, v.rule, v.measured, v.declared, record, react));
        });
        out
    }

    fn lc_overdue(now_us: u64) -> usize {
        let mut n = 0;
        route_overdue(&LC_TABLE, now_us, |_, _, _| n += 1);
        n
    }

    /// phase-503 -- a supervised route whose one long callback publishes the
    /// output after the deadline, before the executor's overdue check could
    /// run: the completion reports the deadline miss and requests the
    /// reaction, once per take; a deadline already caught by the check is not
    /// reported again at completion; an on-time completion reports nothing.
    #[test]
    fn a_late_completion_is_a_deadline_miss_once() {
        route_bind(&LC_TABLE, "/in", 0);
        // Late completion, no overdue check in between (the callback held the
        // spin thread): the latency verdict, plus one deadline verdict that
        // asks for the reaction.
        route_take(&LC_TABLE, 0, 1_000_000);
        assert_eq!(
            complete(1_327_000),
            [
                (0, "route-latency-runtime", 327, 149, true, false),
                (0, "route-deadline-runtime", 327, 149, true, true),
            ]
        );
        assert_eq!(LC_CELL.route.load(Ordering::Relaxed) & ROUTE_PENDING, 0);
        assert_ne!(LC_CELL.route.load(Ordering::Relaxed) & ROUTE_VIOLATED, 0);
        // The take was answered: the overdue check has nothing left.
        assert_eq!(lc_overdue(1_400_000), 0, "no second verdict");
        // Late again while still marked: the reaction again, no record.
        route_take(&LC_TABLE, 0, 2_000_000);
        assert_eq!(
            complete(2_200_000),
            [(0, "route-deadline-runtime", 200, 149, false, true)]
        );
        // On time: nothing, and the mark clears.
        route_take(&LC_TABLE, 0, 3_000_000);
        assert!(complete(3_100_000).is_empty());
        assert_eq!(LC_CELL.route.load(Ordering::Relaxed) & ROUTE_VIOLATED, 0);
        // The deadline already fired (the check ran in time, or the timer
        // mechanism's): the late output that follows judges nothing.
        route_take(&LC_TABLE, 0, 4_000_000);
        assert_eq!(lc_overdue(4_150_000), 1);
        assert!(
            complete(4_327_000).is_empty(),
            "no second call at completion"
        );
        // Exactly at the deadline counts as overdue, as in route_overdue;
        // within the budget and before it does not.
        route_take(&LC_TABLE, 0, 5_000_000);
        let at = complete(5_149_000);
        assert_eq!(at.len(), 1);
        assert_eq!(at[0].1, "route-deadline-runtime");
        route_take(&LC_TABLE, 0, 6_000_000);
        assert!(complete(6_148_999).is_empty());
    }
}

/// phase-462 W5b -- the three admission outcomes, decided from the backend's
/// own mask, and the arrival evidence an armed row reads.
#[cfg(test)]
mod unserved_deadline_tests {
    use super::*;
    use nros_rmw::{QoSPolicyMask, QoSProfile};

    static CELL: SubMonitorCell = SubMonitorCell::new();
    static ROWS: [AgeMonitorSpec; 1] = [AgeMonitorSpec {
        topic: "/scan",
        fqn: "/h/scan",
        max_latency_ms: 0,
        max_outage_ms: 0,
        discovery_allowance_ms: 0,
        deadline_ms: 50,
        cell: &CELL,
    }];
    const ALL: QoSPolicyMask = QoSPolicyMask(u32::MAX);
    const NO_DEADLINE: QoSPolicyMask = QoSPolicyMask(!QoSPolicyMask::DEADLINE.0);

    fn with_deadline(ms: u32) -> QoSProfile {
        QoSProfile {
            deadline_ms: ms,
            ..QoSProfile::default()
        }
    }

    #[test]
    fn a_backend_that_honours_a_deadline_it_was_given_judges_it() {
        let (qos, row) = admit_contract_deadline(with_deadline(50), ALL, &ROWS, "/scan");
        assert_eq!((qos.deadline_ms, row.is_none()), (50, true));
    }

    #[test]
    fn an_unserved_contract_deadline_is_stripped_and_armed() {
        let (qos, row) = admit_contract_deadline(with_deadline(50), NO_DEADLINE, &ROWS, "/scan");
        assert_eq!(qos.deadline_ms, 0, "stripped, so create does not refuse it");
        assert_eq!(row.map(|r| r.fqn), Some("/h/scan"));
    }

    #[test]
    fn a_deadline_never_handed_to_the_backend_is_armed() {
        let (qos, row) = admit_contract_deadline(QoSProfile::default(), ALL, &ROWS, "/scan");
        assert_eq!((qos.deadline_ms, row.is_some()), (0, true));
    }

    /// The negative controls: the caller's OWN different deadline is left for
    /// the backend to refuse by name, and a topic with no row is untouched.
    #[test]
    fn a_callers_own_deadline_and_an_uncontracted_topic_are_left_alone() {
        let (qos, _) = admit_contract_deadline(with_deadline(20), NO_DEADLINE, &ROWS, "/scan");
        assert_eq!(qos.deadline_ms, 20);
        let (qos, row) = admit_contract_deadline(with_deadline(50), NO_DEADLINE, &ROWS, "/other");
        assert_eq!((qos.deadline_ms, row.is_none()), (50, true));
    }

    #[test]
    fn readiness_credits_only_the_armed_slot_and_unbind_disarms() {
        static C: SubMonitorCell = SubMonitorCell::new();
        static T: [AgeMonitorSpec; 1] = [AgeMonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            max_latency_ms: 0,
            max_outage_ms: 0,
            discovery_allowance_ms: 0,
            deadline_ms: 10,
            cell: &C,
        }];
        use crate::executor::slot_mask::SlotMask;
        credit_arrivals(&T, SlotMask::bit(3));
        assert_eq!(C.arrivals.load(Ordering::Relaxed), 0, "not armed");
        C.deadline_slot.store(4, Ordering::Relaxed);
        credit_arrivals(&T, SlotMask::bit(2));
        credit_arrivals(&T, SlotMask::bit(3));
        assert_eq!(C.arrivals.load(Ordering::Relaxed), 1);
        deadline_unbind(&T, 2);
        assert_eq!(C.deadline_slot.load(Ordering::Relaxed), 4, "another slot");
        deadline_unbind(&T, 3);
        assert_eq!(C.deadline_slot.load(Ordering::Relaxed), 0);
    }

    // Issue 2541.
    /// A row armed on a slot past 64 is credited by that slot's bit, and
    /// never by the slot 64 below it.
    #[test]
    fn readiness_credits_a_slot_past_64_by_its_own_bit() {
        use crate::executor::slot_mask::SlotMask;
        static C: SubMonitorCell = SubMonitorCell::new();
        static T: [AgeMonitorSpec; 1] = [AgeMonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            max_latency_ms: 0,
            max_outage_ms: 0,
            discovery_allowance_ms: 0,
            deadline_ms: 10,
            cell: &C,
        }];
        C.deadline_slot.store(101, Ordering::Relaxed);
        credit_arrivals(&T, SlotMask::bit(36));
        assert_eq!(C.arrivals.load(Ordering::Relaxed), 0, "slot 36 is not 100");
        credit_arrivals(&T, SlotMask::bit(100));
        assert_eq!(C.arrivals.load(Ordering::Relaxed), 1);
    }

    /// An armed deadline-only row judges arrivals over the deadline; fed, it
    /// stays quiet. Unarmed, the same row judges nothing at all.
    #[test]
    fn an_armed_deadline_row_judges_arrivals_over_its_window() {
        static C: SubMonitorCell = SubMonitorCell::new();
        let spec = AgeMonitorSpec {
            topic: "/t",
            fqn: "/n/t",
            max_latency_ms: 0,
            max_outage_ms: 0,
            discovery_allowance_ms: 0,
            deadline_ms: 10,
            cell: &C,
        };
        let mut st = AgeState::default();
        assert!(check_outage(&spec, &mut st, Some(1_000_000)).is_none());
        assert!(
            check_outage(&spec, &mut st, Some(1_050_000)).is_none(),
            "unarmed"
        );
        C.deadline_slot.store(1, Ordering::Relaxed);
        let mut st = AgeState::default();
        assert!(
            check_outage(&spec, &mut st, Some(2_000_000)).is_none(),
            "opens"
        );
        C.arrivals.store(1, Ordering::Relaxed);
        assert!(
            check_outage(&spec, &mut st, Some(2_020_000)).is_none(),
            "fed"
        );
        let v = check_outage(&spec, &mut st, Some(2_040_000)).expect("silent past 10 ms");
        assert_eq!((v.rule, v.declared), ("silence-runtime", 10));
    }
}

// GitHub #6731.
#[cfg(test)]
mod log_floor {
    use super::{AtomicU32, RULE_IDS, log_due, quantity_names};

    #[test]
    fn a_rule_is_logged_at_its_1st_2nd_4th_8th_verdict_and_each_rule_counts_alone() {
        let logged: [AtomicU32; RULE_IDS.len() + 1] =
            [const { AtomicU32::new(0) }; RULE_IDS.len() + 1];
        let mut lines = [0u32; 8];
        let mut k = 0;
        for _ in 0..20 {
            if let Some(n) = log_due(&logged, "timer-overrun-runtime") {
                lines[k] = n;
                k += 1;
            }
        }
        assert_eq!(&lines[..k], &[1, 2, 4, 8, 16]);
        // Another rule is not thinned by the first one's count.
        assert_eq!(log_due(&logged, "max-latency-runtime"), Some(1));
        // An unknown rule has slot 0 of its own, and is logged the first time.
        assert_eq!(log_due(&logged, "not-a-rule"), Some(1));
    }

    #[test]
    fn a_timer_overrun_says_dropped_and_tolerated_not_measured_and_declared() {
        assert_eq!(
            quantity_names("timer-overrun-runtime"),
            ("dropped", "tolerated")
        );
        assert_eq!(
            quantity_names("max-latency-runtime"),
            ("measured", "declared")
        );
    }
}

#[cfg(test)]
mod miss_window_tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    const DEADLINE_US: u32 = 1_000;
    const MET: Option<u32> = Some(DEADLINE_US);
    const MISS: Option<u32> = Some(DEADLINE_US + 1);

    fn row(
        cell: &'static MissWindowCell,
        in_window: Option<(u32, u32)>,
        consecutive: Option<u32>,
    ) -> [MissWindowSpec; 1] {
        [MissWindowSpec {
            callback: "/ctl/step",
            trigger: MissTrigger::TimerPeriodUs(10_000),
            deadline_us: DEADLINE_US,
            in_window,
            consecutive,
            cell,
        }]
    }

    /// Run `jobs` through a row bound to slot 0; the index of each job that
    /// reported, with its rule.
    fn run(table: &[MissWindowSpec], jobs: &[Option<u32>]) -> Vec<(usize, &'static str, u32)> {
        miss_window_bind(table, MissRegistration::Timer(10_000), 0);
        let mut out = Vec::new();
        for (n, r) in jobs.iter().enumerate() {
            miss_window_judge(table, 0, *r, |v| out.push((n, v.rule, v.measured)));
        }
        out
    }

    #[test]
    fn a_window_with_one_miss_past_m_reports_on_that_job() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((2, 5)), None);
        // 2 / 5: the third miss inside five jobs is job 4.
        let got = run(&table, &[MISS, MET, MISS, MET, MISS]);
        assert_eq!(got, [(4, "miss-window-runtime", 3)]);
    }

    #[test]
    fn a_window_with_m_misses_is_not_reported() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((2, 5)), None);
        let got = run(&table, &[MISS, MET, MET, MISS, MET, MET, MET, MISS, MET]);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn old_misses_age_out_of_the_window() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((1, 3)), None);
        // Misses three jobs apart never share a window of three; the next two
        // misses, two jobs apart, do.
        let got = run(&table, &[MISS, MET, MET, MISS, MET, MET, MISS, MET, MISS]);
        assert_eq!(got, [(8, "miss-window-runtime", 2)]);
    }

    #[test]
    fn an_exceeded_window_reports_once_until_it_is_back_within_m() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((1, 3)), None);
        let got = run(&table, &[MISS, MISS, MISS, MET, MET, MET, MISS, MISS]);
        assert_eq!(
            got,
            [(1, "miss-window-runtime", 2), (7, "miss-window-runtime", 2)]
        );
    }

    #[test]
    fn a_full_64_job_window_counts_all_of_it() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((1, 64)), None);
        let mut jobs = std::vec![MET; 64];
        jobs[0] = MISS;
        jobs[63] = MISS;
        assert_eq!(run(&table, &jobs), [(63, "miss-window-runtime", 2)]);
    }

    #[test]
    fn a_run_past_c_consecutive_misses_reports_once_per_run() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, None, Some(2));
        let got = run(
            &table,
            &[
                MISS, MISS, MET, MISS, MISS, MISS, MISS, MET, MISS, MISS, MISS,
            ],
        );
        assert_eq!(
            got,
            [
                (5, "miss-consecutive-runtime", 3),
                (10, "miss-consecutive-runtime", 3)
            ]
        );
    }

    #[test]
    fn a_job_with_no_response_counts_as_met() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, Some((1, 4)), Some(1));
        // An unmeasured job breaks the run and fills a window place.
        let got = run(&table, &[MISS, None, None, None, MISS]);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn only_the_bound_slot_is_judged() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = row(&CELL, None, Some(0));
        miss_window_bind(&table, MissRegistration::Timer(20_000), 1);
        miss_window_bind(&table, MissRegistration::Topic("/ctl"), 2);
        miss_window_bind(&table, MissRegistration::Timer(10_000), 3);
        assert_eq!(CELL.binding(), MissBinding::Slot(3));
        let mut n = 0;
        miss_window_judge(&table, 1, MISS, |_| n += 1);
        assert_eq!(n, 0);
        miss_window_judge(&table, 3, MISS, |_| n += 1);
        assert_eq!(n, 1);
        miss_window_unbind(&table, 3);
        assert_eq!(CELL.binding(), MissBinding::Unbound);
    }

    #[test]
    fn a_trigger_two_registrations_match_is_never_judged() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let table = [MissWindowSpec {
            trigger: MissTrigger::Topic("/scan"),
            ..row(&CELL, None, Some(0))[0]
        }];
        let topic = std::string::String::from("/scan");
        miss_window_bind(&table, MissRegistration::Topic(&topic), 2);
        miss_window_bind(&table, MissRegistration::Topic(&topic), 4);
        assert_eq!(CELL.binding(), MissBinding::Ambiguous);
        let mut n = 0;
        for slot in [2, 4] {
            miss_window_judge(&table, slot, MISS, |_| n += 1);
        }
        assert_eq!(n, 0);
        miss_window_unbind(&table, 2);
        assert_eq!(CELL.binding(), MissBinding::Ambiguous);
    }

    #[test]
    fn a_row_no_registration_watches_is_named_with_why() {
        static TIMER: MissWindowCell = MissWindowCell::new();
        static TOPIC: MissWindowCell = MissWindowCell::new();
        static TWICE: MissWindowCell = MissWindowCell::new();
        static BOUND: MissWindowCell = MissWindowCell::new();
        let base = row(&TIMER, None, Some(0))[0];
        let table = [
            base,
            MissWindowSpec {
                callback: "/wh/scan",
                trigger: MissTrigger::Topic("/scan"),
                cell: &TOPIC,
                ..base
            },
            MissWindowSpec {
                callback: "/wh/twice",
                trigger: MissTrigger::Topic("/twice"),
                cell: &TWICE,
                ..base
            },
            MissWindowSpec {
                callback: "/wh/bound",
                trigger: MissTrigger::TimerPeriodUs(20_000),
                cell: &BOUND,
                ..base
            },
        ];
        miss_window_bind(&table, MissRegistration::Topic("/twice"), 1);
        miss_window_bind(&table, MissRegistration::Topic("/twice"), 2);
        miss_window_bind(&table, MissRegistration::Timer(20_000), 3);
        let got: Vec<_> = miss_window_unwatched(&table).collect();
        assert_eq!(
            got,
            [
                ("/ctl/step", "no matching timer period registered"),
                ("/wh/scan", "no matching subscription topic registered"),
                ("/wh/twice", "two registrations match"),
            ]
        );
    }

    #[test]
    fn a_row_that_cannot_be_judged_is_refused() {
        static CELL: MissWindowCell = MissWindowCell::new();
        let ok = row(&CELL, Some((1, 64)), None)[0];
        assert_eq!(check_miss_window(&ok), Ok(()));
        let no_deadline = MissWindowSpec {
            deadline_us: 0,
            ..ok
        };
        let no_rule = MissWindowSpec {
            in_window: None,
            ..ok
        };
        let too_long = MissWindowSpec {
            in_window: Some((1, MAX_MISS_WINDOW + 1)),
            ..ok
        };
        let empty = MissWindowSpec {
            in_window: Some((0, 0)),
            ..ok
        };
        for bad in [no_deadline, no_rule, too_long, empty] {
            let e = check_miss_window(&bad).unwrap_err();
            assert_eq!(e.callback, "/ctl/step");
        }
    }

    #[test]
    fn the_miss_rules_are_appended_and_read_as_misses() {
        assert_eq!(rule_code("qos-deadline-runtime"), 18);
        assert_eq!(rule_code("miss-window-runtime"), 19);
        assert_eq!(rule_code("miss-consecutive-runtime"), 20);
        assert_eq!(
            quantity_names("miss-window-runtime"),
            ("missed", "tolerated")
        );
        assert_eq!(
            quantity_names("miss-consecutive-runtime"),
            ("missed", "tolerated")
        );
    }
}
