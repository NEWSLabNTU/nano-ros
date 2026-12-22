---
rfc: 0158
title: "tf2_ros Buffer and TransformListener on nano-ros executors"
status: Accepted
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7072"]
supersedes: []
superseded-by: null
---

# RFC-0158 — `tf2_ros` Buffer and TransformListener

**Status:** Accepted. D4 ruled by the user 2026-12-22 (#7068); no open questions.

## Summary

Ported nodes look up coordinate transforms with `tf2_ros::Buffer` and fill it with
`tf2_ros::TransformListener`. Upstream's listener starts a thread that receives `/tf`
while the node waits. nano-ros has no hidden threads, so here the buffer reads `/tf`
itself: the listener holds two subscriptions nothing dispatches, and every lookup
takes what has arrived before it answers. A lookup that waits repeats that until the
transform is there or the time is up.

This follows [RFC-0156](0156-ported-ros-libraries.md) (what a port is) and
[RFC-0157](0157-ported-library-repositories.md) (where it lives).

## Motivation / problem

#7072 takes its scope from the first ports that need it. They are Autoware's
`autoware_autonomous_emergency_braking` and `autoware_collision_detector`, read on
2026-12-22 at autoware_universe's default branch. Both:

- hold a `Buffer` built from a clock and a `TransformListener` built from the buffer
  and the node, through Autoware's `agnocast_wrapper/tf2.hpp`;
- call `lookupTransform(target, source, time, timeout)` **inside a callback**, with
  timeouts of up to 1 s (emergency braking) and 0.5 s (collision detector);
- catch `tf2::TransformException` and carry on without the transform;
- transform a vector, a pose, a twist's two vectors and a polygon with
  `tf2::doTransform`, which the current `tf2_geometry_msgs` port leaves out.

Neither uses `waitForTransform`, a future, a message filter or a broadcaster.

Three things upstream relies on are missing here:

1. **A second thread.** The executor that is running the callback cannot dispatch the
   `/tf` callback, so upstream's design would wait out its whole timeout.
2. **Exceptions on every target.** The Cortex-R52 FreeRTOS toolchain has them. The
   Cortex-M3 FreeRTOS, NuttX and RISC-V ThreadX toolchains build with
   `-fno-exceptions`.
3. **Unbounded memory.** Upstream keeps 10 s of history per frame, one heap node per
   transform. That node is 88 bytes on a Cortex-M4 (measured with
   arm-none-eabi-g++ 13.2). With 8 bytes of allocator overhead, a frame published at
   100 Hz holds about 96 KB.

`tf2_ros` is not all these two packages lack: both also use PCL, which nano-ros does
not provide. Porting `tf2_ros` alone does not make them build.

## Design

**D1 — Scope of the first version.** What the two ports call, under upstream's names
and include paths:

- `tf2`: `TimePoint`, `TimePointZero`, `Duration`, `durationFromSec`,
  `TransformException` and the exceptions derived from it, and `BufferCore` with
  `setTransform`, `lookupTransform` (both forms), `canTransform` and `clear`.
- `tf2_ros`: `Buffer`, `TransformListener` and the listener QoS classes.
- `tf2_geometry_msgs`: `doTransform` for the types above.
- `tf2_msgs/TFMessage`, generated like any other message.

`waitForTransform`, `MessageFilter`, `BufferClient` and `BufferServer` are left out: they
need `<future>` or an action server. The broadcasters are plain publishers and follow
when a port needs one. The `.h` spellings are carried where the `.hpp` exists.

**D2 — The listener's subscriptions are taken, not dispatched.** The listener creates
`/tf` and `/tf_static` in a callback group made with
`automatically_add_to_executor_with_node = false`. nano-ros already gives such a
subscription no dispatch and lets its owner read it with `take()`. It does this whether
`spin_thread` is true or false, since neither starts a thread.

`lookupTransform` and `canTransform` first take every message that has arrived, then
answer. The listener also has a timer on the node's executor that takes, so a node that
seldom looks anything up does not let its queues overflow. All of this runs on the
executor the node is on. A buffer shared between nodes on different sched tasks is
refused in the first version rather than locked.

**D3 — Waiting inside a callback.** A lookup with a timeout repeats "take, look, sleep
briefly" until it succeeds or the time is up. Inside a callback it never spins the executor, so no other
callback of the node runs meanwhile, as under upstream's default executor. This extends
the ruling that lets a C++ reply wait poll inside a callback (RFC-0108 D9, issue 3112) to
a second case.

It can only succeed where messages arrive without the executor. Measured on 2026-12-22
with two native Linux processes: one timer callback waits up to 2 s, and the other process
publishes the sample about 0.3 s after the wait has begun.

| RMW | Late sample | No sample |
| --- | --- | --- |
| zenoh (reads on its own thread) | 5 of 5 runs took it inside the callback, 2.7 to 3.5 ms after it was published, polling every 5 ms | timed out at 2.00 s |
| XRCE (reads only when the executor spins) | 8 of 8 runs timed out at 2.00 s, and took the sample right after the callback returned | timed out at 2.00 s |

No run hung, and in none did another callback of the node run during the wait. On XRCE
the wait could not have succeeded however long it lasted.

So on an RMW that reads only during a spin, **a lookup with a timeout inside a callback
does not wait**. It takes what has arrived, looks once, and if the transform is not there
fails at once, saying that this RMW receives nothing while a callback runs. It is logged
once per buffer. Which RMWs those are is a fact the backend states, not a list in this
port. The build cannot refuse it instead, because the timeout is a run-time argument and
the same call is fine outside a callback. Zenoh on a platform without threads should fall
in the same group; that was not measured. An image that needs the wait there uses a
separate sched task (see Alternatives).

Outside a callback, a lookup with a timeout drives the executor while it waits, on every
RMW, as other blocking helpers do (RFC-0021).

A wait still holds the callback for up to its timeout, so every other callback on that
executor is late by as much. That is upstream's behaviour too, but it matters more on a
control task. The node page of the book says so, and advises looking up with no timeout
where the caller can skip a cycle.

**D4 — A failed lookup.** Where the build has exceptions, `lookupTransform` throws what
upstream throws, with upstream's text. It never returns an identity or a stale transform.
Where it has none, `lookupTransform` is a compile error, and the error names
`canTransform` and nano-ros's `tryLookupTransform(…, out)`, which returns whether it
succeeded and leaves `out` untouched when it did not. Upstream's signature returns a
transform and has no way to report failure, and the two other answers (stopping the image,
or returning a transform that may be wrong) must not happen in a braking function.
(Ruled by the user on 2026-12-22, recorded on #7068.)

**D5 — Bounded storage.** The buffer has a fixed number of frames, and a fixed number of
transforms per moving frame in a ring; a static frame keeps one. An entry is 80 bytes, so
100 entries is 8 KB a frame. The storage is part of the `Buffer` object, so it is reserved
when the node is built into the image, whether or not a frame ever moves; nothing is
allocated per transform. A lookup older than the ring fails as upstream's does for a
time before its cache. A frame that does not fit is refused, logged once with the
capacity to raise, and a lookup naming it fails saying the buffer was full.

The two capacities, `max_frames` and `history` per frame, are image settings, because the
constructor stays upstream's. A host image defaults to 32 frames of 100 transforms, which
reserves 256 KB for each `Buffer`. An image for a board that uses a `Buffer` must state
both, and the build refuses it otherwise, naming the settings. (Decided 2026-12-22 by the
session coordinating this work.) The host default on the boards checked:

| Board | RAM | Share taken by one 256 KB buffer |
| --- | --- | --- |
| rpi-pico-w (Zephyr) | 264 KB | does not fit |
| nucleo-f767zi (Zephyr) | 384 KB main SRAM | two thirds; not practical |
| s32z270 RTU0 (Zephyr) | 1 MB | a quarter |
| s32z270 and mps2-an385 (FreeRTOS) | 4 MB | 6% |
| mps3-an536 (FreeRTOS) | 48 MB | under 1% |

As an example, 16 frames of 20 transforms is 25.6 KB; at 100 Hz, 20 transforms cover
0.2 s.

The receive queue needs the same care. Upstream's listener asks for a depth of 100, and
each slot holds a whole `TFMessage`. The port's listener QoS defaults to a smaller depth,
because D2 empties the queue often. Lost messages are reported, not silent. The number of
transforms in a message and the length of a frame name are bounded in `nros-codegen.toml`,
as for every message a node subscribes to.

**D6 — Authored, checked against upstream.** `BufferCore` is upstream's `buffer_core.cpp`
in behaviour, but its storage and locking are what this port replaces, so it is AUTHORED
under RFC-0156 D3. The parity test runs one table of transforms and lookups against both
this port and ROS Humble's tf2: chains through a common parent, interpolation, each kind
of failure and its exception type.

`tf2_ros` is a new package in the `geometry2` port repository, and `tf2` there gains the
headers of D1. RFC-0157 already places it there. It starts in the port repository, not
in-tree, so nano-ros can use it only after the switch that follows the nros13 release.

## Work, in order

1. **D3 as a test in the tree.** The measurement above was made with a throwaway program.
   It becomes a fixture test, for zenoh (the sample arrives) and XRCE (the lookup fails at
   once, with its reason).
2. `tf2`'s time, exceptions and `BufferCore`, with the parity table.
3. `doTransform` for the types in D1.
4. `Buffer` and `TransformListener`, and the test of step 1 rewritten against them.
5. A build of the two packages' transform call sites, unchanged, and a RAM figure for the
   embedded image that uses them.

## Alternatives considered

- **Upstream's thread.** A second thread per listener costs a stack, needs a lock around
  the buffer, and breaks the rule that threads come from declared sched tasks.
- **A sched task for `/tf`.** Put the listener's group on a more urgent task, which can
  preempt a waiting callback. It works on every transport, but needs a declaration for
  each node, a second stack and a lock. It stays available for an image that needs a wait
  on a transport D3 cannot serve.
- **Spin the executor inside the wait.** This re-enters the executor from a callback,
  which RFC-0021 and RFC-0108 D9 refuse.
- **Fail every wait inside a callback.** Simple, but both packages would then skip each
  cycle whose transform is a few milliseconds late.

## Open questions

None open: the one this RFC raised, `lookupTransform` without exceptions, was ruled (D4).

## Changelog

- 2026-12 — created. Scope from the two first ports; a taken subscription instead of a
  thread, measured on zenoh and XRCE; the
  buffer's size stated by board images; one open question.
- 2026-12 — D4: `lookupTransform` without exceptions is a compile error naming
  `canTransform` and `tryLookupTransform`, as the user ruled. No open questions remain.
- 2026-12 — Accepted: D4 ruled, and no open questions remain.
