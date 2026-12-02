---
id: 3041
title: "A fresh linux talker logs an ERROR that a /parameter_events message was not published, on its first spin"
status: open
type: bug
severity: medium
area: [runtime, params, cli]
found: 2026-11-30
related: [2023, phase-578, phase-554]
---

## What happens

A project made by `nros new --template talker --board linux`, run with no
change (`nros test`, which is `nros run` graded), prints this ERROR once,
right after its first `Publishing:` line:

```text
[INFO] tw_node: [9965784.102210] Publishing: 'Hello World: 1'
[ERROR] nros: [9965784.102270] 1 /parameter_events message(s) were not published: the change log (PARAMETER_EVENT_LOG_LEN) filled between two flushes, an event did not fit the parameter-service reply buffer (NROS_EXECUTOR_PARAM_SERVICE_BUFFER_BYTES) and was refused rather than truncated, or the publish failed. The parameters themselves changed.
```

The user changed no parameter, so an ERROR from a fresh template is noise at
best. If the event really is lost, it is a defect: the first event a
`ros2 param` / `rqt` peer would see is missing.

Measured on host 175 on 2026-11-30, main plus the `nros test` branch, which
does not touch the runtime. Each project was fresh and unchanged, and the
lines are its `console.log`:

| Project | Board | ERROR lines |
| --- | --- | --- |
| Rust talker | `linux` | 1, line 8, right after the first publish (line 7) |
| C talker | `linux` | 1, line 8, the same |
| Rust talker | `linux` (a second project) | 1, line 8 |
| Rust talker | `mps2-an385-freertos` (QEMU) | 0 |
| C talker | `mps2-an385-freertos` (QEMU) | 0 |

So it is the host board, in both languages, and not the FreeRTOS board.

## Where

`packages/core/nros-node/src/executor/spin.rs`,
`report_parameter_events_lost`. It is the one line for three different
causes, and `lost` counts all of them together:

1. the server's change log overflowed (`take_parameter_events_dropped`);
2. an event did not fit the reply buffer (`encode_parameter_event` returned
   `None`);
3. `publish_raw` failed.

The message names all three and does not say which happened.

## Cause

The cause was the second of the three: the event did not fit the reply
buffer. Splitting the line into one per cause showed it at once on `linux`:
"1 /parameter_events message(s) were not published: the event did not fit
the parameter-service reply buffer".

The parameter services' buffer pair is sized from the contract's declared
parameters when the contract is carried
(`param_sizing::param_service_buffer_bytes`): the largest message the six
services can exchange (`param_service_bound`). A `ParameterEvent` goes out
through the same reply buffer, but the bound never priced it. A scaffolded
talker's contract declares `params: {}`, so the derived buffer was 52 bytes,
too small for the event every node sends at start-up. That event names
`use_sim_time`, which every node holds without declaring it, under the node's
full name. The event was refused on every boot.

`mps2-an385-freertos` showed no ERROR because no contract-derived size
reached it: its build keeps the 4096-byte default. The defect was in the
derived road, wherever a contract is carried, not in the board.

## Fix

In flight on PR #5113 (branch `fix/param-events-first-spin`), a draft held
for the release owner. The parameter services' size bound gains the
largest `ParameterEvent` the node can publish, and the lumped log line
becomes one line per cause. That PR archives this file as resolved.

## Next

- Land #5113.
- Then hold a scaffolded talker's console free of `[ERROR]`: `nros test`'s
  talker template gains `forbid = ["[ERROR]"]` on the scaffold's test.
