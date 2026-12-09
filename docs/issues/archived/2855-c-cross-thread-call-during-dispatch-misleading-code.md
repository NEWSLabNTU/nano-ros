---
id: 2855
title: "In C, a call from another thread while a callback runs answers NOT_INIT or REENTRANT, which read as the wrong failure"
status: migrated
type: bug
severity: low
area: [c-api, executor]
related: [phase-573]
found: 2026-11-23
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5771
---

**Remaining (2026-12-05):** finding 2. Blocker: no C lock-install API exists or is planned; finding 1 landed in ddb2f22cd8.

## What
Two findings from the phase-573 W3 review, both about a C call made from
thread B while thread A's executor pass runs a callback:

1. **Action client.** While a client's callback runs in A's window, an
   `rclc_action_*` call on that client from B finds the entry running
   elsewhere (`running_elsewhere`, `spin.rs`), which `arena_core_mut` answers
   as `None`, so B gets `RCL_RET_NOT_INIT`. An rclc caller reads that as "not
   registered" and does not retry, though a retry after the callback returns
   would succeed.
2. **The in-callback flag.** `rclc_service_*` / `rclc_client_*` callers build
   `&mut *header` / `&*header` to the executor header and then call
   `refuse_in_dispatch`, unlocked, while the spinning thread writes
   `in_dispatch`. The raw-place read W3 introduced buys nothing at those
   sites, and the read is not synchronised. The flag is also executor-wide,
   so B's call is refused `REENTRANT` although B is in no callback.

## Fix direction
- A distinct answer for "busy in another thread's callback" (or a wait for the
  window to close), never NOT_INIT.
- Read the flag under the executor's lock, and per thread: the lock's thread
  identity already tells the owning pass's thread from a caller.

## Acceptance
A cross-thread test in each case: B's call during A's callback returns a code
that says busy (or succeeds after the window), and B is never told
`REENTRANT` for a callback it is not in.

## Status (2026-11-25)
**Finding 1 is fixed.** The executor reports whether an entry's callback is
running on another thread (`entry_busy_elsewhere`, `spin.rs`), and every
`rclc_action_*` client call that used to answer `RCL_RET_NOT_INIT` for that
case now answers `RCLC_RET_TRY_AGAIN`. `RCL_RET_NOT_INIT` is kept for a handle
that names no live client. Test:
`p9b_windows::an_entry_running_in_another_threads_window_reads_busy_not_missing`.

**Finding 2 stays open, deliberately.** It cannot happen in C today: nros-c has
no API that installs an executor lock (only `nros_cpp_executor_set_lock` and the
Rust `levels.rs` do), so a C `rclc_executor_t` always has one thread, and the
flag that thread reads is its own. A locked, per-thread read was written and
then dropped. With no live caller it could only be tested through a Rust-side
test seam, and a guard nothing reaches drifts. The C acceptance test cannot be
written either, for the same reason.

**Follow-up, tied to a C lock-install API:** when C gains a way to install a
lock (so a second thread can call into a spinning executor), the same change
must make `refuse_in_dispatch` (`nros-c/src/executor.rs`) read `in_dispatch`
under that lock. Owned passes hold the recursive lock across callbacks, so the
callback's own thread re-enters it and reads `true` (refused), and any other
thread waits for the pass to end and reads `false`. That change needs the
cross-thread acceptance test above, in C.

## Blocked (2026-11-28): no C lock-install API exists or is planned

Finding 2 cannot be fixed or tested until C code can install an executor
lock on an `rclc_executor_t`, and no phase plans that API. The executor's
lock is installed today only by the C++ context
(`nros_cpp_executor_set_lock`) and by the board level runners: RFC-0108's
"As built in P10" table of runners, each with its lock and thread identity
([RFC-0108](../../design/0108-executor-preemption-levels.md)). None of those
reaches an `rclc_executor_t` that the C API opened, so a second thread
cannot call into a spinning C executor.

So the issue stays open, and is not in the unowned bug queue. It unblocks
when a phase plans a C lock-install API. That phase must carry this issue's
two parts together: `refuse_in_dispatch` reading `in_dispatch` under the
lock, and the cross-thread C acceptance test.
