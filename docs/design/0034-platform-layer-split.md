---
rfc: 0034
title: "Platform Layer Split & System-ABI Ownership"
status: Stable
area: platform-board-rtos
since: 2026-06
last-reviewed: 2026-11-14
implements-tracked-by: [phase-230, phase-593]
supersedes: []
superseded-by: null
---

# RFC-0034 — Platform Layer Split & System-ABI Ownership

> **Stable (2026-11-14, phase-555 W3).** D1 to D8 are built, with two
> exceptions tracked in [issue 2534](../issues/2534-platform-alias-bridge-not-unified.md):
> D3's single bridge (two `platform_aliases.c` remain, in `zpico-sys` and
> `nros-rmw-xrce`) and the `z_clock` funnel. The D6 table's Zephyr row was
> amended the same day: since issue 1324 nano-ros owns the Zephyr Rust heap.

## Summary

The platform layer owns **all** OS/kernel access (heap, time, sleep,
threading, sync, network, timer) behind a single canonical C ABI
(`nros_platform_*`, defined in RFC-0006 + [platform-c-abi.md]). Core and
RMW layers depend on that ABI and **never** touch the host kernel
directly. Today that boundary holds on POSIX and bare-metal but is
**bypassed on every RTOS** (FreeRTOS/ThreadX/Zephyr): vendored zenoh-pico
and the Rust `#[global_allocator]` call `pvPortMalloc` / `k_malloc` /
`tx_byte_allocate` directly, so the platform ABI's RTOS providers are dead
code. This RFC makes the boundary an enforced invariant, classifies which
services can be unified (scalar) vs which are constrained by opaque-struct
ABI (threads/sync/net), and mandates the **allocator** as the first
service to unify — which also yields the true unified heap stats that
[issue 0006] needs.

## Motivation / problem

Intended layering:

```
core (nros-node, runtime, codegen output)  ─┐
RMW  (zenoh-pico, xrce, cyclonedds, dust)   ─┼─► nros_platform_*  ─► one port per binary
                                             ┘     (link-time)        (posix/freertos/threadx/zephyr/…)
```

Reality (measured — see [issue 0006] + the Phase 230 audit). **Note (corrected
2026-06):** the `z_malloc` row below was an early snapshot; the phase-230
implementation found that only **FreeRTOS** actually compiled a vendored
`z_malloc`-defining `system.c` and so was the only real bypass. ThreadX (uses
zenoh-pico's generic `system/common`, no vendored `z_malloc`) and Zephyr (CMake
compiles `system/common` + `network.c`, **not** `system/zephyr/system.c`) were
already funneled through the alias TU. The corrected, post-phase-230 state:

| Service | POSIX / bare-metal | FreeRTOS | ThreadX | Zephyr |
|---|---|---|---|---|
| `z_malloc` (zenoh-pico) | → `nros_platform_alloc` (alias TU) | → `nros_platform_alloc` (1c: fork guard + memory-only alias) | → `nros_platform_alloc` (alias TU; already funneled, 1f) | → `nros_platform_alloc` (alias TU; already funneled, 1f) |
| Rust `#[global_allocator]` | (host) | → `nros_platform_alloc` (D6 provider) | → `nros_platform_alloc` (D6 provider) | zephyr-lang-rust → `k_malloc` (D6: framework owns it; native `sys_heap` stats) |

Concrete defects this creates:

- **Dead platform code.** `nros-platform-{freertos,threadx}`'s C
  `nros_platform_alloc` (and the would-be Zephyr equivalent) is never on
  the link path — a platform layer that exists but isn't used. False
  sense of a clean split.
- **A footgun (RESOLVED, phase-230 1f).** `nros-platform-threadx` shipped a
  `__attribute__((weak)) z_malloc → nros_platform_alloc`. The original framing
  ("silently shadowed by zenoh-pico's strong `z_malloc`") was inaccurate for
  ThreadX: nano-ros ThreadX uses zenoh-pico's generic `system/common`, which
  defines no `z_malloc`, so the weak was shadowed by the *alias TU*'s strong
  `z_malloc` (also → `nros_platform_alloc`) — i.e. ThreadX was in fact already
  funneled. The dead weak forwarder is removed; a `platform-aliases`-off
  ThreadX zenoh build now fails the link loudly instead of relying on a hidden
  fallback. (Verified: `objdump` shows `z_malloc → nros_platform_alloc` on a
  threadx-linux zenoh build.)
- **Duplicated bridge.** The `z_* → nros_platform_*` alias TU
  (`platform_aliases.c`) is copied per-RMW — once in `zpico-sys`, again in
  `nros-rmw-xrce`. The split should have *one* bridge the platform layer
  owns, both RMWs consume.
- **No unified heap accounting.** Because there is no single allocation
  funnel on RTOS, `nros_heap_used_bytes()` counts only the Rust side;
  zenoh-pico's C traffic is invisible ([issue 0006]'s open item).

The platform ABI itself is fine and mature (94 symbols, drift-gated, two
port shapes — RFC-0006). The gap is **enforcement**, not design.

## Design

### D1. The boundary is an invariant

`nros_platform_*` is the **sole** system boundary. No core crate, no RMW
crate (including vendored transport C), and no Rust `#[global_allocator]`
may call a host-kernel allocator/clock/thread/socket primitive directly.
Every such call resolves — at link time — to a `nros_platform_*` symbol
provided by exactly one port crate.

Consumers never depend on a *specific* port crate (no
`nros-rmw-zenoh → nros-platform-threadx` edge); they depend on the **ABI**
(the headers + the `extern "C"` mirror) and the final binary chooses the
port. This is already RFC-0006's link-time-resolution model; D1 just
forbids the bypass.

### D2. Service classification — scalar vs opaque-struct

The deciding constraint on *what can be unified* is ABI shape, not effort:

| Class | Services | ABI shape | Unify through `nros_platform_*`? |
|---|---|---|---|
| **Scalar** | alloc/free/realloc, sleep, clock, yield, random | `(scalar) → scalar` | **Yes, on every platform.** No struct layout to disagree on. |
| **Opaque-struct** | task, mutex, condvar, socket, endpoint | by-value `_z_*_t` whose layout is per-RTOS (`TX_THREAD*` embedded, `int fd`, …) | **Constrained.** A generic alias layout has a different by-value ABI than the vendor layout → pass-by-value mismatch → crashes (the documented ESP32/NuttX `lhu`-on-an-IP faults; see `nros-zpico-build/src/runner.rs` Phase 160 notes). |

**Rule:** scalar services MUST route through the platform ABI on all
platforms. Opaque-struct services MAY stay in the per-RTOS vendored
system layer; unifying them requires a *canonical* opaque layout plus a
`size_probe` `_Static_assert` (the pattern bare-metal/ThreadX net already
use), and is **explicitly out of scope** for the initial split. This is a
documented design boundary, not debt.

### D3. One bridge, platform-owned, category-gated

The `z_* → nros_platform_*` forwarder TU moves to a single
platform-layer artifact, consumed by both zenoh-pico and XRCE (retire the
duplicate `platform_aliases.c` copies). Emission is **per-category**:

- On platforms where the vendor system layer owns opaque services
  (FreeRTOS/ThreadX/Zephyr task+net), emit a **memory-only** (scalar)
  alias and leave task/net to the vendor — extends the existing
  `NROS_PLATFORM_ALIASES_SKIP_TASK` / net-gating precedent.
- The strong vendored scalar definitions (`z_malloc` etc.) are stripped
  behind a fork guard (e.g. `Z_FEATURE_NROS_PLATFORM_ALLOC`) so the alias
  wins instead of double-defining. The vendored zenoh-pico is already a
  fork carrying `ZENOH_*` accommodations; this is one more, scoped to the
  scalar functions.

> **Verified link-level reality (2026-06).** This bridge is **already
> active** on every platform where the alias TU compiles — POSIX,
> bare-metal, and **Zephyr** (disassembly: `z_malloc → jmp
> nros_platform_alloc`; the nano-ros Zephyr build does not even compile
> vendored `system/zephyr/system.c`), and presumably **ThreadX** (alias
> gated `!freertos` — verify with `objdump`). So the fork-strip above is
> needed **only on FreeRTOS**, where the alias TU is explicitly skipped and
> the vendored `system/freertos/system.c` `z_malloc → pvPortMalloc` is the
> genuine bypass. The static audit (issue 0006 / [phase-230] 230.0.1) could
> not see this routing; the real C-side worklist is much smaller than the
> 40-site grep implied — mostly FreeRTOS + the board-crate / Rust-allocator
> sites, not the RMW C path on Zephyr/ThreadX.

### D4. Allocator ownership + init contract

The platform port **owns and initializes the heap/pool** (ThreadX
`tx_byte_pool`, FreeRTOS heap region, Zephyr `k_heap`/`sys_heap`,
bare-metal `FreeListHeap`) before the first allocation. Init order is a
contract: *board/runtime platform-init → then any Rust or RMW allocation*.
The **C side** (zenoh-pico) always routes through `nros_platform_alloc`
(D3). The **Rust `#[global_allocator]`** is handled by D6 — it is a
binary-wide singleton that a framework may already own, so nano-ros
provides it only optionally.

### D6. The Rust global allocator is an optional, board-selected singleton

Rust permits **exactly one** `#[global_allocator]` per binary, and on many
targets the framework/runtime integration already installs it
(zephyr-lang-rust → `malloc`; esp-hal → `esp-alloc`; `std` → system). That
is a *different* concern from the platform ABI: the allocator is owned by
whoever owns the binary's boot/runtime, not necessarily by nano-ros.

So nano-ros provides its `#[global_allocator]` **optionally**, behind a
feature the **board/platform crate selects** (it knows whether a framework
already claims the slot):

| Platform | Framework allocator? | nano-ros `global-alloc` | Rust heap owner |
|---|---|---|---|
| bare-metal (MPS2 / STM32F4 / ESP32-bare) | no | **on** → wraps `nros_platform_alloc` | nano-ros |
| FreeRTOS (nros-board) | no | **on** → wraps `nros_platform_alloc` | nano-ros |
| ThreadX | no | **on** → wraps `nros_platform_alloc` | nano-ros |
| Zephyr | no — zephyr-lang-rust's `CONFIG_RUST_ALLOC` is **refused** at configure (`zephyr/CMakeLists.txt`, issue 1324) | **on** → wraps `nros_platform_alloc` (`nros-platform[platform-zephyr]` turns on `global-allocator`) | nano-ros |
| esp-hal | yes (esp-alloc) | **off** | framework |
| native / POSIX | yes (`std`) | **off** | `std` |

When **on**, nano-ros's allocator wraps `nros_platform_alloc`/`_dealloc`
→ one funnel for C + Rust. When **off**, nano-ros installs nothing and the
framework owns the Rust heap. The feature MUST be off wherever a framework
allocator is linked (a double `#[global_allocator]` is a compile error);
the board crate is the single point that enforces this, and a `just check`
assertion can guard against two providers landing together. nano-ros
**never patches a framework's allocator** to reroute it — it simply yields
the slot.

This means the platform ABI (`nros_platform_*`) is the layer boundary; the
Rust global allocator is a runtime-integration detail layered on top, not
part of the platform contract.

### D7. Heap stats are two-mode (follows D6)

- **nano-ros owns the allocator** (D6 on): a single funnel through
  `nros_platform_alloc` → instrument once → **exact, source-attributable**
  C+Rust total.
- **Framework owns the allocator** (D6 off): `nros_platform_alloc` counts
  the C (zenoh-pico) side; the **true unified total** comes from the
  platform-native heap query (Zephyr `sys_heap` runtime stats, FreeRTOS
  `xPortGetFreeHeapSize`, …) — both allocators share one kernel heap, so
  the native query is exact without nano-ros owning the Rust allocator.

Either way [issue 0006] is resolved: exact where nano-ros owns the
allocator, native-query elsewhere. The doc records which mode each platform
is in.

> **Amended (2026-11-14).** Zephyr moved from the second mode to the first
> with issue 1324: a Zephyr image's Rust `alloc` goes through
> `nros_platform_alloc`, the rlsf arena sized by
> `CONFIG_NROS_ZEPHYR_HEAP_SIZE`, so one funnel counts C and Rust there too.
> Before that, the framework allocator was libc `malloc`, a second heap that
> neither the boot record nor `mem-report` could see.

### D8. Enforcement gate

A **no-direct-kernel-call** lint (`scripts/check-no-direct-kernel-alloc.sh`,
wired into `just check`): fail the build if any non-port crate references
`pvPortMalloc`/`vPortFree`/`k_malloc`/`k_free`/`tx_byte_allocate`/
`tx_byte_release`/`heap_caps_*` (and, later, the thread/sync primitives)
outside the platform port that legitimately defines the `nros_platform_*`
symbol. Advisory while the inventory is migrated; flips to hard-fail when
the worklist is empty. This keeps the boundary from re-rotting.

### D9. An unstated Zephyr heap is the RAM the image leaves free

> **Ruled 2026-11-30 (user), built in [phase-593].** Closes
> [issue 3055](../issues/3055-zephyr-rust-default-heap-overflows-small-ram.md).

D4 says the port owns and initializes the arena. Through 2026-11 the Zephyr
arena was a fixed `.bss` static whose size was a Kconfig arm chosen from the
image's capabilities (64 KiB C/C++, 128 KiB Rust, 112 KiB with parameter
services, 192 KiB with lifecycle, plus derived per-node terms). The arm is a
DEMAND: what the image was measured to need, plus headroom. It does not
depend on the board, so a board with less RAM than the in-tree ones overflows
at link on its first image. Every small-RAM board patched that by hand with
`[knobs.memory] heap_bytes`, and an out-of-tree board inherits none of those
patches.

On Zephyr, when nothing states the heap's size:

1. **The arena is the rest of RAM.** At boot the port initialises the rlsf
   arena from the end of the highest allocated section in the `zephyr,sram`
   region, aligned, to the SRAM end. That is the RAM the link left unused,
   on any board. It is Zephyr libc's computation for
   `CONFIG_COMMON_LIBC_MALLOC_ARENA_SIZE=-1`
   (`lib/libc/common/source/stdlib/malloc.c`) with one correction: libc
   starts at `_end`, and on a board that runs from SRAM (s32z270) the
   linker's `.last_section` marker is allocated at `_end`, inside RAM
   ([phase-593] W0).
2. **The derived demand is a link-time floor.** The arm, with its derived
   per-node and per-machine terms, keeps its meaning and becomes
   `NROS_MEMORY_HEAP_FLOOR`. A linker `ASSERT` refuses an image whose free
   RAM is below it, naming `heap_bytes` and both numbers. The failure moves
   from "overflowed by N bytes" to "the heap this image needs does not fit",
   at the same step, and it never moves to run time.
3. **The span stays visible.** `mem-report` and the sizing descriptor read
   symbols, so an arena set up at boot is invisible to them unless it says
   what it is. The image carries the floor as a symbol, and the arena span
   follows from `_end` and the SRAM end, which are in the ELF. Both tools
   report "statics, floor, arena", so the question "how much RAM does this
   image need" is answered by statics plus floor, never by "all of it". The
   boot record prints the span the arena actually got.
4. **The end of RAM must be free.** The arena is taken only where the link
   placed nothing above `_end` in the SRAM region. A board whose end of RAM is
   already claimed (a stack, a `noinit` or no-cache region, an Xtensa
   `_heap_sentry` layout) is refused at build, never written over. The same
   check runs post-link on every in-scope board.
5. **libc gets a fixed arena.** Zephyr's libc defaults to `-1` too, and two
   arenas cannot both be the rest of RAM. libc malloc still serves C++ `new`
   and picolibc itself, so its fixed size is MEASURED (peak libc use, zenoh
   and Cyclone, C and C++, native_sim and mps2) before it is chosen. An
   undersized libc arena fails at run time, which is worse than the link
   failure this decision removes.

Stated sizes keep today's behaviour: `[image.<id>.knobs.memory]
heap_bytes`, a board's `[knobs.memory]`, `CONFIG_NROS_MEMORY_HEAP_BYTES` or
the environment give a fixed static of that size, and a stated size below the
floor is warned about as before. These targets keep the fixed static:
`native_sim` (`ARCH_POSIX` has no `_end`-to-SRAM-end range), MMU targets and
`USERSPACE` builds, whose memory partitions the fixed static already fits.

Not in scope: FreeRTOS, ThreadX and bare metal keep their own sizing (D4).
The executor's backing static is unchanged; it is part of the statics the
arena follows.

## Decision

1. **C-side funnel first** (the starter): route zenoh-pico `z_malloc`/
   `z_free`/`z_realloc` through `nros_platform_alloc` on all RTOSes (D3) —
   guard the vendored defs, emit the memory-only alias.
2. **Rust global allocator is optional** (D6): nano-ros installs its own
   `#[global_allocator]` (wrapping `nros_platform_alloc`) only where no
   framework already claims the slot, board-selected. Never patch a
   framework allocator.
3. **Stats are two-mode** (D7): exact single-funnel where nano-ros owns the
   allocator; platform-native heap query where the framework owns it.
4. **Scalar services next** (sleep/clock/random): same C-side treatment.
5. **Opaque-struct services scoped out**: documented as the per-RTOS
   boundary; revisit only behind a canonical-layout + static-assert effort.
6. **One bridge**: dedupe zenoh/XRCE alias TUs into a platform-owned shim.
7. **Gate it**: the D8 lint prevents regression.

Work breakdown: [phase-230].

## Implementation status (2026-06)

Tracks what [phase-230] has landed against the decisions above.

| Decision | State | Where |
|---|---|---|
| D1 boundary invariant | **enforced** for the nros-owned surface | D8 gate hard (below) |
| D2 scalar vs opaque classification | **documented** | [platform-c-abi.md] §opaque-struct boundary |
| D3 one category-gated bridge | **alloc funnel complete across RTOSes**; one-bridge dedup and `z_clock` open, [issue 2534](../issues/2534-platform-alias-bridge-not-unified.md) | POSIX/bare-metal/ThreadX/Zephyr via the alias TU; FreeRTOS via 1c (fork guard + memory-only alias). Sleep/clock/random (Wave 2) + the zpico/xrce alias-TU dedup (Wave 3) remain |
| D4 alloc ownership + init contract | **landed** (FreeRTOS/ThreadX/POSIX/esp) | `nros-platform-*/src/platform.c` |
| D6 optional Rust global allocator | **landed** | `nros-platform` `global-allocator` feature → `nros_platform_alloc`; on for Zephyr since issue 1324; off where a framework owns the slot (esp-hal/std) |
| D7 two-mode heap stats | **landed**; closes [issue 0006] | canonical `nros_platform_heap_used_bytes`/`_total_bytes` (ABI) + per-port impls + bare-metal `FreeListHeap` stats |
| D8 enforcement gate | **HARD** by default | `scripts/check-no-direct-kernel-alloc.sh` (`NROS_ALLOC_GATE_HARD=1` default) |

**nros-owned surface — DONE.** The Rust `#[global_allocator]`s
(nros-c/nros-cpp), the C-API inline platform headers
(`nros-c/include/nros/platform/{freertos,zephyr}.h`), and the board
task-context allocations (`nros-board-freertos`, `nros-board-orin-spe`) all
route through `nros_platform_alloc`/`_dealloc`. The ThreadX board
`tx_byte_allocate` sites (thread stack, NetX pools) are the vendored
TASK/NET opaque-struct services (D2) and stay direct on a documented
lint allowlist.

**Vendored alloc funnel — LANDED across all RTOSes.** zenoh-pico's C
`z_malloc`/`z_free`/`z_realloc` now resolve to `nros_platform_alloc` on every
RTOS: **FreeRTOS** via 1c (fork guard `#ifndef Z_FEATURE_NROS_PLATFORM_ALLOC`
in `system/freertos/system.c` + the memory-only alias, coupled to
`CARGO_FEATURE_PLATFORM_ALIASES`); **ThreadX** and **Zephyr** were already
funneled by the alias TU (they never compiled a vendored `z_malloc` —
generic `system/common` / a Zephyr CMake glob that omits `system/zephyr/
system.c`), so 1f only removed ThreadX's dead weak forwarder. Static link
proof was done locally for FreeRTOS (guarded archive + alias, clean firmware
link) and ThreadX (objdump `z_malloc → nros_platform_alloc`); Zephyr is
confirmed by the CMake source wiring. Runtime confirmation rides the per-RTOS
CI lanes. **Sleep + random** are likewise funneled (Wave 2): FreeRTOS guards
the vendored `z_sleep_*`/`z_random_*` (`Z_FEATURE_NROS_PLATFORM_SLEEP`/
`_RANDOM`) and the FreeRTOS alias goes memory-only → scalar-only; ThreadX/
Zephyr already forward them via the full alias TU. **Remaining vendored
work:** `z_clock`/`z_time` (deferred — `z_clock_t` is a non-portable
`TickType_t`) and the zpico/xrce alias-TU dedup (Wave 3) — both out of D8's
scope (the lint excludes the vendored submodule).

## Open questions

- **Fork maintenance.** Stripping vendored scalar defs behind a guard adds
  rebase cost on upstream zenoh-pico bumps. Acceptable vs the alternative
  (RTOS-native pool *query* for stats only, no unification — [issue 0006]
  Option B)? The query path gets stats without touching the layer split,
  but leaves the bypass (and dead code) in place. This RFC chooses
  unification because the split is the stated goal; revisit if fork churn
  proves heavy.
- **Do opaque services ever move?** Net is the strongest candidate (a
  `nros_platform_net_*` surface already exists, 29 symbols). Threads/sync
  are the least likely (deep struct coupling). Left open.
- **Zephyr port crate.** `nros-platform-zephyr` *does* ship
  `nros_platform_alloc` (k_heap-backed) as a Zephyr CMake module; the gap
  is link-line presence + who installs the Rust global allocator (next
  point), not a missing port.

- **RTOS-owned Rust global allocator — RESOLVED by D6/D7.** Earlier this
  was an open question (do we shadow/patch the framework allocator on
  Zephyr/esp-hal?). Resolved: nano-ros's `#[global_allocator]` is optional
  and board-selected (D6); where a framework owns the slot, nano-ros yields
  it and the true heap total comes from the native query (D7). No framework
  allocator is ever patched.

- **`global-alloc` provider crate + double-provider guard.** Mechanics left
  to [phase-230]: which crate hosts the optional `#[global_allocator]`
  static (candidate: a small `nros-alloc` gated by `nros-global-alloc`,
  installed by the board), and the `just check` assertion that at most one
  global-allocator provider is on the link line.

## Changelog

- 2026-06: Initial draft. Captures the split-enforcement decision, the
  scalar/opaque-struct ABI classification, and the alloc-first plan that
  subsumes [issue 0006].
- 2026-06: D6/D7 — the Rust `#[global_allocator]` is an optional,
  board-selected singleton (nano-ros provides it only where no framework
  claims the slot; never patch a framework allocator), and heap stats are
  two-mode (exact single-funnel when owned; native heap query otherwise).
  Resolves the RTOS-owned-allocator open question; drops the
  zephyr-lang-rust patch from the Zephyr slice. Renumbered the enforcement
  gate to D8.
- 2026-06: Added Implementation status. Wave 1 landed the nros-owned alloc
  surface (D4/D6/D7) + flipped the D8 gate hard; [issue 0006] closed. The
  vendored zenoh-pico `z_*` scalar funnel (D3 on RTOS) + the alias-TU dedup
  (D3 "one bridge") are the CI-relink-gated remainder. D2 boundary recorded
  in [platform-c-abi.md].
- 2026-11-30: D9 -- an unstated Zephyr heap is the RAM the image leaves free,
  with the derived demand as a link-time floor (user ruling; [phase-593],
  [issue 3055]).

## See also

- RFC-0006 [portable-rmw-platform-interface](0006-portable-rmw-platform-interface.md)
  — C-ABI-canonical meta-decision; platform = free `extern "C"` symbols,
  link-time resolution; L0/L1/L2 ladder.
- RFC-0001 [architecture-overview](0001-architecture-overview.md) — layer map.
- RFC-0072 [rtos-integration-nano-ros-is-a-guest](0072-rtos-integration-nano-ros-is-a-guest.md) —
  per-RTOS adapter pattern (it absorbed RFC-0003, now
  [archived](archived/0003-rtos-integration-pattern.md); 0003's §9
  std/alloc-per-platform table is out of date, see ARCHITECTURE §2).
- [platform-c-abi.md](../../book/src/reference/platform-api.md) — the
  symbol contract + port-authoring guide + drift gate.
- [issue 0006](../issues/archived/0006-rtos-dual-heap.md) — the dual-heap / unified
  stats item this RFC's alloc unification resolves.
- [phase-230](../roadmap/archived/phase-230-platform-layer-split.md) — work breakdown.
- [phase-593] — D9, the Zephyr heap as the rest of RAM.

[platform-c-abi.md]: ../../book/src/reference/platform-api.md
[issue 0006]: ../issues/archived/0006-rtos-dual-heap.md
[phase-593]: ../roadmap/archived/phase-593-zephyr-heap-rest-of-ram.md
[issue 3055]: ../issues/3055-zephyr-rust-default-heap-overflows-small-ram.md

## Review (2026-11-13, phase-555 W2)

**Verdict:** amend, then consider Stable (brief item P3).

Stale references, each checked with `git ls-files` or `git grep` on main:

- `nros-c/include/nros/platform/{freertos,zephyr}.h` and `nros-board-orin-spe` are gone.
- The global-allocator feature is in `nros-platform/Cargo.toml` (`global-allocator`), not in `nros-platform-api`.

Where newer designs or the code disagree:

- The D6 table row "Zephyr: framework owns (zephyr-lang-rust)" is out of date. Since issue 1324, Zephyr Rust allocation goes through `nros_platform_alloc`, and `CONFIG_RUST_ALLOC=y` is refused.
- D3's single bridge is still open: two `platform_aliases.c` exist, in `zpico-sys` and in `nros-rmw-xrce`.

Any text change that alters the design waits for the area's decision brief, `docs/roadmap/data/phase-555-w2-platform-board-rtos.md`.

**W3 (2026-11-14).** The user ruled P3 (a). Applied: the D6 Zephyr row and
D7 amended for issue 1324; the D6 implementation row now names
`nros-platform`; D3's open part and `z_clock` filed as issue 2534; status
Stable, with ARCHITECTURE §4 updated in the same change. The other stale
references above (`nros-c/include/nros/platform/{freertos,zephyr}.h`,
`nros-board-orin-spe`) sit in the 2026-06 implementation narrative, which is
history, and are left as written.
