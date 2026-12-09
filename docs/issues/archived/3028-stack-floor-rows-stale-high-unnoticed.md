---
id: 3028
title: "Two stack-floor rows record a static walk about 33 % above what main walks, so the drift check cannot see a rise of up to 35 KB on them"
status: resolved
resolved: 2026-12-10
resolved_in: "drift_fall_pct = 5: a walk more than 5 % under a row's static is work in the drift lane's job summary, never a failure; the one row past the band (mps2 bare-metal talker) re-baselined on host 133"
type: bug
severity: medium
area: [memory, tooling]
related: [issue-2400, issue-2402, issue-2550, issue-2783, issue-3027]
found: 2026-11-29
---

## What happens

`just zephyr stack-floor-drift` holds each `[[observed]]` / `[[drift]]` row's
walk to the row's recorded `static`. A walk that rises more than
`drift_rise_pct` (2 %) over it fails. A walk that falls is a note and never
fails.

Two rows record a `static` far above what main walks today. Main's
`scripts/nros-stack-floor.py` walked each image, built on host 133 on
2026-11-29 with the walk cache off (`NROS_STACK_WALK_CACHE=0`):

| row | recorded `static` | main walks | gap |
| --- | ---: | ---: | ---: |
| `action-server/rust/zenoh@nucleo-f767zi-zephyr` | 103,240 | 69,448 | -32.7 % |
| `action-server/rust/zenoh@mps2-an385-zephyr` | 108,152 | 72,924 | -32.6 % |
| `pubsub_bringup@zephyr_cortex_m_talker_clock_sntp_resync` (SNTP_RESYNC) | 90,728 | 83,580 | -7.9 % |

The other rows sit within 1 % of what main walks.

On those rows the drift check is blind. The action-server walk could grow by
about 35 KB (to 105,304 B on nucleo, 2 % over the stale number) and the
check would print nothing but a note that the walk "fell".

## Why nothing else noticed

The drift check reports a fall as a note: "re-measure the row to reclaim
the RAM if the fall is real". Nothing turns a note into work, so a row only
gets re-measured when someone reads the log.

The note's advice is also wrong for these rows. Every `[[observed]]` row
carries `upper_bound`, so `nros new` stamps the template's stack from the
row's measured `peak` plus the margin, not from `static` (`recorded_floor`
in `packages/cli/nros-cli-core/src/cmd/new_workspace.rs`, issue 2783). A
stale-high `static` therefore costs no RAM in a fresh project. What it costs
is the drift check's sight. Each build still checks its own stack against
its own walk, so a real image is not under-checked. The lane that watches
the walk over time is the one that stops seeing.

## Ruling (2026-11-29)

The user ruled, asked directly in the manager session: **options 1 then 3,
not 2.**
- Re-baseline the stale rows after the nros12 release.
- From then on, the lane reports a fall beyond a band in the job summary as
  work to do, without failing.
- No two-sided band.

The fix lands with or after issue 3027's change, once the stack-floor hold
for the release lifts.

## Fix

The check should not be able to hold a row to a number its own walk no
longer reaches. The options as they were put for the ruling:

1. **Re-baseline.** Re-walk the three rows and record what main walks, with
   the date and host in `method`, as every earlier re-walk did. This is
   cheap and fixes today, but not the next drift.
2. **A two-sided band.** A fall beyond some percentage also fails, naming
   the row and the re-measure commands. Issue 2550's re-cut moves a walk a
   few KB either way, so the fall band has to be wider than the 2 % rise
   band (the falls measured here are 8 % and 33 %; the re-cuts in issue
   3027's table are under 4 %).
3. **Report a fall as work.** The nightly lane lists every row whose walk
   fell beyond a band, in the job summary, without failing it.

Issue 3027's change (relocation-backed image pointers) re-baselines no row,
and moves none of these three by more than 644 B on the same build.

## Acceptance

- After nros12, no row's recorded `static` is more than the fall band above
  what main walks (re-baselined, with date and host in `method`).
- A later fall beyond that band appears as a row in the drift lane's job
  summary, naming the row and the re-measure commands. It does not fail the
  lane.

## Resolution (2026-12-10)

Both halves of the ruling (options 1 then 3, no two-sided band) landed
together, after issue 3027's change.

**Re-measured first.** Since this issue was filed, phase-592 W6 changed the
walk (a per-cycle bound, RFC-0143 D3b). Issue 3027's re-measure on main
e4d70e6687 (2026-12-09, host 133) put 8 of the 9 rows AT OR ABOVE their
recorded `static`. Those are notes for `upper_bound` rows, not stale-high
rows. One row now sits past the band:

| row | recorded `static` | walked | gap |
| --- | ---: | ---: | ---: |
| `qemu_bsp_talker_bringup@mps2-an385-baremetal` | 248,284 | 232,860 | -6.2 % |

Its `walk_floor` (253,924 B) held the recorded max 21,064 B above the walk.

**1. Re-baseline.** On main 06a5146725 (host 133), `scripts/stack-floor-drift.py
--only qemu_bsp_talker_bringup@mps2-an385-baremetal` walked 232,860 B. The
row now records that, with the date, host and main in `method`, and its
`walk_floor` is retired. A re-run reads `OK: ... 232860 B, as recorded`.
No other row is past the band, so no other row moved.

**3. Fall as work.** `config/stack-floors.toml` gains `drift_fall_pct = 5`.
That is wider than the 2 % rise band, because issue 3027 measured re-cuts
under 4 % and the walk_floor rows record 2.3 % between checkouts.
- `static_drift(..., fall_pct)` returns "work" for a walk more than the
  band under `static`, naming the row, the gap it hides and the re-measure
  commands. A fall within the band stays a note.
- `stack-floor-drift.py` appends a "Stack-floor rows to re-measure"
  section to `$GITHUB_STEP_SUMMARY`. A clean run writes nothing, and the
  lane never fails on a fall.
- `--validate-table` refuses a table without the band, or with one no
  wider than `drift_rise_pct`.
- The twin lane passes no band, so its verdicts are unchanged.

Seen live before the re-baseline: the same `--only` run printed the row as
`WORK: ... FELL to 232860 B, -6.2 % ... a rise of up to 21064 B passes this
check unseen` and wrote the summary section, with `0 failed`.
