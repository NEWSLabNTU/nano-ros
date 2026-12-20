---
rfc: 0148
title: "Release channels: a nightly prerelease, a monthly stable cut from a branch that stops moving"
status: Draft
since: 2026-12
last-reviewed: 2026-12
implements-tracked-by: [phase-595]
supersedes: []
superseded-by: null
---

# RFC-0148 — Release channels: a nightly prerelease, a monthly stable cut from a branch that stops moving

**Status:** Draft. **Ruled 2026-12-02 (user, through the manager):** D1–D9 as
written. The release owner (nros 243) builds it in
[phase-595](../roadmap/phase-595-release-channels.md), after nros12 publishes.
nros12 finishes under the current process (D6).

## Summary

The `nros` CLI gets two channels.

- **Nightly** is automatic: every night that `main` passes its compile and
  unit lane and the installed-CLI probe, the release workflow publishes a
  prerelease named for the date. Opting in is one command.
- **Stable** is monthly, on an announced day. The release branch is cut from
  `main` that day and then stops moving. The release lanes are measured on
  the branch, and fixes reach it only as cherry-picks of commits already on
  `main`.

Patch releases are cherry-picks only, for a short list of causes. The blocker
criteria are written down before each cut, and a flaky red no longer forces a
re-cut. The installer and `nros self update` install the latest stable
release unless told otherwise.

## Why

Measured from the GitHub releases list:

- **Releases came too often.** Eleven stable releases went out between
  2026-10-15 and 2026-11-16 (`0.6.0-nros1` to `0.6.0-nros11`). Three of them
  went out on 2026-10-15, and three on consecutive days (2026-11-14, -15 and
  -16).
- **Then a release could not be cut at all.** nros12 stalled from its dry run
  on 2026-11-17 through re-cut 8. The current rule needs one `main` commit that
  every release lane passed, but the lanes run nightly and `main` kept moving.
  A fix landing on `main` made a new candidate, and that candidate had to wait
  for the next night's lanes.
- **Consumers waited on fixes that were already on `main`.** Internal consumers
  such as the NXP board session waited days for them, because the only way to
  receive a fix was a stable release.

**Re-cut 7 shows what one attempt costs:**

- the release lanes take 1 h 45 m to 3 h, plus about 1 h of re-runs for
  recurring runner infrastructure failures;
- the safety island's CI takes about 1 h;
- the release rehearsal takes about 1 h 20 m.

So each red cost most of a day: diagnose, fix PR, acceptance, gate, queue,
then a full re-dispatch. nros12's first dry run was 11-17 and its cut 11-26,
after 8 attempts. **What blocked the attempts:**

- about a third were flaky tests;
- about a quarter were checks judging build output for the first time;
- about a quarter were real bugs found late;
- the rest were `main` moving under the release;
- recurring runner infrastructure failures came on top.

Both problems come from the same shape. Stable is the only channel, and its
candidate is a moving target. A nightly channel gives consumers fixes the day
after they land. A branch that stops moving gives the stable bar a fixed thing
to measure.

## D1 — Nightly channel, automatic

- **When:** every night that `main`'s compile-and-unit lane (`just ci gate`)
  and the installed-CLI probe both pass at the same commit.
- **What:** a GitHub prerelease tagged `nros-nightly-YYYY-MM-DD`. It is built
  by the existing `release-nros.yml` build, never on a developer machine.
- **More than one a day:** the first nightly of a UTC date is
  `nros-nightly-YYYY-MM-DD`; a later one that date, at another commit, is
  `nros-nightly-YYYY-MM-DD.N`, the next free counter from 2. Each dated tag
  names exactly one commit and is never moved. A run at a commit that a tag of
  that date already names is a re-run of that nightly and mints no number. The
  version the CLI reports is the tag minus `nros-` (`nightly-YYYY-MM-DD[.N]`),
  and it orders by date, then by the counter as a number.
- **Manifest:** the asset's manifest records `codegen` and the runtime commit,
  as for a stable release ([RFC-0097](0097-release-composition-and-version-axes.md)
  D7). A consumer can tell from it whether moving to that nightly re-emits
  generated code.
- **A rolling tag, too:** beside each dated prerelease, a prerelease tagged
  `nros-nightly` has its assets (`nros-linux-<arch>.tar.zst` and its
  `.sha256`) replaced each night. Finding the newest nightly is then
  `releases/download/nros-nightly/<asset>`, the same shape without an API
  call that stable gets from `releases/latest/download/<asset>`.
  It never moves back: a publish of a nightly older than the one it names
  is refused before anything is uploaded.
- **Opting in:** `install.sh --channel nightly` (or `NROS_INSTALL_CHANNEL=nightly`)
  installs the newest nightly, and `nros self update --channel nightly` (D7)
  moves an existing install to it. `nros pin nightly-<date>[.N]` pins a project
  to one. There is no `nros setup --channel`: `nros setup` provisions a board's
  toolchains and SDKs, not the `nros` CLI (amended 2026-12-04, user ruling).
- **The installed channel is recorded** in `$NROS_HOME/channel`. `install.sh`
  writes it from `--channel` / `NROS_INSTALL_CHANNEL`, and `nros self update`
  (D7) and a plain re-run of `install.sh` read it.
- **Pruning:** nightlies older than about 30 days are deleted, release and tag;
  every nightly of a date is judged by that date, and the newest is kept.
  A project pinned to a pruned nightly is told to move its pin; nothing is
  rebuilt silently.

A night that fails either check publishes nothing. The previous nightly stays
the newest.

## D2 — Stable channel, monthly, from a branch that stops moving

- **When:** monthly, on a day announced in advance.
- **The cut:** on that day `release/nrosN` is branched from `main`. It is not
  re-cut from a newer `main` afterwards.
- **The bar:** the release lanes are measured on the branch. They are the
  `LANES` that `scripts/release/release-lanes-green.py` reads, which today
  are five lanes in four workflows:
  - `nightly.yml`;
  - `run-matrix.yml` job `tier 1 (cells)`;
  - `run-matrix.yml` job `tier 2 (1-wise matrix)`;
  - `host-tests.yml`;
  - `live-peer.yml`.

  A lane that is one job of a shared run is judged by its own job and its
  `<lane> — VERDICT` job, never by the other jobs of the run (user ruling
  2026-12-06). nros12's run-matrix dispatch had tier 1 and tier 2 green beside
  a red pairwise job, and the whole-run rule refused all three. A skipped,
  cancelled or absent own job still refuses its lane. A lane that is a whole
  workflow still needs every job of the run green.

  `LANES` stays the one list, so a lane added there joins the bar. The safety
  island's own CI runs against the branch's candidate too: its fresh
  `nros build` and its Zephyr FVP lane, where nros12's B43 and B44 were found.
  The branch only changes by cherry-pick, so a green run stays meaningful.
- **Blockers:** a blocker is fixed on `main` first, then reaches the branch as
  `git cherry-pick -x <main-sha>`.
- **Freeze:** the migration page and the breaking-change list freeze at the
  cut. A change that lands on `main` after the cut goes into the next month's
  release.

This **amends AGENTS.md "Release branches" (phase-567 W1/W2)** in two places,
from nros13 on:

- the lanes run on the release branch, where today they never do;
- a stable release is never re-cut from `main` under the same name, where
  today it may be until the tag exists.

The frozen-branch refusal (`scripts/release/release-branch-frozen.py`) stays:
every commit on top of the cut is still a `-x` cherry-pick.

## D3 — Patch releases: cherry-picks only, for three causes

`nrosN.1`, `nrosN.2` and so on are cut from `release/nrosN` only for:

- a security fix;
- a data-loss fix;
- a regression that blocks a consumer.

A patch is cherry-picks of commits already on `main`, and nothing else. Any
other fix waits for the next monthly release, or a consumer takes it from
nightly.

## D4 — Blocker criteria, written down before the cut

Each release's phase doc lists its blocker criteria before the cut day.

- **A reproducible failure blocks.**
- **A flaky red does not force a re-cut.** It gets an issue and a fix on
  `main`. That fix reaches the branch only as a clean cherry-pick.

This **amends the earlier rule that a flaky red is a blocker to fix before
release** (phase-590's "the release check has no flake allowance"). The
amendment applies to releases from nros13 on.

## D5 — Stable is the default

`install.sh` and `nros self update` with no channel install the latest stable
release. The book
documents nightly as opt-in. It says what a nightly promises (it passed
`ci gate` and the installed probe) and what it does not (the release lanes).

## D6 — nros12 is the last release cut the old way

nros12 finishes under the current process ([phase-590](../roadmap/archived/phase-590-nros12-release-plan.md)).
nros13 is the first monthly release. Its date is announced once nros12
publishes.

## D7 — `nros self update` moves the launcher, within its channel

Ruled 2026-12-02 (user): build it.

- **Launcher-scoped.** It replaces the installed `nros` launcher and nothing
  else. It never moves a project's pin ([RFC-0095](0095-nros-store-is-the-root.md)
  D7/D8: the shim, the toolchain and the project pin are three versions, and
  updating one moves none of the others).
- **It honours the channel.** It updates to the newest release of the channel
  recorded in `$NROS_HOME/channel` (D1): `releases/latest/download/` for
  stable, the rolling `nros-nightly` tag for nightly.
- **A launcher too old for a toolchain** gets a clear message from that
  toolchain naming `nros self update`, rather than a failure deeper in.

Work: phase-595 W8, owned by nros 175, with the interface agreed with the
release owner (nros 243). Its issue is nros 175's to file.

## D8 — The release lanes stay green continuously

A red scheduled release lane is treated like a red `main`. That covers
`nightly.yml`, `host-tests.yml`, `live-peer.yml` and `run-matrix.yml` tier 1
and tier 2, the `LANES` of D2. An issue is filed the same day. Within one
working day the red is fixed or classified: an infrastructure re-run, or a
flake with its own issue. The CI and flakes session owns the triage and works
by failed step (`just nightly-triage`, `just matrix-triage`).

**Why:** in the nros12 cycle the lanes ran at full strength only at the cut,
so reds piled up unseen and were found eight re-cuts deep.

## D9 — Cheap release checks shift left

A check that judges build output and costs minutes also runs on a pull
request that adds or moves an example, a board or a fixture row. Examples are
`just check max-frame` and the identity and stack budgets. On a pull request
it is scoped to the rows that pull request touches.

**Why:** nros12's B62 was five frames of examples added days earlier. They
were judged for the first time at the cut.

## Alternatives considered

- **Keep one channel and relax the lane bar.** Fixes would ship sooner, but
  stable would no longer mean the release lanes passed. Rejected: nightly gives
  speed without weakening stable.
- **Keep cutting stable from `main` and retry until one commit passes every
  lane.** This is the nros12 experience. Its cost grows with how fast `main`
  moves.

## Changelog

- 2026-12-02: drafted from the user's ruling (D1–D6). D1 gains the rolling
  `nros-nightly` tag and `$NROS_HOME/channel` (agreed by the release owner and
  nros 175); D7 `nros self update`, ruled the same day.
- 2026-12-02: D8 (the release lanes stay green) and D9 (cheap release checks
  shift left), ruled by the user; the Why gains re-cut 7's costs and the
  blocker mix.
- 2026-12-20: D1 allows more than one nightly per UTC date
  (`nros-nightly-YYYY-MM-DD.N`), at the user's request (GitHub #7258). The
  one-commit-per-tag rule is unchanged, and the rolling `nros-nightly` never
  moves to an older nightly than the one it names.
