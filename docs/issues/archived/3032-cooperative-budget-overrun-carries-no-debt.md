---
id: 3032
title: "The executor's cooperative budget forgives an overrun, so a callback longer than its budget runs at full rate"
status: migrated
type: bug
severity: medium
area: [executor, scheduling, real-time]
found: 2026-11-29
related: [phase-575]
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5786
---

## What happens

A `real_time` sched task with a `budget` and a `period` gets the executor's
cooperative sporadic server (`SchedClass::Sporadic`) on every port that has no
kernel server of its own. That server does not bound the task's CPU share once
one callback runs longer than the budget:

- `SporadicState::consume` subtracts the measured run time with
  `saturating_sub`, so an overrun takes the remaining budget to 0 and no lower;
- `SporadicState::refill` restores the full `budget_capacity_us` at the next
  period boundary, whatever was overspent.

So the overrun carries no debt. A callback that runs for 80 ms against a 2 ms
budget per 10 ms period is skipped for at most one period and then dispatched
again on its next release. The `AtomicSporadicState` twin
(`consume`, `atomic_sporadic_refill_thunk`) has the same shape.

## Measured

On 2026-11-29, on `mps2-an385-freertos` under QEMU, from the `levels-cpp`
workspace's `budget.launch.xml`:
- `load_capped` burns 80 ms per release at 10 Hz on a sched task declaring
  `real_time`, 2000 us per 10000 us;
- it ran every release, at about 80 % of the CPU against a declared 20 %.

That image also lacked the lowering. The FreeRTOS runner did not apply the
sched task's policy, which phase-575 W5 fixes for FreeRTOS with a port-level
server. The arithmetic above is the executor's own, and holds wherever the
executor is the enforcement.

## Who it affects

Every image whose budget the executor enforces, with no kernel server behind
it:
- Zephyr and ThreadX sched tasks;
- native C/C++ images where the kernel holds no reservation;
- FreeRTOS until phase-575 W5 lands, and after it wherever the port's server
  is not engaged.

NuttX (`SCHED_SPORADIC`) and Linux (`SCHED_DEADLINE`) hand the budget to the
kernel through `defer_budget_to_kernel`, so the executor's copy does not
govern them.

## Fix direction (not ruled)

Let consumption go below zero and carry it: an overrun blocks the context until
the debt is repaid by later refills. The bound then holds on average over
periods. It cannot hold within one window, because a cooperative executor
cannot preempt a running callback.

This changes the dispatch rate of every image above, so it needs its own
ruling and its own gate before it is built. The user ruled that on 2026-11-29,
when choosing the FreeRTOS port server for phase-575 W5.

## Related

- [phase-575 W5](../roadmap/phase-575-r5f-out-of-tree-board.md): the FreeRTOS
  port's preemptive server, which does not depend on this.
- [RFC-0052](../design/0052-system-model-rtos-mapper.md): the budget dimension and its common backend.
- [Issue 0736](archived/0736-realtime-tiers-timer-overrun-red-on-main.md): the earlier fix that stopped charging the inter-spin gap as
  consumption.
