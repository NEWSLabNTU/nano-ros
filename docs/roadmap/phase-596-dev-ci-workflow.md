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

### W3 — R1: labels and `/claim` on GitHub (D3)

- **Status:** OPEN
- **Owner:** nros 175.
- Create the label families: `A-` area; `C-bug`, `C-limitation`, `C-tech-debt` and `C-tracking`;
  `S-held`, `S-parked`, `S-blocked` and `S-needs-ruling`; `P-` priority; and `R-blocker` with
  `R-nrosN`.
- A `/claim` command, run by a bot or an Action, assigns an issue only if it is unassigned. It
  refuses an issue carrying `S-held` or `S-parked`, and one with an open linked PR.
- A scheduled export mirrors the issues to a git branch or JSON. Agents read it through
  `just issues`. Only claims, labels and comments write to the API.
- **Acceptance:**
  - `/claim` refuses each of the three cases and names the reason;
  - `just issues` answers offline from the mirror;
  - no agent recipe polls the issues API.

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

### W11 — The migration to GitHub issues and tracking issues (D3)

- **Status:** OPEN
- **Owner:** nros 175, with nros 118 for the gates.
- The 111 open `docs/issues/` files become GitHub issues, numbered above the highest existing id
  (3073 today). The 2,874 archived files stay in-repo, read-only.
- The 52 active phase docs each become a `C-tracking` issue holding the work-item checklist and
  the linked PRs. Long measurements and rationale move into the RFC or a findings doc first.
- RFCs stay in `docs/design/`. `implements-tracked-by` names the tracking issue.
- `just claim` and `just issue-new` retire.
- **Gates that read `docs/issues/` or the phase docs, each ported to the mirror or retired:**
  - `check-issue-index.sh` and `gen-issue-index.py` (the generated index);
  - `ci/issue-ids-check.sh` (id reservation);
  - `check-archived-issue-status.py`;
  - `check-issue-phase-links.py`;
  - `check-prose-issue-refs.py`;
  - `check-doc-refs.sh` and `check-markdown-links.py`, for issue links;
  - `check/check-changelog-issue-links.py`;
  - `test/quarantine.py`, whose entries name an issue;
  - `check-rfc-phase-tracking.py`, `check-phase-item-status.py`, `check-roadmap-status.sh`,
    `check-roadmap-boxes.py` and `check-roadmap-claims.py`, for the phase side.

  About 30 more check scripts name `docs/issues` only to leave it out of a scan. The item
  confirms each of them.
- **Acceptance:**
  - every open issue and every active phase is reachable on GitHub;
  - `just issues` works offline from the mirror;
  - every gate in the list above is ported or retired, and the item records which;
  - guidelines GL-0084 (numbers reserved only with the `*-new` recipes) and GL-0085 are updated
    to the GitHub flow.
