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

- Every in-tree hardware board's `[board.console]` states its `usb` id where
  the console is a USB bridge, and the book's add-a-board page says the field
  is what `nros bench scan` matches.
- The "no console port" refusal names the fix: state `[board.console] usb`,
  or pass the port.

## Acceptance

A descriptor copied from the book's example, with its probe attached, is
found by `nros bench scan`, and a board test gets its console port.
