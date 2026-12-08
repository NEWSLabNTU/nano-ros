---
id: 3158
title: "island-snapshot-check hangs on a cold runner: a treeless unshallow from a branch tip never finishes"
status: open
type: bug
severity: high
area: [ci]
related: [5203]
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

## Siblings, not changed

`scripts/lib/claim-provision.sh` and the gate lanes also run
`--filter=tree:0 --unshallow`. They do so on hosted runners, from merge-group
or `main` checkouts, which is the 2 s case above. They should be re-checked if
a lane starts from a branch tip that is not on the fetched ref.
