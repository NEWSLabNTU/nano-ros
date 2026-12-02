---
id: 2550
title: "The stack walk's depth depends on edge order once the call graph has a large cycle, so the floor is a heuristic, not an upper bound"
status: resolved
type: bug
severity: medium
area: [memory, tooling]
related: [issue-2402, issue-2516, issue-2517, issue-2521, issue-2400, phase-557, phase-592]
found: 2026-11-14
resolved_in: "phase-592 W4 (PR #5289) and W6: the walk is the exact deepest path or a per-cycle bound, neither order-dependent; every table row states its basis"
---

## What

`worst_path` in `scripts/nros-stack-floor.py` is a depth-first search that
caches each function's depth. In a graph with cycles, that cache can be
wrong:

- a function first reached while one of its ancestors is on the stack
  caches a depth that leaves out every path through that ancestor (the
  back edge counts the recursion allowance, 0);
- a later route that reaches the same function WITHOUT that ancestor on the
  stack reuses the cached depth, and misses those paths.

So the answer depends on the order callees are tried in. It is a heuristic,
not the deepest simple path, and not an upper bound.

This was latent while call graphs were nearly acyclic. `--indirect bind`
(issue 2402) follows every indirect call to every function it can reach, and
callback edges close one large cycle.

## Measured (2026-11-14, nucleo-f767zi `nros new` templates, bind walk)

The strongly connected component (SCC) the root reaches:

| image | functions reached | largest SCC | frames in it |
| --- | ---: | ---: | ---: |
| Rust talker | 2,006 | 962 | 168,968 B |
| Rust action server | 2,019 | 970 | 173,224 B |
| C talker | 3,756 | 2,037 | 309,728 B |

The same graph, with only the callee order changed (sorted, then four
seeded shuffles):

| image | depth range |
| --- | --- |
| Rust talker | 58,860 – 68,080 |
| Rust action server | 58,988 – 68,024 |
| C talker | 76,364 – 86,220 |

The sorted order gave the C talker 84,524 B. A shuffled order found a path of
86,220 B through the same graph, so the reported depth was BELOW a path the
walker itself finds.

An exact search that never reuses a depth computed with an ancestor on the
stack did not finish on the Rust talker (494 M calls in 120 s). The sound
SCC bound, the sum of the SCC's frames, is 170 KB for the Rust talker and
311 KB for the C talker, more than the board's 384 KB RAM can give a stack.

In practice every observed peak sits 2–7x below the walk (issue 2400 W5b,
phase-557 W7). The floors are on the safe side, but the stated invariant
("the walk covers every path") does not hold.

## Interim (ruled 2026-11-14)

The recorded floors stay, and nothing is held. Docs say "heuristic floor,
order-dependent pending exact search", never "upper bound".

The walk is deterministic. The reported depth is the deepest over a fixed
set of N = 8 callee orders (`WALK_ORDERS = 0..7`):

- order 0 sorts callees by name;
- order k > 0 sorts them by `sha256("<k>:<name>")`.

The name is taken WITHOUT Rust crate hashes (`Cs…_`, legacy `17h…E`). Crate
hashes change with the project's path, and a path-dependent order would
bring back issue 2521's nondeterministic refusal.

A self-test pins the four-node case where the sorted order under-states:
it reads 112 B, against a true depth of 121 B.

## Measured: the project's name moved the cut (2026-11-15)

The order was keyed on names without crate hashes, but WITH the project's own
name, which reaches symbols through the packages `nros new` derives from it
(`__nros_c_component_<name>_node_configure`). So the cut, and the depth,
depended on what a user called the project. The nucleo C talker template, one
tree, four names:

| project name | walk |
| --- | --- |
| `sf_talker_c`, `drift_talker_c`, `a_much_longer_project_name_c` | 100,956 B |
| `c_after` | 106,884 B (+5.9 %) |

`codegen-units=1` gave the same numbers, so the compiler is not involved:
the Rust symbol hashes are identical across names, and the two deepest paths
split at the C component function. One name, `c_after`, read 99,196 B on the
tree of a5e0439885, so the gap moves with the tree as well.

Phase-557 W8 masks the project's name out of the order key (`--name-token`,
the workspace directory's name, on the cmake and cargo roads), so every name
walks the same. That makes the walk name-independent; it does not make it a
bound. The cut it now picks is still arbitrary, and an `[[observed]]` row's
`walk_floor` keeps the floor at the largest walk seen (ruled 2026-11-15: a
floor never drops because the walk order changed). A cut choice moving the
walk by ~6 % is the size of the error the fix below removes.

## Fix

1. **An order-independent search under a node budget.** Reuse a cached depth
   only when it was computed with no cut to an ancestor still on the stack.
   Past the budget, warn on an unmeasured image and refuse on a measured
   one.
2. **Shrink the SCC so the exact search fits.**
   - Call-site types for C (issue 2516).
   - Pruning entity kinds an image does not declare (issue 2517).
   - Finding the `from_c` edges that close the cycle.
3. **Refuse true recursion that survives the shrinking.** It is never folded
   into a number.

## Step 3 measured: types do not break the cycle (2026-11-14)

Shrinking the SCC with call-site types alone does not make an exact search
fit. Measured on fresh nucleo builds, with every linked C TU typed (zpico.c
made clang-clean):

- **Direct edges only:** the reachable SCC is 24 functions. These are the
  true-recursion candidates.
- **With bound edges:** the SCC is 962 functions (Rust talker), 970 (action
  server) and 2,037 (C talker).
- **No single caller closes it.** The bound edges inside the Rust talker's
  SCC come from 243 callers, 16,544 edges in all. Removing any one caller's
  edges still leaves an SCC of at least 896.
- **Neither language closes it.** Dropping every C caller's bound edges
  leaves 398 functions; dropping every Rust caller's leaves 834.

The cause is coarse callback types, `void(ptr)` and `void(ptr,ptr)`, which
match hundreds of functions. Zenoh-pico's generic containers
(`elem_clear` / `elem_copy`) and its closure handlers are the typical sites.

Ruled 2026-11-14, option (c): the deterministic 8-order heuristic is the
floor for now, and step 3 is parked here. The next steps, in order:

1. Entity-kind pruning (issue 2517). It removes whole branches, but it does
   not break the SCC on its own.
2. Field- and parameter-sensitive binding, a phase-557 work item whose
   design is reviewed before any code:
   - a site that loads a function pointer from struct type T, field F
     reaches only the functions stored into (T, F);
   - a site that calls a parameter reaches what its direct callers pass;
   - any cast, memcpy or escape of the field keeps today's binding.
3. The exact search under a budget, once the SCC is small enough.

Step 2 was stopped at its first checkpoint on 2026-11-16 (phase-557 W7f):
under half of the indirect sites bind through a trusted channel (37-43 %
on the nucleo images, about 0 % on the mps2 bare-metal image, which has no
C IR). It reopens when nested initializers, a return-value channel and C IR
for cc-rs builds are in place; phase-557 W7f records the numbers.

## Measured: more orders only raise the max (2026-11-22)

Phase-557 W9c Checkpoint 1 walked four `[[observed]]` rows at 64 callee
orders on six trees.

- **Unrelated code does not move the walk.** All six trees gave
  byte-identical depths in every order, including one whose revert changed
  both nucleo images' code. So the order dependence is no longer a function
  of names or the checkout.
- **The number of orders does.** From 8 to 64 orders the max rose 1.7 to
  6.1 %:
  - Rust talker, nucleo: 68,560 to 72,764 B.
  - C talker, nucleo: 108,792 to 112,612 B.
  - Bare-metal bringup, mps2: 156,128 to 158,708 B.
  - C talker, FreeRTOS mps2: 118,048 to 120,816 B.
- **It has not converged.** Three of the four rows find their deepest order
  after order 39 of 64, and one row's 64 orders range by 30-50 % from min to
  max. The phase doc has the running max per row.

So a floor, the deepest of a fixed set of orders, is a LOWER bound on the
worst order, and no N makes it the answer. N stays 8 (a deeper bound that is
still not sound is not worth the RAM). Step 3, the exact search, is what this
issue needs.

## Acceptance

The walk reports the deepest simple path from its root, or it refuses.
That answer does not depend on callee order.

## Order-independent under phase-592 W4 (2026-12-02)

Phase-592 W4 (RFC-0143 D3, D3b) replaced the walk's depth in bind mode, which every image uses (`[indirect.*] mode = "bind"`):
- **Exact:** the deepest simple path, when the exact search finishes within 10M node expansions.
- **Otherwise, the per-cycle bound:** every function of each call cycle counted once, plus the cycle's deepest exit.

Neither depends on the order callees are tried in. The report keeps the old heuristic's depth as `heuristic_depth`, for comparison.

**Measured.** One build of each image was walked twice, with the same arguments: once with the order set {0} (`NROS_STACK_WALK_ORDERS=1`) and once with {0..7} (`=8`).

| image | heuristic, 1 order | heuristic, 8 orders | W4, 1 order | W4, 8 orders |
| --- | ---: | ---: | ---: | ---: |
| `action-server/rust/zenoh@nucleo-f767zi-zephyr` | 65,916 | 65,916 | 169,840 | 169,840 |
| `talker/c/zenoh@nucleo-f767zi-zephyr` | 67,224 | 69,768 (+3.8 %) | 188,516 | 188,516 |

The two reports agree on every field except `heuristic_depth` and `upper_bound_through`. Both of those are still read off the heuristic's printed path. The floors, the basis (`cycle_bound`) and the cycle sizes are identical.

**Still open, per phase-592's acceptance (W6):**
- retiring `WALK_ORDERS`, so the printed path no longer comes from the heuristic;
- dropping "heuristic floor, order-dependent" from the docs and warnings;
- re-recording the `[[observed]]` rows under the new basis.

This issue is resolved with W6.

## Resolved (2026-12-03, phase-592 W6)

The acceptance holds: the walk's depth is the exact deepest simple path, or,
where that search does not finish, the per-cycle bound (RFC-0143 D3b). Neither
depends on callee order (the order-set measurement above). W4 reports one or
the other instead of refusing, by the user's reversal of RFC-0143 Q3.

W6 re-recorded every walked row of `config/stack-floors.toml` under that walk
and made each state its basis (`walk_basis`); `--validate-table` refuses a row
without one. All eight rows are `cycle_bound`: on each image the exact search
spends its 10,000,001 steps on a call cycle of 784 to 1,240 functions. The
order-dependent search still picks the path a report prints, and its depth is
kept as `heuristic_depth` for comparison; nothing sizes, refuses or compares
a row from it any more.

What the bound costs is issue 2658's, which stays open: on these images the
bound is 2.4 to 3.1 times the former heuristic, and shrinking the cycle (per-task
roots, phase-592 W5) is deferred.

