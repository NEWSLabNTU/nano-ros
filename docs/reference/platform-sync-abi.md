# Platform Synchronisation ABI

Reference for the `nros_platform_*` synchronisation primitives
declared in `<nros/platform.h>` (sources: `packages/platform/nros-platform-api/include/nros/platform.h`).

Two primitive families are exposed today:

1. **Condvar + mutex** (`nros_platform_condvar_*`, `nros_platform_mutex_*`) —
   used by `nros-platform-zenoh` and other libraries that mirror
   POSIX `pthread_cond_t` / `pthread_mutex_t`.
2. **Wake** (`nros_platform_wake_*`, Phase 130) — binary-semaphore-
   shaped primitive used by `Executor::spin_once`'s wake_flag /
   cv-wait pair. Added because Zephyr's libc
   `pthread_cond_timedwait` hangs past its deadline (Phase
   127.C.4), making the std `Condvar` path unusable there. The
   binary-semaphore shape is a clean fit for kernel-native
   primitives on every supported RTOS.

This document covers (2) — the wake primitive — and the
ISR-safety contract each platform must honour.

## Wake primitive ABI

```c
int8_t  nros_platform_wake_init(void *w);
int8_t  nros_platform_wake_drop(void *w);
int8_t  nros_platform_wake_wait_ms(void *w, uint32_t timeout_ms);
int8_t  nros_platform_wake_signal(void *w);
int8_t  nros_platform_wake_signal_from_isr(void *w);
size_t  nros_platform_wake_storage_size(void);
size_t  nros_platform_wake_storage_align(void);
```

Return contract:

- `_init`     — `0` on success, `-1` on error (out-of-memory, kernel-resource exhaustion).
- `_drop`     — `0` always (idempotent for NULL).
- `_wait_ms`  — `0` on signal, `1` on timeout, `-1` on error.
- `_signal`   — `0` always (success). Coalesces — a signal pending
                when another arrives leaves the primitive at value
                1 (binary semaphore semantics).
- `_signal_from_isr` — `0` on success, `-1` if the platform has no
                        ISR-safe path (caller falls back to
                        `_signal` with the obvious latency cost).
- `_storage_size`  — bytes the caller must provide for `_init`. Pure.
- `_storage_align` — alignment the caller must respect. Pure.

## Per-platform backing primitive

| Platform | Source | Backing primitive | ISR-safe `signal_from_isr`? |
|----------|--------|-------------------|------------------------------|
| POSIX (Linux/glibc)         | `nros-platform-posix/src/platform.c` | `sem_t` + `sem_timedwait`               | aliased to `signal` (no real ISR context on hosted POSIX) |
| POSIX (macOS — unbuilt) ¹   | `nros-platform-posix/src/platform.c` | `pthread_cond_t` + `pthread_mutex_t` + flag (unnamed `sem_t` deprecated) | aliased to `signal` |
| Zephyr                      | `nros-platform-zephyr/src/platform.c` | `k_sem`                                 | **yes** — `k_sem_give` is documented ISR-safe |
| FreeRTOS                    | `nros-platform-freertos/src/platform.c` | `xSemaphoreCreateBinary`                | **yes** — `xSemaphoreGiveFromISR` + `portYIELD_FROM_ISR` |
| ESP-IDF (FreeRTOS-derived)  | `nros-platform-esp-idf/src/platform.c` | `xSemaphoreCreateBinary`                | **yes** — `xSemaphoreGiveFromISR` (per-SoC `portYIELD_FROM_ISR`) |
| NuttX                       | reuses `nros-platform-posix/src/platform.c` | POSIX `sem_t`                           | aliased to `signal` (NuttX `sem_post` is ISR-safe by spec but the wrapper does not yet distinguish; track in a follow-up) |
| ThreadX                     | `nros-platform-threadx/src/platform.c` | `tx_semaphore` + `tx_semaphore_ceiling_put` | **yes** — `tx_semaphore_put`/`_ceiling_put` are ISR-safe per ThreadX spec |
| bare-metal (Cortex-M)       | (none — wake primitive returns `-1` from the trait default) | — | n/a (single-thread, no ISR-driven wake needed) |

¹ The `__APPLE__` branches in `platform.c` exist, but the crate as a whole
does not build on macOS: `src/timer.c` calls `timer_create(CLOCK_MONOTONIC,
SIGEV_THREAD)` with no fallback and macOS has no POSIX timers (RFC-0064).
The macOS rows below describe the wake primitive alone, not a supported
target.

## Storage sizing

Callers allocate aligned storage and call `_init`. The size is
queried at runtime via `nros_platform_wake_storage_size()`; the
Rust executor's `NodeWake` wrapper rounds capacity up to the
nearest `u64` to satisfy 8-byte alignment, which covers every
backing primitive listed above.

Indicative sizes (subject to platform ABI / build flags):

| Platform | `sizeof` wake storage |
|----------|----------------------|
| POSIX (Linux x86_64) | 32 (`sem_t`) |
| POSIX (macOS — unbuilt) | ~72 (pthread cond + mutex + int) |
| Zephyr               | 16–24 (`k_sem` = `_wait_q_t` + optional `obj_core`) |
| FreeRTOS / ESP-IDF   | 8 (pointer to dynamically allocated semaphore) |
| NuttX                | 16–32 (`sem_t`) |
| ThreadX              | ~64 (`TX_SEMAPHORE` control block) |

## Parking on OS handles (phase-521 W3, RFC-0113 D3)

```c
int8_t nros_platform_wake_park_handles_us(void *w, const int32_t *handles, size_t n,
                                          uint64_t deadline_us);
```

Required of every port. It parks on the wake object `w` and also returns when
one of the `handles` becomes readable. A handle is what an RMW session reports
as `NROS_RMW_READINESS_WAITABLE`, for example XRCE's UDP socket. It returns
`0` on a signal or a readable handle, `1` at the deadline, and `-1` when the
port cannot wait on OS handles. When it returns `-1` the executor keeps its
ordinary wait.

- POSIX/NuttX: `ppoll` (`poll` where `ppoll` is not declared) over the handles
  plus a self-pipe. The pipe is made on the first handle park, and `_signal`
  writes a byte to it after its post. The park takes the semaphore before
  polling and again when the pipe fires, so a pipe byte whose post was already
  taken is stale and does not end the park. More than 8 handles is refused.
- Zephyr (with `CONFIG_NET_SOCKETS` and `CONFIG_ZVFS_EVENTFD`, which
  `CONFIG_NROS_RMW_XRCE` implies): `zsock_poll` over the handles plus a
  non-blocking ZVFS eventfd the wake object carries, made on the first handle
  park. `_signal` and `_signal_from_isr` bump it after the `k_sem_give` (a
  non-blocking eventfd write is ISR-safe). Stale bumps are handled as on
  POSIX. More than 8 handles is refused. Without eventfds: `-1`.
- FreeRTOS, ThreadX: `-1`. Their sessions report Notify, not handles.
- A Rust port: the `PlatformThreading::wake_park_handles_us` default, `-1`.

## Receive notification on a socket (phase-521 W4, RFC-0113 D4)

```c
int8_t nros_platform_udp_set_rx_notify(const void *sock, void (*notify)(void *ctx), void *ctx);
```

Required of every port's net provider. Where the stack has no OS handle to park
on, it is the other readiness form: the stack calls `notify(ctx)` itself each
time a datagram is queued on `sock`. An RMW session over the socket reports
`NROS_RMW_READINESS_NOTIFY` and hands the executor's wake callback straight to
this call. `notify == NULL` removes it, and is also how a session probes for
the hook at open. It returns `0` when installed or removed and `-1` where there
is no hook.

The guarantees a caller relies on:

- `notify` runs in the stack's own context, so it must only signal.
- Data already queued when it is installed calls it once before the install
  returns, so nothing that arrived earlier is lost.
- Once a removal returns, the previous `notify` is never called again. The
  executor frees its wake context after that.

Per port:

- FreeRTOS + lwIP: `lwip_socket_set_rx_notify`, which the nano-ros lwIP fork
  adds behind `LWIP_SOCKET_RX_NOTIFY` (on in the shared board `lwipopts.h`).
  It is called from the socket layer's netconn event callback in the tcpip
  thread, and the setter runs through `tcpip_api_call`.
- ThreadX + NetX Duo: `nx_bsd_socket_set_rx_notify`, added by the nano-ros
  netxduo fork. It is called from the IP thread holding the BSD mutex, which
  the setter also takes. The threadx-linux NSOS shim (host sockets) answers
  `-1`.
- POSIX/NuttX: `-1`. They have `nros_platform_udp_readiness_handle` instead.
- Zephyr: `-1`. zsock has no per-socket callback; Zephyr's form is the
  Waitable one above (`nros_platform_udp_readiness_handle` returns the zsock
  fd when the image has eventfds).
- A Rust port: the `PlatformUdp::set_rx_notify` default, `-1`.

## Coalescing semantics

The wake primitive is a **binary** semaphore: multiple `_signal`
calls between waits coalesce into a single pending wake. The
executor relies on this so an ISR or worker thread can call
`_signal` repeatedly without overflowing a counter or accumulating
stale wake credits.

- POSIX: `sem_post` is guarded by `sem_getvalue() > 0 ? noop : post`.
- Zephyr/FreeRTOS/ESP-IDF: binary semaphore (init max 1).
- ThreadX: `tx_semaphore_ceiling_put` with ceiling 1.

## Verification status (Phase 130.7)

| Platform | Compile-check (`cargo check`) | Link + RTOS regression sweep |
|----------|-------------------------------|------------------------------|
| POSIX (Linux) | ✅ | ✅ 15 wake tests (`c_port_posix_wake.rs`, `wake_wrapper.rs`) |
| POSIX (macOS) | `platform.c` only — the crate does not build (`timer_create`) | never run |
| Zephyr native_sim | ✅ | ✅ 13 Zephyr XRCE E2E |
| Zephyr qemu_cortex_a9 | ✅ | not run since 130.x landed |
| FreeRTOS (MPS2-AN385 QEMU) | ✅ | ✅ 9 zenoh pubsub/service/action E2E |
| NuttX (qemu_arm) | ✅ (reuses POSIX C source) | ✅ 9 zenoh pubsub/service/action E2E (qemu-system-arm 9.0) |
| ThreadX Linux | ✅ | ✅ 9 zenoh pubsub/service/action E2E |
| ThreadX RISC-V (QEMU) | ✅ | ✅ 9 zenoh pubsub/service/action E2E (rebuild fixtures after wake_* land) |
| ESP-IDF (ESP32-QEMU) | ✅ | ✅ 9 zenoh emulator E2E |
| bare-metal (Cortex-M) | trait default = unsupported | n/a |

Note: the wake primitive is currently dormant on every shipping
backend — XRCE, Cyclone, dust-DDS, zenoh-pico all leave
`set_wake_callback` NULL, so the executor's `has_async_wake`
probe stays `false` and `spin_once` routes through
`drive_io(timeout_ms)`. Phase 130.7 runtime sweep therefore
verifies "wake_* additions and the executor's NodeWake/cv-wait
gate don't regress existing E2E flows" rather than exercising
the wake primitive end-to-end. Real runtime exercise of the
binary-semaphore signal/wait path waits for the first
event-driven backend (zenoh-pico RX-task wake-callback, dust-DDS
listener thread, …) to opt in.

ThreadX RISC-V first reported 6/9 failures (illegal instruction
in zenoh-pico binary); root cause was stale fixtures from the
pre-130 build cache. `just threadx_riscv64 clean && just
threadx_riscv64 build-fixtures` rebuilt with the new
`nros-platform-threadx` C port and all 9 tests pass. Backend
authors landing changes that touch `nros-platform-*/src/`
should remind users to `<plat> clean` before retesting.

NuttX runtime sweep ran after `qemu-system-arm 9.0` install:
9/9 zenoh E2E (Rust + C + C++) pass on the qemu_arm virt target.

## Consumer expectations

`Executor::spin_once` on `std + rmw-cffi + any(platform-{zephyr,
freertos, nuttx, threadx})` constructs a `NodeWake` at
`Executor::open` time. When the platform provider hasn't linked a
wake primitive (the trait's default body returns
`storage_size() == 0`), `NodeWake::new()` returns `None` and
`spin_once` falls back to driving the transport for the full
timeout via the platform's blocking `recv` — same wall-clock
behaviour as the cv-wait branch.

Backends with `set_wake_callback` (Phase 124.B) installed signal
the wake primitive from their async notify path; `spin_once`
returns sub-poll-period after the callback fires.

## Why a separate ABI from `nros_platform_condvar_*`

The existing condvar ABI on Zephyr wraps `pthread_cond_t` to
match zenoh-pico's expected Zephyr binding (per
`nros-platform-zephyr/src/platform.c:22`). Replacing it with a
`k_condvar_*` implementation would silently change behaviour for
zenoh-pico's internal locking. The wake ABI is purpose-built for
the executor's wake_flag / spin_once pair and lives alongside
the condvar ABI without disturbing existing consumers.

## Cross-references

- `packages/platform/nros-platform-api/include/nros/platform.h` —
  canonical declarations.
- `packages/platform/nros-platform-api/src/wake.rs` — Rust
  `Wake<P>` ergonomic wrapper.
- `packages/core/nros-node/src/executor/node_wake.rs` — executor's
  internal `NodeWake` (heap-backed, uses the FFI directly).
- `docs/roadmap/archived/phase-130-platform-wake-primitive.md` — phase
  plan + acceptance.
