---
id: 3094
title: "The census check drops a timer rate written as `$(param …)`, so the census reports a declared timer as missing"
status: resolved
type: bug
severity: medium
area: [census, cli]
related: [issue-3084, issue-3093]
found: 2026-12-03
resolved: 2026-12-03
resolved_in: "the change that archived it"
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

## Cause

`declared_timer_periods` in `nros-cli-core/src/entity_census.rs` read the
AUTHORED contract manifest, and the contract parser returns no trigger at all
for a `trigger.timer.rate` that is an unevaluated `$(param …)`. So the path
did not read as a timer, and the census's timer had nothing to match. The RESOLVED model has the value: in the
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

## Resolution

The census check now takes its timer triggers from three places, through
`DeclaredTimers` in `entity_census.rs`:

- the resolved model's `contracts.node_paths`, keyed by the node's fully
  qualified name, which supplies the rate whenever the model has one;
- the contract TEXT, which says a path is a timer even when the parser
  dropped its rate;
- the authored literal, when no model is given.

A timer path whose rate is still unresolved is a new error,
`unresolved-rate`, and cannot be waived. An observed period that equals a
declared one now pairs with it before the sorted pairing runs, so an
unresolved path cannot shift the other timers onto the wrong periods.
`entity-census check` reads every contract's text, and the model when
`--model` is given.

Tests in `entity_census.rs`: the island contract with
`$(param update_rate) Hz` confirms all 54 rows against a resolved rate of
10 Hz, and gives exactly one `unresolved-rate` error (and no
`missing-in-contract`) without one; a node with one resolved and one
unresolved timer still confirms the resolved one.
