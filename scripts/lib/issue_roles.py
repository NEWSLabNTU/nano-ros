"""The two hold-label roles of RFC-0149 D3, one spelling for every tool.

`NO_CLAIM` answers "may someone take this?" and is what `/claim` refuses
(scripts/ci/issue-claim.py). `HELD` answers "is it waiting on something other
than its owner?" and is what sets the board's Status to Held
(scripts/ci/board-status.py). They are different questions, so `S-blocked`
is in `HELD` only: a blocked item may have an owner who waits on the blocker.

User ruling 2026-12-10 (#6210): `S-deferred` and `S-needs-ruling` show as
Held, with no Status of their own. Before it the two tools kept their own
lists, and an `S-deferred` issue refused a claim while the board read Todo.

GitHub label names compare ignoring case; callers casefold.
"""
from __future__ import annotations

NO_CLAIM: tuple[str, ...] = ("S-held", "S-parked", "S-deferred", "S-needs-ruling")
HELD: tuple[str, ...] = NO_CLAIM + ("S-blocked",)
