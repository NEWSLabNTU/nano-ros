---
id: 3106
title: "A merge-group run outlives its queue entry, and a re-enqueue at the same base waits a whole gate behind it"
status: resolved
resolved: 2026-12-05
resolved_in: "the orphan sweep cancels merge-group runs whose queue entry is gone"
type: bug
severity: medium
area: [ci]
related: [issue-3095]
found: 2026-12-04
---

## What happens

GitHub does not cancel a merge-group run when its entry leaves the queue. An
entry leaves when it is ejected, dequeued by hand, or rebuilt because an entry
ahead of it left. `gate.yml` never cancels a merge-group run either, on
purpose: cancelling one under a live entry ejects pull requests that were never
tested. So the orphaned run keeps running for its full length, about 45
minutes.

That costs more than runner time. `gate.yml`'s concurrency group is
`gate-${{ github.ref }}-${{ github.event_name }}`. The queue names the ref
after the pull request and the BASE commit
(`gh-readonly-queue/main/pr-N-<base sha>`). An entry re-enqueued at the same
base gets the same ref, even though its head commit differs. Its new run joins
the orphan's concurrency group and waits PENDING until the orphan finishes.

Measured on 2026-12-04. #5399, #5437 and #5444 were each enqueued by the queue
App, then dequeued and re-enqueued by hand about two minutes into their run.
The dequeue was on the mistaken reading that App-enqueued entries get no
merge-group runs. They do: 158 App-triggered merge-group runs since
2026-12-02, and App-only enqueues merged with no human step.

- #5399: the orphan's gate run finished at 03:37:18, and the re-enqueued run's
  jobs started at 03:37:21.
- #5444: the orphan (run 47277170677, head c332037571) was `in_progress` while
  the live entry's run (47277359978, head bb0febd0a4) sat `pending` with no
  jobs.

## Fix

`automation.yml` job `orphans` runs every 10 minutes, or by dispatch with
job=orphans. It lists the merge-group runs that have not completed, then reads
the queue's entries. It cancels a run only when all three hold:

- its head commit is no entry's head commit;
- it is at least 120 s old;
- the pull request named in its ref did not merge.

The last condition is there because `queue`'s L3 job is advisory. It outlives
the merge on purpose and posts its red to the pull requests it built. A live
dry run found exactly that: #5430's L3 run was still going after #5430 merged.

- A run with no unfinished job left is force-cancelled. A plain cancel acts on
  a run's jobs, so it leaves such a run open. The #5444 orphan (47277170677)
  ignored a plain cancel in that state until it was force-cancelled at about
  06:15Z.
- The runs are read before the entries. An entry exists before its run, so a
  live entry's run always finds its entry in the later read.
- A failed or partial queue read cancels nothing and fails the job.
- `automation.yml` is exempt from lane-triage, so a red sweep files its own
  issue, once, under a fixed title. While that issue is open, a later red adds
  nothing to it. The job runs every 10 minutes, so a comment per run would be
  144 comments a day.
- The rule is `scripts/ci/cancel-orphan-merge-runs.py`, tested offline by
  `just check cancel-orphan-merge-runs`. It has four negative controls. With
  the entry rule disabled, the re-enqueued entry's pending run is cancelled.
  With the merged rule disabled, #5430's advisory run is cancelled. With the
  one-issue rule disabled, a red sweep files again while its issue is open.
  With force-cancel disabled, a run with no unfinished job gets a plain
  cancel.

The worst case after the fix is 10 minutes behind an orphan instead of a full
gate. It covers ejections and rebuilt groups too, not only a manual dequeue.

A dry run against the live queue on 2026-12-04 at about 06:40Z kept the five
other open runs: four whose entries were queued, and #5430's advisory L3 run,
kept because #5430 had merged. It named 47277170677 (the #5444 orphan) as the
only cancel.

## Resolution (2026-12-05)

Found already fixed on main by the open-issue sweep of 2026-12-05. f45dd28b5c, 15f641369a and b7e21af60f are on main: `automation.yml` job `orphans` and `scripts/ci/cancel-orphan-merge-runs.py`, checked offline by `just check cancel-orphan-merge-runs` with the four negative controls this issue lists.
