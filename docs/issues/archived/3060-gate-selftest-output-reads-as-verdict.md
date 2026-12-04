---
id: 3060
title: "A passing gate self-test prints its expected red word for word like a real verdict, so a green run reads as a stale snapshot"
status: resolved
resolved: 2026-12-04
type: tech-debt
severity: low
area: [ci, gates]
related: [2957, 3039]
found: 2026-12-01
---

**Found by** nros 133 and the 241 manager reading a green
`check-island-snapshot-inputs` run on main (`a797054dbb`), and traced by
nros 139.

## What happens

`check-island-snapshot-inputs.py` runs `knob-delivery-fixture.py`'s self-test
on every normal run. This is required: `check-gate-selftests` exists because a
negative control nobody runs decays into a comment. The self-test proves the
census diff can fail. It writes a snapshot with
`NROS_DERIVED_MAX_PUBLISHERS 3` and a census with `4`, and expects the diff to
fire. The diff fires, and prints its full report to stdout:

```text
knob-delivery-fixture: the derived counts in the committed snapshot /tmp/tmpu1lz08mr/fixture differ from the census of this tree (/tmp/tmpu1lz08mr/census):
  - nros/entity_inventory.cmake
      snapshot set(NROS_DERIVED_MAX_PUBLISHERS 3)
      census   set(NROS_DERIVED_MAX_PUBLISHERS 4)

  The Zephyr image's configure takes these counts from the same census,
  so its snapshot is stale too. Regenerate it and commit the result:
    just check island-shaped-zephyr-regen   # needs a Zephyr 3.7 west workspace (just setup zephyr)
knob-delivery-fixture: the committed snapshot /tmp/tmpu1lz08mr/fixture is STALE against the live build dir /tmp/tmpu1lz08mr/build:
  ...
knob-delivery-fixture self-test: ok
island-snapshot-inputs self-test: ok
```

The run passes (exit 0). The only signs that these lines are the control's,
not a finding, are the `/tmp/tmp*` paths and a `self-test: ok` line further
down. Two readers took it for a real stale snapshot on main ("PUBLISHERS
3 vs 4"). The real snapshot states `NROS_DERIVED_MAX_PUBLISHERS 7`.

## Why it matters

A gate's log is read when something is wrong. A passing run that prints a
failure report, remedy command included, costs every reader a
re-derivation. It also trains readers to skim past text shaped like
`STALE ... Regenerate it`, which is exactly the text a real failure prints.

## The class

Any gate whose self-test runs on the normal path and calls the gate's own
reporting code to provoke a red. The reporting code prints whatever it would
print for a real failure, so a passing run carries that output.

## Fix (after nros12)

- One shared helper that runs a self-test with its output captured, and
  prints the capture only when the self-test FAILS (the capture is then the
  evidence). Python first, since both gates here are Python; a shell twin only
  if the sweep finds shell sites.
- Sweep every gate that runs a self-test on the normal path for output that
  reads like a verdict on a pass, and move each onto the helper. The
  `check-gate-selftests` list of `auto` scripts is the population. Put the
  sweep command in the commit.
- A test asserts that a passing self-test emits nothing verdict-shaped, and
  that a failing one still shows its captured report.

## Resolved (2026-12-04)

Fixed in two pull requests.

- #5360 (`31ea15189a`) fixed the class: `scripts/lib/selftest_capture.py`
  (`with planted() as cap:`) holds a planted case's report and replays it
  only when the case's verdict is wrong. It moved
  `knob-delivery-fixture.py`, `check-island-snapshot-inputs.py`,
  `check_skip.self_test` (through `unverified(..., _capture=True)`) and
  `merge-runtime-p95.py` onto it.
- The PR that archives this file fixed the one site left:
  `check-fixture-id-guard` piped the manifest writer into `head -1`, which
  closed the pipe, so a `BrokenPipeError` traceback landed in every passing
  log. `awk 'NR == 1'` reads the whole stream.
- Sweep for the pipe shape (a Python producer cut short by `head`), with
  this site the only gate hit:
  `git grep -nE '(python3?|\.py)\b[^|]*\|\s*head\b' -- 'scripts/*.sh' 'scripts/**/*.sh' just justfile '.github/*'`
  plus the continuation-line form, `git grep -nE -B1 '^\s*\|\s*head -(n ?)?1\b'`.
  The other hit, `reserve-issue-id.sh`, sends the producer's stderr to
  `/dev/null` and is not a gate.
