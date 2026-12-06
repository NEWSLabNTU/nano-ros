---
guideline: 168
title: A crate's count of `unsafe` sites does not rise without a decision
category: B
status: active
source: []
gate:
- unsafe-census
nets: []
incidents:
- 1236
since: 2026-12
---

# GL-0168 — A crate's count of `unsafe` sites does not rise without a decision

## Rule

Each crate's count of `unsafe` sites (`unsafe` blocks, functions, impls,
externs and traits, after stripping comments and strings) only shrinks. A new
site is a decision someone states, by raising that crate's baseline in the
same commit; a lower count lowers the baseline in the same commit.

## Why

`forbid(unsafe_code)` fits the crates at zero and says nothing about the ones
that legitimately carry unsafe, which is where all of it is. Without a
direction, a new unsafe site is a normal-looking diff nobody objects to, and
nobody can tell whether the tree's unsafe is growing (issue 1236).

## How to apply

This is not a rule to reduce the count: the arena and the C and C++ ABI
crates carry unsafe by design. Each site still needs its `// SAFETY:`
rationale (GL-0007). The census enumerates crates from `git ls-files`, not
`cargo metadata`, so crates outside the root workspace are counted too.
