---
id: 3136
title: "A project's nros-sdk.lock holds one host's tool sha256, and a build on another host architecture is refused as drift"
status: resolved
resolved: 2026-12-06
type: bug
severity: medium
area: [cli, sdk, lock]
related: [rfc-0104]
found: 2026-12-06
---

## Seen

Reported as GitHub #5568 by a downstream project (the safety island) adding an
arm64 CI lane (`ubuntu-24.04-arm`; run 47545942326, job 145754456461).
`nros build` refused with "2 dependency drift(s) from the pin set":

- `arm-none-eabi-gcc 13.2-nros5`
- `qemu 11.0.0-nros8`

The project's committed `nros-sdk.lock` recorded both tools with the sha256 of
their `linux-x86_64` dists. The arm64 dists have different hashes. The lane
builds only for `freertos-posix`, which uses neither tool. The project dropped
its arm64 rows.

## Cause

`drift::tool_drift` compared a recorded sha256 with the current host's dist
only (`dist_for(host)`). The lock is one file shared by every host that builds
the project, and a `[tool.*]` row holds one sha256: whichever host last ran
`nros setup` wrote its own dist's hash. So on any other host architecture, a
lock at the right pin read as drift.

## Fix

A recorded sha256 is judged against every dist the index names for the
pinned version. A hash recorded on x86_64 and read on arm64 names the same
pin, so it is not drift. A hash that names no dist of the pinned version is
still drift on every host, and so is another version.

`nros update`'s tool loop uses the same check, so it no longer re-records a
tool on arm64 just because its lock row holds the x86_64 hash.

Not changed:

- The lock still holds one sha256 per tool. A `nros setup` on another host
  architecture rewrites that row to its own dist's hash, which shows up as a
  diff in the committed lock. Neither hash is refused anywhere now, so that
  diff is noise rather than a failure.
- The drift check still judges every tool in the lock, not only those the build
  uses. A lock row at a version the SDK no longer names is a real pin
  disagreement (RFC-0104 D4), whatever the build uses.

## Test

`orchestration::drift::tests::a_tool_hash_recorded_on_another_host_is_the_same_pin_not_drift`:

- a hash recorded on either host is accepted on both;
- an unknown hash is refused on both hosts;
- another version is refused.

Negative control: with the old comparison (this host's dist only) restored,
the test fails at its first cross-host assertion.
