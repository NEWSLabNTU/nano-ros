# Synchronize topics on a board

<!-- type: how-to · level: 3 -->

**Needs first:** [Port a C++ node](./port-a-cpp-node.md)

Use this page when a node you are porting pairs messages from several topics
with `message_filters` (a `Subscriber` per topic and a `Synchronizer`), and the
image runs on an RTOS or bare-metal board.

On a Linux image `message_filters` is ROS 2 Humble's own, unchanged. On a board
it is nano-ros's version of the same API: `Subscriber`, `PassThrough`,
`Synchronizer` with `sync_policies::ApproximateTime` or `ExactTime`,
`TimeSynchronizer`, `registerCallback` and `Connection`, at upstream's include
paths. It pairs exactly the messages upstream pairs. What differs is where the
queued messages live: each synchronizer copies every message it receives into
a fixed block inside the synchronizer object, sized when the image is built.

## State the queue size

The block is sized from the largest `queue_size` the image gives a
synchronizer, which you state before `find_package`:

```cmake
set(NROS_MESSAGE_FILTERS_QUEUE_SIZE 10)   # the largest queue_size you pass
find_package(message_filters REQUIRED)
```

An image that states none stops at configure time, saying so. A synchronizer
constructed with a larger `queue_size` (or with `ExactTime`'s `0`, which
upstream reads as unbounded) logs one error naming its input types and both
numbers, and pairs nothing.

## Change the callbacks to take references

A board callback takes each message as `const M&`, as a board subscription
callback does:

```cpp
// On Linux, as written for ROS 2:
void on_pair(const Image::ConstSharedPtr& image, const PointCloud2::ConstSharedPtr& cloud);
// On a board:
void on_pair(const Image& image, const PointCloud2& cloud);
```

Inside, `image->header` becomes `image.header`. A callback that asks for
`ConstSharedPtr`s does not compile on a board, and the error says why: no
message is on the heap to share. The reference is valid during the callback
only; copy what you need to keep.

A filter or synchronizer holds up to four callbacks.

## Hold the synchronizer where its block fits

The block is `(NROS_MESSAGE_FILTERS_QUEUE_SIZE + 1) × (sizeof(M0) + sizeof(M1) + …)`
bytes: the queue for each input, plus the message being delivered. It is part
of the synchronizer object, so the object is as large as its block. Hold it as
a member of the node, or create it once at setup with `make_shared`, as
Autoware's nodes do. Never make a synchronizer a local variable: that puts the
whole block on a task stack.

A nano-ros message keeps its strings and sequences inline, up to the bounds its
package states, so `sizeof` is the most a message can take. Read the block's
size from the compiler:

```cpp
using Sync = message_filters::Synchronizer<
    message_filters::sync_policies::ApproximateTime<Image, PointCloud2>>;
static_assert(Sync::kBlockBytes < 16 * 1024 * 1024, "camera + lidar block");
```

A memory report built from the image's symbols does not see the block when
the synchronizer is a member of a heap-allocated node, so count it yourself. At
`queue_size` 10, a synchronizer over a 640×480 mono camera and a 16-beam
lidar is about 8.5 MB; one over two `nav_msgs/Odometry` inputs is about 18 KB.
The sensor types decide whether a synchronizer fits a board.

To make an oversized block a build error rather than a link-time or boot-time
surprise, cap it:

```cmake
set(NROS_MESSAGE_FILTERS_MAX_BLOCK_BYTES 1048576)
```

A synchronizer whose block is larger fails to compile; the error names
`BlockCap<needed, cap>` with both numbers.

## What a board refuses

- An input type with an unbounded string or sequence: it has no size to hold,
  so the synchronizer does not compile. State the type's bounds.
- A `queue_size` above `NROS_MESSAGE_FILTERS_QUEUE_SIZE`, or `0`: logged at
  setup, and the synchronizer pairs nothing.
- `Cache`, `Chain`, `TimeSequencer`, the `LatestTime` policy and
  `MessageEvent` callbacks: not provided.

## What still limits pairing

A synchronizer can only pair what a topic's receive ring delivered between two
spins. A burst larger than the ring loses its tail whatever the `queue_size`;
raise the ring for such a topic. Deliver all of a synchronizer's inputs from
one executor: unlike upstream's, a board synchronizer takes no lock.
