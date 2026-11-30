---
id: 3046
title: "`check-action-client-arena-budget` tells you to rebuild the fixtures for the root `target/debug`, which no fixture builds into"
status: open
type: bug
severity: low
area: [ci, tooling]
related: [1869, 1885, 1001]
found: 2026-11-30
---

**Found while** checking why the gate failed in an agent worktree that had no
built fixtures (phase-577 W7, host 241).

## What happens

The gate's roots include the root workspace's own `target/` (the `nros-tests`
bins and the reference entries build there with no manifest row). When that
profile dir holds several programs, `attributable()` reports:

```
  - target/debug: 6 programs share this profile dir's one generated config
    (last build script wins) — built before a shared target dir keyed its
    build dir by configuration (issues 1869/1885); rebuild the fixtures to
    examine them (6 image(s))
```

The remedy is wrong for this directory. No fixture row builds into the root
`target/`, so `just build-test-fixtures` never rewrites it, and the advice
costs a fixture build that cannot change the line. The six "programs" were the
`nros-node` build-script outputs of ordinary `cargo test` runs of the root
workspace (two of them, at 07:13 and 07:21 that day). The verdict itself was
right, "examined NOTHING", because the worktree had no fixtures; this line is
only part of its explanation, and the explanation points the wrong way.

## Reproduce

In a checkout with no built fixtures:

```sh
(cd packages/testing/nros-tests && cargo test --lib)   # writes target/debug/build/nros-node-*/out
python3 scripts/check-action-client-arena-budget.py    # prints the line above
```

## Fix

Two lines in `attributable()` (or where the roots are listed): for the root
`target/`, either skip a profile dir with several programs (nothing a fixture
build produces is there to examine), or name it as the root workspace's test
build and drop the "rebuild the fixtures" remedy. The issue 1869/1885 text
stays for the fixture roots, where it is true.
