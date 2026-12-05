---
id: 3124
title: "The gate sizes its token pool and nextest jobs from nproc, so on a shared host its long lanes run past their timeout"
status: resolved
resolved: 2026-12-05
type: bug
area: [ci, build]
severity: medium
found: 2026-12-05
related: [3125, 2625, 2683]
---

## What happens

`scripts/build/gate-lane.sh` sized the lane's jobserver pool
(`tokens=${NROS_GATE_TOKENS:-$(nproc)}`) and its nextest job count
(`jobs=${NROS_GATE_JOBS:-$(nproc)}`) from `nproc`. That assumes the host is
idle. A gate host that is shared with other people's work is not.

Measured on newslab-142 (aarch64, 80 CPUs), 2026-12-05:

- With no nano-ros gate running, the 1-minute load sampled every 30 s over
  about 15 minutes was min 24.8, median 31.0, max 39.6. Most of it came from
  another user's long-running training jobs, about 11 CPUs steady, plus
  services.
- `just check workspace-all` alone, on main `0a04d7f30c` with sccache on, took
  545 s. `just check island-shaped-workspace` alone took 310 s. Two other gate
  hosts run `workspace-all` in 123–200 s inside a full gate.
- Inside `just ci gate`, `build::check::workspace-all` took 886–1533 s on
  2026-12-04 and 1811 s and 2142 s on 2026-12-05. It then hit its 2400 s
  nextest timeout on three runs in a row (2402 s, 2401 s, 2400.9 s), once
  alongside `build::check::built-feature-sets-clippy` (2400.9 s). The whole
  gate took 3723–4221 s.

The lane handed out 80 tokens and ran 80 nextest jobs on a host where about
30 CPUs were already taken. The two longest build lanes start near the end
(798–799 of 808), run under the most contention, and are the ones that time
out. The timeouts are a property of the host, but a reader of the verdict
cannot tell that from the gate's output.

Two things this is NOT, both checked:

- A gate running more processes than its declared `cpu:<n>` weight. That is
  ordinary: its cargo draws from the shared pool (`run-load-sampler.py`,
  issue 2625). None of the three timed-out runs reported a gate above the
  whole pool, which is the sign of a child outside the jobserver.
- Only the missing sccache pin (issue 3123). With sccache provisioned and on,
  the next run still timed out.

## Fix

`scripts/build/gate-host-share.py exports` measures the host once and prints
`export NROS_GATE_TOKENS=… NROS_GATE_JOBS=…` for whichever of the two the
caller has not set. The value is max(floor, nproc − ceil(load1)), with
floor = max(4, nproc // 4).

- `scripts/ci/run-lane-steps.sh` (every `just ci …` verb) runs it at the
  lane's start and exports the result. Each step's `gate-lane.sh` inherits the
  numbers.
- `gate-lane.sh` runs it too, for a lane started on its own (`just check
  fast`). With both numbers already set it does nothing, so a nested lane
  (`pristine-checkout`'s inner `check fast`) inherits its gate's.
- Measuring once is the point: a lane that measured for itself would count
  its own gate's earlier lanes in load1 and shrink because of its siblings.
  The self-test holds this. With both numbers inherited and load1 at 75 of
  80, nothing is resized, and no process is read.
- An explicit `NROS_GATE_TOKENS` / `NROS_GATE_JOBS` is never overridden.
- The first line of the lane states what was chosen and why:
  `gate host share: nproc 80, load1 21.8 at gate start -> NROS_GATE_TOKENS=58,
  NROS_GATE_JOBS=58 (free CPUs, floor 20; …)`.
- On an idle host (hosted CI) the result is nproc, as before.

`just check gate-host-share` runs the self-test.
