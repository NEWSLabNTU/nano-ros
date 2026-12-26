#!/usr/bin/env python3
"""#6820 R7 -- every call into user code inside the executor's hold is classified.

The response-time analysis charges what the executor runs while it holds its
lock: the callbacks, the pass tail's pieces, the contract monitors' reaction
hook and the executor's own chores (RFC-0150 S7.R1, S7.R1-tail,
S7.R1-load). User code reaches the executor through function pointers and
stored closures, so a new call through one is a new cost the analysis does
not count until somebody classifies it. This gate lists every such call site
in the modules that hold the lock (every non-test module of nros-node's
`executor/`, and `nros`'s `node_runtime.rs`) and fails on one SITES does not
classify.

A call site is a call whose callee is not a named function: a parenthesised
expression (`(meta.try_process)(..)`, `(slot.tick)(..)`), or a local or
parameter called by name (`f(&ev, ctx)`, `hook(ctx, arg, self)`; only a
lowercase name, which Rust's naming makes every local). Calls in
`#[cfg(test)]` modules are not read. A site is keyed by its file, its
enclosing function and its callee text, never by line, so moving code does
not move the ledger; two calls with the same key are one entry with a count.

Each entry states its class:

  callback      a registered callback's own dispatch (its C, S7.R1)
  tail-piece    a pass-tail piece: a component tick, a parameter or
                lifecycle request (S7.R1-tail, S7.R1-load)
  reaction-hook the contract monitors' reaction hook (#6714)
  chore         the executor's own work, or a call into nano-ros code
                reached through a pointer (a has-data probe, a drop glue)
  outside-hold  runs with the lock not held (registration, teardown)
  refused       user code under the lock the analysis does not charge, and
                does not need to: the metadata probe reports it, and the
                analysis leaves every level of its core a gap. Its reason
                names the `ExecutorPass::<fact>` it is reported through,
                which must exist
  uncharged     user code under the lock the analysis does not count yet;
                its reason names the tracking issue

and why. A site no entry names fails, and so does an entry that names no
site, so the ledger and the code move together.

  python3 scripts/check/check-hold-user-calls.py [--list | --self-test]
"""

from __future__ import annotations

import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# The files whose code runs under the executor's hold: every module of the
# executor (one fixed directory, listed, never a tree walk), and the runtime
# that ticks the components (`run_ticks_for`). A test module is not read.
EXECUTOR = "packages/core/nros-node/src/executor"
SPIN = f"{EXECUTOR}/spin.rs"
RUNTIME = "packages/api/nros/src/node_runtime.rs"


def executor_files() -> tuple[str, ...]:
    """The executor's tracked modules, from the index (never a walk)."""
    listed = subprocess.run(
        ["git", "-C", str(ROOT), "ls-files", "--", f"{EXECUTOR}/*.rs"],
        capture_output=True, text=True, check=True,
    ).stdout.split()
    return tuple(
        p for p in sorted(listed)
        if not (p.endswith("/tests.rs") or p.endswith("_tests.rs"))
    ) + (RUNTIME,)


FILES = executor_files()


def E(name: str) -> str:
    """An executor module's path."""
    return f"{EXECUTOR}/{name}"


CLASSES = (
    "callback", "tail-piece", "reaction-hook", "chore", "outside-hold", "refused", "uncharged",
)

# Where the `ExecutorPass` facts a `refused` site is reported through are
# declared.
EXECUTOR_PASS = "packages/core/nros-orchestration-ir/src/rta/executors.rs"

# (file, enclosing function, callee): (class, count, why). A class may name
# two (`callback|tail-piece`) when one site runs both; `uncharged` names the
# tracking issue of user code the analysis does not count yet.
SITES: dict[tuple[str, str, str], tuple[str, int, str]] = {
    (RUNTIME, "drain_timer_ops", "f"): ("chore", 1, "`apply_timer_ops`'s closure: hands a tick's queued timer ops to the executor"),
    (RUNTIME, "for_each_active_goal", "visit"): ("tail-piece", 1, "a component's own closure, called from its `tick` through `TickCtx`"),
    (RUNTIME, "out_of_line", "f"): ("outside-hold", 1, "one arm of `create_entity`: registration, before the executor spins"),
    (RUNTIME, "try_with_slot_mut", "f"): ("callback|tail-piece", 1, "runs a component's `dispatch` (its callbacks) or its `tick` (`tick_one_cell`, from `run_ticks_for`)"),
    (SPIN, "ask_for_the_rest", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "call_hazard_reaction", "f"): ("reaction-hook", 1, "the contract monitors' reaction hook, for a detected hazard (#6714)"),
    (SPIN, "call_route_reaction", "f"): ("reaction-hook", 1, "the contract monitors' reaction hook, for a supervised route's deadline (#6714)"),
    (SPIN, "check_deadline_miss", "f"): ("reaction-hook", 2, "a `fault` deadline action: the fault handler, else the reaction hook (#6714)"),
    (SPIN, "declare_parameter_overridden", "fill"): ("chore", 1, "nano-ros's own closure filling a declared slot"),
    (SPIN, "drain_violations", "f"): ("outside-hold", 1, "an application's drain of the violation ring; never from a callback"),
    (SPIN, "drop", "(meta.drop_fn)"): ("outside-hold", 1, "the executor's `Drop`: an entry's drop glue"),
    (SPIN, "drop", "(self.destroy_fn)"): ("outside-hold", 1, "an opaque timer handle's `Drop`"),
    (SPIN, "drop", "(slot.drop)"): ("outside-hold", 1, "the executor's `Drop`: a component's drop trampoline"),
    (SPIN, "epoch_now_us", "f"): ("chore", 1, "the board's wall-clock hook"),
    (SPIN, "flush_violation_reports", "sink"): ("chore", 1, "the violation sink at the end of a pass; `set_violation_sink` is `pub unsafe`, and nano-ros's `/diagnostics` publisher (`nros::contract`) is the only in-tree installer"),
    (SPIN, "for_each_argv_param_override_on", "f"): ("outside-hold", 1, "startup: `--ros-args` parameter overrides"),
    (SPIN, "merge_mid_pass", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "next_wake_bound_attributed_us", "(slot.next)"): ("chore|refused", 1, "a wake source's next-deadline function, asked every pass: a board's is a chore its timing profile measures; one the component's code registers (public C++ API, `nros_cpp_executor_register_wake_source`) is reported as `ExecutorPass::registers_wake_source`"),
    (SPIN, "register_subscription_buffered_raw_safety_on", "callback"): ("callback", 1, "the message-only safety callback, wrapped inside the events dispatch (#7383): the same subscription callback, one frame down"),
    (SPIN, "one_piece", "f"): ("tail-piece", 1, "a parameter or lifecycle request served at the end of a pass"),
    (SPIN, "open_on_primary_node", "hook"): ("outside-hold", 1, "startup: the primary-node hook, before any node runs"),
    (SPIN, "owned_prelude", "park"): ("chore", 1, "the port's park hook: a wait, not work; a shared pass opens the lock window around it"),
    (SPIN, "pass", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "pass", "(meta.pre_sample)"): ("chore", 1, "the entry's own pre-sample, nano-ros code"),
    (SPIN, "pass", "(meta.try_process)"): ("callback", 1, "a callback's dispatch"),
    (SPIN, "pass", "try_process"): ("callback", 1, "a callback's dispatch, the band road"),
    (SPIN, "pass", "f"): ("refused", 1, "`Trigger::Predicate`, the application's trigger, at the head of every pass; `set_trigger` reports every one as `ExecutorPass::narrow_trigger`"),
    (SPIN, "pass", "callback"): ("chore|refused", 1, "`Trigger::RawPredicate`, the C API's bridge: over `rclc_executor_trigger_any` a chore (nano-ros code, reported as the any-trigger), over any other trigger reported as `ExecutorPass::narrow_trigger`"),
    (SPIN, "put_lc_srv", "create"): ("outside-hold", 1, "registration: a lifecycle service's server"),
    (SPIN, "register_subscription_buffered_raw_msg_info_on", "make"): ("outside-hold", 1, "registration: builds the entry's callback"),
    (SPIN, "register_timer_entry_with", "make"): ("outside-hold", 1, "registration: builds the entry's callback"),
    (SPIN, "release_entry", "(meta.drop_fn)"): ("outside-hold", 1, "an entity's removal through the API: its drop glue"),
    (SPIN, "run_primary_node_hook", "hook"): ("outside-hold", 1, "startup: the primary-node hook, when the first node opens"),
    (SPIN, "run_shutdown_hooks", "(hook.callback)"): ("outside-hold", 1, "shutdown: the hooks run once, after the last spin"),
    (SPIN, "run_component_shutdowns", "shutdown"): ("outside-hold", 1, "shutdown: a component's `on_shutdown`, once, after the last spin and before the session closes"),
    (SPIN, "slots_have_work", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code"),
    (SPIN, "spin_quantized_timers", "f"): ("outside-hold", 1, "the startup timer-quantization audit"),
    (SPIN, "spin_stop_requested", "query"): ("chore", 1, "the port's stop flag (`set_spin_stop_query`), read between passes"),
    (SPIN, "subscription_still_ready", "(meta.has_data)"): ("chore", 1, "the entry's own readiness probe, nano-ros code: is a message still queued when a job ends"),
    (SPIN, "threaded_spin_trampoline", "(ctx.apply_policy)"): ("outside-hold", 1, "a spawned worker's start: its scheduling policy, before its first pass"),
    (SPIN, "tick_components", "(slot.tick)"): ("tail-piece", 1, "a component's `tick`, through its trampoline"),
    (SPIN, "with_node", "f"): ("outside-hold", 1, "an application's node access through the API"),
    (SPIN, "arm_entity_wake", "register"): ("outside-hold", 1, "registration: arms an entity's async wake"),
    (SPIN, "arm_entry_wake", "register"): ("outside-hold", 1, "registration: arms an entity's async wake"),
    (SPIN, "assemble", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "flush_parameter_events", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "from_session_with", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "mark_sub_created", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "merge_mid_pass", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "now_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "open_owning", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "open_with_rmw_in", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "restart_timing", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "set_service_call_deadline", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "register_subscription_deadline_with", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`), arming a subscription deadline"),
    (SPIN, "register_subscription_deadline_with", "make"): ("outside-hold", 1, "registration: builds the deadline entry's handler"),
    # GitHub #7582 -- the C/C++ roads' requested deadline.
    (SPIN, "register_subscription_deadline_c", "callback"): ("callback", 1, "a C/C++ subscriber's deadline handler (rclcpp's `deadline_callback`, the C registration), inside the closure the deadline entry dispatches as a job at the subscription's level"),
    (SPIN, "arm_subscription_deadline_c", "c"): ("chore", 1, "the board's clock hook (`clock_us_fn`), stamping the contract reaction hook's event inside the deadline job"),
    # GitHub #7830 -- the `pass-timing-probe` feature's counter and report.
    (E("pass_probe.rs"), "now", "f"): ("chore", 1, "the board's cycle reader (`set_cycle_reader`), read around the monitor check and the pass chores; only with `pass-timing-probe`"),
    (E("pass_probe.rs"), "report", "emit"): ("outside-hold", 6, "the probe's report, from `Executor::close` after the last spin"),
    (SPIN, "pass", "clock"): ("chore", 2, "the board's clock hook (`clock_us_fn`), anchoring a subscription deadline at the dispatch that takes its message, and at each later call of a burst (GitHub #7573)"),
    (SPIN, "route_next_due_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "since_last_spin_end_us", "clock"): ("chore", 1, "the board's clock hook (`clock_us_fn`)"),
    (SPIN, "pass", "c"): ("chore", 3, "the board's clock hook, timing a job"),
    (SPIN, "register_timer_c_capturing_with_info", "callback"): ("callback", 1, "a C timer's callback, inside the closure the entry dispatches"),
    (SPIN, "register_timer_entry", "callback"): ("callback", 1, "a timer's callback, inside the closure the entry dispatches"),
    (E("action.rs"), "active_goal_count", "(self.active_goal_count_fn)"): ("chore", 2, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "complete_goal", "(self.complete_goal_fn)"): ("chore", 1, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "complete_goal_raw", "(self.complete_goal_fn)"): ("chore", 1, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "expire_goals", "(self.expire_goals_fn)"): ("chore", 2, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "for_each_active_goal", "(self.for_each_active_goal_fn)"): ("chore", 2, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "goal_exists", "(self.goal_exists_fn)"): ("chore", 2, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "publish_feedback", "(self.publish_feedback_fn)"): ("chore", 1, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "publish_feedback_raw", "(self.publish_feedback_fn)"): ("chore", 1, "the action server's type-erased glue, nano-ros code"),
    (E("action.rs"), "set_goal_status", "(self.set_goal_status_fn)"): ("chore", 2, "the action server's type-erased glue, nano-ros code"),
    (E("action_core.rs"), "recv_cancel", "drop"): ("chore", 1, "nano-ros's own closure releasing a taken request"),
    (E("action_core.rs"), "try_handle_cancel", "cancel_handler"): ("callback", 1, "an action server's cancel callback"),
    (E("action_core.rs"), "try_handle_get_result_with", "default_response"): ("callback", 1, "an action server's result closure"),
    (E("action_core.rs"), "try_handle_get_result_with", "drop"): ("chore", 1, "nano-ros's own closure releasing a taken request"),
    (E("action_core.rs"), "try_recv_cancel_request", "drop"): ("chore", 1, "nano-ros's own closure releasing a taken request"),
    (E("action_core.rs"), "try_recv_goal_request", "drop"): ("chore", 1, "nano-ros's own closure releasing a taken request"),
    (E("arena.rs"), "action_client_callback_try_process", "(e.on_goal_response)"): ("callback", 1, "an action client's goal-response callback"),
    (E("arena.rs"), "action_client_callback_try_process", "(e.on_result)"): ("callback", 1, "an action client's result callback"),
    (E("arena.rs"), "action_client_raw_try_process", "cb"): ("callback", 5, "a raw action client's callbacks: goal response, feedback, result, a rejected goal reported to the result callback (GitHub #7821), cancel"),
    (E("arena.rs"), "action_server_raw_try_process", "cancel_callback"): ("callback", 1, "a C action server's cancel callback"),
    (E("arena.rs"), "action_server_raw_try_process", "default_response"): ("callback", 1, "a C action server's result closure"),
    (E("arena.rs"), "action_server_raw_try_process", "goal_callback"): ("callback", 1, "a C action server's goal callback"),
    (E("arena.rs"), "action_server_raw_try_process", "post"): ("callback", 1, "a C action server's post-accept callback"),
    (E("arena.rs"), "as_for_each_active_goal", "f"): ("callback", 1, "the caller's closure, from inside a callback"),
    (E("arena.rs"), "as_raw_for_each_active_goal", "f"): ("callback", 1, "the caller's closure, from inside a callback"),
    (E("arena.rs"), "call", "(self.callback)"): ("callback", 1, "a callback's dispatch"),
    (E("arena.rs"), "device_try_process", "(entry.callback)"): ("callback", 1, "a device callback's dispatch"),
    # GitHub #7573 -- a subscription's executor-kept deadline: its handler is a
    # callback dispatched as a job; the clock reads are the board's clock hook.
    (E("arena.rs"), "deadline_try_process", "(entry.callback)"): ("callback", 1, "a subscription deadline's handler"),
    (E("arena.rs"), "deadline_try_process", "(h.clock)"): ("chore", 1, "the board's clock hook (`clock_us_fn`), judging the deadline's expiry"),
    (E("arena.rs"), "deadline_has_data", "(h.clock)"): ("chore", 1, "the board's clock hook (`clock_us_fn`), the deadline's readiness probe"),
    (E("arena.rs"), "dispatch_feedback", "on_feedback"): ("callback", 1, "an action client's feedback callback"),
    (E("arena.rs"), "guard_try_process", "(entry.callback)"): ("callback", 1, "a guard condition's callback"),
    (E("arena.rs"), "observe_stamp", "epoch"): ("chore", 1, "the board's wall-clock hook"),
    (E("arena.rs"), "on_reply", "info"): ("chore", 1, "nano-ros's own closure reading the reply's info"),
    (E("arena.rs"), "service_client_raw_try_process", "cb"): ("callback", 2, "a C service client's reply callback"),
    (E("arena.rs"), "sub_buffered_raw_c_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_raw_info_c_try_process", "(entry.callback)"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_raw_info_try_process", "(entry.callback)"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_raw_msg_info_try_process", "(entry.callback)"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_raw_safety_c_try_process", "callback"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_raw_safety_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch: a validated message, or a refused frame (#7383)"),
    (E("arena.rs"), "sub_buffered_raw_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_buffered_view_try_process", "(entry.callback)"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_info_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_inplace_raw_c_try_process", "callback"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_inplace_raw_try_process", "callback"): ("callback", 1, "a subscription callback's dispatch"),
    (E("arena.rs"), "sub_safety_try_process", "(entry.callback)"): ("callback", 2, "a subscription callback's dispatch"),
    (E("arena.rs"), "timer_try_process", "(entry.callback)"): ("callback", 1, "a timer callback's dispatch"),
    (E("arena.rs"), "typed_dispatch_one", "(entry.callback)"): ("callback", 1, "a callback's dispatch"),
    (E("arena.rs"), "typed_dispatch_one", "(entry.deserialize)"): ("chore", 1, "the generated deserializer, nano-ros code"),
    (E("backing.rs"), "drop", "release"): ("outside-hold", 1, "a backing's `Drop`"),
    (E("callback_trace.rs"), "with_sink", "f"): ("chore", 1, "the trace sink, nano-ros code"),
    (E("cancel_peer.rs"), "after_with", "before_cancel"): ("outside-hold", 1, "a test peer's hook, on its own thread"),
    (E("deferred.rs"), "defer_ready", "notify"): ("chore", 1, "the port's notify hook"),
    (E("deferred.rs"), "dispatch_deferred_slot", "c"): ("chore", 3, "the board's clock hook, timing a job and stamping where each message of a burst ends (#7561)"),
    (E("deferred.rs"), "dispatch_deferred_slot", "try_process"): ("callback", 2, "a deferred callback's dispatch (`run_deferred`), and its burst's later messages, one call each (#7561)"),
    (E("env_identity.rs"), "for_this_thread", "key"): ("chore", 1, "the port's thread-identity hook"),
    (E("env_identity.rs"), "set_for_tests", "key"): ("outside-hold", 1, "test setup"),
    (E("exec_lock.rs"), "current_thread", "id"): ("chore", 1, "the port's thread-identity hook"),
    (E("exec_lock.rs"), "give", "(self.unlock)"): ("chore", 1, "the port's lock primitive"),
    (E("exec_lock.rs"), "take", "(self.lock)"): ("chore", 1, "the port's lock primitive"),
    (E("handles.rs"), "chunk_cb", "(ctx.writer)"): ("callback", 1, "the caller's chunk writer, from inside a callback's publish"),
    (E("handles.rs"), "drop_event_regs", "(reg.drop_fn)"): ("outside-hold", 1, "an event registration's `Drop`"),
    (E("handles.rs"), "event_trampoline", "(state.dispatch)"): ("callback", 1, "an RMW event callback"),
    (E("handles.rs"), "liveliness_trampoline", "(state.user_cb)"): ("callback", 1, "a liveliness callback"),
    (E("handles.rs"), "new", "c"): ("chore", 1, "the board's clock hook"),
    (E("handles.rs"), "next_spin_interval", "clock"): ("chore", 1, "the board's clock hook"),
    (E("handles.rs"), "observe_publish_stamp", "epoch"): ("chore", 1, "the board's wall-clock hook"),
    (E("handles.rs"), "on_incompatible_type", "f"): ("callback", 3, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_incompatible_qos", "f"): ("callback", 3, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_liveliness_lost", "f"): ("callback", 1, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_matched", "f"): ("callback", 3, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_message_lost", "f"): ("callback", 2, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_offered_deadline_missed", "f"): ("callback", 1, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "on_requested_deadline_missed", "f"): ("callback", 2, "an RMW event callback, run when its event dispatches"),
    (E("handles.rs"), "poll", "on_cancel"): ("callback", 1, "an action server's cancel callback"),
    (E("handles.rs"), "poll", "on_goal"): ("callback", 1, "an action server's goal callback"),
    (E("handles.rs"), "process_in_place", "f"): ("callback", 1, "an in-place subscription callback"),
    (E("handles.rs"), "take_with_info", "(self.parse)"): ("chore", 1, "the generated parser, nano-ros code"),
    (E("handles.rs"), "tick", "clock"): ("chore", 1, "the board's clock hook"),
    (E("handles.rs"), "try_accept_goal", "goal_handler"): ("callback", 1, "an action server's goal callback"),
    (E("handles.rs"), "wait_for_server_visible", "probe"): ("outside-hold", 2, "a blocking wait through the API, outside a pass"),
    (E("level_liveness.rs"), "sched_task_level_by", "priority_of"): ("outside-hold", 2, "startup: a sched task's level"),
    (E("monitor.rs"), "arm_rung", "emit"): ("chore", 1, "`spin.rs`'s own report closure"),
    (E("monitor.rs"), "check_hazard", "emit"): ("reaction-hook", 3, "`spin.rs`'s closure, which calls the reaction hook (`call_hazard_reaction`)"),
    (E("monitor.rs"), "check_rung", "emit"): ("chore", 1, "`spin.rs`'s own report closure"),
    (E("monitor.rs"), "drain", "f"): ("outside-hold", 1, "an application's drain of the violation ring"),
    (E("monitor.rs"), "newest_first", "f"): ("chore", 1, "nano-ros's own visitor"),
    (E("monitor.rs"), "route_judge", "report"): ("chore", 2, "`spin.rs`'s own report closure"),
    (E("monitor.rs"), "miss_window_judge", "report"): ("chore", 2, "`spin.rs`'s own report closure"),
    (E("monitor.rs"), "route_next_due", "now_us"): ("chore", 1, "the board's clock hook"),
    (E("monitor.rs"), "route_overdue", "react"): ("reaction-hook", 1, "`spin.rs`'s closure, which calls the reaction hook (`call_route_reaction`)"),
    (E("monitor.rs"), "stamp_publishes", "report"): ("chore", 1, "`spin.rs`'s own report closure"),
    (E("node.rs"), "create_timer_inert", "callback"): ("callback", 1, "a timer's callback, inside the closure the entry dispatches"),
    (E("node.rs"), "get_node_names", "visit"): ("outside-hold", 1, "a graph query through the API"),
    (E("node_record.rs"), "identity_collision", "hash"): ("outside-hold", 2, "registration: a node's identity"),
    (E("node_wake.rs"), "signal", "hook"): ("chore", 1, "the port's wake hook"),
    (E("node_wake.rs"), "signal_from_isr", "hook"): ("chore", 1, "the port's wake hook"),
    (E("profile.rs"), "dispatch_begin", "(st.thread_key)"): ("chore", 1, "the profiler's hook, `profile-mode` only; `nros::profile::install` is the only in-tree installer"),
    (E("profile.rs"), "dispatch_end", "(st.thread_key)"): ("chore", 1, "the profiler's hook, `profile-mode` only; `nros::profile::install` is the only in-tree installer"),
    (E("profile.rs"), "dispatch_end", "sink"): ("chore", 1, "the profiler's sink (about once a second), `profile-mode` only; installed by `nros::profile::install`"),
    (E("profile.rs"), "flush", "sink"): ("chore", 1, "the profiler's sink, `profile-mode` only"),
    (E("profile.rs"), "label_last", "(st.thread_key)"): ("chore", 1, "the profiler's hook, `profile-mode` only"),
    (E("profile.rs"), "on_publish", "(st.thread_key)"): ("chore", 1, "the profiler's hook, `profile-mode` only"),
    (E("profile.rs"), "on_register", "(st.thread_key)"): ("outside-hold", 1, "the profiler's hook at registration"),
    (E("profile.rs"), "set_current_node", "(st.thread_key)"): ("chore", 1, "the profiler's hook, `profile-mode` only"),
    (E("registration_observer.rs"), "observe", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_callback_slot", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_executor_setting", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_group", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_lifecycle", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_node_create", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_parameter_declare", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("registration_observer.rs"), "observe_undeclared_parameters", "sink"): ("outside-hold", 1, "registration: the metadata probe's sink"),
    (E("scheduler.rs"), "run", "dispatch"): ("callback", 1, "a band worker's dispatch of a callback"),
    (E("scheduler.rs"), "signal", "(self.wake)"): ("chore", 1, "the port's wake hook"),
    (E("scheduler.rs"), "signal_from_isr", "(self.wake_from_isr)"): ("chore", 1, "the port's wake hook"),
    (E("scheduler.rs"), "wait_us", "(self.wait)"): ("chore", 1, "the port's wait hook: a wait, not work"),
    (E("session_props.rs"), "with_session_properties", "f"): ("outside-hold", 2, "a query through the API"),
    (E("streamed.rs"), "stream_or_stage", "size_cb"): ("callback", 1, "the caller's size callback, asked once when the backend does not stream, from inside a callback's publish (#7862)"),
    (E("trace_ring.rs"), "drain_from", "f"): ("outside-hold", 1, "a reader of the trace ring: the capture stream's record writer, run by a board's drain thread or exit hook behind the stream's own try-lock, never by the executor (#7073)"),
    (E("trace_ring.rs"), "drain_from", "lost"): ("outside-hold", 3, "a reader of the trace ring: the capture stream's gap-entry writer, same caller as `f` (#7073)"),
    (E("trace_ring.rs"), "snapshot", "f"): ("outside-hold", 1, "a reader of the trace ring"),
    (E("wake_fanout.rs"), "fire", "wake"): ("chore", 1, "the port's wake hook"),
    (E("wake_fanout.rs"), "quiesce", "yield_now"): ("chore", 1, "the port's yield hook"),
    (E("wake_probe.rs"), "drain_into", "cycles_to_ns"): ("chore", 1, "the board's cycle-counter conversion"),
    (E("wake_probe.rs"), "read_cycles", "f"): ("chore", 1, "the board's cycle counter"),
}

KEYWORDS = {
    "if", "while", "for", "match", "return", "loop", "in", "as", "let", "move",
    "unsafe", "fn", "impl", "where", "else", "break", "continue", "mut", "ref",
    "Some", "Ok", "Err", "None", "Box", "Vec", "String", "Self", "self",
    "assert", "debug_assert", "panic", "matches", "write", "writeln", "format",
    "unreachable", "todo", "unimplemented", "core", "alloc", "std", "super",
    "crate", "dyn", "pub", "type", "struct", "enum", "trait", "const", "static",
    "use", "mod", "extern", "true", "false",
    # `cfg!(all(..))` predicates.
    "all", "any", "not",
}

FN_DECL = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?"
    r'(?:extern\s+"[^"]*"\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)'
)
# `(expr)(` where expr is a field path, not a cast or a tuple.
PAREN_CALL = re.compile(r"\(\s*([A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)+)\s*\)\s*\(")
BARE_CALL = re.compile(r"(?<![\w.:'!#&])([a-z_][a-z0-9_]*)\s*\(")
# GitHub #7129 -- matched AT `i`, never on a copy of the rest of the text.
_RAW_OPEN = re.compile(r'r(#*)"')

def blank(text: str) -> str:
    """`text` with every comment, string and char literal blanked to spaces,
    newlines kept, so a line number still names the source line and nothing
    inside a literal or a comment reads as code."""
    out = list(text)
    i, n = 0, len(text)

    def wipe(a: int, b: int) -> None:
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    def ident(k: int) -> bool:
        return 0 <= k < n and (text[k].isalnum() or text[k] == "_")

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            wipe(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            wipe(i, j)
            i = j
        elif c == "r" and not ident(i - 1) and (m := _RAW_OPEN.match(text, i)):
            close = '"' + m.group(1)
            j = text.find(close, i + len(m.group(0)))
            j = n if j < 0 else j + len(close)
            wipe(i + 1, j - 1)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            wipe(i + 1, j)
            i = j + 1
        elif c == "'":
            # A char literal (`'a'`, `'\\n'`, `'{'`); otherwise a lifetime.
            if i + 1 < n and text[i + 1] == "\\":
                j = text.find("'", i + 2)
                j = n if j < 0 else j
                wipe(i + 1, j)
                i = j + 1
            elif i + 2 < n and text[i + 2] == "'":
                wipe(i + 1, i + 2)
                i += 3
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def code_lines(blanked: str) -> list[tuple[int, str]]:
    """Each line of a [`blank`]ed text outside `#[cfg(test)]` modules."""
    out: list[tuple[int, str]] = []
    skip_depth = None
    depth = 0
    pending_test = False
    for n, line in enumerate(blanked.split("\n"), 1):
        stripped = line.strip()
        if stripped.startswith("#[cfg(test)]"):
            pending_test = True
            continue
        if pending_test and stripped.startswith("#["):
            continue
        if pending_test:
            pending_test = False
            if re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{", stripped) and skip_depth is None:
                skip_depth = depth
        opens, closes = line.count("{"), line.count("}")
        if skip_depth is None:
            out.append((n, line))
        depth += opens - closes
        if skip_depth is not None and depth <= skip_depth:
            skip_depth = None
    return out


def executor_pass_facts() -> set[str]:
    """The fields of `ExecutorPass`, as its declaration states them."""
    text = (ROOT / EXECUTOR_PASS).read_text()
    body = re.search(r"pub struct ExecutorPass \{(.*?)\n\}", text, re.S)
    return set(re.findall(r"\bpub (\w+):", body.group(1))) if body else set()


def without_attributes(lines: list[tuple[int, str]]) -> list[tuple[int, str]]:
    """`lines` with every attribute (`#[cfg(..)]`, `#![..]`, an inline
    `#[allow(..)]` in a tuple struct) blanked to its brackets' end, across
    lines: an attribute calls nothing."""
    out = []
    depth = 0
    for n, line in lines:
        if not depth and "#" not in line:
            out.append((n, line))
            continue
        chars = list(line)
        i = 0
        while i < len(chars):
            if depth:
                c = chars[i]
                depth += c == "["
                depth -= c == "]"
                chars[i] = " "
            elif line.startswith("#[", i) or line.startswith("#![", i):
                j = i + (2 if line[i + 1] == "[" else 3)
                for k in range(i, j):
                    chars[k] = " "
                depth = 1
                i = j
                continue
            i += 1
        out.append((n, "".join(chars)))
    return out


def defined_fns(text: str) -> set[str]:
    return {m.group(1) for line in text.splitlines() if (m := FN_DECL.match(line))}


def sites(text: str) -> list[tuple[str, str, int]]:
    """(enclosing function, callee, line) of every call site in `text`."""
    named = defined_fns(text) | KEYWORDS
    blanked = blank(text)
    # The names a `use` brings into scope: each item's last segment or its
    # alias, never a module on the way (`use a::callback::{f}` imports `f`).
    imported = set()
    for use in re.findall(r"\buse\b([^;]*);", blanked, re.S):
        for item in re.split(r"[{},]", use):
            item = item.strip()
            if " as " in item:
                item = item.split(" as ")[-1]
            name = item.split("::")[-1].strip()
            if re.fullmatch(r"[a-z_][a-z0-9_]*", name):
                imported.add(name)
    # Each function's lines, so a closure it defines itself is told from a
    # pointer it was handed.
    bodies: list[tuple[str, list[tuple[int, str]]]] = [("<module>", [])]
    for n, line in without_attributes(code_lines(blanked)):
        if m := FN_DECL.match(line):
            bodies.append((m.group(1), []))
            # The declaration's own name and its parameter list are no call.
            line = line[m.end():]
            line = line[line.find(")") + 1:] if "(" in line else line
        bodies[-1][1].append((n, line))
    out = []
    for fn, lines in bodies:
        body = "\n".join(l for _, l in lines)
        closures = set(re.findall(
            r"\blet\s+(?:mut\s+)?([a-z_][a-z0-9_]*)\s*(?::[^=;]*)?=\s*(?:move\s*)?\|", body))
        for n, line in lines:
            for m in PAREN_CALL.finditer(line):
                out.append((fn, f"({m.group(1)})", n))
            for m in BARE_CALL.finditer(line):
                name = m.group(1)
                # A path call (`x::f(`), a method (`.f(`) or a macro (`f!(`)
                # is excluded by the lookbehind; a named or imported function
                # and a closure this function defines are not pointers.
                if name in named or name in imported or name in closures:
                    continue
                out.append((fn, name, n))
    return out


def scan(read=lambda f: (ROOT / f).read_text()) -> tuple[list[str], Counter]:
    """Unclassified sites and miscounted or stale entries; the counts found."""
    found: Counter = Counter()
    where: dict[tuple[str, str, str], int] = {}
    for f in FILES:
        for fn, callee, n in sites(read(f)):
            key = (f, fn, callee)
            found[key] += 1
            where.setdefault(key, n)
    bad = []
    for key, count in sorted(found.items()):
        entry = SITES.get(key)
        f, fn, callee = key
        if entry is None:
            bad.append(f"{f}:{where[key]}: `{callee}` in `{fn}` is not classified")
        elif entry[1] != count:
            bad.append(f"{f}: `{callee}` in `{fn}`: {count} call(s), SITES says {entry[1]}")
    for key, (cls, _, why) in SITES.items():
        if any(c not in CLASSES for c in cls.split("|")):
            bad.append(f"{key}: unknown class `{cls}`")
        if cls == "uncharged" and not re.search(r"#\d+", why):
            bad.append(f"{key}: an uncharged site names its tracking issue")
        if "refused" in cls.split("|"):
            fact = re.search(r"`ExecutorPass::(\w+)`", why)
            if fact is None:
                bad.append(f"{key}: a refused site names the `ExecutorPass::<fact>` it is reported through")
            elif fact.group(1) not in executor_pass_facts():
                bad.append(f"{key}: `ExecutorPass::{fact.group(1)}` is not a field of `ExecutorPass`")
        if not why.strip():
            bad.append(f"{key}: no reason")
        if key not in found:
            bad.append(f"{key[0]}: `{key[2]}` in `{key[1]}` is in SITES and no longer called")
    return bad, found


def self_test() -> None:
    src = (
        "fn spin(meta: &Meta, hook: Option<(H, *mut u8)>) {\n"
        "    let n = helper(1);\n"
        "    unsafe { (meta.try_process)(p, 0, 0) };\n"
        "    if let Some((f, ctx)) = hook { unsafe { f(&ev, ctx) } }\n"
        "    // (meta.drop_fn)(p) in a comment\n"
        '    let s = "(a.b)(c)";\n'
        "    x.method(1); path::call(2); m!(3);\n"
        "}\n"
        "fn helper(x: u8) -> u8 { x }\n"
        "#[cfg(test)]\nmod tests {\n    fn t() { (meta.tick)(1) }\n}\n"
        "fn after() { (slot.tick)(s, e) }\n"
    )
    got = [(fn, c) for fn, c, _ in sites(src)]
    assert got == [("spin", "(meta.try_process)"), ("spin", "f"), ("after", "(slot.tick)")], got
    # A `/*` in a line comment or a string opens no block comment.
    tail = "fn later(slot: S) { (slot.drop)(s) }\n"
    assert sites("/// srv/* here\n" + tail) == [("later", "(slot.drop)", 2)]
    assert sites('fn g() { let p = "a/*"; }\n' + tail) == [("later", "(slot.drop)", 2)]
    # Prose in a string that spans lines is no call.
    assert sites('fn g() { log!("a full (b)\\\n  message(s) here"); }\n' + tail) \
        == [("later", "(slot.drop)", 3)]
    assert sites("fn g<'a>(x: &'a u8) { let c = '{'; }\n" + tail) == [("later", "(slot.drop)", 2)]
    # An attribute calls nothing: inline, or spanning lines.
    assert sites("struct E(#[allow(dead_code)] u8);\n#[cfg(any(\n  not(all(a, b))))]\n" + tail) \
        == [("later", "(slot.drop)", 4)]
    # A module on a `use` path is no import of a local of that name.
    assert sites("use a::callback::{x, y as z};\nfn p(callback: F) { callback(1); z(2); }\n") \
        == [("p", "callback", 2)]
    # A seeded unclassified call fails, and a classified one passes.
    global SITES, FILES
    saved = (SITES, FILES)
    try:
        FILES = ("x.rs",)
        SITES = {}
        bad, _ = scan(lambda f: src)
        assert any("`(meta.try_process)` in `spin` is not classified" in b for b in bad), bad
        SITES = {
            ("x.rs", "spin", "(meta.try_process)"): ("callback", 1, "a callback"),
            ("x.rs", "spin", "f"): ("reaction-hook", 1, "the hook"),
            ("x.rs", "after", "(slot.tick)"): ("tail-piece", 1, "a tick"),
        }
        assert scan(lambda f: src)[0] == []
        # A second call at a classified key is a new site too.
        bad, _ = scan(lambda f: src + "fn after() { (slot.tick)(s, e) }\n")
        assert any("2 call(s), SITES says 1" in b for b in bad), bad
        # An entry whose site is gone fails.
        bad, _ = scan(lambda f: src.replace("(slot.tick)(s, e)", "0"))
        assert any("no longer called" in b for b in bad), bad
        # An uncharged site names its issue.
        SITES[("x.rs", "spin", "f")] = ("uncharged", 1, "not counted")
        assert any("names its tracking issue" in b for b in scan(lambda f: src)[0])
        # A refused site names a fact `ExecutorPass` declares.
        SITES[("x.rs", "spin", "f")] = ("refused", 1, "reported somehow")
        assert any("names the `ExecutorPass::<fact>`" in b for b in scan(lambda f: src)[0])
        SITES[("x.rs", "spin", "f")] = ("refused", 1, "as `ExecutorPass::no_such_fact`")
        assert any("not a field of `ExecutorPass`" in b for b in scan(lambda f: src)[0])
        SITES[("x.rs", "spin", "f")] = ("refused", 1, "as `ExecutorPass::narrow_trigger`")
        assert scan(lambda f: src)[0] == []
    finally:
        SITES, FILES = saved
    # The negative control on the real files: a pointer call seeded into the
    # executor's pass is found and fails, so the gate is not blind to them.
    spin = (ROOT / SPIN).read_text()
    head = re.search(r"\n(\s*)(?:pub\(crate\)\s+)?unsafe fn pass\b[^{]*\{\n", spin)
    assert head, "`Executor::pass` not found: the negative control has no site"
    seeded = spin[:head.end()] + "        unsafe { (meta.seeded_hook)(data_ptr) };\n" + spin[head.end():]
    saved = FILES
    try:
        FILES = (SPIN,)
        bad, _ = scan(lambda f: seeded)
    finally:
        FILES = saved
    assert any("`(meta.seeded_hook)` in `pass` is not classified" in b for b in bad), bad


def main() -> int:
    self_test()
    if "--self-test" in sys.argv:
        print("check-hold-user-calls: self-test OK")
        return 0
    bad, found = scan()
    if "--list" in sys.argv:
        for (f, fn, callee), count in sorted(found.items()):
            cls = SITES.get((f, fn, callee), ("UNCLASSIFIED",))[0]
            print(f"{cls:14} {count}  {f} {fn} {callee}")
        return 0
    if bad:
        print("check-hold-user-calls: a call through a pointer in the executor's hold is not "
              "classified (#6820 R7):", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        print("  Add it to SITES in scripts/check/check-hold-user-calls.py with its class and "
              "why; if it runs user code under the lock, RFC-0150 S7.R1 must charge it.",
              file=sys.stderr)
        return 1
    print(f"check-hold-user-calls: OK ({len(SITES)} classified sites)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
