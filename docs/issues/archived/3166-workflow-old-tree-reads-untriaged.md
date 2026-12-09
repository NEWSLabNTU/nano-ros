---
id: 3166
title: "check-history-object-reads holds workflows to the fetch rule only: four workflow git reads were never triaged against issue 2442's old-tree rule, and one is a shell-reader false positive"
status: resolved
resolved: 2026-12-10
resolved_in: "the shell reader ends a git invocation at an unquoted `;`, `&`, `|` or `)` whatever the spacing; the three justified workflow reads are EXEMPT rows with their reasons; workflows are held to the whole old-tree rule"
type: tech-debt
severity: low
area: [ci, tooling]
related: [issue-2442, issue-3158]
found: 2026-12-09
---

## Seen

Issue 3158's fix (PR #5727) extended `check-history-object-reads` to read
`.github/workflows/*.yml`, for its new rule: a filtered `fetch --unshallow`
goes through `nros_fetch_base_history`. Under issue 2442's full rule (a git
read of an OLD tree or blob goes through the bounded helper), the workflows
raise four findings:

| site | read | in context |
| --- | --- | --- |
| `publish.yml:616` | `git diff --cached --quiet; then` | **false positive.** The shell reader does not stop at `;`, so it takes `then` as a revision. An index diff reads nothing old. |
| `release-nightly.yml:154` | `git show "$SHA:<core>/codegen_version.range"` | likely safe. The step before it (line 128) runs `git fetch --depth=1 origin "$SHA"`, so `$SHA`'s whole tree is local. That is a shallow fetch, not a partial one. |
| `release-nightly.yml:159` | `git show "$SHA:<core>/codegen_version.rs"` | same as line 154 |
| `release-nros.yml:560` | `git log -1 --format=%cs -- nros-sdk-index.toml` | likely safe. The job's checkout is depth 1 (shallow, not partial), so nothing is fetched lazily. The line's own comment covers the shallow answer by falling back to HEAD's date. |

So none of the four is known to stall. The defect is in the gate:

- its shell reader takes a word after `;` as an operand;
- workflows are not held to the old-tree rule at all.

The second is why #5727 holds workflows to the fetch rule only.

## What closes this

1. **Parser.** The shell reader ends a git invocation at `;`, `&&`, `||`, `|`
   and `)` that are not quoted. The self-test gains
   `if git diff --cached --quiet; then` as a case that is NOT flagged.
2. **Triage.** Each remaining site becomes an `EXEMPT` row with its reason (or
   moves to the helper), and the reason is re-checked against the job's
   real checkout. A `fetch-depth`, a `filter:` or a later `fetch --filter`
   in the same job changes the answer.
3. **Rule.** `classify_for`'s workflow carve-out goes, so workflows are held to
   the whole rule like scripts and recipes.

## Resolution (2026-12-10)

1. **Parser.** `_sh_command` cuts the invocation at the first `;`, `&`, `|`
   or `)` that is not quoted and not inside a `$(...)` among the arguments.
   The old `re.split` wanted whitespace on both sides of the operator, so
   `git diff --cached --quiet; then` read `then` as a revision. New
   self-test cases: `; then`, `&&` with no spaces, a read before a bare
   `;` (still flagged), a quoted `;` in `--format`, and a `$(...)`
   argument (still flagged). 42 cases.
2. **Triage.** Re-checked each site against its job's real checkout:
   - `release-nightly.yml` `show` (lines 154 and 159): the publish job's
     checkout has no `filter:`, and its own step fetches `$SHA` with
     `--depth=1` and no `--filter`. `$SHA`'s whole tree is local, so this
     is an `EXEMPT` row.
   - `release-nros.yml` `log` (line 560): the build job's checkout is
     depth 1 with no `filter:`, and no later fetch in the job. That is
     shallow, not partial, so the walk reads only local objects. This
     holds on the self-hosted arm64 row too: with no filter, no promisor
     remote exists to fetch from lazily. `EXEMPT` row.
   - `publish.yml:616` was the parser's false positive and is gone with
     item 1.
3. **Rule.** `classify_for`'s workflow carve-out is removed, so workflows are
   held to the whole rule.

Negative control: both versions of the gate ran over every tracked file,
with `EXEMPT` ignored. They differ only in `publish.yml:616` (the false
positive). No real read stopped being flagged.
