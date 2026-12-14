---
rfc: 0132
title: "A board-owned CAN frame driver: one C ABI, the backend derived from the board, the device named once"
status: Accepted
since: 2026-11
last-reviewed: 2026-11
implements-tracked-by: [phase-560]
supersedes: []
superseded-by: null
---

# RFC-0132 -- A board-owned CAN frame driver

**Status:** Accepted (2026-11-17, after the review revision of 2026-11-17;
the FD and bring-up revision for W9.b approved by the user the same day;
the phase-478 I53 amendment, a `udp` backend, accepted by the user
2026-12-14).
The mock rule is strict: QEMU and Renode count as hardware; an emulator mock
rule is added only if CI coverage needs it.
Opened for issue [2633](../issues/2633-board-owned-can-frame-driver.md)
(GitHub #4012); the portable layer under issue
[2573](../issues/2573-can-fd-e2e-profile-and-flexcan-helper.md)'s FlexCAN
helper (GitHub #3761). Work items: phase-560 W9.

## Summary

An application that sends its own CAN or CAN FD frames (an actuator command, an
island-alive heartbeat) has no nano-ros interface to send them through. Each
consumer writes one backend per platform and picks one with `#if`. This RFC
adds a small CAN frame interface to the platform layer: `open`, `send` (with an
FD flag), `fd_active`, an optional `recv`, and `close`. The C header
`<nros/platform_can.h>` is the source of truth (RFC-0054); the Rust side is
committed bindgen output plus a `PlatformCan` implementer trait. The backend
follows from facts the board descriptor already states, and the device is
named in exactly one place per board stack (RFC-0109 D2). The application
keeps its encoder, its frame layout and any end-to-end protection; nano-ros
moves bytes in frames and nothing else.

## Motivation

ASI, the reference consumer, sends control commands on CAN and CAN FD. Its
backend is chosen in `actuation_module/src/asi_common/include/platform/platform_can.h`:

| Backend | Selected by | Device named by |
| --- | --- | --- |
| `zephyr_can.h` | `PLATFORM_ZEPHYR` | `DT_CHOSEN(zephyr_canbus)` |
| `zephyr_can_udp_tunnel.h` | a Kconfig symbol (the FVP has no CAN) | Kconfig peer address and port |
| `freertos_can_socketcan.h` | `PLATFORM_FREERTOS_POSIX` | `getenv("SAFETY_ISLAND_CAN_IFACE")`, `SAFETY_ISLAND_CAN_FORMAT` |
| `freertos_can_mock.h` | `PLATFORM_FREERTOS_CAN_MOCK` | nothing (records frames) |
| `freertos_can_stub.h` | `PLATFORM_FREERTOS` | nothing (fails) |

That chain costs three things:

1. **The census cannot build a host image.** The chain needs a `PLATFORM_*`
   define, which only the board build supplies, so ASI keeps
   `[census] on_missing = "warn"` and its contract is not checked against the
   code.
2. **Run-time facts travel in the environment.** The SocketCAN interface and the
   frame format come from `getenv`, which RFC-0109 and the knob registry both
   refuse as a carrier: nothing records which value an image ran with.
3. **Every consumer re-solves it.** The L4 island needs the same thing on the
   S32K344 (issue 2573: CAN FD to CANHUB), and so will the next one.

The platform ABI has no CAN surface. `packages/drivers/` holds `ipc/`, `net/`
and `serial/`. The zenoh-pico CAN and ISO-TP links (RFC-0080, RFC-0083) carry
the RMW over CAN; they are not an interface an application can send its own
frames through.

## Design

### D1 -- Layers

The split RFC-0109 makes for networks holds here, unchanged:

- **Layer 1 (devices)** belongs to whoever owns the device (RFC-0109 D2):
  Zephyr devicetree (`can0`, `bus-speed`, `bus-speed-data`, `zephyr,canbus`)
  on `stack = "os"`; the host OS (`ip link set can0 type can bitrate ...
  dbitrate ... fd on`) on `stack = "host"`; and on `stack = "board"` the board
  package, from the `[canN]` table in its D4 file. Bring-up stays where
  RFC-0109 D10 put it (`nros-platform-zephyr/src/can_start.c` starts the
  chosen controller; a `"board"`-stack board package starts its own).
  On Zephyr, bring-up also decides FD: a controller takes
  `can_set_mode(CAN_MODE_FD)` only while stopped, so `can_start.c` sets it
  before `can_start()` when the node states a data-phase bitrate
  (`bitrate-data`, or the deprecated `bus-speed-data`), the image has
  `CONFIG_CAN_FD_MODE`, and the controller reports `CAN_MODE_FD` among its
  capabilities. It starts the `nros,can` chosen controller as well as
  `zephyr,canbus` (once, when both name one node).
- **The frame driver** (this RFC) opens a device that layer 1 brought up and
  sends frames on it. It sets no bitrate, starts no controller, and states no
  layer-1 fact anywhere.
- **The application** owns frame ids, payload layout, whether it sends classic
  or FD frames, and E2E protection (issue 2573's profile is a library over this
  driver, not a part of it).

### D2 -- The ABI: the header is authored, the Rust side is generated

RFC-0054 holds: **the C header is the single source of truth, and Rust consumes
committed bindgen output.** Nothing is generated from Rust.

- **The header** is authored at
  `packages/platform/nros-platform-api/include/nros/platform_can.h`, beside
  `platform_net.h`, and carved out for the same reason: a board with no CAN
  never includes it.
- **The Rust declarations** are generated by `scripts/gen-abi-bindings.sh`:
  `platform_can.h` joins the platform wrapper (`platform.h`, `platform_net.h`
  and `platform_timer.h` today), and its declarations land in the committed
  `packages/platform/nros-platform-cffi/src/generated.rs`. Every name carries
  the `nros_platform_` / `NROS_PLATFORM_` prefix, so the existing allowlist
  (`nros_platform_.*|NROS_PLATFORM_.*`) picks it up with no new pattern.
  `check-abi-bindings` (`gen-abi-bindings.sh --check`) regenerates into a temp
  dir and fails on a diff.
- **The definitions** a Rust backend exports come from a hand-written
  `nros_platform_export_can!` macro in `nros-platform-cffi`, driven by a
  `PlatformCan` trait in `nros-platform-api` (the implementer surface, as
  `PlatformSerial` and `PlatformIvc` are). `check-platform-abi-mirror` gains
  `platform_can.h` in `HEADERS_REQUIRE_MACRO`, so every header symbol must
  appear both in `generated.rs` (allowlist completeness) and in the export
  macro. The C backends (`zephyr`, `socketcan`, `board`) define the symbols
  directly and need no macro.

```c
/* <nros/platform_can.h> -- authored; the Rust side is bindgen output */
#define NROS_PLATFORM_CAN_FLAG_EXT     0x01u  /* 29-bit identifier */
#define NROS_PLATFORM_CAN_FLAG_FD      0x02u  /* CAN FD frame */
#define NROS_PLATFORM_CAN_FLAG_BRS     0x04u  /* FD bit-rate switch */
#define NROS_PLATFORM_CAN_SEND_WAIT_TX 0x80u  /* send: wait for TX completion */

typedef struct {
    uint32_t id;        /* 11- or 29-bit, per NROS_PLATFORM_CAN_FLAG_EXT */
    uint8_t  flags;
    uint8_t  len;       /* payload BYTES: 0..8 classic; 0..8,12,16,20,24,32,48,64 FD */
    uint8_t  data[64];
} nros_platform_can_frame_t;

/* Handle storage: a COMPLETE type whose size this header fixes (D2a). */
#define NROS_PLATFORM_CAN_OPAQUE_U64S 16u
typedef struct {
    uint64_t opaque[NROS_PLATFORM_CAN_OPAQUE_U64S];
} nros_platform_can_t;

/* `device` NULL = the image's device (D4). */
int8_t  nros_platform_can_open(nros_platform_can_t *can, const char *device, uint8_t want_fd);
int8_t  nros_platform_can_send(nros_platform_can_t *can, const nros_platform_can_frame_t *f, uint32_t timeout_us);
uint8_t nros_platform_can_fd_active(const nros_platform_can_t *can);
int8_t  nros_platform_can_recv(nros_platform_can_t *can, nros_platform_can_frame_t *f, uint32_t timeout_us);
void    nros_platform_can_close(nros_platform_can_t *can);
```

- **One send.** `send_fd` in the issue is `send` with
  `NROS_PLATFORM_CAN_FLAG_FD`; a separate entry point would be a second copy of
  the validation. A C++ and a Rust wrapper keep both names for the reader.
- **`len` is bytes, not DLC.** The backend maps bytes to the wire DLC. A length
  that is not a valid FD size is refused, never padded: padding is payload
  layout, which is the application's.
- **Errors are values.** `0` sent, and negative codes (`NROS_PLATFORM_CAN_E*`)
  for: invalid frame (id out of range, bad length, an unknown flag, BRS
  without FD), not open, FD not active (`NROS_PLATFORM_CAN_ENOFD`: an FD
  frame on a handle whose `fd_active` is false), queue full or timeout,
  bus-off, and not supported
  (`recv`, or `NROS_PLATFORM_CAN_SEND_WAIT_TX`, on a backend without it).
  `timeout_us = 0` never blocks.
- **What "sent" means.** `0` means the controller accepted the frame within
  `timeout_us`. With `NROS_PLATFORM_CAN_SEND_WAIT_TX` it means the frame left
  the controller (Zephyr's TX callback). A backend that cannot report
  completion returns "not supported" for that flag; it never downgrades the
  request to acceptance silently.
- **`fd_active`** is true only when the device was opened with `want_fd` and
  FD is active on the device (Linux MTU `CANFD_MTU`; Zephyr: the controller
  runs in `CAN_MODE_FD`, which bring-up set from devicetree, read back with
  `can_get_mode()`; on a `"board"` stack, a `[canN]` table that states a
  `dbitrate`). A backend that can tell at open that the device does not carry
  FD refuses `want_fd` there with `NROS_PLATFORM_CAN_ENOFD` (SocketCAN reads
  the MTU); the Zephyr backend opens and reports it through `fd_active`. Either
  way an FD send on a handle whose FD is not active returns
  `NROS_PLATFORM_CAN_ENOFD` and reaches no driver. Whether to want FD is the
  application's (D1): it is an `open` argument, not a configuration fact.
  This split is decided (user ruling, 2026-11-18), not open:

  | Backend | `open(want_fd)` on a device without FD | FD send, FD not active |
  | --- | --- | --- |
  | `zephyr` | opens; `fd_active` false | `NROS_PLATFORM_CAN_ENOFD` |
  | `socketcan` | `NROS_PLATFORM_CAN_ENOFD` (the MTU, read at open) | `NROS_PLATFORM_CAN_ENOFD` |
  | `mock` | `NROS_PLATFORM_CAN_ENOFD` (`set_fd_capable(false)`) | `NROS_PLATFORM_CAN_ENOFD` |

  Each cell is tested: `scripts/test/can-frame-zephyr.sh` (zephyr),
  `scripts/test/can-frame-socketcan.sh` (socketcan; the classic-interface
  cell in a private network namespace when no classic interface is given),
  and `nros-can-mock`'s `mock_roundtrip.rs` (mock).
  One case no backend can see: Zephyr's `zephyr,native-linux-can` driver in
  FD mode over a host interface with the classic MTU accepts an FD frame and
  drops it in the host write (Zephyr 3.7 and 4.4 log the error and return
  0). That is a `native_sim` test-bench limit, not an image's: give the host
  interface the FD MTU, as `scripts/test/vcan-setup.sh` does.
- **No allocation and no thread.** The handle is caller storage. `recv` polls
  or blocks the caller (open question 2).

### D2a -- How the caller learns the handle's size

A size the build writes per image into a generated header is the sizes-header
class: the per-build `nros_config_generated.h` that two feature shapes wrote
with different sizes (issue 1382), the per-build mirrors that went stale while
their gate compared zero pairs (issue 1792), and the probed `*_OPAQUE_U64S`
macros that had no compile-time check (issue 0472). This handle stays out of
that class:

- **The carrier is the committed header.** `NROS_PLATFORM_CAN_OPAQUE_U64S` is a
  literal in `platform_can.h`, the same on every build, board and road. It is
  ABI: changing it is a header edit, a `gen-abi-bindings.sh` run and a commit
  of both, which `check-abi-bindings` enforces. Rust reads it from
  `generated.rs`, never from a probe, and no build writes it.
- **Every backend proves its state fits.** A C backend states
  `_Static_assert(sizeof(struct <backend>_can) <= sizeof(nros_platform_can_t),
  "NROS_PLATFORM_CAN_OPAQUE_U64S too small for <backend>")` and the same for
  `_Alignof`; the Rust mock states `const _: () = assert!(...)` naming the
  macro. A backend whose state outgrows the storage fails to compile, at the
  backend, naming the constant.
- **The gate is `check-opaque-storage-guards`** (issue 0472), extended: the
  committed header joins its `EMITTERS`, the in-tree backend sources join its
  `GUARD_SITES`, and it learns `_Static_assert` as a guard construct. A new
  in-tree backend without the assert then fails the fast line. An out-of-tree
  `board` backend is outside the gate; the header ships
  `NROS_PLATFORM_CAN_STORAGE_FITS(type)` so its assert is one line.
- **16 u64s (128 bytes)** leaves headroom over the largest state the consumer
  backends carry (a Zephyr device pointer, a `k_sem` for TX completion, a
  receive `k_msgq` pointer and flags, on 64-bit `native_sim`). W9.a records the
  measured `sizeof` of each backend's state beside the constant.

  Measured (x86_64), kept beside the constant in `platform_can.h` as each
  backend lands:

  | Backend | State | `sizeof` | `_Alignof` | Recorded by |
  | --- | --- | --- | --- | --- |
  | `mock` | `HandleState` (`magic: u32`, `fd_active: u8`) | 8 | 4 | W9.a |
  | `socketcan` | `struct socketcan_can` (`magic`, `fd`, `fd_active`) | 12 | 4 | W9.c |
  | `zephyr` | `struct zephyr_can` (`magic`, `fd_active`, two filter ids, `dev`) | 24 (16 on 32-bit) | 8 (4) | W9.b |

### D3 -- Backends

| Backend | Boards | Device is | Lives in |
| --- | --- | --- | --- |
| `zephyr` | `platform = "zephyr"` (`stack = "os"`), `native_sim` included | a devicetree node: the `nros,can` chosen, else `zephyr,canbus` | `nros-platform-zephyr/src/can.c` |
| `socketcan` | `stack = "host"` boards that are Linux processes: `linux`, `freertos-posix`, `threadx-linux` | an interface name (`can0`, `vcan0`) | `packages/boards/nros-board-linux/c/can_socketcan.c` |
| `board` | `stack = "board"` (FreeRTOS / ThreadX / bare metal with a vendor driver) | a `[canN]` table in the image's D4 file | the board package (strong symbols over weak fail-loud defaults, as `nros_board_register_netif` is today) |
| `mock` | host-process boards only (D5) | ignored | `packages/drivers/can/nros-can-mock` |

- **`zephyr`** is Zephyr's `can_send()` / `can_add_rx_filter_msgq()` over the
  device. On the S32K344 and S32Z270 that device is the FlexCAN or CANXL
  controller, so issue 2573's "raw FlexCAN helper on Zephyr" is this backend
  on those boards, not a separate driver. `native_sim` is a Zephyr board and
  uses this backend over a `zephyr,native-linux-can` node pointed at the host
  interface (RFC-0080's setup), not SocketCAN directly. The backend sets no
  mode: FD is the controller's as bring-up left it (D1).
- **`socketcan`** is `PF_CAN` / `SOCK_RAW` / `CAN_RAW`, with
  `CAN_RAW_FD_FRAMES` when FD is wanted and the MTU allows it. It is
  Linux-only, so it lives in the board layer, the only layer allowed to be
  Linux-only: `nros-platform-posix` is named for a standard, and
  `check-posix-platform-purity` holds it to one (phase-401 W4; the gate's
  docstring names `nros-board-linux` as the home for Linux-only code).
  `nros-board-linux` is a Rust crate with no C today; W9.c gives it a `c/`
  directory and a `build.rs` (`cc`, `nros-cc-flags`), the shape
  `nros-board-freertos-posix` and `nros-board-threadx-linux` already have.
  Those two Linux-process boards compile the same file by its workspace path,
  as they compile `nros-board-common/c/` today: one source, no copy, and no
  Cargo dependency on `nros-board-linux` (which would bring
  `nros-platform-posix` into a FreeRTOS or ThreadX image). The purity gate
  does not list `PF_CAN`, `CAN_RAW` or `linux/can.h` today; W9.c adds them to
  its `FORBIDDEN` table, so a SocketCAN use in the platform crate is refused
  rather than only discouraged.
- **`board`** is the hook for a vendor stack nano-ros cannot ship (the NXP RTD
  FlexCAN driver on `s32z270-freertos`, GitHub #4015). The board package
  supplies the five symbols; the weak defaults return "not supported", so an
  image whose board supplies none fails at `open`, naming the board.
- **`mock`** records sent frames and replays queued receive frames, with a
  configurable FD capability, so an application's encoder can be tested on the
  host with no interface at all. It replaces each consumer's own mock.

ASI's UDP tunnel (CAN frames over UDP, for an FVP with no CAN controller) is a
consumer protocol, not a CAN backend: its wire format is ASI's. ASI supplies
it through the `board` hook of its own board package (open question 3).
*(Replaced by the phase-478 I53 amendment below, accepted 2026-12-14: a
`udp` backend in nano-ros.)*

### D4 -- Selection and the device: one table, one carrier per road

The rule is RFC-0103's, as `book-internals/src/pipeline/canonical-build-path.md`
states it: every fact has one authored home, every other copy is generated from
it, and every road reads the resolved answer. The first draft broke it with
three homes (`[board.can]` in the descriptor, an `[image.<id>] can` row, and
RFC-0109's `[can0] bitrate`) carried differently per road. This revision keeps
one.

**The backend is derived, never authored.** It follows from facts the
descriptor already states: `platform = "zephyr"` gives `zephyr`;
`[board.net] stack = "host"` on any other platform gives `socketcan`;
`stack = "board"` gives `board`. There is no `[board.can]` table and no
`driver` key to disagree with the platform. The one authored exception is the
mock (D5).

**The device is named in exactly one home, chosen by the board stack**
(RFC-0109 D2, the predicate that already decides where layer 1 lives):

| `[board.net] stack` | The device is named in | Its layer-1 facts live in | Stating it elsewhere |
| --- | --- | --- | --- |
| `"os"` (Zephyr, `native_sim` too) | the image's devicetree overlay in `os_config`: `chosen { nros,can = &can1; };`, default `zephyr,canbus` | devicetree (`bus-speed`, `bus-speed-data`) | `[image.<id>.can] device` is refused, naming the overlay |
| `"host"` | `[image.<id>.can] device = "vcan0"` in `system.toml` (or `[image_defaults.can]`) | the host OS (`ip link`) | a D4 file is already refused on a host board (RFC-0109 D4) |
| `"board"` | the image's D4 file (`os_config`): its one `[canN]` table, or the one marked `frames = true` when there are several | the same table: `bitrate`, `dbitrate` (RFC-0109 D4/D10) | `[image.<id>.can] device` is refused, naming the D4 file |

So the only new `system.toml` key is `[image.<id>.can]`. It names a device on a
host-stack board and selects the mock (D5); it never holds a bitrate, a
dbitrate or an FD capability. The `[canN]` table is RFC-0109 D4's own (its text
already reserves `[can0] bitrate` for that file); this RFC adds its parser rows
and the `frames` marker, nothing else.

**One carrier per road.** The resolved device travels, with the `[canN]`
layer-1 facts a `"board"`-stack package starts its controller from, in the
carrier RFC-0109 D4 already uses for every interface: `NROS_IMAGE_NET`
(RFC-0103 D10f), as a `can`-kind row. `nros configure` and `nros build` fold it
in `system_net::fold_board_net_files` beside the Ethernet rows, and the codec in
`nros-board-common/src/image_net.rs` stays the carrier's one reader and one
writer, with the new row kind. Per road:

| road | carrier | reader |
| --- | --- | --- |
| cargo | the `NROS_IMAGE_NET` `[env]` row in the generated `nros-cargo.toml` | `nros::main!` bakes it into `DeployOverlay::net`; the board decodes the `can` row at boot and hands the device to the backend for `open(NULL)` |
| cmake | the entry's `IMAGE_NET` argument (`NanoRosEntry.cmake`) | the same codec, asked at configure (`nros dev board net --format cmake` prints the device); a generated per-entry constructor stores it before `main` (`NanoRosCanImage.cmake`) |
| west | none from nano-ros: the fact's home is devicetree, which Zephyr carries itself | `DT_CHOSEN(nros_can)`, else `DT_CHOSEN(zephyr_canbus)`, in `can.c` |

No new environment variable, cache variable or Kconfig symbol is added, so no
road gains a carrier (issue 0460/0491's class). W9.e proves delivery the way
`canonical-build-path.md` asks: a non-default device name (`vcan7`) on each
road that carries one, read back from the built image. A non-NULL `device`
argument to `open` still works, for an application that names a second device
in code; the image's table names only the default.

ASI's `SAFETY_ISLAND_CAN_IFACE` becomes `[image.<id>.can] device`; its
`SAFETY_ISLAND_CAN_FORMAT` becomes the application's own `want_fd` argument
(D1: the frame format is the application's).

### D5 -- The mock never reaches hardware

`[image.<id>.can] driver = "mock"` is the one authored backend choice, and it
is legal only on a board that runs as a host process. **"On hardware" is
decided by the board descriptor, from RFC-0118 D4's facts:** a board is a
host-process board when its `[board.run]` states `host = true` and it has no
`[board.flash]` table (today: `linux`, `freertos-posix`, `threadx-linux`, and
`zephyr`, whose `west_board` is `native_sim`). Every other board counts as
hardware, a QEMU or Renode board (`[board.run] emulator = ...`) included,
because its image is the binary that gets flashed.

- **Refused at resolve.** `nros configure` and `nros build` refuse
  `driver = "mock"` on any other board, naming the board, the rule and the two
  descriptor fields read. The census builds a host image, so it may select the
  mock.
- **Refused at compile.** `nros-can-mock` is a host-only crate
  (`[package.metadata.nros] host-only = true`, as `nros-board-linux` is), and
  its `lib.rs` carries `#[cfg(target_os = "none")] compile_error!(...)`, so a
  bare-metal or RTOS cross build that reached it by any path stops there.
- **Absent at link.** The mock is the one backend not derived from the board
  (D4). It is linked only when the resolved `can` row says `mock`, so a
  hardware image has no mock symbols to resolve against.

### D6 -- What the build checks

- An image that names a CAN device on a board whose `links` lacks `can` is
  refused by `nros configure`, naming the board (RFC-0109 D3's link
  vocabulary). `freertos-posix` and `threadx-linux` gain `can` in their
  `links` (W9.c); `linux` and `zephyr` already state it.
- `[image.<id>.can] device` on an `"os"` or `"board"` stack, or a `[canN]`
  table on a host stack, is refused, naming the right home (RFC-0109 D9.6).
- `driver = "mock"` on a board that is not a host-process board is refused
  (D5).
- On a `"board"` stack, several `[canN]` tables with no `frames = true`, or
  more than one marked, are refused.
- The census builds a host image with the `mock` backend, so a consumer whose
  only `PLATFORM_*` dependency was its CAN chain can set `[census] on_missing`
  back to `error`. A C/C++ census host build is one C link with one Rust runtime archive
  in it, so the Rust mock cannot be a second; it links the mock's C twin
  (`nros-can-mock/c/census_mock.c`: `open` succeeds and ignores the device,
  `send` applies the header's frame check and drops the frame, `recv` has
  nothing queued), from `cmake/NanoRosCanImage.cmake` under
  `NROS_LEAF_CENSUS_HOST`, as an archive pulled only by an entry that calls
  the driver (2026-11-21).

## Amendment (phase-478 I53): a `udp` backend for an image with a network and no CAN controller

*Accepted 2026-12-14 by the user (PR #6531). Proposed 2026-12-12 for issue
#6198 and revised the same day after the board / frame-driver owner's review
and re-review. Where it and D3-D6 or open question 3 above disagree, this
amendment holds ("What this amendment changes above" lists each place).*

### Why open question 3's route does not hold

Open question 3 sent ASI's UDP tunnel through the `board` hook of ASI's own
board package. On the board it was written for, that hook does not exist. The
tunnel serves `fvp-aemv8r-smp`, a Zephyr board (`stack = "os"`), and D4
derives the `zephyr` backend for every Zephyr board. A Zephyr image that wants
the tunnel therefore shadows the `zephyr` backend with strong symbols of its
own and keeps `CONFIG_CAN` off so `can.c` is not linked: what ASI does today,
through three consumer Kconfig symbols (`CONTROL_CMD_CAN_TRANSPORT_UDP_TUNNEL`,
`..._PEER`, `..._PORT`) that no nano-ros check reads. That is the "every
consumer re-solves it" cost of the Motivation, on the board where it is
hardest to see.

The need is not ASI's. Any emulated board with a network and no CAN controller
(the FVP, QEMU `virt` machines, Renode platforms without a CAN model) has the
same wall, and a test rig on a board that does have a controller can want the
frames on the host instead of on a bus nothing listens to.

### A1 -- `udp` is the second authored backend

D4's rule "the backend is derived, never authored; the one authored exception
is the mock" gains a second exception:

```toml
[image.fvp_tap.can]
driver     = "udp"
peer       = "192.168.10.1"   # IPv4 literal; no resolver on the image
port       = 5555             # 1..65535: the peer's port
local_port = 5555             # optional, default `port`: the port the image binds
```

- **The key is D5's `driver`**, not a new `transport` key: one authored
  choice, one key, two legal values (`"mock"`, `"udp"`).
- **`[image.<id>.can]` is the one authored home** of `peer`, `port` and
  `local_port` (`[image_defaults.can]` as D4 allows). No knob row, no
  environment variable and no Kconfig prompt states them (A5).
- **Legal on a board that offers BSD sockets.** The board descriptor states
  it: `[board.net] sockets = "bsd"`, a new descriptor fact a board package
  sets when its network stack, as the board configures it, provides the BSD
  socket calls A2 is written against (`socket`, `bind`, `sendto`,
  `recvfrom`, `poll` or `select`, and `O_NONBLOCK` or the stack's
  equivalent). `driver = "udp"` on any other board is refused, naming the
  board and the missing fact. The first boards to state it are the Zephyr
  boards with a network (`CONFIG_NET_SOCKETS`), the Linux-process boards
  (`linux`, `freertos-posix`; the host kernel's sockets), and the lwIP
  FreeRTOS boards whose lwIP configuration sets `LWIP_SOCKET`
  (`mps2-an385-freertos`, `mps3-an536-freertos`, `s32z270-freertos`). It is
  not stated by the smoltcp bare-metal board (`mps2-an385`: no BSD layer),
  by the NetX Duo boards (`threadx-qemu-riscv64`, `threadx-linux`: NetX's BSD
  layer takes `nx_bsd_timeval` timeouts, so a port is its own work item) or
  by `nuttx-qemu` (untested). A board gains `udp` by stating the fact and
  passing A7's test, not by an edit to this RFC.
- **Not limited to boards without a controller.** Unlike the mock, the `udp`
  backend is a real transport: it reaches hardware only through the image's
  own network, and it moves frames rather than inventing them. D5's hardware
  rule stays the mock's alone.
- **The image's network is the device.** The backend opens one UDP socket;
  D1's layer 1 is the network's (RFC-0109), so the frame driver still starts
  nothing.

### A2 -- the backend

| Backend | Boards | Device is | Lives in |
| --- | --- | --- | --- |
| `udp` | `[board.net] sockets = "bsd"`, selected by `[image.<id>.can] driver = "udp"` | `peer:port` from the image's `can` row, bound on `local_port` | a new `can_udp.c` beside `packages/boards/nros-board-common/c/nros_board_can_unsupported.c` |

- **One portable C file over BSD sockets**, compiled on every board that
  states the A1 fact, with no per-stack `#if` beyond the include block. It
  needs the board's UDP, not `CONFIG_CAN`.
- **An object of the image, never an archive member**, by the rule of the
  2026-11-20 changelog entry: it must beat the weak defaults wherever both are
  compiled.
- **Opaque storage:** the socket descriptor, the peer `sockaddr_in`, the next
  sequence number, `fd_active` and the drop counters (A3), asserted with
  `NROS_PLATFORM_CAN_STORAGE_FITS` and recorded in D2a's table when it lands.

**`open`.** Creates the socket, makes it non-blocking and binds
`INADDR_ANY:local_port`. It does not wait for the link and does not send.
Failures: `socket` -> `NROS_PLATFORM_CAN_EIO`; `bind` with `EADDRINUSE` ->
`NROS_PLATFORM_CAN_ENODEV` (the device, a local port, is not available); any
other -> `NROS_PLATFORM_CAN_EIO`. `device` is ignored, as D4's mock ignores
it; a non-NULL `device` is not an alternative peer.

**Bring-up order.** Layer 1 (RFC-0109) brings the interface up; the backend
does not. On Zephyr, an image whose network is configured by `NET_CONFIG`
with `NET_CONFIG_NEED_IPV4` has an address before the application starts;
without it, or on a board whose stack comes up asynchronously, the
application's first sends can precede the route. Such a send returns
`NROS_PLATFORM_CAN_EAGAIN` (the D2 "queue full or timeout" code: try again)
for `ENETUNREACH`, `EHOSTUNREACH`, `ENETDOWN` and `EAGAIN`/`EWOULDBLOCK`
within `timeout_us`, never a hang and never `0`. So `open` succeeding means
the socket is bound, not that the peer is reachable.

**`send`.** One frame, one datagram (A3), to `peer:port`. Error mapping:

| Socket result | Return |
| --- | --- |
| whole datagram sent | `NROS_PLATFORM_CAN_OK` |
| `EAGAIN` / `EWOULDBLOCK` past `timeout_us`, `ENETUNREACH`, `EHOSTUNREACH`, `ENETDOWN`, `ENOBUFS` | `NROS_PLATFORM_CAN_EAGAIN` |
| `ECONNREFUSED` (an earlier datagram drew an ICMP port-unreachable) | `NROS_PLATFORM_CAN_EIO`; the socket stays open and the next send tries again |
| short write, or any other error | `NROS_PLATFORM_CAN_EIO` |
| `NROS_PLATFORM_CAN_SEND_WAIT_TX` set | "not supported": UDP has no completion to report (open question 1: never a silent downgrade) |

**`recv`.** Supported. `timeout_us = 0` never blocks, as D2 requires: one
non-blocking `recvfrom`, and `NROS_PLATFORM_CAN_EAGAIN` when nothing is
queued. Otherwise it waits with `poll` / `select` up to `timeout_us`. A
datagram is delivered only when **its source address and port equal
`peer:port`** and it passes A3's checks. Every other datagram is dropped and
counted by reason (wrong source, malformed, unknown version) in the handle,
and the backend logs the first drop of each reason through the nros log, so a
drop is never silent; `recv` then keeps waiting within `timeout_us`. An
`ECONNREFUSED` on `recvfrom` is consumed and counted, not returned, since it
reports a past send, not this receive.

Strict source matching assumes the image and the gateway see each other's
real addresses: a TAP or bridged network (the FVP's TAP is one). Behind a NAT
(QEMU's user-mode `slirp`), the gateway's datagrams arrive from the NAT's
address, so every one is dropped and counted as wrong-source; such a network
needs a host forward that keeps the source, or a TAP, and this RFC adds no
source-matching exception for it.

**FD.** A datagram carries any frame the header accepts, so `open(want_fd)`
always succeeds and `fd_active` reports `want_fd`. D2's table gains the row:

| Backend | `open(want_fd)` on a device without FD | FD send, FD not active |
| --- | --- | --- |
| `udp` | not applicable: the transport carries FD; opens, `fd_active` true | `NROS_PLATFORM_CAN_ENOFD` (opened without `want_fd`) |

Whether the far bus carries FD is the gateway's to refuse (A4).

### A3 -- the wire: one frame per datagram, versioned, sequenced

Every multi-byte field is little-endian. One datagram carries one frame:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 2 | magic `"NC"` (`0x4E 0x43`) |
| 2 | 1 | version, `1` |
| 3 | 1 | header flags; `0` in version 1, others refused |
| 4 | 2 | sequence number, per sender, wrapping |
| 6 | 2 | reserved, `0` |
| 8 | 4 | CAN id (11- or 29-bit) |
| 12 | 1 | frame flags (`NROS_PLATFORM_CAN_FLAG_EXT`, `_FD`, `_BRS`; `SEND_WAIT_TX` never on the wire) |
| 13 | 1 | `len`, payload bytes (D2's sizes) |
| 14 | `len` | payload |

- **Length is exact.** A datagram whose size is not `14 + len`, whose `len` is
  not a size D2 allows, or that fails `nros_platform_can_frame_check` is
  dropped and counted by the receiver, never padded or truncated.
- **The sequence number** lets the receiver count loss and reordering; the
  gateway reports both (A4), and the image's backend counts gaps on receive.
  The backend never retransmits.
- **The cost, stated.** ASI's tunnel sends its three command frames as one
  48-byte datagram, so a batch arrives whole or not at all. With one frame per
  datagram each frame can be lost on its own. That is CAN's own property (a
  frame is the unit a bus delivers or drops), the application's E2E (D1)
  already has to detect it, and a batch-atomic datagram would put the
  application's frame grouping into the driver. A batch flag is reserved
  (header flags) for a consumer that shows it needs one.
- **Versioning.** A receiver refuses an unknown magic or version and counts
  it. A later version may define header flags; version 1 refuses any.

### A4 -- the host gateway

`nros dev can-gateway --listen <addr>:<port> --image <addr>:<local_port> --can <iface>`
forwards between the A3 datagrams and a SocketCAN interface, both ways. It
sits under `nros dev` (the development/tooling namespace, beside
`nros dev relay`), not as a top-level verb: it is a test-bench tool, not part
of any image.

- **Addresses are stated, not learned.** `--listen` is the image's `peer:port`
  seen from the host; `--image` is where frames from the bus go, the image's
  address and `local_port`. So an image that only receives gets frames from
  the first one, and the gateway, like the image, drops and counts a datagram
  whose source is not `--image`.
- It refuses to forward an FD frame onto an interface with the classic MTU and
  counts it, rather than dropping it silently (D2's `native_sim` caveat).
- On exit, and on request, it prints the frames forwarded each way, the
  datagrams refused by reason, and the sequence gaps and reorderings seen.
- It is built in the CLI, as `nros dev relay` is; the test (A7) builds it in
  its build stage.

### A5 -- carriers: the one row, rendered per road

The `can` row of `NROS_IMAGE_NET` gains the driver value `udp` and the
`peer`, `port` and `local_port` fields; `nros-board-common/src/image_net.rs`
stays its one reader and writer. Per road:

| road | carrier | reader |
| --- | --- | --- |
| cargo | the `NROS_IMAGE_NET` row, as D4 | the board decodes it at boot and hands it to the store `nros_board_can_image.c` keeps |
| cmake | the entry's `IMAGE_NET` argument, as D4 | the per-entry constructor stores it, as D4 |
| west | Kconfig, rendered from the resolved row into `Kconfig.from-system-toml` | `zephyr/CMakeLists.txt` (which backend to link, A6) and `can_udp.c` (the peer and ports) |

**West.** The resolved `can` row is rendered into the generated
`Kconfig.from-system-toml`, the file west already takes every other
`system.toml` fact through, as four symbols the nano-ros module declares
**without a prompt**: `NROS_CAN_UDP` (bool), `NROS_CAN_UDP_PEER` (string),
`NROS_CAN_UDP_PORT` and `NROS_CAN_UDP_LOCAL_PORT` (int). With no prompt, an
`os_config` fragment cannot set them (Kconfig ignores such an assignment, and
the west application builder refuses `CONFIG_NROS_CAN_UDP*` in a fragment,
naming `[image.<id>.can]`). They are **not** registry knobs: a knob row would
derive an environment spelling, a `[image.<id>.knobs.can]` spelling and a
ladder rung, a second authored home beside `[image.<id>.can]` (RFC-0103's
one-owner rule; issue 0460/0491's class). `[image.<id>.knobs.can]` is
refused, naming `[image.<id>.can]`.

**This overturns one sentence of D4**, "No new environment variable, cache
variable or Kconfig symbol is added": the west road gains four Kconfig
symbols, each a rendering of the one row with no spelling of its own. No
environment variable and no cache variable is added. W9.e's delivery proof
applies: a non-default peer and ports, read back from the built image on each
road.

### A6 -- what the build checks, and what Zephyr links

- `driver = "udp"` on a board without `[board.net] sockets = "bsd"` is
  refused, naming the board and the fact (A1).
- `driver = "udp"` without `peer` and `port`, an unparsable `peer`, a port out
  of range, or `device` beside `driver = "udp"` is refused, naming the row.
- `peer`, `port` or `local_port` without `driver = "udp"` is refused.
- `[image.<id>.knobs.can]`, and `CONFIG_NROS_CAN_UDP*` in an `os_config`
  fragment, are refused (A5).
- **Zephyr's link switch** (`zephyr/CMakeLists.txt`):

  | | `CONFIG_CAN` off | `CONFIG_CAN` on |
  | --- | --- | --- |
  | `NROS_CAN_UDP` off | the weak fail-loud defaults (the `else()` branch issue #6201 added) | `can_start.c` + `can.c` |
  | `NROS_CAN_UDP` on | `can_udp.c` (in place of the weak defaults) | `can_start.c` + `can_udp.c` |

  `can_start.c` stays under `CONFIG_CAN` (bring-up is layer 1's, D1), so an
  image that keeps its controller for another user (the zenoh-pico CAN link)
  still starts it; `can.c` requires `CONFIG_CAN` **and not** `NROS_CAN_UDP`,
  so the five symbols have one strong definition. `NROS_CAN_UDP` depends on
  `NET_SOCKETS` and `NET_UDP`. Because a dependency can turn the symbol off
  under the rendered default, the module checks at configure: a resolved
  `can` row saying `udp` with `CONFIG_NROS_CAN_UDP=n` is a `FATAL_ERROR`
  naming the image and the unmet dependency, never an image that silently
  links no backend.

### A7 -- tests

- **Host loopback, a check script.**
  A new `can-frame-udp.sh`, the shape of
  `scripts/test/can-frame-socketcan.sh` and beside it, run by a `just linux
  test-can-frames-udp` recipe beside `test-can-frames`, whose build stage
  compiles `can_udp.c` into its probe and builds the CLI's gateway before the
  script runs. It is a check script, not a `matrix::CELLS` cell. In a private
  user + network namespace (`unshare -rn`, a vcan pair, nothing on the host,
  no sudo) it checks, with the image's `local_port` set apart from `port` (on
  one host the default `local_port = port` would collide with the gateway's
  listen port):
  - frames of each D2 size, classic and FD, EXT and BRS, in both directions;
  - a receive-only image getting frames;
  - loss and reorder counted from injected datagrams;
  - malformed and wrong-source datagrams dropped and counted;
  - `recv` with `timeout_us = 0` not blocking;
  - `ECONNREFUSED` mapping with no gateway listening.

  Where the kernel allows no unprivileged namespace or vcan, the check is
  reported NOT VERIFIED through `nros_check_unverified` (fatal under
  `NROS_CHECK_SKIP_STRICT=1`), never passed (issue 1758).
- **Zephyr link and delivery.** Two `native_sim` builds with `driver =
  "udp"`, one with `CONFIG_CAN=n` and one with `CONFIG_CAN=y`, each read back
  for one strong definition of the five symbols and for a non-default peer and
  ports (A5, A6).
- **Census and C++:** the census keeps the mock; `rclcpp::can::Bus` needs no
  change, since the backend is below the ABI.
- **Downstream proof:** ASI's FVP TAP image (`can-output-fvp-tap`) states the
  row; ASI deletes its tunnel sources, its three Kconfig symbols and its
  gateway; and the image passes its CAN output check. The FVP does not run in
  nano-ros CI, so that run is reported on the PR, not gated.

### What this amendment changes above

- D3 gains the `udp` row (A2). The sentence on ASI's UDP tunnel is replaced by
  this amendment.
- D4: "The one authored exception is the mock (D5)" becomes "the two authored
  exceptions are the mock (D5) and `udp` (this amendment)". "No new
  environment variable, cache variable or Kconfig symbol is added" gains the
  exception of A5's four promptless Kconfig symbols, renderings of the `can`
  row on west.
- D6 gains A6's refusals.
- The board descriptor gains `[board.net] sockets` (A1).
- Open question 3: a consumer backend still goes through its board package's
  `board` hook. `udp` is no longer a consumer backend; it is nano-ros's.

## Alternatives considered

- **Keep CAN in the application (status quo).** Every consumer writes the same
  five backends, and the census cannot build them. Rejected for the reasons in
  the Motivation.
- **Generate the C ABI from a Rust trait with cbindgen** (the first draft).
  Reverses RFC-0054, which made the headers the source of truth after the
  hand-kept Rust/C mirror drifted three times. Rejected.
- **`can_socketcan.c` in `nros-platform-posix` behind `#ifdef __linux__`.** The
  purity gate accepts a guarded line, but the crate's name is the claim the
  gate protects, and Linux-only code belongs in the board layer. Rejected.
- **A descriptor `[board.can]` table** (the first draft). A second home for a
  fact the board stack already locates, and a `driver` key that can disagree
  with the platform. Rejected for D4's derivation.
- **A per-build size for the handle** (an `nros_config_generated.h` macro
  probed from the backend). The sizes-header class (D2a). Rejected.
- **Ride zenoh-pico's CAN link.** RFC-0080 keeps that link self-contained in the
  vendored tree, and it carries zenoh's own framing; an application frame with
  a fixed id and layout (a CANHUB command) cannot go through it (open
  question 4).
- **A header-only C++ helper** (what ASI has, moved into nano-ros). It keeps the
  `#if` chain and still needs a platform define, so the census problem stays.
- **Zephyr only, for issue 2573.** It solves the K344 and leaves the SocketCAN,
  mock and FreeRTOS halves to each consumer again.

## Open questions (resolved in the 2026-11-17 revision)

1. **Send completion.** *Resolved:* acceptance by default;
   `NROS_PLATFORM_CAN_SEND_WAIT_TX` waits for completion where the backend
   reports it (Zephyr's TX callback in the first build). SocketCAN and the
   `board` hook return "not supported" for the flag until a consumer needs it
   (`CAN_RAW_RECV_OWN_MSGS` is the SocketCAN route then). Never a silent
   downgrade.
2. **Receive into the executor.** *Resolved, deferred by design:* polled or
   blocking `recv` only. Both first consumers only send. A readiness callback
   into the executor (RFC-0084) is additive to the header, and the first
   consumer that receives designs it; issue 2633 records that trigger.
3. **Consumer backends.** *Resolved:* only through the image's own board
   package's `board` hook. No named-backend registry, so the backend stays
   derived (D4). ASI owns its UDP tunnel, in its FVP board package.
4. **Sharing with the zenoh-pico CAN link.** *Resolved here; the rebase is
   owned by the RFC-0080 / RFC-0083 link work:* no rebase in this RFC. On
   `"os"` and `"host"` stacks the OS shares a device between the link and the
   frame driver (Zephyr RX filters, independent SocketCAN sockets), so both may
   open it. On a `"board"` stack, where a vendor driver may not share, an image
   whose RMW wiring and frame driver name the same `[canN]` is refused at
   configure. Rebasing the link onto this driver is a follow-up issue W9.f
   files against the link.
5. **Multiple devices.** *Resolved:* one default device per image. A second
   device is opened by name in code (`open("can1", ...)`). A keyed table
   (`[image.<id>.can.<name>]`, several `frames` markers) waits for a consumer
   that needs two defaults; the shape is additive.

## Changelog

- 2026-12-14 -- the phase-478 I53 amendment is accepted by the user (PR
  #6531). Implementation follows under issue #6198.
- 2026-12-12 -- phase-478 I53 amendment proposed (issue #6198): a `udp`
  backend, authored by `driver = "udp"` with `peer` and `port`, one frame per
  versioned and sequenced datagram, a `nros dev can-gateway` host tool.
  Revised the same day after the owner's review: legality by a new
  `[board.net] sockets = "bsd"` descriptor fact; the bound local port and
  source filtering on receive; the error mapping and bring-up order; the west
  road renders the one `can` row to promptless Kconfig (no knob rows);
  Zephyr's link switch keeps `can.c` and `can_udp.c` apart.
- 2026-11-22 -- issues 2787 and 2788. The weak fail-loud defaults are no
  longer one board's opt-in: `nano_ros_entry` compiles them into every entry
  on a board whose stack is not "host" (`nros_entry_can_defaults`, a
  per-entry TU naming the board, an object of the image), and the FreeRTOS
  and ThreadX RISC-V glue runners compile them on the cargo road
  (`nros_board_common::can_unsupported`). Every board that is neither host
  nor Zephyr had the gap (mps2-an385 in both forms, mps3-an536,
  rv-virt-threadx, NuttX); a host stack's SocketCAN and Zephyr's backend are
  never shadowed. `s32z270-freertos`'s own TU is removed. D6's mock is
  exported as `nros_link_can_census_mock(<target>)` and the metadata probe
  links it into every probe executable, so a node that calls the driver is
  probed as the census builds it.
- 2026-11-20 -- W9.f, first part: the `board` backend's weak fail-loud
  defaults (`nros-board-common/c/nros_board_can_unsupported.c`), compiled by
  `s32z270-freertos` through a TU that names the board. They are an OBJECT of
  the app on both roads, never an archive member: a weak definition in an
  object stops the linker searching archives for the symbol, so a board's or
  consumer's strong driver must be an object of the image too (the rule
  `nros_board_register_netif`'s overrides already follow). Open question 4's
  follow-up is issue 2769.
- 2026-11-20 -- W9.e landed: the device reaches `open(NULL)` on the cargo and
  cmake roads. The board hands it to a store apart from the backends
  (`nros-board-common/c/nros_board_can_image.c`), so a board that hands a
  device over links no backend by doing so. The cmake road's row in D4 is
  revised: a C entry has no Rust board to decode the row at boot, so the CLI
  decodes it at configure with the same codec and the entry compiles a
  constructor that stores the device; the codec stays the carrier's one
  reader.
- 2026-11-18 -- W9.d landed: `[image.<id>.can]` and `[canN]`, the `can` row
  of `NROS_IMAGE_NET`, and the D5/D6 refusals in `nros configure`. The
  FD-at-open split (D2's `fd_active` item) is recorded as decided by the
  user, with its per-backend table.
- 2026-11-17 -- revised for W9.b, approved by the user the same day. The
  first text decided FD at `open` on every backend and named no owner for a
  Zephyr controller's FD mode; on Zephyr neither holds. Now: `can_start.c` sets
  `CAN_MODE_FD` at bring-up from the node's data-phase bitrate and starts the
  `nros,can` chosen too (D1); the Zephyr backend's `open(want_fd)` succeeds and
  `fd_active` reports the controller's mode; an FD frame on a handle whose FD
  is not active returns `NROS_PLATFORM_CAN_ENOFD` on every backend (it was
  `NROS_PLATFORM_CAN_EINVAL`). W9.b's acceptance changed with it.
- 2026-11-17 -- W9.c landed: the `socketcan` backend. Until W9.d/e carry the
  image's device, its `open(NULL)` returns `NROS_PLATFORM_CAN_ENODEV`; a named
  device opens. `want_fd` reads the interface MTU at open, and
  `NROS_PLATFORM_CAN_SEND_WAIT_TX` returns "not supported" (open question 1).
  `check-opaque-storage-guards` now holds EACH in-tree backend to its own
  guard (`NROS_PLATFORM_CAN_STORAGE_FITS` or `_Static_assert` in C), not only
  the union of them. The purity gate refuses `PF_CAN`, `CAN_RAW` and
  `linux/can.h` in `nros-platform-posix` even behind an `#ifdef __linux__`.
- 2026-11-17 -- W9.a landed: the header, the bindings, the mock. Two codes
  beyond D2's list, both for `open`: `NROS_PLATFORM_CAN_ENODEV` (the device
  does not exist or is not ready) and `NROS_PLATFORM_CAN_EIO` (any other
  backend failure). The frame check is one `static inline` in the header
  (`nros_platform_can_frame_check`) that every backend applies; the Rust mock
  calls it through a compiled shim rather than restating it. An open handle
  must not move (a backend may keep a kernel object in it), so the Rust
  wrapper borrows its storage.
- 2026-11-17 -- accepted by the maintainer as revised, strict mock rule
  included; phase-560 W9 opens.
- 2026-11-17 -- revised after review: the header is authored and the Rust side
  is bindgen output (RFC-0054); SocketCAN moves to `nros-board-linux`; the
  handle is a complete type sized by a committed header constant, with a
  per-backend assert held by `check-opaque-storage-guards`; `[board.can]`
  removed, the backend derived, the device named once per board stack and
  carried in `NROS_IMAGE_NET`; the mock refused off host-process boards; the
  open questions resolved; work moves to phase-560 W9.
- 2026-11-16 -- created (Draft) for issue 2633 / GitHub #4012.
