---
id: 3094
title: "The census check drops a timer rate written as `$(param …)`, so the census reports a declared timer as missing"
status: open
type: bug
severity: medium
area: [census, cli]
related: [issue-3084, issue-3093]
found: 2026-12-03
---

## What happens

With the island's census working (issues 3084 and 3093), the Zephyr configure
refused three timers the contract declares:

```text
error missing-in-contract mrm_comfortable_stop_operator timer 100ms
error missing-in-contract mrm_emergency_stop_operator timer 33ms
error missing-in-contract mrm_handler timer 100ms
census check: 38 confirmed, 3 error(s), 0 warning(s), 0 waived
```

The contract writes those rates through a launch parameter:

```yaml
trigger: { timer: { rate: $(param update_rate) Hz } }
```

## Cause (read, not yet confirmed by a test)

`declared_timer_periods` in `nros-cli-core/src/entity_census.rs` reads the
AUTHORED contract manifest. It keeps a timer trigger only when
`rate_hz > 0.0`, so an unevaluated `$(param …)` rate is dropped, and the
census's timer has nothing to match. The RESOLVED model has the value: in the
island's model, `node_paths./mrm_handler/on_timer.trigger.value.rate_hz` is
10.0.

## Fix direction

Read the declared timer periods from the resolved model's `node_paths`, where
`$(param …)` has been evaluated against the launch tree, instead of from the
authored contract. A trigger whose rate is still unresolved after the resolve
should be a named error, never a dropped row: a dropped row reads as "the
contract declares no timer".

The island's workaround is literal rates (10, 30 and 10 Hz, island commit
`fa0b942`), which gives 41 confirmed and 0 errors. That duplicates the
parameter's value in the contract.

## Reported by

NXP 175, trying #5300 on the island.
