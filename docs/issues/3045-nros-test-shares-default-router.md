---
id: 3045
title: "`nros test` joins whatever router is on the image's default locator, so two runs on one host cross-talk"
status: open
type: bug
severity: medium
area: [cli, test, run]
related: [phase-578, 1009, 2315]
found: 2026-11-30
---

**Remaining (2026-12-06):**
- The acceptance measurement as written: two `nros test` runs at once, each with a subscriber on its own router. The host and QEMU halves are done and measured one run at a time (below).
- Under a QEMU forward, the guest's gateway (`10.0.2.2` on every QEMU board) stays reachable inside the network: the forwarded router answered there. Traffic the gateway routes off-subnet is untested with the host alias moved.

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

## Host half (2026-12-06)

`nros run --router own` is `auto` with one difference: a host image's zenoh
router is the run's own. The run asks the kernel for a free loopback port,
starts `rmw_zenohd` there through the same resolver `auto` uses, never reuses
a router already listening, and hands the image the address as
`NROS_LOCATOR`. The router is a member of the run's process group, so the run
stops it, and only it, when the image ends. `nros test` passes `--router own`
for every local test.

An XRCE agent is unchanged.

Measured on the host: the linux talker example, run by `nros test` while a
`rmw_zenohd` held `tcp/127.0.0.1:7447`, passed with its own router on
`tcp/127.0.0.1:45675`. The image's boot line read `locator
tcp/127.0.0.1:45675 (env)`, and the port was closed once the run ended.

## QEMU half (2026-12-06)

An emulator on QEMU's user network reaches the run's own router through a
guest forward of the address its image dials. The plan's `nic` gains
`guestfwd=tcp:<locator host>:<port>-cmd:<nros> dev relay 127.0.0.1:<own
port>`. `nros dev relay` is a dev-tier verb (RFC-0117), so no `socat` or
`netcat` is needed on the host.

Three facts were measured on `mps2-an385-freertos`, the talker example:

- QEMU refuses a guest forward on its own host alias, `10.0.2.2`, which is
  exactly what an emulated image dials ("Conflicting/invalid host:port in
  guest forwarding rule"). The run therefore moves the alias to
  `host=10.0.2.254`, which frees `10.0.2.2` for the forward. A board whose
  `nic` states its own `net=` or `host=` is left alone and served as `auto`
  serves it.
- A `tcp:` forward target would be one connection, opened when QEMU starts.
  The `cmd:` target starts one relay per guest connection.
- QEMU forks the relay twice, so it is not in the run's process tree. It
  ends with its connection: when QEMU exits, and at the latest when the
  run stops its own router.

Measured:

- With nothing on 7447, `nros test` passed, which it can only do through
  the forward.
- With a bystander `rmw_zenohd` on 7447, `nros run --router own` ran for
  60 s. Its relay (the one naming the run's own port) was killed after
  about 8 s of publishing. QEMU started a second relay for the guest's
  re-dial, and that relay stayed connected to the run's own router until
  the end. Publishing ran from message 1 to message 57 with no gap. No
  relay was left after the run.

## When a run cannot be isolated

`own` cannot isolate every image:

- An XRCE agent's or serial link: `own` starts a zenoh router only.
- An emulator with no user network the run can forward: no `nic`, or a
  board stating its own `net=` or `host=`.
- An image whose BUILT configuration dials QEMU's host alias for something
  other than its router or gateway. Moving the alias would take that
  service away. The run reads the Zephyr image's merged
  `<build_dir>/zephyr/.config`. In-tree, two zenoh images name
  `CONFIG_DNS_SERVER1="10.0.2.2:15353"`, the DNS stand-in for their SNTP
  server: `pubsub_bringup` on mps2-an385 Zephyr and `smp_sntp_bringup` on
  qemu-cortex-a53. `guestfwd` is TCP-only, so that UDP service cannot be
  forwarded instead.

Asked for (`nros run --router own`), such a run is refused, naming the
reason (for the alias, the key, its value and the file). Chosen by
`nros test`, it runs as `--router auto` would, and the test's line and
summary say `NOT isolated: <reason>`, so a cross-talk red is explainable.
