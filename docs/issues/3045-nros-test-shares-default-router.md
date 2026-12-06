---
id: 3045
title: "`nros test` joins whatever router is on the image's default locator, so two runs on one host cross-talk"
status: open
type: bug
severity: medium
area: [cli, test, run]
related: [phase-578, 1009, 2315, phase-589]
found: 2026-11-30
---

## What happens

`nros test` runs each local test through `nros run`'s own execution
(`run_exec::execute_report`) with the router switch at its default, `auto`.
`auto` serves the image's link at the locator the image was built with, which
for a scaffolded image is the default `tcp/127.0.0.1:7447`. When a zenoh router
already answers there, it is reused (issue 2315), and `nros run` prints
"reusing the zenoh router already listening on …".

So a test shares its router with whatever else is on that port:

- A developer who runs `nros test` beside their own `zenohd` (or
  `just zenohd`) puts the test image on their graph. Their nodes see the
  test's `/chatter`, and the test's console can show traffic it did not
  produce. A grade that `expect`s a subscriber line can pass on someone
  else's publisher.
- Two `nros test` runs on one host, such as two CI jobs on a shared runner,
  join one router. That is issue 1009's class, one layer up: there the DDS
  bus, here the zenoh router.

## Why CI does not run board examples yet

Found while planning to run the board-example fixture rows (#5103, phase-578
W6 follow-up 2) with `nros test`. Until this is fixed those rows stay
build-only in every lane, and the test side refuses to run one (nros 241's
Zephyr rows already do). `nros test` stays the check a user runs by hand.

## Direction

Each run owns its router: allocate a free port, start a router there, and
point the image at it.

- **A host image** reads its locator at launch, so the run passes it in the
  environment.
- **A QEMU image** keeps its baked locator. QEMU's user-mode network can
  forward the guest's connection to the router address it dials to whatever
  host port the run allocated (`guestfwd` for an address the guest dials,
  `hostfwd` for the other direction), so no rebuild is needed. To measure on
  `mps2-an385-freertos` before designing anything for the rebuild path.
- **A real board** (`--board`/`--all` only) has its locator baked and no
  emulator to redirect it, so it needs a build-time locator knob. It is the
  rare case, and it is never reached by a plain `nros test`.

## Acceptance

Two `nros test` runs of the same scaffolded talker at once, on the host and on
`mps2-an385-freertos`, each with a `zenohd` already on 7447, never see each
other's or the bystander's traffic, measured by a subscriber on each router.
Then the board-example rows can run their test tables in a lane.
