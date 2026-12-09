---
id: 3093
title: "A census-only host image makes the host model fail supervised-fit for want of a posix supervision tick"
status: migrated
type: bug
severity: medium
area: [census, orchestration, launch]
related: [issue-3084]
found: 2026-12-03
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5789
---

## What happens

Issue 3084 gave a Zephyr-only bringup its census. A host image at the same
launch and args takes the census, and the Zephyr image reads its own
per-target model. On the Safety Island RTSS island (nano-ros `d1194a2786`,
island side branch `exp/census-on-main`), adding
`[image.linux] board = "linux"` with the same launch and args made the host
(`posix`) resolve refuse with seven contract errors, for example:

```text
error: [supervised-fit] error: safety_island.contract.yaml:946: hazard 'hpc_loss':
`nodes.mrm_handler.paths.call_mrm.max_latency` is supervised, but its overrun
case cannot be checked: the detection delay is unknown: state the monitor's
tick in the platform file (`supervision: { tick }` in
`<stem>.system.<target>.yaml`) [requirement SG-01]
Error: refusing to emit a SystemModel: 7 contract error(s)
```

The host image only produces the census: it runs the components once on the
host to count their entities and supervises nothing. Supervised-fit asks the
host target for a supervision tick it has no reason to have.

The island's workaround is a `launch/safety_island.system.posix.yaml` that
restates the board's 1 ms tick and switch. No host measurement stands behind
it, so it is a number written to satisfy a check, not a fact.

## The question

Should the resolve of a model whose images only produce a census skip
supervised-fit (and the other checks about runtime behaviour on that target)?
Or is a posix platform file the intended way, in which case the refusal
should say so for a census producer?

Two shapes worth weighing:

1. The census producer is a role the build already knows (`census_producer_for`
   picks it). A model resolved ONLY for that role could be resolved with the
   runtime checks off. It is never deployed, so its supervision facts are
   never read.
2. Keep the check, but word the refusal for the case. When the posix images
   of a (launch, args) only produce a census, name a census-only image and
   what it needs, rather than the generic SG-01 remedy.

Shape 1 keeps a user from writing an unmeasured tick. Shape 2 keeps the host
model a complete statement. A census producer that is also a real host image
(one the user runs) must keep the check either way.

## Reported by

NXP 175, trying #5300 on the island.

## Interim fix (2026-12-05)

When the resolver's `supervised-fit` refuses a HOST model for want of a
supervision tick, `nros configure` now adds its own remedy below the
resolver's (`ws::host_tick_remedy`). The resolver's remedy says "state the
tick in the platform file". On the host that number has nothing behind it:
nano-ros implements no posix supervision timer, so the remedy says so and
names the honest options.

- **Census producer** (a host image whose launch and args also serve cross
  images):
  - state the cross board's tick, knowing it is not a host measurement;
  - or remove the host image and set `[census] on_missing = "warn"`;
  - or use `mechanism: executor` with analysed bounds.
- **Host image on its own:**
  - use `mechanism: executor` with analysed bounds;
  - state a tick only if one was measured on that host;
  - or drop `supervise:`.

A cross target gets nothing extra: its platform file can state a real tick.

## Waiting on a design decision: the rule that would retire the workaround

**The rule.** A bringup that declares no host image takes its census from a
host model of its own, resolved contract-less: same launch, same args,
`--target posix --no-provider-contracts`, in the census tree. No image is
borrowed and no tick is invented. A host image the user declares and runs
keeps today's checks, and its census stays byte-identical.

Ruling 2026-12-05: parked. It is a design-level change, an amendment to
[RFC-0120](../../design/0120-nros-configure-one-resolver.md#d1--three-layers-one-direction)
(the census host build in D1), not an issue fix. No consumer needs a
board-only census today: L4 declares its host image.

**Measured scope.** Four layers assume every image comes from `system.toml`:

1. **Sync** (`ws.rs`, the per-target model loop). A (launch, args) whose
   images are all cross is `Targets::One(<cross>)`, and that model takes the
   UNSPLIT name. A census host model needs a new name class (for example
   `<stem>.census.yaml`), resolved `--target posix --no-provider-contracts`,
   plus a retire rule for it.
2. **Planner.** `collect_images` reads `system.toml` only, so `plan_builds`
   cannot plan an undeclared image. It needs an injection seam for a synthetic
   host image under `NROS_LEAF_CENSUS_HOST`.
3. **Entry codegen.** `nros::main!(launch = ...)` and `select_target_model`
   pick a model by the board's target. For a linux board on a one-target
   bringup they find the unsplit name, which is the CROSS model. Both the
   macro road and the cmake road (`nros dev image model-path --board`) need a
   census selector.
4. **The rest.** The census build keyed under its own target dir (issue 0616),
   the census tree, `bringup_has_host_image`, `NoHostImage` and its refusal
   text, the census-producer docs, and a byte-identical test for a declared
   host image. It also moves configure inputs, so the island-snapshot trailer
   is due.

**Estimate:** 2 to 3 working days. The risk is in (3), on the cmake road.

Issue 3084's remedy ("declare a host image beside its board images") was an
issue-level remedy, not a user ruling, so this rule may revise it.

