# Trace callbacks

<!-- type: how-to · level: 3 -->

**Needs first:** [Pick a scheduling model](pick-a-scheduling-model.md)

Trace callbacks to see where each one starts and ends on the board's own
clock, and mark your application's phases on the same clock. The executor
emits one `(marker_id, arg)` event per callback start, end and registration
through a trace sink: a function you install, or one the platform installs
for you. Your application emits its own events through the same sink.

## Before you start

- An image built with callback tracing: the `trace-callbacks` feature of
  `nros-c`, `nros-cpp` or `nros`. Without it every call below is a
  no-op, and the marker call still checks its id.
- A sink. Zephyr installs one when CTF tracing is on (see the table below).
  Elsewhere, install your own before the executor registers anything.

## Steps

1. Install a sink, if the platform does not. The signature is two `uint32_t`
   values, the shape of a platform trace event, so a platform shim installs
   as is. It runs on every thread that dispatches callbacks, so it must be
   re-entrant:

   ```c
   #include <rclc/rclc.h>

   static void my_sink(uint32_t marker_id, uint32_t arg) {
       /* write (marker_id, arg) to a ring, a UART, a trace stream */
   }

   rclc_set_trace_sink(my_sink);
   ```

2. Mark your application's own events with an id from the application block,
   1 to 15:

   ```c
   enum { PHASE_SENSE = 1, PHASE_PLAN = 2, PHASE_ACT = 3 };

   rclc_trace_marker(PHASE_PLAN, cycle);
   ```

   ```cpp
   #include <rclcpp/rclcpp.hpp>

   rclcpp::trace_marker(PHASE_PLAN, cycle);
   ```

   ```rust
   use nros::trace_marker::emit_app_marker;

   emit_app_marker(PHASE_PLAN, cycle)?;
   ```

   The event goes through the installed sink on the same path as the
   executor's events, so it is ordered with them. With no sink installed the
   call costs a range compare, one load and one branch.

## Marker ids

| ids | owner |
| --- | --- |
| 0 | reserved, never emitted |
| 1 to 15 | your application (`RCLC_TRACE_APP_MARKER_FIRST` to `RCLC_TRACE_APP_MARKER_LAST`; C++ `rclcpp::kTraceAppMarkerFirst` to `kTraceAppMarkerLast`) |
| 16 to 27 | the executor: callback registration, name, start, end, contract violations, takes |
| 28 to 31 | reserved for the executor's job and budget events |
| 32, 34 | the executor: a callback's release and its lag (reserved: the layout is fixed, the executor does not emit them yet) |
| 33, 35 and up | reserved for the executor's future events |

An id outside 1 to 15 is refused: C returns `RCL_RET_INVALID_ARGUMENT` and
sets the error that `rcl_get_error_string` reads, C++ returns
`ErrorCode::InvalidArgument`, Rust returns `AppMarkerIdOutOfRange`. Each
logs an error and emits nothing. The id is never moved onto another one.

## Where the events go

| Platform | Default sink |
| --- | --- |
| Zephyr | `sys_trace_app_marker`, into the CTF stream as an `app_marker` event (fields `marker_id`, `arg`), when `CONFIG_TRACING_CTF` is on. `nros setup board` adds that event to the Zephyr workspace, so no patch of your own is needed. The sched-task entry installs it, and keeps a sink you installed first. |
| FreeRTOS | none. Install a sink of your own, for example a RAM ring you read with a debugger. |
| POSIX (Linux) | none. Install a sink of your own. |
| NuttX, ThreadX | none. Install a sink of your own. |

### Read the ring out of a QEMU guest

Under QEMU, `nros run <image> --trace --trace-from memory` reads the trace
ring straight out of the guest's memory, so the image runs no drain task and
makes no semihosting call. Decode the capture with `nros trace show` and the
path `nros run` printed.

`nros run` reads the ring through QEMU's monitor every 200 ms
(`--trace-poll-ms` changes that) and once more before it stops the guest.
When the image writes faster than that and the ring wraps between two reads,
the capture says how many events were lost, at the point they were lost, and
`nros run` prints the totals: events written, recorded and lost. Make the ring
bigger (`trace.ring_bytes`) or poll more often until nothing is lost.
A traced job costs two 16-byte records, four once the executor records
releases.

The plan must run QEMU with `icount`, because only then is the guest stopped
while QEMU copies the ring. `nros run` refuses `--trace-from memory` without
it, and on a runner other than QEMU.

### Reduce a capture for `nros rt compare`

`nros trace show <capture> --observed observed.json --model <model> --image <id>`
writes each callback's jobs, worst execution time and, where the capture
records releases, worst response time, keyed by the real-time levels'
callback ids. Pass the model the image is built from: when the image's levels
name a different one (it was edited or rebuilt since), the command refuses and
names both. A callback the capture
cannot tie to exactly one callback of the model (two timers with one period,
a name cut at 64 bytes) is refused with the reason instead of being guessed.

A response time measured from a timer's due instant (`release`) is exact; one
measured from a message's readiness or the job's start is a lower bound, so
only an excess is a miss. Allow `run.rounding_margin_us` before reading an
excess as one.

### A Zephyr tracing backend of your own

Zephyr writes the CTF stream through one backend. To keep it in a recorder of
your own, such as an overwrite-oldest RAM ring, register the backend in your
application and select it by name. `nros setup board` adds the two Kconfig
symbols that select it, on Zephyr 3.7 and 4.4; stock Zephyr has no way to
select an out-of-tree backend.

```c
#include <tracing_backend.h>

static void ring_init(void) { /* ... */ }
static void ring_output(const struct tracing_backend *backend,
                        uint8_t *data, uint32_t length) { /* ... */ }

static const struct tracing_backend_api ring_api = {
        .init = ring_init,
        .output = ring_output,
};
TRACING_BACKEND_DEFINE(my_trace_ring, ring_api);
```

```text
CONFIG_TRACING=y
CONFIG_TRACING_CTF=y
CONFIG_TRACING_SYNC=y
CONFIG_TRACING_BACKEND_CUSTOM=y
CONFIG_TRACING_BACKEND_CUSTOM_NAME="my_trace_ring"
```

The name is the first argument of `TRACING_BACKEND_DEFINE()`. No in-tree
backend is built.

### The ready-made ring on Zephyr

nano-ros ships one such backend: `nros_trace_ring` keeps the last N bytes of
the stream in RAM. Records are evicted whole, so a dump is always a decodable
CTF stream, written oldest-first on the `zephyr,tracing-uart` chosen. It dumps
on a fatal error, and optionally on a timer:

```toml
[image.fvp-trace-ring.knobs.zephyr]
trace_ring_bytes = 65536      # 0 = no ring
trace_ring_autodump_s = 25    # 0 = never; the fatal-error dump is on by default
```

```text
CONFIG_TRACING=y
CONFIG_TRACING_CTF=y
CONFIG_TRACING_SYNC=y
CONFIG_TRACING_BACKEND_UART=n
CONFIG_TRACING_BACKEND_CUSTOM=y
CONFIG_TRACING_BACKEND_CUSTOM_NAME="nros_trace_ring"
```

A dump ends with a line saying how many records it wrote and how many were
evicted (`nros: trace ring: dumped 4544 records, 65536 bytes retained, 321763
evicted`). The fatal-error dump overrides `k_sys_fatal_error_handler`, so it
cannot be combined with `CONFIG_NROS_FAULT_LOG`; the build refuses an image
that sets both. A size without the Kconfig lines above is refused too, naming
them.

### A periodic thread report on Zephyr

`[image.<id>.knobs.zephyr] thread_stats_period_ms = 10000` prints Zephyr's
thread analyzer report every period from a lowest-priority thread. Each report
is one line per thread: stack unused, used, size and percentage, and CPU share.
The thread waits `thread_stats_start_delay_ms` (default 20000) before the first
report, and stops after `thread_stats_max_reports` (default 3; 0 = no cap). Use
it instead of `CONFIG_THREAD_ANALYZER_AUTO`, whose first report runs during
boot and can push network start-up past a timeout. The image states
`CONFIG_THREAD_ANALYZER=y` and `CONFIG_THREAD_ANALYZER_AUTO=n`, plus
`CONFIG_THREAD_STACK_INFO` and `CONFIG_THREAD_RUNTIME_STATS` for the figures.

## Decode a capture from a tool

A decoder needs the marker ids, what each event's `arg` holds, and the rule
table a violation event names. nano-ros ships them as data, so a tool reads a
file instead of parsing nano-ros sources:

| File, under the SDK root | Holds |
| --- | --- |
| `data/trace-markers.json` | every executor marker by name, with its id, its `arg` layout as bit fields, and the marker it binds to; the reserved id ranges; the entry kind codes of a registration; the contract rules with their wire `code`, the endpoint a violation names, and what `measured` and `declared` mean, with their units; the hash a violation's endpoint is carried as |
| `data/knobs.json` | every knob: its name under `[image.<id>.knobs]` (`table` and `field`), its environment spelling, its Kconfig symbol, type and default |

Each marker has a `status` (`emitted`, `retired` or `reserved`), defined
under `marker_statuses`.

Find the SDK root with `nros locate nano-ros`; a build needs no other `nros`
command. Both files carry an integer `schema` at the top, which changes only
when a key is removed or renamed, so refuse a number you do not know. Key on
names: a marker's `name`, a rule's `id` and `code`, a knob's `table` and
`field`. A rule that reports no endpoint names a fixed `stand_in` string
(`timer`, `spin`, `stack` or `sched-context`) and the trace carries its FNV-1a
32 hash like any other endpoint.

The CLI prints the same tables. `nros trace markers --json` prints the
marker file under `table`. `nros knob list --all --json` gives each knob the
same spellings as `data/knobs.json`; without `--all` it lists only the knobs
a project states itself.

## If it doesn't work

- **No events at all.** The image was built without `trace-callbacks`, or no
  sink is installed. `rclc_trace_marker` returns `RCL_RET_OK` in both cases.
- **Callbacks show as `handle N` with no names.** The sink was installed after
  the executor registered its callbacks; install it first.
- **`rclc_trace_marker` returns `RCL_RET_INVALID_ARGUMENT`.** The id is
  outside 1 to 15. Ids from 16 up belong to the executor.
- **Zephyr: `CONFIG_TRACING_BACKEND_CUSTOM` is an undefined symbol.** The
  workspace was provisioned before nano-ros carried the patch. Re-run
  `nros setup board <board>`.

## See also

- [Analyze timing](analyze-timing.md): the static checks for a callback's
  worst case.
- [C API](../../reference/c-api.md) and [C++ API](../../reference/cpp-api.md).
