# Phase 512 — Work that needs a real board

**Status (2026-11-10, later). H10 done; #2387 resolved and archived.** With nano-ros's fix (the parameter service sets built in place and carved one per declared node, eDMA v3 channels quiesced at boot) and a heap that holds them, the island's image with parameter services on reads VERDICT PASS on the board (`i2387-h2`, heap peak 119,648 B, main 15,164 of 16,384 B) and on the QEMU island (`i2387-q1`); native and native_sim build and boot with them. The board image cannot carry them within its own budgets (heap floor, trace buffer), so the island keeps them off there; H10 has the numbers.

**Status (2026-11-10). Issue 0880 closed; H10 measured and still open.** The island's board image uses both TCMs (ITCM 18,108 B, DTCM 117,984 of 131,072 B) with SRAM at 80.25 %, so 0880 is archived with the numbers. H10's image with parameter services on does not boot on the board or the QEMU island: main overflows at 16 KiB while the services register, and on the board a larger main leaves the session unopened. Filed as #2387; the island keeps the services off.

**Status (2026-11-09). Issues 1806 and 0913 closed on the S32K344.** One
late-join act (`z1806-lj1`) and one free-form session (`w1`, Autoware's
planning simulator, the island gateway without its liveliness ACL) on the
island's `build-board` image (island 04fd11e, nano-ros ac23c0155b). Both
issues are archived with their numbers; #2366 is filed for the late-joiner
cases #1806 left out.

**Status (2026-11-01). H5 closed: Orin SPE is not supported for now.** The
maintainer closed every Orin SPE work item, so H5.1 and H5.2 are closed with no
work done, and [phase-418](archived/phase-418-orin-safety-island-and-spe.md) is
archived. H1-H4 still wait on hardware.

**Status (2026-10-26). Batch A done; H1-H5 blocked on hardware.** One S32K344
board (MR-CANHUBK344) is on a bench. Batch A ("Batches", below) closed H6-H9 on
it: H6 from existing board runs, and H7, H8 and H9 in one bench session on
2026-10-26. Issues 1799 and 0902 are archived. The session filed 2077 and
2078. H1-H5 still wait on hardware this bench does not have.

Each item is a measurement whose code has landed and whose host or emulator
evidence is recorded in the phase it came from. Only the silicon number is
missing. The items are grouped by the board that runs them, so that one bench
session closes every item that board can close.

**Prior:** [phase-436](archived/phase-436-poll-wake-revision-deadline-driven-executor.md)
(the deadline-driven executor, RFC-0106).

**Gathered 2026-10-24:** [phase-162](archived/phase-162-rt-scheduling-harness.md) 162.C
(H4), [phase-418](archived/phase-418-orin-safety-island-and-spe.md) 418.5 and 418.7
(H5), the board leg of [phase-474](archived/phase-474-safety-island-board-findings.md)
T4 (H6), [issue 1799](../issues/archived/1799-boot-report-arena-exhaustion-on-mr-canhubk344.md)
(H7), and [issue 0902](../issues/archived/0902-action-goal-completion-is-variable.md)
(H8, moved 2026-10-24). Each source phase keeps a pointer where the item was. Board reruns that
belong to the safety island's own phase (474 I6, I8, I9 and 446-W7's board
leg are "the island's W4") stay in phase-474: they are blocked on a downstream
project as much as on a board.

---

## Batches

Each item needs one board. Grouped by board, the list is five bench sessions,
not eight separate runs:

| Batch | Board | Items | State |
| --- | --- | --- | --- |
| A | MR-CANHUBK344 (S32K344), SWD probe, serial link to a router | H6, H7, H8, H9 | done 2026-10-26 |
| B | S32Z270 silicon | H1 | no board |
| C | a bare-metal Cortex-M board: MPS2-AN385 or STM32F4-Discovery | H2, H4 | no board; H2 also needs a board crate that registers smoltcp's deadline source |
| D | ~~a host with root, tap-fed QEMU~~ a userspace 100 Mbps wire, no root | H3 | done 2026-11-20 |
| E | Jetson AGX Orin devkit | H5 | closed 2026-11-01: Orin SPE not supported |

Batch A runs in this order, one flash per image: H7's two console-less talker
images (fatal, then the non-fatal control), then H8's action images over
serial (N runs, `zpico_reply_slot_declines` read throughout), then H9's Rust
level image. H6 needed no new run.

Batch A's session (2026-10-26, nano-ros 9f2d7b4bb3): the board ran behind a
stock `rmw_zenohd` listening on the board's serial link (921,600 baud) and on
TCP for host peers. The board's transport was lpuart2; its console is on the
unwired lpuart0. Every image needed one local, uncommitted link fix, the
`.nros_boot_config` placement (issue 2077). The H9 image also needed a
wait-network stub (issue 2078) and its sched task stack pool in DTCM (issue 2084,
resolved 2026-10-27). Logs, dumps, configs and the local diffs are
kept with the island's run archive for 2026-10-26 (`board-batch/`).

## Why a separate phase

The code these items measure is on `main`. Its evidence so far comes from
emulators: the deadline sources from the QEMU mps2-an385 run in phase-436
Path B, and the park probe from ASI's FVP image in phase-436 A3. An emulator's
clock does not advance like silicon's. Phase-436 A3 records that the FVP
counter keeps running during WFI at a rate unrelated to elapsed time. So an
absolute latency, or a timing-dependent win, has to be re-taken on a board.

Spread across their source phases, these items read as open work nobody can
pick up. Gathered here, they form one list to work through when a board is
attached.

## Work items

### H1 — absolute park latency on S32Z silicon

- **Status:** BLOCKED (no S32Z270 board; batch B)

From phase-436 A3.

A3's loaded run on ASI's FVP image stays in phase-436. On FVP it can only show
that the probe measures the right thing in the right place: the probe and the
CTF trace share CNTVCT, which the FVP advances during WFI at a rate unrelated
to elapsed time. An absolute wake latency needs silicon (S32Z270), or a short,
low-idle capture under the 4.295 s wrap of the 32-bit CTF timestamp.

**Done when** the `rt-probe:` wake-latency figures from ASI's controller, run
on S32Z silicon with the same configuration as the FVP run, are recorded here
beside the FVP numbers.

### H2 — a platform deadline source winning on a real bare-metal board

- **Status:** BLOCKED (no bare-metal Cortex-M board, and a board crate that registers smoltcp's deadline source; batch C)
- **Issue:** [issue 2543](../issues/2543-deadline-source-unmeasured-on-hardware.md)

From phase-436 Path B.

Path B's target run was met on QEMU on 2026-10-16. With a live zenoh session
and a 50 ms budget, mps2-an385 printed `park bounded by Platform(0) at 27000 us`.
No run has been made on hardware. Today only the two QEMU boards,
`nros-board-mps2-an385` and `nros-board-esp32-qemu`, register smoltcp's
deadline source, so a silicon run first needs a bare-metal board crate that
registers it.

**Done when** a real board with a live session prints a `Platform(n)`-won park.
The report line fires on the first one, so the run answers within seconds.

### H3 — an 8-fragment RTPS burst on a free-running, tap-fed QEMU

- **Status:** DONE (2026-11-20, without root; batch D)

From [phase-441](archived/phase-441-rmw-on-target-verification.md) W6, for
[issue 0917](../issues/archived/0917-an536-fragmented-sample-never-syncs.md).

This is the one item here that is not silicon. It is a host setup no lane
provides. Phase-441 W6's fragmented leg passed in tree on 2026-10-20 on the
mps3-an536 FreeRTOS Cyclone listener: 725 of 751 samples of 10 576 bytes (eight
`DATA_FRAG`s each) arrived whole, in 5 of 5 runs, over slirp under
`-icount shift=auto`. The island's failure was on a different path: a QEMU
running free (no `-icount`) and fed unpaced frames from a root-provisioned
tap. That path needs root on the host, and no runner has it.

**Done when** the same listener, on a free-running QEMU behind a tap, either
keeps receiving whole 8-fragment samples for 45 s (then 0917 closes as not
reproduced) or drops them (then that run is 0917's first in-tree
reproduction, with the RX FIFO depth and the drain interval recorded).

**Done 2026-11-20, without root.** QEMU's LAN9118 model back-pressures a full
FIFO instead of dropping, so a tap would not have shown the defect either.
`nros_tests::wire::WireLink` paces frames at 100 Mbps and drops a frame the
NIC is refusing. That lane buffers about 9 full frames where the part buffers
about 6. On it, an 11-frame sample (the lane's equivalent of the part's
8-fragment burst) reached the listener 11-15 % of the time with a 5 ms polled
drain and 98-99 % with the interrupt-driven drain, over 6 free-running runs
each. Cell: `nros_freertos_an536_cyclone_listener_keeps_up_with_a_line_rate_burst`.
Issue 0917 is resolved; its archived text has the table.

### H4 — Cortex-M3 P99 wake latency on silicon

- **Status:** BLOCKED (no bare-metal Cortex-M board; batch C)

From phase-162 162.C. The items below carry 162.C's 2026-09-06 corrections
(`wake_alloc.rs` is gone, so the hooks are in `spin.rs`; the crate never had a
README). The bench once rotted into no build lane and did not compile
([0317](../issues/archived/0317-wake-latency-cortex-m3-bench-rotted-off-lane.md)); phase-313
resurrected it.

The `wake-latency-cortex-m3` bench (`packages/testing/nros-bench/`) builds in
the `freertos` fixture group and runs under QEMU, but QEMU's timing says
nothing about a silicon P99. The four items, unchanged in substance:

- [ ] **H4.1** (was 162.C.1) Procurement checklist in
      `docs/reference/hardware-procurement.md`: MPS2-AN385 or
      STM32F4-Discovery, OpenOCD / ST-Link / J-Link, a USB-UART adapter.
- [ ] **H4.2** (was 162.C.2) Programming guide for the bench on hardware: the
      capture command and the host-side parser invocation for its UART CSV.
- [ ] **H4.3** (was 162.C.3) Run it; assert P99 ≤ 100 µs across the three
      phase-141.D scenarios. Closes phase-141's spec-acceptance gate.
- [ ] **H4.4** (was 162.C.4) The 10× baseline: no-op
      `nros_rmw_runtime_wake_cb` AND `nros_rmw_runtime_wake_cb_from_isr` in
      `nros-node/src/executor/spin.rs`, measure, restore, and record the number
      in a new `wake-latency-cortex-m3/README.md`.

**Done when** H4.3 and H4.4 have numbers from the same board.

### H5 — the Orin SPE on a Jetson AGX Orin devkit

- **Status:** DROPPED (2026-11-01: the Orin SPE is not supported for now)

From phase-418 418.5 and 418.7. **CLOSED 2026-11-01, not done:** Orin SPE is
not supported for now, and phase-418 closed with it, including 418.4, 418.6
and 418.8.

- [x] **H5.1** (was 418.5) CLOSED 2026-11-01, not done. A non-`aon_echo` IVC channel in the AGX Orin DTSI,
      and its Linux-side owner (a small out-of-tree kernel module with a char
      device, or reuse of the echo channel's driver), with the kernel rebuild
      and flash steps documented. **Acceptance:** a loopback between a
      userspace process on Jetson Linux and the stock `ivc-echo-task` on the
      SPE, with the frame format matching `nvidia_ivc_mock_wire_format.rs`.
- [x] **H5.2** (was 418.7) CLOSED 2026-11-01, not done. A talker on the SPE reaching `ros2 topic echo` on
      Jetson Linux through the CCPLEX bridge and `rmw_zenoh_cpp`.
      **Acceptance:** an `interop::CELLS` row (no fixture row: the SPE side is
      flashed, not launched), and promoting `nros-board-orin-spe`'s
      `board-support.toml` row off tier 3 once a lane can assert it.

**Done when** H5.2's echo prints on the devkit. (Closed instead; see above.)

### H6 — a deliberate overrun reported through D1's channel on the S32K344

- **Status:** DONE (2026-10-26, batch A; it needed no new run)

From phase-474 T4. The host executor e2e and the native_sim fixture
(`violation_channel_e2e`) have landed. The QEMU leg stays in phase-474,
because it needs no board.

The board run of 2026-10-06 showed the overrun as timer-overrun and jitter
verdicts, not as `max-latency-runtime`. That was phase-474 I6, whose host half
has landed since (#1750). So this run is also the first board check of I6's
fix.

**Done when** a deliberate overrun on the MR-CANHUBK344 appears in the
violation ring read over SWD as a `max-latency-runtime` verdict.

**Met 2026-10-26.** The island's overrun acts (`RB_OVERRUN=300`; runs
`i2041-ov1` on nano-ros 8b95e90dd6, `i2065-ov1` on 5feeb32a7b) each stored
three `max-latency-runtime` verdicts in the SWD record, one per monitored
publisher of the overrunning timer tick, for example
`max-latency-runtime /mrm_handler/mrm_state measured=301 declared=149 (one dispatch, ms)`.
Evidence and the other board halves (phase-474 I6, I8, I9) are recorded in
[phase-474](archived/phase-474-safety-island-board-findings.md), "The board halves,
2026-10-26".

### H7 — the boot report's arena-exhaustion record, dumped from silicon

- **Status:** DONE (2026-10-26, batch A)

[Issue 1799](../issues/archived/1799-boot-report-arena-exhaustion-on-mr-canhubk344.md),
homed here from phase-474. Every other step of the path runs in a lane: the
host decode tests, and the QEMU `mps2/an385` boot-report fixture that dumps
the record with `pmemsave`. Only the MR-CANHUBK344 dump is missing.

**Done when** the issue's board run decodes to the same verdict as the QEMU
lane, and the issue is archived.

**Done 2026-10-26.** The fatal image halted in `arch_system_halt` and decoded
to `stage 4 RegisteringEntities`, `ARENA EXHAUSTED: an allocation of 48 bytes
did not fit, short by 16 bytes`, `set NROS_EXECUTOR_ARENA_SIZE >= 48`. The
non-fatal control decoded the same way and ran on. Both decodes are in the
archived issue.

### H8 — action goal completion rate on the MR-CANHUBK344, over serial

- **Status:** DONE (2026-10-26, batch A: not reproduced, 50 of 50 goals succeeded)

[Issue 0902](../issues/archived/0902-action-goal-completion-is-variable.md), moved
here from phase-474 on 2026-10-24. On a bare-metal serial board inside a real
ROS 2 graph, goals were accepted and then completed in 20 % to 90 % of runs on
one build. The native lane now gates the completion path end to end
(`just linux test-action-completion`, 3/3), but issue 1332 showed that lane
cannot exercise the reply-slot path at all: a one-slot table refuses nothing
there. Only the board, inside a real graph, has the peer population that
showed the symptom.

**Done when** a freshly built image on the MR-CANHUBK344 (`mr_canhubk3/s32k344`),
over its direct serial link, a router and a live ROS 2 peer, has its goal
completion rate recorded over enough runs to separate it from the 20–90 %
spread, with `zpico_reply_slot_declines` read during the run. Non-zero puts
the failure back on the reply-slot path; zero with goals still failing rules
that path out.

**Done 2026-10-26: not reproduced.** 50 of 50 goals SUCCEEDED over five fresh
boots: 5 goals, a 100 s idle soak, then 5 goals per boot, with live
`rmw_zenoh_cpp` peers. `zpico_reply_slot_declines` read 1 per boot, on the
TRANSIENT_LOCAL status queryable only; the action queryables declined 0. Issue
0902 is archived as not reproduced. The image needed a 32 KiB main stack; at
16 KiB main faulted before registration (the 0852 signature).

### H9 -- the Rust runner's Zephyr level worker frame on silicon

- **Status:** DONE (2026-10-26, batch A: 51,200 B confirmed)

From [issue 2065](../issues/archived/2065-zephyr-level-worker-frame-is-an-estimate.md)
(resolved by PR #2682). On the S32K344 the C runner's frame was measured at
13,312 B, and that is now `CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME`'s default.
The Rust runner's 51,200 B (`level_worker_frame_bytes`, Zephyr, Rust) comes from
QEMU mps2-an385 only: the `realtime-rust` `derived_bringup` fixture's setup
peak, 50,968 B in a debug build and 47,456 B in release, with a steady peak of
about 5.9 KB.

**Done when** the same fixture, built for `mr_canhubk3/s32k344`, has its
setup and steady peaks read on the board, and the Rust frame is confirmed or
corrected from them.

**Done 2026-10-26: 51,200 B confirmed.** On the board, read over SWD:

| profile | setup peak | steady peak (300 / 3,000 / 10,000 passes) | QEMU setup |
| --- | ---: | ---: | ---: |
| release | 46,868 B | 5,832 B | 47,456 B |
| debug (`CONFIG_DEBUG=y`) | 50,376 B | 5,968 B | 50,968 B |

Both are under the 51,200 B frame. The image needed its level stack in DTCM
(`MAX_SCHED_TASKS=1`, 64 KiB) to fit. In the debug build, the boot sched task's main
overflowed 32 KiB; at 56 KiB its high-water read 55,992 B. The release main
was not read.

### H10 -- the island's 21 parameters with parameter services, on the board

- **Status:** DONE (2026-11-10, with the fix for #2387)

Moved here 2026-11-05 from [phase-474](archived/phase-474-safety-island-board-findings.md),
which carried it as 446-W7 from the archived
[phase-446](archived/phase-446-contract-declares-parameters.md). The island
contract declares 21 parameters; with parameter services on, each one is an
entity, and every service is a queryable.

**Done when** the island's image builds and boots with parameter services on
native, native_sim and the MR-CANHUBK344, the demo reads VERDICT PASS on both
islands, and the board's heap use with the services is recorded here.

"Both islands" is the demo's two Zephyr islands today: the board
(`run-board.sh --target board`) and the QEMU island (`--target qemu`). The
native (Cyclone) island the phase-446 wording named was retired with the
legacy demo. The switch is one capability in the island's bringup,
`features = ["params", "param_services"]` in
`src/safety_island_bringup/system.toml`; all three entries take it from
there. The island keeps it off.

**Open, measured 2026-11-10 on the S32K344 (island 6b09fa7, nano-ros
ac23c0155b): the board image with the services does not boot.** Issue
[#2387](../issues/archived/2387-param-services-do-not-boot-on-the-s32k344-island.md)
has the detail. In short:

| | without the services | with them |
| --- | ---: | ---: |
| queryables / liveliness tokens (derived) | 4 / 25 | 22 / 46 |
| DTCM | 117,984 B | 137,312 B, does not link (+19,328 B, the executor's parameter home) |
| RAM (SRAM) | 262,976 B | 291,216 B (+28,240 B; `BUILTIN_INBOX` 19,800 B of it) |
| POSIX cond / mutex pools | 19 / 39 | 37 / 57 (the configure refuses below 37 conds) |
| main stack peak | 13,552 of 16,384 B | overflows 16,384 B during registration |
| heap peak | 68,280 of 94,720 B (act `h10-b24`) | 39,352 B at the overflow (stage 4); never reached FirstSpin |

To link at all the measurement image shrank the trace buffer to 36,864 B.
At a 16 KiB main the session opens and main overflows while registering
entities; at a 24 or 32 KiB main the session never opens (stage 2, `LAST
ERROR Transport`), although the same image without the services and a
24 KiB main passes the encore act. So the board's heap use with the services
cannot be recorded yet: no services image reaches FirstSpin.

The QEMU island fails the same way (run `h10-q1`): with the services on, its
16 KiB main overflows while the parameter services register, this time
caught by the MPU stack guard in a `__aeabi_memcpy4` (#2387 names the likely
by-value move). Neither island reads VERDICT PASS with the services. The
native and native_sim builds were not run in this round.

Runs (the demo's `tools/eval/run-board.sh encore`, planning simulator):
`h10-b1` (the shipped image, PASS, heap peak 68,272 B), `h10-b24` (no
services, 24 KiB main, PASS, heap 68,280 B, main 13,552 B), `h10-e1` and
`h10-e5` (services, 16 KiB main: overflow at stage 4), `h10-e2`, `h10-e3`,
`h10-e4` and `h10-e6` (services, 24 or 32 KiB main: no session; `h10-e2`
also hit the eDMA fault in #2387 after `h10-e1`'s halt), and `h10-q1`
(the QEMU island with the services: main overflow).

**Done 2026-11-10 (nano-ros fix branch for #2387 over ac23c0155b, island
6b09fa7 with the services switched on).** #2387 had three causes; the
"session does not open" was the platform heap. Its resolution has the detail
and every run. The board image with the services, with heap 129,536 B (the
largest that links beside them) and the trace buffer at 36,864 B, read
VERDICT PASS on the encore act (`i2387-h2`), and so did the QEMU island
(`i2387-q1`, 1 MiB heap). native and native_sim build and boot with the
services on.

| the board, encore act | without the services (`h10-b24`) | with them (`i2387-h2`) |
| --- | ---: | ---: |
| heap peak at FirstSpin | 41,232 B | 104,096 B |
| heap peak at the act's end | 68,272 B | 119,648 of 130,048 B |
| main stack peak | 13,552 of 16,384 B | 15,164 of 16,384 B |
| DTCM | 117,984 B (trace 53,248 B) | 116,896 B (trace 36,864 B) |
| RAM (SRAM) | 262,976 B | 326,544 B (heap 129,536 B) |

The services cost the board about 3.5 KiB of heap per service at boot
(18 services, +62,864 B at FirstSpin), 28,240 B of static SRAM and 15,296 B
of DTCM. Kept to the island's own budgets (the 24,576 B heap floor, an 8 KiB
DTCM guard, a trace buffer for the longest act) they do not fit: the heap
would need 144,224 B. The island keeps them off on the board; the QEMU
island and the host builds can carry them.

## Issues homed here

| issue | why it belongs here |
| --- | --- |
| [#0880](../issues/archived/0880-tcm-unused-while-sram-exhausted.md) | Re-homed 2026-11-05 from phase-474 (archived). Resolved 2026-11-09, archived: the island's board image (island 6b09fa7, nano-ros ac23c0155b) uses both TCMs, ITCM 18,108 of 65,536 B and DTCM 117,984 of 131,072 B, with SRAM at 262,976 of 327,680 B (80.25 %). One heap remains (the libc arena is 0 and the kernel heap 572 B); no residual gap is filed. |
| [#1806](../issues/archived/1806-zenoh-constrained-link-unvalidated-on-full-autoware-graph.md) | Re-homed 2026-11-05 from phase-474 (archived). Resolved 2026-11-09, archived: graph discovery off held against a 137-node Autoware domain with the gateway's liveliness ACL removed (40-node churn added 0 B to the island's link, heap peak 67,720 of 94,720 B), and a late-joining island read `/api/operation_mode/state` from the publisher's cache 1.3 s after boot (run z1806-lj1). |
| [#0913](../issues/archived/0913-the-debugger-is-not-a-passive-instrument.md) | Moved 2026-11-09 from phase-478. Resolved 2026-11-09, archived: SWD reads in attach mode do not halt; halts up to 55 s keep the serial session, the gateway expires it at the 60 s lease, and the island re-opens on its own 70 s after a 65 s halt (run w1). |
| [#2387](../issues/archived/2387-param-services-do-not-boot-on-the-s32k344-island.md) | Filed 2026-11-10 from H10: the island's board image with parameter services on did not boot. Resolved 2026-11-10, archived: the service sets are built in place (main 15,164 of 16,384 B) and carved one per declared node (-4,032 B DTCM), eDMA v3 channels are quiesced at boot, and the "no session" was the platform heap (peak 119,648 B with the services). |
| [#2366](../issues/archived/2366-transient-local-history-query-is-issued-once.md) | Resolved 2026-11-21: a transient-local publisher declares its `@adv` token and a subscription re-queries when one appears, so a late publisher and a session re-open are re-read. The serial-board cost is [#2776](../issues/archived/2776-tl-adv-cost-on-serial-board.md). |
| [#2776](../issues/archived/2776-tl-adv-cost-on-serial-board.md) | Filed 2026-11-21 from #2366. Resolved 2026-11-21, archived: on the S32K344 island the fix costs +1,864 B of heap per transient-local subscription, about 1 KB per transient-local publisher, about 190 B of tx per `@adv` token and one extra history reply; the first latched value still arrives 1.11 s after reset, and the island's heap headroom with the fix is 248 B above its floor. |
| [#1822](../issues/1822-can-link-priority-mapping-blocked-by-join-size.md) | Re-homed 2026-11-05 from phase-474 (archived). The CAN link's priority mapping waits on upstream: a QoS `Join` exceeds the CAN FD MTU. |
| [#1799](../issues/archived/1799-boot-report-arena-exhaustion-on-mr-canhubk344.md) | H7: resolved 2026-10-26, archived. |
| [#0902](../issues/archived/0902-action-goal-completion-is-variable.md) | H8: not reproduced 2026-10-26, archived. |
| [#2077](../issues/archived/2077-nros-boot-config-orphan-lands-in-s32k344-ivt-header.md) | found by batch A: typed entries did not link on the S32K344 without a local section placement. Resolved 2026-10-26 (the module places the section in rodata), archived. |
| [#2078](../issues/archived/2078-zephyr-rust-serial-image-needs-wait-network.md) | found by batch A (H9): a serial-only Zephyr Rust image did not link. Resolved 2026-10-26 (the wait is defined without sockets), archived. |
| [#2084](../issues/archived/2084-zephyr-tier-stack-pool-ignores-stacks-in-dtcm.md) | found by batch A (H9): the serial Rust level image overflows RAM by 30,028 B on the S32K344; `CONFIG_NROS_ZEPHYR_STACKS_IN_DTCM` does not move the sched task stack pool. Resolved 2026-10-27 (the sched task stacks follow the knob through `CONFIG_NROS_ZEPHYR_SCHED_TASK_STACKS_IN_DTCM`), archived. |

## Not in this phase

- Work that is blocked on a downstream project rather than on a board, such as
  ASI's port to the one node type before A3's loaded run. It stays in
  phase-436.
- Designing new hardware lanes or a hardware-in-the-loop harness. Phase-162
  owns the harness.
