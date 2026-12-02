---
id: 3093
title: "A census-only host image makes the host model fail supervised-fit for want of a posix supervision tick"
status: open
type: bug
severity: medium
area: [census, orchestration, launch]
related: [issue-3084]
found: 2026-12-03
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
