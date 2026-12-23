//! Deferred dispatch for a hand-written host (the **Defer** part of the
//! lowest framework support tier).
//!
//! A host that schedules work by priority (RTIC, a work queue, an RTOS task
//! per callback class) wants the executor to find out WHAT is ready, and to
//! run it LATER, in a task the host picks. Until this module the only form of
//! that was the per-node `__nros_node_<pkg>_on_callback` slot ABI that
//! `nros::node!` emitted, so a caller that did not go through the macros could
//! not use it. (Nothing ever filled or drained that registry, and it was
//! retired.)
//!
//! The shape is three calls on [`Executor`], with no macro-private type:
//!
//! 1. [`Executor::set_deferred`] marks one registered callback (by the
//!    [`HandleId`] its registration returned) as deferred. The spin never runs
//!    it inline again.
//! 2. [`Executor::set_defer_notifier`] installs a plain
//!    `fn(ctx, HandleId)`. When a deferred callback becomes ready, the spin
//!    ENQUEUES it and calls the notifier once, so the host can pend the task
//!    that will run it. The notifier runs on the spinning thread, inside the
//!    pass: it must not block and cannot reach the executor.
//! 3. The host drains from its own task: [`Executor::run_deferred`] runs every
//!    queued callback, [`Executor::run_deferred_handle`] runs one (for a host
//!    that maps callbacks onto tasks of different priorities).
//!
//! The queue is one bit per callback slot (a `SlotMask`, which names every
//! slot the callback table can hold, `MAX_CALLBACK_SLOTS`), so it allocates nothing
//! and an enqueue of a callback that is already queued is a no-op: the
//! callback runs once per drain, and takes what one dispatch takes. Data left
//! behind is found by the next spin, which queues the callback again.
//!
//! Timers cannot be deferred. A timer's readiness is decided INSIDE its
//! dispatch (it consumes the spin's elapsed time there), so there is nothing
//! to enqueue ahead of running it; [`Executor::set_deferred`] refuses one.

use super::{
    arena::EntryKind,
    slot_mask::SlotMask,
    spin::Executor,
    types::{DeferNotify, HandleId, SpinOnceResult, Took},
};

impl<'s> Executor<'s> {
    /// Defer (or stop deferring) one registered callback.
    ///
    /// A deferred callback is never run by `spin_once` / `spin_some`: when it
    /// is ready the spin queues it and calls the notifier from
    /// [`set_defer_notifier`](Self::set_defer_notifier), and it runs when the
    /// host calls [`run_deferred`](Self::run_deferred) or
    /// [`run_deferred_handle`](Self::run_deferred_handle).
    ///
    /// Returns `false`, changing nothing, when `id` names no live callback,
    /// names a timer (see the module docs), or names a subscription with a
    /// requested deadline ([`register_subscription_deadline`](Self::register_subscription_deadline)):
    /// the deadline restarts at each take, and a take in a host task happens
    /// at a time nothing states, so no analysis of the image could bound when
    /// the deadline fires. Turning deferral OFF also drops
    /// the callback from the queue; it stays ready, so the next spin runs it
    /// inline.
    ///
    /// A deferred callback takes no part in the spin's trigger
    /// ([`set_trigger`](Self::set_trigger)): it is neither "ready" for
    /// `Trigger::Any` nor required by `Trigger::All`.
    pub fn set_deferred(&mut self, id: HandleId, deferred: bool) -> bool {
        let Some(slot) = self.resolve_handle(id) else {
            return false;
        };
        let Some(meta) = self.entries.get(slot).and_then(|e| e.as_ref()) else {
            return false;
        };
        if matches!(meta.kind, EntryKind::Timer) {
            return false;
        }
        // GitHub #7573 -- the deadline restarts at each take; deferred, the
        // take moves into a host task with no stated timing.
        if deferred && self.has_kept_deadline(slot) {
            nros_log::log_error!(
                nros_log::get_logger("nros_node"),
                "refused to defer a subscription with a requested deadline: the host task \
                 would take its messages at a time nothing states, so the deadline's \
                 restart could not be bounded; keep the subscription inline"
            );
            return false;
        }
        if deferred {
            self.deferred_mask.set(slot);
        } else {
            self.deferred_mask.clear(slot);
            self.deferred_pending.clear(slot);
        }
        true
    }

    /// Whether `id` names a deferred callback.
    pub fn is_deferred(&self, id: HandleId) -> bool {
        self.resolve_handle(id)
            .is_some_and(|slot| self.deferred_mask.test(slot))
    }

    /// Install the notifier the spin calls when it queues a deferred
    /// callback, with the context it is called with. Replaces any earlier
    /// notifier.
    ///
    /// Called once per queueing: a callback that is already queued is not
    /// queued (or notified) again until a drain has run it. With no notifier
    /// the queue still fills, and the host can poll
    /// [`has_deferred`](Self::has_deferred).
    ///
    /// `ctx` is handed back verbatim and never dereferenced by the executor;
    /// whatever it points to must stay valid while the notifier is installed.
    pub fn set_defer_notifier(&mut self, notify: DeferNotify, ctx: *mut core::ffi::c_void) {
        self.defer_notify = Some((notify, ctx));
    }

    /// Remove the notifier. Deferred callbacks keep being queued.
    pub fn clear_defer_notifier(&mut self) {
        self.defer_notify = None;
    }

    /// Whether any deferred callback is queued and waiting for a drain.
    pub fn has_deferred(&self) -> bool {
        !self.deferred_pending.is_empty()
    }

    /// Whether the deferred callback `id` is queued.
    pub fn is_deferred_pending(&self, id: HandleId) -> bool {
        self.resolve_handle(id)
            .is_some_and(|slot| self.deferred_pending.test(slot))
    }

    /// Run every queued deferred callback once, in slot (registration)
    /// order, and empty the queue. The counts are `spin_once`'s.
    ///
    /// Call this from the host task that owns deferred work. It does no I/O
    /// and never waits: a callback that finds no data (it was taken some
    /// other way) is an `Ok(false)` dispatch, counted as nothing.
    pub fn run_deferred(&mut self) -> SpinOnceResult {
        let mut result = SpinOnceResult::new();
        self.reap_deferred_releases();
        for slot in self.deferred_pending.iter_ones() {
            self.dispatch_deferred_slot(slot, &mut result);
        }
        result
    }

    /// Run the deferred callback `id` once if it is queued. Returns whether it
    /// ran (`false` when it was not queued or `id` names no live callback).
    ///
    /// For a host that maps deferred callbacks onto tasks of different
    /// priorities: the notifier says which one is ready, and the task that
    /// owns it runs exactly that one.
    pub fn run_deferred_handle(&mut self, id: HandleId) -> bool {
        let Some(slot) = self.resolve_handle(id) else {
            return false;
        };
        self.reap_deferred_releases();
        let mut result = SpinOnceResult::new();
        self.dispatch_deferred_slot(slot, &mut result)
    }

    /// The spin's half: move every deferred bit of `ready` into the queue,
    /// notify the newly queued ones, and return what is left for the spin to
    /// dispatch inline.
    pub(crate) fn defer_ready(&mut self, ready: SlotMask) -> SlotMask {
        let deferred = ready & self.deferred_mask;
        if deferred.is_empty() {
            return ready;
        }
        let fresh = deferred.and_not(self.deferred_pending);
        self.deferred_pending |= deferred;
        if let Some((notify, ctx)) = self.defer_notify {
            for slot in fresh.iter_ones() {
                notify(ctx, self.handle_for(slot));
            }
        }
        ready.and_not(self.deferred_mask)
    }

    /// Forget a slot's deferral when its entry is released, so the slot's
    /// next occupant starts inline and unqueued.
    pub(crate) fn forget_deferred(&mut self, slot: usize) {
        self.deferred_mask.clear(slot);
        self.deferred_pending.clear(slot);
    }

    fn dispatch_deferred_slot(&mut self, slot: usize, result: &mut SpinOnceResult) -> bool {
        if !self.deferred_pending.test(slot) {
            return false;
        }
        // Held: its release is pending (it never runs again) or its callback
        // is already running below us. Either way not now; a held slot that
        // still has data is queued again by the next spin.
        if Self::slot_held(self.slot_tags, slot) {
            return false;
        }
        self.deferred_pending.clear(slot);
        let Some(meta) = self.entries.get(slot).and_then(|e| e.as_ref()) else {
            return false;
        };
        let kind = meta.kind;
        let try_process = meta.try_process;
        // SAFETY: `meta.offset` is this live entry's arena slot, written by its
        // registration; `try_process` matches the entry's concrete type.
        let data_ptr = unsafe { (self.arena.as_mut_ptr() as *mut u8).add(meta.offset) };
        Self::begin_dispatch(self.slot_tags, slot);
        // #6328 -- timed for the callback's counters, as the spin's dispatch
        // is; the readiness stamp was taken when the spin deferred it.
        let clock = self.clock_us_fn;
        let start_us = clock.map(|c| c());
        // SAFETY: as the spin's own dispatch: `data_ptr` is the live entry
        // `try_process` was registered for, and nothing else runs it (the slot
        // is marked dispatching). `delta_us` is only read by a timer, which
        // cannot be deferred, so 0 is never observed.
        let mut processed = unsafe { try_process(data_ptr, 0, slot as u8) };
        // GitHub #7561 -- a burst runs one message per call, as in the spin's
        // dispatch: each message ends its own job. The entry answers a later
        // call from what its first call buffered, or up to its bound.
        let mut job_ends: heapless::Vec<u64, { super::arena::IN_PLACE_DRAIN_LIMIT }> =
            heapless::Vec::new();
        let mut later_jobs = 0usize;
        // GitHub #7573 -- the start of the last call that took a message.
        let mut take_us = start_us;
        if self.burst_mask.test(slot)
            && matches!(kind, EntryKind::Subscription)
            && matches!(processed, Ok(true))
        {
            loop {
                let end = start_us.and(clock).map(|c| c());
                let next = super::arena::BURST_NEXT | (later_jobs as u64 + 1);
                // SAFETY: as the first call above.
                match unsafe { try_process(data_ptr, next, slot as u8) } {
                    Ok(true) => {
                        // Read before this call: its own start.
                        take_us = end;
                        if let Some(end) = end {
                            // Full: the rest is counted with its last job.
                            let _ = job_ends.push(end);
                        }
                        later_jobs += 1;
                    }
                    Ok(false) => break,
                    Err(e) => {
                        // As one call that failed part-way answered.
                        processed = Err(e);
                        break;
                    }
                }
            }
        }
        let end_us = start_us.and(clock).map(|c| c());
        // GitHub #7573 -- a deferred take re-arms its subscription's deadline
        // too, as the spin's own dispatch does: from the start of the last
        // call that took a message (a burst's later call, or this dispatch).
        if (matches!(processed, Ok(true)) || later_jobs > 0)
            && matches!(kind, EntryKind::Subscription)
            && self.deadline_entries != 0
            && let Some(at) = take_us
        {
            self.rearm_subscription_deadlines(slot, at);
        }
        // #6572 -- judged on its response, from when the spin first found it
        // ready (it was judged on nothing before). A deferred job is never a
        // timer, so it has no exact release. `Skip`'s containment belongs to
        // the spin's drain; here a miss is reported and acted on.
        let mut misses: heapless::Vec<
            super::monitor::Violation,
            { super::monitor::MAX_VIOLATIONS },
        > = heapless::Vec::new();
        let mut skip = 0u64;
        if later_jobs == 0 {
            self.finish_job(
                slot,
                matches!(processed, Ok(true)),
                start_us.zip(end_us),
                None,
                &mut misses,
                &mut skip,
            );
        } else {
            // Each later message from the slot's first readiness, never
            // from its own call: a response is never short.
            let stamp = self
                .callback_counters
                .get(slot)
                .and_then(|c| c.ready_at())
                .or(start_us);
            let mut from = start_us;
            let ends = job_ends.iter().copied().map(Some).chain([end_us]);
            for (k, to) in ends.take(later_jobs + 1).enumerate() {
                if k > 0
                    && let (Some(c), Some(stamp)) = (self.callback_counters.get_mut(slot), stamp)
                {
                    c.mark_burst_ready(stamp);
                }
                self.finish_job(slot, true, from.zip(to), None, &mut misses, &mut skip);
                from = to;
            }
            // Messages with no end stamp of their own (no clock, or past
            // the stamps kept): counted, and spanned by the last timed job.
            for _ in job_ends.len()..later_jobs {
                self.finish_job(slot, true, None, None, &mut misses, &mut skip);
            }
        }

        for v in misses {
            self.violations.record(v);
        }
        self.finish_dispatch(slot, Took::of(&processed));
        // One dispatch takes what one call takes; an attributed slot is asked
        // `has_data` again next spin, exactly as the inline drain arranges.
        #[cfg(all(feature = "alloc", feature = "rmw-cffi"))]
        {
            self.entity_recheck |= SlotMask::bit(slot) & self.entity_attributed;
        }
        match processed {
            Ok(true) => match kind {
                EntryKind::Subscription => result.subscriptions_processed += 1,
                EntryKind::Service
                | EntryKind::ServiceClient
                | EntryKind::ActionServer
                | EntryKind::ActionClient => result.services_handled += 1,
                EntryKind::Timer => result.timers_fired += 1,
                EntryKind::GuardCondition | EntryKind::Device | EntryKind::Deadline => {}
            },
            Ok(false) => {}
            Err(_) => match kind {
                EntryKind::Subscription => result.subscription_errors += 1,
                EntryKind::Service
                | EntryKind::ServiceClient
                | EntryKind::ActionServer
                | EntryKind::ActionClient => result.service_errors += 1,
                EntryKind::Timer
                | EntryKind::GuardCondition
                | EntryKind::Device
                | EntryKind::Deadline => {}
            },
        }
        true
    }
}
