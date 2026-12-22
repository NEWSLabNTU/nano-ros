---
rfc: 0159
title: "message_filters for ported C++ packages: upstream unchanged on hosted images, a fixed block on boards"
status: Accepted
since: 2026-12
last-reviewed: 2026-12
tracked-by: ["#7477"]
supersedes: []
superseded-by: null
---

# RFC-0159 — message_filters for ported C++ packages

**Status:** Accepted. D4 ruled by the user on 2026-12-22 (#7477).

## Summary

Autoware's perception and sensing packages pair messages from several topics by
their header stamps with ROS's `message_filters`: a `Subscriber` per topic, and a
`Synchronizer` under an `ApproximateTime` or `ExactTime` policy that calls back
with one message from each. A spike built upstream `message_filters` 4.3.20 (the
version ROS 2 Humble ships) **unchanged** against nano-ros's hosted `rclcpp`, and
it paired messages exactly as upstream does. So on hosted images the library comes
from the store unchanged, under RFC-0156 D10, plus the few `rcutils` macros it
includes. Board images are a different question: upstream keeps every queued
message in a heap-allocated `std::deque` of `std::shared_ptr`. On boards the
user ruled (D4): each synchronizer gets a fixed block sized at build time from
`queue_size` × each input type's bounded size, with no heap per message, and one
that does not fit the board, or whose input type has no bound, is refused at
build time, naming the size it would need.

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

### D4 — Board images: a fixed block per synchronizer, sized at build time

**Decided by the user, 2026-12-22 (#7477).** On a board image, a synchronizer's
queued messages live in a fixed block sized at build time from `queue_size` × the
bounded size of each input type, and nothing is allocated per message. A
synchronizer whose block does not fit the board, or one with an input type that
has no bound, is refused at build time, and the refusal names the size it would
need. Hosted images keep upstream's behaviour (D1).

What follows from it:

- **A nano-ros-authored replacement on boards, with upstream's API.** Upstream
  cannot run on a board as it stands: each `Subscriber` callback receives a
  fresh heap copy of the message (nano-ros's hosted `shared_ptr` callback
  shape), each policy keeps a `std::deque` of those per input, and the policy
  holds a `std::mutex`. The board version keeps upstream's spellings
  (`Subscriber`, `Synchronizer`, `ApproximateTime`, `ExactTime`,
  `TimeSynchronizer`, `registerCallback`) and its pairing rules, in RFC-0156's
  shape, and stores messages in the block.
- **One copy per delivery.** A board callback takes `const M&` with no copy, and
  a synchronizer must keep a message past its callback, so each delivery is
  copied into the block. Holding the receive ring's slot instead was the
  alternative; it would make the ring as deep as the synchronizer's queue, and
  the block is sized for exactly that queue.
- **The block's size is a build-time fact.** `queue_size` is a template or
  constructor constant on a board, and an input type's bounded size is `sizeof`
  of its generated struct, so the build computes the block and checks it
  against what the board has. An unbounded input type has no such number, which
  is why it is refused.
- **The receive ring is unchanged** and still limits what a synchronizer can
  pair (D3, #7480).

**How it is built (decided by the manager within the ruling, 2026-12-22).**
- *Where the build-time queue size comes from.* Upstream passes `queue_size` at
  run time (`Policy(10)`), so the image states the largest it uses,
  `NROS_MESSAGE_FILTERS_QUEUE_SIZE`, and every block holds that many per input.
  An image that states none is refused at configure time. A synchronizer given
  more, or `ExactTime`'s `0` (upstream's "unbounded"), logs one error at setup
  naming its input types and both numbers, and pairs nothing: a constructor
  cannot fail without exceptions, and Autoware's `Policy(10)` stays unchanged.
- *Where the block lives.* Inside the synchronizer object, so its size is
  `sizeof(Synchronizer<Policy>)` and it sits wherever the user puts the
  synchronizer: a node member or a setup-time `make_shared` in Autoware, never
  a local (a task stack). `just mem-report` cannot see it there, which #7530
  tracks for the sizing descriptor.
- *What the size is checked against.* No board states its RAM, so the cap is
  the image's own `NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES`, a compile error past
  it that names both numbers; unset means no cap.
- *The exact size* is `(queue + 1) × (sizeof(M0) + …)`, one slot more per input
  than the table above counts: upstream pushes the arriving message before it
  drops the oldest, so an input briefly holds one more than its queue.
- *The policy is a value, the block is not.* `ApproximateTime(10)` carries only
  the parameters, so passing it by value costs nothing; the block is in the
  `Synchronizer`.
- *No lock.* A board synchronizer's inputs are delivered by one executor.
- *Tested* by `just check message-filters`: one generated stream through five
  synchronizers in an upstream build and a board build (the board headers on
  the host); pairings and warnings must be byte-identical, with no heap call
  while the board build pairs, plus each refusal.

**What it costs: measured.** A nano-ros message stores its strings and
sequences inline, up to the bounds the package states, so a message's size is a
compile-time number: `sizeof` of the generated C++ struct. A synchronizer keeps at
most `queue_size` messages per input (upstream drops the oldest past that), so
its storage is `queue_size` × `sizeof(M)` per input, plus the one message being
delivered. The table gives `sizeof` for each type Autoware synchronizes, from
nano-ros's own codegen (`nros interface generate cpp`, 2026-12-22), and the
per-input queue at `queue_size` 10, Autoware's most common value. The receive
ring underneath holds its own copies and is not counted here.

Two sets of bounds, chosen to show the range:
- **board-scale** sensors: a 640×480 mono8 camera, a 16-beam lidar
  (16 × 1800 points × 16 B), a 200×200 occupancy grid, 32 detected objects;
- **Autoware-scale** sensors: a 1920×1080 bgr8 camera, a 128-beam lidar
  (128 × 1800 points × 16 B), a 500×500 grid, 256 detected objects.

Both use `frame_id` 64 B, camera `d` 8 values, 1081 laser ranges, 4
classifications and a 16-point footprint per object, and 32 traffic-light groups
of 8 elements and 8 predictions; other strings keep the 256 B default.

| Input type (`message_filters::Subscriber<…>` declarations in Autoware) | `sizeof`, board-scale | queue of 10, board-scale | `sizeof`, Autoware-scale | queue of 10, Autoware-scale |
| --- | ---: | ---: | ---: | ---: |
| `sensor_msgs/Image` (15) | 307,308 B | 3.07 MB | 6,220,908 B | 62.2 MB |
| `sensor_msgs/PointCloud2` (7) | 461,128 B | 4.61 MB | 3,686,728 B | 36.9 MB |
| `autoware_perception_msgs/DetectedObjects` (6) | 30,800 B | 308 KB | 245,840 B | 2.46 MB |
| `nav_msgs/OccupancyGrid` (2) | 40,160 B | 402 KB | 250,160 B | 2.50 MB |
| `autoware_perception_msgs/TrafficLightGroupArray` | 88,592 B | 886 KB | 88,592 B | 886 KB |
| `sensor_msgs/LaserScan` (1) | 8,756 B | 87.6 KB | 8,756 B | 87.6 KB |
| `nav_msgs/Odometry` (2) | 816 B | 8.2 KB | 816 B | 8.2 KB |
| `sensor_msgs/CameraInfo` (2) | 456 B | 4.6 KB | 456 B | 4.6 KB |
| `geometry_msgs/PoseWithCovarianceStamped` (1) | 416 B | 4.2 KB | 416 B | 4.2 KB |

The traffic-light ROI arrays Autoware synchronizes are `tier4_perception_msgs`
types, which did not generate in this run; `TrafficLightGroupArray` stands in
for a traffic-light input (Autoware declares 7 `Subscriber`s of `TrafficLightRoiArray`). A synchronizer over a camera and a lidar is the sum of
its rows: 7.7 MB at board scale, 99 MB at Autoware scale, at `queue_size` 10.
The small types (odometry, poses, camera info) cost kilobytes; the sensor types
are what decides whether a given synchronizer fits a given board.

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

None. The board question was ruled (D4), and its per-message-copy question
follows from that ruling. Version: 4.3.20 is Humble's, as nano-ros's other ports
target Humble; a later distribution's `message_filters` would be a new store pin,
checked by the same gate.

## Changelog

- 2026-12 — created, from the spike recorded on #7477.
- 2026-12 — D4 gains the measured memory per input type at `queue_size` 10.
- 2026-12 — Accepted: the user ruled D4 (a fixed block per synchronizer sized
  at build time, no heap per message, refused at build time when it does not
  fit or an input is unbounded); the open questions close.
- 2026-12 — D3 narrowed to what the compile-tier gate tests; the transport and
  receive-ring checks moved to #7480.
