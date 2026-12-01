---
rfc: 0149
title: "Fast local loop, full verdict in CI: the team's development and CI workflow"
status: Draft
area: process
since: 2026-12
last-reviewed: 2026-12
implements-tracked-by: [phase-596]
supersedes: []
superseded-by: null
---

# RFC-0149 — Fast local loop, full verdict in CI: the team's development and CI workflow

**Status:** Draft. **Approved 2026-12-02 (user, through the manager):** D1–D10
as written. The work is [phase-596](../roadmap/phase-596-dev-ci-workflow.md).
nros 118 (CI) owns the phase, and nros 175, nros 241 and nros 243 own named
items. It rolls out in four steps (R1–R4) alongside
RFC-0148 (release channels, in review).

## Summary

Before pushing, an agent runs the tier its diff earns. The merge queue's
per-batch run is the full verdict, so a local full gate becomes a debugging
tool, not a rule. Around that:

- Rust tests are selected by the crates a change reaches;
- issues and phase tracking move to GitHub, with RFCs staying in the repository;
- flaky tests are detected and quarantined, never retried into a pass;
- a compiler cache is shared across hosts;
- disk has a floor and a weekly sweep;
- self-hosted runners are ephemeral;
- a red scheduled lane is classified automatically;
- pull requests get a first-pass review agent.

Each piece adopts or configures an existing tool. Only the lane and fixture
model, the codegen stamp and the gate selection between lanes are our own.

## Why

Measured today:

| Metric | Today |
| --- | --- |
| Pull request open → merge, p50 / p90 | 1.2 h / 38 h |
| Merge-queue ejection rate | 2 of 30 batches |
| Release cut (first dry run → cut) | 15+ days (nros12: 11-17 → 11-26, 8 attempts) |

The p90 is the problem, not the p50. A code change waits for a local full
gate on a host that runs one gate at a time, and then a merge-queue batch runs
the same checks again. Flaky reds eject innocent batches.
Disk-full and stale-cache incidents cost whole sessions. A red scheduled lane
is triaged by hand, usually late.

## Decisions

Each decision is marked **adopt** (use the tool as it is), **configure** (an
existing tool, set up for us) or **ours** (written here, with the reason).

### D1 — No mandatory local full gate (configure)

Before pushing, an agent runs the tier `scripts/ci/gate-tier.py` picks for
its diff. The merge queue's per-batch run is the full verdict:
`check-fast`, `check-cli-tests`, `check-workspace-all`, `check-test-unit` and
`check-lane-contracts`, which `gate.yml` already runs on `merge_group`. A local
full gate stays a tool for debugging a queue red.

This **replaces the team rule "Rust/C/CMake changes need a local full gate"**.
Today that rule lives in AGENTS.md "Agent Practices" ("Green CI locally BEFORE
pushing"), in the CLAUDE.md tier block and in GL-0058. The `GL-` ids here are
the guidelines series (RFC-0147, phase-594), which is in review. They are rewritten in
phase-596 R1. CLAUDE.md changes only with the user's approval.

### D2 — Test selection: nextest filtersets for Rust, gate-tier for the rest (adopt + ours)

Rust test selection uses cargo-nextest filtersets: `rdeps(<crate>)` over the
crates the diff touches (adopt). `gate-tier.py` stays only for inputs that
are not Rust: docs, CMake, scripts and workflows (ours). The reason it stays
ours is that it knows the lane and fixture model, which no generic tool does.

### D3 — Issues and phase tracking move to GitHub, on the Rust model (configure)

Ruled 2026-12-02 (user). This is how rust-lang/rust works: RFCs in a
repository, tracking issues and bug reports on GitHub.

- **RFCs stay in-repo**, in `docs/design/`, unchanged.
- **Each active phase becomes a GitHub tracking issue** (label `C-tracking`).
  It holds the phase's work-item checklist, with the linked PRs. Long
  measurements and rationale go into the RFC or a findings doc, never into the
  tracking issue.
- **New and open issues move to GitHub Issues.** That is 111 files in
  `docs/issues/` today. The 2,874 archived files stay in-repo as read-only
  history. GitHub numbers continue above the highest existing id (3073 today),
  so a reference never means two issues.
- **Labels come in five families:**
  - `A-` area;
  - `C-` category: `C-bug`, `C-limitation`, `C-tech-debt`, `C-tracking`;
  - `S-` status: `S-held`, `S-parked`, `S-blocked`, `S-needs-ruling`;
  - `P-` priority;
  - `R-` release: `R-blocker`, `R-nrosN`.
- **The claim is the GitHub assignee**, set by a `/claim` command, run by a bot
  or an Action. It assigns only an unassigned issue. It refuses one carrying
  `S-held` or `S-parked`, and one with an open linked PR. This retires
  `just claim` and `just issue-new`.
- **Agents read from a local mirror, never by polling the API.** A scheduled
  export writes the issues to a git branch or JSON, read through `just issues`.
  Only claims, labels and comments are writes, which keeps every session
  inside the API quota.

The migration is its own phase item (phase-596 W11).

### D4 — Flaky tests are detected by retries, never passed by them (configure)

nextest retries mark a test FLAKY for detection only. A FLAKY result still
fails the run. A test that passes when re-run solo enters
`.config/flake-quarantine.toml` within the hour, with evidence, an expiry and
an issue. Phase-395 W5 already defines that file and its evidence rule.

This **amends `check-nextest-no-retries`** and the no-retries rule (GL-0111):
retries become allowed only where a FLAKY verdict cannot turn a run green.

### D5 — A compiler cache shared across hosts (configure)

sccache with a remote backend, shared by every host and runner. The hosting
design is pending (the manager is researching it). A cargo target directory is
**never** shared across workspace roots: two roots in one directory build two
copies of every shared crate, and they collide (issue 0616, GL-0139).

### D6 — A free-space floor and a weekly sweep (adopt + configure)

- Entry points (`just ci`, `just ci gate`, `nros build`, fixture builds)
  refuse to start below a free-space floor, and name what to clean.
- A weekly cargo-sweep plus a systemd-tmpfiles timer removes each agent's own
  ignored build output (adopt). Deletion follows the existing rule: only paths
  `git check-ignore` confirms.

### D7 — Ephemeral self-hosted runners (configure)

Self-hosted runners register with `--ephemeral`, so every job starts from a
clean workspace. A persistent workspace is how a stale tip turned a shallow
`--is-ancestor` into a false verdict (GL-0083).

### D8 — A red scheduled lane is classified automatically (ours, on adopted pieces)

A `workflow_run` failure workflow classifies by the failed step, using our
triage scripts (`scripts/ci/nightly-triage.py`, `just matrix-triage`):

- **infrastructure** → `gh run rerun --failed`;
- **flake** → quarantine plus an issue;
- **new** → an issue.

This automates RFC-0148 D8 ("the release lanes stay green continuously").
The classifier is ours, because it reads the lane and fixture model.

### D9 — A first-pass review agent and CODEOWNERS (adopt)

Each pull request gets a first-pass review from an agent (the Claude Code
GitHub action, or `/code-review`). A `CODEOWNERS` file routes review by path.
Neither exists today.

### D10 — `nros self update` evaluates axoupdater first (adopt, if it fits)

Before writing our own updater, `nros self update` (RFC-0148 D7, phase-595 W8)
evaluates cargo-dist's `axoupdater`. It is adopted if it honours RFC-0148's
channels and never moves a project pin (RFC-0095 D7/D8). Otherwise the
evaluation records why not.

## What stays ours, and why

| Piece | Why it is not an off-the-shelf tool |
| --- | --- |
| The lane and fixture model (`fixtures.toml`, the matrix) | It encodes nano-ros's platform × language × RMW coordinates |
| The codegen stamp | It ties generated code to the toolchain (RFC-0097 D7) |
| Gate selection between lanes (`gate-tier.py`) | It knows which inputs reach which lane |

Everything else in D1–D10 adopts or configures an existing tool.

## Rollout

| Step | Contents | With |
| --- | --- | --- |
| R1 | Policy (D1, D2) and the move to GitHub issues (D3) | — |
| R2 | Disk (D6) and ephemeral runners (D7) | — |
| R3 | Shared cache (D5) | the hosting design |
| R4 | Triage (D4, D8) and review (D9) | RFC-0148 D8 |

D10 goes with RFC-0148's phase-595 W8.

## Alternatives considered

- **Keep the local full gate and add hosts.** Hosts help, but the queue would
  still re-run the same checks. Only one gate fits per host, so the wait grows
  with the team.
- **Retry flaky tests until they pass.** That ships real intermittent defects.
  Phase-395 W5's evidence rule exists to prevent it.

## Changelog

- 2026-12-02: drafted from the user-approved decisions D1–D10. D3 rewritten the
  same day by the user's ruling: issues and phase tracking move to GitHub.
