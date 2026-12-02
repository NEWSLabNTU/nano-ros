---
rfc: 0063
title: "The SystemModel is a build artifact, not a committed source"
status: Stable
area: workspace-system-model
since: 2026-08
last-reviewed: 2026-12
implements-tracked-by: [phase-330, phase-383]
amends: [0047, 0052]
supersedes: []
superseded-by: null
---

# RFC-0063 — The SystemModel is a build artifact, not a committed source

**Status:** Stable (2026-10-14). Drafted 2026-08-02. Implemented by phase-330
W1-W7, and `check-no-tracked-models` enforces it. The four open questions
below are answered in place. RFC-0060's 2026-10-10 amendment (phase-486)
refines what the model carries: nano-ros build facts go in the `nros.toml`
overlay beside it. That leaves this RFC's decision unchanged. The one known
gap in the freshness claim, issue 1121, was resolved on 2026-10-23: it does not
reproduce (see Consequences).
**Amends:** phase-296 (committed SystemModel as the sole `nros plan` input),
issue 0320 (content-addressed model staleness), RFC-0047 / RFC-0052 (scheduling
dims and their fail-loud contract).
**Implemented by:** [phase-330](../roadmap/archived/phase-330-system-model-as-build-artifact.md)
**Motivated by:** issue 0380 — two regeneration commits deleted committed
models, stripped 17 hand-authored scheduling dims, and ~17 realtime e2e tests
silently lost their subject.

## Problem

`config/system_model.yaml` is committed, and it holds two kinds of content with
opposite lifecycles:

| Content | Where it comes from | If deleted |
| --- | --- | --- |
| `structure`, `deploy`, `meta.inputs` | `resolve(launch + system config)` | regenerates identically |
| `execution.tasks` dims (`zephyr.deadline_us`, `nuttx.budget_us`/`period_us`, `threadx.preempt_threshold`/`time_slice_us`, per-platform `core`) | **hand-authored in the model** | gone forever |

Two live conventions therefore contradict each other:

1. **Issue 0320** treats the model as a *cache*: it carries `meta.inputs[]`
   sha256 provenance, staleness is detectable, and the documented remedy when
   inputs drift is "delete it and re-resolve".
2. **Phase-296 W5** treats it as a *source of truth*: the dims live there
   precisely because the system config schema cannot express them.

A file cannot be both. Anything hand-authored into a file whose maintenance
procedure is "regenerate from inputs" is data waiting to be deleted — and it
was, twice.

Issue 0380 landed guards that make the loss loud (`nros configure` refuses to shrink
a model; `check-model-dims` diffs a baseline). Those stop the bleeding. They do
not resolve the contradiction: the model is still a committed file that nobody
can safely regenerate.

## Decision

**The SystemModel is a derived build artifact.** It is generated on the fly
when the workspace is built, written under `build/` in the colcon manner, and
exposed for INSPECTION rather than editing.

The user maintains three inputs, and only these:

- the **launch file** — topology and node identity;
- the **project config** — what the workspace is and how it is built;
- the **system config** — deployment and execution properties, including the
  scheduling dims that today live in the model.

This makes the model unambiguously a cache. `resolve(inputs)` becomes total: if
regenerating it can lose information, that is a bug in the input schema, not a
process someone must remember not to run.

## Consequences

**The dims need a home in the system config.** This is issue 0380's
"direction A", and this RFC makes it mandatory rather than one option of three:
per-platform scoped sched task dims must be expressible in user-maintained
configuration, or the decision above cannot hold. The resolver already carries
`posix.core` / `sched_class`; this widens the same table.

**Committed models are retired.** Every `config/system_model.yaml` in
`examples/workspaces/` becomes generated output. `.gitignore` gains the build
location; the tracked copies are deleted once the inputs can reproduce them.

**Issue 0320's staleness machinery changes shape.** Content-addressed
provenance exists because a committed artifact can silently disagree with its
inputs. A build-directory artifact regenerated per build cannot: the ordinary
build-system freshness rules apply, the same way object files do not carry
sha256 provenance of their sources.
*Known gap (issue 1121, resolved 2026-10-23):* the resolver reads a contract
sidecar (`<stem>.contract.yaml`), and adding one was reported not to
re-resolve the model it feeds. Phase-439 W9 measured it: adding or deleting the
sidecar re-resolves the model on the next `nros configure`, so the gap does not
reproduce. The rule above stands.

**Issue 0380's guards become transitional.** The sync-time refusal and
`check-model-dims` protect data that will no longer exist in a committed file.
They should be removed in the same change that removes the last committed
model — not before, and not silently.

**Inspection needs to stay easy.** "Exposed for inspection" is a requirement,
not a side effect: a user debugging placement must be able to read the resolved
model without reverse-engineering it. The `build/` location must be documented
and stable, and `nros dev image model-dims` (issue 0380) already reads a model from an
arbitrary path.

## Amendment (phase-460 W1, 2026-09-21) -- a refused resolve leaves no model to trust

Issue 1420. The build-directory artifact turned out to have one way of
silently disagreeing with its inputs that object files do not: the producer
can REFUSE. `nros-launch-resolve` writes only after a successful resolve, so a
contract edit the resolver rejects left the previous model in place, and that
model was intact by every check it would meet -- `meta.inputs` records the
inputs of the resolve that succeeded, not the edit that was refused. On the
Autoware Safety Island (brief D, E7b) the entity inventory, the system bake
and the entry bake all derived from a contract the tree no longer stated.

Two rules, both in `nros_cli_core::model_gate`:

* **Quarantine.** On refusal `nros configure` moves the previous model to
  `<stem>.refused-<utc-stamp>.yaml` beside it (kept for diffing, never
  deleted) and writes a two-line `<stem>.refused` marker: the refusing check
  and the input that changed. The path a consumer opens no longer exists. The
  marker is removed only by the next SUCCESSFUL resolve; editing the inputs
  back does not clear it, because a model whose producer last said no is not
  current.
* **Every consumer verifies provenance.** `nros dev image model-path`,
  `ws entity-inventory`, `codegen-system`, `codegen entry` and `run_sync`
  itself call the one gate before opening a model: the marker, the resolver
  pin (issue 0427), the recorded input hashes (issue 0320), and a launch-tree
  input the model never recorded (issue 1121 made visible, not fixed). A stale
  or refused model is a refusal naming the input; nothing re-resolves at the
  consumer, which would put the launch parser back on the cmake path
  phase-296 deleted.

"The ordinary build-system freshness rules apply" (Consequences, above) is
therefore amended: they apply to the SUCCESS path. The refusal path needs the
marker, because a build system's notion of freshness has no state for "the
producer ran and declined to produce".

Not gated by this amendment: the `nros::main!` macro, which opens the model
through `model_location::ensure_model` and cannot depend on the CLI crate. It
re-resolves from the inputs when the artifact is absent -- which is what
quarantine leaves -- so it never reads a quarantined model, but it does not
read the marker.

## Amendment (2026-12-02, issue 3084) -- a model is resolved per scheduling target

A model is a function of (launch, args) AND of the scheduling target it is
resolved for, because the resolver folds in the launch's
`<stem>.system.<target>.yaml` platform file (issue 2601). Until this amendment
the model path was keyed on (launch, args) alone, so one (launch, args) whose
images ran on two targets got ONE model, resolved for `posix`, and the other
target's platform file was never read. The advice was to declare a `[[model]]`
variant per target. A variant is keyed on (launch, args), so that meant
inventing a launch argument to tell the variants apart, and the census of a
cross image (taken by a HOST image at the same launch and args) could then
never find its producer. The Safety Island (RTSS) bringup hit exactly that.

The target is now DERIVED, never declared:

* **One target, one model.** When every image of a (launch, args) runs on one
  scheduling target, `nros configure` resolves `config/<stem>.yaml` for it, as
  before. No existing workspace's model moves.
* **Several targets, one model each.** When they span several, `nros configure` resolves
  the unsuffixed model for the host (`posix`) and `config/<stem>.<target>.yaml`
  for every other target, each with `--target <target>`. A split the bringup
  no longer needs is deleted on the next configure.
* **One locator.** Every reader that has an image in hand asks
  `ws::image_model_rel` (the CLI) or `model_location::select_target_model` (the
  `nros::main!` macro, after it resolves its board). Both answer the image's
  own per-target model when sync wrote one, the shared model otherwise. The
  cmake road passes the entry's board to `nros dev image model-path --board`.
  A split is read off the resolved tree, because configure is the one place that
  sees every image of the bringup and its board.
* **One census per (launch, args).** A census records what the launch creates,
  which the target does not change, so a per-target model shares the census of
  the model it splits (`census_path_for_model`). The census producer is still
  the host image at the same (launch, args); a bringup with no such host image
  still refuses, naming the image to add.

There is no `target` key on `[[model]]`: two images on one target at one
(launch, args) already share a model by design, and no case needs an override
yet. `nros-build` (the hand-written build-script road) still resolves the
shared model; it has no board to ask.

## Open questions

- **Config surface for the dims.** Exact schema for per-platform scoped sched tasks
  in the system config, and whether it lives in `system.toml`'s
  `nros_orchestration_ir` schema or beside it.
  *Answered (phase-330 W1):* in `system.toml`'s `[tasks.<name>.<rtos>]`
  tables, the `nros_orchestration_ir` schema. The resolver already parsed them
  into rlm's `SchedTaskPlatformSpec`, so the gap was nano-ros's narrower mirror and
  needed no fork change.
- **Build location.** `build/<pkg>/system_model.yaml` mirrors colcon most
  closely; the alternative is a single workspace-level `build/nros/`.
  *Answered (phase-330 W3):* a workspace-level
  `<ws>/build/nros/models/<bringup>/`.
- **Migration.** The committed models carry hand-authored dims that the inputs
  cannot yet express, so the inputs must gain them BEFORE the models are
  deleted, or the migration reproduces issue 0380 at scale.
  *Answered (phase-330 W1-W4):* the inputs gained the dims first, and 112
  committed models were deleted after a round-trip proved nothing was lost.
- **Consumers that read a committed path today.** `nros plan`, the entry
  codegen and the cmake integration resolve the model by convention; each needs
  to follow the build-directory location.
  *Answered (phase-330 W3/W7):* every consumer locates the model through
  `nros_orchestration_ir::model_location`, and an entry names its input
  (`launch = "bringup[:file]"`), not a model path.

## Non-goals

Changing what the model *contains*, or the fail-loud contract of RFC-0052. This
RFC moves where the model lives and who authors it; the schema of a resolved
system is unchanged.

## Review (2026-11-13, phase-555 W2)

**Verdict: keep.** Fixed: the status line and Consequences said issue 1121
was open; it was resolved on 2026-10-23 (does not reproduce).

- Checked against the code:
  - No tracked `system_model.yaml` under `examples/` (`git ls-files examples |
    grep system_model.yaml` is empty); `scripts/check-no-tracked-models.sh` is
    the gate.
  - The dims live in `system.toml` `[tasks.<name>.<rtos>]`
    (`nros-orchestration-ir/src/derive.rs`; for example
    `examples/workspaces/levels-cpp/src/demo_bringup/system.toml`).
  - The refusal gate is `nros-cli-core/src/model_gate.rs` (`pub mod
    model_gate` in `lib.rs`); `nros dev image model-path` and `model-dims`
    exist (`cmd/dev.rs`).
  - Issue 0380's `check-model-dims` was retired as this RFC said it would be
    (`just/check/codegen.just:575`).
- Stale references: phase-296, phase-330 and phase-383 are archived and the
  links resolve. Issues 0320, 0380, 0427, 1121 and 1420 are all under
  `docs/issues/archived/`; only 1121's "open" was wrong.
- Conflicts: none. RFC-0060's 2026-10-10 amendment (the `nros.toml` overlay)
  is already recorded in the status line. RFC-0047 and RFC-0052 are amended by
  this RFC and are 142's half.
- Brief items: none.
