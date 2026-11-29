---
id: 3031
title: "A PR that moves a submodule's pin fails the full gate on any host that never initialised that submodule, while the pin check itself says NOT VERIFIED"
status: open
type: bug
severity: low
area: [ci, gates, submodules]
found: 2026-11-29
related: [1043, 1476]
---

## What happens

PR #4996 moves `third-party/xrce/agent` from the eProsima v2.4.3 tag
(73622810d9) to our fork's `nano-ros-2.4.3` branch (4c92c06c90, v2.4.3 plus
one commit). That is a fast-forward: `git merge-base --is-ancestor` is true
against a full clone of both remotes.

The full gate on host 241 still failed it, in `fast::check::submodule-pins`
alone:

- 241's gate tree had `third-party/xrce/agent` uninitialised, with no
  object store at all.
- `scripts/ci/submodule-pins-check.sh` therefore did the right thing: it
  reported the moved pin NOT VERIFIED (issue 1043's third outcome), through
  the `nros_check_skip` ledger, and printed `submodule-pins: OK (1 pin(s)
  moved — 0 verified fast-forward; 1 NOT VERIFIED ...)`.
- The gate harness (`packages/testing/nros-gates/tests/gates.rs`) turns any
  ledger skip into a FAIL: "A skip is never a pass. Provision what it
  needs, or declare it on the recipe with `[group('needs:<cap>')]`".

So the check's verdict and the gate's verdict disagree, and the PR author
reads a red pointing at a pin move that was correct. The manager first read
it as a rewind. Host 241's gate script has since been changed to sync and
init any submodule whose pin a PR moves, so this host no longer hits it.
Any other host that gates a pin move into a submodule it never initialised
still does.

Locally (a worktree on 139 whose submodule store was fetched from the OLD
URL, eProsima, and so lacks the fork commit) the check gives the same NOT
VERIFIED, for the same reason.

## Fix (one of)

- **The lane provisions what the check needs.** Before `check fast`, the
  gate lane (local `just ci gate` and the hosted lanes) syncs the URL and
  fetches every submodule whose pin the change moves, as host 241's script
  now does. The check then always has both commits and answers OK or
  REWIND.
- **The check declares the capability.** `submodule-pins` carries
  `[group('needs:<cap>')]` for "the moved submodules' history", so a lane
  that lacks it scopes the gate out by name instead of failing it.

The first keeps the gate meaningful on every lane; the second only makes
its absence honest.

Acceptance: on a host where the moved submodule was never initialised, a PR
that fast-forwards its pin is green in the full gate, and a PR that rewinds
it is red (a negative control in the check's self-test, with no store
present for the submodule).
