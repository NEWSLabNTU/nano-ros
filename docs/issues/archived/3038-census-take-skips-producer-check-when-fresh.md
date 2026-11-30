---
id: 3038
title: "A cross image stays green on a leftover census after its host twin is removed: `entity-census take` checks freshness before it checks for a producer"
status: resolved
type: bug
severity: medium
area: [cli, census, build]
found: 2026-11-29
resolved: 2026-11-30
resolved_in: "fix/3038-census-producer"
related: [phase-463]
---

## What happens

A cross image whose launch folds in a contract is configured against a
census of the code, and the census is taken by running a host build of the
same launch: the bringup's "host twin". Remove the twin from `system.toml`
and the build stays green, for as long as a census from before the removal
sits in the build dir. A clean build dir, which is what a fresh checkout or
CI has, then fails with `census missing` and the remedy "declare a host
image". So a configuration that cannot build anywhere else builds here, and
the change that broke it is not the change that reports it.

## Reproduction (measured 2026-11-29, phase-578 W11's `trace_bringup`)

`trace_bringup` and its fixture row arrive with phase-578 W11, which is not
merged yet. Any bringup with a contract, a cross image and its host twin
shows the same thing.

1. `examples/workspaces/rust/src/trace_bringup/system.toml` with
   `[image.linux_levels_trace]` (the twin). Build the row:
   `bash scripts/build/workspace-fixtures-build.sh freertos --id workspace-rust-freertos-levels-trace`
   (after `source scripts/build/cargo.sh && nros_locate_sdk_trees`): green,
   and `build/nros/models/trace_bringup/system_model.census.json` exists.
2. Delete the `[image.linux_levels_trace]` table. Build again: **green**. The
   census prepass prints
   `entity-census take trace_bringup:freertos_levels_trace: fresh -> …census.json`.
3. Move the census aside and build again: **red**, `census missing`, and
   the configure says the bringup "declares no HOST image resolved from the
   same launch and arguments to take one".

Step 2 should fail the way step 3 does.

## Why

Two things together:

- `entity_census.rs`, `take`: `census_freshness(&census_path, &root)` is asked
  first, and a fresh, complete census returns early. `census_producer_for`,
  the lookup that finds the host image that produces the census and refuses
  when there is none, runs only on the stale or missing path. So the
  producer's existence is checked only when the census has to be re-taken.
- The census's freshness inputs (`provenance.inputs`) are the host binary,
  the model, the capability list read from `system.toml`
  (`capabilities:<list>`, not the file's content) and the contract. The
  twin's declaration is none of them, and its binary is still on disk under
  `build/posix-zenoh/<twin>_entry/` after the image is gone. Nothing that
  changed is an input, so the census is honestly fresh.

The census still describes the code correctly, so the image built in step 2
is not wrong. What is wrong is that the build's green depends on residue that
the configuration can no longer produce: the 0196/0828 shape, a state only a
machine that once had the twin can reach.

## Fix direction (as filed)

- In `take`, resolve the producer before the freshness short-circuit and
  refuse when there is none, whatever the census's state. The cost is one
  plan lookup over images already in hand.
- Optionally, record the producer image's id in the census provenance and
  treat a census whose producer is no longer declared as stale.

A regression test: the three steps above, with the census present in step 2,
must refuse.

## Resolution

Both directions above landed, in `packages/cli/nros-cli-core/src/cmd/entity_census.rs`:

- `take` looks up the producer (`census_producer_for`) before anything else,
  and the reuse choice is one pure function, `reuse_decision(producer,
  freshness, census)`. No declared host image ⇒ refused, even with a fresh
  census on disk; the refusal says a census is there and why it is not enough.
- The census provenance records `producer`, the host image that took it. A
  fresh census taken by a different image than the one declared now is
  re-taken. A census with no recorded producer (written before this) is still
  accepted, so existing build dirs do not all re-take on upgrade.

Tests: `a_fresh_census_with_no_declared_producer_is_refused` (the bug's state;
fails when the old order is restored), `a_census_is_kept_only_from_the_declared_producer`
and `the_provenance_records_its_producer`. They exercise the decision, not a
full `take`, which needs a resolved model and the launch resolver; the
three-step reproduction is re-run end to end once the trace bringup lands.
