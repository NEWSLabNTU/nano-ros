---
id: 2882
title: "No release past nros11: a consumer on the released CLI cannot take any fix since 2026-11-16, and no item tracks the next release"
status: resolved
type: chore
severity: medium
area: [release, cli]
related: [phase-478, 2645, 2770, 2771, phase-567, phase-590, phase-595]
found: 2026-11-23
resolved: 2026-12-07
---

**Home:** [phase-478](../../roadmap/archived/phase-478-island-developer-experience-findings.md)
I42. Consumer: the safety island (autoware-safety-island fork), branches
`nano-ros` (release) and `nano-ros-next` (main).

## What happens

The latest release is `nros-0.6.0-nros11` (`09219edc75`, 2026-11-16). Main is
1062 commits past it (2026-11-23, `a1cbbb6b04`). An nros12 candidate was cut
and blocked once (phase-567: a red `host-tests` run, 2026-11-18); no open
issue or phase item tracks cutting the next one, so "when does a consumer get
these fixes" has no answer in the tree.

A consumer that follows the book (`book/src/guide/build/install-options.md`,
"Pinning a version") runs the released prebuilt CLI. The island does: its
default branch pins `0.6.0-nros11` in `actuation_module/nros-toolchain.toml`,
and `scripts/nros-cli.sh` refuses a `modules/nros` that is not that tag's
commit.

## Island workaround

Two branches. Everything that needs main waits on `nano-ros-next`, where
`modules/nros` is a main commit and `scripts/nros-cli.sh` builds the CLI and
the launch resolver from source on every CI run (with `NROS_SKIP_STALE_CHECK`
on a clean checkout). Waiting there (the island's phase-15 doc, "Pin on
nano-ros-next" and "Dropped on nano-ros-next"): the parameter, logging,
clock, network, CAN, census and test-lane work of its steps P3-P11, built on
nano-ros fixes 2629-2634, 2636-2640, 2645, 2678, 2679, 2690, 2702, 2752,
2754, 2756, 2805, 2822, 2861-2865 and phase-582.

A commit pin (issue 2645, `nros pin --rev`, phase-478 I26 and I34) would let
the default branch track main without a source build, but the prebuilt nros11
launcher cannot read one, so it too waits for a release.

## Wanted

The next release cut (nros12 or later) once the release lanes are green
(`just check release-lanes-green`), with the date or the blocking lanes
recorded here while it is pending.

## Acceptance

- A release past nros11 is published with its prebuilt CLI.
- The island moves `nros-toolchain.toml`, `modules/nros` and `west.yml` to it
  together (or to a commit pin, I26), folds `nano-ros-next` into its default
  branch, and deletes the source-CLI path's use in CI.

## Progress (2026-12-07)

- [x] **A release past nros11 is published with its prebuilt CLI.** `0.6.0-nros12`
  shipped as release `nros-0.6.0-nros12`, with `nros-linux-x86_64`, its `.sha256`
  and SBOM, and the starter images. The lanes, cut and known issues are in
  [phase-590](../../roadmap/archived/phase-590-nros12-release-plan.md).
- [x] **The island moves to it.** Done 2026-12-07 (the island's session, asi 175):
  the island's `nano-ros` line was fast-forwarded `33d861d..c8558bb` onto
  `0.6.0-nros12`, its `main` left as the upstream mirror, and its CI run
  47759610489 is green on all three lanes (Zephyr FVP, FreeRTOS POSIX,
  FreeRTOS AN536), each using the release CLI from the 0.6.0-nros12 SDK.

Its two findings are filed: issue 3154 (an owned test entry's census needed
`nros setup --source` by hand on the nros12 SDK) and issue 3155 (FVP output
stamps stale until the first re-sync).

Not part of this issue any more: folding `nano-ros-next` into the island's
default branch. The nros12 tag lacks features `nano-ros-next` uses, so that fold
waits for the first release containing them. It is tracked as an nros13 item in
[phase-595](../../roadmap/phase-595-release-channels.md) W7.
