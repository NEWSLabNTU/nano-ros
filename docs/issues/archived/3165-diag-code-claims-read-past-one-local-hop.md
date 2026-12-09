---
id: 3165
title: "The diagnostic-code claim check followed a local remote's origin one hop only, so under `pristine-checkout` it read a second local repository's stale claims and refused a valid push"
status: resolved
type: bug
area: [tooling, ci, hooks]
severity: medium
found: 2026-12-09
resolved: 2026-12-09
resolved_in: "this PR (scripts/ci/diag-codes-check.sh walks the chain of local origins)"
---

## Measured

Host 139, 2026-12-09. `just ci gate` was red twice in
`gate::check::pristine-checkout`. Inside its submodule-free clone,
`fast::check::hook-repo-side-effects` failed at "the hook itself":

```
diag-codes-check: packages/tooling/nros-diagnostic-codes/codes.lock:
  NROS-0012 (ImageEnvNamesKnob) is new here and has no claim (refs/diag-codes/0012) on the remote
  ... (one line each, through NROS-0021)
pre-push: REFUSING to push — a diagnostic code is unclaimed or reused.
```

The same gate passed when run in the worktree, and on two other hosts the
same day. To rule out load, the gate was run alone in a `--local --shared`
clone of main `d0c76d4f15` on an idle host. It failed in 36 s, the same way
every time, so this was not a timeout.

The checkout's own `refs/diag-codes` held 0007–0011. origin held 15 claims,
up to 0021. Hosts whose local claim refs were current passed, so the verdict
depended on the host's fetch history.

## Cause

Issue 2789's fix, one level further. `diag-codes-check.sh` reads claims from
the remote everyone pushes to. When the push's remote is a local repository,
it asked that repository's `origin` instead, but only once.
`pristine-checkout` adds a second local hop:

- `hook-repo-side-effects` runs the hook in a clone of the pristine clone;
- the pristine clone is a clone of the checkout;
- the checkout is the repository holding a stale subset of the claim refs.

So one hop landed on the pristine clone, and the next repository along was
the stale checkout, not origin. The checkout's claims were read as the
remote's.

Sweep: `git grep -n "remote get-url origin\|ls-remote origin" scripts/`.
Only this check reads claims through a local origin. `fixture-tree.sh` copies
an origin URL for a CI tree and reads no claims.

## Fix

`claim_remote_of` follows `origin` from local repository to local repository
and stops at the first URL that is not a local directory, or at a local
repository with no origin (a scratch bare remote, which is asked itself).
It is bounded at 8 hops and treats a repository seen twice as a cycle. Both
of those cases are reported as NOT VERIFIED, the same answer as an
unreachable remote, because no repository in the chain is the one claims
are made on. A relative origin is resolved against the repository that
names it.

The self-test adds two cases:

- two stale local hops, where only origin holds the claim: must pass. With
  the walk capped at one hop it refuses, as measured.
- two local repositories naming each other: NOT VERIFIED, and the push is
  let through.

End to end: in the same stale environment, the solo
`check-hook-repo-side-effects.sh` run failed before the fix and passes after
it (40 s).
