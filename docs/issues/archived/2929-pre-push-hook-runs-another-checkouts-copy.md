---
id: 2929
title: "An absolute core.hooksPath makes every worktree run the main checkout's pre-push hook, however old, and nothing says so at push time"
status: resolved
type: bug
area: [tooling, git, multi-session]
severity: low
related: [2583, 0840, 1336]
found: 2026-11-24
resolved: 2026-12-05
---

## What happens

On host 133, `git push origin --delete <branch>` from an up-to-date
worktree was refused:

```text
submodule-pins: FAILED — could not read the gitlinks at 'aea422c406d362e1639a587841a4be08c06affe3' or
  '0000000000000000000000000000000000000000' within 60 s; nothing was compared.

pre-push: REFUSING to push — a submodule pin would move backward.
```

That is issue 2583's symptom, and 2583 is fixed on `main`: `.githooks/pre-push`
has skipped a deletion (`nros_prepush_deletes`, an all-zero local sha) since
6ed9f6e8a6 (2026-11-14). The worktree pushing was at `main` plus two docs
commits, so its own `.githooks/pre-push` has the skip.

The hook that ran was not that one:

```text
$ git config --show-origin core.hooksPath
file:/home/aeon/repos/nano-ros/.git/config	/home/aeon/repos/nano-ros/.githooks
```

`core.hooksPath` lives in the shared config, and on this host it holds an
ABSOLUTE path to the main checkout's `.githooks`. That checkout sits on a
branch whose last change to the hook is 7b95e97ff8 (2026-09-08), so every
linked worktree on the host runs a hook more than two months old. This one
predates 2583, and also 1964 and phase-552's changes.

## Why nothing caught it

- `config/git-settings.txt` wants the RELATIVE `.githooks`, which git resolves
  per worktree, so each one runs its own copy. `just doctor` compares the value
  exactly and would report `[MISSING] git hooks`. But doctor is not on the push
  path, and nobody ran it on this host after the value changed.
- The hook cannot see the drift either. It runs from the stale copy, and
  nothing in it compares itself with the pushing worktree's
  `.githooks/pre-push`.
- The failure reads as a REAL refusal ("a submodule pin would move
  backward"), not as a stale tool. That is how it was first reported: as a
  new hook bug and a duplicate of 2583.

## What would close it

The hook knows which copy it is. When the pushing worktree's own
`.githooks/pre-push` differs from the running one, it says so before any
verdict, naming both paths and the remedy (`just setup-hooks`, which writes
the relative value). Whether it then refuses or carries on is a ruling, but
a verdict from another checkout's hook must not read as this checkout's.
Gate: a self-test that runs the hook through an absolute `core.hooksPath`
pointing at an older copy, in a repo the test builds (the issue-1465 rule).

## Host note

Before this was understood, branch deletion on this host went through
`gh api -X DELETE repos/<owner>/<repo>/git/refs/heads/<branch>`, which moves
no code. The operator then reset the value to the relative `.githooks`
(2026-11-24). Each linked worktree now resolves `git rev-parse --git-path
hooks` to its own `.githooks`. The repo-side defect stands: nothing at push
time would have said so.

## Resolution (2026-12-05)
The hook refuses. Before any verdict, `.githooks/pre-push` compares itself,
byte for byte, with the pushing checkout's own `.githooks/pre-push`. If they
differ, it refuses and prints:
- the copy that ran;
- this checkout's copy;
- where `core.hooksPath` is set (`git config --show-origin`);
- the one command that fixes it: `just setup-hooks`.

A checkout with no hook of its own is not judged, and an absolute path to the
checkout's OWN copy is not refused, because its bytes are the same.

The permanent fix was already in place: `just setup-hooks` applies
`config/git-settings.txt`, whose `core.hooksPath` row is the RELATIVE
`.githooks`, which git resolves per worktree. The absolute value on host 133
was set some other way, not by the recipe. The new gate holds that row
relative too, so the printed fix cannot write the absolute value.

Limit: the check lives in the hook, so it protects a host once the copy that
runs carries it. A host whose absolute path points at a checkout older than
this change still runs that copy, silently, until the checkout moves past it
or `just setup-hooks` runs. After that, the refusal cannot recur.

Gate `prepush-hook-copy` (`scripts/check/check-prepush-hook-copy.sh`, fast
line) pushes through each shape in a repository it builds (issue 1465):
- relative passes;
- an absolute path to an older copy refuses, naming both paths and the fix,
  and moves nothing;
- a linked worktree with the relative value passes;
- an absolute path to the checkout's own copy passes;
- the settings row is relative.

Mutation: with the comparison disabled, the refusal case fails.
