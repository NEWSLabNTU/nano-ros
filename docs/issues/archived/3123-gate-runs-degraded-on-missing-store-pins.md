---
id: 3123
title: "`just ci gate` runs to completion on a host whose SDK store lacks a pinned tool, and the only signal is an activate.sh notice"
status: resolved
resolved: 2026-12-05
type: bug
area: [ci, sdk, build]
severity: medium
found: 2026-12-05
related: [1563, 1513, 0466, 0663]
---

## What happens

When an index pin moves (`nros-sdk-index.toml`), every host whose store still
holds only the previous version keeps gating. `activate.sh` correctly refuses
to put an unpinned store copy on `PATH` (issue 1563) and prints, once:

```
nano-ros: pinned SDK tool(s) not in the store — NOT put on PATH:
  xrce-agent: pin 2.4.3-nros2 absent (present: 2.4.3-nros1 )
  sccache: pin 0.17.0-nros2 absent (present: 0.17.0-nros1 0.8.2-nros1 0.8.src )
  provision the pin: nros setup --tool <tool>   (set NROS_QUIET_ACTIVATE=1 to silence)
```

Nothing after that asks again. `just ci gate`'s preflight
(`_require-worktree-provisioning`, issue 1513) checks submodules and the two
binaries, not the store, so a 60–90 minute gate runs with the tool silently
absent:

- **sccache.** The justfile sets `RUSTC_WRAPPER` only when `sccache` is on
  `PATH`, so every rustc call in the gate compiles uncached. No line in the
  gate log says so.
- **xrce-agent.** The lane runs against whatever agent it resolves next, or
  without one, rather than the pinned build.

Measured 2026-12-05, after the sccache and xrce-agent pins moved in
`6887f8311f` (2026-12-04): all three gate hosts asked (aarch64 80-core;
x86_64 32-core; x86_64 20-core) had the same two pins missing, and one also
lacked `openocd 0.12.0-nros2`. None of them noticed from a gate; it surfaced
only when a lane timed out on one host and someone read `activate.sh`'s
output by hand.

The notice is printed by `source ./activate.sh`, which gate runners usually
redirect to `/dev/null`, so in practice nobody sees it.

## Why it matters

A gate verdict is read as "this tree is green on a provisioned host". A host
missing a pin gives a verdict about a different environment, and the
difference is invisible in the verdict itself. A missing cache makes every
build-tier lane slower and pushes long ones toward their nextest timeout, so
a red can be the host's, not the PR's. A wrong-version tool can pass or fail
for reasons the PR never touched.

The rule is the one `check tier-preconditions` (issue 0466) already follows:
report every unmet precondition at once, before the run, instead of one per
~40-minute attempt.

## Fix direction

Give the gate preflight the same answer `activate.sh` already computes:

- `_require-worktree-provisioning` (or a sibling the gate calls next to it)
  lists every index row whose pin directory is not in the store, for the
  tools the lane uses, and either refuses (`ci gate: NOT RUN — provision
  first`) or prints one loud block at the head of the gate log naming the
  `nros setup --tool …` line.
- Refuse for a pin the lane needs to be correct. `need = "opt-in"` rows like
  sccache could warn instead, but the warning goes in the gate log and the
  junit summary, not only in `activate.sh`'s stderr.
- Reuse `nros_sdk_pinned_version` / `_nros_store_stranded` rather than a
  second reading of the index, so the preflight and `activate.sh` cannot
  disagree.

Acceptance: on a host with one pinned tool moved aside, `just ci gate` stops
or warns in its first seconds and names the tool and the `nros setup` line.
With every pin present it is silent.

## Resolution

`scripts/check/check-store-pins.sh` is the report, and
`_require-worktree-provisioning` runs it with `--live` at the head of
`ci gate` and `ci quick`, so the block lands in the lane's own log:

- a `need = "required"` row whose pin is absent while another version of the
  tool is in the store refuses the lane (`[FAIL] … store`), naming the tool,
  what is there instead, and the `nros setup --tool` line;
- an `opt-in` row (sccache, xrce-agent, openocd) prints a `store-pins: WARNING`
  block with the same detail, and the lane goes on;
- a fully pinned store prints one OK line.

"Stranded" has one spelling, `nros_sdk_pin_stranded` in
`scripts/lib/sdk-pin.sh` (with `nros_sdk_tool_need` beside it). `activate.sh`
and `activate.fish` now ask it for their notice, so the shells and the
preflight cannot disagree. `just check store-pins` runs the negative control
every time (a fake store and index: one stranded required pin, one stranded
opt-in pin, a pinned row, a never-provisioned row, a `bin/`-less CMake
package, and a `.source` sub-table whose `version` must not be read), then
reports this host.
