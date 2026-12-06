---
id: 3045
title: "`nros test` joins whatever router is on the image's default locator, so two runs on one host cross-talk"
status: resolved
type: bug
severity: medium
area: [cli, test, run]
related: [phase-578, 1009, 2315]
found: 2026-11-30
resolved: 2026-12-01
resolved_in: "fix/test-owns-its-router"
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

## Fix

A new router mode, `own` (`nros run --router own`), which `nros test` uses
for every local test: a zenoh router of the run's own, on a free loopback
port, started without the reuse probe, and the image pointed at it
(`run_exec::own_router`).

- **A host image, or a Linux image under QEMU user mode,** built by cargo or
  CMake reads `$NROS_LOCATOR` at launch. The plan states that fact as
  `args.locator_env` (decided in `run_plan`, where the build road is known),
  and the runner is started with the variable set.
- **A QEMU image** keeps its baked `tcp/10.0.2.2:<port>`. The plan gains
  `args.user_net_redirect`, and `nros_qemu_ladder::plan_line` (the one
  renderer the qemu runner executes) adds `guestfwd` to the user network,
  sending that connection to the run's port.
  - **Measured on mps2-an385-freertos, 2026-12-01:** slirp refuses a forward
    on its own host alias ("Conflicting/invalid host:port"), so the alias
    moves to `10.0.2.4` first.
  - **The forward form:** the `tcp:` form needs no helper program and was
    measured equal to `cmd:nc`. The talker published 22 times to a router on
    17447 with nothing on 7447.
- **Multicast scouting is off** on these routers, so two of them on one host
  never find each other.

## Measured

Three `nros test` runs at once, beside a bystander router on 7447 with a
listener of its own: a host talker, the mps2-an385-freertos talker, and a
host listener whose test expects `I heard`.

- **With the fix:** each run started its own router on a different port. The
  talkers PASS, the listener FAILs (it hears nobody), and the bystander
  heard 0.
- **Mutation (`nros test` back on `auto`):** all three reused 7447, the
  listener test PASSED on another run's talker, and the bystander heard 2.

## Not covered (unchanged; the run says so)

- **An image whose locator is built in, outside QEMU** (Zephyr `native_sim`),
  and **a real board** (`--board`) still use the router at their locator.
  Both need a build-time locator knob. The first is rare under `nros test`,
  and the second is never reached by a plain `nros test`.
- **An XRCE link** still starts its agent on the image's port.
