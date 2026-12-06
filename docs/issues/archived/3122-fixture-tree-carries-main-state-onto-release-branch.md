---
id: 3122
title: "The persistent fixture tree carries main's generated and ignored files onto a release branch, and the branch's lanes go red on them"
status: resolved
type: bug
severity: high
area: [ci, release, testing]
related: [phase-590, issue-3129]
found: 2026-12-05
resolved: 2026-12-06
---
## What happened
Self-hosted fixture lanes build in one persistent checkout per runner,
`nros-fixture-tree` (`scripts/ci/fixture-tree.sh`). `sync` checks out the
job's commit and keeps every untracked and ignored file on purpose, so a warm
tree stays warm. The same tree serves `main` and a release branch. The
release branch's `run-matrix` on `release/nros12` went red twice on files
that `main`'s runs had left there:

1. **A generated page.** `main` generates `book/src/reference/configuration.md`
   (`scripts/gen-config-reference.py`), ignores it, and gives it a page-map row.
   `release/nros12` has none of those three. After `main`'s run, the file stayed
   in the tree, untracked on the branch, and `check-book-page-map` refused it in
   `fast::check::book-audience` on all three jobs: tier 1 on 118, tier 2 and the
   pairwise cover on 241. No cell ran.
2. **A restructured leaf.** `main`'s phase-531 W7 change turned four example
   leaves into one-package workspaces:
   `examples/zephyr/rust/action-server`, `examples/rv-virt-threadx/rust/listener`,
   `examples/rv-virt-threadx/rust/talker` and
   `examples/threadx-linux/rust/listener`. The state `main`'s builds left under
   those leaves (sync-written cargo config, leaf build dirs) broke the branch's
   older layout. The branch's Zephyr Rust action-server row failed with
   `error: no matching package named nros-platform found / location searched:
   crates.io index`. Its sibling rows built, and the row was green on the same
   branch before the W7 change landed on `main`.

Each cost a full matrix attempt, and the release waited on runner owners to
delete files by hand.

## Why the design allows it
`sync` assumes the untracked state is either the job's own or is re-derived by
the build: "None of it is trusted — `just build <lane>` re-derives freshness for
every row". That holds within one line of history. It does not hold across
two lines whose TRACKED layout differs. A generated file that one commit
ignores is a stray source page to the other, and a leaf one commit treats as a
workspace root carries state that the other's sync never rewrites. Freshness
probes look at outputs, not at untracked inputs that only one side knows about.

## What closes this
`fixture-tree.sh sync` compares the tree's previous commit with the job's
commit. For every directory whose tracked file set differs, and for every path
the two commits' ignore rules classify differently, it removes the untracked
and ignored files under that path before the build (`git clean -fdx -- <path>`),
and leaves the rest of the tree warm. A self-test builds a two-commit repository
covering both shapes: a path ignored on one side only, and a leaf
restructured between the commits. It asserts that `sync` cleans exactly those
paths. Until then, a release-branch lane that goes red in a fast gate or a
single fixture row should be read for this cause first.

## Resolution (2026-12-06)
`fixture-tree.sh sync` resets two things after the checkout, judged by the
CHECKED-OUT commit's own `.gitignore` files (the rule from nros 241's dry run
over the real tree, which judged every path by the target ref):

- **Visible files.** Untracked files the checked-out commit neither tracks nor
  ignores are removed (`git clean -fd`, no `-x`, single `-f` so no nested
  repository is entered). This is the generated page: ignored on `main`,
  visible on the branch.
- **Restructured leaves.** A directory where a build root (`Cargo.toml`,
  `CMakeLists.txt`, `package.xml`, `system.toml`) was added or removed between
  the tree's previous commit and the job's loses its ignored state too
  (`git clean -fdx -- <dir>`). This is the W7 leaf case. Never the repository
  root.

Everything else stays warm. Host git configuration is cleared for both, so a
`core.excludesFile` cannot hide a stray path.

Narrower than "What closes this" above, on purpose. A directory whose tracked
file SET differs is any directory with an added or deleted source file, so that
rule resets most of the tree on an ordinary day's move along `main`. The build
root is what decides a leaf's layout, and it is what changed in the W7 case.
The second half, "every path the two commits' ignore rules classify
differently", is the visible-file reset taken after the checkout: a path ignored
before and visible now is exactly what it removes. Ignored now and visible
before needs no reset.

Measured: `checkout --force` already replaces an untracked file where the
commit has a directory, and an untracked directory where it has a file, so
241's CONFLICT and SHAPE classes need no pre-checkout step here.

Self-test: two lines of history in one tree. It checks four things:
- the page the other line ignored is removed;
- the restructured leaf's `target/` and `.cargo/` go;
- an unchanged leaf's `target/` and the shared `build/` stay;
- a host `core.excludesFile` naming the page does not shield it.

Mutations:
- without the visible clean, 2 cases fail;
- without the leaf reset, 1 fails;
- with host config, 1 fails;
- with `-x` on the visible clean, the warm-state case fails.

Issue 3129 (run-matrix's concurrency group keyed by ref) landed on its own,
first. This reset was held back from the nros12 release; that release's runner
trees were cleaned by hand instead (user ruling 2026-12-06), so it ships from
nros13 on. A release branch keeps the `sync` it was cut with, so a branch cut
before this change still needs that hand clean after `main`'s runs.
