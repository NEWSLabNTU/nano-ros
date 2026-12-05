---
id: 3105
title: "A deadline's grace SIGKILL lands mid-core-dump, so an abort reads as 137, \"alive at the deadline\""
status: open
type: bug
severity: high
area: [testing, gates, scripts]
related: [issue-2973, issue-1723, issue-1741, phase-488]
found: 2026-12-04
---

**Remaining (2026-12-05):** the deadline.sh copy for the runner image. The rclcpp boot check is fixed (54b87c8d60).

## What happened
`build::check::cpp-runtime` went red in a `ci gate` on a loaded host, in
`scripts/check-rclcpp-examples-boot.sh`'s own negative control, the same
two lines issue 2973 recorded:

```
selftest: an aborting example was NOT reported
check-rclcpp-examples-boot: selftest FAILED -- the classifier cannot be trusted
```

Issue 2973's fix was in the tree (`--preserve-status`, and 124 is no longer
read as booted). This was its other half. `coredumpctl info` on the control's
fake example (`/bin/sh …/aborts`, `kill -ABRT $$`) shows it took SIGABRT at
13:12:47 local time, and systemd-coredump finished the 26 KiB dump at 13:12:53:
6 s, which is the 3 s deadline plus the 3 s `--kill-after` grace. A process that
is writing its core dump ignores SIGTERM, so the deadline's TERM did nothing,
the grace SIGKILL landed mid-dump, and `timeout --preserve-status` returned
**137**. The classifier reads 137 as "ignored the TERM, so it was still
running", which means BOOTED. A real ported example whose create aborts
(`detail::require_created`) passes the same way on a host that slow.

Measured here, with a 3 GiB process that aborts:

| how it is stopped | status |
|---|---|
| `kill -KILL` while the dump is in progress | 137 |
| `timeout --preserve-status --kill-after=0.5s 1` | 137 |
| `timeout --preserve-status --kill-after=30s 1` | 134 |

`ulimit -c 0` does not help. With a pipe `core_pattern`
(`|/lib/systemd/systemd-coredump …`) the kernel ignores RLIMIT_CORE, and the
dump ran with the limit at 0.

The same run at the same head, `just check cpp-runtime` solo: 3 of 3 green.
The red needs the dump to outlast deadline plus grace, so it is flaky and
depends on load (RFC-0148 D4: an issue and a fix on main).

## Fix (the rclcpp boot check)
`scripts/lib/deadline.sh` gains the stop for a caller that reads a fired
deadline as SUCCESS:

- `nros_stop_pid <pid>` sends SIGTERM and waits up to the shared grace. At the
  grace it sends SIGKILL only to a process that is not dumping core. A process
  whose `/proc/<pid>/status` says `CoreDumping: 1` is waited for, up to
  `NROS_CORE_DUMP_CAP_S` (120 s), and then reports its own signal: 134 for
  SIGABRT. Measured on this kernel: a real 3 GiB abort showed
  `CoreDumping: 1` across about 0.9 s of its dump, rc 134.
- `nros_deadline_status <secs> <cmd>…` runs the command and stops it that way.

`check-rclcpp-examples-boot.sh` runs each example under
`nros_deadline_status` instead of `timeout`. Its selftest gains
`dumps_past_grace`, an example that ignores TERM, reports `CoreDumping: 1`
through a fake `/proc` (`NROS_DEADLINE_PROC`), and aborts only after the grace
SIGKILL would have landed. Mutation check: with the dump test removed from
`nros_stop_pid`, the selftest fails on exactly that case. The control now
takes about 18 s instead of 9.

## The class: a fired deadline read as success
Swept with `git grep -nE '\b137\b' -- scripts just` and every
`"${NROS_DEADLINE[@]}"` caller, plus the Rust deadline readers under
`packages/testing`:

- `scripts/check-rclcpp-examples-boot.sh`: reads 137 as booted. Fixed here.
- `scripts/dev/zenohd.sh` `nros_router_alive_after`: its own TERM-then-KILL
  reaper also reads 137 as "alive". It is the same hole, narrower, because the
  router must also be present and not a zombie at the deadline. **Not fixed
  here.** The runner image copies `zenohd.sh` alone into its build context
  (`scripts/ci/lib/image-context.sh`, golden
  `ci/docker/runner-context.golden/Dockerfile.golden`), so sourcing
  `deadline.sh` from it changes the runner image. That is a follow-up: copy
  `deadline.sh` in beside it and replace the reaper with `nros_stop_pid`.
  This issue stays open until that lands.
- `scripts/bench/threadx-linux-starvation.sh`,
  `scripts/check-hook-repo-side-effects.sh` and `scripts/ci/gate-host-lock.sh`
  read 124 and 137 as a hang, i.e. FAILURE. A crash that reads as a hang is
  still red, so they are not affected.
- Rust (`nros_tests::process::deadline`): no reader treats a SIGKILL as
  success.
