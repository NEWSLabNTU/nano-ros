---
name: audit
description: Run the periodic codebase audit (quality / architecture / UX / gate reach) against the project guidelines (docs/guidelines/, indexed by docs/development/codebase-audit-checklist.md). Use when the user invokes /audit or asks for a tech-debt / antipattern / UX sweep, or a gate-reach re-audit. Args: [quick|deep|gates] [category letters, e.g. C,I,J]. quick (default) = grep-led triage + reader confirmation; deep = multi-agent fan-out with adversarial verify; gates = category K by mutation (phase-472's method).
---

# /audit — periodic codebase audit

Automates the audit cycle defined in
the project guidelines (`docs/guidelines/`, RFC-0147). Each guideline file is
the SSoT for its rule, its nets and its gate; `docs/guidelines/README.md`
§ Auditing holds the method and the severity scale; the generated
`docs/development/codebase-audit-checklist.md` indexes them by category
(A–L). Read the README's Auditing section and the index FIRST each run; never
duplicate their content here or drift from them.

Design + decisions: `docs/superpowers/specs/2026-07-16-audit-skill-design.md`.

## Arguments

`/audit [quick|deep] [categories]`

- Depth: `quick` (default), `deep`, `gates`, or `full`. Every depth but
  `full` is DIFF-SCOPED against the last findings log (README § Auditing, "Running it
  cheaply"); `full` reads every surface and is run only on request.
- Categories: comma-separated category letters (`A`–`L`), default all
  (`gates` implies `K`).
  Example: `/audit deep C,I,J`.

Deep mode spawns several agents. Invoking `/audit deep` is the opt-in for
that; never escalate to it on your own (see Guardrails).

## Procedure

### 1. Baseline

- Read the newest `docs/development/audit-findings-*.md` (if any) — the
  previous run's findings are the diff baseline, and its `Baseline commit:`
  header line is the `<sha>` every later step diffs against. (Older logs
  without one: use the `origin/main at <sha>` their header names.)
- List open + archived issues so already-tracked findings are not re-filed:
  `just issues [text]` (offline, ~20 ms), plus `docs/issues/archived/`.
- Work in a worktree branched from a fresh `origin/main` (`git fetch origin`),
  never in a dirty main checkout.
- Where a guideline names a gate, the rule is enforced: do not re-judge
  its net hits — ask the K question of the gate instead (README § Auditing,
  "A gate beats a grep").

### 2. Collect candidates

**Free first, every depth** (no agent, no reading):

- `just check fast` — enforced classes. Keep only its reds and NOT VERIFIED
  lines.
- `python3 scripts/audit-nets.py --since <sha> --hits` — every net's total, and
  the hit lines in files changed since the baseline. These hit lines are the
  ONLY net output a reader is given.
- `git diff --name-only <sha>` — the surfaces that moved. An item none of them
  touches is carried over from the baseline with its count, unread.
- Kick off the chain probe for this run's scope in the background
  (README § Auditing, "Chain probe"); read only its failing step when it finishes.

**quick** — for each selected category still in scope after that, hand its
changed-file hits to a reader. Spawn a small number of
parallel Explore agents (one per 2–3 categories) to READ each grep hit and
confirm or kill it — the grep is the net, not the verdict. Judgment-heavy
categories (C — incl. the GL-0019 axis-agnosticism, GL-0020 user-API-shape-vs-rclc/
rclcpp/rclrs/ament, and GL-0021 rmw.h-vtable-mirror conformance reads — plus H,
J, GL-0039, and the GL-0029–GL-0034 test-system sweep — coverage-matrix cross-read,
matrix-derivation, output-marker/isolation discipline, launch convention +
micro-test budget) get one reader each over their
named surfaces; the API-shape items compare against the upstream ROS
convention, so brief the reader to name the standard counterpart for every
flagged divergence.

**gates** — category K (GL-0057), by mutation, as
`docs/roadmap/archived/phase-472-gate-reach-sweep.md` ran it: per gate, plant
the defect it names in a scratch tree (its own worktree when agents run in
parallel, so mutations cannot collide), run it the way its lane does, restore,
and refuse to continue unless `git status` is back at baseline. rc≠0 → CLEAN;
rc=0 → run a control before calling it a HOLE. Report a table per gate
(gate · mutation · rc · control rc · verdict) like the 2026-10-07 log.

**deep** — orchestrate with the Workflow tool. Economy principles: the MAIN
loop runs every detection grep first and hands each agent a pre-scoped brief
(hit list + exact paths — agents read and judge, never locate); categories
bundle by SURFACE so each file is read once; verification is tiered, single-
refuter (no vote panels). Finder lanes, models, and efforts:

| lane | categories | surface | model | effort |
| --- | --- | --- | --- | --- |
| cmake | A, GL-0018, GL-0022 (CMake half), GL-0044 (CMake half) | `cmake/`, board/platform tomls, package `CMakeLists.txt` | sonnet | medium |
| core-code | GL-0007, GL-0009, GL-0011, GL-0012, GL-0013, GL-0014, GL-0019, GL-0052, GL-0054 | `packages/core` (pre-filtered) | sonnet | medium |
| build-isolation | GL-0043–GL-0045, GL-0022 | every `Cargo.toml`/`build.rs`/`CMakeLists.txt` hit from the GL-0044, GL-0045 and GL-0022 nets, example READMEs | sonnet | medium |
| API-shape | GL-0015, GL-0016, GL-0020, GL-0021, D | C/C++/Rust public API + vtable vs rclc/rclcpp/rclrs/rmw.h/ament | inherit | high |
| testing | GL-0025–GL-0034 | `packages/testing`, `fixtures.toml`, `.config/nextest.toml`, coverage matrix | sonnet | medium |
| docs/UX | F, H | book, justfile, activate | haiku | low |
| examples | J, GL-0050, GL-0051 | `examples/` sample | sonnet | medium |

GL-0044 (colcon-style self-containment) and GL-0022 (language-neutral feature
selection) are maintainer priorities: run them on EVERY audit, whatever the
category filter, and record their grep baselines in the findings log so the
counts trend. In `quick` mode they get a reader of their own.

Rules: never pay the flagship for locating, only for judging (API-shape is
the one comparison-against-external-convention task — it gets inherit+high);
haiku only where a wrong answer is cheap to catch on read (doc drift);
effort=low for mechanical confirmation lanes.

Each finder returns structured findings
(`category, file, line, severity, summary, fix_sketch, confidence`).
Verify stage, pipelined per finding (no barrier), ONE refuter each:
P1 → always refute (model inherit, effort low); P2 → refute only when the
finder's confidence is low or the fix sketch is expensive (sonnet, low);
P3 → report-only, unverified. A refuted finding is dropped with its
refutation noted in the report.

Both depths: every reported finding needs `file:line`, severity (P1–P3 per
the README's severity scale), a one-line statement, and a fix sketch.

### 3. Classify against baseline

Match candidates to the previous findings log + the issue tracker:

- **new** — not in baseline, not tracked.
- **carried-over** — in baseline (or an open issue), still present.
- **resolved-since-last** — in baseline, no longer reproducible.

### 4. Report

Write `docs/development/audit-findings-<YYYY-MM-DD>.md`:

- Header: date, depth, categories run, baseline file, and a line
  `Baseline commit: <sha>` naming the commit THIS run audited (the next run's
  `--since`).
- The `audit-nets.py` table (totals and changed counts), so counts trend.
- Which rotating judgement item ran (GL-0020 / GL-0056 / GL-0049 / GL-0051), which scope the chain
  probe took, and which gates K mutated.
- Findings ranked P1 → P3, each tagged new/carried-over, formatted per the
  README (`guideline · file:line · severity · one-line · fix sketch`).
- A `Resolved since last run` section.
- A short `Coverage` note naming anything skipped (category filter, greps
  that could not run) — no silent truncation.

### 5. File issues

For each confirmed **P1/P2** finding that is not already tracked: reserve the
id with `just issue-new <slug>` — never by reading the highest number, which
races parallel sessions (seven collisions) — then fill in the file it creates
(frontmatter per `docs/issues/README.md`) and link the finding. Do NOT edit an
issue index: `docs/issues/open.md` is a generated, gitignored artifact (issue
0884). **P3 findings stay in the findings doc** — do not file.

### 6. Land

- `just format` on touched files if any code was changed (normally none —
  the audit only writes docs).
- Commit the findings doc + any new issues on the audit branch with a
  `docs(audit): ...` message, staging explicit paths (never `git add -A`).
- `main` takes no direct pushes (ruleset + merge queue). Push the branch and
  open a PR only when the operator asks; then `just ci gate` first, `gh pr
  merge --auto --rebase`, and confirm `autoMergeRequest` is set.

## Token budget

Reading is the cost; locating and counting are free. So:

- Never hand an agent a whole net, a directory to "scan", or a file it must
  locate. Brief it with the changed-file hit list and exact paths.
- `quick`: at most one reader per two or three categories, and GL-0044 + GL-0022 get
  their own reader; nothing else spawns.
- Carried-over items are copied from the baseline, not re-verified.
- If a net's changed-hit list is still too long to read (over ~40 lines),
  read a sample, say so in Coverage, and recommend a targeted
  `/audit deep <item>`. Do not silently truncate.

## Guardrails

- Never fix findings in the same run — report and file only (the operator
  schedules fixes). Exception: none.
- Respect CLAUDE.md pitfalls when reading (e.g. vendored `third-party/`,
  `*/generated/` are out of audit scope except for the GL-0017 boundary check).
  Count what the tree holds with `git ls-files` / `git grep`, never a `find`
  from the checkout root (issue 1565).
- The guidelines are themselves audited (GL-0047): a guideline citing a path,
  phase or gate that no longer exists is a P3 finding — report it in the
  findings doc rather than silently skipping it.
- Deep mode is token-heavy; do not auto-escalate quick → deep. If quick
  produces a suspicious-but-unconfirmable finding, note it in the report and
  recommend a targeted deep run (`/audit deep <category>`).
