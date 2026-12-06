---
id: 3134
title: "check-max-frame no longer matches its own baseline rows on FreeRTOS and bare metal, so main is red with 31 \"new\" frames that did not grow"
status: resolved
type: bug
severity: high
area: [stack-floor, build]
related: [issue-3072, issue-3007, issue-2968, issue-2815]
found: 2026-12-06
---

## What happens

`just check max-frame` on main `a7aace07ce`, over the FreeRTOS and bare-metal
mps2-an385 fixture images (`just build freertos`, `just build qemu`, built
fresh on host 133, x86_64), fails:

    check-max-frame: FAIL -- 31 frame(s) in nano-ros's own code over the 4096 B cap

Every one is reported `(new)`. The baseline rows for these frames are still
in `config/max-frame-baseline.json`, at the same or larger sizes. The gate
stopped matching them. `check::max-frame` runs in `ci full` and the nightly,
so both go red on this. `ci gate` does not run it.

Zephyr, NuttX and ThreadX images were not built for this measurement. Their
rows carry the same key shapes, so they are likely affected the same way,
but that is unmeasured.

## Not a conversion gap, not a size regression

The schema-2 -> schema-3 conversion (issue 3007, `9b79cd3dee`) kept every
row. The rows for these functions are identical in `9b79cd3dee~1` and on
main. Matching each reported frame to the row for the same image and
function, ignoring the key difference:

| function (family) | images | baseline row | measured on main |
|---|---|---|---|
| `nros_board_freertos::entry::app_task_entry_runtime` | 10 mps2-an385-freertos images | 5800 (param_five_node 7072, lifecycle 6280) | identical |
| same | freertos_rs_talker_bringup@freertos | none for this image (family's largest row: 7072) | 5800 |
| `nros_board_freertos::entry::app_task_entry_sched_tasks` | demo_bringup@freertos (realtime) | 7176 | 7176 |
| `nros::node_runtime::install_in_with_launch_params<…>` | 18 FreeRTOS instances | 7784–9128 (family rows) | 6768–9112, each at or under its old row |
| `DeclarativeNode::create_action_client_with_callbacks_for_name` | action_bringup@mps2-an385-baremetal (rtic client) | **deleted** by `4a3f9d76fb` (was 4232) | **4232** |

Nothing grew past its old value. The one real failure is the last row.

## Why the keys stopped matching

Two different drifts, both in the key, not in the frame:

1. **A trailing back-reference survives on the stored row, not on the
   measured symbol** (`app_task_entry_runtime` and
   `app_task_entry_sched_tasks`, 11 rows; the 12th frame, on an image with
   no row of its own, should be bounded by the family's largest row, but it
   finds no family to be bounded by). Issue 3072
   (`f70c7fe4b2`) keys a user's instance by erasing the user's type
   argument. For the measured instance
   `…Mps2An385NCNvCs…_28freertos_action_client_entry16___nros_entry_run0…RuntimeErrorEB27_`
   `stable_name` gives
   `…Mps2An385pNtNtNtC13nros_platform5board7runtime12RuntimeErrorE`. For the
   stored row, which was written by an older key with its back-references
   already flattened to `B_`, it gives the same string plus `B_`:
   `…RuntimeErrorEB_`. `stable_name` is idempotent on its own output, but
   not on a row the earlier key wrote. Rows written under an older key do
   NOT keep counting, contrary to the comment in `baseline_rows`.
2. **The const arguments of `install_in_with_launch_params` changed** (18
   rows). Every stored row is `…<Node>Kj2_Kj1_Kj0_…` and every measured
   instance is `…<Node>Kj1_KB_Kj0_…`: the first const generic (`N`) went
   from 2 to 1. Issue 3072 says the user's consts are erased along with the
   user's type. For these instances (`talker_pkg::Talker`,
   `listener_pkg::Listener`, `param_five_node_*`, `freertos_rs_talker`,
   `ctrl_pkg`, `telem_pkg`), the reported key still carries the concrete
   type and consts, so a change in a derived count reads as a new function.
   Only the action and service instances come out fully erased
   (`…install_in_with_launch_paramspKpKpKpKpKpKpKpE`). Those still mismatch
   because the stored rows are not erased.

So the baseline is complete, and the gate's key for a stored row disagrees
with its key for a measured one.

## The real failure

`4a3f9d76fb` (issue 2968) deleted the bare-metal row
`create_action_client_with_callbacks_for_name<Fibonacci>` @
`action_bringup@mps2-an385-baremetal (…/baremetal-action-client-rtic/…)`,
4232 B, as fixed. Measured on main, that frame is still 4232 B in that
image. Either the fix did not reach the bare-metal RTIC image, or the row
was removed on a measurement of another image.

## What fixes it

- In `scripts/check-max-frame.py`: read a stored row through the same key
  as a measured symbol, so an old-key row matches its own frame. A
  self-test should take a schema-2 or pre-3072 row and the instance it was
  measured from, and require equal keys. It should also apply the 3072
  erasure to every user instance, not only the action and service ones.
- Re-key the stored rows once at the values they already carry. Do not
  re-measure them up: every measured frame here is at or under its row.
- The `create_action_client_with_callbacks_for_name` row: restore it at
  4232 B, or land a fix that brings the bare-metal RTIC instance under the
  cap.

Measured logs: `just check max-frame` output from host 133 (main
`a7aace07ce`). The per-image table for #5576, which measured the same
images with that PR merged, is on #5576.

## Resolution

`scripts/check-max-frame.py` now reads a stored row and a measured symbol
through one key:

- **The instantiating crate always leaves the key.** It names where a copy
  was made, never what the frame holds. The old rule dropped it only when
  it was not ours, and a stored row's flattened `B_` there reads as "ours".
  So the row kept a trailing `B_` that the measured symbol did not.
- **A node package of an example or test fixture is a user crate.** Such
  packages (`talker_pkg`, `listener_pkg`, `freertos_entry`, ...) live under
  `examples/`, `fixtures/` or `bins/` inside `packages/`, so the by-name
  ownership set counted them as ours, and issue 3072's erasure skipped
  their instances. Their type and the consts it chose now erase to the
  family (`install_in_with_launch_paramspKpKp...`). The frames the gate
  judges as nano-ros's own are unchanged.
- **The stored rows are re-keyed once at the values they carry.** One row
  (`param_five_node_b`) could not be read back at all: the old key's
  back-reference flattening had matched across the identifier `ParamB` and
  the const `Kj2_`. It is keyed by hand as its family. Rows that now share
  a family in one image keep the larger size, so every image's largest row
  is unchanged.
- **The bare-metal `create_action_client_with_callbacks_for_name` row is
  restored at 4232 B**, the size measured on main. It was deleted by issue
  2968's fix on a measurement of another image.

The self-test builds its cases from real rustc v0 symbols:

- A pre-3072 row of `install_in_with_launch_params<Talker, 2, 1, 0>`
  (`_noise_free` alone, trailing `B_`) keys equal to the instance measured
  after the consts moved, `<Talker, 1, 1, 0>` (`Kj1_KB1G_Kj0_`).
- An instance over our own type drops its instantiating crate on the row
  and on the symbol alike.
- A fixture's node package erases.

Each new check is red against the old code: the instantiating-crate rule
alone, and the ownership rule alone.

Not re-measured here: no image was built. Host 133 offered to re-run the
FreeRTOS and bare-metal measurement on the fix.
