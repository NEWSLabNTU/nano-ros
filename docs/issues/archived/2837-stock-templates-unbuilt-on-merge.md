---
id: 2837
title: "No check builds what `nros new` makes for each stock template and board: a stock Rust action-server template on nucleo-f767zi-zephyr fails to link, unseen"
status: resolved
type: test-gap
severity: medium
area: [ci, templates, cli, zephyr]
related: [issue-2783, issue-2772, issue-1453, phase-557]
found: 2026-11-22
resolved: 2026-12-01
resolved_in: "fix/template-scaffold-zephyr (stage B, after #5166 stage A)"
---

**Home: [phase-557](../../roadmap/phase-557-stack-floor-measured-frames.md)**,
whose `config/stack-floors.toml` names the template × board images and whose
copy-out shard is the merge-queue check this extends.

## What happens

`nros new <name> --template action-server --lang rust --rmw zenoh --board
nucleo-f767zi-zephyr`, then `nros build`, fails on `main`:

```text
region `RAM' overflowed by 77440 bytes
```

The stamped main stack is 77,728 B. Sizing it from the measured peak (the
user's ruling, #4617) leaves the image about 33 KB over, so something else in
it has grown. The fix is issue 2772's, nros 139's #4843. This
issue is about why nothing noticed: a user's first `nros build` of a stock
template was the first build it got.

## What builds templates today

- `check-template-copy-out` (`scripts/check-template-copy-out.sh`) on the
  merge queue (gate.yml, issue 1453) builds:
  - every copy-out project under `examples/templates/`;
  - one scaffold, `nros new … --template talker`, on `SCAFFOLD_BOARDS`
    (`linux`, `mps2-an385-baremetal`, `runner-package`).
- Its `zephyr` part runs nightly (`template-copy-out-zephyr`), but it drops
  the scaffolds (`[ "$part" = zephyr ] && scaffold_boards=()`), so no
  Zephyr scaffold is built at all.
- `config/stack-floors.toml` names six template × board images (talker and
  action-server, Rust and C, on nucleo-f767zi-zephyr, mps2-an385-zephyr and
  mps2-an385-freertos). Only the stack-floor twin lane builds them
  (`just zephyr stack-floor-twin`), and no workflow runs it.

So of the six `--template` roles × the boards a getting-started page or a
floor row names, a merge builds one role on two boards.

## Wanted

- Every stock template × every board that `config/stack-floors.toml` or a
  getting-started chapter names is scaffolded with `nros new` and built with
  `nros build`, as the copy-out check builds its scaffolds today: on the
  merge queue where the toolchain is provisioned, else on the nightly
  `zephyr` part. It must not be dropped there.
- A combination that cannot build is listed with its reason, not skipped
  quietly.
- The set is derived from the template list and the floor table, so a new
  template or a new floor row is built without an edit to the check.

## Acceptance

The check fails on today's `action-server/rust/zenoh@nucleo-f767zi-zephyr`
link overflow, and passes once #4843 (issue 2772) lands.

## Design and price (2026-11-27, nros 118)

Read-only study. Nothing was built for it: host 118 was quiet for the
release's evidence lanes.

**The set, derived, in three parts:**

1. **Every template image in the floor table.** That is each `[[observed]]`
   `image = "<role>/<lang>/<rmw>@<board>"` row in `config/stack-floors.toml`.
   Today there are six: talker and action-server in Rust on
   nucleo-f767zi-zephyr and mps2-an385-zephyr, and talker in C on
   nucleo-f767zi-zephyr and mps2-an385-freertos. This part carries the
   acceptance case (`action-server/rust/zenoh@nucleo-f767zi-zephyr`). A new
   floor row is built with no edit to the check.
2. **Every board a book chapter scaffolds.** Each `nros new … --board <b>` in
   `book/src`, with `--template talker`, as `SCAFFOLD_BOARDS` does today but
   read instead of listed. Measured on main there are 11 such boards, plus
   `my-board`, a chapter's placeholder, which is refused with that reason.
3. **Every role × language on the host board** (`linux`): 6 roles (talker,
   listener, server, client, action-server, action-client) × Rust, C and C++.
   That is 18 host images, so every template compiles at least once wherever
   it is used.

**Refused, never skipped.** A combination that cannot build goes in
`config/template-scaffold-refusals.toml`, each with its reason and an issue.
The check prints it as NOT VERIFIED through the skip ledger, as it does for
copy-outs.

**One reader.** `scripts/lib/template_scaffolds.py` returns the set, with a
self-test against a synthetic floor table and book tree.
`check-template-copy-out.sh` takes its scaffolds from it, and the `zephyr`
part stops dropping them (`[ "$part" = zephyr ] && scaffold_boards=()` goes):
each part builds the scaffolds whose board belongs to it.

**Price** (from existing runs; nothing new measured):

| Where | Added | Basis | Cap |
| --- | --- | --- | --- |
| Nightly `template-copy-out [zephyr]` | 4 Zephyr floor images, plus the Zephyr chapter boards not already among them, about 5 to 6 images: **~20-25 min** | that job built 5 Zephyr projects in 21 min on 2026-11-26 (05:16 to 05:37, job 139706142308), about 4 min each | 85 min; the job ran 30-37 min, so about 60 min |
| Nightly, other boards (FreeRTOS, NuttX, ThreadX chapter boards and the FreeRTOS floor image) | about 7 images; **unmeasured**, likely 2-4 min each | — | to be measured on the first run |
| Merge queue (`template-copy-out [n/3]`, 50 min) | the 18 host role × language images | **not priced**: the merge-queue copy-out shards were skipped by path on the runs read | — |

**Recommendation.** All three parts go to the nightly (schedule plus
dispatch) first, as the manager expected. Part 3 moves to the merge queue
only after one nightly measures it under the shards' 50 min cap. The merge
queue keeps today's scaffolds until then.

**Acceptance stays as written:** the nightly fails on
`action-server/rust/zenoh@nucleo-f767zi-zephyr` until the fix for issue 2772
(the action-server RAM overflow, nros 139's #4843) lands. Both must land
together, or the nightly is red by construction until then. So ship the
check with that image in the refusal list, naming issue 2772 and saying it
waits on #4843, and delete the entry when #4843 lands; the refusal list's own
gate fails once the image builds.

**Approved 2026-11-27 (manager):** nightly first; part 3 moves to the merge
queue only after a nightly measures it under the shards' 50 min cap.

## Route changed (2026-12-01, manager): fixture rows, in two stages

The set above is kept: floor-table template images, book-chapter boards, and
host role × language, read by one reader (`scripts/lib/template_scaffolds.py`).
So is the refusal list (`config/template-scaffold-refusals.toml`, each entry
with a reason and an issue). What changed is where they are built.

Each scaffold is now a derived `[[workspace_fixture]]` row
(`scaffold_rows` in `scripts/build/fixtures-manifest.py`), not a step of
`check-template-copy-out`. Before the builder lists its rows,
`scripts/build/scaffold-fixtures.py` runs `nros new` into the row's ignored
`build/scaffolds/<name>`. The builder then builds the row with `nros build`,
like any workspace row. The lane is the board's `[board_example_lanes]` entry,
the same fact the board examples use. A C/C++ row not yet scaffolded has a
NAMED unknown build dir, so it stays unattributable until the step has run;
it never gets a default.

Why: the rows get the lane machinery, the `lane-boards` provisioning and the
stale checks with no second spelling. Nothing generated is committed. The
board examples ARE committed, but only because users copy them from an
installed package.

Fixture rows are built by the fixture lanes (tier 1, tier 2, the nightly),
never by the PR or merge-queue `ci gate`. So they start outside the queue's
latency, as the manager required.

- **Stage A** (first PR): the reader, the refusals, the step, and the rows on
  every non-west lane: the 21 host images and 15 more on freertos-posix,
  baremetal, freertos and threadx-linux.
- **Stage B**: the Zephyr west rows, reusing the board examples' west-leaf
  plumbing (`west_leaf_fields.py`, the build-only west row). They include the
  acceptance image `action-server/rust/zenoh@nucleo-f767zi-zephyr`. Issue
  2772's fix (#4843, merged 2026-11-29) should make it build, and stage B is
  what proves it in CI.

This issue closes with stage B.

## Resolution (2026-12-01)

**Stage A** (#5166): the rows on every non-west lane. Measured: 21 linux rows
and 15 on freertos-posix, baremetal, freertos and threadx-linux, every one
building.

**Stage B**: the 11 Zephyr west rows, each a build-only west row shaped as
the board examples' (`west_build_only`). Each builds through `just build
zephyr` from a clean `build/scaffolds`, in 231–278 s including the lane's
pre-pass. A second run changes 0 files.

**Acceptance.** `action-server/rust/zenoh@nucleo-f767zi-zephyr` builds:
`build-scaffold-action-server-rust-zenoh-nucleo-f767zi-zephyr/zephyr/zephyr.elf`.
That is the image whose link overflow opened this issue, and issue 2772's fix
(#4843) made it fit. It was never refused: the check builds it from the day
it lands. A regression now fails the Zephyr lane's fixture build, rather than
a user's first `nros build`.

What stage B's first run found, all fixed in the step:

- **The step undid the build's own edit.** It compared each file with the copy
  on disk, so every run reverted `nros sync`'s `# nros-managed` edit to the
  node's `Cargo.toml`, and the next build refused the image as stale. The step
  now records a hash of what the template generated, and rewrites a file only
  when the template's output moves.
- **A west build refuses a workspace never synced.** The step now runs `nros
  configure` on each scaffold it writes.
- **The census pre-pass runs before either builder.** It now runs the step
  first, with its own filters.
- **Two checks required a generated bringup on disk:** the manifest's
  validation, and the sched-task attribution. Both skip a scaffold row, whose
  bringup exists only once built.
