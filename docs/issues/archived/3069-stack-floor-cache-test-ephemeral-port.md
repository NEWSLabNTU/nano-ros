---
id: 3069
title: "The stack-floor compiler-cache test started its private sccache on a random port inside the ephemeral range, and threw away why it failed"
status: resolved
type: bug
severity: medium
area: [ci, testing]
found: 2026-12-01
related: [issue-3058, issue-3063]
---

## What happened

The full `just ci gate` for nros12's XRCE limit fix (#5169 at 7b3e398e33) was
red on 1 of 781 tests: `gate::check::pristine-checkout`. Inside its nested
`check fast` clone, `stack-floor-compiler-cache` failed after 2.2 s:

```
[FAIL] sccache would not start
```

The same gate passed in that run's own fast tier, and six parallel runs on an
idle host passed too. The release owner counted the red against this test.

## Why

`tests/stack-floor-compiler-cache-tests.sh` (issue 3058) starts a private
sccache server on `SCCACHE_SERVER_PORT=$((20000 + RANDOM % 20000))`.

**The port range.** On Linux the kernel's ephemeral range
(`/proc/sys/net/ipv4/ip_local_port_range`) is 32768-60999. Roughly 36 % of
those draws therefore landed inside it. Under a gate run's load, a port there
can already be the local end of some client socket. When that happens sccache
fails with:

```
sccache: error: Server startup failed: Address in use
```

**The lost evidence.** The script sent sccache's stderr to `/dev/null`, so the
gate printed only "would not start". The cause of the observed red cannot be
read back. The failure took 2.2 s, well inside sccache's startup timeout, and
`Address in use` is the failure sccache gives for a taken port. It fits, but
it is inferred, not proven.

A second, latent hazard: the script ran `--stop-server` on its port BEFORE
starting. On a port another sccache server held, that stops somebody else's
server.

## Fix

- **The port.** It is taken from BELOW the ephemeral range, where only an
  explicit listener can hold it, and confirmed free by binding it. If the
  range leaves no room below, the kernel assigns one (bind port 0, read it
  back).
- **The pre-start `--stop-server` is gone.** A free port has no server to
  stop.
- **The retry.** It happens ONLY on a proven bind collision, meaning sccache's
  own `Address in use`. It takes a fresh port each time and stops after 3
  attempts. Any other failure stops at once. Every attempt's stderr is
  printed, and so is the server's `SCCACHE_ERROR_LOG`.
- **A negative control in the test.** A port a listener holds must read as a
  bind collision, with sccache's reason kept.

## Verified

- The gate passes 7 of 7, including the new negative control.
- **Retry path:** attempt 1 was forced onto a held port. It printed
  `Server startup failed: Address in use`, then attempt 2 took a fresh port
  and all 7 checks passed.
- **Other failures:** with `NROS_TEST_SCCACHE=/bin/false` the gate fails on
  attempt 1, without retrying.
- **Under load:** the gate was run repeatedly beside a full `just ci gate`.
  The PR records the count.
