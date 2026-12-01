# Phase 594 — Guidelines: the project's rules, one per file

**Status (2026-12-01). OPEN: W0 done; W1+W2, W3, W4 and W5 built (154 guidelines; the W4 and W5 CLAUDE.md blocks applied on the user's approval), and W6's and W7's gates, in review; W8 open.**
Implements [RFC-0147](../design/0147-guidelines-series.md). Lands after the
nros12 cut, unless 243 rules otherwise.

## Why

The project's rules are stated in four places, which drift apart:

- the audit checklist, 54 items, 551 lines;
- CLAUDE.md's Practices (about 555 lines) and Pitfall index (about 850 lines);
- AGENTS.md's Practices & Pitfalls (217 lines);
- the RFCs and issues the rules came from.

The user ruled (2026-12-01) that rules become a numbered series of one rule
per file, gated in both directions. The restated copies are then deleted,
leaving one-line pointers.

## Scope

- **In:**
  - every rule-shaped statement in the checklist, AGENTS.md "Practices &
    Pitfalls", and CLAUDE.md "Practices" and "Pitfall index";
  - the series tooling (reservation, schema, index generator);
  - the four gates of RFC-0147 D7;
  - audit-nets reading nets from guidelines;
  - the `/audit` skill reading guidelines through the index.
- **Out:**
  - the RFCs' own design text;
  - the book;
  - rules in other docs (`docs/development/*`, `book-internals/`), which
    the restatement check will report later;
  - changing any rule's substance. A conflict between two sources goes to
    the user, not into a guideline.
- **CLAUDE.md:** this phase never edits it directly. Each CLAUDE.md slice is
  an exact diff, sent to the manager for the user.

## Baseline (origin/main 7f97f7c754, 2026-12-01)

| Source | Lines | Rule-shaped entries (first count) |
| --- | ---: | ---: |
| `docs/development/codebase-audit-checklist.md` | 551 | 54 items, 23 nets |
| CLAUDE.md, whole | 1,496 | — |
| CLAUDE.md "Practices" (lines 89–643) | 555 | 41 top-level bullets |
| CLAUDE.md "Pitfall index" (lines 644–1493) | 850 | 72 top-level bullets |
| AGENTS.md, whole | 980 | — |
| AGENTS.md "Practices & Pitfalls" (lines 698–914) | 217 | 62 bullets |

## Work items

### W0 — RFC and plan

- **Status:** DONE (2026-12-01)
- RFC-0147 and this phase were approved by the manager. The user ruled
  question 1 (a new category L) and question 3 (legacy ids retired, D10).
  Question 2 is left to W7.
- **Acceptance:** met. RFC-0147 is Accepted; it becomes Stable once W7 sets
  the thresholds.

### W1 — Series tooling

- **Status:** OPEN (built 2026-12-01 with W2; in review, not merged)
- **Reservation:** a new `guideline-new` recipe plus `scripts/reserve-guideline-id.sh`
  over `scripts/lib/reserve-ref.sh`, with refs in `refs/guideline-ids/`.
- **Docs:** `docs/guidelines/README.md`, holding the series rules and the
  audit method moved from the checklist (D4).
- **Generator:** `scripts/gen-guideline-index.py`.
- **Nets:** `scripts/audit-nets.py` reads `nets:` from guideline frontmatter
  (D6). Its self-test keeps the negative control that a span not starting
  `git grep` is ignored.
- **Gates:** `guideline-schema` and `guideline-index` (D7.1, D7.3). Each has
  a `--self-test` that plants its defect, and both are on `just check fast`.
- **The first guideline, GL-0001:** "a gate names the rule it enforces, and a
  rule names its gate".
- **Lands with W2,** because the generator needs content to be the checklist.
- **Acceptance:**
  - each self-test goes red on its planted defect;
  - `audit-nets.py --check` runs the same nets as before. Compare the
    before/after net lists: same count, same commands;
  - a full gate on the 241 chain, since this adds gate scripts.

### W2 — Slice 1: the audit checklist

- **Status:** OPEN (built 2026-12-01; in review, not merged)
- **Measured:**
  - checklist 551 → 123 lines (now generated);
  - 57 guideline files, 1,795 lines, plus a 146-line README holding the moved
    method;
  - the 54 items became 56 guidelines: B5 and E9 each held two rules, and
    K1–K4 merged into GL-0057;
  - with GL-0001, the gate↔rule meta rule, that is 57 files;
  - longest `## Rule`, 45 words;
  - audit-nets runs the same 21 net commands as on main, compared as sets;
  - 80 legacy references rewritten across 57 files. 4 tokens were skipped
    because they are each doc's own item ids. The 10 findings logs were left
    as written (W8 maps them). One reference (`A1/A4` in a comment of
    `packages/api/nros-c/cmake/nros-rtos-helpers.cmake`) is deferred to W8:
    that file feeds the island-shaped Zephyr snapshot, whose check needs a
    self-hosted run, and runners are in a quiet window.
- Each of the 54 items is classified (rule, reference or stale, D3), and the
  rules become guidelines. Legacy ids are kept.
- The checklist is replaced by its generated index, and its method text
  moves to the README.
- The `/audit` skill reads the README method and the index.
- **Acceptance:**
  - `wc -l` of the checklist before and after, plus the lines of the new
    guideline files, are in the PR body;
  - every legacy id resolves through the index;
  - `audit-nets.py --since <last baseline>` gives the same totals as on
    main.

### W3 — Slice 2: AGENTS.md

- **Status:** OPEN (built 2026-12-01 on top of W1+W2; in review, not merged)
- **Ruled 2026-12-01 (user):** the tier rule names `just ci gate` plus the
  tier-by-diff rule (the `just ci l1` wording goes); numbers are reserved only
  through the `*-new` recipes (the "check origin's highest id" sentence goes;
  "never `git add` open.md" stays).
- **Measured:** "Practices & Pitfalls" 217 → 88 lines; AGENTS.md 980 → 851.
  62 bullets classified: 50 rules (13 pointers to W2 guidelines, 34 new
  guidelines GL-0058–GL-0091, 3 merged into those), 12 reference lines kept
  short, 1 stale bullet deleted. GL-0008 gained the `ffi-struct-mirrors` gate.
- Each bullet of "Practices & Pitfalls" is classified. A rule already
  converted in W2 becomes a pointer to that guideline, and a new rule becomes
  a new file. The restated text is deleted.
- **Acceptance:**
  - AGENTS.md line count down, measured;
  - conflicts with the checklist are listed for a ruling, not resolved
    silently.

### W4 — Slice 3: CLAUDE.md Practices

- **Status:** OPEN (built 2026-12-01; CLAUDE.md block applied 2026-12-02 on the user's approval; in review)
- **Ruled 2026-12-01 (manager, citing the maintainer's 2026-11-02 ruling):**
  GL-0062 states that an agent may push a vendored fork to its `.gitmodules`
  branch, fast-forward only. AGENTS.md's "does not push fork remotes" was stale
  and went in W3.
- **Built:** 26 new guidelines, GL-0092–GL-0117. GL-0025, GL-0080 and GL-0082
  gained How-to-apply text from CLAUDE.md.
- **CLAUDE.md (applied 2026-12-02, the user's ruling):** "Practices" 555 → 83
  lines; CLAUDE.md 1,496 → 1,024.
- Same as W3, but delivered as an exact diff to the manager, for the user.
  Guideline files and the AGENTS.md side land in a PR. The CLAUDE.md hunk
  lands only once approved.
- **Acceptance:** the diff, its line count, and the classification table go
  to the manager. The PR lands after approval.

### W5 — Slice 4: CLAUDE.md Pitfall index

- **Status:** OPEN (built 2026-12-01; CLAUDE.md block applied 2026-12-02 on the user's approval; in review)
- **Built:** 37 new guidelines, GL-0118–GL-0154. GL-0008, GL-0042, GL-0056,
  GL-0057, GL-0083 and GL-0116 gained How-to-apply text, and GL-0008, GL-0056,
  GL-0083 and GL-0116 gained the gates that already enforced them.
- **CLAUDE.md (applied 2026-12-02, the user's ruling):** "Pitfall index" 850 →
  99 lines; CLAUDE.md 1,024 → 273.
- As W4.
- **Acceptance:** as W4.

### Every slice (W2–W5): legacy references

- Each converted item's references in the tree are rewritten to its
  `GL-NNNN` in the same slice (D10.1). The findings logs are the exception:
  they stay as written.
- **Acceptance per slice:** for each converted item, a search for its
  legacy spelling outside the findings logs returns nothing, and the PR body
  lists the files rewritten.

### W6 — The gate-to-rule direction

- **Status:** OPEN (built 2026-12-01; in review)
- **Built:** `guideline-gate-links` in `scripts/guidelines.py`, with eight planted
  defects in its self-test. The 84 recipes the guidelines name carry their
  `# guideline:` line, and the 5 lane verbs say `none`. The baseline holds the
  693 recipes not yet linked, of 784.
- `guideline-gate-links` (D7.2), with `config/guideline-gate-baseline.txt`
  seeded with the recipes unlinked on the day it lands.
- Recipes the slices cover get their `# guideline:` line as each slice lands.
  The plumbing recipes get `none -- <reason>`.
- **Acceptance:**
  - the self-test refuses a guideline naming a missing recipe, a recipe
    naming a missing guideline, and a one-sided link;
  - the baseline can only shrink;
  - its size is reported per slice.

### W7 — Against restatement

- **Status:** OPEN (built 2026-12-02; in review)
- **Measured (2026-12-02):** 0 false positives at the chosen thresholds (6-word
  shingles, code spans stripped, 3 shared or 40%). All 5 hits were real
  restatements:
  - GL-0094 twice, in AGENTS.md and phase-489;
  - GL-0122 in AGENTS.md;
  - GL-0105 in a phase-555 data file;
  - GL-0055 in the 2026-07-28 findings log.

  Each now links its guideline, so the baseline is seeded empty. The
  RFC's starting point (8-word shingles, code kept) found 2 of those 5 plus
  2 false positives on code and path spellings. Looser thresholds (2 shared
  or 30%) add a false positive.
- **Built:** `guideline-restated` in `scripts/guidelines.py` (GL-0053), with
  six self-test cases:
  - refused: a copied rule, a lightly reworded rule, a stale baseline entry;
  - passed: a paragraph that links the guideline, one that names it, a
    baselined one.
- `guideline-restated` (D7.4) in report mode first: run on the converted
  corpus, record false positives, then set the thresholds (RFC-0147 open
  question 2). It becomes a refusal once the false-positive rate on the
  corpus is zero, with a shrinking baseline for what pre-existed.
- **Acceptance:**
  - the self-test refuses a copied rule and a lightly reworded one;
  - a paragraph that links the guideline passes;
  - the measured false-positive count is written here.

### W8 — Retire the legacy ids

- **Status:** OPEN (after W5)
- Includes the one reference W2 deferred: `A1/A4` in
  `packages/api/nros-c/cmake/nros-rtos-helpers.cmake`, rewritten together
  with an island-snapshot check outside a runner quiet window.
- Append one mapping table (legacy id → `GL-NNNN`) to each audit-findings
  log under `docs/development/` and to the archived phase findings (10 files
  on 2026-12-01).
- Remove `legacy:` from every guideline, along with the index column and
  audit-nets' legacy spelling of `--only`.
- Add the `guideline-legacy-ids` gate (D10.4) on `just check fast`.
- **Acceptance:**
  - the self-test refuses each checklist spelling and passes a chip-name
    `B5` with no audit context;
  - the tree is clean outside the exempt logs;
  - a full gate, since this adds a gate script.

## Acceptance (phase)

- Every rule-shaped entry of the three sources is a guideline, a pointer, a
  reference line or deleted, as each slice's table records.
- The checklist is generated, and audit-nets reads guidelines only.
- Both gate directions and the restatement check run on `just check fast`,
  with baselines that only shrink.
- CLAUDE.md, AGENTS.md and the checklist line counts are reported before and
  after.
- No legacy checklist id remains outside the mapped findings logs, and the
  legacy-id gate keeps it that way.
