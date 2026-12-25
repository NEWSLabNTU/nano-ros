# Use the local-only backend

<!-- type: how-to · level: 2 -->

**Needs first:** [Pick and configure the RMW](../../tutorial/pick-the-rmw.md)

Use the local-only backend when every node of an image talks only to other
nodes of the same image, and nothing outside it needs to see them: firmware
with no network, or a board whose flash cannot spare a network stack.

The backend, `local`, has no wire. A publish copies the sample once into a
slot of the image's own pool, and every matched subscription in the image
reads it from there. The image links no network stack and no zenoh-pico, and
opens no socket. It still behaves like ROS:

- **History and depth.** Each subscription keeps its last *depth* samples. A
  depth deeper than the image was sized for is refused when the subscription
  is created, never cut down. A KEEP_ALL publisher whose subscriber is full is
  refused with an error, and the sample is not dropped silently.
- **Reliability.** Nothing is lost inside the image, so reliable and
  best-effort are both served. A reliable subscription still never matches a
  best-effort publisher, as in ROS.
- **Durability.** A transient-local subscription created after its publisher
  gets the publisher's last samples.
- **Deadline, lifespan and liveliness**, with their status events: a missed
  deadline is reported, an expired sample is dropped, and a manual-by-topic
  lease that is not renewed is lost.
- **Services** are called and answered inside the image.

Manual-by-node liveliness is not offered: asking for it is refused, as on
every backend that cannot serve it.

## Before you start

- A workspace whose image runs on the Linux host board (`board = "linux"`).
  Embedded boards follow in a later release.
- A contract that states the QoS of each subscription, and a maximum size for
  each message type with an unbounded string or sequence. See
  [Sizing](#sizing).

## Steps

1. Select the backend for the image in its bringup's `system.toml`:

   ```toml
   [image.linux_local]
   board = "linux"
   launch = "system.launch.xml"
   rmw = "local"
   ```

2. Build and run it as any other image. Its nodes find each other, and
   nothing outside the image sees them.

## Sizing

The backend's storage is fixed when the image is built, from the image's
sizing descriptor (the file `nros configure` writes for it): how many
publishers, subscriptions, servers and clients there are, how deep the
deepest subscription is, and how large the largest message is. Nothing is
guessed. If the descriptor cannot state one of these, the build stops and
names what is missing: a subscription with no stated depth, or a message
type with no maximum size. State it in the contract and build again.

## The backend and the local-only mark are different things

`rmw = "local"` selects this backend, for an image whose endpoints are all
local. The local-only mark on a topic is something else: a hint, passed to
whichever backend the image uses, that nothing outside the image reads that
topic, so the backend may skip the work of announcing it. An image with some
local topics and some that leave it keeps its network backend and passes the
mark; only an image with nothing to say to the outside world selects `local`.
