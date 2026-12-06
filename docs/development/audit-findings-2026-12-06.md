# Audit findings — 2026-12-06 — quick, category H (docs / DX)

- **Depth:** quick. **Categories:** H (GL-0047, GL-0048, GL-0049).
- **Tree:** `origin/main` at `67b39a287d`, with the in-tree CLI built from it.
- **Baseline:** [2026-10-07](audit-findings-2026-10-07.md). That run was a
  gate-reach re-audit and had no H findings, so everything below is new.

## Method

- **GL-0049, the book matches the CLI.** A scratch script (not committed)
  took every `nros <verb> [<sub>…] --flag` in `book/src/**/*.md`, except the
  generated `reference/cli.md`. It checked each verb path against
  `nros help --all` and `nros <path> --help`, and each `--flag` against that
  help text. It produced 31 hits; all 31 were read and are false positives:
  - `nros router` and `nros px4` are real verbs that are not listed in
    `help --all`;
  - "nros executor", "nros heap", "nros built" and similar are prose, not
    commands;
  - `nros build -- --release` passes the flag through to cargo;
  - `nros migrate` and `nros sync` (now `nros configure`) appear in release
    notes, which describe their own release.

  The book's language tabs were also counted: every starter board page has
  Rust, C and C++ tabs.
- **GL-0048, cross-links resolve.** `check-markdown-links` passes on main.
  As a gap in what that gate reads, backticked repo paths in contributor docs
  were also checked for existence (finding 1).
- **GL-0047, contributor docs describe the project as it is.**
  - Backticked repo paths in `AGENTS.md`, `CLAUDE.md`, `docs/guidelines/` and
    `docs/development/` were checked against `git ls-files`.
  - Those docs, the book and `book-internals` were grepped for retired
    spellings: `lane=native`, `NROS_TEST_SCOPE`, the `--locked` shim,
    `nros-managed-env`, `check-board-projections`, `third-party/zenoh/zenoh`,
    `build/zenohd`.
- **The book's writing rules** (`book-internals/src/orientation/writing-the-book.md`):
  - text tools in reader steps;
  - heredocs: none found;
  - `--expect` outside the deploy how-to and the reference: none outside
    pages the rule allows.

## Findings

| # | Guideline | File:line | Severity | Finding | Fix sketch | Status |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | GL-0047 | `AGENTS.md:167`, `:270`, `:272` | P2 | Describes the retired `native` lane word, a committed `config/system_model.yaml`, and the retired `--locked` cargo shim. It also names the phase-329 doc at its pre-archive path. | Rewrite the three passages to match CLAUDE.md | new, [issue 3142](../issues/archived/3142-agents-md-retired-lane-model-shim.md) |
| 2 | GL-0049 | `book/src/extending/custom-rmw.md:243`, `guide/platforms/zephyr-west-app.md:513`, `:591`, `starters/nucleo-f767zi.md:159` | P2 | How-to and starter steps edit with `sed -i` or read with `grep`, which the book's writing rules forbid | Diff blocks and file excerpts; rerun the probes | new, [issue 3143](../issues/archived/3143-book-breaks-readability-rules.md) |
| 3 | GL-0049 | `book/src/guide/deploy/troubleshoot.md:61` | P3 | `grep` in a diagnostic step, without saying why, as the rule asks | Covered by issue 3143 | new |
| 4 | GL-0047 | `docs/development/build-ux-audit.md:8`, `:52`, `:53`, `:105`, `:138` | P3 | A dated audit names paths that have since moved: phase docs now archived, `examples/native/…`, the dormant esp32 example | Report only: a dated record | new |
| 5 | GL-0047 | `docs/development/multi-agent-ci-workflow.md:356`, `:796` | P3 | A 2026-08-28 draft says `just ci` runs `NROS_TEST_SCOPE=linux`, which issue 1900 retired | Report only: the doc says it is a draft | new |
| 6 | GL-0048 (reach) | `check-markdown-links` | P3 | It reads `[text](path)` links only, so a backticked path to a moved or deleted file is invisible to it (finding 1's phase-329 path) | A contributor-doc path check, with placeholders and ignored paths allowed | new, [issue 3144](../issues/archived/3144-markdown-links-misses-backticked-paths.md) |

## Resolved since last run

None: the baseline had no H findings.

## Coverage

- Categories other than H were not run.
- The probe tracks were not run: a quick audit reads, it does not replay.
- The CLI check covers verbs and long flags, not positional arguments or
  value spellings.
- Prose claims about behaviour were checked only where a retired spelling
  could be grepped for; a full read of `AGENTS.md` and the book against the
  CLI is a deep run.
