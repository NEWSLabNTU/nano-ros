---
id: 3039
title: "The island-snapshot trailer rule passes every merge-queue run, so a pull request last checked before the rule landed merges a stale snapshot"
status: resolved
type: bug
severity: medium
area: [ci, zephyr, testing]
found: 2026-11-29
resolved: 2026-11-30
resolved_in: "fix-3039-island-merge-group"
related: [2957, 3004]
---

## What happens

`check-island-snapshot-inputs.py` stops a branch that edits a file on the
island-shaped Zephyr configure's input list unless the branch regenerates the
snapshot or carries an `Island-Snapshot: checked <digest>` trailer (issue
2957). It judges the branch on the pull request and in pre-push. On a
merge-queue run it judges nothing and passes, by design: "A merge-queue, push,
schedule or dispatch run judges no branch ... and passes."

So the merge queue cannot catch a pull request whose last pull-request run
came before the rule existed, or before its inputs changed.

## Measured (2026-11-29)

- #4993 (issue 3004) edited `zephyr/modules/modules.cmake`, a listed input. It
  also added `zephyr/cmake/nros_zephyr_sdk_dir.cmake`, a new input.
- Its head 7a4051ce07 was committed at 02:52Z. The rule (aab922ecc1) landed at
  09:27Z, so neither its pre-push nor its pull-request run had the check.
- It entered the queue after the rule had landed, and merged at 12:37Z. The
  queue run passed the rule without judging the entry.
- Main's snapshot was then stale: `just check island-shaped-zephyr` failed
  with "the snapshot the merge queue checks is stale", because `inputs.txt`
  lacked the new file. Every later branch that touches an input fails its
  pre-push, since no trailer can be produced against a stale snapshot. #4952
  hit this. The snapshot fix is #5101.

## Why it matters

The rule exists so the nightly does not find this drift a day later, inside
a release cut. A queue run that passes unconditionally leaves a window for
every pull request gated before the rule landed or rebased since. That window
reopens whenever the input list grows.

## Fix direction

The merge-group event names the queue's base and the entry's head, so the
queue run can judge the entry's own commits the way the pull-request run
does, instead of passing. Then measure: a queue entry editing a listed input
with no trailer and no snapshot edit must fail the queue run.

## Fix

On `merge_group`, `check-island-snapshot-inputs.py` reads the queue's base
(`merge_group.base_sha`) and the entry's head (`merge_group.head_sha`) from
the event payload and judges that range exactly as it judges a branch on a
pull request: a listed input edited with no snapshot edit and no matching
trailer is refused. The refusal says it judged a queue entry and asks for a
live check, a pushed trailer and a re-queue. A merge-group run with no
payload to read (the pristine checkout's clone, which clears the CI identity)
still passes, because the job's own run of the same gate judges the entry.
Push, schedule and dispatch runs are unchanged.

## Test

The gate's self-test, which runs on every invocation, gained three cases on a
scratch repository with a written event payload:

- a queue entry whose pull-request run predates the rule (edits
  `zephyr/Kconfig`, no trailer, no snapshot edit): exit 1;
- a queue entry that edits no input: exit 0;
- a merge-group run with no payload: exit 0.

Mutation: with the payload read disabled, the first case reports
`exit 0, want 1` and the self-test fails.
