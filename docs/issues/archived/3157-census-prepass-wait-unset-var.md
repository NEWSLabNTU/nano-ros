---
id: 3157
title: "census-prepass: `wait -n -p` reaped no take once under load, and `set -u` hid the diagnostic"
status: migrated
type: bug
severity: low
area: [build, testing]
found: 2026-12-08
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/6090
---
## Seen

Once, in a `pre-push` `check fast` on 118 (48-way, load about 13), case 5 of
`check-census-prepass-parallel` failed:

    census-prepass: 4 leaf candidate(s), 2 at a time
    ...
    scripts/build/census-prepass.sh: line 153: done_pid: unbound variable
    FAIL [5]: exit 1, want 0 with a ledger

The same gate passed solo straight after.

## What is known

- `reap()` runs `wait -n -p done_pid "${pids[@]}"`, then checks
  `[ -z "$done_pid" ]`. That check is a guard for "the wait reaped nothing",
  and it prints which takes were running.
- The bash manual: `wait -p` unsets its variable before it assigns. So a wait
  that returns without reaping a listed take leaves `done_pid` unset, and
  under `set -u` the bare `$done_pid` exits the script with "unbound variable"
  before the guard can say anything.
- So that is what happened: `wait -n -p` returned without assigning, once,
  under load. WHY it returned (a signal, or a take already reaped) is not
  known.

## Not reproduced

- 40 runs of the test before the change and 40 after, 8 in parallel: 0
  failures.
- A minimal script, 300 rounds of 4 children with an extra SIGCHLD source and
  `set -u`, with bash 5.1.16: `wait -n -p` assigned every time.

## Change

The guard reads `${done_pid:-}`, so the next occurrence reaches the existing
diagnostic (the wait's exit status and the takes still running) instead of
dying on the variable. That message is the data the cause needs. No retry is
added (no retries: a flaky start is a race to fix).

## Close when

The diagnostic has been seen and the cause fixed, or a month of gate runs
passes with no sighting.
