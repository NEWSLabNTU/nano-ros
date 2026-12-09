---
id: 3159
title: "The Nucleo-F767ZI Renode twin publishes twice and goes quiet: the host listener hears nothing over the serial link"
status: open
type: bug
severity: high
area: [zephyr, testing, rmw-zenoh]
related: [phase-593, issue-3145, issue-2790]
found: 2026-12-08
---

## Seen

Tier 2 on main `7f69fab59b` (run-matrix run 48001059811, job "tier 2 (1-wise
matrix)"): `zephyr_renode_twin::zephyr_nucleo_renode_c_zenoh_serial_pubsub_e2e`
failed in the lane, and failed again when re-run solo (127 s), so the lane's
triage calls it a DEFECT, not a flake.

Zephyr leaves had not built on the runners since 2026-12-04, so this is the
cell's first run in about four days, and the range of suspect commits is wide.

## What the run shows

The image boots and the talker starts:

```
*** Booting Zephyr OS build v3.7.2 ***
nros: heap arena 272960 bytes at 0x2003d5c0 (the rest of RAM; floor 114688)
Publishing: 'Hello World: 1'
nros: heap peak 28128 of 273472 bytes (245344 free at the peak) ...
[00:00:01.035,000] <inf> nros: ... arena larger than needed: 48/6208 bytes claimed at first spin ...
Publishing: 'Hello World: 2'
```

Then nothing more. Over the 120 s listen budget the console shows only two
publishes, with the guest clock at about 1.0 s, and the host listener
(native Rust, `tcp/127.0.0.1:9900` through `rmw_zenohd`, which also holds the
twin's serial pty) hears no sample. The listener's own log is clean: session
open, `/chatter` subscribed, ready.

The talker publishes once a second, so the guest stopped publishing, and
most likely stopped running, about one second in. The console printed no
fault.

Renode's log has one oddity, about a second after `twin: Machine started`:

```
[INFO] Got exception when reading from socket: System.IO.IOException: Unable to read data
from the transport connection: Connection reset by peer.
```

This is probably the harness's monitor connection closing after `start`,
but nothing in the log says which socket it was.

The arena is 272,960 B. ce4e4fedb4's Renode boot on 241 measured 271,616 B,
so the statics shrank by 1,344 B between the two builds.

## Suspects (not yet measured)

- **601f476186 (issue 3145)** moved `stacks_in_dtcm` from the board's
  `prj.conf` (`CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y`) to `[knobs.zephyr]
  stacks_in_dtcm = true` in `nros-board.toml`. Before it, phase-581 W9 made
  that `prj.conf` line a refused registry symbol, so between W9 and this
  commit no image on the board configured at all. The intended placement is
  the same as at the last pass. What has not been checked is that the
  rendered Kconfig (`NROS_ZEPHYR_STACKS_IN_DTCM`, and
  `NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM` through its default) matches what
  the old `prj.conf` produced at the last tier-2 build, or that nothing else moved into DTCM.
- **ce4e4fedb4 (phase-593 W5)**, the rest-of-RAM heap. The boot line shows
  the arena starting at the first byte after the statics (`0x2003d5c0`).
  Whether anything else expects that span free has not been checked. 241 is
  second eyes on this part.
- **phase-581 W9 (4a5207a8c9 .. 58795df120)**, which folded the hand-written
  `zephyr/Kconfig` settings into registry rows, including the serial link,
  its RX/TX rings, `NROS_ZENOH_SERIAL_TCM` and `NROS_ZENOH_SERIAL_UART_ASYNC`.
  The symbols' defaults and dependencies read the same before and after; the
  rendered `.config` of this image has not been compared.
- **f9c2bc11f3 (phase-563 W2)**, matched-only wire publish. It is opt-in per
  image, and this image does not opt in, so it is unlikely.

## Measured on 142 (2026-12-08): the configuration and layout did not change

The same image (`nros build nucleo_serial` in `examples/zephyr/c/talker`) was
built at `7f69fab59b` (the failing run) and at `a0f3e0ee48`, the commit before
phase-581 W9 and before 601f476186, where the board's `prj.conf` still set
`CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y`. (`a0f3e0ee48` was assumed here to be
the last green; it is not, see "Where the cell last passed" below.)

- **`.config`:** identical except for retired-spelling guard symbols the new
  build defines as `-1` (`CONFIG_NROS_ZEPHYR_TASK_STACK_SIZE`,
  `..._SCHED_TASK_STACK_SIZE`, `..._TIER_STACK_SIZE`, `..._MAX_TIERS`,
  `..._LEVEL_WORKER_FRAME`, `CONFIG_NROS_CONSOLE_WHOLE_LINES_BUFFER`,
  `CONFIG_NROS_CYCLONE_*`) and the legacy `CONFIG_NROS_ZEPHYR_TIER_STACKS_IN_DTCM`
  the old build carried. No C, header or cmake file reads any of them. Both
  builds have `CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM=y`,
  `CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM=y`,
  `CONFIG_NROS_MEMORY_HEAP_REST_OF_RAM=y`, the serial link, and RX/TX rings of
  1024/2048.
- **Layout (`size -A`):** `.nros_dtcm_stacks` is 32,896 B at `0x20000000` in
  both; `datas`, `noinit` and the kernel areas match; `bss` is 1,339 B smaller
  in the new build, which is the arena's 1,344 B growth.

So 601f476186 builds the image the old `prj.conf` built, and the stack and
heap placement is unchanged. The cause is in code, not in the board's
configuration.

## Where the cell last passed

Measured on 133 (2026-12-09): the image stalls only with a matched subscriber,
spinning in Zephyr's `uart_stm32` TX fill under zenoh-pico's UART ISR, and
`a0f3e0ee48` stalls the same way. Reverting `00b64e0c02` does not fix it.

From the tier-2 job logs of every `run-matrix` run from 2026-11-28 to
2026-12-08:

- **Last pass on main's line:** run 46701731305 at `b489f2b76b`
  (2026-12-01), in 8.1 s, on the 118 runner. Every earlier main pass was on
  118 too, in 6.8 to 8.8 s.
- **No verdict from `b489f2b76b` to the stall:** the 12-02 runs were
  cancelled, and 12-03 did not run the cell. The 12-04, 12-05 and 12-08
  dispatch runs failed it in about 1 s, the period with no Zephyr leaf
  fixtures (its staleness and RAM-budget siblings fail the same way), which is
  not this stall.
- **The stall (about 132 s):** `7b9ad3835a` (12-07) and `7f69fab59b`
  (12-08), both on the 241 runner.
- **Not the runner:** `release/nros12` passed this cell on the 241 runner in
  runs 47015632961 (12-03) and 47630446431 (12-06), and that branch forks main at
  `7b81934ce6` (2026-12-01 20:52Z), just after `b489f2b76b`. Every run on both
  runners resolved the same router path,
  `/opt/ros/humble/lib/rmw_zenoh_cpp/rmw_zenohd`. The log does not print its
  package version.

So the change is in `b489f2b76b..a0f3e0ee48`.

## Cause (measured on 133, 2026-12-09)

**First bad commit: `056bdab115`** (perf(zenoh, issue 2956), "the runtime's
always-held writers are on-demand puts"). The boot was bisected over
`b489f2b76b..a0f3e0ee48`, each step building `nros build nucleo_serial` and
booting the twin with the router on its serial pty and the native
`linux_listener` fixture as the matched peer. Confirmed 3/3 bad at
`056bdab115` and 3/3 good at its parent `c48aa6ec9f`. The same image with the
router alone and no subscriber runs fine (130+ publishes in 15 s), which is
why only the pub/sub cell sees it.

The Renode monitor, once the console goes quiet: the CPU is NOT halted
(instructions keep retiring), the PC sits in `LL_USART_TransmitData8` /
`fifo_fill_with_u8` / `uart_stm32_fifo_fill`, and the exception number is
USART3's, the zenoh link. Read off the stalled image's RAM:

| | value |
| --- | --- |
| TX ring `get_head - get_tail` | `0x16F` = a 367-byte claim outstanding |
| `_z_zephyr_serial_tx_stats.max_frame` | 367 |
| `_z_zephyr_serial_tx_stats.irq_bytes` | frozen across 4 s of samples |

Zephyr 3.7's `uart_stm32_fifo_fill_visitor` counts the bytes it writes in a
`uint8_t num_tx` and loops `while ((size - num_tx > 0) && TXE)` under
`irq_lock()`. A `size` over 255 wraps `num_tx` and the loop never ends wherever
TXE re-asserts at once, which Renode's USART does. Real silicon hides it,
because TXE drops for a byte time after each write. zenoh-pico's TX ISR
(`uart_zephyr.c`, `_z_serial_isr_body`) handed the driver a whole contiguous
ring claim in one call. `056bdab115` makes `/rosout`, `/parameter_events` and
`~/transition_event` undeclared `zpico_put`s that carry the full key
expression, so the image now queues a frame over 255 bytes, and the first one
locks the ISR.

Two things the bisect had to get past, kept here for the next one on a Zephyr
target:

- **`git bisect run` exports `GIT_DIR`**, and `nros build` passes it through to
  cmake and west, so west's `git show manifest-rev:west.yml` inside the Zephyr
  workspace read the nano-ros repository and every step failed to configure
  ("project zephyr: cannot import contents of west.yml"). Clear the git
  environment (`git rev-parse --local-env-vars`) in the step script.
- **A Zephyr build compiles zenoh-pico from the provisioned source store**
  (`~/.nros/sources/zenoh-pico/<version>+<pin>`) when the locate index names
  one, not from the submodule, so an edit in the submodule never reaches the
  image until the store moves.

## Fix

- **zenoh-pico fork** (`nano-ros-1.10.1`): every `uart_fifo_fill` call takes
  its length from `_z_serial_fill_len`, capped at
  `_Z_ZEPHYR_SERIAL_FIFO_FILL_MAX` (255, static-asserted); the ISR's refill
  loop sends the rest of a claim on its next pass. With only that change,
  `056bdab115` and current main are both 3/3 green (the listener hears 155
  samples in each run).
- **Gate:** `just check zephyr-uart-fill-cap` scans the whole zenoh-pico
  `src/` tree that nano-ros builds and fails on any `uart_fifo_fill` whose
  length does not go through `_z_serial_fill_len`, on a cap over 255, or on a
  tree with no call at all. Measured against the unfixed source, it names
  `uart_zephyr.c:470`.
- **Upstream-reportable, not carried:** the `uint8_t num_tx` wrap is a Zephyr
  3.7 driver defect in its own right (`drivers/serial/uart_stm32.c`). It is
  not patched in `scripts/zephyr/patches`: the cap above guards our only
  caller, and a patch-set entry would edit every host's shared workspace.

## Next step

Confirm the cell in tier 2 after the fix merges, then resolve and archive this
issue.

## Acceptance

The cell passes in tier 2 and solo, with the cause named here. If a
placement or knob default caused it, the fix also carries a check that
catches the same placement on this board without booting it.
