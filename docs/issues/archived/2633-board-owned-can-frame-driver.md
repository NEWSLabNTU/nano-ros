---
id: 2633
title: "No platform CAN frame interface: an application sending its own CAN / CAN FD frames picks a backend per platform with #if"
status: migrated
type: enhancement
severity: medium
area: [platform, zephyr, freertos, boards]
related: [rfc-0132, phase-560, 2573, rfc-0109, rfc-0080, phase-478]
found: 2026-11-16
github: 4012
migrated_to: https://github.com/NEWSLabNTU/nano-ros/issues/4012
---

**Remaining (2026-12-05):** the board-owned CAN frame driver itself (RFC-0132 is a draft; 61364bbd78 only gated the wrapper).

GitHub: NEWSLabNTU/nano-ros#4012

**Home: [phase-560](../../roadmap/phase-560-contract-revision-follow.md) W9**,
beside issue [2573](../2573-can-fd-e2e-profile-and-flexcan-helper.md) (GitHub
#3761): this is the portable layer under 2573's FlexCAN helper. Design:
[RFC-0132](../../design/0132-board-can-frame-driver.md) (Accepted 2026-11-17).

**Tracked by:** [phase-478](../../roadmap/archived/phase-478-island-developer-experience-findings.md) I47, owner the ASI port session (claimed 2026-11-23).

**Progress (2026-11-20):** W9.a-W9.e done (the header, bindings and mock;
the `zephyr` and `socketcan` backends; the device table and its carrier; the
delivery to `open(NULL)` on every road). W9.f (the `board` hook and the
consumer) is in progress: the weak fail-loud defaults and the link follow-up
(issue [2769](2769-zenoh-can-link-over-frame-driver.md)) are done; the RTD
strong symbols, the census mock and ASI's side are open.

**Status (2026-11-21):** the census host build links the CAN mock (RFC-0132
D6), so a C/C++ entry that calls the driver gets through its host census and
a consumer can set `[census] on_missing = "error"`. What remains open here:
the `s32z270-freertos` strong symbols over the vendor's real-time drivers
(blocked on the licence: no host here has the drivers), and the `"board"`
stack's hand-off of the `[canN]` name to the board package (deferred until a
board-stack consumer needs it). The issue stays open for both.

**Claim:** an earlier holder's claim on `issue-2633` expired unreported (59-99 h
without a renewal or a report); it was taken over on 2026-11-20.

## What is missing

The platform ABI has no CAN frame interface (`packages/drivers/` holds `ipc/`,
`net/`, `serial/`; the zenoh-pico CAN link carries the RMW, not application
frames). ASI sends control commands on CAN / CAN FD and chooses its backend in
`actuation_module/src/asi_common/include/platform/platform_can.h`:

- `zephyr_can.h` (`DEVICE_DT_GET(DT_CHOSEN(zephyr_canbus))`),
- `zephyr_can_udp_tunnel.h` (the FVP has no CAN),
- `freertos_can_socketcan.h` (POSIX; interface from
  `getenv("SAFETY_ISLAND_CAN_IFACE")`, format from `SAFETY_ISLAND_CAN_FORMAT`),
- `freertos_can_mock.h`, `freertos_can_stub.h`.

The chain needs `PLATFORM_*` defines, which is the main reason `asi_common`
still has them, and why the census cannot build a host image (ASI keeps
`[census] on_missing = "warn"`).

## Wanted

A board-owned CAN frame driver (`open`, `send`, `send_fd`, `fd_active`,
optional `recv`) selected per board or image, with the device named by a
board or image fact. The application keeps its encoder and frame layout.

## Plan

RFC-0132: one C ABI, `<nros/platform_can.h>`, authored as the source of truth
(RFC-0054) with committed bindgen output on the Rust side and a `PlatformCan`
implementer trait; a handle whose size is a committed header constant, asserted
by every backend. Backends `zephyr` (devicetree), `socketcan` (Linux, in
`nros-board-linux`), `board` (vendor driver through the board package) and
`mock` (host-process boards only), derived from the board's existing facts.
The device is named once per board stack (devicetree, `[image.<id>.can]
device`, or the D4 file's `[canN]`) and carried in `NROS_IMAGE_NET`, never
`getenv`. Work items with acceptance: phase-560 W9.a-W9.f. Implementation
waits for the RFC review.

## Deferred, with its trigger

A readiness callback from `recv` into the executor (RFC-0084) is not built:
both first consumers only send. The first consumer that receives CAN frames
designs it as an additive change to the header (RFC-0132 open question 2).
