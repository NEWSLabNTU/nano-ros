---
id: 3158
title: "island-snapshot-check hangs on a cold runner: a treeless unshallow from a branch tip never finishes"
status: resolved
resolved: 2026-12-09
resolved_in: "every filtered unshallow goes through nros_fetch_base_history, which fetches the base tip first and bounds both fetches; check-history-object-reads refuses a raw one in scripts, recipes and workflows"
type: bug
severity: high
area: [ci]
related: [5203, issue-2442, issue-1476]
found: 2026-12-08
---
## Seen

On runner 118, island-snapshot-check's "Fetch main's history for the merge
base" step hung until the job's 45-min timeout twice: runs 48021557204
(08:39–09:24Z) and 48029302307 (09:26–10:11Z). Both were 243's
`fix/qemu-index-nros9`, which nros13 must carry. The same job on the same
runner had passed in minutes six times on 12-05 to 12-07 (e.g. 47775344181).

## Measured (runner image, git 2.34.1)

All runs start from actions/checkout's depth-1 fetch of that run's branch tip
(a commit on 243's branch, not on main), in `nano-ros-runner:local`:

| next step | result |
| --- | --- |
| `fetch --filter=tree:0 --unshallow origin main` | **killed at 120 s, still running**; the repo printed "Auto packing the repository in background" repeatedly |
| the same, from a depth-1 checkout of `main` itself | 2 s |
| `fetch --filter=blob:none --unshallow origin main` | 30–31 s, merge base found, 88 MB |
| `fetch --depth=200`, then `--deepen` until a merge base exists | 6 s |

So it is the treeless unshallow from a tip that is not on the fetched ref.
It is not the network (the checkout fetch in the same job took 7 s), and not
credentials.

## Why it appeared now

Before #5203 (W5), the runner kept its checkout between jobs. There the
unshallow failed at once (`2>/dev/null`), and the fallback fetch was a no-op.
Since 118's W5 rollout on 2026-12-08, every job starts cold, so this was the
first time the treeless unshallow actually ran on the runner. The step's
stderr was discarded, so the log showed nothing for 45 min.

## Fix

The step fetches `--filter=blob:none` (commits and trees; the diff fetches the
blobs it reads), unshallows only when the repo is shallow, keeps its stderr,
and has `timeout-minutes: 5`. That is 30 s cold in the runner image, and 0 s
when it is already fetched.

## The class, and the sweep (2026-12-09)

The cause was never `tree:0` itself. It was a filtered unshallow from a
branch tip with the base branch's own tip absent. Measured on
newslab-server133 (git 2.34.1, the runner image's version), each run starting
from a depth-1 checkout of a branch tip that is not on main
(`fix/stack-walk-path-variance-r3`):

| fetch | result |
| --- | --- |
| `--filter=tree:0 --unshallow`, main's tip absent | killed at 120 s, still running |
| `--depth=1` of main's tip, then `--filter=tree:0 --unshallow` | 2 s + 7 s, merge base found, 65 MB |
| `--filter=blob:none --unshallow`, main's tip absent | 41 s, merge base found, 88 MB |

`claim-provision.sh` was safe only because it fetched the base tip first. A
comment held that rule, and no check did. So:

- **One helper.** `nros_fetch_base_history <base> <tree:0|blob:none>
  <timeout-s>` lives in `scripts/lib/git-history.sh`. It fetches the base tip
  at depth 1, then unshallows with the chosen filter. Both fetches are
  bounded (`NROS_DEADLINE`), keep their stderr, and run with no prompt. A
  checkout that is not shallow is left alone.
  - Its self-test builds the branch-tip shape (a depth-1 clone of a side
    branch not on main) for both filters, and checks the result: no longer
    shallow, merge base found. It also checks that an unknown filter
    refuses and that a full clone fetches nothing.
- **Both real sites call it.** `claim_git_history` uses tree:0 with 300 s.
  The island-snapshot-check step uses blob:none with 240 s inside its
  existing `timeout-minutes: 5`; it keeps blob:none because it diffs the
  merge base's tree.
- **A gate.** `check-history-object-reads` (issue 2442's gate) refuses a
  `fetch` that combines `--unshallow` with `--filter` outside the helper.
  - It reads in scripts and recipes, as before, and now in
    `.github/workflows/*.yml`. Workflows are held to the fetch rule only:
    the old-tree reads they already make were never triaged against 2442's
    rule. Four of them are listed in the PR.
  - Its shell reader now sees `git` behind a deadline
    (`"${NROS_DEADLINE[@]}" 300 git ...`, `timeout ... git ...`). That was
    exactly how main's `claim-provision.sh` line hid from it.
  - Negative control: the gate run over main's `claim-provision.sh` and
    island workflow flags both lines.

Checked and not changed:

- `scripts/ci/pin-baseline.sh` runs `submodule update --init --filter=tree:0`
  (a fresh partial clone, not an unshallow), unfiltered `--unshallow` in
  submodule stores, and a `--filter=tree:0` fetch of one sha. None of these
  is a filtered unshallow. They swallow stderr, so a stall there would show
  as a job timeout. That is worth knowing, but it is not this defect, and it
  was not measured here.
- `scripts/lib/git_history.py` and `git-history.sh` self-tests unshallow
  local `file://` repos, which cannot stall this way. They are the helper's
  own files, which the gate exempts.

After #5700, run 48256454084 (2026-12-09 07:58Z, 118's runner) passed the
step in 33 s. Run 48321914322 hung the same day on a branch 88 commits
behind #5700, which is the old bug on a stale branch. Rebasing that branch
clears it.
