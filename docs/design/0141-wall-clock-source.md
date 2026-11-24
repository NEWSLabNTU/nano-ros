---
rfc: 0141
title: "Wall-clock source: one selected source behind the one wall-clock symbol"
status: Draft
area: platform-abi
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-582]
amends: []
supersedes: []
superseded-by: null
---

# RFC-0141 — Wall-clock source

**Status:** Draft (2026-11-19). The shape was agreed with the manager on
2026-11-18 as phase-575 W6, then moved here because it is a new seam on every
platform, not a board's own work. The user ruled on 2026-11-19: D1 allows an ordered fallback, with the stale-stamp
risk answered in the design; D4's failure policy defaults to `unstamped`.
D2, D3 and D5–D7 stand as drafted. Tracked by phase-582.

## Summary

Every reader of wall-clock time in nano-ros asks one symbol,
`nros_platform_time_now_ns()`. That covers:
- `Clock::system()` in nros-core;
- `get_system_time_ns` in nros-c;
- `rclcpp::Clock::now()` in nros-cpp;
- the executor's `epoch_us`.

What answers it differs by platform and is chosen by no one:

| platform | today's answer |
| --- | --- |
| POSIX | `CLOCK_REALTIME` |
| Zephyr | a stored offset plus the monotonic clock, set once by SNTP at boot or repeatedly by the zenoh HLC |
| FreeRTOS, ThreadX | 0 ("no wall clock") |

Two gaps follow from that:
- **No board can supply a clock.** A board with a gPTP-disciplined hardware
  clock on a TSN board, for example, has no seam to plug it in.
- **Ticks pass as time of day on FreeRTOS.** Two libc shims there answer
  wall-clock calls with ticks since boot, so time of day comes from somewhere
  other than the symbol (issue 2691).

This RFC makes the source a stated choice per image:
- One source is selected by a knob. An image may write an ordered fallback, resolved
  before the first stamp and then latched.
- A board supplies its clock through a hook that says whether it is synced.
- Every source that can fail falls under one stated failure policy, by default
  "keep running, stamps marked unset", visible to the application.
- The libc shims answer from the same symbol.

## Motivation

- **Stale and jumping stamps come from a cascade.** A chain that tries SNTP,
  then the HLC, then the platform clock switches clocks mid-run when one
  source drops out. The stamps then jump. One consumer (Autoware behind an
  island) rejects commands as stale after such a step (issue 0758, "Consumer
  requirement").
- **A failure policy hard-coded in a board hook.** The same consumer's board
  hook retries SNTP 10 times and then calls `std::exit(1)`, because nano-ros
  has no stated policy for "no epoch".
- **A board clock has no seam** (issue 0758 D4; phase-478 gap 5.4). The board
  knows its PTP hardware clock; the platform port does not.
- **Two answers on FreeRTOS** (issue 2691). There:
  - the symbol says 0;
  - newlib's `gettimeofday` (and so `std::chrono::system_clock`) says ticks
    since the scheduler started;
  - Cyclone's `clock_gettime(CLOCK_REALTIME)` says the same ticks.

  A Cyclone image stamps its samples with boot time.

## Design

### D1 — A declared source, with an optional ordered fallback

A new knob group, `[knobs.clock]`, in the knob registry
(`packages/tooling/nros-zephyr-build/knobs.toml`):

```toml
[knobs.clock]
source = "sntp"                    # one source: the default shape
# or an ordered fallback, written by the image:
source = ["sntp", "platform"]
fallback_settle_ms = 10000         # how long boot waits for each source
upgrade = "never" | "monotonic"    # default "never"
```

The sources:
- `platform`: the port's own clock. POSIX `CLOCK_REALTIME`. On FreeRTOS and
  ThreadX it means "none", the honest answer.
- `sntp`: an SNTP exchange sets the offset (Zephyr today; FreeRTOS + lwIP
  per issue 0758's feasibility notes).
- `zenoh-hlc`: the zenoh session's HLC timestamps set the offset (Zephyr
  today, `CONFIG_NROS_EPOCH_FROM_ZENOH`).
- `board`: the board's hook (D2) answers.

The board descriptor states the default for its board, and an image may
override it with the usual knob rungs.

**A single source is the default.** With one source written, or none (the
board's default), exactly that source runs. If it is not synced, the answer
is "no wall clock" under D4, never another source's answer.

**A fallback is the image's knowing choice** (user ruling, 2026-11-19). An
ordered list lets an image say "SNTP, else the platform clock". The risk the
first draft cited stays: a source dropping out or arriving mid-run changes
the clock under live stamps. Consumers then see a stamp jump, or a stamp from
an earlier epoch after a later one, and reject it as stale (issue 0758). The
design answers it in two rules, rather than waiving it:

1. **Resolved before the first stamp, then latched.** During boot, before the
   executor runs, each source in the list is tried in order and given up to
   `fallback_settle_ms` (SNTP: its `sntp_attempts`). The first that answers
   is the image's source for the rest of the run. Nothing stamped before
   resolution exists, because the executor has not run. If none answers, D4
   applies. With `upgrade = "never"` (the default), the resolved source never
   changes, even if a source earlier in the list becomes reachable later, so
   no stamp in the run comes from two clocks.
2. **A later change is a reported, monotonic-guarded step**, and only with
   `upgrade = "monotonic"`. If a source earlier in the list syncs after boot,
   the image moves to it, under three guards:
   - the wall clock never goes backwards: each reading is at least the last
     one returned, so a new source behind the old one holds the clock still
     until it catches up, instead of stepping back;
   - the step is reported once, with the old source, the new source and the
     step size: one log line, and a counter the application reads (D4's
     query);
   - only a move UP the list is taken, never down. If the resolved source
     later stops answering, it keeps its last offset; it does not fall
     through to a lower source.

Which source answered, and whether it ever changed, is visible to the
application through D4's query. A consumer that cannot tolerate a step leaves
`upgrade` at `never`, or writes one source.

Refined 2026-11-20 (phase-582 W1c, manager rulings; implementation shape
inside the user's 2026-11-19 rulings, which the user may overturn):
- **Knob kinds.** The registry gains `enum` (stated values) and `enum_list`
  (an ordered list of distinct members). `source` is an `enum_list`;
  `upgrade` and `epoch_failure` are `enum`s. Env and cmake carry one comma-joined
  spelling (`sntp,platform`), Kconfig a string. A value outside the set is
  refused at configure on all three roads.
- **The old switches are retired, not aliased.** `CONFIG_NROS_SNTP_EPOCH` and
  `CONFIG_NROS_EPOCH_FROM_ZENOH` refuse, naming `clock.source`.
- **Which source a port can resolve.** Zephyr: `platform` (which on Zephyr is
  "none"), `sntp`, `zenoh-hlc`. POSIX: `platform` (`CLOCK_REALTIME`). FreeRTOS,
  ThreadX, NuttX: `platform` ("none"). `board` arrives with D2. Any other pair is
  refused at build time, naming the port.
- **`platform` answers only where the port has a wall clock.** (Amended
  2026-11-22, issue 2839; this bullet first read "`platform` always
  answers".) On POSIX, and on FreeRTOS's POSIX port (the freertos-posix
  board), it is the host's `CLOCK_REALTIME` and answers. On Zephyr,
  bare-metal FreeRTOS and ThreadX there is none behind it, so it does not answer, and a
  list ending in it reaches `epoch_failure`: the default `unstamped` runs on
  with stamps unset and says so, and `halt` halts. When `platform` answered
  with nothing behind it, `sntp,platform` + `halt` could never halt, and the
  image latched "wall clock from platform" while every stamp read 0.
- **When resolution runs.** After the image's entities are registered and
  before the executor first runs. Nothing is stamped before it, and a
  subscription already exists to deliver the HLC sample `zenoh-hlc` waits
  for. While a source is tried, the store admits installs from that source
  alone, so a reading another thread delivers meanwhile cannot take the slot.
- **Resolution in a multi-level image (phase-582 W1c-2).** A sched-task image
  sets up in a chain: each level registers, then spawns the next. A clock
  gate, implemented once in the Zephyr module and called by both the C and
  Rust runners, holds every level at its first spin. Boot waits for every
  level's setup, resolves the clock, restarts the executor's timing, then
  opens the gate. The setup wait has its own bound: a level that never
  finishes registering fails the boot, naming it. The resolution is bounded
  only by the sources' settle times, and its outcome is `epoch_failure`'s.
- **What starts after the gate.** The executor's spin baseline and every
  timer's last clock reading are re-seeded when the gate opens
  (`Executor::restart_timing`). The wait is therefore owed to no timer: a
  `CatchUp` timer does not replay it and a `Skip` timer does not count it as
  overruns. Level schedulers start their own baseline at the first spin, and
  the contract monitors arm at the first spin. A DDS-style deadline QoS still
  counts from the entity's creation, as its definition says. An application
  that feeds a hardware watchdog from the level-liveness query sees no level
  alive during the wait.
- **Hearing a zenoh-hlc sample before the first spin.** The sample's timestamp
  is offered from zenoh-pico's sample handler, inside zenoh-pico's own
  executor. In a build with a zenoh-pico read thread that thread delivers it
  while the levels wait, and on Zephyr every zenoh image has one: the port
  defines no `ZPICO_SERIAL`, so serial images keep the thread too, and a
  single-thread zenoh build (`CONFIG_NROS_ZENOH_MULTI_THREAD=n`) is refused
  at configure time, because its session states no readiness form and the
  executor refuses to open over it at boot. Every zenoh-pico handler only
  buffers: the sample, queryable and reply handlers copy into their slot and
  wake its waiter, and the graph-change edge levels a guard condition. A
  sample that arrives during the wait is dispatched on the first spin; a
  full KEEP_LAST ring drops its oldest, counted as an eviction and never
  reported as an error at boot. *(Amended 2026-11-21: this said a
  caller-driven build gets a bounded pump, `zpico_spin_once(s, 0)` per open
  session, during the wait. One was built for Zephyr and deleted unreached:
  no Zephyr image that the runtime accepts is caller-driven. A port that
  wires the clock gate over a caller-driven zenoh build has to drive the
  link during the wait the same way.)*
- **The mid-run switch and stale stamps.** The risk this section opens with,
  a consumer rejecting a stamp from an earlier epoch after a later one, is
  answered by the `upgrade = "monotonic"` floor: the store keeps the last
  reading it returned and never answers below it, so a source that takes
  over while behind holds the clock still until it catches up, and the step
  is counted in D4's query. With `upgrade = "never"` (the default) the
  question does not arise: only the latched source may install.

### D2 — The board hook says whether it is synced

```c
/* true: *out_ns is ns since the Unix epoch. false: not synced (no sentinel). */
bool nros_board_wall_clock_ns(uint64_t *out_ns);
```

- **With `source = "board"`, nano-ros compiles NO default.** The reference
  from the platform's clock TU then pulls the board's definition from its
  archive, and a board that does not define it fails to LINK. It does not
  silently get a default that always answers false.
- **Why no weak default.** Measured on GNU ld and on TI's tiarmlnk 5.1.1.LTS:
  a strong definition inside an archive never replaces a weak default that is
  already linked, whatever the archive order. With no default compiled, the
  member is pulled on both linkers, and a missing definition is "undefined
  reference" or "unresolved symbols remain", naming the symbol.
- **For other sources the symbol is not referenced.** A board that does not
  supply it is unchanged.
- **Build rule.** The board archive goes inside nano-ros's existing link group
  (the one `nano_ros_link_rmw` whole-archives the RMW backends into), after
  nano-ros's library. It gets a `LINK_DEPENDS` edge, so a hook edit relinks
  (issue 0475's class). A separate `target_link_libraries()` on the archive
  would reorder ld's single pass, so it is not used.
- **Readable error.** The generated TU that references the hook is named for
  the selection (`…set_by__knobs_clock_source`), and configure prints the
  board key and the knob, so the link error says which choice demanded it.

**Amended 2026-11-22 (phase-582 W1d, user ruling).** The build rule above
assumed a link group the tree does not have. The whole-archive flag exists
only for the cmake-strategy backends (Cyclone, uORB); zenoh and XRCE have no
group. And a board is never an archive inside one: on cmake its C is compiled
into the app target, on cargo it is an rlib dependency, on west it is in the
module's library. The rule as built:

- **Link rule.** The hook is an object of the image, or an archive linked
  after nano-ros. On cmake, a board that ships the hook in an archive gives it
  a `LINK_DEPENDS` edge (issue 0475's class). Nothing joins a group.
- **No default, a link error naming the symbol: unchanged.** The one
  reference lives in `nros_clock_board__set_by__knobs_clock_source.c`,
  compiled only when `board` is selected. A board without the hook fails as
  "undefined reference to `nros_board_wall_clock_ns`" from that object, and
  the build names the knob that asked for it. On the Rust road the image
  links with `--gc-sections`, so the error comes only from an image that
  reaches the wall clock, which every stamping image does.
- **`board` is a resolution source, like `sntp`.** At resolution, `true`
  installs `board − monotonic` through D3's one setter, so the policy,
  latching, step counting and fallback apply unchanged. `false` is "not
  answered", and the next listed source is tried. An instant at or before
  boot counts as not synced, since its offset would wrap. The rejected
  alternative, calling the hook on every read, would have made the board
  the store, bypassed the setter's admission and upgrade rules, and cost a
  call per stamp.
- **`board` waits like `sntp`** (manager ruling, 2026-11-22). While nothing
  is latched, the hook is asked every 10 ms within `clock.fallback_settle_ms`.
  The first `true` installs and latches `board`. A window that runs out is
  "not answered": the next listed source is tried, then `epoch_failure`
  applies. The hook is never called after resolution: a per-read call was
  rejected, for the reasons above. The poll lives in the one selection-named
  TU, which every port compiles.
- **Where it resolves.** Zephyr and FreeRTOS resolve at an explicit boot
  point after network bring-up; POSIX resolves LAZILY.
  - Zephyr keeps its boot resolution point (D1).
  - FreeRTOS resolves at `nros_platform_freertos_clock_resolve_point()`
    (`nros/platform_freertos.h`), which every FreeRTOS board entry calls
    from the app task after the network is up and the log writer is
    registered, before the application runs. Before that point a read
    resolves nothing and spends no window: it reads 0, and the state is "not
    synced", naming the first listed source. *(Amended 2026-11-23, issue
    2865: FreeRTOS resolved lazily on the first read too, and that read is a
    static constructor. Cyclone's `ddsrt_random_init` reads the wall clock
    from the entry's `.init_array` walk, before network init. So the window
    ran with the network down, a board hook behind an SNTP exchange could
    never answer, and the verdict printed before any log writer existed.)*
  - POSIX resolves once, on the first wall-clock read (`pthread_once`), so no
    entry calls anything. A host process has its network before `main`, so it
    has no such ordering problem. While the board is unanswered, that first
    read blocks for up to the window, as boot resolution blocks boot.
- **Ports.** POSIX and FreeRTOS resolve `board` (phase-582 W1d). A bare-metal
  FreeRTOS `platform` has no wall clock and does not answer. On the FreeRTOS
  POSIX port (the freertos-posix board) it is the host's `CLOCK_REALTIME`,
  as on POSIX. ThreadX refuses `board` at build time with the reason, until
  a board of its needs it. Every copy of a port's clock code takes its
  defines from the one reader (`nros_zephyr_build::clock_selection`): the
  POSIX code's two cargo copies, and FreeRTOS's board-crate copy. The CMake
  library of FreeRTOS's takes them from its CMake mirror
  (`nros_clock_selection_apply`), which reads the value the image's cargo
  commands see. Both readers answer one case table
  (`tests/data/clock-selection-cases.tsv`), each in its own test, so they
  cannot drift apart. Copies that differed would make the wall clock depend
  on archive scan order.
- **Re-asking the board.** *(Amended 2026-11-24, issue 2866.)* Once `board`
  has answered, it is asked again only if `clock.board_resync_interval_ms` is
  above 0 (default 0: asked once, as before). Each re-answer goes through
  D3's setter, so `clock.upgrade` decides what it may change, exactly as at
  boot. A re-answer by the latched `board` is no counted step. The re-ask
  runs on a task of its own, so the task reading the clock never waits on the
  hook. Its stack is `clock.board_resync_stack_bytes` (default 8,192 B), a
  floor that each port raises to its own minimum. The hook is the board's
  own code, of a depth nano-ros cannot know, so a fixed stack would be the
  SNTP re-sync's first defect again. The loop is one shared helper
  (`nros/clock_resync.h`), started by the POSIX and FreeRTOS ports once the
  resolution is latched. The SNTP re-sync can use the same helper.

  The interval is the image's MONOTONIC time, and that is deliberate. It is
  not an oversight to "fix" to match D5. SNTP is paced on the server's clock
  to keep the rate it queries a remote server at real time on a racing
  simulator. A board hook is local code, so a faster re-ask costs the image
  CPU and nothing else, and there is no remote rate to protect.

### D3 — One offset store, one setter

`sntp` and `zenoh-hlc` both produce an offset from the monotonic clock. Today
each port keeps that offset itself; Zephyr's is a spinlock-guarded pair in
`nros-platform-zephyr/src/platform.c`. It moves to ONE shared header,
`nros/clock_epoch.h`: one weak storage definition (the link keeps one object),
one setter (`nros_clock_set_epoch_offset_us`) and one reader, under the
platform's critical section, included by every port that calibrates.

A header rather than a `.c` (amended 2026-11-19, phase-582 W1a): every port's
sources are compiled by a different road (per-board CMake lists, cargo build
scripts, Zephyr's module), so a shared `.c` is a file to add on each, and a
road that missed it fails late. Every port's `platform.c` already reaches the
header. The first draft also said the move was "guarded by the existing SNTP
and zenoh-HLC tests"; no test covered either source. W1a adds a store test
(both bounds, a frozen-clock negative control, one object across translation
units), and W1c the per-source tests.

`epoch_us` is `time_now_ns / 1000`. The monotonic `clock_ns` is untouched.

### D4 — One failure policy, defaulting to running unstamped

```toml
[knobs.clock]
sntp_attempts = 3                    # sntp only
epoch_failure = "unstamped" | "halt" # default "unstamped" (user ruling, 2026-11-19)
```

When the source (or, with a fallback, every source in the list) has not
answered by the end of boot (`board` returns false, SNTP has used its
attempts, no HLC timestamp has arrived):
- `unstamped`, the DEFAULT: the image keeps running, and publishes with the
  stamp marked unset. `time_now_ns` returns 0, as `platform.h` already
  defines "no wall clock", so `header.stamp` is zero, ROS's "unset" time. It
  says so once in the log.
- `halt`, opt-in: the image stops, with one message naming the source(s).

**Visible to the application.** One query, in C, C++ and Rust, answers what
the stamps mean right now: whether the wall clock is synced, which source
answered, and how many steps D1 rule 2 has taken. In C:

```c
typedef struct nros_wall_clock_state_t {
    bool     synced;
    uint8_t  source;   /* NROS_WALL_CLOCK_SOURCE_{PLATFORM,SNTP,ZENOH_HLC,BOARD} */
    uint32_t steps;    /* source changes since boot (D1 rule 2) */
} nros_wall_clock_state_t;
nros_wall_clock_state_t rclc_wall_clock_state(void);
```

Amended 2026-11-20 (phase-582 W1b), with the manager's ruling:
- **Where it lives.** The state is a platform-ABI symbol,
  `nros_platform_wall_clock_state()`, declared in `nros/platform.h` beside
  `nros_platform_time_now_ns`. Every port DEFINES it, with no default, so a
  port that does not is a link error. A calibrating port answers from D3's
  store, which also records the installing source and counts source changes.
- **The faces.** C: `rclc_wall_clock_state()`. The first draft wrote
  `nros_wall_clock_state()`, and the public C surface's standing rule (gate
  `c-api-nros-names`) gives every new name its `rclc_` spelling. C++:
  `rclcpp::Clock::wall_clock_state()`, static, because it is the image's wall
  clock, not one clock's. Rust: `nros_core::wall_clock_state()`, `None` when
  no port is linked.
- **The `halt` policy lands with D1's resolution (phase-582 W1c)**, since
  "the end of boot" is that resolution's end and `epoch_failure` is its knob.
  The `unstamped` default needs no code: an unsynced clock reads 0.

An application that must not publish unstamped data asks it before
publishing. A board hook no longer decides by calling `exit`.

If SNTP re-acquire (D5) later succeeds on an unstamped image, stamps begin
from that point, a forward step from "unset" that is counted and reported
like any other.

### D5 — SNTP re-acquires

`sntp_resync_interval_ms` (default 0, one-shot as today). Above 0, the SNTP
exchange repeats on that interval and re-sets the offset through D3's setter,
as the zenoh HLC already does. This is the consumer requirement in issue 0758:
after the server's time steps, stamps follow it.

*(Amended 2026-11-24, issue 2884, user ruling.)* The interval is the
SERVER's time, not the image's monotonic time. On hardware the two agree. On a
simulator whose guest clock races (an FVP fast-forwards an idle guest 10x to
100x), monotonic pacing re-queried several times a real second.

The image's wall clock cannot pace it alone: between answers it is monotonic
time plus an offset, so it runs at guest rate too. So the re-sync follows the
server's clock by its RATE: the server time between the last two answers over
the monotonic time between them. The next query is due once the monotonic
time since the last attempt, scaled by that rate, reaches the interval. It is
checked on a short monotonic tick (a sixteenth of the interval, 10 ms to 1 s).
A failed query counts as an attempt, so an unreachable server is asked at the
same spacing.

Before two answers there is no rate, so the first re-sync after boot is paced
on monotonic time. A rate outside 0.001 to 100 is not trusted: a server step,
no monotonic time between answers, or a step back all produce one. Nor is a
rate inside that band that is more than 8x away, either way, from the rate
that paced the gap: a step of S over an interval I multiplies the rate by
about 1 + S/I, which can land inside the band (+1000 s at 10 s read about
53), while a simulator's rate drifts far less between two gaps. That gap is
paced on monotonic time, and the image says so. The next gap is judged on
its own. The rule is pure
(`nros_sntp_pace_*` in `nros/clock_resolve.h`) and host-tested. The zenoh HLC
window (`clock.hlc_interval_ms`) is still paced on monotonic time.

The re-query runs on a thread of its own whose stack is the knob
`clock.sntp_resync_stack_bytes` (default 8,192 B). The depth is Zephyr's
resolver and socket path under `sntp_simple`, not nano-ros code: a consumer
measured a 7,024 B peak on a 64-bit Arm Zephyr 3.7 image, where 4,096 B
overflowed, and the fixed 2,048 B the first cut shipped was below both. The
default is that peak plus the stack-floor margin (10 %), rounded up to a power
of two; 32-bit targets are not measured yet. The thread joins the build's
stack-floor walk as the role `SNTP_RESYNC`, rooted at its entry and checked
against the knob, so a deeper Zephyr shows up as a build warning rather than
a silent overflow.

### D6 — The libc shims answer from the same symbol

On FreeRTOS (issue 2691):
- `_gettimeofday` (newlib's backend for `gettimeofday`) answers from
  `nros_platform_time_now_ns`.
- `clock_gettime` honours `clock_id`: `CLOCK_REALTIME` from the same symbol,
  `CLOCK_MONOTONIC` from the monotonic clock.
- On a libstdc++ built without a monotonic clock (`_GLIBCXX_USE_CLOCK_MONOTONIC`
  unset, as in the arm-none-eabi toolchain), `steady_clock::now` and
  `system_clock::now` both read `gettimeofday`. So a wall `gettimeofday` alone
  would freeze `steady_clock` at 0. The board defines the two itself:
  - `steady_clock::now` from `nros_platform_clock_ns`;
  - `system_clock::now` from `nros_platform_time_now_ns`.

  Both are defined because libstdc++ keeps them in one archive member,
  `chrono.o`; defining one would extract it and collide on the other. The
  definitions are strong, so a toolchain that still pulls `chrono.o` in fails
  to link, never silently. The symbols are pinned to libstdc++'s ABI: the
  `std::chrono::_V2` inline namespace
  (`_ZNSt6chrono3_V212{steady,system}_clock3nowEv`), returning a
  nanosecond `time_point`.
- Wall-clock deadlines are not supported before sync; use `steady_clock`.

With no source synced, `gettimeofday` reads 0 seconds since the epoch, which
is true, instead of boot time posing as time of day. Zenoh-pico's FreeRTOS
port and Cyclone then stamp from the selected source.

### D7 — Per-backend source timestamps are out of scope, and listed

Each RMW backend stamps its own samples:
- zenoh-pico through `gettimeofday` or the HLC;
- Cyclone through `clock_gettime(CLOCK_REALTIME)`;
- XRCE through the agent's time sync.

After D6, the first two read the selected source on FreeRTOS. Phase-582 lists
where each backend stamps from on each platform. Aligning the rest is a
separate decision per backend.

**Amended 2026-11-22 (phase-582 W4a), from measurement.** The list above was
written from reading code, and its XRCE line was wrong. Measured on Linux with
a stub board clock (`docs/reference/source-timestamps.md`, gate
`check source-timestamp-table`):

- zenoh's source stamp follows the selected wall clock;
- Cyclone stamps from the host's `CLOCK_REALTIME`, whatever the image selected;
- XRCE delivers NO source stamp. The Agent hands the client bare CDR, so
  every sample reports 0. There is no agent time sync on that path.

## Alternatives considered

- **A free cascade** (board, else SNTP, else HLC, else platform, switching
  whenever availability changes). Rejected: a source dropping out changes
  the clock mid-run, which is the stale-stamp failure in Motivation. D1's
  fallback keeps the ordering the user asked for and removes the free
  switching: resolved before the first stamp and latched, or, if opted in,
  a reported step that never goes backwards and only moves up the list.
- **A weak default board hook returning 0.** Rejected: 0 is a valid instant
  as well as a sentinel. Also, the measured linker rule means an archived
  board hook silently loses to the weak default.
- **Keeping the offset per port.** Rejected: three copies of one invariant
  (one setter, readers never tear). Zephyr's copy already needed a fix when
  a second writer (the HLC) arrived (issue 0758, 2026-09-29).

## Non-goals

- A PTP servo, or any clock discipline. A board's hook reads a clock the
  board keeps.
- Leap seconds and time zones. The value is ns since the Unix epoch, as
  `platform.h` defines it.
- Changing the monotonic clock or anything scheduled on it.

## Related

- Issue 0758 (SNTP, re-acquire, failure policy; its D4 board-time section).
- Issue 2691 (FreeRTOS libc shims).
- phase-478 gap 5.4 (no board time source over serial).
- phase-575 W6 (where this shape was first agreed; the design moved here).

## Changelog

- 2026-11-19: Draft, from the shape agreed for phase-575 W6.
- 2026-11-19: User ruling. D1 allows an ordered fallback, resolved before
  the first stamp and latched by default, or with `upgrade = "monotonic"` a
  reported step that never goes backwards and only moves up the list. D4
  defaults to `unstamped`, with a state query for the application; `halt`
  is opt-in.
- 2026-11-20: Refinements for phase-582 W1c (manager rulings, inside the
  user's): the `enum` / `enum_list` knob kinds, retiring the old Zephyr
  switches, the per-port source table, `platform` always answering, the
  resolve point after registration, and the monotonic floor as the answer
  to the mid-run stale-stamp risk (D1).
- 2026-11-22: D6 amended for phase-582 W2: on a libstdc++ without a monotonic
  clock, the board defines `steady_clock::now` and `system_clock::now` from
  the two symbols (the `_V2` ABI), and wall-clock deadlines before sync are
  not supported.
- 2026-11-22: D2 amended for phase-582 W1d (user ruling): the hook is an
  object of the image or an archive linked after nano-ros (no link group
  exists for zenoh or XRCE); `board` is a resolution source through the one
  setter; a synchronous port resolves lazily on the first read.
- 2026-11-22: D2 amended again for phase-582 W1d (manager rulings): `board`
  gets the settle window like `sntp` and is never asked after resolution;
  FreeRTOS resolves `board` lazily; the freertos-posix board's `platform` is
  the host's `CLOCK_REALTIME`.
- 2026-11-22: D7 amended from W4a's measurement: Cyclone stamps host time, XRCE
  delivers no source stamp; the table is `docs/reference/source-timestamps.md`.
- 2026-11-22: D1 amended (issue 2839, manager ruling): `platform` answers only
  on a port that has a wall clock, so a list ending in it reaches
  `epoch_failure` on Zephyr, bare-metal FreeRTOS and ThreadX, and `halt` can
  halt (the freertos-posix board has the host's clock, so it answers there).
- 2026-11-24: D2 amended (issue 2866): `board` is re-asked on
  `clock.board_resync_interval_ms` (default 0), on its own task with the
  stack `clock.board_resync_stack_bytes`, paced on monotonic time on purpose.
- 2026-11-23: D2 amended (issue 2865): FreeRTOS resolves at an explicit boot
  point that the board entries call after network bring-up and log-writer
  registration, not lazily on the first read. Reads before it read 0 and
  resolve nothing.
- 2026-11-27: D5 amended (issue 3012): a gap whose rate is 8x away from the
  rate that paced it is a server step and is paced on monotonic time, like
  an out-of-band rate. Rate DISCIPLINE (scaling the image's clock by the
  server's rate) is deferred to a later amendment (issue 3013, user ruling).
- 2026-11-24: D5 amended (issue 2884, user ruling): the re-sync is paced on
  the server's clock, by the rate the last two answers measured, so the
  interval is real time on a racing simulator. Before two answers, and for a
  gap whose rate is out of range, it is paced on monotonic time.
- 2026-11-23: D5 amended: the re-sync interval is the image's monotonic
  (on a simulator, guest) time, documented rather than changed; the re-sync
  thread's stack is a knob, `clock.sntp_resync_stack_bytes`, defaulting from
  a measured peak, and the thread is a role of the stack-floor walk.
