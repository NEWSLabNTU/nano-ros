# timing-suite-zephyr

The kernel-overhead timing suite for Zephyr on Cortex-M (#6328, RFC-0151 D9).
One benchmark per overhead the response-time analysis charges, timed with the
DWT cycle counter. A run **on the board** becomes that board's measured timing
profile through `scripts/bench/timing-log-to-profile.py`.

This is a kernel-only image: it links no nano-ros runtime, because it measures
the kernel.

## What each term measures

Each is an upper bound on its mechanism, measured from the application. Some
include part of another's work, so their sum over-charges. That errs toward
"unschedulable", never toward "schedulable".

| Term | Benchmark |
| --- | --- |
| `release` | `k_sem_give` readying a lower-priority waiter (includes the no-preempt decision) |
| `scheduling` | `k_yield` with no other thread ready at its priority (on Cortex-M, includes a PendSV round trip) |
| `context_switch` | `k_yield` handing over to another thread at the same priority |
| `interrupt` | pending an interrupt line to an empty handler and back (`TIMING_IRQ`) |
| `tick_handler` | the longest gap the tick leaves in a tight loop, over 2 s |
| `tick_us` | the configured tick, `1e6 / CONFIG_SYS_CLOCK_TICKS_PER_SEC` |

- **Not measured, so absent from the profile and reported as gaps:**
  - `ipi`: a single-core image has no inter-processor interrupts.
  - `crpd`: a constant here would not be evidence of cache-related preemption
    delay; its analysis belongs to #6306.
- **`clock_hz`:** measured as DWT cycles over one second of kernel uptime.
- **Samples:** every sample is kept, cold ones included.
- **Dead counter:** QEMU does not count DWT cycles. When the counter doesn't
  advance, the suite reports `counter_valid 0`, measures nothing, and the
  writer refuses the run.

## Build

As a fixture (`examples/fixtures.toml`, `west_timing_suite_mps2`), for the
QEMU half:

```bash
NROS_FIXTURE_ID=west_timing_suite_mps2 bash scripts/build/west-fixtures.sh
```

For a board, build with `west build -b <zephyr board> <this dir>`.

**Interrupt line:** `TIMING_IRQ` defaults to the board's last line. Pass
`-DTIMING_IRQ=<n>` to choose a line no driver on the board uses. If the line is
already connected, the build fails.

## A measured profile (operator steps, on the board)

A measured profile needs the board itself and someone to run it. An agent
never flashes a board. Expected run time: under 10 s after boot (1 s clock
calibration, five benchmarks of 1000 samples each, 2 s tick window).

1. Flash the image the way the board flashes (for example, picotool or a probe).
2. Capture the console from boot until `nano-ros timing suite: done` into
   `suite.log`. Change nothing on the board while it runs: the load is part of
   the result.
3. Write the run record, which states what the log cannot:

   ```json
   {"run": "<board>-<date>-<n>", "board": "<nano-ros board id>",
    "runner": "hardware", "commit": "<git rev-parse HEAD of the build>",
    "build": "<build profile>", "load": "the suite alone, nothing else attached"}
   ```

4. Write the profile:

   ```bash
   python3 scripts/bench/timing-log-to-profile.py suite.log run.json \
       <profile name> profile.toml run-observations.json
   ```

   Paste `profile.toml` into the project's `system.toml` and select it with
   `[timing.select]`. Keep `run-observations.json` beside it: it holds the
   min, max and sample count behind each microsecond figure.
