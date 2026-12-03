---
id: 917
title: "The emulated LAN9118 RX FIFO cannot hold an 8-fragment RTPS burst,
  and a 5 ms RX poll drains it far too late"
status: resolved
type: bug
area: rmw, platform
related: [issue-0836, issue-0889, issue-0749, phase-441, phase-512]
resolved: 2026-11-20
resolved_in: "the change that archives this issue"
---

**Home: [phase-512](../../roadmap/phase-512-on-hardware-measurements.md)** (H3) — re-homed 2026-10-23 from phase-441, archived that day. Its in-tree witness passed over slirp under `-icount` (phase-441 W6, 2026-10-20), so what is left is the tap-fed, free-running path.

## Symptom

On `mps3-an536-freertos` with a real ROS 2 peer, a subscription whose samples
span several RTPS fragments delivers **nothing at all** in most runs of the
same binary, while a single-datagram sample on the same participant, same
link, same run delivers every time.

Six trials per size, identical conditions — one host participant publishing
three small topics at 40 Hz plus one `autoware_planning_msgs/Trajectory` at
10 Hz, no Autoware, no bridge:

| payload | serialized | fragments | reader got it |
| --- | --- | --- | --- |
| 10-point trajectory | 908 B | 1 | **6 of 6** |
| 120-point trajectory | 10 588 B | 8 | **2 of 6** |

The failure is **binary, not degraded**. In the two runs where the
8-fragment stream came up, it stayed fresh for the rest of the run (zero
staleness against a 0.5 s freshness check). In the other four the sample never
arrived once in 25 s of a 10 Hz publisher — roughly 250 samples, ~2000
fragments, all sent. There is no middle state where some samples land.

So this is not a throughput ceiling. Something has to succeed once, early, and
when it does not the reader stays stuck for the life of the image.

## Where it is NOT

Measured, not argued:

* **Not the link, and not below Cyclone.** With `LWIP_STATS` on, under this
  exact load: every pool `err=0`, `TCPIP_MSG_INPKT` and `PBUF_POOL` peak at 16
  of 64 and 16 of 128, `udp.recv` 3991 and climbing. ICMP answers throughout.
  (Contrast issue 0836, which WAS an lwIP pool starving — that one is fixed and
  this is what is left.)
* **Not the socket handoff.** netconn recvmboxes read empty with `rcvevent=0`
  while the failure is in progress: Cyclone's `recv` thread is draining the
  socket as fast as lwIP fills it.
* **Not the fragments failing to be sent.** The wire carries 1416 `DATA_FRAG`
  and 1239 `HEARTBEAT_FRAG` host→island in a failing run.
* **Not Cyclone's receive-buffer sizing.** `Sizing/ReceiveBufferSize` 64 KiB /
  chunk 16 KiB → 1 MiB / 128 KiB changes nothing (tested against this failure
  specifically; the earlier test of that knob in 0836 was against the discovery
  failure, not this one).
* **Not a broken NACKFRAG path.** At a low publish rate the reader does send
  them — 17 `NACKFRAG` in a traced 120-point run. The machinery works.
* **Not the writer's history depth.** `KEEP_LAST(1)` lets the writer drop a
  sample the reader is still reassembling, which would explain a stall that
  never repairs; at depth 20 it is still 2 of 6.
* **Not the subscription buffer above Cyclone.** `NROS_SUBSCRIPTION_BUFFER_SIZE`
  64 KiB → 256 KiB, no change.
* **Not the take/deserialize path above Cyclone at all.** With `rhc` tracing and
  the small topics slowed to 0.5 Hz so the streams are separable, a failing run
  logs 16-20 `rhc_store` — about what the small topics alone account for, where
  a delivered 10 Hz trajectory would add ~250. The sample never reaches the
  reader history cache, so it is lost in reassembly and not after it.

## Root cause

**The burst does not fit in the NIC, and the guest drains it too late.**

QEMU's LAN9118 model sizes its receive FIFO in WORDS:

```c
s->rx_fifo_size = 2640;              /* uint32_t rx_fifo[3360] */
...
static bool lan9118_can_receive(NetClientState *nc) {
    ...
    /* Leave a frame's worth of headroom in the data FIFO. */
    return s->rx_fifo_size - s->rx_fifo_used >= 384;
}
```

2640 words is **10 560 bytes**, and a frame is refused unless 384 words
(1536 B) are free. A 10 588-byte sample goes out as 8 RTPS fragments of
1344 B payload, ~1420 B on the wire — **~11 360 bytes of back-to-back frames,
which cannot fit**. Six fit comfortably; the seventh is marginal against the
headroom rule; the eighth never has room.

The guest's side of it is `poll_task_entry`: `vTaskDelay(poll_interval_ms)`
then drain at most 16 packets. `poll_interval_ms` is **5** and the tick is
1000 Hz, so the RX FIFO is emptied every 5 ms while the burst lands in a small
fraction of that. Nothing drains between the frames of one sample.

The island's own defrag trace says exactly this. Contiguous reassembly of the
10 588-byte sample reaches:

```
    159 [0..2688)      2 fragments
    159 [0..4032)      3
    159 [0..5376)      4
    159 [0..6720)      5
    159 [0..8064)      6   <- 159 samples get this far
      3 [0..9408)      7   <- three ever get this far
      0 [0..10588)     8   <- none, ever
```

A hard cutoff at **6 fragments / 8064 bytes**, 159 times out of 159. That is
not random loss, it is a capacity limit: 6 frames is what the FIFO holds once
the 1536-byte headroom rule is applied.

It also explains the whole earlier shape. One-datagram samples never touch the
limit (6 of 6). Two-to-four fragment samples fit, and arrive. Eight-fragment
samples lose their tail every time, so no sample ever completes, the defrag
admin fills with partials and evicts them, and the reader never recovers.

## Mitigation, measured

Polling every tick (1 ms) instead of every 5 ms, same binary otherwise:

| RX poll interval | valid runs | delivered |
| --- | --- | --- |
| 5 ms (`poll_interval_ms` default) | 6 | 2 |
| 1 ms | 11 | **9** |

Better, and not a fix: a burst can still outrun any fixed cadence, because the
guest is not scheduled between the frames of one sample at all. The directions
that actually close it are interrupt-driven RX (the model does raise RX
interrupts) or a drain that keeps going while packets are pending instead of
sleeping a fixed interval — the poll task currently sleeps FIRST and drains
second, so the interval is a floor on how long a full FIFO waits.

Worth noting for whoever picks this up: `LINK_STATS` reads all zero because the
lan9118 driver never calls the lwIP link-stat macros, so loss at exactly this
layer is invisible to `lwip_stats`. Every pool below it reads clean while the
NIC is dropping the tail of every burst.

## The cliff, measured at the application

Counting at the CONTROLLER's callbacks rather than anywhere below them (the ASI
consumer builds these with `ASI_RX_COUNTERS`; `scripts/an536-rx-rate.sh`
samples them twice to turn totals into a rate). Trajectory published at 10 Hz
throughout, three small topics at 40 Hz each alongside, link paced, stock
image:

| trajectory | serialized | fragments | reaches the app | fresh? |
| --- | --- | --- | --- | --- |
| 10 points | 908 B | 1 | 2.6 Hz | yes |
| 60 points | 5 308 B | 4 | 2.5 Hz | yes |
| 72 points | 6 364 B | 5 | **2.1 Hz** | yes |
| 88 points | 7 772 B | 6 | **0.8 Hz** | no |
| 104 points | 9 180 B | 7 | 0.0 Hz | no |
| 120 points | 10 588 B | 8 | 0.5 Hz | no |

**The knee is between 5 and 6 fragments**, which is where the arithmetic said it
would be: the usable FIFO is 9 024 B after the `can_receive` headroom, or six
1440-byte frames. Five fragments fit and the topic is usable; six sit exactly on
the boundary and it degrades; seven and it is gone.

It is a cliff rather than a slope because the reader is RELIABLE and therefore
delivers **in order**. A lost fragment does not cost one sample — it stalls the
stream until repair, while newer complete samples queue behind it. So the
transition from "a fragment occasionally goes missing" to "unusable" happens
over a single fragment of payload.

Two things follow that matter more than the specific numbers:

* **The practical ceiling on this lane is ~5 fragments, about 7 KB.** An
  Autoware trajectory is ~13 KB, roughly double. The topic was never going to
  work here, and no amount of DDS tuning was going to change that.
* **Freshness was never a separate problem above the network stack.** An
  earlier section here concluded it was, on the grounds that a run measuring
  0 % loss was still stale. That run's loss figure was an artifact (see the
  caveat below); the rate curve shows freshness tracking fragment count
  exactly, which is a network-stack story throughout.

### A caveat on the 0 % loss readings

The loss table below compares wire datagrams against the island's CUMULATIVE
`ip.recv`, but the capture starts after boot, so boot traffic is counted by the
island and not by the capture. That biases loss DOWNWARD and is how a
"-0.3 %" appeared. Treat the near-zero entries as "not measurably lossy" rather
than as zero, and prefer the rate curve above, which needs no such
reconciliation.

## Measured with the link paced to 100 Mbps

The lane can now be honest about the wire: `scripts/setup-tap.sh --rate 100mbit`
in the ASI consumer puts `netem rate` on the tap so frames are serialised at
the speed the emulated PHY advertises, instead of arriving as fast as the host
can write them. Everything below is measured with that on.

**Pacing alone changes the headline failure.** The stock image — unchanged, 5 ms
polled drain — goes from delivering the 8-fragment sample in 0-1 runs of 6 to
delivering it in **6 of 6**. So "the fragmented sample never arrives" was in
large part the unpaced emulator, not the product. That is a lane-fidelity
finding and it belongs at the top of this issue rather than buried in it.

**Packet loss below IP** (wire datagrams counted with `dumpcap -p`, against the
island's cumulative `ip.recv`; the layer `LINK_STATS` cannot see because the
lan9118 driver never calls those macros):

| build | link | loss below IP |
| --- | --- | --- |
| stock, 5 ms poll | unpaced | 20.8 % |
| stock, 5 ms poll | paced 100 Mbps | 11.8 % |
| interrupt-driven RX | paced 100 Mbps | **-0.3 %, 13.3 %, 17.3 %, -0.3 %, 14.1 %** |

The last row is the important one and it is **bimodal**, not an average: two
runs of five lose essentially nothing, three lose 13-17 %, same binary. So
interrupt-driven RX can reach zero loss on this lane and does not do so
reliably, and reporting a mean here would invent a number that no run produced.

**Freshness is NOT explained by loss.** The controller calls a trajectory stale
after 0.5 s, and it is stale in every arm — stock or interrupt-driven, paced or
not. Including a run that lost **0 %**. A sample that arrives with no packets
dropped and is still not delivered at 2 Hz is not a network-stack problem, so
the residual is above lwIP: Cyclone's receive/defrag path and the executor's
take rate on an emulated Cortex-R52 carrying ~200 packets/s. That is issue 0889
territory, not the driver's.

**So the arithmetic below was half right.** The budget correctly says a 5 ms
polled drain cannot service this FIFO at line rate, and interrupt-driven RX
does remove the loss when it works. It does not follow — and the measurements
do not support — that interrupt-driven RX makes the topic usable: it fixes the
layer it addresses and exposes the next one.

## Host scheduling is NOT the source of the variance

The bimodal loss above looks like host contention — QEMU's vCPU thread losing
the CPU and failing to drain the FIFO in time — so it was tested rather than
assumed. QEMU pinned to four dedicated cores with `taskset`, and the host
publisher pinned to four others, on a 32-core box at load ~5:

| build | unpinned | pinned |
| --- | --- | --- |
| stock, 5 ms poll | 12.1, 12.1 | 11.9, 11.6, 13.1, 13.7 |
| interrupt-driven | -0.3, 13.3, 17.3, -0.3, 14.1, 13.9, 89.0, 13.4 | 16.0, 13.8, 13.6, 0.8 |

**Pinning changes nothing in either build.** The stock image is steady at
~12-14 % whether pinned or not; the interrupt image stays bimodal (~0 % or
~14 %) whether pinned or not. So the variance is a timing race between the
guest and the device model, not the host scheduler — the same self-sustaining
early race every other symptom on this lane has.

Two notes for anyone tempted to go further down this path:

* **cgroup CPU control is not available unprivileged here** — only `memory` and
  `pids` are delegated to the user slice, so `CPUWeight`/`AllowedCPUs` silently
  do nothing without root. Given pinning showed no effect, spending root on it
  is not indicated.
* **`-icount shift=auto` does collapse the variance**, which is presumably why
  the repo's own test runner uses it: 17.8 %, 19.5 %, 18.3 % — a 1.7-point
  spread where free-running ranges 0-89 %. But it removes the 0 % mode
  entirely, so it buys reproducibility by measuring a different machine. Right
  for a regression gate, wrong for deciding whether a driver change helps.

## Diagnosis by intervention: widen the RX FIFO and it goes away

**This is evidence, not a proposed change.** The lane keeps the stock FIFO —
enlarging an emulated part past the silicon it models would hide a constraint
the real board has, and the timing budget below shows the constraint is real.
The experiment is recorded because it isolates the binding resource, which no
amount of guest-side change could have told us.

The FIFO was rebuilt from the pinned fork with the data FIFO at 16384 words
(64 KiB, up from 2640 / 10 560 B) and the status FIFO at 1024 entries (up from
176), nothing else changed — same image, same rig, same host publisher:

| RX FIFO | runs | trajectory arrived | fresh | faults |
| --- | --- | --- | --- | --- |
| 2640 words (10 560 B, stock) | 6 | 0-1 | never | 1 |
| 16384 words (64 KiB) | 6 | **6** | **6** | **0** |

Every run: `never=0 stale=0 faults=0`. The first time this lane has held a
fragmented sample AND kept it fresh. A 200-point sample (17 628 B, 13
fragments) also arrives, 2 of 3 — the third run lost discovery, which is the
separate intermittent failure noted above and not a size effect.

**The full Autoware demo agrees.** With the widened FIFO, every input's
"waiting" count freezes at boot (7/7/7/8) and `Waiting for fresh trajectory
data` **stops growing at 2** instead of climbing for the whole run, with zero
faults. That is the state the controller needs to stop withholding commands.

Note this also takes the intermittent stack overflow with it across these runs
(0 faults in 6, where the stock FIFO produced them regularly). Consistent with
that fault being a consequence of the perpetually-backed-up receive path rather
than an independent bug — worth re-checking rather than assuming.

The patch is three constants that must move together (the data FIFO is a fixed
array, so the array, its vmstate descriptor and the runtime size are one
change):

```
-    uint32_t rx_fifo[3360];
+    uint32_t rx_fifo[16384];
-        VMSTATE_UINT32_ARRAY(rx_fifo, lan9118_state, 3360),
+        VMSTATE_UINT32_ARRAY(rx_fifo, lan9118_state, 16384),
-    s->rx_fifo_size = 2640;
+    s->rx_fifo_size = 16384;
-    s->rx_status_fifo_size = 176;
+    s->rx_status_fifo_size = 1024;
```

The patch is kept as
[`docs/patches/0917-lan9118-rx-fifo.patch`](../../patches/0917-lan9118-rx-fifo.patch)
for anyone who needs to re-run the diagnosis. It should NOT be shipped: 2640 words
is what the real LAN9118 has, and a lane that quietly gives the guest six times
that stops being a test of the product on that part.

## The hardware-honest budget, and what it says the defect is

The LAN9118 is a 10/100 part and the driver advertises 100BASE-TX. At that line
rate:

```
frame on wire        1440 B (1420 + preamble/IFG)  ->  115 us
RX FIFO              10560 B, usable 9024 after the
                     1536 B can_receive headroom    ->  holds 6 frames
time to fill         6 x 115 us                     ->  691 us
an 8-fragment burst  8 x 115 us                     ->  922 us
```

So on the modelled part the driver has **~0.7 ms** to start draining before the
FIFO refuses frames. Against that:

| drain latency | verdict |
| --- | --- |
| `poll_interval_ms = 5` (today) | 5000 us — **7x too slow** |
| polling every 1 ms | 1000 us — still too slow |
| RX interrupt (~50 us) | fits, with an order of magnitude to spare |

**That is a real defect on real silicon, not an emulation artifact.** A 5 ms
polled drain cannot service a 10.5 KB FIFO on a 100 Mbps link — any peer that
sends more than six back-to-back frames loses the tail, and RTPS fragmentation
of an ordinary ROS 2 topic does exactly that.

## Correction: interrupt-driven RX IS the fix

The section below measured interrupt-driven RX as no better than the 5 ms poll
and concluded it was not the fix. **That conclusion was wrong, and the reason
is instructive.** QEMU's tap backend delivers frames as fast as the host can
write them — there is no pacing to the modelled 100 Mbps PHY. A burst that
takes 922 us on the wire arrives in the emulator effectively instantaneously,
so the guest is never scheduled inside it and NO drain latency, however small,
can help. The lane is harsher than the hardware, not more faithful to it.

The arithmetic above is what should be believed: at line rate an RX interrupt
has ~0.7 ms of headroom and a 5 ms poll has none.

**Verifying it on this lane needs link pacing**, which needs root, so it is an
operator/CI step rather than something the rig can do:

```
sudo tc qdisc add dev tap1 root tbf rate 100mbit burst 32kbit latency 5ms
```

With the tap paced to the modelled link speed, the interrupt-driven prototype
(recorded below) should deliver where the 5 ms poll does not. Without pacing,
neither will, and the lane cannot distinguish them.

## Interrupt-driven RX: what was built, and what the unpaced lane measured

Worth recording in full, because it is the obvious next move and it does not
work.

**Built end to end** (patch kept out of tree; ~156 lines):

* driver — `lan9118_lwip_rx_irq_enable` / `_mask` / `_rx_pending`. RSFL is a
  LEVEL condition (it asserts while the RX status FIFO is non-empty), so the
  ISR masks rather than clears and the drain task re-enables once the FIFO
  reads empty. `IRQ_CFG` was already programmed `IRQ_EN|IRQ_POL|IRQ_TYPE` by
  `lan9118_lwip_init`; only `INT_EN` was left at 0.
* board — GICv3 SPI wiring for the ethernet line. `lan9118_init(0xe0300000,
  qdev_get_gpio_in(gicdev, 18))` in `hw/arm/mps3r.c` means SPI 18, INTID **50**.
  SPIs live in the DISTRIBUTOR, not the redistributor frame the timer PPI uses,
  and with `GICD_CTLR.ARE_NS` set an SPI also needs an `IROUTER` entry or it is
  enabled and targets nobody.
* glue — ISR masks, `vTaskNotifyGiveFromISR`, drain task waits with
  `ulTaskNotifyTake`. The poll interval becomes a CEILING rather than the
  cadence, and the task drains FIRST and waits second.

**One ordering trap worth writing down.** Enabling the SPI in `gicv3_init()`
hangs the image before its first print. The model treats the interrupt output
as active-LOW until the driver sets `IRQ_POL|IRQ_TYPE`, so between reset and
`lan9118_lwip_init()` the line is held ASSERTED — the interrupt is taken
immediately, against a netif that does not exist yet. Enable the GIC side only
after the driver has configured the source.

**It works. On this lane it does not help** — and see the correction above for
why that is a statement about the lane, not about the design. The ISR fires
(464 times in a 35 s run, zero spurious IDs), and delivery is **2 of 6**, the
same as the unmodified build, while polling every 1 ms measured 9 of 11.

The counter says what is happening: 464 ISRs over 35 s is ~13/s against ~130
packets/s arriving, so the FIFO rarely empties, the mask stays on, and the 5 ms
timeout does the work anyway. On an emulator that delivers a 922 us burst
instantaneously the guest is never scheduled inside it, so no wake latency can
help and 1 ms polling wins only by keeping the FIFO emptier on average.

At the modelled 100 Mbps this reverses: the burst takes 922 us, the FIFO fills
at 691 us, and a ~50 us ISR has room to spare where a 5 ms poll has none.

## What to do

1. **Land interrupt-driven RX.** The budget says a 5 ms polled drain cannot
   service this NIC at line rate, so this is a defect on the part, not a lane
   quirk, and paced measurements show it reaching zero loss where the poll does
   not. The prototype below is complete and boots; it needs review, not
   discovery. It is necessary, not sufficient — see the paced results above.
5. **Then look above lwIP.** With the link paced and loss at zero the topic is
   still not fresh, so the next constraint is Cyclone's receive path and the
   executor's take rate, not the NIC.
2. **Keep drain-first/wait-second** with `poll_interval_ms` as a ceiling
   regardless — strictly better than sleeping before ever looking, and it costs
   nothing on boards with no RX interrupt.
3. **Do NOT widen the emulated FIFO.** It makes the lane pass by removing the
   constraint the product has to satisfy.
4. **Pace the tap to 100 Mbit in the lane** (operator/CI, needs root) so the
   emulator stops being harsher than the hardware and the fix can be
   demonstrated rather than argued from arithmetic.

## What the island's own trace shows

`<Tracing><Category>radmin</Category>` on a failing run:

```
recv:   defrag_rsample_drop (0x217135d0, 0x214b3a08)
recv:   defrag_rsample_drop (0x217135d0, 0x214b5e68)
recv:   defrag_rsample_drop (0x217135d0, 0x214b82c8)
    ...  33 drops, all on the same defrag admin
```

and on the wire in that same state the island sends **zero** `NACKFRAG` — so
partial samples accumulate in the defrag admin, hit `DefragReliableMaxSamples`
(default 16), and are evicted before anything repairs them. Each new sample
evicts an older partial one and nothing ever completes: a self-sustaining
state, which is why a failed run never recovers.

The open question is what stops the reader from asking for the fragments it is
missing in this state, given that the same reader does ask at a low rate.

## Reproduction

In the ASI consumer (`autoware-safety-island`), which is where the rig lives:

```
scripts/an536-sweep-pub.py --small-only --with-trajectory 120   # 8 fragments
scripts/an536-sweep-pub.py --small-only --with-trajectory 10    #  1 fragment
```

against a booted `mps3-an536` island on a tap, and read the controller's
`Waiting for trajectory data` line. Publish the trajectory from the SAME node
as the small topics: a second process is a second participant, and a
late-joining participant has its own intermittent discovery failure that
produces an identical-looking log.

Expect to repeat: single runs are not a measurement on this lane.

## Why it matters

Every ROS 2 graph has a topic bigger than a datagram — this one is an Autoware
trajectory, and the controller holds a safe stop without it, so the vehicle
never moves. The repo's own examples publish small fixed-size messages and
never reach a second fragment, which is why the whole class stays invisible in
CI.

## phase-441 W6 (2026-10-18): the in-tree cell stops before fragments matter

phase-441 W6 built the in-tree Cyclone live-peer cell this issue never had
(`freertos-an536-pubsub-cpp-cyclone-n2r`, mps3-an536 over slirp). It fails
before a fragmented sample can be tried: the guest's participant is
discovered once and its lease expires about 10 s later, with no sample
delivered — issue 0997's shape (recorded there). The fragmented leg W6
planned is therefore not built yet; it is worth building only once a
single-datagram sample crosses and keeps crossing.

**Update, same day.** 0997 was found and fixed on that cell: no FreeRTOS task on
the Cortex-R52 boards had an FPU context, so tasks clobbered each other's
d-registers (see 0997's resolution). The single-datagram cell now passes 3 of 3
over a 75 s hold, so the fragmented leg has nothing in front of it. Note for
whoever builds it: the island image this issue was measured on had the same
missing FPU context, so its fragmented-sample failure should be re-measured with
the fix before it is attributed to reassembly.

## phase-441 W6 fragmented leg (2026-10-20): delivered in tree

The in-tree witness exists now and PASSES: cell
`freertos-an536-pubsub-cpp-cyclone-r2n`
(`tests/pubsub_freertos_an536_cyclone_ros2_interop_e2e.rs`,
`nros_freertos_an536_cyclone_listener_keeps_receiving_a_fragmented_sample`). An
mps3-an536 FreeRTOS C++ Cyclone image subscribes `std_msgs/String` on `/bulk`; a
stock rclpy node on the host publishes 10 576-byte samples (eight
`DATA_FRAG`s, this issue's 120-point trajectory size) at 10 Hz over slirp.
Stock LAN9118 RX FIFO, stock 5 ms polled drain, the image carrying 0997's
FPU-context fix.

Measured, 5 of 5 runs and identical in each: 725 of 751 samples reached the
callback, every one 10 576 bytes, seq 21..=745 with no gap. The first 21 were
sent before the reader matched, so nothing was lost once it had. The hold
is 75 s.

What that does and does not settle:

- **Not reproduced in tree, so 0917 stays open.** The island's failure was a
  free-running QEMU fed UNPACED frames from a tap, whose burst lands in the FIFO
  at host speed. This cell runs under `-icount shift=auto` (the launcher's,
  as every test QEMU here) and receives through slirp, and neither
  is the path the defect was measured on. The "Host scheduling" section
  above already noted that `-icount` "buys reproducibility by measuring a
  different machine", and this is that.
- **Whether 0997's fix changes the island's result is still unknown.** The
  fragmented failure has not been re-measured on the island's tap rig since
  that fix, which "Update, same day" above asks for. Until it is, the budget
  arithmetic (a 5 ms poll against a 0.7 ms fill time) still stands as the
  claim, with interrupt-driven RX as its fix.
- **What it does settle:** Cyclone's defragmentation, the reliable reader's
  repair path and nros's typed delivery of a 10.6 KB sample work end to end on
  this board. A regression in any of them now turns this cell red.

## 2026-10-30: two drain-loop gaps the interrupt commit left, closed

Interrupt-driven RX and drain-first ordering landed in `7cb213c43a` (items 1
and 2 of "What to do"). Reading the result against the budget above found two
places where a full FIFO still waited the whole 5 ms ceiling:

1. **A budget-stopped drain slept the full interval.** `lan9118_lwip_poll`
   takes at most 16 frames a call (bounded on purpose, so a poller above the
   application cannot starve it). The ISR MASKS the source and the drain only
   re-arms it once the FIFO reads EMPTY, and `ulTaskNotifyTake(pdTRUE, …)` had
   already consumed the one notification. So a drain that stopped at its budget
   with frames still queued went back to waiting `poll_interval_ms` with the
   line masked and nothing able to wake it — the exact case the interrupt was
   added for fell back to the 5 ms poll. Now the board calls
   `nros_freertos_net_rx_backlog()` when frames remain, and the loop waits ONE
   tick instead of the ceiling. One tick still yields to the application between
   batches; 16 full frames a millisecond (~23 KB/ms) is above a 100 Mbps link's
   12.5 KB/ms. The MPS2-AN385 board, which has no RX interrupt wired, signals the
   same backlog. It is a call FROM the board, not a weak query hook, so it adds
   no weak symbol.
2. **The Rust entry lane never got the interrupt at all.** `entry.rs` kept its
   own `vTaskDelay(interval)` loop and never registered as the wake target, so on
   a Rust image `nros_freertos_net_wake_from_isr` found no task and every burst
   waited out the poll interval. There is now ONE drain loop,
   `nros_freertos_net_drain_loop` in `network_glue.c`, and both entry lanes
   call it.

**Measured in tree** (cell `freertos-an536-pubsub-cpp-cyclone-r2n`, the 10,576 B
eight-`DATA_FRAG` stream at 10 Hz, slirp, `-icount shift=auto`, QEMU
`11.0.0-nros7`): passes with the change — 659 of 665 and 692 of 713 samples in
two runs, every one full length, no stall. With a temporary counter on the
backlog path, a 75 s run hit it **once**: the path is reachable on this board,
and rare under `-icount` + slirp, which deliver a burst at emulated rather than
host speed. That is the expected shape — the case it fixes is the tap-fed,
free-running burst this issue was measured on, which this lane cannot produce.

**Still open, and why.** What is left is unchanged in kind: demonstrating the
fix on the path the defect lives on needs the island's tap rig with
`tc … rate 100mbit` pacing (root), or the real board — phase-512 H3. Payloads
above the FIFO's 6-frame capacity at line rate remain physics, not a drain
problem. And the "look above lwIP" residual (item 5) is untouched.


## 2026-11-11: the in-tree cell is red again on live-peer, intermittently

The live-peer lane runs the fragmented leg
(`pubsub_freertos_an536_cyclone_ros2_interop_e2e::nros_freertos_an536_cyclone_listener_keeps_receiving_a_fragmented_sample`)
on fixtures it builds in the same run, so a stale artifact is ruled out:

| run | date | verdict | host publisher sent | listener received |
| --- | --- | --- | --- | --- |
| 42754129258 | 2026-11-10 | PASS (80.6 s) | — | — |
| 42957501616 | 2026-11-11 | FAIL (9.6 s) | 32 | 0 |
| 42978245897 | 2026-11-11 | FAIL (77.7 s) | 750 | 0 |

Both failures are the binary shape of the Symptom section: the guest reports
`Network ready` and its stack and heap peaks, and no 10,576-byte sample arrives
at all. That differs from the 2026-10-30 measurement above (659 of 665 and 692
of 713 on the same cell after the drain-loop fix), so the cell no longer
supports "delivered in tree" as a steady result. It was not reproduced solo
on a workstation.


## Resolution (2026-11-20): measured on a 100 Mbps wire, no root

The tap + `tc` route this issue asked for was never needed. A userspace wire
does the same job, and the in-tree witness is the cell
`nros_freertos_an536_cyclone_listener_keeps_up_with_a_line_rate_burst`.

### Why plain QEMU could never show the defect

The pinned QEMU's LAN9118 model **back-pressures** a full RX FIFO. Since the
fork commit "a full RX fifo is back-pressure, not an error" (2026-08-28),
`can_receive` refuses a frame and the backend stops reading. Nothing is
dropped, so a 5 ms poll costs latency and never a frame, over slirp, a tap or
a socket. The part drops the frame instead. Pacing alone cannot fix that. A
lane that tests the drain has to put the drop back too.

### The lane

`nros_tests::wire::WireLink`. The guest NIC is a QEMU `-netdev dgram` on an
`AF_UNIX` socket. The wire's far end is a second `dgram` netdev on a hub with
`-netdev user`, so the host peer still uses slirp's `hostfwd`. Each direction
sends frames back to back at 100 Mbps: preamble/SFD, FCS and IFG counted, with
the 60-byte minimum. Host to guest, the wire drops a frame that falls due
while QEMU has left an earlier frame unread for more than 100 us, which is the
part's overflow. "Unread" is `SIOCOUTQ` on the wire's socket. Free-running
QEMU, stock FIFO, the stock pinned QEMU 11.0.0-nros8.

The lane holds about 9 full frames: the model's 7 FIFO frames (with its
1536-byte headroom rule), plus 1 held in QEMU's net queue, plus 1 unread in
the socket. The part holds about 6. So the lane is about three frames KINDER
than silicon, never harsher, and an N-frame sample here stresses the drain the
way an (N-3)-frame sample does on the part. The host Cyclone sends a sample as
one UDP datagram of `DATA_FRAG`s, IP-fragmented, so the 10 576-byte sample is
8 frames and a 16 000-byte sample is 11.

Two harness traps were measured and removed before the numbers below:

- A relay that busy-waits on the same CPU as QEMU's main thread delays QEMU's
  own socket reads by milliseconds, and that reads as NIC overflow. In-tree,
  the wire sleeps in `ppoll`. The prototype relay was pinned away from QEMU.
- `zsh` runs `&` jobs at nice +5 (`BG_NICE`). At nice 5 every
  interrupt-driven arm lost 3-4 % of frames and delivered 73-84 % of the
  11-frame samples, where at nice 0 it delivered 98-99 %. The polled drain
  fails at both. The cell's bar (50 %) sits below the nice-5 figure.

### Measured (free-running, 6 runs per arm, 40 s at 10 Hz, nice 0)

Host publisher: rclpy, one node, `/bulk` at 10 Hz plus three small topics at
40 Hz that the listener also subscribes. Delivered = samples whole at the
callback / samples sent:

| sample | frames | 5 ms poll, sleep first (pre-7cb213c43a) | main (IRQ, drain first) | this fix |
| --- | --- | --- | --- | --- |
| 10 576 B | 8 | 383, 388, 388, 395, 395, 383 of 398 | 388-395 of 395-399 | 389-396 of 395-398 |
| 16 000 B | 11 | **42, 42, 52, 46, 58, 58** of 395-399 | 391-396 of 395-399 | 394-397 of 395-398 |

Frames dropped at the NIC on the 11-frame arm: poll 24-26 %, main 0.2-0.6 %,
this fix 0.0-0.3 %.

- **The defect is reproduced and the fix holds on the 11-frame arm.** That
  arm is the lane's equivalent of an 8-fragment burst on the part. A polled
  drain loses the tail of nearly every burst, and a reliable reader then
  delivers 11-15 % of the samples. The interrupt-driven drain delivers 98-99 %.
  The negative control is the old poll on the same lane: the lane can fail,
  and it fails exactly the arm the budget says it should.
- **On the 8-frame arm the lane cannot tell them apart.** 8 frames fit in its
  9-frame buffer, so even the polled drain delivers 96-99 %. That is the
  lane's extra slack, not evidence about the part.
- **Not bimodal at nice 0.** Each arm's six runs sit in a narrow band. At
  nice 5 the interrupt-driven arms moved down together (73-84 %), which is
  the host scheduler, not the guest.
- An unpaced wire with the same drop rule loses nothing with the fixed
  drain. The guest drains faster than the relay forwards, so "unpaced" is not
  a useful control here. The old poll on the paced wire is the control.

### What this change adds on top of 7cb213c43a / de7de3d0bc

- **A lost-interrupt race on re-arm.** The model sets `RSFL` once per received
  frame (a latch, not a level). Re-arming cleared it and then unmasked, so a
  frame landing between the drain's last "empty" read and that clear lost its
  only interrupt and waited the 5 ms ceiling. `lan9118_lwip_rx_irq_rearm` now
  reads the FIFO after unmasking, and the drain loop drains again at once on
  the first backlog. Only a second backlog in a row waits one tick. Effect on
  this lane: frame drops 0.2-0.6 % to 0.0-0.3 %; delivery was already at the
  ceiling.
- **mps2-an385-freertos** drives RX from the LAN9118 interrupt (NVIC IRQ 13).
  It shares the driver and the drain loop, and until now it only polled.
- **`LINK_STATS`**: the driver counts recv/xmit/drop/memerr/lenerr/err, and it
  adds the part's own `RX_DROP` counter (clear-on-read; QEMU reads 0) to
  `link.drop`.

### Left open, elsewhere

- The 2026-11-11 intermittent red of the slirp fragmented cell is NOT this
  mechanism. Over slirp the model back-pressures, so the NIC cannot lose a
  fragment there. It needs its own issue.
- Freshness above lwIP (the island's "stale at 0 % loss" residual, "What to
  do" item 5) stays with issue 0889.
- The real board is still the final word on the part's ~6-frame FIFO.
  Phase-512 H3 is answered by the wire lane and no longer needs root.
