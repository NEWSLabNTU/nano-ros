---
rfc: 0159
title: "message_filters for ported C++ packages: upstream unchanged on hosted images, a decision for boards"
status: Draft
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7477"]
supersedes: []
superseded-by: null
---

# RFC-0159 — message_filters for ported C++ packages

**Status:** Draft

## Summary

Autoware's perception and sensing packages pair messages from several topics by
their header stamps with ROS's `message_filters`: a `Subscriber` per topic, and a
`Synchronizer` under an `ApproximateTime` or `ExactTime` policy that calls back
with one message from each. A spike built upstream `message_filters` 4.3.20 (the
version ROS 2 Humble ships) **unchanged** against nano-ros's hosted `rclcpp`, and
it paired messages exactly as upstream does. So on hosted images the library comes
from the store unchanged, under RFC-0156 D10, plus the few `rcutils` macros it
includes. Board images are a different question: upstream keeps every queued
message in a heap-allocated `std::deque` of `std::shared_ptr`. This RFC asks the
same question for boards that OSQP's port asks (#7472), so both can be answered
together.

## Motivation / problem

**Who uses it.** Autoware's `universe` and `core` name `message_filters` in 27
packages: 20 in perception (object mergers, the image-projection fusion, the
traffic-light pipeline, the occupancy grid maps), 3 in sensing (the pointcloud
preprocessor, the radar static-pointcloud filter, the calibration status
classifier), and one each in localization (`yabloc`), planning
(`costmap_generator`), the localization evaluator and `autoware_agnocast_wrapper`.
What they use, counted with GitHub code search on 2026-12-22:

| Use | Count |
| --- | --- |
| `message_filters::Subscriber` | 77 |
| `message_filters::Synchronizer` | 39 |
| `sync_policies::ApproximateTime` | 30 |
| `sync_policies::ExactTime` | 15 |
| `message_filters::Connection` | 9 |
| `message_filters/pass_through.hpp` (included) | 6 |
| `message_filters/time_synchronizer.hpp` (included) | 4 |
| `message_filters::MessageEvent` | 1 |

Nothing in that set uses `Cache`, `Chain`, `TimeSequencer` or the `LatestTime`
policy. GitHub code search reads default branches only and returns at most 100
files per query, so these counts are a floor.

**What upstream needs.** `message_filters` is header-only apart from one source
file (`src/connection.cpp`). From the rest of ROS it needs:

- from `rclcpp`: `Node` (or a `NodeType` template parameter),
  `create_subscription<M>` with a `std::shared_ptr<M const>` callback,
  `Subscription<M>::SharedPtr`, `SubscriptionOptions`, `QoS` built from an
  `rmw_qos_profile_t` (`QoSInitialization::from_rmw`), `Time` built from a header
  stamp (`rclcpp::Time(stamp, RCL_ROS_TIME)`), `Duration` and `Clock`;
- from `rcutils`: `rcutils/logging_macros.h` (`RCUTILS_LOG_WARN_ONCE`, and
  `RCUTILS_LOG_*`) and `rcutils/assert.h` (`RCUTILS_ASSERT`, `RCUTILS_BREAK`);
- from the C++ library: `std::deque`, `std::vector`, `std::mutex`,
  `std::shared_ptr`, `std::function`, `std::tuple`.

**The spike (2026-12-22).** Upstream `message_filters` at tag 4.3.20 (its headers
are byte-identical to `/opt/ros/humble/include/message_filters`), with its
`connection.cpp`, built into a copy of the `cpp-port-minimal-publisher` template
on posix:

- A node with two `Subscriber`s, one through `subscribe(this, topic)` and one
  with an `rmw_qos_profile_t`; an `ApproximateTime` synchronizer, an `ExactTime`
  synchronizer and a `TimeSynchronizer` over `sensor_msgs/Temperature` and
  `sensor_msgs/FluidPressure`; callbacks registered with `std::bind` and with a
  member-function pointer.
- A nano-ros publisher sent both topics at 10 Hz with equal stamps, except that
  every fifth pressure was stamped 3 ms late. ROS's `rmw_zenohd` was the router.
- Over 6 s the approximate-time synchronizer paired all 59 messages, and the
  exact-time synchronizer and the time synchronizer each paired 48: 59 less the
  11 late ones. That is upstream's behaviour.
- The only change needed was the `rcutils` headers: nano-ros ships none, and the
  spike used throwaway stand-ins for the five macros.

**The receive ring.** On the run above, the `Subscriber` that asked for depth 10
was granted 4 and said so (`NROS_ZENOH_SUBSCRIBER_RING_DEPTH`). That limit sits
underneath any synchronizer: between two spins, a topic can deliver at most what
its receive ring holds, and the rest is dropped before `message_filters` sees it.
A synchronizer's `queue_size` governs how long it waits for a partner, not how
much arrives; a burst on one topic larger than the ring is lost whatever the
`queue_size`.

## Design

### D1 — Hosted images: upstream, unchanged, from the store

`message_filters` 4.3.20 is a `[source.message-filters]` store row pinned to the
tag's commit, provisioned by `nros setup --source message-filters`, and never
copied into the tree (RFC-0156 D10). A new find module, `Findmessage_filters.cmake` beside the other ports' modules,
locates the store tree with `nros_locate_source`, compiles `src/connection.cpp`
into a static, position-independent library, and defines upstream's target:
`message_filters::message_filters`, plus the `message_filters_INCLUDE_DIRS`,
`message_filters_LIBRARIES` and `message_filters_TARGETS` that Humble's
`message_filtersConfig.cmake` exports. `<depend>message_filters</depend>` then works through
`ament_auto_find_build_dependencies()` and `ament_target_dependencies`.

### D2 — The rcutils macros it includes

nano-ros ships the two `rcutils` headers `message_filters` includes, with the
macros it uses, and only those:

- `rcutils/logging_macros.h`: `RCUTILS_LOG_{DEBUG,INFO,WARN,ERROR,FATAL}` and
  their `_NAMED` and `_ONCE` forms, mapped onto `nros_log` at the same severity,
  so a warning reaches the same sink as the rest of the image's log;
- `rcutils/assert.h`: `RCUTILS_ASSERT` and `RCUTILS_ASSERT_MSG` as `assert`, and
  `RCUTILS_BREAK` as a no-op.

They are nano-ros-authored (RFC-0156 D3's "authored replacement"), live with the
C++ API's other ROS-named headers, and are not the `rcutils` library. A package
that includes another `rcutils` header still gets a missing-header error, and
that stays the right answer until a port needs one.

### D3 — Test

A compile-tier gate, added with the hosted port, builds nano-ros's C and C++
libraries, configures a project through `find_package(message_filters)`, and runs
upstream's synchronizers against them as Autoware drives them: two
`PassThrough` inputs (each a `SimpleFilter`, as `Subscriber` is), an
`ApproximateTime` synchronizer, an `ExactTime` synchronizer and a
`TimeSynchronizer`, callbacks through `std::bind` and a member pointer, and a
stream of stamp pairs with every fifth one offset. It asserts upstream's
pairing (approximate time pairs every message, exact time skips the offset
ones), that a disconnected callback stays silent, and that message_filters'
`RCUTILS_LOG_WARN_ONCE` reaches nano-ros's log at WARN, read back through a log
sink. It also requires the board-image refusal.

`Subscriber` over a real transport and the receive-ring limit need a router,
which the compile tier does not have, so they are a fixture-based cell of their
own (#7480). Until then the spike above is the evidence for both.

### D4 — Board images: waiting on a decision

Upstream cannot run on a board as it stands. Each `Subscriber` callback receives
a fresh heap copy of the message (nano-ros's hosted `shared_ptr` callback shape),
each policy keeps a `std::deque` of those per input, and the policy holds a
`std::mutex`. Every one of these allocates at run time. A board port is therefore
a nano-ros-authored replacement with upstream's API, in RFC-0156's shape. Its
storage needs deciding first; see Open questions 1 and 2.

What the answer has to cover: perception's inputs are large. A `PointCloud2` or
an `Image` is kilobytes to megabytes, so a pool sized `queue_size` × inputs ×
message size is a large number for some of these packages. Their call sites use
`queue_size` 10 most often (19 of 26 literal sizes counted), and 3, 5, 20, 80
and 100 elsewhere.

## Alternatives considered

- **A nano-ros-authored `message_filters` on every image.** One implementation
  instead of two, but it gives up upstream's behaviour on hosted images, where
  upstream already works unchanged, and it has to track upstream's policies by
  hand. Rejected for hosted; it is option (a) for boards.
- **Copying upstream into the tree.** RFC-0156 D10 settles this: an unchanged
  library comes from the store.
- **Shipping all of `rcutils`.** `rcutils` is a C library with its own allocator,
  error state and logging backend. `message_filters` needs five macros. D2 ships
  those and nothing that could disagree with `nros_log`.

## Open questions

1. **Board images: where the queued messages live.** The same three options as
   OSQP's setup heap (#7472, question 1), so one answer can cover both:
   - (a) a fixed pool per synchronizer, sized at compile time from
     `queue_size` × inputs × each message's maximum size;
   - (b) heap from the platform, taken when the synchronizer is constructed and
     never during a spin;
   - (c) hosted images only.
   A note for this choice: of the 27 packages, 23 are perception or sensing.
   None of the 27 is in L4's trajectory follower, the port that runs on a board
   today.
2. **If (a) or (b): the per-message copy.** A board callback today takes
   `const M&`, with no copy. A synchronizer must keep a message past its callback,
   so it copies each message into its storage. Is one copy per delivery
   acceptable on a board, or must the receive ring's slot be held instead (no
   copy, but the ring then has to be as deep as the synchronizer's queue)?
3. **Version.** 4.3.20 is Humble's version, and this RFC targets it, as
   nano-ros's other ports target Humble. A later ROS distribution's
   `message_filters` would be a new store pin, checked by the same gate.

## Changelog

- 2026-12 — created, from the spike recorded on #7477.
- 2026-12 — D3 narrowed to what the compile-tier gate tests; the transport and
  receive-ring checks moved to #7480.
