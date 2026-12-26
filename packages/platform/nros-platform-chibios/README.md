# nros-platform-chibios

Native C implementation of the nano-ros canonical platform ABI (`<nros/platform.h>`, `<nros/platform_timer.h>`) for [ChibiOS/RT](https://www.chibios.org) 7.0.x, the kernel of the ChibiOS 21.11 stable line (GitHub #7725, tracked by #7694).

It uses raw RT APIs only, so any ChibiOS application can host nano-ros. The first host is ArduPilot, and the port builds against ArduPilot's stock kernel configuration (`libraries/AP_HAL_ChibiOS/hwdef/common/chconf.h`), which has `CH_CFG_USE_CONDVARS FALSE` and a 32-bit system time at 1 MHz.

| Capability | ChibiOS primitive |
|---|---|
| Clock      | `chVTGetTimeStampI()` × (1e9 / `CH_CFG_ST_FREQUENCY`), read under whichever lock the context allows, so it works from a thread or a kernel-aware interrupt. A virtual timer reads it every half wrap so the 64-bit extension never misses a wrap. Without `CH_CFG_USE_TIMESTAMP` the port extends the 32-bit system time itself. |
| Allocation | The board's allocator (`nros_chibios_set_allocator`), or `chHeapAlloc(NULL, …)` / `chHeapFree` when none is installed |
| Sleep      | `chThdSleep`, in slices no longer than `TIME_MAX_INTERVAL` |
| Yield      | `chThdYield` |
| Random     | xorshift64, seeded from the timestamp on first use |
| Time       | No wall clock; returns 0 |
| Tasks      | `chThdCreateStatic` on a stack from the allocator; join is `chThdWait`, then the stack is freed. Priorities map the normalised band onto `[LOWPRIO, NROS_CHIBIOS_PRIORITY_CEILING]`. |
| Mutexes    | `mutex_t` (priority inheritance). Unlocks in any order: the port moves the mutex to the top of the owner's stack first, since RT pops in reverse lock order. |
| Condvars   | A semaphore plus a waiter count, so the port needs no `CH_CFG_USE_CONDVARS`. Timed waits loop over slices up to the deadline. |
| Wake       | A `semaphore_t` capped at one token |
| Critical section | `chSysGetStatusAndLockX` / `chSysRestoreStatusX` (nests; thread or interrupt) |
| Timers     | Virtual timers: `chVTSet`, `chVTSetContinuous`, `chVTReset`. Callbacks run in interrupt context with the kernel locked. |

## Kernel configuration

The port refuses at compile time, by name, a kernel without what it needs: `CH_CFG_USE_MUTEXES`, `CH_CFG_USE_MUTEXES_RECURSIVE`, `CH_CFG_USE_SEMAPHORES`, `CH_CFG_USE_WAITEXIT`, a port with recursive locks, and a single core (`CH_CFG_SMP_MODE FALSE`). It also needs `CH_CFG_USE_TIMESTAMP` or a 32-bit `CH_CFG_ST_RESOLUTION`. `CH_CFG_USE_HEAP` is needed only when the board installs no allocator.

## Board wiring

A board with its own allocator installs it before the first nano-ros call:

```c
#include "chibios_context.h"

nros_chibios_set_allocator(board_malloc, board_free);
```

The priority ceiling defaults to `NORMALPRIO`; a board raises or lowers it with `-DNROS_CHIBIOS_PRIORITY_CEILING=<prio>`. The default task stack is 16 KiB (`-DNROS_CHIBIOS_DEFAULT_STACK_BYTES`). Logging goes to the writer the board registers with `nros_platform_register_log_writer`.

## Build

```bash
cmake -B build -DCHIBIOS_KERNEL_TARGET=chibios
cmake --build build
```

The parent build declares a CMake target, named by `CHIBIOS_KERNEL_TARGET`, that carries the RT include directories, the port's (ARMv7-M, …), the board's `chconf.h` and the CPU flags.

## Tests

The pure helpers in `src/chibios_context.h` (the wrap extension and the priority map) run on the host:

```bash
cargo test -p nros-platform-cffi --features chibios-helpers --test c_port_chibios_helpers
```

## License

The port's source is MIT or Apache-2.0, at your option. It is written against ChibiOS's API; ChibiOS/RT itself is GPLv3 (or commercial) and is not part of this package.
