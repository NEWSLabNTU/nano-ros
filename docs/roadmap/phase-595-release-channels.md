# Phase 595 — Release channels: nightly and monthly stable

Tracking issue: [#5206](https://github.com/NEWSLabNTU/nano-ros/issues/5206).

**Status (2026-12-02). OPEN: ruled by the user 2026-12-02; nothing built. Starts after nros12
publishes.** Implements [RFC-0148](../design/0148-release-channels.md).
**Owner:** nros 243 (release), including W9 and W10; W8 is nros 175's.

## Why

RFC-0148 gives the measurements:

- eleven stable releases in a month;
- then nros12 stalled through re-cut 8, because one `main` commit had to pass every lane while
  `main` moved;
- consumers waited days for fixes that were already on `main`.

This phase builds the nightly channel, moves the stable bar onto a branch that stops moving, and
writes down the policy.

## Work items

### W1 — Nightly prerelease publish (RFC-0148 D1)

- **Status:** OPEN
- A scheduled job, after `ci gate` and the installed-CLI probe pass on `main` at one commit,
  dispatches `release-nros.yml`. The job publishes a GitHub prerelease tagged
  `nros-nightly-YYYY-MM-DD`.
- The asset manifest records `codegen` and the runtime commit (RFC-0097 D7).
- The same run replaces the assets of the rolling prerelease `nros-nightly`
  (`nros-linux-<arch>.tar.zst` and `.sha256`), so the newest nightly is found at
  `releases/download/nros-nightly/<asset>` without an API call.
- A night that fails either check publishes nothing.
- **Acceptance:** two consecutive nights publish, and `nros toolchain manifest` reads each
  one's `codegen` and commit. `nros-nightly`'s assets match the newest dated nightly. A night
  with a red `ci gate` publishes nothing.

- **arm64 (user ruling 2026-12-04):** the nightly also ships `nros-linux-arm64`, built on
  GitHub's hosted `ubuntu-22.04-arm` runner (#5411). Its first rehearsal was refused by the
  release's stack walk on aarch64 Linux (issue 3100, fixed by #5421).

### W2 — Opting in: `--channel nightly` and `nightly-<date>` pins (D1, D5)

- **Status:** DONE (2026-12-04, the phase-595 W6 PR). Amended 2026-12-04 (user ruling): the channel verbs are
  `install.sh --channel` and `nros self update --channel`; there is no `nros setup --channel`,
  since `nros setup` provisions boards, not the CLI. Evidence: `tests/nros-installer-tests.sh`
  arm 9 (stable by default and recorded, nightly refused until published then recorded,
  `NROS_INSTALL_CHANNEL`, sticky, a version or URL records nothing), the `self update` arm
  (`--channel` recorded, the pin untouched), and a live `install.sh --channel nightly` of
  `nightly-2026-12-03` on 2026-12-04.
- `install.sh --channel nightly` installs the newest nightly, and `nros self update --channel
  nightly` moves an install to it.
- `nros pin nightly-<date>` pins a project to one nightly.
- `install.sh` and `nros self update` with no channel install the latest stable release.
- The installed channel is recorded in `$NROS_HOME/channel`. `install.sh` writes it from
  `--channel` / `NROS_INSTALL_CHANNEL`; `nros self update` (W8) and a plain re-run read it.
- **Acceptance:** a CLI test for each of the three, run against the release list, plus one
  that `NROS_INSTALL_CHANNEL=nightly` writes the channel file.

### W3 — Pruning nightlies (D1)

- **Status:** DONE (2026-12-04, phase-595 W3 PR). `scripts/release/prune-nightlies.py`, run daily by
  `.github/workflows/nightly-prune.yml`, which deletes nothing until the repository variable
  `NROS_NIGHTLY_PRUNE_ENABLED=true` is set after a dry run's list is read; until then every
  run, scheduled or dispatched by default, is a dry run. It never deletes
  the rolling `nros-nightly`, a stable release, or the newest dated nightly. `install.sh`
  answers a 404 on `--version nightly-<date>` by naming the newest nightly and the newest
  stable, read from each release's SBOM. Evidence: the prune self-test (`just check
  release-nightly`), installer test arm 9c, and its mutation (a broken SBOM reader fails 9c).
- Nightlies older than about 30 days are deleted, release and tag.
- A project pinned to a pruned nightly gets a message naming the newest nightly and the newest
  stable release.
- **Acceptance:** the pruning job's dry run lists exactly the nightlies past the window. A pin to
  a pruned date fails with that message.

### W4 — Stable bar measured on the branch (D2)

- **Status:** DONE (2026-12-04, the phase-595 W4 PR). `scripts/release/cut-branch.py` cuts
  `release/<name>` and records `cut/<ver>` in one atomic push. `release-branch-frozen.py`
  measures a branch with a recorded cut against it: it refuses a re-cut (published or not),
  a rewind, a `cut/` tag off main, and any commit that is not a `-x` pick. A branch with no
  `cut/` tag (nros12 and older) keeps phase-567's rule. The lanes are read on the branch
  (`release-lanes-green.py --branch/--head`, used for nros12). AGENTS.md "Release branches"
  is rewritten. Evidence: both self-tests in `just check release-branch-frozen`, with
  mutations (the re-cut and off-main-tag checks each removed fail them). The server-side
  rulesets are active since 2026-12-04: `release-branches-never-rewritten` (`release/*`:
  no deletion, no non-fast-forward) and `release-cut-tags-immutable` (`cut/*`: no deletion,
  update or non-fast-forward), with no bypass actors.
- `release/nrosN` is branched from `main` on the announced day.
- The release lanes run on the branch. They are `LANES` in
  `scripts/release/release-lanes-green.py`, which today holds five lanes in four workflows:
  `nightly.yml`, `run-matrix.yml` tier 1 and tier 2, `host-tests.yml` and `live-peer.yml`.
- The safety island's CI runs against the branch's candidate: its fresh `nros build` and its
  Zephyr FVP lane.
- `release-lanes-green.py` reads the branch's runs, not `main`'s.
- `release-branch-frozen.py` keeps refusing any commit on top of the cut that is not a `-x`
  cherry-pick. It also refuses re-cutting a stable name from `main`.
- AGENTS.md "Release branches" is rewritten to match, applying from nros13.
- **Acceptance:**
  - the self-tests refuse a branch whose lanes are red;
  - the self-tests refuse a commit that is not a cherry-pick;
  - the self-tests refuse a re-cut;
  - a branch whose lanes are green passes.

### W5 — Patch releases and blocker criteria (D3, D4)

- **Status:** DONE (2026-12-04, the phase-595 W4 PR, docs half). AGENTS.md "Release branches"
  states D3 (three causes, cherry-picks only) and D4 (blocker criteria before the cut, a flaky
  red gets an issue and a fix on main and never forces a re-cut, from nros13 on). The nros13
  phase doc's own criteria are W7's, written before its cut day.
- The release process doc states:
  - the three causes for a patch (`nrosN.1` …);
  - that a patch holds cherry-picks only;
  - that blocker criteria are written in each release's phase doc before the cut.
- A flaky red gets an issue and a fix on `main`, and reaches the branch only as a clean
  cherry-pick; it does not force a re-cut. This amends the rule that a flaky red blocks a
  release, from nros13 on.
- **Acceptance:** the process doc and AGENTS.md state D3 and D4. The nros13 phase doc carries
  its blocker criteria before its cut day.

### W6 — The book documents the channels (D5)

- **Status:** DONE (2026-12-04, the phase-595 W6 PR). `guide/build/release-channels.md`, linked from
  `start/install.md` step 2 (it links back to `install-options.md`): stable is the default, nightly is opt-in, what a nightly
  promises and what it does not, going back to stable, pinning a nightly and the 30-day
  window. Its commands and their output are separate blocks; the output is a real
  `--channel nightly` install of `nightly-2026-12-03`.
  Its two install steps have no probe track yet; they are baselined under
  "probe coverage follow-up" and a `nightly` probe track is issue 3101.
- The install pages say that stable is the default. They show nightly as opt-in, and state what
  a nightly promises (`ci gate` plus the installed probe) and what it does not (the release
  lanes).
- **Acceptance:** the install page shows the two channels, with commands told apart from their
  output.

### W7 — nros13, the first monthly release (D6)

- **Status:** OPEN (after nros12 publishes)
- nros12 finishes under [phase-590](archived/phase-590-nros12-release-plan.md). nros13's date is
  announced once nros12 publishes, and nros13 is cut under W4 and W5.
- The safety island folds its `nano-ros-next` line into its default branch once a release
  carries the features that line uses; nros12 did not (moved here from phase-590 W5 and
  [issue 2882](../issues/archived/2882-nros12-release-for-consumers.md), 2026-12-07).
- **Acceptance:** nros13 publishes from a branch that was never re-cut, and its lanes are
  measured on that branch.

### W8 — `nros self update` (RFC-0148 D7)

- **Status:** DONE (2026-12-03: #5274, the update; the GitHub #5207 PR, the handshake and `--check`)
- **Owner:** nros 175, with the interface agreed with nros 243.
- Ruled 2026-12-02 (user): build it. It is launcher-scoped: it moves the launcher and never a
  project pin (RFC-0095 D7/D8). It honours the channel in `$NROS_HOME/channel` (W2): stable
  from `releases/latest/download/`, nightly from the rolling `nros-nightly` tag (W1).
- **Acceptance:**
  - an older launcher self-updates within its installed channel;
  - no project pin moves;
  - a launcher too old for a toolchain gets a clear message from that toolchain.
- **Done:**
  - `nros self update [--channel] [--version] [--dry-run | --check]` runs the release's own
    `share/nros/install.sh`, which moves the front and no pin. Without `--channel`, the
    installer reads `$NROS_HOME/channel` and does not write it back.
  - The launcher handshake. A launcher sets `NROS_LAUNCHER_PROTOCOL` (the launcher crate's
    `LAUNCHER_PROTOCOL`, now 1) and `NROS_LAUNCHER_VERSION` on the toolchain it `exec`s, beside
    `NROS_TOOLCHAIN_DISPATCH`. A toolchain that a launcher started (and only that one; a
    direct run is never judged) refuses a protocol below its `MIN_LAUNCHER_PROTOCOL`. The
    refusal names both protocols, both versions and `nros self update`. A launcher from before
    the handshake sets only the marker, which reads as protocol 0. This release ships
    `MIN_LAUNCHER_PROTOCOL = 0`; unit tests force 1 to show the refusal. `install.sh` starts its
    release's binary with the same handshake, so a raised minimum never refuses its own
    installer.
  - `--check` compares the channel's newest `.sha256` with the checksum the front's install
    recorded, and changes nothing. A token in `GH_TOKEN` or `GITHUB_TOKEN` is sent as a header
    to github.com only, never to a mirror or an explicit URL, and is never printed.
- **The axoupdater evaluation** (phase-596 W10, posted on GitHub #5207). Not adopted.
  - axoupdater needs a cargo-dist install receipt and the `<app>-installer.sh` asset shape.
    Our assets are prefix-rooted store tarballs with a `.sha256` and `share/nros/VERSION`,
    fronted by `nros sdk-front`.
  - Its update requests are latest, latest-maybe-prerelease, a version or a tag. It has no
    recorded channel, so the nightly channel would be a second implementation.
  - It does nothing for the third acceptance item: a too-old launcher is a toolchain-side
    check, whatever fetches the launcher.

### W9 — The release lanes stay green (RFC-0148 D8)

- **Status:** OPEN
- **Owner:** nros 243. The CI and flakes session does the daily triage.
- A red scheduled release lane (`LANES`) gets an issue the same day. Within one working day it
  is fixed or classified: an infrastructure re-run, or a flake with its own issue. Triage is by
  failed step (`just nightly-triage`, `just matrix-triage`).
- **Acceptance:** over the first monthly cycle, every red release lane run has an issue filed
  the day it ran, and a fix or a classification within one working day. The cut finds no red
  that was not already known.

### W10 — Cheap release checks on pull requests (RFC-0148 D9)

- **Status:** OPEN
- **Owner:** nros 243.
- The checks that judge build output and cost minutes also run on a pull request that adds or
  moves an example, a board or a fixture row. Examples are `just check max-frame` and the
  identity and stack budgets. They are scoped to the rows that pull request touches.
- **Acceptance:** a pull request adding an example whose frame exceeds the budget is refused
  on the pull request, not at the cut. A pull request that touches no such row does not run
  the checks.
