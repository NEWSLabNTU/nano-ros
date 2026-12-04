---
id: 3120
title: "A linux-aarch64-musl image under qemu-user fails its one zenoh connect attempt with a router listening"
status: open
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
