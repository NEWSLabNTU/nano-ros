---
rfc: 0147
title: "Guidelines: one rule per file, a fourth numbered series, gated both ways"
status: Accepted
area: process
since: 2026-12
last-reviewed: 2026-12
implements-tracked-by: [phase-594]
supersedes: []
superseded-by: null
---

# RFC-0147 — Guidelines: one rule per file, a fourth numbered series, gated both ways

**Status:** Accepted.

- **First ruling (user, 2026-12-01, through the manager):** the form, the
  scope and the gating. That is a fourth numbered series of one rule per
  file, covering everything rule-shaped in the audit checklist, AGENTS.md and
  CLAUDE.md, gated in both directions.
- **W0 approved the same day,** with two open questions ruled:
  - process rules get a new category L;
  - legacy ids are dropped once migration ends (D10).
- **Question 2 settled in W7:** the restatement thresholds were measured on the
  converted corpus and set there.

## Summary

The project's rules live in four places that restate each other:
`docs/development/codebase-audit-checklist.md` (54 items, with rules, `git
grep` nets and audit method mixed together), CLAUDE.md's Practices and
Pitfall index (about 1,400 lines), AGENTS.md's Practices & Pitfalls, and the
RFCs and issues that taught them. They drift: a rule is fixed in one copy and
not the others, and a reader can't tell which copy is current.

This RFC adds `docs/guidelines/NNNN-slug.md`, a numbered series beside RFCs,
phases and issues. Each file holds one rule:

- the rule itself;
- why it exists;
- the RFC it comes from;
- the gate that enforces it, or `convention`;
- its audit net;
- the incidents that taught it.

The audit checklist becomes an index generated from those files. CLAUDE.md
and AGENTS.md keep one line per rule, pointing at its file. Gates check both
directions: a gate names the rule it enforces, a rule names its gate, and the
same rule text restated outside its file is refused.

## Motivation / problem

- **Restatement drifts.** The checklist's B5 freestanding-include spelling,
  CLAUDE.md's version and the RFC's are three copies of one rule. Any edit
  that touches only one of them makes the others wrong. Issue 0833 was this
  class: two hand-written copies of one list, where the checker was the copy
  that lost.
- **Rules are mixed with other content.** The checklist interleaves rules,
  detection nets and the method of running an audit. CLAUDE.md interleaves
  rules with measurements, history and command reference. A reader looking
  for "what must I do" has to read all of it. CLAUDE.md is 1,496 lines and is
  loaded into every session.
- **Enforcement is invisible from the rule.** Some rules say "Gated: `just
  check X`" and most don't. Nothing checks that the named gate exists. From a
  gate, nothing says which rule it enforces, so a gate whose rule was retired
  survives with no purpose, and a rule whose gate was deleted still reads as
  enforced.
- **Nets have one reader but a fragile home.** `scripts/audit-nets.py` reads
  nets as backticked lines under checklist items. That works, but a net sits
  in prose, so moving a paragraph can rebind it to the wrong item.

## Design

### D1 — The series

- **Path:** one rule per file, `docs/guidelines/NNNN-slug.md`, numbered from
  `0001`. Prose cites one as `GL-0012`.
- **Retiring:** a retired rule moves to `docs/guidelines/archived/`, keeping
  its number. Numbers are never reused.
- **Reservation:** a new `guideline-new <slug>` recipe reserves the next number
  atomically on origin, as `refs/guideline-ids/NNNN`. It is
  `scripts/reserve-guideline-id.sh` over the shared `scripts/lib/reserve-ref.sh`,
  exactly as `just rfc-new` does (and `just phase-new` did, until phase docs
  were frozen). With no reservation there
  is no number, and there is no local fallback.
- **Index:** `docs/guidelines/README.md` explains the series and holds the
  audit method (D4). It is authored.

### D2 — One file

```markdown
---
guideline: 0012
title: "A test never passes because something it needs is absent"
category: E               # audit category, A–K or L (D5)
legacy: [E11]             # checklist ids it replaces; during migration only (D10)
status: active            # active | retired
source: [rfc-0061]        # RFCs it comes from; [] when none
gate: [preconditions-provisioned, no-vacuous-tests]   # check recipe names
#  or: gate: convention   # no gate enforces it; the audit reads for it
nets:                     # audit detection nets; [] when none
  - "git grep -nE 'Command::new\\(\"(cargo|cmake|west)\"' -- packages/testing"
incidents: [1758, "#5208"]   # issues that taught it: a pre-migration id, or a GitHub "#N"
since: 2026-12
---

# GL-0012 — A test never passes because something it needs is absent

## Rule

One paragraph, the rule as a reader must follow it. This paragraph is what
D7 fingerprints.

## Why

What goes wrong without it, in a few sentences.

## How to apply

Optional. Where the rule needs judgement: what counts, what doesn't, and the
sanctioned exceptions.

## Incidents

- 1758: one line on what happened.
```

Rules for the file:

- **One rule.** If a file needs two `## Rule` paragraphs, it is two files.
- **The rule is short.** 100 words at most for `## Rule` (the schema refuses
  more). Detail goes in `## How to apply`.
- **Gate is required.** `gate` is either a non-empty list or the literal
  `convention`. An empty list is refused, because it can't be told apart from
  "forgot". An entry is a `just check` recipe name, or `test:<path>` for a
  rule enforced by a test target (the file must exist).
- **Nets are runnable.** Each starts with `git grep ` (audit-nets runs only
  those, as today) and must run (D6).
- **No measurements as rules.** Counts and dates ("113 lines on 2026-10-24")
  belong in a findings log, not in the rule. A net's baseline count may
  appear in `## How to apply`, dated.

### D3 — What is rule-shaped (the scope)

A **rule** says what to do or not do, in a way a later change could break.
"Run `just ci gate` before every push", "never `sudo`" and "every `unsafe`
block has a `// SAFETY:` comment" are rules.

These are **not** rules, so they stay where they are or go to their
reference home:

- a fact about where something lives;
- a command reference;
- a measurement;
- a history note.

"The router is ROS's `rmw_zenohd`" is a fact. "Never spell the router's
install path; tell the user `ros2 run rmw_zenoh_cpp rmw_zenohd`" is the rule
inside that fact.

Each slice classifies every bullet of its source as one of:

- **rule:** becomes or joins a guideline;
- **reference:** stays, or moves to a reference doc;
- **stale:** deleted, with the reason given in the commit.

The classification is written into the slice's PR body, so a reviewer can
contest any line.

When two sources state one rule, they merge into one guideline. When they
**disagree**, the slice does not pick: it lists the conflict for a user
ruling and leaves both texts in place until then.

### D4 — The checklist becomes a generated index

`docs/development/codebase-audit-checklist.md` keeps its path, because
`/audit`, ARCHITECTURE.md and others link to it. It becomes **generated** by
`scripts/gen-guideline-index.py` from the guideline files:

- One section per category A–L, each a table. Columns: id, legacy id, title,
  gate (or `convention`), net count.
- A banner names the generator and says not to edit the file.
- The `guideline-index` check refuses a stale copy, the way
  `check-issue-index` does.

The checklist's **method** text moves to `docs/guidelines/README.md`
§ "Auditing", once, authored. That covers how to run an audit, "running it
cheaply", the severity scale, category K's mutation method and the findings
log. The `/audit` skill reads that section plus the generated index. The
skill says not to restate the checklist's content, and it keeps saying so.

During migration, the index shows each guideline's legacy id (`G2`, `C8`),
and audit-nets' `--only` accepts either spelling. Both go away when D10's
last step lands.

### D5 — Categories

A–K are the audit's existing categories. CLAUDE.md's Practices hold rules
about how work is done: CI tiers, pushing, multi-session safety, reporting
measured against reasoned. Those don't fit A–K. They get a new category,
**L — Process: sessions, git and CI** (ruled 2026-12-01).

### D6 — Nets have one source

`scripts/audit-nets.py` reads `nets:` from the guideline frontmatter instead
of scraping the checklist. Its self-test and `--check` mode keep their
meaning: every net parses and runs, and a net with a typo is red, not "0
hits". The index carries no net text, only a count, so there is one copy.

### D7 — The gates, both directions

Four checks, each with a `--self-test` that plants the defect it names
(`check-gate-selftests` already requires that). Each of the new checks names
its own guideline: GL-0001, "a gate names the rule it enforces", is the
first file written.

1. **`guideline-schema`.**
   - Every file parses against D2, and its number matches its file name.
   - Numbers are unique, including `archived/`.
   - Every `gate` name is a check recipe that exists.
   - Every net runs.
   - Every `source` RFC exists.
   - Every `incidents` entry is a pre-migration id whose file exists, open or
     archived, or a quoted GitHub issue `"#N"` (RFC-0149 D3; the gate is
     buildless, so a GitHub number is checked for shape only).
2. **`guideline-gate-links`, the gate-to-rule direction.**
   - Every check recipe carries an attribute
     `[metadata("guideline", "GL-0012[, GL-0031]")]`, or
     `[metadata("guideline", "none", "<reason>")]` for plumbing such as
     aggregators (`fast`, `all`). (Until 2026-12-19 this was a
     `# guideline:` comment line; GitHub #7182 moved it beside the recipe's
     other metadata, and the comment is refused.)
   - Each named guideline must list that recipe back in its `gate:`.
   - About 776 recipes exist today, so the recipes not yet linked sit in
     `config/guideline-gate-baseline.txt`. That baseline may only shrink, as
     `rfc-phase-tracking`'s does.
3. **`guideline-index`.** The generated checklist matches a fresh generation.
4. **`guideline-restated`, against restatement.**
   - Each active guideline's `## Rule` paragraph is normalized: lower case,
     punctuation, markup and code spans stripped. It is then cut into 6-word
     shingles.
   - A paragraph elsewhere in the scanned set is a restatement when it shares
     at least 3 shingles, or 40% of a short rule's shingles, and it neither
     links the guideline's file nor names its `GL-` id.
   - Scanned set: CLAUDE.md, AGENTS.md, `docs/**` (except `docs/guidelines/`,
     `archived/` trees and issues), `book-internals/**`, and
     `.claude/skills/**`.
   - The self-test plants a copied rule and a lightly reworded one, and
     requires both to be refused. It also requires that a paragraph which
     only links the guideline passes.
   - Text that already existed when the check landed goes into
     `config/guideline-restated-baseline.txt`. That baseline may only shrink.
   - Thresholds were tuned on the converted corpus (question 2, set in W7).

All four run in `just check fast`, so every pull request runs them. They are
gate scripts, so the PR that adds them takes a full gate.

### D8 — Pointers in CLAUDE.md and AGENTS.md

A rule's line becomes one pointer:

```markdown
- [GL-0012](docs/guidelines/0012-test-never-passes-on-absence.md) a test never passes because something it needs is absent
```

The headings stay, so a session still reads the rules by area. The text
under them is pointers, plus whatever D3 classified as reference. CLAUDE.md
is edited only with the user's approval: each CLAUDE.md slice is prepared as
an exact diff and goes to the user through the manager.

### D10 — Legacy ids are retired

The checklist's item ids (`A2` … `K4`) last only as long as the migration,
as ruled on 2026-12-01.

1. **Each slice rewrites the references it converts.** When an item becomes
   `GL-NNNN`, every reference to it in the tree moves to `GL-NNNN` in the
   same slice. That includes issues, phase docs, RFCs, the `/audit` skill,
   CLAUDE.md and AGENTS.md. CLAUDE.md's hunk is part of that slice's diff for
   the user.
2. **Findings logs are records, not edited.** The audit-findings logs under
   `docs/development/` and the archived phase findings are left as written.
   Each gets one mapping table, appended once (legacy id → `GL-NNNN`), rather
   than per-reference edits. Commit messages can't be rewritten; the tables
   are how an old message's id resolves.
3. **Then the field goes.** Once the last slice lands, `legacy:` is removed
   from every guideline, along with the index column and audit-nets'
   legacy-id spelling of `--only`.
4. **A gate keeps them gone.** `guideline-legacy-ids` refuses a bare legacy
   id in the tree. It matches the checklist spellings only: a bolded `**G2`,
   and `item G2`, `checklist G2` or `audit G2`, in any case. Two places are
   exempt: the findings logs carrying the mapping table, and
   `docs/guidelines/archived/`. The self-test plants each spelling, plus a
   chip name such as `B5` with no audit context, which must pass.

### D9 — Measuring each slice

Each slice reports, in its PR body:

- the lines of each source before and after (`wc -l`);
- the number of guidelines created and of guidelines joined;
- the lines in the new guideline files.

The target is that the restating sources go down. The repository as a whole
may not, because a guideline is longer than a one-line pointer. The PR states
both numbers, so nobody reads a moved line as a deleted one.

## Alternatives considered

- **One big `GUIDELINES.md`.** It is shorter to write, but a single file
  can't carry per-rule frontmatter that gates read. Its sections would drift
  the way the checklist's did.
- **Keep the checklist as the source, and add frontmatter-like markup to its
  items.** Nets already live there. But the checklist would then still mix
  method, rules and nets, and CLAUDE.md's rules have no checklist item to
  attach to.
- **Put the rule in the RFC it comes from.** RFCs are design records edited
  in place, and many rules (process, sessions, CI) have no RFC. A rule would
  also inherit its RFC's status, while one rule can outlive its RFC's
  retirement.
- **Exact-match restatement detection.** It is trivial to defeat, since one
  changed word passes. Shingles catch light rewording and still let a
  paragraph that merely mentions the topic through.

## Open questions

1. **Category L.** Ruled 2026-12-01: yes, a new category L (D5).
2. **Restatement thresholds.** Set in W7 (2026-12-02), as the user ruled. The
   numbers are 6-word shingles with code spans stripped, and a hit at 3 shared
   or 40% of a short rule. On the converted corpus they found 5 paragraphs,
   all real restatements, and 0 false positives.
   - The starting point (8-word shingles, code kept) found 4: 2 real, and 2
     false positives that matched only code and path spellings.
   - One step looser (2 shared or 30%) adds a false positive: a quoted doc
     title.
3. **Legacy ids.** Ruled 2026-12-01: dropped after the migration. References
   are rewritten per slice, findings logs get one mapping table, and a gate
   refuses a bare legacy id afterwards (D10).

## Changelog

- 2026-12-19 — a recipe's guideline link is a `[metadata("guideline", …)]`
  attribute instead of a `# guideline:` comment line, beside the recipe's
  other metadata (GitHub #7182). Same rule, same gate.
- 2026-12 — created (phase-594 W0). Form, scope and gating as ruled by the
  user on 2026-12-01.
- 2026-12 — W0 approved, so the status is now Accepted. Questions 1 and 3
  were ruled: category L, and legacy ids retired (new D10). Question 2 is
  left to W7.
