---
id: 2352
title: "entity_wake's arrival-vs-drain race test hangs to its 60 s timeout when it runs beside the build-tier gates"
status: migrated
type: bug
area: [testing, executor, rmw-zenoh]
severity: medium
found: 2026-11-07
related: [2221, 1980, 1997, phase-543, rfc-0106, rfc-0131]
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/5738
---

**Home: standalone** (since 2026-11-15, when [phase-543](../../roadmap/archived/phase-543-nextest-gates.md) was archived). It is an executor race, so no gate phase closes it: the wake design is [RFC-0106](../../design/0106-executor-park.md), and the order check that found it is [RFC-0131](../../design/0131-gates-are-nextest-tests.md) D6.

## Measured

phase-543's order-independence check (`just check gate-order build`) runs the
build tier twice, starting the tests in opposite name orders. On 2026-11-07
(lane `dev`, host newslab-118, 48 cores), `build::check::required-features-tests`
failed in the ascending run and passed in the descending one. Every other build
gate had the same verdict in both orders.

The red inside that gate was one test, in the `nros-tests` feature lane
(`--features trigger-test,component-runtime-test,phase216-substrate,signal-fd-wake-test`):

    TIMEOUT [  60.026s] nros-tests::entity_wake
        an_arrival_racing_a_drain_is_never_left_undispatched::case_2_one_sample_per_dispatch

The same test, from the same build:

- alone, 8 runs: 8 passes, about 0.48 s each;
- 48 copies run at once, both cases: 48 of 48 pass, twice.

So plain CPU load is not enough to trigger it. The failing run had the other
build gates beside it, compiling and running their own test binaries and
routers, and which gates ran beside it is exactly what changes between the
two orders.

## What it is (not yet known)

The test opens its own router (`zenohd_unique`), its own ROS domain, and an
executor that races an arrival against a drain. A 60 s hang, not a wrong
count, suggests either a router that never becomes ready under that load, or
a wake that is lost so the executor parks forever. It is not a retry
candidate (no retries, maintainer ruling 2026-11-02): the next step is to make
it reproduce. Run the build tier with this test's feature lane beside it, or
`just check gate-order build`, and capture the router's and the executor's
state at the timeout.

## What would close it

The cause found and fixed, and `just check gate-order build` showing the same
verdict for `required-features-tests` in both orders on a loaded host.

## Repro attempts (2026-11-07, newslab-118, 48 cores)

Not reproduced. `case_2_one_sample_per_dispatch` ran 8 copies at a time under
gdb, each run SIGINT-ed with a full thread backtrace if it outlived 30 s:

- 320 runs beside a local `just ci gate` (compile and unit stages): 0 hangs;
- 480 runs while that gate was in `check::build`, the stage this issue was
  seen beside: 0 hangs.

(Each pass logged one "FAIL" that was a false positive: a gdb line split
`test result: ok` across two lines.)

**Suspect, not confirmed.** Since issue 2001 a RELIABLE publisher is declared
`Z_CONGESTION_CONTROL_BLOCK`, so `publish_serialized` waits on the transport's
TX mutex with no deadline, i.e. on another thread's socket write. If the
router stalls under load, the publisher thread can hold or wait on that mutex
indefinitely. The main loop's asserts (10 s) would then panic, but unwinding
drops the executor, and closing the session needs the same mutex, so the test
would hang to nextest's 60 s timeout instead of reporting the panic. That fits
a TIMEOUT with no bound of 60 s anywhere in the test, but nothing measured it.

**Watchdog (branch `issue-2352-race-watchdog`).** The test now records its
stage (open, setup, round n, joining the publisher thread, dropping the
executor) and aborts at 45 s, writing the stage to the stderr handle (not
`eprintln!`, which libtest captures and an abort discards). Negative control:
with the limit set to 0 it printed `stuck while opening the executor (session
open to the router)` and aborted; at 45 s both cases pass. So the next
occurrence names where it blocked. If it says "dropping the executor" or
"joining the publisher thread", the suspect above is the lead.

A side finding: running both cases in ONE process (`cargo test`, not nextest)
fails the second `Executor::open` with `Transport(InvalidConfig)`; nextest's
process per test never hits it.

Repro loop used (gdb is needed: `ptrace_scope=1` forbids attaching to a
sibling, so each run starts under gdb):

```bash
gdb -batch -ex 'set pagination off' -ex 'handle SIGPIPE nostop noprint' \
    -ex run -ex 'info threads' -ex 'thread apply all bt' \
    --args target/debug/deps/entity_wake-<hash> \
    'an_arrival_racing_a_drain_is_never_left_undispatched::case_2_one_sample_per_dispatch' \
    --exact --nocapture > run.log 2>&1 &
# at 30 s: kill -INT <the inferior>, and gdb prints every thread's stack
```

## Repro attempts (2026-11-11, 32 cores, `/home` I/O-saturated)

Not reproduced. Conditions were harsher than 2026-11-07: besides this
session's `just check gate-order build`, other sessions' builds kept the
`/home` disk saturated — `/proc/pressure/io` `full` avg10 of 85–95 % for
long stretches, 4–7 GB dirty, and a one-line write to a file beside the
port leases under `build/` taking over 1 s 95 times and up to 21.4 s
(sampled once a second through both runs). The gate-order run took 6717 s
ascending and 3683 s descending.

- solo, 20 runs: 20 passes, about 0.48 s each;
- beside the ascending build-tier run, 8 copies at a time, each run its own
  process (the binary run directly, `--exact`): 600 + 3 000 + 30 000 +
  11 737 + 30 000 = 75 337 runs, **0 failures**, including the 1 147 s
  the `required-features-tests` gate itself was running (it ran this test
  too);
- beside the descending run, the same way: 45 965 runs, **0 failures**.

`just check gate-order build` (one run, both orders):
`build::check::required-features-tests` PASSED in both orders — the
verdict this issue is closed on, but one green pair after one red pair is
not evidence the cause is gone. The run as a whole FAILED on other gates,
all 2 400 s TIMEOUTs under the same I/O load: `build::check::cli-tests` in
both orders, `build::check::test-targets` in the descending one only.

A false lead worth recording: an earlier loop that wrote each run's output
and the router's log (`NROS_TEST_LOGS=1`) to files under `/home` failed 12
of ~3 400 runs — 6 hung past 70 s, 6 failed `the ROS zenoh router failed to
start: Timeout`. One of the hung processes was in `balance_dirty_pages`,
i.e. the test's OWN log writes were being throttled. Moving the run logs to
`/tmp` (another disk) and dropping `NROS_TEST_LOGS` made those failures
disappear (120 702 runs, 0 failures), so they measured the loop, not the
test. Under nextest the test's output is a pipe and the router's is `null`,
so this does not explain the original TIMEOUT.

What the test writes on the `/home` disk under nextest is only its port
lease (`build/nros-tests/port-leases/*.lock`, a pid). The router's stderr
is piped and only read when it exits, but `rmw_zenohd` at its default level
writes ~300 bytes per run, far below a pipe's 64 KiB, so a router blocked on
its own stderr is not a candidate either. A lease write stalled for tens
of seconds on a saturated disk is the one harness stall these measurements
allow, and it is unconfirmed: none of the 120 702 runs hit it.

**Diagnostics strengthened** (this branch): the watchdog now also covers the
router start and the domain claim (stages `starting the test's router` and
`claiming a ROS domain`, so a harness stall is named rather than reported as
nextest's bare TIMEOUT), and before aborting it prints every thread's stack:
the process allows any tracer (`PR_SET_PTRACER`) and runs `gdb -p <self>`
under a 10 s deadline (`nros_tests::process::deadline_command`). Negative
control: with the limit at 1 ms it printed the stage and five threads'
stacks (zenoh-pico's read task in `recv`, the test thread, the watchdog in
`poll` on gdb) and aborted with SIGABRT. So the next occurrence brings its
own backtraces.

**Side finding explained, not a bug.** Both cases in one process
(`cargo test`) fail the second `Executor::open` with
`Transport(InvalidConfig)` only because libtest runs them CONCURRENTLY and
the zenoh session pool is `ZPICO_MAX_SESSIONS = 1` (`ZpicoError::Full` maps
to `InvalidConfig`, issue 0465). With `--test-threads=1` both pass in one
process (1.09 s), so the first session's slot IS returned on drop; it is
unrelated to this hang.

## Status (2026-11-17): waiting for a recurrence

The diagnostics merged (4acaea437a, 6236a4b4b7): the watchdog names the hang
stage and prints every thread's stack. No recurrence has been seen since,
in the junits read: tier 1, tier 2 and the pairwise nightly of
2026-11-14..16. The cause is still unknown. The closing rule stands: cause,
fix, and a loaded `gate-order build` with matching verdicts.

**Suggested owner: the executor / test owner**, picking it up when the
watchdog fires.

## Repro attempts (2026-11-18, newslab-118, 48 cores): not reproduced

`an_arrival_racing_a_drain_is_never_left_undispatched::case_2_one_sample_per_dispatch`,
from one build of `nros-tests --features
trigger-test,component-runtime-test,phase216-substrate,signal-fd-wake-test`
on main, run 8 copies at a time, each under a 90 s cap:

| beside | window | runs | hangs / failures |
| --- | --- | --- | --- |
| a local `just ci gate`, steps 4 to 6 (fast, pristine-checkout, api-parity) | 13:32-13:35Z | 2,000 | 0 |
| the same gate's `check::build` stage, the stage this issue was seen beside, start to end | 13:36-13:55Z | 9,680 | 0 |

With the earlier 800 runs, about 12,500 runs have not hung. The stage
watchdog in the test (it names the stage and aborts before nextest's 60 s
timeout) is what will say where the next real occurrence stalled; until one
does, there is no cause to fix. The suspect above (`publish_serialized`
waiting on the TX mutex with no deadline) is unchanged and unconfirmed.

**Suggested next step:** when the watchdog fires anywhere, read its stage
and backtraces and reopen work from there. Otherwise leave this open as a
watch item rather than closing it on a run count.

## A Cyclone sighting (2026-11-18), a different test, output lost

Another host reported one red of `nros_rmw_cyclonedds_entity_wake` (the
Cyclone backend's own ctest, `packages/rmw/cyclonedds/nros-rmw-cyclonedds/tests/entity_wake.cpp`, plain arm). It came
in a full backend `ctest -j8` at load 50-68, beside a `just ci gate` in
another worktree, on a branch that changes descriptors and graph code but
not the wake path. Three solo reruns passed in 0.36 s. That is not the test
this issue is about (the Rust `nros-tests` one), and it is not the ros2
shell-e2e class issue 2600 fixed: `entity_wake.cpp` runs in one process.

What failed is not known. The reruns overwrote ctest's only full log,
`Testing/Temporary/LastTest.log`, and the console copy had been filtered
to the summary line, so no exit code or message survived. The test's exit
codes would have said which property broke:

- 1-6: setup;
- 7: a wake before any publish;
- 8/11/14: an arm saw no wake in ~5 s of publishing;
- 9/10/12/15: a wake reached the wrong target.

Not reproduced on newslab-118: 2,000 runs, 8-way parallel, alternating
the plain and `late` arms, beside a live `just ci gate` plus 40 niced busy
loops (1-minute load up to 63), gave 0 failures. A cross-run bus collision
is ruled out: the test claims a per-process domain under the shared flock
(issue 1762), and its topics are unique to the binary.

So that the next occurrence brings its own message, every backend ctest
recipe now runs through `scripts/build/ctest-keep-failed-log.sh`. It
always passes `--output-on-failure`, and on a red it copies `LastTest.log`
to `<build>/Testing/failed-runs/LastTest-<UTC>-<pid>.log`, which no rerun
writes.

## No recurrence, and the lead is bounded (2026-11-24)

**Scanned, no recurrence.** The failed runs among the last 15 of
`run-matrix`, `host-tests`, `live-peer` and `nightly` (12 failed runs,
2026-11-14 to 2026-11-23, read with `gh run view --log-failed`). None
contains a failure, a TIMEOUT or a watchdog line (`stuck while …`) from any
`entity_wake` test. The watchdog merged on 2026-11-17 has not fired.

**The suspect above is bounded on the pinned zenoh-pico.** A RELIABLE
publisher (`Z_CONGESTION_CONTROL_BLOCK`) does wait on the transport's TX mutex
with no deadline of its own (`_z_transport_tx_mutex_lock(ztc, true)` in
`src/transport/common/tx.c`). But whoever holds that mutex is inside a socket
write, and that write is bounded since #3566 (merged 2026-11-11 22:16Z, issue
2389). This issue's only sighting was on 2026-11-07, before that.

- `tcp_posix.c` (Linux, NuttX) and `tcp_zephyr.c` send through
  `tcp_write_within.h`: a non-blocking send polled in slices of one socket
  timeout. It fails once no byte has moved for
  `Z_TRANSPORT_TX_WAIT_BEFORE_CLOSE` (5000 ms).
- The alias ports (ThreadX, bare metal) apply the same rule in
  `c/zpico/platform_aliases.c` `_z_tcp_write`, over a send bounded by
  `SO_SNDTIMEO`.
- lwIP sets `SO_SNDTIMEO` itself (`tcp_lwip.c`).

So a writer that the peer stops reading releases the mutex within about 5 s
and the link closes. The blocked publisher then runs, or fails with the
session. The wait is finite, though N queued writers can chain to N x 5 s.
The other way to hold the mutex across calls is batching with
`Z_FEATURE_BATCH_TX_MUTEX`, which no nano-ros build enables (`ZPICO_TX_BATCH`
defaults off). So the "waits forever on the TX mutex" mechanism the 2026-11-07
hang was suspected of no longer exists. If the hang returns, it is somewhere
else, and the watchdog's stage and backtraces will say where.

**Close rule, the same as issue 2765's:** close as not reproduced if no
`entity_wake` test reds or trips the watchdog through 2026-12-20.

## No recurrence (2026-11-25)

Read in the junits of the 2026-11-24 runs 45351389552 (tier 1, tier 2,
pairwise nightly; main `0d9fa3e470`) and 45422927491 (the nros12 release
dispatch's tier 2; `730dfbebeb`): every `entity_wake` and `xrce_entity_wake`
case passed, both cases of
`an_arrival_racing_a_drain_is_never_left_undispatched` included, and no
watchdog stage line appears. The close rule above stands.

## No recurrence (2026-11-27)

Checked the runs of 2026-11-25 to 2026-11-27. Host tests: 45533251762 and
45596611184. Run-matrix: 45868144195, 45684820840, 45596628888,
45559667114 and 45533259451. Live peer: 45596621496. None shows a hang or
a watchdog stage line. The close rule above stands.
