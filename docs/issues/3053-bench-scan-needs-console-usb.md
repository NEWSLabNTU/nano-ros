---
id: 3053
title: "`nros bench scan` finds only boards whose `[board.console]` states `usb`, and the book's Zephyr example board states none"
status: open
type: bug
severity: low
area: [cli, bench, boards, book]
related: [phase-578]
found: 2026-11-30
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

## Direction

Ruled by the manager, 2026-11-30: no USB id is the board's to state when its
console is on pins and read through an adapter the user supplies (FT232,
CP2102, CH340, …). The Nucleo-F767ZI descriptor's choice to state none stays.
A descriptor states `[board.console] usb` only when the USB bridge is on the
board. The adapter is recorded on the user's machine instead:

- **Docs (this side done):** *Flash a real board* says the scan cannot find
  such an adapter and shows the `[[board]]` bench entry to write by hand
  (board name and the adapter's serial number), or `--port` / `NROS_PORT`
  for an adapter with no serial. The Nucleo pages point there, and *Add a
  board* says when to state `usb`.
- **Tool (175, fix/flash-monitor-batch):** the "no console port" refusal
  and an empty `nros bench scan` name the fix (record the adapter, or pass
  `--port`), and `nros bench add <board> --port <device>` writes the entry
  from the device's USB serial number, refusing a device that has none. When
  it lands, the docs show `nros bench add` in place of the hand-written
  entry.

## Acceptance

A Nucleo-F767ZI read through a user's adapter, recorded as the book says, is
found by `nros flash` and `nros test` on any USB port. The "no console port"
refusal names how to record it. The issue closes when the docs, the refusal
text and `nros bench add` have all landed.

## Progress (2026-11-30)

The tool half is done on fix/flash-monitor-batch: `nros bench add <board>
--port <device>` records a device a scan cannot match, keyed by its USB
serial number (an adapter with none is refused, naming `--port`), and the
"no console port" refusal and an empty scan name it.
