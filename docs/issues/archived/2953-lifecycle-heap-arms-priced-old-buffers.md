---
id: 2953
title: "The heap defaults priced on one lifecycle machine still carry its old 40,960 B of service buffers, about 39 KB more than a machine now boxes"
status: resolved
type: tech-debt
severity: low
area: [sizing, lifecycle, zephyr, freertos, threadx]
related: [phase-554, 2919]
found: 2026-11-24
resolved: 2026-12-02
---

## What

Until phase-554 W5 (issue 2919), a lifecycle state machine's five servers each
owned a request and a reply buffer of the image's generic service size, 4,096 B
by default: 40,960 B of buffers per machine. W5 sizes each buffer for its own
lifecycle message instead, 1,744 B per machine
(`LIFECYCLE_MACHINE_BUFFER_BYTES`, nros-node `lifecycle_services.rs`).

The per-machine term of the heap floor (`NanoRosServiceHeap.cmake`,
`nros_sizing_descriptor::service_heap`) moved with it. The ONE-machine bases
did not, because they are measured, not derived:

- Zephyr: `default 196608 if NROS_CAPABILITY_LIFECYCLE` in `zephyr/Kconfig`,
  and `NROS_ZEPHYR_HEAP_ONE_LIFECYCLE_MACHINE` (196,608) in
  `zephyr/cmake/nros_heap_floor.cmake`. The knob help's measurement says
  lifecycle cost about 64.5 KiB of that, with the 40,960 B of buffers in it.
- FreeRTOS and ThreadX: the heap or byte-pool defaults their lifecycle images
  were measured on.

Each now carries about 39,216 B (40,960 - 1,744) that no image allocates.
That is the safe direction, so nothing fails, but it is RAM a small board
cannot spare.

## Fix

Re-measure each base on a one-machine image built after W5, as the knob help's
existing measurements were taken (boot record, `read-boot-report.py
--heap-headroom`, or the image's last `nros: heap peak` line), and lower the
arms to the new peak plus the documented floor. Re-check the per-machine
remainders at the same time: they are the cost beyond the buffers, so they
should not move.

## Acceptance

- Each arm is re-measured, with the number and the image named beside it.
- Features' `zephyr_mps2_c_lifecycle_pair_xrce` (two machines, no heap
  stated) still boots on the derived floor.

## Resolved (2026-12-02)

**Zephyr: the one-machine base is 132 KiB (135,168), down from 196,608.**
Re-measured on main after phase-554 W5, each image's last `nros: heap peak`
line, Zephyr 3.7, one lifecycle machine each:

| image | board, RMW | peak |
| --- | --- | --- |
| one managed C talker (features' `c_lifecycle.launch.xml`, a scratch image) | mps2/an385, XRCE | 108,128 (steady over 130 s of publishing) |
| features' `zephyr_rust_lifecycle` | native_sim/native/64, zenoh | 65,072 |
| features' `zephyr_rust_qos` (two parameter-serving nodes) | native_sim/native/64, zenoh | 81,296 |
| features' `zephyr_cpp_params` | native_sim/native/64, zenoh | 43,072 |

The XRCE image is the worst: 108,128 + the 24,576-byte floor is 132,704,
rounded up to 132 KiB. `NROS_ZEPHYR_HEAP_ONE_LIFECYCLE_MACHINE` and the
knob's help (`knobs.toml`, generated into `zephyr/Kconfig`) carry it. The
per-machine remainders are unchanged: they are the cost beyond the buffers.

Acceptance: features' `zephyr_mps2_c_lifecycle_pair_xrce` (two machines, no
heap stated) derives 218,832 B (135,168 + 49,152 for the second parameter node
+ 34,512 for the second machine) and boots on it: both managed talkers publish
(234 samples in 150 s), last line `nros: heap peak 163920 of 219344 bytes
(55424 free at the peak)`, above the 24,576-byte floor. The first of two runs
failed at session open because the Agent did not answer the participant
create (`got status 255 within 1000 ms`), before any lifecycle allocation;
the second was clean.

**FreeRTOS and ThreadX carry no lifecycle arm.** Their defaults
(`NROS_FREERTOS_ZENOH_HEAP_KB` / `_DDS_HEAP_KB`, ThreadX's
`*_WORKING_SET_BYTES`) were measured on an action server and talker
templates, not on a lifecycle image, so no 40,960 B of old buffers is in them.
Their per-machine term (`cmake/NanoRosRtosServiceHeap.cmake`,
`nros_sizing_descriptor::service_heap`) already prices 1,744 B.

**A stated heap below the services' own bytes is refused at configure.**
Every parameter-serving node boxes 12 x `PARAM_SERVICE_BUFFER_SIZE` bytes of
buffers and every lifecycle machine 1,744 B (plus five 648-byte server handles
on XRCE) before anything else runs, so a heap below their sum can never boot.
`_nros_zephyr_heap_least` computes that sum, and the Zephyr resolver stops
with a `FATAL_ERROR` naming it. A value between it and the derived floor still
only warns. Measured on the pair image with `NROS_OVERRIDE_MEMORY_HEAP_BYTES=100000`:

```
nros: NROS_MEMORY_HEAP_BYTES=100000 cannot hold this image's own parameter
and lifecycle services: their servers alone allocate 108272 bytes from this
heap (2 parameter nodes x 49152 + 2 lifecycle machines x 4984), before
anything else the image needs.
```

The bound is the services' bytes alone, never a measured peak, so it cannot
refuse an image that would boot.
