---
id: 3053
title: "`nros bench scan` finds only boards whose `[board.console]` states `usb`, and the book's Zephyr example board states none"
status: resolved
type: bug
severity: low
area: [cli, bench, boards, book]
related: [phase-578]
found: 2026-11-30
resolved: 2026-11-30
resolved_in: "fix/flash-monitor-batch (tool), docs/3053-bench-add (book)"
---

## What happens

Measured by NXP 175, main 79cc597954. A board descriptor without `usb` under
`[board.console]` is never matched, so a board test has no console port:

```text
nros-runner: the plan carries no console port...
```

and the scan says:

```text
no attached device matches the USB id of a board's [board.console] usb (0 board(s) state one)
```

Adding `usb = "0403:6001"` (the FT232) and `baud = 115200` made it work.
The in-tree `nucleo-f767zi-zephyr` descriptor, the book's Zephyr example and
the one a user copies to start a board, states no `usb`, so a copied
descriptor fails the same way.

## Resolution

Manager ruling, 2026-11-30: no USB id is the board's to state when its console
is on pins and read through an adapter the user supplies (FT232, CP2102,
CH340, …), so the Nucleo-F767ZI descriptor keeps stating none. A descriptor
states `[board.console] usb` only when the USB bridge is on the board.

- **Tool** (fix/flash-monitor-batch): `nros bench add <board> --port <device>`
  records the adapter by its USB serial number and refuses a device with
  none. The "no console port" refusal and an empty `nros bench scan` name it.
- **Book:** *Flash a real board* shows `nros bench add`, and `--port` /
  `NROS_PORT` for an adapter with no serial number. The Nucleo pages point
  there, and *Add a board* says when to state `usb`.
