---
rfc: 0142
title: "Executor trace timeline: one event stream, one viewer format"
status: Stable
area: runtime-api
since: 2026-11
last-reviewed: 2026-12
implements-tracked-by: [phase-578]
amends: []
supersedes: []
superseded-by: null
---

# RFC-0142 — Executor trace timeline

**Status:** Stable (ruled 2026-11-26). Drafted the same day for phase-578
W11. All three questions were ruled as drafted (see "Rulings" below). Nothing
is built yet, and no code is written until phase-575 W5 (budget enforcement
and deadline monitors on FreeRTOS) lands, because that work item writes the
emitters for D1's new events. Tracked by phase-578 W11.

## Summary

A user should be able to record what an image's executor and scheduler did:
- which callback ran when, and on which task;
- when each scheduled job was released and when it finished;
- when a task ran out of budget and was throttled;
- when a deadline was missed.

Then they should be able to open the recording on a timeline in a viewer that
already exists.

Most of the pieces exist, but nothing joins them:
- The executor already emits most of these events through one seam.
- Each platform already has a way to record them.
- One platform already converts its recording for a viewer.

This RFC picks the event set (D1) and one viewer format, Perfetto (D2). It
then adds:
- one host-side converter from each platform's recording to that format (D3);
- one clock rule (D4);
- the cost rule (D5);
- an acceptance test that checks the result with the viewer's own reader, not
  with our decoder (D6).

## What exists (main, 2026-11-26)

**The event stream.** `nros_node::executor::callback_trace`, behind the
`trace-callbacks` feature, emits `(marker_id, arg)` pairs, two `u32`s each,
through one installed sink (`set_trace_sink`; C `rclc_set_trace_sink`). The ids
are frozen and append-only:

| id | event | arg |
| --- | --- | --- |
| 1..=15 | application markers (`rclc_trace_marker`, `rclcpp::trace_marker`) | the app's own |
| 16 | callback registered | `handle << 8 \| kind` |
| 17 | (retired name chunk, reserved) | |
| 18 / 19 | callback start / end | `handle` |
| 20 | name chunk | `handle << 24 \| 3 bytes` |
| 21..24 | violation, then its fqn hash, measured, declared | `seq << 8 \| rule code`, ... |
| 25..27 | sample taken, then its stamp (sec, nanosec) | `handle << 24 \| take seq`, ... |

A violation's rule code indexes `monitor::RULE_IDS`, which is also
append-only. It already has `deadline-miss-runtime` (code 4) and
`timer-overrun-runtime` (code 8). So a deadline miss the executor's monitor
detects is already in the stream, timestamped at detection, on the same clock
as the dispatches it judges.

**The recorders, one per platform:**
- **Zephyr:** the default sink is `sys_trace_app_marker`, carried by a
  patch on our Zephyr branch, so the events land in Zephyr's CTF stream next to
  its own thread switches. `nros-tests` decodes that stream (`ctf.rs`) and
  `zephyr_ctf_markers.rs` asserts on it.
- **FreeRTOS:** with `NROS_TRACE=1` the MPS2-AN385 board builds
  Tonbandgeraet, which records task switches, queue operations and ISRs into a
  RAM snapshot. The snapshot is dumped over semihosting when the run ends
  (`trace_dump.c`), and `just freertos trace` converts it with `tband-cli` to a
  Perfetto file. No board installs an executor sink there, so the timeline
  shows tasks but no callbacks.
- **Bare metal and POSIX:** no recorder.

**The viewers:**
- FreeRTOS reaches Perfetto, but only for task-level events.
- Zephyr's CTF stream has no in-tree path to any viewer.
- The decoder that turns the marker ids into named callback slices lives in a
  downstream project, not here.

So today:
- a FreeRTOS user sees task switches with no callbacks;
- a Zephyr user has callbacks in a file that only a test reads;
- nobody can see a budget being throttled, because nothing enforces one yet
  (phase-575 W5).

## Decisions

### D1 — the event set: reuse the stream, add four ids and one rule

Every event goes through the existing sink with the existing two-word shape.
There is no second seam, and no event is redefined.

**Already there, used as is:**
- callback register, name, start and end (16, 18, 19, 20);
- sample taken (25..27);
- application markers (1..15);
- **deadline miss:** a violation with rule `deadline-miss-runtime`, with
  `measured` and `declared` in microseconds.

Phase-575 W5's deadline monitor must report a miss through the executor's
existing violation path, not through a new event. Then the trace, the log line
and `/diagnostics` all get the same miss from one report, as every other rule
already does.

**New ids, appended:**

| id | event | arg | emitted |
| --- | --- | --- | --- |
| 28 | job released | `task << 24 \| job seq` (seq low 24 bits) | when a scheduled task's job is released: the start of its deadline window |
| 29 | job complete | `task << 24 \| job seq` | when that job's last callback returns |
| 30 | budget exhausted (throttled) | `task << 24 \| job seq` | when the budget server stops the task |
| 31 | budget replenished | `task << 24 \| job seq` | when the server lets it run again |

**New rule, appended to `RULE_IDS`:** `budget-overrun-runtime` (code 18). It
is reported as a violation, with `measured` the time the job ran and
`declared` its `budget_us`. Events 30 and 31 draw how long the task was
throttled; the violation is the instant a person reads and the log reports.
Phase-575 W5 owns both emitters; this RFC owns only the ids and their meaning.

**Which task an event belongs to.** Events 28..31 carry the scheduled task's
index (its position in the image's sched task table, so at most 255 tasks) in
the top 8 bits, and the converter (D3) attributes them by that field, never
by the thread that happened to be running.

The current thread would be wrong for half of them. 28 and 29 are emitted on
the task's own thread. But the budget server detects exhaustion (30) while the
job is still running past its budget, and refills it (31), from a timer or tick
context: a timer ISR on the bare-metal pattern (`sporadic_timer.rs`), and an
ISR or the timer daemon task on FreeRTOS. Crediting those to the running
thread would put them on the wrong track.

The converter binds a task index to a thread the first time that task's 28
arrives, since a release is emitted on the task's own thread. A 30 or 31
always follows its job's 28, so it is drawn on the right track even though it
was emitted elsewhere.

The existing `handle` events are different: they are emitted inside the
dispatch, on the thread running the callback. So they are still attributed by
the recorder's context switches (Zephyr's thread switches, Tonbandgeraet's
task switches), which is how the same slot index is already told apart across
several executors.

A recorder with no context switches (bare metal) has a single executor, so
the `handle` events need no attributing. If a later recorder has threads but
does not record switches, it must carry an executor id on those events before
it is supported, rather than guess.

A deadline miss that a deadline timer detects while the job is still running
is emitted from the timer's context too. It needs nothing extra, because a
violation names its entity through its fqn hash (event 22).

**Not in the set, deliberately:**
- OS-level events (queue operations, ISRs, semaphores). The recorder already
  captures these; repeating them through our sink would only double the cost.
- RMW-internal events (zenoh-pico reads, lease ticks). That is a different
  layer, and it would need its own RFC.

### D2 — the format: Perfetto

The output a user opens is a Perfetto trace, in the protobuf `TrackEvent`
form, viewed at ui.perfetto.dev or with `trace_processor`. The recording stays
whatever each platform's recorder writes (D3); Perfetto is only what the
converter writes.

| | Segger SystemView | CTF | Perfetto |
| --- | --- | --- | --- |
| Viewer | Segger's desktop app; free for non-commercial use only, licence needed for commercial use | Trace Compass (Eclipse desktop) or babeltrace2 (text only) | browser, nothing to install; `trace_processor` for scripted queries |
| Recording side | Segger's target library and RTT, which needs a J-Link probe. QEMU has no RTT, so the acceptance run cannot use it | Zephyr writes it natively; FreeRTOS has no writer | none needed; converted on the host |
| Shows our callbacks as slices | yes, through user modules | only with a custom Trace Compass XML analysis written for our ids | yes: slices, instants, counters and flow arrows are built in |
| Already used here | no | Zephyr recording, test-only | FreeRTOS, through `tband-cli` |
| Licence for us | target library under Segger's terms, viewer proprietary | open | open (Apache-2.0) |

**Perfetto, as ruled.**
- It is the only one of the three that a user can open with nothing installed.
- It is already where the FreeRTOS path ends.
- It draws a callback as a slice, a deadline miss as an instant and a sample
  taken as a flow arrow into its callback, with no viewer-side configuration.

SystemView is ruled out by the probe it needs and by its licence for
commercial users. CTF is a good recording format, and Zephyr keeps writing it,
but as a viewing format it needs a desktop IDE and a custom analysis before it
shows anything of ours.

### D3 — one converter, one reader per recorder

`nros trace convert <recording> -o <out>.pftrace` is a new CLI verb that does
three things:
1. A reader per recorder extracts the platform's own tracks (threads or tasks,
   with their switches) and our marker pairs, all with timestamps on the
   recorder's clock.
2. A single decoder turns the marker pairs into named tracks: one per
   callback, nested under its thread, plus job windows, throttled intervals,
   violations and take arrows.
3. A single writer emits the Perfetto protobuf.

**The readers:**
- **CTF (Zephyr):** promote the reader `nros-tests` already has (`ctf.rs`),
  which decodes against the building tree's TSDL metadata, to a library crate
  that both the CLI and the tests use.
- **Tonbandgeraet (FreeRTOS):** the FreeRTOS board installs a sink that
  records each pair as a Tonbandgeraet value marker
  (`tband_valmarker(marker_id, arg)`), so the pairs travel in the same
  snapshot as the task switches. The reader decodes Tonbandgeraet's binary
  format itself.

  Two constraints on that reader:
  - `tband-cli` is GPL-3.0 and is not linked or vendored into the CLI.
  - Tonbandgeraet's evaluation records its format as still subject to change.
    So the reader is pinned to the submodule's commit and is tested against a
    recording captured with that commit.

  If decoding it ourselves proves larger than its value, the fallback is
  `tband-cli`'s own Perfetto output, merged with ours: Perfetto traces are
  sequences of packets, so two files on one clock can be concatenated. W11's
  first step measures which of the two is smaller.

The decoder is the in-tree copy of what the downstream project does today. It
keeps the existing rules from `callback_trace.rs`:
- a name chunk binds by its handle;
- a 22..24 or 26/27 without the event it follows is dropped, never guessed;
- an id the decoder does not know is an error, not a skip.

### D4 — one clock: the recorder's

Every event's timestamp is the one the recorder put on it: Zephyr's CTF
timestamp, or Tonbandgeraet's cycle counter. The converter never mixes clocks
and never re-times an event.

The executor judges a deadline on its own clock, and the trace shows the
violation at the moment it was detected. So the trace is evidence of what the
executor decided, not a second judgement of it.

Under QEMU, guest time per instruction depends on host load unless icount is
fixed (issue 2971). A trace's durations are therefore meaningful only from a
run under a fixed shift. The acceptance test uses the `_measured` launchers,
which return `FixedIcount`.

### D5 — cost: nothing unless asked for

The new ids sit behind the same `trace-callbacks` feature as the rest, so an
image built without it carries no call sites. With it on and no sink
installed, each event costs one atomic load and one branch, as the existing
ones do.

The FreeRTOS value-marker sink is compiled only under `NROS_TRACE=1`. The
Tonbandgeraet snapshot buffer, 16 KiB on MPS2-AN385 today, is the only RAM the
feature adds there, and it shows in the size report `nros build` prints
once phase-578 W1 lands.

### D6 — acceptance checks the viewer's own reader

The phase's acceptance is "a QEMU run's trace opens in the chosen viewer and
shows an injected deadline miss."

Checking that with our own decoder would prove only that our writer and our
reader agree. So the test opens the converted file with Perfetto's
`trace_processor_shell` and queries it, asserting that:
- a slice exists for the callback;
- a job window encloses it;
- a `deadline-miss-runtime` instant falls after the window's deadline.

**Ruled:** provision `trace_processor_shell` through
`nros-sdk-index.toml` as a pinned prebuilt, one binary for each host
architecture. It is fetched by `nros setup` like any other tool and never
downloaded by the test.

**Not chosen:** checking the file against Perfetto's published protobuf
schema only. That needs no binary, but a file can parse against the schema and still
show nothing in the viewer.

The run itself: a FreeRTOS MPS2-AN385 fixture (phase-575 W5's board) whose
scheduled task has a deadline its callback is built to miss. It runs under
the fixed-icount launcher, and the fixture is built in the build stage like
every other.

A Zephyr run of the same image follows, with the same assertions through the
CTF reader. That is the check that two recorders produce one timeline.

### D7 — a portable recorder: the timestamped RAM ring (2026-12-18, GitHub #7073)

D3 names one recorder per platform and leaves bare metal and POSIX without
one. In practice only Zephyr (CTF) and the MPS2-AN385 FreeRTOS board
(Tonbandgeraet, kernel events only) record anything. On MPS3-AN536 FreeRTOS,
S32Z270 FreeRTOS, FreeRTOS on POSIX and Linux, an image built with
`trace-callbacks` pays for the events and keeps none.

**The recorder.** `nros_node::executor::trace_ring`, behind the `trace-ring`
feature (which implies `trace-callbacks`, and is forwarded by `nros`, `nros-c`
and `nros-cpp`), is an overwrite-oldest ring of 16-byte records in RAM:

| word | content |
| --- | --- |
| 0 | `marker_id << 24 \| sequence` (low 24 bits) |
| 1 | `arg` |
| 2, 3 | timestamp, nanoseconds, low then high 32 bits |

It is sized by the image knob `trace.ring_bytes` (`NROS_TRACE_RING_BYTES`,
default 8192), rounded down to a power of two records. It is written in core,
so it is the same code on every board, and it is lock-free: a writer reserves
a slot with one `fetch_add`, marks it busy and publishes word 0 last. A reader
skips a slot that a writer is in or has lapped, and counts it. It never
guesses.

**The timestamp: the recorder stamps it, on entry.** The sink ABI stays
`unsafe extern "C" fn(u32, u32)`. The ring's sink, `nros_trace_ring_sink`,
reads the platform's monotonic clock (`nros_platform_clock_ns`, through
`Clock::steady`) when it is entered and stores the reading with the event.
This is D4's rule ("every event's timestamp is the one the recorder put on
it") applied to the new recorder, so every board follows one rule. Zephyr's
CTF stamps an `app_marker` the same way.

The alternative was to widen the ABI to `fn(u32, u32, u64)` with a timestamp
the executor read. It was rejected for two reasons:
- it would break every sink already installed, by applications and by C shims;
- Zephyr's CTF event carries its own timestamp anyway, so the field would put a
  second clock, which can disagree with the first, into that stream.

The clock is the one the executor uses to judge deadlines and timer periods.
So a callback's release (its start, 18), its completion (19) and a marker the
application places at actuator-command egress (1..15) can be compared
directly. The clock is boot-relative and means nothing to a peer.

**Installation.** The executor installs the ring as the DEFAULT sink when it
is assembled, with `set_trace_sink_if_unset`. A sink the application
installed before opening its executor is kept. No board code is involved, so
the cargo, CMake and NuttX roads all get the ring the same way. Zephyr never
enables `trace-ring`, because it keeps CTF and its own CTF RAM ring
(`zephyr.trace_ring_bytes`).

**Delivery.** `trace.callbacks` is an image knob on every platform.
- On the cargo road, the CLI's facade turns on `nros/trace-callbacks` and, with
  a non-zero `trace.ring_bytes`, the board crate's `trace-ring`. Only a board
  with no platform recorder declares `trace-ring` (Linux, and FreeRTOS on POSIX,
  MPS3-AN536 and S32Z270), so asking the crate keeps the ring off Zephyr.
- On the CMake road, `nros_feature_set` reads the same two knobs, as the build
  scripts will see them (`nros_image_env_value`), and adds `trace-callbacks`
  and `trace-ring` for nros-c and nros-cpp. Zephyr never calls it.

**The capture file, `NRTR` version 1.** This is what moves the ring off the
target, and what D3's reader for this recorder reads. All fields are
little-endian. A 48-byte header comes first:

| bytes | field |
| --- | --- |
| 0..4 | magic `NRTR` |
| 4..6 | format version, 1 |
| 6..8 | entry size in bytes, 16 |
| 8..12 | clock id: 1 = the platform monotonic clock, in nanoseconds |
| 12..16 | ring capacity, in records |
| 16..20 | events written since the ring was cleared, modulo 2^32 |
| 20..24 | events overwritten, modulo 2^32 |
| 24..28 | slots skipped because a writer was in them |
| 28..32 | number of entries that follow; `0xFFFFFFFF` means "to end of file" (a streamed capture) |
| 32..40 | clock resolution in nanoseconds, the smallest non-zero difference two readings can show; 0 = not stated |
| 40..48 | reserved, zero |

Then come the entries, oldest first:

| bytes | field |
| --- | --- |
| 0..4 | id |
| 4..8 | arg |
| 8..16 | timestamp, nanoseconds |

An id below 255 is a marker event from the D1 table. Two ids are entries of
the file itself and never appear on the sink:
- **gap**, `0xFFFFFFFF`: `arg` events were lost at this point, because the
  drain fell a whole ring behind or a slot was overwritten while it was
  being read. A reader reports the gap. It never pairs a start across one.
- **drain**, `0xFFFFFFFE`: one flush of a streamed capture ended here. The
  timestamp is when the flush began, on the trace clock, and `arg` is how
  long it took, in nanoseconds (saturating). This states what capturing
  cost, so a reader can tell that cost apart from the timing being measured.

A timestamp is only as fine as the clock. FreeRTOS's monotonic clock, for
example, counts 1 ms ticks, so a callback that takes 30 µs starts and ends at
the same reading. The header states the resolution, and a reader shows such
a duration as "below the resolution", never as zero.

A capture is written in one of two forms:
- **Snapshot:** the header carries the real entry count. Use this when the
  ring is read once, at the end.
- **Stream:** the header says "to end of file", and a drain task running at
  the lowest priority appends new entries every flush. A run that is killed
  keeps everything up to its last flush.

**What streaming costs, measured.** Each flush's drain entry is the
measurement (GitHub #7073, a talker image with one 1 s timer):

| image | flush every | cost of one flush |
| --- | --- | --- |
| Linux, a host thread | 100 ms | 0.7–94 µs |
| FreeRTOS on POSIX | 100 ms | 0 (below the 1 ms tick) |
| MPS3-AN536 under QEMU, over semihosting | 100 ms | 0–1 ms, at the 1 ms tick |

On MPS3-AN536 a flush can cost up to about 1 ms of every 100 ms, and while
it runs the guest is stopped in a semihosting call. That is the same order as
the timing an island measures: a 4 ms release-to-egress path, for example.
So a streamed capture there perturbs what it measures, and the drain entries
show by how much. For timing work under QEMU, read the ring from guest memory
instead (`--trace-from memory`, below), which runs nothing in the image.

**The reader.** `nros trace show <capture>` decodes a capture through the
marker table that ships with the CLI (`data/trace-markers.json`). It prints
the timeline, then each callback's runs and its minimum, mean and maximum
duration, then what capturing cost and what was lost. `--json` gives the same
as one object. It follows D3's rules:
- a name binds by its handle;
- an event that binds to the one before it is dropped, and counted, when
  that event is missing;
- a gap ends every open span;
- an id the table does not know is an error.

It is the D3 reader for this recorder; D3's Perfetto writer can take its
decoded events as input.

**Read from guest memory, for QEMU (2026-12-19).** `nros run --trace
--trace-from memory` captures with nothing running in the image: no drain
task and no semihosting call. The image records into the ring as always. The
host asks QEMU's human monitor for the ring's bytes (`pmemsave`) every poll
period (`--trace-poll-ms`, default 200) and once more before the run is torn
down. It appends what is new to a streamed `NRTR` capture, so the reader is
the same one. The monitor goes on a socket in the run directory
(`args.monitor`, which the QEMU line renders as `-monitor`).

The host finds the ring through two symbols in the image's ELF:
`nros_trace_ring` (the ring, `#[repr(C)]`) and `nros_trace_ring_layout` (its
descriptor). The descriptor is eleven little-endian `u32` words, so the host
compiles none of the ring's layout into itself:

| word | field |
| --- | --- |
| 0 | magic `NRTL` |
| 1 | descriptor version, 1 |
| 2 | ring capacity, in records (a power of two) |
| 3 | bytes per record, 16 |
| 4 | offset of `next` in the ring |
| 5 | offset of `epoch` |
| 6 | offset of `full` |
| 7 | offset of the first slot |
| 8 | clock id, as in the capture header |
| 9, 10 | clock resolution in nanoseconds, low then high; 0 = not stated |

The resolution is the platform's run-time answer, so the executor writes it
when it installs the ring. Until a port states one (the R52 generic timer is
GitHub #7126), it reads 0, which the reader prints as "not stated".

*Loss is always stated: the write count is 64 bits.* The reader must say
exactly how many events it did not recover, and a 32-bit count wraps on a
long run. A Cortex-M3 has no 64-bit atomic, so the count is two words:
- `next`: the 32-bit counter every writer reserves its slot with;
- `epoch`: the half-laps of `next` that writers have acknowledged. The writer
  that reserves `2^31` adds one, and so does the one that reserves `0` once
  the ring is full.

The count is `(e / 2) << 32 | next`, where `e` is `epoch` corrected by parity:
an `epoch` whose low bit differs from `next`'s top bit is one half-lap behind,
and one is added. Half-laps, not laps, are what make a read that catches the
acknowledging writer late come out exact. The rule holds while that writer is
under 2^31 events late. The image's `trace_ring::written_total` and the host's
reader are its two spellings, each with the same test cases.

Each poll writes:
- every record written since the last poll, oldest first;
- a gap entry carrying exactly what was not recovered: the ring lapped the
  reader between polls, or a slot was overwritten.

So a burst that outruns the poll period shows up in the decoded timeline as
"N event(s) lost", never as silence.

*Torn reads: refused without icount.* One `pmemsave` is a snapshot only if
the vCPU does not run while QEMU copies the bytes, and QEMU guarantees that
for a monitor command only under `-icount`. So `--trace-from memory` is
refused unless the plan's icount stops the vCPU for the monitor
(`require_icount(IcountNeed::VcpuStoppedForMonitor)`). Reading the count
before and after the copy, and discarding the slots that changed in between,
was the alternative. It was not taken: it would trade a refusal for a capture
whose torn slots can only be guessed at, and every QEMU board here runs with
icount already. Inside a snapshot, a slot a writer was in when the vCPU
stopped still carries its busy marker. The reader leaves it for the next
poll, and counts it lost only on the last read.

`--trace-from memory` is refused, and the refusal names the cause, when:
- the runner is not QEMU;
- the plan has no icount;
- the ELF has no ring, because the image was built without `trace.callbacks`.

**Still to come, in later steps of GitHub #7073:**
- a reader for the ring in D3's converter.

## Rulings (2026-11-26)

The user ruled all three questions as drafted, relayed by the manager session.

1. **A budget overrun is its own violation rule, `budget-overrun-runtime`**
   (appended to `RULE_IDS`, code 18), not only the throttle interval. It then
   reaches the log line and `/diagnostics` the way a deadline miss does, and
   events 30 and 31 still draw how long the task was throttled.
2. **The viewer format is Perfetto.** SystemView and CTF are not viewer
   formats here; Zephyr keeps CTF as its recording format, read by D3.
3. **The SDK provisions `trace_processor_shell`** as a pinned prebuilt per
   host architecture in `nros-sdk-index.toml`, fetched by `nros setup`. The
   acceptance test queries the converted trace with it and never downloads
   it itself.

Phase-575 W5's owner was told about ids 28..31 and the new rule, since that
work item writes their emitters.

## Not decided here

- **A run-time verb** (`nros run --trace`) that captures and converts in one
  step. It would follow once D3 exists. Capture today is per platform
  (`NROS_TRACE=1`, `CONFIG_TRACING_CTF`).
- **Streaming capture.** RTT, or Tonbandgeraet's streaming backend over a
  serial line, for runs longer than a RAM snapshot.
- **Bare-metal and POSIX recorders.**

## Changelog

- 2026-12-19 — D7: a capture read from guest memory under QEMU (`--trace-from
  memory`). The ring's write count is two words wide (`next` and a half-lap
  `epoch`), the ring and a layout descriptor are exported for the host, and
  the read is refused without icount (GitHub #7073).
- 2026-12-18 — Added D7: a portable RAM-ring recorder for the boards that
  have no platform recorder. The recorder stamps each event on entry with the
  platform monotonic clock, and the sink ABI is unchanged (GitHub #7073).
- 2026-11-26 — Ruled: all three questions as drafted (a budget overrun is
  its own rule, `budget-overrun-runtime`; Perfetto; `trace_processor_shell`
  provisioned by the SDK for acceptance). Draft to Stable; work is phase-578
  W11, after phase-575 W5.
- 2026-11-26 — Refined D1, from phase-575 W5's owner: events 28..31 carry
  the sched task index in their top 8 bits (seq in the low 24), and the
  converter attributes them by that field. Exhaustion (30) and refill (31)
  are detected in a timer or tick context, not on the task's own thread, so
  attributing by the running thread would credit the wrong task.

## Related

- RFC-0002 (the execution model: `budget_us`, `deadline_us`,
  `deadline_policy`).
- RFC-0016 (RTOS scheduling and the Tonbandgeraet validation).
- RFC-0017 (the sporadic budget timer).
- RFC-0102 (the logger hierarchy, which a violation also reaches).
- Phase-575 W5 (the budget and deadline emitters).
- Phase-578 W11 (this work item).
- Issue 2641 (the application marker block).
- Issue 2766 (the Zephyr CTF marker patch).
- Issue 2971 (guest time under QEMU icount).
