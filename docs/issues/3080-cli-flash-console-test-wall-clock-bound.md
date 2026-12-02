---
id: 3080
title: "`a_failed_probe_flash_is_its_own_exit_and_stops_the_console` checks a wall clock, not the console, and fails under load"
status: open
type: test-gap
severity: low
area: [cli, testing]
related: [issue-3047]
found: 2026-12-02
---

**Owner for the fix:** nros 175 (the flash verb, issue 3047).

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

Assert the thing named: the fake console records its pid on start. After `go()` returns, the test checks that
this process no longer exists (`kill -0` fails). Keep a generous upper bound, far above anything load produces,
only as a hang guard. The assertion then means "stopped", whatever the host load.

## Why no quarantine entry

`check cli-tests` runs the CLI workspace with plain `cargo test`, not nextest with a junit, and the quarantine
(`scripts/test/quarantine.py --demote`) only rewrites a nextest junit. An entry for this test would be inert:
it would read as quarantined while the test still blocks. That coverage gap is #5204's to close.
