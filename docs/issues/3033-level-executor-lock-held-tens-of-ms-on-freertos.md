---
id: 3033
title: "On FreeRTOS, the levels' shared executor lock is held for tens of milliseconds, so a level misses deadlines with nothing overrunning beside it"
status: open
type: bug
severity: medium
area: [executor, scheduling, real-time, freertos]
found: 2026-11-29
related: [phase-575]
---

## What happens

A FreeRTOS image with two levels has one executor, shared through its lock
(`nros::levels::LevelCore`, RFC-0108). A level waits on that lock for 6 to
46 ms at a time, even when neither level runs anything long. So a short
callback misses a deadline that its own work could meet many times over.

## Measured

On 2026-11-29, `mps2-an385-freertos` under QEMU (`-icount shift=auto`), 40 s
runs of `levels-cpp`:
- `load_capped` runs on `capped` (FreeRTOS priority 3, `real_time` 2000us/10000us,
  20 ms deadline, `warn`);
- `load_boot` runs on `background` (the boot level, priority 2, 5 ms deadline,
  `warn`), burning 100 us per 10 Hz release.

With `load_capped` burning only 100 us per release (`budget_idle.launch.xml`),
there is nothing to throttle and nothing long anywhere:

| level | callback burn | deadline | misses | median | worst |
| --- | ---: | ---: | ---: | ---: | ---: |
| `background` | 100 us | 5 ms | 132 of 217 releases | 21 ms | 46 ms |
| `capped` | 100 us | 20 ms | 159 | | |

Each load node prints its own burn time (`wall_us`), and that stayed near
113 us. So the measured callback time is spent outside the work.

## How it was probed

A temporary probe (since reverted) timed every take of the executor's lock,
`nros_platform_mutex_rec_lock`, and every take of zenoh-pico's FreeRTOS mutex,
`_z_mutex_lock`. It printed the waiting task whenever a take blocked for more
than 5 ms. In the idle run above:
- the executor lock: 90 waits by the boot level (`app`) and 144 by `capped`;
- zenoh-pico's mutex: none.

These numbers come from the idle image alone. The image with the 80 ms
overrun is not evidence here: its first build of phase-575 W5's server lowered
lock holders, which made its own, much larger stalls. Phase-575 W5 records
that defect and its fix.

Both locks are FreeRTOS recursive mutexes, which inherit priority. So this is
not a holder starved at a low priority: something holds the executor's lock
for tens of milliseconds in the normal course of a pass.

## What it is not

- **Not the budget server.** The idle run throttles almost nothing (19
  throttles in 40 s) and shows the same floor.
- **Not FreeRTOS-specific code in the runner.** Every port's boot level
  spins with `nros_cpp_spin_once` (a `PassMode::Shared` pass, which is meant
  to release the lock around each callback and around its park), and each
  other level with `nros_cpp_level_spin_once` (a band pass). Linux and NuttX
  run the same passes, and may hide the hold on faster CPUs. That is
  unmeasured.

## Not yet known

- Which part of a pass holds the lock that long: the prelude, the transport
  drive, the deferred releases, or the component ticks (`run_ticks_for`,
  which `spin_level_once` runs with the lock held). Each is a place to put the
  same probe.
- Whether the QEMU console (semihosting) stretches the hold. Every release
  prints a line.

## Why it matters

Phase-575 W5's acceptance is relative because of this. It was ruled on
2026-11-29: the other sched tasks keep the deadlines they keep without the
overrun. A level image on FreeRTOS cannot hold a deadline shorter than this
floor, whatever its own work costs.

## Related

- [phase-575 W5](../roadmap/phase-575-r5f-out-of-tree-board.md): the FreeRTOS
  budget server, whose test measures this floor in an idle run and judges
  against it.
- [RFC-0108](../design/0108-executor-preemption-levels.md): levels on
  one executor, and the lock released around callbacks.
