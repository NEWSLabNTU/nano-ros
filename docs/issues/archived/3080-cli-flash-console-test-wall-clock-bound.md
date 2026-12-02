---
id: 3080
title: "`a_failed_probe_flash_is_its_own_exit_and_stops_the_console` checks a wall clock, not the console, and fails under load"
status: resolved
type: test-gap
severity: low
area: [cli, testing]
related: [issue-3047]
found: 2026-12-02
resolved: 2026-12-02
resolved_in: "fix/flash-console-stop-assert"
---

## What happens

`nros-cli-core`'s `cmd::flash::tests::a_failed_probe_flash_is_its_own_exit_and_stops_the_console`
failed in a pre-push run under load on host 139, at flash.rs:591, with "the console was not stopped".
Run solo it passed 3 of 3, in 1.08 s each.

## Why it reads as a defect it may not be

The assertion is `started.elapsed() < 10 s`. The message says the console was not stopped, but what it measures
is how long the whole verb took. That time includes:

- the fake flash polling for the console to come up, up to 5 s (100 × 50 ms);
- a fixed 1 s sleep before the flash exits;
- spawning the fake flash and the fake console, and stopping the console, all under whatever load the host carries.

Under a loaded pre-push the polling alone can use most of the budget before the console is even asked to stop.
A correctly stopped console can therefore fail the test. A console that is never stopped would also fail it,
but only after the 30 s `sleep` the fake console runs, so the 10 s bound does not separate the two cases.

## Fix (not a retry, not a longer bound)

The test asserts the thing named: the console's process is gone.

- The fake console records its pid and `exec`s a ten-minute sleep, so it cannot end on its own inside the test.
  With the old 30 s sleep a pid check alone would have PASSED an unstopped console: the run waits on a gate
  that never opens, the console exits by itself, and its pid is gone either way.
- The test expects a line the console never prints, with a 600 s timeout, so grading cannot end the run either.
  Only the failed flash's stop can.
- `go()` runs on its own thread behind a 120 s hang guard ("the console was not stopped: the run is still
  waiting on it"), far above any load and far below the console's ten minutes.
- After it returns, `/proc/<pid>` must be absent or a zombie.

## Acceptance (2026-12-02)

- Fixed test: passes in 1.09 s.
- Mutation (`gate.shut()` removed from `flash_and_monitor`, so the console is never stopped): FAILS at the
  guard after 120 s, "the console was not stopped: the run is still waiting on it". Restored, never committed.
- A full gate on the fixing branch.

## Why no quarantine entry

`check cli-tests` runs the CLI workspace with plain `cargo test`, not nextest with a junit, and the quarantine
(`scripts/test/quarantine.py --demote`) only rewrites a nextest junit. An entry for this test would be inert:
it would read as quarantined while the test still blocks. That coverage gap is #5204's to close.
