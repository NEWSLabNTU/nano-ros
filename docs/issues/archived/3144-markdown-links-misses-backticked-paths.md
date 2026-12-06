---
id: 3144
title: "`check-markdown-links` reads only `[text](path)` links, so a backticked path to a moved or deleted file passes"
status: resolved
type: tech-debt
severity: low
area: [docs, tooling]
related: [3142, 0196, 1085]
found: 2026-12-06
resolved: 2026-12-06
---
## Seen

The 2026-12-06 `/audit quick H` run
([findings](../../development/audit-findings-2026-12-06.md), finding 6) found
`AGENTS.md:167` naming `docs/roadmap/phase-329-test-taxonomy-completion.md`
in backticks. That doc moved to `docs/roadmap/archived/` long ago, and
`check-markdown-links` passed throughout. Issue 3142 fixes the line.

The gate's rule is GL-0048: RFC, issue and phase references resolve. Its
reach is narrower. `scripts/check-markdown-links.py` matches
`[text](path)` links (`LINK`) and reference definitions (`REFDEF`), and
`strip_code()` removes code spans before matching. So a path written as
`` `docs/roadmap/phase-NNN-….md` `` is never checked. Contributor docs cite
paths that way often: `AGENTS.md`, `CLAUDE.md`, `docs/guidelines/` and
`docs/development/`.

This is issue 0196's shape: the gate's reach is narrower than the rule it
enforces.

## Measured

A scratch check over backticked repo-rooted paths in `AGENTS.md`,
`CLAUDE.md`, `docs/guidelines/*.md` and `docs/development/*.md` found 14
that are not in `git ls-files`:
- the phase-329 path above;
- `config/system_model.yaml` (issue 3142);
- `docs/issues/open.md`, which is gitignored by design, so correct;
- three `NNNN-slug` templates, which are correct;
- dated drafts in `docs/development/`.

So a check needs an allowance for templates and gitignored outputs.

## Fix sketch

Not decided. One option:
- the gate also resolves backticked paths that start with a tracked
  top-level directory (`docs/`, `scripts/`, `packages/`, …), in contributor
  docs only;
- it skips placeholders (`NNNN`, `<…>`, `*`) and paths the tree ignores
  (`git check-ignore`);
- dated records are baselined.

The book is out of scope: its paths are the reader's project, not this
tree.

## Resolution (2026-12-06)

`scripts/check-markdown-links.py` now has a second pass over inline code
spans in the same live documents. A span counts as a repo path when it is
one token, contains `/`, and starts with a tracked top-level directory. A
trailing `:LINE` is dropped. It resolves from the repo root, or from the
document's directory or any directory above it, so a package README's
`tests/x.rs` means its own `tests/`. The `archived/` sibling does not
count. Placeholders (`NNNN`, `<…>`, `*`, `{…}`, `…`) and gitignored paths
are skipped.

The first run found 659 unresolved paths, nearly all in dated records:
RFCs, phase docs, research notes, audit logs, the changelog. Rather than
an allowlist, `.config/backticked-path-baseline.txt` holds a per-file
count that may only fall: a file not listed is held to zero, and
`--write-path-baseline` refuses to raise any count. The moved paths in
current reference docs and package READMEs were retargeted first, which
left 614 in 188 files.

The self-test gained 13 cases, including the phase-329 shape and a
negative control for each skip rule. It runs on the normal path.
