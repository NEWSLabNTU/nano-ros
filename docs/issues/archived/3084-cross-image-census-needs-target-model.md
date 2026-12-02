---
id: 3084
title: "A cross image's census and its target's platform file could not both be had: one model per (launch, args)"
status: resolved
type: bug
area: [cli, orchestration, census]
severity: high
found: 2026-12-02
resolved: 2026-12-02
resolved_in: "the change that filed it"
related: [issue-2601, rfc-0063]
---

## What happened

A bringup whose only image runs on Zephyr (the Safety Island RTSS bringup,
moved into a user project) needs a census, because its configure checks the
contract against one. Two rules then refused it whichever way it was written:

1. With no host image, `nros configure --census <bringup>:zephyr` refused:
   the bringup "declares no HOST image resolved from the same launch and
   arguments". The census is taken by running a host build of the same
   components.
2. Adding `[image.native] board = "linux"` with the same launch made the one
   model serve two targets. Sync resolved it for `posix` and warned "give each
   target its own `[[model]]` variant", so the Zephyr platform file was never
   read and the supervised-fit checks failed.
3. A `[[model]]` variant is keyed on (launch, args), so a per-target variant
   needs DIFFERENT args, and the census producer is matched on the SAME model.
   Following the warning's advice made rule 1 refuse again.

The project's workaround was `[census] on_missing = "warn"`, which turns the
census check off for that image.

## Cause

The model path was a function of (launch, args) only, while the model itself
also depends on the scheduling target it is resolved for (issue 2601). The
census needs the first identity and the platform file needs the second.

## Fix

RFC-0063's 2026-12-02 amendment. The target is derived from each image's board.
`nros sync` resolves one model per target when a (launch, args) serves images
on several: `config/<stem>.yaml` for the host and `config/<stem>.<target>.yaml`
for each other target, each with its own `--target`. Every model locator that
has an image picks its own target's model:

- `ws::image_model_rel` in the CLI;
- `select_target_model` in `nros::main!`;
- `nros dev image model-path --board` on the cmake road.

A per-target model shares the census of the model it splits
(`census_path_for_model`). The census producer is still the host image at the
same (launch, args), and a bringup with none still refuses.

For the island: keep both images on the same launch and args, with no
`[[model]]` variant, and drop `on_missing = "warn"`.
