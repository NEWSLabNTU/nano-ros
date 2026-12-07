# Phase 592 — Stack-floor walk precision

**Status (2026-12-03). OPEN: W1-W4, W3b and W6 are done (W4 under the
reversed Q3: a sound per-cycle bound, RFC-0143 D3b, ruled 2026-12-02); W5 is
BLOCKED (deferred on its measurement), and issue 2658 stays open with it.** Implements
[RFC-0143](../design/0143-stack-walk-precision.md). Closes
[issue 2550](../issues/archived/2550-stack-walk-order-dependent-under-cycles.md) and
[issue 2658](../issues/2658-stack-floor-walk-over-estimates-graph-and-param-images.md).
Follows [phase-557](phase-557-stack-floor-measured-frames.md), whose W7f
(field-sensitive binding) stopped at its checkpoint and reopens here as W3,
alongside W2 (ruled 2026-11-27, RFC-0143 Q2).

## Baseline

Recorded before W1, so each item's effect is a measured delta:

- [issue 2998](../issues/archived/2998-stack-floor-aarch64-c-untyped-mabi-lp64.md)
  (aarch64 C typed 4 of 387 TUs, because clang rejects GCC's `-mabi=lp64`)
  lands on its own, before W2/W3; its fix is measured on the qemu_cortex_a53
  fixture (387 of 387 typed, floors 20-23 % lower), so the baseline is taken
  after it.

- the reachable SCC size, and the 8-order and 64-order walks, of the two
  issue-2658 images (Nucleo Rust action server; realtime-c `[image.freertos]`
  OPEN and TASK_HIGH) and of every `[[observed]]` row in
  `config/stack-floors.toml`.

## Work items

### W1 — Report the SCC

- **Owner:** aeon (session 133).
- **Status:** DONE (2026-12-02). Each role's report row carries
  `scc: {functions, frame_bytes}` for its walked root, and the walk prints
  the same as one line. It is measured on the two Nucleo rows (issue 2658,
  "`dyn` sites bound to live vtables, measured"), not yet on every
  `[[observed]]` row.
- `report.json` and the walk's summary line carry, per root, the size of the
  largest SCC the root reaches and its frame sum, so every later item's
  effect is visible in an ordinary build.
- **Acceptance:** the baseline above, read off ordinary builds' reports.

### W2 — Rust `dyn` sites bind to live vtables (RFC-0143 D1)

- **Owner:** aeon (session 133).
- **Status:** DONE (2026-12-02). Measured on the two Nucleo rows: the action
  server's walk fell 3.1 %, the C talker's rose 0.6 % (order-dependence,
  issue 2550), and the largest cycle reached is unchanged on both. That
  leaves the cycle to W3 and W4. The figures are in issue 2658. Realtime-c is
  not re-measured: no row of it is one the drift check walks.
- **As built:**
  - A `dyn` site is a call through a pointer loaded with `!invariant.load`,
    which rustc puts on vtable loads alone.
  - It binds to that slot of every table global that is live. The tables
    are found by structure, not by name, since rustc names a vtable
    `vtable.N` or `anon.<hash>.N` depending on its version.
  - A private table is dead only when every function that refers to it is
    out of the image and a GNU link map names that function's section
    discarded (LTO inlines referrers away).
  - Address-taken functions with no IR type still join.
- Read vtables and their slot functions from the IR, and their referrers
  from the linked objects' relocations; bind a `dyn` site in slot S to slot S
  of the vtables live code references.
- **And nothing else.** Today a slot site also joins every ESCAPED Rust
  function of the same LLVM type (`escaped_by_type`, tier "type" in
  `bind_indirect_sites`): a function whose address escapes as a value, a
  callback handed over, is taken to be callable through any `dyn` slot of
  its signature. Safe Rust reaches a `dyn T` slot only through a `T`
  vtable, so that join is false, and W2 drops it. A function whose vtable
  SLOT leaked (issue 2402's `leaked`) stays, because it is in a vtable.
- Evidence (NXP's ASI run, CARLA freertos-posix image, main 0e4afce2fa,
  reported 2026-11-27): the walk binds `nros_log::Logger::dispatch`, whose
  only indirect calls are `&'static dyn LogSink` slots, to the app's
  `MpcLateralController::run` "by type, not by a vtable slot". `LogSink::log`
  and an escaped callback both lower to two pointers, and that edge carries
  the OPEN floor to 418,616 B.
- **Acceptance:** a walker self-test where a trait with two implementations,
  one never made into a trait object, binds to one, and where an escaped
  function of the slot's LLVM type is NOT bound to the slot site; the
  baseline images re-measured (SCC size, walk) and recorded in issue 2658.

### W3 — C sites bind through their field or parameter (RFC-0143 D2)

- **Owner:** aeon (session 133).
- **Status:** DONE (2026-12-02).
- **As built:**
  - After the coarse bind, a caller is rebound to the functions its
    channels hold, plus its direct calls, when every one of its sites
    resolved (`site_channels.resolved_sets`, level 2).
  - For a C function, every function it reaches by direct calls in its own
    TU must resolve too, and none may hold inline assembly. GCC may have
    inlined any of them, and their sites are then the caller's.
  - A `static` two TUs define is skipped, and so is a Rust function with
    inline assembly.
  - Nothing is rebound unless every linked C TU was typed.
  - A rebound edge's tier is `channel`, an upper bound like `c_type`.
- **Measured** (the W2 walker, then this one, on the same builds):

  | image | walk | largest cycle | callers rebound |
  | --- | --- | --- | ---: |
  | Nucleo Rust action server | 69,152 -> 66,296 B (-4.1 %) | 1,100 -> 1,010 | 65 |
  | Nucleo C talker | 73,336 -> 73,052 B (-0.4 %) | 1,772 -> 1,683 | 71 |

- In parallel with W2 (RFC-0143 Q2, ruled 2026-11-27); it does not wait on
  W2's measurement. Nested initialisers, the return-value channel, and the parameter channel; a cast,
  `memcpy` or escape keeps the coarse binding.
- **Acceptance:** the share of C sites binding through a trusted channel, on
  the baseline images, against W7f's 37-43 %; the walks re-measured.

### W3b — C sites narrowed per site, not per caller (user ruling 2026-12-02)

- **Owner:** aeon (session 133).
- **Status:** DONE (2026-12-02). Measured; with the user for W4.
- **As built:**
  - A C caller no longer needs every site resolved. Each site in its
    same-TU closure adds its channel's functions if resolved, and what a C
    site of ITS OWN coarse type can hold if not.
  - Rebinding only narrows: the new set is intersected with what the bind
    found, because clang's -O0 IR keeps indirect calls GCC resolved or
    removed. Without that, the first measurement GREW the cycle (1,100 to
    1,172 functions on the action server). W3 shared the flaw, and it is
    fixed here for both.
  - Rust callers keep W3's all-resolved rule.
- **Measured** (the W2, W3 and W3b walkers on one build of each image):

  | image | W2 | W3 | W3b | largest cycle | exact search (10 M) |
  | --- | ---: | ---: | ---: | --- | --- |
  | Nucleo Rust action server | 69,152 | 66,296 | 65,420 B | 1,100 / 1,010 / 1,009 | budget out |
  | Nucleo C talker | 73,336 | 73,052 | 69,768 B | 1,772 / 1,683 / 1,682 | budget out |

- **Where the clang-type edges that remain are** (bound edges; in brackets,
  those with both ends inside the largest cycle):

  | source | action server | C talker |
  | --- | ---: | ---: |
  | a rebound C caller's unresolved site, bound by its own type | 13,265 (3,211) | 23,858 (6,428) |
  | a C caller not rebound (inline asm, a `static` twice) | 5,322 (2,469) | 8,702 (4,439) |
  | a Rust site joined by C functions of its type | 2,589 (757) | 8,332 (1,571) |
  | a GCC clone (`.part`, `.isra`) of a typed C function | 1,127 (64) | 1,934 (92) |

  So per-site narrowing lowers the walk but leaves the cycle: the edges
  holding it come from sites the channel rules cannot resolve, not from
  resolved sites bound too widely.
- **Why:** a per-tier ceiling on the Nucleo pair, measured before W3 was
  built, found the cycle glued by ONE tier. That tier is C machine sites
  bound by clang's coarse type: about 24,000 edges on the action server
  and 43,000 on the C talker. Removing them alone (unsound) takes the
  cycle from 1,100 to 139 functions on the action server and from 1,772 to
  1,187 on the C talker. Every other tier alone moves it by under 2 %.
  W3 rebinds a caller only when all of its sites resolve, which reaches
  little of that tier.
- **Acceptance:** the cycle size and the exact search's outcome on the
  Nucleo pair after per-site narrowing, brought back to the user for W4.

### Ruling (2026-12-02, the user, via the manager session)

Measured before W3 was built: with every coarse C-site edge removed, the
action server's remaining 139-function cycle still exhausts the exact search
at 100 M expansions (72 s). So W4, with Q3's refusal of a spent budget,
cannot pass on these images as ruled. The user ruled:

1. Ship W3 now (the sound channel rebinding; 0.4-4 %).
2. Next, W3b: narrow C indirect sites per site, and measure the cycle and
   the exact search after it.
3. W4's search rule (Q3, 2026-11-27) stands until W3b is measured; it is
   reconsidered then.

### Ruling (2026-12-02 ~04:45Z, the user, via the manager session)

RFC-0143 Q3 (2026-11-27) is REVERSED, and option (b) is adopted:
- **The rule:** a sound per-cycle bound (RFC-0143 D3b), with the exact
  search kept only where it finishes within budget. An `[[observed]]` image
  with a large cycle gets a bounded answer, not a refusal.
- **Cited:** after W3b the cycles are still 1,009 and 1,682 functions, and
  even the unsound 139-function ceiling did not finish at 100 M expansions.
- **Soundness first:** the argument and its assumptions are in RFC-0143 D3b,
  written before the code. Direct recursion is refused unless an allowance
  states it; a cycle through bound edges rests on A2, and the report says
  so.

### W4 — The exact search under a budget (RFC-0143 D3, D3b)

- **Owner:** aeon (session 133).
- **Status:** DONE (2026-12-02), under the reversed Q3.
- **As built:**
  - In bind mode, each walked root's depth is the exact deepest simple path
    when `exact_walk.deepest_simple` finishes within 10 M node expansions.
    The budget is a count, never a time, so every host gets the same answer.
  - Otherwise the depth is the RFC-0143 D3b per-cycle bound.
  - Direct recursion is refused unless the table or `--recursion-allowance`
    states it. The table's `recursion_allowance = 0` is that statement
    today.
  - A `cycle_bound` answer is always an upper bound. A measured image is
    sized from its peak, and nothing is raised to the bound.
  - The report carries `walk_basis`, `exact_expansions` and `assumes`.
  - W1's cycle report now walks the same graph as the walk, table cuts
    included. Before this it counted cycles that only a cut closes:
    1,008 functions where the walk sees 791 on the action server.
- **Measured** (the W3b walker, then W4, on the same builds):

  | image | heuristic walk | W4 | cycle the walk sees | peak | floor |
  | --- | ---: | ---: | --- | ---: | --- |
  | Nucleo Rust action server | 65,916 B | 169,840 B (cycle_bound) | 791 fn / 167,464 B | 30,328 | 33,368 (peak), unchanged |
  | Nucleo C talker | 69,768 B | 188,516 B (cycle_bound) | 1,134 fn / 186,132 B | 11,876 | 13,064 (peak), unchanged |

  - The exact search ran out at 10 M expansions on both.
  - Each bound is 2.6-2.7x the heuristic and 5.6x (action server) and
    15.9x (C talker) the measured peak, and inside the board's 512 KiB of
    RAM.
  - Nothing is refused. The drift check reports each rise as an upper
    bound, a note rather than a failure.
  - That held for `[[observed]]` rows only. A `[[drift]]` row records a walk
    and no peak, so the merge queue failed the C FreeRTOS talker's row:
    52,308 B recorded, against a 147,968 B bound. Until W6 re-records the
    rows, a row now states the basis its `static` was recorded under
    (`walk_basis`). A row that states none is compared with the walk's
    former heuristic (`heuristic_depth`, 47,544 B here, a fall), with a note
    naming the new answer.
  - The walk takes 16 s longer per root (12 -> 28 s, 20 -> 35 s), which is
    the exact search spending its budget.
- SCC condensation; exact DAG depths outside SCCs; `deepest_simple` inside
  them, under a node budget per root; a spent budget refuses on an image
  with an `[[observed]]` row and warns on an unmeasured one, reporting the
  budget and the SCC size (Q3, ruled);
  true recursion refused by name. `WALK_ORDERS` retires.
- **Acceptance:** issue 2550's four-node self-test reads 121 B (the true
  depth), and the same image gives one depth for any callee order; every
  `[[observed]]` row's walk finishes within budget, at or above its measured
  peak.

### W5 — Per-task roots (issue 2658)

- **Owner:** unassigned.
- **Status:** BLOCKED (on the shared cycle shrinking; deferred 2026-12-02)
- **Issue:** [issue 2658](../issues/2658-stack-floor-walk-over-estimates-graph-and-param-images.md)
- Deferred by the manager session on the measurement below. Its own
  condition, that W2-W4 make the shared edges narrow enough for it to
  matter, is not met.
- **Measured** at the W4 head, realtime-c `[image.freertos]` (mps2-an385):
  - TASK_HIGH, rooted at `freertos_sched_task`, has a bound of 155,688 B.
    The cycle it reaches holds 1,045 functions and 149,184 B of frames,
    96 % of the bound. OPEN is 151,576 B. TASK_LOW runs on the boot thread.
  - A generous ceiling removed the OTHER task's whole component from the
    graph (`telem_pkg`'s create and configure). TASK_HIGH went from 155,688
    to 154,312 B (-0.9 %), and its cycle from 1,045 to 1,043 functions.
  - A real per-task root narrows only the executor's dispatch into other
    tasks' callbacks, so it gains less than that. Every task enters the same
    executor and RMW cycle, and that cycle is the bound.
- **Reopen when:** removing another task's callbacks moves TASK_HIGH's
  bound by more than 10 %. That needs the shared cycle to shrink: the C
  sites W3/W3b's channel rules cannot resolve (casts, `memcpy`, Rust<->C
  crossings, inline assembly). Narrowing those was not chosen (user ruling
  2026-12-02).
- Root each sched task's role at its own `__nros_entry_setup_sched_task_<i>`
  callbacks instead of the shared runner entry, once W2-W4 make the shared
  edges narrow enough for it to matter.
- **Acceptance:** realtime-c and realtime-rust TASK_HIGH floors re-measured,
  each below the shared-root floor or with a reason it is not.

### W6 — Wording and rows

- **Owner:** host 133 session.
- **Status:** DONE (2026-12-03; issue 2658 stays open with W5)
- Docs, warnings and `report.json` drop "heuristic floor, order-dependent";
  `[[observed]]` rows' `walk_floor` re-measured under W4 (a floor never drops
  only because the walk order changed; it may drop because the walk is now
  exact, and that is recorded with the measurement).
- Every `[[observed]]` and `[[drift]]` row is re-recorded under W4's walk and
  states the basis it was recorded under (`walk_basis`). The drift check's
  former-basis comparison (`row_walk`) then has no row left to serve and goes.
  Each row's drift is recorded in the PR, one row at a time.
- **The C FreeRTOS template row stays a `[[drift]]` row** (user ruling
  2026-12-03, keeping issue 2653's 2026-11-16 ruling). Its walk is a 147,968 B
  cycle bound against the 65,536 B stack the tutorial ships, nowhere near the
  "within reach of the shipped stack" condition for a measured row. So every
  build of a stock `nros new` C FreeRTOS talker prints that its stack is below
  an UNMEASURED floor that is an UPPER BOUND, not a size to set. This is
  expected noise: the image was seen to peak at 11,584 B under QEMU. It goes
  when W5's per-task roots shrink the walk, and not by measuring the row.
- **Acceptance:** `git grep -n 'order-dependent'` over docs and scripts
  finds only history; every row states `walk_basis`; issue 2550 resolved.
  Issue 2658 does not close here: its test is a floor within the lane's
  margin of two images' peaks, which the bound does not meet, and its
  remaining item (per-task roots) is W5.
- **Measured (2026-12-03, host 133, main 4cf50bd825).** Every walked row
  re-walked by `scripts/stack-floor-drift.py --only <row>`, one row at a time.
  Every one is a cycle bound: the exact search spent its 10,000,001 steps.

  | Row | Role | Recorded | Re-recorded | Former heuristic | Cycle (fn) |
  | --- | --- | ---: | ---: | ---: | ---: |
  | `talker/c/zenoh@mps2-an385-freertos` (drift) | OPEN | 52,308 | 147,968 | 48,472 | 1,029 |
  | `action-server/rust/zenoh@nucleo-f767zi-zephyr` | OPEN | 103,240 | 169,840 | 65,916 | 791 |
  | `talker/rust/zenoh@nucleo-f767zi-zephyr` | OPEN | 66,776 | 165,856 | 63,680 | 784 |
  | `action-server/rust/zenoh@mps2-an385-zephyr` | OPEN | 108,152 | 176,904 | 75,080 | 1,004 |
  | `talker/rust/zenoh@mps2-an385-zephyr` | OPEN | 72,084 | 172,808 | 68,888 | 993 |
  | `qemu_bsp_talker_bringup@mps2-an385-baremetal` | OPEN | 79,728 | 248,284 | 81,632 | 938 |
  | `pubsub_bringup@zephyr_cortex_m_talker_clock_sntp_resync` | SNTP_RESYNC | 90,728 | 181,196 | 72,008 | 1,240 |
  | `talker/c/zenoh@nucleo-f767zi-zephyr` | OPEN | 72,000 | 188,516 | 69,768 | 1,134 |

  The qemu bare-metal row also records `walk_floor = 253924`: the merge queue
  walked that on 2026-12-02 (run 46896059957), 2.3 % above host 133, so the
  drift check's 2 % band holds both.

  `threadx_linux_rs_talker_bringup@threadx-linux` is `unwalked` (sized from
  its peak) and has no walk to re-record. No floor and no stamped stack moves:
  every `[[observed]]` row carries `upper_bound`, so its floor and `nros new`'s
  stamp are its peak plus the margin, and the drift row sizes nothing. The
  former-basis comparison is gone: `row_walk` compares a row with the walk and
  notes a build whose basis differs from the row's. `WALK_ORDERS` stays,
  narrowed to choosing the path a report prints and the `upper_bound` edge it
  names; its depth (`heuristic_depth`) is reported and decides nothing.
