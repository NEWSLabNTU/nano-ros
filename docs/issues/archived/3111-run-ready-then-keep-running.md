---
id: 3111
title: "`nros run` and `nros flash --monitor` cannot say the image is ready and then keep it running"
status: resolved
type: enhancement
severity: medium
area: [cli, run, test]
related: [issue-2863]
found: 2026-12-04
---

## What was missing

A downstream CI (the safety island, GitHub #5489) starts an image, runs a
multi-minute simulation scenario against it, then tears it down. `nros run`
offered two ways to watch the console, and neither fits:

- `--expect TEXT` stops the run, and with it the image, the moment `TEXT`
  appears, so the scenario has nothing to talk to.
- `--settle SECONDS` keeps watching after the match, but for a fixed window
  the caller must guess, and then it stops the image too.

The workaround was to start `nros run` in the background with no expectation
and poll its `console.log` for the ready line by hand, which also lost the
`--forbid` grading: the run's exit code said nothing about a crash line.

Seen on nros 0.6.0 (pin `0.6.0-nros11`):
`nros run host --expect 'island ready'` exits 0 on the match and the island
stops.

## Resolution

Two flags on the shared grading (`nros run`, `nros flash --monitor` and
`nros monitor` all take them, because all three grade through
`target_session`):

- `--ready-expect TEXT`: an expectation like `--expect` that, once met, does
  not stop the run. The run prints `nros: ready after N s: <line>` and keeps
  going. Repeatable and mixable with `--expect` / `--expect-regex`; every
  pattern must match before it is ready.
- `--ready-file PATH`: the line the run became ready on is written to `PATH`
  at that moment, whole (a temporary file renamed into place), so a script can
  wait for the file to exist. It needs an expectation to say what ready is,
  and it holds the run the same way.

A held run ends in one of these ways, each with its own exit code:

| how it ends | exit |
| --- | --- |
| Ctrl-C, SIGTERM or SIGHUP after it was ready | 0 |
| a `--forbid` / `--forbid-regex` line, at any point in the run | 1 |
| the target ends on its own while held, whatever its code | 1 |
| not ready by `--timeout` (which bounds the time to ready only) | 1 |
| a member it needs (the router or agent it started) dies | 2 |
| Ctrl-C, SIGTERM or SIGHUP before it was ready | 130 |

On every one of them the whole process group is stopped: SIGTERM, then
SIGKILL after the teardown grace. That group holds the runner, the emulator
or host process, and any router or agent the run started, so nothing outlives
the stop. `--settle` cannot be combined with a hold: one is a bounded window,
the other waits for a stop.

Typical CI use:

```console
$ nros run host --ready-expect 'island ready' --ready-file build/ready \
      --forbid-regex 'FATAL|panicked' --timeout 120 &
$ RUN=$!
$ while [ ! -e build/ready ]; do sleep 1; done
$ ./run-scenario.sh
$ kill -TERM $RUN; wait $RUN   # 0, or 1 if a forbidden line fired
```

## Tests

- `target_session`: a held run is ready, writes its file, outlives
  `--timeout`, and is `Stopped` (exit 0) on a signal; stopped before ready is
  `Interrupted` with no file; a forbidden line after ready fails it; a target
  ending while held is `EndedWhileHeld` (exit 1) even with code 0.
- `run_exec`: the flag rules through clap (`--ready-file` alone is refused,
  `--ready-expect` is the expectation, `--settle` with a hold is refused), and
  end to end through `execute` with a fake runner: ready file written, exit 0
  on the stop, and the runner's process gone afterwards.
