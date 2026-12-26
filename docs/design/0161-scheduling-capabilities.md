---
rfc: 0161
title: "Scheduling capabilities: declared primitives, an event-input layer and a mapper that chooses"
status: Draft
since: 2026-12
last-reviewed: 2026-12-26
tracked-by: ["#7830", "#7840", "#7859"]
amends: [0150, 0151, 0154]
supersedes: []
superseded-by: null
---

# RFC-0161 — Scheduling capabilities: declared primitives, an event-input layer and a mapper that chooses

**Status:** Draft (2026-12-26). Work: #7830 (the timing-facts tracker), #7840 (absolute
park), #7859 (arrival ceiling). User rulings of 2026-12-26 shape it:

1. Primitives go in the platform ABI as a versioned optional section, with a "cannot"
   answer per function. Interrupt and timer wiring goes in the board seam. Event input is
   declared per RMW transport.
2. Capabilities are data that the build and the analysis read without running anything.
3. A deadline scheduling class is declared as a capability, but the mapper uses fixed
   priority until ros-contract certifies a deadline analysis.
4. An unmet scheduling requirement warns and is recorded by default. It stops the build
   only under the `analysable` and `safety` profiles.
5. Interrupt rates follow the same rule as publisher rates. An interrupt whose rate is
   checked at run time goes into the labelled result "assuming the monitored publisher and
   interrupt rates". One whose rate the image enforces is proved. A stated but unchecked
   rate is unproved in both results.

## 1. Problem

The RTOSes nano-ros runs on differ in the things a response-time bound depends on:

- whether a thread can wait until an absolute instant or only for a length;
- whether the kernel ticks at a fixed rate or programs one-shot timers;
- whether an interrupt handler can wake a waiting thread;
- whether a network driver interrupts or is polled.

Today these facts sit in three places that do not agree:

- some are runtime answers in the platform ABI (`nros_platform_wake_park_granularity_us`,
  `nros_platform_clock_resolution_ns`);
- some are hidden in ports and drivers (the polled receive thread of a board's Ethernet
  driver);
- some are invisible to the analysis.

The cost of that was measured on 2026-12-26:

- **Relative waits.** The executor parks for a *length* on every port (#7840). A more
  urgent thread that runs between the executor's clock read and its block makes the timer
  fire late by that much. play_launch measured 36 of 91,450 jobs past a bound from this.
- **Tick-only clock.** The Cortex-R52 FreeRTOS port read a tick-resolution clock (#7851,
  fixed in code).
- **Fixed tick.** FreeRTOS runs a fixed 1 kHz tick with no tickless idle (#7852), so every
  release is quantized to 1 ms and the tick ISR interferes 1000 times a second.
- **Unstated polling.** The S32Z receive path is polled by a thread every tick. Nothing
  states it, so the analysis does not charge it.
- **No ceiling check.** No in-image check watches the ceiling of a subscription's arrival
  rate (#7859), so the proved check cannot assume one.

**Goal.** Each layer states its capabilities as data, and one portable interface carries
the primitives. The build picks a strategy per image and charges its timing cost, which the
analysis reads from the same record. A `safety` image refuses an unmet requirement and
names it.

## 2. What main already has

Verified against main on 2026-12-26:

| Fact | Where | Form today |
| --- | --- | --- |
| Monotonic clock, ns | `nros_platform_clock_ns`, `nros_platform_clock_resolution_ns` | runtime answer |
| Wake object | `nros_platform_wake_init/drop/wait_ms/signal/signal_from_isr` | `signal_from_isr` answers -1 where unsupported |
| Microsecond park | `nros_platform_wake_park_until_us` + `_granularity_us` | optional; the executor passes a REMAINDER despite the name (#7840) |
| Park on OS handles | `nros_platform_wake_park_handles_us` | POSIX and NuttX file descriptors |
| Session readiness | RMW vtable `readiness_source`: `NROS_RMW_READINESS_NOTIFY / WAITABLE / NONE` | runtime; `NONE` is refused at open |
| Link traffic vs. message | RMW `set_link_callback`, descriptor `[rmw.realtime] link_callback` | runtime + descriptor |
| Platform timers | `nros/platform_timer.h` (periodic, one-shot) | callback context differs per port |
| Host-simulator wake | `nros/platform_foreign_wake.h` | threadx-linux, freertos-posix |
| Capability booleans | `[capabilities]` in each `nros-platform.toml` (`ip_stack`, `clock`, `task_identity`, `host_stack`) | data |
| Executor overheads | board timing profile `monitor_check_us`, `[pass_chores]` | data (measured by `pass-timing-probe`) |
| Executor setup per node | ros-contract v0.3.70 `overrides.<node>.sleep_setup` | contract; `0us` = waits until an absolute instant |

## 3. What each kernel can do

Checked against source on 2026-12-26:

- FreeRTOS V11.2.0, NuttX aea00d73 and ThreadX 6.4.5, in `third-party/`;
- Zephyr 4.4.0, with 3.7.0 for parity;
- ChibiOS/RT upstream master fd2e59c3 (web-sourced, so ArduPilot's pinned copy may differ in
  line numbers);
- Linux and POSIX man pages.

Column key:

- (a) block on a sync object until an absolute instant
- (b) tickless or one-shot timer
- (c) ISR-safe signal
- (d) priority-inheritance mutex
- (e) deadline class
- (f) clock width and wrap

| OS | (a) absolute block | (b) tickless | (c) ISR signal | (d) PI | (e) deadline class | (f) clock |
| --- | --- | --- | --- | --- | --- | --- |
| FreeRTOS | **none**: waits take relative ticks (`xSemaphoreTake`, `ulTaskNotifyTake`); `xTaskDelayUntil` is absolute but delay-only | `configUSE_TICKLESS_IDLE` (default 0); 1 = port's `vPortSuppressTicksAndSleep`, 2 = user `portSUPPRESS_TICKS_AND_SLEEP`; idle-only | `xSemaphoreGiveFromISR`, `vTaskNotifyGiveFromISR` | automatic on mutexes (`configUSE_MUTEXES`) | none | `TickType_t` 16/32/64 bit; 32 bit at 1 kHz wraps in 49.7 d |
| Zephyr | **exact at tick granularity**: `K_TIMEOUT_ABS_US/_TICKS/_CYC` on any `k_timeout_t` API, converted under `timeout_lock` (`kernel/timeout.c`); needs `CONFIG_TIMEOUT_64BIT` (default y) | `CONFIG_TICKLESS_KERNEL`, default y when the timer is `TICKLESS_CAPABLE`; tick rate 10 kHz when tickless | `k_sem_give` (`@isr_ok`) | always on for `k_mutex` (capped by `CONFIG_PRIORITY_CEILING`) | `CONFIG_SCHED_DEADLINE`: EDF **only as a tie-break within one static priority**, with no budget and no admission test | `k_ticks_t` 64 bit; deadlines in 32-bit cycles |
| NuttX | **exact at tick granularity**: `sem_clockwait(CLOCK_MONOTONIC, abs)` arms an absolute watchdog with interrupts off; `clock_nanosleep(TIMER_ABSTIME)` | `CONFIG_SCHED_TICKLESS` (default n; needs `ARCH_HAVE_TICKLESS`); tick 100 us tickless, 10 ms otherwise | `sem_post` from interrupt (not a mutex) | `CONFIG_PRIORITY_INHERITANCE` (default n); applies to every semaphore, signalling ones opt out with `SEM_PRIO_NONE` | `SCHED_SPORADIC` is a sporadic *server*, not EDF | 32-bit `clock_t` unless `CONFIG_SYSTEM_TIME64`; wraps in about 4.97 d at 100 us |
| ThreadX | **none**: `tx_semaphore_get(ticks)` relative; no delay-until at all | `TX_LOW_POWER` + `TX_LOW_POWER_TICKLESS`; not on SMP ports | `tx_semaphore_put` (mutex put from an ISR is refused) | per mutex, `TX_INHERIT` | none; preemption threshold | 32-bit `ULONG` tick, 100 Hz default |
| ChibiOS/RT | **none in the API**; the S-class pattern (read the clock and arm the wait inside `chSysLock()`) is exact up to a few locked cycles plus the `CH_CFG_ST_TIMEDELTA` floor; the kernel's own `chThdSleepUntil` does this | `CH_CFG_ST_TIMEDELTA` > 0 (template 2; ArduPilot 10) | I-class under `chSysLockFromISR()`: `chBSemSignalI`, `chSemSignalI`, `chEvtSignalI`, `chThdResumeI`, `chCondSignalI` | always on for `chMtx*` | none | `systime_t` 16/32/64 bit; 32 bit at ArduPilot's 1 MHz wraps in about 71.6 min (template 10 kHz: 119 h) |
| POSIX/Linux | **exact**: `sem_clockwait(CLOCK_MONOTONIC)` (glibc >= 2.30), `clock_nanosleep(TIMER_ABSTIME)`, `timerfd_settime(TFD_TIMER_ABSTIME)` | hrtimers + `NO_HZ_IDLE`/`NO_HZ_FULL` | n/a in user space; `sem_post` is async-signal-safe | `PTHREAD_PRIO_INHERIT` | `SCHED_DEADLINE` (GEDF + CBS, admission-tested) | 64-bit timespec |
| bare metal | clock + compare timer + `wfi` (mps2-an385: `wake::park_until_us`) | the board's one-shot compare | a flag + `sev` | n/a | n/a | the board's counter |

Three corrections to common assumptions:

- **ChibiOS has condition variables.** `CH_CFG_USE_CONDVARS` defaults to TRUE, and
  `chCondWaitTimeoutS` exists. There is no `chEvtWaitAnyTimeoutS`.
- **Zephyr's `CONFIG_SCHED_DEADLINE` is not a deadline class.** It must not set
  `deadline_sched = true`.
- **NuttX turns off tickless and priority inheritance by default.** A capability derived
  from the build's configuration catches this. A capability written by hand would not.

## 4. Design

### D1 — Platform primitives: `nros/platform_sched.h`, `NROS_PLATFORM_SCHED_ABI 1`

A versioned optional section of the platform ABI. It adds primitives and removes nothing.
A shipped `nros_platform_sched_defaults.c` defines every function weakly with the "cannot"
answer, so an out-of-tree port links unchanged and behaves exactly as it does today.

```c
/* Park on the executor's wake object until an ABSOLUTE instant of
 * nros_platform_clock_ns()'s clock, in us. Returns SIGNALLED, EXPIRED or
 * YIELDED; -1 = cannot (the executor uses the relative park). */
int8_t nros_platform_wake_park_until_abs_us(void *w, uint64_t deadline_abs_us);
/* The same, also ended by a readable handle (POSIX/NuttX fds). */
int8_t nros_platform_wake_park_handles_abs_us(void *w, const int32_t *handles, size_t n,
                                               uint64_t deadline_abs_us);

typedef struct {
    uint32_t abi;                 /* NROS_PLATFORM_SCHED_ABI */
    uint64_t clock_resolution_ns;
    uint64_t clock_wrap_ns;       /* 0 = does not wrap in practice */
    uint64_t park_granularity_us;
    uint8_t  park_abs;            /* 2 exact, 1 late, 0 cannot */
    uint8_t  isr_signal;
    uint8_t  tickless;            /* this build */
    uint8_t  prio_inherit;        /* this build */
    uint8_t  deadline_sched;      /* a class with budgets and admission */
    uint16_t priority_levels;
} nros_platform_sched_caps_t;

/* A runtime mirror of the declared capabilities, for the conformance
 * check only. The build and the analysis read the descriptor (D3). */
const nros_platform_sched_caps_t *nros_platform_sched_caps(void);
```

Today's `nros_platform_wake_park_until_us` becomes the documented **length** form. The
mismatch between its name and its behaviour is resolved by documenting it, not by renaming
a symbol out-of-tree ports define.

Per port, `park_abs`:

| Port | `park_abs` | How |
| --- | --- | --- |
| POSIX (Linux), NuttX | exact | `sem_clockwait` on the absolute deadline (the port already builds one), and `timerfd` in the handle set |
| Zephyr | exact | `k_sem_take(K_TIMEOUT_ABS_US(d))` |
| ChibiOS | exact in effect | read the clock and arm an S-class wait (`chBSemWaitTimeoutS`) inside one `chSysLock()`; the `TIMEDELTA` floor is charged |
| bare metal | exact | compare timer armed to the deadline, then `wfi` |
| FreeRTOS, ThreadX | late | convert to ticks just before the block; the window shrinks to a few instructions inside the port but stays open. The board seam's wake timer (D2) closes it |

### D2 — The board seam: `nros/board_sched.h`

The board owns the interrupt wiring.

```c
/* The cycle counter: a board's own (DWT, PMCCNTR, CNTPCT). 0 Hz = none. */
uint64_t nros_board_cycle_count(void);
uint64_t nros_board_cycle_hz(void);
/* Arm a one-shot compare timer whose ISR calls
 * nros_platform_wake_signal_from_isr(w) at deadline_abs_us; the executor arms
 * it and then blocks untimed. -1 = none. */
int8_t nros_board_wake_at_abs_us(void *w, uint64_t deadline_abs_us);
```

- **Wake timer.** `nros_board_wake_at_abs_us` gives FreeRTOS and ThreadX exact releases with
  no absolute wait in the kernel, for example the R52 generic-timer compare on S32Z.
- **Cycle reader.** `nros::pass_probe::set_cycle_reader` and the C
  `rclc_set_timing_cycle_reader` (#7830) become this seam's runtime override. The board's
  counter is the default.

Board descriptor:

```toml
[board.sched]
cycle_counter = { name = "CNTPCT", hz = 40_000_000 }
wake_timer = "generic_timer_compare"

[board.net]
rx = { mode = "poll", period_us = 1000 }   # or { mode = "irq" }
```

**Interrupt rates.** A board interrupt row states its rate with ros-contract v0.3.72's
`ceiling` on each `measured.<target>.interrupts[]` row:

- `monitor`: an in-image counter checks the rate at run time (#7859);
- `{ enforce: defer }`: a throttle, coalescing or a budgeted bottom half;
- nothing: a stated rate only.

The release basis follows from that (D6).

### D3 — Capabilities as data: `[capabilities.sched]`

Each value is either stated in `nros-platform.toml` or **derived** from this build's kernel
configuration. A derived value is never written by hand.

```toml
[capabilities.sched]
park_abs = "late"            # exact | late | none
isr_signal = true
prio_inherit = { freertos_config = "configUSE_MUTEXES", nonzero = true }
deadline_sched = false       # Zephyr's tie-break is not a deadline class
tickless = { freertos_config = "configUSE_TICKLESS_IDLE", nonzero = true }
# Zephyr: kconfig CONFIG_TICKLESS_KERNEL; NuttX: CONFIG_SCHED_TICKLESS;
# ChibiOS: chconf CH_CFG_ST_TIMEDELTA > 0; ThreadX: TX_LOW_POWER_TICKLESS
```

**Gate `check-sched-capabilities`.** It builds each port's conformance image and asserts
that `nros_platform_sched_caps()` equals the declaration. One fact, two readers, checked
against each other.

### D4 — Event input per RMW transport: `[event_input]`

Each transport of an RMW descriptor states how an arrival reaches the executor:

```toml
[event_input]
udp    = { mode = "notify", from_isr = false }  # the stack's receive callback
serial = { mode = "poll" }                      # a task reads the UART
fd     = { mode = "waitable" }                  # a readable descriptor
```

**`poll` becomes an analysed task.** The mapper (D5) gives it a period P and a priority.
ros-contract needs no term of its own for it (241's review, proof `Check.poll_within` on
ros-contract main f972e9e): polls on a grid of period P, each at most Jp late, see an
arrival at t by a poll released in [t, t + P + Jp). The analysis charges it twice:

- **As a load.** The poll is a timer task with its own cost on its core. Its releases are
  proved, because the image's timer drives it.
- **As release jitter on the callback it releases.** That callback is a feed-forward hop
  (ros-contract #140, `meets_downstream`) with delivery d in [0, P + Jp + Rp], where Rp is
  the poll's own response up to the release. Its releases keep the input's period, with
  jitter grown by P + Jp + Rp and the least distance shrunk by the same.
  - If P + Jp + Rp reaches the input's least distance, one poll can release two arrivals.
    That is a burst: the callback states `bursts`, and only the all-jobs check judges it.
  - A callback that runs INSIDE the poll, with no separate release, is a timer path that
    samples the input (`reads:`), which the existing period-plus-jitter sampling hop
    already covers.

**Agreement test.** The runtime `readiness_source` must agree with the declaration.

**The arrival ceiling (#7859).** A subscription's arrivals are another node's rate. The
ceiling check reads the endpoint's `arrival_curve`. ros-contract v0.3.72 places the mode in
the platform file: `realization.nodes.<n>.arrival_ceiling.<sub|srv>.<e>` as `monitor` or
`{ enforce: defer | drop }`.

- **`monitor`.** Count arrivals per window, then report and react. The release basis is
  Monitored.
- **`enforce`.** Defer or drop arrivals beyond the curve, and count them. The release basis
  is Proved, with the mechanism as the premise.
- **Defer costs a queue wait.** It is bounded by the deferral queue, not by the input:
  q/rho behind a token bucket of rate rho, or q x m behind a `min_interarrival` m. The depth
  q is the subscription's QoS depth unless the enforcer states its own.
- **Overflow is loss.** An overflowing arrival is dropped and counted against
  `max_outage`. Both enforce forms are refused on a lossless topic.
- **A dropped service request.** A server has no `max_outage`, so a dropped request reads
  as a refused call. A ROS 2 service has no refusal reply on the wire, so the client sees
  no response: its call ends at its own timeout (`Promise::wait` returns timed out). The
  enforcer counts the drop, and the server reports it through the violation path, so the
  refusal is visible on the server side even though the client sees only a timeout.
  A client that states no `timeout` (rclcpp's default) would wait forever, turning a rate
  violation into a hang. ros-contract v0.3.72 guards this with the warning rule
  `ceiling-caller-untimed` (ros-contract main 7e8bcdf): after the platform file is
  applied, it reports each client in the contract that states no `timeout` for a server
  whose arrival curve is enforced by dropping or deferring.
- **Token bucket.** A bucket (rho, sigma) maps to period 1/rho and jitter
  (sigma - 1)/rho, since ceil((Delta + J)/T) <= sigma + rho Delta.

### D5 — The mapper: one strategy record per image

The mapper writes `build/nros/sched/<entry>.toml`. Codegen selects the strategy at compile
time, so unused paths are eliminated. The analysis reads the same record, so it charges
what the image actually does.

| Decision | Preference, best first | Timing term charged |
| --- | --- | --- |
| Release wake | exact absolute park > board wake timer > late absolute park > relative park | 0 / ISR latency / the stated window / `sleep_setup` |
| Wake quantum | tickless or a fine timer > tick | release jitter += park granularity (one tick when ticked) |
| Idle tick | tickless > periodic | the tick ISR as top-priority interference, C_tick per tick |
| Input per session | notify from ISR > notify > waitable > poll(P) | notify latency / ISR latency / P as input jitter + a poll task (P, C_drive_io) |
| Receive driver | IRQ > polled netif thread | the poll period as input jitter + its task |
| Scheduling class | fixed priority | deadline only once ros-contract certifies a deadline test (ruling 3) |

**Refusals (ruling 4).** An unmet stated requirement is handled by profile:

- **Default profile:** warn, and record the requirement in the strategy record.
- **`analysable` and `safety`:** stop the build with an `NROS_*` code and the reason. For
  example, a release-jitter bound below the tick on a ticked kernel.

### D6 — The analysis and the certificate

The analysis reads the strategy record:

- **`sleep_setup`:** 0 for an exact park, and the measured window for a late one.
  ros-contract's `overrides.<node>.sleep_setup` is stated at 0 **only** for ports that D1
  converted.
- **Release jitter:** += the wake quantum.
- **Interfering tasks:** the tick ISR, the poll task and a polled netif thread, with costs
  from the board profile.
- **Input behind a poll of period P:** release jitter of P + Jp + Rp on the callback the
  poll releases, plus the poll as a proved timer load (D4).

**Release basis for the format-5 certificate** (RFC-0154 D8a, 241's ruling of 2026-12-26).
A premise is **Proved** when it is a fact of this image's own configuration or hardware:

- a timer, the tick, periodic RMW work;
- a rate the image enforces (D2, D4).

A rate set outside the image is **Unproved**:

- a subscription, per-message RMW work, a service request, link traffic;
- an interrupt with only a stated rate.

It becomes **Monitored**, and enters the labelled result "assuming the monitored publisher
and interrupt rates", only when an in-image check watches its ceiling (D4, D2). A rate
enforced outside the image, by an XRCE agent or a zenoh router, gets no label for now. That
is revisited after #7859.

### D7 — Multi-CPU policies and dispatch lag

**Status:** the design was approved by the user on 2026-12-26 (ros-contract #151; its
proof plan at ros-contract main a5d99ab, §5, M10, P15). **Partitioned is the guaranteed
path.** Clustered FP (global = one cluster), affinity masks, and global EDF for reservations
follow under the Δ premise. Semi-partitioned is not planned. The proof of the lag count
stays with #151, after #30. The user's direction: keep the gap between
what the analysis assumes and what the platform does as small as possible. Each global
policy is either **configured** on the platform to match the analysis's assumption, or
covered by analysis that **charges** the platform's real behaviour. The ros-contract side
is 241's, and the lag's shape below is agreed with it.

**Capability.** A platform states which multi-CPU policies it can realise:

```toml
[capabilities.sched.smp]
cores = { kconfig = "CONFIG_MP_MAX_NUM_CPUS" }   # or stated; 1 = uniprocessor
policies = ["partitioned", "global_fp", "clustered", "apa"]
affinity = "mask"            # none | single | mask
clusters = [[0, 1], [2, 3]]  # global_fp: one cluster of every core
```

The lag itself is not a capability: it is a measured or argued platform cost, carried by
ros-contract as a `dispatch_lag` row in `measured.<target>`, per cluster, with the usual
provenance. The board timing profile states it under the same name.

- **partitioned:** each task pinned to one core; the uniprocessor analysis applies per core.
- **global_fp:** the m highest-priority ready tasks run on the m cores.
- **clustered:** global within a cluster of cores, partitioned across clusters.
- **apa:** arbitrary processor affinity, a mask per thread. This is what Linux push/pull
  balancing really implements.
- **affinity:** whether a task can be confined to one core or to a set of cores.

**The dispatch lag.** Δ is one bound per policy per cluster, the worst over its core pairs
(the clustered analysis does not track which core a job waits on, so per-pair numbers buy
nothing there; a per-pair table for APA is left out of v1). `partitioned` has no dispatch
lag: waking on a task's own core is release latency (`kernel_release_latency`). Δ is an
upper bound on the time from the moment the global policy
says a task should be running (it is among the m most urgent ready tasks) to the moment it
runs. Δ = 0 is the ideal the analysis assumes. Causes on real kernels include the
inter-processor interrupt, a core that does not reschedule until its next tick, a run-queue
lock, and a balancer that pushes or pulls work late. Its source is one of:

- **argued:** a bound read from the kernel's code, naming the path (for example, the IPI
  path's length);
- **measured:** observed on a target (Linux).

No platform with cross-core preemption gets Δ = 0 by configuration, since preempting
another core always takes an IPI or a push. A measured Δ is a **stated premise**, like a
measured WCET, not a labelled result (labelled results are for rates other parties
produce): the certificate lists it, and "guaranteed" holds only where Δ is `argued`.

**How the analysis charges it** (241, ros-contract #151; the count is what #151 proves).
Not as release jitter, which overcharges every interferer's window and undercharges a job's
own recurring lags, and not as a once-per-job blocking term. A lag period for task k starts
only at an event that makes k eligible for a CPU: its own release, or the release or
completion of a more urgent task of its cluster. So the interference term is
Δ · (1 + Σ over more urgent i of 2·η_i(R_k)), which no CPU absorbs.

**Knobs the mapper may set.** These realise a policy so the build can choose "configure to
match" before falling back to "charge the lag":

Checked against source on 2026-12-26 (the trees named in §3):

| Platform | Policy knobs | Notes |
| --- | --- | --- |
| Linux | `sched_setaffinity`, cpusets, `isolcpus` / `nohz_full`, `SCHED_FIFO`, the RT throttle (`sched_rt_runtime_us`) | global FIFO is APA through push/pull balancing, so its Δ is measured; pinning every thread gives partitioned (man pages, not kernel source) |
| Zephyr | `CONFIG_MP_MAX_NUM_CPUS` (`kernel/Kconfig.smp:41`), `CONFIG_SCHED_CPU_MASK` (needs `SCHED_SIMPLE`, `kernel/Kconfig:125`) + `k_thread_cpu_pin` / `k_thread_cpu_mask_enable` (`kernel.h:1226,1252`), `CONFIG_SCHED_IPI_SUPPORTED` (arch-selected, `Kconfig.smp:49`), `CONFIG_SCHED_IPI_CASCADE` (default n) | without IPIs another CPU reschedules only at its next interrupt, which the Kconfig help calls "arbitrarily far in the future", so global FP needs IPI support or is refused. With CPU masks and `SCHED_IPI_CASCADE` off, a thread preempted by a pinned one may wait while a lower-priority thread runs elsewhere, so APA needs `SCHED_IPI_CASCADE = y` or is refused |
| FreeRTOS SMP | `configNUMBER_OF_CORES`, `configUSE_CORE_AFFINITY` (default 0) + `vTaskCoreAffinitySet` (`tasks.c:3010`), `configRUN_MULTIPLE_PRIORITIES` (default 0, `FreeRTOS.h:405`) | with the default 0, tasks of different priorities never run together, so global FP needs `configRUN_MULTIPLE_PRIORITIES = 1`; the mapper sets it or refuses |
| NuttX | `CONFIG_SMP` (`sched/Kconfig:357`), `sched_setaffinity` / `nxsched_set_affinity` (`sched/sched/sched_setaffinity.c`) | — |
| ThreadX SMP | the `common_smp` build, `tx_thread_smp_core_exclude` (`common_smp/inc/tx_api.h:1151`) | an exclusion map per thread, so APA |
| ChibiOS | one kernel instance per core | multi-CPU refused until this row is checked against source (no local tree) |

These conditions are the proof's platform premises on ros-contract #151. A Zephyr build
with CPU masks and `SCHED_IPI_CASCADE` off is refused outright, not charged: no finite Δ
covers it, because the preempted thread waits for the other CPU's next scheduling event,
the same unbounded wait as a build without IPIs.

**What the mapper does.** It picks the policy the analysis certifies for the image. It
prefers settings that remove the lag or make it kernel-argued (for example, partitioning
by pinning, or IPIs on). Only then does it charge a measured Δ, recorded in the strategy record (D5). An image whose
policy needs a knob the platform lacks is an unmet requirement under ruling 4.

**Remaining:** #151's proof of the interference count, after ros-contract #30.

## 5. Use cases

- **S32Z, FreeRTOS on Cortex-R52, 1 kHz tick, polled NETC receive.**
  - CNTPCT is the cycle counter.
  - The board wake timer (generic-timer compare) gives exact releases before tickless lands.
  - `[board.net] rx = { mode = "poll", period_us = 1000 }` states the polling thread until
    interrupt-driven receive lands. The analysis then charges it instead of missing it.
  - The tick ISR is charged until FreeRTOS tickless mode 2 lands (#7852).
  - Measured inputs come from the board's own run: `pass-timing-probe` with
    `rclc_set_timing_cycle_reader` (PMCCNTR).
- **Drone, ChibiOS/ArduPilot.**
  - The S-class wait reads the clock and blocks inside one lock, so it is exact in effect.
  - The 32-bit 1 MHz `systime_t` wraps in about 71.6 min, so a park longer than half the
    wrap is chunked.
  - ArduPilot's own threads signal the wake (a thread signal), through `chBSemSignal` or
    `chCondSignal`.
- **L4, Linux.**
  - `timerfd` in the handle set gives an absolute park.
  - Event inputs with no ceiling check stay unproved; polled ones become explicit tasks.
- **AUO device stages.** Accelerator completion is ISR-signalled input (`from_isr = true`),
  charged ISR latency rather than a poll period.
- **zenoh over serial vs. lwIP UDP.** One backend has two transports with different event
  input (`poll` vs. `notify`), which is why `[event_input]` is per transport and not per
  backend.
- **The local backend.** A direct wake, with no input jitter beyond dispatch.

## 6. Related work

- **ROS 2 executor and chain analysis.**
  - D. Casini, T. Blaß, I. Lütkebohle, B. B. Brandenburg. Response-time analysis of ROS 2
    processing chains under reservation-based scheduling. ECRTS 2019.
    doi:10.4230/LIPIcs.ECRTS.2019.6
  - T. Blaß, D. Casini, S. Bozhko, B. B. Brandenburg. A ROS 2 response-time analysis
    exploiting starvation freedom and execution-time variance. RTSS 2021.
    doi:10.1109/RTSS52674.2021.00016
  - Y. Tang, Z. Feng, N. Guan, X. Jiang, M. Lv, Q. Deng, W. Yi. Response time analysis and
    priority assignment of processing chains on ROS2 executors. RTSS 2020.
    doi:10.1109/RTSS49844.2020.00030
  - H. Teper, M. Günzel, N. Ueter, G. von der Brüggen, J.-J. Chen. End-to-end timing
    analysis in ROS2. RTSS 2022. doi:10.1109/RTSS55097.2022.00015
  - X. Jiang, D. Ji, N. Guan, R. Li, Y. Tang, Y. Wang. Real-time scheduling and analysis of
    processing chains on multi-threaded executor in ROS 2. RTSS 2022.
    doi:10.1109/RTSS55097.2022.00013
  - H. Choi, Y. Xiang, H. Kim. PiCAS: new design of priority-driven chain-aware scheduling
    for ROS2. RTAS 2021. doi:10.1109/RTAS52030.2021.00028
- **Deterministic embedded executors.**
  - J. Staschulat, I. Lütkebohle, R. Lange. The rclc Executor (work in progress). EMSOFT
    2020. doi:10.1109/EMSOFT51651.2020.9244014
  - J. Staschulat, R. Lange, D. N. Dasari. Budget-based real-time executor for micro-ROS.
    arXiv:2105.05590, 2021.
- **Servers for aperiodic input.** These give the polling-task and arrival-ceiling designs
  their analysis.
  - B. Sprunt, L. Sha, J. Lehoczky. Aperiodic task scheduling for hard-real-time systems.
    Real-Time Systems 1(1), 1989. doi:10.1007/BF02341920
  - J. K. Strosnider, J. P. Lehoczky, L. Sha. The deferrable server algorithm. IEEE TC
    44(1), 1995. doi:10.1109/12.368008
  - L. Abeni, G. Buttazzo. Integrating multimedia applications in hard real-time systems
    (CBS). RTSS 1998. doi:10.1109/REAL.1998.739726
  - I. Shin, I. Lee. Periodic resource model for compositional real-time guarantees. RTSS
    2003. doi:10.1109/REAL.2003.1253249
- **Interrupt-driven vs. polled input.**
  - J. C. Mogul, K. K. Ramakrishnan. Eliminating receive livelock in an interrupt-driven
    kernel. ACM TOCS 15(3), 1997. doi:10.1145/263326.263335
  - J. H. Salim, R. Olsson, A. Kuznetsov. Beyond Softnet (NAPI). USENIX ALS 2001.
  - Y. Zhang, R. West. Process-aware interrupt scheduling and accounting. RTSS 2006.
    doi:10.1109/RTSS.2006.37
  - B. B. Brandenburg, H. Leontyev, J. H. Anderson. An overview of interrupt accounting
    techniques for multiprocessor real-time systems. JSA 57(6), 2011.
    doi:10.1016/j.sysarc.2010.05.011
- **Tickless kernels and deadline scheduling.**
  - S. Siddha, V. Pallipadi, A. van de Ven. Getting maximum mileage out of tickless. OLS
    2007.
  - J. Lelli, C. Scordino, L. Abeni, D. Faggioli. Deadline scheduling in the Linux kernel.
    SP&E 46(6), 2016. doi:10.1002/spe.2335

## 7. Migration

One port at a time. Today's behaviour is the declared default throughout, so nothing
changes for an image until its port or board states otherwise.

| Step | Work | Owner | Depends on |
| --- | --- | --- | --- |
| S0 | this RFC | wtf (139, 241 review) | — |
| S1 | absolute park (#7840): `platform_sched.h`, the defaults file, exact POSIX/NuttX/Zephyr/bare metal, late FreeRTOS/ThreadX, the ChibiOS S-class wait; the executor prefers it; a preemption-window test | wtf + 139 | S0 |
| S2 | `[capabilities.sched]` on every port, derived values, `nros_platform_sched_caps()`, `check-sched-capabilities` | 118 | S1 |
| S3 | RMW `[event_input]`, an explicit poll with a mapper-chosen period, the agreement test | 139 | S0 |
| S3b | the arrival-ceiling check, `monitor` and `enforce`, for subscriptions and interrupts (#7859) | wtf | ros-contract v0.3.72 tag |
| S4 | the board seam: cycle counter, `wake_at_abs_us`, `[board.net] rx`; first boards mps2-an385, S32Z (with ASI), a ChibiOS board | 118 + board owners | S1 |
| S5 | the mapper's strategy record, compile-time selection, `NROS_*` refusal codes by profile | wtf | S2, S3 |
| S6 | the analysis charges from the record, including a poll as a #140 hop (`Check.poll_within`) | wtf + 241 | S5 |
| S7 | tickless per port: FreeRTOS mode 2 on R52 (#7852), NuttX on QEMU boards, Zephyr confirmed, ChibiOS already | board owners | S2 |
| S8 | a validation lane: measured release jitter and input latency per port, asserted at or below the bound (QEMU on gate hosts; ASI hardware) | wtf + 175 | S6 |

**Out-of-tree ports keep working.** The defaults file answers "cannot" for every new
function, and every new descriptor key defaults to today's behaviour:

- `park_abs = "none"`;
- `[event_input]` unstated, which the mapper treats as today's runtime `readiness_source`
  answer, with the analysis gap reported.

## 8. Open questions

1. **Late-park window.** Should the late park's window (FreeRTOS, ThreadX) be measured per
   board by `pass-timing-probe`, or stated as a port constant? Measured is the default
   proposal.
