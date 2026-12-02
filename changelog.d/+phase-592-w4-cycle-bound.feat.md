The stack-floor walk's depth no longer depends on the order it tries callees in. It is the exact deepest path when an exhaustive search finishes within a fixed step budget, and a sound per-cycle bound otherwise: every function of each call cycle counted once, plus the cycle's deepest exit.

- **What the bound assumes:** no function is active twice on one thread's stack. Direct recursion is refused unless the stack-floor table states an allowance for it.
- **Measured images:** a bound is never used as a size to raise or to fail on. An image with a measured peak is still sized from that peak.
- **Report:** `report.json` states the basis used (`walk_basis`), the assumption (`assumes`) and the old heuristic depth (`heuristic_depth`) for comparison.
