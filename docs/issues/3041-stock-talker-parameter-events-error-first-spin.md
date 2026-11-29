---
id: 3041
title: "A fresh linux talker logs an ERROR that a /parameter_events message was not published, on its first spin"
status: open
type: bug
severity: medium
area: [runtime, params, cli]
found: 2026-11-30
related: [2023]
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

## Next

- Find which of the three it is on `linux`. Count each one separately for a
  run, or give the line the cause. The FreeRTOS images do not show it, so
  compare what differs on the host: the buffer size knob, the change-log
  length, or a publisher whose first publish happens before its session is
  ready.
- Whatever the cause, a stock template must start with no ERROR. If the
  event is lost, fix the loss. If it is not (a startup event with no
  subscriber, say), the line must not count it. A test should hold the
  scaffolded talker's console free of `[ERROR]`.
