# Platform and RMW APIs

<!-- type: reference · level: 4 -->

nano-ros has two porting boundaries, and this page is the reference for
both. The **platform API** sits between nano-ros and a concrete OS, RTOS or
bare-metal target: each platform provides a clock, and optionally a heap,
threading and networking. The **RMW API** sits between nano-ros and a
concrete pub/sub transport ([The RMW API](#the-rmw-api), below). Both are
**internal**: user applications use the [Rust](rust-api.md), [C](c-api.md)
and [C++](cpp-api.md) APIs, not either vtable directly.

nano-ros separates the platform layer (clock, sleep, allocator,
threading, critical section, network, timer, …) from the rest of the
code via a **single canonical C ABI** of free `extern "C"` symbols.
Every supported port — POSIX, FreeRTOS, NuttX, ThreadX, Zephyr,
bare-metal Cortex-M, bare-metal RISC-V — implements the
same symbols against its host kernel. RMW backends, codegen output, and the
`nros-node` runtime all link against the ABI; nobody links against a
specific port's Rust crate.

## Canonical reference

The SSoT C headers in
`packages/platform/nros-platform-api/include/nros/` (`platform.h` +
`platform_net.h`, `platform_timer.h`, `platform_zephyr.h`, `platform_freertos.h`; Rust consumes committed bindgen output from them) are the source of
truth. Every symbol's brief, parameter docs, ownership rules,
blocking / non-blocking classification, and ISR-safe contract live in
the Doxygen compiled from those headers.

| Surface | Link |
|---|---|
| **platform ABI Doxygen** (canonical) | [HTML](../api/platform-cffi/index.html) · [headers](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-api/include/nros) |

Regenerating the Doxygen in the tree: see
[Internals → Build Commands](../internals/dev-env/build-commands.html#api-documentation).

This page does **not** duplicate the interface specification — read
the Doxygen for that.

## Surface

Three hand-written headers under
`packages/platform/nros-platform-cffi/include/nros/`:

| Header | Purpose |
|---|---|
| `platform.h` | Core kernel surface: clock, sleep, alloc + heap stats, threading, scheduler, time, yield, random, critical section, opaque wake primitive. |
| `platform_net.h` | Network surface: TCP/UDP/multicast socket helpers, endpoint resolution, IVC. |
| `platform_timer.h` | Periodic timer surface (`nros_platform_timer_*`). |

Every symbol has the prefix `nros_platform_`. A drift gate
(`scripts/check-platform-abi-mirror.sh`) walks each header and asserts
that the `unsafe extern "C" {}` mirror block in
`packages/platform/nros-platform-cffi/src/lib.rs` declares the same set —
no symbol can land in C without its Rust mirror, no Rust mirror can
declare a symbol without a C header decl. CI runs the gate on every
build.

## Capability groups

Within `platform.h`, the symbols are grouped by trait. Each group is
exported by one Rust trait + one C-port section + one drift-gate
match. Adding a capability means adding a row to **every** column.

| Capability | Rust trait | C section | Symbols |
|---|---|---|---|
| Clock | `PlatformClock` | `clock_ns` | `nros_platform_clock_ns` |
| Sleep | `PlatformSleep` | `sleep_ms` | `nros_platform_sleep_ms` |
| Alloc | `PlatformAlloc` | `malloc/realloc/free` | `nros_platform_alloc{,_realloc,_free}` |
| Threading | `PlatformThreading` | mutex/condvar/task | `nros_platform_{mutex,condvar,task}_*` |
| Critical section | `PlatformCriticalSection` | per-CPU interrupt mask | `nros_platform_critical_section_{acquire,release}` |
| Scheduler | `PlatformScheduler` | task hints | `nros_platform_scheduler_*` |
| Time | `PlatformTime` | wall-clock, and what it means (synced, which source, steps since boot) | `nros_platform_time_now_ns`, `nros_platform_wall_clock_state` |
| Yield | `PlatformYield` | cooperative yield | `nros_platform_yield_now` |
| Random | `PlatformRandom` | best-effort RNG | `nros_platform_random_*` |
| Wake | `PlatformThreading` (wake methods) | opaque binary-semaphore | `nros_platform_wake_{init,drop,wait_ms,signal,signal_from_isr,storage_size,storage_align}` |

`platform_net.h` covers TCP/UDP/multicast/IVC, and `platform_timer.h`
covers periodic timers. The shapes follow the same pattern: trait →
macro → header → drift gate.

## How a port is built

A port can be written in either of two ways. The choice is per-port
and not visible to consumers — both shapes resolve to the same
symbols.

### Path A — Rust trait + macro export

The Rust crate implements `PlatformClock`, `PlatformAlloc`,
`PlatformThreading`, … on a marker type, then invokes one of the
export macros:

```rust
use nros_platform_api::{
    PlatformClock, PlatformSleep, PlatformAlloc, PlatformThreading,
    PlatformCriticalSection,
    nros_platform_export, nros_platform_export_net, nros_platform_export_timer,
};

pub struct PosixPlatform;
impl PlatformClock for PosixPlatform { /* … */ }
impl PlatformSleep for PosixPlatform { /* … */ }
// … etc.

nros_platform_export!(PosixPlatform);
nros_platform_export_net!(PosixPlatform);
nros_platform_export_timer!(PosixPlatform);
```

The macros expand to the full set of `#[unsafe(no_mangle)] pub
extern "C" fn nros_platform_*` bodies forwarding to the trait calls.
This is what `nros-platform-posix` does today. It is also what the
bare-metal board crates (`nros-platform-mps2-an385`,
`nros-platform-stm32f4`)
use: there is no host kernel to write idiomatic C against, so the
single-task stub impls are written in Rust and exported via the macro.

### Path B — pure C port

The kernel-side ports (FreeRTOS, NuttX, ThreadX, Zephyr) write the
bodies directly in `src/platform.c`, `src/net.c`, `src/timer.c`
inside each `packages/platform/nros-platform-<rtos>/` directory. The Rust
side has no implementation file — the build script (or parent build
system: NuttX make, Zephyr west module) compiles the C
sources against the kernel's headers.

Pure-C bodies are the more natural fit when the kernel already speaks
C and ships C headers (`xSemaphoreCreate*`, `k_sem_*`, `tx_thread_*`):
the impl is one-to-one with the kernel call, no FFI dance through
Rust's calling convention. The shared crate
`nros-platform-critical-section` is the canonical example for a
single-symbol shim: the Rust side just calls the externs and registers
the result with `critical_section::set_impl!`.

## Design

Why the ABI is free symbols rather than a vtable, and why threading and
sockets stay per-RTOS while the scalar services are unified, is in
[Internals → Platform API design](../internals/platform/platform-api-design.html).

## Reference implementations

Each row is a complete worked example. The crate's `README.md`
walks the implementation; the source is the worked solution to
copy.

| Crate | Target | Source |
|---|---|---|
| `nros-platform-posix` | Linux / *BSD | [packages/platform/nros-platform-posix](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-posix) |
| `nros-platform-nuttx` | NuttX RTOS | [packages/platform/nros-platform-nuttx](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-nuttx) |
| `nros-platform-freertos` | FreeRTOS | [packages/platform/nros-platform-freertos](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-freertos) |
| `nros-platform-threadx` | Azure RTOS / ThreadX | [packages/platform/nros-platform-threadx](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-threadx) |
| `nros-platform-zephyr` | Zephyr RTOS | [packages/platform/nros-platform-zephyr](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-zephyr) |
| `nros-platform-mps2-an385` | Cortex-M3 (QEMU) | [packages/platform/nros-platform-mps2-an385](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-mps2-an385) |
| `nros-platform-stm32f4` | STM32F4 | [packages/platform/nros-platform-stm32f4](https://github.com/nano-ros-project/nano-ros/tree/main/packages/platform/nros-platform-stm32f4) |

The POSIX implementation is the canonical reference port.

## Writing a custom platform

- The task, step by step: [Add a platform](../extending/add-a-platform.md).
- Per-platform behaviour matrix:
  [Platform Differences](matrices/platform-differences.md).

## The RMW API

The RMW (ROS middleware) vtable is the porting boundary between nano-ros and
a concrete pub/sub transport. The backends in nano-ros's tree are listed
below; a backend in your own workspace is selected the same way.

### The vtable

The C vtable `nros_rmw_vtable_t` is the source of truth. Each function
pointer's brief, its parameters, its ownership rules (a borrowed buffer or a
caller-owned one), whether it blocks, its return codes and the lifetime of
loaned slots are in the Doxygen output, compiled from the header.

| Surface | Link |
|---|---|
| **rmw-cffi Doxygen** (canonical) | [HTML](../api/rmw-cffi/index.html) · [header](https://github.com/nano-ros-project/nano-ros/blob/main/packages/core/nros-rmw-abi/include/nros/rmw_vtable.h) |

To regenerate the Doxygen in the tree, see
[Internals → Build Commands](../internals/dev-env/build-commands.html#api-documentation).
This page does **not** duplicate the interface specification: read the
Doxygen for that.

### Backends in the tree

A backend is a package whose `package.xml` announces
`<nano_ros_provides kind="rmw" name="..."/>`, with an `nros-rmw.toml` beside
it. The build finds backends by that announcement, in nano-ros's tree and in
your workspace alike, so this table is generated from the tree's
announcements rather than typed. Each package's `README.md` walks its
implementation, and the source is the worked example to copy.

<!-- BEGIN GENERATED by scripts/gen-rmw-backend-list.py: rmw backends -->

| `rmw =` | Package | About | Links through |
|---|---|---|---|
| `cyclonedds` or `rmw-cyclonedds` | [`nros_rmw_cyclonedds`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/rmw/cyclonedds/nros-rmw-cyclonedds) | The Cyclone DDS RMW backend for nano-ros — full DDS/RTPS, used where a nano-ros node must speak natively to stock ROS 2 peers. | cargo crate `nros-rmw-cyclonedds-sys`, CMake target `nros_rmw_cyclonedds` |
| `local` | [`nros_rmw_local`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/rmw/local/nros-rmw-local) | The local-only RMW backend for nano-ros: every endpoint lives in the image, so it has no wire and links no network stack, and it keeps ROS QoS semantics. An image whose endpoints are all local selects it with `rmw = "local"`. | cargo crate `nros-rmw-local` |
| `uorb` or `rmw-uorb` | [`nros_rmw_uorb`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/rmw/uorb/nros-rmw-uorb) | The uORB RMW backend for nano-ros — PX4's in-process message bus. | CMake target `nros_rmw_uorb` |
| `xrce` or `rmw-xrce` | [`nros_rmw_xrce`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/rmw/xrce/nros-rmw-xrce) | The Micro XRCE-DDS RMW backend for nano-ros — client/agent transport for constrained targets that cannot host a full DDS stack. | cargo crate `nros-rmw-xrce-cffi`, CMake target `nros_rmw_xrce` |
| `zenoh` or `rmw-zenoh` | [`nros_rmw_zenoh`](https://github.com/nano-ros-project/nano-ros/tree/main/packages/rmw/zenoh/nros-rmw-zenoh) | The zenoh RMW backend for nano-ros (zenoh-pico on embedded targets). | cargo crate `nros-rmw-zenoh` |

<!-- END GENERATED rmw backends -->

The zenoh-pico shim is the canonical reference port.

### Writing a custom backend

- The task, step by step: [Write a custom RMW backend](../extending/custom-rmw.md).
- Coming from upstream `rmw.h`: [Internals → RMW API vs upstream](../internals/rmw/rmw-vs-upstream.html).
- Coverage against upstream `rmw.h`:
  [`docs/research/rmw-c-abi-coverage.md`](https://github.com/nano-ros-project/nano-ros/blob/main/docs/research/rmw-c-abi-coverage.md).

## Design background

- [RFC-0054: C header ABI single source of truth](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0054-c-header-abi-ssot.md) — why the C headers are canonical and Rust uses generated bindings
- [RFC-0034: platform layer split](https://github.com/nano-ros-project/nano-ros/blob/main/docs/design/0034-platform-layer-split.md) — the scalar / opaque-struct boundary (D2) and the allocation gate (D8)
