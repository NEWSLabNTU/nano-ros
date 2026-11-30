---
id: 3048
title: "A board test's FAIL row shows the console-tail header instead of why it failed, and each run overwrites the last run's logs"
status: resolved
type: bug
severity: low
area: [cli, test]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/flash-monitor-batch"
---

## What happens

Measured by NXP 175 on an MR-CANHUBK344, main 79cc597954, with an
expectation the image never prints:

```text
FAIL  talker_cpp_node_bringup:zephyr   board mr-canhubk3-zephyr   66.0 s  nros monitor: the console's last lines:
```

The one-line row takes the first line of the monitor's failure text, which
is the header of the console tail. The reason, `timed out after 30.0 s
without `this line is never printed``, is two lines further down. The
summary block below it prints the whole text, so the reason is there, but the
row that a reader scans and `--json` reports does not say it.

Second, every run of an image writes to the same run directory
(`build/nros/run/<image>/`), so a second run overwrites the first run's
`console.log` and `flash.log`. Comparing a pass with a fail means copying the
logs out by hand between runs, which is what the reporter did.

## Direction

- The row's detail is the failure reason: the monitor reports it as its own
  field, or the row takes the line naming the reason, not the first line.
- Keep a run's logs per run (a timestamped or numbered directory, with the
  latest linked), or say in the summary that the logs are the last run's.

## Acceptance

A forced failure's row reads `timed out after 30.0 s without …`, in the
table and in `--json`. Two runs in a row leave both runs' logs.

## Fix

The row takes the last `nros …` line that is not a header ending in `:`
(`failure_reason`), so it reads "nros monitor: timed out after 30.0 s
without …". Each `nros test` run copies every test's `*.log` into
`build/nros/test/run-<unix seconds>-<pid>/<image>/` and reports that copy as
the test's log; the shared run directory is unchanged. Tests use the board
run's own lines, and two runs in a row.
