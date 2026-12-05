---
id: 3083
title: "check owned-census-local-msgs fails at its own `rm -rf build` under a full lane: something else writes into the bin dir"
status: resolved
resolved: 2026-12-05
type: bug
severity: low
area: [gates, testing]
related: []
found: 2026-12-02
---

## What happens

The `check owned-census-local-msgs` gate (`scripts/check-owned-census-local-msgs.sh`)
starts each run with a fresh census, so before taking it the script deletes the
workspace's build directory:

```sh
rm -rf "$ws/build"
```

where `$ws` is `packages/testing/nros-tests/bins/owned-census-local-msgs`.
In a full `just ci gate` lane on host 142 (aarch64) on 2026-12-02, at head
a1a1d73ee2 (PR #5283), that line failed:

```text
rm: cannot remove '.../bins/owned-census-local-msgs/build/nros': Directory not empty
error: recipe `owned-census-local-msgs` failed on line 423 with exit code 1
```

The gate ran as test 15 of 787, about two seconds in, while the lane's other
build gates were starting. 786 of 787 gates passed.

## What it is not

- **Not the change under test.** PR #5283 touches nothing the gate reads.
- **Not reproducible alone.** `just check owned-census-local-msgs` passed 3
  times out of 3 in the same worktree straight after the lane.

`rm -rf` only reports "Directory not empty" when entries appear in a directory
while it is being removed. So during the lane, another process was writing
into `bins/owned-census-local-msgs/build/nros`.

## What is not known yet

Which process writes there. Nothing in `just/` or `scripts/` other than this
gate's own recipe names the bin directory (`git grep owned-census-local-msgs`
finds only the recipe, the script, `.config/build-gate-weights.txt`, and
`fixture_source_coverage.rs`, which reads and does not write). Candidates are
a gate that walks every bringup and runs `nros` against it, or a second
instance of this gate in the same lane.

## What to do

1. The next time it fails, list the directory's writers at the moment of
   failure (for example, `fuser -v` on the directory, or the lane's process
   list) and attach them here.
2. Once the writer is named, either give this gate a private build directory
   (the census written under a temporary root) or order the two.
3. If it fails again before the writer is found, it is a quarantine candidate
   under the merge-queue flow. It is not a reason to rerun a whole lane.

## Resolution (2026-12-05)

Option 2: the gate takes the census in a private directory. It copies the
tracked workspace's working-tree files (`src/`, `.colcon_workspace`) into
`mktemp -d "$TMPDIR/owned-census-local-msgs.XXXXXX"` and runs the take there.
It never runs `rm -rf` on the tracked `bins/owned-census-local-msgs/build`.

- **A writer cannot reach it.** Nothing else can name a directory created
  per run, so no concurrent writer can put entries into it, whoever that
  writer is.
- **The take stays cold.** The directory is new each run, so it still proves
  something about this tree.
- **The copy builds the same thing.** The workspace holds no relative path
  out of itself, and `nros` finds this checkout from its own executable.
- **Cleanup.** The directory is removed on success and kept on failure, so
  its log can be read.

**The writer was not named.** No gate in `just/` or `scripts/` names this
bin directory, and the gate is registered once in the harness (its other
registration is a separate `gate.yml` job, not in the lane). The remaining
candidates:
- an orphaned host build from an earlier aborted run on the shared runner
  (a take's cmake/cargo build writes into `build/nros/census-image`);
- a process that found the workspace by walking up from a path inside it.

The private directory makes the gate immune to both. The tracked `build/`
stays gitignored (`bins/.gitignore`: `/*/build/`) and is no longer touched.

Measured: `just check owned-census-local-msgs` passes in 38 s. The tracked
workspace gains no `build/`, and the temporary directory is gone afterwards.

