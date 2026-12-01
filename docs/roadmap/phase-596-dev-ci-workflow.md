# Phase 596 — Fast local loop, full verdict in CI

**Status (2026-12-02). OPEN: approved by the user 2026-12-02; nothing built.** Implements
[RFC-0149](../design/0149-dev-ci-workflow.md).
**Owners:** nros 118 (CI) leads; nros 175, nros 241 and nros 243 own the items named below.

## Why

RFC-0149 gives the measurements:

- pull request open → merge takes 1.2 h at p50 and 38 h at p90;
- 2 of 30 merge-queue batches are ejected;
- a release cut takes 15+ days.

A code change waits for a local full gate, and the merge queue then repeats the same checks.

## Acceptance metrics

Measured before R1 and after R4. Each item says which metric it moves.

| Metric | Today | Target direction |
| --- | --- | --- |
| PR open → merge, p50 / p90 | 1.2 h / 38 h | p90 down |
| Merge-queue ejection rate | 2 / 30 | down |
| Flakes per week | to measure in R1 | down, each quarantined within the hour |
| Local time-to-push | to measure in R1 | down |
| Release cut days | 15+ | down (with RFC-0148) |
| Disk incidents | to measure in R1 | zero |

## Work items

### W1 — R1: the push policy (RFC-0149 D1)

- **Status:** OPEN
- **Owner:** nros 118.
- AGENTS.md "Agent Practices" and GL-0058 say an agent runs the tier `gate-tier.py` picks
  before pushing, and that the merge queue's run is the full verdict. A local full gate is
  described as a debugging tool. The CLAUDE.md tier block goes to the user as an exact diff.
- **Acceptance:** the rule "Rust/C/CMake changes need a local full gate" no longer appears in
  AGENTS.md, CLAUDE.md or the guidelines. Local time-to-push is measured before and after.

### W2 — R1: nextest filtersets for Rust selection (D2)

- **Status:** OPEN
- **Owner:** nros 118.
- Rust tests are selected with `rdeps(<crate>)` over the crates the diff touches.
  `gate-tier.py` keeps the inputs that are not Rust.
- **Acceptance:** a change to one leaf crate runs that crate's reverse dependencies only, and a
  change to a core crate runs everything that depends on it.

### W3 — R1: claims and holds on the issue (D3)

- **Status:** OPEN
- **Owner:** nros 175.
- The assignee is the claim. The labels `held`, `parked` and `deferred` are the holds. Linked PRs
  come from the Development panel. Starting work is refused when the issue is held, has an open
  PR, or is assigned to someone else.
- **Acceptance:** the start command refuses each of those three cases and names the reason.
  Where issue content lives follows the user's separate decision.

### W4 — R2: disk floor and sweep (D6)

- **Status:** OPEN
- **Owner:** nros 241.
- The entry points refuse below a free-space floor and name what to clean. A weekly cargo-sweep
  plus a systemd-tmpfiles timer removes each agent's own ignored output, and only paths
  `git check-ignore` confirms.
- **Acceptance:** an entry point below the floor refuses, with the cleanup named. A sweep run
  deletes no tracked or unignored file. Disk incidents are counted.

### W5 — R2: ephemeral self-hosted runners (D7)

- **Status:** OPEN
- **Owner:** nros 118.
- Self-hosted runners register with `--ephemeral`.
- **Acceptance:** two consecutive jobs on one runner see no file from each other.

### W6 — R3: shared compiler cache (D5)

- **Status:** OPEN (hosting design pending)
- **Owner:** nros 118.
- sccache with a remote backend, shared across hosts and runners. A cargo target directory is
  never shared across workspace roots (GL-0139).
- **Acceptance:** a second host's cold build of a commit another host built shows remote cache
  hits. Local time-to-push is measured.

### W7 — R4: flakes detected, never passed (D4)

- **Status:** OPEN
- **Owner:** nros 118.
- nextest retries are enabled for detection. A FLAKY result fails the run.
  `check-nextest-no-retries` and GL-0111 are amended to allow only that. A test that passes solo
  enters `.config/flake-quarantine.toml` within the hour, with evidence, an expiry and an issue.
- **Acceptance:**
  - a planted flaky test is reported FLAKY and the run is red;
  - the quarantine entry is refused without evidence, an expiry or an issue;
  - flakes per week are counted.

### W8 — R4: automatic triage of a red scheduled lane (D8)

- **Status:** OPEN
- **Owner:** nros 243 (release lanes), with nros 118.
- A `workflow_run` failure workflow classifies by failed step with the triage scripts:
  - infrastructure → `gh run rerun --failed`;
  - flake → quarantine plus an issue;
  - new → an issue.

  This automates RFC-0148 D8 (phase-595 W9).
- **Acceptance:** one planted failure of each class gets the right action, and the release lanes'
  reds each have an issue the same day.

### W9 — R4: first-pass review agent and CODEOWNERS (D9)

- **Status:** OPEN
- **Owner:** nros 118.
- Pull requests get a first-pass review from an agent, and `CODEOWNERS` routes review by path.
- **Acceptance:** a new pull request receives the agent review and the owners' review request
  without anyone asking.

### W10 — `nros self update` evaluates axoupdater (D10)

- **Status:** OPEN
- **Owner:** nros 175, with phase-595 W8.
- Evaluate cargo-dist's `axoupdater` against RFC-0148's channels and RFC-0095 D7/D8 (never move
  a pin). Adopt it, or record why not.
- **Acceptance:** the evaluation is written in phase-595 W8, and `nros self update` uses its
  outcome.
