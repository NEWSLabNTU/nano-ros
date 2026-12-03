---
id: 3095
title: "Auto-merge arming went dark: GitHub now restricts `pull_request_target`, and `automation.yml`'s `arm` and `lane-fix-name` ran on it"
status: resolved
type: bug
severity: high
area: [ci]
related: [issue-1338]
found: 2026-12-02
resolved: 2026-12-03
resolved_in: "fix/arm-without-prt"
---

## What happens

Since about 22:45Z on 2026-12-02, every `automation.yml` run started by
`pull_request_target` ends in `startup_failure`, with no job log. GitHub now
restricts that trigger on public repositories by default. Two jobs ran on it:

- `arm`, which armed auto-merge on a pull request that was opened, reopened,
  readied or pushed. With it dark, no readied pull request armed itself, and
  the manager enqueued each one by hand.
- `lane-fix-name`, which refuses an unknown `Fixes-Lane:` name. It reported
  nothing.

`enqueue` (on `workflow_run` of `gate`) kept running, but it enqueues only a
pull request that is already armed, so it had nothing to do.

## Ruling

The maintainer ruled on 2026-12-03 to move off `pull_request_target`, with no
change to the repository's Actions policy.

## Fix

- `arm` and `enqueue` are one job, `arm`. It runs on a green `gate` run for a
  pull request, on a 10-minute `schedule`, and on dispatch (`job=enqueue`). The
  schedule is what arms a pull request readied after its checks went green,
  because readying starts no `gate` run.
- The decision moved into `scripts/ci/arm-auto-merge.py`, run from a checkout
  of the default branch. The trust rule is unchanged, and so are its logged
  reasons: OWNER, MEMBER or COLLABORATOR, narrowed by `AUTO_MERGE_AUTHORS` when
  that is set. The opt-outs are still a draft or the `no-auto-merge` label.
  `just check arm-auto-merge` tests the rule offline, with negative controls:
  trusting CONTRIBUTOR, or ignoring an ejection, each fails it.
- A pull request removed from the merge queue for any reason but `merged`,
  since its last push or ready-for-review, is not re-armed. The old trigger
  never re-armed one, because nothing fired until the next push. Without this
  rule, a 10-minute sweep would put an ejected pull request back in the queue
  at the same head every 10 minutes.
- `lane-fix-name` moved to its own `lane-fix-name.yml`, on `pull_request`. It
  runs the pull request's copy of the script with a read-only token. That is
  pull request code, so phase-559's H6 keeps it out of `automation.yml`.

After this change, no workflow uses `pull_request_target`, which is what
`CONTRIBUTING.md` already said.

## What it costs

There are two costs. First, a pull request readied after its checks went green
arms within 10 minutes, where the old trigger armed it at once. Second, a
sweep runs `automation.yml` 144 times a day. The sweep reads every open pull
request: a dry run on 2026-12-03 took 62 s over 78.

Disarming with `gh pr merge --disable-auto` does not stick, because the next
sweep re-arms the pull request. Opt out with the label or a draft instead.
