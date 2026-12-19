# nano-ros guidelines

The project's rules, one per file: `NNNN-slug.md`, cited as `GL-NNNN`.
This is the fourth numbered series, beside RFCs (design), phases (work) and
issues (defects). The design is [RFC-0147](../design/0147-guidelines-series.md).

The [audit checklist](../development/codebase-audit-checklist.md) is the
index of these files, grouped by category. It is generated: change a
guideline and run `python3 scripts/guidelines.py --gen-index`.

## Writing one

1. Reserve a number with `just guideline-new <slug>`. It is claimed on
   origin atomically, as issue and RFC numbers are.
2. Write `docs/guidelines/NNNN-<slug>.md`:

   ```markdown
   ---
   guideline: 12
   title: "A test never passes because something it needs is absent"
   category: E            # A–K audit categories, L process
   legacy: [E11]          # checklist ids it replaces; during migration only
   status: active         # active | retired (retired lives in archived/)
   source: [rfc-0061]     # RFCs it comes from; [] when none
   gate: [no-vacuous-tests]   # `just check` names, or `test:<path>`; or: convention
   nets:                  # audit detection nets, each one `git grep ...`; [] when none
     - "git grep -n '...' -- packages/testing"
   incidents: [1758, "#5208"]   # issues that taught it: a pre-migration id, or a GitHub "#N" (quoted: a bare # is a YAML comment)
   since: 2026-12
   ---

   # GL-0012 — A test never passes because something it needs is absent

   ## Rule

   One paragraph, 100 words at most: what to do or not do.

   ## Why

   What goes wrong without it.

   ## How to apply

   Optional: judgement, sanctioned exceptions, method.

   ## Incidents

   Optional: one line per incident.
   ```

3. Regenerate the index (`python3 scripts/guidelines.py --gen-index`).

One rule per file: if it needs two `## Rule` paragraphs, it is two files. A
measurement or a date is not a rule; it goes in a findings log, or dated in
`## How to apply`. A gate that enforces the rule names it back with a
`[metadata("guideline", "GL-NNNN")]` attribute on its recipe (GL-0001). Name
several as `[metadata("guideline", "GL-0012, GL-0031")]`. A recipe that
enforces no rule, such as a lane verb that runs other gates, says
`[metadata("guideline", "none", "<reason>")]`.

Gates:

- `guideline-schema`: every file against this schema.
- `guideline-index`: the checklist is current.
- `guideline-gate-links`: both directions agree. Every recipe a `gate:` lists
  names that guideline back, and every guideline a recipe names lists it.
  The recipes not yet linked sit in `config/guideline-gate-baseline.txt`,
  which may only shrink. After linking one, run
  `python3 scripts/guidelines.py --update-gate-baseline`.
- `guideline-restated`: no other document restates a rule without linking
  its guideline or naming its `GL-` id (GL-0053). Copy the link, not the
  sentence. `--report-restated` lists every hit.

## Auditing

A periodic sweep of the tree for tech debt, antipatterns and developer/user
UX issues, against these guidelines. Re-run it each cycle and diff against
the last findings. The `/audit` skill automates it.

### Depths

- **Quick triage:** grep-led, with a handful of parallel readers. It produces
  a flat findings list (guideline → `file:line` → one line), which is good
  for a fast "what regressed".
- **Deep audit:** one agent per category, each finding with `file:line`,
  severity and a fix sketch. Then an adversarial verify pass drops false
  positives, and a ranked report follows. Best run as a fan-out workflow.
- **Gate-reach audit:** category K alone, by mutation. Plant the defect a
  gate names, and require it to go red. This is the method of
  [phase-472](../roadmap/archived/phase-472-gate-reach-sweep.md) and of the
  2026-09-28, 2026-10-01 and 2026-10-07 findings logs. Re-run it whenever a
  class fix lands.

**A gate beats a grep.** Where a guideline names a gate, the class is
enforced. Do not re-run its nets and re-judge their hits. Ask the K question
of the gate instead: can it fail on the case it names, and does a lane run
it? A net is for the classes no gate covers yet.

### Running it cheaply

Reading is what costs; locating and counting are free. A machine does those,
and a reader sees only what changed. In order:

1. **Baseline.** Every findings log records the commit it audited
   (`Baseline commit: <sha>` in its header). The next run diffs against it.
2. **Gates first.** `just check fast` (and, when it is fresh, the last
   nightly) answers every enforced class for no reading at all. Read only its
   reds and its NOT VERIFIED lines.
3. **Nets by script.** `python3 scripts/audit-nets.py --since <sha>` runs
   every guideline's nets and prints each net's total. It lists only the hits
   in files changed since the baseline, so a reader gets that list, never the
   whole net. Counts that moved without a changed file are reported, not
   read.
4. **Scope by diff.** A guideline whose surface no changed file touches is
   carried over from the baseline with its count, unread. `full` is the only
   depth that reads everything, and it is run on request.
5. **Rotate the judgement items.** GL-0020, GL-0056, GL-0049 and GL-0051 are
   reads with no net. Run one per audit, in that order, and record which ran.
   GL-0044 and GL-0022 are the exception: they run every time (maintainer
   priority).
6. **K by change.** Mutate only the gates whose script or population changed
   since the last gate-reach run, plus new gates. The whole set is a `gates`
   run, on request.
7. **Chain probe.** Pick one scope per audit, rotating (`native`, then each
   platform). Run `just setup <scope> && just build <scope> && just test
   <scope>` in a fresh worktree, in the background. It costs machine time,
   not tokens: read only the step that failed (GL-0036, GL-0040).

Each finding is `guideline · file:line · severity · one line · fix sketch`.
File new durable items into the right series (issue, RFC, phase, or a new
guideline) and link them back. **A net is a starting point, not proof.**
Every hit needs a human or agent read to confirm it is real: the grep is the
net, not the verdict.

### Severity

- **P1:** a correctness or safety risk, or a design violation that will bite
  (silent wrong behaviour, broken single source of truth, unsound `unsafe`).
- **P2:** real debt that raises the cost of change or the risk of drift
  (duplication, fragile coupling, packages that are not self-contained).
- **P3:** hygiene and polish (naming, dead code, stale docs).

### Gate reach (category K)

A gate is a claim that a class cannot recur. Audit the claim by mutation:

1. Plant the defect the gate names in a scratch tree.
2. Run the gate the way its lane does.
3. Restore the tree, and refuse to continue unless it is back at baseline.

rc≠0 is CLEAN. rc=0 needs a control first (the same defect where the gate
demonstrably reads), and only then is it a HOLE. The rule this tests is
GL-0057.

### Findings log

Record each run as `docs/development/audit-findings-<YYYY-MM-DD>.md`, or
fold it into the relevant issue, so successive audits diff cleanly. Link
confirmed items to their filed issue, RFC, phase or guideline.
