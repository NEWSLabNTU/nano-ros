# Phase 595 — Release channels: nightly and monthly stable

**Status (2026-12-02). OPEN: ruled by the user 2026-12-02; nothing built. Starts after nros12
publishes.** Implements [RFC-0148](../design/0148-release-channels.md).
**Owner:** nros 243 (release).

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
- A night that fails either check publishes nothing.
- **Acceptance:** two consecutive nights publish, and `nros toolchain manifest` reads each
  one's `codegen` and commit. A night with a red `ci gate` publishes nothing.

### W2 — Opting in: `--channel nightly` and `nightly-<date>` pins (D1, D5)

- **Status:** OPEN
- `nros setup --channel nightly` installs the newest nightly.
- `nros pin nightly-<date>` pins a project to one nightly.
- `nros setup` with no channel installs the latest stable release.
- **Acceptance:** a CLI test for each of the three, run against the release list.

### W3 — Pruning nightlies (D1)

- **Status:** OPEN
- Nightlies older than about 30 days are deleted, release and tag.
- A project pinned to a pruned nightly gets a message naming the newest nightly and the newest
  stable release.
- **Acceptance:** the pruning job's dry run lists exactly the nightlies past the window. A pin to
  a pruned date fails with that message.

### W4 — Stable bar measured on the branch (D2)

- **Status:** OPEN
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

- **Status:** OPEN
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

- **Status:** OPEN
- The install pages say that stable is the default. They show nightly as opt-in, and state what
  a nightly promises (`ci gate` plus the installed probe) and what it does not (the release
  lanes).
- **Acceptance:** the install page shows the two channels, with commands told apart from their
  output.

### W7 — nros13, the first monthly release (D6)

- **Status:** OPEN (after nros12 publishes)
- nros12 finishes under [phase-590](phase-590-nros12-release-plan.md). nros13's date is
  announced once nros12 publishes, and nros13 is cut under W4 and W5.
- **Acceptance:** nros13 publishes from a branch that was never re-cut, and its lanes are
  measured on that branch.
