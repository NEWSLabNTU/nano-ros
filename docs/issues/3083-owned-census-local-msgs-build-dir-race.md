---
id: 3083
title: "check owned-census-local-msgs fails at its own `rm -rf build` under a full lane: something else writes into the bin dir"
status: open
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
