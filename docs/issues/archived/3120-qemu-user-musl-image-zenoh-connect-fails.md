---
id: 3120
title: "A linux-aarch64-musl image under qemu-user fails its one zenoh connect attempt with a router listening"
status: resolved
resolved: 2026-12-05
resolved_in: "the POSIX port reports a failed lock, wait or thread call with its error, once per site; the cause was QEMU user mode 6.2"
type: bug
area: [rmw-zenoh, linux, qemu]
found: 2026-12-04
related: [issue-3030, issue-2207, rfc-0144, phase-589]
---

## What happens

Measured on host 175 on 2026-12-04, during issue 3030's acceptance run
(#5492 at 123dbc2fa6). The workspace was
`packages/testing/nros-tests/fixtures/device_libs_ws`, built with
`nros build dl_bringup:device` against a copy of the Alpine 3.16.9 aarch64
sysroot (musl 1.2.3). The image was started with
`qemu-aarch64-static -L <sysroot> .../device_entry`.

The image boots, then fails to open its zenoh session about 3 ms after boot
and exits with status 156:

```
zenoh open: no session with tcp/127.0.0.1:7447 in one attempt (connect_timeout_ms=0) ... ConnectionFailed
```

The result was the same in all of these cases:

- with `rmw_zenohd` listening on `*:7447`;
- with the default locator;
- with `NROS_LOCATOR` set.

Since the session opens first, no node is constructed, so the image's runtime
path was not reached. That includes `dl_npu`'s call into the real vendor
library.

## What is known

- **The budget is 0 on every board.** The connect budget is the zenoh
  package's `zenoh.connect_timeout_ms` (issue 2207). Its builtin is `0`
  (`BUILTIN_ZENOH_CONNECT_TIMEOUT_MS`, one attempt, no retry), and
  `linux-aarch64-musl`'s board descriptor states no `[knobs.zenoh]`.
  - So a single failed attempt is fatal on every board, not just here. The
    budget is the same one a native Linux image starts with, where that one
    attempt connects.
  - What is unexplained is why the attempt fails under qemu-user with a
    router listening.
- **The same board worked before.** phase-589 W8.d (2026-11-29) ran dynamic
  Rust and C++ talkers on this board under `nros run` against the same Alpine
  sysroot, and they published. That run went through `nros run`'s qemu-user
  runner. This one started `qemu-aarch64-static` directly.

## To find out

1. **The documented runner.** Run the same image with
   `nros run dl_bringup:device`. If it connects, compare its environment and
   locator with the direct invocation.
2. **A connect budget.** State one, e.g.
   `[image.device.knobs.zenoh] connect_timeout_ms = 2000`. If retries succeed
   where the first attempt fails, the first attempt is racing something under
   emulation, for example a non-blocking connect returning `EINPROGRESS`.
3. **The connect syscall.** `strace -f` the qemu process, or use
   `qemu-aarch64 -strace`, to see what the guest's `connect` returns.

## Notes

The Alpine minirootfs has no `usr/include`. The acceptance steps that copied
the vendor header into it needed `mkdir -p "$T/usr/include"` first. That was
a mistake in the steps sent to 175, not in a provisioning script: no script
in the tree builds that sysroot.

The `.unprobeable` record 175 also hit, keyed on the source alone, is filed
separately and is in flight as GH #5499.

## Home

phase-589 (the `linux-aarch64-musl` board, RFC-0144) owns the board's runtime.

## Resolution (2026-12-05)

**Cause: QEMU user mode 6.2, not the network and not the connect budget.**
175's run used `/usr/bin/qemu-aarch64-static`, "qemu-aarch64 version 6.2.0
(Debian 1:6.2+dfsg-2ubuntu6.27)", from Ubuntu 22.04's `qemu-user-static`.
QEMU before 7.2 answers `FUTEX_LOCK_PI` with `ENOSYS`, as phase-589 W5
found. `nros run` refuses such a QEMU, naming the reason; starting it by hand
skips that check.

Evidence, from a static `linux-aarch64-musl` talker (`nros new --board
linux-aarch64-musl --lang rust`, then `nros build`) under `qemu-aarch64`
11.1.3, with `rmw_zenohd` listening:

- **The image publishes** with the builtin connect budget of 0 and the
  default locator, started directly rather than through `nros run`. So one
  attempt is enough under qemu-user, and no board needs a connect budget for
  it.
- **`-strace`: the zenoh open's first syscall is a mutex lock.**
  `futex(...,FUTEX_LOCK_PI,...) = 0` comes before `socket()`. Under 6.2 that
  call returns `ENOSYS`, so the open fails before any socket exists. That
  matches the ~3 ms failure above.
- **`connect()` is handled correctly.** It returns `EINPROGRESS` (errno 115),
  then `ppoll` and `getsockopt(SO_ERROR)` complete it. A non-blocking connect
  is not the cause.

**The defect was the report, not the run.** The POSIX port turned every
failed lock, wait and thread call into a bare -1 and dropped the error, so the
caller reported what it was doing: "zenoh open: ... ConnectionFailed".

`nros-platform-posix` now reports each such failure once per call site, with
the call and its error code (`nros_posix_report_failure`, one helper behind
`NROS_POSIX_REPORT`). This covers:

- the mutex calls: init, lock, trylock, unlock, destroy;
- the condvar calls: init, destroy, signal, broadcast, timed wait;
- the wake semaphore: init, destroy, getvalue, post, timed wait, and the
  `clock_gettime` behind that wait;
- the handle park's `pipe()`;
- `pthread_create`, except the EAGAIN its caller retries;
- `pthread_join`, `pthread_detach` and `pthread_cancel`.

`ENOSYS` from a priority-inheriting mutex names the missing PI futexes and
the QEMU 7.2 floor. There is no fallback to plain mutexes, because issue 1196
relies on priority inheritance. The ISR signal variants keep a bare -1, since
`fprintf` is not async-signal-safe.

Test: `c_port_posix::a_failed_mutex_call_reports_its_error_once`. It unlocks
a PI mutex the thread does not hold (EPERM from the kernel's PI path) and
checks that one line names the call and the code.

Not reproduced locally under 6.2 itself: fetching Ubuntu's 6.2 binary was not
done. The cause rests on 175's version, the syscall order above and phase-589
W5's measurement of 6.2's `FUTEX_LOCK_PI`.
