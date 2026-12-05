---
id: 3129
title: "run-matrix's one concurrency group serialises every branch, so a release re-run waits behind main's scheduled run"
status: resolved
type: bug
severity: medium
area: [ci, release]
related: [phase-590, issue-3122]
found: 2026-12-05
resolved: 2026-12-05
---
## What happened
`run-matrix.yml` declared `concurrency: group: run-matrix` with
`cancel-in-progress: false`. A group name with no ref in it is one queue for
the whole repository, so a run dispatched on `release/nros12` waited for
`main`'s 06:00 scheduled run to finish: about 5 h of the nros12 release
waiting on a lane that tests a different branch.

## Why it was one group
Not a shared resource. The comment beside it gives the reason for
`cancel-in-progress: false` (a newer schedule tick must not cancel a run most
of the way through), and that is a rule about runs of ONE branch. The fixture
tree the self-hosted jobs build in has one writer because each runner runs
one job at a time; `merge-runtime.yml` already builds in the same tree from
outside this group; and every job syncs the tree to its own commit first.

What two branches' jobs leave in that tree for each other is a real hazard,
and it is issue 3122's: it applied whenever a release job followed a `main`
job on a runner, with or without this group, so this group never protected
against it. Issue 3122 closes it separately: per the user's ruling, every job
starts from a clean tree of its own and the shared sccache carries the speed.

## Resolution
The group is `run-matrix-${{ github.ref }}`: runs of one branch still queue
and none cancels another, and a release branch's runs no longer wait for
`main`'s. It does not depend on issue 3122's change, and lands on its own.
