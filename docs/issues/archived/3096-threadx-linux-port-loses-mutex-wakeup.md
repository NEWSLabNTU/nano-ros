---
id: 3096
title: "The ThreadX fork's Linux port loses a mutex wake-up to its suspend signal, and a threadx-linux image wedges for good under CPU starvation"
status: resolved
type: bug
area: [threadx, platform, ci]
severity: medium
found: 2026-12-03
resolved: 2026-12-03
resolved_in: "ThreadX fork 92f2afb7 (nros-lp64-ulong): upstream b567428f cherry-picked"
related: [2896, 3017, 1750, 1237, 1769]
---

## What failed

Tier 1 on the nros12 release run (GitHub #5355):
`rmw_coordinate_truth::a_rows_entry_registers_its_nodes_at_runtime` killed a
threadx-linux C zenoh entry at the 10 s baked-locator budget. Its output ended
after the first spin, with no `nros: application complete`. The same tier,
re-run on a quiet host, passed.

## What it is

On newslab-118 the image of `workspace-c-threadx-linux-service-server` was run
pinned to one core beside 16 busy loops (`scripts/bench/threadx-linux-starvation.sh`).
A hung run's threads, under gdb with every signal passed through:

- the app thread, in `_tx_thread_shell_entry` → `_tx_thread_interrupt_disable`
  → `pthread_mutex_lock(&_tx_linux_mutex)`, then signalled into
  `_tx_linux_thread_suspend_handler` → `sigsuspend`;
- the timer "interrupt" thread, in `_tx_thread_context_save`, holding
  `_tx_linux_mutex` and waiting in `sem_wait(&_tx_linux_thread_other_wait)` for
  the suspend acknowledgement;
- the scheduler, in `_tx_thread_schedule` → `sem_wait(&_tx_linux_semaphore)`.

Upstream ThreadX describes and fixes this in
[b567428f](https://github.com/eclipse-threadx/threadx/commit/b567428f2a826fa24e78fc82f6a5dd46a87b079c)
(#754, "Stopped the Linux port losing a mutex wake-up to a suspend signal"):
glibc's contended-mutex wait re-arms its futex after a signal, the port's
suspend handler never returns to it, so the next unlock's wake-up goes to a
thread that will not act on it and every other waiter stays parked on a free
mutex. The fix waits with `pthread_mutex_timedlock` and retries every 1 ms. The
fork's pin, `36ce16ff`, predates it. Upstream fixed it by inspection and had
never seen this port deadlock; this is that deadlock, observed.

It is not the `/parameter_events` refusal the hung output ends with: every
solo run prints that line at first spin and then exits 0 in about 10 ms.

Not the 1750/1237/1769 class (a host library's thread entering a kernel
service): every thread here is the port's own. CPU starvation alone is enough.

## Measured

`scripts/bench/threadx-linux-starvation.sh`, 16 busy loops on core 5,
45 s deadline, each wedge confirmed from its log (a slow run still advancing
the tick is not one):

| image | wedged | slowest healthy run | host load |
| --- | --- | --- | --- |
| old pin `36ce16ff` (built from main 3b3dde5715) | 2 of 150 (one before `app_main`, one after the first spin) | 43.3 s | ~30 |
| `36ce16ff` + b567428f (`92f2afb7`) | 0 of 150 | 14.6 s | ~15–26 |

Earlier the same day the CI-built image wedged 4 of 40 (90 s deadline) and,
an hour later, 0 of 40. The rate follows host timing the bench does not
control, and 2 of 150 against 0 of 150 is not significant on its own (p ≈
0.5). The evidence for the fix is the gdb state matching upstream's diagnosis;
the counts only say the fix does not make things worse.

## Fix

The fork's `nros-lp64-ulong` patch line gains upstream b567428f, cherry-picked
with `-x` (`92f2afb7`), and the pin and `nros-sdk-index.toml`'s
`[source.threadx] ref` move to it. `book/src/reference/forks.md` is
regenerated (`scripts/gen-fork-deltas.py`).
