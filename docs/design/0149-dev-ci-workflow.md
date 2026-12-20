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
as written. **D3 amended 2026-12-05** (work items as sub-issues, one board),
approved by the user the same day with three choices settled. The work is [phase-596](../roadmap/phase-596-dev-ci-workflow.md).
nros 118 (CI) owns the phase, and nros 175, nros 241 and nros 243 own named
items. It rolls out in four steps (R1–R4) alongside
RFC-0148 (release channels, in review).

## Summary

Before pushing, an agent runs the tier its diff earns. The merge queue's
per-batch run is the full verdict, so a local full gate becomes a debugging
tool, not a rule. Around that:

- Rust tests are selected by the crates a change reaches;
- issues and phase tracking move to GitHub, with RFCs staying in the repository;
- a red stays red; a solo re-run classifies it, and a flake is quarantined;
- a compiler cache is shared across hosts, served from the lab NAS;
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

The rule agents follow is [GL-0058](../guidelines/0058-run-the-tier-the-diff-earns.md).
Before marking a pull request ready, an agent runs `just ci quick [base]` (#5223,
approved by the user 2026-12-02), and hosted CI must be green at the head. The
diff picks the tier (`scripts/ci/quick-scope.py`):

- a docs-only diff runs `check fast` alone;
- a diff whose every change sits inside a package runs `check fast`, then
  clippy and the nextest `rdeps()` of each changed package;
- anything else runs the full gate.

The merge queue's per-batch run is the full verdict:
`check-fast`, `check-cli-tests`, `check-workspace-all`, `check-test-unit` and
`check-lane-contracts`, which `gate.yml` already runs on `merge_group`. A local
full gate stays a tool for debugging a queue red.

This **replaces the team rule "Rust/C/CMake changes need a local full gate"**.
Today that rule lives in AGENTS.md "Agent Practices" ("Green CI locally BEFORE
pushing"), in the CLAUDE.md tier block and in GL-0058. The `GL-` ids here are
the guidelines series (RFC-0147, phase-594), which is in review. They are rewritten in
phase-596 R1. The user approved the CLAUDE.md change in #5223.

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
  - `S-` status: `S-held`, `S-parked`, `S-deferred`, `S-blocked`,
    `S-needs-ruling`. Two roles read them, spelled once in
    `scripts/lib/issue_roles.py` (user ruling 2026-12-10, #6210):
    - `no_claim` (`/claim` refuses it): `S-held`, `S-parked`, `S-deferred`,
      `S-needs-ruling`;
    - `held` (the board's Status reads Held): the `no_claim` labels and
      `S-blocked`. A blocked item may still have an owner, who waits on the
      blocker, so `S-blocked` does not refuse a claim;
  - `P-` priority;
  - `R-` release: `R-blocker`, `R-nrosN`.

  These names are nano-ros's, and every tool reads them by ROLE through
  `scripts/lib/issue_roles.py` (#6210). A repository with other conventions
  maps the roles it changes in a `[labels]` map at .github/issue-labels.toml
  in its own tree (area and class prefixes, the hold lists, the triage,
  tracking and lane-triage labels, the Release pattern), and an unknown role
  is refused. Its board may also belong
  to another account than the repository: `NROS_BOARD_OWNER` names it, and
  since GitHub's Auto-add serves only the board owner's repositories, the
  Status reconciler then adds issues carrying a `board_add` label itself.
- **The claim is the GitHub assignee**, set by a `/claim` command, run by a bot
  or an Action (#5229):
  - it takes a claim only from an OWNER, MEMBER or COLLABORATOR;
  - it assigns only an open, unassigned issue;
  - it refuses an issue carrying a `no_claim` label, and one with an open
    linked PR. A linked PR is only GitHub's own link: a closing keyword in the
    PR, or the Development sidebar. A passing mention does not count.

  This retires the `claim` and `issue-new` recipes.
- **Agents read from a local mirror, never by polling the API.** A scheduled
  export writes the issues to a git branch or JSON, read through `just issues`.
  Only claims, labels and comments are writes, which keeps every session
  inside the API quota.

The migration is its own phase item (phase-596 W11).

#### D3 amendment, 2026-12-05: work items as sub-issues, and one board

Ruled 2026-12-05 (user, through the manager). The user wants to update work
progress and see what is left, searchable by status and by remaining items. A
checklist in a tracking issue cannot show that an item is in review, held, or
who has it. So the tracking issue keeps its checklist only for finished work,
and every open item becomes an issue of its own. This amendment replaces the
bullet above that puts the whole checklist in the tracking issue. Appendix A
shows one phase in this format.

- **Each open work item is a sub-issue of its phase's `C-tracking` issue.**
  GitHub shows the parent's progress as a bar ("6 of 9"). Each item has its own
  assignee, `S-` labels and linked PRs. A PR that says `closes #N` closes the
  item on merge, which ticks the parent's bar.
  - The item's issue is titled `phase-NNN Wn — <item title>`, carries the
    `C-work-item` label, and holds the item's text from the phase doc: its
    bullets and its Acceptance.
  - An item whose doc line already names a GitHub issue (`- **Issue:** #N`)
    becomes that issue, attached as a sub-issue, open or closed; no second
    issue is made, and the existing issue is renamed to the format above. A
    phase whose doc already names a tracking issue keeps it.
  - An item lettered under a numbered one (W11a under W11) is a sub-issue of
    that item's issue, not of the tracking issue. GitHub nests sub-issues
    eight levels deep, and each parent shows its own bar.
  - A finished item with no issue is not made into one. It stays a ticked
    line in its parent's body, under "Done before the migration", with its
    PRs, so that bar counts only the items that have an issue.
  - The planner reports, and never guesses, an issue named by two items, and
    an item whose doc status disagrees with its issue's state (an OPEN item
    whose issue is closed). Each is decided by hand before the dry run goes to
    the user.
  - GitHub allows 100 sub-issues per parent. The largest phase has 17 open
    items.
- **One Projects (v2) board holds every tracking issue and work item.** Its
  fields:

  | Field | Kind | Values | Set by |
  | --- | --- | --- | --- |
  | Status | single select | Todo, In progress, In review, Held, Done | the Status automation below |
  | Phase | number | the phase number, e.g. 596 | the migration; the automation for a new item |
  | Release | single select | nros13, nros14, … | the automation, from the `R-nrosN` label |
  | Owner | text | the session's name, e.g. `nros 118` | `/claim` |

  GitHub's own Parent issue and Sub-issues progress fields are shown as well.
  Its views:
  - **In review**: Status is In review, grouped by Parent issue;
  - **Remaining in a phase**: filtered on `phase:N`, Status is not Done;
  - **Release blockers**: label `R-blocker`, grouped by Release;
  - **Held**: Status is Held, with the `S-` label shown;
  - **By owner**: open items sorted by Owner.

  A view groups only by a single-select field or Parent issue, so Phase and
  Owner are filters and sort keys. Whether GitHub can group by a number or
  text field is checked when the board is made.
- **Owner is a field, not the assignee.** Every agent session acts through one
  GitHub account, so the assignee says only that the team has the item. `/claim
  <session name>`, for example `/claim nros 118`, assigns the account as today
  and writes the name into Owner. `/release` clears both.
- **Status follows the checkpoints agents already pass**:

  | Event | Status |
  | --- | --- |
  | the item is added to the board | Todo |
  | `/claim` assigns it | In progress |
  | a PR that closes it is opened, draft or not | In review |
  | a `held` label is added | Held |
  | that label is removed | In progress if assigned, otherwise Todo |
  | the issue closes (a merged `closes #N` PR, or by hand) | Done |

  Adding an item to the board and setting Done on close are GitHub's built-in
  project workflows, which need no credential. The other rows run in an Action.
  A tracking issue follows the same table: open and unassigned, it reads Todo,
  and its progress is its Sub-issues bar.
- **The credential.** A workflow's `GITHUB_TOKEN` cannot write a Projects (v2)
  board, and the repository's `gh` token has no `project` scope. The Status
  automation, `/claim`'s Owner write and the mirror's read of the board fields
  use a token minted from the merge-queue GitHub App, which the user grants the
  organisation permission **Projects: read and write**. A personal access token
  with `project` scope would also work, but it is long-lived and tied to one
  person, so the user did not choose it. **The App's Projects permission is
  granted before the board is created.**
- **The mirror and `just issues`.** `issues.jsonl` gains each issue's `parent`
  and its board fields (Status, Phase, Release, Owner). `just issues` gains
  three filters, read from the mirror:
  - `--status <Status>`, for example `--status "In review"`;
  - `--phase N`, every item of phase N;
  - `--remaining N`, phase N's items whose Status is not Done.

**Approved 2026-12-05** (user, through the manager), with three choices
settled:

- the board is written with a token from the merge-queue GitHub App, granted
  **Projects: read and write**; no personal access token is used;
- who has an item is the Owner field, which `/claim <session name>` sets; the
  sessions keep their one GitHub account;
- a progress bar counts only the items that have an issue; a finished item with
  none is a ticked line in its parent's body.

The order is fixed. The new dry run of `migrate-plan.py`, which emits one
sub-issue record per open item, goes to the user next. **Nothing is created on
GitHub (issues, sub-issues or the board) until the user has approved that dry
run.** The 2026-12-02 approval of 112 issues and 47 tracking issues no longer
applies. The work is phase-596 W11i to W11l.

### D4 — Flaky tests: the red stands, the solo re-run classifies (ours, existing)

The maintainer ruling of 2026-11-02 stands: no test retries; fix the start
race (`check-nextest-no-retries`, GL-0111). A red verdict is never retried into
a pass.

Detection is the existing out-of-band solo re-run. After a red,
`just retest-failures-solo` re-runs the failures alone:

- **failing solo** means a real failure;
- **passing solo** means a load or start-race flake. It gets an entry in
  `.config/flake-quarantine.toml` within the hour, with the solo pass as
  evidence, an expiry and an issue, and it is fixed as a race.

The quarantine and its evidence rule are phase-395 W5's. This decision makes
the solo re-run the normal path after every red.

### D5 — A compiler cache shared across hosts, synced through the lab NAS (configure)

Decided 2026-12-02 (user): rsync over SSH, with no new service.

- **Each host keeps its local sccache directory** and syncs it with one
  nano-ros cache folder on the lab NAS. It uses `rsync --ignore-existing` over
  SSH with the host's existing key:
  - before a build, with the sccache server stopped, it pulls;
  - after the build it pushes only the entries written since its last push,
    listed against a timestamp file and sent with `rsync --files-from`. A
    full-tree push is not used: 241's first one timed out.

  The folder's path is host configuration, not written into the repository.
- **A NAS age-cleanup task** holds the folder to its cap.
- **A build never depends on the NAS.** If the NAS is unreachable, the sync
  steps are skipped and the build runs on the local cache.
- **LAN only.** The NAS is reached on the lab network and is not exposed
  publicly.
- `SCCACHE_BASEDIRS` is set in the sccache server's environment, so that two
  checkouts at different paths share entries. The sccache version is pinned
  to one that supports it.
- **Only trusted writers.** Cache poisoning is the threat. Only trusted lab
  hosts and the self-hosted runners can push. The self-hosted runners use a
  separate cache-only key that reaches the cache folder and nothing else,
  never a host's own login. **Hardening, later:** a dedicated cache account
  for the lab hosts too.
- The cache folder sits on SSD where there is one, and is excluded from NAS
  backups and snapshots.
- Hosted GitHub runners keep the GitHub Actions cache.
- **The cost:** a hit is delayed by the sync interval. One host's build helps
  the others only after its push and their next pull.
- **The documented upgrade, if that delay hurts:** a LAN-only WebDAV container
  behind sccache's WebDAV backend, with a bearer token per host
  (`SCCACHE_WEBDAV_TOKEN`) and a per-project `key_prefix`. Synology's built-in
  WebDAV has passwords only, so it would be a container (`nginx-dav` or
  `rclone serve webdav`), running non-root and unprivileged.
- **Acceptance:**
  - over 80% hits on a cold build from a second host, after a sync;
  - builds complete with the NAS unreachable.
- A cargo target directory is **never** shared across workspace roots: two
  roots in one directory build two copies of every shared crate, and they
  collide (issue 0616, GL-0139).

The user sets up the NAS side (the folder and the cleanup task). nros 118
configures the hosts and measures.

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
| R3 | Shared cache (D5) | the user's NAS deployment |
| R4 | Flakes (D4), triage (D8) and review (D9) | RFC-0148 D8 |

D10 goes with RFC-0148's phase-595 W8.

## Alternatives considered

- **Keep the local full gate and add hosts.** Hosts help, but the queue would
  still re-run the same checks. Only one gate fits per host, so the wait grows
  with the team.
- **Retry flaky tests until they pass.** That ships real intermittent defects.
  Phase-395 W5's evidence rule exists to prevent it.

## Appendix A — One phase in the D3 format

Phase-596 itself, as the migration would leave it under D3's 2026-12-05
amendment. Issue numbers marked *new* do not exist yet; the others are real.
The board is named here "nano-ros work".

### The tracking issue

> **Tracking: migrate to the AI-era development workflow** #5211 · Open
>
> Labels: `C-tracking` `A-ci` `A-infra` `P-high` · Project: nano-ros work
> (Status: Todo · Phase: 596)
>
> Tracking issue for [phase-596](https://github.com/nano-ros-project/nano-ros/blob/<sha>/docs/roadmap/phase-596-dev-ci-workflow.md),
> which implements RFC-0149. The design and rationale stay in the doc and
> the RFC.
>
> **Sub-issues** ▓▓▓▓░░░░░░░░░░░░░░░░ 2 of 11
>
> | | Issue | Status | Owner |
> | --- | --- | --- | --- |
> | ○ | #5199 phase-596 W1 — R1: the push policy | In progress | nros 118 |
> | ○ | *new* phase-596 W2 — R1: nextest filtersets for Rust selection | In progress | nros 118 |
> | ○ | #5200 phase-596 W3 — R1: labels and `/claim` on GitHub | to decide by hand: the issue is closed, the doc says OPEN | |
> | ○ | #5201 phase-596 W4 — R2: disk floor and sweep | In progress | nros 241 |
> | ○ | #5203 phase-596 W5 — R2: ephemeral self-hosted runners | to decide by hand: the issue is closed, the doc says OPEN | |
> | ○ | #5202 phase-596 W6 — R3: shared compiler cache (1 sub-issue: W6b) | In progress | nros 118 |
> | ○ | #5204 phase-596 W7 — R4: flakes classified by the solo re-run | Todo | |
> | ○ | #5205 phase-596 W8 — R4: automatic triage of a red scheduled lane | Todo | |
> | ✓ | #5210 phase-596 W9 — R4: first-pass review agent and CODEOWNERS | Done | |
> | ✓ | #5207 phase-596 W10 — `nros self update` evaluates axoupdater | Done | |
> | ○ | #5208 phase-596 W11 — The migration to GitHub issues (10 sub-issues) | In progress | the docs session |
>
> W1 and W2 both name #5199 in the doc, so the planner reports it; here W1
> keeps #5199 and W2 gets a new issue.

### A work item with its own sub-issues

> **phase-596 W11 — The migration to GitHub issues and tracking issues** #5208 · Open
>
> Labels: `C-work-item` `A-docs` `A-infra` · Parent: #5211 · Project: nano-ros
> work (Status: In progress · Phase: 596 · Owner: the docs session)
>
> **Done before the migration** (2 of 12)
>
> - [x] W11a — The label mapping from frontmatter (#5234)
> - [x] W11b — Phase docs readable as checklists (#5236)
>
> **Sub-issues** ░░░░░░░░░░░░░░░░░░░░ 0 of 10: W11c to W11l, each *new*.

### One sub-issue

> **phase-596 W11c — The local mirror** *new* · Open
>
> Labels: `C-work-item` `A-ci` · Parent: #5208 · Assignee: jerry73204 ·
> Project: nano-ros work (Status: In progress · Phase: 596 · Owner: nros 118)
>
> From [phase-596 W11c](https://github.com/nano-ros-project/nano-ros/blob/<sha>/docs/roadmap/phase-596-dev-ci-workflow.md#w11c--the-local-mirror-nros-118).
>
> - A workflow on hosted runners writes every issue to `issues.jsonl` on an
>   `issues-mirror` branch, every 10 minutes and on issue events.
> - `just issues` reads the mirror with `git fetch origin issues-mirror`,
>   never the API.
>
> **Acceptance:**
> - `just issues` answers from the mirror with the network down, and names
>   the mirror's age;
> - an age check shows the mirror at most 15 minutes behind GitHub.
>
> Development: a draft PR "feat(ci): the issues mirror", whose body says
> `closes` this issue.
>
> <!-- nros-migrated: phase 596 W11c -->

Opening that draft PR moves Status to In review. When it merges, the issue
closes, Status moves to Done, and #5208's bar reads 1 of 10.

### The board

The "nano-ros work" board, Table layout:

| Title | Status | Phase | Release | Owner | Parent issue | Sub-issues progress |
| --- | --- | --- | --- | --- | --- | --- |
| Tracking: migrate to the AI-era development workflow | Todo | 596 | | | | 2 of 11 |
| phase-596 W11 — The migration to GitHub issues | In progress | 596 | | the docs session | #5211 | 0 of 10 |
| phase-596 W11c — The local mirror | In progress | 596 | | nros 118 | #5208 | |
| phase-596 W7 — R4: flakes classified by the solo re-run | Todo | 596 | | | #5211 | |
| phase-578 W3 — *(an item of another phase)* | Held | 578 | nros13 | nros 139 | *its tracking issue* | |

Its saved views:

| View | Filter | Grouped by |
| --- | --- | --- |
| In review | `status:"In review"` | Parent issue |
| Remaining in phase 596 | `phase:596 -status:Done` | Parent issue |
| Release blockers | `label:R-blocker` | Release |
| Held | `status:Held` | Parent issue |
| By owner | `is:open`, sorted by Owner | none |

The same questions from the command line, read from the mirror:

```console
$ just issues --remaining 596
$ just issues --status "In review"
$ just issues --phase 596
```

## Changelog

- 2026-12-02: drafted from the user-approved decisions D1–D10. D3 rewritten the
  same day by the user's ruling: issues and phase tracking move to GitHub.
- 2026-12-02: D1 names the quick tier (#5223, approved by the user with its
  CLAUDE.md change). D3 states `/claim`'s rules (#5229).
- 2026-12-02: D5 decided by the user: rsync over SSH to a NAS cache folder,
  with the WebDAV container as the documented upgrade.
- 2026-12-02: #5223 merged; D1 names its recipe, `just ci quick`.
- 2026-12-05: D3 amended by the user's ruling: open work items become
  sub-issues of their tracking issue, one Projects (v2) board carries Status,
  Phase, Release and Owner, and `just issues` gains `--status`, `--phase` and
  `--remaining`. Appendix A shows the format. Approved by the user the same
  day: the merge-queue App writes the board, `/claim` sets Owner, and progress
  counts only items that have an issue.
- 2026-12-05: `migrate-plan.py` emits the sub-issue records (phase-596 W11i).
- 2026-12-05: a tracking issue's Status follows the same table as an item, so
  an open, unassigned one reads Todo; Appendix A shows #5211 as Todo.
