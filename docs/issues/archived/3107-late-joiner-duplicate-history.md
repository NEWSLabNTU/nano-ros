---
id: 3107
title: "A late stock subscriber to a transient-local zenoh publisher intermittently receives the history twice, interleaved"
status: resolved
type: bug
severity: medium
area: [rmw, zenoh, qos, interop]
related: [issue-1709, issue-2366]
found: 2026-12-04
resolved: 2026-12-05
resolved_in: "GitHub #5504 (00b64e0c02)"
---

## What happens

`nros-tests::qos_override_e2e::a_late_joiner_receives_the_declared_history`
fails intermittently. A nano-ros talker publishes a counter at 1 Hz on a
TRANSIENT_LOCAL `KEEP_LAST(5)` publisher. A stock `ros2 topic echo
--qos-durability transient_local --qos-depth 5` (rmw_zenoh, humble) is
started after it. That subscriber should receive the last five samples once,
in order, and then the live stream. Instead it sometimes receives the
retained history twice, interleaved with itself. The first five values it
printed in failing runs:

```text
[3, 4, 5, 3, 4]
[3, 4, 3, 4, 5]
[3, 4, 5, 6, 3]
[3, 3, 4, 5, 6]
[6, 7, 8, 4, 5]
```

So every retained sample is delivered, but some are delivered twice. A stock
ROS 2 node that latches on a transient-local topic sees duplicates.

## Rate

- On host 175, solo (`--test-threads=1`), current main `e5d95152c3`: 11 of 20
  runs failed.
- It also fails solo at `0021dec073`, the last commit on which the hosted
  live-peer lane was green. So this is not a recent regression. The hosted
  runner meets it less often: 7 green runs in a row, then GitHub #5446
  (run 47264479659, commit `fba3c8854c`, `[3, 3, 4, 5, 6]`).

## Repro

```console
$ source ./activate.sh
$ NROS_FIXTURE_ID=workspace-features-rust-qos scripts/build/workspace-fixtures-build.sh linux rust
$ cargo nextest run -p nros-tests --test qos_override_e2e --test-threads=1 \
    -E 'test(a_late_joiner_receives_the_declared_history)'
```

Repeat it about ten times; roughly half fail.

## Cause: introduced by issue 2366's fix

Measured on host 175, 10 solo runs each:

- `25d32691e0`, the commit before issue 2366's fix: 10 of 10 pass.
- `ca657d15d0`, issue 2366's fix: fails on run 3 (`[3, 3, 4, 5, 6]`).

That fix made a transient-local publisher declare a liveliness token on its
cache queryable's key, `<topic>/@adv/pub/<zid>/<eid>/_`, "as the stock
advanced pub/sub does". A stock advanced subscriber that sees the token treats
the publisher as a late joiner and queries its cache individually, on top of
the global history query it sent when it started. The queryable answers each
query with its whole retained ring, so the history arrives twice.

The fix also gave a nano-ros subscription a per-publisher (GID, seq)
de-duplication table, which is why its own measurements (nano-ros on both
sides) delivered exactly once. The stock subscriber does not de-duplicate on
the rmw attachment's GID and sequence number. A stock advanced publisher
avoids the duplicate because its samples carry zenoh source info, a source id
plus a sequence number, which the advanced subscriber drops repeats by. Whether
ours carry it has not been checked yet; that is the next thing to confirm.

Fix direction, for the owner of issue 2366's change:

- Carry zenoh source info on the publisher's puts and history replies, as the
  stock advanced publisher does. Then a stock subscriber de-duplicates the two
  answers itself, and the token can stay.
- Or answer a given querier once. That is weaker: a stock subscriber
  legitimately re-queries after a reconnect.

## Resolution

Fixed by GitHub #5504 (`00b64e0c02`), the first fix direction above: the
publisher now carries zenoh source info, as a stock advanced publisher does,
so a stock advanced subscriber drops the repeated history itself and the
`@adv` token stays.

- The zenoh-pico fork exposes `source_info` on publisher-put and query-reply
  options under `Z_FEATURE_SOURCE_INFO_OPTIONS`. Every build road sets the
  flag, so zenoh-pico and the shim agree on the struct layout.
- A transient-local publisher stamps (zid, eid, sn) on every put under its
  cache's `@adv` entity id. Each retained sample keeps the sequence number its
  put carried, and the cache replies with that number.

Measured on host 175: the late-joiner test passed 20 of 20 solo runs (11 of
20 failed before), and issue 2366's interop cell, nano-ros on both ends,
passed 3 of 3.
