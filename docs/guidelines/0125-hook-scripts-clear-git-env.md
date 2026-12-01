---
guideline: 125
title: A script a git hook reaches clears the inherited git environment
category: L
status: active
source: []
gate:
- hook-repo-side-effects
nets: []
incidents:
- 986
- 988
- 1465
since: 2026-12
---

# GL-0125 — A script a git hook reaches clears the inherited git environment

## Rule

Any script a git hook can reach that runs git, or builds a repository,
first calls `nros_clear_inherited_git_env` (`scripts/lib/git-hook-env.sh`, or
`git_hook_env.py`). A gate asserts only on a repository it built.

## Why

`GIT_DIR` and its siblings override both a path and `git -C`, so `git init
"$tmp/x"` rewrites the caller's repository; a push from a linked worktree sets
`GIT_DIR` (issues 0986/0988). It does not reproduce by hand, and it masks itself
(issue 1465).
